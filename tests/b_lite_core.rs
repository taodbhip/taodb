//! B-lite v1.21 core invariants: insertion order, negative time, cascade forget,
//! atomic supersede, constraint non-decay, energy top-N, include_superseded, span filter.

use taodb::model::{decay_intensity, potential_energy_narrative};
use taodb::recall::{recall_constraints_with_meta_opts, recall_multidimensional, recall_multidimensional_with_options};
use taodb::{ConstraintRecallRequest, Memory, MemoryType, Order, Query, SpatialCoord, Store, TimeStamp};

const DAY: i64 = 86_400_000_000_000;
const BASE: i64 = 1_700_000_000_000_000_000;

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-b-lite").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

fn mem(text: &str, time_ns: i64, containers: &[&str]) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = time_ns;
    m.space.containers = containers.iter().map(|c| c.to_string()).collect();
    m
}

fn supersession(target_id: &str, text: &str, time_ns: i64) -> Memory {
    let mut m = Memory::from_text(&format!("[SUPERSEDED {target_id}] {text}"));
    m.memory_type = MemoryType::Supersession;
    m.time.absolute_ns = time_ns;
    m.potential_energy = 0.3;
    m.energy_floor = 0.3;
    m.space.containers = vec!["__supersession__".into()];
    m
}

fn texts(mems: &[Memory]) -> Vec<&str> {
    mems.iter().map(|m| m.events[0].what.as_str()).collect()
}

fn empty_query(containers: &[&str]) -> Query {
    Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord {
            containers: containers.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        },
        body_state: None,
    }
}

#[test]
fn recent_is_insertion_order_and_survives_restart() {
    let (store, dir) = store();
    // insertion order deliberately differs from time order
    store.put(&mem("a", BASE + 2 * DAY, &["人物:甲"])).unwrap();
    store.put(&mem("b", BASE, &["人物:甲"])).unwrap();
    store.put(&mem("c", BASE + DAY, &["人物:甲"])).unwrap();
    let r = store.indexed_recent(10);
    assert_eq!(texts(&r), vec!["c", "b", "a"], "recent must be newest-inserted first");
    assert_eq!(texts(&store.recent(2)), vec!["c", "b"]);
    drop(store);

    let store = Store::open(dir.path()).unwrap();
    let r = store.indexed_recent(10);
    assert_eq!(texts(&r), vec!["c", "b", "a"], "insertion order must survive reopen");
    assert_eq!(texts(&store.indexed_recent_filtered(3, true)), vec!["c", "b", "a"]);
}

#[test]
fn negative_times_sort_and_range_correctly() {
    let (store, _d) = store();
    let a = mem("neg2", -2 * DAY, &["人物:甲"]);
    let b = mem("neg1", -DAY, &["人物:甲"]);
    let c = mem("zero", 0, &["人物:甲"]);
    let d = mem("pos1", DAY, &["人物:甲"]);
    for m in [&a, &b, &c, &d] {
        store.put(m).unwrap();
    }
    let ids = store.time_range(-2 * DAY, DAY, 100);
    assert_eq!(
        ids,
        vec![a.id.to_string(), b.id.to_string(), c.id.to_string(), d.id.to_string()],
        "negative timestamps must sort before zero and positive ones"
    );
    let neg_to_zero = store.time_range(-3 * DAY, 0, 100);
    assert_eq!(
        neg_to_zero.len(),
        3,
        "range crossing negative to zero must not be empty"
    );
}

