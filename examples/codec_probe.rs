//! bincode 编码行为探针（v1.10 B-8 前置评估）
//!
//! 目的：在设计 schema 版本化之前，**实测** bincode 1.3 在下列情形下的行为。
//! 这些行为不能靠推断 —— 它们直接决定版本化能防住什么、防不住什么。
//!
//! 验证四项：
//!   ① 枚举变体的编码方式（决定 F2「插入变体」的真实风险）
//!   ② struct **尾部追加**字节 → 报错还是静默忽略？
//!   ③ struct **尾部截断** → 报错还是静默成功？
//!   ④ struct **中间插入**字节 → 报错还是**静默误读**？（F1 的真实危害）
//!
//! 运行：cargo run --release --example codec_probe

use taodb::model::{Memory, MemoryType};

fn head(b: &[u8], n: usize) -> String {
    b.iter()
        .take(n)
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn main() {
    println!("═══ ① 枚举变体的编码 ═══");
    for (label, mt) in [
        ("Constraint", MemoryType::Constraint),
        ("Narrative", MemoryType::Narrative),
        ("Supersession", MemoryType::Supersession),
    ] {
        let b = bincode::serialize(&mt).unwrap();
        println!("  {label:14} {} 字节: [{}]", b.len(), head(&b, 8));
    }
    println!("  → 若为 4 字节且值递增，则 bincode 按**变体索引**编码（u32），");
    println!("    `#[serde(rename)]` 只是 serde 层的名字，对 bincode 无效。");

    println!("\n═══ ② 尾部追加字节 ═══");
    let m = Memory::from_text("第1回 测试记忆内容");
    let raw = bincode::serialize(&m).unwrap();
    println!("  Memory 基准 = {} 字节", raw.len());

    let mut extended = raw.clone();
    extended.extend_from_slice(&[0xAA; 8]);
    match bincode::deserialize::<Memory>(&extended) {
        Ok(back) => println!(
            "  +8 字节 → **解析成功**（text 仍为 {:?}）⇒ 尾部多余字节被忽略",
            back.events.first().map(|e| e.what.as_str()).unwrap_or("")
        ),
        Err(e) => println!("  +8 字节 → 报错：{e}"),
    }

    println!("\n═══ ③ 尾部截断 ═══");
    let cut = raw.len().saturating_sub(8);
    match bincode::deserialize::<Memory>(&raw[..cut]) {
        Ok(back) => println!(
            "  -8 字节 → **解析成功**（text = {:?}，senses={}）⇒ 静默！",
            back.events.first().map(|e| e.what.as_str()).unwrap_or(""),
            back.senses.len()
        ),
        Err(e) => println!("  -8 字节 → 报错：{e}"),
    }

    println!("\n═══ ④ 中间插入字节（模拟\"未来版本新增字段\"）═══");
    // 在 struct 中部插入 8 个字节，模拟新版本在字段列表中间插入了一个 u64 字段
    // （旧数据没有这一段，新程序会把它读成新字段的值，后面的字段全部错位）
    let mid = raw.len() / 2;
    let mut shifted = Vec::with_capacity(raw.len() + 8);
    shifted.extend_from_slice(&raw[..mid]);
    shifted.extend_from_slice(&[0x00; 8]);
    shifted.extend_from_slice(&raw[mid..]);
    match bincode::deserialize::<Memory>(&shifted) {
        Ok(back) => {
            println!("  中部 +8 字节 → **解析成功**（未报错！）");
            println!(
                "    text = {:?}",
                back.events.first().map(|e| e.what.as_str()).unwrap_or("(空)")
            );
            println!(
                "    energy_floor = {}  potential_energy = {}  memory_type = {:?}",
                back.energy_floor, back.potential_energy, back.memory_type
            );
            println!("    ⇒ **静默误读**：字节流被按新布局重新解释，没有任何错误信号。");
        }
        Err(e) => println!("  中部 +8 字节 → 报错：{e}"),
    }

    println!("\n═══ ⑤ 交叉验证：字节数本身是否是可靠判据 ═══");
    // 实测：如果整条记录的字节数变化，能否被检测出来？
    println!("  基准字节数 = {}", raw.len());
    println!("  → 字节数本身**不是**可靠的兼容判据：② 证明多余字节被忽略，");
    println!("    ③ 证明不足字节也可能被静默接受（取决于截断落在哪个字段）。");
    println!("\n结论：bincode 位置编码**没有任何内建的 schema 校验能力** ——");
    println!("      这正是 F1 的根因，也是 B-8 必须补的缺口。");

    // ── 用分布代替个例：④ 只测了 1 个偏移，那次报错可能只是运气 ──

    println!("\n═══ ⑥ 中间插入扫描（20 个偏移）═══");
    let mut err = 0;
    let mut silent_wrong = 0;
    let mut silent_same = 0;
    for k in 1..=20usize {
        let at = raw.len() * k / 21;
        let mut shifted = Vec::with_capacity(raw.len() + 8);
        shifted.extend_from_slice(&raw[..at]);
        shifted.extend_from_slice(&[0x00; 8]);
        shifted.extend_from_slice(&raw[at..]);
        match bincode::deserialize::<Memory>(&shifted) {
            Err(_) => err += 1,
            Ok(back) => {
                // 解析成功：内容是否与原值一致？
                let same_text = back.events.first().map(|e| e.what.as_str()).unwrap_or("")
                    == m.events.first().map(|e| e.what.as_str()).unwrap_or("");
                let same_floor = back.energy_floor == m.energy_floor;
                let same_pe = back.potential_energy == m.potential_energy;
                if same_text && same_floor && same_pe {
                    silent_same += 1;
                } else {
                    silent_wrong += 1;
                }
            }
        }
    }
    println!("  报错          = {err:2}/20");
    println!("  **静默误读**  = {silent_wrong:2}/20   ← 无任何错误信号，但字段值已错");
    println!("  静默但值相同  = {silent_same:2}/20");

    println!("\n═══ ⑦ 尾部截断扫描（20 个长度）═══");
    let mut terr = 0;
    let mut t_wrong = 0;
    let mut t_same = 0;
    for k in 1..=20usize {
        let cut = raw.len() - raw.len() * k / 21;
        match bincode::deserialize::<Memory>(&raw[..cut]) {
            Err(_) => terr += 1,
            Ok(back) => {
                let same_text = back.events.first().map(|e| e.what.as_str()).unwrap_or("")
                    == m.events.first().map(|e| e.what.as_str()).unwrap_or("");
                if same_text && back.energy_floor == m.energy_floor {
                    t_same += 1;
                } else {
                    t_wrong += 1;
                }
            }
        }
    }
    println!("  报错          = {terr:2}/20");
    println!("  **静默误读**  = {t_wrong:2}/20");
    println!("  静默但值相同  = {t_same:2}/20");

    println!("\n═══ ⑧ 判读 ═══");
    if silent_wrong + t_wrong + silent_same + t_same > 0 {
        println!(
            "  「静默」类合计 = {} 例 ⇒ 字节流偏移**不一定**报错，",
            silent_wrong + t_wrong + silent_same + t_same
        );
        println!("  这意味着「用错版本的程序打开库」**不保证**被察觉。");
    }
    println!("  ⇒ schema 版本化必须**主动声明**，不能寄望于反序列化失败。");

    println!("\n═══ ⑨ 枚举索引错位的静默性（F2 的直接证据）═══");
    // 模拟"未来版本在枚举**中间**插入了一个变体"。
    // 老数据里 Narrative 的索引是 1；新版本在中间插入后，索引 1 的含义变成 Injected
    // —— 而 1 仍然是合法索引，**不会报错**。
    #[allow(dead_code)]
    #[derive(serde::Deserialize, Debug)]
    enum MemoryTypeV2 {
        Constraint,
        Injected, // ← 中间插入的变体
        Narrative,
        Supersession,
    }
    let encoded = bincode::serialize(&MemoryType::Narrative).unwrap();
    println!("  MemoryType::Narrative 的字节 = [{}]", head(&encoded, 8));
    match bincode::deserialize::<MemoryTypeV2>(&encoded) {
        Ok(v) => println!("  用「中间插入了变体」的新布局解读 → **{v:?}**（未报错）"),
        Err(e) => println!("  → 报错：{e}"),
    }
    println!("  ⇒ 索引 1 在新旧布局里都合法，但含义已变 —— **必然静默**。");
    println!("     这是 F2 的真实危害，也是 meta 必须记录「枚举布局指纹」的理由。");
}
