# API Reference

> **Deployment note:** Most users only need **MCP tools** — your agent discovers taodb via `.mcp.json` and communicates over local stdio. No server to run. No token to configure.
>
> **HTTP REST API** is the optional commercial/team channel (teams, remote, enterprise, multi-tenant, system integration). Run `taodb serve` to enable; see [HTTP API](http-api.md).

This page covers the **MCP tools** — the primary interface your agent uses over local stdio. **v2.0 exposes 7 core tools**; the v1.21 names stay available as dispatch aliases for old clients. For the record/envelope model see [Concepts](concepts.md); for migration see [Migrating to v2.0](migration-v2.md).

## Tool Surface and Aliases

| v2 core tool | Legacy alias(es) | Purpose |
|---|---|---|
| `taodb_remember` | `taodb_memorize` | Store raw evidence (v2 axes: kind/tier/scope/anchors/links/provenance/retention/valid_*/timeline/capture/expected_revision) |
| `taodb_recall` | `taodb_recent`, `taodb_recall_narrative`, `taodb_recall_sensory` | Unified retrieval pipeline (modes, filters, budget/cursor/explain/hints/links/hybrid) |
| `taodb_get` | — | Fetch record envelopes by ULID (including tombstone metadata; missing IDs reported) |
| `taodb_brief` | `taodb_recall_constraints` | Token-budgeted constraint brief (always → scoped → reference); legacy alias returns the old constraint list shape |
| `taodb_invalidate` | `taodb_supersede` | `op=supersede` (default) / `retract` / `link`, with `expected_revision` guards |
| `taodb_forget` | `taodb_forget` | Forgetting ladder: `mode=purge` (default) / `archive` / `tombstone` / `crypto_shred` |
| `taodb_maintain` | `taodb_stats`, `taodb_decay`, `taodb_reindex` | `op=stats`(default)/decay/reindex/audit/verify_audit/inbox/promote/reject/sweep_inbox/consolidate/rollback_derived/timeline_add/timelines/migrate_info |

`tools/list` advertises only the 7 core tools; legacy names still work through dispatch and keep their old arguments/response shapes as far as possible. Calling a legacy alias with an unknown argument still returns a strict tool error.

**Resources and Prompts** (MCP): resources `taodb://project/constraints` (rendered brief), `taodb://project/stats`, and template `taodb://memory/{id}`; prompts `session_start` (brief + recent 5 + usage), `session_end` (what to store / not store / provenance), `constraint_review`.

## Conventions (v2.0)

- **Strict arguments:** unknown arguments, wrong types and out-of-range values return a tool error (schemas use `additionalProperties: false`); they are never silently ignored.
- **Envelope axes:** every record has `kind`, `tier` (constraint only), `scope`, `time` (four-part), `links`, `provenance`, `retention`, `version`, `status`, `extensions`, plus index projections `tags`/`anchors`. `content` holds the full legacy `Memory`.
- **Exclusions by default:** only `status=active` records appear in default recall/brief. Superseded targets, supersession records, retracted/archived/tombstoned records, derived records (`derived_from`), and inbox/quarantined captures are excluded unless the matching `include_*` flag is set (`include_superseded`, `include_archived`, `include_derived`, `include_inbox`).
- **Ordering:** `taodb_recall` defaults to `chronological` (ascending narrative time; "order is causality"); `recent_first` is opt-in. `rank=structural` is the default selection; `rank=relevance` orders by selection score desc/time desc/id asc.
- **Memory type vs kind:** `memory_type` remains `narrative` (default) or `constraint`; `kind` is the v2 user kind (`constraint|decision|event|fact|procedure|reference`; internal `supersession|capture`). `memory_type=constraint` or `kind=constraint` creates a constraint; `energy_floor` never promotes a memory to a constraint.
- **Constraints:** never decay; `tier` only applies to constraints; `always` requires confirmed `provenance.authority` (`user` / `user_confirmed` / `project_policy`).
- **Versions:** same-ID updates and `invalidate`/`forget` accept `expected_revision`; a mismatch returns an error starting with `version_conflict:` (HTTP 409, MCP code `version_conflict`).
- **Lexical auxiliary:** `query` is optional and only adds a deterministic CJK-bigram / ASCII word-number overlap scoring term (weight 0.5; no candidate expansion). It is not semantic search, embeddings, BM25, or an LLM call. The optional `hybrid` lane is hashed n-gram vectors (off by default; not semantic embeddings).
- **Effective vs persisted energy:** responses expose `energy` / `energy_effective` (including session-only recall boost) and `energy_persisted` (stored value).
- **Wall-clock-only stores and the 30-day default:** if a store has only wall-clock memories, the anchor falls back to wall-clock **now**, so the default `narrative_span_days=30` covers only the last 30 days. Pass `narrative_span_days=0` (unlimited), a larger span, or `context_time_ns` to retrieve older records. This is default-window semantics, not data loss.
- **Limits:** `text` ≤ 64 KiB; `containers`/`senses`/`anchors`/`links` ≤ 64 each; `reason` ≤ 64 KiB; `top_k` 1..=100 (constraints 1..=256); `n` 0..=100; `narrative_span_days` 0..=36500 (0 = unlimited); `chapter_span` 0..=1000 (0 = off); `min_energy`/`energy_floor`/`min_floor` ∈ [0,1]; `time_ns` within ±6×10¹⁸; `get`/`ids`/`candidate_ids` 1..=100; `token_budget` 0..=1,000,000; `max_chars_per_item` 1..=65,536 (default 2000); `expand_links` 0..=16; `depth` 1..=8; audit/inbox `limit` 1..=1000 (default 100).

