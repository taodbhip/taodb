# Architecture and Boundaries

> Audience: contributors, evaluators, and anyone comparing taodb against memory/RAG systems.
> Status: reflects the **v2.0 + v2.1** implementation (schema 2, DSH host hook, commercial editions). Items under *Not implemented / deferred* are not shipped capability. For the design ideas behind these choices see [Design Philosophy](philosophy.md); for v2 concepts see [Concepts](concepts.md); for upgrades see [Migrating to v2.0](migration-v2.md).

## What taodb Is (and Is Not)

taodb is **local-first, verifiable, evidence-first memory infrastructure for LLM agents**. It stores facts, decisions, events, and explicit rules as raw evidence with explicit time, container, energy-floor and lifecycle labels, and returns them under clear defaults and (on HTTP) explicit quotas, isolation and team ACLs.

- **Not a database.** It is a purpose-built memory layer; redb is an implementation detail.
- **Not a search engine or vector store.** The default path has zero external dependencies, zero LLM calls, and zero embeddings.
- **Not a RAG platform, knowledge graph, or agent.** The host LLM reads the returned evidence and decides relevance; taodb does not make relevance judgments on the user's behalf.
- **Raw evidence is the single source of truth.** taodb does not auto-summarize, rewrite, or auto-extract memories; consolidation is an explicitly derived, rollbackable layer, and captured material stays in an inbox until promoted.

Two product properties follow:

1. **Default zero-dependency path.** Storage, indexing, recall, decay, audit and deletion work offline in a single binary. No API keys, network, embedding model, or model call. The optional `hybrid` lane is hashed n-gram vectors (lexical, not semantic), off by default.
2. **Evidence-first.** Every returned memory is the original text plus structural labels. There is no derived "summary memory" that silently replaces the original.

## The v2 Record Model

Records are stored as JSON envelopes in the `records` table (value = CRC32(JSON)), codec `json-envelope-v2+crc32`, `format=2`, `schema=2`. The full legacy `Memory` payload is embedded under `content`; `tags`, `anchors`, `time` and `id` are index projections derived from the same content at write time.

Orthogonal axes:

- **kind** — user: `constraint`, `decision`, `event`, `fact`, `procedure`, `reference`; internal: `supersession`, `capture`. Defaults: constraint → `constraint`, narrative → `event`. Internal kinds cannot be written directly.
- **tier** — constraint only: `always`, `scoped` (default), `reference`. `always` requires confirmed `provenance.authority` ∈ {`user`, `user_confirmed`, `project_policy`}.
- **scope** — `user`, `project`, `space`, `visibility` (default `project`).
- **time** — four-part: `occurred` (fabula: `clock`, `timeline`, `ordinal`, `label`, `absolute_ns`, `precision`), `presentation` (syuzhet: `chapter_index`, `order`), `recorded` (wall clock), `valid` (`from_ns`, `to_ns`). Named timelines (`chapter` / `day` / `epoch` / `custom`) are defined via `taodb_maintain(op="timeline_add")` and stored in meta.
- **retention** — `policy` (`transient` / `standard` / `durable` / `permanent`), `floor`, `decay_model` (`reciprocal-30d`), `half_life_days` (30), `review_by_ns`, `ttl_days` (capture only).
- **provenance** — `source`, `authority`, `actor`, `session`, `model`, `confidence`. User-writable authorities: `user`, `user_confirmed`, `project_policy`; `agent` and `auto_capture` are not trusted for `always`.
- **version** — `revision`, `content_hash` (`sha256:` + SHA-256 of serde JSON content), `created_at_ns`, `updated_at_ns`. `expected_revision` mismatch → `version_conflict:` (MCP code `version_conflict`, HTTP 409).
- **links** — `supersedes`, `refines`, `derived_from`, `contradicts`, `depends_on`, `related`, `superseded_by`. `supersedes`/`superseded_by` are engine-managed; `derived_from` marks derived records (excluded by default).
- **status** — `active`, `superseded`, `retracted`, `archived`, `tombstoned`, `inbox`, `quarantined`, `rejected`. Default recall/brief only shows `active`.
- **extensions** — `consolidation`, `capture`, `notes`.

