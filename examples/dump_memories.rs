//! 只读诊断工具：导出 taodb 库中全部记忆为 NDJSON，用于评估实际召回效果。
//! 用法：cargo run --release --example dump_memories -- <redb 路径>

use taodb::Store;

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push(' '),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn arr(v: &[String]) -> String {
    let items: Vec<String> = v.iter().map(|s| format!("\"{}\"", esc(s))).collect();
    format!("[{}]", items.join(","))
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: dump_memories <redb path>");
    let store = Store::open(&path).expect("open store");
    let all = store.all();
    eprintln!("[dump] loaded {} memories from {}", all.len(), path);

    for m in &all {
        let text: String = m.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join(" | ");
        let senses: Vec<String> = m.senses.iter().map(|s| s.impression.clone()).collect();
        let sent: Vec<String> = m.bodies.iter().flat_map(|b| b.sensations.iter().cloned()).collect();
        let emo: Vec<String> = m
            .emotion
            .iter()
            .map(|e| format!("{}:{:.2}", e.label, e.intensity))
            .collect();
        let mt = if m.is_constraint() { "C" } else { "N" };
        println!(
            "{{\"id\":\"{}\",\"t\":{},\"era\":\"{}\",\"ef\":{},\"pe\":{:.3},\"mt\":\"{}\",\"ci\":\"{}\",\"ch\":{},\"c\":{},\"s\":{},\"bd\":{},\"em\":{},\"np\":{},\"nw\":{},\"txt\":\"{}\"}}",
            m.id,
            m.time.absolute_ns,
            esc(&m.time.era),
            m.energy_floor,
            m.potential_energy,
            mt,
            esc(&m.chapter_index),
            m.events.len(),
            arr(&m.space.containers),
            arr(&senses),
            arr(&sent),
            arr(&emo),
            m.potential.len(),
            m.events
                .iter()
                .filter(|e| e.who.is_some() || e.to.is_some() || e.with.is_some())
                .count(),
            esc(&text),
        );
    }
}
