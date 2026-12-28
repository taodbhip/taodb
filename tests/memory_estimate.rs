//! v1.11 容量估算口径回归锁
//!
//! 背景：v1.7 引入 `memory_bytes_estimate` 时，实现直接返回 bincode 字节数 ——
//! 与真实常驻内存相差 **12–23×**（实测：通鉴世界 604 条，该字段报 528 KB，
//! 实际 maxrss 12.1 MB）。它进了 `taodb_stats` 后会被当作容量依据读：
//! 按它外推 10 万条得到 ~88 MB，而实际 ~670 MB，**差 8 倍**。
//!
//! v1.11 起：
//!   · `memory_bytes_estimate`   → **常驻口径**（bincode × 结构开销系数）
//!   · `bincode_bytes_estimate`  → 磁盘字节口径（保留，供对照）
//!
//! 本文件锁定：两者的**关系**、**量级差**、**线性**，以及 stats 的暴露。

use taodb::Store;
use taodb::model::{Memory, SpatialCoord};

fn dir() -> tempdir::TempDir {
    tempdir::TempDir::new("taodb-memest").expect("tempdir")
}

fn mem(text: &str) -> Memory {
    let mut m = Memory::from_text(text);
    m.space = SpatialCoord {
        containers: vec!["人物:甲".into(), "场景:渡口".into()],
        ..Default::default()
    };
    m
}

#[test]
fn empty_library_reports_zero_for_both() {
    let d = dir();
    let s = Store::open(d.path()).expect("open");
    assert_eq!(s.bincode_bytes_estimate(), 0, "空库的磁盘字节估算应为 0");
    assert_eq!(s.memory_bytes_estimate(), 0, "空库的常驻估算应为 0");
}

#[test]
fn resident_estimate_is_an_order_of_magnitude_above_disk_bytes() {
    // **核心回归**：v1.7–v1.10 的缺陷是两者**相等**（比值 1.0）。
    // 真实比值为 9.2×（真实语料）～10.2×（合成）。
    // 这里锁"必须显著大于"而非精确倍数 —— 系数是可重新标定的经验值，
    // 但「常驻 ≠ 磁盘字节」这个语义不可回退。
    let d = dir();
    let s = Store::open(d.path()).expect("open");
    for i in 0..30 {
        s.put(&mem(&format!("第{i}回 内容，气从喉咙出来是热的，落进风里变凉。")))
            .unwrap();
    }

    let disk = s.bincode_bytes_estimate();
    let resident = s.memory_bytes_estimate();
    assert!(disk > 0, "非空库的磁盘字节估算不应为 0");

    let ratio = resident as f64 / disk as f64;
    assert!(
        ratio > 5.0,
        "常驻估算必须显著大于磁盘字节（v1.7 的缺陷正是两者相等）：ratio={ratio}"
    );
    assert!(ratio < 20.0, "倍数不应离谱：ratio={ratio}");
}

#[test]
fn resident_estimate_is_exactly_factor_times_disk_bytes() {
    // 精确关系：resident = disk × RESIDENT_OVERHEAD_FACTOR。
    // 若将来调整标定系数，本断言会失败 —— 这是**有意的**：
    // 系数变化应是一次有意识的改动，而不是悄悄漂移。
    let d = dir();
    let s = Store::open(d.path()).expect("open");
    for i in 0..10 {
        s.put(&mem(&format!("第{i}回 测试"))).unwrap();
    }
    assert_eq!(
        s.memory_bytes_estimate(),
        s.bincode_bytes_estimate() * 10,
        "常驻估算应为磁盘字节的 10 倍（系数见 store.rs 的 RESIDENT_OVERHEAD_FACTOR）"
    );
}

#[test]
fn both_estimates_scale_linearly_with_count() {
    let d = dir();
    let s = Store::open(d.path()).expect("open");
    for i in 0..10 {
        s.put(&mem(&format!("第{i}回 填充内容"))).unwrap();
    }
    let (disk1, res1) = (s.bincode_bytes_estimate(), s.memory_bytes_estimate());
    for i in 10..40 {
        s.put(&mem(&format!("第{i}回 填充内容"))).unwrap();
    }
    let (disk4, res4) = (s.bincode_bytes_estimate(), s.memory_bytes_estimate());

    assert!(disk4 > disk1, "磁盘估算应随条数增长");
    assert!(res4 > res1, "常驻估算应随条数增长");
    // 条数 4× → 估算约 4×（采样外推是线性的）
    let dr = disk4 as f64 / disk1 as f64;
    assert!((3.0..5.0).contains(&dr), "4× 条数应带来约 4× 估算，实际 {dr}");
}

#[test]
fn estimate_reflects_actual_text_length() {
    // 证明估算来自实际数据，而不是按条数给的常数
    let d1 = dir();
    let s1 = Store::open(d1.path()).expect("open");
    for _ in 0..5 {
        s1.put(&mem("短")).unwrap();
    }
    let short = s1.memory_bytes_estimate();

    let d2 = dir();
    let s2 = Store::open(d2.path()).expect("open");
    for _ in 0..5 {
        s2.put(&mem(&"长".repeat(200))).unwrap();
    }
    let long = s2.memory_bytes_estimate();

    assert!(
        long > short * 3,
        "同样 5 条，长文本记忆的估算应显著更大：short={short} long={long}"
    );
}

#[test]
fn forgot_memories_are_reflected() {
    // 估算必须跟随实际内容 —— 删除后应下降
    let d = dir();
    let s = Store::open(d.path()).expect("open");
    let mut ids = Vec::new();
    for i in 0..10 {
        let m = mem(&format!("第{i}回 将被删除的内容"));
        ids.push(m.id.to_string());
        s.put(&m).unwrap();
    }
    let before = s.memory_bytes_estimate();
    for id in ids.iter().take(5) {
        assert!(s.forget(id).expect("forget 不应失败"));
    }
    let after = s.memory_bytes_estimate();
    assert!(after < before, "删除一半后估算应下降：before={before} after={after}");
}

#[test]
fn mcp_surface_exposes_both_estimates() {
    // 沿用本仓库既有做法（见 tests/deep_edge_cases.rs）：对源文件做字符串断言，
    // 以锁定接口面。
    let mcp = std::fs::read_to_string(format!("{}/src/mcp.rs", env!("CARGO_MANIFEST_DIR"))).expect("read mcp.rs");
    assert!(mcp.contains("\"memory_bytes_estimate\""), "stats 必须暴露常驻估算");
    assert!(
        mcp.contains("\"bincode_bytes_estimate\""),
        "stats 必须同时暴露磁盘字节口径（否则无法对照）"
    );
    assert!(
        mcp.contains("store.bincode_bytes_estimate()") && mcp.contains("store.memory_bytes_estimate()"),
        "必须真正调用 store 的估算方法，而不是写死数值"
    );
}