#[test]
fn forget_cascades_to_supersession_text_and_indexes() {
    let (store, dir) = store();
    let target = mem("use HTTP", BASE, &["人物:甲", "感官:涩"]);
    let tid = target.id.to_string();
    store.put(&target).unwrap();
    let sup = supersession(&tid, "switched to HTTPS", BASE);
    let sid = sup.id.to_string();
    assert!(store.supersede(&tid, &sup).unwrap());
    assert_eq!(store.superseded_by(&tid).as_deref(), Some(sid.as_str()));

    assert!(store.forget(&tid).unwrap());
    assert!(store.get_by_id(&tid).is_none());
    assert!(
        store.get_by_id(&sid).is_none(),
        "supersession holding original text must be deleted too"
    );
    assert!(
        store.superseded_map().is_empty(),
        "invalidation map must not keep dangling edges"
    );
    assert!(
        store.get_ids_by_senses(&["涩".to_string()], 0).is_empty(),
        "sense index cleaned"
    );
    assert!(store.indexed_recent(10).is_empty(), "order index cleaned");
    drop(store);

    let store = Store::open(dir.path()).unwrap();
    assert!(store.get_by_id(&tid).is_none());
    assert!(store.get_by_id(&sid).is_none());
    assert!(store.superseded_map().is_empty());
}

#[test]
fn forgetting_a_supersession_record_revives_the_target() {
    let (store, _d) = store();
    let target = mem("use HTTP", BASE, &["人物:甲"]);
    let tid = target.id.to_string();
    store.put(&target).unwrap();
    let sup = supersession(&tid, "switched to HTTPS", BASE);
    let sid = sup.id.to_string();
    store.supersede(&tid, &sup).unwrap();

    assert!(store.forget(&sid).unwrap());
    assert!(store.get_by_id(&tid).is_some(), "target memory itself stays");
    assert!(store.superseded_map().is_empty(), "edge keyed by target removed");
    let w = recall_multidimensional(&store, &empty_query(&["人物:甲"]), 10, 30, 0.0, &[]);
    assert!(
        w.memories.iter().any(|m| m.id.to_string() == tid),
        "revived target is visible again"
    );
}

#[test]
fn supersede_twice_keeps_history_and_excludes_by_default() {
    let (store, _d) = store();
    let target = mem("use HTTP", BASE, &["人物:甲"]);
    let tid = target.id.to_string();
    store.put(&target).unwrap();
    let s1 = supersession(&tid, "v1 switched to HTTPS", BASE);
    let s1_id = s1.id.to_string();
    assert!(store.supersede(&tid, &s1).unwrap());
    let s2 = supersession(&tid, "v2 switched to gRPC", BASE);
    let s2_id = s2.id.to_string();
    assert!(store.supersede(&tid, &s2).unwrap());
    assert_eq!(store.superseded_by(&tid).as_deref(), Some(s2_id.as_str()));

    // default view: target and both supersession records excluded
    let q = empty_query(&[]);
    let default_view = recall_multidimensional(&store, &q, 10, 3650, 0.0, &[]);
    assert!(
        default_view.memories.is_empty(),
        "default view hides superseded history: {:?}",
        texts(&default_view.memories)
    );

    // history view: target + both supersession records, target discounted
    let hist = recall_multidimensional_with_options(&store, &q, 10, 3650, 0.0, &[], Order::Chronological, None, true);
    let mut got: Vec<String> = hist.memories.iter().map(|m| m.id.to_string()).collect();
    got.sort();
    let mut want = vec![tid.clone(), s1_id.clone(), s2_id.clone()];
    want.sort();
    assert_eq!(
        got, want,
        "history view must include target and every supersession record"
    );

    // new insertion of the supersession records must not duplicate order entries
    assert_eq!(store.indexed_recent_filtered(10, true).len(), 3);
}

