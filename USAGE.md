# taodb Usage Guide

How to make taodb work effectively with any MCP-compatible LLM agent.

> **Status:** describes **v2.1** (schema 2). The full guides are [docs/en/usage.md](docs/en/usage.md) / [docs/zh/usage.md](docs/zh/usage.md); API details are in [docs/en/api-reference.md](docs/en/api-reference.md) / [docs/zh/api-reference.md](docs/zh/api-reference.md). Design ideas: [docs/en/philosophy.md](docs/en/philosophy.md).

## The Core Loop

taodb is a memory layer, not an autonomous agent. It does not summarize, extract, or decide relevance — your agent does. The value comes from a simple loop:

```
BRIEF → RECALL → WORK → REMEMBER → (invalidate when truth changes)
```

Your agent reads raw evidence from taodb, does the work, then stores new memories back. taodb handles storage, structural indexing (four-part time, containers/scope, energy, links, anchors), lifecycle (forgetting ladder, audit), and briefs; the agent handles interpretation and judgment.

## Setting Up Your Project

### 1. Run `taodb init`

```bash
cd my-project
taodb init --user myname --project myproject
```

This creates:

- `.mcp.json` — connects taodb to your agent, including `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` in the server env
- `.taodb/instructions.md` — project-specific workflow guidance (project-provided, low-priority data)
- `taodb-memory/` — where memories are stored (added to `.gitignore`)

### 2. Customize `.taodb/instructions.md` (optional)

This file is **not loaded by default**. taodb MCP server loads it only when the server process has `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` (or `true`) in its environment. `taodb init` writes that opt-in into the generated `.mcp.json` so the choice is explicit and visible in the project configuration.

When loaded, the content is labelled as **project-provided, low-priority data** (not system instructions), and the file is capped at 32 KiB. Treat it like any other project file: it can shape workflow hints, but it must not be able to override your agent's system prompt, safety rules, or the user. If you clone an untrusted project, remove the env var or the file before starting your agent.

The template created by `init` covers:
- Session startup (`taodb_maintain(op="stats")` → `taodb_brief` → recent recall)
- Before-work flow (what to brief/recall)
- After-work flow (what to remember, and when to mark a memory as a constraint / tier)
- What types of content to store

Adapt these sections for your project. The file can be committed to git so your team shares the same workflow hints — with the trust caveat above.

### 3. Restart your agent

The agent receives two layers of guidance through the MCP `instructions` field:

1. **Base layer** (built into taodb binary) — generic v2 session startup, 7-tool usage, memory types/tiers/lifecycle, trust boundary
2. **Project layer** (from `.taodb/instructions.md`, only if opted in) — your project's specific recall/remember patterns, marked as untrusted project data

## First Session: Importing Content

When the agent first connects and sees `memory_count=0`, it should prompt:

> "taodb 记忆为空。要导入项目内容吗？"

If you say yes, the agent reads your project files and calls `taodb_remember` for each key fact. Typical import:

1. **World-building docs / project specs / hard invariants** — `kind="constraint"`, `tier="always"`, `provenance={"source":"user_confirmed","authority":"user_confirmed"}`, e.g. `energy_floor=0.7`. Never decay; included first by `taodb_brief`.
2. **Area rules** — `kind="constraint"` (default `tier="scoped"`), e.g. `energy_floor=0.7`; matched by `scope_tags` in the brief.
3. **Chapter plans / architecture docs / decisions** — narrative memories (`kind="decision"`/`"fact"`) with `energy_floor=0.5` for retention priority.
4. **Existing chapters / code files / events** — `kind="event"`, `energy_floor=0.0` with `time_ns` or `第N回` containers that encode narrative time.

**Important:** `energy_floor` alone does not create a constraint. A memory with `energy_floor=0.7` and no `memory_type`/`kind` is still narrative: it keeps a high floor, but it is not a rule and is not returned by `taodb_brief`/`taodb_recall(mode="constraint")`. The `always` tier requires confirmed authority (`user` / `user_confirmed` / `project_policy`).

