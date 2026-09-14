//! v1.4 回归锁 — 错误可见性（修 C2 / C3）
//!
//! **C3 写入路径吞错**：`forget` 用 `let _ = txn.commit()` 吞掉提交错误 ——
//! 会在**磁盘未删**的情况下返回 `true`（"删掉了"），重启后记忆复活。
//! 现在返回 `Result<bool>`：`Ok(true)` 删除成功 · `Ok(false)` 不存在 · `Err` 写入失败。
//!
//! **C2 只读路径吞错**：`get_by_id` / `time_range` / `window_memories` /
//! `get_ids_by_senses` / `superseded_map` / `superseded_by` 全部用
//! `Err(_) => return vec![]` 静默吞错 —— **库损坏与"没有数据"长得一模一样**。
//! 现在这些方法失败时把原因记在 `Store::last_error()`，由 `taodb_stats` 暴露。
//!
//! 注：真实的 redb IO 错误在测试里难以构造（需要损坏的存储层），
//! 因此这里锁定的是**契约与机制**：签名语义 + 正常路径不污染错误槽。

use taodb::Store;
use taodb::model::{Memory, PRECISION_NARRATIVE};

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-errvis").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400_000_000_000;

fn narrative(text: &str, chapter: i64) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = BASE + (chapter - 1) * DAY;
    m.time.precision = PRECISION_NARRATIVE.into();
    m.space.containers = vec![format!("第{chapter}回_测试")];
    m
}

#[test]
fn forget_reports_true_only_when_something_was_deleted() {
    let (s, _d) = store();
    let m = narrative("第1回 事件", 1);
    let id = m.id.to_string();
    s.put(&m).unwrap();

    assert!(s.forget(&id).unwrap(), "存在的记忆应返回 Ok(true)");
    assert!(!s.forget(&id).unwrap(), "已删除的 id 再删应返回 Ok(false)，而不是 Err");
    assert!(
        !s.forget("01HNONEXISTENT0000000000").unwrap(),
        "不存在的 id 应返回 Ok(false)"
    );
}

#[test]
fn forget_actually_persists_the_deletion() {
    // C3 的核心：旧实现在 commit 失败时会返回 true 但磁盘没删，重启后记忆复活
    let (s, dir) = store();
    let m = narrative("第2回 事件", 2);
    let id = m.id.to_string();
    s.put(&m).unwrap();
    assert_eq!(s.count(), 1);

    assert!(s.forget(&id).unwrap());
    assert!(s.get_by_id(&id).is_none(), "内存里应已删除");
    drop(s);

    // 重启 —— 从磁盘 reload
    let s2 = Store::open(dir.path()).unwrap();
    assert_eq!(s2.count(), 0, "重启后不应复活");
    assert!(s2.get_by_id(&id).is_none(), "磁盘上应确实删除");
}

#[test]
fn forget_cleans_derived_indexes() {
    let (s, _d) = store();
    let mut m = narrative("第3回 事件", 3);
    m.senses = vec![taodb::model::SenseAnchor {
        kind: "测试".into(),
        impression: "凉".into(),
        intensity: 0.5,
        source: None,
    }];
    let id = m.id.to_string();
    s.put(&m).unwrap();
    s.rebuild_sense_index().unwrap();
    assert!(!s.get_ids_by_senses(&["凉".into()], 10).is_empty());

    assert!(s.forget(&id).unwrap());
    assert!(
        s.get_ids_by_senses(&["凉".into()], 10).is_empty(),
        "删除后感官索引也必须清理"
    );
}

#[test]
fn last_error_is_none_on_a_healthy_store() {
    let (s, _d) = store();
    assert!(s.last_error().is_none(), "刚打开的库不应有错误");

    // 走一遍常见只读 + 读写路径，不应留下错误
    let m = narrative("第4回 事件", 4);
    let id = m.id.to_string();
    s.put(&m).unwrap();
    let _ = s.get_by_id(&id);
    let _ = s.time_range(BASE, BASE + 10 * DAY, 10);
    let _ = s.window_memories(&[id.clone()].into_iter().collect(), 5, 10);
    let _ = s.get_ids_by_senses(&["不存在".into()], 10);
    let _ = s.superseded_map();
    let _ = s.superseded_by(&id);
    s.decay_all_narrative(BASE + 5 * DAY).unwrap();

    assert!(
        s.last_error().is_none(),
        "健康路径不应记录错误，实际: {:?}",
        s.last_error()
    );
}

#[test]
fn clear_last_error_resets_the_slot() {
    let (s, _d) = store();
    s.clear_last_error();
    assert!(s.last_error().is_none());
}

#[test]
fn read_paths_return_empty_not_panic_on_missing_data() {
    // 契约：返回空而不是 panic（错误原因由 last_error 承载）
    let (s, _d) = store();
    assert!(s.get_by_id("01HNONEXISTENT0000000000").is_none());
    assert!(s.time_range(BASE, BASE + DAY, 10).is_empty());
    assert!(s.superseded_map().is_empty());
    assert!(s.superseded_by("01HNONEXISTENT0000000000").is_none());
    assert!(s.get_ids_by_senses(&["无".into()], 10).is_empty());
}
