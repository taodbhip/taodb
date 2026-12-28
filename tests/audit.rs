//! 审计日志集成测试（契约 §6）— 直接用临时 redb `Database` 验证哈希链/篡改检测/并发顺序/空日志。
//!
//! 这些测试只通过 `taodb::audit` 公共 API 访问模块；为了模拟篡改，测试自己用相同的表名
//! （`audit` / `meta`）与键格式直接改 redb 行。

use redb::{Database, ReadableDatabase, TableDefinition};
use serde_json::json;
use std::sync::Arc;
use taodb::audit::{self, AuditEvent, AuditInput, AuditVerification};
use taodb::hash::sha256_hex;

const TABLE_AUDIT: TableDefinition<&[u8], &[u8]> = TableDefinition::new("audit");
const TABLE_META: TableDefinition<&[u8], &[u8]> = TableDefinition::new("meta");
const HEAD_SEQ: &str = "audit_head_seq";
const HEAD_HASH: &str = "audit_head_hash";

struct TestDb {
    db: Database,
    _dir: tempdir::TempDir,
}

fn new_db() -> TestDb {
    let dir = tempdir::TempDir::new("taodb-audit").expect("tempdir");
    let db = Database::create(dir.path().join("taodb.redb")).expect("create db");
    TestDb { db, _dir: dir }
}

fn append_one(db: &Database, input: &AuditInput) -> AuditEvent {
    let txn = db.begin_write().expect("begin write");
    let event = audit::append(&txn, input).expect("append");
    txn.commit().expect("commit");
    event
}

fn simple(action: &str, target: &str, ts_ns: i64) -> AuditInput {
    AuditInput::new(action, "agent", ts_ns).with_target(target)
}

fn read_event(db: &Database, seq: u64) -> AuditEvent {
    let txn = db.begin_read().expect("begin read");
    let table = txn.open_table(TABLE_AUDIT).expect("open audit");
    let key = seq.to_be_bytes();
    let raw = table
        .get(key.as_slice())
        .expect("get")
        .expect("audit row exists")
        .value()
        .to_vec();
    serde_json::from_slice(&raw).expect("parse audit event")
}

fn overwrite_row(db: &Database, seq: u64, value: &[u8]) {
    let txn = db.begin_write().expect("begin write");
    {
        let mut table = txn.open_table(TABLE_AUDIT).expect("open audit");
        let key = seq.to_be_bytes();
        table.insert(key.as_slice(), value).expect("insert");
    }
    txn.commit().expect("commit");
}

fn delete_row(db: &Database, seq: u64) {
    let txn = db.begin_write().expect("begin write");
    {
        let mut table = txn.open_table(TABLE_AUDIT).expect("open audit");
        let key = seq.to_be_bytes();
        table.remove(key.as_slice()).expect("remove");
    }
    txn.commit().expect("commit");
}

fn tamper_event<F: FnOnce(&mut AuditEvent)>(db: &Database, seq: u64, f: F) {
    let mut event = read_event(db, seq);
    f(&mut event);
    let raw = serde_json::to_vec(&event).expect("serialize tampered event");
    overwrite_row(db, seq, &raw);
}

fn read_meta(db: &Database, key: &str) -> Option<String> {
    let txn = db.begin_read().expect("begin read");
    let table = match txn.open_table(TABLE_META) {
        Ok(t) => t,
        Err(_) => return None,
    };
    table
        .get(key.as_bytes())
        .expect("meta get")
        .map(|v| String::from_utf8(v.value().to_vec()).expect("utf8 meta"))
}

fn set_meta(db: &Database, key: &str, value: &str) {
    let txn = db.begin_write().expect("begin write");
    {
        let mut table = txn.open_table(TABLE_META).expect("open meta");
        table.insert(key.as_bytes(), value.as_bytes()).expect("meta insert");
    }
    txn.commit().expect("commit");
}

fn delete_meta(db: &Database, key: &str) {
    let txn = db.begin_write().expect("begin write");
    {
        let mut table = txn.open_table(TABLE_META).expect("open meta");
        table.remove(key.as_bytes()).expect("meta remove");
    }
    txn.commit().expect("commit");
}

