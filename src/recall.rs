//! 召回 — 多维度时空展开
//!
//! 五维检索（道/天/地/人/物），LLM 驱动维度组合。
//! 核心改变：锚点从墙上时钟移到数据内部——从匹配 containers 的最新记忆推导。
//!
//! v1.2 变更：
//! - 容器读路径规范化（`Store::resolve_containers`），与写路径对齐
//! - 返回顺序确定（按 `(time_ns, ulid)`），不再是 `HashSet` 迭代序
//! - 锚点只认叙事来源记忆，墙上时钟不再把锚点拉出故事线
//! - 被 supersede 的记忆确定性降权

use crate::model::{
    ConstraintRecallRequest, ConstraintRecallResult, Memory, MemoryScore, NarrativeRecallRequest, Order, Query,
    RECALL_DIMENSIONS, RecallWindow, SensoryRecallRequest, TimeStamp, WEIGHTED_DIMENSIONS,
};
use crate::store::Store;
use std::collections::HashSet;

const RECONSOLIDATION_BOOST: f32 = 0.05;

/// 被 supersede 的记忆在召回打分中的折扣 (v1.2)
pub const SUPERSEDED_DISCOUNT: f32 = 0.3;

/// 按给定顺序排列召回结果。排序键是时间，不是相关性。
fn sort_memories(memories: &mut [Memory], order: Order) {
    match order {
        Order::Chronological => memories.sort_by_key(|m| (m.time.absolute_ns, m.id)),
        Order::RecentFirst => memories.sort_by_key(|m| std::cmp::Reverse((m.time.absolute_ns, m.id))),
    }
}

// ── 第一层: 约束层召回 (Shadow-Loom: WorldModel constraints) ──
// 会话启动时自动加载。返回所有 energy_floor >= min_floor 的记忆。
// 这些记忆永不衰减，永远在 LLM 上下文里。
//
// v1.2: supersession 记忆不再计入约束层（它只是失效声明，不是世界模型），
//       并且返回截断元信息，不再静默丢弃。

pub fn recall_constraints(store: &Store, req: &ConstraintRecallRequest) -> Vec<Memory> {
    recall_constraints_with_meta(store, req).memories
}

pub fn recall_constraints_with_meta(store: &Store, req: &ConstraintRecallRequest) -> ConstraintRecallResult {
    // v1.7(D1①): 在 cache 读锁内过滤，不再先深拷贝全库
    let mut result: Vec<Memory> = store.with_cache(|cache| {
        cache
            .iter()
            .filter(|m| m.is_constraint() && !m.is_supersession() && m.energy_floor >= req.min_floor)
            .cloned()
            .collect()
    });
    let total = result.len();
    result.sort_by(|a, b| {
        b.energy_floor
            .partial_cmp(&a.energy_floor)
            .unwrap_or(std::cmp::Ordering::Equal)
            // 同分时按时间升序，保证确定性（v1.2）
            .then_with(|| (a.time.absolute_ns, a.id).cmp(&(b.time.absolute_ns, b.id)))
    });
    let truncated = total > req.top_k;
    result.truncate(req.top_k);
    ConstraintRecallResult {
        memories: result,
        total,
        top_k: req.top_k,
        truncated,
    }
}

// ── 第二层: 感官触发召回 (Proust: involuntary memory) ──
// LLM 在写作时发现当前场景出现某个感官状态 → 调用此函数。
// TaoDB 从感官索引中找出所有共享该感官的记忆 —— 不论人物、场景、时间。
// 感官是跨容器、跨时间、跨人物的索引维度。

pub fn recall_sensory(store: &Store, req: &SensoryRecallRequest) -> Vec<Memory> {
    if req.senses.is_empty() {
        return vec![];
    }
    let mut hits = store.sensory_recall(&req.senses, req.top_k, req.narrative_span_days);
    // v1.2: supersession 记录只是失效声明，不参与联想召回
    // （它继承原记忆的容器与感官锚点，否则会污染每一个带感官标签的召回）
    hits.retain(|m| !m.is_supersession());
    hits
}

