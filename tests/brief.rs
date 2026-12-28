//! v2.0 constraint brief tests: tiers, budgets, truncation, stale, dedupe, determinism.

use taodb::brief::{
    BRIEF_TITLE, BriefRequest, REASON_BUDGET, REASON_DERIVED, REASON_MAX_ITEMS, REASON_REFERENCE_NOT_INCLUDED,
    REASON_STALE, compile_brief, estimate_token_count, estimate_tokens,
};
use taodb::model::Memory;
use taodb::schema::{ProvenanceV2, RecordEnvelope, RememberOptions};
use taodb::store::Store;

const DAY: i64 = 86_400_000_000_000;
const BASE: i64 = 1_700_000_000_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-brief").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn user_prov() -> ProvenanceV2 {
    ProvenanceV2 {
        source: "user_explicit".to_string(),
        authority: "user".to_string(),
        actor: "test".to_string(),
        session: None,
        model: None,
        confidence: 1.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn add_constraint_full(
    store: &Store,
    text: &str,
    tier: &str,
    floor: f32,
    containers: &[&str],
    now_ns: i64,
    valid_to_ns: Option<i64>,
    review_by_ns: Option<i64>,
) -> RecordEnvelope {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = now_ns;
    m.space.containers = containers.iter().map(|s| s.to_string()).collect();
    m.energy_floor = floor;
    let opts = RememberOptions {
        kind: Some("constraint".to_string()),
        tier: Some(tier.to_string()),
        provenance: Some(user_prov()),
        now_ns: Some(now_ns),
        valid_to_ns,
        review_by_ns,
        ..Default::default()
    };
    store.remember(&m, &opts).expect("remember constraint").record
}

fn add_constraint(
    store: &Store,
    text: &str,
    tier: &str,
    floor: f32,
    containers: &[&str],
    now_ns: i64,
) -> RecordEnvelope {
    add_constraint_full(store, text, tier, floor, containers, now_ns, None, None)
}

#[test]
fn tiers_lines_reference_visibility_and_counts() {
    let (s, _d) = store();
    let a = add_constraint(&s, "always rule A: 不可违背", "always", 0.9, &[], BASE + 10);
    let b = add_constraint(&s, "always rule B: 保持克制", "always", 0.7, &[], BASE + 11);
    let c = add_constraint(&s, "scoped auth rule", "scoped", 0.6, &["feature:auth"], BASE + 12);
    let d = add_constraint(&s, "scoped ui rule", "scoped", 0.5, &["feature:ui"], BASE + 13);
    let e = add_constraint(&s, "global scoped rule", "scoped", 0.4, &[], BASE + 14);
    let f = add_constraint(&s, "reference rule", "reference", 0.8, &[], BASE + 15);

    let req = BriefRequest {
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    let ids: Vec<&str> = out.items.iter().map(|i| i.id.as_str()).collect();
    // tier priority always -> scoped; within a tier floor desc, updated desc, id asc.
    assert_eq!(
        ids,
        vec![
            a.id.as_str(),
            b.id.as_str(),
            c.id.as_str(),
            d.id.as_str(),
            e.id.as_str()
        ]
    );
    assert_eq!(out.items[0].tier, "always");
    assert_eq!(out.items[1].tier, "always");
    assert_eq!(out.items[2].tier, "scoped");
    assert_eq!(out.items[2].kind, "constraint");
    assert_eq!(out.items[2].tags, vec!["feature:auth".to_string()]);
    assert_eq!(out.items[2].floor, 0.6);
    assert_eq!(out.items[2].revision, 1);
    assert!(!out.items[0].stale);

    let lines: Vec<&str> = out.brief.lines().collect();
    assert_eq!(lines[0], BRIEF_TITLE);
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[1], format!("[{}] (always) always rule A: 不可违背", a.id));
    assert_eq!(lines[5], format!("[{}] (scoped) global scoped rule", e.id));

    // reference hidden by default, visible in omitted with reason
    assert!(out.items.iter().all(|i| i.id != f.id));
    let ref_omitted: Vec<_> = out
        .omitted
        .iter()
        .filter(|o| o.id == f.id && o.reason == REASON_REFERENCE_NOT_INCLUDED)
        .collect();
    assert_eq!(ref_omitted.len(), 1);
    assert_eq!(ref_omitted[0].tier, "reference");
    assert!(!out.truncated, "hiding reference tier by default is not truncation");
    assert_eq!(out.counts.always, 2);
    assert_eq!(out.counts.scoped, 3);
    assert_eq!(out.counts.reference, 0);
    assert_eq!(out.counts.candidates, 5);
    assert_eq!(out.counts.omitted, out.omitted.len());
    assert_eq!(out.counts.stale, 0);
    assert_eq!(out.counts.deduplicated, 0);
    assert_eq!(out.expand, ids);
    assert_eq!(out.budget, 1200);
    assert_eq!(out.used_tokens, estimate_token_count(&out.brief));
    assert_eq!(out.used_tokens, estimate_tokens(&out.brief).tokens);
    assert_eq!(out.token_estimate, estimate_tokens(&out.brief));
    assert_eq!(out.token_estimate.method, "heuristic-v1");
    assert_eq!(out.generated_at_ns, BASE + 100);

    // include_reference=true -> reference last
    let req_ref = BriefRequest {
        include_reference: true,
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out_ref = compile_brief(&s, &req_ref);
    let last = out_ref.items.last().expect("reference included");
    assert_eq!(last.id, f.id);
    assert_eq!(last.tier, "reference");
    assert_eq!(out_ref.counts.reference, 1);
    assert_eq!(out_ref.items.len(), 6);
    assert!(out_ref.omitted.is_empty());
    assert!(!out_ref.truncated);
    assert!(
        out_ref
            .brief
            .ends_with(&format!("[{}] (reference) reference rule", f.id))
    );
}

#[test]
fn scope_tags_filter_scoped_but_keep_always_and_global() {
    let (s, _d) = store();
    let a = add_constraint(&s, "always A", "always", 0.9, &[], BASE + 1);
    let auth = add_constraint(
        &s,
        "scoped auth",
        "scoped",
        0.6,
        &["feature:auth", "service:api"],
        BASE + 2,
    );
    let ui = add_constraint(&s, "scoped ui", "scoped", 0.5, &["feature:ui"], BASE + 3);
    let global = add_constraint(&s, "global scoped", "scoped", 0.4, &[], BASE + 4);
    let req = BriefRequest {
        scope_tags: vec!["feature:auth".to_string()],
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    let ids: Vec<&str> = out.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec![a.id.as_str(), auth.id.as_str(), global.id.as_str()]);
    assert!(
        out.items.iter().all(|i| i.id != ui.id),
        "out-of-scope scoped constraint is not applicable"
    );
    // out-of-scope constraints are filtered, not listed as budget omissions
    assert!(out.omitted.is_empty());
    assert_eq!(out.counts.candidates, 3);
    assert!(!out.truncated);

    // scope matches nothing -> only always + global(empty tags)
    let req_none = BriefRequest {
        scope_tags: vec!["feature:none".to_string()],
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out_none = compile_brief(&s, &req_none);
    let ids2: Vec<&str> = out_none.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids2, vec![a.id.as_str(), global.id.as_str()]);
}

#[test]
fn always_budget_omits_long_and_still_tries_shorter() {
    let (s, _d) = store();
    let long_text = "超长约束".repeat(80);
    let long = add_constraint(&s, &long_text, "always", 1.0, &[], BASE + 1);
    let short = add_constraint(&s, "短约束", "always", 0.9, &[], BASE + 2);
    let req = BriefRequest {
        token_budget: 1000,
        always_budget: 60,
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    assert!(
        out.items.iter().all(|i| i.id != long.id),
        "long always item must not fit always_budget"
    );
    assert!(
        out.items.iter().any(|i| i.id == short.id),
        "shorter always item must still be tried after a longer one fails"
    );
    assert_eq!(out.counts.always, 1);
    assert!(
        out.omitted
            .iter()
            .any(|o| o.id == long.id && o.reason == REASON_BUDGET && o.tier == "always")
    );
    assert!(out.truncated);
    // always budget is respected by included always lines
    let always_used: usize = out.items.iter().filter(|i| i.tier == "always").map(|i| i.tokens).sum();
    assert!(always_used <= 60, "always_used={always_used}");
}

#[test]
fn total_token_budget_truncates_scoped_and_reports_omitted() {
    let (s, _d) = store();
    for i in 0..5 {
        let text = format!("约束条目{}: {}", i, "规".repeat(40));
        add_constraint(&s, &text, "scoped", 0.9 - i as f32 * 0.1, &[], BASE + i as i64 + 1);
    }
    let now = Some(BASE + 100);
    // Determine exact budgets from the full brief.
    let all_req = BriefRequest {
        token_budget: 100_000,
        now_ns: now,
        ..Default::default()
    };
    let all = compile_brief(&s, &all_req);
    assert_eq!(all.items.len(), 5);
    let lines: Vec<&str> = all.brief.lines().collect();
    let prefix2 = lines[..3].join("\n"); // title + 2 items
    let prefix3 = lines[..4].join("\n"); // title + 3 items
    let e2 = estimate_token_count(&prefix2);
    let e3 = estimate_token_count(&prefix3);
    assert!(e3 > e2);
    let req = BriefRequest {
        token_budget: e2,
        always_budget: 400,
        now_ns: now,
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    assert_eq!(out.items.len(), 2, "only title + 2 lines fit budget {e2}");
    assert_eq!(out.used_tokens, e2);
    assert_eq!(out.used_tokens, estimate_token_count(&out.brief));
    assert!(out.used_tokens <= req.token_budget);
    assert!(out.truncated);
    assert_eq!(out.omitted.len(), 3);
    assert!(
        out.omitted
            .iter()
            .all(|o| o.reason == REASON_BUDGET && o.tier == "scoped")
    );
    assert_eq!(out.counts.scoped, 2);
    assert_eq!(out.counts.omitted, 3);
    assert_eq!(out.brief.lines().count(), 3);
}

#[test]
fn max_items_cap_is_visible() {
    let (s, _d) = store();
    for i in 0..4 {
        add_constraint(
            &s,
            &format!("item {i}"),
            "scoped",
            0.8 - i as f32 * 0.1,
            &[],
            BASE + i as i64 + 1,
        );
    }
    let req = BriefRequest {
        max_items: 2,
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    assert_eq!(out.items.len(), 2);
    assert!(out.truncated);
    assert_eq!(out.omitted.len(), 2);
    assert!(out.omitted.iter().all(|o| o.reason == REASON_MAX_ITEMS));
    assert_eq!(out.counts.omitted, 2);
}

#[test]
fn stale_constraints_listed_not_in_brief() {
    let (s, _d) = store();
    let fresh = add_constraint(&s, "fresh rule", "always", 0.9, &[], BASE + 1);
    let stale_valid = add_constraint_full(
        &s,
        "expired-by-valid rule",
        "always",
        0.8,
        &[],
        BASE + 2,
        Some(BASE + 50),
        None,
    );
    let stale_review = add_constraint_full(
        &s,
        "expired-by-review rule",
        "scoped",
        0.7,
        &[],
        BASE + 3,
        None,
        Some(BASE + 50),
    );
    // boundary: valid_to == now is NOT stale (strict <)
    let boundary = add_constraint_full(
        &s,
        "valid-through-now rule",
        "scoped",
        0.6,
        &[],
        BASE + 4,
        Some(BASE + 100),
        None,
    );
    let req = BriefRequest {
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    let ids: Vec<&str> = out.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec![fresh.id.as_str(), boundary.id.as_str()]);
    let stale_ids: Vec<&str> = out.stale.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(stale_ids.len(), 2);
    assert!(stale_ids.contains(&stale_valid.id.as_str()));
    assert!(stale_ids.contains(&stale_review.id.as_str()));
    assert!(out.stale.iter().all(|i| i.stale));
    assert!(!out.brief.contains("expired-by-valid rule"));
    assert!(!out.brief.contains("expired-by-review rule"));
    assert_eq!(out.counts.stale, 2);
    let stale_omitted: Vec<_> = out.omitted.iter().filter(|o| o.reason == REASON_STALE).collect();
    assert_eq!(stale_omitted.len(), 2);
    assert_eq!(out.items[1].id, boundary.id);
    assert_eq!(out.items[1].expires_at_ns, Some(BASE + 100));
    assert!(!out.truncated, "stale visibility is not budget truncation");
    assert_eq!(out.counts.candidates, 2);
}

#[test]
fn derived_constraints_are_visible_only_with_include_derived() {
    let (s, _d) = store();
    // A normal constraint A, then craft a derived constraint envelope sharing its content? Not possible via
    // consolidate (consolidate forbids constraint kind), so write a raw derived constraint envelope.
    let a = add_constraint(&s, "base rule", "scoped", 0.5, &[], BASE + 1);
    let env = s.get_record(&a.id).unwrap();
    let mut derived = env.clone();
    let new_id = ulid::Ulid::new().to_string();
    derived.id = new_id.clone();
    derived.content.id = new_id.parse::<ulid::Ulid>().unwrap();
    derived.links.push(taodb::schema::LinkV2::new("derived_from", &a.id));
    derived.version.content_hash = taodb::schema::content_hash(&derived.content);
    derived.version.updated_at_ns = BASE + 2;
    let bytes = taodb::crc::encode_with_crc(&serde_json::to_vec(&derived).unwrap());
    s.put_raw_record_for_test(&new_id, &bytes).unwrap();
    drop(s);
    let s = Store::open(_d.path()).unwrap();

    let req = BriefRequest {
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    assert!(out.items.iter().all(|i| i.id != new_id));
    assert!(out.omitted.iter().any(|o| o.id == new_id && o.reason == REASON_DERIVED));
    assert!(!out.truncated);

    let req_derived = BriefRequest {
        include_derived: true,
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out2 = compile_brief(&s, &req_derived);
    assert!(out2.items.iter().any(|i| i.id == new_id));
    assert!(out2.omitted.iter().all(|o| o.reason != REASON_DERIVED));
}

#[test]
fn dedupe_same_content_hash_keeps_higher_tier() {
    let (s, dir) = store();
    let a = add_constraint(&s, "重复约束内容", "scoped", 0.5, &[], BASE + 1);
    let env_a = s.get_record(&a.id).unwrap();
    let mut dup = env_a.clone();
    let new_id = ulid::Ulid::new().to_string();
    dup.id = new_id.clone();
    dup.content.id = new_id.parse::<ulid::Ulid>().unwrap();
    dup.tier = Some("always".to_string());
    dup.version.content_hash = env_a.version.content_hash.clone(); // same content_hash
    dup.version.updated_at_ns = BASE + 5;
    let bytes = taodb::crc::encode_with_crc(&serde_json::to_vec(&dup).unwrap());
    s.put_raw_record_for_test(&new_id, &bytes).unwrap();
    drop(s);
    let s = Store::open(dir.path()).unwrap();

    let req = BriefRequest {
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    assert_eq!(out.items.len(), 1, "duplicate content_hash deduped");
    assert_eq!(out.items[0].id, new_id, "higher tier (always) survives");
    assert_eq!(out.items[0].tier, "always");
    assert_eq!(out.counts.deduplicated, 1);
    assert!(out.omitted.is_empty());
    assert_eq!(out.counts.candidates, 1);
}

#[test]
fn deterministic_across_calls_and_insertion_order() {
    let fixed = [
        "01ARZ3NDEKTSV4RRFFQ69G5FA1",
        "01ARZ3NDEKTSV4RRFFQ69G5FA2",
        "01ARZ3NDEKTSV4RRFFQ69G5FA3",
    ];
    let make = |order: &[usize]| -> (String, Vec<String>) {
        let (s, _d) = store();
        let specs = [
            ("rule one", "scoped", 0.5f32, vec!["feature:a"]),
            ("rule two", "scoped", 0.5f32, vec!["feature:b"]),
            ("rule three", "always", 0.5f32, vec![]),
        ];
        for &i in order {
            let (text, tier, floor, tags) = &specs[i];
            let mut m = Memory::from_text(text);
            m.id = fixed[i].parse::<ulid::Ulid>().unwrap();
            m.time.absolute_ns = BASE;
            m.space.containers = tags.iter().map(|s| s.to_string()).collect();
            m.energy_floor = *floor;
            let opts = RememberOptions {
                kind: Some("constraint".to_string()),
                tier: Some((*tier).to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + 10), // identical updated_at -> id asc tie-break
                ..Default::default()
            };
            s.remember(&m, &opts).unwrap();
        }
        let req = BriefRequest {
            now_ns: Some(BASE + 100),
            ..Default::default()
        };
        let out = compile_brief(&s, &req);
        // same request twice -> identical output
        let out2 = compile_brief(&s, &req);
        assert_eq!(
            serde_json::to_value(&out).unwrap(),
            serde_json::to_value(&out2).unwrap(),
            "compile_brief must be deterministic"
        );
        (
            out.brief.clone(),
            out.items.iter().map(|i| i.id.clone()).collect::<Vec<_>>(),
        )
    };
    let (brief_a, ids_a) = make(&[0, 1, 2]);
    let (brief_b, ids_b) = make(&[2, 0, 1]);
    assert_eq!(
        ids_a, ids_b,
        "ordering independent of insertion order (tier, floor, updated, id)"
    );
    assert_eq!(
        ids_a,
        vec![fixed[2], fixed[0], fixed[1]],
        "always first, then id asc on ties"
    );
    assert_eq!(brief_a, brief_b);
}

#[test]
fn empty_store_brief_is_just_title() {
    let (s, _d) = store();
    let req = BriefRequest {
        now_ns: Some(BASE),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    assert!(out.items.is_empty());
    assert!(out.stale.is_empty());
    assert!(out.omitted.is_empty());
    assert_eq!(out.brief, BRIEF_TITLE);
    assert_eq!(out.used_tokens, estimate_token_count(BRIEF_TITLE));
    assert!(!out.truncated);
    assert_eq!(out.expand, Vec::<String>::new());
    assert_eq!(out.counts.candidates, 0);
    assert_eq!(out.generated_at_ns, BASE);
}

#[test]
fn narrow_budget_keeps_always_capped_by_total_budget() {
    let (s, _d) = store();
    add_constraint(&s, "always rule", "always", 0.9, &[], BASE + 1);
    add_constraint(&s, "scoped rule", "scoped", 0.5, &[], BASE + 2);
    // total budget below title + always line -> nothing fits
    let e_title = estimate_token_count(BRIEF_TITLE);
    let req = BriefRequest {
        token_budget: e_title,
        always_budget: 400,
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    assert!(out.items.is_empty());
    assert!(out.truncated);
    assert_eq!(out.omitted.len(), 2);
    assert!(out.omitted.iter().all(|o| o.reason == REASON_BUDGET));
    assert_eq!(out.brief, BRIEF_TITLE);
    assert_eq!(out.used_tokens, e_title);
    assert_eq!(out.expand, Vec::<String>::new());
}

#[test]
fn serde_roundtrip_of_request_and_output() {
    let (s, _d) = store();
    add_constraint(&s, "rule", "always", 0.9, &[], BASE + 1);
    // request from partial JSON uses contract defaults
    let req: BriefRequest = serde_json::from_value(serde_json::json!({"max_items": 3})).unwrap();
    assert_eq!(req.token_budget, 1200);
    assert_eq!(req.always_budget, 400);
    assert!(!req.include_reference);
    assert!(!req.include_derived);
    assert!(req.scope_tags.is_empty());
    assert_eq!(req.max_items, 3);
    assert!(req.now_ns.is_none());

    let req = BriefRequest {
        now_ns: Some(BASE + 100),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    let v = serde_json::to_value(&out).unwrap();
    assert!(v["brief"].as_str().unwrap().starts_with(BRIEF_TITLE));
    assert_eq!(v["budget"], 1200);
    assert_eq!(v["token_estimate"]["method"], "heuristic-v1");
    assert_eq!(v["items"][0]["tier"], "always");
    assert!(v["expand"].is_array());
    assert!(v["counts"]["always"].as_u64().is_some());
    let back: serde_json::Value = serde_json::from_value(v).unwrap();
    assert_eq!(back["items"][0]["id"], out.items[0].id);
    let _ = DAY;
}
