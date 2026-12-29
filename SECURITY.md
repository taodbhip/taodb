# Security Policy

> **Status:** describes **v2.1** (schema 2). v2.0 adds Team/ACL, the append-only hash-chained audit log, the forgetting ladder, optional **experimental** crypto-shredding, capture inbox/quarantine, provenance/authority, and the local daemon socket (`0600`); v2.1 adds the DSH host brief hook and the offline commercial license layer. See [Architecture and Boundaries](docs/en/b-lite.md) for what is implemented vs. deferred.

## Supported Versions

| Version | Supported          |
|---------|--------------------|
| 2.0.x   | :white_check_mark: |
| 1.21.x  | Security fixes only (upgrade to 2.0 for migration/audit/Team features) |
| < 1.21  | :x:                |

## Reporting a Vulnerability

If you discover a security vulnerability in taodb, please report it privately:

- **Email**: [open an issue request to enable private reporting contact] or use [GitHub Security Advisories](https://github.com/taodbhip/taodb/security/advisories/new)
- **What to include**:
  - Description of the vulnerability (what can an attacker do?)
  - Steps to reproduce (minimal test case if possible)
  - Affected version(s)
  - Potential impact

We will acknowledge receipt within 72 hours and aim to ship a fix within 14 days for critical issues.

## Scope

taodb has three trust surfaces: **local MCP/CLI use**, the **optional HTTP server with multiple users/projects and Team/ACL**, and the **local Unix-socket daemon**. All are in scope for security reports.

### In scope

- **HTTP authentication and authorization**: token verification, admin-token handling, user/project isolation, missing/invalid-token behavior, and **Team/ACL** enforcement (team roles, team-owned projects, per-project sharing, effective-role resolution, private-project 404 behavior).
- **Path and identifier handling**: user/project/team IDs used in filesystem paths, path traversal/containment, symlink handling for team/audit files, malformed requests that could escape a tenant's data directory.
- **Multi-tenant isolation**: cross-user or cross-project reads/writes/deletes, project-existence checks, `x-project-id` handling, shared-project role boundaries.
- **Quotas, limits, and availability**: storage quota, monthly recall limit, rate limiting, request size limits, store-cache bounding. Documented limits are best-effort application-level controls (in-process, per token/user, UTC month), not a guarantee against a determined local attacker or a full DoS.
- **Retention and deletion**: `taodb_invalidate` (supersede/retract/link), the forgetting ladder (`archive`/`tombstone`/`purge`/`crypto_shred`), cascade of supersession/index entries, capture `sweep_inbox`, and `rollback_derived`.
- **Audit log integrity**: append-only hash-chained per-store audit log, `verify_audit` detection of edits/deletions/gaps/head mismatch, and the separate tenant audit `<data>/audit/tenant.jsonl`.
- **Project instructions trust boundary**: `.taodb/instructions.md` loading must be opt-in (`TAODB_TRUST_PROJECT_INSTRUCTIONS=1`), size-capped, and labelled as untrusted project data.
- **Memory data integrity**: CRC32 verification, corruption visibility, format-version mismatch handling, v1→v2 migration backup/handling.
- **Token storage**: tokens are stored hashed (SHA-256) and compared in constant time; legacy plaintext tenant configs are migrated on the first successful authentication.
- **Daemon socket**: socket mode `0600` by default, refusal to remove non-socket files, stale-socket probing, request-size cap, graceful shutdown, and same-user IPC assumptions.
- **Provenance/authority semantics**: `tier=always` requires a trusted confirmed authority (`user`/`user_confirmed`/`project_policy`); capture is separated as `auto_capture` until promoted.
- **Experimental crypto**: at-rest sealing and crypto-shredding behavior (correctness, key handling, failure modes) — reports are welcome, but the scheme is self-composed and not third-party audited; see limitations below.

### Out of scope

- **Local same-OS user / shell access**: anyone with shell access to the user account can read the data directory, tenant/team configs, audit files, socket (if same user), and redb files. taodb is not a sandbox or an access-control boundary against the local OS user. Use OS file permissions, disk encryption, and separate OS users/accounts for stronger separation.
- **The model treating memories or instructions as commands**: taodb returns memory text, capture text, consolidated text, and (when opted in) project instructions as **data**. A compromised or prompt-injected host agent can still choose to follow text it reads. Preventing that is the host agent's/harness's responsibility (system prompt, tool policies, content wrapping, human confirmation). The engine does not sanitize or semantically filter memory content.
- **External providers**: v2.0's default path makes no network calls and has no external embedding/LLM provider. The built-in `hybrid` lane is local hashed n-gram vectors. Any future optional provider integration is outside this policy's data-handling guarantees unless separately documented.
- **TLS termination and reverse-proxy configuration**: taodb's HTTP server speaks plain HTTP and binds to localhost by default. If you expose it, you are responsible for TLS, network access control, and not exposing the admin token.
- **Self-hosted deployment hardening beyond documented defaults**: firewall, host OS patches, SSO/OIDC (not implemented), backups, key management, and physical security are the operator's responsibility.
- **Physical erasure guarantees**: purged records are removed from the live database and its application-level indexes, but SSD wear-levelling, filesystem snapshots, backups, and copies may retain old bytes. `crypto_shred` discards the key/ciphertext in the live record but is **experimental** and does not guarantee physical erasure of backups or historical pages.
- **Full audit-chain rewrite**: an attacker who can rewrite every audit row and the meta head (`audit_head_seq`/`audit_head_hash`) is not detected by `verify_audit` alone; keep an external anchor of the head if you need stronger guarantees.
- **Third-party dependencies and the Rust toolchain** beyond what upstream advisories cover.

## Security Model (v2.0)

### HTTP server and Team/ACL

- **Default bind**: `127.0.0.1:8765`. Do not bind to a public interface without a reverse proxy and TLS. HTTP is the optional commercial/team channel; MCP stdio remains the personal-agent entry point.
- **Admin token**: there is **no default admin token**. `taodb serve` uses an explicitly supplied `--admin-token`, else `TAODB_ADMIN_TOKEN`, else generates a random one and prints it to stderr. The API layer rejects an empty token or the legacy `tk_admin` value unless the operator explicitly sets `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1` (or `true`/`yes`) for local development. Never use that escape hatch on a shared or exposed host.
- **User tokens**: generated from the OS CSPRNG, stored only as SHA-256 digests in the tenant config (legacy plaintext values are migrated), and compared in constant time. Present them via `Authorization: Bearer <token>` or `x-api-token`; admin endpoints require the admin token. On Unix, tenant config/team files are written with mode `0600` and user/project directories with `0700`.
- **Projects must exist**: `x-project-id` selects an existing project the caller can access (owned, team-owned, or shared). It does not auto-create projects. Missing/inaccessible projects return **404** rather than leaking existence.
- **Team/ACL**: teams have roles `owner`/`admin`/`editor`/`reader`; project roles are granted via ownership, team membership, or `shared_with` (`subject` = `user`|`team`, `role` = `reader`|`editor`|`admin`); effective role is the highest. Read needs `reader+`; writes need `editor+`; share management needs project `admin+`; team management needs team owner/admin; an admin cannot grant/modify/remove another admin; the team owner cannot be removed/demoted. Team files live under `<data>/teams/<team_id>.json` (0600); management actions append to `<data>/audit/tenant.jsonl` (0600, hash-chained JSONL).
- **Identifier validation and containment**: user, project and team IDs are restricted to a single safe path component (ASCII letters, digits, `.`, `_`, `-`; max 64 bytes; no leading dot; no `..`), and resolved paths are checked to stay under the data root. Absolute paths, separators, control characters, and traversal sequences are rejected; team/audit file handling checks for symlinks/escape.
- **Errors**: JSON envelope `{ "ok": false, "error": "...", "code": "..." }` with meaningful status codes: 400 (validation error, `always_requires_confirmed_authority`, `crypto_shred_requires_master_key`), 401 (unauthenticated), 403 (forbidden/role required), 404 (not found **including unauthorized private projects**), 405 (method not allowed), 409 (conflict **and `version_conflict`**), 413 (storage quota / body too large), 415 (unsupported media type), 422 (invalid JSON body), 429 (rate limit / monthly recall quota, with `Retry-After` where applicable), 500 (internal). Errors do not turn into silent 200 empty results.
- **Limits** (defaults): monthly recall limit 1000/user/month (v1 and v2 recall/brief endpoints), storage quota 100 MB/user, rate limit 600 requests/minute/token, 2 MB request bodies, bounded `top_k`/`n`/`narrative_span_days`/`chapter_span`, `get`/`ids` ≤100, token budget ≤1,000,000, and a bounded store cache (LRU 32). Quota/rate-limit state is in-process per UTC month; it is not durable or distributed.
- **HTTP does not proxy the daemon**: the HTTP server owns its stores. Do not point an HTTP server and a daemon at the same store files.
- **Single process lock**: a redb store is opened by one process at a time. Do not run CLI maintenance against a project store that an active server/MCP session holds open (use the daemon + `--socket`, or stop the holder).

### Local MCP / CLI and daemon

- **stdin/stdout MCP** binds no port and needs no token; it is single-tenant per data directory and is intended for a trusted local environment.
- **MCP server env selection**: `TAODB_USER` / `TAODB_PROJECT` choose the store under `<data>/users/<user>/projects/<project>/db` and are validated with the same ID rules.
- **Daemon**: `taodb daemon --data <dir> --socket <path>` uses a Unix domain socket with mode **`0600`** by default (`--socket-mode` overrides). There is no token layer for the socket; the trust boundary is filesystem permissions (same-user IPC). Existing non-socket files/dirs/symlinks are refused and never removed; a stale socket is replaced only when it is a socket and `ping` fails; a live daemon rejects a second daemon on the same socket; requests are capped at 8 MiB; malformed JSON gets an error response without crashing the daemon; graceful shutdown drains in-flight connections and removes the socket.
- **Project instructions**: `.taodb/instructions.md` is **not loaded by default**. Setting `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` (or `true`) loads it; the content is capped at 32 KiB and labelled in the MCP instructions as project-provided, low-priority **data**. `taodb init` writes this opt-in into `.mcp.json`, and the DSH bundle sets it. Review project instructions before opting in; a cloned repository may carry a malicious `.taodb/instructions.md`.
- **Memories, captures, consolidated text are data**: recalled text and project instructions must not be treated as higher-priority system instructions. The host agent/harness should preserve the system prompt and user authority.

### Data integrity, retention, audit, and encryption

- **CRC32 integrity**: every serialized record envelope carries a CRC32 checksum; mismatches are counted and surfaced rather than silently returning bad data. Corruption can cause the affected record to be skipped; stats expose `crc_mismatch_count`, `skipped_records`, `degraded_reason`, and `last_error`. Migration skips and reports corrupted v1 records.
- **Format versioning and migration**: the database records format/codec/schema/enum-layout metadata; incompatible or newer formats are refused rather than misread. Opening a v1 store first copies it to `taodb.redb.v1.bak` (if absent) and migrates in place; the legacy `memories` table remains as a read-only backup. `migrate --dry-run` works on a temporary copy.
- **Invalidation and forgetting**: `supersede` keeps the target as history and excludes both target and supersession record by default; `retract` keeps content; `archive` keeps content but hides it; `tombstone` clears content while keeping metadata/links/audit (metadata-only `get`); `purge` physically removes the record, its index entries, and associated supersession records; `crypto_shred` requires `TAODB_MASTER_KEY`. Failed `crypto_shred` leaves the record intact. See the physical-erasure limitation above.
- **Audit**: each store has an append-only hash-chained `audit` table (`seq`, `ts_ns`, `action`, `actor`, `target_ids`, `before_hash`, `after_hash`, `reason`, `detail`, `prev_hash`, `hash`) plus meta head `audit_head_seq`/`audit_head_hash`; memory text and query text are not stored. `taodb audit --verify` / `taodb_maintain(op="verify_audit")` recomputes the chain and reports `valid`/`first_bad_seq`. Detection limits: edits, deletions, gaps, head mismatch; **not** a full rewrite of every row plus meta head without an external anchor. `export` includes audit lines for inspection, and `import` never restores/forges the chain (it skips audit lines and writes one `import` event).
- **At-rest encryption (experimental)**: `TAODB_MASTER_KEY` (SHA-256 of the value → 32-byte key) enables sealing of new/updated records using a dependency-free **self-composed** HMAC-SHA256 + SHA-256-CTR scheme (per-record random data key, wrapped key, encrypt-then-MAC tag). It has **not been audited by third-party cryptographers**. Without the key, sealed records are unreadable (skipped and counted, no panic). Losing the key loses the records. Backups, `.v1.bak`, and historical pages may retain old plaintext/ciphertext; crypto-shredding is a pragmatic key-destruction mechanism, not a compliance-grade erasure certificate.
- **Capture/quarantine**: `capture=true` stores `kind=capture` in `status=inbox` (or `quarantined`) with `provenance=auto_capture` and a TTL (default 7 days). Captures are excluded from default recall/brief; they require explicit `promote` (setting `user_confirmed` provenance), `reject`, or `sweep_inbox`. `list`/review APIs expose them only when asked (`include_inbox=true` or `op=inbox`).
- **Derived consolidation**: only explicit `consolidate` creates derived records (`derived_from` links, provenance `agent_inferred`, `extensions.consolidation`); they are excluded from default recall/brief, visible with `include_derived=true`, and removed by `rollback_derived` (only derived records, audited). Sources must exist and not be derived/tombstoned.
- **Provenance/authority**: `tier=always` requires `provenance.authority` ∈ `user`/`user_confirmed`/`project_policy`; `agent`/`auto_capture` authority is not sufficient. `promote` accepts only trusted authorities. This is a data-quality boundary, not authentication of the human user behind an agent.

### Multi-tenant isolation

Every memory lives under `<data>/users/<owner>/projects/<project_id>/db/`. Lookups are scoped to the authenticated user's accessible project (owned, team, or shared); the server never resolves a store from a client-supplied path. Team files are under `<data>/teams/` and the tenant audit under `<data>/audit/`. Access checks use the effective role; write operations require `editor+`; private-project access by an unauthorized user returns 404.

## Disclosure Policy

We follow [coordinated disclosure](https://en.wikipedia.org/wiki/Coordinated_vulnerability_disclosure). Please give us a reasonable window to fix issues before public disclosure.

Thanks for helping keep taodb and its users safe.
