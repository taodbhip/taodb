# FAQ

> **Status:** answers describe **v2.0** (schema 2). See [Design Philosophy](philosophy.md), [Architecture and Boundaries](b-lite.md), and [Migrating to v2.0](migration-v2.md).

## General

**Q: What's the difference between taodb and a vector database?**

Vector databases (Pinecone, Qdrant, Weaviate) index by semantic similarity. You store embeddings and query by "find similar vectors." taodb indexes by time, containers, energy floor, and the supersession chain — plus a lightweight deterministic lexical overlap feature as an auxiliary signal. You store raw memories with timestamps and container tags, and query by "what happened in the auth module last month, and is it still valid."

Vector DBs answer "what's similar to X." taodb answers "what happened when and where, what are the explicit rules, and what was superseded." They're complementary, not competing. taodb does not claim a reproducible benchmark win over vector databases.

**Q: Is taodb a search engine?**

No. taodb has no semantic search, no embedding index, no BM25 ranking, and no LLM relevance judgment. It does have a **deterministic, lightweight lexical overlap feature** (CJK bigrams + ASCII word/number tokens) that contributes a scoring term during ranking (it does not expand the candidate set). Results are returned in chronological order by default (`order=chronological`). The LLM reads the raw evidence and decides relevance.

**Q: Does taodb use embeddings or LLMs internally?**

No. On the default path taodb does no network calls, no embedding, and no LLM calls. It uses redb (embedded B-tree), JSON-envelope records (schema 2) with CRC32 integrity checks. A deterministic lexical overlap feature is built in; the optional v2.0 `hybrid` lane is hashed n-gram vectors (lexical, **not** semantic embeddings), off by default and changing no results when off. External embedding/rerank providers are deferred (v2.2+).

**Q: Can I use taodb without an LLM agent?**

You can use the HTTP API or CLI from any application. But taodb is designed to be consumed by LLM agents — the memories are raw text meant to be read and interpreted by a model. Using it as a general-purpose database is possible but misses the point.

**Q: How is this different from just using a SQLite database with timestamps?**

taodb adds several layers on top of raw storage:
- JSON-envelope records with orthogonal `kind × scope × time × retention × provenance × version` axes, four-part time, named timelines, links, and optimistic concurrency
- Explicit constraints with tiers (`always`/`scoped`/`reference`) that never decay, plus a deterministic token-budgeted brief
- Energy floor model with narrative-time decay and a session-only recall boost
- Structural retrieval pipeline (time / containers / energy / links / anchors / lexical, modes, budgets, cursor, explain, hints, grouping, link expansion)
- Forgetting ladder (supersede/retract/archive/tombstone/purge), append-only audit log, optional experimental crypto-shredding
- Capture inbox and rollbackable derived consolidation
- MCP (7 tools + aliases/resources/prompts) + optional HTTP (Team/ACL, `/v2`) + daemon + CLI

You could build these on SQLite. taodb packages them into a purpose-built engine with explicit boundaries.

**Q: What is B-lite?**

B-lite is the product/architecture direction: a deterministic, zero-dependency Core (local-first, evidence-first) with optional packs. v1.21 was Phase 0 (contract/security hardening, old bincode format). **v2.0** delivers schema v2 (JSON envelope), 7-tool convergence + aliases, constraint tiers + brief, unified retrieval pipeline, forgetting ladder + audit, capture/consolidation, daemon, Team/ACL, and v1→v2 migration. **v2.1** adds the DSH host hook (automatic constraint-brief injection as untrusted data at session creation) and open-core commercial licensing (Community free; Team/Enterprise gated Team features, offline keys, 402s). Deferred to v2.2+: automatic injection for non-DSH hosts, external embedding/rerank providers, SSO/OIDC/SCIM/SDK, hosted cloud sync, head-to-head benchmarks, third-party crypto audit. See [Architecture and Boundaries](b-lite.md) and [Pricing](pricing.md).

## Installation & Setup

**Q: Do I need Rust installed?**

No. The install script downloads a prebuilt binary. No Rust toolchain required.

**Q: macOS says the binary is from an unidentified developer.**

taodb binaries are ad-hoc signed but not notarized (notarization requires an Apple Developer account). Right-click the binary in Finder → Open, or run:

```bash
xattr -d com.apple.quarantine /usr/local/bin/taodb
```

**Q: Does taodb phone home?**