**Upgrade.** Opening a v1 store copies the database to `taodb.redb.v1.bak` (if absent), migrates `memories` + `supersession` into `records` in place, keeps the legacy `memories` table as a read-only backup, writes meta `migrated_from=v1` and an audit event `migrate`, and reports skipped corrupted records. `taodb migrate --dry-run` previews on a temporary copy. Format `> 2`, `format=0`, wrong codec, or incompatible enum layout are refused with explicit errors. See [Migrating to v2.0](migration-v2.md).

## What Is Structural, and What Is Lexical

taodb's structural indices are **time, containers/scope, energy floor, links/supersession, and anchors**.

- **Time** is first-class: recall anchors on narrative time derived from stored memories (or an explicit anchor), not the wall clock, unless the caller supplies a wall-clock anchor; output is chronological by default ("order is causality").
- **Containers** are first-class spatial labels; sibling-container expansion and `人物:`/`场景:`/`物件:` family resolution are explicit engine behavior.
- **Energy floor** is a retention / priority axis, not a type; it bounds decay and feeds `min_energy`.
- **Links and supersession** are structural history: `taodb_invalidate(op=supersede)` preserves the target as history and links both records; `retract`, `archive`, `tombstone`, `purge` and `crypto_shred` extend the ladder.
- **Anchors** generalize sensory triggers (`senses` / `感官:` projection produce `ns=sensory` anchors); explicit anchors use other namespaces (e.g. `place`). Anchor filters require exact `ns+key` matches.

The **lexical** layer is deterministic and auxiliary: CJK bigrams + ASCII word/number tokens contribute a scoring term (weight 0.5) and never expand candidates. The **optional `hybrid` lane** (off by default, also enabled by `TAODB_HYBRID=1`) hashes CJK unigram/bigram + ASCII tokens into a 512-dimensional count vector, L2-normalizes it, computes cosine over stored texts, and adds `1.0 × cosine` to the selection score. It is **hashed n-gram vectors, not semantic embeddings**; when off it changes no results. External embedding providers are not part of v2.0.

Recall runs: pick the mode's candidate set → hard filters (status/exclusion flags, kind, timeline, anchors, as_of, containers, time window, chapter span, energy, persons/locations/objects) → scoring → selection (structural top-k by score, or relevance) → output order → budget packaging (char truncation, token budget, cursor) → optional link expansion / grouping. `warnings`, `recall_paths`, `scoring_breakdown`, `explain`, `lanes`, `truncated`, `omitted_*`, `next_cursor` and `capabilities` are all visible.

## Constraints, Tiers, and the Brief

- `memory_type=constraint` or `kind=constraint` must be explicit; an `energy_floor >= 0.5` narrative memory stays narrative.
- **Constraints never decay.** Their stored energy is not decayed; supersede/retract is the way to retire one.
- Tiers: `always` (first, within `always_budget`; confirmed authority required), `scoped` (default; `scope_tags` intersection; empty tags = global), `reference` (last, only with `include_reference=true`).
- `taodb_brief` is deterministic and token-budgeted (`token_budget` 1200, `always_budget` 400, `max_items` 64). Stale constraints (`valid.to_ns` or `review_by_ns` in the past) and anything omitted due to `budget` / `reference_not_included` / `stale` / `max_items` / `derived` are reported; duplicate `content_hash` records are deduplicated keeping the higher tier. Token estimate is `heuristic-v1`: CJK ≈ 1 token/char, others ceil(n/4), non-empty ≥ 1.
- **No automatic injection claim.** The brief produces text and `expand` IDs; calling it at session start and injecting it is the host agent's job (skills / instructions / hooks). Host-side automatic injection via hooks/DSH plugin is **not** implemented in v2.0. The legacy `taodb_recall_constraints` alias keeps its old list shape.

