//! v1.3 回归锁 — 调用方手写 JSON 的容错
//!
//! `taodb_memorize` 的 `body_state` / `emotional_mark` / `potential_field` / `topology`
//! 是**调用方手写的 JSON 字符串**。此前这些结构的所有字段都是必填，而没人会写
//! `time_offset_ns` / `actions` 这类内部字段 —— `serde_json::from_str` 失败后，
//! 调用点用 `if let Ok(..)` **静默跳过**，字段永远是空的。
//!
//! 这解释了真实语料里 `emotional_mark` 0/594、`body_state` 0/589 的另一半原因：
//! 不只是"没写"，也是"写了也不生效"。

use taodb::model::{BodyState, EmotionalMark, PotentialField, TopoRel};

#[test]
fn emotional_mark_accepts_label_and_intensity_only() {
    let m: EmotionalMark = serde_json::from_str(r#"{"label":"重","intensity":0.85}"#).unwrap();
    assert_eq!(m.label, "重");
    assert!((m.intensity - 0.85).abs() < 1e-6);
    assert_eq!(m.time_offset_ns, 0, "缺失的内部字段应落 Default");
}

#[test]
fn emotional_mark_accepts_label_only() {
    let m: EmotionalMark = serde_json::from_str(r#"{"label":"空"}"#).unwrap();
    assert_eq!(m.label, "空");
    assert_eq!(m.intensity, 0.0);
}

#[test]
fn body_state_accepts_sensations_only() {
    let b: BodyState = serde_json::from_str(r#"{"sensations":["喉咙干","手按膝盖"]}"#).unwrap();
    assert_eq!(b.sensations.len(), 2);
    assert!(b.actions.is_empty());
    assert!(b.posture.is_none());
}

#[test]
fn potential_field_accepts_strength_only() {
    let p: PotentialField = serde_json::from_str(r#"{"strength":0.7}"#).unwrap();
    assert!((p.strength - 0.7).abs() < 1e-6);
    assert_eq!(p.direction, [0.0, 0.0, 0.0]);
}

#[test]
fn topology_accepts_partial_entries() {
    let t: Vec<TopoRel> = serde_json::from_str(r#"[{"target":"石头上"}]"#).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].target, "石头上");
    assert!(t[0].direction.is_empty());
}

#[test]
fn empty_object_parses_to_defaults() {
    // 最宽松的容错：`{}` 不应失败
    assert!(serde_json::from_str::<EmotionalMark>("{}").is_ok());
    assert!(serde_json::from_str::<BodyState>("{}").is_ok());
    assert!(serde_json::from_str::<PotentialField>("{}").is_ok());
}
