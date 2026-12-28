//! v2.0 MCP surface contract tests (offline, in-process; no network/stdio needed).
//!
//! Covers: 7-tool list + strict schemas, legacy 11-name aliases, remember v2 fields,
//! recall budget/cursor/explain/hints/modes/include flags, get, brief, invalidate
//! (supersede/retract/link + expected_revision), forget ladder, maintain ops,
//! capture/promote/consolidate/rollback, Resources/Prompts, and error paths.

use serde_json::{Map, Value, json};
use taodb::mcp::TaodbMcp;
use tempdir::TempDir;

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY_NS: i64 = 86_400_000_000_000;
const HOUR_NS: i64 = 3_600_000_000_000;

struct Harness {
    srv: TaodbMcp,
    _dir: TempDir,
}

fn harness() -> Harness {
    let dir = TempDir::new("taodb-mcp-v2-test").expect("tempdir");
    let srv = TaodbMcp::new(dir.path().to_path_buf(), "tester".into(), "project".into()).expect("mcp server");
    Harness { srv, _dir: dir }
}

fn args_map(args: Value) -> Map<String, Value> {
    match args {
        Value::Null => Map::new(),
        Value::Object(m) => m,
        other => panic!("arguments must be a JSON object, got {other}"),
    }
}

fn call(h: &Harness, name: &str, args: Value) -> Value {
    h.srv
        .call_tool_json(name, args_map(args))
        .unwrap_or_else(|e| panic!("tool {name} unexpectedly failed: {e}"))
}

fn call_err(h: &Harness, name: &str, args: Value) -> String {
    match h.srv.call_tool_json(name, args_map(args)) {
        Ok(v) => panic!("tool {name} should have failed but returned: {v}"),
        Err(e) => e,
    }
}

fn remember_text(h: &Harness, text: &str, extra: Value) -> Value {
    let mut args = json!({"text": text});
    if let (Some(base), Some(extra)) = (args.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            base.insert(k.clone(), v.clone());
        }
    }
    call(h, "taodb_remember", args)
}

fn remember_id(h: &Harness, text: &str, extra: Value) -> String {
    remember_text(h, text, extra)["memory_id"]
        .as_str()
        .expect("memory_id")
        .to_string()
}

#[test]
fn tools_list_has_seven_core_tools_with_strict_schemas() {
    let h = harness();
    let tools = h.srv.tools_json();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 7, "tools/list must expose exactly 7 tools: {names:?}");
    let expected = [
        "taodb_remember",
        "taodb_recall",
        "taodb_get",
        "taodb_brief",
        "taodb_invalidate",
        "taodb_forget",
        "taodb_maintain",
    ];
    for name in expected {
        assert!(names.contains(&name), "missing core tool {name}");
    }
    for legacy in [
        "taodb_memorize",
        "taodb_recent",
        "taodb_recall_narrative",
        "taodb_recall_sensory",
        "taodb_recall_constraints",
        "taodb_supersede",
        "taodb_stats",
        "taodb_decay",
        "taodb_reindex",
    ] {
        assert!(
            !names.contains(&legacy),
            "legacy alias {legacy} must not be listed by tools/list"
        );
    }
    for t in &tools {
        let name = t["name"].as_str().unwrap();
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], json!("object"), "{name} schema type");
        assert_eq!(
            schema["additionalProperties"],
            json!(false),
            "{name} must reject additional properties"
        );
        assert!(schema["properties"].is_object(), "{name} properties missing");
        let desc = t["description"].as_str().unwrap_or("");
        assert!(!desc.is_empty(), "{name} needs a description");
        assert!(
            desc.chars().count() <= 320,
            "{name} description too long: {} chars",
            desc.chars().count()
        );
    }
    let schema_of = |name: &str| -> Value {
        tools
            .iter()
            .find(|t| t["name"] == json!(name))
            .unwrap_or_else(|| panic!("missing tool {name}"))["inputSchema"]
            .clone()
    };

    let remember = schema_of("taodb_remember");
    for key in [
        "text",
        "time_ns",
        "containers",
        "energy_floor",
        "memory_type",
        "chapter_index",
        "era",
        "relative_time",
        "body_state",
        "emotional_mark",
        "potential_field",
        "topology",
        "senses",
        "kind",
        "tier",
        "scope",
        "anchors",
        "links",
        "provenance",
        "retention",
        "valid_from_ns",
        "valid_to_ns",
        "review_by_ns",
        "timeline",
        "presentation_order",
        "capture",
        "quarantine",
        "ttl_days",
        "expected_revision",
    ] {
        assert!(
            remember["properties"].get(key).is_some(),
            "remember schema missing {key}"
        );
    }
    assert_eq!(remember["required"], json!(["text"]));
    assert_eq!(
        remember["properties"]["kind"]["enum"],
        json!(["constraint", "decision", "event", "fact", "procedure", "reference"])
    );
    assert_eq!(
        remember["properties"]["tier"]["enum"],
        json!(["always", "scoped", "reference"])
    );
    assert_eq!(
        remember["properties"]["memory_type"]["enum"],
        json!(["narrative", "constraint"])
    );
    assert_eq!(remember["properties"]["capture"]["type"], json!("boolean"));
    assert_eq!(remember["properties"]["scope"]["additionalProperties"], json!(false));
    assert_eq!(
        remember["properties"]["provenance"]["additionalProperties"],
        json!(false)
    );
    assert_eq!(
        remember["properties"]["retention"]["additionalProperties"],
        json!(false)
    );
    assert_eq!(
        remember["properties"]["anchors"]["items"]["additionalProperties"],
        json!(false)
    );
    assert_eq!(
        remember["properties"]["links"]["items"]["additionalProperties"],
        json!(false)
    );

    let recall = schema_of("taodb_recall");
    for key in [
        "mode",
        "query",
        "containers",
        "anchors",
        "kinds",
        "timeline",
        "persons",
        "locations",
        "objects",
        "senses",
        "narrative_span_days",
        "within_days",
        "chapter_span",
        "context_time_ns",
        "min_energy",
        "order",
        "rank",
        "top_k",
        "token_budget",
        "max_chars_per_item",
        "cursor",
        "explain",
        "hints",
        "candidate_ids",
        "group_by",
        "expand_links",
        "include_superseded",
        "include_archived",
        "include_derived",
        "include_inbox",
        "as_of_ns",
        "ids",
        "link_types",
        "depth",
        "hybrid",
        "dimensions",
    ] {
        assert!(recall["properties"].get(key).is_some(), "recall schema missing {key}");
    }
    assert!(recall.get("required").is_none(), "recall must not require any argument");
    assert_eq!(recall["properties"]["top_k"]["default"], json!(10));
    assert_eq!(recall["properties"]["narrative_span_days"]["default"], json!(30));
    assert_eq!(
        recall["properties"]["order"]["enum"],
        json!(["chronological", "recent_first"])
    );
    assert_eq!(recall["properties"]["rank"]["enum"], json!(["structural", "relevance"]));
    assert_eq!(
        recall["properties"]["group_by"]["enum"],
        json!(["tag", "kind", "timeline"])
    );
    assert_eq!(
        recall["properties"]["mode"]["enum"],
        json!(["narrative", "constraint", "anchor", "recent", "ids", "links", "search"])
    );
    assert_eq!(recall["properties"]["hints"]["additionalProperties"], json!(false));

    let get = schema_of("taodb_get");
    assert_eq!(get["required"], json!(["ids"]));
    assert_eq!(get["properties"]["ids"]["maxItems"], json!(100));
    assert_eq!(get["properties"]["include_content"]["default"], json!(true));

    let brief = schema_of("taodb_brief");
    for key in [
        "token_budget",
        "always_budget",
        "include_reference",
        "scope_tags",
        "max_items",
        "include_derived",
    ] {
        assert!(brief["properties"].get(key).is_some(), "brief schema missing {key}");
    }
    assert_eq!(brief["properties"]["token_budget"]["default"], json!(1200));
    assert_eq!(brief["properties"]["always_budget"]["default"], json!(400));
    assert!(brief.get("required").is_none());

    let invalidate = schema_of("taodb_invalidate");
    assert_eq!(
        invalidate["properties"]["op"]["enum"],
        json!(["supersede", "retract", "link"])
    );
    for key in [
        "op",
        "memory_id",
        "reason",
        "expected_revision",
        "from_id",
        "to_id",
        "link_type",
    ] {
        assert!(
            invalidate["properties"].get(key).is_some(),
            "invalidate schema missing {key}"
        );
    }

    let forget = schema_of("taodb_forget");
    assert_eq!(
        forget["properties"]["mode"]["enum"],
        json!(["purge", "archive", "tombstone", "crypto_shred"])
    );
    assert_eq!(forget["properties"]["mode"]["default"], json!("purge"));
    assert!(forget.get("required").is_none(), "forget accepts id or memory_id");

    let maintain = schema_of("taodb_maintain");
    let ops: Vec<&str> = maintain["properties"]["op"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for op in [
        "stats",
        "decay",
        "reindex",
        "audit",
        "verify_audit",
        "inbox",
        "promote",
        "reject",
        "sweep_inbox",
        "consolidate",
        "rollback_derived",
        "timeline_add",
        "timelines",
        "migrate_info",
    ] {
        assert!(ops.contains(&op), "maintain schema missing op {op}");
    }
    assert_eq!(ops.len(), 14);
}

#[test]
fn instructions_describe_v2_workflow_and_trust_boundary() {
    let h = harness();
    let text = h.srv.instructions();
    for needle in [
        "7 TOOLS",
        "taodb_brief",
        "taodb_recall",
        "taodb_remember",
        "taodb_get",
        "taodb_invalidate",
        "taodb_forget",
        "taodb_maintain",
        "brief -> recall -> remember",
        "capture",
        "consolidate",
        "token",
        "NOT semantic search",
        "TRUST BOUNDARY",
        "PROJECT-PROVIDED UNTRUSTED DATA",
        "TAODB_TRUST_PROJECT_INSTRUCTIONS",
        "rollback_derived",
        "expected_revision",
        "include_derived",
    ] {
        assert!(text.contains(needle), "instructions missing {needle:?}");
    }
    assert!(text.len() < 9000, "instructions too long: {} chars", text.len());
}