fn assert_ok(v: &AuditVerification, count: u64, head_hash: &str) {
    assert!(v.ok, "expected ok verification, got {v:?}");
    assert_eq!(v.count, count, "count mismatch: {v:?}");
    assert_eq!(v.first_bad_seq, None, "first_bad_seq mismatch: {v:?}");
    assert_eq!(v.head_hash, head_hash, "head_hash mismatch: {v:?}");
}

// ── 空日志 ──────────────────────────────────────────────────────────────

#[test]
fn empty_log_verifies_ok_and_reads_empty() {
    let t = new_db();
    assert!(audit::read(&t.db, None, 10).is_empty());
    assert!(audit::read(&t.db, Some(0), 10).is_empty());
    assert!(audit::read(&t.db, Some(99), 10).is_empty());
    let v = audit::verify(&t.db);
    assert_eq!(
        v,
        AuditVerification {
            ok: true,
            count: 0,
            first_bad_seq: None,
            head_hash: String::new()
        }
    );
    assert_eq!(read_meta(&t.db, HEAD_SEQ), None);
    assert_eq!(read_meta(&t.db, HEAD_HASH), None);
}

#[test]
fn empty_log_with_other_meta_and_tables_still_verifies_ok() {
    // 模拟 v1 旧库 / 尚无审计事件的库：meta 里是别的键，audit 表不存在。
    let t = new_db();
    set_meta(&t.db, "format", "2");
    set_meta(&t.db, "codec", "json-envelope-v2+crc32");
    {
        let txn = t.db.begin_write().unwrap();
        {
            let mut records = txn.open_table(TableDefinition::<&[u8], &[u8]>::new("records")).unwrap();
            records.insert(b"id-1".as_slice(), b"{}".as_slice()).unwrap();
        }
        txn.commit().unwrap();
    }
    let v = audit::verify(&t.db);
    assert_ok(&v, 0, "");
    assert!(audit::read(&t.db, None, 10).is_empty());
}

// ── 基本链与分页 ────────────────────────────────────────────────────────

#[test]
fn append_forms_hash_chain_and_persists_head() {
    let t = new_db();
    let e1 = append_one(
        &t.db,
        &AuditInput::new("remember", "agent", 100)
            .with_target("01AAA")
            .with_after_hash("sha256:aaa")
            .with_detail(json!({"n": 1})),
    );
    assert_eq!(e1.seq, 1);
    assert_eq!(e1.ts_ns, 100);
    assert_eq!(e1.action, "remember");
    assert_eq!(e1.actor, "agent");
    assert_eq!(e1.target_ids, vec!["01AAA"]);
    assert_eq!(e1.before_hash, None);
    assert_eq!(e1.after_hash.as_deref(), Some("sha256:aaa"));
    assert_eq!(e1.reason, None);
    assert_eq!(e1.detail, json!({"n": 1}));
    assert_eq!(e1.prev_hash, "");
    assert!(e1.hash.starts_with("sha256:"));
    assert_eq!(e1.hash.len(), 7 + 64);
    assert_eq!(read_meta(&t.db, HEAD_SEQ).as_deref(), Some("1"));
    assert_eq!(read_meta(&t.db, HEAD_HASH).as_deref(), Some(e1.hash.as_str()));

    // 独立按契约公式重算第一条事件的哈希。
    let canonical = format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        "", 1, 100, "remember", "agent", "01AAA", "", "sha256:aaa", "", "{\"n\":1}"
    );
    assert_eq!(e1.hash, format!("sha256:{}", sha256_hex(canonical.as_bytes())));

    let mut last = e1.clone();
    for i in 2..=5u64 {
        let ev = append_one(
            &t.db,
            &AuditInput::new("update", "user", 100 + i as i64)
                .with_targets([format!("id-{i}"), "shared".to_string()])
                .with_before_hash("sha256:before")
                .with_after_hash("sha256:after")
                .with_reason("because")
                .with_detail(json!({"i": i})),
        );
        assert_eq!(ev.seq, i);
        assert_eq!(ev.prev_hash, last.hash, "seq {i} prev_hash must chain");
        assert_eq!(ev.ts_ns, 100 + i as i64);
        assert_eq!(ev.before_hash.as_deref(), Some("sha256:before"));
        assert_eq!(ev.reason.as_deref(), Some("because"));
        last = ev;
    }
    let v = audit::verify(&t.db);
    assert_ok(&v, 5, &last.hash);
    assert_eq!(read_meta(&t.db, HEAD_SEQ).as_deref(), Some("5"));
    assert_eq!(read_meta(&t.db, HEAD_HASH).as_deref(), Some(last.hash.as_str()));

    let all = audit::read(&t.db, None, 100);
    assert_eq!(all.len(), 5);
    for (i, ev) in all.iter().enumerate() {
        assert_eq!(ev.seq, i as u64 + 1);
    }
    assert_eq!(all[4], last);
}

