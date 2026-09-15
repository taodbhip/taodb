//! v1.10（B-8）schema 版本化回归锁
//!
//! 背景：`Memory` 由 bincode 位置编码序列化 —— **字节流没有自描述信息**。
//! `examples/codec_probe.rs` 实测（可复现）：
//!   · 枚举按 u32 变体索引编码，`#[serde(rename)]` 对 bincode 无效；
//!   · 尾部追加 8 字节 → **解析成功**（多余字节被静默忽略）；
//!   · 20 个偏移的中间插入 → 19 报错 / **1 例静默通过**；
//!   · 「枚举中间插入变体」→ 索引 1 从 `Narrative` 变成 `Injected`，**零报错**。
//!
//! 因此"用错版本的程序打开库"这件事**不保证**被察觉 —— 格式必须被主动声明。
//! 本文件锁定该声明的写入与校验契约。
//!
//! 边界（诚实标注）：本机制只能保护**新程序读旧库 / 读新库**。
//! v1.9 及更早的程序不读 `meta` 表，**无法被保护** —— 因此格式发生不兼容变更时，
//! 除了递增 `DATA_FORMAT_VERSION`，还必须同时改表名或文件名（见 CHANGELOG）。

use std::collections::HashMap;

use taodb::model::{CODEC_ID, ENUM_LAYOUT, Memory, enum_layout_is_compatible};
use taodb::{DATA_FORMAT_VERSION, Store, read_meta_for_test, remove_meta_for_test, set_meta_for_test};

fn dir() -> tempdir::TempDir {
    tempdir::TempDir::new("taodb-schema").expect("tempdir")
}

fn mem(text: &str) -> Memory {
    Memory::from_text(text)
}

fn meta_map(d: &tempdir::TempDir) -> HashMap<String, String> {
    read_meta_for_test(d.path()).expect("read meta").into_iter().collect()
}

/// 打开并取回错误文本（成功则 panic）。
fn open_err(d: &tempdir::TempDir) -> String {
    match Store::open(d.path()) {
        Ok(_) => panic!("本应拒绝打开，实际成功"),
        Err(e) => format!("{e:#}"),
    }
}

// ───────────────────────── ① 声明的写入 ─────────────────────────

#[test]
fn declares_format_on_fresh_library() {
    let d = dir();
    let s = Store::open(d.path()).expect("open");
    let fi = s.format_info().clone();
    assert_eq!(fi.format, DATA_FORMAT_VERSION);
    assert_eq!(fi.codec, CODEC_ID);
    assert_eq!(fi.origin, "inferred-legacy", "全新库本来没有格式声明，应记为补写");
    assert!(!fi.written_by.is_empty(), "必须记录写入者版本");
    drop(s);

    let m = meta_map(&d);
    assert_eq!(
        m.get("format").map(String::as_str),
        Some(DATA_FORMAT_VERSION.to_string().as_str())
    );
    assert_eq!(m.get("codec").map(String::as_str), Some(CODEC_ID));
    assert_eq!(m.get("enum_layout").map(String::as_str), Some(ENUM_LAYOUT));
    assert!(m.contains_key("written_by"), "meta 应含 written_by");
    assert!(m.contains_key("written_at"), "meta 应含 written_at");
    assert!(m.contains_key("format"), "meta 应含 format");
}

#[test]
fn declaration_is_idempotent_across_reopen() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        assert_eq!(s.format_info().origin, "inferred-legacy");
    }
    let after_first = meta_map(&d);

    let s2 = Store::open(d.path()).unwrap();
    assert_eq!(s2.format_info().origin, "recorded", "第二次打开应当是「已有声明」的库");
    drop(s2);

    assert_eq!(
        meta_map(&d),
        after_first,
        "重复打开不得改写 meta（written_at 等必须稳定）"
    );
}

