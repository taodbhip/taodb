//! 召回 — 多维度时空展开（v1.21 B-lite）
//!
//! 五维检索（天/地/道/人/物），统一内核：
//! - 锚点只认叙事来源记忆；支持显式 context_time 锚点
//! - 时间窗（narrative_span_days）为 0 表示不限；>0 时对所有候选生效
//! - 先过滤（失效/约束/章节/能量/时间窗）再评分取 top_k，最后按 order 排序
//! - 权重固定：天 3.0 / 地 2.0 / 道 2.0 / 人 2.0 / 词法 0.5；dimensions 只控制候选展开
//! - 词法：CJK bigram + ASCII 词/数字 token（确定性辅助特征，不是语义搜索）
//! - 默认排除 supersession 记录与被取代目标；include_superseded=true 返回历史

use crate::model::{
    BodyState, ConstraintRecallRequest, ConstraintRecallResult, Memory, MemoryScore, NarrativeRecallRequest, Order,
    Query, RECALL_DIMENSIONS, RecallWindow, SensoryRecallRequest, TimeStamp, WEIGHTED_DIMENSIONS,
};
use crate::store::{Store, narrative_span_ns};
use std::collections::HashSet;

const RECONSOLIDATION_BOOST: f32 = 0.05;

/// 被 supersede 的记忆在历史视图中的折扣（v1.21：仅 include_superseded=true 时出现）
pub const SUPERSEDED_DISCOUNT: f32 = 0.3;

/// 固定权重（v1.21：dimensions 只控制候选展开，不再改变权重）
const WEIGHT_TIME: f32 = 3.0;
const WEIGHT_SPACE: f32 = 2.0;
const WEIGHT_ENERGY: f32 = 2.0;
const WEIGHT_BODY: f32 = 2.0;
const WEIGHT_TEXT: f32 = 0.5;

const DEFAULT_NARRATIVE_SPAN_DAYS: i64 = 30;

// ── 词法（确定性、无外部依赖）──

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

/// 轻量词法 token：
///
/// - 连续 CJK 字符 → bigram（单字 → 该字本身）
/// - 连续 ASCII 字母/数字/下划线 → 小写词（长度 >= 2；纯数字保留）
///
/// 输出排序去重，保证确定性。
pub fn tokenize_text(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if is_cjk(c) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let run = &chars[start..i];
            if run.len() == 1 {
                tokens.push(run[0].to_string());
            } else {
                for w in run.windows(2) {
                    tokens.push(w.iter().collect());
                }
            }
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let t: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
            if t.chars().count() >= 2 || t.chars().all(|ch| ch.is_ascii_digit()) {
                tokens.push(t);
            }
        } else {
            i += 1;
        }
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

/// 查询与记忆文本的确定性词法匹配：返回 (命中 token 数, 命中率 0..=1)。
/// 单字 CJK 查询回退为子串包含判断。
pub fn lexical_overlap(query_text: &str, memory_text: &str) -> (usize, f32) {
    let q = tokenize_text(query_text);
    if q.is_empty() {
        return (0, 0.0);
    }
    let m = tokenize_text(memory_text);
    let m_set: HashSet<&str> = m.iter().map(String::as_str).collect();
    let mut matched = 0usize;
    for t in &q {
        let mut hit = m_set.contains(t.as_str());
        if !hit && t.chars().count() == 1 && t.chars().all(is_cjk) {
            hit = memory_text.contains(t.as_str());
        }
        if hit {
            matched += 1;
        }
    }
    (matched, matched as f32 / q.len() as f32)
}

// ── 时间与锚点辅助 ──

fn clamp_i128_to_i64(v: i128) -> i64 {
    v.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

/// days <= 0 → None（不限）；否则返回 [anchor - span, anchor + span]（溢出安全）。
fn time_window(anchor_ns: i64, days: i64) -> Option<(i64, i64)> {
    if days <= 0 {
        return None;
    }
    let span = narrative_span_ns(days);
    let a = anchor_ns as i128;
    Some((clamp_i128_to_i64(a - span), clamp_i128_to_i64(a + span)))
}

/// 锚点章节号：匹配 containers 的最新叙事记忆上可解析出的 第N回。
fn anchor_chapter(store: &Store, context_containers: &[String]) -> Option<i64> {
    store.with_cache(|cache| {
        let mut best: Option<(i64, i64)> = None;
        for m in cache {
            if !m.anchors_narrative_time() {
                continue;
            }
            let Some(ch) = m.chapter_number() else { continue };
            if !context_containers.is_empty()
                && !m
                    .space
                    .containers
                    .iter()
                    .any(|c| context_containers.iter().any(|t| t == c))
            {
                continue;
            }
            if best.is_none_or(|(t, _)| m.time.absolute_ns >= t) {
                best = Some((m.time.absolute_ns, ch));
            }
        }
        best.map(|(_, ch)| ch)
    })
}

fn body_query_matches(m: &Memory, qb: &BodyState) -> bool {
    let q_sens: HashSet<&String> = qb.sensations.iter().collect();
    if !q_sens.is_empty() {
        for b in &m.bodies {
            if b.sensations.iter().any(|s| q_sens.contains(s)) {
                return true;
            }
        }
    }
    if let Some(p) = &qb.posture
        && m.bodies.iter().any(|b| b.posture.as_deref() == Some(p.as_str()))
    {
        return true;
    }
    false
}

// ── 统一召回内核 ──

struct RecallOpts<'a> {
    top_k: usize,
    narrative_span_days: i64,
    min_energy: f32,
    active_dimensions: &'a [String],
    order: Order,
    anchor_override_ns: Option<i64>,
    include_superseded: bool,
    narrative_only: bool,
    chapter_span: usize,
    /// 每组是一个容器类型（人物/场景/物件）的全部可接受容器名；组间 AND、组内 OR。
    exact_container_filters: &'a [Vec<String>],
}