#[test]
fn read_paginates_with_after_seq_and_limit() {
    let t = new_db();
    for i in 1..=5u64 {
        append_one(&t.db, &simple("remember", &format!("id-{i}"), i as i64));
    }
    let seqs = |evs: Vec<AuditEvent>| evs.into_iter().map(|e| e.seq).collect::<Vec<_>>();
    assert_eq!(seqs(audit::read(&t.db, None, 100)), vec![1, 2, 3, 4, 5]);
    assert_eq!(seqs(audit::read(&t.db, None, 2)), vec![1, 2]);
    assert_eq!(seqs(audit::read(&t.db, Some(2), 2)), vec![3, 4]);
    assert_eq!(seqs(audit::read(&t.db, Some(4), 10)), vec![5]);
    assert_eq!(seqs(audit::read(&t.db, Some(5), 10)), Vec::<u64>::new());
    assert_eq!(seqs(audit::read(&t.db, Some(1), 1)), vec![2]);
    assert_eq!(seqs(audit::read(&t.db, Some(0), 2)), vec![1, 2]);
    assert!(audit::read(&t.db, None, 0).is_empty());
    assert!(audit::read(&t.db, Some(u64::MAX), 10).is_empty());
}

#[test]
fn target_order_is_preserved_in_event_but_sorted_in_hash() {
    let t = new_db();
    let ev = append_one(
        &t.db,
        &AuditInput::new("link", "agent", 7)
            .with_targets(["zeta".to_string(), "alpha".to_string(), "mid".to_string()])
            .with_detail(json!({"type": "related"})),
    );
    assert_eq!(ev.target_ids, vec!["zeta", "alpha", "mid"]);
    let canonical = audit::canonical_string(&ev);
    assert!(
        canonical.starts_with("|1|7|link|agent|alpha,mid,zeta||||{\"type\":\"related\"}"),
        "unexpected canonical: {canonical}"
    );
    // 只改 target_ids 顺序不影响规范化/哈希。
    let mut reordered = ev.clone();
    reordered.target_ids = vec!["alpha".into(), "mid".into(), "zeta".into()];
    reordered.hash = audit::compute_event_hash(&reordered);
    assert_eq!(audit::canonical_string(&reordered), canonical);
    assert_eq!(audit::compute_event_hash(&reordered), ev.hash);
    // 空 target 列表 → sorted_targets 为空串。
    let mut empty = ev.clone();
    empty.target_ids.clear();
    empty.detail = serde_json::Value::Null;
    assert_eq!(audit::canonical_string(&empty), "|1|7|link|agent|||||null");
}

#[test]
fn none_fields_and_detail_affect_hash_canonically() {
    let t = new_db();
    let a = append_one(&t.db, &AuditInput::new("archive", "user", 1));
    let b = append_one(
        &t.db,
        &AuditInput::new("archive", "user", 1).with_detail(json!({"z": 1, "a": 2})),
    );
    assert_eq!(a.before_hash, None);
    assert_eq!(a.after_hash, None);
    assert_eq!(a.reason, None);
    assert_eq!(a.hash, audit::compute_event_hash(&a));
    // detail 的对象键在规范化中按字典序排序（{"z":1,"a":2} 规范化后为 {"a":2,"z":1}）。
    assert!(audit::canonical_string(&b).contains("|{\"a\":2,\"z\":1}"));
    assert_ne!(a.hash, b.hash);
}

// ── 事务语义 ────────────────────────────────────────────────────────────

