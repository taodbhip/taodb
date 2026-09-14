//! 真实语料发布门禁（v1.2）
//!
//! 对任意 taodb 库运行 6 条 v1.2 验收断言，打印 PASS/FAIL 表。
//! 不包含任何语料专有字符串 —— 阈值与查询都从库内容推导。
//!
//! 用法：
//!   cargo run --release --example verify_corpus -- <redb 路径>
//!
//! 退出码：0 = 全部通过；1 = 有失败项。

use std::collections::{BTreeMap, HashMap, HashSet};
use taodb::model::{ConstraintRecallRequest, Memory, Order, Query, SensoryRecallRequest, SpatialCoord, TimeStamp};
use taodb::store::Store;

const BASE: i64 = 1_700_000_000_000_000_000;
const DAY: i64 = 86_400 * 1_000_000_000;

fn chapter_of(m: &Memory) -> Option<i64> {
    m.space
        .containers
        .iter()
        .find_map(|c| taodb::model::parse_chapter_number(c))
}

struct Check {
    name: &'static str,
    passed: bool,
    detail: String,
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: verify_corpus <redb>");
    let store = Store::open(&path).expect("open store");
    let all = store.all();
    if all.is_empty() {
        println!("库为空，无可验证内容");
        std::process::exit(1);
    }
    let mut checks: Vec<Check> = Vec::new();

    // ── 1. 容器读写路径对齐：取"变体最多的父容器"验证读路径能扩展 ──
    {
        // 统计 `前缀:词` 形式中，词被其他容器作为前缀包含的情形
        let mut groups: BTreeMap<String, HashSet<String>> = BTreeMap::new();
        for m in &all {
            for c in &m.space.containers {
                if let Some(i) = c.find(':') {
                    let (prefix, rest) = c.split_at(i + 1);
                    if rest.is_empty() {
                        continue;
                    }
                    // 以词的首字做分组键，避免引入语义
                    let head: String = rest.chars().take(1).collect();
                    groups.entry(format!("{prefix}{head}")).or_default().insert(c.clone());
                }
            }
        }
        let target = groups
            .iter()
            .max_by_key(|(_, v)| v.len())
            .filter(|(_, v)| v.len() >= 3)
            .map(|(k, v)| (k.clone(), v.len()));
        match target {
            Some((key, variants)) => {
                let resolved = store.resolve_containers(std::slice::from_ref(&key));
                let q = Query {
                    text: String::new(),
                    context_time: TimeStamp::now(),
                    context_space: SpatialCoord {
                        containers: vec![key.clone()],
                        ..Default::default()
                    },
                    body_state: None,
                };
                let w = taodb::recall::recall_multidimensional_ordered(
                    &store,
                    &q,
                    10,
                    3650,
                    0.0,
                    &["地".into()],
                    Order::Chronological,
                );
                checks.push(Check {
                    name: "R1 读路径容器规范化",
                    passed: resolved.len() >= variants.min(3) && !w.memories.is_empty(),
                    detail: format!(
                        "查询 '{key}' 扩展为 {} 个同族容器，召回 {} 条",
                        resolved.len(),
                        w.memories.len()
                    ),
                });
            }
            None => checks.push(Check {
                name: "R1 读路径容器规范化",
                passed: true,
                detail: "库内无长尾容器族，跳过".into(),
            }),
        }
    }

    // ── 2. 返回顺序：同一查询连跑 3 次，必须完全一致且时间单调 ──
    {
        let containers: Vec<String> = all
            .iter()
            .flat_map(|m| m.space.containers.iter().cloned())
            .filter(|c| c.starts_with("人物:") || c.starts_with("场景:"))
            .collect::<HashSet<_>>()
            .into_iter()
            .take(1)
            .collect();
        if containers.is_empty() {
            checks.push(Check {
                name: "R3 返回顺序确定性",
                passed: true,
                detail: "无 人物:/场景: 容器，跳过".into(),
            });
        } else {
            let mut runs: Vec<Vec<String>> = Vec::new();
            let mut monotone = true;
            for _ in 0..3 {
                let q = Query {
                    text: String::new(),
                    context_time: TimeStamp::now(),
                    context_space: SpatialCoord {
                        containers: containers.clone(),
                        ..Default::default()
                    },
                    body_state: None,
                };
                let w = taodb::recall::recall_multidimensional_ordered(
                    &store,
                    &q,
                    10,
                    3650,
                    0.0,
                    &["天".into(), "地".into()],
                    Order::Chronological,
                );
                let times: Vec<i64> = w.memories.iter().map(|m| m.time.absolute_ns).collect();
                if times.windows(2).any(|x| x[0] > x[1]) {
                    monotone = false;
                }
                runs.push(w.memories.iter().map(|m| m.id.to_string()).collect());
            }
            let stable = runs.windows(2).all(|w| w[0] == w[1]);
            checks.push(Check {
                name: "R3 返回顺序确定性",
                passed: stable && monotone,
                detail: format!("3 次运行一致={stable}，时间单调={monotone}（查询 {}）", containers[0]),
            });
        }
    }

