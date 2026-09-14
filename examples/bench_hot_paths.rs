//! 热路径基准 —— D1/D2/D3/D4 优化前后的量化对比工具。
//!
//! 用法：
//!   bench_hot_paths <redb> [iterations]
//!
//! 测四组（全部只读，除最后一组用独立临时库）：
//!   1. recall        —— `recall_multidimensional`（每次召回是否 clone 全库）
//!   2. anchor        —— `derive_narrative_anchor_ex`（锚点推导内的扫描）
//!   3. resolve       —— `resolve_containers`（容器族扩展，写路径每次调 2×N 次）
//!   4. get_cached    —— 召回后按 id 回读（O(N×K) 线性查找）
//!
//! 输出 p50 / p99 / mean（微秒）。基线须在优化前记录，否则无法证明收益。

use std::time::Instant;
use taodb::Store;
use taodb::model::{Query, SpatialCoord, TimeStamp};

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
        "  {name:14} p50={:>7}µs  p99={:>7}µs  mean={:>8.1}µs  n={}",
        percentile(&samples, 0.50),
        percentile(&samples, 0.99),
        mean,
        samples.len()
    );
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: bench_hot_paths <redb>");
    let iters: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(100);

    let store = Store::open(&path).expect("open");
    let all = store.all();
    let total = all.len();
    println!("库: {path}");
    println!("记忆: {total} 条 · 迭代 {iters} 次\n");

    // 取样：一个真实存在的容器作为查询目标
    let sample_container = all
        .iter()
        .flat_map(|m| m.space.containers.clone())
        .find(|c| c.starts_with("人物:"))
        .unwrap_or_else(|| "人物:甲".to_string());
    let sample_ids: Vec<String> = all.iter().take(20).map(|m| m.id.to_string()).collect();
    let raw_containers = vec![sample_container.clone()];

    // ── 1. recall ──
    let mut s1 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let q = Query {
            text: String::new(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord {
                containers: raw_containers.clone(),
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

    // ── 2. anchor ──
    let mut s2 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        let a = taodb::derive_narrative_anchor_ex(&store, &raw_containers);
        std::hint::black_box(&a);
        s2.push(t.elapsed().as_micros());
    }
    report("anchor", s2);

    // ── 3. resolve_containers ──
    let mut s3 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        let r = store.resolve_containers(&raw_containers);
        std::hint::black_box(&r);
        s3.push(t.elapsed().as_micros());
    }
    report("resolve", s3);

    // ── 4. 写路径的容器族探测（每条记忆每个容器调 2 次）──
    let probe = vec![
        "物件:筑".to_string(),
        "人物:甲".to_string(),
        "场景:渡口".to_string(),
        "感官:凉".to_string(),
        "身体标记:喉咙".to_string(),
        "情节:唱".to_string(),
        "伏笔:唱尽姓名".to_string(),
        "卷三_楚汉争霸".to_string(),
        "第321回_用嗓子唱".to_string(),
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

    // ── 5. get_cached（模拟召回后按 id 回读）──
    let mut s5 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        for id in &sample_ids {
            std::hint::black_box(store.get_cached(id));
        }
        s5.push(t.elapsed().as_micros());
    }
    report("get_cached×20", s5);

    // ── 6. all() 全量拷贝 ──
    let mut s6 = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        std::hint::black_box(store.all());
        s6.push(t.elapsed().as_micros());
    }
    report("all()", s6);
}
