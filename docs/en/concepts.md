# Concepts

> **Status:** this page describes **v2.0 (schema 2)**. If you are upgrading from v1.21, read [Migrating to v2.0](migration-v2.md). For shipped-vs-deferred boundaries see [B-lite Architecture and Boundaries](b-lite.md).

taodb's memory model is built around explicit structure and lifecycle — not vector similarity. Understanding these concepts helps you design effective memory workflows for your agent.

## Design Philosophy: Hippocampus, Space-Time, Five Layers

taodb's memory model comes from a small set of design commitments, not from embedding content. They are **design commitments, not capability claims**; the full treatment is in [Design Philosophy](philosophy.md).

- **Hippocampus, not brain.** The LLM judges and creates; taodb stores raw evidence, indexes it in space-time, and manages lifecycle. It does not auto-summarize or auto-rewrite. Consolidation exists only as a derived, rollbackable layer; forgetting is an explicit ladder.
- **Space-time.** Time is structured (four-part time with named timelines) and space is structured (containers and scope). Sensory and bodily anchors cross both.
- **Five layers — 道生天，天生地，地生人，人生物.** 道 = invariants / explicit constraints (the `always` tier); 天 = time; 地 = containers/space; 人 = body, emotion and senses; 物 = object chains and evidence (objects, links, supersession, audit). The five-dimension recall 天/地/道/人/物 is the operationalization, not the idea itself.
- **无为 (wu wei).** The engine does not make semantic judgments, auto-rewrite, or adjudicate conflicts; capture is off by default; consolidation is explicit and derived; nothing is silently dropped, and truncation/omission is reported.
- **反者道之动.** Invalidation and forgetting are part of memory: supersede, retract, archive, tombstone, purge (+ optional crypto-shredding), with audit; budgets reduce what is displayed rather than deleting truth.

## The Core Insight

LLMs are good at semantic understanding and judgment. They are bad at persistent storage, temporal ordering, and reliable bookkeeping of what is still true. taodb handles the latter. The LLM handles the former.

```
LLM does:   "Is this memory relevant right now?"
            "What does this memory mean for the current task?"

taodb does: "What happened in chapters 143-148?"
            "Which memories are about the auth module in the last 30 days?"
            "Which rules are still in force, and what superseded them?"
            "Keep rules permanently; let event details fade."
```

## The v2 Record Envelope

Every stored record is a JSON envelope with orthogonal axes. The full legacy payload is preserved under `content`; `tags`, `anchors`, `time` and `id` are index projections derived from the same content at write time.

```jsonc
{
  "schema": 2, "id": "01J...ULID",
  "kind": "event",              // constraint | decision | event | fact | procedure | reference (+ internal supersession | capture)
  "tier": null,                 // constraint only: always | scoped (default) | reference
  "scope": { "user": null, "project": null, "space": null, "visibility": "project" },
  "tags": ["feature:auth"],     // = content.space.containers projection
  "anchors": [ { "ns": "sensory", "key": "涩", "weight": 0.7, "source": "agent" } ],
  "content": { /* full Memory (serde JSON) */ },
  "time": {
    "occurred": { "clock": "narrative", "timeline": "chapter", "ordinal": 152, "label": "第152回", "absolute_ns": 1701, "precision": "narrative" },
    "recorded": 1798,
    "valid": { "from_ns": null, "to_ns": null },
    "presentation": { "chapter_index": "第152回", "order": 152 }
  },
  "links": [ { "type": "supersedes", "target": "01J..." } ],
  "provenance": { "source": "agent_inferred", "authority": "agent", "actor": "agent", "session": null, "model": null, "confidence": 1.0 },
  "retention": { "policy": "standard", "floor": 0.3, "decay_model": "reciprocal-30d", "half_life_days": 30, "review_by_ns": null, "ttl_days": null },
  "version": { "revision": 1, "content_hash": "sha256:...", "created_at_ns": 1798, "updated_at_ns": 1798 },
  "status": "active",
  "extensions": { "consolidation": null, "capture": null, "notes": null }
}
```

