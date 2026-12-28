//! taodb_supersede 契约测试
//!
//! v1.1 契约：supersession 是永久约束层事件（energy_floor=0.7），原记忆保留，
//!             两次召回同时浮出，"让 LLM 自己判断"。
//! v1.2 契约：supersession 是**独立记忆类型**，不进约束层、不参与叙事锚点推导，
//!             时间**继承原记忆**（不再写墙上时钟），失效关系升级为结构化字段
//!             `supersedes`，被取代的记忆在召回中确定性降权。
//!
//! 本文件按 v1.2 契约重写；原 v1.1 行为由 `TAODB_DECAY_LEGACY` 之外的语义变更取代，
//! 变更理由见内部发布决策报告 §1.1 A3 / C3 与 §三 R5 / R6。

use taodb::Store;
use taodb::model::{Event, Memory, MemoryType, PRECISION_NARRATIVE, PRECISION_WALLCLOCK, SpatialCoord, TimeStamp};
use taodb::recall::SUPERSEDED_DISCOUNT;

fn make_memory(text: &str, time_ns: i64, containers: Vec<&str>) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = time_ns;
    m.time.precision = PRECISION_NARRATIVE.into();
    m.space.containers = containers.into_iter().map(|s| s.to_string()).collect();
    m
}

/// 镜像 mcp.rs 的 taodb_supersede 语义（v1.2）
fn build_supersession(original: &Memory, target_id: &str, reason: &str) -> Memory {
    let original_text: String = original
        .events
        .iter()
        .map(|e| e.what.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let mut containers: Vec<String> = vec!["__supersession__".to_string()];
    containers.extend(original.space.containers.iter().cloned());
    Memory {
        id: ulid::Ulid::new(),
        time: original.time.clone(),
        space: SpatialCoord {
            containers,
            topology: original.space.topology.clone(),
            shape: None,
            orientation: None,
            geo: None,
        },
        events: vec![Event {
            time_offset_ns: 0,
            what: format!("[SUPERSEDED {}] {} | REASON: {}", target_id, original_text, reason),
            who: None,
            to: None,
            with: None,
            senses: vec![],
        }],
        bodies: vec![],
        emotion: vec![],
        potential: vec![],
        potential_energy: 0.3,
        energy_floor: 0.3,
        memory_type: MemoryType::Supersession,
        chapter_index: String::new(),
        senses: vec![],
    }
}

#[test]
fn supersede_preserves_original() {
    let dir = tempdir::TempDir::new("taodb-supersede-test").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let original = make_memory("Use HTTP for /api/auth", now, vec!["feature:auth", "decision"]);
    let original_id = original.id.to_string();
    store.put(&original).unwrap();
    assert_eq!(store.count(), 1);

    let sup = build_supersession(&original, &original_id, "Switched to HTTPS — security review");
    let sup_id = sup.id.to_string();
    store.put(&sup).unwrap();
    store.record_supersession(&original_id, &sup_id).unwrap();
    assert_eq!(store.count(), 2);

    // 原记忆原样保留
    let original_after = store.get_by_id(&original_id).expect("original must still exist");
    assert_eq!(original_after.events[0].what, "Use HTTP for /api/auth");
    assert_eq!(original_after.energy_floor, 0.0);

    // supersession 是独立类型 + 结构化失效指向
    let sup_after = store.get_by_id(&sup_id).expect("supersession must exist");
    assert_eq!(sup_after.memory_type, MemoryType::Supersession);
    assert!(sup_after.is_supersession());
    assert_eq!(sup_after.energy_floor, 0.3);
    // v1.2: 失效关系在独立索引表里，不在 Memory 结构上（避免破坏老库反序列化）
    assert_eq!(store.superseded_by(&original_id).as_deref(), Some(sup_id.as_str()));
    assert!(sup_after.events[0].what.contains(&original_id));
    assert!(sup_after.events[0].what.contains("Switched to HTTPS"));
    assert!(sup_after.space.containers.contains(&"__supersession__".to_string()));
    assert!(sup_after.space.containers.contains(&"feature:auth".to_string()));
}

#[test]
fn supersession_inherits_narrative_time() {
    // v1.2 核心修复：supersede 不再写墙上时钟。
    // v1.1 的 Utc::now() + 复制原容器会把该容器的锚点拉到未来
    // （真实语料实测：某 POV 的锚点被拉到第 1001 回，叙事窗口整个失效）。
    let dir = tempdir::TempDir::new("taodb-supersede-time").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let narrative_ns = 1_700_000_000_000_000_000;
    let original = make_memory("第278回 决定", narrative_ns, vec!["人物:刺昂小兵", "第278回_嘴角带笑"]);
    let original_id = original.id.to_string();
    store.put(&original).unwrap();

    let sup = build_supersession(&original, &original_id, "改写");
    store.put(&sup).unwrap();
    store.record_supersession(&original_id, &sup.id.to_string()).unwrap();

    let sup_after = store.get_by_id(&sup.id.to_string()).unwrap();
    assert_eq!(sup_after.time.absolute_ns, narrative_ns, "必须继承叙事时间");
    assert_eq!(sup_after.time.precision, PRECISION_NARRATIVE);
    assert!(!sup_after.anchors_narrative_time(), "supersession 不参与锚点推导");

    // 锚点仍落在叙事时间上，未被墙钟污染
    let anchor = taodb::derive_narrative_anchor(&store, &["人物:刺昂小兵".into()]);
    assert_eq!(anchor, narrative_ns);
}

#[test]
fn supersession_not_in_constraint_layer() {
    let dir = tempdir::TempDir::new("taodb-supersede-layer").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let now = 1_700_000_000_000_000_000;
    let mut real_rule = make_memory("世界规则：铜就是铜", now, vec!["world_rule"]);
    real_rule.energy_floor = 0.7;
    real_rule.potential_energy = 0.7;
    real_rule.memory_type = MemoryType::Constraint;
    store.put(&real_rule).unwrap();

    let original = make_memory("旧规则", now, vec!["decision:db"]);
    let oid = original.id.to_string();
    store.put(&original).unwrap();
    let sup = build_supersession(&original, &oid, "改了");
    let sup_id = sup.id.to_string();
    store.put(&sup).unwrap();
    store.record_supersession(&oid, &sup_id).unwrap();

    let req = taodb::ConstraintRecallRequest {
        min_floor: 0.5,
        top_k: 64,
    };
    let result = taodb::recall_constraints_with_meta(&store, &req);
    assert_eq!(result.total, 1, "只有真实规则算约束层，supersession 不算");
    assert!(!result.memories.iter().any(|m| m.is_supersession()));
    assert!(!result.truncated);
}

#[test]
fn superseded_memory_is_discounted_deterministically() {
    let dir = tempdir::TempDir::new("taodb-supersede-discount").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let now = 1_700_000_000_000_000_000;

    // 两条同容器、同时间的记忆：一条被取代，一条没有
    let mut superseded = make_memory("旧结论：用 HTTP", now, vec!["feature:api", "第10回_x"]);
    superseded.time.absolute_ns = now;
    let mut fresh = make_memory("新结论：用 HTTPS", now, vec!["feature:api", "第10回_x"]);
    fresh.time.absolute_ns = now + 1;
    let sid = superseded.id.to_string();
    store.put(&superseded).unwrap();
    store.put(&fresh).unwrap();
    let sup = build_supersession(&superseded, &sid, "改用 HTTPS");
    let sup_id = sup.id.to_string();
    store.put(&sup).unwrap();
    store.record_supersession(&sid, &sup_id).unwrap();

    let map = store.superseded_map();
    assert!(map.contains_key(&sid));
    assert_eq!(store.superseded_by(&sid).as_deref(), Some(sup_id.as_str()));

    let query = taodb::Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["feature:api".into()],
            ..Default::default()
        },
        body_state: None,
    };
    // v1.21: 默认排除；历史视图（include_superseded=true）保留并折扣
    let w_default = taodb::recall::recall_multidimensional(&store, &query, 10, 30, 0.0, &["地".into()]);
    assert!(
        !w_default.memories.iter().any(|m| m.id.to_string() == sid),
        "默认召回必须排除被取代目标"
    );
    let w = taodb::recall::recall_multidimensional_with_options(
        &store,
        &query,
        10,
        30,
        0.0,
        &["地".into()],
        taodb::Order::Chronological,
        None,
        true,
    );
    let ids: Vec<String> = w.memories.iter().map(|m| m.id.to_string()).collect();
    assert!(
        ids.contains(&sid),
        "include_superseded=true 时被取代的记忆仍在结果集里（保留历史）"
    );

    assert!(w.memories.iter().any(|m| m.id.to_string() == sid));
    let why = w
        .scoring_breakdown
        .iter()
        .find(|s| s.memory_id == sid)
        .map(|s| s.why.clone())
        .unwrap_or_default();
    assert!(why.contains("取代"), "why 字段应说明降权原因，实际: {why}");
    const { assert!(SUPERSEDED_DISCOUNT < 1.0) };
}

