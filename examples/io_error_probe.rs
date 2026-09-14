//! C2 可达性探针 —— `record_error` 的 Err 分支在真实运行中能否被触发？
//!
//! 用法：
//!   io_error_probe live   <mode>   建库→写数据→运行中破坏文件→调用只读方法
//!   io_error_probe reopen <mode>   建库→写数据→破坏文件→重启 Store→看 open 结果
//! mode = none | zero | trunc | mid | tail
//!
//! 目的：区分两种可能
//!   (A) 分支可达，只是我上一轮没构造出来  → 验证方法问题
//!   (B) 分支在正常使用中不可达            → 源码语义问题

use std::path::PathBuf;
use taodb::Store;
use taodb::model::{Memory, SenseAnchor, SpatialCoord, TimeStamp};

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400_000_000_000;

fn seed(store: &Store) -> Vec<String> {
    let mut ids = Vec::new();
    for i in 1..=8i64 {
        let mut m = Memory::from_text(&format!("第{i}回 测试记忆 凉 颤 弦 {i}"));
        m.time = TimeStamp {
            absolute_ns: BASE + (i - 1) * DAY,
            ..Default::default()
        };
        m.space = SpatialCoord {
            containers: vec![format!("第{i}回_x"), "人物:甲".into()],
            ..Default::default()
        };
        m.senses = vec![SenseAnchor {
            kind: "触觉".into(),
            impression: "凉".into(),
            intensity: 0.5,
            source: None,
        }];
        store.put(&m).unwrap();
        ids.push(m.id.to_string());
    }
    ids
}

fn corrupt(path: &std::path::Path, mode: &str) {
    if mode == "none" {
        println!("  [corrupt] 跳过（对照组）");
        return;
    }
    let mut bytes = std::fs::read(path).expect("read db");
    println!("  [corrupt] 破坏前 {} 字节 · mode={}", bytes.len(), mode);
    match mode {
        "zero" => {
            for b in bytes.iter_mut() {
                *b = 0;
            }
        }
        "trunc" => bytes.truncate(0),
        "head" => {
            // 定向破坏文件头部（redb 的 region header / primary page 都在此）
            let end = (8192).min(bytes.len());
            for b in &mut bytes[..end] {
                *b = 0x00;
            }
        }
        "mid" => {
            let start = bytes.len() / 3;
            let end = (start + 64).min(bytes.len());
            for b in &mut bytes[start..end] {
                *b = 0xAA;
            }
        }
        "tail" => {
            let start = bytes.len().saturating_sub(256);
            for b in &mut bytes[start..] {
                *b = 0x5A;
            }
        }
        _ => {}
    }
    std::fs::write(path, &bytes).expect("write db");
    println!("  [corrupt] 破坏后 {} 字节", bytes.len());
}

fn main() {
    let stage = std::env::args().nth(1).unwrap_or_else(|| "live".into());
    let mode = std::env::args().nth(2).unwrap_or_else(|| "none".into());
    let tag = std::env::args().nth(3).unwrap_or_else(|| "db".into());
    let dir = PathBuf::from(format!("/tmp/ioerr-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("taodb.redb");

    println!("══ 阶段 1: 建库并写入 ══");
    let store = Store::open(&dir).expect("open");
    let ids = seed(&store);
    println!("  写入 {} 条", ids.len());

    let size = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    println!("  库文件 {db_path:?} = {size} 字节");

    if stage == "reopen" {
        // 模拟"进程已退出 → 文件在外部被损坏 → 重启"：
        // 必须先释放 Store，否则 redb 的 drop 会往已损坏的文件里写回数据，污染实验。
        drop(store);
        println!("══ 阶段 2: 破坏文件（mode={mode}）══");
        corrupt(&db_path, &mode);
        println!("══ 阶段 3: 重新打开（模拟重启）══");
        match Store::open(&dir) {
            Ok(s) => {
                println!("  open = Ok，cache 内 {} 条", s.count());
                println!("  last_error = {:?}", s.last_error());
                // 再试一条已知 id
                let got = ids.first().and_then(|id| s.get_by_id(id));
                println!("  get_by_id(已知id) = {:?}", got.map(|m| m.events[0].what.clone()));
                println!("  last_error = {:?}", s.last_error());
            }
            Err(e) => {
                println!("  open = Err");
                println!("  错误原文: {e}");
                println!("  错误链:");
                for (i, c) in e.chain().enumerate() {
                    println!("    [{i}] {c}");
                }
            }
        }
        return;
    }

    // —— live：在**同一个、已打开的** Store 实例上继续调用只读路径 ——
    // 这才是"运行中存储层损坏"的真实场景：open 早已成功，cache 已有数据，
    // 此刻磁盘被破坏，只读路径会走"缓存未命中 → 读盘"的分支。
    println!("══ 阶段 2: 破坏文件（mode={mode}）══");
    corrupt(&db_path, &mode);
    println!("══ 阶段 3: 在已打开的 Store 上调用只读路径 ══");
    println!("  cache 内 {} 条（open 时已装入）", store.count());
    println!("  破坏后 last_error = {:?}", store.last_error());

    // 闭包借用本地 `store`，生命周期无法静态化 —— 显式豁免 clippy 的类型复杂度
    #[allow(clippy::type_complexity)]
    let probes: Vec<(&str, Box<dyn Fn() -> String>)> = vec![
        (
            "time_range",
            Box::new({
                let s = &store;
                move || format!("{:?}", s.time_range(BASE, BASE + 100 * DAY, 10).len())
            }),
        ),
        (
            "get_by_id",
            Box::new({
                let s = &store;
                let id = ids.first().cloned().unwrap_or_default();
                move || format!("{:?}", s.get_by_id(&id).map(|m| m.events[0].what.clone()))
            }),
        ),
        (
            "window_memories",
            Box::new({
                let s = &store;
                let id = ids.first().cloned().unwrap_or_default();
                move || {
                    let set: std::collections::HashSet<String> = [id.clone()].into_iter().collect();
                    format!("{:?}", s.window_memories(&set, 100, 10).len())
                }
            }),
        ),
        (
            "get_ids_by_senses",
            Box::new({
                let s = &store;
                move || format!("{:?}", s.get_ids_by_senses(&["凉".into()], 10).len())
            }),
        ),
        (
            "superseded_map",
            Box::new({
                let s = &store;
                move || format!("{:?}", s.superseded_map().len())
            }),
        ),
        (
            "superseded_by",
            Box::new({
                let s = &store;
                let id = ids.first().cloned().unwrap_or_default();
                move || format!("{:?}", s.superseded_by(&id))
            }),
        ),
    ];

    for (name, f) in probes {
        store.clear_last_error();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let val = match r {
            Ok(v) => v,
            Err(_) => "*** PANIC ***".to_string(),
        };
        println!("  {name:20} 返回={val:40} last_error={:?}", store.last_error());
    }
}
