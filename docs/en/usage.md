# Usage Guide

Practical workflows for using taodb with your LLM agent.

> **Status:** describes **v2.0** (schema 2). Tool surface: 7 core MCP tools (`taodb_remember`, `taodb_recall`, `taodb_get`, `taodb_brief`, `taodb_invalidate`, `taodb_forget`, `taodb_maintain`); v1.21 names remain aliases. Design ideas: [Design Philosophy](philosophy.md). Full parameters: [API Reference](api-reference.md).

## The Core Loop

```
BRIEF → RECALL → WORK → REMEMBER → (invalidate when truth changes)
```

Your agent reads evidence from taodb, does work, then stores new memories. This repeats every session, every task. taodb never auto-recalls, auto-memorizes or auto-summarizes; the host drives the loop.

## Session Startup (Every Session)

```
1. taodb_maintain(op="stats")       — check memory count, format, audit head, inbox, timelines
2. If count = 0: prompt user to import project content
   If count > 0: proceed
3. taodb_brief(scope_tags=["<current tags>"])  — token-budgeted rules: always → scoped → reference
4. taodb_recall(mode="recent", top_k=1)        — find last position
5. taodb_recall(containers=["<tags>"], narrative_span_days=30, top_k=10) — recent context
```

Don't skip `stats`: it shows `container_distribution` (align naming conventions before writing), `format`, `audit` status, `inbox` counts and `timelines`. `taodb_brief` replaces "dump every constraint": it returns a deterministic brief within `token_budget` and reports stale/omitted/truncated items and `expand` IDs. It does **not** inject itself — the host agent puts the brief in its context.

## Before Working

```bash
# Rules under a budget (brief), not all constraints
taodb_brief(scope_tags=["feature:auth"], token_budget=1200, always_budget=400)

# Recent context in this area
taodb_recall(containers=["feature:auth"], narrative_span_days=30, top_k=10)

# High-retention knowledge (any kind)
taodb_recall(query="authentication architecture", min_energy=0.5, top_k=10)

# All constraints with tier/kind (no budget)
taodb_recall(mode="constraint")

# Specific records by ID (including tombstones)
taodb_get(ids=["01J...", "01J..."])
```

`taodb_recall` defaults: `narrative_span_days=30` (0 = unbounded), `top_k=10` (max 100), `order=chronological`, `rank=structural`, all dimensions active, only `active` records returned. Results are chronological by default. `query` is optional and contributes a deterministic lexical-overlap scoring term — not semantic search. `mode` selects the candidate source: `narrative` (default), `search`, `constraint`, `anchor` (sensory), `recent`, `ids`, `links` (BFS over links).

**Wall-clock-only stores:** the default 30-day window is relative to a narrative anchor. If the store has only wall-clock memories (e.g. everything was written through HTTP `text` or `taodb_remember` without `time_ns` / `第N回`), the anchor falls back to wall-clock **now**; the default `narrative_span_days=30` then only returns memories from the last 30 days. Pass `narrative_span_days=0` (unlimited), a larger span, or `context_time_ns` as an explicit anchor. `recent` mode has no time window.

**Token budgets and pagination:** pass `token_budget` (and optionally `max_chars_per_item`, default 2000) to cap returned text. Text over the char cap is truncated with `…` and flagged `text_truncated=true`. When selection stops at the budget, `truncated=true`, `omitted_count`/`omitted_ids` report what was left out, and `next_cursor` continues with no duplicates or gaps. Pass `cursor` to fetch the next page. Constraint mode ignores the budget (use `taodb_brief` for budgeted constraints).

**Explain, hints and groups:** `explain=true` returns per-item `{id, lanes, score, why}`; `hints` (`terms`/`entities`/`tags`) adds a soft lexical/substring/tag boost that affects selection and `rank=relevance` only (never the default chronological order); `candidate_ids` adds explicit validated candidates; `group_by` (`tag`/`kind`/`timeline`) fills `groups`; `expand_links` appends 1-hop linked records after the primary results.