    // ── 3. 感官通道：库内有 `感官:` 容器则 recall_sensory 必须非空 ──
    {
        let sense_containers: HashSet<String> = all
            .iter()
            .flat_map(|m| m.space.containers.iter())
            .filter_map(|c| c.strip_prefix("感官:"))
            .map(|s| s.to_string())
            .collect();
        if sense_containers.is_empty() {
            checks.push(Check {
                name: "R2 感官通道互通",
                passed: true,
                detail: "库内无 '感官:' 容器，跳过".into(),
            });
        } else {
            let probe: Vec<String> = sense_containers.iter().take(5).cloned().collect();
            let hits = taodb::recall::recall_sensory(
                &store,
                &SensoryRecallRequest {
                    senses: probe.clone(),
                    top_k: 20,
                    narrative_span_days: 0,
                },
            );
            let polluted = hits.iter().filter(|m| m.is_supersession()).count();
            checks.push(Check {
                name: "R2 感官通道互通",
                passed: !hits.is_empty() && polluted == 0,
                detail: format!(
                    "库内 {} 类感官容器；探测 {:?} 召回 {} 条（含 supersession {polluted} 条）",
                    sense_containers.len(),
                    probe,
                    hits.len()
                ),
            });
        }
    }

    // ── 4. 人维度：库内有 `身体标记:` 容器则 bodies 填充必须非零 ──
    {
        let has_body_containers = all
            .iter()
            .any(|m| m.space.containers.iter().any(|c| c.starts_with("身体标记:")));
        let filled = all
            .iter()
            .filter(|m| m.bodies.iter().any(|b| !b.sensations.is_empty()))
            .count();
        checks.push(Check {
            name: "R2 身体通道互通（'人'维度）",
            passed: !has_body_containers || filled > 0,
            detail: format!(
                "body_state.sensations 填充 {filled}/{} 条；库内{} '身体标记:' 容器",
                all.len(),
                if has_body_containers { "存在" } else { "无" }
            ),
        });
    }

    // ── 5. 锚点纯净性：每个 人物: 容器的锚点不得越过该人物真实最晚章回 ──
    {
        let mut drift: Vec<String> = Vec::new();
        let mut checked = 0usize;
        let mut povs: HashMap<String, Vec<&Memory>> = HashMap::new();
        for m in &all {
            for c in &m.space.containers {
                if c.starts_with("人物:") {
                    povs.entry(c.clone()).or_default().push(m);
                }
            }
        }
        for (pov, ms) in povs.iter().filter(|(_, v)| v.len() >= 3) {
            let latest_story = ms.iter().filter_map(|m| chapter_of(m)).max();
            let Some(latest) = latest_story else { continue };
            checked += 1;
            let (anchor_ns, _) = taodb::derive_narrative_anchor_ex(&store, std::slice::from_ref(pov));
            let anchor_chapter = (anchor_ns - BASE) as f64 / DAY as f64 + 1.0;
            if anchor_chapter > latest as f64 + 3.0 {
                drift.push(format!(
                    "{pov} 锚点=第{:.0}回 超出真实最晚第{}回",
                    anchor_chapter, latest
                ));
            }
        }
        checks.push(Check {
            name: "R5 叙事锚点纯净性",
            passed: drift.is_empty(),
            detail: if drift.is_empty() {
                format!("{checked} 个人物锚点全部落在真实叙事范围内")
            } else {
                format!("{} 处漂移: {}", drift.len(), drift.join("; "))
            },
        });
    }

    // ── 6. 约束层截断可见 ──
    {
        let req = ConstraintRecallRequest {
            min_floor: 0.5,
            top_k: 64,
        };
        let r = taodb::recall_constraints_with_meta(&store, &req);
        let supersessions_leaked = r.memories.iter().filter(|m| m.is_supersession()).count();
        checks.push(Check {
            name: "R6 约束层边界与截断可见",
            passed: supersessions_leaked == 0,
            detail: format!(
                "约束层 total={} 返回={} truncated={} top_k={}；supersession 泄漏 {} 条",
                r.total,
                r.memories.len(),
                r.truncated,
                r.top_k,
                supersessions_leaked
            ),
        });
    }

    // ── 7. 衰减模型启动（无 emotion 的记忆也应获得非零能量）──
    {
        let narrative: Vec<&Memory> = all.iter().filter(|m| m.energy_floor == 0.0).collect();
        let zero = narrative.iter().filter(|m| m.potential_energy == 0.0).count();
        checks.push(Check {
            name: "R4 衰减模型启动",
            passed: narrative.is_empty() || zero < narrative.len(),
            detail: format!(
                "ef=0.0 的记忆 {} 条，其中 pe=0 的 {} 条（v1.1 下恒为全部）",
                narrative.len(),
                zero
            ),
        });
    }

    // ── 输出 ──
    println!("\n═══ v1.2 真实语料发布门禁 ═══");
    println!("库: {path}");
    println!("记忆: {} 条\n", all.len());
    let mut failed = 0;
    for c in &checks {
        let mark = if c.passed {
            "PASS"
        } else {
            failed += 1;
            "FAIL"
        };
        println!("[{mark}] {}", c.name);
        println!("       {}", c.detail);
    }
    println!("\n结果: {}/{} 通过", checks.len() - failed, checks.len());
    if failed > 0 {
        std::process::exit(1);
    }
}
