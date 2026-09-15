//! D2 回归锁 —— 容器引用计数必须与"遍历全库"的结果**完全一致**
//!
//! 缺陷（`archive/internal-reports/SELF_AUDIT_v1.3.md` §五 D2）：`matching_containers` 每次调用都遍历
//! 全库重建容器集合。写路径每条记忆的每个容器要调它 2 次，一条 9 容器的记忆
//! = 18 次全库扫描（604 条库实测单条落盘的容器探测 2.5ms）。
//!
//! 修法是增量维护 `HashMap<container, refcount>`。**索引最容易错的地方是
//! 引用计数的增删不同步**（覆盖写入、删除、共享容器），因此本文件的核心手法是：
//! **把索引结果与一个就地暴力扫描的参照实现逐项比对**。

use taodb::Store;
use taodb::model::{Memory, SpatialCoord};

fn mem(text: &str, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(text);
    m.space = SpatialCoord {
        containers: containers.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    m
}

/// 参照实现：每次都从库内容暴力重建容器集合，逻辑与旧版 `matching_containers` 相同
fn brute_force_matching(store: &Store, target: &str) -> Vec<String> {
    let cache = store.all();
    let mut all: Vec<String> = Vec::new();
    for m in &cache {
        for c in &m.space.containers {
            if !all.contains(c) {
                all.push(c.clone());
            }
        }
    }
    let target_lower = target.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    if all.iter().any(|c| c == target) {
        out.push(target.to_string());
    }
    for c in &all {
        if c.to_lowercase() == target_lower && c != target {
            out.push(c.clone());
        }
    }
    if let Some(colon) = target.find(':') {
        let prefix = &target[..colon + 1];
        let suffix = &target[colon + 1..];
        if !suffix.is_empty() {
            let suffix_lower = suffix.to_lowercase();
            for c in &all {
                if c.starts_with(prefix) && c.to_lowercase().contains(&suffix_lower) && c != target {
                    out.push(c.clone());
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn assert_index_matches_brute_force(store: &Store, probes: &[&str], ctx: &str) {
    for p in probes {
        let indexed = store.matching_containers(p);
        let brute = brute_force_matching(store, p);
        assert_eq!(
            indexed, brute,
            "[{ctx}] 查询 {p:?} 时索引与暴力扫描结果不一致\n  索引: {indexed:?}\n  暴力: {brute:?}"
        );
    }
}

const PROBES: &[&str] = &[
    "物件:筑",
    "物件:筑弦",
    "物件:筑/细弦",
    "人物:甲",
    "人物:乙",
    "感官:凉",
    "感官:凉意",
    "场景:渡口",
    "不存在:的容器",
    "无冒号",
];

#[test]
fn d2_index_matches_brute_force_after_writes() {
    let dir = tempdir::TempDir::new("taodb-d2a").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");

    s.put(&mem("第1回 a", &["物件:筑", "人物:甲", "感官:凉"])).unwrap();
    s.put(&mem("第2回 b", &["物件:筑弦", "人物:甲"])).unwrap();
    s.put(&mem("第3回 c", &["物件:筑/细弦", "场景:渡口"])).unwrap();
    s.put(&mem("第4回 d", &["感官:凉意", "人物:乙"])).unwrap();

    assert_index_matches_brute_force(&s, PROBES, "四次写入后");

    // 覆盖写入：同一 id 换掉全部容器（from_text 已生成唯一 id）
    let m = mem("第5回 e", &["人物:丙"]);
    s.put(&m).unwrap();
    assert_index_matches_brute_force(&s, PROBES, "新增第五条后");

    let mut replaced = m.clone();
    replaced.space = SpatialCoord {
        containers: vec!["场景:邯郸".into()],
        ..Default::default()
    };
    s.put(&replaced).unwrap();
    assert_eq!(replaced.id.to_string(), m.id.to_string(), "覆盖写入不得换 id");
    assert_index_matches_brute_force(&s, PROBES, "覆盖写入（换容器）后");
}

#[test]
fn d2_overwrite_drops_old_container_refs() {
    let dir = tempdir::TempDir::new("taodb-d2b").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");

    let mut m = mem("第1回 x", &["独有容器:旧"]);
    s.put(&m).unwrap();
    assert_eq!(s.matching_containers("独有容器:旧"), vec!["独有容器:旧"]);

    // 同 id 覆盖，换掉容器
    m.space = SpatialCoord {
        containers: vec!["独有容器:新".into()],
        ..Default::default()
    };
    s.put(&m).unwrap();

    assert!(
        s.matching_containers("独有容器:旧").is_empty(),
        "旧容器已无任何引用，必须从索引消失"
    );
    assert_eq!(s.matching_containers("独有容器:新"), vec!["独有容器:新"]);
    assert_index_matches_brute_force(&s, &["独有容器:旧", "独有容器:新"], "覆盖后");
}

#[test]
fn d2_forget_drops_refs_only_when_last_holder() {
    let dir = tempdir::TempDir::new("taodb-d2c").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");

    let a = mem("第1回 a", &["共享:容器", "仅甲:独有"]);
    let a_id = a.id.to_string();
    let b = mem("第2回 b", &["共享:容器", "仅乙:独有"]);
    let b_id = b.id.to_string();
    s.put(&a).unwrap();
    s.put(&b).unwrap();

    s.forget(&b_id).unwrap();
    assert_eq!(
        s.matching_containers("共享:容器"),
        vec!["共享:容器"],
        "共享容器在还剩一条引用时必须保留"
    );
    assert!(
        s.matching_containers("仅乙:独有").is_empty(),
        "最后一条引用消失后容器必须移除"
    );
    assert_eq!(s.matching_containers("仅甲:独有"), vec!["仅甲:独有"]);
    assert_index_matches_brute_force(&s, PROBES, "删除一条后");

    s.forget(&a_id).unwrap();
    assert!(
        s.matching_containers("共享:容器").is_empty(),
        "最后一条引用被删除后，共享容器也必须移除"
    );
    assert_index_matches_brute_force(&s, PROBES, "全部删除后");
}

#[test]
fn d2_index_survives_reopen() {
    let dir = tempdir::TempDir::new("taodb-d2d").expect("tempdir");
    {
        let s = Store::open(dir.path()).expect("open");
        s.put(&mem("第1回 a", &["物件:筑", "人物:甲"])).unwrap();
        s.put(&mem("第2回 b", &["物件:筑弦"])).unwrap();
    } // drop
    let s = Store::open(dir.path()).expect("reopen");
    assert_eq!(s.count(), 2, "重新打开后记忆数不变");
    assert_index_matches_brute_force(&s, PROBES, "重新打开后");
    assert_eq!(
        s.matching_containers("物件:筑"),
        vec!["物件:筑".to_string(), "物件:筑弦".to_string()],
        "重开必须能从落盘数据重建容器索引"
    );
}

#[test]
fn d2_distinct_container_count_is_accurate() {
    let dir = tempdir::TempDir::new("taodb-d2e").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    assert_eq!(s.distinct_container_count(), 0);

    s.put(&mem("第1回 a", &["A", "B", "C"])).unwrap();
    assert_eq!(s.distinct_container_count(), 3, "三条 distinct 容器");

    s.put(&mem("第2回 b", &["B", "C", "D"])).unwrap();
    assert_eq!(s.distinct_container_count(), 4, "重复容器不重复计数");

    // 删掉第一条（持有 A / B / C）→ A 无人引用，B、C 仍被第二条持有
    let first = s.all()[0].id.to_string();
    assert!(s.forget(&first).unwrap());
    assert_eq!(
        s.distinct_container_count(),
        3,
        "A 已无引用；B/C 仍被第二条引用，D 保留 ⇒ 3"
    );
    assert!(s.matching_containers("A").is_empty(), "A 必须已移除");

    // 再删第二条 → 全部归零
    let second = s.all()[0].id.to_string();
    assert!(s.forget(&second).unwrap());
    assert_eq!(s.distinct_container_count(), 0, "库空后不得残留任何容器");
}

#[test]
fn d2_e1_stats_observability() {
    // E1（容量可见性）与 D2（容器计数）的可观测面：
    // `load_all` 把全库载入内存且无上限，至少要能看出"库有多大"。
    let dir = tempdir::TempDir::new("taodb-d2f").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");

    assert_eq!(s.memory_bytes_estimate(), 0, "空库的内存估算应为 0");

    for i in 1..=20 {
        s.put(&mem(
            &format!("第{i}回 {}", "填充内容".repeat(8)),
            &["人物:甲", "场景:渡口"],
        ))
        .unwrap();
    }
    let est = s.memory_bytes_estimate();
    assert!(est > 0, "非空库必须给出非零的下界估算（load_all 无上限，规模必须可见）");
    // 下界：20 条 × 约 200+ 字节
    assert!(
        est >= 20 * 100,
        "20 条含填充内容的记忆，估算不应低于 2000 字节，实际 {est}"
    );

    assert_eq!(s.distinct_container_count(), 2, "两个 distinct 容器");

    // 估算必须与条数同阶增长（线性外推的正确性）
    let before = s.memory_bytes_estimate();
    for i in 21..=40 {
        s.put(&mem(
            &format!("第{i}回 {}", "填充内容".repeat(8)),
            &["人物:甲", "场景:渡口"],
        ))
        .unwrap();
    }
    let after = s.memory_bytes_estimate();
    assert!(after > before, "条数翻倍后估算应增长：before={before} after={after}");
    assert!(
        after < before * 3,
        "估算增长不应超出线性量级：before={before} after={after}"
    );
}
