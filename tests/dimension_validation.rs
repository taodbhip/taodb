//! v1.12 回归锁 — `dimensions` 参数的边界与可见性
//!
//! 缺陷来源：第325回通鉴世界实跑（`TJworld/第325回实跑记录与v1.11验证_2026-09-15.md` §五-7）。
//!
//! **当时的定性「物维从未实现」是错的。** `recall.rs` 里有完整的物维 hits 生成，
//! 实测 `dimensions=["物"] + containers=["物件:筑"]` 产生 63 hits。误判的原因是把
//! "权重表里没有 `dim("物")`" 当成了"物维不存在"，没有去验证 hits 生成路径。
//!
//! 真正成立的问题是另外两个：
//!
//!   ① **未识别的维度值完全静默**：`dimensions=["foo"]` → 零候选，
//!      响应里没有任何线索说明为什么是空的。
//!      → 现在回报 `RecallWindow.unknown_dimensions`，MCP 层另加 `warning` 字段。
//!
//!   ② **「物」是召回维度，不是权重维度**：`dim()` 在 hits 生成里有 5 个
//!      （天/地/道/人/物），在五维权重区里只有 4 个。于是传 `["物"]` 会让
//!      **其余四个维度全部落到默认权重**（时间 3.0 → 1.0），与"激活物维"的直觉相反。
//!      → 现在 `recall_paths` 会提示一次。
//!
//! 本文件同时把「物维已实现」钉成断言，防止再次误判。

use taodb::Store;
use taodb::model::{Memory, Order, Query, RecallWindow, SpatialCoord, TimeStamp};

const DAY: i64 = 86_400 * 1_000_000_000;
const BASE: i64 = 1_700_000_000_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-dim").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

/// A = 物件记忆（含 `物件:筑`）· C = 纯人物记忆（无 `物件:` 前缀）
fn seed(s: &Store) -> String {
    let mut a = Memory::from_text("A 物件记忆");
    a.time.absolute_ns = BASE;
    a.space.containers = vec!["物件:筑".into(), "人物:甲".into()];
    let a_id = a.id.to_string();
    s.put(&a).unwrap();

    let mut c = Memory::from_text("C 人物记忆");
    c.time.absolute_ns = BASE + 2 * DAY;
    c.space.containers = vec!["人物:甲".into()];
    s.put(&c).unwrap();

    a_id
}

fn run(s: &Store, dims: &[&str], containers: &[&str]) -> RecallWindow {
    let q = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: containers.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        },
        body_state: None,
    };
    let dims: Vec<String> = dims.iter().map(|d| d.to_string()).collect();
    taodb::recall::recall_multidimensional_ordered(s, &q, 10, 3650, 0.0, &dims, Order::Chronological)
}

// ── ① 未识别维度的可见性 ────────────────────────────────────────────────

#[test]
fn dim01_known_dimensions_report_nothing_unknown() {
    let (s, _d) = store();
    seed(&s);
    let w = run(&s, &["天", "地", "道", "人", "物"], &["人物:甲"]);
    assert!(
        w.unknown_dimensions.is_empty(),
        "五个合法维度都不该被报为未知，实际: {:?}",
        w.unknown_dimensions
    );
}

#[test]
fn dim02_empty_dimensions_report_nothing_unknown() {
    let (s, _d) = store();
    seed(&s);
    let w = run(&s, &[], &["人物:甲"]);
    assert!(
        w.unknown_dimensions.is_empty(),
        "不传 dimensions（空 = 全部）不该报未知，实际: {:?}",
        w.unknown_dimensions
    );
}

#[test]
fn dim03_unknown_dimensions_are_reported_sorted_and_deduped() {
    let (s, _d) = store();
    seed(&s);
    let w = run(&s, &["天", "foo", "TYPO", "foo"], &["人物:甲"]);
    assert_eq!(
        w.unknown_dimensions,
        vec!["TYPO".to_string(), "foo".to_string()],
        "未知维度必须被回报，且排序去重（v1.11 下此处为空 —— 完全静默）"
    );
}

