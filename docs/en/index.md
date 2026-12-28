# taodb — Evidence-First Memory Infrastructure for LLM Agents

> **Status:** **v2.1.0** (schema 2) is released (tag `v2.1.0`, 2026-12-28). v2.1.0 adds the DSH host brief-injection plugin and open-core commercial licensing; v2.0 capabilities are all retained. See [Design Philosophy](philosophy.md) for the ideas behind taodb, [Architecture and Boundaries](b-lite.md) for what is implemented vs. deferred, [Migrating to v2.0](migration-v2.md) for upgrades, and the commercial pages below.

**Commercial & licensing:** open-core — the Core is MIT and free forever; Team/Enterprise are commercial licenses (suggested prices, **not yet charging**). See [Pricing & Licensing](pricing.md) · [Commercial & Licensing](../../COMMERCIAL.md) · [Commercial License Terms (template)](../../TERMS.md) · [Privacy Statement](../../PRIVACY.md). 中文：[定价与许可](../zh/pricing.md)。

## The Problem

LLM agents are amnesiacs. AI writers lose their narrative thread, AI designers forget their design system, AI video producers re-explain client briefs every session, and coding agents reopen your project without knowing what you fixed last week or which architectural decisions led to today's code.

Vector databases don't fix this on their own. They give you "semantically similar" text — but similarity is not continuity. Knowing that a chunk of code is "about authentication" is not the same as knowing that "we patched a token rotation race condition in auth.rs on sprint 3, and that decision was later superseded by X."

**LLMs need memory. Evidence-first, time- and place-indexed memory, with explicit rules and an honest invalidation history.**

## What taodb Is

taodb is **local-first, verifiable, evidence-first memory infrastructure for LLM agents**. It stores raw memories as evidence and retrieves them using structural indices — time, containers, energy floor, and the supersession chain — plus a lightweight deterministic lexical overlap feature as an auxiliary signal.

```
Write:  agent produces a memory → taodb stores the raw text with time + containers + explicit type/floor
Recall: agent needs context → taodb returns raw evidence from that time window + spatial scope,
        in chronological order by default (recent_first optional)
        → the LLM reads the raw evidence and decides relevance
```

What taodb does:

1. **Temporal indexing** — Every record carries four-part time (`occurred` / `presentation` / `recorded` / `valid`) and an envelope `timeline` (named timelines are definable). Recall by time window: "what happened in the last 5 chapters / 30 days." Anchors are derived from stored memories or an explicit anchor, not silently from the system clock.
2. **Spatial indexing** — Every record has container tags: `module:auth`, `人物:桑安歌`, `场景:邯郸酒肆`, plus a `scope`. Recall by spatial scope, with explicit sibling-container expansion.
3. **Explicit rules, tiers, and retention** — `memory_type=constraint` / `kind=constraint` rules never decay; tiers `always` / `scoped` / `reference` are compiled by `taodb_brief` into a deterministic, token-budgeted brief (stale/omitted/truncated visible). Narrative memories decay along `1 / (1 + dt / 30 narrative days)` and are floored by `energy_floor`. `energy_floor` alone does not make a memory a rule.
4. **Lifecycle and audit** — `taodb_invalidate` supersedes/retracts/links without deleting; `taodb_forget` walks the forgetting ladder (`archive` → `tombstone` → `purge`, plus optional experimental `crypto_shred`). Every mutation is appended to a hash-chained audit log (`audit`/`verify_audit`). Capture inbox and derived consolidation are explicit and rollbackable.
5. **Unified retrieval pipeline** — modes (`narrative`/`search`/`constraint`/`anchor`/`recent`/`ids`/`links`), kinds/timeline/anchor/as_of filters, `token_budget` + `cursor` pagination, `explain`, `hints`/`candidate_ids`, `group_by`, `expand_links`, and an optional hashed n-gram `hybrid` lane (off by default; lexical, not embeddings). The default output is chronological.
6. **Deterministic lexical auxiliary** — CJK bigrams + ASCII word/number tokens contribute a scoring term during ranking (no candidate expansion). This is not semantic search, embeddings, BM25, or an LLM.

## How It Works

taodb runs as a **local MCP server**. The default path has no network, no ports, no API tokens.

```
taodb init           # creates .mcp.json in your project
restart your agent   # agent detects .mcp.json, spawns taodb via MCP stdio
                     # taodb reads/writes taodb-memory/ locally
                     # the agent has memory. invisible.
```

The agent talks to taodb over stdin/stdout — the same way it talks to any MCP tool. No server to configure. No token to manage. No firewall to open.

**HTTP is the optional commercial / team channel, not the personal entry point.** MCP stdio is the primary path for individual agents; the optional HTTP server (`taodb serve`) exists for teams, remote access, enterprise deployments, multi-tenancy and system integration — and is where paid-tier infrastructure can live. It binds to `127.0.0.1:8765` by default, has **no default admin token**, stores user tokens hashed, requires projects to be created explicitly, and enforces quotas/rate limits. v2.0 adds `/v2` endpoints, Team/ACL (roles, team-owned projects, per-project sharing), team audit (`<data>/audit/tenant.jsonl`), and the single-owner daemon (`taodb daemon`; HTTP does not proxy it). See [HTTP API](http-api.md).