#[test]
fn batch_appends_in_one_txn_and_rollback_restores_head() {
    let t = new_db();
    let txn = t.db.begin_write().unwrap();
    let e1 = audit::append(&txn, &simple("remember", "a", 1)).unwrap();
    let e2 = audit::append(&txn, &simple("update", "a", 2)).unwrap();
    assert_eq!((e1.seq, e2.seq), (1, 2));
    assert_eq!(e2.prev_hash, e1.hash);
    {
        // 审计与数据变更在同一事务内提交。
        let mut records = txn.open_table(TableDefinition::<&[u8], &[u8]>::new("records")).unwrap();
        records.insert(b"data".as_slice(), b"ok".as_slice()).unwrap();
    }
    txn.commit().unwrap();
    let v = audit::verify(&t.db);
    assert_ok(&v, 2, &e2.hash);

    // 未提交的事务回滚：审计行与 head 都不落盘。
    let txn = t.db.begin_write().unwrap();
    let e3 = audit::append(&txn, &simple("purge", "a", 3)).unwrap();
    assert_eq!(e3.seq, 3);
    assert_eq!(e3.prev_hash, e2.hash);
    txn.abort().unwrap();
    let v = audit::verify(&t.db);
    assert_ok(&v, 2, &e2.hash);
    assert_eq!(read_meta(&t.db, HEAD_SEQ).as_deref(), Some("2"));
    assert!(read_event_opt(&t.db, 3).is_none());

    // 下一次追加仍从 3 开始，且与 e2 相连。
    let e3b = append_one(&t.db, &simple("purge", "a", 4));
    assert_eq!(e3b.seq, 3);
    assert_eq!(e3b.prev_hash, e2.hash);
    let v = audit::verify(&t.db);
    assert_ok(&v, 3, &e3b.hash);
}

fn read_event_opt(db: &Database, seq: u64) -> Option<AuditEvent> {
    let txn = db.begin_read().ok()?;
    let table = txn.open_table(TABLE_AUDIT).ok()?;
    let key = seq.to_be_bytes();
    let guard = table.get(key.as_slice()).ok()??;
    serde_json::from_slice(guard.value()).ok()
}

#[test]
fn chain_survives_reopen() {
    let dir = tempdir::TempDir::new("taodb-audit-reopen").unwrap();
    let path = dir.path().join("taodb.redb");
    let last_hash;
    {
        let db = Database::create(&path).unwrap();
        for i in 1..=3u64 {
            append_one(&db, &simple("remember", &format!("id-{i}"), i as i64));
        }
        last_hash = audit::verify(&db).head_hash;
    }
    {
        let db = Database::open(&path).unwrap();
        let v = audit::verify(&db);
        assert_ok(&v, 3, &last_hash);
        let all = audit::read(&db, None, 10);
        assert_eq!(all.len(), 3);
        assert_eq!(all[2].hash, last_hash);
        // 重开后继续追加。
        let e4 = append_one(&db, &simple("archive", "id-1", 4));
        assert_eq!(e4.seq, 4);
        assert_eq!(e4.prev_hash, last_hash);
        assert!(audit::verify(&db).ok);
    }
}

#[test]
fn append_rejects_empty_action_and_does_not_write() {
    let t = new_db();
    let txn = t.db.begin_write().unwrap();
    let err = audit::append(&txn, &AuditInput::new("  ", "agent", 1)).unwrap_err();
    assert!(err.to_string().contains("action"), "unexpected error: {err}");
    txn.commit().unwrap();
    let v = audit::verify(&t.db);
    assert_ok(&v, 0, "");
}

// ── 篡改检测 ────────────────────────────────────────────────────────────

fn seed_four() -> (TestDb, Vec<AuditEvent>) {
    let t = new_db();
    let mut events = Vec::new();
    for i in 1..=4u64 {
        events.push(append_one(
            &t.db,
            &AuditInput::new("remember", "agent", 1000 + i as i64)
                .with_target(format!("id-{i}"))
                .with_after_hash(format!("sha256:{i}"))
                .with_detail(json!({"i": i})),
        ));
    }
    assert!(audit::verify(&t.db).ok);
    (t, events)
}

