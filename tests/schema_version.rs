//! Schema-version / migration contract for v2.0 (JSON-envelope records).
//!
//! v2.0: new stores are schema 2 (`records` table keyed by ULID, value = CRC32(JSON RecordEnvelope)).
//! v1 stores (format 1 / undeclared with `memories` rows) are backed up to `taodb.redb.v1.bak` and
//! migrated in place; the legacy `memories` table is kept read-only. Future formats are rejected.

use std::collections::HashMap;
use std::path::Path;

use redb::{Database, TableDefinition};
use taodb::crc::encode_with_crc;
use taodb::model::{
    CODEC_ID, DATA_FORMAT_VERSION, ENUM_LAYOUT, LEGACY_CODEC_ID, LEGACY_DATA_FORMAT_VERSION, Memory, MemoryType,
    enum_layout_is_compatible,
};
use taodb::{Store, read_meta_for_test, remove_meta_for_test, set_meta_for_test};

fn dir() -> tempdir::TempDir {
    tempdir::TempDir::new("taodb-schema-v2").expect("tempdir")
}

fn mem(text: &str) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = 1_700_000_000_000_000_000;
    m.time.precision = "narrative".to_string();
    m
}

fn meta_map(d: &tempdir::TempDir) -> HashMap<String, String> {
    read_meta_for_test(d.path()).expect("read meta").into_iter().collect()
}

fn open_err(d: &tempdir::TempDir) -> String {
    match Store::open(d.path()) {
        Ok(_) => panic!("本应拒绝打开，实际成功"),
        Err(e) => format!("{e:#}"),
    }
}

const T_MEMORIES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("memories");
const T_SUPERSESSION: TableDefinition<&[u8], &[u8]> = TableDefinition::new("supersession");
const T_META: TableDefinition<&[u8], &[u8]> = TableDefinition::new("meta");

/// Write a legacy v1 (bincode) database directly so we can exercise the v1→v2 migration path.
fn write_v1_db(path: &Path, memories: &[Memory], edges: &[(&str, &str)], overrides: &[(&str, &str)]) {
    std::fs::create_dir_all(path).unwrap();
    let db = Database::create(path.join("taodb.redb")).unwrap();
    let txn = db.begin_write().unwrap();
    {
        let mut mt = txn.open_table(T_MEMORIES).unwrap();
        for m in memories {
            let raw = bincode::serialize(m).unwrap();
            let with_crc = encode_with_crc(&raw);
            mt.insert(m.id.to_string().as_bytes(), with_crc.as_slice()).unwrap();
        }
    }
    {
        let mut st = txn.open_table(T_SUPERSESSION).unwrap();
        for (target, sup) in edges {
            st.insert(target.as_bytes(), sup.as_bytes()).unwrap();
        }
    }
    {
        let mut meta = txn.open_table(T_META).unwrap();
        let pairs = [
            ("format", LEGACY_DATA_FORMAT_VERSION.to_string()),
            ("codec", LEGACY_CODEC_ID.to_string()),
            ("enum_layout", ENUM_LAYOUT.to_string()),
            ("written_by", "1.20.1".to_string()),
            ("written_at", "1700000000000000000".to_string()),
        ];
        for (k, v) in pairs {
            meta.insert(k.as_bytes(), v.as_bytes()).unwrap();
        }
        for (k, v) in overrides {
            meta.insert(k.as_bytes(), v.as_bytes()).unwrap();
        }
    }
    txn.commit().unwrap();
    drop(db);
}

// ── pure layout helper (kept from v1) ──

#[test]
fn layout_allows_append_rejects_reorder_and_removal() {
    assert!(enum_layout_is_compatible(ENUM_LAYOUT, ENUM_LAYOUT).is_ok());
    assert!(enum_layout_is_compatible(ENUM_LAYOUT, "Constraint=0|Narrative=1|Supersession=2|Future=3").is_ok());
    assert!(enum_layout_is_compatible("Narrative=0|Constraint=1|Supersession=2", ENUM_LAYOUT).is_err());
    assert!(enum_layout_is_compatible("Constraint=0|Supersession=1", ENUM_LAYOUT).is_err());
    assert!(enum_layout_is_compatible("", ENUM_LAYOUT).is_err());
}

// ── fresh v2 library ──