#[test]
fn wallclock_memory_does_not_anchor() {
    // v1.1 缺陷：world_doc 导入落墙上时钟后成为全局锚点。
    let dir = tempdir::TempDir::new("taodb-anchor-wallclock").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let narrative_ns = 1_700_000_000_000_000_000;

    let mut story = make_memory("第10回 事件", narrative_ns, vec!["第10回_x", "人物:甲"]);
    story.time.precision = PRECISION_NARRATIVE.into();
    store.put(&story).unwrap();

    let mut doc = Memory::from_text("世界设定文档");
    doc.time.absolute_ns = narrative_ns + 900 * 86_400 * 1_000_000_000;
    doc.time.precision = PRECISION_WALLCLOCK.into();
    doc.space.containers = vec!["world_doc".into(), "人物:甲".into()];
    store.put(&doc).unwrap();

    assert!(!doc.anchors_narrative_time());
    let (anchor, src) = taodb::derive_narrative_anchor_ex(&store, &["人物:甲".into()]);
    assert_eq!(anchor, narrative_ns, "墙上时钟记忆不得参与锚点");
    assert_eq!(src, taodb::AnchorSource::ContainerMatch);
}

#[test]
fn supersession_shares_containers_with_original() {
    let dir = tempdir::TempDir::new("taodb-supersede-shared").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let now = 1_700_000_000_000_000_000;
    let original = make_memory("API: returns 200 on success", now, vec!["feature:api", "第5回_x"]);
    let original_id = original.id.to_string();
    store.put(&original).unwrap();
    let sup = build_supersession(&original, &original_id, "Now returns 200 + envelope");
    let sup_id = sup.id.to_string();
    store.put(&sup).unwrap();
    store.record_supersession(&original_id, &sup_id).unwrap();

    let query = taodb::Query {
        text: "API".to_string(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["feature:api".to_string()],
            ..Default::default()
        },
        body_state: None,
    };
    let window = taodb::recall::recall_multidimensional_with_options(
        &store,
        &query,
        10,
        30,
        0.0,
        &[],
        taodb::Order::Chronological,
        None,
        true,
    );
    let texts: Vec<String> = window.memories.iter().map(|m| m.events[0].what.clone()).collect();
    assert!(texts.iter().any(|t| t.contains("200 on success")));
    assert!(texts.iter().any(|t| t.contains("[SUPERSEDED")));
    // 默认视图两者都不出现
    let default_view = taodb::recall::recall_window(&store, &query, 10);
    assert!(default_view.memories.is_empty(), "默认视图不返回失效历史");
}

#[test]
fn supersede_not_found_returns_none() {
    let dir = tempdir::TempDir::new("taodb-supersede-404").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    assert!(store.get_by_id("01HNONEXISTENT0000000000").is_none());
}