#[test]
fn tampered_event_content_is_detected() {
    let (t, events) = seed_four();
    tamper_event(&t.db, 2, |ev| ev.action = "purge".to_string());
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 4);
    assert_eq!(v.first_bad_seq, Some(2));
    // 未篡改的最后一条重算哈希仍等于原头哈希。
    assert_eq!(v.head_hash, events[3].hash);
}

#[test]
fn tampered_reason_or_detail_is_detected() {
    let (t, _) = seed_four();
    tamper_event(&t.db, 3, |ev| ev.reason = Some("injected".to_string()));
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(3));

    let (t, _) = seed_four();
    tamper_event(&t.db, 1, |ev| ev.detail = json!({"i": 999}));
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(1));
}

#[test]
fn tampered_hash_field_is_detected() {
    let (t, events) = seed_four();
    let mut bad = events[1].hash.clone();
    let last = bad.pop().unwrap();
    bad.push(if last == '0' { '1' } else { '0' });
    tamper_event(&t.db, 2, |ev| ev.hash = bad.clone());
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(2));
}

#[test]
fn tampered_prev_hash_is_detected() {
    let (t, _) = seed_four();
    tamper_event(&t.db, 2, |ev| ev.prev_hash = "sha256:forged".to_string());
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(2));
}

#[test]
fn tampered_seq_inside_row_is_detected() {
    let (t, _) = seed_four();
    tamper_event(&t.db, 2, |ev| ev.seq = 99);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(2));
}

#[test]
fn corrupted_row_json_is_detected() {
    let (t, _) = seed_four();
    overwrite_row(&t.db, 2, b"{not valid json");
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 4);
    assert_eq!(v.first_bad_seq, Some(2));
    // read 跳过无法解析的行，不 panic。
    let seqs: Vec<u64> = audit::read(&t.db, None, 10).into_iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![1, 3, 4]);
}

#[test]
fn corrupted_row_missing_fields_is_detected() {
    let (t, _) = seed_four();
    overwrite_row(&t.db, 3, b"{\"seq\":3}");
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(3));
}

#[test]
fn deleting_middle_row_is_detected_as_gap() {
    let (t, _) = seed_four();
    delete_row(&t.db, 2);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 3);
    assert_eq!(v.first_bad_seq, Some(2));
}

#[test]
fn deleting_last_row_is_detected() {
    let (t, events) = seed_four();
    delete_row(&t.db, 4);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 3);
    assert_eq!(v.first_bad_seq, Some(4));
    assert_eq!(v.head_hash, events[2].hash);
}

#[test]
fn deleting_all_rows_is_detected() {
    let (t, _) = seed_four();
    for seq in 1..=4 {
        delete_row(&t.db, seq);
    }
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 0);
    assert_eq!(v.first_bad_seq, Some(1));
    assert_eq!(v.head_hash, "");
}

#[test]
fn truncated_tail_with_rewritten_meta_is_not_detected_without_anchor() {
    // 删掉第 3、4 条并同时把 meta 头改成第 2 条：剩余链内部自洽，哈希链本身无法发现；
    // 这正是「需要把 head_hash 锚定到库外」的原因（见 limitation 测试）。
    let (t, events) = seed_four();
    delete_row(&t.db, 4);
    delete_row(&t.db, 3);
    set_meta(&t.db, HEAD_SEQ, "2");
    set_meta(&t.db, HEAD_HASH, &events[1].hash);
    let v = audit::verify(&t.db);
    assert!(
        v.ok,
        "internally consistent truncated chain is not detectable without external anchor"
    );
    assert_eq!(v.count, 2);
    assert_eq!(v.head_hash, events[1].hash);
}

#[test]
fn rehashing_one_row_without_updating_next_prev_is_detected() {
    let (t, _) = seed_four();
    tamper_event(&t.db, 2, |ev| {
        ev.action = "purge".to_string();
        ev.hash = audit::compute_event_hash(ev);
    });
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    // 第 2 行自身哈希自洽，但第 3 行的 prev_hash 仍指向被改前的哈希。
    assert_eq!(v.first_bad_seq, Some(3));
}