## Decay and Reconsolidation

```text
energy = intensity x association / (1 + dt / (30 narrative days))
```

- **30 narrative days is the half-value point**, not an exponential half-life: 30 days → 1/2, 60 days → 1/3, 365 days → about **7.6%**.
- Decay is clamped by `energy_floor`; constraints do not participate. Decay changes a weight, not the evidence.
- **Recall boost** is `+0.05` per recall, capped at 1.0, **session-only** (in memory, not persisted, affects effective energy only) and cleared by decay/forget.
- `taodb_maintain(op="decay")` (or legacy `taodb_decay` / CLI `taodb decay`) materializes decay against the narrative anchor; it is a maintenance operation, not per-session work.

## Forgetting Ladder, Audit, and Crypto-shredding

- **Supersede** preserves history; both target and supersession record are excluded by default and visible with `include_superseded=true`. **Retract** marks `retracted` with content preserved. **Archive** marks `archived` (content kept). **Tombstone** clears content but keeps metadata/links/audit. **Purge** physically deletes the record, derived indexes and associated supersession records. **Crypto-shred** requires `TAODB_MASTER_KEY` and sealed storage (see below).
- `taodb_forget` (`mode=purge` default) accepts `expected_revision`; failed `crypto_shred` leaves the record intact.
- **Audit** is append-only and hash-chained in the `audit` table (key = sequence). Each event stores `seq, ts_ns, action, actor, target_ids, before_hash, after_hash, reason, detail, prev_hash, hash`; `hash = "sha256:" + sha256_hex(prev_hash|seq|ts_ns|action|actor|sorted_targets|before_hash|after_hash|reason|detail_json)` (None → empty string). **No memory text or query text is stored.** `taodb_maintain(op="audit")` reads with `after_seq`/`limit`; `op="verify_audit"` recomputes and verifies the chain. Every mutation (remember/update/supersede/retract/link/archive/tombstone/purge/crypto_shred/decay/reindex/migrate/capture/promote/reject/consolidate/rollback_derived/sweep_inbox/timeline_define/import) appends an event.
- **Audit limitation:** the chain detects edits, deletions, gaps and head mismatches made without rewriting the whole chain. It is **not** tamper-proof against an attacker who rewrites every row and the meta head; keep an external anchor of `audit_head_seq`/`audit_head_hash` if stronger guarantees are required. Backups (including `.v1.bak`) may retain pre-purge content and ciphertext.

### Crypto-shredding (experimental)

- `src/crypto.rs` implements a dependency-free composition: HMAC-SHA256 + SHA-256-CTR stream encryption, a random 32-byte data key per record, a wrapped key (`CTR(master_key, nonce, "wrap") XOR data_key`), ciphertext (`plaintext XOR CTR(data_key, nonce, "data")`), and a tag (`HMAC(data_key, nonce||ciphertext)`; encrypt-then-MAC).
- Enabling: set `TAODB_MASTER_KEY` (non-empty) → `SHA-256(value)` is the 32-byte master key. New/updated records are sealed at rest; reads decrypt; a failed decrypt skips and counts the record instead of panicking. Without the key, storage stays plaintext JSON. Keep the key backed up separately: losing it loses the sealed records.
- `taodb_forget(mode="crypto_shred")` requires the key; without it the call fails with `crypto_shred_requires_master_key` and the record is untouched. With it, the record becomes tombstone metadata with content cleared and ciphertext/key discarded, plus an audit `crypto_shred`.
- **Limits:** this is a **self-composed scheme that has not been audited by third-party cryptographers**. It is marked experimental. redb/backup pages may retain old ciphertext; crypto-shredding is not a guarantee of physical erasure of every backup or historical page. Treat it as a pragmatic key-destruction mechanism, not a compliance-grade erasure certificate.

## Capture Inbox and Consolidation