## taodb_remember

Store raw evidence. Alias: `taodb_memorize` (old arguments/response fields preserved).

```
taodb_remember(
  text: string,                       // required; raw evidence (non-empty, ≤64 KiB)
  time_ns?: integer,                  // explicit occurrence time; else derived from 第N回 or wall clock
  containers?: string[], memory_type?: "narrative" | "constraint", energy_floor?: number,
  chapter_index?: string, era?: string, relative_time?: string,
  body_state?: string, emotional_mark?: string, potential_field?: string, topology?: string,
  senses?: string[],
  kind?: "constraint" | "decision" | "event" | "fact" | "procedure" | "reference",
  tier?: "always" | "scoped" | "reference",
  scope?: { user?: string|null, project?: string|null, space?: string|null, visibility?: string },
  anchors?: [{ ns: string, key: string, weight?: number, source?: string|null }],
  links?: [{ type: "refines"|"contradicts"|"depends_on"|"related", target: string }],
  provenance?: { source?, authority?, actor?, session?, model?, confidence? },
  retention?: { policy?, floor?, decay_model?, half_life_days?, review_by_ns?, ttl_days? },
  valid_from_ns?: integer, valid_to_ns?: integer, review_by_ns?: integer,
  timeline?: string, presentation_order?: integer,
  capture?: boolean, quarantine?: boolean, ttl_days?: integer,
  expected_revision?: integer
)
```

Key semantics:

- `memory_type=constraint` / `kind=constraint`: constraint (never decays). `kind` defaults to `constraint` for constraints and `event` for narrative. `tier` defaults to `scoped`; `always` requires confirmed authority or fails with `always_requires_confirmed_authority...`; `tier` on a non-constraint fails (`tier_only_for_constraint`). `memory_type` and `kind` must agree when both are given.
- `provenance` defaults: MCP → `source=agent_inferred`, `authority=agent`, `actor=agent`. `links` may only use user link types (`refines`, `contradicts`, `depends_on`, `related`); `supersedes`/`superseded_by` are engine-managed (use `taodb_invalidate(op=supersede)`), `derived_from` via consolidation.
- `retention`: if `retention.floor` and `energy_floor` are both given they must match; `energy_floor` is synced from `retention.floor` when only the latter is given. Policy defaults: constraint → `permanent`; floor ≥ 0.5 → `durable`; floor > 0 → `standard`; else `transient`. `ttl_days` is only valid for capture (default 7).
- `capture=true` → `kind=capture`, `status=inbox` (or `quarantined`), `provenance=auto_capture`, excluded from default recall/brief. Capture cannot carry `tier` or `memory_type=constraint`; `quarantine` requires `capture=true`.
- `valid_from_ns ≤ valid_to_ns`; negative/invalid time ranges are rejected.
- `possible_duplicates` / `possible_conflicts` are deterministic candidates only (same kind/scope + lexical Jaccard ≥ 0.8 or similar tags/content, or conflicting same-tag/same-kind constraint/decision/fact records); the engine does not adjudicate.

