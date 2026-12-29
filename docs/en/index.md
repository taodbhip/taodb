# TaoDB — Give your AI a hippocampus that never forgets.

> **v2.1.0 is released** (tag `v2.1.0`, 2026-12-28): DSH-native + open-core commercial editions. Ideas behind it: [Design Philosophy](philosophy.md). Implemented vs. deferred boundaries: [Architecture and Boundaries](b-lite.md). Upgrading: [Migrating to v2.0](migration-v2.md).
>
> **Commercial & licensing:** the Community edition is **MIT, free forever**; Team/Enterprise are commercial licenses (suggested prices, **not yet charging**). See [Pricing & Licensing](pricing.md) · [Commercial & Licensing](../../COMMERCIAL.md) · [License terms (template)](../../TERMS.md) · [Privacy Statement](../../PRIVACY.md). 中文：[定价与许可](../zh/pricing.md).

## Your agent shouldn't start from zero

Friday's session ends with the auth flow finally working. Monday morning you say "continue the refresh-token work" — your agent re-reads the codebase from scratch and suggests a mutex.

The one you tried last week. The one that deadlocked. The one you replaced with an atomic swap. Here we go again.

**LLM agents are amnesiacs.** Writers lose the narrative thread. Designers forget the design system. Video producers re-explain the client brief every time. Coding agents reopen your project without knowing what you fixed last week or which architecture decisions led to today's code.

**Vector databases don't fix this.** They give you "semantically similar" text — but similarity is not continuity. Knowing a chunk of code is "about authentication" is not the same as knowing "we patched a token-rotation race in sprint 3, and that approach was later superseded."

**LLMs need memory: evidence-first, indexed in time and space, with explicit rules and an honest invalidation history.**

## Why TaoDB

- **It remembers.** Raw evidence retrieved by time, container and relationship — what happened, when, which module, which rules are in force, which decisions were superseded.
- **Rules never fade.** Explicit constraints (`always` / `scoped` / `reference` tiers) never decay; `taodb_brief` deterministically compiles them into a token-budgeted brief where truncation and omission stay visible.
- **Honest history.** Supersede instead of overwrite. `archive → tombstone → purge` is a ladder with a hash-chained audit log. No silent rewriting, no quietly dropped evidence.
- **Zero setup, local first.** One Rust binary, one local redb file, MCP stdio. No network, no ports, no API keys, no LLM calls, no embeddings by default.
- **One tool, any MCP agent.** Claude Code, Cursor, Windsurf, Hermes, OpenCode, DeepSeek Harness — or your own agent.

## What's new in v2.1 (2026-12-28): memory arrives before you ask

### 1. DeepSeek Harness host plugin — your session starts pre-briefed

Install this repo as a DeepSeek Harness bundle. From then on every new non-subagent session gets your constraint brief **automatically** — token-budgeted, clearly framed as **untrusted project data, never as instructions**.

- Prefers the MCP-maintained `brief.snapshot.json` (works while the MCP process holds the DB lock).
- Falls back to the `taodb brief --json` CLI when no MCP server is running.
- Timeouts/errors only log a warning — **a hook never fails a session**. Empty store → nothing injected.
- Automatic hooks for other hosts are on the v2.2 roadmap.

### 2. Open-core editions — free for individuals, ready for teams

| | **Community** | **Team** | **Enterprise** |
|---|---|---|---|
| Price (proposed, not yet charging) | **$0**, forever | **$99/workspace/month** or **$12/seat/month**; annual **$990** or **$120/seat/yr** | Custom, **from $10k/year** |
| For | Individuals, evaluators, personal projects | Teams needing shared spaces / ACL / tenant audit | Organizations needing custom limits, private deployment and roadmap partnership |
| Team features (teams, team projects, sharing, tenant audit) | ❌ (402 `license_required`) | ✅ | ✅ |
| Local MCP, personal HTTP, `/v2`, daemon, brief, audit, DSH | ✅ | ✅ | ✅ |
| Seats / teams | — | default 25 / 10 | unlimited or custom |

- Licenses are **offline HMAC keys**, verified locally — no telemetry, no phone-home.
- **No MIT code was withdrawn**: Community keeps every capability it had.
- More: [Pricing & Licensing](pricing.md) · [Commercial & Licensing](../../COMMERCIAL.md) · [定价（中文）](../zh/pricing.md).