- **Capture** (`capture=true`): `kind=capture`, `status=inbox` (or `quarantined` with `quarantine=true`), provenance `auto_capture`, `retention.ttl_days` default 7 (expires at recorded + ttl_days). Capture cannot carry `tier` or `memory_type=constraint`. Captures never enter default recall/brief; the inbox is listed via `taodb_maintain(op="inbox")` with `expired` flags; `promote` makes them active with confirmed authority (default `user_confirmed`; may switch to constraint and set a tier); `reject` marks `rejected` while keeping content and writing audit; `sweep_inbox` purges expired captures explicitly (not automatic on open).
- **Consolidation** (`maintain op="consolidate"`): a new derived record with `derived_from` links to every source (sources must exist and must not be derived/tombstoned), `kind` default `fact` (never `constraint`), provenance defaults `agent_inferred`/`agent`, `extensions.consolidation={model,prompt,source_ids}`. Derived records are excluded by default (`include_derived=true` to inspect) and removable by `rollback_derived` (only derived records; audited). Consolidation never replaces the raw evidence.

## Interfaces

### MCP (primary personal-agent entry)

7 core tools: `taodb_remember`, `taodb_recall`, `taodb_get`, `taodb_brief`, `taodb_invalidate`, `taodb_forget`, `taodb_maintain`. Legacy aliases still dispatch: `taodb_memorize`, `taodb_recent`, `taodb_recall_narrative`, `taodb_recall_sensory`, `taodb_recall_constraints`, `taodb_supersede`, `taodb_stats`, `taodb_decay`, `taodb_reindex`. Resources `taodb://project/constraints`, `taodb://project/stats`, `taodb://memory/{id}`; prompts `session_start`, `session_end`, `constraint_review`. See [API Reference](api-reference.md).

### HTTP (optional commercial / team channel)

MCP stdio is the personal-agent entry point; HTTP is the optional commercial channel for teams, remote/enterprise deployment, multi-tenant and system integration. Keep the default path server-free. HTTP v2 includes:

- `/v1` endpoints (compatible) and `/v2` endpoints: `POST /v2/memories`, `GET /v2/memories/:id`, `POST /v2/memories/:id/invalidate`, `DELETE /v2/memories/:id`, `POST /v2/recall`, `POST /v2/brief`, `POST /v2/maintain`.
- Team/ACL: teams (owner/admin/editor/reader), team-owned projects, per-project `shared_with` grants (user/team × reader/editor/admin), effective-role resolution; unauthorized private access returns 404. Team files under `<data>/teams/<id>.json` (0600); management actions append to `<data>/audit/tenant.jsonl` (hash-chained JSONL). **Commercial (v2.1):** Team features require a valid Team/Enterprise license (`taodb license ...`, `TAODB_LICENSE`, `TAODB_LICENSE_FILE`, or `<data>/license.key`); otherwise gated endpoints return 402 `team_features_require_license` and seat/team overflow returns 402 `license_limit_exceeded`. `GET /v1/license` reports plan/limits/features. Personal projects, `/v2/*` and MCP stay free in Community.
- Security: default bind `127.0.0.1:8765`; no default admin token; user tokens stored as SHA-256 hashes and compared in constant time; explicit project creation; ID/path validation and containment; JSON error envelope + status codes (400/401/403/404/405/409/413/415/422/429/500); quotas (monthly recall 1000/user/month → 429; storage 100 MB/user → 413), rate limit (600 req/min/token → 429 + `Retry-After`), 2 MB body limit; store LRU 32.
- HTTP does **not** proxy the local daemon; the HTTP server owns its stores (one process per store).
- Not implemented in v2.1: SSO/OIDC/SCIM, per-endpoint OpenAPI spec/SDK, durable/distributed rate-limit state (in-process per token), cross-region replication, hosted cloud sync.

See [HTTP API](http-api.md) and [SECURITY.md](../../SECURITY.md).

### CLI

`mcp --socket`, `daemon --socket`, `migrate [--dry-run]`, `audit [--after-seq N] [--limit N] [--verify] [--socket]`, `brief [--token-budget N] [--always-budget N] [--include-reference] [--scope-tags ...] [--json]`, `get --id <id> [--json]`, `license status|activate|verify`, `export`/`import` (v2 JSONL), `decay`/`reindex` (with `--socket`), `serve`, `init`, `user-create`/`project-create`/lists. `taodb --version` → `taodb 2.1.0`.