**Returns:** `{ok, memory_id, kind, tier, status, revision, content_hash, time_ns, time, timeline, memory_type, energy_floor, potential_energy, energy_effective, time_precision, chapter_index, containers, senses_count, body_sensations, anchors, links, scope, provenance, retention, valid, presentation, audit_seq, possible_duplicates, possible_conflicts, warnings?, suggestions?}`. `warnings`/`suggestions` surface wall-clock fallback, container projection, constraint floor hints, no silent type promotion, and capture reminders.

## taodb_recall

Unified retrieval pipeline. Aliases: `taodb_recent` (old args/shape), `taodb_recall_narrative` (persons/locations/objects/chapter_span), `taodb_recall_sensory` (senses).

```
taodb_recall(
  mode?: "narrative" | "constraint" | "anchor" | "recent" | "ids" | "links" | "search",  // default narrative
  query?: string, containers?: string[],
  anchors?: [{ ns, key, weight?, source? }], kinds?: string[], timeline?: string,
  persons?: string[], locations?: string[], objects?: string[], senses?: string[],
  narrative_span_days?: integer, within_days?: integer, chapter_span?: integer,
  context_time_ns?: integer, min_energy?: number,
  order?: "chronological" | "recent_first", rank?: "structural" | "relevance",
  top_k?: integer, token_budget?: integer, max_chars_per_item?: integer, cursor?: string,
  explain?: boolean, hints?: { terms?: string[], entities?: string[], tags?: string[] },
  candidate_ids?: string[], group_by?: "tag" | "kind" | "timeline", expand_links?: integer,
  include_superseded?: boolean, include_archived?: boolean, include_derived?: boolean, include_inbox?: boolean,
  as_of_ns?: integer, ids?: string[], link_types?: string[], depth?: integer,
  hybrid?: boolean, dimensions?: string[]
)
```

**Modes**

| mode | Candidates |
|---|---|
| `narrative` (default) | Non-constraint memories via the multi-dimensional kernel (time/space/energy/body + lexical) |
| `search` | Lexical query search over the narrative kernel |
| `constraint` | Constraint records sorted by brief priority (not budgeted) |
| `anchor` | `senses` + sensory anchors (`ns=sensory`) |
| `recent` | Latest by insertion order (`top_k`) |
| `ids` | Explicit `ids` (order preserved, deduplicated) |
| `links` | BFS from `ids` over `link_types` up to `depth` (default 1) |

**Parameters**

| Param | Default | Description |
|---|---|---|
| `query` | none | Lexical overlap subscore (CJK bigrams + ASCII tokens; weight 0.5); not semantic, not a hard filter |
| `containers` | [] | Spatial tags (≤64; sibling expansion) |
| `narrative_span_days` / `within_days` | 30 | Time window; 0 = unlimited; max 36500. `narrative_span_days` wins over `within_days` if both given |
| `chapter_span` | 0 | Keep `|chapter − anchor_chapter| ≤ chapter_span`; 0 = off, max 1000 |
| `context_time_ns` | derived | Explicit anchor override |
| `min_energy` | 0.0 | Effective-energy filter (`> min_energy`) |
| `dimensions` | all | Legacy `天/地/道/人/物` subset: candidate expansion only, fixed weights; unknown values echoed |
| `order` | `chronological` | `chronological` or `recent_first` |
| `rank` | `structural` | `structural` = legacy selection order; `relevance` = score desc, time desc, id asc |
| `top_k` | 10 | Max returned items (1..=100) |
| `token_budget` | none | Optional budget over returned text; overrun stops selection and reports truncation |
| `max_chars_per_item` | 2000 | Safely truncate item text above this many chars (appends `…`, `text_truncated=true`) |
| `cursor` | none | Opaque cursor from `next_cursor`; pages are disjoint and cover the result set |
| `explain` | false | Fill per-item `explain` entries |
| `hints` | none | Soft lexical/substring/tag hints (boost `2.0 × hit_ratio`); only affects selection and `rank=relevance` |
| `candidate_ids` | none | Explicit candidate IDs (validated + filtered; added as `candidate` lane) |
| `group_by` | none | `tag` / `kind` / `timeline` → `groups` |
| `expand_links` | 0 | Append up to N 1-hop linked items after primary results (max 16) |
| `include_superseded` | false | Include superseded targets (and supersession records where applicable) |
| `include_archived` / `include_derived` / `include_inbox` | false | Include archived / derived / inbox+quarantined records |
| `as_of_ns` | none | Validity filter: `valid.from_ns ≤ as_of_ns ≤ valid.to_ns` (unset = unbounded) |
| `ids`, `link_types`, `depth` | none / all / 1 | Seeds and traversal for `mode=ids`/`links` |
| `hybrid` | false | Optional hashed n-gram vector lane (`TAODB_HYBRID=1` also enables); off by default |