// ── 第三层: 叙事时空召回 (现有多维召回的重构入口) ──
// 天/地/人/物 四维并行 → 合并去重 → 排序
// 不含约束层记忆 (约束层由 recall_constraints 单独返回)

pub fn recall_narrative(store: &Store, req: &NarrativeRecallRequest) -> RecallWindow {
    let mut containers = vec![];
    for p in &req.persons {
        containers.push(format!("人物:{}", p));
    }
    for l in &req.locations {
        containers.push(format!("场景:{}", l));
    }
    for o in &req.objects {
        containers.push(format!("物件:{}", o));
    }

    let query = Query {
        text: String::new(),
        context_time: TimeStamp::now(),
        context_space: crate::model::SpatialCoord {
            containers,
            ..Default::default()
        },
        body_state: None,
    };

    let dims = if req.dimensions.is_empty() {
        vec![]
    } else {
        req.dimensions.clone()
    };

    let mut window = recall_multidimensional(
        store,
        &query,
        req.top_k,
        req.narrative_span_days,
        0.0, // min_energy: 不召回约束层 (约束层单独调用)
        &dims,
    );

    // 过滤掉约束层记忆 (以防 energy_floor 设得低混进来了)
    // v1.2: supersession 是失效声明，不属于叙事层
    window.memories.retain(|m| !m.is_constraint() && !m.is_supersession());
    // P0-4 fix: post-filter by requested persons/locations/objects (intersection across types, union within type)
    let has_person = !req.persons.is_empty();
    let has_location = !req.locations.is_empty();
    let has_object = !req.objects.is_empty();
    if has_person || has_location || has_object {
        let person_tags: Vec<String> = req.persons.iter().map(|p| format!("人物:{}", p)).collect();
        let location_tags: Vec<String> = req.locations.iter().map(|l| format!("场景:{}", l)).collect();
        let object_tags: Vec<String> = req.objects.iter().map(|o| format!("物件:{}", o)).collect();

        window.memories.retain(|m| {
            let containers = &m.space.containers;
            let match_person = !has_person
                || person_tags
                    .iter()
                    .any(|t| containers.iter().any(|c| c.contains(t) || t.contains(c.as_str())));
            let match_location = !has_location
                || location_tags
                    .iter()
                    .any(|t| containers.iter().any(|c| c.contains(t) || t.contains(c.as_str())));
            let match_object = !has_object
                || object_tags
                    .iter()
                    .any(|t| containers.iter().any(|c| c.contains(t) || t.contains(c.as_str())));
            match_person && match_location && match_object
        });
    }
    // P0-4 fix: also apply narrative time window in post-filter
    // (recall_multidimensional "地" dimension returns all spatial matches regardless of time)
    if req.narrative_span_days > 0 {
        let anchor_ns = derive_narrative_anchor(store, &[]);
        let span_ns = req.narrative_span_days * 86400 * 1_000_000_000_i64;
        window
            .memories
            .retain(|m| (m.time.absolute_ns - anchor_ns).abs() <= span_ns);
    }
    window
}
const DEFAULT_NARRATIVE_SPAN_DAYS: i64 = 30;

// ── 旧版兼容接口 ──

pub fn recall_window(store: &Store, query: &Query, window_size: usize) -> RecallWindow {
    recall_window_with_options(store, query, window_size, DEFAULT_NARRATIVE_SPAN_DAYS, 0.0)
}

pub fn recall_window_with_days(store: &Store, query: &Query, seed_count: usize, window_days: i64) -> RecallWindow {
    recall_window_with_options(store, query, seed_count, window_days, 0.0)
}

/// 旧版单维接口（保留兼容，内部改为多维展开）
pub fn recall_window_with_options(
    store: &Store,
    query: &Query,
    seed_count: usize,
    window_days: i64,
    min_energy: f32,
) -> RecallWindow {
    recall_multidimensional(
        store,
        query,
        seed_count,
        window_days,
        min_energy,
        &[], // 激活全部维度
    )
}

// ── 多维召回核心 ──