No network calls at runtime. The binary has zero telemetry, zero analytics, zero network dependencies. It reads and writes local files only (HTTP mode only listens if you start `taodb serve`). (The install script calls GitHub's API to find the latest release, but that's the install script, not taodb itself.)

**Q: Can I use taodb in CI/CD?**

Yes. Since it's a single binary with no dependencies, it works in CI environments. Use the install script or download directly from GitHub Releases in your CI pipeline.

**Q: Why isn't my `.taodb/instructions.md` loaded?**

Project instructions are opt-in. The MCP server loads `.taodb/instructions.md` only when the environment variable `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` (or `true`) is set for the server process. `taodb init` writes that variable into `.mcp.json`; if you removed it or run the server from another directory, the file is not loaded. When loaded, it is capped at 32 KiB and labelled as low-priority, project-provided data — never as system instructions.

## Usage

**Q: How many memories can taodb store?**

The redb **storage layer** scales to millions of records, but **all memories are resident in memory** — the practical limit depends on available RAM.

Measured with `examples/scale_probe.rs`: roughly **7–10 KB per memory**. At 10K memories, about 80–100MB. At 100K, about 0.8–1GB. (These are engineering sizing figures for the resident representation, not an agent-memory benchmark.)

Use `taodb_stats.memory_bytes_estimate` for the current resident estimate (marginal figure, excludes the ~7MB process baseline); `bincode_bytes_estimate` is the corresponding on-disk byte count (about 10× smaller — sizing by it underestimates by more than 8×).

**Q: I stored memories with defaults, but older ones don't show up in `taodb_recall`. Why?**

Likely a wall-clock-only store hitting the default 30-day window. The anchor derives from narrative-time memories (explicit/narrative `time_ns`, `第N回` containers). If every memory is wall-clock (e.g. HTTP `text` ingest, or MCP `taodb_memorize` without `time_ns`/`第N回`), the anchor falls back to wall-clock **now**, and default `narrative_span_days=30` only returns memories within ±30 days of now. This is intended default-window semantics, not data loss. Pass `narrative_span_days=0` (unlimited) or a larger span, or an explicit anchor (`context_time_ns` on MCP / `context_time` on HTTP). `taodb_recent` has no time window and still returns the latest memories by insertion order.

**Q: When should I run decay?**

After major milestones: end of sprint, end of volume, monthly. Not every session. Decay is a batch operation, not a per-session cleanup. It uses the narrative anchor and a `1/(1+dt/30 narrative days)` curve; 30 days is the half-value point, 365 days ≈ 7.6%. Constraints do not decay. Recall boosts are session-only and cleared by decay.

**Q: Why doesn't `taodb_brief` / `taodb_recall_constraints` return my memory with `energy_floor=0.7`?**

Because it is not a constraint. `memory_type=constraint` or `kind=constraint` must be passed explicitly when remembering; `energy_floor` alone does not promote a narrative memory to a constraint. Superseded/retracted constraints are excluded by default — use `include_superseded=true` to view history. For the brief, also check `stale`/`omitted` (expired `valid.to_ns`/`review_by_ns`, `scope_tags`, budget, `max_items`, `include_reference`, derived).

**Q: My agent isn't using taodb. What should I check?**

1. Is `.mcp.json` present and valid JSON in your project root?
2. Is `taodb` in PATH? Run `which taodb`.
3. Did you restart the agent after `taodb init`?
4. Check the agent's MCP logs for connection errors.
5. For project instructions, verify `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` is in the server env.

**Q: Can multiple agents share the same taodb instance?**

For MCP (local mode): a redb store is file-locked to a single process. Either keep one MCP session per store, or run the **single-owner daemon** (`taodb daemon --data <dir> --socket <path>`) and connect clients with `taodb mcp --data <dir> --socket <path>`; maintenance CLI commands also accept `--socket`. The socket is mode `0600` by default.

For HTTP (server mode): multiple clients connect to `taodb serve`; user API tokens + project IDs + **Team/ACL** (teams with owner/admin/editor/reader, team-owned projects, per-project `shared_with` grants) control access. Unauthorized private-project access returns 404. HTTP does not proxy the daemon; the HTTP server owns its stores.

**Q: What are the 7 MCP tools and the old names?**

