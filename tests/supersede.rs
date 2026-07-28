//! Tests for `taodb_supersede` — explicit invalidation event
//!
//! Design: supersession is a NEW permanent memory that references the original
//! via text. The original memory is preserved untouched. recall() will surface
//! both because they share containers, and the LLM at recall time can interpret
//! the [SUPERSEDED <id>] prefix.

use taodb::model::{Memory, MemoryType, SpatialCoord, TimeStamp};
use taodb::store::Store;

fn make_memory(text: &str, time_ns: i64, containers: Vec<&str>) -> Memory {
    let mut mem = Memory::from_text(text);
    mem.time = TimeStamp {
        absolute_ns: time_ns,
        era: "present".into(),
        relative: vec![],
        cycle: None,
        subjective: None,
        precision: "second".into(),
    };
    mem.space = SpatialCoord {
        containers: containers.into_iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    mem
}

fn build_supersession(original: &Memory, target_id: &str, reason: &str) -> Memory {
    let original_text: String = original
        .events
        .iter()
        .map(|e| e.what.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let mut containers: Vec<String> = vec!["__supersession__".to_string()];
    containers.extend(original.space.containers.iter().cloned());
    let now_ns = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    Memory {
        id: ulid::Ulid::new(),
        time: TimeStamp {
            absolute_ns: now_ns,
            era: "现代".into(),
            relative: vec![],
            cycle: None,
            subjective: None,
            precision: "秒".into(),
        },
        space: SpatialCoord {
            containers,
            topology: original.space.topology.clone(),
            shape: None,
            orientation: None,
            geo: None,
        },
        events: vec![taodb::model::Event {
            time_offset_ns: 0,
            what: format!("[SUPERSEDED {}] {} | REASON: {}", target_id, original_text, reason),
            who: None,
            to: None,
            with: None,
            senses: vec![],
        }],
        bodies: vec![],
        emotion: vec![],
        potential: vec![],
        potential_energy: 0.7,
        energy_floor: 0.7,
        memory_type: MemoryType::Constraint,
        chapter_index: String::new(),
        senses: vec![],
    }
}

#[test]
fn supersede_preserves_original() {
    let dir = tempdir::TempDir::new("taodb-supersede-test").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let original = make_memory("Use HTTP for /api/auth", now, vec!["feature:auth", "decision"]);
    let original_id = original.id.to_string();
    store.put(&original).unwrap();
    assert_eq!(store.count(), 1);

    // Write supersession event
    let sup = build_supersession(&original, &original_id, "Switched to HTTPS — security review");
    let sup_id = sup.id.to_string();
    store.put(&sup).unwrap();

    // Now there are 2 memories: original + supersession
    assert_eq!(store.count(), 2);

    // Original is still there, untouched
    let original_after = store.get_by_id(&original_id).expect("original must still exist");
    assert_eq!(original_after.events[0].what, "Use HTTP for /api/auth");
    assert_eq!(original_after.energy_floor, 0.0);

    // Supersession event exists with expected properties
    let sup_after = store.get_by_id(&sup_id).expect("supersession must exist");
    assert_eq!(sup_after.energy_floor, 0.7);
    assert_eq!(sup_after.memory_type, MemoryType::Constraint);
    assert!(sup_after.events[0].what.contains(&original_id));
    assert!(sup_after.events[0].what.contains("Use HTTP for /api/auth"));
    assert!(sup_after.events[0].what.contains("Switched to HTTPS"));
    assert!(sup_after.space.containers.contains(&"__supersession__".to_string()));
    assert!(sup_after.space.containers.contains(&"feature:auth".to_string()));
}

#[test]
fn supersede_is_permanent() {
    let dir = tempdir::TempDir::new("taodb-supersede-perm").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let original = make_memory("Decided to use PostgreSQL", now, vec!["decision:db"]);
    let original_id = original.id.to_string();
    store.put(&original).unwrap();

    let sup = build_supersession(&original, &original_id, "Migrated to SQLite for local dev");
    let sup_id = sup.id.to_string();
    store.put(&sup).unwrap();

    let sup_after = store.get_by_id(&sup_id).unwrap();
    // Supersession must be permanent (Constraint layer)
    assert_eq!(sup_after.energy_floor, 0.7);
    assert_eq!(sup_after.potential_energy, 0.7);
    assert_eq!(sup_after.memory_type, MemoryType::Constraint);

    // Decay won't reduce it below 0.7
    let anchor = now;
    let mut sup_mut = sup_after.clone();
    taodb::model::decay_narrative(&mut sup_mut, anchor);
    assert!(sup_mut.potential_energy >= 0.7 - 0.001);
}

#[test]
fn supersession_shares_containers_with_original() {
    // This is the critical property: recall() must surface both together.
    let dir = tempdir::TempDir::new("taodb-supersede-shared").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let original = make_memory("API: returns 200 on success", now, vec!["feature:api", "rule"]);
    let original_id = original.id.to_string();
    store.put(&original).unwrap();

    let sup = build_supersession(&original, &original_id, "Now returns 200 + envelope");
    store.put(&sup).unwrap();

    // Query by shared container — recall should surface both
    let query = taodb::Query {
        text: "API".to_string(),
        context_time: TimeStamp {
            absolute_ns: now,
            era: "present".into(),
            relative: vec![],
            cycle: None,
            subjective: None,
            precision: "second".into(),
        },
        context_space: SpatialCoord {
            containers: vec!["feature:api".to_string()],
            ..Default::default()
        },
        body_state: None,
    };
    let window = taodb::recall::recall_window(&store, &query, 10);
    // Both should be present
    let texts: Vec<String> = window
        .memories
        .iter()
        .map(|m| m.events[0].what.clone())
        .collect();
    assert!(texts.iter().any(|t| t.contains("200 on success")));
    assert!(texts.iter().any(|t| t.contains("[SUPERSEDED")));
}

#[test]
fn supersede_not_found_returns_none() {
    // The HTTP/MCP layer returns an error here, but the store layer's get_by_id
    // simply returns None — which is the right primitive.
    let dir = tempdir::TempDir::new("taodb-supersede-404").expect("tempdir");
    let store = Store::open(dir.path()).unwrap();
    let result = store.get_by_id("01HNONEXISTENT0000000000");
    assert!(result.is_none());
}
