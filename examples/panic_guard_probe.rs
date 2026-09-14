//! panic 可拦截性探针 —— `Store::open` 遇到部分损坏时 redb 会内部 panic。
//! 本探针回答：能否用 `catch_unwind` 把它转成可处理的错误？
//!
//! 若可行 → 修复方案 P2 成立；若不可行 → 只能走"外部完整性校验"路线。

use std::path::PathBuf;
use taodb::Store;
use taodb::model::{Memory, SpatialCoord, TimeStamp};

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400_000_000_000;

fn make_db(dir: &PathBuf) -> usize {
    let store = Store::open(dir).expect("open");
    for i in 1..=20i64 {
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
    let n = store.count();
    drop(store);
    n
}

fn main() {
    use std::io::Write;
    // 保留 panic 信息，但简化为一行，避免刷屏
    std::panic::set_hook(Box::new(|info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "?".into());
        eprintln!("[panic] {loc}");
    }));

    let trials: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(40);
    // 固定种子，保证可复现
    let mut state: u64 = 0x2026_0914_0000_0001;

    let root = PathBuf::from("/tmp/panic-guard");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // (ok, err, 静默丢失, panic已拦截, panic逃逸)
    let mut stats = (0usize, 0usize, 0usize, 0usize, 0usize);
    for t in 0..trials {
        let dir = root.join(format!("t{t}"));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("taodb.redb");

        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let seed_pg = state;

        // ★ 整个生命周期都包进 catch_unwind：建库 / 破坏 / 打开 / 关闭
        let r = std::panic::catch_unwind(move || -> (&'static str, usize, usize) {
            let n = make_db(&dir);

            let mut bytes = std::fs::read(&db).unwrap();
            let pages = bytes.len() / 4096;
            let pg = (seed_pg >> 33) as usize % pages.max(1);
            let off = pg * 4096 + (seed_pg >> 11) as usize % 4032;
            for i in 0..64usize {
                if off + i < bytes.len() {
                    bytes[off + i] = 0xA5;
                }
            }
            std::fs::write(&db, &bytes).unwrap();
            let pg = pg as usize;

            // Store 的 drop 也在闭包内 —— 它会触发 redb 的清理写回
            let s = Store::open(&dir);
            match s {
                Ok(s) => {
                    let cnt = s.count();
                    if cnt == n { ("ok", pg, cnt) } else { ("lost", pg, cnt) }
                }
                Err(_) => ("err", pg, 0),
            }
        });

        match r {
            Ok(("ok", pg, cnt)) => {
                stats.0 += 1;
                println!("  t{t:02} 页{pg:3} →  OK（{cnt} 条）");
            }
            Ok(("lost", pg, cnt)) => {
                stats.2 += 1;
                println!("  t{t:02} 页{pg:3} →  OK 但条数不符（{cnt}/20）★静默丢失");
            }
            Ok((_, pg, _)) => {
                stats.1 += 1;
                println!("  t{t:02} 页{pg:3} →  Err（可处理）");
            }
            Err(_) => {
                stats.3 += 1;
                println!("  t{t:02}          →  ⚡ PANIC 已被 catch_unwind 拦截");
            }
        }
        let _ = std::io::stdout().flush();
    }
    println!(
        "\n统计（{trials} 次单页破坏）: 正常={} · Err={} · 静默丢失={} · panic已拦截={} · panic逃逸={}",
        stats.0, stats.1, stats.2, stats.3, stats.4
    );
}
