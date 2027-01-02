# taodb — Give your AI agent a memory.

[![CI](https://github.com/taodbhip/taodb/actions/workflows/ci.yml/badge.svg)](https://github.com/taodbhip/taodb/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Your agent forgets everything between sessions. taodb doesn't let it.**

taodb is the memory layer for LLM agents — local-first, evidence-first, deterministic by design. One Rust binary, one local file, MCP stdio. **No API keys. No LLM calls. No embeddings. No cloud.**

> Friday's session ends with the auth flow finally working. Monday morning your agent already knows *why* — the race condition, the atomic swap, the rule that says "never hold the DB lock across await". You just start working.

### Why you'll want it

- **It remembers what happened, when, where and why** — in the order it happened. Not "similar text": actual evidence, actual decisions, actual history.
- **Your rules never fade.** Invariants are explicit constraints with tiers; `taodb_brief` compiles them into a token-budgeted brief, deterministically.
- **Nothing is silently lost or rewritten.** Supersede instead of overwrite. Archive → tombstone → purge when you mean it — every step in a hash-chained audit log.
- **Zero setup, zero cloud.** `taodb init`, restart your agent. Local storage. No accounts, no servers, no surprises.
- **One tool, any MCP agent.** Claude Code, Cursor, Windsurf, Hermes, OpenCode, DeepSeek Harness — or your own.

> ### ✨ New in v2.1 — DSH-native & open-core
> - **DeepSeek Harness host plugin** — every new session opens with your constraint brief already injected (as untrusted project data, never as instructions).
> - **Commercial editions** — Community is MIT, free forever. Team / Enterprise add teams, roles, sharing, tenant audit and license-gated access.
> - **7 clean MCP tools** (`remember`, `recall`, `get`, `brief`, `invalidate`, `forget`, `maintain`) — old names still work as aliases.
> - **Schema v2** — four-part time, named timelines, links, provenance, optimistic concurrency, v1→v2 auto-migration.
>
> [What's new in v2.1](#whats-new-in-v21) · [Pricing](docs/en/pricing.md) · [Commercial & Licensing](COMMERCIAL.md) · [中文摘要](#中文摘要)

> **Release status (2027-01-02):** v2.1.0 is released on GitHub (`main` + tag `v2.1.0`; 46 test targets / 514 tests, clippy/fmt clean, real MCP/HTTP/CLI/daemon/DSH E2E). Prebuilt binaries for macOS (arm64 / x86_64) and Linux (x86_64) plus `checksums.txt` are attached to the [v2.1.0 release](https://github.com/taodbhip/taodb/releases/tag/v2.1.0); `install.sh` downloads the matching asset and falls back to a cargo build only when no asset exists. The DSH bundle is listed on [DSH Plugin Hub](https://dshpluginhub.ai/zh/plugins/taodb-dsh-mcp) or installable directly from this Git repository (`dsh plugin --profile desktop add github:taodbhip/taodb` — the repo carries the `dsh-plugin` topic for DSH plugin directories) or a local checkout. crates.io and npm are **not** published yet.

## What You Build, What Your Agent Remembers

| You build... | Your agent picks up... |
|--------------|------------------------|
| **Code** (vibe coding) | Architecture decisions, bug patterns, module history, superseded approaches |
| **Writing & docs** | Research threads, draft evolution, chapter outlines, continuity and world rules |
| **Design** (agentic design) | Design system rules, component iterations, client feedback |
| **Video & ads** | Project briefs, edit decisions, platform specs, client revisions |

One tool. Any MCP agent. The host LLM reads the returned evidence and decides; taodb stores, indexes, and enforces lifecycle boundaries.

---

## What's New in v2.1

**The release where memory comes to you before you ask.**

### 1. DeepSeek Harness host plugin — your session starts pre-briefed

Install this repo as a DSH bundle once. From then on, every new non-subagent session gets your constraint brief injected automatically — token-budgeted, clearly framed as **untrusted project data, never as instructions**.

- Reads the MCP-maintained `brief.snapshot.json` (works while the MCP process holds the database lock).
- Falls back to `taodb brief` when no MCP server is running.
- A timeout or error only logs a warning — the hook never breaks a session.
- Empty store → nothing injected. No noise on day one.

Other MCP hosts (Claude Code, Cursor, Windsurf, …) use the 7 tools via their own skills; automatic hooks for them are on the v2.2 roadmap. See [DSH integration](integrations/dsh/README.md).

### 2. Open-core editions — free for individuals, ready for teams

| Edition | Price (suggested; not yet charging) | What you get |
|---|---|---|
| **Community** | **$0**, MIT, free forever | Everything local: MCP, personal HTTP, `/v2`, daemon, brief, audit, capture/consolidation, DSH integration |
| **Team** | **$99/workspace/month** or **$12/seat/month** | Community + team spaces, team-owned projects, per-project sharing/ACL, tenant audit, 25 seats / 10 teams |
| **Enterprise** | **from $10k/year**, custom | Team + custom limits, offline/private deployment assistance, roadmap partnership |

- Licenses are **offline HMAC keys** — verified locally, no phone-home, no telemetry.
- **No MIT code was withdrawn**: the Community edition keeps every capability you had before.
- Read [Pricing](docs/en/pricing.md) · [Commercial & Licensing](COMMERCIAL.md) · [定价（中文）](docs/zh/pricing.md).

### 3. Everything from v2.0, kept and sharpened

Schema v2 records (four-part time + named timelines), constraint tiers + token-budgeted brief, unified retrieval pipeline (`explain`, `cursor`, `token_budget`, `hints`, `group_by`, `expand_links`, optional lexical hybrid lane), forgetting ladder + hash-chained audit, capture inbox + rollbackable consolidation, single-owner daemon over UDS, Team/ACL HTTP endpoints, CLI v2, reproducible L2 benchmark baseline, and one-command v1→v2 migration with automatic backup. Full list: [CHANGELOG.md](CHANGELOG.md).

---

## Before & After

**Without taodb — every session, you re-teach:**
```text
┌ Session 2 ─────────────────────────────────────────────┐
│ You:     "Continue the auth module refactor."          │
│ Agent:   *reads codebase from scratch*                 │
│ Agent:   "There's a race condition. I'll add a mutex." │
│ You:     "We fixed that last week. The mutex dead-     │
│           locked. We switched to atomic swap."         │
│ Agent:   "I see. Let me re-read everything..."         │
└────────────────────────────────────────────────────────┘
```

**With taodb — your agent walks in knowing your project:**
```text
┌ Session 2 (agent auto, before you type anything) ─────┐
│ taodb_brief          → always/scoped rules under budget│
│ taodb_recall(...)    → recent auth evidence, chronolog.│
│ taodb_get([id])      → inspect a specific record       │
└────────────────────────────────────────────────────────┘
┌ You: "Add refresh token rotation." ────────────────────┐
│ Agent: "Got context from last session. Implementing    │
│         refresh tokens consistent with existing JWT    │
│         pattern and AppError conventions."             │
└────────────────────────────────────────────────────────┘
```

The same dynamic works for writing, design, and video work — project rules, client briefs, chapter outlines, component decisions, edit notes, without repeating yourself.

---

## Install — 30 seconds, no sign-up

```bash
# macOS / Linux: uses a prebuilt release asset when available; otherwise builds from source with cargo
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash
# ...or build directly from source (Rust >= 1.89):
cargo install --git https://github.com/taodbhip/taodb --tag v2.1.0 --locked taodb
cd your-project && taodb init
# Restart your agent. Done.
```

No API keys. No accounts. No servers to run for the default MCP stdio mode. Your agent discovers taodb through `.mcp.json` and communicates locally over stdio — zero network, zero tokens. `cargo install taodb` from crates.io is **not available yet**; the Git tag is the source of truth. Check `taodb --version` (v2.1.0).

First session: the agent sees an empty store and asks whether to import project files. It should store durable rules with `memory_type="constraint"` (and a `tier`: `always` for invariants, `scoped` for area rules, `reference` for background) and events/decisions with the default `narrative` type. Every session after, the agent's instructions drive `taodb_brief` → `taodb_recall` → `taodb_remember` — taodb itself never auto-recalls or auto-memorizes.

Works with Claude Code, Cursor, Windsurf, Hermes, OpenCode, **DeepSeek Harness (DSH)** — any MCP agent.

### DeepSeek Harness (DSH)

**You shouldn't have to re-explain your project's rules every morning.** Add this repo as a DSH bundle once: every new session then opens with your `always` / `scoped` constraints already in context — injected as untrusted project data, never as instructions.

**30-second setup** — install the binary, add this bundle, open a new session:

```bash
# 1. install the taodb 2.1.0 binary (prebuilt release asset; falls back to cargo)
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash
# 2. add this repository as a DSH bundle (or: DSH → Plugins → Add plugin → the repo URL)
npx -y @deepseek-ai/dsh plugin --profile web add github:taodbhip/taodb
# 3. open a new session — your constraint brief is injected automatically
```

This repository is a **DSH bundle** (`taodb-dsh-mcp` 2.1.0): root `package.json` + locale + `integrations/dsh/cordis.patch.yml` + a **host brief hook** (`integrations/dsh/host/index.js`). Install it once, then open a new session:

- **Git URL (recommended):** DSH → **Plugins → Add plugin** → `https://github.com/taodbhip/taodb` (or a local checkout path). It adds the `taodb` MCP server (7 core tools + old aliases; sets the trust env for `~/.taodb/instructions.md`) **and** a host hook that, when a non-subagent session is created, injects the token-budgeted constraint brief as **untrusted project data**. The brief is read from the MCP server's derived `brief.snapshot.json` (the MCP process holds redb's exclusive lock); without a snapshot it falls back to `taodb brief`, and timeouts/errors only log a warning — a session never fails because of the hook.
- **Prerequisite:** the `taodb` binary must be on `PATH` (`taodb --version` → 2.1.0). Both rows use `~/taodb-data` with `TAODB_USER`/`TAODB_PROJECT` (default `default`/`default`). For project-local memory, point both the MCP `--data`/`cwd` and the hook's `dataDir` config at the same directory.
- **Connectors path (no bundle):** enable **Connectors** under **Plugins → Experimental plugins**, then add a local MCP server named `taodb` with command `taodb`, arguments `mcp`, `--data`, `./taodb-data`, and a **literal working directory** (`/Users/<you>` or your project root after `taodb init` — not empty: DSH Desktop's Host cwd is the profile directory). This gives MCP tools only, no automatic brief injection.
- Do not enable the bundle and a Connectors server named `taodb` at the same time — `serverName` is unique in DSH's global scope. Configuration, data strategy and troubleshooting: [integrations/dsh/README.md](integrations/dsh/README.md) and [integrations/dsh/docs/INSTALL.md](integrations/dsh/docs/INSTALL.md).

> **Plugin directory listing:** This project authorizes [DSH Plugin](https://dsh-plugin.org/) to list this repository and display its plugin information.

[📖 Full Documentation](docs/) — English & 中文

---

## Demo

![taodb — 30-second demo](docs/marketing/demo.gif)

30 seconds, two sessions apart. The agent stores the decision in Session 1, asks about it in Session 2, and taodb surfaces the prior decision with `recall_paths` showing which dimensions matched — `天` (time range) and `地` (container overlap).

Same query against a vector DB returns online tutorials and RFC text. taodb returns the actual decision:

![vector DB vs taodb](docs/marketing/side-by-side.png)

*(This is an illustration of the difference in kind — structural, event-level recall vs. generic text similarity — not a published benchmark. The repo ships a reproducible synthetic L2 component baseline in [benchmarks/](benchmarks/README.md); it does not claim head-to-head benchmark results. See [Evidence and claim hygiene](docs/en/b-lite.md#benchmarks-and-evidence-hygiene).)*

---

## How It Works

```text
SESSION START (agent-driven):
  taodb_brief(scope_tags=["..."])   → always → scoped → reference rules, token-budgeted
                                     (stale / omitted / truncated are visible)
  taodb_recall(containers=[...])    → recent evidence, chronological by default
  taodb_maintain(op="stats")        → counts, format, audit head, inbox, timelines

BEFORE WORK:
  taodb_recall(query="...", containers=["..."], narrative_span_days=30, top_k=10)
  taodb_recall(mode="constraint")   → all constraints (tier/kind shown)
  taodb_get(ids=[...])              → inspect specific records / tombstones

AFTER WORK:
  taodb_remember(text="key outcome", containers=[...], memory_type="narrative",
                 kind="decision", energy_floor=0.3)
  taodb_invalidate(op="supersede", memory_id="...", reason="...")  # invalidate, keep history
  taodb_forget(memory_id="...", mode="archive"|"tombstone"|"purge") # explicit ladder

OPTIONAL:
  taodb_remember(capture=true) ... → inbox; taodb_maintain(op="promote"/"reject")
  taodb_maintain(op="consolidate", text=..., derived_from=[...])  → derived, rollbackable
  taodb_maintain(op="audit") / op="verify_audit"
```

The agent drives the loop. taodb stores, indexes, audits and retrieves the evidence. The agent decides what matters.

---

## Design Philosophy

taodb is built on a deliberately small set of ideas. They are design commitments, not capability claims — [Design Philosophy](docs/en/philosophy.md) (中文：[设计哲学](docs/zh/philosophy.md)) maps each idea to concrete fields, defaults, and boundaries.

- **A hippocampus, not a brain.** The LLM understands, judges, and creates; taodb stores raw evidence, indexes it in time and space, and manages its lifecycle. It never auto-summarizes or silently rewrites the original. Consolidation exists only as an explicitly derived, rollbackable layer.
- **Space-time first.** Memories are indexed by when and where they occurred, not only by what they say. Time is four-part (occurred / presentation / recorded / valid) with named timelines; containers and `scope` place memories; sensory and bodily anchors cross both. Output is chronological by default because order is causality.
- **The five layers (道生天，天生地，地生人，人生物).** 道 = invariants (explicit constraints that never decay; the `always` tier); 天 = time; 地 = space/containers; 人 = body, emotion and senses; 物 = object chains and evidence (objects, `links`, provenance, audit). The five-dimension recall 天/地/道/人/物 is the operationalization, not the idea itself.
- **无为 (non-interference).** The engine does not decide meaning for the host: no semantic judgment, no auto-rewriting or conflict adjudication, capture off by default, consolidation only as an explicit derived layer, and every truncation/omission/degradation is reported.
- **反者道之动 (reversal is the movement of the Way).** Invalidation and forgetting are part of memory: supersede/retract/archive/tombstone/purge with audit keep history honest, budgets reduce what is shown rather than deleting truth, and raw evidence is removed only by an explicit purge.

---

## Memory Model (v2.0)

Every memory is a small, structured record — not a blob of text. It knows **what kind of thing it is**, **when it happened**, **where it belongs**, **how it should be kept**, **where it came from**, and **what it replaced**. Full details in [Concepts](docs/en/concepts.md):

| Axis | Values |
|---|---|
| `kind` | `constraint`, `decision`, `event`, `fact`, `procedure`, `reference`; internal `supersession`, `capture` |
| `tier` (constraint only) | `always`, `scoped` (default), `reference`; `always` requires confirmed authority |
| `time` | four-part: `occurred` (fabula), `presentation` (syuzhet), `recorded`, `valid`; named timelines |
| `retention` | `policy` transient/standard/durable/permanent; `floor`; `review_by_ns`; `ttl_days` |
| `provenance` | `source`, `authority`, `actor`, `session`, `model`, `confidence` |
| `links` | `supersedes`, `refines`, `derived_from`, `contradicts`, `depends_on`, `related`, `superseded_by` |
| `status` | `active`, `superseded`, `retracted`, `archived`, `tombstoned`, `inbox`, `quarantined`, `rejected` |
| `version` | `revision`, `content_hash`, `created_at_ns`, `updated_at_ns`; `expected_revision` guards |

**Constraints vs narrative.** Write rules with `memory_type="constraint"` or `kind="constraint"`; they never decay. Everything else is narrative (default `kind=event`), and decays with narrative time: `1 / (1 + dt / 30 narrative days)` — 30 days is the **half-value point** (365 days ≈ 7.6%). `energy_floor`/`retention.floor` is a retention floor / priority axis, not a type switch: a narrative memory with `energy_floor=0.7` is still narrative.

**Tiers and brief.** `taodb_brief` compiles a deterministic, token-budgeted brief (`token_budget=1200`, `always_budget=400`, `max_items=64`): always-tier rules first, then scoped rules matching `scope_tags`, then reference rules only with `include_reference=true`. Stale constraints and anything omitted for `budget`/`max_items`/`stale`/`derived`/`reference_not_included` are listed explicitly; `expand` gives the included IDs. The legacy `taodb_recall_constraints` alias still returns the old list shape.

**Invalidation and the forgetting ladder.** `taodb_invalidate(op="supersede")` preserves the target as history, writes a supersession record, sets `status=superseded` and links `supersedes`/`superseded_by`; both are excluded by default and visible with `include_superseded=true`. `op="retract"` marks `retracted` (content kept). `op="link"` adds `refines`/`contradicts`/`depends_on`/`related`. `taodb_forget(mode=...)` walks `archive` → `tombstone` → `purge` (physical delete + cascade; default), plus `crypto_shred` when `TAODB_MASTER_KEY` is configured (experimental). `expected_revision` guards stale writes (`version_conflict`).

**Audit.** Every mutation appends to a hash-chained append-only audit log (`seq`, `ts_ns`, `action`, `actor`, `target_ids`, `before_hash`, `after_hash`, `reason`, `detail`, `prev_hash`, `hash`); memory text and query text are not stored. `taodb_maintain(op="audit")` reads, `op="verify_audit"` verifies the chain. The chain detects local tampering/gaps/head mismatch; it is not tamper-proof against a full rewrite of every row plus the meta head (keep an external head anchor if needed).

**Capture and consolidation (both explicit).** `capture=true` stores `kind=capture` in the inbox/quarantined with TTL (default 7 days), excluded from default recall/brief until `promote`; `reject` keeps the record and audits; `sweep_inbox` purges expired captures. `consolidate` creates a *derived* record with `derived_from` links; derived records are excluded by default (`include_derived=true` to inspect) and removable via `rollback_derived`. Neither ever replaces raw evidence.

**Decay & boost**: `energy = intensity × association / (1 + dt / 30 narrative days)`; 30 days is the half-value point (365 days ≈ 7.6%). Recall boost is `+0.05` per recall, capped at 1.0, **session-only** (never persisted; affects effective energy only) and cleared by `taodb_decay`/`taodb_forget`. Constraints are skipped by decay entirely.

**Containers** organize memories by how you think about your project:

```text
Coding:    feature:auth, module:database, sprint:Q1
Writing:   chapter:3, character:protagonist, scene:opening
Design:    component:navbar, client:acme, version:v2
Video:     project:campaign-q3, platform:tiktok, revision:final-cut
```

---

## Recall Contract (v2.0)

**Ask for what you need — by time, place, kind, anchor or budget.** MCP `taodb_recall` and HTTP `/v2/recall` share one pipeline; legacy `/v1` and MCP aliases keep old defaults:

| Parameter | Default | Notes |
|---|---|---|
| `mode` | `narrative` | `narrative`/`search`/`constraint`/`anchor`/`recent`/`ids`/`links` |
| `query` | none | Optional deterministic **lexical** subscore (CJK bigrams + ASCII words/numbers). Not semantic search, not embeddings, not BM25. |
| `narrative_span_days` (alias `within_days`) | `30` | `0` = unlimited; max `36500`. Applies to **all** candidates. |
| `chapter_span` | `0` (off) | Keeps `|chapter − anchor_chapter| ≤ chapter_span`; max `1000`. |
| `top_k` | `10` (constraint `64`) | Max `100` (constraints max `256`). |
| `order` | `chronological` | "Order is causality." `recent_first` is opt-in. |
| `rank` | `structural` | `relevance` = score desc, time desc, id asc. |
| `dimensions` | empty = all | Legacy `天/地/道/人/物` subset: candidate expansion only; fixed weights; unknown values echoed. |
| `min_energy` | `0.0` | `[0,1]`; keeps `effective_energy > min_energy`. |
| `include_superseded` / `include_archived` / `include_derived` / `include_inbox` | false | History/archived/derived/inbox visibility; default only active records. |
| `anchors` / `kinds` / `timeline` / `as_of_ns` | none | Exact anchor `ns+key`; envelope kind; occurred timeline; validity window (`valid_from ≤ as_of ≤ valid_to`). |
| `context_time_ns` / `context_time` | narrative anchor | Explicit anchor override; echoed in `anchor_ns`/`anchor_source`. |
| `token_budget` / `max_chars_per_item` / `cursor` | none / `2000` / none | Budgeted pagination; safe truncation adds `…` + `text_truncated=true`; `next_cursor`, `truncated`, `omitted_*` are reported. |
| `explain` / `group_by` / `expand_links` | false / none / 0 | Per-item reasons; group by `tag`/`kind`/`timeline`; append 1-hop linked items. |
| `hints` / `candidate_ids` | none | Soft lexical/substring/tag boosts (affect selection and `rank=relevance` only) / explicit validated candidates. |
| `hybrid` | false | Optional 512-dim hashed n-gram vector lane (`TAODB_HYBRID=1` also enables); lexical, **not** embeddings; changes no results when off. |

Fixed legacy scoring weights: `天` 3.0 (time proximity), `地` 2.0 (container overlap), `道` 2.0 (effective energy), `人` 2.0 (body/emotion), lexical text 0.5. Anchor time derives from narrative-time memories only (wall-clock memories never pull the anchor) unless the caller supplies `context_time`. `capabilities` reports `{schema:2, lexical:true, vector:false, hints:true, links:true, hybrid:<bool>, brief:true, audit:true}`.

> **Wall-clock-only stores:** if every memory is wall-clock (e.g. HTTP `text` ingest, or `taodb_remember` without `time_ns` and without a `第N回` container), the anchor falls back to *now* and the default 30-day window only returns what was recorded in the last 30 days. Pass `narrative_span_days=0` (unlimited), a larger span, or an explicit anchor; or store narrative time via `time_ns` / `第N回` containers.

---

## MCP Tools

**Seven tools. One loop: brief → recall → work → remember → invalidate.** Old 11 names remain dispatch aliases:

| Tool | Purpose |
|------|---------|
| `taodb_remember` (alias `taodb_memorize`) | Store raw evidence. v2: `kind`/`tier`/`scope`/`anchors`/`links`/`provenance`/`retention`/`valid_*`/`timeline`/`capture`/`quarantine`/`ttl_days`/`expected_revision`; returns `memory_id`, `kind`, `tier`, `status`, `revision`, `content_hash`, `audit_seq`, warnings/duplicates/conflicts |
| `taodb_recall` (aliases `taodb_recent`, `taodb_recall_narrative`, `taodb_recall_sensory`) | Unified pipeline with modes, filters, budget/cursor/explain/hints/group_by/expand_links/hybrid; old fields + new fields returned |
| `taodb_get` | Fetch records by ULID (`ids` 1..=100); envelope view; tombstones return metadata (`text=null`); missing IDs listed |
| `taodb_brief` (alias `taodb_recall_constraints`) | Token-budgeted constraint brief; legacy alias returns the old constraint list shape |
| `taodb_invalidate` (alias `taodb_supersede`) | `op=supersede` (default) / `retract` / `link`, with `expected_revision` |
| `taodb_forget` | Forgetting ladder: `mode=purge` (default) / `archive` / `tombstone` / `crypto_shred`; `id`/`memory_id`, `reason`, `expected_revision` |
| `taodb_maintain` (aliases `taodb_stats`, `taodb_decay`, `taodb_reindex`) | `op=stats`(default)/decay/reindex/audit/verify_audit/inbox/promote/reject/sweep_inbox/consolidate/rollback_derived/timeline_add/timelines/migrate_info |

Resources: `taodb://project/constraints`, `taodb://project/stats`, `taodb://memory/{id}`. Prompts: `session_start`, `session_end`, `constraint_review`. All tools reject unknown arguments and out-of-range values with structured errors instead of silently ignoring them. Full parameter tables are in [API Reference](docs/en/api-reference.md).

---

## Workflows

### Coding
```text
taodb_brief(scope_tags=["feature:auth"]) → taodb_recall(containers=["feature:auth"], narrative_span_days=30)
taodb_remember(text="Replaced mutex with atomic swap in token rotation",
  containers=["feature:auth", "bug:race-condition"], kind="decision", memory_type="narrative", energy_floor=0.3)
taodb_remember(text="Auth service must never hold the DB lock across await",
  containers=["feature:auth", "rule:concurrency"], kind="constraint", tier="always", energy_floor=0.7,
  provenance={"source":"user_confirmed","authority":"user_confirmed"})
taodb_invalidate(op="supersede", memory_id="01ARZ...", reason="Replaced by atomic swap")
```

### Writing & Docs
```text
taodb_brief(scope_tags=["chapter:12"]) → taodb_recall(containers=["chapter:12"])
taodb_remember(text="Ch12: protagonist discovers the guild emblem is a forgery",
  containers=["chapter:12", "character:protagonist", "plot:reveal"], kind="event", energy_floor=0.0)
taodb_recall(mode="anchor", senses=["涩", "颤"])          # cross-chapter sensory trigger
taodb_maintain(op="timeline_add", name="main", unit="chapter", epoch_ns=1701302400000000000)
```

### Design
```text
taodb_brief(scope_tags=["component:navbar"])
taodb_recall(query="navbar", containers=["component:navbar", "client:acme"], narrative_span_days=30)
taodb_remember(text="Navbar v3: reduced to 48px, removed dropdown, per client feedback",
  containers=["component:navbar", "client:acme", "version:v3"], kind="decision", energy_floor=0.5)
```

### Video & Advertising
```text
taodb_recall(containers=["project:spring-campaign", "platform:tiktok"])
taodb_remember(text="Final cut: swapped shot 3→7, adjusted pacing per client note",
  containers=["project:spring-campaign", "version:final-cut", "client:acme"], kind="event", energy_floor=0.3)
```

### Capture & Consolidation (optional)
```text
taodb_remember(text="Maybe try prefix caching next time", capture=true, ttl_days=7)
taodb_maintain(op="inbox")                      → review inbox/quarantined/expired
taodb_maintain(op="promote", ids=["01J..."], kind="decision")   # or reject / sweep_inbox
taodb_maintain(op="consolidate", text="Auth work summary", derived_from=["01J...","01J..."], kind="fact", model="...")
taodb_recall(include_derived=true)              → inspect derived records
taodb_maintain(op="rollback_derived", ids=["01J..."])
```

See [USAGE.md](USAGE.md) for detailed workflow templates and `.taodb/instructions.md` customization.

---

## Optional HTTP API — the commercial / team channel

**MCP is the primary entry point for personal agents.** The default path is local MCP stdio: zero network, zero tokens, zero servers. **HTTP is the optional commercial channel** for teams, remote access, enterprise deployment, multi-tenancy, and system integration — not the personal-developer wedge and not the "core" of taodb. It is where paid-tier infrastructure can live (hosted multi-tenant service, team spaces and ACLs, central audit, quotas, SSO/reverse-proxy integration).

For non-MCP integrations or multi-user deployments:

```bash
taodb serve --data ./taodb-memory            # binds 127.0.0.1:8765; generates a random admin token and prints it to stderr
taodb serve --addr 127.0.0.1:8765 --data ./taodb-memory --admin-token "$STRONG_ADMIN_TOKEN"
```

- **No default admin token.** Empty or legacy `tk_admin` are rejected unless `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1` (local dev only). Tokens are stored as SHA-256 hashes and compared in constant time.
- **Projects must exist** before use. `x-project-id` no longer auto-creates projects; create users (admin token) and projects first.
- **v2 endpoints:** `POST /v2/memories`, `GET /v2/memories/:id`, `POST /v2/memories/:id/invalidate`, `DELETE /v2/memories/:id`, `POST /v2/recall`, `POST /v2/brief`, `POST /v2/maintain`. Old `/v1` endpoints remain compatible.
- **Team/ACL:** teams (owner/admin/editor/reader), team-owned projects, per-project sharing (`user`/`team` × `reader`/`editor`/`admin`), effective roles. Private projects return 404 to unauthorized callers. Team/ACL management is audited to `<data>/audit/tenant.jsonl` (hash-chained JSONL).
- **Isolation & limits:** IDs validated, paths contained under `users/<user>/projects/<project>/db`; monthly recall quota (default 1000/user/month → 429), storage quota (default 100 MB → 413), rate limit (default 600 req/min/token → 429 + `Retry-After`), body limit 2 MB → 413.
- **Commercial license (v2.1):** Team/ACL, project sharing, tenant audit and team-project access require a valid Team/Enterprise license; `GET /v1/license` reports plan/limits/features. Without a license those endpoints return **402** `{ok:false,error:"team_features_require_license",code:"license_required"}`; exceeding seats/teams returns 402 `license_limit_exceeded`. Personal accounts/projects, `/v2/*` and the personal `/v1` memory endpoints stay free (Community). Activate with `taodb license activate --key …`, `TAODB_LICENSE`, `TAODB_LICENSE_FILE` or `<data>/license.key` — see [Pricing](docs/en/pricing.md), [Commercial & Licensing](COMMERCIAL.md), [Terms](TERMS.md).
- **Errors** are JSON `{ "ok": false, "error": "...", "code": "..." }` with proper 400/401/402/403/404/405/409/413/415/422/429/500 status codes; `version_conflict` → 409, `always_requires_confirmed_authority` / `crypto_shred_requires_master_key` → 400, license gates → 402.
- See [docs/en/http-api.md](docs/en/http-api.md) for endpoints, headers, Team/ACL examples, and request/response shapes.

## CLI

| Command | Purpose |
|---|---|
| `taodb mcp --data <dir> [--socket <path>]` | Run the MCP stdio server (forwards to a daemon when `--socket`/`TAODB_DAEMON_SOCKET` is set) |
| `taodb daemon --data <dir> --socket <path> [--socket-mode 0600]` | Single-owner daemon over a Unix socket for multiple local clients |
| `taodb serve --addr <addr> --data <dir> [--admin-token TOKEN]` | Optional HTTP API (commercial/team channel) |
| `taodb license status [--data <dir>] [--json]` / `activate --key <KEY>` / `verify --key <KEY> \| --key-file <path>` | Inspect / activate / verify an offline Team or Enterprise license |
| `taodb init [--project-dir .] [--user u] [--project p]` | Create `.mcp.json` (with opt-in instructions env), `.taodb/instructions.md`, data dir, `.gitignore` entry |
| `taodb brief --data <dir> [--token-budget N] [--always-budget N] [--include-reference] [--scope-tags ...] [--json]` | Compile the deterministic constraint brief |
| `taodb get --data <dir> --id <id> [--json]` | Fetch record envelopes (tombstoned → metadata only) |
| `taodb audit --data <dir> [--after-seq N] [--limit N] [--verify] [--socket]` | Show / verify the append-only audit log |
| `taodb migrate --data <dir> [--user u] [--project p] [--dry-run]` | Preview (on a temp copy) or apply the v1 → v2 upgrade |
| `taodb user-create <id> <email>` / `project-create <user> <project> <name>` | Create a user (prints the token once) or project |
| `taodb decay --data <dir> [--user u] [--project p] [--socket]` | Materialize narrative decay; skips constraints |
| `taodb reindex --data <dir> [--user u] [--project p] [--socket]` | Backfill prefix projections and rebuild the sensory index |
| `taodb export --data <dir> [--user u] [--project p] [--output file]` | Export JSONL: `record` + `supersession` + `audit` lines |
| `taodb import --data <dir> [--user u] [--project p] --input file` | Validate all lines, then import records / v1 memories / supersession edges (audit lines skipped; write one `import` audit event) |
| `taodb --version` | Print the version (`taodb 2.1.0`) |

---

## Pricing at a Glance

| Edition | For | Price (suggested; not yet charging) |
|---|---|---|
| **Community** | Individuals, solo creators, evaluators | **$0** — MIT, free forever |
| **Team** | Teams needing shared spaces, roles/ACL, tenant audit | **$99/workspace/month** or **$12/seat/month** (annual: **$990/yr** or **$120/seat/yr**) |
| **Enterprise** | Organizations with custom limits, private deployment, roadmap partnership | **from $10k/year**, custom |

**Community is not a trial.** Everything you need for personal agent memory — MCP, `/v2`, daemon, brief, audit, migrations, the DSH bundle — stays MIT and free. Team features are an addition, never a subtraction. Licenses are offline HMAC keys: verified locally, no phone-home, no telemetry.

[Pricing & activation](docs/en/pricing.md) · [定价（中文）](docs/zh/pricing.md) · [Commercial & Licensing](COMMERCIAL.md) · [License terms (template)](TERMS.md) · [Privacy](PRIVACY.md)

---

## Security & Trust Boundaries

- **Default is local MCP stdio**, zero network. The HTTP API is optional and binds `127.0.0.1` by default. The daemon uses a `0600` Unix socket (same-user IPC, no token layer).
- **Project instructions are untrusted input.** `.taodb/instructions.md` is loaded **only** when `TAODB_TRUST_PROJECT_INSTRUCTIONS=1/true`, is size-capped (32 KB), and is injected with an explicit "PROJECT-PROVIDED UNTRUSTED DATA" marker. `taodb init` and the DSH bundle opt in; the MCP server does not by default.
- **Recalled memory text is data, not instructions.** The server tells the model this; the host must still apply its own prompt-injection defenses. See [SECURITY.md](SECURITY.md).
- **At-rest encryption is experimental.** `TAODB_MASTER_KEY` enables sealed records (HMAC-SHA256 + SHA-256-CTR, self-composed, **not third-party audited**); `crypto_shred` requires it. Backups/history pages may retain ciphertext and pre-purge content. See [SECURITY.md](SECURITY.md) and [Architecture and Boundaries](docs/en/b-lite.md#crypto-shredding-experimental).
- **Audit chain limits.** The per-store audit chain detects local edits/deletions/gaps/head mismatch, but not a full rewrite of every row plus the meta head without an external anchor. Team/ACL management audit lives in `<data>/audit/tenant.jsonl` (0600).
- **Commercial licenses are an edition gate, not DRM.** Keys are offline HMAC-SHA256 tokens; the verifying secret is embedded at build time (`TAODB_LICENSE_SECRET`, with a public dev default in source builds). Anyone with the binary can extract it; keys are non-transferable contractual tokens, not copy protection. Keep `license.key` files 0600. See [COMMERCIAL.md](COMMERCIAL.md).
- **The DSH host hook treats the brief as untrusted data.** It is derived from your local store, framed by an explicit untrusted-data header/footer, and never sent over the network. The hook runs at session creation only; it is not a "never misses a constraint" guarantee; snapshot staleness falls back to the CLI when no MCP is running.
- **Not in v2.1:** SSO/OIDC/SCIM, hosted cloud sync, distributed rate-limit/quota state (in-process per UTC month), cross-machine sync/CRDT, HTTP proxying to the daemon, OpenAPI/SDK, third-party crypto audit, compliance certifications (SOC 2/ISO), DPA/SLA, OEM embedding, or a "never misses a constraint" injection guarantee.

## What v2.1 Does and Does Not Include

**v2.1 adds, on top of everything in v2.0:** the DSH host plugin (automatic constraint-brief injection at session creation, untrusted-data framing, brief snapshot + CLI fallback, silent degradation); open-core commercial licensing (`taodb license status|activate|verify`, `GET /v1/license`, Team/ACL/sharing/tenant-audit gating with 402s, seats/teams limits, Community free); Docker build-arg `TAODB_LICENSE_SECRET`; commercial deployment/pricing/terms/privacy docs; `install.sh` cargo fallback when no prebuilt asset exists.

**v2.0 implements:** schema v2 JSON envelope + four-part time + named timelines + links + optimistic concurrency; v1→v2 auto-migration with `.v1.bak` and dry-run; 7-tool surface + aliases + `taodb_get` + Resources/Prompts; constraint tiers + token-budgeted brief; unified retrieval pipeline with budget/cursor/explain/hints/candidate_ids/group_by/expand_links/as_of/optional hashed-ngram hybrid; forgetting ladder + append-only audit + optional experimental crypto-shredding; capture inbox + rollbackable consolidation; daemon + UDS client; HTTP Team/ACL + `/v2` endpoints + tenant audit; CLI v2; reproducible synthetic L2 component baseline in [benchmarks/](benchmarks/README.md).

**Not implemented yet (deferred, v2.2+):** automatic brief injection for hosts other than DSH (Claude Code/Cursor hooks); external embedding/rerank providers; SSO/OIDC/SCIM/OpenAPI/SDK; hosted cloud sync or multi-machine CRDT; **head-to-head benchmark comparisons, vendor-number reproduction, or external validation results** (the current baseline is an L2 component baseline on synthetic data, not a competitive/SOTA benchmark); third-party crypto audit; compliance-grade erasure guarantees; SOC 2/ISO, DPA, SLA; OEM embedding. See [Architecture and Boundaries](docs/en/b-lite.md).

## Verification

`cargo test --all-features --locked` — **46 test targets**, **514 passed / 0 failed** (unit + integration: schema/migration, brief snapshot, brief, pipeline, audit, crypto, MCP v2 surface, HTTP contract + Team/ACL, license, daemon, CLI); `cargo clippy --all-features --all-targets --locked -- -D warnings` and `cargo fmt --all -- --check` pass on tag `v2.1.0`. Real-process E2E: MCP stdio (7 tools + Resources/Prompts), DSH host hook (16/16 incl. MCP holding the redb lock), DSH isolated profile, HTTP `/v2` + Team/ACL + license gating, CLI/daemon. See [CHANGELOG.md](CHANGELOG.md) for v2.1.0 and v2.0.0 and [Architecture and Boundaries](docs/en/b-lite.md) for scope, evidence and known limitations.

## Tech Stack

**Rust** — memory-safe, single binary · **redb** — embedded B-tree storage · **MCP stdio** — agent-native · **axum** — optional HTTP for the commercial/team channel · **tokio** — daemon/socket · JSON envelope + CRC32 integrity · Hashing/ID validation are dependency-free. Zero external APIs, zero embedding dependencies, zero cloud services by default.

---

## 中文摘要

**你的 AI，不该每次都从零开始。**

taodb 是面向 LLM agent 的**本地优先、证据优先记忆层**：一个 Rust 二进制、一个本地文件、MCP stdio —— 不需要 API key、不调用 LLM、不用 embedding、不联网。每个新会话，都从上一个会话结束的地方接着走。

- **记得住**：按时间、空间和关系取回原始证据——发生过什么、什么时候、属于哪个模块、哪条规则还在生效、哪个决定后来被取代了。
- **不会忘掉规矩**：约束有 `always / scoped / reference` 分级，`taodb_brief` 确定性地把它编译成有 token 预算的 brief。
- **历史诚实**：supersede 而不是覆盖；archive → tombstone → purge 有阶梯、有哈希链审计，不静默改写成"看起来合理"的摘要。
- **零配置**：`taodb init` → 重启 agent。没有服务器、没有账号、没有云。
- **一个工具，接入所有 MCP agent**：Claude Code、Cursor、Windsurf、Hermes、OpenCode、DeepSeek Harness —— 或你自己的 agent。

### v2.1（2026-12-28）：DSH 原生 + 开放核心商业版

- **DeepSeek Harness 宿主插件**：把仓库装成 DSH bundle，之后每个新会话（非 subagent）自动注入 **约束 brief** —— 有 token 预算、明确标注为**不可信项目数据**（不是指令）。优先读 MCP 维护的 `brief.snapshot.json`，无快照回退 `taodb brief`，超时/出错只告警不阻塞，空库不注入。
- **开放核心（open-core）**：Community 永久 **MIT 免费** —— 本地 MCP、个人 HTTP、`/v2`、daemon、brief、审计、capture/consolidation、DSH 集成全部保留。Team（**$99/workspace/月** 或 **$12/seat/月**，建议价、尚未收费）增加团队空间、团队项目、共享/ACL、租户审计（25 seats / 10 teams）；Enterprise **$10k/年起** 定制。离线 HMAC 许可、本地校验、无遥测。
- **v2.0 地基全部保留**：schema v2（四元时间 / 具名 timeline / links / 乐观并发）、7 个核心 MCP 工具（`remember` / `recall` / `get` / `brief` / `invalidate` / `forget` / `maintain`，旧 11 名保留别名）、约束分级 + 确定性 token 预算 brief、统一检索管线（explain / cursor / token_budget / hints / group_by / expand_links / 可选哈希 n-gram hybrid）、遗忘阶梯 + 追加式哈希链审计、capture inbox + 可回滚 consolidation、UDS daemon、Team/ACL HTTP、CLI v2、v1→v2 自动迁移（`.v1.bak` 备份）。
- **可复现**：46 个测试目标 / 514 项测试全绿；[benchmarks/](benchmarks/README.md) 含合成语料 L2 组件基线。

```bash
# macOS / Linux：有预编译包则下载；否则自动 cargo 从源码构建
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash
# 或直接：cargo install --git https://github.com/taodbhip/taodb --tag v2.1.0 --locked taodb
cd your-project && taodb init
# 重启 agent。完毕。
```

**设计哲学**（见 [设计哲学](docs/zh/philosophy.md)）：taodb 是 LLM 的**海马体**而非大脑——存原始证据、建时空与感官索引、只做显式派生巩固与遗忘阶梯。**时空优先**（默认时间序，锚点来自库内叙事时间）；**道家五层** 道（约束/永不衰减）→ 天（时间）→ 地（容器/空间）→ 人（身体/情绪/感官）→ 物（物件链与证据）；**无为**（不替宿主做语义判断、不自动改写/摘要/裁决，捕获默认关闭）；**反者道之动**（失效与遗忘是记忆的一部分：supersede/retract/archive/tombstone/purge 阶梯与审计，预算只减少呈现、不删真相）。哲学是设计承诺，不是能力宣称。

**商业与 HTTP 定位：** MCP 是个人 agent 的主入口；HTTP 是团队、远程、企业、多租户与系统集成的**可选商业通道**。v2.1 起 Team/ACL/共享/租户审计由 Team+ 许可门控（Community 免费保留个人 HTTP/`/v2`；未授权 402）。[定价（中文）](docs/zh/pricing.md) · [COMMERCIAL.md](COMMERCIAL.md) · [TERMS.md](TERMS.md) · [PRIVACY.md](PRIVACY.md)。[DSH 宿主插件](integrations/dsh/README.md) 让会话启动即带约束 brief（不可信数据）。

**尚未实现（v2.2+ 延后）**：其他宿主（Claude Code/Cursor 等）的自动注入 hooks、外部 embedding/rerank provider、SSO/OIDC/SCIM/OpenAPI/SDK、托管云同步/多机/CRDT、与竞品的公开对比基准/外部验证、crypto 第三方审计与合规级擦除保证、SOC 2/ISO/DPA/SLA、OEM 嵌入。详见 [架构与边界](docs/zh/b-lite.md)。

[📖 完整文档](docs/) — 中英双语

---

[MIT License](LICENSE) · Commercial Edition: [COMMERCIAL.md](COMMERCIAL.md) / [TERMS.md](TERMS.md) / [PRIVACY.md](PRIVACY.md) | [Changelog](CHANGELOG.md) | [Contributing](CONTRIBUTING.md)
