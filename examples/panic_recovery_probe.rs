//! B-4 前置评估 —— `catch_unwind` 拦截 redb 的 panic **之后**，进程还能继续用吗？
//!
//! 背景：60 次单页破坏中 **13.3%** 触发 redb 内部 panic；实测 `catch_unwind`
//! 包住完整生命周期（含 `Store` 的 drop）可 **8/8 拦截、0 逃逸**。
//! 但**拦截之后进程内状态是否仍可用**从未验证 —— 这是决定"是否在 taodb 里加
//! panic 隔离"的前提条件。
//!
//! 本探针回答三件事：
//!   ① 拦截后能否正常打开并读写**另一个健康库**
//!   ② 拦截后**再次**尝试打开同一个损坏库，行为是否稳定（状态是否被污染）
//!   ③ 反复 panic 是否泄漏文件描述符（/dev/fd 计数）
//!
//! 用法：panic_recovery_probe [trials]

use std::path::{Path, PathBuf};
use taodb::Store;
use taodb::model::{Memory, SpatialCoord, TimeStamp};

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400_000_000_000;

fn fd_count() -> usize {
    std::fs::read_dir("/dev/fd").map(|d| d.count()).unwrap_or(0)
}

fn make_db(dir: &Path, n: i64) {
    std::fs::create_dir_all(dir).unwrap();
    let store = Store::open(dir).expect("open");
    for i in 1..=n {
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

/// 随机破坏一页里的 64 字节，返回被破坏的页号
fn corrupt_page(dir: &Path, seed: u64) -> usize {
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
    std::fs::write(&path, &bytes).unwrap();
    pg
}

fn main() {
    let trials: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(60);

    // 静音 panic 输出（否则每次拦截都刷屏），计数由返回值统计
    std::panic::set_hook(Box::new(|_| {}));

    let root = PathBuf::from("/tmp/panic-recovery");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // 健康库：用于验证"panic 之后进程还能干活"
    let health = root.join("health");
    let health_id = {
        let s = Store::open(&health).expect("open health");
        let m = Memory::from_text("健康库基准记录");
        let id = m.id.to_string();
        s.put(&m).unwrap();
        id
    };

    let fd_before = fd_count();
    let (mut ok_open, mut panics) = (0usize, 0usize);
    let (mut recovery_ok, mut recovery_fail) = (0usize, 0usize);
    let (mut reattempt_panic, mut reattempt_ok) = (0usize, 0usize);
    let mut first_failure_example: Option<String> = None;

    for t in 0..trials {
        let dir = root.join(format!("t{t}"));
        make_db(&dir, 20);
        corrupt_page(&dir, 0x2026_0915_0000_0001 + t as u64);

        let r = std::panic::catch_unwind(|| Store::open(&dir).map(|s| s.count()));
        match r {
            Ok(Ok(_)) => {
                ok_open += 1;
                continue;
            }
            Ok(Err(_)) => continue, // 干净的 Err：不算 panic
            Err(_) => {
                panics += 1;
            }
        }

        // ── ① panic 之后，进程还能打开并读写健康库吗？──
        let healthy_works = match Store::open(&health) {
            Ok(s) => {
                let readable = s.get_by_id(&health_id).is_some();
                let writable = s.put(&Memory::from_text("panic 之后写入的记录")).is_ok();
                readable && writable
            }
            Err(_) => false,
        };
        if healthy_works {
            recovery_ok += 1;
        } else {
            recovery_fail += 1;
            if first_failure_example.is_none() {
                first_failure_example = Some(format!("trial {t}: panic 后无法使用健康库"));
            }
        }

        // ── ② 再次尝试打开同一个损坏库：行为是否稳定 ──
        let r2 = std::panic::catch_unwind(|| Store::open(&dir));
        match r2 {
            Err(_) => reattempt_panic += 1,
            Ok(_) => reattempt_ok += 1,
        }
    }

    let fd_after = fd_count();

    println!("试验 {trials} 次 · 每轮用独立目录、随机破坏一页 64 字节\n");
    println!("  干净打开成功            {ok_open}");
    println!("  ** redb 内部 panic      {panics}");
    println!();
    println!("  ① panic 后健康库可用    {recovery_ok}/{panics} 失败 {recovery_fail}");
    println!("  ② 再尝试同一坏库       再次 panic {reattempt_panic} · 变成可处理 {reattempt_ok}");
    println!();
    println!(
        "  ③ 文件描述符  {fd_before} → {fd_after}（差 {}）",
        fd_after as i64 - fd_before as i64
    );
    if let Some(e) = first_failure_example {
        println!("\n  首个失败样例：{e}");
    }
    println!(
        "\n  结论：catch_unwind 拦截后进程{}继续使用",
        if recovery_fail == 0 {
            "**可以**"
        } else {
            "**不能稳定**"
        }
    );
}