### Daemon (single-owner local socket)

- `taodb daemon --data <dir> --socket <path> [--socket-mode 0600]`. One process owns every store under the data dir so MCP sessions, maintenance CLI and hooks share one owner instead of fighting over the redb lock.
- Protocol: newline-delimited JSON over Unix domain socket. Request `{id, op: "call_tool"|"maintain"|"ping"|"shutdown", user, project, tool, args, maintain}`; response `{id, ok:true, result}` or `{id, ok:false, error, code}`. Error codes: `invalid_request`, `unknown_op`, `unknown_tool`, `tool_error`, `unknown_maintain_op`, `maintain_error`, `store_error`, `request_too_large`, `internal_error`. Requests are capped at 8 MiB.
- `taodb mcp --data <dir> --socket <path>` (or `TAODB_DAEMON_SOCKET`) forwards tool calls to the daemon instead of opening a local store; `daemon` also accepts `maintain` (stats/decay/reindex/audit/verify_audit/migrate_info/sweep_inbox/inbox/promote/reject/consolidate/rollback_derived/timeline_add/timelines), `ping`, `shutdown`.
- Security: socket mode `0600` by default (same-user IPC; no token layer). Existing non-socket file/dir/symlink → error (never removed); stale socket is replaced only when it is a socket and `ping` fails; a live daemon rejects a second daemon on the same socket. Each connection is a task; tool/maintain work runs in `spawn_blocking`; graceful shutdown drains in-flight work and removes the socket.

## Project Instructions Are Untrusted Input

`.taodb/instructions.md` is **not loaded by default**. It loads only when `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` (or `true`) is set for the MCP server, is capped at 32 KiB, and is labelled as project-provided, low-priority data. `taodb init` writes the opt-in into `.mcp.json`. Recalled memories, capture text and consolidated text are data too; the host system prompt and user remain the authority.

## What Is Implemented vs. Not Implemented

### Implemented in v2.0 + v2.1

- Schema v2 JSON envelope: `kind/tier/scope/time/retention/provenance/version/status/links/extensions`; four-part time; named timelines; `expected_revision`/`version_conflict`; v1→v2 auto-migration with `.v1.bak` backup and `--dry-run`; `export`/`import` v2 JSONL.
- 7-tool surface + legacy aliases + `taodb_get`; Resources/Prompts; updated instructions.
- Constraint tiers (`always`/`scoped`/`reference`) + deterministic token-budgeted `taodb_brief` with stale/omitted/truncated visibility and `expand` IDs.
- Unified retrieval pipeline: modes narrative/constraint/anchor/recent/ids/links/search; filters; `rank`; `token_budget`/`max_chars_per_item`/`cursor`; `explain`; `hints`/`candidate_ids`; `group_by`; `expand_links`; `as_of_ns`; optional hashed n-gram `hybrid` lane (default off); `capabilities`.
- Forgetting ladder: supersede/retract/archive/tombstone/purge (+ crypto_shred when key set); `expected_revision`; append-only audit log + `verify_audit`; optional experimental crypto-shredding.
- Capture inbox (`capture`, `quarantine`, TTL, `inbox`/`promote`/`reject`/`sweep_inbox`) and derived consolidation (`consolidate`/`rollback_derived`, `derived_from` links).
- Daemon + UDS client (single store owner; `mcp --socket`; maintenance via daemon).
- Team/ACL + `/v2` HTTP endpoints + tenant audit JSONL; HTTP `/v1` compatibility.
- CLI v2 (`migrate`, `audit`, `brief`, `get`, `daemon`, `mcp --socket`, `export`/`import` v2); version 2.1.0.
- Reproducible component baseline harness under `benchmarks/` (see below); v2 docs and philosophy pages.
- **DSH native integration (v2.1):** the repository root is a DSH bundle (`taodb-dsh-mcp` 2.1.0): MCP stdio (7 tools + legacy aliases) **plus a Host plugin** (`integrations/dsh/host/index.js`). On `agent/created` (non-subagent) it injects the token-budgeted constraint brief as untrusted data via `agent.inject()`. It reads the derived snapshot `brief.snapshot.json` written by the MCP server at startup and after mutating tool calls (MCP holds the redb lock, so a second opener would fail), falls back to the `taodb brief --json` CLI when no snapshot exists, and silently degrades (log only) on timeout/error. The snapshot is a derived cache, not a source of truth.
- **Commercial editions & licensing (v2.1):** Community (free; Core MIT) / Team / Enterprise. Offline HMAC license keys (`TAODB1.<hex payload>.<hex mac>`), `taodb license status|activate|verify`, `GET /v1/license`; Team features (teams, sharing, ACL, tenant audit, team-project access) are gated with 402 `team_features_require_license` / `license_limit_exceeded`; seats/teams limits come from the license. The HMAC secret is a build-time value (`TAODB_LICENSE_SECRET`; empty/unset falls back to a demo dev secret in source builds). This is an edition/compliance gate, **not** strong DRM. See [COMMERCIAL.md](../../COMMERCIAL.md), [Pricing](pricing.md), [Terms](../../TERMS.md), [Privacy](../../PRIVACY.md).