fn add_candidate(all: &mut Vec<Memory>, seen: &mut HashSet<String>, m: Memory) {
    let id = m.id.to_string();
    if seen.insert(id) {
        all.push(m);
    }
}

fn body_score(m: &Memory, body_state: Option<&BodyState>) -> f32 {
    match body_state {
        Some(qb) => {
            let q_sens: HashSet<&String> = qb.sensations.iter().collect();
            let mut score = 0.0f32;
            if !q_sens.is_empty() {
                let mut matched = 0usize;
                for b in &m.bodies {
                    if b.sensations.iter().any(|s| q_sens.contains(s)) {
                        matched += 1;
                    }
                }
                let _ = matched;
                for s in &q_sens {
                    if m.bodies.iter().any(|b| b.sensations.iter().any(|x| x == *s)) {
                        score += WEIGHT_BODY / q_sens.len() as f32;
                    }
                }
            }
            if let Some(p) = &qb.posture
                && m.bodies.iter().any(|b| b.posture.as_deref() == Some(p.as_str()))
            {
                score += WEIGHT_BODY * 0.5;
            }
            score
        }
        None => {
            // 无 query 身体状态：仅保留轻量结构信号（旧行为，作为辅助特征）
            let mut score = 0.0f32;
            if !m.bodies.is_empty() {
                score += WEIGHT_BODY;
            }
            if !m.emotion.is_empty() {
                score += WEIGHT_BODY * 0.5;
            }
            score
        }
    }
}

