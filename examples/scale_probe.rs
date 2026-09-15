//! 规模化行为探针 —— 判断 B-6（分页/驱逐）与 E2（reindex 分批）是否值得做的前置测量。
//!
//! 用法（两段式，目的是让第二段的 maxrss 只反映"加载 N 条后的常驻内存"）：
//!   scale_probe write   <dir> <n>        建库并写入 n 条合成记忆
//!   scale_probe measure <dir> [iters]    打开已有库，测规模与各热路径耗时
//!
//! 内存用外部工具测（macOS / Linux 通用）：
//!   /usr/bin/time -l ./scale_probe measure <dir>     # macOS: maximum resident set size
//!   /usr/bin/time -v ./scale_probe measure <dir>     # Linux: Maximum resident set size
//!
//! 合成数据的**关键特征**：容器名里含"每回唯一"的段（`第N回_回目N`），
//! 因此 distinct 容器数随 n 近乎线性增长 —— 这与真实语料一致
//! （通鉴世界 604 条 → **983 个 distinct 容器**，即约 1.6 个新容器/条）。
//! 这一点决定了写路径是否会随规模退化。

use std::time::Instant;

use taodb::Store;
use taodb::model::{BodyState, EmotionalMark, Memory, Query, SenseAnchor, SpatialCoord, TimeStamp};

const PERSON: &[&str] = &[
    "桑安歌",
    "缺耳",
    "草哑",
    "柏正则",
    "石口先生",
    "刺昂小兵",
    "葵儿",
    "守火人",
];
const PLACE: &[&str] = &["渡口", "乌江", "邯郸酒肆", "荒滩", "石口", "楚营", "江面", "坡底"];
const THING: &[&str] = &["空筑", "铁犁", "长弦", "陶碗", "草鞋", "火折", "船篙", "坛子"];
const SENSE: &[&str] = &["凉", "涩", "干", "颤", "热", "湿", "钝", "紧"];
const BODY: &[&str] = &["喉咙五层疤", "虎口茧", "掌心槽印", "嘴唇裂口", "冻裂的指尖"];
const EMO: &[&str] = &["重", "空", "散", "哭", "沉", "紧"];

/// 每回约 3 条记忆，回次容器唯一 —— 制造"容器数随条数增长"的真实压力。
fn make(i: usize) -> Memory {
    let ch = i / 3 + 1;
    let mut m = Memory::from_text(&format!(
        "第{ch}回 第{i}条：{p}在{pl}动了{t}，气从喉咙出来是热的，落进风里变凉，{b}跟着一下一下地跳。",
        p = PERSON[i % PERSON.len()],
        pl = PLACE[i % PLACE.len()],
        t = THING[i % THING.len()],
        b = BODY[i % BODY.len()],
    ));
    m.space.containers = vec![
        "chapter".into(),
        "卷三_楚汉争霸".into(),
        format!("第{ch}回_回目{ch}"),
        format!("人物:{}", PERSON[i % PERSON.len()]),
        format!("场景:{}", PLACE[i % PLACE.len()]),
        format!("物件:{}", THING[i % THING.len()]),
        format!("身体标记:{}", BODY[i % BODY.len()]),
        format!("情绪:{}", EMO[i % EMO.len()]),
        format!("情节:线{}", i % 40),
        // 每条一个唯一容器 —— 这是真实语料容器碎片化的主要来源
        // （通鉴世界 604 条 → 983 个 distinct 容器 ≈ 1.63 个新容器/条）
        format!("伏笔:线{i}"),
    ];
    m.senses = vec![SenseAnchor {
        kind: "触觉".into(),
        impression: SENSE[i % SENSE.len()].into(),
        intensity: 0.8,
        source: None,
    }];
    m.bodies = vec![BodyState {
        time_offset_ns: 0,
        posture: Some("坐着".into()),
        sensations: vec![BODY[i % BODY.len()].to_string()],
        actions: vec![],
    }];
    m.emotion = vec![EmotionalMark {
        time_offset_ns: 0,
        label: EMO[i % EMO.len()].into(),
        intensity: 0.5 + (i % 5) as f32 * 0.1,
    }];
    m.potential_energy = 0.5;
    m
}

fn percentile(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx]
}

fn report(name: &str, mut samples: Vec<u128>) {
    samples.sort_unstable();
    let sum: u128 = samples.iter().sum();
    let mean = sum as f64 / samples.len().max(1) as f64;
    println!(
        "  {name:16} p50={:>8}µs  p99={:>8}µs  mean={:>9.1}µs  n={}",
        percentile(&samples, 0.50),
        percentile(&samples, 0.99),
        mean,
        samples.len()
    );
}