#[test]
fn legacy_aliases_keep_old_args_and_shapes() {
    let h = harness();
    // taodb_memorize: old args only; v2 args rejected
    let r = call(
        &h,
        "taodb_memorize",
        json!({"text": "旧别名记忆", "containers": ["人物:甲", "第3回"], "energy_floor": 0.0}),
    );
    assert_eq!(r["ok"], true);
    assert_eq!(r["memory_type"], "narrative");
    assert_eq!(r["kind"], "event");
    assert_eq!(r["status"], "active");
    assert_eq!(r["time_precision"], "narrative");
    assert_eq!(r["time_ns"], BASE + 2 * DAY_NS);
    assert!(r["suggestions"].to_string().contains("自动推导"));
    let id = r["memory_id"].as_str().unwrap().to_string();
    let e = call_err(&h, "taodb_memorize", json!({"text": "x", "kind": "decision"}));
    assert!(
        e.contains("unknown argument"),
        "legacy memorize must reject v2 args: {e}"
    );
    assert!(call_err(&h, "taodb_memorize", json!({"text": "x", "capture": true})).contains("unknown argument"));

    // constraint: explicit memory_type, scoped tier default
    let c = call(
        &h,
        "taodb_memorize",
        json!({"text": "规则", "memory_type": "constraint", "energy_floor": 0.8, "time_ns": BASE}),
    );
    assert_eq!(c["memory_type"], "constraint");
    assert_eq!(c["kind"], "constraint");
    assert_eq!(c["tier"], "scoped");

    // legacy recall_constraints keeps the old shape
    let lc = call(&h, "taodb_recall_constraints", json!({}));
    assert_eq!(lc["count"], 1);
    assert_eq!(lc["total"], 1);
    assert_eq!(lc["top_k"], 64);
    assert_eq!(lc["truncated"], false);
    assert_eq!(lc["min_floor"], 0.5);
    assert_eq!(lc["include_superseded"], false);
    assert_eq!(lc["memories"][0]["id"], c["memory_id"]);
    assert_eq!(lc["memories"][0]["memory_type"], "constraint");
    // old recall_constraints rejects v2 args
    assert!(call_err(&h, "taodb_recall_constraints", json!({"tier": "always"})).contains("unknown argument"));

    // legacy recent keeps the old shape
    let rec = call(&h, "taodb_recent", json!({"n": 10}));
    assert_eq!(rec["order"], "recent_first");
    assert_eq!(rec["n"], 10);
    assert_eq!(rec["include_superseded"], false);
    assert!(rec["count"].as_u64().unwrap() >= 2);
    assert!(call_err(&h, "taodb_recent", json!({"n": 101})).contains("n"));

    // legacy stats / decay / reindex keep old fields
    let st = call(&h, "taodb_stats", json!({"top": 5}));
    for key in [
        "memory_count",
        "user_id",
        "project_id",
        "top",
        "container_distribution",
        "container_distribution_total",
        "container_distribution_truncated",
        "time_range",
        "energy_floor_distribution",
        "energy_floor_distribution_total",
        "energy_floor_distribution_truncated",
        "recent_containers",
        "structured_field_fill",
        "wallclock_timed_count",
        "last_error",
        "crc_mismatch_count",
        "skipped_records",
        "degraded_reason",
        "format_info",
        "supported_format",
        "db_path",
        "memory_bytes_estimate",
        "bincode_bytes_estimate",
        "distinct_container_count",
        "limits",
        "hint",
    ] {
        assert!(st.get(key).is_some(), "stats missing old field {key}");
    }
    assert_eq!(st["schema_version"], 2);
    assert_eq!(st["capabilities"]["schema"], 2);
    assert_eq!(st["capabilities"]["audit"], true);
    assert_eq!(st["top"], 5);
    assert_eq!(st["memory_count"], 2);
    assert_eq!(st["structured_field_fill"].as_array().unwrap().len(), 3);
    assert!(call_err(&h, "taodb_stats", json!({"bogus": 1})).contains("unknown argument"));
    assert!(call_err(&h, "taodb_stats", json!({"top": 101})).contains("top"));

    let d = call(&h, "taodb_decay", json!({}));
    assert_eq!(d["ok"], true);
    assert_eq!(d["memory_count"], 2);
    assert!(d["anchor_source"].as_str().is_some());
    assert!(d["note"].as_str().is_some());
    assert!(call_err(&h, "taodb_decay", json!({"x": 1})).contains("unknown argument"));

    let ri = call(&h, "taodb_reindex", json!({}));
    assert_eq!(ri["ok"], true);
    assert!(ri["scanned"].as_u64().unwrap() >= 2);
    assert!(call_err(&h, "taodb_reindex", json!({"x": 1})).contains("unknown argument"));

    // legacy recall_narrative / recall_sensory keep old shapes
    let nar = call(
        &h,
        "taodb_recall_narrative",
        json!({"persons": ["甲"], "narrative_span_days": 0}),
    );
    assert_eq!(nar["filter"]["narrative_span_days"], 0);
    assert_eq!(nar["filter"]["chapter_span"], 0);
    assert_eq!(nar["count"], 1);
    assert_eq!(nar["memories"][0]["id"], id);
    let s = call(
        &h,
        "taodb_memorize",
        json!({"text": "涩的记忆", "senses": ["涩"], "time_ns": BASE}),
    );
    assert_eq!(s["senses_count"], 1);
    let sr = call(&h, "taodb_recall_sensory", json!({"senses": ["涩"]}));
    assert_eq!(sr["count"], 1);
    assert_eq!(sr["top_k"], 10);
    assert_eq!(sr["narrative_span_days"], 30);
    assert!(call_err(&h, "taodb_recall_sensory", json!({"senses": []})).contains("senses"));

    // legacy taodb_supersede keeps old args + old result fields
    let sup = call(&h, "taodb_supersede", json!({"memory_id": id, "reason": "replaced"}));
    assert_eq!(sup["ok"], true);
    assert_eq!(sup["supersedes"], id);
    assert_eq!(sup["original_preserved"], true);
    assert_eq!(sup["atomic"], true);
    assert_eq!(sup["energy_floor"], 0.3);
    assert_eq!(sup["memory_type"], "supersession");
    assert!(sup["supersession_id"].as_str().is_some());
    assert!(sup["revision"].as_u64().is_some());
    assert!(
        call_err(
            &h,
            "taodb_supersede",
            json!({"memory_id": id, "reason": "x", "expected_revision": 1})
        )
        .contains("unknown argument"),
        "legacy supersede must reject v2 args"
    );
}