`taodb_remember`, `taodb_recall`, `taodb_get`, `taodb_brief`, `taodb_invalidate`, `taodb_forget`, `taodb_maintain`. The v1.21 names (`taodb_memorize`, `taodb_recent`, `taodb_recall_narrative`, `taodb_recall_sensory`, `taodb_recall_constraints`, `taodb_supersede`, `taodb_stats`, `taodb_decay`, `taodb_reindex`) still dispatch as aliases with old args/shapes. `taodb_get` is new in v2.0. Resources: `taodb://project/constraints`, `taodb://project/stats`, `taodb://memory/{id}`; prompts: `session_start`, `session_end`, `constraint_review`.

**Q: How do constraint tiers and the brief work?**

Constraints carry a `tier`: `always` (invariants; requires confirmed authority — `user`/`user_confirmed`/`project_policy`), `scoped` (default; matched by `scope_tags`, empty tags = global), `reference` (background; only with `include_reference=true`). `taodb_brief` compiles a deterministic brief under `token_budget` (default 1200; `always_budget` 400; `max_items` 64): always first, then scoped, then reference, each line `[id] (tier) text`, with stale/omitted/truncated reported and `expand` IDs. `taodb` does not inject it automatically; your agent/skills/hooks must put it in context.

**Q: How do invalidation and the forgetting ladder work?**

`taodb_invalidate(op="supersede")` preserves the target as history and writes a supersession record with `supersedes`/`superseded_by` links; both are hidden by default (`include_superseded=true` shows history). `op="retract"` marks retracted while keeping content; `op="link"` adds `refines`/`contradicts`/`depends_on`/`related`. `taodb_forget(mode=...)`: `archive` (hidden, content kept), `tombstone` (content cleared, metadata kept; `taodb_get` returns metadata only), `purge` (default; physical delete + cascade), `crypto_shred` (requires `TAODB_MASTER_KEY`). Every mutation is audited; `taodb_maintain(op="verify_audit")` checks the hash chain. `expected_revision` guards stale writes (`version_conflict`).

**Q: What are capture and consolidation?**

Both are opt-in and explicit. `taodb_remember(capture=true)` stores `kind=capture` in the inbox/quarantined with a TTL (default 7 days); captures never enter default recall/brief until `taodb_maintain(op="promote")`; `reject` keeps the record and audits; `sweep_inbox` purges expired captures. `taodb_maintain(op="consolidate", text, derived_from=[...])` creates a *derived* record with `derived_from` links, excluded by default (`include_derived=true` to inspect) and removable via `rollback_derived`. Neither replaces raw evidence.

**Q: What is the daemon and when should I use it?**

A single process that owns every store under a data directory and serves newline-delimited JSON over a Unix socket (`taodb daemon --data <dir> --socket <path>`). Use it when several local clients (multiple MCP sessions, CLI maintenance, hooks) need the same stores without redb lock conflicts. `taodb mcp --socket` forwards tool calls; `decay`/`reindex`/`audit` accept `--socket`. Socket mode is `0600` by default; stale sockets are replaced only if they are sockets and fail `ping`; non-socket paths are refused. HTTP does not proxy the daemon.

**Q: How do I migrate from v1.21?**

Just open the store with v2 (any command/tool) or run `taodb migrate`. The first open copies the database to `taodb.redb.v1.bak` (if absent), migrates `memories` + `supersession` into `records` in place, keeps the old `memories` table read-only, and records a `migrate` audit event. Preview on a temporary copy with `taodb migrate --dry-run`. To roll back, stop taodb, restore `taodb.redb` from `.v1.bak`, and use a v1.21 binary. See [Migrating to v2.0](migration-v2.md).

**Q: What is the `hybrid` lane? Is it semantic search?**

No. `hybrid=true` (or `TAODB_HYBRID=1`) adds a 512-dimensional hashed n-gram vector lane (CJK unigram/bigram + ASCII tokens, L2-normalized, cosine) and adds `1.0 × cosine` to the selection score. It is lexical, off by default, changes no results when off, and is not an embedding/semantic model. External embedding providers are deferred.

**Q: Are there team roles and ACLs?**

Yes, over HTTP in v2.0: teams with roles owner/admin/editor/reader; team-owned projects; per-project `shared_with` grants (subject `user` or `team`, role `reader`/`editor`/`admin`); effective role = highest of ownership/team/share. Writes need `editor+`, share management needs project `admin+`, team management needs owner/admin. Private projects return 404 to unauthorized callers. Management actions are appended to `<data>/audit/tenant.jsonl` (hash-chained JSONL). There is no SSO/OIDC yet.

