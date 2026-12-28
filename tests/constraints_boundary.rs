//! R6 回归锁 — 约束层边界与截断可见性（缺陷 A3 / C3）
//!
//! v1.1 缺陷：
//!   A3 `ConstraintRecallRequest.top_k` 默认 50，真实语料 54 条约束被**静默**丢 4 条
//!   C3 supersession 的 energy_floor=0.7 使它进入约束层，与真实世界规则争抢名额；
//!      且失效关系只写成文本 `[SUPERSEDED id]`，召回处理是 "let the LLM judge"
//!
//! 本文件锁定 v1.2 契约：截断可见、supersession 不入约束层、失效关系结构化 + 确定性降权。

use taodb::Store;
use taodb::model::{Memory, MemoryType, Query, SpatialCoord, TimeStamp};

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-r6").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn constraint(text: &str, floor: f32) -> Memory {
    let mut m = Memory::from_text(text);
    m.energy_floor = floor;
    m.potential_energy = floor;
    m.memory_type = MemoryType::Constraint;
    m.space.containers = vec!["world_rule".into()];
    m
}

fn make_supersession(original: &Memory, reason: &str) -> Memory {
    let mut m = Memory::from_text(&format!("[SUPERSEDED {}] {}", original.id, reason));
    m.time = original.time.clone();
    m.energy_floor = 0.3;
    m.potential_energy = 0.3;
    m.memory_type = MemoryType::Supersession;
    m.space.containers = vec!["__supersession__".into()];
    m.space.containers.extend(original.space.containers.iter().cloned());
    m
}

#[test]
fn r6_truncation_is_reported_not_silent() {
    let (s, _d) = store();
    for i in 0..7 {
        s.put(&constraint(&format!("规则{i}"), 0.7)).unwrap();
    }
    let req = taodb::ConstraintRecallRequest {
        min_floor: 0.5,
        top_k: 5,
    };
    let r = taodb::recall_constraints_with_meta(&s, &req);
    assert_eq!(r.memories.len(), 5);
    assert_eq!(r.total, 7);
    assert!(r.truncated, "v1.1 下截断是静默的，调用方无从得知");
    assert_eq!(r.top_k, 5);
}

#[test]
fn r6_no_truncation_when_within_limit() {
    let (s, _d) = store();
    for i in 0..3 {
        s.put(&constraint(&format!("规则{i}"), 0.7)).unwrap();
    }
    let r = taodb::recall_constraints_with_meta(
        &s,
        &taodb::ConstraintRecallRequest {
            min_floor: 0.5,
            top_k: 64,
        },
    );
    assert_eq!(r.total, 3);
    assert!(!r.truncated);
}

#[test]
fn r6_default_top_k_covers_real_corpus() {
    // 真实语料 54 条约束，v1.1 默认 50 会丢 4 条
    assert!(taodb::ConstraintRecallRequest::default().top_k >= 54);
}

#[test]
fn r6_supersession_excluded_from_constraint_layer() {
    let (s, _d) = store();
    s.put(&constraint("真实世界规则", 0.7)).unwrap();
    let target = Memory::from_text("旧决策");
    let target_id = target.id.to_string();
    s.put(&target).unwrap();
    let sup = make_supersession(&target, "改了");
    let sup_id = sup.id.to_string();
    s.put(&sup).unwrap();
    s.record_supersession(&target_id, &sup_id).unwrap();

    let r = taodb::recall_constraints_with_meta(
        &s,
        &taodb::ConstraintRecallRequest {
            min_floor: 0.5,
            top_k: 64,
        },
    );
    assert_eq!(r.total, 1, "只有真实规则是约束层");
    assert!(!r.memories.iter().any(|m| m.is_supersession()));
    assert!(r.memories[0].events[0].what.contains("真实世界规则"));
}

#[test]
fn r6_invalidation_is_structured_and_discounts_target() {
    let (s, _d) = store();
    let mut old = Memory::from_text("旧结论：用 HTTP");
    old.space.containers = vec!["feature:api".into(), "第10回_x".into()];
    let oid = old.id.to_string();
    s.put(&old).unwrap();
    let sup = make_supersession(&old, "改用 HTTPS");
    let sid = sup.id.to_string();
    s.put(&sup).unwrap();
    s.record_supersession(&oid, &sid).unwrap();

    // 结构化索引可查（v1.1 只能从文本里正则抠 id）
    assert_eq!(s.superseded_by(&oid).as_deref(), Some(sid.as_str()));
    let map = s.superseded_map();
    assert_eq!(map.get(&oid).map(String::as_str), Some(sid.as_str()));

    // 召回时确定性降权并在 why 里说明
    let q = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["feature:api".into()],
            ..Default::default()
        },
        body_state: None,
    };
    // v1.21: 默认排除被取代目标与 supersession 记录
    let w_default = taodb::recall::recall_multidimensional(&s, &q, 10, 30, 0.0, &["地".into()]);
    assert!(
        !w_default.memories.iter().any(|m| m.id.to_string() == oid),
        "v1.21 默认召回必须排除被取代目标"
    );
    // include_superseded=true 返回历史视图：目标仍带确定性折扣，why 说明降权
    let w = taodb::recall::recall_multidimensional_with_options(
        &s,
        &q,
        10,
        30,
        0.0,
        &["地".into()],
        taodb::Order::Chronological,
        None,
        true,
    );
    let why = w
        .scoring_breakdown
        .iter()
        .find(|x| x.memory_id == oid)
        .map(|x| x.why.clone())
        .unwrap_or_default();
    assert!(why.contains("取代"), "why 应说明降权，实际: {why}");
}

#[test]
fn r6_forget_cleans_invalidation_index() {
    let (s, _d) = store();
    let old = Memory::from_text("旧");
    let oid = old.id.to_string();
    s.put(&old).unwrap();
    let sup = make_supersession(&old, "改");
    let sid = sup.id.to_string();
    s.put(&sup).unwrap();
    s.record_supersession(&oid, &sid).unwrap();
    assert!(s.superseded_by(&oid).is_some());

    assert!(s.forget(&sid).expect("forget 不应失败"));
    assert!(s.superseded_by(&oid).is_none(), "删除 supersession 后索引必须清理");
}
