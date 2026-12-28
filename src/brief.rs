//! Constraint brief (v2.0 §4) — tiered, token-budgeted, deterministic constraint packing.
//!
//! A brief is a **rendered view** over raw constraint records, never a replacement:
//! every included line keeps its record id and tier, every excluded constraint is
//! reported in `stale` or `omitted` with a machine-readable reason, and the whole
//! output is reproducible for identical store state + request.
//!
//! Tiers (`kind=constraint` records, `status=active`):
//!
//! | tier | selection | budget |
//! |---|---|---|
//! | `always` | all (subject to `always_budget`, dedupe, and `max_items`) | `always_budget` |
//! | `scoped` | `scope_tags` empty, or record has no tags (global), or tag intersection | remaining `token_budget` |
//! | `reference` | only when `include_reference=true` | remaining `token_budget` |
//!
//! Deterministic order: tier priority (`always` → `scoped` → `reference`), then
//! `floor` desc, `updated_at_ns` desc, `id` asc. Stale constraints
//! (`valid.to_ns < now` or `retention.review_by_ns < now`) never enter the brief
//! text: they are listed in `BriefOutput::stale` and in `omitted` with
//! reason `stale`. Duplicate `content_hash` entries keep the higher tier only.
//!
//! Text format: a title line `# Constraints brief` followed by one line per item,
//! `[<id>] (<tier>) <text>`. `BriefItem::text` is the raw constraint text while
//! `BriefItem::tokens` is the estimated budget cost of the rendered line
//! (including the `[id] (tier) ` prefix), so the budget math is transparent.
//! `used_tokens` is `estimate_tokens(brief).tokens` (title included).

use crate::schema::{RecordEnvelope, content_hash, text_of_memory};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Default total token budget for a brief.
pub const DEFAULT_TOKEN_BUDGET: usize = 1200;
/// Default token budget reserved for `always` constraints.
pub const DEFAULT_ALWAYS_BUDGET: usize = 400;
/// Default maximum number of items in a brief.
pub const DEFAULT_MAX_ITEMS: usize = 64;
/// Token estimate method identifier (stable contract string).
pub const TOKEN_ESTIMATE_METHOD: &str = "heuristic-v1";
/// Title line of the rendered brief.
pub const BRIEF_TITLE: &str = "# Constraints brief";

/// Omitted reason: did not fit the remaining token budget.
pub const REASON_BUDGET: &str = "budget";
/// Omitted reason: reference-tier constraint and `include_reference=false`.
pub const REASON_REFERENCE_NOT_INCLUDED: &str = "reference_not_included";
/// Omitted reason: stale (`valid_to_ns < now` or `review_by_ns < now`).
pub const REASON_STALE: &str = "stale";
/// Omitted reason: `max_items` reached.
pub const REASON_MAX_ITEMS: &str = "max_items";
/// Omitted reason: derived record and `include_derived=false`.
pub const REASON_DERIVED: &str = "derived";

/// Request for `compile_brief`. All fields have defaults matching the v2 contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BriefRequest {
    /// Total token budget (title + lines); default 1200.
    pub token_budget: usize,
    /// Token budget for `always` items; default 400 (capped by `token_budget`).
    pub always_budget: usize,
    /// Include `reference` tier constraints (last, remaining budget); default false.
    pub include_reference: bool,
    /// Scope tags to match `scoped` constraints; empty = all; a constraint with
    /// empty tags is treated as global and always qualifies; default empty.
    pub scope_tags: Vec<String>,
    /// Override "now" for stale checks (tests / replay); default wall clock.
    pub now_ns: Option<i64>,
    /// Maximum items in the brief; default 64.
    pub max_items: usize,
    /// Include derived constraints (`derived_from` link); default false.
    pub include_derived: bool,
}

