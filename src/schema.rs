//! Schema v2 record envelope (JSON) + orthogonal axes + four-part time.
//!
//! v2 keeps the raw evidence as the single source of truth: the full legacy
//! `Memory` payload is embedded under `content` (JSON), while v2 adds
//! orthogonal axes around it: `kind × scope × time × retention × provenance × version`.
//! All other fields (`tags`, `anchors`, `time`, `id`) are index projections
//! derived from the same `Memory` at write time.

use crate::model::{Memory, MemoryType, PRECISION_WALLCLOCK, parse_chapter_number};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const SCHEMA_VERSION: u32 = 2;
pub const DATA_FORMAT_VERSION_V2: u32 = 2;
pub const CODEC_ID_V2: &str = "json-envelope-v2+crc32";

/// User-writable record kinds (orthogonal to memory_type).
pub const USER_KINDS: [&str; 6] = ["constraint", "decision", "event", "fact", "procedure", "reference"];
/// Engine-internal kinds.
pub const INTERNAL_KINDS: [&str; 2] = ["supersession", "capture"];
pub const TIERS: [&str; 3] = ["always", "scoped", "reference"];
pub const STATUSES: [&str; 8] = [
    "active",
    "superseded",
    "retracted",
    "archived",
    "tombstoned",
    "inbox",
    "quarantined",
    "rejected",
];
pub const LINK_TYPES: [&str; 7] = [
    "supersedes",
    "refines",
    "derived_from",
    "contradicts",
    "depends_on",
    "related",
    "superseded_by",
];
pub const AUTHORITIES: [&str; 5] = ["user", "user_confirmed", "project_policy", "agent", "auto_capture"];
pub const SOURCES: [&str; 8] = [
    "user_explicit",
    "user_confirmed",
    "agent_inferred",
    "imported_doc",
    "auto_capture",
    "system",
    "legacy",
    "agent",
];

pub const NS_PER_DAY: i64 = 86_400_000_000_000;