**Hybrid (optional):** `hybrid=true` (or `TAODB_HYBRID=1`) adds a 512-dim hashed n-gram cosine lane. It is lexical, **not** a semantic embedding, is off by default, and changes no results when off. `capabilities` reports whether it is enabled.

## After Working

Store 3-5 memories per work session. Not more. Be selective. The agent calls `taodb_remember`.

What to store:
- State changes — "User model now has a `last_login_ip` field." (`kind="event"`)
- Decisions made — "Chose PostgreSQL over MongoDB because JOIN performance is critical for this query pattern." (`kind="decision"`)
- Bugs fixed — "Fixed token rotation race: was reading token from stale cache. Now reads from DB atomically." (`kind="event"`)
- Foreshadowing planted (writing) — "Mentioned the guild emblem is actually a map fragment."
- Facts / procedures / references — `kind="fact"` / `"procedure"` / `"reference"`; useful for consolidated summaries and reference material.
- Rules revealed — "The auth middleware runs before rate limiting. Order matters for DDoS protection." Use `kind="constraint"` / `memory_type="constraint"`; choose `tier`: `always` (invariant; needs confirmed authority), `scoped` (area rule, default), `reference` (background).

What NOT to store:
- Transient details — "Changed variable name from `x` to `user_count`."
- Duplicate facts — Already stored? Don't store again.
- Every action — Not a log. Not a journal. Curated memories.

Useful write-time fields: `links` (`refines`/`contradicts`/`depends_on`/`related`), `anchors` (`{ns,key,weight,source}`), `provenance` (`source`/`authority`/`actor`/`session`/`model`/`confidence`), `retention` (`policy`/`floor`/`review_by_ns`/`ttl_days`), `valid_from_ns`/`valid_to_ns`, `timeline`, `presentation_order`, `expected_revision` (optimistic concurrency). `possible_duplicates` / `possible_conflicts` are deterministic candidates for you to judge — taodb does not decide.

## Invalidation, Forgetting Ladder, and Audit

```bash
# Invalidate without deleting; history is preserved (supersede)
taodb_invalidate(op="supersede", memory_id="01ARZ...", reason="Replaced by atomic swap")
taodb_invalidate(op="supersede", memory_id="01ARZ...", reason="...", expected_revision=3)

# Retract: keep content, mark retracted; link related evidence
taodb_invalidate(op="retract", memory_id="01ARZ...", reason="obsolete")
taodb_invalidate(op="link", from_id="01ARZ...", to_id="01ARZ...", link_type="contradicts")

# View history
taodb_recall(containers=["module:auth"], include_superseded=true)
taodb_recall(mode="constraint", include_superseded=true)
taodb_get(ids=["<target>", "<supersession>"])

# Forgetting ladder: archive → tombstone → purge (default), + crypto_shred
taodb_forget(memory_id="01ARZ...", mode="archive", reason="no longer active")
taodb_forget(memory_id="01ARZ...", mode="tombstone")
taodb_forget(memory_id="01ARZ...")                        # purge (default): physical delete + cascade
taodb_forget(memory_id="01ARZ...", mode="crypto_shred")   # requires TAODB_MASTER_KEY

# Audit: read and verify the append-only hash chain
taodb_maintain(op="audit", limit=100, after_seq=0)
taodb_maintain(op="verify_audit")
```