impl Default for BriefRequest {
    fn default() -> Self {
        Self {
            token_budget: DEFAULT_TOKEN_BUDGET,
            always_budget: DEFAULT_ALWAYS_BUDGET,
            include_reference: false,
            scope_tags: Vec::new(),
            now_ns: None,
            max_items: DEFAULT_MAX_ITEMS,
            include_derived: false,
        }
    }
}

/// Token estimate with an explicit method tag.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenEstimate {
    /// Always `heuristic-v1` in v2.0.
    pub method: String,
    /// Estimated token count.
    pub tokens: usize,
}

/// Heuristic token estimate (deterministic, zero dependency):
/// CJK characters ≈ 1 token each, other characters ≈ ceil(n / 4); non-empty text
/// is always at least 1 token.
///
/// "Other" counts every non-CJK character that is not whitespace? No — the
/// contract says CJK≈1/字, 其他 ceil(n/4). We count **all** non-CJK characters
/// (including whitespace and punctuation) in `n` for the ceil(n/4) bucket, then
/// add one token per CJK character, and clamp non-empty input to >= 1.
pub fn estimate_tokens(text: &str) -> TokenEstimate {
    let tokens = estimate_token_count(text);
    TokenEstimate {
        method: TOKEN_ESTIMATE_METHOD.to_string(),
        tokens,
    }
}

/// Convenience: token count only (`estimate_tokens(text).tokens`).
pub fn estimate_token_count(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let mut cjk = 0usize;
    let mut other = 0usize;
    for c in text.chars() {
        if is_cjk(c) {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    let other_tokens = other.div_ceil(4);
    (cjk + other_tokens).max(1)
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

/// One included (or stale) constraint item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefItem {
    pub id: String,
    /// `always` | `scoped` | `reference`.
    pub tier: String,
    /// Raw constraint text (without the `[id] (tier) ` prefix).
    pub text: String,
    /// Estimated budget cost of the rendered line `[id] (tier) text`.
    pub tokens: usize,
    /// Envelope kind (`constraint`).
    pub kind: String,
    /// Constraint tags (container projection).
    pub tags: Vec<String>,
    /// Retention/energy floor.
    pub floor: f32,
    /// True for entries in `BriefOutput::stale` (never part of the brief text).
    pub stale: bool,
    /// `valid.to_ns` when set (visibility expiry).
    pub expires_at_ns: Option<i64>,
    /// Envelope revision.
    pub revision: u64,
}

/// A constraint that did not make it into the brief, with a visible reason.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmittedItem {
    pub id: String,
    pub tier: String,
    /// `budget` | `reference_not_included` | `stale` | `max_items` | `derived`.
    pub reason: String,
    /// Estimated line cost (what would have been spent).
    pub tokens: usize,
}

/// Partition counts for a brief, for visibility without scanning `items`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BriefCounts {
    /// Eligible (fresh, deduped, in-scope) constraints considered for the brief.
    pub candidates: usize,
    /// `always` items included in the brief.
    pub always: usize,
    /// `scoped` items included in the brief.
    pub scoped: usize,
    /// `reference` items included in the brief.
    pub reference: usize,
    /// Total `omitted` entries (all reasons).
    pub omitted: usize,
    /// Stale entries (also present in `omitted` with reason `stale`).
    pub stale: usize,
    /// Duplicate `content_hash` records dropped in favour of a higher tier.
    pub deduplicated: usize,
}

/// Output of `compile_brief`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefOutput {
    /// Rendered brief: title line + `[id] (tier) text` lines.
    pub brief: String,
    /// Included items, in brief order.
    pub items: Vec<BriefItem>,
    /// Stale constraints excluded from the brief (never silently dropped).
    pub stale: Vec<BriefItem>,
    /// Excluded constraints with visible reasons.
    pub omitted: Vec<OmittedItem>,
    /// Echo of the total token budget (`req.token_budget`).
    pub budget: usize,
    /// `estimate_tokens(brief).tokens`.
    pub used_tokens: usize,
    /// Token estimate method + `used_tokens`.
    pub token_estimate: TokenEstimate,
    /// True when at least one constraint was omitted due to `budget` or `max_items`.
    pub truncated: bool,
    /// Partition counts.
    pub counts: BriefCounts,
    /// IDs of included items (= `items.iter().map(|i| i.id)`), for expansion.
    pub expand: Vec<String>,
    /// Wall clock (or `req.now_ns`) used for stale checks and timestamps.
    pub generated_at_ns: i64,
}

