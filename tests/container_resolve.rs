//! R1 回归锁 — 读路径容器规范化与扩展（缺陷 A1）
//!
//! v1.1 缺陷：`fuzzy_match_container` 只在**写**路径被调用，读路径原样精确匹配。
//! 结果：`物件:筑` 写进去会被规范化成 `物件:筑弦`，但读 `物件:筑` 返回 0 条
//! （真实语料：库内 39 条 `物件:筑弦`，查询返回 0）。
//!
//! 本文件锁定 v1.2 契约：读路径把查询容器扩展为**所有同族容器**的并集。

use taodb::Store;
use taodb::model::{Memory, Order, Query, SpatialCoord, TimeStamp};

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-r1").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn mem(text: &str, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(text);
    m.space.containers = containers.iter().map(|s| s.to_string()).collect();
    m
}

#[test]
fn r1_dotted_prefix_resolves_to_siblings() {
    // 真实语料里的碎片化命名：同一个「筑」有多个变体
    let (s, _d) = store();
    for c in ["物件:筑弦", "物件:筑/细弦", "物件:筑/粗弦", "物件:那把筑", "物件:凿子"] {
        s.put(&mem(&format!("m-{c}"), &[c])).unwrap();
    }

    let resolved = s.resolve_containers(&["物件:筑".to_string()]);
    assert!(resolved.contains(&"物件:筑".to_string()), "原容器必须保留");
    assert!(resolved.contains(&"物件:筑弦".to_string()));
    assert!(resolved.contains(&"物件:筑/细弦".to_string()));
    assert!(resolved.contains(&"物件:那把筑".to_string()));
    assert!(!resolved.contains(&"物件:凿子".to_string()), "不得跨物件扩散");
}

#[test]
fn r1_recall_finds_variant_containers() {
    // v1.1 下这条查询返回 0
    let (s, _d) = store();
    s.put(&mem("a", &["物件:筑弦"])).unwrap();
    s.put(&mem("b", &["物件:筑/细弦"])).unwrap();
    s.put(&mem("c", &["物件:剑"])).unwrap();

    let q = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["物件:筑".into()],
            ..Default::default()
        },
        body_state: None,
    };
    let w = taodb::recall::recall_multidimensional_ordered(&s, &q, 10, 3650, 0.0, &["地".into()], Order::Chronological);
    assert_eq!(w.memories.len(), 2, "应命中两个筑系变体，而不是 0");
}

#[test]
fn r1_exact_match_unchanged() {
    // 向后兼容：精确存在的容器，结果与 v1.1 一致
    let (s, _d) = store();
    s.put(&mem("a", &["feature:auth", "模块:auth"])).unwrap();
    let resolved = s.resolve_containers(&["feature:auth".to_string()]);
    assert!(resolved.contains(&"feature:auth".to_string()));
    // "模块:auth" 属于不同前缀，不应被并入
    assert!(!resolved.contains(&"模块:auth".to_string()));
}

#[test]
fn r1_no_prefix_target_is_not_expanded() {
    let (s, _d) = store();
    s.put(&mem("a", &["chapter", "卷三"])).unwrap();
    let resolved = s.resolve_containers(&["chapter".to_string()]);
    assert_eq!(resolved, vec!["chapter".to_string()], "无前缀容器不做模糊扩展");
}

#[test]
fn r1_resolution_is_deterministic() {
    let (s, _d) = store();
    for c in ["物件:筑弦", "物件:筑/细弦", "物件:筑/粗弦"] {
        s.put(&mem(c, &[c])).unwrap();
    }
    let a = s.resolve_containers(&["物件:筑".to_string()]);
    let b = s.resolve_containers(&["物件:筑".to_string()]);
    assert_eq!(a, b);
    let mut sorted = a.clone();
    sorted.sort();
    assert_eq!(a, sorted, "结果必须有序（确定性）");
}

#[test]
fn r1_empty_store_and_empty_query_are_safe() {
    let (s, _d) = store();
    assert_eq!(s.resolve_containers(&[]), Vec::<String>::new());
    assert_eq!(
        s.resolve_containers(&["物件:筑".to_string()]),
        vec!["物件:筑".to_string()]
    );
    assert_eq!(s.matching_containers("物件:筑"), Vec::<String>::new());
}