**Returns (excerpt):** `{memories: [{id, text, memory_type, kind, tier, status, revision, content_hash, time_ns, time, era, chapter_index, containers, tags, anchors, links, senses, energy, energy_effective, energy_persisted, energy_floor, has_body, has_emotion, has_potential, score, why, lanes, tokens, text_truncated, superseded_by, scope, provenance, retention, valid, presentation, derived}], count, mode, rank, order, anchor_ns, anchor_source, anchor_override_ns, days, min_energy, top_k, dimensions_used, unknown_dimensions, weighted_dimensions, include_superseded, include_archived, include_derived, include_inbox, recall_paths, recall_paths_truncated, scoring_breakdown, groups, budget: {token_budget, used_tokens, token_estimate}, token_budget, used_tokens, total_candidates, truncated, omitted_count, omitted_ids, next_cursor, explain, capabilities, warnings, filter, warning?}`.

`capabilities` = `{schema:2, lexical:true, vector:false, hints:true, links:true, hybrid:<bool>, brief:true, audit:true}`. `anchor_source` is a human-readable label (e.g. `叙事锚点·容器匹配`, `叙事锚点·全库最晚（无容器匹配）`, `⚠ 墙上时钟退回（库内无叙事记忆）`, `显式 context_time 锚点`). `omitted_ids` lists up to 50 omitted IDs. When nothing could be selected under the budget, `next_cursor` is `null` and `omitted_count` is the candidate count.

## taodb_get

Fetch record envelopes by ULID.

```
taodb_get(ids: string[1..=100], include_content?: boolean)   // include_content default true
```

**Returns:** `{records: [...], count, found, missing, include_content}`. Each record view contains the envelope (`kind`, `tier`, `status`, `scope`, `tags`, `anchors`, `time`, `links`, `provenance`, `retention`, `version`, `extensions`), `tombstoned`, `revision`, `content_hash`, and — when not tombstoned and `include_content=true` — `text`, `content` and `memory`. `include_content=false` strips the payload and sets `text=null`. Tombstoned records return metadata only (`text=null`, no `content`); purged/unknown IDs go to `missing`.

## taodb_brief

Compile the deterministic token-budgeted constraint brief. Legacy alias `taodb_recall_constraints` keeps the old `{count, total, top_k, truncated, min_floor, include_superseded, memories, warning?}` shape.

```
taodb_brief(
  token_budget?: integer,      // default 1200
  always_budget?: integer,     // default 400 (reserved for always tier)
  include_reference?: boolean, // default false
  scope_tags?: string[],       // non-empty: scoped constraints need tag intersection; empty tags = global
  max_items?: integer,         // default 64 (1..=256)
  include_derived?: boolean    // default false
)
```

Candidates are active, non-derived constraints; stale ones (`valid.to_ns < now` or `review_by_ns < now`) never enter the brief but are listed in `stale` and `omitted` (reason `stale`); duplicate `content_hash` records are deduplicated keeping the higher tier. Order: `always` (≤ `always_budget`), then `scoped` on remaining budget, then `reference` only when `include_reference=true`. Each line is `[id] (tier) text`; the brief starts with `# Constraints brief`.

**Returns:** `{brief, items: [{id, tier, text, tokens, kind, tags, floor, stale, expires_at_ns, revision}], stale, omitted: [{id, tier, reason: "budget"|"reference_not_included"|"stale"|"max_items"|"derived", tokens}], budget, used_tokens, token_estimate: {method: "heuristic-v1", tokens}, truncated, counts: {candidates, always, scoped, reference, omitted, stale, deduplicated}, expand, generated_at_ns}`. `token_estimate`: CJK ≈ 1 token/char, other chars ceil(n/4), non-empty ≥ 1.