#[test]
fn legacy_library_without_any_declaration_is_adopted() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 老数据")).unwrap();
    }
    // 模拟 v1.9 及更早写入的库：meta 表里什么都没有
    for k in ["format", "codec", "written_by", "written_at", "enum_layout"] {
        assert!(remove_meta_for_test(d.path(), k).unwrap(), "键 {k} 本应存在");
    }
    assert!(meta_map(&d).is_empty(), "已清空，应等价于 legacy 库");

    let s = Store::open(d.path()).expect("legacy 库必须能被打开");
    assert_eq!(s.count(), 1, "老数据必须完好无损");
    assert_eq!(s.format_info().origin, "inferred-legacy");
    assert_eq!(s.format_info().format, DATA_FORMAT_VERSION);
}

// ───────────────────────── ② 拒绝不兼容 ─────────────────────────

#[test]
fn rejects_format_from_the_future() {
    let d = dir();
    {
        Store::open(d.path()).unwrap();
    }
    set_meta_for_test(d.path(), "format", "999").unwrap();

    let msg = open_err(&d);
    assert!(msg.contains("拒绝打开"), "错误应明确是拒绝：{msg}");
    assert!(msg.contains("999"), "必须说明库内版本：{msg}");
    assert!(
        msg.contains(&DATA_FORMAT_VERSION.to_string()),
        "必须说明本程序支持的版本：{msg}"
    );
    assert!(msg.contains("taodb.redb"), "必须给出库路径以便定位：{msg}");
}

#[test]
fn rejects_older_format_needing_migration() {
    let d = dir();
    {
        Store::open(d.path()).unwrap();
    }
    set_meta_for_test(d.path(), "format", "0").unwrap();

    let msg = open_err(&d);
    assert!(msg.contains("拒绝打开"), "{msg}");
    assert!(msg.contains("迁移"), "应说明这需要迁移：{msg}");
}

#[test]
fn rejects_unknown_codec() {
    let d = dir();
    {
        Store::open(d.path()).unwrap();
    }
    set_meta_for_test(d.path(), "codec", "bincode-9.9-varint").unwrap();

    let msg = open_err(&d);
    assert!(msg.contains("拒绝打开"), "{msg}");
    assert!(msg.contains("编码"), "应说明是编码不符：{msg}");
    assert!(msg.contains("bincode-9.9-varint"), "应回显库内编码：{msg}");
}

#[test]
fn rejects_malformed_format_value() {
    let d = dir();
    {
        Store::open(d.path()).unwrap();
    }
    set_meta_for_test(d.path(), "format", "not-a-number").unwrap();

    let msg = open_err(&d);
    assert!(
        msg.contains("无法解析"),
        "畸形版本号必须被指出，而不是被当成缺失：{msg}"
    );
}

#[test]
fn missing_optional_keys_do_not_block() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 数据")).unwrap();
    }
    // 只留 format：删掉两个"参考性"键
    assert!(remove_meta_for_test(d.path(), "codec").unwrap());
    assert!(remove_meta_for_test(d.path(), "enum_layout").unwrap());

    let s = Store::open(d.path()).expect("缺少可选键不得阻断打开");
    assert_eq!(s.count(), 1, "数据仍应可读");
    assert_eq!(s.format_info().origin, "recorded", "format 仍在 → 视为已声明");
}

// ───────────────────────── ③ 枚举布局 ─────────────────────────

#[test]
fn layout_allows_append_rejects_reorder_and_removal() {
    let cur = ENUM_LAYOUT;

    // 相同布局
    assert!(enum_layout_is_compatible(cur, cur).is_ok());

    // 末尾追加变体 → **放行**（老数据的索引含义不变）
    // 真实历史：v1.2 新增 `Supersession` 正是末尾追加
    assert!(
        enum_layout_is_compatible("Constraint=0|Narrative=1", cur).is_ok(),
        "末尾追加必须放行"
    );

    // 中间插入 → 拒绝（这正是 codec_probe ⑨ 证明的静默错位场景）
    let e = enum_layout_is_compatible(cur, "Constraint=0|Injected=1|Narrative=2|Supersession=3")
        .expect_err("中间插入必须被拒绝");
    assert!(e.contains("Narrative"), "错误应点名错位的变体：{e}");

    // 重排 → 拒绝
    assert!(
        enum_layout_is_compatible("Narrative=0|Constraint=1|Supersession=2", cur).is_err(),
        "重排必须被拒绝"
    );

    // 删除变体 → 拒绝
    assert!(
        enum_layout_is_compatible("Constraint=0|Narrative=1|Supersession=2|Archived=3", cur).is_err(),
        "库里存在但代码已无的变体必须被拒绝"
    );

    // 畸形输入
    assert!(enum_layout_is_compatible("", cur).is_err(), "空串应报错");
    assert!(enum_layout_is_compatible("garbage", cur).is_err(), "无等号应报错");
    assert!(
        enum_layout_is_compatible("Constraint=abc", cur).is_err(),
        "索引非数字应报错"
    );

    // 容忍空白
    assert!(
        enum_layout_is_compatible(" Constraint = 0 | Narrative = 1 ", cur).is_ok(),
        "空白不应影响判定"
    );
}