/// 多维度时空展开
///
/// 1. 推导叙事锚点：从匹配 containers 的最新记忆中取 time_ns
/// 2. 沿各维度并行展开：
///    - 天: 叙事时间轴 ± narrative_span_days
///    - 地: 空间 containers 重叠
///    - 道: 高能永久记忆 (min_energy)
///    - 人: 身体/情感同源（同 POV + 同身体部位）
///    - 物: 物件链（同 event.with）
/// 3. 合并、去重、按多维评分排序
pub fn recall_multidimensional(
    store: &Store,
    query: &Query,
    top_k: usize,
    narrative_span_days: i64,
    min_energy: f32,
    active_dimensions: &[String],
) -> RecallWindow {
    recall_multidimensional_ordered(
        store,
        query,
        top_k,
        narrative_span_days,
        min_energy,
        active_dimensions,
        Order::Chronological,
    )
}

/// 多维度时空展开（v1.2：带返回顺序控制）
///
/// 1. 容器规范化（读路径与写路径对齐）
/// 2. 推导叙事锚点：只认叙事来源记忆，从匹配 containers 的最新者取
/// 3. 沿各维度并行展开：天 / 地 / 道 / 人 / 物
/// 4. 合并、去重、按多维评分排序取 top_k
/// 5. **按 `order` 重排**（时间序，不是相关性序），保证确定性
pub fn recall_multidimensional_ordered(
    store: &Store,
    query: &Query,
    top_k: usize,
    narrative_span_days: i64,
    min_energy: f32,
    active_dimensions: &[String],
    order: Order,
) -> RecallWindow {
    let all_dims = active_dimensions.is_empty();
    let dim = |name: &str| all_dims || active_dimensions.iter().any(|d| d == name);

    let mut recall_paths: Vec<String> = vec![];

    // ── v1.12: 维度校验 —— 未识别的维度此前完全静默 ──
    // 传一个拼错的维度名（`["foo"]`）会让所有 `dim()` 为假 → 零候选 → 空结果，
    // 调用方拿不到任何线索。这里把它显式暴露出来（见 RecallWindow.unknown_dimensions）。
    let unknown_dimensions: Vec<String> = {
        let mut u: Vec<String> = active_dimensions
            .iter()
            .filter(|d| !RECALL_DIMENSIONS.contains(&d.as_str()))
            .cloned()
            .collect();
        u.sort();
        u.dedup();
        u
    };
    if !unknown_dimensions.is_empty() {
        recall_paths.push(format!(
            "⚠ 未识别的维度: {:?} —— 合法值 {:?}；这些值不产生任何候选，且会让其余维度权重落到默认值",
            unknown_dimensions, RECALL_DIMENSIONS
        ));
    }
    // v1.12: 「物」能展开候选但没有打分分量，传了只会让其他维度降权 —— 说明一次。
    if active_dimensions.iter().any(|d| d == "物") {
        recall_paths.push(format!(
            "提示: 「物」只参与候选展开，无独立打分分量（有权重的维度 {:?}）",
            WEIGHTED_DIMENSIONS
        ));
    }

    let mut all_memories: Vec<Memory> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // ── 容器规范化（v1.2）：读路径此前不做，导致"写进去能纠正、读出来查不到" ──
    let raw_containers: Vec<String> = query.context_space.containers.clone();
    let context_containers: Vec<String> = store.resolve_containers(&raw_containers);
    if context_containers.len() != raw_containers.len() {
        recall_paths.push(format!(
            "容器规范化: {:?} → {} 个同族容器",
            raw_containers,
            context_containers.len()
        ));
    }

    // ── 锚点推导 ──
    let (anchor_ns, anchor_src) = derive_narrative_anchor_ex(store, &context_containers);
    recall_paths.push(format!(
        "anchor: {} ({}) containers={:?}",
        anchor_ns,
        anchor_src.as_str(),
        context_containers
    ));

    // ── 天: 叙事时间轴展开 ──
    if dim("天") {
        let from = anchor_ns - narrative_span_days * 86400 * 1_000_000_000_i64;
        let to = anchor_ns + narrative_span_days * 86400 * 1_000_000_000_i64;
        let time_ids = store.time_range(from, to, top_k * 3);
        recall_paths.push(format!("天: time_range [{}, {}] → {} hits", from, to, time_ids.len()));
        for id in &time_ids {
            if !seen.contains(id) {
                seen.insert(id.clone());
                if let Some(m) = store.get_by_id(id) {
                    all_memories.push(m);
                }
            }
        }
    }

    // ── 地: 空间 containers 重叠 ──
    if dim("地") && !context_containers.is_empty() {
        let mut spatial: Vec<Memory> = store.with_cache(|cache| {
            cache
                .iter()
                .filter(|m| m.space.containers.iter().any(|c| context_containers.contains(c)))
                .cloned()
                .collect()
        });
        recall_paths.push(format!("地: container_overlap → {} hits", spatial.len()));
        for m in spatial.drain(..) {
            if !seen.contains(&m.id.to_string()) {
                seen.insert(m.id.to_string());
                all_memories.push(m);
            }
        }
    }

    // ── 道: 高能永久记忆 ──
    if dim("道") && min_energy > 0.0 {
        let high_energy = store.energy_range(min_energy, top_k * 2);
        recall_paths.push(format!("道: energy > {} → {} hits", min_energy, high_energy.len()));
        for m in high_energy {
            if !seen.contains(&m.id.to_string()) {
                seen.insert(m.id.to_string());
                all_memories.push(m);
            }
        }
    }

    // ── 人: 身体/情感同源（同 containers 中含 "人物:" 前缀的） ──
    if dim("人") && !context_containers.is_empty() {
        let pov_tags: Vec<&str> = context_containers
            .iter()
            .filter(|c| c.starts_with("人物:") || c.starts_with("关系:"))
            .map(|s| s.as_str())
            .collect();
        if !pov_tags.is_empty() {
            let mut body_memories: Vec<Memory> = store.with_cache(|cache| {
                cache
                    .iter()
                    .filter(|m| {
                        m.space.containers.iter().any(|c| pov_tags.contains(&c.as_str()))
                            && (!m.bodies.is_empty() || !m.emotion.is_empty())
                    })
                    .cloned()
                    .collect()
            });
            recall_paths.push(format!(
                "人: pov_tags={:?}, has_body/emotion → {} hits",
                pov_tags,
                body_memories.len()
            ));
            for m in body_memories.drain(..) {
                if !seen.contains(&m.id.to_string()) {
                    seen.insert(m.id.to_string());
                    all_memories.push(m);
                }
            }
        }
    }

    // ── 物: 物件链（同 event.with + containers 中包含 "物件:"） ──
    if dim("物") && !context_containers.is_empty() {
        let object_tags: Vec<&str> = context_containers
            .iter()
            .filter(|c| c.starts_with("物件:"))
            .map(|s| s.as_str())
            .collect();
        if !object_tags.is_empty() {
            let mut object_memories: Vec<Memory> = store.with_cache(|cache| {
                cache
                    .iter()
                    .filter(|m| {
                        m.events.iter().any(|ev| {
                            ev.with
                                .as_ref()
                                .is_some_and(|w| object_tags.iter().any(|t| t.contains(w.as_str()) || w.contains(t)))
                        }) || m.space.containers.iter().any(|c| object_tags.contains(&c.as_str()))
                    })
                    .cloned()
                    .collect()
            });
            recall_paths.push(format!(
                "物: object_tags={:?} → {} hits",
                object_tags,
                object_memories.len()
            ));
            for m in object_memories.drain(..) {
                if !seen.contains(&m.id.to_string()) {
                    seen.insert(m.id.to_string());
                    all_memories.push(m);
                }
            }
        }
    }

    if all_memories.is_empty() {
        recall_paths.push("result: empty".into());
        return RecallWindow {
            memories: vec![],
            time_range: None,
            space_scope: Some(context_containers),
            field_density: 0.0,
            emergent_associations: vec![],
            recall_paths,
            scoring_breakdown: vec![],
            unknown_dimensions,
        };
    }

    // ── 多维评分排序 ──
    let context_set: HashSet<String> = context_containers.into_iter().collect();

    // 五维权重：dimensions 激活影响权重分配
    let w_time: f32 = if dim("天") { 3.0 } else { 1.0 }; // 天: 时间距离权重
    let w_space: f32 = if dim("地") { 2.0 } else { 0.5 }; // 地: 空间重合权重
    let w_energy: f32 = if dim("道") { 2.0 } else { 1.0 }; // 道: 能量权重
    let w_body: f32 = if dim("人") { 2.0 } else { 0.5 }; // 人: 身体/情感权重
    let w_text: f32 = 0.5; // query 文本匹配权重

    // query 分词（轻量 token 匹配，不做语义搜索）
    let query_tokens: HashSet<String> = query
        .text
        .split(|c: char| c.is_whitespace() || c == '，' || c == '。' || c == '、')
        .filter(|t| t.len() >= 2)
        .map(|t| t.to_lowercase())
        .collect();

    // v1.2: 失效指向表 —— 被 supersede 的记忆确定性降权，不再"让 LLM 自己判断"
    let superseded = store.superseded_map();

    let mut scored: Vec<(&Memory, f32, MemoryScore)> = all_memories
        .iter()
        .map(|m| {
            let mut score = 0.0_f32;

            // 天: 叙事时间距离
            let dt = (m.time.absolute_ns - anchor_ns).abs() as f64;
            let narrative_proximity = 1.0 / (1.0 + dt / (86400.0 * 1e9));
            let time_score = narrative_proximity as f32 * w_time;
            score += time_score;

            // 地: 空间 containers 重合
            let overlap = m.space.containers.iter().filter(|c| context_set.contains(*c)).count();
            let space_score = overlap as f32 * w_space;
            score += space_score;

            // 道: 能量
            // v1.4: 用会话内有效能量（含尚未持久化的召回加成）
            let eff_energy = store.effective_energy(&m.id.to_string(), m.potential_energy);
            let energy_score = eff_energy * w_energy;
            score += energy_score;

            // 人: 身体/情感丰富度
            let mut body_emotion_score = 0.0_f32;
            if !m.bodies.is_empty() {
                body_emotion_score += w_body;
            }
            if !m.emotion.is_empty() {
                body_emotion_score += w_body * 0.5;
            }
            score += body_emotion_score;

            // query 文本匹配（轻量 token overlap）
            let memory_text: String = m.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join(" ");
            let text_tokens: HashSet<String> = memory_text
                .split(|c: char| c.is_whitespace() || c == '，' || c == '。')
                .filter(|t| t.len() >= 2)
                .map(|t| t.to_lowercase())
                .collect();
            let token_overlap = query_tokens.intersection(&text_tokens).count();
            let text_score = if !query_tokens.is_empty() {
                token_overlap as f32 / query_tokens.len() as f32 * w_text
            } else {
                0.0
            };
            score += text_score;

            // v1.2: 被 supersede 的记忆确定性降权
            let superseded_note = superseded.get(&m.id.to_string()).map(|sid| {
                score *= SUPERSEDED_DISCOUNT;
                format!("已被 {} 取代(×{})", &sid[..sid.len().min(8)], SUPERSEDED_DISCOUNT)
            });

            // why: LLM 可读的召回原因
            let mut reasons: Vec<String> = Vec::new();
            if let Some(note) = superseded_note {
                reasons.push(note);
            }
            if time_score > 0.5 {
                reasons.push(format!("时间距离近(分:{:.1})", time_score));
            }
            if space_score > 0.0 {
                reasons.push(format!("空间重合{}个容器", overlap));
            }
            if energy_score > 0.1 {
                reasons.push(format!("能量较高({:.2})", eff_energy));
            }
            if body_emotion_score > 0.0 {
                reasons.push("含身体/情感标记".into());
            }
            if text_score > 0.0 {
                reasons.push(format!("文本匹配{}个词", token_overlap));
            }
            let why = if reasons.is_empty() {
                "无特别匹配".into()
            } else {
                reasons.join("; ")
            };

            let breakdown = MemoryScore {
                memory_id: m.id.to_string(),
                total_score: 0.0, // 后续填入
                narrative_proximity: time_score,
                container_overlap: space_score,
                energy_score,
                body_emotion_bonus: body_emotion_score,
                text_match_score: text_score,
                why,
            };

            (m, score, breakdown)
        })
        .collect();

    scored.sort_by(|(_, a, _), (_, b, _)| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let top: Vec<(&Memory, &MemoryScore)> = scored.iter().take(top_k).map(|(m, _, s)| (*m, s)).collect();

    let seed_ids: HashSet<String> = top.iter().map(|(m, _)| m.id.to_string()).collect();
    let mut window: Vec<Memory> = if dim("天") {
        store.window_memories(&seed_ids, narrative_span_days, top_k * 2)
    } else {
        top.iter().map(|(m, _)| (*m).clone()).collect()
    };

    // ── 双模式：当同时指定叙事窗口和高能阈值时，分路标注 ──
    let has_time_window = dim("天") && narrative_span_days < 3650;
    let has_energy_filter = dim("道") && min_energy > 0.0;
    let dual_mode = has_time_window && has_energy_filter;

    if dual_mode {
        recall_paths.push(format!(
            "双模式召回: 时间窗±{}天 + 能量>{:.1}",
            narrative_span_days, min_energy
        ));
    }

    // 合并高能记忆（不在窗口中的）
    if dim("道") && min_energy > 0.0 {
        let window_ids: HashSet<String> = window.iter().map(|m| m.id.to_string()).collect();
        for m in store.energy_range(min_energy, top_k) {
            if !window_ids.contains(&m.id.to_string()) {
                if dual_mode {
                    recall_paths.push(format!(
                        "  + 高能补充: {} (energy={:.2}, containers={:?})",
                        m.events
                            .first()
                            .map(|e| e.what.chars().take(40).collect::<String>())
                            .unwrap_or_default(),
                        store.effective_energy(&m.id.to_string(), m.potential_energy),
                        m.space.containers
                    ));
                }
                window.push(m);
                if window.len() >= top_k {
                    break;
                }
            }
        }
    }

    // 去重
    let mut dedup = HashSet::new();
    window.retain(|m| dedup.insert(m.id.to_string()));

    // 能量过滤
    if dim("道") && min_energy > 0.0 {
        window.retain(|m| store.effective_energy(&m.id.to_string(), m.potential_energy) > min_energy);
    }

    // top_k 硬限制
    if window.len() > top_k {
        window.truncate(top_k);
    }

    // 重新巩固
    let recalled_ids: Vec<String> = window.iter().map(|m| m.id.to_string()).collect();
    store.boost_energy(&recalled_ids, RECONSOLIDATION_BOOST);

    // 从 cache 重读 boosted values（v1.2：按时间序重建，不再用 HashSet 迭代序）
    let mut id_set: Vec<String> = recalled_ids;
    id_set.sort();
    id_set.dedup();
    window = id_set.iter().filter_map(|id| store.get_cached(id)).collect();
    sort_memories(&mut window, order);
    recall_paths.push(format!("order: {} (按叙事时间，非相关性)", order.as_str()));

    // ── 构建评分明细 ──
    let window_ids: HashSet<String> = window.iter().map(|m| m.id.to_string()).collect();
    let mut scoring_breakdown: Vec<MemoryScore> = scored
        .iter()
        .filter(|(m, _, _)| window_ids.contains(&m.id.to_string()))
        .map(|(m, _, s)| {
            let mut s = s.clone();
            s.total_score = scored
                .iter()
                .find(|(sm, _, _)| sm.id == m.id)
                .map(|(_, score, _)| *score)
                .unwrap_or(0.0);
            s
        })
        .collect();
    // 补充直接来自 energy_range 的高能记忆（未在 scored 中）
    for m in &window {
        if !scoring_breakdown.iter().any(|s| s.memory_id == m.id.to_string()) {
            scoring_breakdown.push(MemoryScore {
                memory_id: m.id.to_string(),
                total_score: store.effective_energy(&m.id.to_string(), m.potential_energy),
                narrative_proximity: 0.0,
                container_overlap: 0.0,
                energy_score: store.effective_energy(&m.id.to_string(), m.potential_energy),
                body_emotion_bonus: 0.0,
                text_match_score: 0.0,
                why: format!(
                    "高能记忆补充(energy={:.2})",
                    store.effective_energy(&m.id.to_string(), m.potential_energy)
                ),
            });
        }
    }

    if window.is_empty() {
        recall_paths.push("result: empty after window expansion".into());
        let mut scope: Vec<String> = context_set.into_iter().collect();
        scope.sort(); // v1.2: 确定性
        return RecallWindow {
            memories: vec![],
            time_range: None,
            space_scope: Some(scope),
            field_density: 0.0,
            emergent_associations: vec![],
            recall_paths,
            scoring_breakdown: vec![],
            unknown_dimensions,
        };
    }

    let time_range = if window.len() > 1 {
        let mut times: Vec<i64> = window.iter().map(|m| m.time.absolute_ns).collect();
        times.sort();
        Some((
            TimeStamp {
                absolute_ns: times[0],
                ..Default::default()
            },
            TimeStamp {
                absolute_ns: *times.last().unwrap(),
                ..Default::default()
            },
        ))
    } else {
        None
    };
    let mut space_scope: Vec<String> = window
        .iter()
        .flat_map(|m| m.space.containers.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    space_scope.sort(); // v1.2: 确定性

    recall_paths.push(format!("result: {} memories", window.len()));

    // v1.2: 失效标注由调用方从 `Store::superseded_map()` 取（见 MemoryScore.why）
    let _ = &superseded;

    RecallWindow {
        memories: window,
        time_range,
        space_scope: Some(space_scope),
        field_density: 1.0,
        emergent_associations: vec![],
        recall_paths,
        scoring_breakdown,
        unknown_dimensions,
    }
}

// ── 锚点推导 ──

/// 锚点来源（v1.2：让推导过程对 LLM 可见）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorSource {
    /// 从匹配 containers 的叙事记忆推导
    ContainerMatch,
    /// 无匹配，退回到全部叙事记忆的最晚时间
    NarrativeGlobal,
    /// 库内没有可用的叙事记忆，退回墙上时钟（应显式告知调用方）
    WallClockFallback,
}

impl AnchorSource {
    pub fn as_str(self) -> &'static str {
        match self {
            AnchorSource::ContainerMatch => "叙事锚点·容器匹配",
            AnchorSource::NarrativeGlobal => "叙事锚点·全库最晚（无容器匹配）",
            AnchorSource::WallClockFallback => "⚠ 墙上时钟退回（库内无叙事记忆）",
        }
    }
}

