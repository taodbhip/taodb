//! Unified recall pipeline (v2.0 §5).
//!
//! One entry point, [recall_v2], resolves a [RecallRequestV2] into a
//! [PipelineOutput]. The pipeline owns candidate collection, generic filtering,
//! scoring, ranking, token budgeting, cursor pagination, explainability, hints,
//! the optional hashed-ngram hybrid lane, grouping and link expansion.
//!
//! Candidate collection (self-contained over Store cache + meta, not the old
//! active-only recall kernels, so include_archived/include_derived/include_inbox
//! work):
//!
//! - narrative / search: the v1.21 multidimensional kernel semantics are
//!   re-implemented here (dimension candidate expansion 天/地/道/人/物, fixed
//!   weights 天 3.0 / 地 2.0 / 道 2.0 / 人 2.0 / 词法 0.5, superseded targets
//!   discounted x0.3 in history mode). Constraints are not excluded (same as
//!   recall_multidimensional_with_options).
//! - constraint: every active constraint (kind=constraint), floor-desc brief
//!   priority; token_budget is ignored (use brief::compile_brief).
//! - anchor: senses + anchors with ns=sensory; same ordering as the sensory
//!   kernel (match count, intensity, distance) then requested order.
//! - recent: cache reverse (insertion order, newest first).
//! - ids: get_record in requested order, deduped.
//! - links: outgoing BFS from ids, depth hops, optional link_types filter.
//!
//! Generic filters (applied to all candidates before selection): envelope
//! status (default active; include_superseded/include_archived/include_inbox),
//! derived links (include_derived), kinds, timeline (occurred.timeline),
//! anchors (all requested ns+key exact), as_of_ns (valid window contains),
//! supersession records (excluded by default; constraint mode only ever returns
//! targets, never supersession records), and per-mode filters (time window,
//! min_energy/min_floor, persons/locations/objects, chapter_span).
//!
//! Modes of ordering:
//! - rank=structural (default) = old kernel selection rule: choose top_k by
//!   selection score (score desc, time desc, id asc), then order. Narrative/
//!   search order by order (chronological default / recent_first). Constraint
//!   uses brief priority (floor desc, updated desc, id asc). Anchor selects by
//!   (match count, intensity, distance, time, id) then order. Recent uses cache
//!   reverse. Ids/links preserve requested/BFS order.
//! - rank=relevance = all eligible candidates sorted by selection score desc,
//!   time desc, id asc; order echoes relevance.
//!
//! Budget and cursor:
//! - The packing stream is the final ordered list (structural: the selected
//!   top_k pool; relevance: all eligible candidates). Cursor (hex JSON) skips
//!   items already returned (stable keys: chronological time+id; recent_first
//!   reversed; relevance score bits+time+id; constraint brief floor bits+updated
//!   +id; position keys for recent/ids/links).
//! - Text longer than max_chars_per_item chars is truncated on a char boundary
//!   to fit the limit and suffixed with …; text_truncated=true. (0 = unlimited.)
//! - Items are packed until the token budget or top_k would be exceeded or the
//!   stream ends. omitted_count/omitted_ids (first 50) and next_cursor make
//!   every omission visible. If nothing fits, next_cursor is None and
//!   omitted_count is the total eligible candidate count.
//! - expand_links (>0) appends up to that many 1-hop link targets of the
//!   selected items (outgoing links, optional link_types filter, generic
//!   filters, dedupe, token budget and top_k constrained; overflow visible in
//!   omitted_count/omitted_ids).
//!
//! Hybrid lane: off by default (req.hybrid or TAODB_HYBRID=1). Never changes
//! results when off. When on, hashed n-gram cosine (crate::hybrid) adds a
//! bonus to existing candidates and, in narrative/search mode, adds the top
//! vector candidates from all eligible records; lanes contain hybrid and
//! capabilities.hybrid is true. This is a lexical vector lane, not semantic
//! embedding.

use crate::brief::{TOKEN_ESTIMATE_METHOD, TokenEstimate, estimate_token_count};
use crate::hybrid;
use crate::model::{Event, Memory, Order, RECALL_DIMENSIONS, WEIGHTED_DIMENSIONS};
use crate::recall::{AnchorSource, derive_narrative_anchor_ex, lexical_overlap};
use crate::schema::{AnchorV2, LINK_TYPES, RecordMeta, envelope_from_legacy, text_of_memory};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;

/// Default fabula window (days) for narrative/search/anchor; 0 = unlimited.
pub const DEFAULT_NARRATIVE_SPAN_DAYS: i64 = 30;
/// Default result cap.
pub const DEFAULT_TOP_K: usize = 10;
/// Default per-item character cap (0 = unlimited).
pub const DEFAULT_MAX_CHARS_PER_ITEM: usize = 2000;
/// Default links BFS depth.
pub const DEFAULT_DEPTH: usize = 1;
/// Session recall boost applied to returned narrative/anchor items (old kernel behavior).
pub const RECON_BOOST: f32 = 0.05;
/// Weight of the optional hashed-ngram cosine bonus (re-exported from hybrid).
pub const HYBRID_WEIGHT: f32 = hybrid::HYBRID_WEIGHT;

const OMITTED_IDS_CAP: usize = 50;
const DAY_NS_F64: f64 = 86400.0 * 1e9;

/// Optional hint signals. Work without a query; never change chronological
/// output order, only selection and rank=relevance.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Hints {
    /// Lexical + substring matches against memory text.
    pub terms: Vec<String>,
    /// Named entities: lexical + substring matches against memory text.
    pub entities: Vec<String>,
    /// Container / anchor matches (exact tag, :tag suffix, anchor ns/key).
    pub tags: Vec<String>,
}

/// Unified recall request (v2.0). Every field is optional in JSON via
/// #[serde(default)] and has a contract default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RecallRequestV2 {
    /// narrative (default) | search | constraint | anchor | recent | ids | links.
    pub mode: String,
    /// Free-text query (lexical subscore + hints/hybrid input). Empty allowed.
    pub query: String,
    /// Context containers (spatial tags, auto-expanded to sibling variants).
    pub containers: Vec<String>,
    /// Requested anchors; all must match (ns+key) in the generic filter; in
    /// anchor mode ns=sensory keys also trigger sensory recall.
    pub anchors: Vec<AnchorV2>,
    /// Envelope kind filter (constraint|decision|event|fact|procedure|reference|...).
    pub kinds: Vec<String>,
    /// Occurred timeline filter (chapter|narrative|wallclock|<named>).
    pub timeline: Option<String>,
    /// Narrative exact container filters (人物:X).
    pub persons: Vec<String>,
    /// Narrative exact container filters (场景:X).
    pub locations: Vec<String>,
    /// Narrative exact container filters (物件:X).
    pub objects: Vec<String>,
    /// Sensory impressions (anchor mode); anchors ns=sensory keys are added too.
    pub senses: Vec<String>,
    /// Narrative time window in days; 0 = unlimited.
    pub narrative_span_days: i64,
    /// Chapter window (narrative/search only); 0 = no filter.
    pub chapter_span: usize,
    /// Explicit narrative anchor override (ns).
    pub anchor_override_ns: Option<i64>,
    /// min_energy threshold (narrative) / min_floor (constraint).
    pub min_energy: f32,
    /// Output order for structural ranking: chronological (default) | recent_first.
    pub order: Order,
    /// Ranking mode: structural (default, old kernel selection) | relevance.
    pub rank: String,
    /// Maximum items / selected pool size.
    pub top_k: usize,
    /// Optional token budget over returned items (constraint mode ignores it).
    pub token_budget: Option<usize>,
    /// Per-item character cap; 0 = unlimited.
    pub max_chars_per_item: usize,
    /// Opaque cursor from a previous next_cursor.
    pub cursor: Option<String>,
    /// Fill PipelineOutput.explain.
    pub explain: bool,
    /// Optional hint signals.
    pub hints: Hints,
    /// Candidate IDs to validate and add (lane candidate).
    pub candidate_ids: Vec<String>,
    /// Group returned items by tag | kind | timeline.
    pub group_by: Option<String>,
    /// Append up to N 1-hop linked items after the selected items (0 = off).
    pub expand_links: usize,
    /// Include superseded targets (and supersession records outside constraint mode).
    pub include_superseded: bool,
    /// Include archived records.
    pub include_archived: bool,
    /// Include derived records (derived_from links).
    pub include_derived: bool,
    /// Include inbox / quarantined (capture) records.
    pub include_inbox: bool,
    /// Validity snapshot: valid.from_ns <= as_of_ns <= valid.to_ns.
    pub as_of_ns: Option<i64>,
    /// IDs for ids / links modes.
    pub ids: Vec<String>,
    /// Link type whitelist for links mode and expand_links (empty = all).
    pub link_types: Vec<String>,
    /// BFS depth for links mode.
    pub depth: usize,
    /// Enable the optional hashed-ngram vector lane (also TAODB_HYBRID=1).
    pub hybrid: bool,
    /// Candidate-expansion dimensions for narrative/search (empty = all).
    pub dimensions: Vec<String>,
}

