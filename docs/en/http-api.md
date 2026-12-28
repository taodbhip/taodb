# HTTP API — the Commercial / Team Channel (Optional)

> **MCP is the primary entry point for personal agents.** The default mode is MCP stdio — the agent discovers taodb via `.mcp.json` and communicates over local stdin/stdout. Zero configuration, zero network, zero tokens. Most individual developers never need this page.
>
> **HTTP is the optional commercial channel** for teams, remote access, enterprise deployment, multi-tenancy, and system integration — the layer where paid-tier infrastructure can live (hosted multi-tenant service, team spaces/ACL, central audit, quotas, SSO/TLS/reverse-proxy integration). It is **not** the personal-developer wedge and it is **not** "the core" of taodb. The default path never starts a server.
>
> **v2.0:** the `/v2` endpoints and Team/ACL are now part of HTTP v2.0. Old `/v1` endpoints remain compatible. HTTP does **not** proxy the local daemon — the HTTP server owns its own stores (one process per store).
>
> **v2.1.0 (released, tag `v2.1.0`):** adds the offline commercial license (`taodb license ...`, `GET /v1/license`) and gates Team features behind a valid Team or Enterprise license (**HTTP 402**). Personal/owned projects, `/v2`, MCP and the daemon are never gated. See [License Endpoints and Team Gating (v2.1.0)](#license-endpoints-and-team-gating-v210) and [Pricing](pricing.md).

HTTP mode is for: non-MCP agent integrations, custom tooling, or multi-user server deployments.

## Starting the HTTP Server

```bash
# Bind to localhost (default) and let taodb generate an admin token (printed to stderr)
taodb serve --data ./taodb-memory

# Or supply your own strong admin token
taodb serve --addr 127.0.0.1:8765 --data ./taodb-memory --admin-token "$STRONG_TOKEN"
```

- **Default bind:** `127.0.0.1:8765`. Do not expose it directly; put TLS/reverse proxy in front if remote access is required.
- **No default admin token.** If `--admin-token` is omitted, taodb generates a random token and prints it to stderr. The API layer rejects an empty token or the legacy `tk_admin` unless `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1` is explicitly set (local development only).
- **Projects must exist.** Create users/projects before writing memories. `x-project-id` no longer auto-creates a project.
- **Limits:** request bodies max 2 MB by default; rate limit 600 req/min/token (override with `TAODB_RATE_LIMIT_PER_MIN`; 0 disables); store cache LRU capacity 32 (override with `TAODB_STORE_LRU_CAPACITY`).

## Authentication

All endpoints except `/health` require a token.

- **User endpoints:** pass your user token via `Authorization: Bearer YOUR_TOKEN` or `x-api-token: YOUR_TOKEN`. Memory operations also need `x-project-id: your-project` naming an existing project you can access: owned, team-owned, or shared with you (effective role resolved from ownership, team membership and `shared_with`; see [Teams and ACL](#teams-and-acl)). Unauthorized access to a private project returns **404** (no existence leak). Read endpoints need `reader+`; writes (`POST`/`DELETE`/`maintain` write ops) need `editor+`; share management needs project `admin+`; team management needs team owner/admin.
- **Admin endpoints** (create/list users): use the admin token from `--admin-token` (or the generated token printed at startup). A valid user token on an admin endpoint returns **403**; an admin token on a user endpoint returns **403**.
- User tokens are generated from the OS CSPRNG, returned **once** when a user is created, and stored only as SHA-256 hashes on disk (legacy plaintext configs are migrated on the first successful authentication). Tokens are compared in constant time. `GET /v1/users` never returns tokens or hashes.
- Do not use `tk_admin` or an empty token. `taodb serve` will not accept unsafe defaults unless `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1` is explicitly set.

## Setup: Create User and Project

```bash
SERVER="http://127.0.0.1:8765"
ADMIN_TOKEN="<the admin token printed by taodb serve or passed via --admin-token>"

# 1) Create a user (admin token). Returns 201; the response includes the user's API token ONCE.
curl -s -X POST $SERVER/v1/users \
  -H "x-api-token: $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"user_id":"me","email":"me@example.com"}'
# → {"ok":true,"user_id":"me","api_token":"tk_...","storage_quota_mb":100,"monthly_recall_limit":1000,...}

# 2) Create a project (user token). Returns 201. The project must exist before memory endpoints work.
curl -s -X POST $SERVER/v1/projects \
  -H "x-api-token: tk_..." \
  -H "Content-Type: application/json" \
  -d '{"project_id":"myproject","name":"My Project"}'
```

Alternatively, the CLI creates the same tenant configs (user token printed once):

```bash
taodb user-create me me@example.com --data ./taodb-data
taodb project-create me myproject "My Project" --data ./taodb-data
```

Data lives under `<data>/users/<user_id>/projects/<project_id>/db/`. User and project IDs are validated as single safe path components (ASCII letters, digits, `.`, `_`, `-`; max 64 bytes; no leading dot, no `..`); resolved paths are checked to stay under the data root.

## Endpoints

| Method | Path | Auth | Description |
|--------|------|------|-------------|
| `GET` | `/health` | none | Health check: `{"status":"ok","service":"taodb","version":"...","edition":"community"\|"team"\|"enterprise"}` |
| `POST` | `/v1/memories` | user + `x-project-id` (editor+) | Store a memory (`text` OR complete `memory` object; optional `event_id` ULID) — v1 compatibility |
| `GET` | `/v1/recent?n=10&include_superseded=false` | user + `x-project-id` | Recent N memories (insertion order, newest first); `n` 1..=100 |
| `POST` | `/v1/recall` | user + `x-project-id` | Recall; returns a `RecallWindow` (full `Memory` records) |
| `DELETE` | `/v1/memories/:id` | user + `x-project-id` | Delete a memory (cascade) |
| `POST` | `/v1/memories/:id/supersede` | user + `x-project-id` | Supersede a memory (`{"reason":"..."}`) |
| `POST` | `/v1/decay` | user + `x-project-id` | Trigger narrative-anchor energy decay |
| `GET` | `/v1/stats` | user + `x-project-id` | `{"ok":true,"memory_count":N,"storage_bytes":N}` |
| `GET` | `/v1/license` | user token | Effective commercial license for this server/data root: `plan`, `valid`, `subject`, `expires_at`, `limits`, `features` (v2.1.0; see [License Endpoints and Team Gating](#license-endpoints-and-team-gating-v210)) |
| `POST` | `/v1/recall/constraints` | user + `x-project-id` | Constraint-layer recall |
| `POST` | `/v1/recall/sensory` | user + `x-project-id` | Sensory-triggered recall |
| `POST` | `/v1/recall/narrative` | user + `x-project-id` | Narrative recall (person/location/object/chapter filter) |
| `POST` | `/v1/users` | admin | Create user (201; API token returned once) |
| `GET` | `/v1/users` | admin | List users (redacted; no tokens/hashes) |
| `POST` | `/v1/projects` | user token | Create project (201); optional `team` (requires team admin+ **and a valid Team/Enterprise license**, else 402) |
| `GET` | `/v1/projects` | user token | List accessible projects (owned + team + shared) with your effective `role`; without a valid Team/Enterprise license only owned projects are listed |
| `GET` | `/v1/projects/:project_id` | user token | Get accessible project (with `role`; private unauthorized → 404) |
| `POST` | `/v2/memories` | user + `x-project-id` (editor+) | Store a v2 record (201; envelope fields + `record`) |
| `GET` | `/v2/memories/:id?include_content=true` | user + `x-project-id` (reader+) | Get a record envelope (tombstoned → metadata only) |
| `POST` | `/v2/memories/:id/invalidate` | user + `x-project-id` (editor+) | `op=supersede` (default) / `retract` / `link` |
| `DELETE` | `/v2/memories/:id?mode=&reason=&expected_revision=` | user + `x-project-id` (editor+) | Forgetting ladder: `purge` (default) / `archive` / `tombstone` / `crypto_shred` |
| `POST` | `/v2/recall` | user + `x-project-id` (reader+) | Unified retrieval pipeline (`RecallRequestV2` → `PipelineOutput`) |
| `POST` | `/v2/brief` | user + `x-project-id` (reader+) | Deterministic token-budgeted constraint brief (`BriefOutput`) |
| `POST` | `/v2/maintain` | user + `x-project-id` | Maintenance op (read: `reader+`; write ops: `editor+`) |
| `POST`/`GET` | `/v1/teams` | user token + Team/Enterprise license | Create a team (201) / list teams you belong to — **402** without a valid license |
| `GET`/`DELETE` | `/v1/teams/:team_id` | user token + Team/Enterprise license | Get team (member) / delete team (owner/admin; unlinks team projects) — **402** without a valid license |
| `POST`/`GET`/`DELETE` | `/v1/teams/:team_id/members[/:user_id]` | user token + Team/Enterprise license | Add/update member, list members (owner/admin; non-member → 404, non-admin member → 403), remove member (owner/admin; self-leave allowed) — **402** without a valid license |
| `POST`/`GET`/`DELETE` | `/v1/projects/:project_id/share[/:subject/:subject_id]` | user token (project admin+) + Team/Enterprise license | Add/list/revoke shares (`subject`: `user`\|`team`, `role`: `reader`\|`editor`\|`admin`) — **402** without a valid license |

Unknown routes return 404 `not_found`; wrong methods return 405 `method_not_allowed`.

`POST /v1/decay` recomputes narrative-time energy (skips constraints, clears session boosts) and returns `{ok, memory_count, anchor, anchor_ns, anchor_source}`. `DELETE /v1/memories/:id` cascades to derived indexes and associated supersession text/index records and returns `{ok:true, deleted:"<id>"}` (404 if the memory does not exist). `POST /v1/memories/:id/supersede` returns `{ok:true, supersession_id, supersedes, reason, original_preserved, energy_floor:0.3}`.

## v2 Endpoints (`/v2`)

`/v2/*` mirrors the MCP v2 tool surface for the authenticated user/project. All require the user token + `x-project-id` (resolved through Team/ACL; read ops need `reader+`, writes need `editor+`). Responses are JSON; errors use the standard `{ok:false,error,code}` envelope.

### `POST /v2/memories` → 201

Body: `text` **or** `memory` (not both) plus optional `event_id`, `kind`, `tier`, `scope`, `anchors`, `links`, `provenance`, `retention`, `valid_from_ns`, `valid_to_ns`, `review_by_ns`, `timeline`, `presentation_order`, `capture`, `quarantine`, `ttl_days`, `expected_revision`, `extensions`, `now_ns` (replay/test clock).

- HTTP user-token writes default provenance to `source=user_explicit`, `authority=user`, `actor=<user_id>`; `tier=always` is therefore allowed unless you override provenance with an untrusted authority.
- `text` ingest defaults to wall-clock precision (as in v1) and does not pull the narrative anchor; pass a full `memory` with narrative time to anchor narrative recall.
- Returns `{ok:true, memory_id, id, kind, tier, status, revision, content_hash, time_ns, warnings, possible_duplicates, possible_conflicts, audit_seq, record}`.
- Errors: 400 (`always_requires_confirmed_authority`, validation), 409 (`version_conflict`), 413 (storage quota).

### `GET /v2/memories/:id?include_content=true`

Returns `{ok:true, id, record}` with the full envelope (or `{ok:true, id, meta}` when `include_content=false`). Tombstoned records return metadata only. Missing → 404. Unauthorized private project → 404 (no existence leak).

### `POST /v2/memories/:id/invalidate`

Body: `{op?: "supersede"|"retract"|"link", reason?, expected_revision?, from_id?, to_id?, link_type?, text?, provenance?}`; `op` defaults to `supersede`.

| op | Response (200) | Notes |
|---|---|---|
| `supersede` | `{ok:true, op:"supersede", supersession_id, supersedes, target_id, revision, reason, original_preserved:true}` | `reason` defaults to `superseded`; optional `text` overrides the supersession text |
| `retract` | `{ok:true, op:"retract", id, retracted:true, reason}` | `reason` is required for HTTP retract |
| `link` | `{ok:true, op:"link", from_id, to_id, link_type}` | `from_id` defaults to the path `:id`; `to_id` required; only `refines`/`contradicts`/`depends_on`/`related` (`derived_from` is maintained by `consolidate`; `supersedes`/`superseded_by` are engine-managed) |

`expected_revision` mismatch → **409 `version_conflict`**; missing target → 404; invalid op/link type → 400.

### `DELETE /v2/memories/:id?mode=&reason=&expected_revision=`

Query params: `mode` ∈ `purge` (default) / `archive` / `tombstone` / `crypto_shred`; optional `reason`, `expected_revision`. Returns `{ok:true, id, mode, revision, audit_seq, deleted}` (`deleted=true` only for purge). Missing → 404; `crypto_shred` without `TAODB_MASTER_KEY` → **400 `crypto_shred_requires_master_key`** (record untouched); revision conflict → 409.

### `POST /v2/recall`

Body is `RecallRequestV2` (same fields as MCP `taodb_recall`: `mode`, `query`, `containers`, `anchors`, `kinds`, `timeline`, `persons`, `locations`, `objects`, `senses`, `narrative_span_days`, `chapter_span`, `anchor_override_ns`, `min_energy`, `order`, `rank`, `top_k`, `token_budget`, `max_chars_per_item`, `cursor`, `explain`, `hints`, `candidate_ids`, `group_by`, `expand_links`, `include_superseded`, `include_archived`, `include_derived`, `include_inbox`, `as_of_ns`, `ids`, `link_types`, `depth`, `hybrid`). Response is `PipelineOutput` JSON: `{mode, items:[{memory, meta, why, lanes, score, tokens, text_truncated}], groups, anchor_ns, anchor_source, order, rank, token_budget, used_tokens, token_estimate, total_candidates, truncated, omitted_count, omitted_ids, next_cursor, explain, capabilities, warnings, recall_paths, filter}`. Recall quota applies (429 `recall_quota_exceeded`).

### `POST /v2/brief`

Body is `BriefRequest`: `{token_budget?, always_budget?, include_reference?, scope_tags?, now_ns?, max_items?, include_derived?}`. Response is `BriefOutput` (see [API Reference](api-reference.md#taodb_brief)). Recall quota applies.

### `POST /v2/maintain`

Body is `{op, ...params}`. Read ops (`reader+`): `stats`, `audit`, `verify_audit`, `inbox`, `timelines`, `migrate_info`. Write ops (`editor+`): `decay`, `reindex`, `promote`, `reject`, `sweep_inbox`, `consolidate`, `rollback_derived`, `timeline_add`. Parameter and response semantics align with MCP `taodb_maintain` (HTTP may add MCP-aligned fields such as `stats.schema_version`/`supported_format`/`record_counts`/`inbox` breakdown, `audit.after_seq`/`limit`/`next_after_seq`, `verify_audit.valid`/`count`/`first_bad_seq`/`head_hash`, `inbox.total`/`inbox`/`quarantined`/`expired`/`truncated`, `promote.authority`/`kind`/`tier`, `reject.count`/`ids`/`reason`, `sweep_inbox.count`, `consolidate.kind`/`status`/`revision`/`content_hash`/`derived_from`/`possible_*`, `rollback_derived.count`/`ids`, `reindex` projection aliases); unknown op → 400.

## Teams and ACL

> **v2.1.0:** teams, team-owned projects, sharing and tenant audit are Team features. They require a valid Team or Enterprise license; without one, the endpoints below return **402** `license_required`. Personal owned projects are unaffected. See [License Endpoints and Team Gating (v2.1.0)](#license-endpoints-and-team-gating-v210).

HTTP supports teams, team-owned projects, per-project sharing, and effective roles across owned / team / shared projects. Old `/v1` memory endpoints resolve `x-project-id` through the same ACL as `/v2`.

**Roles and permissions** (highest wins):

| Effective role | How you get it | Capabilities |
|---|---|---|
| `owner` | Project owner; or team owner of a team-owned project | Everything, including delete team and manage shares/members |
| `admin` | Team admin of the owning team; or `shared_with` grant with `role=admin` | Read/write, manage project shares (admin+), team member management (team admin+) |
| `editor` | Team editor; or share grant `editor` | Read + write (`POST`/`DELETE` records, write maintain ops) |
| `reader` | Team reader; or share grant `reader` | Read-only (recall, brief, get, read maintain ops) |

- Private projects are invisible to non-members: an unauthorized access returns **404** (not 403) so existence is not leaked. A member without write role gets **403** on writes and share management.
- Team roles: `owner` (creator, immutable), `admin`, `editor`, `reader`. Only the owner/admin manage members and delete the team; an admin cannot grant `admin`, modify another admin, or remove another admin; the team owner cannot be removed or demoted; a member may leave themselves. Member listing is owner/admin only (non-member → 404, non-admin member → 403).
- Team files live under `<data>/teams/<team_id>.json` with mode `0600`. A team-owned project still lives under `<data>/users/<owner>/projects/<project_id>/db/` with `team=<team_id>` in its config. Deleting a team unlinks its projects and removes team shares (project data is not deleted).
- Share grants: `{subject: "user"|"team", id, role: "reader"|"editor"|"admin"}` stored in the project config (`shared_with`). Only project `admin+` can add/list/revoke shares.

**Endpoints:**

| Method | Path | Body / Notes |
|---|---|---|
| `POST` | `/v1/teams` | `{team_id?, name?}` → 201 `{ok, team_id, name, owner, created_at, members:[{user_id, role}], role}`; `team_id` generated when omitted; `name` required when `team_id` omitted; duplicate team → 409 |
| `GET` | `/v1/teams` | `{ok, teams:[...], count}` — teams you belong to, each with your `role` |
| `GET` | `/v1/teams/:team_id` | Team (any member; non-member → 404) |
| `DELETE` | `/v1/teams/:team_id` | Owner/admin → `{ok, deleted, unlinked_projects}` |
| `POST` | `/v1/teams/:team_id/members` | `{user_id, role}` (owner/admin; `role` ∈ `admin`/`editor`/`reader`) → `{ok, team_id, member, members}` |
| `GET` | `/v1/teams/:team_id/members` | `{ok, team_id, role, members, count}` (**team owner/admin only**; non-member → 404, non-admin member → 403) |
| `DELETE` | `/v1/teams/:team_id/members/:user_id` | Owner/admin (or self-leave) → `{ok, team_id, removed, members}` |
| `POST` | `/v1/projects` | `{project_id, name, team?}`; with `team`, caller must be team admin+; project is owned by the caller and attached to the team |
| `GET` | `/v1/projects` | `{ok, projects:[{..., role}], count}` — owned + team + shared |
| `GET` | `/v1/projects/:project_id` | Accessible project with `role`; private unauthorized → 404 |
| `POST` | `/v1/projects/:project_id/share` | `{subject, id, role}` (project admin+) → `{ok, project_id, share, shared_with}` |
| `POST` | `/v1/projects/:project_id/share/:subject/:subject_id` | `{role}` (project admin+) → same shape |
| `GET` | `/v1/projects/:project_id/share` | `{ok, project_id, role, shared_with, count}` (project admin+) |
| `DELETE` | `/v1/projects/:project_id/share/:subject/:subject_id` | Revoke (project admin+) → `{ok, project_id, removed, shared_with}`; missing share → 404 |

**Tenant audit log:** team/ACL management actions append to `<data>/audit/tenant.jsonl` (mode 0600, JSONL, hash chain). Each line: `{ts, actor, action, target, detail, prev_hash, hash}` where `hash = "sha256:" + sha256_hex(prev_hash|ts|actor|action|target|detail_json)`; genesis `prev_hash` is a fixed `sha256:...` constant. Actions: `team.create`, `team.member.add`, `team.member.update`, `team.member.remove`, `team.delete`, `project.create` (team projects), `project.share.add`, `project.share.update`, `project.share.remove`. This is separate from the per-store `audit` table and has no HTTP read endpoint (read the file directly).

## License Endpoints and Team Gating (v2.1.0)

> v2.1.0 (tag `v2.1.0`). For the open-core boundary, key format and integrity caveats see [COMMERCIAL.md](../../COMMERCIAL.md) and [Pricing](pricing.md).

### License discovery and format

The license is resolved highest priority first: **`TAODB_LICENSE`** (inline key) → **`TAODB_LICENSE_FILE`** (path to a key file) → **`<data>/license.key`** (default location, written by `taodb license activate`; with `--data /data` in Docker this is `/data/license.key`) → none (`community`).

Keys are offline HMAC-SHA256 tokens of the form `TAODB1.<hex(payload_json)>.<hex(hmac_sha256(secret, "TAODB1.<hex(payload_json)>"))>` with payload `{v, plan, sub, seats, teams, issued_at, expires_at}`. They are verified locally: there is **no activation server, no phone-home and no telemetry**. An invalid or expired key falls back to `community` (never a 500).

Empty values are treated as unset. A `TAODB_LICENSE_FILE` path that does not exist falls through to `<data>/license.key`; the first source that **is** provided is authoritative — an invalid/expired key there is reported as `community` / `valid:false` / `reason` and discovery does not fall through to a lower-priority key. The license is re-read on **every request** (no caching): activating or replacing a key takes effect on the next request without restarting the server.

### `GET /v1/license`

Requires any valid user token (missing/invalid token → 401; an admin token → 403). Reports the effective license for this server/data root:

```bash
curl -s http://127.0.0.1:8765/v1/license -H "x-api-token: tk_..."
```

```json
{
  "ok": true,
  "plan": "team",
  "valid": true,
  "subject": "acme",
  "expires_at": 1766536000,
  "limits": { "seats": 25, "teams": 10 },
  "features": { "team": true, "sharing": true, "tenant_audit": true }
}
```

| Field | Meaning |
|---|---|
| `plan` | `community`, `team` or `enterprise`. |
| `valid` | `true` for a healthy state (community with no key, or a valid key); `false` only for an invalid or expired key. |
| `subject` | Licensee identifier from the key; `null` in community. |
| `expires_at` | Unix expiry timestamp from the key; `null` when there is none / in community. |
| `limits` | `{seats, teams}`: `{seats:0, teams:0}` in community; payload values for a valid key (`team` defaults to 25/10; `enterprise` may be `null` = unlimited). `seats` caps members per team (owner included); `teams` caps the total teams under the data root. |
| `features` | `{team, sharing, tenant_audit}` — all `true` only with a valid Team or Enterprise license. |
| `reason` | Present only when `valid:false` (invalid or expired key); short machine-readable string such as `expired`. |

- **No key (community):** `plan:"community"`, `valid:true`, `subject:null`, `expires_at:null`, `limits:{"seats":0,"teams":0}`, all features `false`.
- **Invalid or expired key:** `plan:"community"`, `valid:false`, a `reason`, limits `0/0`, all features `false`; Core/personal traffic keeps working.
- **Enterprise with omitted limits:** `limits.seats` and `limits.teams` are `null` (unlimited).

The HTTP response does **not** include flat `seats`/`teams` fields; the CLI `taodb license status --json` returns the same fields as this endpoint (without `ok`) plus flat `seats` and `teams`.

Activate with `taodb license activate --key <KEY> --data <data>` (or `--key-file <path>`), or supply `TAODB_LICENSE` / `TAODB_LICENSE_FILE`. `taodb license status --data <data> [--json]` shows the same view; `taodb license verify --key <KEY> | --key-file <path>` validates without writing. No restart is needed after activation, then confirm with `GET /v1/license`.

### Team gating: HTTP 402

Without a valid Team or Enterprise license (community, invalid or expired key), these requests return **402**:

| Gated without a valid license | Note |
|---|---|
| `/v1/teams` (`POST`, `GET`), `/v1/teams/:id` (`GET`, `DELETE`), `/v1/teams/:id/members` (`POST`, `GET`), `/v1/teams/:id/members/:user_id` (`DELETE`) | Team creation, listing and member management. |
| `POST /v1/projects` with a `team` field | Creating a team-owned project. |
| `/v1/projects/:id/share` and `/v1/projects/:id/share/:subject/:subject_id` (`GET`, `POST`, `DELETE`) | Adding/listing/revoking shares. |
| Access to a non-owned project obtained through a team relationship or a `shared_with` grant (including memory endpoints via `x-project-id`) | Without a valid license, `GET /v1/projects` lists only owned projects. |
| Creating a team beyond the `teams` cap, or adding a new member to a team already at the `seats` cap | `license_limit_exceeded` (below). `seats` counts members in one team (owner included; updating an existing member does not consume a seat); `teams` counts all teams under the data root. |

No valid license:

```json
{"ok":false,"error":"team_features_require_license","code":"license_required"}
```

Exceeding the license's seat or team limit:

```json
{"ok":false,"error":"license_limit_exceeded","code":"license_limit_exceeded","limit":{"kind":"seats","max":25,"current":25}}
```

`limit.kind` is `seats` or `teams`, `limit.max` is the licensed maximum and `limit.current` is the count at the time of the request (for a team creation, `current` is the number of existing teams; for adding a member, it is the number of members currently in that team). A limit error deletes nothing; renew or upgrade the license to raise limits.

**Not gated — ever:** MCP stdio tools, your own projects (`/v1/memories`, `/v1/recall`, `/v1/recent`, `/v1/stats`, `/v2/*`), `/v1/users`, the daemon, brief, audit, export/import and the DSH integration. An invalid or expired key returns 402 only on Team routes; it never turns into a 500.

**Offline caveat:** because keys are verified locally with no online revocation, the license is not strong DRM and does not protect or encrypt data; expiry is evaluated against the host clock. See [COMMERCIAL.md](../../COMMERCIAL.md#how-licensing-works) and [PRIVACY.md](../../PRIVACY.md).

### Docker example

```yaml
services:
  taodb:
    image: ghcr.io/taodbhip/taodb:latest
    command: serve --addr 0.0.0.0:8765 --data /data --admin-token ${TAODB_ADMIN_TOKEN}
    environment:
      TAODB_LICENSE: ${TAODB_LICENSE:-}          # inline key; takes priority over a file
    volumes:
      - taodb-data:/data
      # or mount the key at the default discovery path (readable by the container's `taodb` user):
      # - ./license.key:/data/license.key:ro
```

Use one of the two; if both are present, `TAODB_LICENSE` wins. Never commit keys to the repo or bake them into images. See [Deploy](deploy.md#commercial-licensing-v210) for build-time secret and TLS notes.

## Error Format and Status Codes
Errors use a JSON envelope:

```json
{ "ok": false, "error": "human readable message", "code": "machine_code" }
```

| Status | `code` | Meaning |
|--------|--------|---------|
| 400 | `bad_request` | Validation error: bad ID/field/range, missing header, invalid `order`/`dimensions`/`mode`, unsupported precision; also `always_requires_confirmed_authority...` and `crypto_shred_requires_master_key...` |
| 401 | `unauthorized` | Missing/invalid token |
| 402 | `license_required` / `license_limit_exceeded` | (v2.1.0) Team feature requested without a valid Team/Enterprise license, or a seat/team limit would be exceeded. Not a payment flow; see [License Endpoints and Team Gating (v2.1.0)](#license-endpoints-and-team-gating-v210). |
| 403 | `forbidden` | Valid token but insufficient role (admin token on user endpoint; user token on admin endpoint; project reader on a write; non-admin managing shares/team members) |
| 404 | `not_found` | Memory/project/team/route not found; **also unauthorized access to a private project** (no existence leak) |
| 405 | `method_not_allowed` | Wrong HTTP method |
| 409 | `conflict` | Duplicate user, project or team; **`version_conflict`** when `expected_revision` does not match |
| 413 | `payload_too_large` / `storage_quota_exceeded` | Request body > 2 MB / storage quota exceeded |
| 415 | `unsupported_media_type` | Request body is not `Content-Type: application/json` |
| 422 | `invalid_json` | Malformed / structurally invalid JSON body |
| 429 | `rate_limited` / `recall_quota_exceeded` | Rate limit (with `Retry-After`) or monthly recall quota exceeded |
| 500 | `internal_error` | Internal error (details are logged server-side, not returned) |

Errors no longer turn into `200` with empty/zero results.

## Recall Request Fields

`POST /v1/recall` accepts:

| Field | Default | Notes |
|-------|---------|-------|
| `query` | "" | Optional; deterministic lexical overlap subscore only |
| `top_k` | 10 | 1..=100 |
| `within_days` / `narrative_span_days` | 30 | 0 = unlimited; max 36500 |
| `min_energy` | 0.0 | Effective-energy filter (`effective_energy > min_energy`); expands the 道 high-energy lane when 道 is active; 0..=1 |
| `containers` (via `context_space.containers`) | [] | Spatial filters (sibling expansion applies) |
| `context_time` | derived | Explicit anchor `TimeStamp` object, e.g. `{"absolute_ns":1701648000000000000,"era":"ctx","relative":[],"cycle":null,"subjective":null,"precision":"context"}`; overrides narrative-derived anchor |
| `context_space` | `{}` | Optional `SpatialCoord` (`containers`, `topology`, ...) |
| `dimensions` | all | Subset of `天`/`地`/`道`/`人`/`物`; fixed weights, subset does not downgrade others; unknown values are rejected with 400 |
| `order` | `chronological` | `chronological` (or `asc`) / `recent_first` (or `recent`/`desc`) |
| `include_superseded` | false | Include superseded targets and supersession records (constraint recall returns superseded constraint targets only) |
| `body_state` | none | Optional `BodyState` object |

**Wall-clock-only stores:** HTTP `text` ingest defaults to wall-clock precision. If a project store contains only wall-clock memories, the anchor falls back to wall-clock **now**, so the default `within_days`/`narrative_span_days=30` returns only memories within ±30 days of now. Retrieve older records with `narrative_span_days`/`within_days: 0` (unlimited), a larger span, or an explicit `context_time` anchor. `GET /v1/recent` has no time window.

`POST /v1/recall/constraints`: `min_floor` (default 0.5, 0..=1), `top_k` (default 64, 1..=256), `include_superseded` (default false; returns superseded constraint targets, not supersession records). Response: `{ok, count, total, top_k, truncated, include_superseded, memories}` where each memory has `id, text, energy_floor, memory_type, containers, time_ns`.

`POST /v1/recall/sensory`: `senses` (required, 1..=64), `top_k` (default 10, 1..=100), `narrative_span_days` (default 30, 0 = unlimited, max 36500), `include_superseded` (default false). Response: `{ok, count, include_superseded, memories:[{id,text,senses,containers,memory_type,time_ns}]}`.

`POST /v1/recall/narrative`: `persons`, `locations`, `objects`, `narrative_span_days` (default 30, 0 = unlimited), `chapter_span` (default 0 = off, max 1000; uses `chapter_index` or `第N回` container; no effect if no anchor chapter can be derived), `top_k` (default 10, 1..=100), `dimensions`, `include_superseded` (default false). Response includes `{ok, count, chapter_span, include_superseded, memories, recall_paths, unknown_dimensions}`.

`GET /v1/recent`: `n` (default 10, 1..=100), `include_superseded` (`true`/`false`/`1`/`0`, default false). Response: `{ok, memories:[{id,time_ns,space,text,memory_type,energy_floor}], count, include_superseded}`.

### `/v1/recall` response

Unlike MCP's compact view, HTTP `/v1/recall` returns a `RecallWindow` whose `memories` are complete `Memory` records:

```json
{
  "memories": [
    {
      "id": "01ARZ...",
      "time": {"absolute_ns": 1701648000000000000, "era": "...", "precision": "...", ...},
      "space": {"containers": ["module:auth"], "topology": [], ...},
      "events": [{"time_offset_ns": 0, "what": "Fixed token rotation race condition", ...}],
      "bodies": [], "emotion": [], "potential": [],
      "potential_energy": 0.85, "energy_floor": 0.3,
      "memory_type": "narrative", "chapter_index": "", "senses": []
    }
  ],
  "time_range": null,
  "space_scope": ["module:auth"],
  "field_density": 0.0,
  "emergent_associations": [],
  "recall_paths": ["anchor: ... (narrative) ..."],
  "scoring_breakdown": [{"memory_id": "...", "total_score": 3.42, "narrative_proximity": 3.0, "container_overlap": 0.4, "energy_score": 0.02, "body_emotion_bonus": 0.0, "text_match_score": 0.0, "why": "..."}],
  "unknown_dimensions": [],
  "anchor_ns": 1701648000000000000,
  "anchor_source": "叙事锚点·容器匹配"
}
```

## Examples

Store a memory from text (HTTP `text` ingest defaults to wall-clock precision, so it does not pull the narrative anchor):

```bash
curl -X POST http://127.0.0.1:8765/v1/memories \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d '{"text": "Key event description"}'
# → {"ok":true,"memory_id":"01ARZ...","error":null}
```

Store a full `Memory` object (advanced; requires the complete `Memory` structure, including `id`, `time`, `space`, `events`, `bodies`, `emotion`, `potential`, `potential_energy`, `energy_floor`; `memory_type` may be `"constraint"` or `"narrative"`, never `"supersession"`):

```bash
curl -X POST http://127.0.0.1:8765/v1/memories \
  -H "x-api-token: YOUR_TOKEN" \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d @memory.json
```

> Tip: to create a constraint over HTTP without hand-building a full `Memory`, authorize a user, use the MCP `taodb_memorize(memory_type="constraint")` path against the same project store, or export→edit→import JSONL. `taodb export`/`import` operate on full records, so they are the easiest way to inspect the exact shape.

Recall:

```bash
curl -X POST http://127.0.0.1:8765/v1/recall \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d '{"query": "authentication", "top_k": 10, "within_days": 30, "min_energy": 0.3, "order": "chronological"}'
```

Narrative recall with chapter filter:

```json
{
  "persons": ["桑安歌"],
  "locations": ["场景:邯郸酒肆"],
  "narrative_span_days": 30,
  "chapter_span": 5,
  "top_k": 10,
  "include_superseded": false
}
```

Supersede and view history:

```bash
curl -X POST http://127.0.0.1:8765/v1/memories/01ARZ.../supersede \
  -H "x-api-token: YOUR_TOKEN" -H "x-project-id: myproject" \
  -H "Content-Type: application/json" -d '{"reason": "Replaced by atomic swap"}'
# → {"ok":true,...,"energy_floor":0.3}

curl -X POST http://127.0.0.1:8765/v1/recall \
  -H "x-api-token: YOUR_TOKEN" -H "x-project-id: myproject" \
  -H "Content-Type: application/json" -d '{"include_superseded": true}'
```

## Quotas and Rate Limits

Limits are enforced per user/token and return JSON errors with the status codes above:

- **Monthly recall limit** (default 1000/user/month; 0 = unlimited): recall-class endpoints (`/v1/recall`, `/v1/recall/constraints`, `/v1/recall/sensory`, `/v1/recall/narrative`, `/v2/recall`, `/v2/brief`) count against it and return **429 `recall_quota_exceeded`** when exceeded. Usage accounting is in-process per UTC month.
- **Storage quota** (default 100 MB/user; 0 = unlimited): ingest checks the project store size plus the incoming record and returns **413 `storage_quota_exceeded`**.
- **Rate limit** (default 600 requests/minute/token; 0 disables): returns **429 `rate_limited`** with `Retry-After`.
- Request bodies are capped at 2 MB; list/range parameters are bounded; out-of-range values return 400.

License **seats/teams** limits (v2.1.0) are separate from these per-user quotas: exceeding a license limit returns **402 `license_limit_exceeded`**, not 429/413.

Quota fields live in the user config (`monthly_recall_limit`, `storage_quota_mb`). See [SECURITY.md](../../SECURITY.md) for scope and limitations, [Migrating to v2.0](migration-v2.md) for backups, and [Design Philosophy](philosophy.md) for why HTTP is the commercial/team channel while MCP stays the personal entry point.

---

Back to [MCP Tools Reference](api-reference.md) · [B-lite Architecture and Boundaries](b-lite.md) · [Pricing & Licensing](pricing.md)
