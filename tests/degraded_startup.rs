//! B-3 回归锁 —— 库文件被截断/清空必须**可见**，且不得误报
//!
//! 问题（`archive/internal-reports/C2_ROOT_CAUSE_ANALYSIS.md` §E4）：文件被截断为 0 后，
//! redb 会把它**当作新库初始化**，于是 `open` 成功、`loaded 0 memories`、
//! `memory_count = 0` —— 与"这个项目还没有记忆"**完全无法区分**。真实数据全失，
//! 而系统表现完全正常。
//!
//! 修法（选项 C，零成本特判）：在 redb 初始化**之前**检查
//! 「文件存在且长度为 0」。实测全新库即使从未写入也有 MB 级初始结构，
//! 因此 0 字节只可能是被截断/清空。
//!
//! 本文件锁定四条：
//!   ① 全新库不误报（这是最关键的一条 —— 误报会让真实告警失去意义）
//!   ② 正常库不误报
//!   ③ 被截断的库必须报出 `degraded_reason`，且含文件路径
//!   ④ 多租户场景下各库互不干扰

use std::io::Write;
use taodb::Store;
use taodb::model::Memory;

fn db_file(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("taodb.redb")
}

/// 把库文件截断为 0 字节（模拟被清空 / 误删）
fn truncate_to_zero(path: &std::path::Path) {
    let f = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .expect("open for truncate");
    f.set_len(0).expect("set_len");
    let mut f = f;
    f.flush().ok();
}

#[test]
fn b3_fresh_db_is_not_flagged() {
    // ★ 最关键：一个完全正常的空库**不得**报降级，否则告警会被忽略
    let dir = tempdir::TempDir::new("taodb-b3a").expect("tempdir");
    {
        let s = Store::open(dir.path()).expect("open");
        assert!(
            s.degraded_reason().is_none(),
            "全新库不得报降级：{:?}",
            s.degraded_reason()
        );
    }
    // 二次打开（此时文件已有 redb 初始结构）
    let s = Store::open(dir.path()).expect("reopen");
    assert!(s.degraded_reason().is_none(), "正常空库不得报降级");
    assert_eq!(s.count(), 0);
}

#[test]
fn b3_healthy_db_is_not_flagged() {
    let dir = tempdir::TempDir::new("taodb-b3b").expect("tempdir");
    {
        let s = Store::open(dir.path()).expect("open");
        s.put(&Memory::from_text("第1回 正常记录")).unwrap();
    }
    let s = Store::open(dir.path()).expect("reopen");
    assert!(s.degraded_reason().is_none());
    assert_eq!(s.count(), 1);
}

#[test]
fn b3_truncated_db_is_flagged_with_path() {
    let dir = tempdir::TempDir::new("taodb-b3c").expect("tempdir");
    let path = dir.path().to_path_buf();
    {
        let s = Store::open(&path).expect("open");
        for i in 1..=3 {
            s.put(&Memory::from_text(&format!("第{i}回 记录"))).unwrap();
        }
        assert!(s.degraded_reason().is_none());
    }

    let file = db_file(&path);
    assert!(file.exists());
    truncate_to_zero(&file);
    assert_eq!(std::fs::metadata(&file).unwrap().len(), 0);

    let s = Store::open(&path).expect("被截断的库仍能打开（但必须报警）");
    let reason = s
        .degraded_reason()
        .expect("★ 被截断的库必须报出降级原因，否则就是静默数据全失");
    assert!(reason.contains("长度为 0"), "原因必须说明是空文件，实际：{reason}");
    assert!(
        reason.contains("taodb.redb") || reason.contains(path.to_str().unwrap()),
        "原因必须包含库文件路径，实际：{reason}"
    );
    assert_eq!(s.count(), 0, "截断后确实读不到任何记忆");
}

#[test]
fn b3_recovery_after_truncation_clears_the_flag() {
    // 被截断并重新写入数据后，再次打开不应再报降级
    let dir = tempdir::TempDir::new("taodb-b3d").expect("tempdir");
    let path = dir.path().to_path_buf();
    {
        let s = Store::open(&path).expect("open");
        s.put(&Memory::from_text("第1回 会丢")).unwrap();
    }
    truncate_to_zero(&db_file(&path));

    {
        let s = Store::open(&path).expect("open truncated");
        assert!(s.degraded_reason().is_some(), "截断后应报降级");
        s.put(&Memory::from_text("第2回 重建")).unwrap();
    }

    let s = Store::open(&path).expect("reopen");
    assert!(s.degraded_reason().is_none(), "重新写入数据后不应再报降级");
    assert_eq!(s.count(), 1);
}

#[test]
fn b3_flag_is_per_store_instance() {
    // 两个不同的库：一个健康、一个被截断 —— 标记不得互相污染
    let healthy = tempdir::TempDir::new("taodb-b3e-ok").expect("tempdir");
    let broken = tempdir::TempDir::new("taodb-b3e-bad").expect("tempdir");

    {
        let s = Store::open(broken.path()).expect("open");
        s.put(&Memory::from_text("第1回 x")).unwrap();
    }
    truncate_to_zero(&db_file(broken.path()));

    let a = Store::open(healthy.path()).expect("open healthy");
    let b = Store::open(broken.path()).expect("open broken");

    assert!(a.degraded_reason().is_none(), "健康库不得被污染");
    assert!(b.degraded_reason().is_some(), "被截断的库必须报出");
}