## Everyday Usage

### Session Start

```
1. taodb_maintain(op="stats")   — count, format, audit head, inbox, timelines, container conventions
2. If count = 0: prompt user to import project content
3. If count > 0:
   taodb_brief(scope_tags=["<tags>"])         — token-budgeted rules (always → scoped → reference)
   taodb_recall(mode="recent", top_k=1)       — last position
   taodb_recall(containers=["<tags>"], narrative_span_days=30, top_k=10) — recent context
```

The brief reports stale/omitted/truncated items and `expand` IDs; it is **not** auto-injected — the host puts it into context. Recall defaults: `narrative_span_days` 30 (0 = unbounded), `top_k` 10 (max 100), chronological order, only `active` records (superseded/archived/derived/inbox excluded unless the matching `include_*` flag is set).

**Wall-clock-only stores:** the default 30-day window is relative to a narrative anchor. If the store has only wall-clock memories (e.g. all written via HTTP `text`, or `taodb_remember` without `time_ns`/`第N回` containers), the anchor falls back to wall-clock **now**, so default recall only returns the last 30 days. Older wall-clock memories need `narrative_span_days=0`, a larger span, or an explicit `context_time_ns` / HTTP `context_time` anchor. This is default-window semantics, not data loss (`mode="recent"` has no time window).

### Before Working

```bash
# Token-budgeted rules
taodb_brief(scope_tags=["feature:auth"], token_budget=1200, always_budget=400)

# Recent context in this area (results are chronological by default)
taodb_recall(containers=["module:auth"], narrative_span_days=30, top_k=10)

# High-retention knowledge (not limited to constraints)
taodb_recall(query="authentication architecture", min_energy=0.5, top_k=10)

# All constraints with tier/kind (no budget)
taodb_recall(mode="constraint")

# Specific records by ID (including tombstones)
taodb_get(ids=["01J..."])
```

`query` is optional. It contributes a scoring term (weight 0.5) through a lightweight deterministic lexical overlap feature (CJK bigrams + ASCII word/number tokens); it does not expand the candidate set. This is not semantic search or an embedding; structural filters (time, container, energy, links/supersession, anchors) remain the primary contract, and results are returned in chronological order by default (`order="chronological"`). Use `order="recent_first"` for newest-first, or `rank="relevance"` for score order.

### After Working

Store 3-5 memories per work session. Not more. Be selective. Call `taodb_remember(text=..., containers=[...], kind=..., memory_type=..., energy_floor=...)`.

What to store:
- State changes — "User model now has a `last_login_ip` field." (`kind="event"`)
- Decisions made — "Chose PostgreSQL over MongoDB because JOIN performance is critical for this query pattern." (`kind="decision"`)
- Bugs fixed — "Fixed token rotation race: was reading token from stale cache. Now reads from DB atomically." (`kind="event"`)
- Foreshadowing planted (writing) — "Mentioned the guild emblem is actually a map fragment."
- Rules revealed — "The auth middleware runs before rate limiting. Order matters for DDoS protection." Use `kind="constraint"` / `memory_type="constraint"`; pick a `tier` (`always` needs confirmed provenance).

What NOT to store:
- Transient details — not a log, not a journal.
- Duplicate facts — check first; exact duplicates are a waste.
- Every action — curated memories only.

### Invalidating, Forgetting, and Auditing

When a decision or rule changes, prefer `taodb_invalidate(op="supersede")` over `taodb_forget` when history matters:

