//! v1.3 回归锁 — 写路径容器规范化收紧
//!
//! v1.2 及更早：写路径用 `matching_containers(...).next()` 取**字典序第一个**
//! 前缀族命中。真实语料里 `物件:筑` 有 9 个同族命名，于是写 `物件:筑` 被改写成
//! `物件:两根弦的筑`（第 281 回的旧名）。第 322 回筑上十二根弦已全断、是空筑 ——
//! 这个改写不只是多余，而是**语义错误**。
//!
//! v1.3 契约：
//!   - 写路径只做无损纠错（精确命中 / 仅大小写差异）
//!   - 前缀族命中保留原容器，改由 `sibling_containers` 提示
//!   - 读路径（`resolve_containers`）继续按前缀族扩展 —— 召回不受影响

use taodb::Store;
use taodb::model::Memory;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-write").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn seed(s: &Store, containers: &[&str]) {
    let mut m = Memory::from_text("seed");
    m.space.containers = containers.iter().map(|x| x.to_string()).collect();
    s.put(&m).unwrap();
}

#[test]
fn write_keeps_prefix_family_container_verbatim() {
    let (s, _d) = store();
    seed(&s, &["物件:筑弦", "物件:两根弦的筑", "物件:那把筑"]);
    // v1.2 会返回 Some("物件:两根弦的筑") —— 一次隐式语义判断，而且选错
    assert_eq!(
        s.normalize_container_for_write("物件:筑"),
        None,
        "前缀族命中不得改写容器（v1.2 会把空筑写成两根弦的筑）"
    );
    assert_eq!(s.sibling_containers("物件:筑").len(), 3);
}

#[test]
fn normalizes_exact_case_mismatch_only() {
    let (s, _d) = store();
    seed(&s, &["Feature:Auth"]);
    // 大小写差异 = 真正的拼写纠错，保留规范化
    assert_eq!(
        s.normalize_container_for_write("feature:auth").as_deref(),
        Some("Feature:Auth")
    );
    // 完全同名 → 无需改写
    assert_eq!(s.normalize_container_for_write("Feature:Auth"), None);
}

#[test]
fn unknown_container_has_no_siblings() {
    let (s, _d) = store();
    seed(&s, &["物件:筑弦"]);
    assert_eq!(s.normalize_container_for_write("人物:桑安歌"), None);
    assert!(s.sibling_containers("人物:桑安歌").is_empty());
}

#[test]
fn read_path_still_expands_prefix_family() {
    let (s, _d) = store();
    seed(&s, &["物件:筑弦", "物件:筑空弦", "物件:筑/细弦"]);
    // 写不改写，但读必须仍一并命中 —— v1.2 的核心修复不能被 v1.3 破坏
    let r = s.resolve_containers(&["物件:筑".to_string()]);
    for expect in ["物件:筑", "物件:筑弦", "物件:筑空弦", "物件:筑/细弦"] {
        assert!(r.contains(&expect.to_string()), "读路径应包含 {expect}");
    }
}

#[test]
fn sibling_list_is_deterministic() {
    let (s, _d) = store();
    seed(&s, &["物件:筑c", "物件:筑a", "物件:筑b"]);
    let a = s.sibling_containers("物件:筑");
    let b = s.sibling_containers("物件:筑");
    assert_eq!(a, b, "提示列表必须确定性，否则响应不可复现");
    assert_eq!(a, vec!["物件:筑a", "物件:筑b", "物件:筑c"]);
}

#[test]
fn write_path_never_loses_the_original_label() {
    let (s, _d) = store();
    // 真实语料形态：9 个同族命名
    seed(
        &s,
        &[
            "物件:两根弦的筑",
            "物件:筑",
            "物件:筑/粗弦",
            "物件:筑/细弦",
            "物件:筑弦",
            "物件:筑弦时间线",
            "物件:筑空弦",
            "物件:筑第六根弦干血疤",
            "物件:那把筑",
        ],
    );
    let kept = s
        .normalize_container_for_write("物件:筑")
        .unwrap_or_else(|| "物件:筑".to_string());
    assert_eq!(kept, "物件:筑", "已存在的原名必须原样保留");
}