## Design Philosophy in One Paragraph

taodb is the **hippocampus** of an LLM agent, not its brain: the LLM understands and decides, while taodb keeps raw evidence, indexes it in space-time and by the senses, and manages lifecycle. The model follows the five layers **道生天，天生地，地生人，人生物** — 道 = invariants (explicit constraints that never decay; the `always` tier), 天 = time (four-part time + named timelines), 地 = containers/space, 人 = body/emotion/senses (anchors), 物 = object chains and evidence (links, provenance, audit). **无为** means the engine does not judge meaning for the host, auto-rewrite, or silently drop evidence; **反者道之动** means invalidation and forgetting are part of memory (supersede/retract/archive/tombstone/purge with audit; budgets that reduce display, not truth). These are design commitments, not capability claims. Read [Design Philosophy](philosophy.md) for the mapping to fields, defaults and boundaries.

## What taodb Is Not

taodb is **not** a vector database. There are no embeddings and no semantic similarity search on the default path. If you need "find passages semantically similar to this one" — use Pinecone, Qdrant, or a local vector index.

taodb is **not** a search engine or an LLM. It does not perform semantic understanding, LLM extraction, or automatic summarization. It does use a lightweight deterministic lexical overlap feature as a scoring term; results are chronological by default (`order=chronological`). The LLM does the understanding.

taodb is **not** an agent. It makes zero decisions. It doesn't auto-extract facts, summarize, or capture memories in the background (capture is opt-in into an inbox; consolidation is an explicit derived record). Your agent drives the loop. taodb is the memory infrastructure, not the brain.

taodb is **not** a general RAG platform or knowledge graph. It is a purpose-built memory layer for evolving project/agent memory with explicit time, containers, rules, and invalidation.

## Who It's For

taodb is for anyone who uses LLM agents as a long-running partner.

**Vibe coders** — Your agent remembers which modules you touched, which bugs you fixed, which design decisions you made (and which were superseded). No more re-explaining your codebase every session.

**Novel writers** — Your writing agent recalls character states, object histories, foreshadowing planted in chapter 50. Narrative time maps naturally to chapter numbers, and `chapter_span` filters presentation order.

**Knowledge workers** — Research projects, meeting notes, learning journals — all time-indexed. Your agent can answer "what did I learn about this topic in March?" without you organizing anything.

**AI designers** — Your agent remembers design system rules, component iterations, client feedback. Every revision has context.

**Video & ad producers** — Project briefs, edit decisions, platform specs, client revisions. Pipeline continuity across shoots, campaigns, and platforms.

**Agent developers** — Building an agent that needs persistent memory across sessions. MCP-native, local-first, single binary. Drop it in and your agent has a memory layer.

## How It's Different

| | taodb | Vector DB (Pinecone/Qdrant) | Mem0 / Zep |
|---|---|---|---|
| **Index** | Four-part time + containers/scope + energy + links/supersession + anchors (+ deterministic lexical auxiliary + optional hashed-ngram hybrid) | Vector similarity (+ metadata) | Extracted facts / temporal graph |
| **Retrieval** | "What happened last week in the auth module, and is it still valid?" | "Text similar to this query" | "Semantically relevant to this message" |
| **Decay** | Yes — energy floor + narrative-time decay; constraints never decay | No | No (varies) |
| **Explicit rules** | Yes — constraints with `always`/`scoped`/`reference` tiers + token-budgeted brief | No | No (extraction-based) |
| **Lifecycle** | Supersede/retract/archive/tombstone/purge + hash-chained audit; capture inbox; derived rollbackable consolidation | Delete / re-index | Update / delete (varies) |
| **Protocol** | MCP (agent-native, stdio) primary; optional HTTP commercial/team channel; local daemon | REST / gRPC | REST |
| **Dependencies** | Zero on default path (embedded redb) | Cloud / external embedding model | PostgreSQL / Cloud / LLM |

taodb does not claim a benchmark win over vector databases; the repository ships an L2 component baseline on synthetic data, not a head-to-head comparison. See [Why Not Vector DB?](../why-not-vector-db.md) for an honest position paper, [Design Philosophy](philosophy.md) for the ideas, and [Architecture and Boundaries](b-lite.md) for exact implemented/deferred boundaries.

## Quick Start

```bash
# Install
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash

# Initialize in your project
cd my-project
taodb init

# Restart your agent. Done.
```

No API keys. No accounts. No cloud. Your agent connects via MCP and starts using taodb immediately.

---

**Next:** [Getting Started](getting-started.md) → walk through your first session.

**Commercial:** [Pricing & Licensing](pricing.md) · [Commercial & Licensing](../../COMMERCIAL.md) · [Commercial License Terms (template)](../../TERMS.md) · [Privacy Statement](../../PRIVACY.md) · [Deploy](deploy.md)
