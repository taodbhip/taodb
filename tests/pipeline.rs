//! v2.0 unified recall pipeline tests (contract §5).

use taodb::brief::estimate_token_count;
use taodb::model::{Memory, MemoryType, Order, SenseAnchor};
use taodb::pipeline::{Hints, PipelineOutput, RecallRequestV2, recall_v2};
use taodb::schema::{
    AnchorV2, ConsolidateOptions, ProvenanceV2, RecordEnvelope, RememberOptions, RetireMode, SupersedeOptions,
    text_of_memory,
};
use taodb::store::Store;

const DAY: i64 = 86_400_000_000_000;
const BASE: i64 = 1_700_000_000_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-pipeline").expect("tempdir");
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

fn run(store: &Store, req: &RecallRequestV2) -> PipelineOutput {
    store.clear_recall_boost();
    recall_v2(store, req)
}

fn ids(out: &PipelineOutput) -> Vec<String> {
    out.items.iter().map(|i| i.meta.id.clone()).collect()
}

fn texts(out: &PipelineOutput) -> Vec<String> {
    out.items.iter().map(|i| text_of_memory(&i.memory)).collect()
}

fn add_mem(store: &Store, text: &str, time_ns: i64, containers: &[&str], kind: &str) -> RecordEnvelope {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = time_ns;
    m.space.containers = containers.iter().map(|s| s.to_string()).collect();
    let opts = RememberOptions {
        kind: Some(kind.to_string()),
        provenance: Some(user_prov()),
        now_ns: Some(time_ns),
        ..Default::default()
    };
    store.remember(&m, &opts).expect("remember").record
}

fn add_plain(store: &Store, text: &str, time_ns: i64, containers: &[&str]) -> RecordEnvelope {
    add_mem(store, text, time_ns, containers, "event")
}

fn add_constraint(
    store: &Store,
    text: &str,
    tier: &str,
    floor: f32,
    containers: &[&str],
    time_ns: i64,
    now_ns: i64,
) -> RecordEnvelope {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = time_ns;
    m.space.containers = containers.iter().map(|s| s.to_string()).collect();
    m.energy_floor = floor;
    let opts = RememberOptions {
        kind: Some("constraint".to_string()),
        tier: Some(tier.to_string()),
        provenance: Some(user_prov()),
        now_ns: Some(now_ns),
        ..Default::default()
    };
    store.remember(&m, &opts).expect("remember constraint").record
}

fn supersede(store: &Store, target: &RecordEnvelope, text: &str, time_ns: i64) -> Memory {
    let mut sup = Memory::from_text(text);
    sup.time.absolute_ns = time_ns;
    sup.space.containers = vec!["__supersession__".to_string()];
    sup.memory_type = MemoryType::Supersession;
    store
        .supersede_checked(
            &target.id,
            &sup,
            &SupersedeOptions {
                reason: Some("test-supersede".to_string()),
                actor: Some("test".to_string()),
                now_ns: Some(BASE + 20 * DAY),
                ..Default::default()
            },
        )
        .expect("supersede");
    sup
}

fn narr_req() -> RecallRequestV2 {
    RecallRequestV2 {
        narrative_span_days: 0,
        anchor_override_ns: Some(BASE + 10 * DAY),
        ..Default::default()
    }
}

// ── rank: structural (default chronological) vs relevance ──

#[test]
fn structural_default_is_chronological_of_top_k_by_score_and_relevance_explicit() {
    let (s, _d) = store();
    // anchor override at BASE+10d.
    // B: late + container match -> highest score; C: mid; A: early, no match.
    let a = add_plain(&s, "alpha", BASE + DAY, &["人物:乙"]);
    let b = add_plain(&s, "beta", BASE + 9 * DAY, &["人物:甲"]);
    let c = add_plain(&s, "gamma", BASE + 5 * DAY, &["人物:乙"]);

    // default: structural, chronological; top_k=2 picks B,C by score then orders C,B.
    let mut req = narr_req();
    req.containers = vec!["人物:甲".to_string()];
    req.top_k = 2;
    let out = run(&s, &req);
    assert_eq!(out.rank, "structural");
    assert_eq!(out.order, "chronological");
    assert_eq!(ids(&out), vec![c.id.clone(), b.id.clone()]);
    assert_eq!(out.total_candidates, 3);
    assert!(out.truncated, "A omitted by top_k cap");
    assert_eq!(out.omitted_count, 1);
    assert_eq!(out.omitted_ids, vec![a.id.clone()]);
    assert!(out.next_cursor.is_none(), "beyond top_k pool is not cursor-reachable");

    // top_k=3 structural -> chronological all
    req.top_k = 3;
    let out3 = run(&s, &req);
    assert_eq!(ids(&out3), vec![a.id.clone(), c.id.clone(), b.id.clone()]);
    assert!(!out3.truncated);
    assert_eq!(out3.omitted_count, 0);

    // rank=relevance -> score desc (B, C, A)
    req.top_k = 3;
    req.rank = "relevance".to_string();
    let rel = run(&s, &req);
    assert_eq!(rel.rank, "relevance");
    assert_eq!(rel.order, "relevance");
    assert_eq!(ids(&rel), vec![b.id.clone(), c.id.clone(), a.id.clone()]);
    assert!(rel.items[0].score >= rel.items[1].score);
    assert!(rel.items[1].score >= rel.items[2].score);

    // recent_first ordering keeps same selected set
    req.rank = "structural".to_string();
    req.order = Order::RecentFirst;
    let rf = run(&s, &req);
    assert_eq!(rf.order, "recent_first");
    assert_eq!(ids(&rf), vec![b.id.clone(), c.id.clone(), a.id.clone()]);

    // unknown rank falls back with warning
    req.rank = "weird".to_string();
    req.order = Order::Chronological;
    let fallback = run(&s, &req);
    assert_eq!(fallback.rank, "structural");
    assert!(fallback.warnings.iter().any(|w| w.contains("unknown rank")));
}

// ── include_* flags ──

#[test]
fn include_superseded_archived_derived_inbox_flags() {
    let (s, _d) = store();
    let a = add_plain(&s, "active one", BASE + DAY, &["人物:甲"]);
    let b = add_plain(&s, "archived one", BASE + 2 * DAY, &["人物:甲"]);
    let c = add_plain(&s, "to be superseded", BASE + 3 * DAY, &["人物:甲"]);
    let sup = supersede(&s, &c, "[SUPERSEDED] replacement", BASE + 3 * DAY);
    let sup_id = sup.id.to_string();
    s.retire(&b.id, RetireMode::Archive, None, Some("test"))
        .expect("archive");

    // derived record
    let mut dm = Memory::from_text("derived fact summary");
    dm.time.absolute_ns = BASE + 4 * DAY;
    let derived = s
        .consolidate(
            &dm,
            std::slice::from_ref(&a.id),
            &ConsolidateOptions {
                kind: Some("fact".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + 4 * DAY),
                actor: Some("test".to_string()),
                ..Default::default()
            },
        )
        .expect("consolidate")
        .record;

    // capture inbox record
    let mut im = Memory::from_text("captured inbox note");
    im.time.absolute_ns = BASE + 5 * DAY;
    let inbox = s
        .remember(
            &im,
            &RememberOptions {
                capture: true,
                now_ns: Some(BASE + 5 * DAY),
                ..Default::default()
            },
        )
        .expect("capture")
        .record;
    assert_eq!(inbox.status, "inbox");

    let mut req = narr_req();
    req.top_k = 20;

    // default: only active non-derived non-superseded A
    let def = run(&s, &req);
    assert_eq!(ids(&def), vec![a.id.clone()]);

    // archived
    req.include_archived = true;
    let arch = run(&s, &req);
    assert_eq!(ids(&arch), vec![a.id.clone(), b.id.clone()]);

    // superseded: target C and supersession record S (narrative/search keep both)
    req.include_archived = false;
    req.include_superseded = true;
    let sup_out = run(&s, &req);
    let sup_ids = ids(&sup_out);
    assert!(
        sup_ids.contains(&c.id),
        "superseded target visible when include_superseded"
    );
    assert!(
        sup_ids.contains(&sup_id),
        "supersession record visible in narrative mode"
    );
    assert!(!sup_ids.contains(&a.id.clone()) || sup_ids.len() == 3);
    assert_eq!(sup_out.items.len(), 3);
    // target keeps full id but is discounted x0.3 in history scoring
    let target_item = sup_out.items.iter().find(|i| i.meta.id == c.id).unwrap();
    assert!(target_item.why.contains("取代"));

    // include_derived
    req.include_superseded = false;
    req.include_derived = true;
    let der = run(&s, &req);
    assert!(ids(&der).contains(&derived.id));
    assert!(!ids(&der).contains(&a.id.clone()) || der.items.len() == 2);
    assert_eq!(der.items.len(), 2);

    // include_inbox
    req.include_derived = false;
    req.include_inbox = true;
    let inb = run(&s, &req);
    assert!(ids(&inb).contains(&inbox.id));
    assert_eq!(inb.items.len(), 2);

    // everything on: A, B, C, S, derived, inbox
    req.include_archived = true;
    req.include_superseded = true;
    req.include_derived = true;
    req.include_inbox = true;
    let all = run(&s, &req);
    assert_eq!(all.items.len(), 6, "all flags: {:?}", texts(&all));
    for want in [&a.id, &b.id, &c.id, &sup_id, &derived.id, &inbox.id] {
        assert!(ids(&all).contains(want), "missing {want}");
    }

    // constraint mode: include_superseded only contains targets, never supersession records
    let k = add_constraint(
        &s,
        "constraint to supersede",
        "always",
        0.9,
        &[],
        BASE + 6 * DAY,
        BASE + 6 * DAY,
    );
    let _ksup = supersede(&s, &k, "[SUPERSEDED] constraint replacement", BASE + 6 * DAY);
    let mut creq = RecallRequestV2 {
        mode: "constraint".to_string(),
        top_k: 20,
        ..Default::default()
    };
    let cdef = run(&s, &creq);
    assert!(ids(&cdef).iter().all(|id| id != &k.id));
    creq.include_superseded = true;
    let chist = run(&s, &creq);
    assert!(ids(&chist).contains(&k.id));
    assert!(chist.items.iter().all(|i| i.meta.kind != "supersession"));
}