/// 从匹配 containers 的最新**叙事**记忆推导锚点时间，并报告来源。
///
/// v1.2 起只考虑 `Memory::anchors_narrative_time()` 为真的记忆 —— 墙上时钟来源、
/// supersession 声明、以及无叙事位置标记的约束层记忆都不再参与，避免把锚点
/// 拉到故事时间线之外（v1.1 实测：某个 POV 的锚点被拉到第 1001 回）。
///
/// 优先级:
/// 1. 匹配 containers 的叙事记忆中 absolute_ns 最大者
/// 2. 无匹配 → 全部叙事记忆中最晚者
/// 3. 库内没有叙事记忆 → 墙上时钟，并标记 [`AnchorSource::WallClockFallback`]
pub fn derive_narrative_anchor_ex(store: &Store, containers: &[String]) -> (i64, AnchorSource) {
    // v1.7(D1①): 整个扫描放进 cache 读锁内完成，不再 `all()` 深拷贝全库。
    // （v1.6 已删除此处一层 O(N^2) 空转查找，见 `anchor_equivalence.rs` 的回归锁。）
    store.with_cache(|cache| {
        let candidates: Vec<&Memory> = cache.iter().filter(|m| m.anchors_narrative_time()).collect();

        if !containers.is_empty() {
            let matched = candidates
                .iter()
                .filter(|m| m.space.containers.iter().any(|c| containers.contains(c)))
                .map(|m| m.time.absolute_ns)
                .max();
            if let Some(ns) = matched {
                return (ns, AnchorSource::ContainerMatch);
            }
        }

        if let Some(ns) = candidates.iter().map(|m| m.time.absolute_ns).max() {
            return (ns, AnchorSource::NarrativeGlobal);
        }

        (
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0),
            AnchorSource::WallClockFallback,
        )
    })
}

