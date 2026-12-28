//! B-4 回归锁 —— `Store::open` 在损坏输入下**永不 panic**
//!
//! 背景：redb 在遇到部分损坏时会走 `unreachable!()` **直接 panic**
//! （60 次单页破坏实测 8~13%，见 `examples/panic_recovery_probe.rs`）。
//! 此前 `Store::open` 会把这个 panic 原样抛给调用方 —— MCP 进程崩溃退出，
//! 客户端只看到连接断开，拿不到"库已损坏"这个信息。
//!
//! v1.9 在 `open` 外层加了 `catch_unwind` 隔离层。前置评估已确认：
//!   · 拦截后健康库仍可读写（5/5）
//!   · 反复 panic 无文件描述符泄漏（9 → 9）
//!   · 再次打开同一个坏库行为一致（内部状态未被污染）
//!
//! ## 本文件的验证手法
//!
//! 破坏输入 → 直接调 `Store::open`。**隔离失效的话，测试自己就会 panic 失败** ——
//! 不需要显式断言"没有 panic"。这是最直接的验证方式。

use std::path::Path;
use taodb::Store;
use taodb::model::{Memory, SpatialCoord, TimeStamp};

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400_000_000_000;

fn make_db(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let store = Store::open(dir).expect("open");
    for i in 1..=8i64 {
        let mut m = Memory::from_text(&format!("第{i}回 测试记忆内容填充填充填充 {i}"));
        m.time = TimeStamp {
            absolute_ns: BASE + (i - 1) * DAY,
            ..Default::default()
        };
        m.space = SpatialCoord {
            containers: vec![format!("第{i}回_x"), "人物:甲".into()],
            ..Default::default()
        };
        store.put(&m).unwrap();
    }
}

/// 破坏一页里的 64 字节（与 `panic_recovery_probe` 相同的 LCG，保证可复现）
fn corrupt(dir: &Path, seed: u64) -> usize {
    let path = dir.join("taodb.redb");
    let mut bytes = std::fs::read(&path).unwrap();
    let pages = (bytes.len() / 4096).max(1);
    let mut st = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let pg = (st >> 33) as usize % pages;
    st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let off = pg * 4096 + (st >> 33) as usize % 4032;
    for i in 0..64usize {
        if off + i < bytes.len() {
            bytes[off + i] = 0xA5;
        }
    }
    // v1.21: DB layout grew (insertion_order + derived meta), so a single random page
    // often lands in free space and is silently recovered. Corrupt 4 spread pages.
    let stride = (pages / 4).max(1);
    for k in 1..=3usize {
        let pg2 = (pg + k * stride) % pages;
        let off2 = pg2 * 4096 + ((st >> (k * 5)) as usize % 4032);
        for i in 0..64usize {
            if off2 + i < bytes.len() {
                bytes[off2 + i] = 0xA5;
            }
        }
    }
    std::fs::write(&path, &bytes).unwrap();
    pg
}

#[test]
fn b4_open_never_panics_under_corruption() {
    let root = tempdir::TempDir::new("taodb-b4a").expect("tempdir");
    let mut ok = 0usize;
    let mut isolated = 0usize;
    let mut clean_err = 0usize;

    for t in 0..80u64 {
        let dir = root.path().join(format!("t{t}"));
        make_db(&dir);
        corrupt(&dir, 0x2026_0915_0000_0001 + t);

        // ★ 隔离失效的话，这一行会让本测试 panic 失败
        match Store::open(&dir) {
            Ok(_) => ok += 1,
            Err(e) => {
                let msg = format!("{e:#}");
                if msg.contains("已拦截") {
                    isolated += 1;
                    assert!(msg.contains("taodb.redb"), "被隔离的崩溃必须带库路径，实际：{msg}");
                } else {
                    clean_err += 1;
                }
            }
        }
    }

    println!("80 次破坏：干净打开 {ok} · 被隔离的崩溃 {isolated} · 干净的 Err {clean_err}");

    assert!(
        isolated > 0,
        "80 次随机单页破坏中应至少出现一次被隔离的存储层崩溃（否则本测试没有覆盖到隔离路径）"
    );
    assert_eq!(ok + isolated + clean_err, 80, "三种结果必须覆盖全部试验次数");
}

#[test]
fn b4_process_remains_usable_after_isolated_panic() {
    let root = tempdir::TempDir::new("taodb-b4b").expect("tempdir");

    // 健康库：用于验证"被隔离的崩溃之后进程还能干活"
    let health = root.path().join("health");
    std::fs::create_dir_all(&health).unwrap();
    let health_id = {
        let s = Store::open(&health).expect("open health");
        let m = Memory::from_text("健康库基准记录");
        let id = m.id.to_string();
        s.put(&m).unwrap();
        id
    };

    // 找到第一个会触发隔离的损坏库
    let mut triggered = false;
    for t in 0..80u64 {
        let dir = root.path().join(format!("t{t}"));
        make_db(&dir);
        corrupt(&dir, 0x2026_0915_0000_0001 + t);
        if let Err(e) = Store::open(&dir)
            && format!("{e:#}").contains("已拦截")
        {
            triggered = true;

            // ★ 崩溃之后，同一个进程内必须还能正常使用另一个库
            let s = Store::open(&health).expect("崩溃后仍应能打开健康库");
            assert!(s.get_by_id(&health_id).is_some(), "崩溃后健康库的数据必须仍可读");
            assert!(
                s.put(&Memory::from_text("崩溃之后写入的记录")).is_ok(),
                "崩溃后健康库必须仍可写"
            );
            break;
        }
    }

    assert!(triggered, "未能构造出被隔离的崩溃 —— 本测试未覆盖目标路径");
}

#[test]
fn b4_healthy_db_is_unaffected_by_the_isolation_layer() {
    // 隔离层不得影响正常路径：错误信息、返回值、行为都要与之前一致
    let dir = tempdir::TempDir::new("taodb-b4c").expect("tempdir");
    {
        let s = Store::open(dir.path()).expect("open");
        s.put(&Memory::from_text("第1回 正常")).unwrap();
    }
    let s = Store::open(dir.path()).expect("reopen");
    assert_eq!(s.count(), 1);
    assert!(s.degraded_reason().is_none());
    assert_eq!(s.skipped_records(), 0);

    // 目录创建失败仍是可读的 Err（不是被隔离层包装的崩溃）
    match Store::open("/dev/null/taodb-b4-cannot-exist") {
        Ok(_) => panic!("该路径必须打不开"),
        Err(e) => {
            let msg = format!("{e:#}");
            assert!(msg.contains("创建 taodb 数据目录失败"), "实际：{msg}");
            assert!(!msg.contains("已拦截"), "普通错误不该被误判为存储层崩溃：{msg}");
        }
    }
}