// ── kind / timeline / anchors / as_of filters ──

#[test]
fn filters_kind_timeline_anchors_and_as_of() {
    let (s, _d) = store();
    // fact with explicit timeline, valid window and sensory anchor
    let mut fm = Memory::from_text("fact record about porcelain");
    fm.time.absolute_ns = BASE + DAY;
    fm.space.containers = vec!["人物:甲".to_string()];
    let fact = s
        .remember(
            &fm,
            &RememberOptions {
                kind: Some("fact".to_string()),
                provenance: Some(user_prov()),
                anchors: vec![AnchorV2::new("sensory", "涩", 0.8, Some("agent"))],
                timeline: Some("arc:main".to_string()),
                valid_from_ns: Some(BASE + DAY),
                valid_to_ns: Some(BASE + 5 * DAY),
                now_ns: Some(BASE + DAY),
                ..Default::default()
            },
        )
        .expect("remember fact")
        .record;
    // decision with chapter marker -> timeline chapter, different anchor
    let mut dm = Memory::from_text("decision record");
    dm.time.absolute_ns = BASE + 2 * DAY;
    dm.chapter_index = "第3回".to_string();
    let decision = s
        .remember(
            &dm,
            &RememberOptions {
                kind: Some("decision".to_string()),
                provenance: Some(user_prov()),
                anchors: vec![AnchorV2::new("sensory", "凉", 0.5, None)],
                now_ns: Some(BASE + 2 * DAY),
                ..Default::default()
            },
        )
        .expect("remember decision")
        .record;
    assert_eq!(decision.time.occurred.timeline, "chapter");
    // event wallclock
    let mut em = Memory::from_text("event wallclock");
    em.time.absolute_ns = BASE + 3 * DAY;
    em.time.precision = "wallclock".to_string();
    let event = s
        .remember(
            &em,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + 3 * DAY),
                ..Default::default()
            },
        )
        .expect("remember event")
        .record;
    assert_eq!(event.time.occurred.timeline, "wallclock");

    let base = narr_req();
    let all = run(&s, &base);
    assert_eq!(all.items.len(), 3);

    // kinds filter
    let mut req = base.clone();
    req.kinds = vec!["fact".to_string()];
    let out = run(&s, &req);
    assert_eq!(ids(&out), vec![fact.id.clone()]);
    assert_eq!(out.filter["kinds"], serde_json::json!(["fact"]));

    // unknown kinds -> warning + empty
    req.kinds = vec!["bogus".to_string()];
    let out = run(&s, &req);
    assert!(out.items.is_empty());
    assert!(out.warnings.iter().any(|w| w.contains("unknown kind")));

    // timeline filters
    let mut req = base.clone();
    req.timeline = Some("chapter".to_string());
    assert_eq!(ids(&run(&s, &req)), vec![decision.id.clone()]);
    req.timeline = Some("arc:main".to_string());
    assert_eq!(ids(&run(&s, &req)), vec![fact.id.clone()]);
    req.timeline = Some("wallclock".to_string());
    assert_eq!(ids(&run(&s, &req)), vec![event.id.clone()]);
    req.timeline = Some("no-such-timeline".to_string());
    assert!(run(&s, &req).items.is_empty());

    // anchors: ns+key exact, weight ignored
    let mut req = base.clone();
    req.anchors = vec![AnchorV2::new("sensory", "涩", 0.01, None)];
    let out = run(&s, &req);
    assert_eq!(ids(&out), vec![fact.id.clone()]);
    assert_eq!(out.filter["anchors"][0]["key"], "涩");
    // all requested anchors must match -> no record has both
    req.anchors = vec![
        AnchorV2::new("sensory", "涩", 1.0, None),
        AnchorV2::new("sensory", "凉", 1.0, None),
    ];
    assert!(run(&s, &req).items.is_empty());
    // wrong ns does not match
    req.anchors = vec![AnchorV2::new("other", "涩", 1.0, None)];
    assert!(run(&s, &req).items.is_empty());

    // as_of: valid window [BASE+1d, BASE+5d] for fact; others unbounded
    let mut req = base.clone();
    req.as_of_ns = Some(BASE + 2 * DAY);
    let out = run(&s, &req);
    assert_eq!(out.items.len(), 3);
    assert_eq!(out.filter["as_of_ns"], serde_json::json!(BASE + 2 * DAY));

    req.as_of_ns = Some(BASE + 7 * DAY);
    let out = run(&s, &req);
    assert!(!ids(&out).contains(&fact.id), "fact expired for as_of");
    assert_eq!(out.items.len(), 2);

    req.as_of_ns = Some(BASE);
    let out = run(&s, &req);
    assert!(!ids(&out).contains(&fact.id), "fact not yet valid at as_of");
    assert_eq!(out.items.len(), 2);
}

// ── mode=constraint ──

#[test]
fn constraint_mode_brief_order_ignores_budget_and_supports_relevance() {
    let (s, _d) = store();
    let c1 = add_constraint(&s, "always top", "always", 0.9, &[], BASE + DAY, BASE + DAY);
    let c2 = add_constraint(
        &s,
        "scoped floor 0.7 older",
        "scoped",
        0.7,
        &[],
        BASE + 2 * DAY,
        BASE + 2 * DAY,
    );
    let c3 = add_constraint(
        &s,
        "scoped floor 0.7 newer",
        "scoped",
        0.7,
        &[],
        BASE + 3 * DAY,
        BASE + 3 * DAY,
    );
    let c4 = add_constraint(
        &s,
        "reference lowest",
        "reference",
        0.5,
        &[],
        BASE + 4 * DAY,
        BASE + 4 * DAY,
    );
    let _plain = add_plain(&s, "not a constraint", BASE + 5 * DAY, &[]);

    let mut req = RecallRequestV2 {
        mode: "constraint".to_string(),
        top_k: 10,
        ..Default::default()
    };
    let out = run(&s, &req);
    assert_eq!(out.mode, "constraint");
    assert_eq!(out.order, "constraint_brief");
    assert_eq!(out.rank, "structural");
    // brief order: floor desc, updated desc, id asc
    assert_eq!(
        ids(&out),
        vec![c1.id.clone(), c3.id.clone(), c2.id.clone(), c4.id.clone()]
    );
    assert_eq!(out.anchor_source, "none");
    assert_eq!(out.anchor_ns, 0);
    assert!(out.items[0].why.contains("约束"));

    // token_budget is ignored in constraint mode with a visible warning
    req.token_budget = Some(1);
    req.explain = true;
    let budgeted = run(&s, &req);
    assert_eq!(budgeted.items.len(), 4, "constraint mode does not apply token_budget");
    assert_eq!(budgeted.token_budget, None);
    assert!(budgeted.warnings.iter().any(|w| w.contains("token_budget is ignored")));
    assert!(!budgeted.truncated);
    assert_eq!(budgeted.explain.len(), 4);

    // min_energy acts as min_floor
    req.token_budget = None;
    req.min_energy = 0.8;
    let floor = run(&s, &req);
    assert_eq!(ids(&floor), vec![c1.id.clone()]);

    // rank=relevance: score (floor) desc, time desc, id asc
    req.min_energy = 0.0;
    req.rank = "relevance".to_string();
    let rel = run(&s, &req);
    assert_eq!(rel.order, "relevance");
    assert_eq!(
        ids(&rel),
        vec![c1.id.clone(), c3.id.clone(), c2.id.clone(), c4.id.clone()]
    );

    // top_k cap visible
    req.rank = "structural".to_string();
    req.top_k = 2;
    let capped = run(&s, &req);
    assert_eq!(ids(&capped), vec![c1.id.clone(), c3.id.clone()]);
    assert!(capped.truncated);
    assert_eq!(capped.omitted_count, 2);
}