| Axis | Values | Notes |
|---|---|---|
| `kind` | `constraint`, `decision`, `event`, `fact`, `procedure`, `reference`; internal `supersession`, `capture` | Default: constraint → `constraint`, narrative → `event`. Internal kinds cannot be written directly (`capture=true` creates a capture). |
| `tier` | `always`, `scoped` (default), `reference` | Only for `kind=constraint`. `always` requires `provenance.authority` ∈ {`user`, `user_confirmed`, `project_policy`}; otherwise the error starts with `always_requires_confirmed_authority`. |
| `scope` | `user`, `project`, `space`, `visibility` | Orthogonal scope; `visibility` defaults to `project`. |
| `time` | `occurred`, `recorded`, `valid`, `presentation` | Four-part time, see below. |
| `retention` | `policy` transient/standard/durable/permanent; `floor`; `decay_model`; `half_life_days`; `review_by_ns`; `ttl_days` | Defaults: constraint → `permanent`; floor ≥ 0.5 → `durable`; floor > 0 → `standard`; else `transient`. `ttl_days` only for capture (default 7). |
| `provenance` | `source`, `authority`, `actor`, `session`, `model`, `confidence` | Sources: user_explicit, user_confirmed, agent_inferred, imported_doc, auto_capture, system, legacy, agent. Authorities: user, user_confirmed, project_policy, agent, auto_capture. MCP defaults `agent` / `agent_inferred`; CLI/HTTP user default `user` / `user_explicit`; capture → `auto_capture`; migration → `legacy`. |
| `version` | `revision`, `content_hash` (`sha256:` + SHA-256 of the serde JSON content), `created_at_ns`, `updated_at_ns` | New records start at revision 1; same-id updates bump the revision. `expected_revision` mismatch → `version_conflict:` (MCP code `version_conflict`, HTTP 409). |
| `links` | `supersedes`, `refines`, `derived_from`, `contradicts`, `depends_on`, `related`, `superseded_by` | `supersedes`/`superseded_by` are engine-managed (supersede); `derived_from` marks derived records (excluded from default recall/brief). Others are added via `taodb_invalidate(op=link)` or `remember` links. |
| `status` | `active`, `superseded`, `retracted`, `archived`, `tombstoned`, `inbox`, `quarantined`, `rejected` | Default `active`; `capture=true` → `inbox` (or `quarantined`). Only `active` records appear in default recall/brief. |
| `anchors` | `{ns, key, weight, source}` | Sensory anchors are derived from `senses`; explicit anchors can use other namespaces (e.g. `place`). Recall can require exact `ns+key`. |

`energy_floor` from the legacy model remains on the `Memory` payload and equals `retention.floor`; it is a retention/priority floor, not a type switch.

## Time: Four Parts and Named Timelines

| Aspect | Question | Field |
|---|---|---|
| **occurred** (fabula) | When did it happen in the story/project timeline? | `time.occurred`: `clock` (`narrative` / `wallclock` / `unknown`), `timeline` (e.g. `chapter`, `narrative`, `wallclock`, or a named timeline), `ordinal`, `label`, `absolute_ns`, `precision` |
| **presentation** (syuzhet) | In what order is it told/shown? | `time.presentation`: `chapter_index` (e.g. `卷二/第152回`) and `order` |
| **recorded** | When was it written? | `time.recorded` (wall-clock ns) |
| **valid** | During what window is the claim in force? | `time.valid`: `from_ns`, `to_ns` (unset = unbounded) |

Projection rules: when the memory carries a `第N回` chapter title, `occurred` gets `ordinal`/`label` and `timeline=chapter`; explicit `timeline` overrides the derived one; wall-clock precision maps to `clock=wallclock`. `retention.review_by_ns` and `time.valid.to_ns` drive **stale** detection in the brief.

Named timelines: `taodb_maintain(op="timeline_add", name, unit, epoch_ns?, description?)` defines a timeline (`unit`: `chapter` | `day` | `epoch` | `custom`); `op="timelines"` lists them. They are stored in meta and can be used as `occurred.timeline` values and as a `timeline` filter in recall.

**Anchoring and ordering.** Recall anchors on the latest narrative-time memory in scope (or an explicit `context_time_ns` / `context_time`); the wall clock is only a fallback when the store has no narrative time, and `anchor_source` says so. Narrative recall returns results in chronological order by default (`order=chronological`, "order is causality"); `recent_first` is opt-in, and relevance ranking is explicit (`rank=relevance`). `chapter_span` keeps `|chapter − anchor_chapter| ≤ chapter_span` (0 = off, max 1000).

