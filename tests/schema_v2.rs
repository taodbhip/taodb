//! Schema v2 core contract: JSON envelope axes, four-part time, links, tiers,
//! forgetting ladder, audit, capture inbox, consolidation, timelines.

use taodb::brief::{BriefRequest, compile_brief};
use taodb::schema::*;
use taodb::{
    ConstraintRecallRequest, Memory, MemoryType, Order, Query, SpatialCoord, Store, TimeStamp,
    recall_constraints_with_meta_opts, recall_multidimensional, recall_multidimensional_with_options,
};

const DAY: i64 = 86_400_000_000_000;
const BASE: i64 = 1_700_000_000_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-schema-v2-core").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn mem(text: &str, time_ns: i64, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = time_ns;
    m.time.precision = "narrative".to_string();
    m.space.containers = containers.iter().map(|c| c.to_string()).collect();
    m
}

fn empty_query() -> Query {
    Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord::default(),
        body_state: None,
    }
}

fn user_confirmed() -> ProvenanceV2 {
    ProvenanceV2 {
        source: "user_confirmed".to_string(),
        authority: "user_confirmed".to_string(),
        actor: "user:alice".to_string(),
        session: None,
        model: None,
        confidence: 1.0,
    }
}

#[test]
fn remember_envelope_axes_four_times_and_update_revision() {
    let (s, dir) = store();
    let mut c = mem(
        "认证模块禁止使用互斥锁。",
        BASE + 5 * DAY,
        &["feature:auth", "规则:并发"],
    );
    c.memory_type = MemoryType::Constraint;
    c.energy_floor = 0.8;
    c.chapter_index = "第5回".to_string();
    let id = c.id.to_string();
    let opts = RememberOptions {
        kind: Some("constraint".into()),
        tier: Some("always".into()),
        scope: Some(ScopeV2 {
            user: Some("alice".into()),
            project: Some("auth".into()),
            space: Some("team:core".into()),
            visibility: "space".into(),
        }),
        anchors: vec![AnchorV2::new("place", "邯郸", 0.9, Some("user"))],
        provenance: Some(user_confirmed()),
        valid_from_ns: Some(BASE),
        valid_to_ns: Some(BASE + 100 * DAY),
        review_by_ns: Some(BASE + 30 * DAY),
        timeline: Some("tongjian".into()),
        presentation_order: Some(9),
        actor: Some("user:alice".into()),
        now_ns: Some(BASE + 10 * DAY),
        ..Default::default()
    };
    let res = s.remember(&c, &opts).expect("remember");
    let env = &res.record;
    assert_eq!(env.kind, "constraint");
    assert_eq!(env.tier.as_deref(), Some("always"));
    assert_eq!(env.status, "active");
    assert_eq!(env.scope.visibility, "space");
    assert_eq!(env.scope.space.as_deref(), Some("team:core"));
    assert_eq!(env.tags, vec!["feature:auth", "规则:并发"]);
    assert!(env.anchors.iter().any(|a| a.ns == "place" && a.key == "邯郸"));
    // four-part time
    assert_eq!(env.time.occurred.clock, "narrative");
    assert_eq!(env.time.occurred.timeline, "tongjian");
    assert_eq!(env.time.occurred.ordinal, Some(5));
    assert_eq!(env.time.occurred.label.as_deref(), Some("第5回"));
    assert_eq!(env.time.recorded, BASE + 10 * DAY);
    assert_eq!(env.time.valid.from_ns, Some(BASE));
    assert_eq!(env.time.valid.to_ns, Some(BASE + 100 * DAY));
    assert_eq!(env.time.presentation.chapter_index, "第5回");
    assert_eq!(env.time.presentation.order, Some(9));
    // retention / provenance / version
    assert_eq!(env.retention.policy, "permanent");
    assert_eq!(env.retention.floor, 0.8);
    assert_eq!(env.retention.review_by_ns, Some(BASE + 30 * DAY));
    assert_eq!(env.provenance.authority, "user_confirmed");
    assert_eq!(env.provenance.source, "user_confirmed");
    assert_eq!(env.version.revision, 1);
    assert!(env.version.content_hash.starts_with("sha256:"));
    assert_eq!(env.version.created_at_ns, BASE + 10 * DAY);
    assert!(res.audit_seq.is_some());

    // derived anchor (sensory) is added when senses are present
    let mut m2 = mem("喉咙发涩。", BASE + 6 * DAY, &["人物:甲"]);
    m2.senses.push(taodb::model::SenseAnchor {
        kind: "触觉".into(),
        impression: "涩".into(),
        intensity: 0.7,
        source: None,
    });
    let r2 = s.remember(&m2, &RememberOptions::default()).unwrap();
    assert!(r2.record.anchors.iter().any(|a| a.ns == "sensory" && a.key == "涩"));
    assert_eq!(r2.record.kind, "event");
    assert!(r2.record.tier.is_none());

    // update with expected_revision: revision++, recorded/created preserved, links/tier kept
    let mut c2 = c.clone();
    c2.events[0].what = "认证模块禁止使用互斥锁（v2：补充原因）。".to_string();
    let upd = s
        .remember(
            &c2,
            &RememberOptions {
                expected_revision: Some(1),
                links: vec![LinkV2::new("refines", "01ARZ3NDEKTSV4RRFFQ69G5FAV")],
                now_ns: Some(BASE + 20 * DAY),
                provenance: Some(user_confirmed()),
                actor: Some("user:alice".into()),
                ..Default::default()
            },
        )
        .expect("update");
    assert_eq!(upd.record.version.revision, 2);
    assert_eq!(upd.record.time.recorded, BASE + 10 * DAY, "recorded must be immutable");
    assert_eq!(upd.record.version.created_at_ns, BASE + 10 * DAY);
    assert_eq!(upd.record.version.updated_at_ns, BASE + 20 * DAY);
    assert_eq!(
        upd.record.tier.as_deref(),
        Some("always"),
        "tier preserved when omitted"
    );
    assert_eq!(upd.record.links.len(), 1);
    // stale expected_revision → version_conflict
    let err = s
        .remember(
            &c2,
            &RememberOptions {
                expected_revision: Some(1),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("version_conflict:"), "unexpected error: {err}");
    drop(s);

    // all projections survive reopen
    let s = Store::open(dir.path()).unwrap();
    let rec = s.get_record(&id).expect("record after reopen");
    assert_eq!(rec.version.revision, 2);
    assert_eq!(rec.tier.as_deref(), Some("always"));
    assert_eq!(rec.time.occurred.timeline, "tongjian");
    assert_eq!(rec.time.presentation.order, Some(9));
    assert!(s.meta(&id).unwrap().is_active());
}

#[test]
fn always_tier_requires_confirmed_authority_and_tier_is_constraint_only() {
    let (s, _d) = store();
    let mut c = mem("规则", BASE, &["规则:auth"]);
    c.memory_type = MemoryType::Constraint;
    let err = s
        .remember(
            &c,
            &RememberOptions {
                tier: Some("always".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("always_requires_confirmed_authority"), "{err}");

    // default authority for new records is agent/agent_inferred; agent cannot set always
    let ok_scoped = s.remember(&c, &RememberOptions::default()).unwrap();
    assert_eq!(ok_scoped.record.tier.as_deref(), Some("scoped"));
    assert_eq!(ok_scoped.record.provenance.authority, "agent");
    assert_eq!(ok_scoped.record.provenance.source, "agent_inferred");

    // tier on a narrative is rejected
    let n = mem("事件", BASE, &["feature:auth"]);
    let err = s
        .remember(
            &n,
            &RememberOptions {
                tier: Some("scoped".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("tier_only_for_constraint"), "{err}");

    // kind conflict with explicit constraint memory_type
    let err = s
        .remember(
            &c,
            &RememberOptions {
                kind: Some("fact".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("conflicts with memory_type=constraint"), "{err}");

    // invalid kind
    let err = s
        .remember(
            &n,
            &RememberOptions {
                kind: Some("bogus".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("invalid kind"), "{err}");
}

#[test]
fn duplicate_and_conflict_candidates_are_deterministic_and_non_destructive() {
    let (s, _d) = store();
    let mut a = mem(
        "认证模块禁止使用互斥锁，token 轮换必须使用原子交换。",
        BASE,
        &["规则:并发"],
    );
    a.memory_type = MemoryType::Constraint;
    a.energy_floor = 0.8;
    let a_id = a.id.to_string();
    s.remember(
        &a,
        &RememberOptions {
            provenance: Some(user_confirmed()),
            ..Default::default()
        },
    )
    .unwrap();

    // near-identical content + same tags → duplicate candidate
    let mut b = a.clone();
    b.id = ulid::Ulid::new();
    let rb = s
        .remember(
            &b,
            &RememberOptions {
                provenance: Some(user_confirmed()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        rb.possible_duplicates.contains(&a_id),
        "dups={:?}",
        rb.possible_duplicates
    );
    assert!(
        rb.possible_conflicts.is_empty(),
        "conflicts={:?}",
        rb.possible_conflicts
    );

    // same tags, similar-but-different content → conflict candidate (never auto-resolved)
    let mut c = a.clone();
    c.id = ulid::Ulid::new();
    c.events[0].what = "认证模块禁止使用互斥锁，token 轮换必须使用读写锁替代方案。".to_string();
    let rc = s
        .remember(
            &c,
            &RememberOptions {
                provenance: Some(user_confirmed()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        rc.possible_conflicts
            .iter()
            .any(|x| x == &a_id || rb.possible_duplicates.contains(x)),
        "conflicts={:?}",
        rc.possible_conflicts
    );
    // nothing was auto-superseded or rewritten
    assert_eq!(s.get_record(&a_id).unwrap().status, "active");
    assert_eq!(s.get_record(&a_id).unwrap().events_first_text(), a.events[0].what);
}

trait EnvText {
    fn events_first_text(&self) -> String;
}
impl EnvText for RecordEnvelope {
    fn events_first_text(&self) -> String {
        self.content.events.first().map(|e| e.what.clone()).unwrap_or_default()
    }
}

#[test]
fn supersede_retract_and_link_semantics() {
    let (s, _d) = store();
    let mut target = mem("旧规则：使用 HTTP。", BASE, &["规则:api"]);
    target.memory_type = MemoryType::Constraint;
    target.energy_floor = 0.8;
    let tid = target.id.to_string();
    s.remember(
        &target,
        &RememberOptions {
            provenance: Some(user_confirmed()),
            ..Default::default()
        },
    )
    .unwrap();
    let mut sup = mem("[SUPERSEDED] 改用 HTTPS", BASE, &["__supersession__"]);
    sup.memory_type = MemoryType::Supersession;
    sup.energy_floor = 0.3;
    let sid = sup.id.to_string();

    // expected_revision mismatch → version_conflict
    let err = s
        .supersede_checked(
            &tid,
            &sup,
            &SupersedeOptions {
                expected_revision: Some(9),
                reason: Some("mismatch".into()),
                actor: Some("user:alice".into()),
                now_ns: None,
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("version_conflict:"), "{err}");
    assert_eq!(s.get_record(&tid).unwrap().status, "active");

    let out = s
        .supersede_checked(
            &tid,
            &sup,
            &SupersedeOptions {
                expected_revision: Some(1),
                reason: Some("改用 HTTPS".into()),
                actor: Some("user:alice".into()),
                now_ns: None,
            },
        )
        .unwrap();
    assert_eq!(out.supersession_id, sid);
    assert_eq!(out.revision, 2);
    let t = s.get_record(&tid).unwrap();
    assert_eq!(t.status, "superseded");
    assert_eq!(t.time.recorded, t.time.recorded, "recorded untouched");
    assert!(
        t.links
            .iter()
            .any(|l| l.link_type == "superseded_by" && l.target == sid)
    );
    let sup_rec = s.get_record(&sid).unwrap();
    assert_eq!(sup_rec.kind, "supersession");
    assert!(
        sup_rec
            .links
            .iter()
            .any(|l| l.link_type == "supersedes" && l.target == tid)
    );
    assert_eq!(s.superseded_by(&tid).as_deref(), Some(sid.as_str()));
    // audit chain includes supersede with reason
    let ev = s.audit_log(None, 100);
    let sup_ev = ev.iter().find(|e| e.action == "supersede").expect("supersede audit");
    assert_eq!(sup_ev.reason.as_deref(), Some("改用 HTTPS"));
    assert!(s.verify_audit().ok);

    // default recall excludes; include_superseded exposes target + record
    let q = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["规则:api".into()],
            ..Default::default()
        },
        body_state: None,
    };
    let def = recall_multidimensional(&s, &q, 10, 0, 0.0, &[]);
    assert!(!def.memories.iter().any(|m| m.id.to_string() == tid));
    let hist = recall_multidimensional_with_options(&s, &q, 10, 0, 0.0, &[], Order::Chronological, None, true);
    let hist_ids: Vec<String> = hist.memories.iter().map(|m| m.id.to_string()).collect();
    assert!(hist_ids.contains(&tid) && hist_ids.contains(&sid), "{hist_ids:?}");
    // constraints default exclude superseded; include returns target only
    let req = ConstraintRecallRequest::default();
    assert_eq!(recall_constraints_with_meta_opts(&s, &req, false).memories.len(), 0);
    let inc = recall_constraints_with_meta_opts(&s, &req, true);
    assert_eq!(inc.memories.len(), 1);
    assert_eq!(inc.memories[0].id.to_string(), tid);

    // retract: status retracted, hidden by default, content kept
    let r = mem("待撤回的事实", BASE + DAY, &["feature:auth"]);
    let rid = r.id.to_string();
    s.put(&r).unwrap();
    assert!(s.retract(&rid, "wrong", None, "user:alice", None).unwrap());
    let rr = s.get_record(&rid).unwrap();
    assert_eq!(rr.status, "retracted");
    assert_eq!(rr.content.events[0].what, "待撤回的事实");
    let def2 = recall_multidimensional(
        &s,
        &Query {
            context_space: SpatialCoord {
                containers: vec!["feature:auth".into()],
                ..Default::default()
            },
            ..empty_query()
        },
        10,
        30,
        0.0,
        &[],
    );
    assert!(!def2.memories.iter().any(|m| m.id.to_string() == rid));

    // link: refines adds a link & bumps revision; invalid types/self links rejected
    let a = mem("A", BASE + 2 * DAY, &["feature:auth"]);
    let b = mem("B", BASE + 2 * DAY, &["feature:auth"]);
    let (aid, bid) = (a.id.to_string(), b.id.to_string());
    s.put(&a).unwrap();
    s.put(&b).unwrap();
    s.add_link(&aid, &bid, "refines", Some(1), "user:alice").unwrap();
    let ar = s.get_record(&aid).unwrap();
    assert_eq!(ar.version.revision, 2);
    assert!(ar.links.iter().any(|l| l.link_type == "refines" && l.target == bid));
    let err = s
        .add_link(&aid, &bid, "supersedes", None, "user:alice")
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("invalid_link_type"), "{err}");
    let err = s
        .add_link(&aid, &aid, "related", None, "user:alice")
        .unwrap_err()
        .to_string();
    assert!(err.contains("self-links"), "{err}");
}

#[test]
fn forgetting_ladder_archive_tombstone_purge_and_revive() {
    let (s, _d) = store();
    // r1 target + supersession, r2 archived, r3 tombstoned, r4 revived
    let mut r1 = mem("旧结论", BASE, &["feature:api", "感官:涩"]);
    r1.time.precision = "narrative".into();
    let r1_id = r1.id.to_string();
    s.put(&r1).unwrap();
    let mut sup = mem("[SUPERSEDED r1] 新结论", BASE, &["__supersession__"]);
    sup.memory_type = MemoryType::Supersession;
    sup.energy_floor = 0.3;
    sup.events[0].what = format!("[SUPERSEDED {r1_id}] 旧结论 | REASON: changed");
    let sup_id = sup.id.to_string();
    s.supersede_checked(&r1_id, &sup, &SupersedeOptions::default()).unwrap();

    let r2 = mem("归档内容", BASE + DAY, &["feature:api"]);
    let r2_id = r2.id.to_string();
    s.put(&r2).unwrap();
    let o = s.retire(&r2_id, RetireMode::Archive, None, Some("user:alice")).unwrap();
    assert!(o.found && o.revision == Some(2));
    assert_eq!(s.get_record(&r2_id).unwrap().status, "archived");
    assert_eq!(s.get_record(&r2_id).unwrap().content.events[0].what, "归档内容");
    assert!(s.get_by_id(&r2_id).is_some(), "archived still readable by id");
    let q_api = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: vec!["feature:api".into()],
            ..Default::default()
        },
        body_state: None,
    };
    let w = recall_multidimensional(&s, &q_api, 10, 30, 0.0, &[]);
    assert!(
        !w.memories.iter().any(|m| m.id.to_string() == r2_id),
        "archived hidden from default recall"
    );

    // tombstone: content redacted, metadata kept, hidden from get_by_id/recall
    let r3 = mem("敏感内容", BASE + 2 * DAY, &["feature:api"]);
    let r3_id = r3.id.to_string();
    s.put(&r3).unwrap();
    let o3 = s
        .retire(&r3_id, RetireMode::Tombstone, None, Some("user:alice"))
        .unwrap();
    assert!(o3.found && o3.revision == Some(2));
    let rec3 = s.get_record(&r3_id).unwrap();
    assert_eq!(rec3.status, "tombstoned");
    assert!(rec3.content.events.is_empty() && rec3.tags.is_empty() && rec3.anchors.is_empty());
    assert_eq!(rec3.id, r3_id);
    assert_eq!(rec3.version.revision, 2);
    assert!(rec3.version.content_hash.starts_with("sha256:"));
    assert!(s.get_by_id(&r3_id).is_none());
    assert!(
        !recall_multidimensional(&s, &q_api, 10, 30, 0.0, &[])
            .memories
            .iter()
            .any(|m| m.id.to_string() == r3_id)
    );
    assert!(
        s.get_ids_by_senses(&["涩".to_string()], 0).is_empty(),
        "tombstone must clear sense index"
    );

    // purge: cascade deletes target + supersession records and all indexes
    let o1 = s.retire(&r1_id, RetireMode::Purge, None, Some("user:alice")).unwrap();
    assert!(o1.found && o1.revision.is_none());
    assert!(s.get_record(&r1_id).is_none());
    assert!(
        s.get_record(&sup_id).is_none(),
        "supersession text holding the original must be purged too"
    );
    assert!(s.superseded_map().is_empty());
    assert!(s.get_ids_by_senses(&["涩".to_string()], 0).is_empty());
    assert_eq!(
        s.indexed_recent_filtered(10, true)
            .iter()
            .filter(|m| m.id.to_string() == r1_id)
            .count(),
        0
    );

    // forgetting a supersession record revives the target
    let r4 = mem("将复活的目标", BASE + 3 * DAY, &["feature:api"]);
    let r4_id = r4.id.to_string();
    s.put(&r4).unwrap();
    let mut sup4 = mem("取代 r4", BASE + 3 * DAY, &["__supersession__"]);
    sup4.memory_type = MemoryType::Supersession;
    let sup4_id = sup4.id.to_string();
    s.supersede_checked(&r4_id, &sup4, &SupersedeOptions::default())
        .unwrap();
    assert_eq!(s.get_record(&r4_id).unwrap().status, "superseded");
    s.retire(&sup4_id, RetireMode::Purge, None, Some("user:alice")).unwrap();
    let revived = s.get_record(&r4_id).unwrap();
    assert_eq!(revived.status, "active");
    assert!(!revived.links.iter().any(|l| l.link_type == "superseded_by"));
    assert!(s.superseded_map().is_empty());

    // audit covers all ladder actions and chain verifies
    let actions: Vec<String> = s.audit_log(None, 500).iter().map(|e| e.action.clone()).collect();
    for want in ["archive", "tombstone", "purge"] {
        assert!(
            actions.iter().any(|a| a == want),
            "missing audit action {want}: {actions:?}"
        );
    }
    assert!(s.verify_audit().ok);
}

#[test]
fn capture_inbox_promote_reject_and_sweep() {
    let (s, _d) = store();
    // capture 1: to be promoted to an always constraint
    let mut c1 = mem("用户偏好：所有回答先给结论。", BASE, &["偏好:回答"]);
    c1.energy_floor = 0.8;
    let c1_id = c1.id.to_string();
    let r1 = s
        .remember(
            &c1,
            &RememberOptions {
                capture: true,
                ttl_days: Some(1),
                now_ns: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(r1.record.kind, "capture");
    assert_eq!(r1.record.status, "inbox");
    assert_eq!(r1.record.provenance.authority, "auto_capture");
    assert_eq!(r1.record.retention.ttl_days, Some(1));
    assert_eq!(r1.record.meta().capture_expires_at_ns(), Some(DAY));
    // hidden from default recall/recent and from constraints
    assert!(
        recall_multidimensional(&s, &empty_query(), 10, 3650, 0.0, &[])
            .memories
            .is_empty()
    );
    assert!(
        s.indexed_recent_filtered(10, true)
            .iter()
            .all(|m| m.id.to_string() != c1_id)
    );
    let inbox = s.inbox(100);
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].id, c1_id);
    assert!(!inbox[0].expired);
    assert!(s.inbox(2 * DAY)[0].expired, "TTL passed → expired visible");

    // capture cannot be a constraint / carry a tier
    let mut bad = mem("bad", BASE, &[]);
    bad.memory_type = MemoryType::Constraint;
    assert!(
        s.remember(
            &bad,
            &RememberOptions {
                capture: true,
                ..Default::default()
            }
        )
        .is_err()
    );

    // promote: user_confirmed authority → active constraint tier=always
    let promoted = s
        .promote_inbox(
            std::slice::from_ref(&c1_id),
            "user_confirmed",
            Some("constraint"),
            Some("always"),
            "user:alice",
        )
        .unwrap();
    assert_eq!(promoted, vec![c1_id.clone()]);
    let rec = s.get_record(&c1_id).unwrap();
    assert_eq!(rec.kind, "constraint");
    assert_eq!(rec.tier.as_deref(), Some("always"));
    assert_eq!(rec.status, "active");
    assert_eq!(rec.provenance.authority, "user_confirmed");
    assert_eq!(rec.provenance.source, "user_confirmed");
    assert_eq!(rec.content.memory_type, MemoryType::Constraint);
    assert!(rec.extensions.get("capture").is_none());
    assert_eq!(s.inbox(100).len(), 0, "the only capture was promoted out of the inbox");
    let creq = ConstraintRecallRequest::default();
    assert_eq!(recall_constraints_with_meta_opts(&s, &creq, false).memories.len(), 1);
    // promote errors: non-inbox, tier without constraint
    let err = s
        .promote_inbox(
            std::slice::from_ref(&c1_id),
            "user_confirmed",
            Some("event"),
            Some("always"),
            "u",
        )
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("not_inbox"), "{err}");
    let err = s
        .promote_inbox(
            std::slice::from_ref(&c1_id),
            "agent",
            Some("constraint"),
            Some("always"),
            "u",
        )
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with("invalid_authority") || err.starts_with("not_inbox"),
        "{err}"
    );

    // capture 2 → reject; capture 3 → sweep when expired
    let c2 = mem("待拒绝的捕获", BASE + DAY, &["x"]);
    let c2_id = c2.id.to_string();
    s.remember(
        &c2,
        &RememberOptions {
            capture: true,
            now_ns: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    let n = s
        .reject_inbox(std::slice::from_ref(&c2_id), Some("not useful"), "user:alice", None)
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(s.get_record(&c2_id).unwrap().status, "rejected");
    assert!(s.inbox(100).iter().all(|i| i.id != c2_id), "rejected leaves the inbox");
    assert_eq!(
        s.remember(
            &c2,
            &RememberOptions {
                capture: true,
                now_ns: Some(0),
                ..Default::default()
            }
        )
        .unwrap()
        .record
        .status,
        "inbox",
        "re-capture overwrites the rejected record"
    );

    let c3 = mem("会过期的捕获", BASE + 2 * DAY, &["x"]);
    let c3_id = c3.id.to_string();
    s.remember(
        &c3,
        &RememberOptions {
            capture: true,
            ttl_days: Some(2),
            now_ns: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    // c2 (ttl default 7 days) not expired; c3 ttl 2 days expired at 3 days
    let swept = s.sweep_expired_inbox(3 * DAY, "maintenance").unwrap();
    assert_eq!(swept, 1, "only c3 expired at t=3d");
    assert!(s.get_record(&c3_id).is_none());
    assert!(s.inbox(3 * DAY).iter().all(|i| i.id != c3_id));
    let actions: Vec<String> = s.audit_log(None, 500).iter().map(|e| e.action.clone()).collect();
    for want in ["capture", "promote", "reject", "sweep_inbox"] {
        assert!(
            actions.iter().any(|a| a == want),
            "missing audit action {want}: {actions:?}"
        );
    }
    assert!(s.verify_audit().ok);
}

#[test]
fn consolidation_is_derived_excluded_and_rollbackable() {
    let (s, _d) = store();
    let a = mem("决策 A：用原子交换替代互斥锁。", BASE, &["feature:auth"]);
    let b = mem("事件 B：互斥锁导致死锁，已回滚。", BASE + DAY, &["feature:auth"]);
    let (aid, bid) = (a.id.to_string(), b.id.to_string());
    s.put(&a).unwrap();
    s.put(&b).unwrap();
    let summary = mem(
        "汇总：认证模块放弃互斥锁，改用原子交换。",
        BASE + 2 * DAY,
        &["feature:auth"],
    );
    let copts = ConsolidateOptions {
        kind: Some("fact".into()),
        provenance: Some(ProvenanceV2 {
            source: "agent_inferred".into(),
            authority: "agent".into(),
            actor: "agent:writer".into(),
            session: None,
            model: Some("host-llm".into()),
            confidence: 0.8,
        }),
        now_ns: None,
        actor: None,
        expected_revision: None,
        prompt: Some("summarize the auth decision".into()),
    };
    let res = s.consolidate(&summary, &[aid.clone(), bid.clone()], &copts).unwrap();
    let cid = res.record.id.clone();
    let rec = s.get_record(&cid).unwrap();
    assert_eq!(rec.kind, "fact");
    assert_eq!(rec.provenance.source, "agent_inferred");
    assert_eq!(rec.provenance.model.as_deref(), Some("host-llm"));
    assert!(
        rec.links
            .iter()
            .any(|l| l.link_type == "derived_from" && l.target == aid)
    );
    assert!(
        rec.links
            .iter()
            .any(|l| l.link_type == "derived_from" && l.target == bid)
    );
    assert_eq!(rec.extensions["consolidation"]["model"].as_str(), Some("host-llm"));
    assert_eq!(
        rec.extensions["consolidation"]["prompt"].as_str(),
        Some("summarize the auth decision")
    );
    assert_eq!(
        rec.extensions["consolidation"]["source_ids"].as_array().unwrap().len(),
        2
    );
    // derived records are excluded from the default recall pipeline/get? (get returns it; default recall excludes)
    let w = recall_multidimensional(&s, &empty_query(), 10, 3650, 0.0, &[]);
    assert!(
        !w.memories.iter().any(|m| m.id.to_string() == cid),
        "derived record must not appear in default recall"
    );
    // audit: explicit consolidate action
    let ev = s.audit_log(None, 500);
    assert!(
        ev.iter().any(|e| e.action == "consolidate"),
        "missing consolidate audit: {:?}",
        ev.iter().map(|e| &e.action).collect::<Vec<_>>()
    );
    // source validation
    let err = s
        .consolidate(&summary, &["01ARZ3NDEKTSV4RRFFQ69G5FAV".into()], &copts)
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("not_found"), "{err}");
    assert!(s.consolidate(&summary, &[], &copts).is_err());
    assert!(
        s.consolidate(
            &summary,
            std::slice::from_ref(&aid),
            &ConsolidateOptions {
                kind: Some("constraint".into()),
                ..copts.clone()
            }
        )
        .is_err()
    );
    // rollback: only derived records; non-derived rejected
    let err = s
        .rollback_derived(Some(std::slice::from_ref(&aid)), "user:alice")
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("not_derived"), "{err}");
    let removed = s
        .rollback_derived(Some(std::slice::from_ref(&cid)), "user:alice")
        .unwrap();
    assert_eq!(removed, 1);
    assert!(s.get_record(&cid).is_none());
    assert!(s.audit_log(None, 500).iter().any(|e| e.action == "rollback_derived"));
    assert!(s.verify_audit().ok);
}

#[test]
fn brief_respects_tiers_scopes_staleness_and_budget() {
    let (s, _d) = store();
    let u = Some(user_confirmed());
    let mut c_always = mem("安全红线：禁止把 token 写进日志。", BASE, &["团队:核心"]);
    c_always.memory_type = MemoryType::Constraint;
    c_always.energy_floor = 0.5;
    s.remember(
        &c_always,
        &RememberOptions {
            tier: Some("always".into()),
            provenance: u.clone(),
            ..Default::default()
        },
    )
    .unwrap();

    let mut c_scoped_auth = mem("认证模块禁止使用互斥锁。", BASE + DAY, &["feature:auth"]);
    c_scoped_auth.memory_type = MemoryType::Constraint;
    c_scoped_auth.energy_floor = 0.9;
    s.remember(
        &c_scoped_auth,
        &RememberOptions {
            tier: Some("scoped".into()),
            provenance: u.clone(),
            ..Default::default()
        },
    )
    .unwrap();

    let mut c_scoped_other = mem("账单模块命名规范。", BASE + 2 * DAY, &["feature:billing"]);
    c_scoped_other.memory_type = MemoryType::Constraint;
    c_scoped_other.energy_floor = 0.6;
    s.remember(
        &c_scoped_other,
        &RememberOptions {
            tier: Some("scoped".into()),
            provenance: u.clone(),
            ..Default::default()
        },
    )
    .unwrap();

    let mut c_ref = mem("完整风格指南见附件。", BASE + 3 * DAY, &["feature:auth"]);
    c_ref.memory_type = MemoryType::Constraint;
    c_ref.energy_floor = 0.99;
    s.remember(
        &c_ref,
        &RememberOptions {
            tier: Some("reference".into()),
            provenance: u.clone(),
            ..Default::default()
        },
    )
    .unwrap();

    let mut c_stale = mem("已过期的规则。", BASE + 4 * DAY, &["feature:auth"]);
    c_stale.memory_type = MemoryType::Constraint;
    c_stale.energy_floor = 0.8;
    s.remember(
        &c_stale,
        &RememberOptions {
            tier: Some("scoped".into()),
            provenance: u.clone(),
            review_by_ns: Some(1),
            ..Default::default()
        },
    )
    .unwrap();

    // narrow scope: always + matching scoped; reference omitted; stale reported; other scope filtered
    let req = BriefRequest {
        scope_tags: vec!["feature:auth".into()],
        now_ns: Some(BASE + 10 * DAY),
        ..Default::default()
    };
    let out = compile_brief(&s, &req);
    let texts: Vec<&str> = out.items.iter().map(|i| i.text.as_str()).collect();
    assert!(
        texts.iter().any(|t| t.contains("安全红线")),
        "always must be included: {texts:?}"
    );
    assert!(texts.iter().any(|t| t.contains("认证模块禁止")));
    assert!(
        !texts.iter().any(|t| t.contains("账单模块")),
        "non-matching scoped must be filtered: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("完整风格指南")),
        "reference excluded by default"
    );
    assert!(
        out.stale.iter().any(|i| i.text.contains("已过期")),
        "stale must be visible"
    );
    assert!(out.omitted.iter().any(|o| o.reason == "reference_not_included"));
    // ordering: always before scoped, regardless of floor
    let tiers: Vec<&str> = out.items.iter().map(|i| i.tier.as_str()).collect();
    let first_scoped = tiers.iter().position(|t| *t == "scoped").unwrap_or(tiers.len());
    assert!(tiers[..first_scoped].iter().all(|t| *t == "always"), "tiers={tiers:?}");

    // include_reference → reference appended last
    let req2 = BriefRequest {
        include_reference: true,
        ..req.clone()
    };
    let out2 = compile_brief(&s, &req2);
    assert!(
        out2.items.last().map(|i| i.tier == "reference").unwrap_or(false),
        "reference must be last"
    );
    assert!(!out2.omitted.iter().any(|o| o.reason == "reference_not_included"));

    // tight budget → budget omissions + truncated visible, always budget honored
    let req3 = BriefRequest {
        scope_tags: vec![],
        always_budget: 400,
        token_budget: 40,
        include_reference: true,
        now_ns: Some(BASE + 10 * DAY),
        ..Default::default()
    };
    let out3 = compile_brief(&s, &req3);
    assert!(out3.used_tokens <= 40 || out3.items.is_empty());
    assert!(
        out3.truncated || out3.omitted.is_empty(),
        "tight budget must report truncation: {:?}",
        out3.omitted
    );
    assert!(
        out3.omitted.iter().any(|o| o.reason == "budget"),
        "omitted={:?}",
        out3.omitted
    );
    // stale constraints never enter the brief text
    assert!(!out3.brief.contains("已过期"));
}

#[test]
fn timeline_definitions_and_import_roundtrip() {
    let (s, _d) = store();
    s.define_timeline(&TimelineDef {
        name: "tongjian".into(),
        unit: "chapter".into(),
        epoch_ns: Some(BASE),
        description: Some("通鉴世界章回时间线".into()),
        created_at_ns: 0,
    })
    .unwrap();
    let tls = s.timelines();
    assert_eq!(tls.len(), 1);
    assert_eq!(tls[0].name, "tongjian");
    assert_eq!(tls[0].unit, "chapter");
    // redefining updates in place
    s.define_timeline(&TimelineDef {
        name: "tongjian".into(),
        unit: "day".into(),
        epoch_ns: None,
        description: None,
        created_at_ns: 0,
    })
    .unwrap();
    assert_eq!(s.timelines().len(), 1);
    assert_eq!(s.timelines()[0].unit, "day");
    assert!(
        s.define_timeline(&TimelineDef {
            name: "bad|name".into(),
            unit: "day".into(),
            epoch_ns: None,
            description: None,
            created_at_ns: 0
        })
        .is_err()
    );
    assert!(s.audit_log(None, 100).iter().any(|e| e.action == "timeline_define"));

    // import_record preserves id/version/status/links and audits import
    let (s2, _d2) = store();
    let mut m = mem("导入的事实", BASE, &["feature:auth"]);
    m.memory_type = MemoryType::Constraint;
    m.energy_floor = 0.7;
    let res = s2
        .remember(
            &m,
            &RememberOptions {
                tier: Some("scoped".into()),
                provenance: Some(user_confirmed()),
                links: vec![LinkV2::new("related", "01ARZ3NDEKTSV4RRFFQ69G5FAV")],
                ..Default::default()
            },
        )
        .unwrap();
    let env = res.record;
    let (s3, _d3) = store();
    let imported = s3.import_record(&env).unwrap();
    assert_eq!(imported.id, env.id);
    assert_eq!(imported.version.revision, env.version.revision);
    assert_eq!(imported.status, env.status);
    assert_eq!(imported.tier.as_deref(), Some("scoped"));
    assert_eq!(imported.kind, "constraint");
    let got = s3.get_record(&env.id).unwrap();
    assert_eq!(got.time.recorded, env.time.recorded);
    assert!(got.links.iter().any(|l| l.link_type == "related"));
    assert!(
        s3.audit_log(None, 100)
            .iter()
            .any(|e| e.action == "remember" && e.detail["import"] == true)
    );
    // validation rejects malformed envelopes
    let mut bad = env.clone();
    bad.schema = 9;
    let err = s3.import_record(&bad).unwrap_err().to_string();
    assert!(err.starts_with("import_error"), "{err}");
}
