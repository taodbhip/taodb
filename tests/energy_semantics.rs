//! v1.4 回归锁 — 能量语义（修 B1 / A3）
//!
//! v1.3 及更早存在两处语义缺陷，本文件锁定修复后的契约：
//!
//!   **B1 能量单调不减**：`decay_all*` 用 `max(raw, max(ef, current))`，
//!   `current` 里含历史召回加成 → 被召回过的记忆**只涨不跌**。
//!   实测：boost 到 0.30 后两次 decay 均不下降（公式值应为 0.120 / 0.067）。
//!
//!   **A3 召回加成污染持久化值**：`boost_energy` 直接写 `Memory::potential_energy`，
//!   而 `flush_energy` 从未被调用 → 内存与磁盘长期不等。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use taodb::Store;
use taodb::model::{Memory, PRECISION_NARRATIVE};

fn store() -> (Store, tempdir::TempDir) {
    let dir = tempdir::TempDir::new("taodb-energy").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    (s, dir)
}

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400_000_000_000;

fn narrative(text: &str, chapter: i64, floor: f32) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = BASE + (chapter - 1) * DAY;
    m.time.precision = PRECISION_NARRATIVE.into();
    m.energy_floor = floor;
    m
}

#[test]
fn decay_is_monotonically_decreasing_over_narrative_time() {
    let (s, _d) = store();
    let m = narrative("第1回 事件", 1, 0.0);
    let id = m.id.to_string();
    s.put(&m).unwrap();

    let mut prev = f32::MAX;
    for k in [30i64, 90, 180, 360, 720] {
        s.decay_all_narrative(BASE + k * DAY).unwrap();
        let pe = s.get_by_id(&id).unwrap().potential_energy;
        assert!(pe < prev, "锚点第 {k} 叙事日：pe 必须继续下降，实际 {pe} >= {prev}");
        prev = pe;
    }
    assert!(prev > 0.0, "叙事层不应衰减到 0（有兜底强度）");
}

#[test]
fn decay_does_not_freeze_historical_boost() {
    // B1 的最小复现：boost 之后 decay，值必须按公式回落
    let (s, _d) = store();
    let m = narrative("第1回 事件", 1, 0.0);
    let id = m.id.to_string();
    s.put(&m).unwrap();

    s.decay_all_narrative(BASE).unwrap();
    let e0 = s.get_by_id(&id).unwrap().potential_energy;

    // 模拟 6 次召回加成
    for _ in 0..6 {
        s.boost_energy(std::slice::from_ref(&id), 0.05);
    }
    let eff = s.effective_energy(&id, e0);
    assert!((eff - e0 - 0.30).abs() < 1e-5, "会话内应看到 +0.30");

    // decay 到一个更远的锚点
    s.decay_all_narrative(BASE + 195 * DAY).unwrap();
    let e1 = s.get_by_id(&id).unwrap().potential_energy;
    assert!(e1 < e0, "decay 后必须按公式回落，不得被历史加成钉住：e0={e0} e1={e1}");
}

#[test]
fn boost_never_changes_persisted_energy() {
    let (s, _d) = store();
    let m = narrative("第1回 事件", 1, 0.0);
    let id = m.id.to_string();
    s.put(&m).unwrap();
    s.decay_all_narrative(BASE).unwrap();
    let persisted = s.get_by_id(&id).unwrap().potential_energy;

    for _ in 0..10 {
        s.boost_energy(std::slice::from_ref(&id), 0.05);
    }

    // 内存 cache 与磁盘都不得变
    assert_eq!(
        s.get_cached(&id).unwrap().potential_energy,
        persisted,
        "cache 的 potential_energy 不得被 boost 改写"
    );
    assert_eq!(
        s.get_by_id(&id).unwrap().potential_energy,
        persisted,
        "磁盘的 potential_energy 不得被 boost 改写（disk == cache）"
    );
    assert!(s.effective_energy(&id, persisted) > persisted, "有效能量应体现会话加成");
}

#[test]
fn clear_recall_boost_resets_session_state() {
    let (s, _d) = store();
    let m = narrative("第1回 事件", 1, 0.0);
    let id = m.id.to_string();
    s.put(&m).unwrap();
    s.boost_energy(std::slice::from_ref(&id), 0.05);
    assert!((s.effective_energy(&id, 0.0) - 0.05).abs() < 1e-6);
    s.clear_recall_boost();
    assert_eq!(s.effective_energy(&id, 0.0), 0.0);
}

#[test]
fn energy_range_uses_effective_energy() {
    let (s, _d) = store();
    let m = narrative("第1回 事件", 1, 0.0);
    let id = m.id.to_string();
    s.put(&m).unwrap();
    s.decay_all_narrative(BASE).unwrap();
    let pe = s.get_by_id(&id).unwrap().potential_energy;

    // 未加成时，阈值略高于 pe 就不应命中
    assert!(s.energy_range(pe + 0.1, 10).is_empty(), "未加成时不应越过阈值");
    // 加满后应命中
    for _ in 0..20 {
        s.boost_energy(std::slice::from_ref(&id), 0.05);
    }
    assert!(
        !s.energy_range(pe + 0.1, 10).is_empty(),
        "会话加成应被 energy_range 计入"
    );
}

#[test]
fn floor_is_never_crossed_by_decay() {
    let (s, _d) = store();
    let m = narrative("第1回 事件", 1, 0.3);
    let id = m.id.to_string();
    s.put(&m).unwrap();
    s.decay_all_narrative(BASE + 5000 * DAY).unwrap();
    let pe = s.get_by_id(&id).unwrap().potential_energy;
    assert!((pe - 0.3).abs() < 1e-6, "极远锚点下 pe 应停在地板 0.3，实际 {pe}");
}

#[test]
fn decay_and_sense_index_rebuild_do_not_deadlock() {
    // A2 回归：v1.3 的 decay（持 cache 写锁等 DB）与 rebuild_sense_index
    // （持 DB 写事务等 cache 锁）是互等的锁顺序。
    let (s, _d) = store();
    for i in 1..=60 {
        let mut m = narrative(&format!("第{i}回 事件"), i, 0.0);
        m.space.containers = vec![format!("感官:凉{i}")];
        m.senses = vec![taodb::model::SenseAnchor {
            kind: "测试".into(),
            impression: format!("凉{i}"),
            intensity: 0.5,
            source: None,
        }];
        s.put(&m).unwrap();
    }
    let s = Arc::new(s);
    let done = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();

    for t in 0..2 {
        let s = s.clone();
        let done = done.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut n = 0u64;
            while !done.load(Ordering::Relaxed) {
                if t == 0 {
                    let _ = s.decay_all_narrative(BASE + 100 * DAY);
                } else {
                    let _ = s.rebuild_sense_index();
                }
                n += 1;
            }
            let _ = tx.send(n);
        });
    }
    drop(tx);

    std::thread::sleep(Duration::from_secs(3));
    done.store(true, Ordering::Relaxed);

    let mut got = 0;
    while got < 2 {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(_) => got += 1,
            Err(_) => panic!("decay 与 rebuild_sense_index 并发时停滞（疑似死锁）"),
        }
    }
}