fn default_visibility() -> String {
    "project".to_string()
}
fn default_one() -> f32 {
    1.0
}
fn default_source() -> String {
    "agent_inferred".to_string()
}
fn default_authority() -> String {
    "agent".to_string()
}
fn default_actor() -> String {
    "agent".to_string()
}
fn default_policy() -> String {
    "standard".to_string()
}
fn default_decay_model() -> String {
    "reciprocal-30d".to_string()
}
fn default_half_life() -> i64 {
    30
}
fn default_revision() -> u64 {
    1
}
fn default_status() -> String {
    "active".to_string()
}
fn default_schema() -> u32 {
    SCHEMA_VERSION
}
fn default_clock() -> String {
    "unknown".to_string()
}
fn default_timeline() -> String {
    "narrative".to_string()
}
fn default_unit() -> String {
    "custom".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScopeV2 {
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub space: Option<String>,
    #[serde(default = "default_visibility")]
    pub visibility: String,
}

impl Default for ScopeV2 {
    fn default() -> Self {
        Self {
            user: None,
            project: None,
            space: None,
            visibility: default_visibility(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnchorV2 {
    pub ns: String,
    pub key: String,
    #[serde(default = "default_one")]
    pub weight: f32,
    #[serde(default)]
    pub source: Option<String>,
}

impl AnchorV2 {
    pub fn new(ns: &str, key: &str, weight: f32, source: Option<&str>) -> Self {
        Self {
            ns: ns.to_string(),
            key: key.to_string(),
            weight,
            source: source.map(str::to_string),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkV2 {
    #[serde(rename = "type")]
    pub link_type: String,
    pub target: String,
}

impl LinkV2 {
    pub fn new(link_type: &str, target: &str) -> Self {
        Self {
            link_type: link_type.to_string(),
            target: target.to_string(),
        }
    }
}

/// Occurrence time (fabula). `absolute_ns` is the sortable occurrence instant used by
/// recall/decay for legacy compatibility; `clock`/`timeline`/`ordinal`/`label` carry
/// the v2 semantics.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OccurredTime {
    #[serde(default = "default_clock")]
    pub clock: String,
    #[serde(default = "default_timeline")]
    pub timeline: String,
    #[serde(default)]
    pub ordinal: Option<i64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub absolute_ns: i64,
    #[serde(default = "default_clock")]
    pub precision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ValidTime {
    #[serde(default)]
    pub from_ns: Option<i64>,
    #[serde(default)]
    pub to_ns: Option<i64>,
}

impl ValidTime {
    pub fn contains(&self, t: i64) -> bool {
        self.from_ns.is_none_or(|f| t >= f) && self.to_ns.is_none_or(|u| t <= u)
    }
    pub fn is_expired(&self, now: i64) -> bool {
        self.to_ns.is_some_and(|u| u < now)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PresentationTime {
    #[serde(default)]
    pub chapter_index: String,
    #[serde(default)]
    pub order: Option<i64>,
}

/// Four-part time: occurred (fabula) / recorded / valid / presentation (syuzhet).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TimeV2 {
    pub occurred: OccurredTime,
    #[serde(default)]
    pub recorded: i64,
    #[serde(default)]
    pub valid: ValidTime,
    #[serde(default)]
    pub presentation: PresentationTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProvenanceV2 {
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default = "default_authority")]
    pub authority: String,
    #[serde(default = "default_actor")]
    pub actor: String,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_one")]
    pub confidence: f32,
}

impl Default for ProvenanceV2 {
    fn default() -> Self {
        Self {
            source: default_source(),
            authority: default_authority(),
            actor: default_actor(),
            session: None,
            model: None,
            confidence: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RetentionV2 {
    #[serde(default = "default_policy")]
    pub policy: String,
    #[serde(default)]
    pub floor: f32,
    #[serde(default = "default_decay_model")]
    pub decay_model: String,
    #[serde(default = "default_half_life")]
    pub half_life_days: i64,
    #[serde(default)]
    pub review_by_ns: Option<i64>,
    #[serde(default)]
    pub ttl_days: Option<i64>,
}

impl Default for RetentionV2 {
    fn default() -> Self {
        Self {
            policy: default_policy(),
            floor: 0.0,
            decay_model: default_decay_model(),
            half_life_days: default_half_life(),
            review_by_ns: None,
            ttl_days: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VersionV2 {
    #[serde(default = "default_revision")]
    pub revision: u64,
    #[serde(default)]
    pub content_hash: String,
    #[serde(default)]
    pub created_at_ns: i64,
    #[serde(default)]
    pub updated_at_ns: i64,
}

impl Default for VersionV2 {
    fn default() -> Self {
        Self {
            revision: 1,
            content_hash: String::new(),
            created_at_ns: 0,
            updated_at_ns: 0,
        }
    }
}

/// The v2 record envelope (stored as JSON under the `records` redb table).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordEnvelope {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub scope: ScopeV2,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub anchors: Vec<AnchorV2>,
    pub content: Memory,
    pub time: TimeV2,
    #[serde(default)]
    pub links: Vec<LinkV2>,
    #[serde(default)]
    pub provenance: ProvenanceV2,
    #[serde(default)]
    pub retention: RetentionV2,
    #[serde(default)]
    pub version: VersionV2,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub extensions: Value,
}

/// Envelope without the payload: everything retrieval/brief/audit needs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordMeta {
    pub schema: u32,
    pub id: String,
    pub kind: String,
    pub tier: Option<String>,
    pub scope: ScopeV2,
    pub tags: Vec<String>,
    pub anchors: Vec<AnchorV2>,
    pub time: TimeV2,
    pub links: Vec<LinkV2>,
    pub provenance: ProvenanceV2,
    pub retention: RetentionV2,
    pub version: VersionV2,
    pub status: String,
    pub extensions: Value,
}

impl RecordMeta {
    pub fn is_derived(&self) -> bool {
        self.links.iter().any(|l| l.link_type == "derived_from")
    }
    pub fn superseded_by(&self) -> Option<&str> {
        self.links
            .iter()
            .find(|l| l.link_type == "superseded_by")
            .map(|l| l.target.as_str())
            .or_else(|| {
                self.links
                    .iter()
                    .find(|l| l.link_type == "supersedes")
                    .map(|l| l.target.as_str())
            })
    }
    pub fn is_active(&self) -> bool {
        self.status == "active"
    }
    pub fn is_inbox(&self) -> bool {
        self.status == "inbox" || self.status == "quarantined"
    }
    pub fn is_hidden_from_default(&self) -> bool {
        !self.is_active() || self.is_derived()
    }
    pub fn capture_expires_at_ns(&self) -> Option<i64> {
        self.extensions
            .get("capture")
            .and_then(|c| c.get("expires_at_ns"))
            .and_then(|v| v.as_i64())
    }
    pub fn captured_at_ns(&self) -> Option<i64> {
        self.extensions
            .get("capture")
            .and_then(|c| c.get("captured_at_ns"))
            .and_then(|v| v.as_i64())
    }
}

impl RecordEnvelope {
    pub fn meta(&self) -> RecordMeta {
        RecordMeta {
            schema: self.schema,
            id: self.id.clone(),
            kind: self.kind.clone(),
            tier: self.tier.clone(),
            scope: self.scope.clone(),
            tags: self.tags.clone(),
            anchors: self.anchors.clone(),
            time: self.time.clone(),
            links: self.links.clone(),
            provenance: self.provenance.clone(),
            retention: self.retention.clone(),
            version: self.version.clone(),
            status: self.status.clone(),
            extensions: self.extensions.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RememberOptions {
    /// User kind: constraint|decision|event|fact|procedure|reference.
    pub kind: Option<String>,
    pub tier: Option<String>,
    pub scope: Option<ScopeV2>,
    pub anchors: Vec<AnchorV2>,
    pub links: Vec<LinkV2>,
    pub provenance: Option<ProvenanceV2>,
    pub retention: Option<RetentionV2>,
    pub valid_from_ns: Option<i64>,
    pub valid_to_ns: Option<i64>,
    pub review_by_ns: Option<i64>,
    pub timeline: Option<String>,
    pub presentation_order: Option<i64>,
    pub capture: bool,
    pub quarantine: bool,
    pub ttl_days: Option<i64>,
    pub expected_revision: Option<u64>,
    pub extensions: Option<Value>,
    /// Audit actor override (defaults to provenance.actor).
    pub actor: Option<String>,
    /// Wall-clock override for deterministic tests (also used as recorded/updated time).
    pub now_ns: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct WriteResult {
    pub record: RecordEnvelope,
    pub warnings: Vec<String>,
    pub possible_duplicates: Vec<String>,
    pub possible_conflicts: Vec<String>,
    pub audit_seq: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct SupersedeOptions {
    pub reason: Option<String>,
    pub expected_revision: Option<u64>,
    pub actor: Option<String>,
    pub now_ns: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct SupersedeOutcome {
    pub supersession_id: String,
    pub target_id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetireMode {
    Archive,
    Tombstone,
    Purge,
    CryptoShred,
}

impl RetireMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "archive" => Some(Self::Archive),
            "tombstone" => Some(Self::Tombstone),
            "purge" | "delete" => Some(Self::Purge),
            "crypto_shred" | "crypto-shred" | "shred" => Some(Self::CryptoShred),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Tombstone => "tombstone",
            Self::Purge => "purge",
            Self::CryptoShred => "crypto_shred",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RetireOutcome {
    pub found: bool,
    pub mode: RetireMode,
    pub id: String,
    pub revision: Option<u64>,
    pub audit_seq: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct ConsolidateOptions {
    pub kind: Option<String>,
    pub provenance: Option<ProvenanceV2>,
    pub now_ns: Option<i64>,
    pub actor: Option<String>,
    pub expected_revision: Option<u64>,
    /// Optional host prompt/model note recorded in extensions.consolidation.prompt.
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimelineDef {
    pub name: String,
    #[serde(default = "default_unit")]
    pub unit: String,
    #[serde(default)]
    pub epoch_ns: Option<i64>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub created_at_ns: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxItem {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub text: String,
    pub captured_at_ns: i64,
    pub expires_at_ns: Option<i64>,
    pub expired: bool,
    pub tags: Vec<String>,
    pub source: String,
    pub revision: u64,
}

// ── derivation helpers ──

pub fn now_ns() -> i64 {
    chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
}

pub fn text_of_memory(m: &Memory) -> String {
    m.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join("; ")
}

pub fn is_user_kind(kind: &str) -> bool {
    USER_KINDS.contains(&kind)
}
pub fn is_internal_kind(kind: &str) -> bool {
    INTERNAL_KINDS.contains(&kind)
}
pub fn is_valid_kind(kind: &str) -> bool {
    is_user_kind(kind) || is_internal_kind(kind)
}
pub fn is_valid_tier(tier: &str) -> bool {
    TIERS.contains(&tier)
}
pub fn is_valid_status(status: &str) -> bool {
    STATUSES.contains(&status)
}
pub fn is_valid_link_type(t: &str) -> bool {
    LINK_TYPES.contains(&t)
}
pub fn is_valid_authority(a: &str) -> bool {
    AUTHORITIES.contains(&a)
}
pub fn authority_can_always(authority: &str) -> bool {
    matches!(authority, "user" | "user_confirmed" | "project_policy")
}

/// Compute the canonical content hash: sha256 over the compact JSON of the payload.
pub fn content_hash(mem: &Memory) -> String {
    let s = serde_json::to_string(mem).unwrap_or_default();
    format!("sha256:{}", crate::hash::sha256_hex(s.as_bytes()))
}

/// Default user-facing kind from the legacy memory_type.
pub fn kind_from_memory(m: &Memory) -> &'static str {
    match m.memory_type {
        MemoryType::Constraint => "constraint",
        MemoryType::Supersession => "supersession",
        MemoryType::Narrative => "event",
    }
}

/// Default retention policy: constraint→permanent; floor≥0.5→durable; floor>0→standard; else transient.
pub fn retention_policy_for(m: &Memory) -> &'static str {
    if m.is_constraint() {
        "permanent"
    } else if m.energy_floor >= 0.5 {
        "durable"
    } else if m.energy_floor > 0.0 {
        "standard"
    } else {
        "transient"
    }
}

/// Parse chapter number from containers or chapter_index; returns (ordinal, label).
pub fn chapter_ordinal(m: &Memory) -> (Option<i64>, Option<String>) {
    if let Some(n) = parse_chapter_number(&m.chapter_index) {
        return (Some(n), Some(m.chapter_index.clone()));
    }
    for c in &m.space.containers {
        if let Some(n) = parse_chapter_number(c) {
            return (Some(n), Some(c.clone()));
        }
    }
    (None, None)
}

/// Build the four-part time projection from a Memory.
pub fn derive_time(m: &Memory, timeline_override: Option<&str>, presentation_order: Option<i64>) -> TimeV2 {
    let precision = m.time.precision.clone();
    let is_wall = precision == PRECISION_WALLCLOCK;
    let clock = if is_wall {
        "wallclock".to_string()
    } else {
        "narrative".to_string()
    };
    let (ordinal, label) = chapter_ordinal(m);
    let timeline = if let Some(t) = timeline_override {
        t.to_string()
    } else if is_wall {
        "wallclock".to_string()
    } else if ordinal.is_some() {
        "chapter".to_string()
    } else {
        "narrative".to_string()
    };
    TimeV2 {
        occurred: OccurredTime {
            clock,
            timeline,
            ordinal,
            label,
            absolute_ns: m.time.absolute_ns,
            precision,
        },
        recorded: 0, // filled by build_envelope
        valid: ValidTime::default(),
        presentation: PresentationTime {
            chapter_index: m.chapter_index.clone(),
            order: presentation_order.or(ordinal),
        },
    }
}

/// Anchors = explicit + derived sensory anchors from `senses` (dedup by ns:key,
/// explicit wins). Containers/tags remain the spatial index.
pub fn derive_anchors(m: &Memory, explicit: &[AnchorV2]) -> Vec<AnchorV2> {
    let mut out: Vec<AnchorV2> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for a in explicit {
        if a.ns.trim().is_empty() || a.key.trim().is_empty() {
            continue;
        }
        if seen.insert((a.ns.clone(), a.key.clone())) {
            out.push(a.clone());
        }
    }
    for s in &m.senses {
        let key = s.impression.trim();
        if key.is_empty() {
            continue;
        }
        if seen.insert(("sensory".to_string(), key.to_string())) {
            out.push(AnchorV2 {
                ns: "sensory".to_string(),
                key: key.to_string(),
                weight: s.intensity.clamp(0.0, 1.0),
                source: s.source.clone(),
            });
        }
    }
    out
}

fn merge_extensions(prev: Option<&Value>, extra: Option<&Value>) -> Value {
    let mut base = match prev {
        Some(Value::Object(m)) => Value::Object(m.clone()),
        _ => json!({}),
    };
    if let Some(Value::Object(m)) = extra
        && let Some(b) = base.as_object_mut()
    {
        for (k, v) in m {
            if v.is_null() {
                b.remove(k);
            } else {
                b.insert(k.clone(), v.clone());
            }
        }
    }
    base
}

/// Build a full v2 envelope from a Memory + options (+ previous envelope when updating).
/// Callers must normalize `mem.memory_type` for explicit kinds first (see `Store::remember`).
pub fn build_envelope(
    mem: &Memory,
    prev: Option<&RecordEnvelope>,
    opts: &RememberOptions,
    now: i64,
) -> Result<RecordEnvelope, String> {
    let mut mem = mem.clone();
    let recorded = prev.map(|p| p.time.recorded).unwrap_or(now);

    let kind: String;
    let mut tier: Option<String> = None;
    let mut status = prev.map(|p| p.status.clone()).unwrap_or_else(|| "active".to_string());
    let capture =
        opts.capture || (mem.memory_type != MemoryType::Constraint && opts.kind.as_deref() == Some("capture"));
    if capture {
        if mem.is_constraint() || opts.kind.as_deref() == Some("constraint") || opts.tier.is_some() {
            return Err("capture records cannot be constraints or carry a constraint tier".into());
        }
        kind = "capture".to_string();
        status = if opts.quarantine { "quarantined" } else { "inbox" }.to_string();
        mem.memory_type = MemoryType::Narrative;
    } else if mem.memory_type == MemoryType::Supersession {
        kind = "supersession".to_string();
        if opts.kind.is_some() || opts.tier.is_some() {
            return Err("supersession records are internal and cannot carry kind/tier".into());
        }
    } else {
        let k = match &opts.kind {
            Some(k) => k.trim().to_ascii_lowercase(),
            None => kind_from_memory(&mem).to_string(),
        };
        if !is_user_kind(&k) {
            return Err(format!("invalid kind: {k:?} (expected one of {USER_KINDS:?})"));
        }
        if k == "constraint" {
            mem.memory_type = MemoryType::Constraint;
        } else if mem.memory_type == MemoryType::Constraint {
            return Err(format!(
                "kind {k:?} conflicts with memory_type=constraint; use kind=constraint or memory_type=narrative"
            ));
        } else {
            mem.memory_type = MemoryType::Narrative;
        }
        kind = k;
    }

    let mut provenance = opts
        .provenance
        .clone()
        .or_else(|| prev.map(|p| p.provenance.clone()))
        .unwrap_or_default();
    if opts.capture {
        provenance.source = "auto_capture".to_string();
        provenance.authority = "auto_capture".to_string();
    }
    if let Some(actor) = &opts.actor
        && opts.provenance.is_none()
        && provenance.actor == default_actor()
    {
        provenance.actor = actor.clone();
    }
    if !SOURCES.contains(&provenance.source.as_str()) {
        return Err(format!("invalid provenance.source: {:?}", provenance.source));
    }
    if !is_valid_authority(&provenance.authority) {
        return Err(format!("invalid provenance.authority: {:?}", provenance.authority));
    }
    if !provenance.confidence.is_finite() || !(0.0..=1.0).contains(&provenance.confidence) {
        return Err("provenance.confidence must be a finite number in [0,1]".into());
    }

    if kind == "constraint" {
        let t = opts
            .tier
            .clone()
            .or_else(|| prev.and_then(|p| p.tier.clone()))
            .unwrap_or_else(|| "scoped".to_string());
        let t = t.trim().to_ascii_lowercase();
        if !is_valid_tier(&t) {
            return Err(format!("invalid tier: {t:?} (expected one of {TIERS:?})"));
        }
        if t == "always" && !authority_can_always(&provenance.authority) {
            return Err(format!(
                "always_requires_confirmed_authority: tier=always needs provenance.authority in [user, user_confirmed, project_policy], got {:?}",
                provenance.authority
            ));
        }
        tier = Some(t);
    } else if let Some(t) = &opts.tier {
        return Err(format!(
            "tier_only_for_constraint: tier={t:?} is only valid for kind=constraint"
        ));
    }

    let mut retention = opts
        .retention
        .clone()
        .or_else(|| prev.map(|p| p.retention.clone()))
        .unwrap_or_else(|| RetentionV2 {
            policy: retention_policy_for(&mem).to_string(),
            floor: mem.energy_floor,
            decay_model: default_decay_model(),
            half_life_days: default_half_life(),
            review_by_ns: None,
            ttl_days: None,
        });
    retention.floor = mem.energy_floor;
    if let Some(r) = opts.review_by_ns {
        retention.review_by_ns = Some(r);
    }
    if let Some(ttl) = opts.ttl_days {
        retention.ttl_days = Some(ttl);
    }
    if capture && retention.ttl_days.is_none() {
        retention.ttl_days = Some(7);
    }

    let mut time = derive_time(&mem, opts.timeline.as_deref(), opts.presentation_order);
    time.recorded = recorded;
    if let Some(p) = prev {
        // Preserve explicit (custom) timeline and explicit presentation order on update when not overridden.
        if opts.timeline.is_none()
            && !matches!(p.time.occurred.timeline.as_str(), "chapter" | "narrative" | "wallclock")
        {
            time.occurred.timeline = p.time.occurred.timeline.clone();
        }
        if opts.presentation_order.is_none() && p.time.presentation.order.is_some() {
            time.presentation.order = p.time.presentation.order;
        }
        time.valid = p.time.valid.clone();
    }
    if let Some(f) = opts.valid_from_ns {
        time.valid.from_ns = Some(f);
    }
    if let Some(t) = opts.valid_to_ns {
        time.valid.to_ns = Some(t);
    }

    let tags: Vec<String> = {
        let mut seen = HashSet::new();
        mem.space
            .containers
            .iter()
            .filter(|c| seen.insert((*c).clone()))
            .cloned()
            .collect()
    };
    let anchors = derive_anchors(&mem, &opts.anchors);

    let mut links: Vec<LinkV2> = Vec::new();
    let mut seen_links: HashSet<(String, String)> = HashSet::new();
    let mut push_link = |l: &LinkV2, out: &mut Vec<LinkV2>| {
        if seen_links.insert((l.link_type.clone(), l.target.clone())) {
            out.push(l.clone());
        }
    };
    if let Some(p) = prev {
        for l in &p.links {
            push_link(l, &mut links);
        }
    }
    for l in &opts.links {
        push_link(l, &mut links);
    }
    if capture {
        // capture records only carry explicit links (none by default)
    }

    let mut extensions = merge_extensions(prev.map(|p| &p.extensions), opts.extensions.as_ref());
    if capture {
        let ttl = retention.ttl_days.unwrap_or(7).max(1);
        let expires = recorded.saturating_add(ttl.saturating_mul(NS_PER_DAY));
        extensions["capture"] = json!({
            "ttl_days": ttl,
            "captured_at_ns": recorded,
            "expires_at_ns": expires,
            "quarantine": opts.quarantine,
        });
    }

    let revision = prev.map(|p| p.version.revision.saturating_add(1)).unwrap_or(1);
    let created_at = prev.map(|p| p.version.created_at_ns).filter(|v| *v != 0).unwrap_or(now);
    let ch = content_hash(&mem);

    let scope = opts
        .scope
        .clone()
        .or_else(|| prev.map(|p| p.scope.clone()))
        .unwrap_or_default();

    Ok(RecordEnvelope {
        schema: SCHEMA_VERSION,
        id: mem.id.to_string(),
        kind,
        tier,
        scope,
        tags,
        anchors,
        content: mem,
        time,
        links,
        provenance,
        retention,
        version: VersionV2 {
            revision,
            content_hash: ch,
            created_at_ns: created_at,
            updated_at_ns: now,
        },
        status,
        extensions,
    })
}

/// Wrap a legacy (v1) Memory into a schema-2 envelope for migration / raw-record fallback.
pub fn envelope_from_legacy(mem: &Memory, now: i64, status: Option<&str>, source: &str) -> RecordEnvelope {
    let kind = kind_from_memory(mem);
    let provenance = ProvenanceV2 {
        source: source.to_string(),
        authority: if mem.is_constraint() { "project_policy" } else { "agent" }.to_string(),
        actor: if source == "legacy" {
            "migration".to_string()
        } else {
            "legacy".to_string()
        },
        ..Default::default()
    };
    let mut time = derive_time(mem, None, None);
    time.recorded = now;
    RecordEnvelope {
        schema: SCHEMA_VERSION,
        id: mem.id.to_string(),
        kind: kind.to_string(),
        tier: if kind == "constraint" {
            Some("scoped".to_string())
        } else {
            None
        },
        scope: ScopeV2::default(),
        tags: mem.space.containers.clone(),
        anchors: derive_anchors(mem, &[]),
        content: mem.clone(),
        time,
        links: Vec::new(),
        provenance,
        retention: RetentionV2 {
            policy: retention_policy_for(mem).to_string(),
            floor: mem.energy_floor,
            decay_model: default_decay_model(),
            half_life_days: default_half_life(),
            review_by_ns: None,
            ttl_days: None,
        },
        version: VersionV2 {
            revision: 1,
            content_hash: content_hash(mem),
            created_at_ns: now,
            updated_at_ns: now,
        },
        status: status.unwrap_or("active").to_string(),
        extensions: json!({}),
    }
}

/// A tombstoned envelope keeps id/kind/scope/time/retention/version metadata but no content.
pub fn tombstone_envelope(env: &RecordEnvelope, now: i64, crypto_shred: bool) -> RecordEnvelope {
    let mut out = env.clone();
    let mut m = env.content.clone();
    m.space.containers.clear();
    m.events.clear();
    m.bodies.clear();
    m.emotion.clear();
    m.potential.clear();
    m.senses.clear();
    m.chapter_index.clear();
    m.energy_floor = 0.0;
    m.potential_energy = 0.0;
    m.memory_type = MemoryType::Narrative;
    out.content = m;
    out.tags.clear();
    out.anchors.clear();
    out.status = "tombstoned".to_string();
    out.version.revision = env.version.revision.saturating_add(1);
    out.version.updated_at_ns = now;
    out.version.content_hash = content_hash(&out.content);
    if crypto_shred {
        if let Some(obj) = out.extensions.as_object_mut() {
            obj.insert("crypto_shred".to_string(), json!(true));
        } else {
            out.extensions = json!({"crypto_shred": true});
        }
    }
    out
}

/// Validate an envelope loaded/imported from outside (import/audit integrity).
pub fn validate_envelope(env: &RecordEnvelope) -> Result<(), String> {
    if env.schema != SCHEMA_VERSION {
        return Err(format!(
            "unsupported envelope schema: {} (expected {SCHEMA_VERSION})",
            env.schema
        ));
    }
    if env.id.is_empty() || env.id != env.content.id.to_string() {
        return Err("envelope id must equal content.id".into());
    }
    if !is_valid_kind(&env.kind) {
        return Err(format!("invalid kind: {:?}", env.kind));
    }
    if !is_valid_status(&env.status) {
        return Err(format!("invalid status: {:?}", env.status));
    }
    if let Some(t) = &env.tier {
        if !is_valid_tier(t) {
            return Err(format!("invalid tier: {t:?}"));
        }
        if env.kind != "constraint" {
            return Err("tier is only valid for kind=constraint".into());
        }
    }
    if env.kind == "constraint" && env.tier.is_none() {
        return Err("constraint envelope must have a tier".into());
    }
    if !is_valid_authority(&env.provenance.authority) {
        return Err(format!("invalid provenance.authority: {:?}", env.provenance.authority));
    }
    if !SOURCES.contains(&env.provenance.source.as_str()) {
        return Err(format!("invalid provenance.source: {:?}", env.provenance.source));
    }
    if !env.retention.floor.is_finite() || !(0.0..=1.0).contains(&env.retention.floor) {
        return Err("retention.floor must be a finite number in [0,1]".into());
    }
    for l in &env.links {
        if !is_valid_link_type(&l.link_type) {
            return Err(format!("invalid link type: {:?}", l.link_type));
        }
        if l.target.is_empty() {
            return Err("link target must not be empty".into());
        }
    }
    if env.time.occurred.clock != "narrative"
        && env.time.occurred.clock != "wallclock"
        && env.time.occurred.clock != "unknown"
    {
        return Err(format!("invalid occurred.clock: {:?}", env.time.occurred.clock));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PRECISION_NARRATIVE, SpatialCoord, TimeStamp};

    fn mem(text: &str) -> Memory {
        let mut m = Memory::from_text(text);
        m.time = TimeStamp {
            absolute_ns: 1_700_000_000_000_000_000,
            era: "test".into(),
            relative: vec![],
            cycle: None,
            subjective: None,
            precision: PRECISION_NARRATIVE.into(),
        };
        m
    }

    #[test]
    fn kind_and_tier_defaults() {
        let m = mem("hello");
        let env = build_envelope(&m, None, &RememberOptions::default(), 10).unwrap();
        assert_eq!(env.kind, "event");
        assert_eq!(env.status, "active");
        assert!(env.tier.is_none());
        assert_eq!(env.retention.policy, "transient");
        assert_eq!(env.version.revision, 1);
        assert!(env.version.content_hash.starts_with("sha256:"));

        let mut c = mem("rule");
        c.memory_type = MemoryType::Constraint;
        c.energy_floor = 0.8;
        let env2 = build_envelope(&c, None, &RememberOptions::default(), 10).unwrap();
        assert_eq!(env2.kind, "constraint");
        assert_eq!(env2.tier.as_deref(), Some("scoped"));
        assert_eq!(env2.retention.policy, "permanent");
    }

    #[test]
    fn always_requires_confirmed_authority() {
        let mut c = mem("rule");
        c.memory_type = MemoryType::Constraint;
        let opts = RememberOptions {
            tier: Some("always".into()),
            ..Default::default()
        };
        let err = build_envelope(&c, None, &opts, 10).unwrap_err();
        assert!(err.starts_with("always_requires_confirmed_authority"));
        let opts = RememberOptions {
            tier: Some("always".into()),
            provenance: Some(ProvenanceV2 {
                source: "user_confirmed".into(),
                authority: "user_confirmed".into(),
                actor: "user".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let env = build_envelope(&c, None, &opts, 10).unwrap();
        assert_eq!(env.tier.as_deref(), Some("always"));
    }

    #[test]
    fn time_four_parts_and_chapter_ordinal() {
        let mut m = mem("第12回 事件");
        m.space = SpatialCoord {
            containers: vec!["人物:甲".into(), "第12回_x".into()],
            ..Default::default()
        };
        let opts = RememberOptions {
            valid_from_ns: Some(5),
            valid_to_ns: Some(100),
            ..Default::default()
        };
        let env = build_envelope(&m, None, &opts, 10).unwrap();
        assert_eq!(env.time.occurred.clock, "narrative");
        assert_eq!(env.time.occurred.timeline, "chapter");
        assert_eq!(env.time.occurred.ordinal, Some(12));
        assert_eq!(env.time.presentation.order, Some(12));
        assert_eq!(env.time.recorded, 10);
        assert_eq!(env.time.valid.from_ns, Some(5));
        assert!(env.time.valid.contains(50) && !env.time.valid.contains(101));
    }

    #[test]
    fn capture_sets_inbox_and_ttl() {
        let m = mem("captured");
        let opts = RememberOptions {
            capture: true,
            ..Default::default()
        };
        let env = build_envelope(&m, None, &opts, 1000).unwrap();
        assert_eq!(env.kind, "capture");
        assert_eq!(env.status, "inbox");
        assert_eq!(env.provenance.authority, "auto_capture");
        let exp = env.meta().capture_expires_at_ns().unwrap();
        assert_eq!(exp, 1000 + 7 * NS_PER_DAY);
    }

    #[test]
    fn tombstone_redacts_content() {
        let m = mem("secret text");
        let env = build_envelope(&m, None, &RememberOptions::default(), 10).unwrap();
        let t = tombstone_envelope(&env, 20, false);
        assert_eq!(t.status, "tombstoned");
        assert!(t.content.events.is_empty());
        assert!(t.tags.is_empty());
        assert_eq!(t.version.revision, 2);
        assert_eq!(t.id, env.id);
    }

    #[test]
    fn envelope_roundtrip_json() {
        let mut m = mem("hello 世界");
        m.chapter_index = "第3回".into();
        m.space.containers = vec!["第三章".into()];
        m.senses.push(crate::model::SenseAnchor {
            kind: "触觉".into(),
            impression: "涩".into(),
            intensity: 0.8,
            source: None,
        });
        let env = build_envelope(&m, None, &RememberOptions::default(), 10).unwrap();
        let s = serde_json::to_string(&env).unwrap();
        let back: RecordEnvelope = serde_json::from_str(&s).unwrap();
        assert_eq!(back.id, env.id);
        assert_eq!(back.content.events[0].what, "hello 世界");
        assert!(back.anchors.iter().any(|a| a.ns == "sensory" && a.key == "涩"));
        validate_envelope(&back).unwrap();
    }
}