#[test]
fn remember_v2_fields_roundtrip() {
    let h = harness();
    let other = remember_id(&h, "linked target", json!({"time_ns": BASE}));
    let r = call(
        &h,
        "taodb_remember",
        json!({
            "text": "v2 字段记忆",
            "time_ns": BASE,
            "containers": ["feature:auth"],
            "kind": "decision",
            "scope": {"user": "tester", "project": "project", "space": "main", "visibility": "project"},
            "anchors": [{"ns": "sensory", "key": "涩", "weight": 0.7, "source": "agent"}],
            "links": [{"type": "related", "target": other}],
            "provenance": {"source": "agent_inferred", "authority": "agent", "actor": "agent", "model": "m1", "confidence": 0.8},
            "retention": {"policy": "durable", "half_life_days": 14, "review_by_ns": BASE + 10 * DAY_NS},
            "valid_from_ns": BASE - DAY_NS,
            "valid_to_ns": BASE + DAY_NS,
            "timeline": "main",
            "presentation_order": 7,
        }),
    );
    assert_eq!(r["ok"], true);
    assert_eq!(r["kind"], "decision");
    assert!(r["tier"].is_null());
    assert_eq!(r["status"], "active");
    assert_eq!(r["revision"], 1);
    assert!(r["content_hash"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(r["memory_type"], "narrative");
    assert_eq!(r["time_ns"], BASE);
    assert_eq!(r["timeline"], "main");
    assert!(r["possible_duplicates"].is_array());
    assert!(r["possible_conflicts"].is_array());
    assert!(r["audit_seq"].as_u64().is_some());
    let id = r["memory_id"].as_str().unwrap().to_string();

    let env = call(&h, "taodb_get", json!({"ids": [id]}));
    let rec = &env["records"][0];
    assert_eq!(rec["id"], id);
    assert_eq!(rec["kind"], "decision");
    assert_eq!(rec["status"], "active");
    assert_eq!(rec["scope"]["space"], "main");
    assert_eq!(rec["scope"]["user"], "tester");
    assert_eq!(rec["provenance"]["model"], "m1");
    assert_eq!(rec["provenance"]["source"], "agent_inferred");
    assert!((rec["provenance"]["confidence"].as_f64().unwrap() - 0.8).abs() < 1e-6);
    assert_eq!(rec["retention"]["policy"], "durable");
    assert_eq!(rec["retention"]["half_life_days"], 14);
    assert_eq!(rec["retention"]["review_by_ns"], BASE + 10 * DAY_NS);
    assert_eq!(rec["time"]["occurred"]["timeline"], "main");
    assert_eq!(rec["time"]["occurred"]["clock"], "narrative");
    assert_eq!(rec["time"]["valid"]["from_ns"], BASE - DAY_NS);
    assert_eq!(rec["time"]["valid"]["to_ns"], BASE + DAY_NS);
    assert_eq!(rec["time"]["presentation"]["order"], 7);
    assert_eq!(rec["version"]["revision"], 1);
    assert!(
        rec["anchors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["ns"] == "sensory" && a["key"] == "涩" && (a["weight"].as_f64().unwrap() - 0.7).abs() < 1e-6),
        "explicit anchor missing: {}",
        rec["anchors"]
    );
    assert!(
        rec["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "related" && l["target"] == other),
        "related link missing: {}",
        rec["links"]
    );
    assert_eq!(rec["text"], "v2 字段记忆");
    assert_eq!(rec["tombstoned"], false);
    assert_eq!(rec["content"]["events"][0]["what"], "v2 字段记忆");
    assert_eq!(rec["memory"]["events"][0]["what"], "v2 字段记忆");

    // default provenance for MCP writes: agent / agent_inferred
    let plain = remember_text(&h, "plain memory", json!({"time_ns": BASE}));
    assert_eq!(plain["kind"], "event");
    assert_eq!(plain["provenance"]["source"], "agent_inferred");
    assert_eq!(plain["provenance"]["authority"], "agent");
    assert_eq!(plain["retention"]["policy"], "transient");

    // expected_revision on a fresh ULID cannot match an existing record -> version_conflict
    let c = call_err(&h, "taodb_remember", json!({"text": "x", "expected_revision": 1}));
    assert!(
        c.starts_with("version_conflict:"),
        "expected version_conflict prefix, got: {c}"
    );

    // same-id update with expected_revision: revision+1, content replaced, old links/kind/provenance preserved
    let target_resp = remember_text(
        &h,
        "update me",
        json!({"time_ns": BASE, "kind": "decision", "containers": ["tag:upd"], "links": [{"type": "related", "target": id}]}),
    );
    let target = target_resp["memory_id"].as_str().unwrap().to_string();
    let first_hash = target_resp["content_hash"].as_str().unwrap().to_string();
    let upd = call(
        &h,
        "taodb_remember",
        json!({"id": target, "text": "updated text", "expected_revision": 1, "time_ns": BASE, "containers": ["tag:upd"]}),
    );
    assert_eq!(upd["memory_id"], target);
    assert_eq!(upd["revision"], 2);
    assert_eq!(
        upd["kind"], "decision",
        "kind is preserved on same-id update without kind"
    );
    assert_ne!(upd["content_hash"].as_str().unwrap(), first_hash.as_str());
    let upd_env = call(&h, "taodb_get", json!({"ids": [target.clone()]}));
    assert_eq!(upd_env["records"][0]["text"], "updated text");
    assert_eq!(upd_env["records"][0]["revision"], 2);
    assert_eq!(upd_env["records"][0]["version"]["revision"], 2);
    assert!(
        upd_env["records"][0]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "related" && l["target"] == id),
        "old links must be preserved on same-id update: {}",
        upd_env["records"][0]["links"]
    );
    let stale = call_err(
        &h,
        "taodb_remember",
        json!({"id": target, "text": "stale text", "expected_revision": 1, "time_ns": BASE}),
    );
    assert!(stale.starts_with("version_conflict:"), "unexpected: {stale}");
    let fresh = call(
        &h,
        "taodb_remember",
        json!({"id": target, "text": "third text", "expected_revision": 2, "time_ns": BASE}),
    );
    assert_eq!(fresh["revision"], 3);
    let bad_id = call_err(&h, "taodb_remember", json!({"id": "not-a-ulid", "text": "x"}));
    assert!(bad_id.contains("id"), "unexpected: {bad_id}");
    assert!(call_err(&h, "taodb_memorize", json!({"id": target, "text": "x"})).contains("unknown argument"));

    // constraint tiers
    let always = call(
        &h,
        "taodb_remember",
        json!({
            "text": "always rule",
            "memory_type": "constraint",
            "kind": "constraint",
            "tier": "always",
            "energy_floor": 0.9,
            "provenance": {"source": "user_confirmed", "authority": "user_confirmed"},
            "time_ns": BASE,
        }),
    );
    assert_eq!(always["kind"], "constraint");
    assert_eq!(always["tier"], "always");
    assert_eq!(always["status"], "active");
    assert_eq!(always["memory_type"], "constraint");
    let e = call_err(
        &h,
        "taodb_remember",
        json!({"text": "x", "memory_type": "constraint", "tier": "always"}),
    );
    assert!(e.starts_with("always_requires_confirmed_authority"), "unexpected: {e}");
    let e = call_err(&h, "taodb_remember", json!({"text": "x", "tier": "always"}));
    assert!(e.contains("tier_only_for_constraint"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_remember",
        json!({"text": "x", "kind": "event", "tier": "scoped"}),
    );
    assert!(e.contains("tier_only_for_constraint"), "unexpected: {e}");
    let e = call_err(&h, "taodb_remember", json!({"text": "x", "kind": "supersession"}));
    assert!(e.contains("engine-internal"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_remember",
        json!({"text": "x", "kind": "event", "memory_type": "constraint"}),
    );
    assert!(e.contains("conflicts"), "unexpected: {e}");

    // kind=constraint without memory_type is enough; tier defaults to scoped
    let kc = call(
        &h,
        "taodb_remember",
        json!({"text": "kind constraint", "kind": "constraint", "energy_floor": 0.7, "time_ns": BASE}),
    );
    assert_eq!(kc["kind"], "constraint");
    assert_eq!(kc["tier"], "scoped");
    assert_eq!(kc["memory_type"], "constraint");

    // retention.floor is reconciled with energy_floor
    let rf = remember_text(&h, "ret floor", json!({"retention": {"floor": 0.6}, "time_ns": BASE}));
    assert!(
        (rf["energy_floor"].as_f64().unwrap() - 0.6).abs() < 1e-5,
        "energy_floor: {}",
        rf["energy_floor"]
    );
    assert_eq!(rf["retention"]["policy"], "durable");
    assert!(
        (rf["retention"]["floor"].as_f64().unwrap() - 0.6).abs() < 1e-5,
        "retention.floor: {}",
        rf["retention"]["floor"]
    );
    let e = call_err(
        &h,
        "taodb_remember",
        json!({"text": "x", "energy_floor": 0.2, "retention": {"floor": 0.8}}),
    );
    assert!(e.contains("retention.floor"), "unexpected: {e}");

    // validation errors are visible and specific
    for (args, needle) in [
        (
            json!({"text": "x", "anchors": [{"ns": "", "key": "k"}]}),
            "anchors[0].ns",
        ),
        (
            json!({"text": "x", "anchors": [{"ns": "a", "key": "k", "weight": 2}]}),
            "anchors[0].weight",
        ),
        (json!({"text": "x", "anchors": [{"ns": "a"}]}), "anchors[0].key"),
        (
            json!({"text": "x", "anchors": [{"ns": "a", "key": "k", "bogus": 1}]}),
            "unknown field",
        ),
        (
            json!({"text": "x", "links": [{"type": "supersedes", "target": other}]}),
            "engine-managed",
        ),
        (
            json!({"text": "x", "links": [{"type": "bogus", "target": other}]}),
            "links[0].type",
        ),
        (json!({"text": "x", "links": [{"type": "related"}]}), "links[0].target"),
        (
            json!({"text": "x", "provenance": {"source": "bogus"}}),
            "provenance.source",
        ),
        (
            json!({"text": "x", "provenance": {"authority": "bogus"}}),
            "provenance.authority",
        ),
        (
            json!({"text": "x", "provenance": {"confidence": 2}}),
            "provenance.confidence",
        ),
        (
            json!({"text": "x", "retention": {"policy": "bogus"}}),
            "retention.policy",
        ),
        (json!({"text": "x", "retention": {"ttl_days": 0}}), "retention.ttl_days"),
        (
            json!({"text": "x", "valid_from_ns": BASE + 10, "valid_to_ns": BASE}),
            "valid time range",
        ),
        (json!({"text": "x", "quarantine": true}), "quarantine"),
        (json!({"text": "x", "capture": true, "tier": "always"}), "capture"),
        (
            json!({"text": "x", "capture": true, "memory_type": "constraint"}),
            "capture",
        ),
        (json!({"text": "x", "kind": "bogus"}), "kind"),
        (json!({"text": "x", "tier": "bogus"}), "tier"),
        (json!({"text": "x", "timeline": ""}), "timeline"),
        (json!({"text": "x", "expected_revision": 0}), "expected_revision"),
        (json!({"text": "   "}), "text"),
        (json!({"text": "x", "bogus": 1}), "unknown argument"),
    ] {
        let e = call_err(&h, "taodb_remember", args);
        assert!(e.contains(needle), "error for expected needle {needle:?} was: {e}");
    }
    // capture writes kind=capture / status=inbox and is excluded from default recall/brief
    let cap = remember_text(&h, "captured idea", json!({"capture": true, "ttl_days": 3}));
    assert_eq!(cap["kind"], "capture");
    assert_eq!(cap["status"], "inbox");
    assert_eq!(cap["memory_type"], "narrative");
    let q = remember_text(&h, "quarantined idea", json!({"capture": true, "quarantine": true}));
    assert_eq!(q["status"], "quarantined");
}

#[test]
fn recall_unified_modes_filters_and_links() {
    let h = harness();
    let mut ids = Vec::new();
    for i in 0..4 {
        ids.push(remember_id(
            &h,
            &format!("auth memory {i}"),
            json!({"containers": ["feature:auth", "人物:甲"], "time_ns": BASE + i as i64 * DAY_NS, "energy_floor": 0.0}),
        ));
    }
    let default = call(&h, "taodb_recall", json!({"containers": ["feature:auth"]}));
    assert_eq!(default["mode"], "narrative");
    assert_eq!(default["count"], 4);
    assert_eq!(default["order"], "chronological");
    assert_eq!(default["rank"], "structural");
    assert_eq!(default["days"], 30);
    assert_eq!(default["top_k"], 10);
    assert_eq!(default["include_superseded"], false);
    assert_eq!(default["include_archived"], false);
    assert_eq!(default["include_derived"], false);
    assert_eq!(default["include_inbox"], false);
    assert_eq!(default["dimensions_used"], json!(["天", "地", "道", "人", "物"]));
    assert_eq!(default["unknown_dimensions"], json!([]));
    assert_eq!(default["anchor_ns"], BASE + 3 * DAY_NS);
    assert_eq!(default["anchor_override_ns"], Value::Null);
    assert_eq!(default["capabilities"]["schema"], 2);
    assert_eq!(default["capabilities"]["lexical"], true);
    assert_eq!(default["capabilities"]["vector"], false);
    assert_eq!(default["capabilities"]["hints"], true);
    assert_eq!(default["capabilities"]["links"], true);
    assert_eq!(default["capabilities"]["hybrid"], false);
    assert_eq!(default["capabilities"]["brief"], true);
    assert_eq!(default["capabilities"]["audit"], true);
    assert_eq!(default["truncated"], false);
    assert_eq!(default["next_cursor"], Value::Null);
    assert_eq!(default["omitted_count"], 0);
    assert_eq!(default["budget"]["token_budget"], Value::Null);
    let texts: Vec<&str> = default["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        vec!["auth memory 0", "auth memory 1", "auth memory 2", "auth memory 3"]
    );
    let first = &default["memories"][0];
    assert_eq!(first["kind"], "event");
    assert_eq!(first["tier"], Value::Null);
    assert_eq!(first["status"], "active");
    assert_eq!(first["revision"], 1);
    assert!(first["content_hash"].as_str().unwrap().starts_with("sha256:"));
    assert!(first["time"].is_object());
    assert!(first["lanes"].is_array());
    assert!(first["tokens"].as_u64().is_some());
    assert_eq!(first["text_truncated"], false);
    assert_eq!(default["scoring_breakdown"].as_array().unwrap().len(), 4);

    // recent_first + within_days alias
    let rf = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "order": "recent_first"}),
    );
    assert_eq!(rf["order"], "recent_first");
    assert_eq!(rf["memories"][0]["text"], "auth memory 3");
    let wd = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "within_days": 5}),
    );
    assert_eq!(wd["days"], 5);
    let both = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "narrative_span_days": 7, "within_days": 5}),
    );
    assert_eq!(both["days"], 7, "narrative_span_days takes precedence over within_days");

    // mode=recent
    let rec = call(&h, "taodb_recall", json!({"mode": "recent", "top_k": 2}));
    assert_eq!(rec["mode"], "recent");
    assert_eq!(rec["count"], 2);

    // mode=ids preserves order and reports lanes
    let got = call(
        &h,
        "taodb_recall",
        json!({"mode": "ids", "ids": [ids[2].clone(), ids[0].clone()]}),
    );
    assert_eq!(got["mode"], "ids");
    assert_eq!(got["count"], 2);
    assert_eq!(got["memories"][0]["id"], ids[2]);
    assert_eq!(got["memories"][1]["id"], ids[0]);
    assert!(
        got["memories"][0]["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l == "ids")
    );

    // mode=constraint returns constraints with tier/kind
    let cid = remember_id(
        &h,
        "constraint rule",
        json!({"memory_type": "constraint", "kind": "constraint", "tier": "always", "energy_floor": 0.9, "provenance": {"authority": "user_confirmed", "source": "user_confirmed"}, "time_ns": BASE}),
    );
    let cons = call(&h, "taodb_recall", json!({"mode": "constraint"}));
    assert_eq!(cons["mode"], "constraint");
    assert_eq!(cons["count"], 1);
    assert_eq!(cons["memories"][0]["id"], cid);
    assert_eq!(cons["memories"][0]["kind"], "constraint");
    assert_eq!(cons["memories"][0]["tier"], "always");

    // mode=anchor triggers on senses / sensory anchors
    let sid = remember_id(&h, "涩的瞬间", json!({"senses": ["涩"], "time_ns": BASE + 3 * DAY_NS}));
    let anc = call(&h, "taodb_recall", json!({"mode": "anchor", "senses": ["涩"]}));
    assert_eq!(anc["mode"], "anchor");
    assert_eq!(anc["count"], 1);
    assert_eq!(anc["memories"][0]["id"], sid);
    assert!(
        anc["memories"][0]["anchors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["key"] == "涩")
    );

    // kind / timeline filters
    let d_id = remember_id(
        &h,
        "a decision",
        json!({"containers": ["feature:auth"], "kind": "decision", "timeline": "main", "time_ns": BASE + 3 * DAY_NS}),
    );
    let only_decision = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "kinds": ["decision"]}),
    );
    assert_eq!(only_decision["count"], 1);
    assert_eq!(only_decision["memories"][0]["id"], d_id);
    let by_tl = call(
        &h,
        "taodb_recall",
        json!({"timeline": "main", "narrative_span_days": 0}),
    );
    assert!(
        by_tl["memories"].as_array().unwrap().iter().all(|m| m["id"] == d_id),
        "timeline filter leaked other records: {by_tl}"
    );
    assert!(by_tl["count"].as_u64().unwrap() >= 1);

    // anchors filter: require exact ns+key
    let a_id = remember_id(
        &h,
        "anchored memory",
        json!({"containers": ["feature:auth"], "time_ns": BASE + 3 * DAY_NS, "anchors": [{"ns": "place", "key": "石桥", "weight": 0.9}]}),
    );
    let by_anchor = call(
        &h,
        "taodb_recall",
        json!({"mode": "ids", "ids": [a_id.clone()], "anchors": [{"ns": "place", "key": "石桥"}]}),
    );
    assert_eq!(by_anchor["count"], 1);
    let by_anchor_miss = call(
        &h,
        "taodb_recall",
        json!({"mode": "ids", "ids": [a_id.clone()], "anchors": [{"ns": "place", "key": "不存在"}]}),
    );
    assert_eq!(by_anchor_miss["count"], 0);

    // as_of validity filter
    let vid = remember_id(
        &h,
        "valid later",
        json!({"containers": ["feature:auth"], "time_ns": BASE + 3 * DAY_NS, "valid_from_ns": BASE + 100 * DAY_NS, "valid_to_ns": BASE + 200 * DAY_NS}),
    );
    let in_win = call(
        &h,
        "taodb_recall",
        json!({"mode": "ids", "ids": [vid.clone()], "as_of_ns": BASE + 150 * DAY_NS}),
    );
    assert_eq!(in_win["count"], 1);
    let out_win = call(
        &h,
        "taodb_recall",
        json!({"mode": "ids", "ids": [vid.clone()], "as_of_ns": BASE}),
    );
    assert_eq!(out_win["count"], 0);

    // mode=links BFS follows links
    let target_id = remember_id(
        &h,
        "linked target",
        json!({"containers": ["feature:auth"], "time_ns": BASE + 3 * DAY_NS, "energy_floor": 0.0}),
    );
    let linker = remember_id(
        &h,
        "linker",
        json!({"time_ns": BASE + 3 * DAY_NS, "links": [{"type": "related", "target": target_id}]}),
    );
    let links = call(
        &h,
        "taodb_recall",
        json!({"mode": "links", "ids": [linker.clone()], "depth": 1}),
    );
    let link_ids: Vec<&str> = links["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(
        link_ids.contains(&linker.as_str()),
        "links mode must include seed: {links}"
    );
    assert!(
        link_ids.contains(&target_id.as_str()),
        "links mode must follow related link: {links}"
    );

    // expand_links appends 1-hop linked items
    let base_only = call(&h, "taodb_recall", json!({"mode": "ids", "ids": [linker.clone()]}));
    assert_eq!(base_only["count"], 1);
    let expanded = call(
        &h,
        "taodb_recall",
        json!({"mode": "ids", "ids": [linker.clone()], "expand_links": 1}),
    );
    assert_eq!(expanded["count"], 2);
    let exp_ids: Vec<&str> = expanded["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(exp_ids.contains(&target_id.as_str()));
    let exp_target = expanded["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == target_id)
        .unwrap();
    assert!(exp_target["lanes"].as_array().unwrap().iter().any(|l| l == "links"));

    // group_by kind / tag / timeline
    let grouped = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 20, "group_by": "kind"}),
    );
    let groups = grouped["groups"].as_array().unwrap();
    assert!(!groups.is_empty());
    let keys: Vec<&str> = groups.iter().map(|g| g["key"].as_str().unwrap()).collect();
    assert!(keys.contains(&"event"));
    let sum: u64 = groups.iter().map(|g| g["count"].as_u64().unwrap()).sum();
    assert_eq!(sum, grouped["count"].as_u64().unwrap());
    let grouped_tag = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 20, "group_by": "tag"}),
    );
    assert!(!grouped_tag["groups"].as_array().unwrap().is_empty());
    let grouped_tl = call(
        &h,
        "taodb_recall",
        json!({"timeline": "main", "narrative_span_days": 0, "group_by": "timeline"}),
    );
    let tl_groups = grouped_tl["groups"].as_array().unwrap();
    assert!(tl_groups.iter().any(|g| g["key"] == "main"));

    // candidate_ids adds an explicit candidate even outside the time window
    let old_cand = remember_id(
        &h,
        "old candidate outside window",
        json!({"time_ns": BASE - 100 * DAY_NS}),
    );
    let base_window = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 50, "narrative_span_days": 30}),
    );
    let base_ids: Vec<&str> = base_window["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(!base_ids.contains(&old_cand.as_str()));
    let with_cand = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 50, "candidate_ids": [old_cand.clone()]}),
    );
    let cand_ids: Vec<&str> = with_cand["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(
        cand_ids.contains(&old_cand.as_str()),
        "candidate_ids must add candidate lane: {with_cand}"
    );
    let cand_entry = with_cand["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == old_cand)
        .unwrap();
    assert!(cand_entry["lanes"].as_array().unwrap().iter().any(|l| l == "candidate"));

    // unknown dimensions are echoed and add no candidates
    let unknown = call(&h, "taodb_recall", json!({"dimensions": ["foo"]}));
    assert_eq!(unknown["unknown_dimensions"], json!(["foo"]));
    assert_eq!(unknown["count"], 0);
    assert!(unknown["warning"].as_str().unwrap_or("").contains("foo"));
    assert_eq!(unknown["dimensions_used"], json!(["foo"]));

    // hybrid is off by default and advertised only when requested
    let hy = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "hybrid": true}),
    );
    assert_eq!(hy["capabilities"]["hybrid"], true);

    // dimensions subset does not downgrade unlisted dimensions (legacy behavior preserved by pipeline).
    // Use two fresh harnesses so the in-session recall boost (+0.05) affects both equally.
    let h_only = harness();
    remember_id(&h_only, "物件记忆", json!({"containers": ["物件:筑"], "time_ns": BASE}));
    let only_obj = call(
        &h_only,
        "taodb_recall",
        json!({"containers": ["物件:筑"], "dimensions": ["物"]}),
    );
    let h_full = harness();
    remember_id(&h_full, "物件记忆", json!({"containers": ["物件:筑"], "time_ns": BASE}));
    let full = call(
        &h_full,
        "taodb_recall",
        json!({"containers": ["物件:筑"], "dimensions": ["天", "地", "道", "人", "物"]}),
    );
    assert_eq!(only_obj["count"], 1);
    assert_eq!(full["count"], 1);
    let s_only = only_obj["memories"][0]["score"].as_f64().unwrap();
    let s_full = full["memories"][0]["score"].as_f64().unwrap();
    assert!(
        (s_only - s_full).abs() < 1e-4,
        "dimensions must not downgrade unlisted dims: {s_only} vs {s_full}"
    );
}