// ── mode=recent ──

#[test]
fn constraint_mode_tier_priority_beats_floor_in_brief_order() {
    let (s, _d) = store();
    let ref_high = add_constraint(
        &s,
        "reference high floor",
        "reference",
        0.99,
        &[],
        BASE + DAY,
        BASE + DAY,
    );
    let scoped_low = add_constraint(
        &s,
        "scoped low floor",
        "scoped",
        0.1,
        &[],
        BASE + 2 * DAY,
        BASE + 2 * DAY,
    );
    let always_low = add_constraint(
        &s,
        "always low floor",
        "always",
        0.05,
        &[],
        BASE + 3 * DAY,
        BASE + 3 * DAY,
    );
    let scoped_high = add_constraint(
        &s,
        "scoped high floor",
        "scoped",
        0.8,
        &[],
        BASE + 4 * DAY,
        BASE + 4 * DAY,
    );
    let req = RecallRequestV2 {
        mode: "constraint".to_string(),
        top_k: 10,
        ..Default::default()
    };
    let out = run(&s, &req);
    // tier priority always -> scoped -> reference, then floor desc within a tier
    assert_eq!(
        ids(&out),
        vec![
            always_low.id.clone(),
            scoped_high.id.clone(),
            scoped_low.id.clone(),
            ref_high.id.clone()
        ]
    );
    // pagination over the constraint stream uses the same tier-aware stable key
    let mut p1_req = req.clone();
    p1_req.top_k = 2;
    let p1 = run(&s, &p1_req);
    assert_eq!(ids(&p1), vec![always_low.id.clone(), scoped_high.id.clone()]);
    assert!(p1.truncated);
    assert_eq!(p1.omitted_count, 2);
    assert!(p1.next_cursor.is_none(), "top_k caps the constraint selected pool");
}

#[test]
fn recent_mode_is_insertion_order_reverse_and_respects_flags() {
    let (s, _d) = store();
    // insertion order differs from time order
    let a = add_plain(&s, "a", BASE + 2 * DAY, &["人物:甲"]);
    let b = add_plain(&s, "b", BASE, &["人物:甲"]);
    let c = add_plain(&s, "c", BASE + DAY, &["人物:甲"]);
    let mut req = RecallRequestV2 {
        mode: "recent".to_string(),
        top_k: 10,
        ..Default::default()
    };
    let out = run(&s, &req);
    assert_eq!(out.mode, "recent");
    assert_eq!(out.order, "recent_first");
    assert_eq!(ids(&out), vec![c.id.clone(), b.id.clone(), a.id.clone()]);
    assert!(out.items[0].lanes.contains(&"recent".to_string()));

    // top_k cap
    req.top_k = 2;
    let capped = run(&s, &req);
    assert_eq!(ids(&capped), vec![c.id.clone(), b.id.clone()]);
    assert!(capped.truncated);
    assert_eq!(capped.omitted_count, 1);
    assert_eq!(capped.omitted_ids, vec![a.id.clone()]);
    assert!(capped.next_cursor.is_none());

    // archived excluded by default, included with flag
    s.retire(&b.id, RetireMode::Archive, None, Some("test")).unwrap();
    req.top_k = 10;
    let def = run(&s, &req);
    assert_eq!(ids(&def), vec![c.id.clone(), a.id.clone()]);
    req.include_archived = true;
    let arch = run(&s, &req);
    assert_eq!(ids(&arch), vec![c.id.clone(), b.id.clone(), a.id.clone()]);

    // rank=relevance orders by time desc, id asc (all scores equal here)
    req.rank = "relevance".to_string();
    let rel = run(&s, &req);
    assert_eq!(rel.order, "relevance");
    assert_eq!(rel.rank, "relevance");
    // all base scores are 0 in recent mode -> relevance = time desc, id asc
    assert_eq!(ids(&rel), vec![a.id.clone(), c.id.clone(), b.id.clone()]);
}

// ── mode=ids ──

#[test]
fn ids_mode_preserves_order_dedupes_and_reports_missing_and_filtered() {
    let (s, _d) = store();
    let a = add_plain(&s, "A", BASE + DAY, &[]);
    let b = add_plain(&s, "B", BASE + 2 * DAY, &[]);
    let archived = add_plain(&s, "archived", BASE + 3 * DAY, &[]);
    s.retire(&archived.id, RetireMode::Archive, None, Some("test")).unwrap();
    let missing = "01ARZ3NDEKTSV4RRFFQ69G5FZZ";

    let mut req = RecallRequestV2 {
        mode: "ids".to_string(),
        ids: vec![b.id.clone(), a.id.clone(), b.id.clone(), missing.to_string()],
        top_k: 10,
        ..Default::default()
    };
    let out = run(&s, &req);
    assert_eq!(out.mode, "ids");
    assert_eq!(out.order, "ids_order");
    assert_eq!(ids(&out), vec![b.id.clone(), a.id.clone()]);
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("missing id") && w.contains(missing))
    );
    assert_eq!(out.total_candidates, 2);
    assert!(!out.truncated);

    // archived id -> excluded with visible warning; include_archived brings it back
    req.ids = vec![archived.id.clone()];
    let def = run(&s, &req);
    assert!(def.items.is_empty());
    assert!(def.warnings.iter().any(|w| w.contains("excluded by filters")));
    req.include_archived = true;
    let arch = run(&s, &req);
    assert_eq!(ids(&arch), vec![archived.id.clone()]);

    // ids: top_k truncates while preserving order
    req.ids = vec![a.id.clone(), b.id.clone(), archived.id.clone()];
    req.top_k = 2;
    let capped = run(&s, &req);
    assert_eq!(ids(&capped), vec![a.id.clone(), b.id.clone()]);
    assert!(capped.truncated);
    assert_eq!(capped.omitted_count, 1);

    // empty ids -> warning, empty result
    req.ids = vec![];
    let empty = run(&s, &req);
    assert!(empty.items.is_empty());
    assert!(empty.warnings.iter().any(|w| w.contains("requires non-empty ids")));
}

// ── mode=links ──