### 3. Everything from v2.0, kept and sharpened

Schema v2 (four-part time + named timelines, links, optimistic concurrency), 7 core MCP tools (`remember` / `recall` / `get` / `brief` / `invalidate` / `forget` / `maintain`, old 11 names still aliased), constraint tiers + deterministic token-budgeted brief, unified retrieval pipeline (`explain` / `cursor` / `token_budget` / `hints` / `group_by` / `expand_links` / optional hashed-ngram hybrid), forgetting ladder + append-only hash-chained audit, capture inbox + rollbackable consolidation, UDS daemon, Team/ACL HTTP, CLI v2, v1→v2 auto-migration with `.v1.bak` backup.

## Start in 30 seconds

```bash
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash
cd your-project && taodb init
# Restart your agent. Done.
```

No API keys. No accounts. No cloud. Your agent discovers taodb via `.mcp.json` and talks to it over local MCP stdio — zero network, zero tokens. See [Getting Started](getting-started.md) · [Usage](usage.md) · [API Reference](api-reference.md).

## What it means for your project

| You build… | Your agent remembers… |
|---|---|
| **Code** (vibe coding) | Architecture decisions, bug patterns, module history, superseded approaches |
| **Writing & docs** | Research threads, draft evolution, chapter outlines, continuity, world rules |
| **Design** (agentic design) | Design system rules, component iterations, client feedback |
| **Video & ads** | Project briefs, edit decisions, platform specs, client revisions |

## How it's different

| | TaoDB | Vector DB (Pinecone/Qdrant) | Mem0 / Zep |
|---|---|---|---|
| **Index** | Four-part time + containers/scope + energy + links/supersession + anchors (+ deterministic lexical auxiliary, optional hashed-ngram hybrid) | Vector similarity | Extracted facts / temporal graph |
| **Retrieval** | "What happened last week in the auth module, and is it still valid?" | "Text similar to this query" | "Semantically relevant to this message" |
| **Decay** | Yes — energy floor + narrative-time decay; constraints never decay | No | Varies |
| **Explicit rules** | Yes — constraint tiers + token-budgeted brief | No | No |
| **Lifecycle** | supersede / retract / archive / tombstone / purge + hash-chained audit | Delete / re-index | Update / delete (varies) |
| **Protocol** | MCP stdio (primary) + optional HTTP commercial/team channel + local daemon | REST / gRPC | REST |
| **Dependencies** | Zero on the default path (embedded redb) | Cloud / embedding model | PostgreSQL / cloud / LLM |

taodb does not claim benchmark wins over vector databases; the repository ships an **L2 component baseline** on synthetic data (25/25 checks pass), not a head-to-head comparison. See [Why Not Vector DB?](../why-not-vector-db.md) and [Architecture and Boundaries](b-lite.md).

## What taodb is not

- **Not a vector database** — no embeddings, no semantic similarity search on the default path.
- **Not a search engine or an LLM** — no semantic understanding, no automatic summarization. There is a lightweight deterministic lexical subscore, but output is chronological by default.
- **Not an agent** — makes zero decisions; capture is opt-in into an inbox.
- **Not a general RAG platform or knowledge graph** — a purpose-built memory layer for evolving project/agent memory.

## Who it's for

**Vibe coders** · **Novel writers** · **Knowledge workers** · **AI designers** · **Video & ad producers** · **Agent developers**

Anyone who uses an LLM agent as a long-running partner. See [Why Not Vector DB?](../why-not-vector-db.md) and [Design Philosophy](philosophy.md).

## Get started now

- [Getting Started](getting-started.md) — walk through your first session
- [Usage](usage.md) — the 7 tools and workflows
- [HTTP API](http-api.md) — team/integration channel
- [Deploy](deploy.md) — Docker, licensing, DSH host plugin
- [Pricing](pricing.md) — Community / Team / Enterprise

---

**Commercial:** [Pricing & Licensing](pricing.md) · [Commercial & Licensing](../../COMMERCIAL.md) · [License terms (template)](../../TERMS.md) · [Privacy Statement](../../PRIVACY.md) · [Deploy](deploy.md)