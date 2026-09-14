//! R3 回归锁 — 返回顺序确定性（缺陷 A2）
//!
//! v1.1 缺陷：`recall.rs` 在 boost 之后用 `HashSet<String>` 重建 window，
//! `std::collections::HashSet` 的迭代顺序随进程随机种子变化 —— 实测同库同查询
//! 跑 4 次得 4 种顺序，76 回回放顺序单调性 0/76。
//!
//! 本文件锁定 v1.2 契约：返回按 `(time_ns, ulid)` 排序，方向由 `Order` 决定。
//! 排序键是全序，因此结果与进程无关（这正是不再依赖 HashSet 的直接推论）。

use taodb::Store;
use taodb::model::{Memory, Order, Query, SpatialCoord, TimeStamp};

const DAY: i64 = 86_400 * 1_000_000_000;
const BASE: i64 = 1_700_000_000_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-r3").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

/// 6 条同容器、时间递增的记忆（模拟"第N回"因果链）
fn seed(s: &Store) {
    for n in 1..=6i64 {
        let mut m = Memory::from_text(&format!("CH{n}"));
        m.time.absolute_ns = BASE + (n - 1) * DAY;
        m.space.containers = vec!["feature:auth".into(), format!("第{n}回_x")];
        s.put(&m).unwrap();
    }
}

fn recall(s: &Store, order: Order) -> Vec<String> {
    let q = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["feature:auth".into()],
            ..Default::default()
        },
        body_state: None,
    };
    taodb::recall::recall_multidimensional_ordered(s, &q, 10, 3650, 0.0, &["天".into(), "地".into()], order)
        .memories
        .iter()
        .map(|m| m.events[0].what.clone())
        .collect()
}

#[test]
fn r3_default_order_is_chronological() {
    let (s, _d) = store();
    seed(&s);
    let got = recall(&s, Order::Chronological);
    assert_eq!(
        got,
        vec!["CH1", "CH2", "CH3", "CH4", "CH5", "CH6"],
        "顺序即因果：必须严格时间升序（v1.1 下此处为随机序）"
    );
}

#[test]
fn r3_recent_first_reverses() {
    let (s, _d) = store();
    seed(&s);
    let got = recall(&s, Order::RecentFirst);
    assert_eq!(got, vec!["CH6", "CH5", "CH4", "CH3", "CH2", "CH1"]);
}

#[test]
fn r3_order_is_stable_across_repeated_calls() {
    // v1.1 每次调用顺序都不同（同进程内也可能因 boost 累加而漂移）
    let (s, _d) = store();
    seed(&s);
    let first = recall(&s, Order::Chronological);
    for i in 1..=5 {
        assert_eq!(recall(&s, Order::Chronological), first, "第 {i} 次调用顺序漂移");
    }
}

#[test]
fn r3_order_matches_full_sort_no_hashset_leakage() {
    // 直接断言"结果 == 全序排序"，从而与进程随机种子无关
    let (s, _d) = store();
    seed(&s);
    let mut ids_times: Vec<(i64, String)> = s
        .all()
        .iter()
        .filter(|m| m.space.containers.iter().any(|c| c == "feature:auth"))
        .map(|m| (m.time.absolute_ns, m.id.to_string()))
        .collect();
    ids_times.sort();
    let expect: Vec<String> = ids_times
        .iter()
        .filter_map(|(_, id)| s.get_by_id(id))
        .map(|m| m.events[0].what.clone())
        .collect();
    assert_eq!(recall(&s, Order::Chronological), expect);
}

#[test]
fn r3_same_timestamp_breaks_tie_by_ulid() {
    let (s, _d) = store();
    // 三条完全同时间的记忆
    for t in ["A", "B", "C"] {
        let mut m = Memory::from_text(t);
        m.time.absolute_ns = BASE;
        m.space.containers = vec!["feature:auth".into()];
        s.put(&m).unwrap();
    }
    let a = recall(&s, Order::Chronological);
    assert_eq!(a, recall(&s, Order::Chronological), "同时间戳必须按 ULID 稳定决胜");
    // ULID 单调递增，故插入序即 ULID 序
    assert_eq!(a, vec!["A", "B", "C"]);
}

#[test]
fn r3_space_scope_is_sorted() {
    let (s, _d) = store();
    seed(&s);
    let q = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["feature:auth".into()],
            ..Default::default()
        },
        body_state: None,
    };
    let w = taodb::recall::recall_multidimensional(&s, &q, 3, 3650, 0.0, &["地".into()]);
    let scope = w.space_scope.expect("space_scope");
    let mut sorted = scope.clone();
    sorted.sort();
    assert_eq!(scope, sorted, "space_scope 必须是确定序（v1.1 为 HashSet 迭代序）");
}