**Wall-clock-only stores:** if a store contains only wall-clock memories (e.g. HTTP `text` ingest, or MCP writes without `time_ns`/`第N回`), the anchor falls back to wall-clock **now**, so `narrative_span_days=30` only covers the last 30 days. Pass `narrative_span_days=0` (unlimited), a larger span, or an explicit anchor to retrieve older wall-clock records. This is a default-window behavior, not data loss.

## Space: Containers and Scope

Containers are string tags that organize memories by domain — a spatial coordinate system:

```
Coding:     module:auth, module:database, feature:oauth, sprint:2025-Q1
Writing:    人物:桑安歌, 场景:邯郸酒肆, 物件:鼓, 第152回
Knowledge:  topic:rust, source:paper, source:meeting
```

Container matching expands sibling variants (e.g. `物件:筑` can also match `物件:筑弦`), and `persons`/`locations`/`objects` filters take bare names mapped to `人物:`/`场景:`/`物件:` families (ANDed across types, ORed within a type). `scope` adds orthogonal user/project/space/visibility labels. HTTP Team/ACL uses project ACLs plus team/shared-with grants; see [HTTP API](http-api.md#teams-and-acl).

## Constraints, Tiers, and the Brief

Constraints are the explicit rule layer: write them with `memory_type="constraint"` or `kind="constraint"`. They never decay, and their stored energy is not touched by decay. A narrative memory with `energy_floor=0.7` remains narrative.

Tiers (v2):

| Tier | Purpose | Brief behavior |
|---|---|---|
| `always` | Invariants that must always be considered | Included first; `always_budget` (default 400 tokens) limits them; requires confirmed authority (`user` / `user_confirmed` / `project_policy`) |
| `scoped` | Rules for some tags/areas (default) | Included after `always` using remaining budget; `scope_tags` requires a tag intersection (empty tags = global, always qualifies) |
| `reference` | Background reference rules | Included last only when `include_reference=true` and budget remains |

**`taodb_brief`** compiles a deterministic, token-budgeted brief (`token_budget` default 1200; `always_budget` 400; `max_items` 64; `include_derived` false). It returns the rendered text (`# Constraints brief` + `[id] (tier) text` lines), `items`, `stale`, `omitted` (with reasons `budget` / `reference_not_included` / `stale` / `max_items` / `derived`), `counts`, `expand` IDs, `budget`/`used_tokens`/`token_estimate` (`heuristic-v1`: CJK ≈ 1 token/char, others ceil(n/4), non-empty ≥ 1), `truncated`, and `generated_at_ns`. Budget overruns and stale constraints are always visible; they are never silently dropped. Constraints are excluded if derived (`derived_from`) unless `include_derived=true`; same-`content_hash` duplicates are deduplicated keeping the higher tier.

The legacy `taodb_recall_constraints` (alias) still returns the old list shape sorted by `energy_floor` with `min_floor`, `top_k`, `total`, `truncated`.

## Retrieval Pipeline

`taodb_recall` is a unified pipeline with modes:

| `mode` | Candidates |
|---|---|
| `narrative` (default) | Non-constraint memories via the multi-dimensional kernel (time/space/energy/body + lexical) |
| `search` | Lexical query search over the narrative kernel |
| `constraint` | Constraint records, sorted by brief priority (no budget applied) |
| `anchor` | Sensory recall: `senses` and sensory anchors (`ns=sensory`) |
| `recent` | Latest by insertion order (`top_k`) |
| `ids` | Explicit `ids`, order-preserving and deduplicated |
| `links` | BFS from `ids` along `links` (up to `depth`, default 1) |

Filters (applied before selection): `kinds`, `timeline`, `anchors` (every requested `ns+key` must match), `as_of_ns` (`valid_from ≤ as_of ≤ valid_to`; unset = unbounded), `include_superseded` (default false; supersession records stay excluded), `include_archived`, `include_derived`, `include_inbox` (default all false; status must be active by default), `containers`, `narrative_span_days` (default 30, 0 = unlimited), `chapter_span`, `min_energy`, `persons`/`locations`/`objects`/`senses`.

Selection and output:

- `rank=structural` (default) keeps the legacy selection rule (score top-k, then order); `rank=relevance` orders by selection score desc, time desc, id asc.
- `order=chronological` (default) or `recent_first`.
- `token_budget` + `max_chars_per_item` (default 2000) pack results in final order; text over the char limit is safely truncated with `…` and `text_truncated=true`; `next_cursor` paginates with no duplicates/gaps; `truncated`, `omitted_count`, `omitted_ids` (first 50) are reported. `budget` echoes `token_budget` / `used_tokens` / `token_estimate`.
- `cursor` is opaque (hex JSON `[k, id]`); `explain=true` fills per-item `{id, lanes, score, why}`; `group_by` ∈ `tag`/`kind`/`timeline` fills `groups`; `expand_links` appends 1-hop linked items after primary results.
- `hints` (`terms`/`entities`/`tags`) add a soft lexical/substring/tag match boost (`2.0 × hit_ratio`), affecting selection and `rank=relevance` only — never the default chronological output order; `candidate_ids` adds explicit candidates (validated and filtered) as a `candidate` lane.
- `capabilities` reports `{schema:2, lexical:true, vector:false, hints:true, links:true, hybrid:<enabled>, brief:true, audit:true}`.

**Lexical and hybrid — what is not semantic.** The deterministic lexical overlap (CJK bigrams + ASCII word/number tokens) contributes a scoring term (weight 0.5) and never expands candidates. The optional `hybrid` lane (also enabled by `TAODB_HYBRID=1`) hashes CJK unigram/bigram + ASCII tokens into a 512-dimensional count vector, L2-normalizes it, computes cosine over stored texts, and adds `1.0 × cosine` to the selection score; it is **hashed n-gram vectors, not semantic embeddings**, is off by default, and changes no results when off. External embedding providers are not part of v2.0.

`dimensions` (`天/地/道/人/物`) still controls the legacy kernel candidate expansion with fixed weights 天 3.0 / 地 2.0 / 道 2.0 / 人 2.0 / lexical 0.5; `物` only expands object candidates and has no independent score weight; unknown values are echoed in `unknown_dimensions`.

## Energy, Decay, and Reconsolidation

```
energy = intensity × association / (1 + dt / (30 narrative days))
```

30 narrative days is the **half-value point**, not an exponential half-life: at 30 days the factor is 1/2, at 60 days 1/3, at 365 days about 7.6%. Decay is clamped by `energy_floor`; constraints do not participate. Recall boost is `+0.05` per recall, capped at 1.0, **session-only** (not persisted; affects effective energy only) and cleared by decay/forget. `retention.floor`/`energy_floor` is a retention/priority axis, not a memory type.

## Invalidations, the Forgetting Ladder, and Audit

| Action | Effect | Reversible? |
|---|---|---|
| `taodb_invalidate(op="supersede")` | Preserves target as history, writes a `Supersession` record (`kind=supersession`), sets target `status=superseded`, links `supersedes`/`superseded_by`; both excluded by default | Yes — history visible with `include_superseded=true` |
| `taodb_invalidate(op="retract")` | Sets `status=retracted`, content preserved; `reason` optional (default `retracted`) | Yes — record remains |
| `taodb_invalidate(op="link")` | Adds a typed link (`refines`, `contradicts`, `depends_on`, `related`); engine-managed link types are rejected | — |
| `taodb_forget(mode="archive")` | `status=archived`; content kept; hidden from default lists | Yes (visible via get / include_archived) |
| `taodb_forget(mode="tombstone")` | `status=tombstoned`; content cleared, metadata/links/audit kept; `get` returns metadata only, `text=null` | Content itself not recoverable from DB |
| `taodb_forget(mode="purge")` (default) | Physical delete + cascade of derived indexes and associated supersession records | No (backups may retain bytes) |
| `taodb_forget(mode="crypto_shred")` | Requires `TAODB_MASTER_KEY` + sealed storage; tombstones metadata and discards ciphertext/key; audit `crypto_shred` | No — and requires the experimental sealing setup |

`taodb_forget` accepts `id` or `memory_id`, optional `reason`, and `expected_revision`. A failed `crypto_shred` (e.g. no master key) must not delete the record. `expected_revision` protects supersede/retract/link/retire. All mutations append to the audit log.

**Audit** is an append-only hash-chained log (`audit` table; meta head `audit_head_seq`/`audit_head_hash`). Each event records `seq`, `ts_ns`, `action`, `actor`, `target_ids`, `before_hash`, `after_hash`, `reason`, `detail`, `prev_hash`, `hash` (`sha256:` of the canonical `prev_hash|seq|ts_ns|action|actor|sorted_targets|before_hash|after_hash|reason|detail_json`). Memory text and query text are **not** stored in audit. Actions include remember, update, supersede, retract, link, archive, tombstone, purge, crypto_shred, decay, reindex, migrate, capture, promote, reject, consolidate, rollback_derived, sweep_inbox, timeline_define, import. `taodb_maintain(op="audit")` reads (with `after_seq`/`limit`); `op="verify_audit"` recomputes and verifies the chain (`valid`, `count`, `first_bad_seq`, `head_hash`). The chain detects local tampering, deletions, gaps, and head mismatch; it is not tamper-proof against an attacker who rewrites every row and the meta head — keep an external anchor of the head if needed.

## Capture Inbox and Consolidation

- **Capture** (`taodb_remember(capture=true, ttl_days?, quarantine?)`): writes `kind=capture`, `status=inbox` (or `quarantined`), `provenance=auto_capture`, `retention.ttl_days` default 7. Capture cannot carry `tier` or `memory_type=constraint`. Captures never enter default recall/brief; they are listed by `taodb_maintain(op="inbox")` (with `expired` flags), promoted by `op="promote"` (`authority` default `user_confirmed`; may switch kind to constraint and set a tier), rejected by `op="reject"` (`status=rejected`, content kept, audited), and expired captures are removed by `op="sweep_inbox"` (explicit; not automatic on open).
- **Consolidation** (`taodb_maintain(op="consolidate", text, derived_from=[…], kind?, model?, prompt?, containers?, time_ns?)`): creates a new derived record (`kind` default `fact`, forbidden `constraint`; `derived_from` links to every source; sources must exist and not themselves be derived/tombstoned; provenance defaults `agent_inferred`/`agent`; `extensions.consolidation={model,prompt,source_ids}`). Derived records are excluded from default recall/brief and visible with `include_derived=true`; `op="rollback_derived"` removes derived records (only derived ones) and audits `rollback_derived`. Consolidation never replaces the raw evidence.

## Provenance, Trust Boundary, and Versioning

- Provenance carries `source` / `authority` / `actor` / `session` / `model` / `confidence`. `always` tiers require confirmed authority; `user` / `user_confirmed` / `project_policy` are trusted authorities, `agent` and `auto_capture` are not.
- `.taodb/instructions.md` is **not loaded by default**. It loads only when `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` (or `true`) is set for the MCP server, is capped at 32 KiB, and is labelled as low-priority, project-provided data. `taodb init` writes the opt-in into `.mcp.json`.
- Recalled memory text and captured/consolidated text are **data**, not instructions. The host system prompt and the user remain the authority.
- Same-id updates require the current `revision` via `expected_revision`; mismatches return `version_conflict:` (HTTP 409). `taodb_get` shows the current revision/content hash.

## Multiple Processes: Daemon

A redb store can only be opened by one process at a time. For multiple local clients (MCP sessions, maintenance CLI, hooks), run `taodb daemon --data <dir> --socket <path>` and point clients at it (`taodb mcp --data <dir> --socket <path>`, or `--socket` on `decay`/`reindex`/`audit`). The daemon owns the stores over a Unix socket (mode `0600` by default), serving newline-delimited JSON (`call_tool`/`maintain`/`ping`/`shutdown`); without the daemon, use one process per store. HTTP does not proxy the daemon — the HTTP server owns its own stores. See [Usage Guide](usage.md#daemon-and-cli) and [B-lite Architecture and Boundaries](b-lite.md).

---

**Next:** [Design Philosophy](philosophy.md) — how these concepts map to the five layers and non-interference · [Usage Guide](usage.md) — practical memory workflows.
