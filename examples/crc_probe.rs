//! CRC 容忍解码的行为探针 —— `decode_tolerant` 到底容忍了什么？
//!
//! 背景：`load_all`（store.rs:99）与 `get_by_id`（store.rs:165）都用
//! `crate::crc::decode_tolerant`，它在 CRC 校验失败时**不返回错误**，
//! 因此调用方无法区分"数据完好"与"数据已损坏"。
//!
//! 本探针量化三件事：
//!   1. 正常路径返回的字节长度（是否剥掉 CRC 尾）
//!   2. CRC 尾损坏时返回的字节长度与能否反序列化
//!   3. 数据体损坏（CRC 尾不变）时的行为

use taodb::model::Memory;

fn main() {
    let m = Memory::from_text("第1回 温度 凉 颤 测试内容 ABCDEFG");
    let raw = bincode::serialize(&m).expect("serialize");
    println!("bincode(Memory) 长度 = {} 字节", raw.len());

    // ── 1. 正常路径 ──
    let good = taodb::crc::encode_with_crc(&raw);
    let d1 = taodb::crc::decode_tolerant(&good);
    println!(
        "\n[1 正常]    encoded={}  decode_tolerant 返回={}  与原始 bincode 相同={}",
        good.len(),
        d1.len(),
        d1 == raw
    );

    // ── 2. CRC 尾损坏（数据体完好）──
    let mut bad_crc = good.clone();
    let n = bad_crc.len();
    bad_crc[n - 1] ^= 0xFF;
    let d2 = taodb::crc::decode_tolerant(&bad_crc);
    println!(
        "\n[2 CRC错]   decode_tolerant 返回={}  与原始相同={}  比正常路径多 {} 字节",
        d2.len(),
        d2 == raw,
        d2.len() as i64 - d1.len() as i64
    );
    match bincode::deserialize::<Memory>(&d2) {
        Ok(m2) => println!(
            "            bincode = Ok   内容正确={}  text={:?}",
            m2.events[0].what == m.events[0].what,
            m2.events[0].what
        ),
        Err(e) => println!("            bincode = Err({e})"),
    }
    // 严格解码是否报错？（对照）
    println!(
        "            对照 decode_with_crc 严格解码 = {:?}",
        taodb::crc::decode_with_crc(&bad_crc).map(|v| v.len())
    );

    // ── 3. 数据体损坏（CRC 尾不变 → 校验必然失败）──
    let mut bad_data = good.clone();
    let victim = raw.len() / 2; // 打在中部，避开长度字段
    bad_data[victim] ^= 0xFF;
    let d3 = taodb::crc::decode_tolerant(&bad_data);
    println!(
        "\n[3 数据坏]  decode_tolerant 返回={}  与原始相同={}",
        d3.len(),
        d3 == raw
    );
    match bincode::deserialize::<Memory>(&d3) {
        Ok(m2) => println!(
            "            bincode = Ok（静默接受）内容与原文一致={}  text={:?}",
            m2.events[0].what == m.events[0].what,
            m2.events[0].what
        ),
        Err(e) => println!("            bincode = Err({e})"),
    }
    println!(
        "            对照 decode_with_crc 严格解码 = {:?}",
        taodb::crc::decode_with_crc(&bad_data).map(|v| v.len())
    );
}