#[test]
fn constraints_skip_decay_and_boost_is_cleared() {
    let (store, _d) = store();
    let mut c = mem("rule: always authenticate", BASE - 200 * DAY, &["规则:auth"]);
    c.memory_type = MemoryType::Constraint;
    c.energy_floor = 0.8;
    c.potential_energy = 0.95;
    let cid = c.id.to_string();
    store.put(&c).unwrap();

    let mut n = mem("old narrative", BASE - 200 * DAY, &["人物:甲"]);
    n.energy_floor = 0.0;
    n.potential_energy = 0.9;
    let nid = n.id.to_string();
    store.put(&n).unwrap();

    store.boost_energy(&[cid.clone(), nid.clone()], 0.05);
    store.decay_all_narrative(BASE).unwrap();

    let c_after = store.get_by_id(&cid).unwrap();
    assert_eq!(c_after.potential_energy, 0.95, "constraints never decay");
    let n_after = store.get_by_id(&nid).unwrap();
    let expected = potential_energy_narrative(BASE, BASE - 200 * DAY, decay_intensity(&n), 1.0);
    assert!(
        (n_after.potential_energy - expected.max(0.0)).abs() < 1e-6,
        "narrative uses 1/(1+dt/30d)"
    );
    assert!(n_after.potential_energy < 0.9, "narrative decayed");
    assert_eq!(
        store.effective_energy(&nid, n_after.potential_energy),
        n_after.potential_energy,
        "decay clears the session recall boost"
    );
}

#[test]
fn energy_range_is_top_n_by_effective_energy() {
    let (store, _d) = store();
    for (i, e) in [0.2f32, 0.9, 0.5, 0.8, 0.7].into_iter().enumerate() {
        let idx = i as i64;
        let mut m = mem(&format!("e{:.1}", e), BASE + idx * DAY, &["人物:甲"]);
        m.potential_energy = e;
        store.put(&m).unwrap();
    }
    let top = store.energy_range(0.0, 2);
    assert_eq!(
        texts(&top),
        vec!["e0.9", "e0.8"],
        "energy_range must return highest energies, not insertion order"
    );
    assert_eq!(store.energy_range(0.0, 0).len(), 0);
    let above = store.energy_range(0.75, 10);
    assert_eq!(texts(&above), vec!["e0.9", "e0.8"]);
}

#[test]
fn time_window_filters_all_candidates_not_only_tian_dimension() {
    let (store, _d) = store();
    let old = mem("old", BASE - 100 * DAY, &["人物:甲"]);
    let recent = mem("recent", BASE, &["人物:甲"]);
    let oid = old.id.to_string();
    let rid = recent.id.to_string();
    store.put(&old).unwrap();
    store.put(&recent).unwrap();

    // only 地 dimension active: still filtered by the 30-day narrative window
    let w = recall_multidimensional(&store, &empty_query(&["人物:甲"]), 10, 30, 0.0, &["地".into()]);
    let ids: Vec<String> = w.memories.iter().map(|m| m.id.to_string()).collect();
    assert_eq!(
        ids,
        vec![rid.clone()],
        "spatial candidate outside the time window must be excluded"
    );
    assert!(w.anchor_ns == BASE);

    // 0 = unlimited
    let w0 = recall_multidimensional(&store, &empty_query(&["人物:甲"]), 10, 0, 0.0, &["地".into()]);
    let ids0: Vec<String> = w0.memories.iter().map(|m| m.id.to_string()).collect();
    assert!(ids0.contains(&oid) && ids0.contains(&rid));
}

#[test]
fn constraints_history_view_and_default_exclusion() {
    let (store, _d) = store();
    let mut c = mem("rule: use HTTPS", BASE, &["规则:api"]);
    c.memory_type = MemoryType::Constraint;
    c.energy_floor = 0.9;
    let cid = c.id.to_string();
    store.put(&c).unwrap();
    let sup = supersession(&cid, "rule: use gRPC", BASE);
    store.supersede(&cid, &sup).unwrap();

    let req = ConstraintRecallRequest::default();
    let r = recall_constraints_with_meta_opts(&store, &req, false);
    assert!(r.memories.is_empty(), "superseded constraints excluded by default");
    assert_eq!(r.total, 0);
    let r2 = recall_constraints_with_meta_opts(&store, &req, true);
    assert_eq!(r2.memories.len(), 1);
    assert_eq!(r2.memories[0].id.to_string(), cid);
}