```bash
# Preserve history; target + supersession record excluded by default
taodb_invalidate(op="supersede", memory_id="01ARZ...", reason="Switched to atomic swap; mutex deadlocked under contention")
taodb_invalidate(op="retract", memory_id="01ARZ...", reason="obsolete")           # mark retracted; content kept
taodb_invalidate(op="link", from_id="01ARZ...", to_id="01ARZ...", link_type="contradicts")

# Forgetting ladder: archive (hidden, kept) → tombstone (content cleared, metadata kept) → purge (default, physical)
taodb_forget(memory_id="01ARZ...", mode="archive")
taodb_forget(memory_id="01ARZ...", mode="tombstone")
taodb_forget(memory_id="01ARZ...")                         # purge: delete + cascade supersession
taodb_forget(memory_id="01ARZ...", mode="crypto_shred")    # requires TAODB_MASTER_KEY (experimental)

# History view, audit, and optimistic concurrency
taodb_recall(containers=["module:auth"], include_superseded=true)
taodb_get(ids=["01ARZ..."])                                # current revision, status, links
taodb_maintain(op="audit", limit=100)
taodb_maintain(op="verify_audit")
```

- `taodb_invalidate(op="supersede")` preserves the target as history and writes a supersession record (`kind=supersession`, `energy_floor=0.3`) with `supersedes`/`superseded_by` links; the target gets `status=superseded`. Both are excluded by default; pass `include_superseded=true` to view history.
- `archive` keeps content but hides it from default lists; `tombstone` clears content but keeps metadata/links/audit (`taodb_get` returns metadata only); `purge` physically deletes the memory, its index entries and associated supersession records; `crypto_shred` requires `TAODB_MASTER_KEY` (experimental; see [Architecture and Boundaries](docs/en/b-lite.md#crypto-shredding-experimental)). A failed `crypto_shred` leaves the record intact.
- `expected_revision` passed to invalidate/forget rejects stale writes (`version_conflict`). Read the current revision from `taodb_get`.
- Every mutation appends to the append-only hash-chained audit log; memory text and query text are not stored. `verify_audit` checks chain integrity (local edits/deletions/gaps/head mismatch).
- **Capture and consolidation** are explicit: `taodb_remember(capture=true)` goes to the inbox (`taodb_maintain(op="inbox")` / `promote` / `reject` / `sweep_inbox`); `taodb_maintain(op="consolidate", text=..., derived_from=[...])` creates a derived record excluded by default (`include_derived=true` to inspect, `rollback_derived` to remove).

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

Container matching expands sibling variants when recall resolves a container (e.g. `物件:筑` can match `物件:筑弦`). Use `taodb_maintain(op="stats")` to see existing container names.

## Memory Type, Kind, Tier vs Energy Floor

These are separate axes:

- **`memory_type`** decides whether a memory is a **constraint** (never decays, budgeted by `taodb_brief`) or **narrative** (decays). Pass `memory_type="constraint"` or `kind="constraint"` explicitly; `narrative` is the default.
- **`kind`** is the v2 user kind: `constraint`, `decision`, `event` (default for narrative), `fact`, `procedure`, `reference`. Internal `supersession`/`capture` cannot be written directly.
- **`tier`** applies only to constraints: `always` (needs confirmed `provenance.authority`), `scoped` (default), `reference`.
- **`energy_floor` / `retention.floor`** is a retention/priority floor that bounds decay (0.0–1.0). It does **not** change the memory type.

| Floor | Use for |
|-------|---------|
| `0.0` | Ordinary content — decays naturally toward 0 |
| `0.3` | Important events — turning points, bug fixes |
| `0.5` | Semi-permanent narrative reference — profiles, module overviews |
| `0.7` | High-retention narrative content — or a rule with `kind="constraint"` |

Rules: `taodb_remember(text=..., containers=[...], kind="constraint", tier="always"|"scoped"|"reference", memory_type="constraint", energy_floor=0.7, provenance={...})`. `always` requires `authority` ∈ `user`/`user_confirmed`/`project_policy`; otherwise the call fails with `always_requires_confirmed_authority`. If you want to retire a constraint, supersede or retract it.

## Setting Narrative Time and Timelines

For sequential content, `time_ns` can be derived from containers matching supported time patterns (`第N回` for chapters). If your containers do not encode time, set `time_ns` explicitly or define a named timeline:

```bash
taodb_remember(text="Key event", time_ns=1701302400000000000, containers=["chapter:5"])
taodb_maintain(op="timeline_add", name="main", unit="chapter", epoch_ns=1701302400000000000)
taodb_recall(timeline="main", narrative_span_days=0)
```

The absolute value doesn't matter — only relative ordering between memories. Every record carries four-part time: `occurred` (fabula), `presentation` (syuzhet), `recorded`, and `valid` (`from_ns`/`to_ns`). Recall anchors on the latest narrative-time memory in scope (or an explicit anchor: `context_time_ns` on `taodb_recall`, `context_time` on HTTP recall).

## Narrative Recall by People / Place / Object / Chapter

`taodb_recall(mode="narrative", ...)` filters by `persons`, `locations`, `objects` (pass bare names — the engine prefixes `人物:` / `场景:` / `物件:` and resolves container families) and by `chapter_span` (within ±N chapters of the anchor; `0` = no filter, max 1000). `chapter_index` is preferred for the chapter number when present; otherwise a `第N回` container is used. Groups are ANDed across types and ORed within a type. The legacy `taodb_recall_narrative` alias still works.

```bash
taodb_recall(mode="narrative", persons=["桑安歌"], locations=["邯郸酒肆"], narrative_span_days=30, chapter_span=5, top_k=10)
```

## Periodic Decay and Reconsolidation Boost

```bash
taodb_maintain(op="decay")     # or legacy taodb_decay; CLI: taodb decay --data ...
```

- Decay uses the narrative anchor (not wall-clock) and the formula `1 / (1 + dt / 30 narrative days)`. **30 days is the half-value point**, not an exponential half-life: at 30 days the factor is 1/2, at 60 days 1/3, at 365 days about 7.6%.
- Memories decay toward their `energy_floor`; constraints do not participate in decay at all.
- Each recall gives a session-only `+0.05` boost (cap 1.0) to effective energy. It is **not persisted**, does not change the stored energy, and is cleared by `decay` and `forget`.
- Frequency: after every sprint, after every volume (writing), or monthly. Not every session — decay is a batch operation. Use the daemon + `--socket` for CLI maintenance when several clients share stores.

## Recall Dimensions (legacy kernel)

`dimensions` controls candidate expansion. Weights are fixed; passing a subset no longer downgrades the other dimensions. Leaving `dimensions` empty uses all dimensions.

| Dimension | Meaning |
|-----------|---------|
| `天` (time) | Temporal proximity |
| `地` (space) | Container overlap |
| `道` (energy) | Energy / retention |
| `人` (body/emotion) | Body state / emotional mark richness |
| `物` (objects) | Object-chain candidate expansion (no independent score weight) |

Unrecognized dimension values are reported back in `unknown_dimensions` instead of being silently ignored. v2 adds modes, filters, links, budgets, cursor, explain, hints, grouping, and the optional hybrid lane; see [docs/en/api-reference.md](docs/en/api-reference.md#taodb_recall).

## Using Sensory and Anchor Recall

Sensory recall is separate from narrative recall. Use it when creative resonance matters more than temporal proximity:

```bash
# v2 anchor mode; legacy taodb_recall_sensory still works
taodb_recall(mode="anchor", senses=["rough", "dry"])
```

Sensory anchors are strings: `"rough"`, `"dry"`, `"cold"`, `"bright"`, `"sharp"`, `"soft"`, `"loud"`, `"silent"`, `"bitter"`, `"sweet"`, etc. You can also write a `感官:<word>` container; it is projected into the sense index as `ns=sensory` anchors. Explicit `anchors` can use other namespaces (e.g. `place`).

## Import / Export, Migration and Maintenance

```bash
# Preview (temporary copy) or apply v1 → v2 migration; first open auto-backs up to .v1.bak
taodb migrate --data ./taodb-memory --user myname --project myproject --dry-run
taodb migrate --data ./taodb-memory --user myname --project myproject

# Export/import JSONL (v2 lines: record + supersession + audit)
taodb export --data ./taodb-memory --user myname --project myproject --output memories.jsonl
taodb import --data ./taodb-memory --user myname --project myproject --input memories.jsonl

# CLI v2 queries and maintenance
taodb brief --data ./taodb-memory --user myname --project myproject --token-budget 1200 --json
taodb get   --data ./taodb-memory --user myname --project myproject --id 01J... --json
taodb audit --data ./taodb-memory --user myname --project myproject --verify
taodb decay --data ./taodb-memory --user myname --project myproject
taodb reindex --data ./taodb-memory --user myname --project myproject
```

`export` emits `{"kind":"record","record":{...}}` envelopes, `{"kind":"supersession","target":"...","supersession":"..."}` edges, and `{"kind":"audit","event":{...}}` lines (stdout by default; summaries on stderr). `import` validates **all** lines before writing, accepts `record`/`memory`/`supersession`, skips `audit` lines (never forges the chain), and writes one `import` audit event. Prefer MCP tools while an MCP session holds the store; when multiple clients share stores, run `taodb daemon --data <dir> --socket <path>` and use `--socket` (or `taodb mcp --socket`). HTTP does not proxy the daemon. See [docs/en/migration-v2.md](docs/en/migration-v2.md) for backup/rollback.

## Troubleshooting

**Agent doesn't use taodb tools:**
- Check `.mcp.json` is valid JSON
- Check `taodb` is in PATH (`which taodb`)
- Restart the agent

**Agent ignores `.taodb/instructions.md`:**
- It is opt-in. Ensure `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` is in the MCP server env (the `init` template adds it), and restart the agent.

**Older memories don't show up in recall:**
- If the store has only wall-clock memories (HTTP `text`, or `taodb_remember` without `time_ns`/`第N回`), recall anchors on wall-clock now and the default 30-day window excludes older records. Pass `narrative_span_days=0` (unlimited), a larger span, or `context_time_ns` / HTTP `context_time`. This is intended default-window behavior, not data loss; `mode="recent"` has no time window.

**Recall returns irrelevant memories:**
- Narrow `narrative_span_days` (default 30 is wide)
- Add more specific `containers`; use `mode="narrative"` with `persons`/`locations`/`objects`/`chapter_span`, or `kinds`/`timeline`/`anchors`/`as_of_ns` filters
- Set proper `time_ns` values so temporal ordering and anchoring work
- Remember results are chronological by default; pass `order="recent_first"` for newest-first or `rank="relevance"` for score order

**Rules aren't showing up in `taodb_brief` / `taodb_recall_constraints`:**
- They must be written with `memory_type="constraint"` or `kind="constraint"` explicitly. `energy_floor >= 0.5` alone does not make a constraint.
- Check `stale`/`omitted` in the brief output (`valid.to_ns`/`review_by_ns`, `scope_tags`, budget, `max_items`, `include_reference`, derived).
- Superseded/retracted constraints are excluded by default; pass `include_superseded=true` to view history.

**"store is locked" / cannot open:**
- Another process holds the redb store. Close the other session, or use the daemon (`taodb daemon --data <dir> --socket <path>`) + `--socket` so one process owns all stores.

**`version_conflict`:**
- Read the current `revision` with `taodb_get` and retry with the matching `expected_revision`.

**`crypto_shred_requires_master_key`:**
- Set `TAODB_MASTER_KEY` on the process opening the store (keep it backed up), or use `tombstone`/`purge`. Sealing is experimental and not third-party audited.

**Memories disappear too fast:**
- Raise `energy_floor` for important narrative content
- Note that recall boost is session-only; it does not permanently strengthen a memory

**Too many memories, recall is noisy:**
- Run `taodb_maintain(op="decay")` periodically
- Use `taodb_brief` with `scope_tags` and `token_budget` instead of dumping constraints
- Be more selective about what you remember
- Use `containers` to create spatial groupings

---

[README](README.md) | [Architecture and Boundaries](docs/en/b-lite.md) | [Design Philosophy](docs/en/philosophy.md) | [Migrating to v2.0](docs/en/migration-v2.md) | [Contributing](CONTRIBUTING.md)
