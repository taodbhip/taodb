//! v1.3 回归锁 — 情绪通道投影（容器 → `emotion` → 衰减强度）
//!
//! v1.1 / v1.2：`potential_energy` 的强度唯一来源是显式 `emotion[].intensity`。
//! 真实用法只写容器（`tj-taodb` 规范里根本没有 `emotional_mark`），于是 594 条记忆
//! 的衰减强度**全部相同** —— 衰减机制"在跑，但没有区分度"。
//!
//! v1.3：`情绪:<标签>` 容器走与 `感官:` / `身体标记:` 相同的投影路径。
//! 容器名给不出数值，用统一默认强度；显式 `emotional_mark` 优先。

use taodb::Store;
use taodb::model::{
    DECAY_BASE_DEFAULT, EMOTION_CONTAINER_PREFIX, EmotionalMark, Memory, PRECISION_NARRATIVE,
    PROJECTED_EMOTION_INTENSITY, decay_intensity, project_structural_containers,
};

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-emotion").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

#[test]
fn emotion_container_projects_to_emotion_field() {
    let mut m = Memory::from_text("第322回 她把空筑放下");
    m.space.containers = vec![format!("{EMOTION_CONTAINER_PREFIX}空")];
    let stats = project_structural_containers(&mut m);
    assert_eq!(stats.emotion, 1);
    assert_eq!(m.emotion.len(), 1);
    assert_eq!(m.emotion[0].label, "空");
    assert!((m.emotion[0].intensity - PROJECTED_EMOTION_INTENSITY).abs() < 1e-6);
}

#[test]
fn explicit_emotional_mark_not_overwritten() {
    let mut m = Memory::from_text("x");
    m.space.containers = vec![format!("{EMOTION_CONTAINER_PREFIX}哑")];
    m.emotion = vec![EmotionalMark {
        time_offset_ns: 0,
        label: "哑".into(),
        intensity: 0.95,
    }];
    let stats = project_structural_containers(&mut m);
    assert_eq!(stats.emotion, 0, "同一标签不重复投影");
    assert_eq!(m.emotion.len(), 1);
    assert!((m.emotion[0].intensity - 0.95).abs() < 1e-6, "显式强度优先");
}

#[test]
fn projection_is_idempotent() {
    let mut m = Memory::from_text("x");
    m.space.containers = vec![
        format!("{EMOTION_CONTAINER_PREFIX}紧"),
        format!("{EMOTION_CONTAINER_PREFIX}紧"),
    ];
    project_structural_containers(&mut m);
    project_structural_containers(&mut m);
    assert_eq!(m.emotion.len(), 1, "重复容器不得产生重复情绪标注");
}

#[test]
fn other_prefixes_do_not_leak_into_emotion() {
    let mut m = Memory::from_text("x");
    m.space.containers = vec!["感官:凉".into(), "身体标记:虎口茧".into(), "人物:桑安歌".into()];
    let stats = project_structural_containers(&mut m);
    assert_eq!(stats.emotion, 0);
    assert!(m.emotion.is_empty());
}

#[test]
fn decay_intensity_gains_real_discrimination() {
    let mut weak = Memory::from_text("weak");
    weak.space.containers = vec![format!("{EMOTION_CONTAINER_PREFIX}淡")];

    let mut strong = Memory::from_text("strong");
    strong.space.containers = vec![format!("{EMOTION_CONTAINER_PREFIX}裂")];
    strong.emotion = vec![EmotionalMark {
        time_offset_ns: 0,
        label: "裂".into(),
        intensity: 0.95,
    }];

    project_structural_containers(&mut weak);
    project_structural_containers(&mut strong);

    let w = decay_intensity(&weak);
    let s = decay_intensity(&strong);
    assert!(s > w, "强度必须有区分度: {s} vs {w}");
    assert!((w - PROJECTED_EMOTION_INTENSITY).abs() < 1e-6);
}

#[test]
fn memory_without_emotion_still_has_base_intensity() {
    let m = Memory::from_text("no emotion");
    assert!((decay_intensity(&m) - DECAY_BASE_DEFAULT).abs() < 1e-6);
}

#[test]
fn backfill_projects_emotion_for_legacy_data() {
    let (s, _d) = store();
    let mut m = Memory::from_text("第10回 旧数据只写了容器");
    m.space.containers = vec![format!("{EMOTION_CONTAINER_PREFIX}哑")];
    s.put(&m).unwrap();
    assert!(s.all()[0].emotion.is_empty());

    let (_processed, _senses, _body, emotion) = s.backfill_structural_projection().unwrap();
    assert_eq!(emotion, 1, "存量数据必须能回填情绪投影");
    assert_eq!(s.all()[0].emotion[0].label, "哑");
}

#[test]
fn decay_gives_different_energies_across_emotions() {
    let (s, _d) = store();
    let base = 1_700_000_000_000_000_000i64;
    let day = 86_400i64 * 1_000_000_000;

    for (i, label, intensity) in [(0i64, "淡", 0.3f32), (1i64, "烈", 0.9f32)] {
        let mut m = Memory::from_text(&format!("第{}回 事件", 10 + i));
        m.time.absolute_ns = base + (9 + i) * day;
        m.time.precision = PRECISION_NARRATIVE.into();
        m.energy_floor = 0.0;
        m.space.containers = vec![format!("{EMOTION_CONTAINER_PREFIX}{label}")];
        project_structural_containers(&mut m);
        m.emotion[0].intensity = intensity;
        s.put(&m).unwrap();
    }

    s.decay_all_narrative(base + 10 * day).unwrap();
    let all = s.all();
    let weak = all
        .iter()
        .find(|m| m.emotion[0].label == "淡")
        .unwrap()
        .potential_energy;
    let strong = all
        .iter()
        .find(|m| m.emotion[0].label == "烈")
        .unwrap()
        .potential_energy;
    assert!(
        strong > weak,
        "同一时间窗内不同情绪强度应产生不同能量: {strong} vs {weak}"
    );
}