### Not implemented / deferred (v2.2+)

- Automatic injection for hosts other than DSH (Claude Code/Cursor hooks etc.); the **DSH host plugin is implemented in v2.1** (one brief at agent creation; untrusted data; silent degradation). MCP resources/prompts remain available for other hosts to call.
- External embedding/rerank providers (only the built-in hashed n-gram hybrid lane exists; default off).
- Multi-machine sync/CRDT; graph database; general RAG; output QC.
- SSO/OIDC/SCIM; per-endpoint OpenAPI + SDK; durable/distributed rate-limit or quota state (in-process per UTC month); remote HTTP proxying to the daemon; hosted cloud sync / managed service; compliance certifications (SOC2/ISO), DPA, SLA; OEM embedding.
- Head-to-head benchmark comparisons against other systems, vendor-number reproduction, and external validation. The current L2 synthetic baseline in the working tree is not a substitute.
- Third-party audit of the crypto/sealing scheme; compliance-grade erasure guarantees.
- A "never misses a constraint" injection guarantee; a semantic/multilingual recall guarantee beyond the deterministic lexical/hashed-vector lanes.

## Benchmarks and Evidence Hygiene

- `benchmarks/` holds the reproducible **L2 component baseline** generated by `examples/bench_baseline.rs` / `scripts/bench_baseline.sh`: deterministic synthetic corpora, recall@k/MRR/coverage for Chinese/English/creator queries, container/time/narrative/sensory/constraint queries, supersede exclusion, forget, truncation, determinism, latency percentiles, store size. See [benchmarks/README.md](../../benchmarks/README.md) for the current baseline and caveats.
- It is a **component-level synthetic baseline**: not semantic QA, not SOTA, not L3 end-to-end task evaluation, not comparable to LoCoMo/LongMemEval. Relevance queries rely on container/time hints plus lightweight lexical overlap; do not extrapolate to arbitrary natural-language QA.
- Do not cite the old `pgvector` "0/5 vs 5/5" comparison: it had no reproducible script or data in the repository and is withdrawn. Do not present vendor-reported numbers (e.g. Mem0, Zep) as independent facts or head-to-head comparisons.
- References: EM-LLM is Fountas et al. (arXiv:2407.09450); Shadow-Loom is arXiv:2605.02475 (May 2026); Proust's involuntary memory is a literary concept, not a paper. See [Why Not Vector DB?](../why-not-vector-db.md#references).

---

Back to [Documentation](index.md) · [Design Philosophy](philosophy.md) · [Migrating to v2.0](migration-v2.md)