#[test]
fn rejects_incompatible_enum_layout_end_to_end() {
    let d = dir();
    {
        Store::open(d.path()).unwrap();
    }
    // 库内声明的是另一套索引映射（模拟库由"枚举顺序不同"的版本写入）
    set_meta_for_test(d.path(), "enum_layout", "Constraint=0|Narrative=2|Supersession=3").unwrap();

    let msg = open_err(&d);
    assert!(msg.contains("拒绝打开"), "{msg}");
    assert!(msg.contains("枚举布局"), "应指明是枚举布局问题：{msg}");
    assert!(msg.contains("Narrative"), "应点名变体：{msg}");
}

#[test]
fn accepts_enum_extended_at_the_end_end_to_end() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 两变体时代的数据")).unwrap();
    }
    // 模拟：库由只有两个变体的版本写入，当前代码在**末尾**多了 Supersession
    set_meta_for_test(d.path(), "enum_layout", "Constraint=0|Narrative=1").unwrap();

    let s = Store::open(d.path()).expect("末尾追加变体必须放行（向后兼容）");
    assert_eq!(s.count(), 1, "老数据必须完好");
    assert_eq!(s.format_info().origin, "recorded");
}

// ───────────────────────── ④ 健康库不被误伤 ─────────────────────────

#[test]
fn healthy_library_is_unaffected_by_repeated_validation() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        for i in 1..=5 {
            s.put(&mem(&format!("第{i}回 内容"))).unwrap();
        }
    }
    for round in 0..3 {
        let s = Store::open(d.path()).unwrap_or_else(|e| panic!("第 {round} 轮打开失败：{e:#}"));
        assert_eq!(s.count(), 5, "第 {round} 轮：条数不得变化");
        assert_eq!(s.format_info().format, DATA_FORMAT_VERSION);
        assert_eq!(s.format_info().origin, "recorded", "第 {round} 轮：应已声明");
    }
}

#[test]
fn validation_runs_before_loading_data() {
    // 格式校验必须发生在 `load_all` 之前 —— 否则会用错误的布局去解释字节流。
    // 做法：把库里塞进一条"当前布局无法解析"的记录（CRC 合法但结构不同），
    // 同时把 format 设成未来版本。若先加载，会先报"跳过损坏记录"；
    // 若先校验，则应直接报"拒绝打开"。
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 正常")).unwrap();
    }
    // 用当前布局序列化，再整体前置 16 字节垃圾（保持 CRC 正确）
    let raw = bincode::serialize(&mem("x")).unwrap();
    let mut weird = vec![0xA5u8; 16];
    weird.extend_from_slice(&raw);
    let with_crc = taodb::crc::encode_with_crc(&weird);
    {
        let s = Store::open(d.path()).unwrap_or_else(|e| panic!("{e:#}"));
        s.put_raw_record_for_test("01SCHEMA0000000000000000AB", &with_crc)
            .unwrap();
    }
    set_meta_for_test(d.path(), "format", "999").unwrap();

    let msg = open_err(&d);
    assert!(
        msg.contains("拒绝打开") && msg.contains("999"),
        "应先做格式校验，而不是先去解析数据：{msg}"
    );
}