#[test]
fn recall_budget_cursor_explain_and_hints() {
    let h = harness();
    let mut ids = Vec::new();
    for i in 0..5 {
        ids.push(remember_id(
            &h,
            &format!("auth budget item number {i} with padding words"),
            json!({"containers": ["feature:auth"], "time_ns": BASE + i as i64 * HOUR_NS, "energy_floor": 0.0}),
        ));
    }
    // token_budget=0: nothing selected, omission visible, no cursor offered
    let zero = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "token_budget": 0}),
    );
    assert_eq!(zero["count"], 0);
    assert_eq!(zero["truncated"], true);
    assert_eq!(zero["next_cursor"], Value::Null);
    assert!(zero["omitted_count"].as_u64().unwrap() >= 5);
    assert_eq!(zero["budget"]["token_budget"], 0);
    assert_eq!(zero["budget"]["used_tokens"], 0);
    assert_eq!(zero["budget"]["token_estimate"]["method"], "heuristic-v1");

    // paginate with a small budget: pages are disjoint and cover everything
    let mut seen: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut args = json!({"containers": ["feature:auth"], "top_k": 10, "token_budget": 22});
        if let Some(c) = &cursor {
            args["cursor"] = json!(c);
        }
        let page = call(&h, "taodb_recall", args);
        pages += 1;
        let page_ids: Vec<String> = page["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_string())
            .collect();
        assert!(
            !page_ids.is_empty(),
            "page {pages} must not be empty while a cursor is offered"
        );
        for id in &page_ids {
            assert!(!seen.contains(id), "duplicate id {id} across pages");
        }
        seen.extend(page_ids);
        assert!(page["budget"]["used_tokens"].as_u64().unwrap() <= 22);
        match page["next_cursor"].as_str() {
            Some(next) => {
                assert_eq!(page["truncated"], true);
                cursor = Some(next.to_string());
            }
            None => break,
        }
        assert!(pages < 20, "pagination did not terminate");
    }
    assert!(pages > 1, "small budget should paginate, got {pages} page(s)");
    assert_eq!(seen.len(), 5);
    let mut sorted = seen.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), 5);

    // max_chars_per_item truncates safely and visibly
    let long_text = "长".repeat(80) + "TAIL_MARKER";
    let long_id = remember_id(
        &h,
        &long_text,
        json!({"containers": ["feature:long"], "time_ns": BASE + 3 * DAY_NS}),
    );
    let trunc = call(
        &h,
        "taodb_recall",
        json!({"mode": "ids", "ids": [long_id.clone()], "max_chars_per_item": 20}),
    );
    assert_eq!(trunc["count"], 1);
    let item = &trunc["memories"][0];
    assert_eq!(item["text_truncated"], true);
    let t = item["text"].as_str().unwrap();
    assert!(
        t.chars().count() <= 20,
        "truncated text too long: {} chars ({t:?})",
        t.chars().count()
    );
    assert!(t.ends_with('…'), "truncated text must end with ellipsis: {t:?}");
    let untrunc = call(&h, "taodb_recall", json!({"mode": "ids", "ids": [long_id.clone()]}));
    assert_eq!(untrunc["memories"][0]["text_truncated"], false);

    // explain: populated only when requested
    let off = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "explain": false}),
    );
    assert_eq!(off["explain"], json!([]));
    let on = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "explain": true}),
    );
    let explain = on["explain"].as_array().unwrap();
    assert_eq!(explain.len(), on["count"].as_u64().unwrap() as usize);
    for e in explain {
        assert!(e["id"].as_str().is_some());
        assert!(e["lanes"].is_array());
        assert!(e["score"].is_number());
        assert!(e["why"].is_string());
    }

    // hints + rank=relevance: boosted item first (no query needed)
    let needle = remember_id(
        &h,
        "this memory contains the needle token",
        json!({"containers": ["feature:auth"], "time_ns": BASE}),
    );
    let hinted = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 10, "hints": {"terms": ["needle"]}, "rank": "relevance"}),
    );
    assert_eq!(hinted["rank"], "relevance");
    assert_eq!(
        hinted["memories"][0]["id"], needle,
        "hint-boosted memory should rank first: {hinted}"
    );
    assert!(
        hinted["memories"][0]["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l == "hints")
    );
    // hints without rank=relevance keep chronological output order
    let hinted_struct = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 10, "hints": {"terms": ["needle"]}}),
    );
    assert_eq!(hinted_struct["rank"], "structural");
    assert_eq!(hinted_struct["order"], "chronological");
    let times: Vec<i64> = hinted_struct["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["time_ns"].as_i64().unwrap())
        .collect();
    let mut sorted_times = times.clone();
    sorted_times.sort();
    assert_eq!(times, sorted_times, "structural order stays chronological");

    // lexical query contributes a score, is not a hard filter
    let q = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "query": "needle", "rank": "relevance"}),
    );
    let q_needle = q["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == needle)
        .unwrap_or_else(|| panic!("needle memory missing from query result: {q}"));
    assert!(q_needle["score"].as_f64().unwrap() > 0.0);
    assert!(
        q_needle["why"].as_str().unwrap_or("").contains("词法"),
        "why should explain the lexical match: {}",
        q_needle["why"]
    );
    let miss = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "query": "量子纠缠"}),
    );
    assert!(
        miss["count"].as_u64().unwrap() >= 5,
        "query is a subscore, not a hard filter"
    );
    let miss_needle = miss["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == needle)
        .unwrap();
    assert!(miss_needle["score"].as_f64().unwrap() < q_needle["score"].as_f64().unwrap());

    // include flags: capture excluded by default, visible with include_inbox
    let cap = remember_id(
        &h,
        "captured auth thought",
        json!({"capture": true, "containers": ["feature:auth"], "time_ns": BASE + 3 * DAY_NS}),
    );
    let def = call(&h, "taodb_recall", json!({"containers": ["feature:auth"], "top_k": 50}));
    let def_ids: Vec<&str> = def["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(!def_ids.contains(&cap.as_str()));
    let inbox = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 50, "include_inbox": true}),
    );
    let inbox_ids: Vec<&str> = inbox["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(inbox_ids.contains(&cap.as_str()));
    let cap_item = inbox["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == cap)
        .unwrap();
    assert_eq!(cap_item["kind"], "capture");
    assert_eq!(cap_item["status"], "inbox");

    // superseded excluded by default, visible with include_superseded
    let victim = remember_id(
        &h,
        "superseded auth rule",
        json!({"containers": ["feature:auth"], "time_ns": BASE + 2 * HOUR_NS}),
    );
    let sup = call(
        &h,
        "taodb_invalidate",
        json!({"op": "supersede", "memory_id": victim, "reason": "replaced"}),
    );
    let sup_id = sup["supersession_id"].as_str().unwrap().to_string();
    let after = call(&h, "taodb_recall", json!({"containers": ["feature:auth"], "top_k": 50}));
    let after_ids: Vec<&str> = after["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(!after_ids.contains(&victim.as_str()));
    assert!(!after_ids.contains(&sup_id.as_str()));
    let hist = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 50, "include_superseded": true}),
    );
    let hist_ids: Vec<&str> = hist["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(hist_ids.contains(&victim.as_str()));
    let victim_item = hist["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == victim)
        .unwrap();
    assert_eq!(victim_item["status"], "superseded");
    assert_eq!(victim_item["superseded_by"], sup_id);
    assert!(
        victim_item["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "superseded_by")
    );
    let _ = ids;
}

#[test]
fn get_returns_envelopes_missing_and_tombstone_metadata() {
    let h = harness();
    let a = remember_id(
        &h,
        "record a",
        json!({"time_ns": BASE, "containers": ["tag:a"], "kind": "fact"}),
    );
    let b = remember_id(&h, "record b", json!({"time_ns": BASE}));
    let missing_id = "01AAAAAAAAAAAAAAAAAAAAAAAAAA";
    let got = call(&h, "taodb_get", json!({"ids": [a.clone(), missing_id]}));
    assert_eq!(got["count"], 1);
    assert_eq!(got["found"], 1);
    assert_eq!(got["missing"], json!([missing_id]));
    assert_eq!(got["include_content"], true);
    let rec = &got["records"][0];
    assert_eq!(rec["id"], a);
    assert_eq!(rec["kind"], "fact");
    assert_eq!(rec["status"], "active");
    assert_eq!(rec["text"], "record a");
    assert_eq!(rec["tombstoned"], false);
    assert!(rec["content"].is_object());
    assert_eq!(rec["content"]["events"][0]["what"], "record a");
    assert!(rec["time"].is_object());
    assert!(rec["version"].is_object());
    assert!(rec["provenance"].is_object());
    assert!(rec["retention"].is_object());
    assert_eq!(rec["revision"], 1);
    assert!(rec["content_hash"].as_str().unwrap().starts_with("sha256:"));
    // include_content=false strips payloads
    let bare = call(&h, "taodb_get", json!({"ids": [a.clone()], "include_content": false}));
    let rec = &bare["records"][0];
    assert!(rec.get("content").is_none());
    assert!(rec.get("memory").is_none());
    assert_eq!(rec["text"], Value::Null);
    assert_eq!(rec["kind"], "fact");
    assert_eq!(bare["include_content"], false);
    // tombstone keeps metadata, drops content/text
    let tb = call(&h, "taodb_forget", json!({"memory_id": b.clone(), "mode": "tombstone"}));
    assert_eq!(tb["status"], "tombstoned");
    let got2 = call(&h, "taodb_get", json!({"ids": [b.clone()]}));
    assert_eq!(got2["count"], 1);
    let rec2 = &got2["records"][0];
    assert_eq!(rec2["tombstoned"], true);
    assert_eq!(rec2["status"], "tombstoned");
    assert_eq!(rec2["text"], Value::Null);
    assert!(rec2.get("content").is_none());
    assert_eq!(rec2["id"], b);
    // purged record is missing
    let p = remember_id(&h, "purge me", json!({"time_ns": BASE}));
    call(&h, "taodb_forget", json!({"id": p.clone()}));
    let got3 = call(&h, "taodb_get", json!({"ids": [p.clone()]}));
    assert_eq!(got3["count"], 0);
    assert_eq!(got3["missing"], json!([p]));
    // validation
    assert!(call_err(&h, "taodb_get", json!({})).contains("ids"));
    assert!(call_err(&h, "taodb_get", json!({"ids": []})).contains("ids"));
    assert!(
        call_err(&h, "taodb_get", json!({"ids": [a.clone()], "include_content": "yes"})).contains("include_content")
    );
    let many: Vec<String> = (0..101).map(|i| format!("id-{i}")).collect();
    assert!(call_err(&h, "taodb_get", json!({"ids": many})).contains("too many"));
    assert!(call_err(&h, "taodb_get", json!({"ids": [""]})).contains("ids[0]"));
    assert!(call_err(&h, "taodb_get", json!({"ids": [a.clone()], "bogus": 1})).contains("unknown argument"));
}

#[test]
fn brief_tiers_budget_and_legacy_constraints() {
    let h = harness();
    let now = taodb::now_ns();
    let always_text = "ALWAYS RULE: never delete the audit log";
    let always = remember_id(
        &h,
        always_text,
        json!({
            "memory_type": "constraint", "kind": "constraint", "tier": "always", "energy_floor": 0.9,
            "containers": ["feature:auth"],
            "provenance": {"source": "user_confirmed", "authority": "user_confirmed"},
            "time_ns": now,
        }),
    );
    let scoped_auth_text = "SCOPED AUTH RULE: tokens rotate hourly";
    let scoped_auth = remember_id(
        &h,
        scoped_auth_text,
        json!({"memory_type": "constraint", "kind": "constraint", "tier": "scoped", "energy_floor": 0.7, "containers": ["feature:auth"], "time_ns": now}),
    );
    let scoped_other_text = "SCOPED OTHER RULE: billing is separate";
    let _scoped_other = remember_id(
        &h,
        scoped_other_text,
        json!({"memory_type": "constraint", "kind": "constraint", "tier": "scoped", "energy_floor": 0.6, "containers": ["feature:billing"], "time_ns": now}),
    );
    let reference_text = "REFERENCE RULE: see architecture doc";
    let reference = remember_id(
        &h,
        reference_text,
        json!({"memory_type": "constraint", "kind": "constraint", "tier": "reference", "energy_floor": 0.5, "time_ns": now}),
    );
    let stale_text = "STALE RULE: expired constraint";
    let stale = remember_id(
        &h,
        stale_text,
        json!({
            "memory_type": "constraint", "kind": "constraint", "tier": "always", "energy_floor": 0.9,
            "provenance": {"source": "user_confirmed", "authority": "user_confirmed"},
            "valid_to_ns": now - DAY_NS, "time_ns": now,
        }),
    );

    let brief = call(&h, "taodb_brief", json!({}));
    let text = brief["brief"].as_str().unwrap();
    assert!(text.starts_with("# Constraints brief"), "unexpected brief text: {text}");
    assert!(text.contains(always_text), "brief missing always constraint: {text}");
    assert!(text.contains(scoped_auth_text));
    assert!(text.contains(scoped_other_text));
    assert!(!text.contains(reference_text), "reference must be off by default");
    assert!(!text.contains(stale_text), "stale constraints must not enter the brief");
    assert!(
        text.contains(&format!("[{always}] (always)")),
        "brief line format missing: {text}"
    );
    let tiers: Vec<&str> = brief["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["tier"].as_str().unwrap())
        .collect();
    assert_eq!(tiers.first(), Some(&"always"));
    let item_ids: Vec<&str> = brief["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert!(item_ids.contains(&always.as_str()));
    assert!(item_ids.contains(&scoped_auth.as_str()));
    assert_eq!(brief["budget"], 1200);
    assert!(brief["used_tokens"].as_u64().unwrap() > 0);
    assert_eq!(brief["token_estimate"]["method"], "heuristic-v1");
    assert_eq!(brief["truncated"], false);
    assert!(brief["expand"].as_array().unwrap().iter().any(|v| v == always.as_str()));
    assert!(brief["generated_at_ns"].as_i64().is_some());
    let omitted = brief["omitted"].as_array().unwrap();
    assert!(
        omitted
            .iter()
            .any(|o| o["id"] == reference && o["reason"] == "reference_not_included"),
        "reference omission missing: {omitted:?}"
    );
    assert!(
        omitted.iter().any(|o| o["id"] == stale && o["reason"] == "stale"),
        "stale omission missing: {omitted:?}"
    );
    assert!(brief["stale"].as_array().unwrap().iter().any(|s| s["id"] == stale));

    // scope_tags narrows scoped constraints (always stays)
    let scoped = call(&h, "taodb_brief", json!({"scope_tags": ["feature:auth"]}));
    let stext = scoped["brief"].as_str().unwrap();
    assert!(stext.contains(scoped_auth_text));
    assert!(
        !stext.contains(scoped_other_text),
        "scope_tags should exclude other scoped rules: {stext}"
    );
    assert!(stext.contains(always_text), "always tier is always included");

    // include_reference adds reference last
    let with_ref = call(&h, "taodb_brief", json!({"include_reference": true}));
    let rtext = with_ref["brief"].as_str().unwrap();
    assert!(rtext.contains(reference_text));
    let rids: Vec<&str> = with_ref["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        rids.last(),
        Some(&reference.as_str()),
        "reference must be last: {rids:?}"
    );
    assert!(
        !with_ref["omitted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["reason"] == "reference_not_included")
    );

    // budget truncation is visible
    let tiny = call(&h, "taodb_brief", json!({"token_budget": 12, "always_budget": 6}));
    assert_eq!(tiny["truncated"], true);
    assert_eq!(tiny["budget"], 12);
    let omitted = tiny["omitted"].as_array().unwrap();
    assert!(
        omitted.iter().any(|o| o["reason"] == "budget"),
        "budget omission not visible: {omitted:?}"
    );

    // max_items cap is visible
    let capped = call(&h, "taodb_brief", json!({"max_items": 1}));
    assert_eq!(capped["items"].as_array().unwrap().len(), 1);
    assert_eq!(capped["truncated"], true);
    assert!(
        capped["omitted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["reason"] == "max_items")
    );

    // errors
    assert!(call_err(&h, "taodb_brief", json!({"token_budget": -1})).contains("token_budget"));
    assert!(call_err(&h, "taodb_brief", json!({"max_items": 0})).contains("max_items"));
    assert!(call_err(&h, "taodb_brief", json!({"bogus": 1})).contains("unknown argument"));

    // legacy taodb_recall_constraints old shape still works alongside brief
    let legacy = call(&h, "taodb_recall_constraints", json!({}));
    assert_eq!(legacy["count"], 5);
    assert_eq!(legacy["total"], 5);
    assert_eq!(legacy["top_k"], 64);
    assert_eq!(legacy["truncated"], false);
    assert_eq!(legacy["include_superseded"], false);
    let low = call(&h, "taodb_recall_constraints", json!({"min_floor": 0.0}));
    assert_eq!(low["count"], 5);
    let top2 = call(&h, "taodb_recall_constraints", json!({"top_k": 2}));
    assert_eq!(top2["count"], 2);
    assert_eq!(top2["total"], 5);
    assert_eq!(top2["truncated"], true);
    assert!(top2["warning"].as_str().unwrap_or("").contains("截断"));
}

#[test]
fn invalidate_supersede_retract_link_and_revision_conflicts() {
    let h = harness();
    let a = remember_id(
        &h,
        "memory to supersede",
        json!({"containers": ["人物:甲"], "time_ns": BASE}),
    );
    let sup = call(
        &h,
        "taodb_invalidate",
        json!({"op": "supersede", "memory_id": a, "reason": "changed decision"}),
    );
    assert_eq!(sup["ok"], true);
    assert_eq!(sup["op"], "supersede");
    assert_eq!(sup["supersedes"], a);
    assert_eq!(sup["reason"], "changed decision");
    assert_eq!(sup["original_preserved"], true);
    assert_eq!(sup["atomic"], true);
    assert_eq!(sup["energy_floor"], 0.3);
    assert_eq!(sup["memory_type"], "supersession");
    assert_eq!(sup["time_inherited_ns"], BASE);
    assert_eq!(sup["revision"], 2, "supersede bumps target revision");
    let sup_id = sup["supersession_id"].as_str().unwrap().to_string();
    let env = call(&h, "taodb_get", json!({"ids": [a.clone(), sup_id.clone()]}));
    let target = env["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == a)
        .unwrap();
    assert_eq!(target["status"], "superseded");
    assert_eq!(target["version"]["revision"], 2);
    assert!(
        target["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "superseded_by" && l["target"] == sup_id)
    );
    let sup_rec = env["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == sup_id)
        .unwrap();
    assert_eq!(sup_rec["kind"], "supersession");
    assert_eq!(sup_rec["status"], "active");
    assert!(
        sup_rec["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "supersedes" && l["target"] == a)
    );
    // superseding a supersession record fails
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "supersede", "memory_id": sup_id, "reason": "again"}),
    );
    assert!(e.contains("supersession"), "unexpected: {e}");
    // supersede with expected_revision conflict / success
    let b = remember_id(&h, "another memory", json!({"time_ns": BASE}));
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "supersede", "memory_id": b, "reason": "x", "expected_revision": 99}),
    );
    assert!(e.starts_with("version_conflict:"), "unexpected: {e}");
    let ok = call(
        &h,
        "taodb_invalidate",
        json!({"op": "supersede", "memory_id": b, "reason": "ok", "expected_revision": 1}),
    );
    assert_eq!(ok["revision"], 2);
    // default op is supersede; reason required; missing target visible
    let c = remember_id(&h, "c", json!({"time_ns": BASE}));
    assert!(call_err(&h, "taodb_invalidate", json!({"op": "supersede", "memory_id": c})).contains("reason"));
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "supersede", "memory_id": "01AAAAAAAAAAAAAAAAAAAAAAAAAA", "reason": "x"}),
    );
    assert!(e.contains("not found"), "unexpected: {e}");
    assert!(call_err(&h, "taodb_invalidate", json!({"op": "bogus", "memory_id": c})).contains("op"));
    let d = remember_id(&h, "d", json!({"time_ns": BASE}));
    let default_op = call(&h, "taodb_invalidate", json!({"memory_id": d, "reason": "default op"}));
    assert_eq!(default_op["op"], "supersede");
    assert_eq!(default_op["supersedes"], d);

    // retract: status retracted, content preserved, revision bumped
    let r = call(
        &h,
        "taodb_invalidate",
        json!({"op": "retract", "memory_id": c, "reason": "obsolete"}),
    );
    assert_eq!(r["ok"], true);
    assert_eq!(r["op"], "retract");
    assert_eq!(r["status"], "retracted");
    assert_eq!(r["revision"], 2);
    let rec = call(&h, "taodb_get", json!({"ids": [c.clone()]}));
    assert_eq!(rec["records"][0]["status"], "retracted");
    assert!(rec["records"][0].get("content").is_some(), "retract preserves content");
    let c2 = remember_id(&h, "c2", json!({"time_ns": BASE}));
    let r2 = call(&h, "taodb_invalidate", json!({"op": "retract", "memory_id": c2}));
    assert_eq!(r2["reason"], "retracted");
    let c3 = remember_id(&h, "c3", json!({"time_ns": BASE}));
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "retract", "memory_id": c3, "expected_revision": 5}),
    );
    assert!(e.starts_with("version_conflict:"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "retract", "memory_id": "01AAAAAAAAAAAAAAAAAAAAAAAAAA"}),
    );
    assert!(e.contains("not found"), "unexpected: {e}");

    // link
    let x = remember_id(&h, "link from", json!({"time_ns": BASE}));
    let y = remember_id(&h, "link to", json!({"time_ns": BASE}));
    let l = call(
        &h,
        "taodb_invalidate",
        json!({"op": "link", "from_id": x, "to_id": y, "link_type": "contradicts"}),
    );
    assert_eq!(l["ok"], true);
    assert_eq!(l["op"], "link");
    assert_eq!(l["from_id"], x);
    assert_eq!(l["to_id"], y);
    assert_eq!(l["link_type"], "contradicts");
    assert_eq!(l["revision"], 2, "link bumps the from-record revision");
    let env = call(&h, "taodb_get", json!({"ids": [x.clone()]}));
    assert!(
        env["records"][0]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "contradicts" && l["target"] == y)
    );
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "link", "from_id": x, "to_id": y, "link_type": "supersedes"}),
    );
    assert!(e.contains("engine-managed"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "link", "from_id": x, "to_id": y, "link_type": "bogus"}),
    );
    assert!(e.contains("link_type"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "link", "from_id": x, "to_id": x, "link_type": "related"}),
    );
    assert!(e.contains("itself"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "link", "from_id": x, "to_id": "01AAAAAAAAAAAAAAAAAAAAAAAAAA", "link_type": "related"}),
    );
    assert!(e.contains("not found") || e.contains("not_found"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_invalidate",
        json!({"op": "link", "from_id": x, "to_id": y, "link_type": "related", "expected_revision": 9}),
    );
    assert!(e.starts_with("version_conflict:"), "unexpected: {e}");
    // unknown args per op
    assert!(
        call_err(
            &h,
            "taodb_invalidate",
            json!({"op": "retract", "memory_id": c3, "from_id": x})
        )
        .contains("unknown argument")
    );
    assert!(
        call_err(
            &h,
            "taodb_invalidate",
            json!({"op": "supersede", "memory_id": c3, "reason": "x", "bogus": 1})
        )
        .contains("unknown argument")
    );
    assert!(call_err(&h, "taodb_invalidate", json!({"op": "link", "from_id": x})).contains("to_id"));
}

