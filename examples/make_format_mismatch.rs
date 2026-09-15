//! 构造"格式声明不兼容"的库，用于演练 B-8 的拒绝路径。
//!
//! 用途：验证（或演练）当库的格式版本 / 编码 / 枚举布局与本程序不符时，
//! taodb 是否**优雅拒绝**并给出可操作的信息 —— 而不是静默地用错误布局解释字节流。
//!
//! 用法：
//!   cargo run --release --example make_format_mismatch -- <data-dir> <mode>
//!
//! mode：
//!   future-format   把 format 写成 999（模拟"库由更新版本的 taodb 写入"）
//!   older-format    把 format 写成 0  （模拟"需要迁移"）
//!   foreign-codec   写一个不认识的 codec
//!   enum-reordered  写一套变体索引不同的 enum_layout（模拟枚举被重排）
//!   enum-appended   写一套"少一个变体"的 enum_layout（应被**放行**，作对照）
//!
//! 注意：会**先建库**（若不存在），因此请指向一个专用的临时目录。
//! 真实库请勿使用 —— 它会破坏格式声明。

use taodb::{Store, set_meta_for_test};

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| {
        eprintln!("usage: make_format_mismatch <data-dir> <mode>");
        std::process::exit(2);
    });
    let mode = args.next().unwrap_or_else(|| "future-format".to_string());
    let dir = std::path::PathBuf::from(dir);

    // 1) 先确保库存在且带正常声明（open 会自动补写）
    {
        let store = match Store::open(&dir) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("建库/打开失败：{e:#}");
                std::process::exit(1);
            }
        };
        println!("库已就绪：{} 条记忆", store.count());
        println!("当前声明：{:?}", store.format_info());
    } // drop → 释放 redb 锁

    // 2) 改写声明
    let (key, value, expect) = match mode.as_str() {
        "future-format" => ("format", "999".to_string(), "拒绝"),
        "older-format" => ("format", "0".to_string(), "拒绝"),
        "foreign-codec" => ("codec", "bincode-9.9-varint".to_string(), "拒绝"),
        "enum-reordered" => (
            "enum_layout",
            "Constraint=0|Narrative=2|Supersession=3".to_string(),
            "拒绝",
        ),
        "enum-appended" => ("enum_layout", "Constraint=0|Narrative=1".to_string(), "放行"),
        other => {
            eprintln!("未知 mode：{other}");
            std::process::exit(2);
        }
    };
    if let Err(e) = set_meta_for_test(&dir, key, &value) {
        eprintln!("改写 meta 失败：{e}");
        std::process::exit(1);
    }
    println!("已把 {key} 改写为 {value}（预期结果：{expect}）");
    println!("\n下一步：用 MCP 打开该目录，观察 taodb 的行为。");
}