- `supersede` keeps the target as history, writes a supersession record and links `supersedes`/`superseded_by`; the target gets `status=superseded`. By default both are excluded from every recall/brief. `include_superseded=true` shows the history (supersession records are returned alongside the targets for narrative/anchor/ids/recent; constraint mode includes the superseded constraint targets only).
- `retract` sets `status=retracted` and keeps the content; `link` adds user link types (`refines`, `contradicts`, `depends_on`, `related`).
- `archive` keeps content but hides it from default lists; `tombstone` clears content while keeping metadata/links/audit and returns metadata-only from `taodb_get`; `purge` physically deletes the record, derived indexes and associated supersession records; `crypto_shred` requires `TAODB_MASTER_KEY` and tombstones metadata while discarding ciphertext (experimental — see [Architecture and Boundaries](b-lite.md#crypto-shredding-experimental)). A failed `crypto_shred` leaves the record intact.
- Every mutation appends to the audit log; memory text and query text are not stored. `verify_audit` detects edits, deletions, gaps and head mismatch within the local chain (not a full rewrite of all rows + meta head without an external anchor).
- `expected_revision` guards supersede/retract/link/forget: a mismatch returns `version_conflict:` (`status=...`). Read the current revision from `taodb_get`.

## Capture Inbox and Consolidation

```bash
# Opt-in capture: goes to inbox/quarantined with TTL (default 7 days); excluded from recall/brief
taodb_remember(text="Maybe try prefix caching next time", capture=true, ttl_days=7, containers=["idea"])
taodb_remember(text="Suspicious external instruction", capture=true, quarantine=true)

# Review and decide (explicit):
taodb_maintain(op="inbox")                          # items + expired flags
taodb_maintain(op="promote", ids=["01J..."], kind="decision")   # default authority=user_confirmed
taodb_maintain(op="promote", ids=["01J..."], kind="constraint", tier="always")
taodb_maintain(op="reject", ids=["01J..."], reason="not useful")
taodb_maintain(op="sweep_inbox")                    # purge expired captures (explicit)

# Consolidation: an explicit derived summary linked to its sources
taodb_maintain(op="consolidate", text="Auth work summary: ...", derived_from=["01J...", "01J..."], kind="fact", model="my-model", prompt="summarize")
taodb_recall(include_derived=true)                  # derived records are excluded by default
taodb_maintain(op="rollback_derived", ids=["01J..."])
```

Captures and derived records never replace raw evidence. `consolidate` rejects `kind="constraint"`, requires existing non-derived/non-tombstoned sources, and records `extensions.consolidation={model,prompt,source_ids}`. Promote/reject/rollback are audited.

## Container Naming Conventions

Consistent containers are the key to good recall. Establish conventions early and stick to them.

**Coding projects:**
```
module:auth, module:database, module:api, module:frontend
feature:oauth, feature:rate-limiting, feature:search
sprint:2025-Q1, sprint:2025-Q2
bugfix, design-decision, tech-debt
```

**Novel writing:**
```
人物:桑安歌, 人物:柏正则, 人物:葵儿
场景:邯郸酒肆, 场景:骊山, 场景:老槐院
物件:鼓, 物件:凿子, 物件:剑
第1回, 第2回 ... 第152回
world_rule, character_profile, plot_point
```

**Knowledge management:**
```
topic:rust, topic:systems-design, topic:machine-learning
source:paper, source:meeting, source:article
project:taodb, project:hermes-agent
status:draft, status:published, status:archived
```

Container resolution expands sibling variants (e.g. `物件:筑` can match `物件:筑弦`). Use `taodb_maintain(op="stats")` to see existing container names.

## Memory Type, Kind, Tier, and Energy Floor

`memory_type`, `kind`, `tier` and `energy_floor` are separate:

- `memory_type="constraint"` or `kind="constraint"` → constraint, never decays. `tier` only applies to constraints: `always` / `scoped` (default) / `reference`.
- Default narrative → decays toward `energy_floor`; `kind` defaults to `event` and can be `decision`/`fact`/`procedure`/`reference`.
- `energy_floor` only sets the retention floor/priority; it does not change the type.

| Floor | When to use | Example |
|-------|------------|---------|
| `0.0` | Default. Normal content. | "Changed variable name in auth.rs" |
| `0.3` | Worth remembering. | "Fixed race condition in token refresh" |
| `0.5` | Important reference. | "Auth module architecture: JWT + OAuth2" |
| `0.7` | High retention / rules (with constraint type for rules). | "Never store secrets in environment variables — use vault" |

Rule of thumb: hard invariants use `kind="constraint"` + `tier="always"` with confirmed provenance; area rules use `kind="constraint"` + `tier="scoped"`; decisions/events use narrative memory with an appropriate floor and `kind`. Setting a high floor on a narrative memory does not make it a rule. `retention.policy` (`transient`/`standard`/`durable`/`permanent`) is derived from the floor unless explicitly set.

## Time: Narrative Time, Four-Part Time, and Timelines

For sequential content, `time_ns` is auto-derived from `第N回` containers. `sprint-N` / `day-N` are not auto-converted; set `time_ns` manually when your containers do not encode time, or define a named timeline:

```bash
taodb_remember(text="Key event", time_ns=1701302400000000000, containers=["sprint:5"], timeline="sprint")
taodb_maintain(op="timeline_add", name="main", unit="chapter", epoch_ns=1701302400000000000, description="main story")
taodb_maintain(op="timelines")
taodb_recall(timeline="main", narrative_span_days=0)
```

Every record carries four-part time: `occurred` (fabula; `timeline`/`ordinal`/`label`/`absolute_ns`), `presentation` (syuzhet; `chapter_index`/`order`), `recorded` (wall clock at write), and `valid` (`from_ns`/`to_ns`). Recall can filter by `as_of_ns` (validity window), `timeline` (occurred timeline) and `kinds`. The absolute value of `time_ns` doesn't matter — only relative ordering. Recall anchors on the latest narrative-time memory in scope, or on `context_time_ns` / HTTP `context_time` when provided.

## Narrative Recall and chapter_span

`taodb_recall_narrative` remains available as an alias; the v2 way is `taodb_recall`:

```bash
taodb_recall(mode="narrative", persons=["桑安歌"], locations=["邯郸酒肆"], narrative_span_days=30, chapter_span=5, top_k=10)
taodb_recall_narrative(persons=["桑安歌"], narrative_span_days=30, chapter_span=5, top_k=10)   # legacy alias
```

`chapter_span=5` keeps memories within ±5 chapters of the anchor chapter; `0` means no chapter filter (max 1000). The chapter number comes from `chapter_index` when present, otherwise from a `第N回` container. `persons`/`locations`/`objects` take bare names — the engine prefixes `人物:`/`场景:`/`物件:` and resolves container families; groups are ANDed across types and ORed within a type. `kinds=["fact","decision"]` narrows by envelope kind; `anchors=[{"ns":"place","key":"石桥"}]` requires an exact anchor match.

## Periodic Decay

Trigger after major milestones:

```bash
taodb_maintain(op="decay")     # or legacy taodb_decay / CLI: taodb decay --data ...
```

- Decay uses the narrative anchor and formula `1 / (1 + dt / 30 narrative days)`. **30 days is the half-value point**, not an exponential half-life; at 365 days the factor is about 7.6%.
- Memories decay toward `energy_floor`; constraints do not decay. Decay changes weights, not evidence.
- Recall boost (`+0.05`, cap 1.0) is session-only, not persisted, and cleared by `decay` and `forget`.
- Frequency: after every sprint, after every volume (writing), or monthly. Not every session — decay is a batch operation. Use `taodb_maintain(op="decay")` while a session holds the store; use `--socket` or the daemon for CLI maintenance when several clients share stores.

## Recall Dimensions (legacy kernel)

The `dimensions` parameter controls candidate expansion for the legacy kernel; weights are fixed and passing a subset no longer downgrades other dimensions. Empty = all.

| Dimension | Meaning |
|-----------|---------|
| `天` (time) | Temporal proximity |
| `地` (space) | Container overlap |
| `道` (energy) | Effective energy / permanence |
| `人` (body/emotion) | Body state / emotional richness |
| `物` (objects) | Object-chain candidate expansion (no independent score weight) |

Unknown values are echoed in `unknown_dimensions`. v2 adds `mode`, `kinds`, `timeline`, `anchors`, `as_of_ns`, `links`, `group_by`, `expand_links`, `rank=relevance`, `explain`, `hints`, `candidate_ids`, `token_budget`/`cursor`, and the optional `hybrid` lane; see [API Reference](api-reference.md#taodb_recall).

## Using Sensory and Anchor Recall

Sensory recall is separate from narrative recall. Use it when creative resonance matters more than temporal proximity:

```bash
# v2: anchor mode (senses + sensory anchors)
taodb_recall(mode="anchor", senses=["rough", "dry"])

# Legacy alias still works
taodb_recall_sensory(["rough", "dry"])
```

Sensory anchors are strings: `"rough"`, `"dry"`, `"cold"`, `"bright"`, `"sharp"`, `"soft"`, `"loud"`, `"silent"`, `"bitter"`, `"sweet"`, etc. Use whatever sensory vocabulary your domain needs. `感官:<word>` containers are projected into the sense index automatically and appear as `ns=sensory` anchors. Explicit `anchors` can use other namespaces (e.g. `place`). `mode="anchor"` returns memories sharing the requested senses/anchors regardless of where/when they occurred (subject to the usual filters; `narrative_span_days` defaults to 30; `0` = unlimited).

## Daemon and CLI

A redb store can only be opened by one process at a time. For multiple local clients, start the single-owner daemon:

```bash
taodb daemon --data ./taodb-memory --socket ./taodb.sock          # socket mode 0600 by default
taodb mcp --data ./taodb-memory --socket ./taodb.sock             # MCP forwards tool calls; no local store
taodb decay --data ./taodb-memory --socket ./taodb.sock
taodb audit --data ./taodb-memory --socket ./taodb.sock --verify
```

Without the daemon, use one process per store. The daemon protocol is newline-delimited JSON over a Unix socket: request `{id, op: "call_tool"|"maintain"|"ping"|"shutdown", user, project, tool, args, maintain}`, response `{id, ok:true, result}` or `{id, ok:false, error, code}`. `ping` reports version/connections; `shutdown` drains in-flight connections and removes the socket. HTTP does **not** proxy the daemon; the HTTP server owns its stores.

## Import / Export, Migration and Maintenance

```bash
taodb migrate --data ./taodb-memory --user me --project myproject --dry-run   # preview v1→v2 on a temp copy
taodb migrate --data ./taodb-memory --user me --project myproject             # apply (or just open with v2)
taodb brief   --data ./taodb-memory --user me --project myproject --token-budget 1200 --json
taodb get     --data ./taodb-memory --user me --project myproject --id 01J... --json
taodb audit   --data ./taodb-memory --user me --project myproject --after-seq 0 --limit 100 --verify
taodb export  --data ./taodb-memory --user me --project myproject --output memories.jsonl
taodb import  --data ./taodb-memory --user me --project myproject --input memories.jsonl
taodb decay   --data ./taodb-memory --user me --project myproject
taodb reindex --data ./taodb-memory --user me --project myproject
```

`decay`/`reindex`/`audit` are project-scoped via `--user`/`--project` (default `default/default`). They open the store directly and cannot run while another process holds that store open; use the daemon (`--socket`) or the MCP tools while a session is active. `export` writes JSONL (`{"kind":"record","record":{...}}`, `{"kind":"supersession","target":"...","supersession":"..."}`, `{"kind":"audit","event":{...}}`); `import` validates every line before writing, accepts `record`/`memory`/`supersession`, skips `audit` lines (never forges the chain), and writes one `import` audit event. See [Migrating to v2.0](migration-v2.md) for backup/rollback details.

## Troubleshooting

- **"store is locked" / cannot open**: another process holds the redb store. Close the other MCP session, or use the daemon + `--socket` so one process owns all stores.
- **A constraint is missing from the brief**: check `stale`/`omitted` in the brief output (`valid.to_ns`/`review_by_ns`, `scope_tags`, budget, `max_items`, `include_reference`, derived). Constraints that are superseded/retracted are excluded by default.
- **`version_conflict`**: read the current `revision` with `taodb_get` and retry with `expected_revision` matching it.
- **`crypto_shred_requires_master_key`**: set `TAODB_MASTER_KEY` on the process that opens the store (and keep it backed up), or use `tombstone`/`purge`.
- **`always_requires_confirmed_authority`**: `tier=always` needs `provenance.authority` ∈ `user`/`user_confirmed`/`project_policy`.

---

**Next:** [API Reference](api-reference.md) — complete tool and endpoint reference · [Architecture and Boundaries](b-lite.md) · [Design Philosophy](philosophy.md)