fn tier_rank(tier: &str) -> u8 {
    match tier {
        "always" => 0,
        "reference" => 2,
        _ => 1,
    }
}

fn normalized_tier(tier: Option<&str>) -> String {
    match tier {
        Some(t) if t == "always" || t == "reference" || t == "scoped" => t.to_string(),
        _ => "scoped".to_string(),
    }
}

struct Candidate {
    env: RecordEnvelope,
    tier: String,
    text: String,
    line: String,
    line_tokens: usize,
    floor: f32,
    updated_at_ns: i64,
    content_hash: String,
    stale: bool,
}

impl Candidate {
    fn item(&self, stale: bool) -> BriefItem {
        BriefItem {
            id: self.env.id.clone(),
            tier: self.tier.clone(),
            text: self.text.clone(),
            tokens: self.line_tokens,
            kind: self.env.kind.clone(),
            tags: self.env.tags.clone(),
            floor: self.floor,
            stale,
            expires_at_ns: self.env.time.valid.to_ns,
            revision: self.env.version.revision,
        }
    }

    /// Deterministic sort key: floor desc, updated desc, id asc.
    fn cmp_priority(&self, other: &Self) -> std::cmp::Ordering {
        other
            .floor
            .total_cmp(&self.floor)
            .then_with(|| other.updated_at_ns.cmp(&self.updated_at_ns))
            .then_with(|| self.env.id.cmp(&other.env.id))
    }
}

fn render_line(id: &str, tier: &str, text: &str) -> String {
    format!("[{id}] ({tier}) {text}")
}