impl Default for RecallRequestV2 {
    fn default() -> Self {
        Self {
            mode: "narrative".to_string(),
            query: String::new(),
            containers: Vec::new(),
            anchors: Vec::new(),
            kinds: Vec::new(),
            timeline: None,
            persons: Vec::new(),
            locations: Vec::new(),
            objects: Vec::new(),
            senses: Vec::new(),
            narrative_span_days: DEFAULT_NARRATIVE_SPAN_DAYS,
            chapter_span: 0,
            anchor_override_ns: None,
            min_energy: 0.0,
            order: Order::Chronological,
            rank: "structural".to_string(),
            top_k: DEFAULT_TOP_K,
            token_budget: None,
            max_chars_per_item: DEFAULT_MAX_CHARS_PER_ITEM,
            cursor: None,
            explain: false,
            hints: Hints::default(),
            candidate_ids: Vec::new(),
            group_by: None,
            expand_links: 0,
            include_superseded: false,
            include_archived: false,
            include_derived: false,
            include_inbox: false,
            as_of_ns: None,
            ids: Vec::new(),
            link_types: Vec::new(),
            depth: DEFAULT_DEPTH,
            hybrid: false,
            dimensions: Vec::new(),
        }
    }
}

/// One returned memory with its v2 metadata and pipeline diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineItem {
    /// Memory view (text truncated to max_chars_per_item when text_truncated).
    pub memory: Memory,
    /// Envelope metadata (RecordMeta).
    pub meta: RecordMeta,
    /// Human-readable explanation (kernel reasons + hints/hybrid notes).
    pub why: String,
    /// Candidate lanes that produced/boosted this item (narrative, constraint,
    /// anchor, recent, ids, links, candidate, hints, hybrid).
    pub lanes: Vec<String>,
    /// Final selection score (kernel score + hints/hybrid bonuses).
    pub score: f32,
    /// Estimated token cost of the returned text.
    pub tokens: usize,
    /// True when the text was truncated to max_chars_per_item.
    pub text_truncated: bool,
}

/// Groups produced by group_by (in first-appearance order).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupOut {
    pub key: String,
    pub ids: Vec<String>,
    pub count: usize,
    /// (min time_ns, max time_ns) over the group.
    pub time_range: Option<(i64, i64)>,
}

/// Per-item explain entry (only when explain=true).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainItem {
    pub id: String,
    pub lanes: Vec<String>,
    pub score: f32,
    pub why: String,
}

/// Capability advertisement (v2.0).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub schema: u32,
    pub lexical: bool,
    pub vector: bool,
    pub hints: bool,
    pub links: bool,
    pub hybrid: bool,
    pub brief: bool,
    pub audit: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            schema: 2,
            lexical: true,
            vector: false,
            hints: true,
            links: true,
            hybrid: false,
            brief: true,
            audit: true,
        }
    }
}

/// Output of recall_v2. Fields follow contract §5.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineOutput {
    pub mode: String,
    pub items: Vec<PipelineItem>,
    pub groups: Vec<GroupOut>,
    pub anchor_ns: i64,
    /// Human-readable anchor source (AnchorSource::as_str; none when no anchor).
    pub anchor_source: String,
    /// Effective order: chronological | recent_first | relevance | constraint_brief | ids_order | links_bfs.
    pub order: String,
    pub rank: String,
    pub token_budget: Option<usize>,
    pub used_tokens: usize,
    pub token_estimate: TokenEstimate,
    pub total_candidates: usize,
    pub truncated: bool,
    pub omitted_count: usize,
    pub omitted_ids: Vec<String>,
    pub next_cursor: Option<String>,
    pub explain: Vec<ExplainItem>,
    pub capabilities: Capabilities,
    pub warnings: Vec<String>,
    pub recall_paths: Vec<String>,
    /// Echo of the applied filters and effective options.
    pub filter: Value,
}

// ── internal candidate representation ──

struct Cand {
    meta: RecordMeta,
    memory: Memory,
    text: String,
    score: f32,
    why: String,
    lanes: Vec<String>,
    anchor_key: Option<(usize, f32, i128)>,
    cache_index: usize,
    seq: usize,
}

struct NarrativeCtx {
    context_set: HashSet<String>,
    anchor_ns: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StreamOrder {
    Chrono,
    RecentFirst,
    Relevance,
    ConstraintBrief,
    Pos,
}

impl StreamOrder {
    fn code(self) -> &'static str {
        match self {
            StreamOrder::Chrono => "chronological",
            StreamOrder::RecentFirst => "recent_first",
            StreamOrder::Relevance => "relevance",
            StreamOrder::ConstraintBrief => "constraint_brief",
            StreamOrder::Pos => "pos",
        }
    }
}

struct CursorData {
    k: i64,
    id: String,
    t: i64,
    tr: u8,
}

#[derive(Clone, Copy)]
enum HintKind {
    Term,
    Entity,
    Tag,
}

// ── public entry point ──