#[test]
fn declares_v2_format_on_fresh_library() {
    let d = dir();
    let s = Store::open(d.path()).unwrap();
    let fi = s.format_info();
    assert_eq!(fi.format, DATA_FORMAT_VERSION);
    assert_eq!(fi.format, 2);
    assert_eq!(fi.codec, CODEC_ID);
    assert_eq!(fi.origin, "fresh-v2", "全新库应记为 fresh-v2");
    assert!(!fi.written_by.is_empty(), "必须记录写入者版本");
    drop(s);

    let m = meta_map(&d);
    assert_eq!(m.get("format").map(String::as_str), Some("2"));
    assert_eq!(m.get("codec").map(String::as_str), Some(CODEC_ID));
    assert_eq!(m.get("schema_version").map(String::as_str), Some("2"));
    assert!(m.contains_key("written_by"));
    assert!(m.contains_key("written_at"));
    assert!(m.contains_key("timeline_sort"));
    assert!(m.contains_key("order_version"));
    assert!(!m.contains_key("migrated_from"));
}

#[test]
fn declaration_is_idempotent_across_reopen() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        assert_eq!(s.format_info().origin, "fresh-v2");
        s.put(&mem("第1回 记录")).unwrap();
    }
    let after_first = meta_map(&d);

    let s2 = Store::open(d.path()).unwrap();
    assert_eq!(s2.format_info().origin, "recorded", "第二次打开应当是「已有声明」的库");
    assert_eq!(s2.count(), 1);
    drop(s2);

    assert_eq!(
        meta_map(&d),
        after_first,
        "重复打开不得改写 meta（written_at 等必须稳定）"
    );
}

// ── reject incompatible / future / malformed formats ──

#[test]
fn rejects_format_from_the_future() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 老数据")).unwrap();
    }
    set_meta_for_test(d.path(), "format", "999").unwrap();

    let msg = open_err(&d);
    assert!(msg.contains("拒绝打开"), "错误应明确是拒绝：{msg}");
    assert!(msg.contains("999"), "必须说明库内版本：{msg}");
    assert!(
        msg.contains(&DATA_FORMAT_VERSION.to_string()),
        "必须说明本程序支持的版本：{msg}"
    );
    assert!(msg.contains("taodb.redb"), "必须给出库路径以便定位：{msg}");
}

#[test]
fn rejects_malformed_format_value() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 记录")).unwrap();
    }
    set_meta_for_test(d.path(), "format", "not-a-number").unwrap();
    let msg = open_err(&d);
    assert!(msg.contains("无法解析"), "错误应说明版本值无法解析：{msg}");
}

#[test]
fn rejects_ancient_format_zero() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 记录")).unwrap();
    }
    set_meta_for_test(d.path(), "format", "0").unwrap();
    let msg = open_err(&d);
    assert!(msg.contains("拒绝打开"), "format=0 应被拒绝：{msg}");
}

#[test]
fn rejects_unknown_codec() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 记录")).unwrap();
    }
    set_meta_for_test(d.path(), "codec", "bincode-9.9-varint").unwrap();
    let msg = open_err(&d);
    assert!(msg.contains("编码"), "错误应说明编码不匹配：{msg}");
    assert!(msg.contains("bincode-9.9-varint"), "应说明库内编码：{msg}");
}

#[test]
fn validation_runs_before_loading_data() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 记录")).unwrap();
    }
    set_meta_for_test(d.path(), "format", "999").unwrap();
    let msg = open_err(&d);
    assert!(msg.contains("拒绝打开") && msg.contains("999"), "{msg}");
}

#[test]
fn missing_optional_keys_do_not_block() {
    let d = dir();
    {
        let s = Store::open(d.path()).unwrap();
        s.put(&mem("第1回 记录")).unwrap();
    }
    // Optional / derived keys may be absent on a v2 library; open fills what it needs.
    for k in ["written_by", "written_at", "timeline_sort", "order_version"] {
        assert!(remove_meta_for_test(d.path(), k).unwrap(), "键 {k} 本应存在");
    }
    let s = Store::open(d.path()).expect("缺少可选键不应阻止打开");
    assert_eq!(s.count(), 1, "记录必须完好");
    drop(s);
    let m = meta_map(&d);
    assert_eq!(m.get("format").map(String::as_str), Some("2"));
    assert!(m.contains_key("written_by") && m.contains_key("written_at"));
}

// ── v1 → v2 migration ──

