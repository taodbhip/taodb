//! 一次性工具：构造用于验证损坏处置策略的库。
//!
//! 用法：make_corrupt_db <db_dir> [crc|panic]
//!
//! - `crc`（默认）：写入 5 条，把其中 2 条改成损坏 —— 第 1 条破坏 CRC 校验尾、
//!   第 2 条破坏数据体（都属于 B-1 的"校验不匹配"）。
//!   用于验证 v1.8 的 B-1/B-2（跳过 + 计数可见，不再全库阻断）。
//!
//! - `panic`：反复随机破坏（每次从原始字节重新开始），直到 `Store::open`
//!   返回**被隔离的崩溃**（B-4），然后保留该库。用于验证 v1.9 的 panic 隔离：
//!   MCP 进程应优雅报错，而不是崩溃退出。

use taodb::Store;
use taodb::model::Memory;

fn seed_db(dir: &str, n: usize) {
    std::fs::create_dir_all(dir).expect("mkdir");
    let store = Store::open(dir).expect("open");
    for i in 1..=n {
        let m = Memory::from_text(&format!("第{i}回 记录 内容填充填充填充 {i}"));
        store.put(&m).unwrap();
    }
}

/// 随机破坏一页里的 64 字节（LCG，与 panic_recovery_probe 一致的确定性序列）
fn corrupt_random(db: &std::path::Path, seed: u64, original: &[u8]) {
    let mut bytes = original.to_vec();
    let pages = (bytes.len() / 4096).max(1);
    let mut st = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let pg = (st >> 33) as usize % pages;
    st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let off = pg * 4096 + (st >> 33) as usize % 4032;
    for i in 0..64usize {
        if off + i < bytes.len() {
            bytes[off + i] = 0xA5;
        }
    }
    std::fs::write(db, &bytes).unwrap();
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .expect("usage: make_corrupt_db <db_dir> [crc|panic]");
    let mode = std::env::args().nth(2).unwrap_or_else(|| "crc".into());
    std::fs::create_dir_all(&dir).expect("mkdir");

    if mode == "panic" {
        // 关键：**每轮都新建库**。在同一个库上反复破坏命中率极低 ——
        // 库被 open/drop 过之后 redb 会整理内部布局，随机破坏很难再让
        // btree 遍历越界。而探针（每轮新建库）的命中率有 8~13%。
        let trial = "/tmp/make-corrupt-trial";
        for t in 0..300u64 {
            let _ = std::fs::remove_dir_all(trial);
            seed_db(trial, 8);
            let src = std::path::Path::new(trial).join("taodb.redb");
            let original = std::fs::read(&src).expect("read original");
            corrupt_random(&src, 0x2026_0915_0000_0001 + t, &original);

            let msg = match Store::open(trial) {
                Ok(_) => continue,
                Err(e) => format!("{e:#}"),
            };
            if msg.contains("已拦截") {
                let dst_dir = std::path::Path::new(&dir);
                std::fs::create_dir_all(dst_dir).expect("mkdir dst");
                std::fs::copy(&src, dst_dir.join("taodb.redb")).expect("copy");
                println!("已在第 {t} 次尝试（新建库）找到会触发存储层崩溃的破坏方式");
                println!("库已保留：{dir}");
                println!("  open 返回而非崩溃：{msg}");
                return;
            }
        }
        eprintln!("300 次尝试未触发存储层崩溃");
        std::process::exit(2);
    }

    // 默认：crc 模式
    seed_db(&dir, 5);
    let store = Store::open(&dir).expect("reopen");
    let ids: Vec<String> = store.all().iter().map(|m| m.id.to_string()).collect();

    let mut raw = store.raw_record_for_test(&ids[0]).expect("read");
    let n = raw.len();
    raw[n - 1] ^= 0xFF; // 破坏校验尾
    store.put_raw_record_for_test(&ids[0], &raw).unwrap();

    let mut raw2 = store.raw_record_for_test(&ids[1]).expect("read");
    raw2[10] ^= 0xFF; // 破坏数据体
    store.put_raw_record_for_test(&ids[1], &raw2).unwrap();

    println!("已建库：{dir}");
    println!("  5 条写入，其中 2 条被损坏（第 1 条校验尾 / 第 2 条数据体）");
    for (i, id) in ids.iter().enumerate() {
        println!("  [{}] {id}", if i < 2 { "损坏" } else { "健康" });
    }
}