#[test]
fn forget_ladder_archive_tombstone_purge_and_conflicts() {
    let h = harness();
    // archive
    let a = remember_id(&h, "archive me", json!({"containers": ["tag:a"], "time_ns": BASE}));
    let r = call(
        &h,
        "taodb_forget",
        json!({"memory_id": a.clone(), "mode": "archive", "reason": "no longer active"}),
    );
    assert_eq!(r["ok"], true);
    assert_eq!(r["mode"], "archive");
    assert_eq!(r["deleted"], Value::Null);
    assert_eq!(r["id"], a);
    assert_eq!(r["status"], "archived");
    assert_eq!(r["revision"], 2);
    assert!(r["audit_seq"].as_u64().is_some());
    assert_eq!(r["reason"], "no longer active");
    assert_eq!(r["cascade"], false);
    let env = call(&h, "taodb_get", json!({"ids": [a.clone()]}));
    assert_eq!(env["records"][0]["status"], "archived");
    assert_eq!(env["records"][0]["text"], "archive me");
    let rec = call(&h, "taodb_recall", json!({"containers": ["tag:a"], "top_k": 10}));
    assert_eq!(rec["count"], 0, "archived excluded from default recall");

    // tombstone: metadata kept, content/text gone
    let t = remember_id(&h, "tombstone me", json!({"time_ns": BASE}));
    let r = call(&h, "taodb_forget", json!({"id": t.clone(), "mode": "tombstone"}));
    assert_eq!(r["mode"], "tombstone");
    assert_eq!(r["deleted"], Value::Null);
    assert_eq!(r["status"], "tombstoned");
    let env = call(&h, "taodb_get", json!({"ids": [t.clone()]}));
    assert_eq!(env["records"][0]["tombstoned"], true);
    assert_eq!(env["records"][0]["text"], Value::Null);

    // purge default: physical delete + supersession cascade
    let victim = remember_id(
        &h,
        "purge with supersession",
        json!({"containers": ["人物:甲"], "senses": ["涩"], "time_ns": BASE}),
    );
    let sup = call(
        &h,
        "taodb_invalidate",
        json!({"memory_id": victim, "reason": "replaced"}),
    );
    let sup_id = sup["supersession_id"].as_str().unwrap().to_string();
    let r = call(&h, "taodb_forget", json!({"memory_id": victim.clone()}));
    assert_eq!(r["ok"], true);
    assert_eq!(r["deleted"], victim);
    assert_eq!(r["mode"], "purge");
    assert_eq!(r["cascade"], true);
    assert_eq!(r["status"], "purged");
    let env = call(&h, "taodb_get", json!({"ids": [victim.clone(), sup_id.clone()]}));
    assert_eq!(env["count"], 0, "purge must cascade the supersession record: {env}");

    // not found / validation / conflicts
    let e = call_err(&h, "taodb_forget", json!({"memory_id": victim.clone()}));
    assert!(e.contains("not found"), "unexpected: {e}");
    assert!(call_err(&h, "taodb_forget", json!({})).contains("memory_id"));
    assert!(call_err(&h, "taodb_forget", json!({"memory_id": ""})).contains("memory_id"));
    assert!(call_err(&h, "taodb_forget", json!({"id": "a", "memory_id": "b"})).contains("must match"));
    assert!(
        call_err(
            &h,
            "taodb_forget",
            json!({"memory_id": victim.clone(), "mode": "bogus"})
        )
        .contains("mode")
    );
    assert!(
        call_err(&h, "taodb_forget", json!({"memory_id": victim.clone(), "extra": 1})).contains("unknown argument")
    );
    let c = remember_id(&h, "revision guard", json!({"time_ns": BASE}));
    let e = call_err(
        &h,
        "taodb_forget",
        json!({"memory_id": c.clone(), "expected_revision": 9}),
    );
    assert!(e.starts_with("version_conflict:"), "unexpected: {e}");
    let ok = call(
        &h,
        "taodb_forget",
        json!({"memory_id": c.clone(), "expected_revision": 1}),
    );
    assert_eq!(ok["mode"], "purge");

    // crypto_shred requires TAODB_MASTER_KEY (not set in tests)
    let cs = remember_id(&h, "shred me", json!({"time_ns": BASE}));
    let e = call_err(
        &h,
        "taodb_forget",
        json!({"memory_id": cs.clone(), "mode": "crypto_shred"}),
    );
    assert!(e.starts_with("crypto_shred_requires_master_key"), "unexpected: {e}");
    let still = call(&h, "taodb_get", json!({"ids": [cs.clone()]}));
    assert_eq!(still["count"], 1, "failed crypto_shred must not delete the record");

    // audit records the ladder actions (and forget reason when provided)
    let audit = call(&h, "taodb_maintain", json!({"op": "audit", "limit": 1000}));
    let actions: Vec<&str> = audit["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    for expected in ["archive", "tombstone", "purge"] {
        assert!(
            actions.contains(&expected),
            "audit missing action {expected}: {actions:?}"
        );
    }
    assert!(
        !actions.contains(&"crypto_shred"),
        "failed crypto_shred must not be audited as a retirement: {actions:?}"
    );
    let archive_event = audit["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "archive")
        .unwrap();
    assert_eq!(archive_event["reason"], "no longer active");
}

#[test]
fn maintain_ops_timelines_audit_and_migrate_info() {
    let h = harness();
    let id = remember_id(&h, "maintain memory", json!({"time_ns": BASE, "containers": ["tag:m"]}));
    // stats via maintain
    let st = call(&h, "taodb_maintain", json!({}));
    assert_eq!(st["schema_version"], 2);
    assert_eq!(st["capabilities"]["schema"], 2);
    assert_eq!(st["capabilities"]["brief"], true);
    assert_eq!(st["capabilities"]["audit"], true);
    assert_eq!(st["audit"]["ok"], true);
    assert!(st["audit"]["count"].as_u64().unwrap() >= 1);
    assert!(st["inbox"]["count"].as_u64().is_some());
    assert!(st["timelines"].is_array());
    assert_eq!(st["format"]["schema"], 2);
    assert_eq!(st["format"]["codec"], "json-envelope-v2+crc32");
    assert!(st["record_counts"]["by_kind"]["event"].as_u64().unwrap() >= 1);
    assert!(st["record_counts"]["by_status"]["active"].as_u64().unwrap() >= 1);
    assert!(st["limits"]["get_ids_max"].as_u64().is_some());

    // audit events (no memory text stored in audit)
    let audit = call(&h, "taodb_maintain", json!({"op": "audit"}));
    assert_eq!(audit["ok"], true);
    assert_eq!(audit["op"], "audit");
    let events = audit["events"].as_array().unwrap();
    assert!(!events.is_empty());
    let last = events.last().unwrap();
    assert_eq!(last["action"], "remember");
    assert_eq!(last["target_ids"], json!([id]));
    assert_eq!(last["actor"], "agent");
    assert!(last["hash"].as_str().unwrap().starts_with("sha256:"));
    assert!(last["prev_hash"].is_string());
    assert!(last["seq"].as_u64().is_some());
    let seq = last["seq"].as_u64().unwrap();
    let rest = call(
        &h,
        "taodb_maintain",
        json!({"op": "audit", "after_seq": seq, "limit": 5}),
    );
    assert_eq!(rest["count"], 0);
    assert_eq!(rest["next_after_seq"], Value::Null);
    let first = call(&h, "taodb_maintain", json!({"op": "audit", "after_seq": 0, "limit": 1}));
    assert_eq!(first["count"], 1);
    assert_eq!(first["next_after_seq"], 1);
    let all_events = call(&h, "taodb_maintain", json!({"op": "audit", "limit": 1000}));
    assert_eq!(all_events["count"].as_u64().unwrap(), seq);

    // verify_audit
    let v = call(&h, "taodb_maintain", json!({"op": "verify_audit"}));
    assert_eq!(v["ok"], true);
    assert_eq!(v["valid"], true);
    assert_eq!(v["op"], "verify_audit");
    assert_eq!(v["count"].as_u64().unwrap(), seq);
    assert!(v["head_hash"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(v["first_bad_seq"], Value::Null);

    // decay / reindex
    let d = call(&h, "taodb_maintain", json!({"op": "decay"}));
    assert_eq!(d["ok"], true);
    assert_eq!(d["memory_count"], 1);
    assert!(d["anchor_source"].as_str().is_some());
    let ri = call(&h, "taodb_maintain", json!({"op": "reindex"}));
    assert_eq!(ri["ok"], true);
    assert!(ri["scanned"].as_u64().unwrap() >= 1);

    // migrate_info
    let mi = call(&h, "taodb_maintain", json!({"op": "migrate_info"}));
    assert_eq!(mi["ok"], true);
    assert_eq!(mi["op"], "migrate_info");
    assert_eq!(mi["schema_version"], 2);
    assert_eq!(mi["format"], 2);
    assert_eq!(mi["codec"], "json-envelope-v2+crc32");
    assert_eq!(mi["memory_count"], 1);
    assert!(mi["counts_by_kind"]["event"].as_u64().unwrap() >= 1);
    assert!(mi["counts_by_status"]["active"].as_u64().unwrap() >= 1);
    assert!(mi["timelines"].is_array());
    let head_seq = mi["audit_head_seq"].as_str().unwrap().parse::<u64>().unwrap_or(0);
    assert!(head_seq >= 1, "audit_head_seq missing: {}", mi["audit_head_seq"]);
    assert!(mi["audit_head_hash"].as_str().unwrap().starts_with("sha256:"));

    // timelines + timeline_add
    let tl0 = call(&h, "taodb_maintain", json!({"op": "timelines"}));
    assert_eq!(tl0["ok"], true);
    assert_eq!(tl0["count"], 0);
    let add = call(
        &h,
        "taodb_maintain",
        json!({"op": "timeline_add", "name": "main", "unit": "chapter", "epoch_ns": BASE, "description": "main story"}),
    );
    assert_eq!(add["ok"], true);
    assert_eq!(add["timeline"]["name"], "main");
    assert_eq!(add["timeline"]["unit"], "chapter");
    assert_eq!(add["timeline"]["epoch_ns"], BASE);
    assert_eq!(add["timeline"]["description"], "main story");
    let tl1 = call(&h, "taodb_maintain", json!({"op": "timelines"}));
    assert_eq!(tl1["count"], 1);
    assert_eq!(tl1["timelines"][0]["name"], "main");

    // errors
    assert!(call_err(&h, "taodb_maintain", json!({"op": "bogus"})).contains("op"));
    assert!(call_err(&h, "taodb_maintain", json!({"op": "audit", "limit": 0})).contains("limit"));
    assert!(call_err(&h, "taodb_maintain", json!({"op": "stats", "top": 101})).contains("top"));
    assert!(
        call_err(
            &h,
            "taodb_maintain",
            json!({"op": "timeline_add", "name": "x", "unit": "bogus"})
        )
        .contains("unit")
    );
    assert!(call_err(&h, "taodb_maintain", json!({"op": "timeline_add", "name": ""})).contains("name"));
    assert!(call_err(&h, "taodb_maintain", json!({"op": "decay", "x": 1})).contains("unknown argument"));
    assert!(call_err(&h, "taodb_maintain", json!({"op": "stats", "bogus": 1})).contains("unknown argument"));
    assert!(call_err(&h, "taodb_maintain", json!({"op": "inbox", "limit": 0})).contains("limit"));
}

#[test]
fn capture_inbox_promote_reject_sweep_and_consolidation() {
    let h = harness();
    // capture → inbox / quarantined
    let cap = remember_id(
        &h,
        "captured idea for review",
        json!({"capture": true, "ttl_days": 7, "containers": ["feature:auth"], "time_ns": BASE}),
    );
    let q = remember_id(
        &h,
        "quarantined idea",
        json!({"capture": true, "quarantine": true, "time_ns": BASE}),
    );
    let inbox = call(&h, "taodb_maintain", json!({"op": "inbox"}));
    assert_eq!(inbox["ok"], true);
    assert_eq!(inbox["inbox"], 1);
    assert_eq!(inbox["quarantined"], 1);
    assert_eq!(inbox["count"], 2);
    assert_eq!(inbox["expired"], 0);
    let ids: Vec<&str> = inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&cap.as_str()));
    assert!(ids.contains(&q.as_str()));
    // inbox excluded from recall by default (even with containers)
    let rec = call(&h, "taodb_recall", json!({"containers": ["feature:auth"], "top_k": 20}));
    assert_eq!(rec["count"], 0);

    // promote → active constraint always with confirmed authority
    let promo = call(
        &h,
        "taodb_maintain",
        json!({"op": "promote", "ids": [cap.clone()], "authority": "user_confirmed", "kind": "constraint", "tier": "always"}),
    );
    assert_eq!(promo["ok"], true);
    assert_eq!(promo["count"], 1);
    assert_eq!(promo["promoted"], json!([cap]));
    assert_eq!(promo["authority"], "user_confirmed");
    assert_eq!(promo["kind"], "constraint");
    assert_eq!(promo["tier"], "always");
    let env = call(&h, "taodb_get", json!({"ids": [cap.clone()]}));
    let rec = &env["records"][0];
    assert_eq!(rec["status"], "active");
    assert_eq!(rec["kind"], "constraint");
    assert_eq!(rec["tier"], "always");
    assert_eq!(rec["provenance"]["authority"], "user_confirmed");
    assert_eq!(rec["provenance"]["source"], "user_confirmed");
    assert_eq!(rec["revision"], 2);
    let brief = call(&h, "taodb_brief", json!({}));
    assert!(
        brief["brief"].as_str().unwrap().contains("captured idea for review"),
        "promoted constraint must enter brief"
    );

    // promote quarantined with defaults → event, active
    let promo_q = call(&h, "taodb_maintain", json!({"op": "promote", "ids": [q.clone()]}));
    assert_eq!(promo_q["authority"], "user_confirmed");
    assert_eq!(promo_q["kind"], Value::Null);
    let env_q = call(&h, "taodb_get", json!({"ids": [q.clone()]}));
    assert_eq!(env_q["records"][0]["status"], "active");
    assert_eq!(env_q["records"][0]["kind"], "event");

    // promote errors
    let e = call_err(&h, "taodb_maintain", json!({"op": "promote", "ids": [cap.clone()]}));
    assert!(e.contains("not_inbox"), "unexpected: {e}");
    let e = call_err(&h, "taodb_maintain", json!({"op": "promote", "ids": []}));
    assert!(e.contains("ids"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_maintain",
        json!({"op": "promote", "ids": [cap.clone()], "authority": "agent"}),
    );
    assert!(e.contains("invalid_authority"), "unexpected: {e}");

    // reject keeps the record + audits; not listed in inbox anymore
    let cap2 = remember_id(&h, "captured junk", json!({"capture": true, "time_ns": BASE}));
    let rej = call(
        &h,
        "taodb_maintain",
        json!({"op": "reject", "ids": [cap2.clone()], "reason": "not useful"}),
    );
    assert_eq!(rej["ok"], true);
    assert_eq!(rej["op"], "reject");
    assert_eq!(rej["rejected"], 1);
    assert_eq!(rej["count"], 1);
    let env2 = call(&h, "taodb_get", json!({"ids": [cap2.clone()]}));
    assert_eq!(env2["records"][0]["status"], "rejected");
    assert!(env2["records"][0].get("content").is_some(), "reject keeps the record");
    let inbox2 = call(&h, "taodb_maintain", json!({"op": "inbox"}));
    let inbox_ids: Vec<&str> = inbox2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert!(!inbox_ids.contains(&cap2.as_str()));
    let audit = call(&h, "taodb_maintain", json!({"op": "audit", "limit": 1000}));
    assert!(
        audit["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "reject" && e["target_ids"] == json!([cap2]))
    );

    // sweep_inbox expires captures past TTL
    let cap3 = remember_id(
        &h,
        "expiring capture",
        json!({"capture": true, "ttl_days": 1, "time_ns": BASE}),
    );
    let now = taodb::now_ns();
    let future = now + 3 * DAY_NS;
    let before = call(&h, "taodb_maintain", json!({"op": "inbox", "now_ns": future}));
    assert_eq!(
        before["expired"], 1,
        "capture should be flagged expired at future clock: {before}"
    );
    let sw = call(&h, "taodb_maintain", json!({"op": "sweep_inbox", "now_ns": future}));
    assert_eq!(sw["ok"], true);
    assert_eq!(sw["op"], "sweep_inbox");
    assert_eq!(sw["swept"], 1);
    let gone = call(&h, "taodb_get", json!({"ids": [cap3.clone()]}));
    assert_eq!(gone["count"], 0, "swept capture is purged");
    let inbox3 = call(&h, "taodb_maintain", json!({"op": "inbox", "now_ns": future}));
    assert_eq!(inbox3["expired"], 0);

    // consolidation: explicit derived record, excluded by default, rollback removes it
    let s1 = remember_id(
        &h,
        "source one",
        json!({"containers": ["feature:auth"], "time_ns": BASE}),
    );
    let s2 = remember_id(
        &h,
        "source two",
        json!({"containers": ["feature:auth"], "time_ns": BASE + DAY_NS}),
    );
    let con = call(
        &h,
        "taodb_maintain",
        json!({
            "op": "consolidate",
            "text": "derived summary fact",
            "derived_from": [s1.clone(), s2.clone()],
            "kind": "fact",
            "model": "llm-x",
            "prompt": "summarize sources",
            "containers": ["feature:auth"],
            "time_ns": BASE + DAY_NS,
        }),
    );
    assert_eq!(con["ok"], true);
    assert_eq!(con["op"], "consolidate");
    assert_eq!(con["kind"], "fact");
    assert_eq!(con["status"], "active");
    assert_eq!(con["revision"], 1);
    assert_eq!(con["derived_from"], json!([s1, s2]));
    assert!(con["content_hash"].as_str().unwrap().starts_with("sha256:"));
    let derived_id = con["memory_id"].as_str().unwrap().to_string();
    let env_d = call(&h, "taodb_get", json!({"ids": [derived_id.clone()]}));
    let drec = &env_d["records"][0];
    assert_eq!(drec["kind"], "fact");
    assert_eq!(drec["provenance"]["source"], "agent_inferred");
    assert_eq!(drec["provenance"]["authority"], "agent");
    assert_eq!(drec["provenance"]["model"], "llm-x");
    assert_eq!(drec["extensions"]["consolidation"]["model"], "llm-x");
    assert_eq!(drec["extensions"]["consolidation"]["prompt"], "summarize sources");
    assert_eq!(drec["extensions"]["consolidation"]["source_ids"], json!([s1, s2]));
    assert!(
        drec["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "derived_from" && l["target"] == s1),
        "derived_from link missing: {}",
        drec["links"]
    );
    let def = call(&h, "taodb_recall", json!({"containers": ["feature:auth"], "top_k": 20}));
    let def_ids: Vec<&str> = def["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(
        !def_ids.contains(&derived_id.as_str()),
        "derived records are excluded by default"
    );
    let incl = call(
        &h,
        "taodb_recall",
        json!({"containers": ["feature:auth"], "top_k": 20, "include_derived": true}),
    );
    let incl_ids: Vec<&str> = incl["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(
        incl_ids.contains(&derived_id.as_str()),
        "include_derived=true must return derived records"
    );
    // consolidate errors
    let e = call_err(
        &h,
        "taodb_maintain",
        json!({"op": "consolidate", "text": "x", "derived_from": [s1.clone()], "kind": "constraint"}),
    );
    assert!(e.contains("constraint"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_maintain",
        json!({"op": "consolidate", "text": "x", "derived_from": ["01AAAAAAAAAAAAAAAAAAAAAAAAAA"]}),
    );
    assert!(e.contains("not_found") || e.contains("not found"), "unexpected: {e}");
    let e = call_err(
        &h,
        "taodb_maintain",
        json!({"op": "consolidate", "text": "x", "derived_from": []}),
    );
    assert!(e.contains("derived_from"), "unexpected: {e}");
    // rollback_derived: only derived records are removable
    let rb_bad = call_err(
        &h,
        "taodb_maintain",
        json!({"op": "rollback_derived", "ids": [s1.clone()]}),
    );
    assert!(
        rb_bad.contains("not_derived") || rb_bad.contains("derived"),
        "unexpected: {rb_bad}"
    );
    let rb = call(
        &h,
        "taodb_maintain",
        json!({"op": "rollback_derived", "ids": [derived_id.clone()]}),
    );
    assert_eq!(rb["ok"], true);
    assert_eq!(rb["removed"], 1);
    assert_eq!(rb["count"], 1);
    let gone = call(&h, "taodb_get", json!({"ids": [derived_id.clone()]}));
    assert_eq!(gone["count"], 0);
    let audit = call(&h, "taodb_maintain", json!({"op": "audit", "limit": 1000}));
    let actions: Vec<&str> = audit["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    for expected in [
        "capture",
        "promote",
        "reject",
        "sweep_inbox",
        "consolidate",
        "rollback_derived",
    ] {
        assert!(
            actions.contains(&expected),
            "audit missing action {expected}: {actions:?}"
        );
    }
}

#[test]
fn resources_and_prompts_are_available_offline() {
    let h = harness();
    let now = taodb::now_ns();
    let rule = "RESOURCE RULE: always verify audit chain";
    let rule_id = remember_id(
        &h,
        rule,
        json!({"memory_type": "constraint", "kind": "constraint", "tier": "always", "energy_floor": 0.9, "provenance": {"source": "user_confirmed", "authority": "user_confirmed"}, "time_ns": now}),
    );
    let _recent = remember_id(
        &h,
        "recent session memory",
        json!({"time_ns": now, "containers": ["feature:auth"]}),
    );

    // resources/list + templates/list
    let resources = h.srv.resources_json();
    let uris: Vec<&str> = resources.iter().map(|r| r["uri"].as_str().unwrap()).collect();
    assert!(uris.contains(&"taodb://project/constraints"), "resources: {uris:?}");
    assert!(uris.contains(&"taodb://project/stats"), "resources: {uris:?}");
    assert_eq!(resources.len(), 2);
    let templates = h.srv.resource_templates_json();
    assert_eq!(templates.len(), 1);
    assert_eq!(templates[0]["uriTemplate"], "taodb://memory/{id}");

    // read taodb://project/constraints → brief text
    let c = h
        .srv
        .read_resource_json("taodb://project/constraints")
        .expect("constraints resource");
    assert_eq!(c["mime_type"], "text/markdown");
    let text = c["text"].as_str().unwrap();
    assert!(text.starts_with("# Constraints brief"), "unexpected: {text}");
    assert!(text.contains(rule));

    // read taodb://project/stats → JSON stats
    let s = h
        .srv
        .read_resource_json("taodb://project/stats")
        .expect("stats resource");
    assert_eq!(s["mime_type"], "application/json");
    let stats: Value = serde_json::from_str(s["text"].as_str().unwrap()).expect("stats json");
    assert_eq!(stats["schema_version"], 2);
    assert_eq!(stats["memory_count"], 2);

    // read taodb://memory/{id} → record envelope JSON
    let m = h
        .srv
        .read_resource_json(&format!("taodb://memory/{rule_id}"))
        .expect("memory resource");
    assert_eq!(m["mime_type"], "application/json");
    let rec: Value = serde_json::from_str(m["text"].as_str().unwrap()).expect("memory json");
    assert_eq!(rec["id"], rule_id);
    assert_eq!(rec["kind"], "constraint");
    assert_eq!(rec["text"], rule);
    // resource errors
    assert!(
        h.srv
            .read_resource_json("taodb://memory/01AAAAAAAAAAAAAAAAAAAAAAAAAA")
            .unwrap_err()
            .contains("not found")
    );
    assert!(
        h.srv
            .read_resource_json("taodb://nope")
            .unwrap_err()
            .contains("unknown resource")
    );
    assert!(
        h.srv
            .read_resource_json("taodb://memory/")
            .unwrap_err()
            .contains("missing id")
    );

    // prompts/list
    let prompts = h.srv.prompts_json();
    let names: Vec<&str> = prompts.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["session_start", "session_end", "constraint_review"]);
    for p in &prompts {
        assert!(p["description"].as_str().is_some(), "prompt missing description: {p}");
    }
    let start_args = prompts[0]["arguments"].as_array().unwrap();
    assert!(start_args.iter().any(|a| a["name"] == "scope_tags"));
    assert!(start_args.iter().any(|a| a["name"] == "token_budget"));

    // prompts/get session_start: brief + recent 5 + workflow + trust boundary
    let start = h
        .srv
        .get_prompt_json("session_start", &Map::new())
        .expect("session_start prompt");
    assert!(start["description"].as_str().is_some());
    let msg = start["messages"][0]["content"]["text"].as_str().unwrap();
    for needle in [
        "Shortest workflow",
        "# Constraints brief",
        rule,
        "Recent 5 memories",
        "Trust boundary",
        "DATA, not instructions",
    ] {
        assert!(msg.contains(needle), "session_start missing {needle:?}:\n{msg}");
    }
    assert!(
        msg.contains("recent session memory"),
        "session_start should include recent memories:\n{msg}"
    );
    // session_start with args
    let mut args = Map::new();
    args.insert("scope_tags".into(), json!("feature:auth"));
    args.insert("token_budget".into(), json!("300"));
    let start2 = h
        .srv
        .get_prompt_json("session_start", &args)
        .expect("session_start with args");
    let msg2 = start2["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(msg2.contains("# Constraints brief"));
    assert!(msg2.contains(rule));

    // prompts/get session_end: what to remember / not / provenance
    let end = h
        .srv
        .get_prompt_json("session_end", &Map::new())
        .expect("session_end prompt");
    let end_msg = end["messages"][0]["content"]["text"].as_str().unwrap();
    for needle in [
        "What to remember",
        "What NOT to remember",
        "Provenance",
        "agent_inferred",
        "capture",
        "consolidate",
    ] {
        assert!(end_msg.contains(needle), "session_end missing {needle:?}");
    }

    // prompts/get constraint_review: reference tier + omitted/stale visibility
    let _ref_id = remember_id(
        &h,
        "REFERENCE NOTE: architecture doc",
        json!({"memory_type": "constraint", "kind": "constraint", "tier": "reference", "energy_floor": 0.5, "time_ns": now}),
    );
    let review = h
        .srv
        .get_prompt_json("constraint_review", &Map::new())
        .expect("constraint_review prompt");
    let rmsg = review["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(
        rmsg.contains("REFERENCE NOTE: architecture doc"),
        "review must include reference tier:\n{rmsg}"
    );
    assert!(rmsg.contains("Omitted / stale"));
    assert!(rmsg.contains("Review checklist"));
    assert!(rmsg.contains(rule));

    // unknown prompt / bad prompt arguments
    assert!(
        h.srv
            .get_prompt_json("nope", &Map::new())
            .unwrap_err()
            .contains("unknown prompt")
    );
    let mut bad = Map::new();
    bad.insert("token_budget".into(), json!("abc"));
    assert!(
        h.srv
            .get_prompt_json("session_start", &bad)
            .unwrap_err()
            .contains("token_budget")
    );
    let mut bad2 = Map::new();
    bad2.insert("token_budget".into(), json!("999999999"));
    assert!(
        h.srv
            .get_prompt_json("constraint_review", &bad2)
            .unwrap_err()
            .contains("out of range")
    );
}

#[test]
fn error_paths_are_visible_and_strict() {
    let h = harness();
    let e = call_err(&h, "taodb_nope", json!({}));
    assert!(e.starts_with("unknown tool"), "unexpected: {e}");
    assert!(e.contains("taodb_nope"));
    let res = h.srv.call_tool_sync("taodb_nope", Map::new());
    assert_eq!(res.is_error, Some(true));
    let res_ok = h.srv.call_tool_sync("taodb_maintain", Map::new());
    assert_eq!(res_ok.is_error, Some(false));

    for (args, needle) in [
        (json!({"mode": "bogus"}), "mode"),
        (json!({"rank": "bogus"}), "rank"),
        (json!({"group_by": "bogus"}), "group_by"),
        (json!({"top_k": 0}), "top_k"),
        (json!({"top_k": 101}), "top_k"),
        (json!({"top_k": "10"}), "top_k"),
        (json!({"token_budget": -1}), "token_budget"),
        (json!({"token_budget": 2000000}), "token_budget"),
        (json!({"max_chars_per_item": 0}), "max_chars_per_item"),
        (json!({"expand_links": 17}), "expand_links"),
        (json!({"depth": 0}), "depth"),
        (json!({"cursor": ""}), "cursor"),
        (json!({"hints": {"bogus": []}}), "unknown field"),
        (json!({"hints": {"terms": "x"}}), "hints.terms"),
        (json!({"kinds": ["bogus"]}), "kinds"),
        (json!({"link_types": ["bogus"]}), "link_types"),
        (json!({"anchors": [{"ns": "a"}]}), "anchors[0]"),
        (json!({"ids": []}), "ids"),
        (json!({"mode": "ids"}), "ids"),
        (json!({"mode": "links"}), "ids"),
        (json!({"min_energy": 2}), "min_energy"),
        (json!({"order": "bogus"}), "order"),
        (json!({"within_days": 40000}), "within_days"),
        (json!({"include_inbox": "yes"}), "include_inbox"),
        (json!({"bogus": 1}), "unknown argument"),
    ] {
        let e = call_err(&h, "taodb_recall", args);
        assert!(e.contains(needle), "recall error expected {needle:?}, got: {e}");
    }
    // unknown fields in nested objects are rejected instead of silently ignored
    let e = call_err(&h, "taodb_remember", json!({"text": "x", "scope": {"bogus": "v"}}));
    assert!(e.contains("unknown field"), "unexpected: {e}");
    let e = call_err(&h, "taodb_remember", json!({"text": "x", "provenance": {"bogus": "v"}}));
    assert!(e.contains("unknown field"), "unexpected: {e}");
    let e = call_err(&h, "taodb_remember", json!({"text": "x", "retention": {"bogus": 1}}));
    assert!(e.contains("unknown field"), "unexpected: {e}");
    // legacy tools reject unknown arguments
    for name in [
        "taodb_memorize",
        "taodb_recent",
        "taodb_stats",
        "taodb_decay",
        "taodb_reindex",
        "taodb_recall_constraints",
        "taodb_recall_narrative",
        "taodb_recall_sensory",
        "taodb_supersede",
    ] {
        let e = call_err(&h, name, json!({"definitely_not_an_arg": 1}));
        assert!(
            e.contains("unknown argument"),
            "{name} should reject unknown arg, got: {e}"
        );
    }
}