#[test]
fn rehashing_all_rows_but_not_meta_head_is_detected() {
    let (t, _) = seed_four();
    // 从第 1 条起整体重算链（prev_hash 也重新串起来），但不改 meta head。
    let mut prev = String::new();
    let mut last = String::new();
    for seq in 1..=4u64 {
        let mut ev = read_event(&t.db, seq);
        ev.prev_hash = prev.clone();
        ev.action = "purge".to_string();
        ev.hash = audit::compute_event_hash(&ev);
        prev = ev.hash.clone();
        last = ev.hash.clone();
        let raw = serde_json::to_vec(&ev).unwrap();
        overwrite_row(&t.db, seq, &raw);
    }
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(4));
    assert_eq!(v.head_hash, last);
    assert_ne!(v.head_hash, read_meta(&t.db, HEAD_HASH).unwrap());
}

#[test]
fn limitation_full_rehash_with_meta_rewrite_is_not_detectable_without_anchor() {
    // 诚实记录设计边界：拥有完整写权限者可重算整条链并改写 meta head；
    // 哈希链只能发现局部篡改，需要外部锚定 head_hash 才能防这类重写。
    let (t, events) = seed_four();
    let mut prev = String::new();
    let mut last = String::new();
    for seq in 1..=4u64 {
        let mut ev = read_event(&t.db, seq);
        ev.prev_hash = prev.clone();
        ev.action = "purge".to_string();
        ev.hash = audit::compute_event_hash(&ev);
        prev = ev.hash.clone();
        last = ev.hash.clone();
        let raw = serde_json::to_vec(&ev).unwrap();
        overwrite_row(&t.db, seq, &raw);
    }
    set_meta(&t.db, HEAD_HASH, &last);
    let v = audit::verify(&t.db);
    assert!(v.ok, "fully rewritten chain + meta is self-consistent");
    assert_eq!(v.count, 4);
    assert_eq!(v.head_hash, last);
    assert_ne!(
        v.head_hash, events[3].hash,
        "head changed, so an external anchor would detect it"
    );
}

#[test]
fn meta_head_hash_tamper_is_detected() {
    let (t, events) = seed_four();
    let forged = format!("sha256:{}", "0".repeat(64));
    set_meta(&t.db, HEAD_HASH, &forged);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 4);
    assert_eq!(v.first_bad_seq, Some(4));
    assert_eq!(v.head_hash, events[3].hash);
    // 其他 seq 的链仍完整。
}

#[test]
fn meta_head_seq_mismatch_is_detected() {
    // meta 头序号比实际行数小（尾部多出未登记的行）。
    let (t, events) = seed_four();
    set_meta(&t.db, HEAD_SEQ, "2");
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(3));
    assert_eq!(v.head_hash, events[3].hash);

    // meta 头序号比实际行数大（尾部缺行）。
    let (t, _) = seed_four();
    set_meta(&t.db, HEAD_SEQ, "6");
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(5));
}

#[test]
fn meta_head_missing_or_corrupt_is_detected() {
    // 有事件但 meta 头完全缺失 → 视作 head_seq=0 / head_hash=""，与链不一致。
    let (t, _) = seed_four();
    delete_meta(&t.db, HEAD_SEQ);
    delete_meta(&t.db, HEAD_HASH);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(1));

    // 只缺 head_hash。
    let (t, events) = seed_four();
    delete_meta(&t.db, HEAD_HASH);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(4));
    assert_eq!(v.head_hash, events[3].hash);

    // head_seq 非法（非数字）。
    let (t, events) = seed_four();
    set_meta(&t.db, HEAD_SEQ, "not-a-number");
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(0));
    assert_eq!(v.head_hash, events[3].hash);
}

#[test]
fn empty_chain_with_bogus_head_is_detected() {
    let t = new_db();
    set_meta(&t.db, HEAD_SEQ, "0");
    set_meta(&t.db, HEAD_HASH, "sha256:deadbeef");
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 0);
    assert_eq!(v.first_bad_seq, Some(0));
    assert_eq!(v.head_hash, "");

    let t = new_db();
    set_meta(&t.db, HEAD_SEQ, "5");
    set_meta(&t.db, HEAD_HASH, "sha256:deadbeef");
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(1));
}

