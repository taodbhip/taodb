//! R5 回归锁 — 时间来源标记与锚点纯净性（缺陷 B2）
//!
//! v1.1 缺陷：`derive_narrative_anchor` 取全库 `max(absolute_ns)`。
//! `taodb_supersede` 写 `Utc::now()` 并复制原容器 → 该容器锚点被拉到未来
//! （真实语料：`人物:刺昂小兵` 锚点 = 第 1001 回，实际最晚 317 回）。
//! 更隐蔽的是世界文档导入：`BASE` 恰是 2023-11-14，真实日期会**伪装成合理的章回号**。
//!
//! 本文件锁定 v1.2 契约：锚点只认叙事来源记忆，并报告来源。

use taodb::AnchorSource;
use taodb::Store;
use taodb::model::{Memory, PRECISION_NARRATIVE, PRECISION_WALLCLOCK};

const DAY: i64 = 86_400 * 1_000_000_000;
const BASE: i64 = 1_700_000_000_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-r5").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn story(text: &str, chapter: i64, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = BASE + (chapter - 1) * DAY;
    m.time.precision = PRECISION_NARRATIVE.into();
    m.space.containers = containers.iter().map(|s| s.to_string()).collect();
    m
}

fn wallclock_doc(text: &str, ns: i64, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = ns;
    m.time.precision = PRECISION_WALLCLOCK.into();
    m.space.containers = containers.iter().map(|s| s.to_string()).collect();
    m
}

#[test]
fn r5_container_match_uses_latest_narrative_memory() {
    let (s, _d) = store();
    s.put(&story("第10回", 10, &["人物:甲"])).unwrap();
    s.put(&story("第20回", 20, &["人物:甲"])).unwrap();
    s.put(&story("第15回", 15, &["人物:乙"])).unwrap();

    let (ns, src) = taodb::derive_narrative_anchor_ex(&s, &["人物:甲".into()]);
    assert_eq!(ns, BASE + 19 * DAY);
    assert_eq!(src, AnchorSource::ContainerMatch);
}

#[test]
fn r5_wallclock_memory_is_excluded() {
    let (s, _d) = store();
    s.put(&story("第20回", 20, &["人物:甲"])).unwrap();
    // 真实语料里的情形：世界设定导入落墙上时钟，且带 人物:* 容器
    s.put(&wallclock_doc(
        "世界设定文档",
        BASE + 900 * DAY,
        &["world_doc", "人物:甲"],
    ))
    .unwrap();

    let (ns, _) = taodb::derive_narrative_anchor_ex(&s, &["人物:甲".into()]);
    assert_eq!(ns, BASE + 19 * DAY, "墙上时钟记忆不得抬高锚点");
}

#[test]
fn r5_constraint_without_chapter_marker_is_excluded() {
    // 感知框架类约束：无 `第N回` 标记 → 不定义叙事位置
    let (s, _d) = store();
    s.put(&story("第20回", 20, &["人物:甲"])).unwrap();
    let mut pf = Memory::from_text("甲感知世界的方式：触觉");
    pf.time.absolute_ns = BASE + 973 * DAY; // 伪装成"第974回"
    pf.time.precision = PRECISION_NARRATIVE.into();
    pf.space.containers = vec!["world_rule".into(), "人物:甲".into(), "感知框架".into()];
    pf.energy_floor = 0.7;
    pf.memory_type = taodb::model::MemoryType::Constraint;
    s.put(&pf).unwrap();

    let (ns, _) = taodb::derive_narrative_anchor_ex(&s, &["人物:甲".into()]);
    assert_eq!(ns, BASE + 19 * DAY, "无叙事位置标记的约束层不得定义位置");
    assert!(!pf.anchors_narrative_time());
}

#[test]
fn r5_constraint_with_chapter_marker_still_counts() {
    // 反例：带 `第187回` 的约束记忆**应当**参与
    let (s, _d) = store();
    let mut ir = Memory::from_text("IR3 修炼转折");
    ir.time.absolute_ns = BASE + 186 * DAY;
    ir.time.precision = PRECISION_NARRATIVE.into();
    ir.space.containers = vec!["world_rule".into(), "第187回_没有唱词".into(), "人物:甲".into()];
    ir.energy_floor = 0.7;
    ir.memory_type = taodb::model::MemoryType::Constraint;
    s.put(&ir).unwrap();

    assert!(ir.anchors_narrative_time());
    let (ns, _) = taodb::derive_narrative_anchor_ex(&s, &["人物:甲".into()]);
    assert_eq!(ns, BASE + 186 * DAY);
}

#[test]
fn r5_no_match_falls_back_to_global_narrative() {
    let (s, _d) = store();
    s.put(&story("第30回", 30, &["人物:乙"])).unwrap();
    let (ns, src) = taodb::derive_narrative_anchor_ex(&s, &["人物:甲".into()]);
    assert_eq!(ns, BASE + 29 * DAY);
    assert_eq!(src, AnchorSource::NarrativeGlobal);
}

#[test]
fn r5_empty_store_reports_wallclock_fallback() {
    let (s, _d) = store();
    let (_, src) = taodb::derive_narrative_anchor_ex(&s, &[]);
    assert_eq!(
        src,
        AnchorSource::WallClockFallback,
        "库内无叙事记忆时必须显式报告退回墙钟，而不是静默"
    );
}