## taodb_invalidate

Invalidate or link without silent rewriting. Legacy alias `taodb_supersede(memory_id, reason)` keeps the old supersede args/result.

```
taodb_invalidate(
  op?: "supersede" | "retract" | "link",   // default supersede
  memory_id?: string, reason?: string, expected_revision?: integer,
  from_id?: string, to_id?: string, link_type?: "refines"|"contradicts"|"depends_on"|"related"
)
```

- **supersede** (default): `memory_id` + `reason` required. Atomically writes a supersession record (`kind=supersession`, `energy_floor=0.3`, inheriting the target narrative time) and sets the target `status=superseded` with `supersedes`/`superseded_by` links. The target is preserved as history. Returns `{ok, op:"supersede", supersession_id, supersedes, target_id, reason, original_preserved:true, atomic:true, energy_floor:0.3, memory_type:"supersession", time_inherited_ns, revision, note}` (`revision` is the target revision after the bump). Superseding a supersession record fails.
- **retract**: `memory_id` (+ optional `reason`, default `retracted`). Sets `status=retracted`, keeps content, bumps revision. Returns `{ok, op:"retract", id, retracted, reason, status, revision, original_preserved:true}`.
- **link**: `from_id`, `to_id`, `link_type` (user link types only; `supersedes`/`superseded_by` are engine-managed). Cannot link a record to itself. Bumps the source revision. Returns `{ok, op:"link", from_id, to_id, link_type, revision}`.
- `expected_revision` (≥1) guards all three ops; mismatch → `version_conflict:` error.

## taodb_forget

Retire a record through the forgetting ladder.

```
taodb_forget(id?: string, memory_id?: string, mode?: "purge"|"archive"|"tombstone"|"crypto_shred", reason?: string, expected_revision?: integer)
```

| mode | Effect | Response `status` |
|---|---|---|
| `purge` (default) | Physical delete + cascade of derived indexes and associated supersession records | `purged` (`deleted` = id, `cascade:true`) |
| `archive` | `status=archived`; content kept; hidden from default recall | `archived` (`deleted:null`) |
| `tombstone` | `status=tombstoned`; content cleared, metadata/links/audit kept | `tombstoned` (`deleted:null`) |
| `crypto_shred` | Requires `TAODB_MASTER_KEY` sealing enabled; tombstones metadata and discards ciphertext/key; audit `crypto_shred` | `tombstoned` (fails with `crypto_shred_requires_master_key` if not enabled, leaving the record intact) |

**Returns:** `{ok, deleted, mode, id, status, revision, audit_seq, cascade, reason, note, crypto_shred?}`. `id` and `memory_id` are aliases; if both are given they must match. Missing target returns `memory not found: <id>`; `expected_revision` mismatch returns `version_conflict:`. Purge is permanent (backups may retain old bytes).

## taodb_maintain

```
taodb_maintain(op?: "stats"|"decay"|"reindex"|"audit"|"verify_audit"|"inbox"|"promote"|"reject"|"sweep_inbox"|"consolidate"|"rollback_derived"|"timeline_add"|"timelines"|"migrate_info", ...)
```

Legacy aliases `taodb_stats`, `taodb_decay`, `taodb_reindex` keep their old arguments and old response fields (v2 adds `schema_version`, `capabilities`, `format`, `audit`, `inbox`, `timelines`, `record_counts`, `limits`).