fn cmd_write(dir: &str, n: usize) {
    let store = Store::open(dir).expect("open");
    println!("写入 {n} 条 → {dir}");
    println!("{:>8} {:>12} {:>14}", "已写", "distinct容器", "本批 µs/条");
    let mut batch = Instant::now();
    let mut batch_start = 0usize;
    for i in 0..n {
        store.put(&make(i)).expect("put");
        if (i + 1) % 1000 == 0 {
            let per = batch.elapsed().as_micros() as f64 / (i + 1 - batch_start) as f64;
            println!("{:>8} {:>12} {:>14.1}", i + 1, store.distinct_container_count(), per);
            batch = Instant::now();
            batch_start = i + 1;
        }
    }
    println!(
        "完成：{} 条 · distinct 容器 {}",
        store.count(),
        store.distinct_container_count()
    );
}

fn cmd_measure(dir: &str, iters: usize) {
    let t0 = Instant::now();
    let store = Store::open(dir).expect("open");
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let total = store.count();
    let distinct = store.distinct_container_count();
    let est = store.memory_bytes_estimate();
    println!("库: {dir}");
    println!("open(含 load_all): {load_ms:.1} ms");
    println!(
        "记忆 {total} 条 · distinct 容器 {distinct} · memory_bytes_estimate {est} B ({:.1} KB)",
        est as f64 / 1024.0
    );
    println!();

    let all = store.all();
    let sample_container = all
        .iter()
        .flat_map(|m| m.space.containers.clone())
        .find(|c| c.starts_with("人物:"))
        .unwrap_or_else(|| "人物:甲".to_string());
    let sample_ids: Vec<String> = all.iter().take(20).map(|m| m.id.to_string()).collect();
    let raw = vec![sample_container.clone()];

    let mut s1 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let q = Query {
            text: String::new(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord {
                containers: raw.clone(),
                ..Default::default()
            },
            body_state: None,
        };
        let t = Instant::now();
        let w = taodb::recall::recall_multidimensional(&store, &q, 10, 3650, 0.0, &["地".into()]);
        std::hint::black_box(&w);
        s1.push(t.elapsed().as_micros());
    }
    report("recall", s1);

    let mut s2 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        std::hint::black_box(taodb::derive_narrative_anchor_ex(&store, &raw));
        s2.push(t.elapsed().as_micros());
    }
    report("anchor", s2);

    let mut s3 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        std::hint::black_box(store.resolve_containers(&raw));
        s3.push(t.elapsed().as_micros());
    }
    report("resolve", s3);

    let probe: Vec<String> = vec![
        "物件:空筑".into(),
        "人物:桑安歌".into(),
        "场景:渡口".into(),
        "感官:凉".into(),
        "身体标记:喉咙".into(),
        "情节:线1".into(),
        "卷三_楚汉争霸".into(),
        "第2回_回目2".into(),
        "第9回_回目9".into(),
    ];
    let mut s4 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        for c in &probe {
            let a = store.normalize_container_for_write(c);
            let b = store.sibling_containers(c);
            std::hint::black_box((a, b));
        }
        s4.push(t.elapsed().as_micros());
    }
    report("write-probe×9", s4);

    let mut s5 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        for id in &sample_ids {
            std::hint::black_box(store.get_cached(id));
        }
        s5.push(t.elapsed().as_micros());
    }
    report("get_cached×20", s5);

    let mut s6 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        std::hint::black_box(store.all());
        s6.push(t.elapsed().as_micros());
    }
    report("all()", s6);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| {
        eprintln!("usage: scale_probe write <dir> <n> | scale_probe measure <dir> [iters]");
        std::process::exit(2);
    });
    match mode.as_str() {
        "write" => {
            let dir = args.next().unwrap_or_else(|| {
                eprintln!("usage: scale_probe write <dir> <n>");
                std::process::exit(2);
            });
            let n: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| {
                eprintln!("需要条数");
                std::process::exit(2);
            });
            cmd_write(&dir, n);
        }
        "measure" => {
            let dir = args.next().unwrap_or_else(|| {
                eprintln!("usage: scale_probe measure <dir> [iters]");
                std::process::exit(2);
            });
            let iters: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(50);
            cmd_measure(&dir, iters);
        }
        other => {
            eprintln!("未知模式：{other}");
            std::process::exit(2);
        }
    }
}