#[test]
fn dim04_all_unknown_dimensions_yield_empty_but_explain_why() {
    let (s, _d) = store();
    seed(&s);
    let w = run(&s, &["foo"], &["人物:甲"]);
    assert!(w.memories.is_empty(), "未知维度不产生任何候选");
    assert_eq!(w.unknown_dimensions, vec!["foo".to_string()]);
    assert!(
        w.recall_paths.iter().any(|p| p.contains("未识别的维度")),
        "空结果必须在 recall_paths 里说明原因，实际: {:?}",
        w.recall_paths
    );
}

// ── ② 物维已实现（防止再次误判成"未实现"） ─────────────────────────────

#[test]
fn dim05_object_dimension_is_implemented_and_expands_candidates() {
    let (s, _d) = store();
    seed(&s);
    let w = run(&s, &["物"], &["物件:筑"]);
    assert!(
        !w.memories.is_empty(),
        "物维必须能从 `物件:` 容器展开候选（v1.12 前的误判正是「物维未实现」）。\
         recall_paths: {:?}",
        w.recall_paths
    );
    assert!(
        w.recall_paths.iter().any(|p| p.contains("物:")),
        "recall_paths 必须记录物维展开路径，实际: {:?}",
        w.recall_paths
    );
}

#[test]
fn dim06_object_dimension_needs_object_containers() {
    let (s, _d) = store();
    seed(&s);
    let w = run(&s, &["物"], &["人物:甲"]);
    assert!(
        w.memories.is_empty(),
        "物维的前提是 context 里有 `物件:` 前缀容器；只给 `人物:` 时零候选是**正确行为**"
    );
    assert!(
        w.unknown_dimensions.is_empty(),
        "「物」是合法维度，零候选不该被报成未知，实际: {:?}",
        w.unknown_dimensions
    );
}

// ── ③ 「物」无权重位：传物会让其余维度落回默认权重 ──────────────────────

#[test]
fn dim07_object_dimension_has_no_scoring_weight() {
    let (s, _d) = store();
    let a_id = seed(&s);

    // v1.21 固定权重：dimensions 只控制候选展开，不再改变打分权重。
    // 只激活「物」→ 时间权重仍为 3.0（锚点即 A 自己，dt=0）
    let solo = run(&s, &["物"], &["物件:筑"]);
    let st = solo
        .scoring_breakdown
        .iter()
        .find(|b| b.memory_id == a_id)
        .expect("A 记忆应被物维召回到");
    assert!(
        (st.narrative_proximity - 3.0).abs() < 1e-3,
        "v1.21 固定权重：只传「物」时时间权重仍为 3.0，实际 {:.4}",
        st.narrative_proximity
    );

    // 显式激活「天」→ 同样 w_time = 3.0（不再降权）
    let with_tian = run(&s, &["天", "地", "道", "人", "物"], &["物件:筑"]);
    let st2 = with_tian
        .scoring_breakdown
        .iter()
        .find(|b| b.memory_id == a_id)
        .expect("A 记忆应被召回");
    assert!(
        (st2.narrative_proximity - 3.0).abs() < 1e-3,
        "显式激活「天」时时间权重应为 3.0，实际 {:.4}",
        st2.narrative_proximity
    );

    assert!(
        (st2.narrative_proximity - st.narrative_proximity).abs() < 1e-6,
        "v1.21：dimensions 只控制候选展开，不再让未列出的维度降权"
    );
}

#[test]
fn dim08_passing_object_dimension_adds_a_hint_to_recall_paths() {
    let (s, _d) = store();
    seed(&s);
    let w = run(&s, &["物"], &["物件:筑"]);
    assert!(
        w.recall_paths.iter().any(|p| p.contains("只参与候选展开")),
        "传「物」时应提示『它不打分』，实际: {:?}",
        w.recall_paths
    );
}
