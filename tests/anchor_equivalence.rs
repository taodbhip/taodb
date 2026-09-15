//! A-2 回归锁 —— 锚点推导删除 O(N²) 空转后，**行为必须完全不变**
//!
//! 缺陷（`archive/internal-reports/SELF_AUDIT_v1.3.md` §五 D1②）：`derive_narrative_anchor_ex` 里有一层
//! `filter_map(|m| candidates.iter().find(|x| x.id == m.id))` —— `m` 本来就是
//! `candidates` 的元素，却又按 id 在同一个 `candidates` 里线性搜一遍。
//! 这是纯空转（604 条库每次召回约 36 万次无意义比较），不产生任何语义。
//!
//! 因此本文件的断言重点不是"更快"，而是**结果一模一样**：
//!   ① 有匹配容器 → 取匹配集合中**最晚**的叙事时间
//!   ② 无匹配容器 → 回退到全库最晚叙事时间
//!   ③ 空容器列表 → 同上
//!   ④ 锚点来源被正确标注（ContainerMatch / NarrativeGlobal）

use taodb::AnchorSource;
use taodb::Store;
use taodb::model::{Memory, PRECISION_NARRATIVE, SpatialCoord, TimeStamp};

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400_000_000_000;

/// 第 `chap` 回、带指定容器、**叙事时间来源**的记忆
fn mem(chap: i64, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(&format!("第{chap}回 测试记录"));
    m.time = TimeStamp {
        absolute_ns: BASE + (chap - 1) * DAY,
        era: "叙事".into(),
        precision: PRECISION_NARRATIVE.into(),
        ..Default::default()
    };
    m.space = SpatialCoord {
        containers: containers.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    m
}

fn ns_of(chap: i64) -> i64 {
    BASE + (chap - 1) * DAY
}

/// 写入一份**时间乱序**的语料，确保实现不能靠"读入顺序"蒙对
fn seed(s: &Store) {
    for (chap, c) in [
        (5i64, "人物:甲"),
        (12, "人物:甲"),
        (20, "人物:甲"),
        (30, "人物:乙"),
        (45, "人物:乙"),
        (8, "物件:筑"),
        (50, "物件:筑"),
    ] {
        s.put(&mem(chap, &[c])).unwrap();
    }
}

#[test]
fn a2_matching_container_picks_latest_narrative_time() {
    let dir = tempdir::TempDir::new("taodb-a2a").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    seed(&s);

    let (ns, src) = taodb::derive_narrative_anchor_ex(&s, &["人物:甲".to_string()]);
    assert_eq!(
        ns,
        ns_of(20),
        "「人物:甲」出现在第 5/12/20 回，锚点必须取最晚的第 20 回"
    );
    assert_eq!(src, AnchorSource::ContainerMatch);

    let (ns, src) = taodb::derive_narrative_anchor_ex(&s, &["物件:筑".to_string()]);
    assert_eq!(ns, ns_of(50), "「物件:筑」最晚出现在第 50 回");
    assert_eq!(src, AnchorSource::ContainerMatch);
}

#[test]
fn a2_no_match_falls_back_to_global_latest() {
    let dir = tempdir::TempDir::new("taodb-a2b").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    seed(&s);

    let (ns, src) = taodb::derive_narrative_anchor_ex(&s, &["不存在的容器".to_string()]);
    assert_eq!(ns, ns_of(50), "无匹配时必须回退到全库最晚叙事时间");
    assert_eq!(src, AnchorSource::NarrativeGlobal);
}

#[test]
fn a2_empty_containers_uses_global_latest() {
    let dir = tempdir::TempDir::new("taodb-a2c").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    seed(&s);

    let (ns, src) = taodb::derive_narrative_anchor_ex(&s, &[]);
    assert_eq!(ns, ns_of(50));
    assert_eq!(src, AnchorSource::NarrativeGlobal);
}

#[test]
fn a2_empty_store_falls_back_to_wallclock() {
    let dir = tempdir::TempDir::new("taodb-a2d").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    let (ns, src) = taodb::derive_narrative_anchor_ex(&s, &["任意".to_string()]);
    assert_eq!(src, AnchorSource::WallClockFallback, "空库只能回退墙钟");
    assert!(ns > 1_600_000_000_000_000_000, "墙钟时间戳应远大于 2020 年");
}

#[test]
fn a2_non_narrative_sources_are_excluded_from_anchor() {
    // 锚点只认同叙事来源——墙钟标记的记忆不得参与（v1.4 的 B2 修复）
    let dir = tempdir::TempDir::new("taodb-a2e").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    seed(&s);

    // 插入一条"时间更晚但来源是墙钟"的记忆
    let mut wall = Memory::from_text("第999回 墙钟污染");
    wall.time = TimeStamp {
        absolute_ns: ns_of(999),
        precision: "wallclock".into(),
        ..Default::default()
    };
    wall.space = SpatialCoord {
        containers: vec!["人物:甲".into()],
        ..Default::default()
    };
    s.put(&wall).unwrap();

    let (ns, _) = taodb::derive_narrative_anchor_ex(&s, &["人物:甲".to_string()]);
    assert_eq!(ns, ns_of(20), "墙钟来源的记忆不得把锚点拉到未来");
}