/// Compile a constraint brief from the store. Pure read; no mutation, no LLM,
/// deterministic for identical store state + request.
pub fn compile_brief(store: &Store, req: &BriefRequest) -> BriefOutput {
    let now = req.now_ns.unwrap_or_else(crate::schema::now_ns);
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut derived_omitted: Vec<OmittedItem> = Vec::new();

    for env in store.all_records() {
        if env.kind != "constraint" || env.status != "active" {
            continue;
        }
        let tier = normalized_tier(env.tier.as_deref());
        let text = text_of_memory(&env.content);
        let line = render_line(&env.id, &tier, &text);
        let line_tokens = estimate_token_count(&line);
        let stale =
            env.time.valid.to_ns.is_some_and(|t| t < now) || env.retention.review_by_ns.is_some_and(|t| t < now);
        let derived = env.links.iter().any(|l| l.link_type == "derived_from");
        let ch = if env.version.content_hash.is_empty() {
            content_hash(&env.content)
        } else {
            env.version.content_hash.clone()
        };
        if derived && !req.include_derived {
            derived_omitted.push(OmittedItem {
                id: env.id.clone(),
                tier,
                reason: REASON_DERIVED.to_string(),
                tokens: line_tokens,
            });
            continue;
        }
        candidates.push(Candidate {
            floor: env.retention.floor,
            updated_at_ns: env.version.updated_at_ns,
            content_hash: ch,
            tier,
            text,
            line,
            line_tokens,
            stale,
            env,
        });
    }

    // Deterministic base ordering before partition.
    candidates.sort_by(|a, b| a.cmp_priority(b));

    // Stale first (and deduped by content_hash across tiers so a stale duplicate
    // does not shadow a fresh one).
    let (mut stale_candidates, fresh_candidates): (Vec<Candidate>, Vec<Candidate>) =
        candidates.into_iter().partition(|c| c.stale);

    // Dedupe fresh candidates by content_hash: keep higher tier, then priority.
    let mut deduped: Vec<Candidate> = Vec::new();
    let mut by_hash: HashMap<String, usize> = HashMap::new();
    let mut deduplicated = 0usize;
    for c in fresh_candidates {
        match by_hash.get(&c.content_hash) {
            Some(&idx) => {
                let existing_rank = tier_rank(&deduped[idx].tier);
                let new_rank = tier_rank(&c.tier);
                if new_rank < existing_rank {
                    deduped[idx] = c;
                }
                deduplicated += 1;
            }
            None => {
                by_hash.insert(c.content_hash.clone(), deduped.len());
                deduped.push(c);
            }
        }
    }

    // Stale dedupe (same content_hash keeps higher tier) — visible in output.stale.
    let mut stale_deduped: Vec<Candidate> = Vec::new();
    let mut stale_by_hash: HashMap<String, usize> = HashMap::new();
    for c in stale_candidates.drain(..) {
        match stale_by_hash.get(&c.content_hash) {
            Some(&idx) => {
                if tier_rank(&c.tier) < tier_rank(&stale_deduped[idx].tier) {
                    stale_deduped[idx] = c;
                }
            }
            None => {
                stale_by_hash.insert(c.content_hash.clone(), stale_deduped.len());
                stale_deduped.push(c);
            }
        }
    }
    stale_deduped.sort_by(|a, b| {
        tier_rank(&a.tier)
            .cmp(&tier_rank(&b.tier))
            .then_with(|| a.cmp_priority(b))
    });

    // Scope filter for scoped tier: empty scope_tags → all; empty tags → global; else intersection.
    let scope_set: std::collections::HashSet<&str> = req.scope_tags.iter().map(String::as_str).collect();
    let in_scope = |c: &Candidate| -> bool {
        if c.tier != "scoped" || scope_set.is_empty() || c.env.tags.is_empty() {
            return true;
        }
        c.env.tags.iter().any(|t| scope_set.contains(t.as_str()))
    };
    deduped.retain(in_scope);

    // Partition into eligible buckets.
    let mut always: Vec<Candidate> = Vec::new();
    let mut scoped: Vec<Candidate> = Vec::new();
    let mut reference: Vec<Candidate> = Vec::new();
    let mut reference_omitted: Vec<Candidate> = Vec::new();
    for c in deduped {
        match c.tier.as_str() {
            "always" => always.push(c),
            "reference" => {
                if req.include_reference {
                    reference.push(c);
                } else {
                    reference_omitted.push(c);
                }
            }
            _ => scoped.push(c),
        }
    }
    always.sort_by(|a, b| a.cmp_priority(b));
    scoped.sort_by(|a, b| a.cmp_priority(b));
    reference.sort_by(|a, b| a.cmp_priority(b));
    reference_omitted.sort_by(|a, b| a.cmp_priority(b));

    let candidates_count = always.len() + scoped.len() + reference.len();

    let mut omitted: Vec<OmittedItem> = Vec::new();
    omitted.extend(derived_omitted);
    for c in &stale_deduped {
        omitted.push(OmittedItem {
            id: c.env.id.clone(),
            tier: c.tier.clone(),
            reason: REASON_STALE.to_string(),
            tokens: c.line_tokens,
        });
    }
    for c in &reference_omitted {
        omitted.push(OmittedItem {
            id: c.env.id.clone(),
            tier: c.tier.clone(),
            reason: REASON_REFERENCE_NOT_INCLUDED.to_string(),
            tokens: c.line_tokens,
        });
    }

    // Budget packing on the rendered brief (title included).
    let mut brief = BRIEF_TITLE.to_string();
    let mut items: Vec<BriefItem> = Vec::new();
    let max_items = req.max_items;
    let always_cap = req.always_budget.min(req.token_budget);
    let mut always_used = 0usize;
    let mut truncated = false;

    let try_push = |c: &Candidate,
                    limit: usize,
                    always_budget_limit: Option<usize>,
                    brief: &mut String,
                    items: &mut Vec<BriefItem>,
                    always_used: &mut usize|
     -> Result<(), &'static str> {
        if items.len() >= max_items {
            return Err(REASON_MAX_ITEMS);
        }
        let tentative = if items.is_empty() {
            format!("{BRIEF_TITLE}\n{}", c.line)
        } else {
            format!("{brief}\n{}", c.line)
        };
        let tentative_tokens = estimate_token_count(&tentative);
        if tentative_tokens > limit {
            return Err(REASON_BUDGET);
        }
        if let Some(cap) = always_budget_limit
            && *always_used + c.line_tokens > cap
        {
            return Err(REASON_BUDGET);
        }
        *brief = tentative;
        if always_budget_limit.is_some() {
            *always_used += c.line_tokens;
        }
        items.push(c.item(false));
        Ok(())
    };

    for c in &always {
        match try_push(
            c,
            req.token_budget,
            Some(always_cap),
            &mut brief,
            &mut items,
            &mut always_used,
        ) {
            Ok(()) => {}
            Err(reason) => {
                truncated = true;
                omitted.push(OmittedItem {
                    id: c.env.id.clone(),
                    tier: c.tier.clone(),
                    reason: reason.to_string(),
                    tokens: c.line_tokens,
                });
            }
        }
    }
    for c in scoped.iter().chain(reference.iter()) {
        match try_push(c, req.token_budget, None, &mut brief, &mut items, &mut always_used) {
            Ok(()) => {}
            Err(reason) => {
                truncated = true;
                omitted.push(OmittedItem {
                    id: c.env.id.clone(),
                    tier: c.tier.clone(),
                    reason: reason.to_string(),
                    tokens: c.line_tokens,
                });
            }
        }
    }

    let used_tokens = estimate_token_count(&brief);
    let stale_items: Vec<BriefItem> = stale_deduped.iter().map(|c| c.item(true)).collect();
    let counts = BriefCounts {
        candidates: candidates_count,
        always: items.iter().filter(|i| i.tier == "always").count(),
        scoped: items.iter().filter(|i| i.tier == "scoped").count(),
        reference: items.iter().filter(|i| i.tier == "reference").count(),
        omitted: omitted.len(),
        stale: stale_items.len(),
        deduplicated,
    };
    let expand = items.iter().map(|i| i.id.clone()).collect();
    BriefOutput {
        brief,
        items,
        stale: stale_items,
        omitted,
        budget: req.token_budget,
        used_tokens,
        token_estimate: TokenEstimate {
            method: TOKEN_ESTIMATE_METHOD.to_string(),
            tokens: used_tokens,
        },
        truncated,
        counts,
        expand,
        generated_at_ns: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_ascii_ceil_quarter() {
        assert_eq!(estimate_token_count(""), 0);
        assert_eq!(estimate_token_count("a"), 1);
        assert_eq!(estimate_token_count("abcd"), 1);
        assert_eq!(estimate_token_count("abcde"), 2);
        assert_eq!(estimate_token_count("hello world"), 3);
        assert_eq!(estimate_tokens("abcd").method, "heuristic-v1");
    }

    #[test]
    fn estimate_cjk_one_per_char_plus_others() {
        assert_eq!(estimate_token_count("涩凉"), 2);
        assert_eq!(estimate_token_count("涩凉abc"), 2 + 1);
        assert_eq!(estimate_token_count("涩 ab"), 1 + 1);
        assert_eq!(estimate_token_count("   "), 1, "non-empty is always >= 1");
    }

    #[test]
    fn estimate_mixed_is_deterministic() {
        let a = estimate_tokens("约束：always tier 记住[abc]");
        let b = estimate_tokens("约束：always tier 记住[abc]");
        assert_eq!(a, b);
        assert!(a.tokens > 0);
    }
}