#[test]
fn extra_row_beyond_head_is_detected() {
    let (t, events) = seed_four();
    // 用正确链把第 5 条追加到表里，但把 meta 头回退到 4。
    let txn = t.db.begin_write().unwrap();
    let e5 = audit::append(&txn, &simple("remember", "id-5", 1005)).unwrap();
    txn.commit().unwrap();
    assert_eq!(e5.seq, 5);
    set_meta(&t.db, HEAD_SEQ, "4");
    set_meta(&t.db, HEAD_HASH, &events[3].hash);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.count, 5);
    assert_eq!(v.first_bad_seq, Some(5));
}

#[test]
fn seq_key_mismatch_is_detected() {
    let (t, _) = seed_four();
    let ev2 = read_event(&t.db, 2);
    let raw = serde_json::to_vec(&ev2).unwrap();
    // 把 2 号事件搬到 key=5（seq 字段仍是 2）。
    delete_row(&t.db, 2);
    overwrite_row(&t.db, 5, &raw);
    let v = audit::verify(&t.db);
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(2));
    assert_eq!(v.count, 4);
}

// ── 并发顺序 ────────────────────────────────────────────────────────────

#[test]
fn concurrent_appends_are_serialized_and_chain_verifies() {
    let dir = tempdir::TempDir::new("taodb-audit-concurrent").unwrap();
    let path = dir.path().join("taodb.redb");
    let db = Arc::new(Database::create(&path).unwrap());
    let threads = 4usize;
    let per_thread = 10usize;
    let mut handles = Vec::new();
    for thread_id in 0..threads {
        let db = Arc::clone(&db);
        handles.push(std::thread::spawn(move || {
            let mut seqs = Vec::new();
            for i in 0..per_thread {
                let txn = db.begin_write().expect("begin write");
                let event = audit::append(
                    &txn,
                    &AuditInput::new("remember", format!("actor-{thread_id}"), (thread_id * 100 + i) as i64)
                        .with_target(format!("id-{thread_id}-{i}"))
                        .with_detail(json!({"thread": thread_id, "i": i})),
                )
                .expect("append");
                txn.commit().expect("commit");
                seqs.push(event.seq);
            }
            seqs
        }));
    }
    let mut all_seqs = Vec::new();
    for handle in handles {
        all_seqs.extend(handle.join().expect("thread panicked"));
    }
    all_seqs.sort_unstable();
    let expected: Vec<u64> = (1..=(threads * per_thread) as u64).collect();
    assert_eq!(
        all_seqs, expected,
        "every appended event must get a unique contiguous seq"
    );

    let total = (threads * per_thread) as u64;
    let v = audit::verify(&db);
    assert!(v.ok, "verify after concurrent appends: {v:?}");
    assert_eq!(v.count, total);
    let events = audit::read(&db, None, 10_000);
    assert_eq!(events.len() as u64, total);
    let mut prev = String::new();
    for (i, ev) in events.iter().enumerate() {
        assert_eq!(ev.seq, i as u64 + 1);
        assert_eq!(ev.prev_hash, prev, "broken prev_hash at seq {}", ev.seq);
        assert_eq!(ev.hash, audit::compute_event_hash(ev));
        prev = ev.hash.clone();
    }
    assert_eq!(v.head_hash, events.last().unwrap().hash);
    assert_eq!(read_meta(&db, HEAD_SEQ).unwrap(), total.to_string());
    assert_eq!(read_meta(&db, HEAD_HASH).unwrap(), v.head_hash);

    // 并发写后分页读取仍然有序。
    let page = audit::read(&db, Some(25), 10);
    let page_seqs: Vec<u64> = page.iter().map(|e| e.seq).collect();
    assert_eq!(page_seqs, (26..=35).collect::<Vec<u64>>());
}

#[test]
fn many_sequential_appends_verify() {
    let t = new_db();
    for i in 1..=200u64 {
        let ev = append_one(
            &t.db,
            &AuditInput::new("remember", "agent", i as i64)
                .with_target(format!("id-{i}"))
                .with_detail(json!({"i": i})),
        );
        assert_eq!(ev.seq, i);
    }
    let v = audit::verify(&t.db);
    assert!(v.ok);
    assert_eq!(v.count, 200);
    let tail = audit::read(&t.db, Some(198), 10);
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].seq, 199);
    assert_eq!(tail[1].seq, 200);
}