**Q: How do I back up my memories?**

Stop taodb processes and copy the whole data directory (or the single `taodb.redb`), or use `taodb export` for a portable JSONL snapshot. A v1→v2 migration leaves `taodb.redb.v1.bak` next to the database. Backups retain pre-purge content and (if sealing is enabled) ciphertext; manage their lifecycle accordingly. `audit_head_seq`/`audit_head_hash` can be copied as an external anchor for audit verification.

**Q: Can I move memories between machines?**

Copy the data directory to the new machine, or `taodb export` → `taodb import` on the target. v2 export lines are `record` + `supersession` + `audit`; `import` skips audit lines (never forges the chain), validates all lines first, and writes one `import` audit event. The MCP server picks the store up on next restart.

## Design

**Q: Why redb instead of SQLite?**

redb is an embedded B-tree engine written in pure Rust. It provides ACID transactions without SQL overhead, fits the "zero dependencies" philosophy, and has simpler semantics for the key-value access patterns taodb uses.

**Q: Why not add vector search as an optional feature?**

Semantic search is a legitimate optional extension, but not on the Core default path: it would add external dependencies/cost to the zero-dependency default. v2.0 ships an optional `hybrid` lane that is **hashed n-gram vectors** (lexical, default off, rebuildable) — not a semantic embedding. External embedding/rerank providers are deferred. If you need semantic vector search, use a vector database alongside taodb; they serve different purposes.

**Q: Why MCP instead of just HTTP?**

MCP (Model Context Protocol) is the standard for LLM agent tool integration. MCP stdio transport means zero network overhead, zero configuration, zero authentication setup. The agent discovers taodb via `.mcp.json` and starts using it immediately. **MCP is the primary entry point for personal agents.** HTTP is the optional **commercial/team channel** for non-MCP integrations, teams, remote/enterprise deployment, multi-tenant services and system integration — where paid-tier infrastructure can live — with explicit auth, projects, quotas and Team/ACL. It is not the personal-developer wedge and not "the core"; the default path never starts a server.

**Q: What's the "energy" actually computing?**

Energy is a float 0.0–1.0 computed from the memory's emotional intensity, temporal distance from the narrative anchor, and association strength. The decay curve is `1 / (1 + dt / 30 narrative days)`; **30 days is the half-value point**, not an exponential half-life (365 days ≈ 7.6%). `energy_floor` is a hard lower bound: a memory with `energy_floor = 0.7` is always at least 0.7 regardless of age. Recall adds a session-only `+0.05` effective-energy boost (cap 1.0, not persisted, cleared by decay/forget). Constraints (`memory_type=constraint`) are skipped by decay entirely.

**Q: Is there an audit log or encryption at rest?**

Yes in v2.0, with caveats. Each store has an append-only hash-chained audit log (`audit` table; no memory/query text stored), readable via `taodb_maintain(op="audit")` and verifiable via `op="verify_audit"`. The chain detects local edits/deletions/gaps/head mismatch but not a full rewrite of every row plus the meta head without an external anchor. Optional at-rest sealing (`TAODB_MASTER_KEY`) uses a self-composed HMAC-SHA256 + SHA-256-CTR scheme that is **experimental and not third-party audited**; `crypto_shred` requires it and does not guarantee physical erasure of backups/history pages. Team/ACL management audit is in `<data>/audit/tenant.jsonl`. See [SECURITY.md](../../SECURITY.md) and [Architecture and Boundaries](b-lite.md).

## Contributing

**Q: How do I report a bug?**

Open an issue on GitHub. Include the taodb version (`taodb --version`) and steps to reproduce.

**Q: Can I contribute code?**

Yes. See [CONTRIBUTING.md](../../CONTRIBUTING.md). PRs welcome — especially for container schema templates, agent instructions for different workflows, and platform support.

**Q: Is there a roadmap?**

The design philosophy is in [DESIGN.md](../../DESIGN.md) and [Design Philosophy](philosophy.md); the implemented-vs-deferred boundary is in [Architecture and Boundaries](b-lite.md) / [中文](../zh/b-lite.md). v2.1.0 is released on GitHub (tag v2.1.0); deferred to v2.2+: automatic brief injection for hosts other than DSH (Claude Code/Cursor hooks), external embedding/rerank providers, SSO/OIDC/SCIM/OpenAPI/SDK, hosted cloud sync/multi-machine sync, head-to-head benchmarks, third-party crypto audit.
