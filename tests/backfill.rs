//! v1.2 回填回归锁 —— 存量数据的结构化容器投影
//!
//! R2 的投影只在**写入**时生效。真实语料（通鉴世界 589 条）里已有 163 个 `感官:`
//! 容器与 221 个 `身体标记:` 容器，但它们从未经过投影 —— 于是 `recall_sensory`
//! 恒返回 0、`人` 维度恒 0 命中。
//!
//! `taodb reindex` / `Store::backfill_structural_projection` 负责把存量数据补齐。
//! 本文件锁定该路径，并确认它不破坏既有字段。

use taodb::Store;
use taodb::model::{BODY_CONTAINER_PREFIX, EmotionalMark, Memory, SENSE_CONTAINER_PREFIX, SensoryRecallRequest};

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-backfill").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

/// 模拟 v1.1 写法：只写容器，不写 senses / body_state
fn legacy_mem(text: &str, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(text);
    m.space.containers = containers.iter().map(|s| s.to_string()).collect();
    m
}

#[test]
fn backfill_projects_legacy_containers() {
    let (s, _d) = store();
    s.put(&legacy_mem(
        "第321回 桑安歌：气从喉咙出来是热的，落进江风里变凉",
        &[
            "人物:桑安歌",
            &format!("{SENSE_CONTAINER_PREFIX}凉"),
            &format!("{SENSE_CONTAINER_PREFIX}颤"),
            &format!("{BODY_CONTAINER_PREFIX}喉咙五层疤"),
        ],
    ))
    .unwrap();

    // 回填前：字段为空，recall_sensory 返回 0
    assert!(s.all()[0].senses.is_empty());
    assert!(
        taodb::recall::recall_sensory(
            &s,
            &SensoryRecallRequest {
                senses: vec!["凉".into()],
                top_k: 10,
                narrative_span_days: 0
            }
        )
        .is_empty()
    );

    let (processed, senses, body, _emotion) = s.backfill_structural_projection().unwrap();
    assert_eq!(processed, 1);
    assert_eq!(senses, 2);
    assert_eq!(body, 1);

    let m = &s.all()[0];
    assert_eq!(m.senses.len(), 2);
    assert_eq!(m.bodies[0].sensations, vec!["喉咙五层疤".to_string()]);

    // 回填后：感官索引生效
    let hits = taodb::recall::recall_sensory(
        &s,
        &SensoryRecallRequest {
            senses: vec!["凉".into()],
            top_k: 10,
            narrative_span_days: 0,
        },
    );
    assert_eq!(hits.len(), 1, "回填后 recall_sensory 必须能召回存量记忆");
}

#[test]
fn backfill_is_idempotent_and_preserves_explicit_fields() {
    let (s, _d) = store();
    let mut m = legacy_mem(
        "第10回 已显式标注",
        &[
            &format!("{SENSE_CONTAINER_PREFIX}凉"),
            &format!("{BODY_CONTAINER_PREFIX}虎口茧"),
        ],
    );
    m.senses = vec![taodb::model::SenseAnchor {
        kind: "显式".into(),
        impression: "凉".into(),
        intensity: 0.95,
        source: None,
    }];
    m.emotion = vec![EmotionalMark {
        time_offset_ns: 0,
        label: "哑".into(),
        intensity: 0.8,
    }];
    s.put(&m).unwrap();

    let (_, senses1, body1, _) = s.backfill_structural_projection().unwrap();
    assert_eq!(senses1, 0, "同值不重复投影");
    assert_eq!(body1, 1);
    // 再跑一次不应有任何新增
    let (_, senses2, body2, _) = s.backfill_structural_projection().unwrap();
    assert_eq!((senses2, body2), (0, 0), "回填必须幂等");

    let after = &s.all()[0];
    assert_eq!(after.senses.len(), 1);
    assert_eq!(after.senses[0].intensity, 0.95, "显式强度不得被覆盖");
    assert_eq!(after.emotion[0].intensity, 0.8, "情绪标注不受影响");
}

#[test]
fn backfill_leaves_memories_without_prefixes_untouched() {
    let (s, _d) = store();
    s.put(&legacy_mem("第5回 普通叙事", &["chapter", "卷三", "人物:甲"]))
        .unwrap();
    let before = s.all()[0].clone();
    let (processed, senses, body, _emotion) = s.backfill_structural_projection().unwrap();
    assert_eq!(processed, 1);
    assert_eq!((senses, body), (0, 0));

    let after = &s.all()[0];
    assert_eq!(after.id, before.id);
    assert_eq!(after.senses.len(), before.senses.len());
    assert_eq!(after.bodies.len(), before.bodies.len());
    assert_eq!(after.space.containers, before.space.containers);
    assert_eq!(after.time.absolute_ns, before.time.absolute_ns);
}