fn recall_core(
    store: &Store,
    query_text: &str,
    raw_containers: &[String],
    body_state: Option<&BodyState>,
    opts: &RecallOpts,
) -> RecallWindow {
    let top_k = opts.top_k;
    let narrative_span_days = opts.narrative_span_days;
    let all_dims = opts.active_dimensions.is_empty();
    let dim = |name: &str| all_dims || opts.active_dimensions.iter().any(|d| d == name);

    let mut recall_paths: Vec<String> = vec![];

    // ── 维度校验（未识别维度必须可见）──
    let mut unknown_dimensions: Vec<String> = opts
        .active_dimensions
        .iter()
        .filter(|d| !RECALL_DIMENSIONS.contains(&d.as_str()))
        .cloned()
        .collect();
    unknown_dimensions.sort();
    unknown_dimensions.dedup();
    if !unknown_dimensions.is_empty() {
        recall_paths.push(format!(
            "⚠ 未识别的维度: {:?} —— 合法值 {:?}；这些值不产生任何候选（权重固定，不随 dimensions 变化）",
            unknown_dimensions, RECALL_DIMENSIONS
        ));
    }
    if opts.active_dimensions.iter().any(|d| d == "物") {
        recall_paths.push(format!(
            "提示: 「物」只参与候选展开，无独立打分分量（有权重的维度 {:?}）",
            WEIGHTED_DIMENSIONS
        ));
    }

    // ── 容器规范化（读路径与写路径对齐）──
    let raw_containers_vec: Vec<String> = raw_containers.to_vec();
    let context_containers: Vec<String> = store.resolve_containers(&raw_containers_vec);
    if context_containers.len() != raw_containers_vec.len() {
        recall_paths.push(format!(
            "容器规范化: {:?} → {} 个同族容器",
            raw_containers_vec,
            context_containers.len()
        ));
    }
    let context_set: HashSet<String> = context_containers.iter().cloned().collect();

    // ── 锚点推导 ──
    let (anchor_ns, anchor_src) = match opts.anchor_override_ns {
        Some(ns) => (ns, AnchorSource::ExplicitContext),
        None => derive_narrative_anchor_ex(store, &context_containers),
    };
    recall_paths.push(format!(
        "anchor: {} ({}) containers={:?}",
        anchor_ns,
        anchor_src.as_str(),
        context_containers
    ));

    let superseded = store.superseded_map();

    // ── 候选展开（只影响候选集合；权重固定）──
    let mut all_memories: Vec<Memory> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 天: 时间窗（0=不限 → 全部）
    if dim("天") {
        if narrative_span_days <= 0 {
            let count = store.with_cache(|cache| {
                for m in cache {
                    add_candidate(&mut all_memories, &mut seen, m.clone());
                }
                all_memories.len()
            });
            recall_paths.push(format!("天: narrative_span_days=0（不限）→ {} hits", count));
        } else if let Some((from, to)) = time_window(anchor_ns, narrative_span_days) {
            let time_ids = store.time_range(from, to, usize::MAX);
            let n = time_ids.len();
            for id in time_ids {
                if seen.insert(id.clone())
                    && let Some(m) = store.get_by_id(&id)
                {
                    all_memories.push(m);
                }
            }
            recall_paths.push(format!("天: time_range [{}, {}] → {} hits", from, to, n));
        }
    }

    // 地: containers 重叠
    if dim("地") && !context_containers.is_empty() {
        let hits = store.with_cache(|cache| {
            let mut hits = 0usize;
            for m in cache {
                if m.space.containers.iter().any(|c| context_set.contains(c)) {
                    add_candidate(&mut all_memories, &mut seen, m.clone());
                    hits += 1;
                }
            }
            hits
        });
        recall_paths.push(format!("地: container_overlap → {} hits", hits));
    }

    // 道: 高能候选（min_energy > 0 时展开；权重固定，能量始终参与打分）
    if dim("道") && opts.min_energy > 0.0 {
        let high_energy = store.energy_range(opts.min_energy, top_k.saturating_mul(2).max(16));
        let n = high_energy.len();
        for m in high_energy {
            add_candidate(&mut all_memories, &mut seen, m);
        }
        recall_paths.push(format!("道: energy > {} → {} hits", opts.min_energy, n));
    }

    // 人: POV / query body 身体状态
    if dim("人") {
        let pov_tags: Vec<&str> = context_containers
            .iter()
            .filter(|c| c.starts_with("人物:") || c.starts_with("关系:"))
            .map(|s| s.as_str())
            .collect();
        if !pov_tags.is_empty() || body_state.is_some() {
            let hits = store.with_cache(|cache| {
                let mut hits = 0usize;
                for m in cache {
                    let pov_hit = m.space.containers.iter().any(|c| pov_tags.contains(&c.as_str()));
                    let body_hit = body_state.is_some_and(|qb| body_query_matches(m, qb));
                    let structural = !m.bodies.is_empty() || !m.emotion.is_empty();
                    if (pov_hit && structural) || body_hit {
                        add_candidate(&mut all_memories, &mut seen, m.clone());
                        hits += 1;
                    }
                }
                hits
            });
            recall_paths.push(format!(
                "人: pov_tags={:?}, query_body={} → {} hits",
                pov_tags,
                body_state.is_some(),
                hits
            ));
        }
    }

    // 物: 物件链
    if dim("物") && !context_containers.is_empty() {
        let object_tags: Vec<&str> = context_containers
            .iter()
            .filter(|c| c.starts_with("物件:"))
            .map(|s| s.as_str())
            .collect();
        if !object_tags.is_empty() {
            let hits = store.with_cache(|cache| {
                let mut hits = 0usize;
                for m in cache {
                    let hit = m.events.iter().any(|ev| {
                        ev.with
                            .as_ref()
                            .is_some_and(|w| object_tags.iter().any(|t| t.contains(w.as_str()) || w.contains(t)))
                    }) || m.space.containers.iter().any(|c| object_tags.contains(&c.as_str()));
                    if hit {
                        add_candidate(&mut all_memories, &mut seen, m.clone());
                        hits += 1;
                    }
                }
                hits
            });
            recall_paths.push(format!("物: object_tags={:?} → {} hits", object_tags, hits));
        }
    }

    // ── 过滤（先过滤，后评分/top_k）──
    let total_candidates = all_memories.len();

    // 失效过滤
    if !opts.include_superseded {
        let before = all_memories.len();
        all_memories.retain(|m| {
            if m.is_supersession() {
                return false;
            }
            !superseded.contains_key(&m.id.to_string())
        });
        if all_memories.len() != before {
            recall_paths.push(format!(
                "失效过滤: {} → {}（默认排除 supersession 与被取代目标；include_superseded=false）",
                before,
                all_memories.len()
            ));
        }
    } else {
        recall_paths.push("失效过滤: include_superseded=true（历史视图，目标按 ×0.3 折扣）".into());
    }

    // v2.0: 只返回 active / superseded（archived、tombstoned、inbox、derived、retracted 等需走 v2 pipeline/get）
    {
        let before = all_memories.len();
        all_memories.retain(|m| match store.meta(&m.id.to_string()) {
            Some(meta) => {
                !meta.is_derived() && meta.kind != "capture" && matches!(meta.status.as_str(), "active" | "superseded")
            }
            None => true,
        });
        if all_memories.len() != before {
            recall_paths.push(format!(
                "状态过滤: 排除非 active/历史记录 {} 条",
                before - all_memories.len()
            ));
        }
    }

    // 叙事层：排除约束
    if opts.narrative_only {
        let before = all_memories.len();
        all_memories.retain(|m| !m.is_constraint());
        if all_memories.len() != before {
            recall_paths.push(format!("叙事层过滤: 排除约束 {} 条", before - all_memories.len()));
        }
    }

    // 精确容器过滤（persons / locations / objects；组间 AND、组内 OR）
    if !opts.exact_container_filters.is_empty() {
        let before = all_memories.len();
        all_memories.retain(|m| {
            opts.exact_container_filters
                .iter()
                .all(|tags| tags.iter().any(|t| m.space.containers.iter().any(|c| c == t)))
        });
        recall_paths.push(format!("精确容器过滤: {} → {}", before, all_memories.len()));
    }

    // 能量过滤（min_energy > 0 时生效）
    if opts.min_energy > 0.0 {
        let before = all_memories.len();
        all_memories.retain(|m| store.effective_energy(&m.id.to_string(), m.potential_energy) > opts.min_energy);
        recall_paths.push(format!(
            "能量过滤: > {} → 保留 {}/{}",
            opts.min_energy,
            all_memories.len(),
            before
        ));
    }

    // 时间窗过滤（对所有候选生效，而不仅是 天 维候选）
    if narrative_span_days > 0 {
        if let Some((from, to)) = time_window(anchor_ns, narrative_span_days) {
            let before = all_memories.len();
            all_memories.retain(|m| m.time.absolute_ns >= from && m.time.absolute_ns <= to);
            recall_paths.push(format!(
                "时间窗过滤: anchor±{}天 → 保留 {}/{}",
                narrative_span_days,
                all_memories.len(),
                before
            ));
        }
    } else {
        recall_paths.push("时间窗: narrative_span_days=0（不限）".into());
    }

    // 章节窗过滤（仅叙事召回；chapter_span>0）
    if opts.chapter_span > 0 && opts.narrative_only {
        match anchor_chapter(store, &context_containers) {
            Some(ac) => {
                let before = all_memories.len();
                let span = opts.chapter_span as i64;
                all_memories.retain(|m| m.chapter_number().is_some_and(|ch| (ch - ac).abs() <= span));
                recall_paths.push(format!(
                    "章节窗: anchor_chapter=第{}回 ±{}回 → 保留 {}/{}",
                    ac,
                    opts.chapter_span,
                    all_memories.len(),
                    before
                ));
            }
            None => {
                recall_paths.push(format!(
                    "章节窗: 未找到章节锚点（无可解析 第N回 的匹配叙事记忆），chapter_span={} 未生效",
                    opts.chapter_span
                ));
            }
        }
    }

    let space_scope_sorted = {
        let mut s: Vec<String> = context_containers.clone();
        s.sort();
        s.dedup();
        s
    };

    if all_memories.is_empty() || top_k == 0 {
        recall_paths.push(format!(
            "result: empty (candidates={}, after_filters={}, top_k={})",
            total_candidates,
            all_memories.len(),
            top_k
        ));
        return RecallWindow {
            memories: vec![],
            time_range: None,
            space_scope: Some(space_scope_sorted),
            field_density: 0.0,
            emergent_associations: vec![],
            recall_paths,
            scoring_breakdown: vec![],
            unknown_dimensions,
            anchor_ns,
            anchor_source: anchor_src.as_str().to_string(),
        };
    }

    // ── 评分（固定权重）──
    let mut scored: Vec<(Memory, f32, MemoryScore)> = all_memories
        .into_iter()
        .map(|m| {
            let id = m.id.to_string();

            // 天: 时间距离（1 日尺度）
            let dt = (m.time.absolute_ns as i128 - anchor_ns as i128).abs() as f64;
            let narrative_proximity = 1.0 / (1.0 + dt / (86400.0 * 1e9));
            let time_score = narrative_proximity as f32 * WEIGHT_TIME;

            // 地: 容器重合
            let overlap = m.space.containers.iter().filter(|c| context_set.contains(*c)).count();
            let space_score = overlap as f32 * WEIGHT_SPACE;

            // 道: 有效能量
            let eff_energy = store.effective_energy(&id, m.potential_energy);
            let energy_score = eff_energy * WEIGHT_ENERGY;

            // 人: 身体/情感（query-aware 或结构信号）
            let body_emotion_score = body_score(&m, body_state);

            // 物/文本: CJK bigram + ASCII token overlap
            let memory_text: String = m.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join(" ");
            let (matched_tokens, ratio) = lexical_overlap(query_text, &memory_text);
            let text_score = ratio * WEIGHT_TEXT;

            let mut score = time_score + space_score + energy_score + body_emotion_score + text_score;

            // 历史视图：被取代目标确定性折扣
            let superseded_note = superseded.get(&id).map(|sid| {
                score *= SUPERSEDED_DISCOUNT;
                format!("已被 {} 取代(×{})", &sid[..sid.len().min(8)], SUPERSEDED_DISCOUNT)
            });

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
                reasons.push(format!("文本匹配{}个词法 token", matched_tokens));
            }
            let why = if reasons.is_empty() {
                "无特别匹配".into()
            } else {
                reasons.join("; ")
            };

            let breakdown = MemoryScore {
                memory_id: id,
                total_score: score,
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

    // 排序键: (score desc, time_ns desc, id asc)
    scored.sort_by(|(am, a, _), (bm, b, _)| {
        b.total_cmp(a)
            .then_with(|| bm.time.absolute_ns.cmp(&am.time.absolute_ns))
            .then_with(|| am.id.cmp(&bm.id))
    });
    let mut selected: Vec<(Memory, MemoryScore)> = scored.into_iter().take(top_k).map(|(m, _, s)| (m, s)).collect();

    // 召回增强（会话内 +0.05，不落盘）
    let recalled_ids: Vec<String> = selected.iter().map(|(m, _)| m.id.to_string()).collect();
    store.boost_energy(&recalled_ids, RECONSOLIDATION_BOOST);

    // 按 order 重排（默认时间序，顺序即因果）
    match opts.order {
        Order::Chronological => selected.sort_by_key(|a| (a.0.time.absolute_ns, a.0.id)),
        Order::RecentFirst => selected.sort_by_key(|a| std::cmp::Reverse((a.0.time.absolute_ns, a.0.id))),
    }
    recall_paths.push(format!("order: {} (按叙事时间，非相关性)", opts.order.as_str()));

    let window: Vec<Memory> = selected.iter().map(|(m, _)| m.clone()).collect();
    let scoring_breakdown: Vec<MemoryScore> = selected.into_iter().map(|(_, s)| s).collect();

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
    space_scope.sort();

    recall_paths.push(format!(
        "result: {} memories (candidates={}, after_filters={})",
        window.len(),
        total_candidates,
        recalled_ids.len()
    ));

    RecallWindow {
        memories: window,
        time_range,
        space_scope: Some(space_scope),
        field_density: 1.0,
        emergent_associations: vec![],
        recall_paths,
        scoring_breakdown,
        unknown_dimensions,
        anchor_ns,
        anchor_source: anchor_src.as_str().to_string(),
    }
}

// ── 公共接口：多维召回 ──

/// 多维召回（v1.21 新内核；含显式锚点与 include_superseded）。
#[allow(clippy::too_many_arguments)]
pub fn recall_multidimensional_with_options(
    store: &Store,
    query: &Query,
    top_k: usize,
    narrative_span_days: i64,
    min_energy: f32,
    active_dimensions: &[String],
    order: Order,
    anchor_override_ns: Option<i64>,
    include_superseded: bool,
) -> RecallWindow {
    let opts = RecallOpts {
        top_k,
        narrative_span_days,
        min_energy,
        active_dimensions,
        order,
        anchor_override_ns,
        include_superseded,
        narrative_only: false,
        chapter_span: 0,
        exact_container_filters: &[],
    };
    recall_core(
        store,
        &query.text,
        &query.context_space.containers,
        query.body_state.as_ref(),
        &opts,
    )
}

/// 旧版兼容入口（默认排除失效历史、顺序为时间序）。
pub fn recall_multidimensional(
    store: &Store,
    query: &Query,
    top_k: usize,
    narrative_span_days: i64,
    min_energy: f32,
    active_dimensions: &[String],
) -> RecallWindow {
    recall_multidimensional_with_options(
        store,
        query,
        top_k,
        narrative_span_days,
        min_energy,
        active_dimensions,
        Order::Chronological,
        None,
        false,
    )
}

/// 旧版兼容入口（带 order）。
#[allow(clippy::too_many_arguments)]
pub fn recall_multidimensional_ordered(
    store: &Store,
    query: &Query,
    top_k: usize,
    narrative_span_days: i64,
    min_energy: f32,
    active_dimensions: &[String],
    order: Order,
) -> RecallWindow {
    recall_multidimensional_with_options(
        store,
        query,
        top_k,
        narrative_span_days,
        min_energy,
        active_dimensions,
        order,
        None,
        false,
    )
}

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
    recall_multidimensional_with_options(
        store,
        query,
        seed_count,
        window_days,
        min_energy,
        &[],
        Order::Chronological,
        None,
        false,
    )
}

// ── 第一层: 约束层召回 ──

pub fn recall_constraints(store: &Store, req: &ConstraintRecallRequest) -> Vec<Memory> {
    recall_constraints_with_meta(store, req).memories
}

pub fn recall_constraints_with_meta(store: &Store, req: &ConstraintRecallRequest) -> ConstraintRecallResult {
    recall_constraints_with_meta_opts(store, req, false)
}

/// v1.21: 约束召回；默认排除被取代目标，include_superseded=true 返回历史。
pub fn recall_constraints_with_meta_opts(
    store: &Store,
    req: &ConstraintRecallRequest,
    include_superseded: bool,
) -> ConstraintRecallResult {
    let superseded = store.superseded_map();
    let mut result: Vec<Memory> = store.with_cache(|cache| {
        cache
            .iter()
            .filter(|m| {
                let id = m.id.to_string();
                let meta_ok = match store.meta(&id) {
                    Some(meta) => {
                        !meta.is_derived()
                            && (meta.status == "active" || (include_superseded && meta.status == "superseded"))
                    }
                    None => true,
                };
                meta_ok
                    && m.is_constraint()
                    && !m.is_supersession()
                    && m.energy_floor >= req.min_floor
                    && (include_superseded || !superseded.contains_key(&id))
            })
            .cloned()
            .collect()
    });
    let total = result.len();
    result.sort_by(|a, b| {
        b.energy_floor
            .partial_cmp(&a.energy_floor)
            .unwrap_or(std::cmp::Ordering::Equal)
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

// ── 第二层: 感官触发召回 ──

pub fn recall_sensory(store: &Store, req: &SensoryRecallRequest) -> Vec<Memory> {
    recall_sensory_with_options(store, req, false)
}

/// v1.21: 全量候选 → 过滤（失效/时间窗）→ 排序（匹配数、强度、时间邻近）→ 截断。
pub fn recall_sensory_with_options(store: &Store, req: &SensoryRecallRequest, include_superseded: bool) -> Vec<Memory> {
    if req.senses.is_empty() || req.top_k == 0 {
        return vec![];
    }
    let superseded = store.superseded_map();
    let ids = store.get_ids_by_senses(&req.senses, 0);
    let mut hits: Vec<Memory> = Vec::new();
    let mut hit_containers: Vec<String> = Vec::new();
    for id in ids {
        if !include_superseded && superseded.contains_key(&id) {
            continue;
        }
        let Some(m) = store.get_by_id(&id) else { continue };
        if !include_superseded && m.is_supersession() {
            continue;
        }
        if let Some(meta) = store.meta(&id) {
            if meta.is_derived()
                || matches!(
                    meta.status.as_str(),
                    "archived" | "tombstoned" | "retracted" | "inbox" | "quarantined" | "rejected"
                )
            {
                continue;
            }
            if !include_superseded && meta.status == "superseded" {
                continue;
            }
        }
        hit_containers.extend(m.space.containers.iter().cloned());
        hits.push(m);
    }
    if hits.is_empty() {
        return vec![];
    }
    hit_containers.sort();
    hit_containers.dedup();
    let (anchor_ns, _src) = derive_narrative_anchor_ex(store, &hit_containers);
    let span = narrative_span_ns(req.narrative_span_days);
    let mut filtered: Vec<(usize, f32, i128, Memory)> = hits
        .into_iter()
        .filter(|m| req.narrative_span_days <= 0 || (m.time.absolute_ns as i128 - anchor_ns as i128).abs() <= span)
        .map(|m| {
            let count = m
                .senses
                .iter()
                .filter(|s| req.senses.iter().any(|i| i == &s.impression))
                .count();
            let intensity = m
                .senses
                .iter()
                .filter(|s| req.senses.iter().any(|i| i == &s.impression))
                .map(|s| s.intensity)
                .fold(0.0f32, f32::max);
            let dist = (m.time.absolute_ns as i128 - anchor_ns as i128).abs();
            (count, intensity, dist, m)
        })
        .collect();
    filtered.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| b.3.time.absolute_ns.cmp(&a.3.time.absolute_ns))
            .then_with(|| a.3.id.cmp(&b.3.id))
    });
    let selected: Vec<Memory> = filtered.into_iter().take(req.top_k).map(|(_, _, _, m)| m).collect();
    let recalled_ids: Vec<String> = selected.iter().map(|m| m.id.to_string()).collect();
    store.boost_energy(&recalled_ids, RECONSOLIDATION_BOOST);
    selected
}

// ── 第三层: 叙事时空召回 ──

pub fn recall_narrative(store: &Store, req: &NarrativeRecallRequest) -> RecallWindow {
    recall_narrative_with_options(store, req, false)
}

/// v1.21: 叙事召回 — 精确容器匹配（人物/场景/物件，组间 AND、组内 OR）、统一锚点、
/// 时间窗（0=不限）、章节窗（chapter_span，0=不过滤）、失效/约束过滤先于 top_k。
pub fn recall_narrative_with_options(
    store: &Store,
    req: &NarrativeRecallRequest,
    include_superseded: bool,
) -> RecallWindow {
    let mut containers: Vec<String> = Vec::new();
    let mut exact_filters: Vec<Vec<String>> = Vec::new();
    if !req.persons.is_empty() {
        let mut tags = Vec::new();
        for p in &req.persons {
            let t = format!("人物:{}", p);
            containers.push(t.clone());
            tags.extend(store.resolve_containers(&[t]));
        }
        exact_filters.push(tags);
    }
    if !req.locations.is_empty() {
        let mut tags = Vec::new();
        for l in &req.locations {
            let t = format!("场景:{}", l);
            containers.push(t.clone());
            tags.extend(store.resolve_containers(&[t]));
        }
        exact_filters.push(tags);
    }
    if !req.objects.is_empty() {
        let mut tags = Vec::new();
        for o in &req.objects {
            let t = format!("物件:{}", o);
            containers.push(t.clone());
            tags.extend(store.resolve_containers(&[t]));
        }
        exact_filters.push(tags);
    }
    for group in &mut exact_filters {
        group.sort();
        group.dedup();
    }

    let opts = RecallOpts {
        top_k: req.top_k,
        narrative_span_days: req.narrative_span_days,
        min_energy: 0.0,
        active_dimensions: &req.dimensions,
        order: Order::Chronological,
        anchor_override_ns: None,
        include_superseded,
        narrative_only: true,
        chapter_span: req.chapter_span,
        exact_container_filters: &exact_filters,
    };
    recall_core(store, "", &containers, None, &opts)
}

// ── 锚点推导 ──

/// 锚点来源（v1.2：让推导过程对 LLM 可见；v1.21 新增显式 context_time）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorSource {
    /// 从匹配 containers 的叙事记忆推导
    ContainerMatch,
    /// 无匹配，退回到全部叙事记忆的最晚时间
    NarrativeGlobal,
    /// 库内没有可用的叙事记忆，退回墙上时钟（应显式告知调用方）
    WallClockFallback,
    /// v1.21: 调用方显式传入 context_time / context_time_ns
    ExplicitContext,
}