/// Run the unified recall pipeline. Pure read except for the session recall
/// boost applied to returned narrative/search/anchor page items (old behavior).
/// Deterministic for identical store state + request (modulo wall clock use for
/// legacy fallbacks / anchor fallback, same as the old kernels).
pub fn recall_v2(store: &Store, req: &RecallRequestV2) -> PipelineOutput {
    let now = crate::schema::now_ns();
    let mut warnings: Vec<String> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let hybrid_enabled = req.hybrid || hybrid::env_enabled();
    let capabilities = Capabilities {
        hybrid: hybrid_enabled,
        ..Capabilities::default()
    };

    let requested_mode = req.mode.trim().to_ascii_lowercase();
    let mode_eff: String = if requested_mode.is_empty() {
        "narrative".to_string()
    } else {
        requested_mode.clone()
    };
    let mode_valid = matches!(
        mode_eff.as_str(),
        "narrative" | "search" | "constraint" | "anchor" | "recent" | "ids" | "links"
    );
    let rank_eff: String = match req.rank.trim().to_ascii_lowercase().as_str() {
        "" | "structural" => "structural".to_string(),
        "relevance" => "relevance".to_string(),
        other => {
            warnings.push(format!(
                "rank: unknown rank {other:?}; expected structural|relevance; using structural"
            ));
            "structural".to_string()
        }
    };
    let group_by: Option<String> = match req.group_by.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
        None => None,
        Some(s) if s.is_empty() => None,
        Some(s) if s == "tag" || s == "kind" || s == "timeline" => Some(s),
        Some(other) => {
            warnings.push(format!(
                "group_by: unknown value {other:?}; expected tag|kind|timeline; grouping disabled"
            ));
            None
        }
    };
    let mut effective_budget: Option<usize> = req.token_budget;

    if !mode_valid {
        warnings.push(format!(
            "mode: unknown mode {:?}; supported: narrative|search|constraint|anchor|recent|ids|links; empty result",
            req.mode
        ));
        let order_echo = "invalid".to_string();
        let filter = make_filter(
            req,
            "invalid",
            &rank_eff,
            &order_echo,
            effective_budget,
            group_by.as_deref(),
            hybrid_enabled,
            0,
            "none",
        );
        return PipelineOutput {
            mode: "invalid".to_string(),
            items: Vec::new(),
            groups: Vec::new(),
            anchor_ns: 0,
            anchor_source: "none".to_string(),
            order: order_echo,
            rank: rank_eff,
            token_budget: effective_budget,
            used_tokens: 0,
            token_estimate: TokenEstimate {
                method: TOKEN_ESTIMATE_METHOD.to_string(),
                tokens: 0,
            },
            total_candidates: 0,
            truncated: false,
            omitted_count: 0,
            omitted_ids: Vec::new(),
            next_cursor: None,
            explain: Vec::new(),
            capabilities,
            warnings,
            recall_paths: paths,
            filter,
        };
    }

    if !req.link_types.is_empty() {
        let unknown_lt: Vec<String> = req
            .link_types
            .iter()
            .filter(|t| !LINK_TYPES.contains(&t.as_str()))
            .cloned()
            .collect();
        if !unknown_lt.is_empty() {
            warnings.push(format!(
                "link_types: unknown link type(s) {:?}; valid: {:?}",
                unknown_lt, LINK_TYPES
            ));
        }
    }
    if !req.kinds.is_empty() {
        let unknown_kinds: Vec<String> = req
            .kinds
            .iter()
            .filter(|k| !crate::schema::is_valid_kind(k))
            .cloned()
            .collect();
        if !unknown_kinds.is_empty() {
            warnings.push(format!(
                "kinds: unknown kind(s) {:?}; valid: {:?}",
                unknown_kinds,
                crate::schema::USER_KINDS
            ));
        }
    }
    if !matches!(mode_eff.as_str(), "narrative" | "search") {
        if !req.dimensions.is_empty() {
            warnings.push(format!(
                "dimensions: ignored in mode={mode_eff} (only narrative/search use it)"
            ));
        }
        if req.chapter_span > 0 {
            warnings.push(format!(
                "chapter_span: ignored in mode={mode_eff} (only narrative/search use it)"
            ));
        }
        if !req.persons.is_empty() || !req.locations.is_empty() || !req.objects.is_empty() {
            warnings.push(format!(
                "persons/locations/objects: ignored in mode={mode_eff} (only narrative/search filter by them)"
            ));
        }
        if req.anchor_override_ns.is_some() && mode_eff != "anchor" {
            warnings.push(format!("anchor_override_ns: ignored in mode={mode_eff}"));
        }
    }
    if mode_eff == "constraint" && effective_budget.is_some() {
        warnings.push(
            "mode=constraint: token_budget is ignored (constraints use brief priority order; use taodb_brief for a budgeted brief)"
                .to_string(),
        );
        effective_budget = None;
    }

    let metas: HashMap<String, RecordMeta> = store.with_meta(|m| m.clone());
    let superseded = store.superseded_map();
    let mut cands: Vec<Cand> = Vec::new();
    let mut anchor_ns: i64 = 0;
    let mut anchor_code: String = "none".to_string();
    let mut anchor_label: String = "none".to_string();
    let mut narrative_ctx: Option<NarrativeCtx> = None;
    let mut anchor_senses: Vec<String> = Vec::new();

    match mode_eff.as_str() {
        "narrative" | "search" => {
            let mut raw_ctx: Vec<String> = req.containers.clone();
            for p in &req.persons {
                raw_ctx.push(format!("人物:{p}"));
            }
            for l in &req.locations {
                raw_ctx.push(format!("场景:{l}"));
            }
            for o in &req.objects {
                raw_ctx.push(format!("物件:{o}"));
            }
            let context_containers = store.resolve_containers(&raw_ctx);
            let context_set: HashSet<String> = context_containers.iter().cloned().collect();
            let (a_ns, a_src) = match req.anchor_override_ns {
                Some(ns) => (ns, AnchorSource::ExplicitContext),
                None => derive_narrative_anchor_ex(store, &context_containers),
            };
            anchor_ns = a_ns;
            anchor_code = a_src.code().to_string();
            anchor_label = a_src.as_str().to_string();
            paths.push(format!(
                "anchor: {} ({}) containers={:?}",
                anchor_ns, anchor_label, context_containers
            ));

            let dims = &req.dimensions;
            let all_dims = dims.is_empty();
            let mut unknown_dims: Vec<String> = dims
                .iter()
                .filter(|d| !RECALL_DIMENSIONS.contains(&d.as_str()))
                .cloned()
                .collect();
            unknown_dims.sort();
            unknown_dims.dedup();
            if !unknown_dims.is_empty() {
                warnings.push(format!(
                    "dimensions: unknown value(s) {:?}; valid: {:?} (unknown values add no candidates)",
                    unknown_dims, RECALL_DIMENSIONS
                ));
                paths.push(format!(
                    "⚠ 未识别的维度: {:?} —— 合法值 {:?}；这些值不产生任何候选（权重固定，不随 dimensions 变化）",
                    unknown_dims, RECALL_DIMENSIONS
                ));
            }
            if dims.iter().any(|d| d == "物") {
                paths.push(format!(
                    "提示: 「物」只参与候选展开，无独立打分分量（有权重的维度 {:?}）",
                    WEIGHTED_DIMENSIONS
                ));
            }
            let dim = |name: &str| all_dims || dims.iter().any(|d| d == name);
            let win: Option<(i64, i64)> = if req.narrative_span_days > 0 {
                time_window(anchor_ns, req.narrative_span_days)
            } else {
                None
            };

            let mut exact_groups: Vec<HashSet<String>> = Vec::new();
            for (list, prefix) in [(&req.persons, "人物"), (&req.locations, "场景"), (&req.objects, "物件")] {
                if list.is_empty() {
                    continue;
                }
                let mut g: HashSet<String> = HashSet::new();
                for item in list.iter() {
                    let t = format!("{prefix}:{item}");
                    for c in store.resolve_containers(&[t]) {
                        g.insert(c);
                    }
                }
                exact_groups.push(g);
            }
            let pov_tags: Vec<String> = context_containers
                .iter()
                .filter(|c| c.starts_with("人物:") || c.starts_with("关系:"))
                .cloned()
                .collect();
            let object_tags: Vec<String> = context_containers
                .iter()
                .filter(|c| c.starts_with("物件:"))
                .cloned()
                .collect();
            let anchor_chapter: Option<i64> = if req.chapter_span > 0 {
                store.with_cache(|cache| anchor_chapter_from_cache(cache, &context_containers))
            } else {
                None
            };

            let mut raw_ids: Vec<usize> = Vec::new();
            store.with_cache(|cache| {
                for (idx, m) in cache.iter().enumerate() {
                    let mut hit = false;
                    if dim("天") {
                        if req.narrative_span_days <= 0 {
                            hit = true;
                        } else if let Some((from, to)) = win
                            && m.time.absolute_ns >= from
                            && m.time.absolute_ns <= to
                        {
                            hit = true;
                        }
                    }
                    if !hit
                        && dim("地")
                        && !context_set.is_empty()
                        && m.space.containers.iter().any(|c| context_set.contains(c))
                    {
                        hit = true;
                    }
                    if !hit && dim("道") && req.min_energy > 0.0 {
                        let id = m.id.to_string();
                        if store.effective_energy(&id, m.potential_energy) > req.min_energy {
                            hit = true;
                        }
                    }
                    if !hit && dim("人") && !pov_tags.is_empty() {
                        let pov_hit = m.space.containers.iter().any(|c| pov_tags.iter().any(|p| p == c));
                        let structural = !m.bodies.is_empty() || !m.emotion.is_empty();
                        if pov_hit && structural {
                            hit = true;
                        }
                    }
                    if !hit && dim("物") && !object_tags.is_empty() {
                        let obj_hit = m.events.iter().any(|ev| {
                            ev.with.as_ref().is_some_and(|w| {
                                object_tags
                                    .iter()
                                    .any(|t| t.contains(w.as_str()) || w.contains(t.as_str()))
                            })
                        }) || m.space.containers.iter().any(|c| object_tags.iter().any(|t| t == c));
                        if obj_hit {
                            hit = true;
                        }
                    }
                    if hit {
                        raw_ids.push(idx);
                    }
                }
            });
            let raw: Vec<Memory> =
                store.with_cache(|cache| raw_ids.iter().filter_map(|&i| cache.get(i).cloned()).collect());

            for m in raw {
                let meta = meta_for(&metas, &m, now);
                let id = meta.id.clone();
                if !passes_generic(&mode_eff, &meta, req, &superseded, &id) {
                    continue;
                }
                if let Some((from, to)) = win
                    && (m.time.absolute_ns < from || m.time.absolute_ns > to)
                {
                    continue;
                }
                if req.min_energy > 0.0 && store.effective_energy(&id, m.potential_energy) <= req.min_energy {
                    continue;
                }
                if !exact_groups.is_empty()
                    && !exact_groups
                        .iter()
                        .all(|g| m.space.containers.iter().any(|c| g.contains(c)))
                {
                    continue;
                }
                if req.chapter_span > 0
                    && let Some(ac) = anchor_chapter
                {
                    let ok = m
                        .chapter_number()
                        .is_some_and(|ch| (ch - ac).abs() <= req.chapter_span as i64);
                    if !ok {
                        continue;
                    }
                }
                let text = text_of_memory(&m);
                let (score, why) = narrative_score(
                    store,
                    &m,
                    &meta,
                    &req.query,
                    &context_set,
                    anchor_ns,
                    req.include_superseded,
                    &superseded,
                );
                cands.push(Cand {
                    meta,
                    memory: m,
                    text,
                    score,
                    why,
                    lanes: vec!["narrative".to_string()],
                    anchor_key: None,
                    cache_index: 0,
                    seq: 0,
                });
            }
            if req.chapter_span > 0 {
                match anchor_chapter {
                    Some(ac) => paths.push(format!("章节窗: anchor_chapter=第{}回 ±{}回", ac, req.chapter_span)),
                    None => paths.push(format!(
                        "章节窗: 未找到章节锚点（无可解析 第N回 的匹配叙事记忆），chapter_span={} 未生效",
                        req.chapter_span
                    )),
                }
            }
            narrative_ctx = Some(NarrativeCtx { context_set, anchor_ns });
        }
        "constraint" => {
            let raw: Vec<Memory> = store.with_cache(|cache| {
                cache
                    .iter()
                    .filter(|m| m.is_constraint() && !m.is_supersession())
                    .cloned()
                    .collect()
            });
            for m in raw {
                let meta = meta_for(&metas, &m, now);
                let id = meta.id.clone();
                if !passes_generic(&mode_eff, &meta, req, &superseded, &id) {
                    continue;
                }
                let floor = m.energy_floor;
                if req.min_energy > 0.0 && floor < req.min_energy {
                    continue;
                }
                let tier = meta.tier.clone().unwrap_or_else(|| "scoped".to_string());
                let text = text_of_memory(&m);
                cands.push(Cand {
                    meta,
                    memory: m,
                    text,
                    score: floor,
                    why: format!("约束 floor={:.2} (tier={})", floor, tier),
                    lanes: vec!["constraint".to_string()],
                    anchor_key: None,
                    cache_index: 0,
                    seq: 0,
                });
            }
        }
        "anchor" => {
            let mut senses: Vec<String> = Vec::new();
            let push_sense = |raw: &str, senses: &mut Vec<String>| {
                let t = raw.trim();
                if !t.is_empty() && !senses.iter().any(|x| x == t) {
                    senses.push(t.to_string());
                }
            };
            for s in &req.senses {
                push_sense(s, &mut senses);
            }
            for a in &req.anchors {
                if a.ns == "sensory" {
                    push_sense(&a.key, &mut senses);
                }
            }
            anchor_senses = senses.clone();
            if senses.is_empty() {
                warnings
                    .push("anchor mode requires non-empty senses or anchors with ns=sensory; empty result".to_string());
            } else {
                let sense_set: HashSet<String> = senses.iter().cloned().collect();
                let mut hits: Vec<(Memory, usize, f32, Vec<String>)> = Vec::new();
                let mut hit_containers: Vec<String> = Vec::new();
                store.with_cache(|cache| {
                    for m in cache.iter() {
                        let id = m.id.to_string();
                        let meta_opt = metas.get(&id);
                        let (count, intensity, matched) = sense_trigger(m, meta_opt, &sense_set);
                        if count > 0 {
                            hit_containers.extend(m.space.containers.iter().cloned());
                            hits.push((m.clone(), count, intensity, matched));
                        }
                    }
                });
                if !hits.is_empty() {
                    hit_containers.sort();
                    hit_containers.dedup();
                    let (a_ns, a_src) = derive_narrative_anchor_ex(store, &hit_containers);
                    anchor_ns = a_ns;
                    anchor_code = a_src.code().to_string();
                    anchor_label = a_src.as_str().to_string();
                    paths.push(format!(
                        "anchor: {} ({}) containers={:?}",
                        anchor_ns, anchor_label, hit_containers
                    ));
                    let win: Option<(i64, i64)> = if req.narrative_span_days > 0 {
                        time_window(anchor_ns, req.narrative_span_days)
                    } else {
                        None
                    };
                    for (m, count, intensity, matched) in hits {
                        let meta = meta_for(&metas, &m, now);
                        let id = meta.id.clone();
                        if !passes_generic(&mode_eff, &meta, req, &superseded, &id) {
                            continue;
                        }
                        if let Some((from, to)) = win
                            && (m.time.absolute_ns < from || m.time.absolute_ns > to)
                        {
                            continue;
                        }
                        let dist = (m.time.absolute_ns as i128 - anchor_ns as i128).abs();
                        let prox = 1.0 / (1.0 + dist as f64 / DAY_NS_F64);
                        let score = count as f32 * 100.0 + intensity * 10.0 + prox as f32;
                        let mut reasons: Vec<String> = vec![format!("感官命中{}个({})", count, matched.join("/"))];
                        if intensity > 0.0 {
                            reasons.push(format!("强度{:.2}", intensity));
                        }
                        if prox > 0.5 {
                            reasons.push(format!("距锚点较近(分:{:.1})", prox * 3.0));
                        }
                        let text = text_of_memory(&m);
                        cands.push(Cand {
                            meta,
                            memory: m,
                            text,
                            score,
                            why: reasons.join("; "),
                            lanes: vec!["anchor".to_string()],
                            anchor_key: Some((count, intensity, dist)),
                            cache_index: 0,
                            seq: 0,
                        });
                    }
                }
            }
        }
        "recent" => {
            let mut raw: Vec<(usize, Memory)> = Vec::new();
            store.with_cache(|cache| {
                for (idx, m) in cache.iter().enumerate() {
                    raw.push((idx, m.clone()));
                }
            });
            for (idx, m) in raw {
                let meta = meta_for(&metas, &m, now);
                let id = meta.id.clone();
                if !passes_generic(&mode_eff, &meta, req, &superseded, &id) {
                    continue;
                }
                let text = text_of_memory(&m);
                cands.push(Cand {
                    meta,
                    memory: m,
                    text,
                    score: 0.0,
                    why: "最近写入(插入顺序逆序)".to_string(),
                    lanes: vec!["recent".to_string()],
                    anchor_key: None,
                    cache_index: idx,
                    seq: 0,
                });
            }
        }
        "ids" => {
            if req.ids.is_empty() {
                warnings.push("ids mode requires non-empty ids; empty result".to_string());
            }
            let mut seen: HashSet<String> = HashSet::new();
            let mut missing: Vec<String> = Vec::new();
            let mut filtered_out: Vec<String> = Vec::new();
            let mut seq = 0usize;
            for raw_id in &req.ids {
                let id = raw_id.trim();
                if id.is_empty() || !seen.insert(id.to_string()) {
                    continue;
                }
                match store.get_record(id) {
                    None => missing.push(id.to_string()),
                    Some(env) => {
                        let meta = env.meta();
                        if !passes_generic(&mode_eff, &meta, req, &superseded, id) {
                            filtered_out.push(id.to_string());
                            continue;
                        }
                        let text = text_of_memory(&env.content);
                        cands.push(Cand {
                            meta,
                            memory: env.content,
                            text,
                            score: 0.0,
                            why: "按 ids 请求顺序".to_string(),
                            lanes: vec!["ids".to_string()],
                            anchor_key: None,
                            cache_index: 0,
                            seq,
                        });
                        seq += 1;
                    }
                }
            }
            if !missing.is_empty() {
                warnings.push(format!("ids: missing id(s) {:?}", missing));
            }
            if !filtered_out.is_empty() {
                warnings.push(format!("ids: id(s) excluded by filters {:?}", filtered_out));
            }
        }
        "links" => {
            if req.ids.is_empty() {
                warnings.push("links mode requires non-empty ids; empty result".to_string());
            }
            let depth = req.depth;
            let mut visited: HashSet<String> = HashSet::new();
            let mut queue: VecDeque<(String, usize)> = VecDeque::new();
            let mut seq = 0usize;
            let mut missing_seeds: Vec<String> = Vec::new();
            let mut dangling: Vec<String> = Vec::new();
            let mut filtered_out: Vec<String> = Vec::new();
            for raw_id in &req.ids {
                let id = raw_id.trim().to_string();
                if id.is_empty() || !visited.insert(id.clone()) {
                    continue;
                }
                if store.get_record(&id).is_none() {
                    missing_seeds.push(id);
                    continue;
                }
                queue.push_back((id, 0));
            }
            while let Some((id, hop)) = queue.pop_front() {
                let Some(env) = store.get_record(&id) else {
                    continue;
                };
                let meta = env.meta();
                let is_seed = hop == 0;
                if passes_generic(&mode_eff, &meta, req, &superseded, &id) {
                    let text = text_of_memory(&env.content);
                    let why = if is_seed {
                        "links 起点".to_string()
                    } else {
                        format!("links 跳数 {}", hop)
                    };
                    let lanes = if is_seed {
                        vec!["ids".to_string()]
                    } else {
                        vec!["links".to_string()]
                    };
                    cands.push(Cand {
                        meta: meta.clone(),
                        memory: env.content,
                        text,
                        score: 0.0,
                        why,
                        lanes,
                        anchor_key: None,
                        cache_index: 0,
                        seq,
                    });
                    seq += 1;
                } else if is_seed {
                    filtered_out.push(id.clone());
                }
                if hop < depth {
                    for link in &meta.links {
                        if !req.link_types.is_empty() && !req.link_types.iter().any(|t| t == &link.link_type) {
                            continue;
                        }
                        let target = link.target.clone();
                        if target.is_empty() || !visited.insert(target.clone()) {
                            continue;
                        }
                        if store.get_record(&target).is_none() {
                            dangling.push(format!("{}->{}", id, target));
                            continue;
                        }
                        queue.push_back((target, hop + 1));
                    }
                }
            }
            if !missing_seeds.is_empty() {
                warnings.push(format!("links: missing seed id(s) {:?}", missing_seeds));
            }
            if !dangling.is_empty() {
                warnings.push(format!("links: dangling link target(s) {:?}", dangling));
            }
            if !filtered_out.is_empty() {
                warnings.push(format!("links: seed id(s) excluded by filters {:?}", filtered_out));
            }
        }
        _ => {}
    }

    // ── candidate_ids: validate existence + generic filters, add with lane candidate ──
    if !req.candidate_ids.is_empty() {
        let mut seed_ids: HashSet<String> = cands.iter().map(|c| c.meta.id.clone()).collect();
        let mut missing: Vec<String> = Vec::new();
        let mut excluded: Vec<String> = Vec::new();
        for raw_id in &req.candidate_ids {
            let id = raw_id.trim();
            if id.is_empty() || seed_ids.contains(id) {
                continue;
            }
            match store.get_record(id) {
                None => missing.push(id.to_string()),
                Some(env) => {
                    let meta = env.meta();
                    if !passes_generic(&mode_eff, &meta, req, &superseded, id) {
                        excluded.push(id.to_string());
                        continue;
                    }
                    let mem = env.content;
                    let text = text_of_memory(&mem);
                    let (base, why) = base_score_for_mode(
                        store,
                        &mode_eff,
                        &mem,
                        &meta,
                        &req.query,
                        &narrative_ctx,
                        &anchor_senses,
                        anchor_ns,
                        req,
                        &superseded,
                    );
                    cands.push(Cand {
                        meta,
                        memory: mem,
                        text,
                        score: base,
                        why,
                        lanes: vec!["candidate".to_string()],
                        anchor_key: None,
                        cache_index: 0,
                        seq: 0,
                    });
                    seed_ids.insert(id.to_string());
                }
            }
        }
        if !missing.is_empty() {
            warnings.push(format!("candidate_ids: missing id(s) {:?}", missing));
        }
        if !excluded.is_empty() {
            warnings.push(format!("candidate_ids: id(s) excluded by filters {:?}", excluded));
        }
    }

    // ── hybrid lane (optional, default off) ──
    if hybrid_enabled {
        let q = req.query.trim().to_string();
        if q.is_empty() {
            warnings.push("hybrid=true but query is empty; vector lane has no query vector (no effect)".to_string());
            paths.push("hybrid: query is empty, vector lane skipped".to_string());
        } else {
            let qvec = hybrid::embed(&q);
            let mode_has_search_lane = matches!(mode_eff.as_str(), "narrative" | "search");
            if !mode_has_search_lane {
                warnings.push(format!(
                    "hybrid: new vector candidates are only added in narrative/search modes; mode={mode_eff} candidates only receive a cosine bonus"
                ));
            }
            let existing_n = cands.len();
            let mut bonuses: Vec<(usize, f32)> = Vec::new();
            for (i, c) in cands.iter().enumerate() {
                let cos = hybrid::cosine(&qvec, &hybrid::embed(&c.text));
                if cos > 0.0 {
                    bonuses.push((i, cos));
                }
            }
            for (i, cos) in bonuses {
                let bonus = HYBRID_WEIGHT * cos;
                let c = &mut cands[i];
                c.score += bonus;
                if !c.lanes.iter().any(|l| l == "hybrid") {
                    c.lanes.push("hybrid".to_string());
                }
                c.why = append_why(&c.why, &format!("hybrid cosine={:.3} (+{:.2})", cos, bonus));
            }
            if mode_has_search_lane {
                let existing_ids: HashSet<String> = cands[..existing_n].iter().map(|c| c.meta.id.clone()).collect();
                let mut raw: Vec<(usize, Memory)> = Vec::new();
                store.with_cache(|cache| {
                    for (idx, m) in cache.iter().enumerate() {
                        raw.push((idx, m.clone()));
                    }
                });
                let mut pool: Vec<(f32, i64, String, String, RecordMeta, Memory)> = Vec::new();
                for (_idx, m) in raw {
                    let meta = meta_for(&metas, &m, now);
                    let id = meta.id.clone();
                    if existing_ids.contains(&id) {
                        continue;
                    }
                    if !passes_generic(&mode_eff, &meta, req, &superseded, &id) {
                        continue;
                    }
                    let text = text_of_memory(&m);
                    let cos = hybrid::cosine(&qvec, &hybrid::embed(&text));
                    if cos <= 0.0 {
                        continue;
                    }
                    let time_ns = m.time.absolute_ns;
                    pool.push((cos, time_ns, id, text, meta, m));
                }
                pool.sort_by(|a, b| {
                    b.0.total_cmp(&a.0)
                        .then_with(|| b.1.cmp(&a.1))
                        .then_with(|| a.2.cmp(&b.2))
                });
                let take = req.top_k.min(pool.len());
                for (cos, _t, _id, text, meta, mem) in pool.into_iter().take(take) {
                    let bonus = HYBRID_WEIGHT * cos;
                    cands.push(Cand {
                        meta,
                        memory: mem,
                        text,
                        score: bonus,
                        why: format!("vector lane cosine={:.3}", cos),
                        lanes: vec!["hybrid".to_string()],
                        anchor_key: None,
                        cache_index: 0,
                        seq: 0,
                    });
                }
            }
        }
    }

    // ── hints (selection + relevance only; never reorders chronological output) ──
    let hint_units = hint_units(&req.hints);
    if !hint_units.is_empty() {
        for c in &mut cands {
            let matched = hint_matched(&c.text, &c.meta, &hint_units);
            if matched > 0 {
                let ratio = matched as f32 / hint_units.len() as f32;
                let bonus = 2.0 * ratio;
                c.score += bonus;
                if !c.lanes.iter().any(|l| l == "hints") {
                    c.lanes.push("hints".to_string());
                }
                c.why = append_why(
                    &c.why,
                    &format!("hints {}/{} (+{:.2})", matched, hint_units.len(), bonus),
                );
            }
        }
    } else if !req.hints.terms.is_empty() || !req.hints.entities.is_empty() || !req.hints.tags.is_empty() {
        warnings.push("hints: all hint values are empty after trimming; ignored".to_string());
    }

    // ── selection stream / order ──
    let top_k = req.top_k;
    let (order_echo, stream_kind, stream, extra_indices): (String, StreamOrder, Vec<usize>, Vec<usize>) =
        match (mode_eff.as_str(), rank_eff.as_str()) {
            (_, "relevance") => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| cmp_relevance(&cands[a], &cands[b]));
                ("relevance".to_string(), StreamOrder::Relevance, idxs, Vec::new())
            }
            ("narrative" | "search", _) => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| cmp_relevance(&cands[a], &cands[b]));
                idxs.truncate(top_k);
                let extra = extra_indices(&cands, &idxs);
                if req.order == Order::RecentFirst {
                    idxs.sort_by(|&a, &b| cmp_recent_first(&cands[a], &cands[b]));
                    (req.order.as_str().to_string(), StreamOrder::RecentFirst, idxs, extra)
                } else {
                    idxs.sort_by(|&a, &b| cmp_chrono(&cands[a], &cands[b]));
                    (req.order.as_str().to_string(), StreamOrder::Chrono, idxs, extra)
                }
            }
            ("constraint", _) => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| cmp_constraint_brief(&cands[a], &cands[b]));
                idxs.truncate(top_k);
                let extra = extra_indices(&cands, &idxs);
                (
                    "constraint_brief".to_string(),
                    StreamOrder::ConstraintBrief,
                    idxs,
                    extra,
                )
            }
            ("anchor", _) => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| cmp_anchor_kernel(&cands[a], &cands[b]));
                idxs.truncate(top_k);
                let extra = extra_indices(&cands, &idxs);
                if req.order == Order::RecentFirst {
                    idxs.sort_by(|&a, &b| cmp_recent_first(&cands[a], &cands[b]));
                    ("recent_first".to_string(), StreamOrder::RecentFirst, idxs, extra)
                } else {
                    idxs.sort_by(|&a, &b| cmp_chrono(&cands[a], &cands[b]));
                    ("chronological".to_string(), StreamOrder::Chrono, idxs, extra)
                }
            }
            ("recent", _) => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| {
                    cands[b]
                        .cache_index
                        .cmp(&cands[a].cache_index)
                        .then_with(|| cands[a].meta.id.cmp(&cands[b].meta.id))
                });
                idxs.truncate(top_k);
                let extra = extra_indices(&cands, &idxs);
                ("recent_first".to_string(), StreamOrder::Pos, idxs, extra)
            }
            ("ids", _) => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| cands[a].seq.cmp(&cands[b].seq));
                idxs.truncate(top_k);
                let extra = extra_indices(&cands, &idxs);
                ("ids_order".to_string(), StreamOrder::Pos, idxs, extra)
            }
            ("links", _) => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| cands[a].seq.cmp(&cands[b].seq));
                idxs.truncate(top_k);
                let extra = extra_indices(&cands, &idxs);
                ("links_bfs".to_string(), StreamOrder::Pos, idxs, extra)
            }
            _ => {
                let mut idxs: Vec<usize> = (0..cands.len()).collect();
                idxs.sort_by(|&a, &b| cmp_relevance(&cands[a], &cands[b]));
                ("relevance".to_string(), StreamOrder::Relevance, idxs, Vec::new())
            }
        };

    // ── cursor ──
    let cursor: Option<CursorData> = match req.cursor.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => {
            decode_cursor(raw, stream_kind, &order_echo, &mode_eff, &rank_eff, &mut warnings)
        }
        _ => None,
    };
    let after_cursor: Vec<usize> = stream
        .iter()
        .copied()
        .filter(|&i| match &cursor {
            Some(cur) => !cursor_skips(&cands[i], &mode_eff, stream_kind, cur),
            None => true,
        })
        .collect();

    // ── budget packing over the ordered stream ──
    let mut page_idx: Vec<usize> = Vec::new();
    let mut page_items: Vec<PipelineItem> = Vec::new();
    let mut used_tokens: usize = 0;
    for &ci in &after_cursor {
        if page_items.len() >= top_k {
            break;
        }
        let item = build_item(&cands[ci], req);
        if let Some(budget) = effective_budget
            && used_tokens + item.tokens > budget
        {
            break;
        }
        used_tokens += item.tokens;
        page_idx.push(ci);
        page_items.push(item);
    }

    // ── expand_links: append 1-hop linked items after the selected page ──
    let mut expanded_items: Vec<PipelineItem> = Vec::new();
    let mut expansion_omitted: Vec<String> = Vec::new();
    if req.expand_links > 0 && !page_items.is_empty() {
        let mut taken_ids: HashSet<String> = page_items.iter().map(|it| it.meta.id.clone()).collect();
        let mut discovered: Vec<(String, String, String)> = Vec::new();
        for &ci in &page_idx {
            for link in &cands[ci].meta.links {
                if !req.link_types.is_empty() && !req.link_types.iter().any(|t| t == &link.link_type) {
                    continue;
                }
                if discovered.iter().any(|(t, _, _)| t == &link.target) {
                    continue;
                }
                discovered.push((link.target.clone(), cands[ci].meta.id.clone(), link.link_type.clone()));
            }
        }
        let mut added = 0usize;
        for (target, from, ltype) in discovered {
            if added >= req.expand_links {
                expansion_omitted.push(target);
                continue;
            }
            if taken_ids.contains(&target) {
                continue;
            }
            let Some(env) = store.get_record(&target) else {
                warnings.push(format!("expand_links: dangling link target {} from {}", target, from));
                continue;
            };
            let meta = env.meta();
            if !passes_generic(&mode_eff, &meta, req, &superseded, &target) {
                continue;
            }
            let mem = env.content;
            let text = text_of_memory(&mem);
            let cand = Cand {
                why: format!("展开链接: {} --{}--> {}", from, ltype, target),
                meta,
                memory: mem,
                text,
                score: 0.0,
                lanes: vec!["links".to_string()],
                anchor_key: None,
                cache_index: 0,
                seq: 0,
            };
            let item = build_item(&cand, req);
            if page_items.len() + expanded_items.len() >= top_k {
                expansion_omitted.push(target);
                continue;
            }
            if let Some(budget) = effective_budget
                && used_tokens + item.tokens > budget
            {
                expansion_omitted.push(target);
                continue;
            }
            used_tokens += item.tokens;
            taken_ids.insert(target);
            expanded_items.push(item);
            added += 1;
        }
    }

    // ── omission bookkeeping ──
    let page_id_set: HashSet<usize> = page_idx.iter().copied().collect();
    let remaining_stream: Vec<usize> = after_cursor
        .iter()
        .copied()
        .filter(|i| !page_id_set.contains(i))
        .collect();
    let mut omitted_ids: Vec<String> = Vec::new();
    let omitted_count: usize;
    if page_items.is_empty() {
        omitted_count = cands.len();
        for &ci in stream.iter().chain(extra_indices.iter()) {
            if omitted_ids.len() >= OMITTED_IDS_CAP {
                break;
            }
            omitted_ids.push(cands[ci].meta.id.clone());
        }
    } else {
        omitted_count = remaining_stream.len() + expansion_omitted.len() + extra_indices.len();
        for &ci in &remaining_stream {
            if omitted_ids.len() >= OMITTED_IDS_CAP {
                break;
            }
            omitted_ids.push(cands[ci].meta.id.clone());
        }
        for id in &expansion_omitted {
            if omitted_ids.len() >= OMITTED_IDS_CAP {
                break;
            }
            omitted_ids.push(id.clone());
        }
        for &ci in &extra_indices {
            if omitted_ids.len() >= OMITTED_IDS_CAP {
                break;
            }
            omitted_ids.push(cands[ci].meta.id.clone());
        }
    }
    let truncated = omitted_count > 0;
    let next_cursor: Option<String> = if !page_items.is_empty() && !remaining_stream.is_empty() {
        let last_ci = *page_idx.last().unwrap();
        Some(encode_cursor(
            stream_kind,
            &order_echo,
            &mode_eff,
            &rank_eff,
            &cands[last_ci],
        ))
    } else {
        None
    };

    let mut all_items: Vec<PipelineItem> = page_items;
    all_items.extend(expanded_items);

    // Session recall boost (old kernel behavior) for returned narrative/search/anchor pages.
    if matches!(mode_eff.as_str(), "narrative" | "search" | "anchor") && !all_items.is_empty() {
        let ids: Vec<String> = all_items.iter().map(|it| it.meta.id.clone()).collect();
        store.boost_energy(&ids, RECON_BOOST);
    }

    let explain: Vec<ExplainItem> = if req.explain {
        all_items
            .iter()
            .map(|it| ExplainItem {
                id: it.meta.id.clone(),
                lanes: it.lanes.clone(),
                score: it.score,
                why: it.why.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let groups: Vec<GroupOut> = match group_by.as_deref() {
        Some(gb) => build_groups(&all_items, gb, &req.containers),
        None => Vec::new(),
    };

    paths.push(format!(
        "result: {} items (mode={}, rank={}, order={}, candidates={}, omitted={})",
        all_items.len(),
        mode_eff,
        rank_eff,
        order_echo,
        cands.len(),
        omitted_count
    ));
    let filter = make_filter(
        req,
        &mode_eff,
        &rank_eff,
        &order_echo,
        effective_budget,
        group_by.as_deref(),
        hybrid_enabled,
        anchor_ns,
        &anchor_code,
    );

    PipelineOutput {
        mode: mode_eff,
        items: all_items,
        groups,
        anchor_ns,
        anchor_source: anchor_label,
        order: order_echo,
        rank: rank_eff,
        token_budget: effective_budget,
        used_tokens,
        token_estimate: TokenEstimate {
            method: TOKEN_ESTIMATE_METHOD.to_string(),
            tokens: used_tokens,
        },
        total_candidates: cands.len(),
        truncated,
        omitted_count,
        omitted_ids,
        next_cursor,
        explain,
        capabilities,
        warnings,
        recall_paths: paths,
        filter,
    }
}

// ── scoring helpers ──

#[allow(clippy::too_many_arguments)]
fn narrative_score(
    store: &Store,
    mem: &Memory,
    meta: &RecordMeta,
    query: &str,
    context_set: &HashSet<String>,
    anchor_ns: i64,
    include_superseded: bool,
    superseded: &HashMap<String, String>,
) -> (f32, String) {
    let id = meta.id.as_str();
    let dt = (mem.time.absolute_ns as i128 - anchor_ns as i128).abs() as f64;
    let narrative_proximity = 1.0 / (1.0 + dt / DAY_NS_F64);
    let time_score = narrative_proximity as f32 * 3.0;

    let overlap = mem.space.containers.iter().filter(|c| context_set.contains(*c)).count();
    let space_score = overlap as f32 * 2.0;

    let eff_energy = store.effective_energy(id, mem.potential_energy);
    let energy_score = eff_energy * 2.0;

    let mut body_emotion_score = 0.0f32;
    if !mem.bodies.is_empty() {
        body_emotion_score += 2.0;
    }
    if !mem.emotion.is_empty() {
        body_emotion_score += 1.0;
    }

    let memory_text: String = mem.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join(" ");
    let (matched_tokens, ratio) = lexical_overlap(query, &memory_text);
    let text_score = ratio * 0.5;

    let mut score = time_score + space_score + energy_score + body_emotion_score + text_score;

    let sup_via_map = superseded.get(id).cloned();
    let sup_via_link = meta
        .links
        .iter()
        .find(|l| l.link_type == "superseded_by")
        .map(|l| l.target.clone());
    let sup_id = sup_via_map.or(sup_via_link);
    let is_target = sup_id.is_some() || meta.status == "superseded";
    let mut reasons: Vec<String> = Vec::new();
    if include_superseded && is_target {
        score *= 0.3;
        if let Some(sid) = &sup_id {
            reasons.push(format!("已被 {} 取代(×0.3)", &sid[..sid.len().min(8)]));
        } else {
            reasons.push("已被取代(×0.3)".to_string());
        }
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
    (score, why)
}

fn sense_trigger(mem: &Memory, meta: Option<&RecordMeta>, sense_set: &HashSet<String>) -> (usize, f32, Vec<String>) {
    let mut count = 0usize;
    let mut intensity = 0.0f32;
    let mut matched: Vec<String> = Vec::new();
    for s in &mem.senses {
        let key = s.impression.trim();
        if sense_set.contains(key) {
            count += 1;
            if s.intensity > intensity {
                intensity = s.intensity;
            }
            if !matched.iter().any(|x| x == key) {
                matched.push(key.to_string());
            }
        }
    }
    if let Some(meta) = meta {
        for a in &meta.anchors {
            if a.ns == "sensory" && sense_set.contains(a.key.trim()) {
                let key = a.key.trim();
                if !mem.senses.iter().any(|s| s.impression.trim() == key) {
                    count += 1;
                }
                if a.weight > intensity {
                    intensity = a.weight;
                }
                if !matched.iter().any(|x| x == key) {
                    matched.push(key.to_string());
                }
            }
        }
    }
    (count, intensity, matched)
}

fn sense_match(mem: &Memory, meta: &RecordMeta, senses: &[String], anchor_ns: i64) -> (usize, f32, i128, Vec<String>) {
    let sense_set: HashSet<String> = senses.iter().cloned().collect();
    let (count, intensity, matched) = sense_trigger(mem, Some(meta), &sense_set);
    let dist = (mem.time.absolute_ns as i128 - anchor_ns as i128).abs();
    (count, intensity, dist, matched)
}

#[allow(clippy::too_many_arguments)]
fn base_score_for_mode(
    store: &Store,
    mode: &str,
    mem: &Memory,
    meta: &RecordMeta,
    query: &str,
    narrative_ctx: &Option<NarrativeCtx>,
    anchor_senses: &[String],
    anchor_ns: i64,
    req: &RecallRequestV2,
    superseded: &HashMap<String, String>,
) -> (f32, String) {
    match mode {
        "narrative" | "search" => match narrative_ctx {
            Some(ctx) => narrative_score(
                store,
                mem,
                meta,
                query,
                &ctx.context_set,
                ctx.anchor_ns,
                req.include_superseded,
                superseded,
            ),
            None => (0.0, "候选补入".to_string()),
        },
        "constraint" => {
            let floor = mem.energy_floor;
            (floor, format!("候选补入; 约束 floor={:.2}", floor))
        }
        "anchor" => {
            let (count, intensity, dist, matched) = sense_match(mem, meta, anchor_senses, anchor_ns);
            let prox = 1.0 / (1.0 + dist as f64 / DAY_NS_F64);
            let score = count as f32 * 100.0 + intensity * 10.0 + prox as f32;
            let why = if count > 0 {
                format!("候选补入; 感官命中{}个({})", count, matched.join("/"))
            } else {
                "候选补入(anchor mode)".to_string()
            };
            (score, why)
        }
        _ => (0.0, format!("候选补入({} mode)", mode)),
    }
}

fn append_why(why: &str, note: &str) -> String {
    if why.is_empty() || why == "无特别匹配" {
        note.to_string()
    } else {
        format!("{why}; {note}")
    }
}

fn hint_units(h: &Hints) -> Vec<(HintKind, String)> {
    let mut out = Vec::new();
    for t in &h.terms {
        let s = t.trim();
        if !s.is_empty() {
            out.push((HintKind::Term, s.to_string()));
        }
    }
    for e in &h.entities {
        let s = e.trim();
        if !s.is_empty() {
            out.push((HintKind::Entity, s.to_string()));
        }
    }
    for g in &h.tags {
        let s = g.trim();
        if !s.is_empty() {
            out.push((HintKind::Tag, s.to_string()));
        }
    }
    out
}

fn hint_matched(text: &str, meta: &RecordMeta, units: &[(HintKind, String)]) -> usize {
    let lower_text = text.to_lowercase();
    let mut matched = 0usize;
    for (kind, value) in units {
        let lv = value.to_lowercase();
        let hit = match kind {
            HintKind::Term | HintKind::Entity => lexical_overlap(value, text).0 > 0 || lower_text.contains(&lv),
            HintKind::Tag => {
                let tag_hit = meta.tags.iter().any(|tag| {
                    let tl = tag.to_lowercase();
                    tl == lv || tl.ends_with(&format!(":{lv}"))
                });
                let anchor_hit = meta
                    .anchors
                    .iter()
                    .any(|a| a.key.eq_ignore_ascii_case(value) || a.ns.eq_ignore_ascii_case(value));
                tag_hit || anchor_hit
            }
        };
        if hit {
            matched += 1;
        }
    }
    matched
}

// ── generic filter ──

fn passes_generic(
    mode: &str,
    meta: &RecordMeta,
    req: &RecallRequestV2,
    superseded: &HashMap<String, String>,
    id: &str,
) -> bool {
    match meta.status.as_str() {
        "active" => {}
        "superseded" => {
            if !req.include_superseded {
                return false;
            }
        }
        "archived" => {
            if !req.include_archived {
                return false;
            }
        }
        "inbox" | "quarantined" => {
            if !req.include_inbox {
                return false;
            }
        }
        _ => return false,
    }
    if meta.is_inbox() && !req.include_inbox {
        return false;
    }
    if meta.kind == "capture" && !req.include_inbox {
        return false;
    }
    if meta.is_derived() && !req.include_derived {
        return false;
    }
    if meta.kind == "supersession" && (!req.include_superseded || mode == "constraint") {
        return false;
    }
    if !req.include_superseded {
        let sup = superseded.contains_key(id)
            || meta.links.iter().any(|l| l.link_type == "superseded_by")
            || meta.status == "superseded";
        if sup {
            return false;
        }
    }
    if !req.kinds.is_empty() && !req.kinds.iter().any(|k| k == &meta.kind) {
        return false;
    }
    if let Some(tl) = req.timeline.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && meta.time.occurred.timeline != tl
    {
        return false;
    }
    if !req.anchors.is_empty() {
        let all = req
            .anchors
            .iter()
            .all(|a| meta.anchors.iter().any(|ma| ma.ns == a.ns && ma.key == a.key));
        if !all {
            return false;
        }
    }
    if let Some(t) = req.as_of_ns
        && !meta.time.valid.contains(t)
    {
        return false;
    }
    true
}

// ── ordering comparators ──

fn cmp_relevance(a: &Cand, b: &Cand) -> CmpOrdering {
    b.score
        .total_cmp(&a.score)
        .then_with(|| b.memory.time.absolute_ns.cmp(&a.memory.time.absolute_ns))
        .then_with(|| a.meta.id.cmp(&b.meta.id))
}

fn cmp_chrono(a: &Cand, b: &Cand) -> CmpOrdering {
    a.memory
        .time
        .absolute_ns
        .cmp(&b.memory.time.absolute_ns)
        .then_with(|| a.meta.id.cmp(&b.meta.id))
}

fn cmp_recent_first(a: &Cand, b: &Cand) -> CmpOrdering {
    b.memory
        .time
        .absolute_ns
        .cmp(&a.memory.time.absolute_ns)
        .then_with(|| b.meta.id.cmp(&a.meta.id))
}

fn cmp_constraint_brief(a: &Cand, b: &Cand) -> CmpOrdering {
    tier_rank_opt(a.meta.tier.as_deref())
        .cmp(&tier_rank_opt(b.meta.tier.as_deref()))
        .then_with(|| b.meta.retention.floor.total_cmp(&a.meta.retention.floor))
        .then_with(|| b.meta.version.updated_at_ns.cmp(&a.meta.version.updated_at_ns))
        .then_with(|| a.meta.id.cmp(&b.meta.id))
}

/// Constraint tier priority for brief/constraint-mode ordering: always < scoped < reference.
fn tier_rank_opt(tier: Option<&str>) -> u8 {
    match tier {
        Some("always") => 0,
        Some("reference") => 2,
        _ => 1,
    }
}

fn cmp_anchor_kernel(a: &Cand, b: &Cand) -> CmpOrdering {
    let (ac, ai, ad) = a.anchor_key.unwrap_or((0, 0.0, 0));
    let (bc, bi, bd) = b.anchor_key.unwrap_or((0, 0.0, 0));
    bc.cmp(&ac)
        .then_with(|| bi.total_cmp(&ai))
        .then_with(|| ad.cmp(&bd))
        .then_with(|| b.memory.time.absolute_ns.cmp(&a.memory.time.absolute_ns))
        .then_with(|| a.meta.id.cmp(&b.meta.id))
}

fn extra_indices(cands: &[Cand], stream: &[usize]) -> Vec<usize> {
    let s: HashSet<usize> = stream.iter().copied().collect();
    let mut out: Vec<usize> = (0..cands.len()).filter(|i| !s.contains(i)).collect();
    out.sort_by(|&a, &b| cmp_relevance(&cands[a], &cands[b]));
    out
}

// ── item building / grouping ──

fn build_item(cand: &Cand, req: &RecallRequestV2) -> PipelineItem {
    let full_text = text_of_memory(&cand.memory);
    let max_chars = req.max_chars_per_item;
    let (returned_text, text_truncated) = if max_chars > 0 && full_text.chars().count() > max_chars {
        let cut: String = full_text.chars().take(max_chars.saturating_sub(1)).collect();
        (format!("{cut}…"), true)
    } else {
        (full_text, false)
    };
    let mut mem = cand.memory.clone();
    if text_truncated {
        mem.events = vec![Event {
            time_offset_ns: 0,
            what: returned_text.clone(),
            who: None,
            to: None,
            with: None,
            senses: Vec::new(),
        }];
    }
    let tokens = estimate_token_count(&returned_text);
    PipelineItem {
        memory: mem,
        meta: cand.meta.clone(),
        why: cand.why.clone(),
        lanes: cand.lanes.clone(),
        score: cand.score,
        tokens,
        text_truncated,
    }
}

fn group_key_for(item: &PipelineItem, group_by: &str, request_containers: &[String]) -> String {
    match group_by {
        "kind" => item.meta.kind.clone(),
        "timeline" => item.meta.time.occurred.timeline.clone(),
        _ => {
            if let Some(tag) = item
                .meta
                .tags
                .iter()
                .find(|t| request_containers.iter().any(|c| c == *t))
            {
                tag.clone()
            } else if let Some(tag) = item.meta.tags.first() {
                tag.clone()
            } else {
                "untagged".to_string()
            }
        }
    }
}

fn build_groups(items: &[PipelineItem], group_by: &str, request_containers: &[String]) -> Vec<GroupOut> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, it) in items.iter().enumerate() {
        let k = group_key_for(it, group_by, request_containers);
        if !map.contains_key(&k) {
            order.push(k.clone());
        }
        map.entry(k).or_default().push(idx);
    }
    let mut out: Vec<GroupOut> = Vec::new();
    for k in order {
        let idxs = map.remove(&k).unwrap_or_default();
        let ids: Vec<String> = idxs.iter().map(|&i| items[i].meta.id.clone()).collect();
        let mut min = i64::MAX;
        let mut max = i64::MIN;
        for &i in &idxs {
            let t = items[i].memory.time.absolute_ns;
            if t < min {
                min = t;
            }
            if t > max {
                max = t;
            }
        }
        out.push(GroupOut {
            key: k,
            count: ids.len(),
            ids,
            time_range: if idxs.is_empty() { None } else { Some((min, max)) },
        });
    }
    out
}

// ── cursor helpers ──

fn pos_key(mode: &str, c: &Cand) -> i64 {
    match mode {
        "recent" => -(c.cache_index as i64),
        _ => c.seq as i64,
    }
}

fn encode_cursor(stream_kind: StreamOrder, order_echo: &str, mode: &str, rank: &str, c: &Cand) -> String {
    let (k, t) = match stream_kind {
        StreamOrder::Chrono | StreamOrder::RecentFirst => (c.memory.time.absolute_ns, 0i64),
        StreamOrder::Relevance => (c.score.to_bits() as i64, c.memory.time.absolute_ns),
        StreamOrder::ConstraintBrief => (c.meta.retention.floor.to_bits() as i64, c.meta.version.updated_at_ns),
        StreamOrder::Pos => (pos_key(mode, c), 0i64),
    };
    let payload = json!({
        "v": 1,
        "m": mode,
        "rk": rank,
        "o": order_echo,
        "kind": stream_kind.code(),
        "k": k,
        "id": c.meta.id,
        "t": t,
        "tr": tier_rank_opt(c.meta.tier.as_deref()),
    });
    hex_encode(payload.to_string().as_bytes())
}

fn decode_cursor(
    raw: &str,
    stream_kind: StreamOrder,
    order_echo: &str,
    mode: &str,
    rank: &str,
    warnings: &mut Vec<String>,
) -> Option<CursorData> {
    let Some(bytes) = hex_decode(raw) else {
        warnings.push(
            "cursor: invalid hex cursor (ignored); expected an opaque cursor from a previous next_cursor".to_string(),
        );
        return None;
    };
    let v: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => {
            warnings.push("cursor: invalid JSON cursor (ignored)".to_string());
            return None;
        }
    };
    let kind_s = v.get("kind").and_then(Value::as_str).unwrap_or("");
    let Some(k) = v.get("k").and_then(Value::as_i64) else {
        warnings.push("cursor: missing k (ignored)".to_string());
        return None;
    };
    let Some(id) = v.get("id").and_then(Value::as_str) else {
        warnings.push("cursor: missing id (ignored)".to_string());
        return None;
    };
    let t = v.get("t").and_then(Value::as_i64).unwrap_or(0);
    let tr = v.get("tr").and_then(Value::as_u64).unwrap_or(1).min(2) as u8;
    if kind_s != stream_kind.code()
        || v.get("m").and_then(Value::as_str) != Some(mode)
        || v.get("rk").and_then(Value::as_str) != Some(rank)
        || v.get("o").and_then(Value::as_str) != Some(order_echo)
    {
        warnings.push("cursor: cursor does not match current mode/rank/order; ignored".to_string());
        return None;
    }
    Some(CursorData {
        k,
        id: id.to_string(),
        t,
        tr,
    })
}