/// 兼容包装：只要锚点值。
pub fn derive_narrative_anchor(store: &Store, containers: &[String]) -> i64 {
    derive_narrative_anchor_ex(store, containers).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use tempdir::TempDir;

    fn setup_store() -> (Store, TempDir) {
        let dir = TempDir::new("taodb-recall-test").unwrap();
        let store = Store::open(dir.path()).unwrap();
        (store, dir)
    }

    fn make_memory(_id: &str, time_ns: i64, containers: Vec<&str>, text: &str) -> Memory {
        let mut mem = Memory::from_text(text);
        mem.time.absolute_ns = time_ns;
        mem.time.era = "卷二_稷下之崩".into();
        mem.space.containers = containers.into_iter().map(|s| s.to_string()).collect();
        // Use a fixed ULID by embedding it in text; simpler: just use put which assigns real ULID
        mem
    }

    #[test]
    fn anchor_derives_from_latest_matching_memory() {
        let (store, _dir) = setup_store();
        let m1 = make_memory("a", 1701302400000000000, vec!["人物:桑安歌"], "ch141");
        let m2 = make_memory("b", 1701648000000000000, vec!["人物:桑安歌"], "ch146");
        store.put(&m1).unwrap();
        store.put(&m2).unwrap();

        let anchor = derive_narrative_anchor(&store, &["人物:桑安歌".into()]);
        assert_eq!(anchor, 1701648000000000000); // ch146, latest narrative
    }

    #[test]
    fn anchor_falls_back_to_global_max_when_no_match() {
        let (store, _dir) = setup_store();
        let m1 = make_memory("a", 1701302400000000000, vec!["人物:柏正则"], "ch132");
        store.put(&m1).unwrap();

        let anchor = derive_narrative_anchor(&store, &["人物:桑安歌".into()]);
        assert_eq!(anchor, 1701302400000000000); // fallback to global max
    }

    #[test]
    fn multidimensional_recall_finds_by_container() {
        let (store, _dir) = setup_store();
        let m1 = make_memory("a", 1701302400000000000, vec!["人物:桑安歌", "场景:邯郸酒肆"], "ch141");
        let m2 = make_memory("b", 1701388800000000000, vec!["人物:桑安歌", "人物:葵儿"], "ch143");
        let m3 = make_memory("c", 1701648000000000000, vec!["人物:柏正则", "场景:骊山"], "ch146-bz");
        store.put(&m1).unwrap();
        store.put(&m2).unwrap();
        store.put(&m3).unwrap();

        let query = Query {
            text: "桑安歌在酒肆".into(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord {
                containers: vec!["人物:桑安歌".into()],
                ..Default::default()
            },
            body_state: None,
        };

        // 仅激活"地"维度：只按容器过滤，不走时间展开
        let window = recall_multidimensional(&store, &query, 10, 3650, 0.0, &["地".into()]);
        assert_eq!(window.memories.len(), 2); // ch141 + ch143, not ch146-bz

        // 天地合并：时间窗口会包括全部3条（都在 30 天叙事窗口内）
        let window_all = recall_multidimensional(&store, &query, 10, 3650, 0.0, &["天".into(), "地".into()]);
        assert_eq!(window_all.memories.len(), 3); // union of time window (all 3) + container match (2)
    }

    #[test]
    fn empty_containers_recalls_all_in_time_window() {
        let (store, _dir) = setup_store();
        let m1 = make_memory("a", 1701302400000000000, vec!["人物:桑安歌"], "ch141");
        let m2 = make_memory("b", 1701648000000000000, vec!["人物:柏正则"], "ch146");
        store.put(&m1).unwrap();
        store.put(&m2).unwrap();

        let query = Query {
            text: "any".into(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord::default(),
            body_state: None,
        };

        let window = recall_multidimensional(&store, &query, 10, 3650, 0.0, &[]);
        assert!(window.memories.len() >= 2);
    }
}