impl AnchorSource {
    pub fn as_str(self) -> &'static str {
        match self {
            AnchorSource::ContainerMatch => "叙事锚点·容器匹配",
            AnchorSource::NarrativeGlobal => "叙事锚点·全库最晚（无容器匹配）",
            AnchorSource::WallClockFallback => "⚠ 墙上时钟退回（库内无叙事记忆）",
            AnchorSource::ExplicitContext => "显式 context_time 锚点",
        }
    }

    /// 稳定的机器可读标识（v1.21：写入 RecallWindow.anchor_source）。
    pub fn code(self) -> &'static str {
        match self {
            AnchorSource::ContainerMatch => "container_match",
            AnchorSource::NarrativeGlobal => "narrative_global",
            AnchorSource::WallClockFallback => "wall_clock_fallback",
            AnchorSource::ExplicitContext => "context_time",
        }
    }
}

/// 从匹配 containers 的最新**叙事**记忆推导锚点时间，并报告来源。
///
/// 只考虑 [`Memory::anchors_narrative_time`] 为真的记忆 —— 墙上时钟来源、
/// supersession 声明、以及无叙事位置标记的约束层记忆都不参与。
///
/// 优先级:
/// 1. 匹配 containers 的叙事记忆中 absolute_ns 最大者
/// 2. 无匹配 → 全部叙事记忆中最晚者
/// 3. 库内没有叙事记忆 → 墙上时钟，并标记 [`AnchorSource::WallClockFallback`]
pub fn derive_narrative_anchor_ex(store: &Store, containers: &[String]) -> (i64, AnchorSource) {
    store.with_cache(|cache| {
        let candidates: Vec<&Memory> = cache
            .iter()
            .filter(|m| {
                m.anchors_narrative_time()
                    && store.meta(&m.id.to_string()).is_none_or(|meta| {
                        !meta.is_derived() && matches!(meta.status.as_str(), "active" | "superseded")
                    })
            })
            .collect();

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

    #[test]
    fn cjk_bigram_tokenizer_and_overlap() {
        let toks = tokenize_text("认证模块为什么不用互斥锁");
        assert!(toks.contains(&"认证".to_string()));
        assert!(toks.contains(&"互斥".to_string()));
        assert!(toks.contains(&"斥锁".to_string()));
        let (n, ratio) = lexical_overlap("互斥锁", "认证模块为什么不用互斥锁");
        assert_eq!(n, 2);
        assert!((ratio - 1.0).abs() < 1e-6);
        let (n2, _) = lexical_overlap("token rotation deadlock", "We fixed token rotation in auth");
        assert_eq!(n2, 2);
        let (n3, r3) = lexical_overlap("鼓腔泛音", "鼓腔泛音在夜里回响");
        assert!(n3 >= 1);
        assert!(r3 > 0.0);
    }

    #[test]
    fn cjk_query_scores_memory_above_zero() {
        let (store, _dir) = setup_store();
        let mut m =
            Memory::from_text("We replaced the mutex in the auth module with an atomic swap: 认证模块不再使用互斥锁");
        m.time.absolute_ns = 1701648000000000000;
        store.put(&m).unwrap();
        let query = Query {
            text: "认证模块为什么不用互斥锁".into(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord::default(),
            body_state: None,
        };
        let w =
            recall_multidimensional_with_options(&store, &query, 10, 30, 0.0, &[], Order::Chronological, None, false);
        assert_eq!(w.memories.len(), 1);
        let st = &w.scoring_breakdown[0];
        assert!(st.text_match_score > 0.0, "中文 query 必须产生词法分，实际 {st:?}");
    }

    #[test]
    fn span_zero_means_unlimited() {
        let (store, _dir) = setup_store();
        let mut m = Memory::from_text("ancient");
        m.time.absolute_ns = 1_000_000_000_000_000_000;
        store.put(&m).unwrap();
        let mut recent = Memory::from_text("recent");
        recent.time.absolute_ns = 1_500_000_000_000_000_000;
        store.put(&recent).unwrap();
        let query = Query {
            text: String::new(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord::default(),
            body_state: None,
        };
        // anchor = latest narrative (recent); 30-day window excludes ancient
        let w30 = recall_multidimensional(&store, &query, 10, 30, 0.0, &[]);
        assert_eq!(w30.memories.len(), 1);
        // 0 = 不限
        let w0 = recall_multidimensional(&store, &query, 10, 0, 0.0, &[]);
        assert_eq!(w0.memories.len(), 2);
    }

    #[test]
    fn explicit_anchor_override_is_used() {
        let (store, _dir) = setup_store();
        let m1 = make_memory("a", 1701302400000000000, vec!["人物:甲"], "old");
        let m2 = make_memory("b", 1701648000000000000, vec!["人物:甲"], "new");
        store.put(&m1).unwrap();
        store.put(&m2).unwrap();
        let query = Query {
            text: String::new(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord {
                containers: vec!["人物:甲".into()],
                ..Default::default()
            },
            body_state: None,
        };
        let w = recall_multidimensional_with_options(
            &store,
            &query,
            10,
            1,
            0.0,
            &[],
            Order::Chronological,
            Some(1701302400000000000),
            false,
        );
        assert_eq!(w.anchor_ns, 1701302400000000000);
        assert_eq!(w.anchor_source, AnchorSource::ExplicitContext.as_str());
        assert_eq!(w.memories.len(), 1, "显式锚点 ±1 天只应命中旧记忆");
    }

    #[test]
    fn superseded_excluded_by_default_and_visible_when_included() {
        let (store, _dir) = setup_store();
        let mut target = make_memory("a", 1701302400000000000, vec!["人物:甲"], "use http");
        target.memory_type = MemoryType::Constraint;
        target.energy_floor = 0.8;
        let target_id = target.id.to_string();
        store.put(&target).unwrap();
        let mut sup = Memory::from_text(&format!("[SUPERSEDED {}] use https", target_id));
        sup.memory_type = MemoryType::Supersession;
        sup.time.absolute_ns = target.time.absolute_ns;
        sup.space.containers = vec!["__supersession__".into(), "人物:甲".into()];
        sup.energy_floor = 0.3;
        assert!(store.supersede(&target_id, &sup).unwrap());

        let req = ConstraintRecallRequest::default();
        let r = recall_constraints_with_meta_opts(&store, &req, false);
        assert!(r.memories.is_empty(), "被取代约束默认排除");
        let r2 = recall_constraints_with_meta_opts(&store, &req, true);
        assert_eq!(r2.memories.len(), 1, "include_superseded 返回历史");

        let query = Query {
            text: String::new(),
            context_time: TimeStamp::now(),
            context_space: SpatialCoord {
                containers: vec!["人物:甲".into()],
                ..Default::default()
            },
            body_state: None,
        };
        let w = recall_multidimensional(&store, &query, 10, 3650, 0.0, &[]);
        assert!(w.memories.is_empty(), "默认召回不得返回被取代目标/失效记录");
        let w2 =
            recall_multidimensional_with_options(&store, &query, 10, 3650, 0.0, &[], Order::Chronological, None, true);
        assert_eq!(
            w2.memories.len(),
            2,
            "include_superseded 同时返回目标与 supersession 记录"
        );
    }

    #[test]
    fn narrative_chapter_span_filters() {
        let (store, _dir) = setup_store();
        let mk = |ch: i64, t: i64| {
            let mut m = Memory::from_text(&format!("第{}回 事件", ch));
            m.time.absolute_ns = t;
            m.space.containers = vec!["人物:甲".to_string(), format!("第{}回", ch)];
            m
        };
        let day = 86_400_000_000_000i64;
        store.put(&mk(10, 1_700_000_000_000_000_000)).unwrap();
        store.put(&mk(14, 1_700_000_000_000_000_000 + 4 * day)).unwrap();
        store.put(&mk(15, 1_700_000_000_000_000_000 + 5 * day)).unwrap();
        store.put(&mk(16, 1_700_000_000_000_000_000 + 6 * day)).unwrap();
        let req = NarrativeRecallRequest {
            persons: vec!["甲".into()],
            locations: vec![],
            objects: vec![],
            narrative_span_days: 30,
            chapter_span: 1,
            top_k: 10,
            dimensions: vec![],
        };
        let w = recall_narrative_with_options(&store, &req, false);
        assert_eq!(
            w.memories.len(),
            2,
            "anchor=第16回 ±1 回应命中 15/16，实际 {:?}",
            w.recall_paths
        );
        assert!(w.memories.iter().all(|m| m.chapter_number().is_some()));
        let req0 = NarrativeRecallRequest {
            chapter_span: 0,
            ..req.clone()
        };
        let w0 = recall_narrative_with_options(&store, &req0, false);
        assert_eq!(w0.memories.len(), 4);
    }
}