| op | Params | Returns (key fields) |
|---|---|---|
| `stats` (default) | `top?` (default 20, 0..=100) | Legacy stats fields + `schema_version:2`, `capabilities`, `format`, `record_counts: {by_kind, by_status}`, `audit: {ok, count, head_hash, head_seq}`, `inbox: {count, expired}`, `timelines`, `limits` |
| `decay` | — | `{ok, memory_count, anchor_ns, anchor_source, note}` (constraints skipped, session boosts cleared) |
| `reindex` | — | `{ok, scanned, senses_projected, body_projected, emotion_projected, senses_filled, emotion_filled, memory_count, note}` (idempotent) |
| `audit` | `after_seq?`, `limit?` (default 100, max 1000) | `{ok, op:"audit", count, events:[{seq, ts_ns, action, actor, target_ids, before_hash, after_hash, reason, detail, prev_hash, hash}], next_after_seq, limit}` — no memory/query text stored |
| `verify_audit` | — | `{ok, op:"verify_audit", valid, count, head_hash, first_bad_seq}` |
| `inbox` | `limit?`, `now_ns?` | `{ok, op:"inbox", inbox, quarantined, count, expired, items:[{id, kind, status, text, captured_at_ns, expires_at_ns, expired, tags, source, revision}], limit, now_ns}` |
| `promote` | `ids`, `authority?` (default `user_confirmed`), `kind?`, `tier?` | `{ok, op:"promote", count, promoted:[ids], authority, kind, tier}` — moves inbox/quarantined records to active, sets provenance `user_confirmed`; only inbox/quarantined records are eligible (`not_inbox` otherwise); constraint+tier allowed on promotion; `authority` must be a trusted authority (`invalid_authority` otherwise) |
| `reject` | `ids`, `reason?` | `{ok, op:"reject", rejected, count, reason?}` — `status=rejected`, content kept, audited; no longer listed in `inbox` |
| `sweep_inbox` | `now_ns?` | `{ok, op:"sweep_inbox", swept, now_ns}` — expired captures are purged + audited; never automatic on open |
| `consolidate` | `text`, `derived_from:[ids]`, `kind?` (default `fact`), `model?`, `prompt?`, `containers?`, `time_ns?` | `{ok, op:"consolidate", memory_id, kind, status, revision, derived_from, content_hash, ...}` — derived record with `derived_from` links, provenance `agent_inferred`/`agent`, `extensions.consolidation={model,prompt,source_ids}`; `kind=constraint` rejected; sources must exist and not be derived/tombstoned |
| `rollback_derived` | `ids?` | `{ok, op:"rollback_derived", removed, count}` — only derived records can be removed (`not_derived` otherwise); audited |
| `timeline_add` | `name`, `unit` (`chapter`|`day`|`epoch`|`custom`, default custom), `epoch_ns?`, `description?` | `{ok, op:"timeline_add", timeline:{name, unit, epoch_ns, description, created_at_ns}}` |
| `timelines` | — | `{ok, op:"timelines", count, timelines:[...]}` |
| `migrate_info` | — | `{ok, op:"migrate_info", schema_version, format, codec, origin, migrated_from, migrated_at, backup_path, backup_exists, memory_count, counts_by_kind, counts_by_status, timelines, audit_head_seq, audit_head_hash, written_by}` |

Unknown ops and unknown arguments are errors. `decay`/`reindex` are maintenance operations, not per-session work.

## Legacy Alias Behavior (v1.21 Compatibility)

- `taodb_memorize`: old arguments and old response fields (v2 adds `kind`/`tier`/`status`/`revision`/etc. but never removes old ones).
- `taodb_recent(n?, include_superseded?)`: old "recent by insertion order, newest first" response (`memories`, `count`, `n`, `include_superseded`, `order:"recent_first"`).
- `taodb_recall_narrative(persons, locations, objects, narrative_span_days, chapter_span, top_k, dimensions, include_superseded)`: old narrative response shape.
- `taodb_recall_sensory(senses, top_k, narrative_span_days, include_superseded)`: old sensory response shape.
- `taodb_recall_constraints(min_floor=0.5, top_k=64, include_superseded=false)`: old constraint list shape sorted by `energy_floor` descending, with `total`/`truncated`/`warning`.
- `taodb_supersede(memory_id, reason)`: old supersede args and response (including `note`); no `expected_revision`.
- `taodb_stats(top?)`, `taodb_decay()`, `taodb_reindex()`: old args and old return shapes.

All tools return structured error text (prefixed with the relevant error id such as `version_conflict:`, `always_requires_confirmed_authority...`, `crypto_shred_requires_master_key...`) rather than panicking or silently ignoring bad input.

---

**HTTP API:** see [HTTP API](http-api.md) — v2 endpoints (`/v2/memories`, `/v2/recall`, `/v2/brief`, `/v2/maintain`, ...) and Team/ACL. · **Design:** [Concepts](concepts.md) · [Design Philosophy](philosophy.md) · [B-lite Architecture and Boundaries](b-lite.md)
