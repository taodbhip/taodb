//! taodb v0.5 专属测试 — 四层记忆模型
//!
//! 覆盖：
//! - 召回加成是**会话态**（v1.4 起不写入持久化 energy）
//! - decay 不固化历史加成（修 B1 能量单调不减）
//! - energy_floor 永久下限
//! - energy_range 高能触发
//! - min_energy 过滤最终 window
//! - top_k 硬限制

use taodb::recall::recall_window_with_options;
use taodb::store::Store;
use taodb::{EmotionalMark, Memory, Query, SpatialCoord, TimeStamp};

fn make_memory_with_emotion(text: &str, time_ns: i64, intensity: f32, floor: f32) -> Memory {
    let mut mem = Memory::from_text(text);
    mem.time.absolute_ns = time_ns;
    mem.emotion = vec![EmotionalMark {
        time_offset_ns: 0,
        label: "情感".into(),
        intensity,
    }];
    mem.energy_floor = floor;
    mem
}

fn tempdir() -> tempdir::TempDir {
    tempdir::TempDir::new("taodb-v5-test").expect("create tempdir")
}

#[test]
fn test_recall_boost_accumulates_in_session_only() {
    // v1.4 契约：召回加成是**会话态** ——
    //   累加体现在 `effective_energy()` 上；持久化的 `potential_energy` 不随之改变。
    // v1.3 及更早把加成直接写在 `potential_energy` 上，导致内存与磁盘长期不等。
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let m = make_memory_with_emotion("boost test", now, 0.5, 0.0);
    let id = m.id.to_string();
    store.put(&m).unwrap();
    store.decay_all().unwrap();

    let persisted0 = store.get_by_id(&id).unwrap().potential_energy;
    assert_eq!(
        store.effective_energy(&id, persisted0),
        persisted0,
        "未召回时有效能量应等于持久化能量"
    );

    let query = Query {
        text: "x".into(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord::default(),
        body_state: None,
    };

    for i in 1..=3u32 {
        let r = recall_window_with_options(&store, &query, 5, 30, 0.0);
        let pe = r.memories[0].potential_energy;
        let eff = store.effective_energy(&id, pe);
        assert!(
            (eff - persisted0 - 0.05 * i as f32).abs() < 0.01,
            "第 {i} 次召回后会话内应累加 0.05：eff={eff} base={persisted0}"
        );
        assert!(
            (pe - persisted0).abs() < 1e-6,
            "持久化 pe 不得被 boost 改写（disk 必须等于 cache）：pe={pe} base={persisted0}"
        );
    }
}

#[test]
fn test_recall_boost_does_not_survive_decay() {
    // v1.4 契约（修 B1 能量单调不减）：
    //   decay 只按 `max(公式值, floor)` 重算，**不保留历史加成**。
    // v1.3 的实现是 `max(raw, max(ef, current))` —— 把 boost 钉死，能量只涨不跌；
    // 本条测试是它的反面：加成既不得被 decay 固化，也不得跨会话存活。
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let m = make_memory_with_emotion("restart test", now, 0.5, 0.0);
    let id = m.id.to_string();
    store.put(&m).unwrap();
    store.decay_all().unwrap();
    let e0 = store.get_by_id(&id).unwrap().potential_energy;

    let query = Query {
        text: "x".into(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord::default(),
        body_state: None,
    };
    let _ = recall_window_with_options(&store, &query, 5, 30, 0.0);

    store.decay_all().unwrap();
    let e1 = store.get_by_id(&id).unwrap().potential_energy;
    assert!(
        (e1 - e0).abs() < 1e-6,
        "decay 应回到公式值/地板，不得固化 boost：e0={e0} e1={e1}"
    );

    drop(store);
    let store2 = Store::open(dir.path()).unwrap();
    let e2 = store2.get_by_id(&id).unwrap().potential_energy;
    assert!((e2 - e0).abs() < 1e-6, "重启后不应看到 boost：e0={e0} e2={e2}");
}

#[test]
fn test_energy_floor_prevents_decay() {
    // floor=0.5 的记忆, 365 天后 energy 应保持 >= 0.5
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let m = make_memory_with_emotion("permanent", now - 365 * 86400 * 1_000_000_000_i64, 0.3, 0.5);
    store.put(&m).unwrap();
    store.decay_all().unwrap();
    let e = store.get_by_id(&m.id.to_string()).unwrap().potential_energy;
    assert!(e >= 0.5, "floor not enforced: e={}", e);
    // 多次 decay 仍保持
    store.decay_all().unwrap();
    let e2 = store.get_by_id(&m.id.to_string()).unwrap().potential_energy;
    assert!(
        (e - e2).abs() < 0.01,
        "floor broken after multiple decay: e={} e2={}",
        e,
        e2
    );
}

#[test]
fn test_energy_range_returns_high_energy() {
    // 写 3 条：低能（0.1）、中能（0.5）、高能（0.9）
    // energy_range(min_energy=0.4) 应返回中能 + 高能
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);

    let m_low = make_memory_with_emotion("low energy", now, 0.1, 0.0);
    let m_mid = make_memory_with_emotion("mid energy", now, 0.5, 0.0);
    let m_high = make_memory_with_emotion("high energy", now, 0.9, 0.0);
    store.put(&m_low).unwrap();
    store.put(&m_mid).unwrap();
    store.put(&m_high).unwrap();
    store.decay_all().unwrap();

    let high = store.energy_range(0.4, 100);
    let count = high.len();
    let has_low = high.iter().any(|m| m.id == m_low.id);
    let has_mid = high.iter().any(|m| m.id == m_mid.id);
    let has_high = high.iter().any(|m| m.id == m_high.id);
    assert_eq!(count, 2, "expected 2 high-energy, got {}", count);
    assert!(!has_low, "low energy should be filtered");
    assert!(has_mid, "mid energy should be present");
    assert!(has_high, "high energy should be present");
}

#[test]
fn test_min_energy_filters_final_window() {
    // 写 3 条记忆：低能(0.1, 1天前) + 中能(0.5, 1天前) + 高能(0.9, 1天前)
    // recall with min_energy=0.4 应只返回中能+高能
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let day = 86400 * 1_000_000_000_i64;

    let m_low = make_memory_with_emotion("low", now - day, 0.1, 0.0);
    let m_mid = make_memory_with_emotion("mid", now - day, 0.5, 0.0);
    let m_high = make_memory_with_emotion("high", now - day, 0.9, 0.0);
    store.put(&m_low).unwrap();
    store.put(&m_mid).unwrap();
    store.put(&m_high).unwrap();
    store.decay_all().unwrap();

    let query = Query {
        text: "x".into(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord::default(),
        body_state: None,
    };
    let window = recall_window_with_options(&store, &query, 5, 30, 0.4);
    let has_low = window.memories.iter().any(|m| m.id == m_low.id);
    let has_mid = window.memories.iter().any(|m| m.id == m_mid.id);
    let has_high = window.memories.iter().any(|m| m.id == m_high.id);
    assert!(!has_low, "min_energy=0.4 should filter low (0.1) memory");
    assert!(has_mid, "mid (0.5) should pass min_energy=0.4");
    assert!(has_high, "high (0.9) should pass min_energy=0.4");
}

#[test]
fn test_top_k_hard_limit() {
    // 写 50 条记忆, recall top_k=3/5/10 应分别返回 3/5/10 条
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    for i in 0..50 {
        let m = make_memory_with_emotion(&format!("m{}", i), now - i as i64 * 86400 * 1_000_000_000_i64, 0.5, 0.0);
        store.put(&m).unwrap();
    }

    let query = Query {
        text: "x".into(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord::default(),
        body_state: None,
    };
    for k in [3, 5, 10, 20] {
        let w = recall_window_with_options(&store, &query, k, 30, 0.0);
        assert_eq!(
            w.memories.len(),
            k,
            "top_k={} expected {} got {}",
            k,
            k,
            w.memories.len()
        );
    }
}

#[test]
fn test_floor_overrides_min_energy() {
    // floor=0.8 的永久记忆, 即使 intensity=0.1 + 1000 天前, 仍 energy >= 0.8
    // recall with min_energy=0.7 应返回它
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let m = make_memory_with_emotion("permanent", now - 1000 * 86400 * 1_000_000_000_i64, 0.1, 0.8);
    store.put(&m).unwrap();
    store.decay_all().unwrap();
    let e = store.get_by_id(&m.id.to_string()).unwrap().potential_energy;
    assert!(e >= 0.8, "floor=0.8 broken: e={}", e);

    let query = Query {
        text: "x".into(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord::default(),
        body_state: None,
    };
    let w = recall_window_with_options(&store, &query, 5, 30, 0.7);
    let has_perm = w.memories.iter().any(|m_outer| m_outer.id == m.id);
    assert!(has_perm, "floor=0.8 memory should be retrieved with min_energy=0.7");
}

#[test]
fn test_boost_respects_max_one() {
    // boost 不能超过 1.0
    let dir = tempdir();
    let store = Store::open(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let m = make_memory_with_emotion("cap test", now, 1.0, 0.0);
    store.put(&m).unwrap();
    store.decay_all().unwrap();

    let query = Query {
        text: "x".into(),
        context_time: TimeStamp::now(),
        context_space: SpatialCoord::default(),
        body_state: None,
    };
    // 多次 boost
    for _ in 0..10 {
        let _ = recall_window_with_options(&store, &query, 5, 30, 0.0);
    }
    let e = store.get_by_id(&m.id.to_string()).unwrap().potential_energy;
    assert!(e <= 1.0, "boost overflow: e={}", e);
}