#[test]
fn v1_library_is_backed_up_and_migrated() {
    let d = dir();
    let target = mem("旧结论：用 HTTP");
    let target_id = target.id.to_string();
    let mut sup = mem("旧结论：用 HTTP");
    sup.id = ulid::Ulid::new();
    sup.memory_type = MemoryType::Supersession;
    sup.energy_floor = 0.3;
    sup.events = vec![taodb::model::Event {
        time_offset_ns: 0,
        what: format!("[SUPERSEDED {target_id}] 旧结论：用 HTTP | REASON: 改用 HTTPS"),
        who: None,
        to: None,
        with: None,
        senses: vec![],
    }];
    let sup_id = sup.id.to_string();
    let keep = mem("普通事件");
    let keep_id = keep.id.to_string();
    write_v1_db(d.path(), &[target, sup, keep], &[(&target_id, &sup_id)], &[]);

    // legacy v1 DB opens and migrates automatically (after backup)
    let s = Store::open(d.path()).expect("v1 库应能自动迁移");
    assert_eq!(s.format_info().origin, "migrated-v1");
    assert_eq!(s.format_info().format, 2);
    assert_eq!(s.count(), 3);
    let backup = d.path().join("taodb.redb.v1.bak");
    assert!(backup.is_file(), "迁移前必须生成 v1 备份文件");
    let info = s.migration_info();
    assert_eq!(info["migrated_from"].as_str(), Some("v1"));
    assert_eq!(info["backup_exists"].as_bool(), Some(true));

    // metadata projections
    let t = s.get_record(&target_id).expect("target record");
    assert_eq!(t.kind, "event");
    assert_eq!(t.status, "superseded");
    assert!(
        t.links
            .iter()
            .any(|l| l.link_type == "superseded_by" && l.target == sup_id)
    );
    assert!(t.time.recorded > 0);
    let sup_rec = s.get_record(&sup_id).expect("supersession record");
    assert_eq!(sup_rec.kind, "supersession");
    assert!(
        sup_rec
            .links
            .iter()
            .any(|l| l.link_type == "supersedes" && l.target == target_id)
    );
    let k = s.get_record(&keep_id).expect("keep record");
    assert_eq!(k.status, "active");
    assert_eq!(k.kind, "event");
    assert_eq!(k.provenance.source, "legacy");
    // legacy memories remain readable through the v1-compatible API
    assert!(s.get_by_id(&target_id).is_some());
    assert!(s.get_by_id(&sup_id).is_some());

    // audit migration event + valid chain
    let ev = s.audit_log(None, 100);
    assert_eq!(
        ev.len(),
        1,
        "迁移应写一条 migrate 审计：{:?}",
        ev.iter().map(|e| &e.action).collect::<Vec<_>>()
    );
    assert_eq!(ev[0].action, "migrate");
    assert_eq!(ev[0].detail["records"], 3);
    assert!(s.verify_audit().ok, "迁移后审计链应有效");
    drop(s);

    // reopening is idempotent: no second migration, backup preserved, origin recorded
    let before = meta_map(&d);
    let s2 = Store::open(d.path()).unwrap();
    assert_eq!(s2.format_info().origin, "recorded");
    assert_eq!(s2.count(), 3);
    assert_eq!(
        s2.audit_log(None, 100).iter().filter(|e| e.action == "migrate").count(),
        1
    );
    drop(s2);
    assert_eq!(meta_map(&d), before, "重复打开不得改写 meta");
    assert!(backup.is_file());
}

#[test]
fn rejects_incompatible_enum_layout_on_v1_migration() {
    let d = dir();
    let m = mem("第1回 记录");
    write_v1_db(
        d.path(),
        &[m],
        &[],
        &[("enum_layout", "Constraint=0|Narrative=1|Injected=2")],
    );
    let msg = open_err(&d);
    assert!(msg.contains("枚举布局不兼容"), "错误应说明枚举布局不兼容：{msg}");
    assert!(
        !d.path().join("taodb.redb.v1.bak").exists(),
        "布局不兼容时不应开始迁移/备份"
    );
}

#[test]
fn accepts_enum_extended_at_the_end_on_v1_migration() {
    let d = dir();
    let m = mem("第1回 记录");
    write_v1_db(
        d.path(),
        &[m],
        &[],
        &[("enum_layout", "Constraint=0|Narrative=1|Supersession=2|Future=3")],
    );
    let s = Store::open(d.path()).expect("末尾追加变体的旧库应可迁移");
    assert_eq!(s.count(), 1);
    assert_eq!(s.format_info().origin, "migrated-v1");
}

#[test]
fn rejects_unknown_codec_on_v1_migration() {
    let d = dir();
    let m = mem("第1回 记录");
    write_v1_db(d.path(), &[m], &[], &[("codec", "bincode-9.9-varint")]);
    let msg = open_err(&d);
    assert!(msg.contains("编码"), "错误应说明编码不匹配：{msg}");
}
