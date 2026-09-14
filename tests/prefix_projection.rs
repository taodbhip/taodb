//! R2 回归锁 — 结构化容器前缀投影（缺陷 C2）
//!
//! v1.1 缺陷：引擎有两套并行的感官/身体机制，互不相通。
//! 权威用法只写 `感官:` / `身体标记:` 容器，于是
//! `sense_index` 永远为空 → `taodb_recall_sensory` 恒返回 0、
//! `人` 维度恒 0 命中、衰减强度恒 0。
//!
//! 本文件锁定 v1.2 契约：写入时把结构前缀容器复制到对应字段（纯字符串，零判断）。

use taodb::Store;
use taodb::model::{
    BODY_CONTAINER_PREFIX, Memory, SENSE_CONTAINER_PREFIX, SensoryRecallRequest, project_structural_containers,
};

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-r2").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

#[test]
fn r2_sense_container_projects_to_senses_field() {
    let mut m = Memory::from_text("第321回 桑安歌的身体：喉咙五层疤独自承音");
    m.space.containers = vec![
        "第321回_用嗓子唱".into(),
        format!("{SENSE_CONTAINER_PREFIX}凉"),
        format!("{SENSE_CONTAINER_PREFIX}颤"),
    ];
    let stats = project_structural_containers(&mut m);
    assert_eq!(stats.senses, 2);
    assert_eq!(stats.body, 0);
    let impressions: Vec<&str> = m.senses.iter().map(|s| s.impression.as_str()).collect();
    assert!(impressions.contains(&"凉"));
    assert!(impressions.contains(&"颤"));
}

#[test]
fn r2_body_container_projects_to_body_state() {
    let mut m = Memory::from_text("第321回 身体");
    m.space.containers = vec![
        format!("{BODY_CONTAINER_PREFIX}虎口茧"),
        format!("{BODY_CONTAINER_PREFIX}喉咙五层疤"),
    ];
    let stats = project_structural_containers(&mut m);
    assert_eq!(stats.body, 2);
    assert_eq!(m.bodies.len(), 1);
    assert_eq!(m.bodies[0].sensations.len(), 2);
    assert!(m.bodies[0].sensations.contains(&"虎口茧".to_string()));
}

#[test]
fn r2_explicit_fields_win_over_projection() {
    let mut m = Memory::from_text("test");
    m.space.containers = vec![format!("{SENSE_CONTAINER_PREFIX}凉")];
    m.senses = vec![taodb::model::SenseAnchor {
        kind: "显式".into(),
        impression: "凉".into(),
        intensity: 0.9,
        source: None,
    }];
    let stats = project_structural_containers(&mut m);
    assert_eq!(stats.senses, 0, "同值不重复投影");
    assert_eq!(m.senses.len(), 1);
    assert_eq!(m.senses[0].intensity, 0.9, "显式值不得被覆盖");
}

#[test]
fn r2_existing_body_state_is_preserved() {
    let mut m = Memory::from_text("test");
    m.space.containers = vec![format!("{BODY_CONTAINER_PREFIX}虎口茧")];
    m.bodies = vec![taodb::model::BodyState {
        time_offset_ns: 0,
        posture: Some("蹲".into()),
        sensations: vec!["掌根发麻".into()],
        actions: vec![],
    }];
    project_structural_containers(&mut m);
    assert_eq!(m.bodies.len(), 1, "不得新建第二个 BodyState");
    assert_eq!(m.bodies[0].posture.as_deref(), Some("蹲"), "显式 posture 保留");
    assert!(m.bodies[0].sensations.contains(&"掌根发麻".to_string()));
    assert!(m.bodies[0].sensations.contains(&"虎口茧".to_string()));
}

#[test]
fn r2_only_whitelisted_prefixes_are_projected() {
    let mut m = Memory::from_text("test");
    m.space.containers = vec![
        "人物:桑安歌".into(),
        "场景:乌江".into(),
        "感官词:凉".into(), // 近似但不是白名单前缀
        "身体:手".into(),
        format!("{SENSE_CONTAINER_PREFIX}"),
        format!("{BODY_CONTAINER_PREFIX}  "),
    ];
    let stats = project_structural_containers(&mut m);
    assert_eq!(stats.total(), 0, "非白名单前缀与空值不得投影");
    assert!(m.senses.is_empty());
    assert!(m.bodies.is_empty());
}

#[test]
fn r2_projection_activates_sensory_recall_end_to_end() {
    // 这是这条修复的真正目的：容器写入 → recall_sensory 能召回
    let (s, _d) = store();
    let mut m = Memory::from_text("第321回 桑安歌：气从喉咙出来是热的，落进江风里变凉");
    m.space.containers = vec![
        "人物:桑安歌".into(),
        format!("{SENSE_CONTAINER_PREFIX}凉"),
        format!("{SENSE_CONTAINER_PREFIX}颤"),
    ];
    project_structural_containers(&mut m);
    s.put(&m).unwrap();

    let hits = taodb::recall::recall_sensory(
        &s,
        &SensoryRecallRequest {
            senses: vec!["凉".into()],
            top_k: 10,
            narrative_span_days: 0,
        },
    );
    assert_eq!(hits.len(), 1, "投影后 recall_sensory 必须能召回（v1.1 下为 0）");
    assert_eq!(hits[0].id, m.id);
}