fn cursor_skips(c: &Cand, mode: &str, kind: StreamOrder, cur: &CursorData) -> bool {
    match kind {
        StreamOrder::Chrono => (c.memory.time.absolute_ns, c.meta.id.as_str()) <= (cur.k, cur.id.as_str()),
        StreamOrder::RecentFirst => (c.memory.time.absolute_ns, c.meta.id.as_str()) >= (cur.k, cur.id.as_str()),
        StreamOrder::Relevance => {
            let cs = f32::from_bits(cur.k as u32);
            match c.score.total_cmp(&cs) {
                CmpOrdering::Greater => true,
                CmpOrdering::Less => false,
                CmpOrdering::Equal => match c.memory.time.absolute_ns.cmp(&cur.t) {
                    CmpOrdering::Greater => true,
                    CmpOrdering::Less => false,
                    CmpOrdering::Equal => c.meta.id.as_str() <= cur.id.as_str(),
                },
            }
        }
        StreamOrder::ConstraintBrief => {
            let ctr = tier_rank_opt(c.meta.tier.as_deref());
            if ctr != cur.tr {
                return ctr < cur.tr;
            }
            let cf = f32::from_bits(cur.k as u32);
            match c.meta.retention.floor.total_cmp(&cf) {
                CmpOrdering::Greater => true,
                CmpOrdering::Less => false,
                CmpOrdering::Equal => match c.meta.version.updated_at_ns.cmp(&cur.t) {
                    CmpOrdering::Greater => true,
                    CmpOrdering::Less => false,
                    CmpOrdering::Equal => c.meta.id.as_str() <= cur.id.as_str(),
                },
            }
        }
        StreamOrder::Pos => pos_key(mode, c) <= cur.k,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi = hex_val(bytes[i])?;
        let lo = hex_val(bytes[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

// ── misc helpers ──

fn meta_for(metas: &HashMap<String, RecordMeta>, m: &Memory, now: i64) -> RecordMeta {
    let id = m.id.to_string();
    metas
        .get(&id)
        .cloned()
        .unwrap_or_else(|| envelope_from_legacy(m, now, None, "legacy").meta())
}

fn time_window(anchor_ns: i64, days: i64) -> Option<(i64, i64)> {
    if days <= 0 {
        return None;
    }
    let span = days as i128 * 86_400_000_000_000_i128;
    let a = anchor_ns as i128;
    let from = (a - span).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    let to = (a + span).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    Some((from, to))
}

fn anchor_chapter_from_cache(cache: &[Memory], context_containers: &[String]) -> Option<i64> {
    let mut best: Option<(i64, i64)> = None;
    for m in cache {
        if !m.anchors_narrative_time() {
            continue;
        }
        let Some(ch) = m.chapter_number() else {
            continue;
        };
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
}

#[allow(clippy::too_many_arguments)]
fn make_filter(
    req: &RecallRequestV2,
    mode: &str,
    rank: &str,
    order: &str,
    effective_budget: Option<usize>,
    group_by: Option<&str>,
    hybrid_enabled: bool,
    anchor_ns: i64,
    anchor_source_code: &str,
) -> Value {
    json!({
        "mode": mode,
        "rank": rank,
        "order": order,
        "query_present": !req.query.trim().is_empty(),
        "containers": req.containers,
        "kinds": req.kinds,
        "timeline": req.timeline,
        "anchors": req.anchors,
        "as_of_ns": req.as_of_ns,
        "include_superseded": req.include_superseded,
        "include_archived": req.include_archived,
        "include_derived": req.include_derived,
        "include_inbox": req.include_inbox,
        "top_k": req.top_k,
        "token_budget": effective_budget,
        "max_chars_per_item": req.max_chars_per_item,
        "group_by": group_by,
        "expand_links": req.expand_links,
        "hybrid": hybrid_enabled,
        "narrative_span_days": req.narrative_span_days,
        "chapter_span": req.chapter_span,
        "min_energy": req.min_energy,
        "dimensions": req.dimensions,
        "persons": req.persons,
        "locations": req.locations,
        "objects": req.objects,
        "senses": req.senses,
        "ids": req.ids,
        "link_types": req.link_types,
        "depth": req.depth,
        "candidate_ids": req.candidate_ids,
        "cursor": req.cursor,
        "hints": req.hints,
        "anchor_override_ns": req.anchor_override_ns,
        "anchor_ns": anchor_ns,
        "anchor_source_code": anchor_source_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip_and_reject_bad() {
        let bytes = vec![0u8, 1, 15, 16, 127, 128, 254, 255];
        let s = hex_encode(&bytes);
        assert_eq!(s, "00010f107f80feff");
        assert_eq!(hex_decode(&s).unwrap(), bytes);
        assert!(hex_decode("0").is_none());
        assert!(hex_decode("zz").is_none());
        assert!(hex_decode("00zz").is_none());
    }

    #[test]
    fn time_window_zero_means_unlimited() {
        assert!(time_window(100, 0).is_none());
        assert!(time_window(100, -5).is_none());
        let (from, to) = time_window(1_000_000_000_000_000_000, 1).unwrap();
        assert!(from < 1_000_000_000_000_000_000 && to > 1_000_000_000_000_000_000);
    }

    #[test]
    fn cursor_envelope_carries_kind_and_checks_mismatch() {
        // minimal Cand for cursor encoding
        let m = Memory::from_text("hello");
        let env = envelope_from_legacy(&m, 123, None, "legacy");
        let c = Cand {
            meta: env.meta(),
            memory: m,
            text: "hello".into(),
            score: 1.0,
            why: "x".into(),
            lanes: vec!["narrative".into()],
            anchor_key: None,
            cache_index: 0,
            seq: 0,
        };
        let cur = encode_cursor(StreamOrder::Relevance, "relevance", "narrative", "relevance", &c);
        let mut w = Vec::new();
        let dec = decode_cursor(
            &cur,
            StreamOrder::Relevance,
            "relevance",
            "narrative",
            "relevance",
            &mut w,
        )
        .unwrap();
        assert!(w.is_empty());
        assert_eq!(dec.id, env.id);
        assert_eq!(dec.k, 1.0f32.to_bits() as i64);
        // mismatched order → warning + None
        let mut w2 = Vec::new();
        assert!(
            decode_cursor(
                &cur,
                StreamOrder::Chrono,
                "chronological",
                "narrative",
                "relevance",
                &mut w2
            )
            .is_none()
        );
        assert!(w2.iter().any(|s| s.contains("does not match")));
        // invalid hex → warning + None
        let mut w3 = Vec::new();
        assert!(
            decode_cursor(
                "not-hex",
                StreamOrder::Chrono,
                "chronological",
                "narrative",
                "structural",
                &mut w3
            )
            .is_none()
        );
        assert!(w3.iter().any(|s| s.contains("invalid hex")));
    }
}