#[test]
fn links_mode_bfs_depth_type_filter_and_dangling() {
    let (s, _d) = store();
    let a = add_plain(&s, "A", BASE + DAY, &[]);
    let b = add_plain(&s, "B", BASE + 2 * DAY, &[]);
    let c = add_plain(&s, "C", BASE + 3 * DAY, &[]);
    let d = add_plain(&s, "D", BASE + 4 * DAY, &[]);
    s.add_link(&a.id, &b.id, "related", None, "test").unwrap();
    s.add_link(&a.id, &c.id, "depends_on", None, "test").unwrap();
    s.add_link(&b.id, &d.id, "related", None, "test").unwrap();

    let mut req = RecallRequestV2 {
        mode: "links".to_string(),
        ids: vec![a.id.clone()],
        depth: 1,
        top_k: 10,
        ..Default::default()
    };
    let out = run(&s, &req);
    assert_eq!(out.mode, "links");
    assert_eq!(out.order, "links_bfs");
    assert_eq!(ids(&out), vec![a.id.clone(), b.id.clone(), c.id.clone()]);
    assert!(out.items[0].lanes.contains(&"ids".to_string()));
    assert!(out.items[1].lanes.contains(&"links".to_string()));
    assert!(out.items[1].why.contains("links 跳数 1"));

    // depth=2 reaches D
    req.depth = 2;
    let out2 = run(&s, &req);
    assert_eq!(ids(&out2), vec![a.id.clone(), b.id.clone(), c.id.clone(), d.id.clone()]);

    // link_types whitelist
    req.depth = 1;
    req.link_types = vec!["depends_on".to_string()];
    let dep = run(&s, &req);
    assert_eq!(ids(&dep), vec![a.id.clone(), c.id.clone()]);

    // unknown link_types -> warning, still filters
    req.link_types = vec!["bogus".to_string()];
    let bogus = run(&s, &req);
    assert!(bogus.warnings.iter().any(|w| w.contains("unknown link type")));
    assert_eq!(ids(&bogus), vec![a.id.clone()]);

    // dangling link target: purge B then traverse A -> B
    req.link_types = vec![];
    req.ids = vec![a.id.clone()];
    s.retire(&b.id, RetireMode::Purge, None, Some("test")).unwrap();
    let dangling = run(&s, &req);
    assert!(
        dangling.warnings.iter().any(|w| w.contains("dangling link target")),
        "warnings={:?}",
        dangling.warnings
    );
    // A's related->B is dangling; A->C still reached
    assert_eq!(ids(&dangling), vec![a.id.clone(), c.id.clone()]);

    // missing seed & empty ids
    req.ids = vec!["01ARZ3NDEKTSV4RRFFQ69G5FZZ".to_string()];
    let missing = run(&s, &req);
    assert!(missing.items.is_empty());
    assert!(missing.warnings.iter().any(|w| w.contains("missing seed id")));
    req.ids = vec![];
    let empty = run(&s, &req);
    assert!(empty.warnings.iter().any(|w| w.contains("requires non-empty ids")));
}

// ── mode=anchor ──

