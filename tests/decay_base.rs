//! R4 回归锁 — 衰减强度兜底（缺陷 B1）
//!
//! v1.1 缺陷：`potential_energy` 的强度来源**只有** `emotion[].intensity`。
//! 为空则公式恒等于 0 → `pe = max(0, energy_floor) = energy_floor`，
//! 且**零告警** —— 记忆衰减静默失效（真实语料：584 条全部 pe ≡ ef，emotion 填充率 0.0%）。
//!
//! 本文件锁定 v1.2 契约：缺失情绪时使用 `DECAY_BASE_DEFAULT`；floor 仍优先。

use taodb::Store;
use taodb::model::{
    DECAY_BASE_DEFAULT, EmotionalMark, Memory, PRECISION_NARRATIVE, decay_intensity, potential_energy_narrative,
};

const DAY: i64 = 86_400 * 1_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-r4").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn narrative_mem(text: &str, chapter: i64) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = 1_700_000_000_000_000_000 + (chapter - 1) * DAY;
    m.time.precision = PRECISION_NARRATIVE.into();
    m.space.containers = vec!["chapter".into(), format!("第{chapter}回_x")];
    m
}

#[test]
fn r4_decay_intensity_falls_back_when_no_emotion() {
    let m = Memory::from_text("普通记忆，没有情绪标注");
    assert!(m.emotion.is_empty());
    assert_eq!(
        decay_intensity(&m),
        DECAY_BASE_DEFAULT,
        "v1.1 下这里返回 0.0，导致衰减公式恒等于 0"
    );
}

#[test]
fn r4_decay_intensity_prefers_emotion() {
    let mut m = Memory::from_text("x");
    m.emotion = vec![
        EmotionalMark {
            time_offset_ns: 0,
            label: "哑".into(),
            intensity: 0.35,
        },
        EmotionalMark {
            time_offset_ns: 0,
            label: "空".into(),
            intensity: 0.85,
        },
    ];
    assert_eq!(decay_intensity(&m), 0.85, "取最大强度");
}

#[test]
fn r4_decay_produces_nonzero_energy() {
    // v1.1：ef=0.0 的记忆衰减后 pe 仍为 0.0000（真实语料实测）
    let anchor = 1_700_000_000_000_000_000 + 10 * DAY;
    let m = narrative_mem("第5回 事件", 5);
    let pe = potential_energy_narrative(anchor, m.time.absolute_ns, decay_intensity(&m), 1.0);
    assert!(pe > 0.0, "衰减必须产出非零能量，实际 {pe}");
    // 同锚点时 decay 系数为 1，pe 应等于兜底强度
    let same = potential_energy_narrative(anchor, anchor, decay_intensity(&m), 1.0);
    assert!((same - DECAY_BASE_DEFAULT).abs() < 1e-6);
}

#[test]
fn r4_energy_floor_still_wins() {
    // floor 是 LLM 的显式声明，优先级高于兜底
    let anchor = 1_700_000_000_000_000_000 + 3650 * DAY;
    let mut m = narrative_mem("很久以前的第1回", 1);
    m.energy_floor = 0.7;
    m.potential_energy = 0.7;
    taodb::model::decay_narrative(&mut m, anchor);
    assert!(
        m.potential_energy >= 0.7 - 1e-6,
        "floor=0.7 必须保护，实际 {}",
        m.potential_energy
    );
}

#[test]
fn r4_store_decay_activates_energy_model() {
    let (s, _d) = store();
    let anchor = 1_700_000_000_000_000_000 + 10 * DAY;
    // ef=0.0 的叙事记忆（v1.1 下衰减后 pe 恒为 0）
    s.put(&narrative_mem("第5回 a", 5)).unwrap();
    s.put(&narrative_mem("第6回 b", 6)).unwrap();
    // ef=0.3 半永久
    let mut half = narrative_mem("第7回 身体通道", 7);
    half.energy_floor = 0.3;
    half.potential_energy = 0.3;
    s.put(&half).unwrap();

    s.decay_all_narrative(anchor).unwrap();

    let all = s.all();
    let zero_floor: Vec<f32> = all
        .iter()
        .filter(|m| m.energy_floor == 0.0)
        .map(|m| m.potential_energy)
        .collect();
    assert!(
        zero_floor.iter().all(|&p| p > 0.0),
        "ef=0.0 的记忆必须获得非零能量（v1.1 实测全为 0）：{zero_floor:?}"
    );
    let half_after = all.iter().find(|m| m.energy_floor == 0.3).unwrap();
    assert!(
        half_after.potential_energy >= 0.3 - 1e-6,
        "floor 是下界：不得低于 0.3，实际 {}",
        half_after.potential_energy
    );
}

#[test]
fn r4_floor_clamps_when_decay_falls_below_it() {
    // floor 的作用是"最低不低于"：很远的记忆自然衰减到低于 floor 时被抬回 floor
    let (s, _d) = store();
    let anchor = 1_700_000_000_000_000_000 + 2000 * DAY;
    let mut old = narrative_mem("第1回 很久以前", 1);
    old.energy_floor = 0.3;
    old.potential_energy = 0.3;
    s.put(&old).unwrap();
    s.decay_all_narrative(anchor).unwrap();

    let after = s.all().into_iter().find(|m| m.energy_floor == 0.3).unwrap();
    assert!(
        (after.potential_energy - 0.3).abs() < 1e-6,
        "自然衰减低于 floor 时必须回到 0.3，实际 {}",
        after.potential_energy
    );
}
