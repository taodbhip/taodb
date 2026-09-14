//! 一次性工具：构造含损坏记录的库，用于 B-1/B-2 的 MCP 端到端验证。
//!
//! 用法：make_corrupt_db <db_dir>
//! 会在 `<db_dir>/taodb.redb` 写入 5 条健康记录，并把其中 2 条改成损坏：
//!   · 第 1 条 —— 破坏 CRC 校验尾（B-1：校验不匹配）
//!   · 第 2 条 —— 破坏数据体（B-1：同样校验不匹配）

use taodb::Store;
use taodb::model::Memory;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: make_corrupt_db <db_dir>");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let store = Store::open(&dir).expect("open");

    let mut ids = Vec::new();
    for i in 1..=5 {
        let m = Memory::from_text(&format!("第{i}回 健康记录 内容填充"));
        ids.push(m.id.to_string());
        store.put(&m).unwrap();
    }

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
        let mark = if i < 2 { "损坏" } else { "健康" };
        println!("  [{mark}] {id}");
    }
}