#[test]
fn anchor_mode_senses_anchors_and_ranking() {
    let (s, _d) = store();
    // M1: senses 涩(0.8), 凉(0.3)
    let mut m1 = Memory::from_text("涩味 与 凉意");
    m1.time.absolute_ns = BASE + DAY;
    m1.space.containers = vec!["人物:甲".to_string()];
    m1.senses = vec![
        SenseAnchor {
            kind: "感官".to_string(),
            impression: "涩".to_string(),
            intensity: 0.8,
            source: None,
        },
        SenseAnchor {
            kind: "感官".to_string(),
            impression: "凉".to_string(),
            intensity: 0.3,
            source: None,
        },
    ];
    let r1 = s
        .remember(
            &m1,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;
    // M2: senses 涩(0.4)
    let mut m2 = Memory::from_text("淡淡的涩");
    m2.time.absolute_ns = BASE + 2 * DAY;
    m2.space.containers = vec!["人物:乙".to_string()];
    m2.senses = vec![SenseAnchor {
        kind: "感官".to_string(),
        impression: "涩".to_string(),
        intensity: 0.4,
        source: None,
    }];
    let r2 = s
        .remember(
            &m2,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + 2 * DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;
    // M3: explicit sensory anchor only, no senses field
    let mut m3 = Memory::from_text("锚点记忆");
    m3.time.absolute_ns = BASE + 3 * DAY;
    m3.space.containers = vec!["人物:丙".to_string()];
    let r3 = s
        .remember(
            &m3,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                anchors: vec![AnchorV2::new("sensory", "涩", 0.9, Some("agent"))],
                now_ns: Some(BASE + 3 * DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;
    // M4: no senses / anchors
    let r4 = add_plain(&s, "无锚点", BASE + 4 * DAY, &[]);

    let mut req = RecallRequestV2 {
        mode: "anchor".to_string(),
        senses: vec!["涩".to_string()],
        narrative_span_days: 0,
        top_k: 10,
        ..Default::default()
    };
    let out = run(&s, &req);
    assert_eq!(out.mode, "anchor");
    assert_eq!(out.order, "chronological");
    // anchor selected top3 by (count, intensity, distance): M3(.9), M1(.8), M2(.4), chrono order M1,M2,M3
    assert_eq!(ids(&out), vec![r1.id.clone(), r2.id.clone(), r3.id.clone()]);
    assert!(!ids(&out).contains(&r4.id));
    assert!(out.items.iter().all(|i| i.lanes.contains(&"anchor".to_string())));
    assert!(out.anchor_ns != 0, "anchor derived from hit containers");

    // top_k=2 selects M3, M1 by intensity then outputs chrono [M1, M3]
    req.top_k = 2;
    let top2 = run(&s, &req);
    assert_eq!(ids(&top2), vec![r1.id.clone(), r3.id.clone()]);
    assert_eq!(top2.omitted_count, 1);

    // relevance order: M3 before M1 (higher intensity)
    req.top_k = 3;
    req.rank = "relevance".to_string();
    let rel = run(&s, &req);
    assert_eq!(rel.order, "relevance");
    assert_eq!(ids(&rel), vec![r3.id.clone(), r1.id.clone(), r2.id.clone()]);

    // anchors with ns=sensory also trigger sensory recall
    let req2 = RecallRequestV2 {
        mode: "anchor".to_string(),
        anchors: vec![AnchorV2::new("sensory", "涩", 1.0, None)],
        narrative_span_days: 0,
        top_k: 10,
        ..Default::default()
    };
    let out2 = run(&s, &req2);
    assert_eq!(ids(&out2), vec![r1.id.clone(), r2.id.clone(), r3.id.clone()]);

    // narrative_span_days limits anchor hits around derived anchor
    req.rank = "structural".to_string();
    req.top_k = 10;
    req.narrative_span_days = 1;
    let windowed = run(&s, &req);
    assert!(windowed.items.len() < 3, "span=1 limits anchor hits around anchor");

    // no senses/anchors -> warning + empty
    let empty_req = RecallRequestV2 {
        mode: "anchor".to_string(),
        ..Default::default()
    };
    let empty = run(&s, &empty_req);
    assert!(empty.items.is_empty());
    assert!(empty.warnings.iter().any(|w| w.contains("anchor mode requires")));
}

// ── hints / candidate_ids ──

#[test]
fn hints_boost_selection_and_relevance_but_keep_chronological_order() {
    let (s, _d) = store();
    let m1 = add_plain(&s, "青瓷碗 线索 记录", BASE + DAY, &["人物:甲"]);
    let m2 = add_plain(&s, "无关内容 流水账", BASE + 2 * DAY, &["feature:auth"]);
    let m3 = add_plain(&s, "其他内容", BASE + 3 * DAY, &["人物:乙"]);

    let mut req = narr_req();
    req.top_k = 10;
    req.explain = true;

    // baseline scores (no hints)
    let base = run(&s, &req);
    assert_eq!(ids(&base), vec![m1.id.clone(), m2.id.clone(), m3.id.clone()]);
    assert!(base.items.iter().all(|i| !i.lanes.contains(&"hints".to_string())));
    let score_m1_base = base.items[0].score;

    // terms hint: lexical/substring; boosts score + lane hints; chronological order unchanged
    req.hints = Hints {
        terms: vec!["青瓷碗".to_string()],
        entities: vec![],
        tags: vec![],
    };
    let hinted = run(&s, &req);
    assert_eq!(
        ids(&hinted),
        vec![m1.id.clone(), m2.id.clone(), m3.id.clone()],
        "chronological order must not change"
    );
    assert!(hinted.items[0].lanes.contains(&"hints".to_string()));
    assert!(hinted.items[0].why.contains("hints 1/1"));
    assert!(hinted.items[0].score > score_m1_base);
    assert!(!hinted.items[1].lanes.contains(&"hints".to_string()));
    assert_eq!(hinted.explain.len(), 3);
    assert_eq!(hinted.explain[0].id, m1.id.clone());
    assert!(hinted.explain[0].lanes.contains(&"hints".to_string()));

    // rank=relevance: hinted m1 overtakes time-proximity leaders
    let mut rel = narr_req();
    rel.rank = "relevance".to_string();
    rel.top_k = 2;
    let rel_base = run(&s, &rel);
    assert!(
        !ids(&rel_base).contains(&m1.id),
        "without hints m1 is not in top2 by score"
    );
    rel.hints = Hints {
        terms: vec!["青瓷碗".to_string()],
        entities: vec![],
        tags: vec![],
    };
    let rel_hint = run(&s, &rel);
    assert_eq!(rel_hint.items[0].meta.id, m1.id, "hinted candidate overtakes by score");
    assert_eq!(ids(&rel_hint).len(), 2);

    // tags hint matches containers (m2 has feature:auth), not text
    let mut tag_req = narr_req();
    tag_req.top_k = 10;
    tag_req.hints = Hints {
        terms: vec![],
        entities: vec![],
        tags: vec!["feature:auth".to_string()],
    };
    let tag_out = run(&s, &tag_req);
    let m2_item = tag_out.items.iter().find(|i| i.meta.id == m2.id).unwrap();
    assert!(m2_item.lanes.contains(&"hints".to_string()));
    assert!(m2_item.why.contains("hints 1/1"));
    assert!(
        !tag_out
            .items
            .iter()
            .find(|i| i.meta.id == m1.id)
            .unwrap()
            .lanes
            .contains(&"hints".to_string())
    );

    // entities hint matches text
    let mut ent_req = narr_req();
    ent_req.top_k = 10;
    ent_req.hints = Hints {
        terms: vec![],
        entities: vec!["青瓷碗".to_string()],
        tags: vec![],
    };
    let ent_out = run(&s, &ent_req);
    assert!(ent_out.items[0].lanes.contains(&"hints".to_string()));

    // empty hint values -> warning, no panic
    let mut empty_hint = narr_req();
    empty_hint.hints = Hints {
        terms: vec!["   ".to_string()],
        entities: vec![],
        tags: vec![],
    };
    let eh = run(&s, &empty_hint);
    assert!(
        eh.warnings
            .iter()
            .any(|w| w.contains("hints: all hint values are empty"))
    );
}

#[test]
fn candidate_ids_add_candidates_with_lane_and_validate() {
    let (s, _d) = store();
    let m1 = add_plain(&s, "window inside", BASE + 10 * DAY, &[]);
    let m2 = add_plain(&s, "far outside window", BASE + DAY, &[]);
    let archived = add_plain(&s, "archived candidate", BASE + 2 * DAY, &[]);
    s.retire(&archived.id, RetireMode::Archive, None, Some("test")).unwrap();

    // narrative span=1 around BASE+10d -> only m1 as base candidate
    let mut req = RecallRequestV2 {
        narrative_span_days: 1,
        anchor_override_ns: Some(BASE + 10 * DAY),
        top_k: 10,
        ..Default::default()
    };
    let base = run(&s, &req);
    assert_eq!(ids(&base), vec![m1.id.clone()]);

    req.candidate_ids = vec![
        m2.id.clone(),
        m2.id.clone(),
        archived.id.clone(),
        "01ARZ3NDEKTSV4RRFFQ69G5FZZ".to_string(),
    ];
    let out = run(&s, &req);
    let out_ids = ids(&out);
    assert!(out_ids.contains(&m1.id));
    assert!(
        out_ids.contains(&m2.id),
        "candidate_ids adds record outside time window"
    );
    assert!(
        !out_ids.contains(&archived.id),
        "candidate_ids still goes through generic filters"
    );
    let m2_item = out.items.iter().find(|i| i.meta.id == m2.id).unwrap();
    assert!(m2_item.lanes.contains(&"candidate".to_string()));
    assert!(out.warnings.iter().any(|w| w.contains("candidate_ids: missing id")));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("candidate_ids: id(s) excluded by filters"))
    );
    assert_eq!(out.total_candidates, 2, "duplicate candidate id added once");
}

// ── padding / truncation / cursor pagination ──

#[test]
fn token_budget_max_chars_and_cursor_pagination_no_dup_no_loss() {
    let (s, _d) = store();
    let mut added = Vec::new();
    for i in 0..5 {
        let text = format!("记忆条目{i}: {}", "长".repeat(80));
        added.push(add_plain(&s, &text, BASE + i as i64 * DAY, &[]));
    }
    let mut req = narr_req();
    req.top_k = 10; // all 5 within selected pool
    req.token_budget = Some(20);
    req.max_chars_per_item = 10;
    req.explain = true;

    let p1 = run(&s, &req);
    assert_eq!(p1.items.len(), 2, "2 truncated items fit budget 20");
    assert!(p1.truncated);
    assert_eq!(p1.omitted_count, 3);
    assert_eq!(p1.omitted_ids.len(), 3);
    assert!(p1.used_tokens <= 20);
    assert_eq!(p1.used_tokens, p1.items.iter().map(|i| i.tokens).sum::<usize>());
    for it in &p1.items {
        assert!(it.text_truncated);
        let t = text_of_memory(&it.memory);
        assert_eq!(t.chars().count(), 10, "truncated to max_chars_per_item");
        assert!(t.ends_with('…'));
        assert_eq!(it.tokens, estimate_token_count(&t));
        assert!(it.tokens > 0);
    }
    assert_eq!(p1.explain.len(), 2);
    let cur1 = p1.next_cursor.clone().expect("more pages remain");
    assert!(cur1.chars().all(|c| c.is_ascii_hexdigit()));

    // cursor stability: same request+store -> same next_cursor and same items
    let p1_again = run(&s, &req);
    assert_eq!(p1_again.next_cursor, p1.next_cursor);
    assert_eq!(ids(&p1_again), ids(&p1));

    // page 2
    let mut req2 = req.clone();
    req2.cursor = Some(cur1);
    let p2 = run(&s, &req2);
    assert_eq!(p2.items.len(), 2);
    assert!(p2.truncated);
    assert_eq!(p2.omitted_count, 1);
    let cur2 = p2.next_cursor.clone().expect("third page remains");
    let p2_again = run(&s, &req2);
    assert_eq!(p2_again.next_cursor, Some(cur2.clone()));
    assert_eq!(ids(&p2_again), ids(&p2));

    // page 3
    let mut req3 = req.clone();
    req3.cursor = Some(cur2);
    let p3 = run(&s, &req3);
    assert_eq!(p3.items.len(), 1);
    assert!(!p3.truncated);
    assert_eq!(p3.omitted_count, 0);
    assert!(p3.next_cursor.is_none());

    // union = all 5, no duplicates, in chronological order
    let mut all: Vec<String> = Vec::new();
    all.extend(ids(&p1));
    all.extend(ids(&p2));
    all.extend(ids(&p3));
    assert_eq!(all.len(), 5);
    let uniq: std::collections::HashSet<&String> = all.iter().collect();
    assert_eq!(uniq.len(), 5, "no duplicates across pages");
    let expected: Vec<String> = added.iter().map(|e| e.id.clone()).collect();
    assert_eq!(all, expected, "no loss and chronological order preserved");

    // max_chars_per_item = 0 -> unlimited; large -> not truncated
    let mut untrunc = narr_req();
    untrunc.top_k = 10;
    untrunc.max_chars_per_item = 0;
    let all_out = run(&s, &untrunc);
    assert_eq!(all_out.items.len(), 5);
    assert!(all_out.items.iter().all(|i| !i.text_truncated));
    assert!(texts(&all_out)[0].chars().count() > 80);
    untrunc.max_chars_per_item = 500;
    let big = run(&s, &untrunc);
    assert!(big.items.iter().all(|i| !i.text_truncated));
    assert_eq!(big.next_cursor, None);
}

#[test]
fn relevance_pagination_covers_full_candidate_pool() {
    let (s, _d) = store();
    for i in 0..5 {
        add_plain(&s, &format!("rel-{i}"), BASE + i as i64 * DAY, &[]);
    }
    let mut req = narr_req();
    req.rank = "relevance".to_string();
    req.top_k = 2;
    let p1 = run(&s, &req);
    assert_eq!(p1.items.len(), 2);
    assert!(p1.truncated, "3 candidates remain");
    assert_eq!(p1.omitted_count, 3);
    let c1 = p1.next_cursor.clone().expect("cursor for page 2");
    let mut r2 = req.clone();
    r2.cursor = Some(c1);
    let p2 = run(&s, &r2);
    assert_eq!(p2.items.len(), 2);
    assert_eq!(p2.omitted_count, 1);
    let c2 = p2.next_cursor.clone().expect("cursor for page 3");
    let mut r3 = req.clone();
    r3.cursor = Some(c2);
    let p3 = run(&s, &r3);
    assert_eq!(p3.items.len(), 1);
    assert_eq!(p3.omitted_count, 0);
    assert!(!p3.truncated);
    assert!(p3.next_cursor.is_none());

    let mut all = ids(&p1);
    all.extend(ids(&p2));
    all.extend(ids(&p3));
    assert_eq!(all.len(), 5);
    let uniq: std::collections::HashSet<&String> = all.iter().collect();
    assert_eq!(uniq.len(), 5, "no duplicates");
    // scores are non-increasing across the concatenated relevance stream
    let scores: Vec<f32> = p1
        .items
        .iter()
        .chain(p2.items.iter())
        .chain(p3.items.iter())
        .map(|i| i.score)
        .collect();
    for w in scores.windows(2) {
        assert!(w[0] >= w[1], "relevance order broken: {:?}", scores);
    }
}

#[test]
fn budget_too_small_for_first_item_yields_empty_with_visible_omitted() {
    let (s, _d) = store();
    for i in 0..4 {
        add_plain(&s, &format!("item {i} with some text"), BASE + i as i64 * DAY, &[]);
    }
    let mut req = narr_req();
    req.top_k = 10;
    req.token_budget = Some(1);
    let out = run(&s, &req);
    assert!(out.items.is_empty(), "first item alone exceeds budget");
    assert!(out.truncated);
    assert_eq!(
        out.omitted_count, 4,
        "omitted_count = total candidates when nothing selected"
    );
    assert_eq!(out.omitted_ids.len(), 4);
    assert!(out.next_cursor.is_none());
    assert_eq!(out.total_candidates, 4);

    // empty store: no truncation, no omitted, no cursor
    let (s2, _d2) = store();
    let empty = run(&s2, &req);
    assert!(empty.items.is_empty());
    assert!(!empty.truncated);
    assert_eq!(empty.omitted_count, 0);
    assert!(empty.omitted_ids.is_empty());
    assert!(empty.next_cursor.is_none());
    assert_eq!(empty.total_candidates, 0);
}

#[test]
fn cursor_invalid_and_mismatched_are_visible_and_ignored() {
    let (s, _d) = store();
    let a = add_plain(&s, "A", BASE + DAY, &[]);
    let b = add_plain(&s, "B", BASE + 2 * DAY, &[]);
    // relevance stream paginates over all candidates: top_k=1 gives a cursor
    let mut req = narr_req();
    req.rank = "relevance".to_string();
    req.top_k = 1;
    let first = run(&s, &req);
    assert_eq!(first.items.len(), 1);
    let good = first.next_cursor.clone().expect("cursor");

    // invalid hex
    let mut bad = narr_req();
    bad.top_k = 10;
    bad.cursor = Some("not-hex-at-all".to_string());
    let out = run(&s, &bad);
    assert_eq!(
        ids(&out),
        vec![a.id.clone(), b.id.clone()],
        "invalid cursor ignored -> from start"
    );
    assert!(out.warnings.iter().any(|w| w.contains("invalid hex cursor")));

    // valid cursor but mismatched order/mode
    let mut mism = narr_req();
    mism.top_k = 10;
    mism.order = Order::RecentFirst;
    mism.cursor = Some(good.clone());
    let out = run(&s, &mism);
    assert_eq!(out.items.len(), 2);
    assert!(out.warnings.iter().any(|w| w.contains("does not match")));

    // matching cursor resumes after the first relevance item
    let mut ok = narr_req();
    ok.rank = "relevance".to_string();
    ok.top_k = 10;
    ok.cursor = Some(good);
    let out = run(&s, &ok);
    assert_eq!(out.items.len(), 1, "resume after first item");
    let first_id = ids(&first)[0].clone();
    assert_ne!(ids(&out)[0], first_id);
}

#[test]
fn unicode_safe_truncation() {
    let (s, _d) = store();
    let text = "汉字😀emoji混合文本很长很长";
    add_plain(&s, text, BASE + DAY, &[]);
    let mut req = narr_req();
    req.max_chars_per_item = 5;
    let out = run(&s, &req);
    let t = text_of_memory(&out.items[0].memory);
    assert!(out.items[0].text_truncated);
    assert_eq!(t.chars().count(), 5);
    assert!(t.ends_with('…'));
    // exactly at limit -> not truncated
    req.max_chars_per_item = text.chars().count();
    let exact = run(&s, &req);
    assert!(!exact.items[0].text_truncated);
    assert_eq!(text_of_memory(&exact.items[0].memory), text);
}

// ── group_by ──

#[test]
fn group_by_tag_kind_and_timeline() {
    let (s, _d) = store();
    let a = add_mem(&s, "A", BASE + DAY, &["feature:auth", "人物:甲"], "event");
    let b = add_mem(&s, "B", BASE + 2 * DAY, &["feature:ui"], "fact");
    let c = add_mem(&s, "C", BASE + 3 * DAY, &[], "event");
    let d = add_mem(&s, "D", BASE + 4 * DAY, &["feature:auth"], "decision");

    let mut req = narr_req();
    req.top_k = 10;
    req.containers = vec!["feature:auth".to_string()];
    req.group_by = Some("tag".to_string());
    let out = run(&s, &req);
    assert_eq!(out.groups.len(), 3, "groups: {:?}", out.groups);
    assert_eq!(out.groups[0].key, "feature:auth");
    assert_eq!(out.groups[0].ids, vec![a.id.clone(), d.id.clone()]);
    assert_eq!(out.groups[0].count, 2);
    assert_eq!(out.groups[0].time_range, Some((BASE + DAY, BASE + 4 * DAY)));
    assert_eq!(out.groups[1].key, "feature:ui");
    assert_eq!(out.groups[1].ids, vec![b.id.clone()]);
    assert_eq!(out.groups[2].key, "untagged");
    assert_eq!(out.groups[2].ids, vec![c.id.clone()]);

    req.group_by = Some("kind".to_string());
    let by_kind = run(&s, &req);
    let keys: Vec<&str> = by_kind.groups.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(keys, vec!["event", "fact", "decision"]);
    assert_eq!(by_kind.groups[0].ids, vec![a.id.clone(), c.id.clone()]);
    assert_eq!(by_kind.groups[1].ids, vec![b.id.clone()]);
    assert_eq!(by_kind.groups[2].ids, vec![d.id.clone()]);

    req.group_by = Some("timeline".to_string());
    let by_tl = run(&s, &req);
    assert_eq!(by_tl.groups.len(), 1);
    assert_eq!(by_tl.groups[0].key, "narrative");
    assert_eq!(by_tl.groups[0].count, 4);

    // None -> no groups
    req.group_by = None;
    assert!(run(&s, &req).groups.is_empty());

    // invalid -> warning + no groups
    req.group_by = Some("bogus".to_string());
    let bad = run(&s, &req);
    assert!(bad.groups.is_empty());
    assert!(bad.warnings.iter().any(|w| w.contains("group_by: unknown value")));
}

// ── expand_links ──

#[test]
fn expand_links_one_hop_dedupe_budget_topk_and_type_filter() {
    let (s, _d) = store();
    let a = add_plain(&s, "alpha", BASE + DAY, &[]);
    let b = add_plain(&s, "beta", BASE + 2 * DAY, &[]);
    let c = add_plain(&s, "gamma", BASE + 3 * DAY, &[]);
    let d = add_plain(&s, "delta", BASE + 4 * DAY, &[]);
    s.add_link(&a.id, &b.id, "related", None, "test").unwrap();
    s.add_link(&a.id, &c.id, "related", None, "test").unwrap();
    s.add_link(&a.id, &d.id, "depends_on", None, "test").unwrap();

    let mut req = RecallRequestV2 {
        mode: "ids".to_string(),
        ids: vec![a.id.clone()],
        top_k: 10,
        ..Default::default()
    };
    // expand_links=0 -> off, no expansion and no omissions
    let off = run(&s, &req);
    assert_eq!(ids(&off), vec![a.id.clone()]);
    assert!(!off.truncated);
    assert_eq!(off.omitted_count, 0);

    // expand_links=1 -> first discovered (B); C/D overflow visible
    req.expand_links = 1;
    let one = run(&s, &req);
    assert_eq!(ids(&one), vec![a.id.clone(), b.id.clone()]);
    let b_item = &one.items[1];
    assert!(b_item.lanes.contains(&"links".to_string()));
    assert!(b_item.why.contains("related"));
    assert!(one.truncated);
    assert_eq!(one.omitted_count, 2);
    assert_eq!(one.omitted_ids, vec![c.id.clone(), d.id.clone()]);

    // expand_links=2 -> A, B, C; D overflow
    req.expand_links = 2;
    let two = run(&s, &req);
    assert_eq!(ids(&two), vec![a.id.clone(), b.id.clone(), c.id.clone()]);
    assert_eq!(two.omitted_count, 1);

    // expand_links=10 -> all targets added
    req.expand_links = 10;
    let all = run(&s, &req);
    assert_eq!(ids(&all), vec![a.id.clone(), b.id.clone(), c.id.clone(), d.id.clone()]);
    assert!(!all.truncated);
    assert_eq!(all.omitted_count, 0);

    // link_types filter
    req.expand_links = 10;
    req.link_types = vec!["depends_on".to_string()];
    let dep = run(&s, &req);
    assert_eq!(ids(&dep), vec![a.id.clone(), d.id.clone()]);

    // top_k constrains expansion
    let mut cap = RecallRequestV2 {
        mode: "ids".to_string(),
        ids: vec![a.id.clone()],
        top_k: 1,
        expand_links: 10,
        ..Default::default()
    };
    let capped = run(&s, &cap);
    assert_eq!(ids(&capped), vec![a.id.clone()]);
    assert!(capped.truncated);
    assert_eq!(capped.omitted_count, 3);
    assert_eq!(capped.omitted_ids, vec![b.id.clone(), c.id.clone(), d.id.clone()]);

    // token_budget constrains expansion (B alone exceeds remaining budget)
    cap.top_k = 10;
    cap.token_budget = Some(estimate_token_count("alpha"));
    let budgeted = run(&s, &cap);
    assert_eq!(ids(&budgeted), vec![a.id.clone()]);
    assert!(budgeted.truncated);
    assert_eq!(budgeted.omitted_count, 3);
    assert!(budgeted.used_tokens <= estimate_token_count("alpha"));

    // archived target is filtered out silently and next target fills the slot
    s.retire(&b.id, RetireMode::Archive, None, Some("test")).unwrap();
    req.expand_links = 1;
    req.link_types = vec![];
    let filtered = run(&s, &req);
    assert_eq!(ids(&filtered), vec![a.id.clone(), c.id.clone()]);
    assert!(!filtered.omitted_ids.contains(&b.id));
}

// ── hybrid lane ──

#[test]
fn hybrid_default_off_and_on_adds_lane_and_vector_candidates() {
    let (s, _d) = store();
    // recent & high base score, no lexical overlap with the query
    let recent = add_plain(&s, "unrelated recent note zeta", BASE + 9 * DAY, &[]);
    // old & low base score, exact lexical overlap with the query
    let old = add_plain(&s, "alpha beta gamma delta", BASE + DAY, &[]);
    let mut req = narr_req();
    req.query = "alpha beta gamma delta".to_string();
    req.top_k = 1;

    // default off: hybrid disabled, no hybrid lane, unchanged results
    let off1 = run(&s, &req);
    assert!(!off1.capabilities.hybrid);
    assert_eq!(ids(&off1), vec![recent.id.clone()]);
    assert!(off1.items.iter().all(|i| !i.lanes.contains(&"hybrid".to_string())));
    let base_score_recent = off1.items[0].score;
    let off2 = run(&s, &req);
    assert_eq!(
        off2.items[0].score, base_score_recent,
        "default off must not change scores"
    );

    // hybrid on: old memory gets cosine bonus and overtakes by score
    req.hybrid = true;
    let on = run(&s, &req);
    assert!(on.capabilities.hybrid);
    assert_eq!(
        ids(&on),
        vec![old.id.clone()],
        "hybrid cosine lifts old lexical match to top1"
    );
    let old_item = &on.items[0];
    assert!(old_item.lanes.contains(&"hybrid".to_string()));
    assert!(old_item.why.contains("hybrid cosine"));
    assert!(old_item.score > 1.0, "base 0.8 + cosine bonus");
    let on2 = run(&s, &req);
    assert_eq!(ids(&on2), ids(&on));
    assert_eq!(on2.items[0].score, old_item.score, "hybrid deterministic");

    // vector lane adds candidates outside the time window (full-store scan)
    let mut req_add = RecallRequestV2 {
        query: "alpha beta gamma delta".to_string(),
        narrative_span_days: 1,
        anchor_override_ns: Some(BASE + 10 * DAY),
        top_k: 10,
        hybrid: true,
        ..Default::default()
    };
    let off_add = {
        req_add.hybrid = false;
        run(&s, &req_add)
    };
    assert_eq!(
        ids(&off_add),
        vec![recent.id.clone()],
        "only the in-window memory is a base candidate"
    );
    req_add.hybrid = true;
    let on_add = run(&s, &req_add);
    let on_ids = ids(&on_add);
    assert!(on_ids.contains(&recent.id));
    assert!(on_ids.contains(&old.id), "vector candidate added from full store");
    let old_added = on_add.items.iter().find(|i| i.meta.id == old.id).unwrap();
    assert!(old_added.lanes.contains(&"hybrid".to_string()));
    assert!(old_added.why.contains("vector lane"));
    assert_eq!(on_add.total_candidates, 2);

    // hybrid with empty query -> warning, capabilities true, results unchanged from off
    let mut req_empty = narr_req();
    req_empty.hybrid = true;
    req_empty.top_k = 10;
    let hq = run(&s, &req_empty);
    assert!(hq.capabilities.hybrid);
    assert!(hq.warnings.iter().any(|w| w.contains("query is empty")));
    assert_eq!(hq.items.len(), 2);
    assert!(hq.items.iter().all(|i| !i.lanes.contains(&"hybrid".to_string())));

    // non-narrative mode: warning that new vector candidates are not added; existing gets bonus if query matches
    let mut req_recent = RecallRequestV2 {
        mode: "recent".to_string(),
        query: "alpha beta gamma delta".to_string(),
        top_k: 10,
        hybrid: true,
        ..Default::default()
    };
    let rec = run(&s, &req_recent);
    assert!(rec.capabilities.hybrid);
    assert!(
        rec.warnings
            .iter()
            .any(|w| w.contains("only added in narrative/search"))
    );
    assert!(rec.items.iter().any(|i| i.lanes.contains(&"hybrid".to_string())));
    req_recent.hybrid = false;
    let rec_off = run(&s, &req_recent);
    assert_eq!(
        ids(&rec_off),
        ids(&rec),
        "hybrid must not add candidates in recent mode"
    );
}

// ── span / chapter / min_energy / dimensions ──

#[test]
fn narrative_span_chapter_span_min_energy_and_dimensions() {
    let (s, _d) = store();
    // chapters 1, 3, 6 with increasing time
    let mut c1 = Memory::from_text("chapter one");
    c1.time.absolute_ns = BASE + DAY;
    c1.chapter_index = "第1回".to_string();
    c1.space.containers = vec!["人物:甲".to_string()];
    let r1 = s
        .remember(
            &c1,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;
    let mut c3 = Memory::from_text("chapter three");
    c3.time.absolute_ns = BASE + 3 * DAY;
    c3.chapter_index = "第3回".to_string();
    c3.space.containers = vec!["人物:甲".to_string()];
    let r3 = s
        .remember(
            &c3,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + 3 * DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;
    let mut c6 = Memory::from_text("chapter six");
    c6.time.absolute_ns = BASE + 6 * DAY;
    c6.chapter_index = "第6回".to_string();
    c6.space.containers = vec!["人物:甲".to_string()];
    let r6 = s
        .remember(
            &c6,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + 6 * DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;
    let plain = add_plain(&s, "outside chapter", BASE + 20 * DAY, &["人物:甲"]);

    // chapter_span=1 around anchor chapter 6 -> only chapter 6 within window (times BASE+6d)
    let mut req = RecallRequestV2 {
        containers: vec!["人物:甲".to_string()],
        chapter_span: 1,
        narrative_span_days: 0,
        top_k: 10,
        ..Default::default()
    };
    let out = run(&s, &req);
    assert_eq!(
        ids(&out),
        vec![r6.id.clone()],
        "chapter 1 and 3 are outside ±1 of anchor chapter 6; plain has no chapter"
    );
    assert!(out.recall_paths.iter().any(|p| p.contains("章节窗")));

    req.chapter_span = 3;
    let out3 = run(&s, &req);
    assert_eq!(ids(&out3), vec![r3.id.clone(), r6.id.clone()]);
    let _ = (&r1, &plain);

    // narrative_span_days window around anchor (latest narrative-time = plain at BASE+20d)
    let mut req_span = RecallRequestV2 {
        containers: vec!["人物:甲".to_string()],
        narrative_span_days: 2,
        top_k: 10,
        ..Default::default()
    };
    let span = run(&s, &req_span);
    assert_eq!(
        ids(&span),
        vec![plain.id.clone()],
        "only plain is within 2 days of anchor BASE+20d"
    );
    req_span.narrative_span_days = 0;
    let all = run(&s, &req_span);
    assert_eq!(all.items.len(), 4);

    // min_energy filter (effective energy > min_energy, strict)
    let mut high = Memory::from_text("high energy");
    high.time.absolute_ns = BASE + 22 * DAY;
    high.potential_energy = 0.9;
    let rh = s
        .remember(
            &high,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                now_ns: Some(BASE + 22 * DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;
    let mut req_energy = RecallRequestV2 {
        narrative_span_days: 0,
        anchor_override_ns: Some(BASE + 22 * DAY),
        min_energy: 0.5,
        top_k: 10,
        ..Default::default()
    };
    let energy = run(&s, &req_energy);
    assert_eq!(
        ids(&energy),
        vec![rh.id.clone()],
        "only effective_energy > 0.5 survives"
    );

    // dimensions: unknown dims yield no candidates + warning; ["地"] restricts to container overlap
    req_energy.min_energy = 0.0;
    req_energy.dimensions = vec!["foo".to_string()];
    let unknown = run(&s, &req_energy);
    assert!(unknown.items.is_empty());
    assert!(unknown.warnings.iter().any(|w| w.contains("unknown value")));
    assert!(unknown.recall_paths.iter().any(|p| p.contains("未识别的维度")));

    let mut req_dim = RecallRequestV2 {
        narrative_span_days: 0,
        anchor_override_ns: Some(BASE + 22 * DAY),
        containers: vec!["人物:甲".to_string()],
        dimensions: vec!["地".to_string()],
        top_k: 10,
        ..Default::default()
    };
    let dim_out = run(&s, &req_dim);
    assert_eq!(dim_out.items.len(), 4, "all 人物:甲 records via 地");
    assert!(
        !ids(&dim_out).contains(&rh.id),
        "non-matching container excluded when only 地 expands"
    );
    // dimensions ignored outside narrative/search -> warning
    req_dim.mode = "recent".to_string();
    let ignored = run(&s, &req_dim);
    assert!(ignored.warnings.iter().any(|w| w.contains("dimensions: ignored")));
}

// ── empty / error visibility / serde ──

#[test]
fn empty_result_and_error_visibility() {
    let (s, _d) = store();

    // default on empty store: clean empty output, capabilities advertised
    let req = RecallRequestV2::default();
    assert_eq!(req.mode, "narrative");
    assert_eq!(req.top_k, 10);
    assert_eq!(req.narrative_span_days, 30);
    assert_eq!(req.max_chars_per_item, 2000);
    assert_eq!(req.depth, 1);
    assert_eq!(req.order, Order::Chronological);
    let out = run(&s, &req);
    assert_eq!(out.mode, "narrative");
    assert_eq!(out.rank, "structural");
    assert_eq!(out.order, "chronological");
    assert!(out.items.is_empty());
    assert!(out.groups.is_empty());
    assert!(out.explain.is_empty());
    assert!(out.omitted_ids.is_empty());
    assert_eq!(out.omitted_count, 0);
    assert!(!out.truncated);
    assert!(out.next_cursor.is_none());
    assert_eq!(out.used_tokens, 0);
    assert_eq!(out.token_estimate.tokens, 0);
    assert_eq!(out.capabilities.schema, 2);
    assert!(out.capabilities.lexical);
    assert!(!out.capabilities.vector);
    assert!(out.capabilities.hints);
    assert!(out.capabilities.links);
    assert!(!out.capabilities.hybrid);
    assert!(out.capabilities.brief);
    assert!(out.capabilities.audit);
    assert!(out.warnings.is_empty(), "warnings={:?}", out.warnings);
    assert_eq!(out.filter["mode"], "narrative");
    assert_eq!(out.filter["top_k"], 10);

    // unknown mode
    let bad = run(
        &s,
        &RecallRequestV2 {
            mode: "bogus".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(bad.mode, "invalid");
    assert_eq!(bad.order, "invalid");
    assert!(bad.items.is_empty());
    assert!(bad.warnings.iter().any(|w| w.contains("unknown mode")));
    assert_eq!(bad.total_candidates, 0);

    // invalid group_by / rank / cursor warnings
    let mut req_warn = RecallRequestV2 {
        group_by: Some("nope".to_string()),
        rank: "nope".to_string(),
        cursor: Some("zz".to_string()),
        link_types: vec!["nope".to_string()],
        kinds: vec!["nope".to_string()],
        ..Default::default()
    };
    req_warn.mode = "search".to_string();
    let warn = run(&s, &req_warn);
    assert!(warn.warnings.iter().any(|w| w.contains("group_by: unknown value")));
    assert!(warn.warnings.iter().any(|w| w.contains("unknown rank")));
    assert!(warn.warnings.iter().any(|w| w.contains("invalid hex cursor")));
    assert!(
        warn.warnings
            .iter()
            .any(|w| w.contains("link_types: unknown link type"))
    );
    assert!(warn.warnings.iter().any(|w| w.contains("kinds: unknown kind")));
    assert_eq!(warn.rank, "structural");

    // narrative query with no matches and a container that matches nothing -> empty, no error
    let none = run(
        &s,
        &RecallRequestV2 {
            containers: vec!["人物:不存在".to_string()],
            narrative_span_days: 0,
            ..Default::default()
        },
    );
    assert!(none.items.is_empty());
    assert!(none.warnings.is_empty());
    assert!(!none.truncated);
}

#[test]
fn request_and_output_serde_defaults_and_explain_switch() {
    // JSON request with only some fields: defaults fill the rest
    let req: RecallRequestV2 = serde_json::from_value(serde_json::json!({
        "mode": "narrative",
        "query": "hello",
        "order": "recent_first",
        "anchors": [{"ns": "sensory", "key": "涩"}],
        "hints": {"terms": ["hello"]}
    }))
    .unwrap();
    assert_eq!(req.order, Order::RecentFirst);
    assert_eq!(req.top_k, 10);
    assert_eq!(req.narrative_span_days, 30);
    assert_eq!(req.max_chars_per_item, 2000);
    assert_eq!(req.depth, 1);
    assert!(!req.hybrid);
    assert!(!req.explain);
    assert_eq!(req.anchors.len(), 1);
    assert_eq!(req.anchors[0].key, "涩");
    assert_eq!(req.anchors[0].weight, 1.0);
    assert_eq!(req.hints.terms, vec!["hello".to_string()]);
    assert!(req.hints.entities.is_empty());
    assert!(req.ids.is_empty());

    let (s, _d) = store();
    let mut m = Memory::from_text("hello world");
    m.time.absolute_ns = BASE + DAY;
    let r = s
        .remember(
            &m,
            &RememberOptions {
                kind: Some("event".to_string()),
                provenance: Some(user_prov()),
                anchors: vec![AnchorV2::new("sensory", "涩", 0.7, Some("agent"))],
                now_ns: Some(BASE + DAY),
                ..Default::default()
            },
        )
        .unwrap()
        .record;

    let mut req = RecallRequestV2 {
        query: "hello".to_string(),
        narrative_span_days: 0,
        top_k: 10,
        ..Default::default()
    };
    // explain off -> empty explain list
    let out = run(&s, &req);
    assert!(out.explain.is_empty());
    assert_eq!(ids(&out), vec![r.id.clone()]);
    let v = serde_json::to_value(&out).unwrap();
    assert!(v["items"][0]["meta"]["kind"].is_string());
    assert!(v["capabilities"]["hybrid"].is_boolean());
    assert!(v["filter"].is_object());

    // explain on -> one entry per item with lanes/score/why
    req.explain = true;
    let out = run(&s, &req);
    assert_eq!(out.explain.len(), out.items.len());
    assert_eq!(out.explain[0].id, r.id.clone());
    assert!(out.explain[0].lanes.contains(&"narrative".to_string()));
    assert!(out.explain[0].why == out.items[0].why);
    assert_eq!(out.explain[0].score, out.items[0].score);

    // filter echo
    req.kinds = vec!["event".to_string()];
    req.include_archived = true;
    req.include_derived = true;
    req.include_inbox = true;
    req.include_superseded = true;
    req.group_by = Some("kind".to_string());
    let out = run(&s, &req);
    let f = &out.filter;
    assert_eq!(f["include_archived"], true);
    assert_eq!(f["include_derived"], true);
    assert_eq!(f["include_inbox"], true);
    assert_eq!(f["include_superseded"], true);
    assert_eq!(f["group_by"], "kind");
    assert_eq!(f["order"], "chronological");
    assert_eq!(f["rank"], "structural");
    assert_eq!(out.groups.len(), 1);
    assert_eq!(out.groups[0].key, "event");
}
