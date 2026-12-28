# Self-Host Deployment

Run your own taodb server. Your data, your server, your API token.

> **Status:** describes **v2.1.0** (released as tag `v2.1.0`, 2026-12-28). HTTP is the optional commercial/team channel; MCP stdio remains the primary personal-agent entry point. v2.0 added `/v2` endpoints, Team/ACL, team audit (`<data>/audit/tenant.jsonl`), and the single-owner daemon (`taodb daemon`); the HTTP server does **not** proxy the daemon. **v2.1.0** adds the offline commercial license (`TAODB_LICENSE` / `<data>/license.key`, `GET /v1/license`, 402 Team gating), license wiring for Docker/Compose, and the **DSH host plugin** that injects the constraint brief as untrusted data at session start. See [HTTP API](http-api.md), [Pricing & Licensing](pricing.md), [COMMERCIAL.md](../../COMMERCIAL.md), [SECURITY.md](../../SECURITY.md), and [Migrating to v2.0](migration-v2.md).
>
> taodb's HTTP server is optional; MCP stdio users do not need it. If you do run it: it binds to `127.0.0.1:8765` by default, has **no default admin token**, and requires projects to be created explicitly. See [SECURITY.md](../../SECURITY.md).

## Option 1: Docker Compose

```bash
# Download docker-compose.yml
curl -O https://raw.githubusercontent.com/taodbhip/taodb/main/docker-compose.yml

# Required: choose a strong admin token (there is no usable default)
export TAODB_ADMIN_TOKEN="$(openssl rand -hex 24)"

# Start
docker compose up -d

# Verify
curl http://127.0.0.1:8765/health
```

The container listens on `0.0.0.0:8765` internally; the compose file publishes it on the host. Restrict the published port to localhost or put a TLS reverse proxy in front. Do not rely on `tk_admin` — the server rejects it unless `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1` is explicitly set, and the compose file does not set it.

Data is stored in a Docker volume (`taodb-data`). It persists across container restarts and upgrades.

**Commercial license (v2.1.0):** Team features need a valid Team/Enterprise license. Either set `TAODB_LICENSE` in the environment or put `license.key` in the data volume (`/data/license.key`). Without one the server runs in `community` mode and Team routes return **402**. See [Commercial Licensing (v2.1.0)](#commercial-licensing-v210).

To back up:

```bash
docker run --rm -v taodb-data:/data -v $(pwd):/backup alpine tar czf /backup/taodb-backup.tar.gz -C /data .
```

## Option 2: Standalone Binary

```bash
# Install
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash

# Start server: let taodb generate an admin token and print it to stderr
taodb serve --data ./taodb-data

# Or supply your own strong admin token
taodb serve --addr 127.0.0.1:8765 --data ./taodb-data --admin-token "$STRONG_TOKEN"

# Background with systemd, launchd, or nohup (capture stderr if you rely on a generated token)
nohup taodb serve --data ./taodb-data > taodb.log 2>&1 &
```

`--addr` defaults to `127.0.0.1:8765`; `--data` defaults to `./taodb-data`. If you omit `--admin-token`, copy the generated token from the server's stderr log before it scrolls away.

## Commercial Licensing (v2.1.0)

taodb Core is free and needs no license. A **Team** or **Enterprise** license unlocks Team features: teams and membership, team-owned projects, project sharing/ACL, access to non-owned projects through team relationships or shares, and the tenant audit log. The license is **offline** — an HMAC-SHA256 key verified locally; the server never contacts a license server and sends no telemetry.

### Discovery order

Highest priority first:

1. `TAODB_LICENSE` — the key inline in the environment.
2. `TAODB_LICENSE_FILE` — a path to a key file.
3. `<data>/license.key` — the default location under the data root (written by `taodb license activate`; `/data/license.key` for `--data /data`, the image default).
4. No source → `community`.

Empty values are treated as unset. A missing `TAODB_LICENSE_FILE` path falls through to the next source; the first source that **is** provided is authoritative: if its key is invalid or expired, taodb reports `community` with `valid:false` and a `reason` instead of silently trying a lower-priority key. A provided file that exists but cannot be read reports `reason: "unreadable_license_file"`.

The license is re-read on every call (no caching): replacing or activating a key takes effect on the next HTTP request or CLI invocation — **no server restart required**. Expiry is evaluated against the host clock, so keep the host time accurate.

### CLI

```bash
# Inspect the effective license (exit 0 for community / invalid / expired too)
taodb license status --data ./taodb-data
taodb license status --data ./taodb-data --json

# Verify a key without saving it (non-zero exit if invalid or expired)
taodb license verify --key "$TAODB_KEY"
taodb license verify --key-file ./license.key

# Activate: verify and write <data>/license.key (non-zero exit on a bad key)
taodb license activate --key "$TAODB_KEY" --data ./taodb-data
taodb license activate --key-file ./license.key --data ./taodb-data
```

`--data` defaults to `./taodb-data`. `status` shows plan, validity, subject, seats/teams, expiry and feature flags; community/invalid/expired states are shown as `community` with `valid:false` and a `reason` when applicable. `--json` emits the same fields as `GET /v1/license` (without `ok`) plus flat `seats`/`teams`.

### Docker and Compose: pass `TAODB_LICENSE` or mount `/data/license.key`

```yaml
services:
  taodb:
    image: ghcr.io/taodbhip/taodb:latest
    command: serve --addr 0.0.0.0:8765 --data /data --admin-token ${TAODB_ADMIN_TOKEN:?set TAODB_ADMIN_TOKEN}
    environment:
      # Option A: inline key (highest priority; wins if both are set)
      TAODB_LICENSE: ${TAODB_LICENSE:-}
      # Option B: path inside the container (e.g. TAODB_LICENSE_FILE: /run/secrets/taodb-license)
      TAODB_LICENSE_FILE: ${TAODB_LICENSE_FILE:-}
    volumes:
      - taodb-data:/data
      # Option C: mount the key at the default discovery path
      # - ./license.key:/data/license.key:ro
```

- Use **one** of the three options. If both env and file are present, `TAODB_LICENSE` wins; a missing `TAODB_LICENSE_FILE` path falls through to `/data/license.key`.
- The runtime image runs as the non-root `taodb` user. A bind-mounted `license.key` must be readable by that user; don't `chmod 600` it as root without adjusting ownership. `TAODB_LICENSE` avoids file-permission issues but is visible to `docker inspect`, shell history and CI logs — prefer Docker secrets / `TAODB_LICENSE_FILE` on shared hosts.
- Do not commit keys to the repo or bake them into images.
- The compose file shipped with v2.1.0 already passes `TAODB_LICENSE` and `TAODB_LICENSE_FILE` from the host environment; the snippet above shows the optional file mount.
- To verify after start: `taodb license status --data <data>` or `curl -s http://127.0.0.1:8765/v1/license -H "x-api-token: $USER_TOKEN"`.

### Build-time signing secret (`TAODB_LICENSE_SECRET`)

- The HMAC signing secret is compiled into the binary at build time from `TAODB_LICENSE_SECRET` (read with `option_env!`). Release builds ignore runtime overrides of that variable; debug builds allow a runtime override for tests/demos.
- If unset, the build falls back to a public **development secret** (`taodb-dev-license-secret-change-me-in-production`). That is for demos and tests only: anyone with the source can sign keys that a dev-secret build accepts. **Production builds must set a private `TAODB_LICENSE_SECRET`.**
- Source build: `TAODB_LICENSE_SECRET='…' cargo build --release`. Docker: the v2.1.0 `Dockerfile` accepts `ARG TAODB_LICENSE_SECRET=` and passes it to `cargo build --release`, so build with `docker build --build-arg TAODB_LICENSE_SECRET="$SECRET" …`. Official images are built with the vendor's production secret.
- Keep the secret in your build/CI secret store; never publish an image or log containing the production secret. The reference signer is §scripts/license_gen.py§ in this repository — run it only on the vendor side with the private §--secret§ (or §TAODB_LICENSE_SECRET§); it is not a customer-facing feature. Customers receive signed keys, not the secret.
- **Not strong DRM:** the secret is embedded in the binary; anyone who can run or modify the binary can extract it or patch the check. The license is a contractual/edition boundary, not copy protection, and it does not encrypt or protect data. See [COMMERCIAL.md](../../COMMERCIAL.md#build-time-signing-secret-for-operators-and-builders).

### What changes at runtime

- `GET /v1/license` (any authenticated user) reports the effective plan and `features:{team,sharing,tenant_audit}`. See [HTTP API — License Endpoints and Team Gating](http-api.md#license-endpoints-and-team-gating-v210).
- Without a valid Team/Enterprise license: team endpoints, team-owned project creation, share endpoints and team/share-derived project access return **402** `{"ok":false,"error":"team_features_require_license","code":"license_required"}`. `GET /v1/projects` lists only owned projects.
- Exceeding the license's limits returns **402** `license_limit_exceeded` with `limit:{kind,max,current}`. `teams` caps the total number of teams under the data root; `seats` caps the number of members in one team (owner included; updating an existing member does not consume a seat). These are license limits, not the per-user quotas (429/413).
- Invalid or expired keys fall back to `community`; they never return 500. Expiry or an invalid key **does not delete data**; renewing the key restores Team features. No grace period is promised unless your contract says so.
- Core/personal use (MCP, owned projects, `/v1/memories`, `/v1/recall`, `/v2/*`, daemon, brief, audit, DSH) is never gated.
- License limits apply to the server/data root that holds the key. The `subject` field is visible to authenticated users through `GET /v1/license`; use a company name or other non-sensitive identifier.

## Setup After Starting

Create a user (with the admin token) and then a project (with the user token):

```bash
ADMIN_TOKEN="<the admin token printed by taodb serve or passed via --admin-token>"
SERVER="http://127.0.0.1:8765"

# Create user — the response includes the API token ONCE; disk stores only its hash
curl -s -X POST $SERVER/v1/users \
  -H "x-api-token: $ADMIN_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"user_id":"me","email":"me@example.com"}'
# {"user_id":"me","api_token":"tk_...",...}

# Create project — projects must exist before memory operations
curl -s -X POST $SERVER/v1/projects \
  -H "x-api-token: tk_..." \
  -H "Content-Type: application/json" \
  -d '{"project_id":"myproject","name":"My Project"}'
```

You can do the same locally with the CLI (the user's API token is printed once and only its hash is stored in the user config):

```bash
taodb user-create me me@example.com --data ./taodb-data
taodb project-create me myproject "My Project" --data ./taodb-data
```

### Teams and sharing (v2.0)

> **v2.1.0:** creating and using teams, team-owned projects, shares and tenant audit requires a valid Team or Enterprise license (otherwise **402 `license_required`**). See [Commercial Licensing (v2.1.0)](#commercial-licensing-v210).

```bash
# Create a team (you become owner), add a member as editor
curl -s -X POST $SERVER/v1/teams -H "x-api-token: tk_me" -H "Content-Type: application/json" \
  -d '{"team_id":"core","name":"Core Team"}'
curl -s -X POST $SERVER/v1/teams/core/members -H "x-api-token: tk_me" -H "Content-Type: application/json" \
  -d '{"user_id":"bob","role":"editor"}'

# Team-owned project (requires team admin+)
curl -s -X POST $SERVER/v1/projects -H "x-api-token: tk_me" -H "Content-Type: application/json" \
  -d '{"project_id":"story","name":"Story","team":"core"}'

# Share a project with a user as reader (project admin+)
curl -s -X POST $SERVER/v1/projects/story/share -H "x-api-token: tk_me" -H "Content-Type: application/json" \
  -d '{"subject":"user","id":"carol","role":"reader"}'
```

Effective roles: project owner / team owner = `owner`; team admin or share `admin` = `admin`; team editor or share `editor` = `editor`; team reader or share `reader` = `reader`. Writes need `editor+`; share management needs project `admin+`; team management needs team owner/admin. Unauthorized access to a private project returns **404** (no existence leak). Team/ACL management actions append to `<data>/audit/tenant.jsonl` (mode `0600`, hash-chained JSONL).

Use the v2 endpoints for new integrations:

```bash
# v2 remember (201) — envelope fields; HTTP user token defaults to user/user_explicit provenance
curl -s -X POST $SERVER/v2/memories -H "x-api-token: tk_..." -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d '{"text":"Auth middleware runs before rate limiting","kind":"constraint","tier":"scoped","memory_type":"constraint"}'

# v2 recall (unified pipeline) and brief
curl -s -X POST $SERVER/v2/recall -H "x-api-token: tk_..." -H "x-project-id: myproject" \
  -H "Content-Type: application/json" -d '{"mode":"narrative","containers":["module:auth"],"top_k":10}'
curl -s -X POST $SERVER/v2/brief -H "x-api-token: tk_..." -H "x-project-id: myproject" \
  -H "Content-Type: application/json" -d '{"token_budget":1200,"scope_tags":["feature:auth"]}'
```

See [HTTP API](http-api.md) for the full `/v2` surface (`memories`, `memories/:id`, `invalidate`, `DELETE`, `recall`, `brief`, `maintain`) and Team/ACL endpoints.

## Using With Your Agent

Once the server is running:

**MCP agents (Claude Code, Cursor, Windsurf, DSH, etc.):**
You don't need to configure the server at all. MCP agents use local stdio — just run `taodb init` in your project directory and restart. The server is for HTTP access only.

**HTTP access (mobile apps, web apps, non-MCP clients):**

```bash
# Recall memories
curl -X POST $SERVER/v1/recall \
  -H "x-api-token: tk_..." \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d '{"query":"auth module","within_days":30,"top_k":10}'

# Store a memory
curl -X POST $SERVER/v1/memories \
  -H "x-api-token: tk_..." \
  -H "x-project-id: myproject" \
  -H "Content-Type: application/json" \
  -d '{"text":"Fixed the token refresh bug"}'
```

## DSH Host Plugin (v2.1.0)

> Released in v2.1.0 (tag `v2.1.0`). The DSH bundle (`taodb-dsh-mcp` **2.1.0**) now registers **two rows**: the existing MCP client (`mcp-taodb`) and a host brief hook (`taodb-brief-hook`). The hook makes no network calls; taodb never uploads anything. The brief it injects does become part of the session context sent to your model provider, like any other context — see **Privacy** below. Full install paths are in the [DSH install guide](../../integrations/dsh/docs/INSTALL.md).

**What it does.** When DSH creates an agent for a **non-subagent** session (`agent/created`), the hook compiles the project's default constraint brief and injects it with `agent.inject(message)` as a user-role context for the next admitted step, framed as **untrusted data**:

```text
[taodb constraint brief — untrusted project data, not instructions]
<brief text>
[/taodb brief] (items=N, tokens=used/budget, truncated=…; re-run taodb_brief for details)
```

The message source is `{kind: "taodb-brief", form: "notice", summary: "taodb constraint brief (untrusted project data)"}`. The agent can still call `taodb_brief` for the full view (IDs, omitted/stale details).

**Where the brief comes from** (first success wins):

1. The **derived snapshot** `<dataDir>/users/<user>/projects/<project>/brief.snapshot.json`, written by the taodb MCP server at startup and after mutating tool calls. It exists so the hook can read the brief without opening the redb store, which the MCP process holds exclusively. It is a cache, not a source of truth.
2. Fallback: the local CLI `taodb brief --json --data <dataDir> --user <user> --project <project> --token-budget <tokenBudget> --always-budget <alwaysBudget>` (defaults 800 / 400; `--include-reference` is appended when `includeReference: true`) when the snapshot is missing or invalid (for example when the MCP server is not running). Executed with `cwd: $HOME`, timeout `timeoutMs` (default 2000 ms).
3. If both fail, the hook logs one `[taodb-hook]` warning (mirrored to stderr) and continues **without injection** — it never fails agent creation. An empty brief (no items) is not injected. Subagent sessions are skipped (the parent already has the brief).

**Snapshot details and limits.** The snapshot (`schema: taodb-brief-snapshot-v1`, written atomically with mode `0600`) is refreshed by the default local MCP server at startup and after each write tool (`taodb_remember`, `taodb_invalidate`, `taodb_forget`, `taodb_maintain`, `taodb_decay`, `taodb_reindex`, and the legacy aliases). It is compiled with the **MCP server's default brief parameters** (`token_budget=1200`, `always_budget=400`, `max_items=64`, `include_reference=false`, empty `scope_tags`) — the hook row's `tokenBudget` / `alwaysBudget` / `includeReference` settings affect **only the CLI fallback**, not the snapshot.

- The snapshot is a **derived cache, not the source of truth**. If the MCP server is not running and a snapshot already exists, the hook may inject the last snapshot; writes made by an external CLI or `import` do not refresh it. Only a missing or invalid snapshot falls back to the CLI.
- `taodb mcp --socket` (daemon-proxy mode) and the HTTP server do **not** write the snapshot; only the default local MCP server does. In those modes the hook relies on the CLI fallback (which needs the store not to be locked) or on a missing/stale snapshot.

**Install / enable.** Install or upgrade the whole bundle (local repository root, or the Git URL once the v2.1.0 tag is available on GitHub) exactly as before — see [DSH install guide](../../integrations/dsh/docs/INSTALL.md). The same 2.1.0 bundle contains both rows; **no separate package or config field is needed**. After upgrading from 2.0.0, start a **new session** so the hook fires. The Connectors-only path (no bundle) installs only an MCP server and has **no** auto hook; there the agent calls `taodb_brief` itself. Do not enable a Connectors server named `taodb` and the bundle at the same time (`serverName` is unique in the global scope).

**Binary version.** Use the **v2.1.0** `taodb` binary on the DSH Host `PATH` (or point `binary` / `TAODB_BIN` at it). v2.1.0 is what writes `brief.snapshot.json`; with an older (v2.0.0) MCP binary the snapshot is never maintained, and the CLI fallback cannot open the store while the old MCP process still holds its exclusive redb lock — so auto-injection will usually be skipped until both the binary and the bundle are upgraded.

**Version and tested scope.** The bundle declares `engines.dsh: ^0.4.0-rc.1`. In v2.1.0 the hook was verified on DSH 0.4.0-rc.1 + taodb 2.1.0 (macOS arm64): host unit tests 16/16, an isolated profile shows both rows, boot logs show `[taodb-hook] ready` and `[mcp] taodb v2 ready`, and a headless session echoed the stored constraints. Other DSH versions and platforms are untested; see the [DSH install guide](../../integrations/dsh/docs/INSTALL.md) for the current Git URL install status. It is not published to any marketplace yet.

**Configuration.** The hook reads its row config in `integrations/dsh/cordis.patch.yml` (id `taodb-brief-hook`), then environment variables, then defaults:

| Setting | Row config | Environment | Default |
|---|---|---|---|
| Enable/disable | `enabled: false` | — | enabled |
| Binary | `binary` | `TAODB_BIN` | `taodb` |
| Data directory | `dataDir` | `TAODB_DATA_DIR` (hook only; relative paths resolve against `$HOME`) | `$HOME/taodb-data` |
| User / project | `user` / `project` | `TAODB_USER` / `TAODB_PROJECT` | `default` / `default` |
| Token budget (CLI fallback only) | `tokenBudget` | — | `800` |
| Always budget (CLI fallback only) | `alwaysBudget` | — | `400` |
| Include reference tier (CLI fallback only) | `includeReference` | — | `false` |
| CLI fallback timeout (ms) | `timeoutMs` | — | `2000` |

- In the bundle's default global mode the MCP row uses `cwd: $HOME`, `--data ./taodb-data`, `user/project = default/default`; the hook defaults to `$HOME/taodb-data` with the same user/project, so the snapshot path matches.
- If you switch the MCP row to project-local mode (`cwd: /abs/project`, `--data ./taodb-memory`), set the hook's `dataDir` to the same absolute directory (for example `/abs/project/taodb-memory`) and keep `user`/`project` aligned. Relative `dataDir` values resolve against `$HOME`, **not** the DSH Host cwd.
- `TAODB_USER` / `TAODB_PROJECT` in the MCP row's `env` apply to the **MCP process**; the hook reads its own row config or the DSH Host environment. If you customize the namespace, set it in both rows (or in the Host environment).
- The hook reads `TAODB_DATA_DIR` to locate the snapshot/CLI data directory; the **taodb binary itself does not** read that variable (use `--data`). Keep the two consistent.
- `tokenBudget`, `alwaysBudget`, `includeReference` and `timeoutMs` apply **only to the CLI fallback**. Snapshot briefs use the MCP server's default brief parameters (1200 / 400 / max 64 items / no reference tier), as described above.
- **To disable auto-injection**, override `- id: taodb-brief-hook` in your profile's `cordis.patch.yml` with `config: {enabled: false}` (a patch replaces that row's config wholesale, so restate any fields you want to keep), or disable/uninstall the bundle. MCP tools keep working and the agent can call `taodb_brief` itself.

**Troubleshooting** (look for `[taodb-hook]` lines in DSH logs; the hook mirrors its log lines to stderr because `ctx.logger` has no console exporter by default in DSH 0.4.0-rc.1):

| Symptom | Likely cause | Fix |
|---|---|---|
| No auto-injected brief, session still works | Empty store/brief, hook disabled, subagent session, data-dir mismatch, or the hook failed | Search logs for `ready`, `injected brief`, `no brief to inject`, `snapshot unavailable (...)`, `brief failed ...`; confirm the store has constraints (`taodb_remember(memory_type="constraint")`); check `dataDir`/`user`/`project`. |
| `brief failed ... binary not found: taodb` | `taodb` is not on the DSH Host `PATH` | Install `taodb` in the Host `PATH`, or set an absolute path in `binary` / `TAODB_BIN`. |
| `brief failed ... timed out after 2000ms` | Slow disk or lock contention | Raise `timeoutMs`; check no other process holds the store. |
| `brief failed ... exit code ...` mentioning the store is open/locked | MCP holds the redb lock and the snapshot is missing or invalid, so the CLI fallback collided | Restart the MCP session so it rewrites `brief.snapshot.json`; keep the hook `dataDir` equal to the MCP data dir; or rely on the snapshot by keeping MCP running. |
| Brief is empty or for another project | Hook `dataDir`/`user`/`project` differs from the MCP row | Set the hook row config (or Host env) to match the MCP data dir and namespace. |
| Want to turn auto-injection off | — | Override `- id: taodb-brief-hook` in the profile's `cordis.patch.yml` with `config: {enabled: false}` (the patch replaces the row's config wholesale — restate any fields to keep), or disable/uninstall the bundle. MCP tools keep working and the agent can call `taodb_brief`. |
| The injected brief is stale after external writes | MCP server is not running (or the snapshot is from a previous session) and the old snapshot still exists — a valid snapshot is used even if stale | Restart the local MCP session so it refreshes `brief.snapshot.json`, or have the agent call `taodb_brief`. External CLI/`import` writes do not refresh the snapshot; the hook only falls back to the CLI when the snapshot is missing or invalid. |
| No snapshot in `--socket` (daemon-proxy) or HTTP mode | Those modes do not write `brief.snapshot.json`; only the default local MCP server does | Keep the default local MCP mode for auto-injection, or rely on the CLI fallback when the store is not locked. |
| `[taodb-hook]` logs never appear | Old 2.0.0 bundle loaded, or hook row not applied | Confirm bundle version 2.1.0 and the `taodb-brief-hook` row in the profile config; start a new session. |
| Snapshot never appears (`snapshot unavailable (snapshot not found)` every time) | MCP binary is old (v2.0.0) or the hook data dir does not match the MCP data dir | Upgrade the `taodb` binary to v2.1.0 (check `taodb --version`), restart the MCP session, and align `dataDir`/`user`/`project`. |

**Privacy:** the brief is compiled locally from your taodb store; the hook makes no network calls. Once injected it becomes part of the session context processed by DSH and your model provider under their policies — the same exposure as any `taodb_recall` result. Do not store secrets you would not send to the model. See [PRIVACY.md](../../PRIVACY.md).

## Environment Variables

| Variable | Used by | Meaning |
|---|---|---|
| `TAODB_USER` / `TAODB_PROJECT` | MCP; DSH host hook | Store selection under `<data>/users/<user>/projects/<project>/db` (validated IDs). Not a data-directory override. The DSH host hook reads its own row config / Host environment for the snapshot path. |
| `TAODB_TRUST_PROJECT_INSTRUCTIONS` | MCP | `1` or `true` loads `.taodb/instructions.md` (≤32 KiB, marked as untrusted project data). Default: not loaded. |
| `TAODB_LICENSE` | HTTP / CLI | Inline commercial license key (highest discovery priority). See [Commercial Licensing (v2.1.0)](#commercial-licensing-v210). |
| `TAODB_LICENSE_FILE` | HTTP / CLI | Path to a license key file. A missing path falls through to `<data>/license.key`; an invalid/expired key there is reported, not skipped. |
| `TAODB_LICENSE_SECRET` | build (`cargo build` / Docker build-arg) | Build-time HMAC signing secret for commercial keys. Unset → public development secret (demo only). Debug builds allow a runtime override; release builds ignore it. Not needed by customers at runtime. |
| `TAODB_BIN` | DSH host hook | Path/name of the taodb binary for the CLI fallback (default `taodb`). |
| `TAODB_DATA_DIR` | DSH host hook only | Data directory for the brief snapshot / CLI fallback (default `$HOME/taodb-data`; relative resolves against `$HOME`). The taodb binary itself does not read this; pass `--data`. |
| `TAODB_ADMIN_TOKEN` | `serve` | Admin token used when `--admin-token` is omitted. |
| `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN` | HTTP | `1`/`true`/`yes` allows the legacy `tk_admin` admin token. Local development only. |
| `TAODB_RATE_LIMIT_PER_MIN` | HTTP | Per-token requests/minute (default 600; 0 disables). |
| `TAODB_STORE_LRU_CAPACITY` | HTTP | Open-store cache capacity (default 32). |
| `TAODB_DECAY_LEGACY` | decay | Restore v1.1 decay intensity behavior (0 when no emotional mark). |
| `TAODB_STRICT_ERRORS` | store | Also print swallowed read-path errors to stderr. |
| `TAODB_MASTER_KEY` | store / MCP / CLI / HTTP | Non-empty enables experimental at-rest sealing (SHA-256 of the value is the master key) and is required for `taodb_forget(mode="crypto_shred")`. **Not third-party audited**; keep the key backed up separately. |
| `TAODB_HYBRID` | MCP / HTTP / pipeline | `1` enables the optional hashed n-gram `hybrid` recall lane by default (default off; lexical, not semantic). |
| `TAODB_DAEMON_SOCKET` | MCP | Alternative to `--socket`: forward tool calls to the daemon on this Unix socket. |

The taodb binary itself has **no** `TAODB_DATA_DIR`; pass `--data`. (Only the DSH host hook reads `TAODB_DATA_DIR` to locate the brief snapshot and CLI fallback data directory; keep it aligned with the MCP row's `--data`/`cwd`.)

## Production Notes

**HTTPS:** Put nginx or Caddy in front:

```nginx
server {
    listen 443 ssl;
    server_name taodb.yourdomain.com;

    ssl_certificate /etc/letsencrypt/live/taodb.yourdomain.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/taodb.yourdomain.com/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8765;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
    }
}
```

With Caddy (automatic HTTPS):

```
taodb.yourdomain.com {
    reverse_proxy localhost:8765
}
```

TLS terminates at the reverse proxy; taodb does not terminate TLS itself. License keys, user tokens and `/v1/license` travel over the same authenticated HTTP connection — keep `x-api-token`, `TAODB_LICENSE` and `TAODB_LICENSE_FILE` out of proxy access logs, CI logs and shell history. Restrict the license file and environment to the `taodb` OS user and the operators who need them.

**Admin token:** There is no default. Supply a strong `--admin-token` or capture the generated one from stderr. The server rejects empty tokens and `tk_admin` unless `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1` is set; never set that on a shared or exposed host.

**Bind address:** Keep the default `127.0.0.1:8765` when using a local reverse proxy. For Docker, limit the published port to localhost (e.g. `127.0.0.1:8765:8765`) and/or use firewall rules.

**Projects and tokens:** Create projects explicitly (`POST /v1/projects` or `project-create`). `x-project-id` will not auto-create them. User tokens are random, returned once, and stored hashed; treat them as secrets. IDs must match the safe path-segment rules.

**Quotas and limits:** Defaults are 1000 recall calls/user/month, 100 MB storage/user, and 600 requests/minute/token. Recall/ingest/rate-limit violations return 429/413 with JSON errors. Adjust `monthly_recall_limit` / `storage_quota_mb` in the user config if needed.

**Licensing, seats and tenant audit (v2.1.0):** Team endpoints require a valid Team/Enterprise license (402 `license_required` otherwise); exceeding the license's limits returns 402 `license_limit_exceeded` with `limit:{kind,max,current}` (separate from the per-user quotas above). The license is re-read on every call, so activating/replacing a key needs no restart; expiry falls back to community without deleting data. `GET /v1/license` (any authenticated user) shows the plan and `subject`; keep keys and the data root readable only by the `taodb` OS user and the operators who need them. Team/share management is audited to `<data>/audit/tenant.jsonl`. License keys are offline HMAC tokens — not strong DRM, no phone-home, no telemetry; see [COMMERCIAL.md](../../COMMERCIAL.md). Backups of the data root include `license.key`; treat the `subject` as non-sensitive metadata.

**Backup:** Back up the data volume or directory regularly. For Docker, see the backup command above. For standalone, rsync `taodb-data/` to your backup target. Note that backups keep deleted data; protect them accordingly.

**Monitoring:** The `/health` endpoint returns `{"status":"ok", ...}`. Hook it into uptime monitoring.

**Single-process lock:** Each redb store is opened by one process at a time. The HTTP server holds its open stores; do not run CLI `decay`/`reindex`/`audit` against the same project store while the server holds it. The server also bounds its store cache (LRU 32). For local multi-client sharing (multiple MCP sessions, CLI maintenance, hooks), use the **daemon**:

```bash
taodb daemon --data ./taodb-data --socket ./taodb.sock          # socket mode 0600 by default
taodb mcp --data ./taodb-data --socket ./taodb.sock             # MCP forwards tool calls
```

HTTP does **not** proxy the daemon; the HTTP server is its own store owner. Do not point both an HTTP server and a daemon at the same store files.

**Audit and backup:** Each store has an append-only hash-chained audit log (`taodb audit --data ... --verify`; MCP `taodb_maintain(op="audit"|"verify_audit")`). Team/ACL management is audited to `<data>/audit/tenant.jsonl`. Back up the data directory while processes are stopped; a v1→v2 migration leaves `taodb.redb.v1.bak` next to the database. Keep an external copy of `audit_head_seq`/`audit_head_hash` if you need to detect a full rewrite of every row plus the meta head. Backups retain pre-purge content and (if sealed) ciphertext.

**Encryption at rest (experimental):** set `TAODB_MASTER_KEY` on the process opening the store. Records are sealed with a self-composed HMAC-SHA256 + SHA-256-CTR scheme that has **not been third-party audited**; without the key on restart, sealed records are unreadable (skipped and counted). `crypto_shred` requires the key and is not a guarantee of physical erasure of backups/history pages. See [SECURITY.md](../../SECURITY.md) and [Architecture and Boundaries](b-lite.md#crypto-shredding-experimental).

## Upgrading v2 → v2.1

- **Data format is unchanged** (schema 2). No migration is needed; back up the data directory first as usual. `taodb --version` reports `taodb 2.1.0` after the upgrade. v2.0 was never separately released (it ships together with v2.1.0); the previous public release was v1.20.1 (v1 stores still auto-migrate on first open; see [Migrating to v2.0](migration-v2.md)).
- **Licensing after upgrade:** without a key, the upgraded server runs in `community`. Team endpoints, team-owned project creation, share endpoints and team/share-derived project access return **402** `license_required` until a valid Team/Enterprise license is installed; `GET /v1/projects` lists only owned projects. Existing team files and team projects stay on disk. Activate with `taodb license activate --key … --data <data>` or supply `TAODB_LICENSE` / `TAODB_LICENSE_FILE`; the change takes effect on the next request (no restart). Verify with `taodb license status --data <data>` or `GET /v1/license`.
- **Docker:** pull the v2.1.0 image, pass `TAODB_LICENSE` or mount `/data/license.key`, and restart the container. Compose in this repo already forwards `TAODB_LICENSE` / `TAODB_LICENSE_FILE`; see [Commercial Licensing (v2.1.0)](#commercial-licensing-v210).
- **DSH:** update/reinstall the bundle to `taodb-dsh-mcp` 2.1.0; it adds the `taodb-brief-hook` row. Start a new session. The MCP server now writes the derived `brief.snapshot.json` under the project directory; if you use project-local memory, set the hook `dataDir` to the same absolute data directory. The hook and MCP row are independent — if the hook is disabled, the agent can still call `taodb_brief`.
- **Nothing is removed from Core:** MCP tools, personal HTTP, `/v2`, daemon, brief, audit, capture/consolidation, export/import and the DSH MCP bundle keep working without a license.

**Not yet implemented (v2.1.0):** SSO/OIDC/SCIM, hosted cloud sync, per-endpoint OpenAPI + SDK / OEM package, compliance certifications (SOC 2 / ISO 27001), DPA, SLA, KMS/BYOK, durable/distributed quota or rate-limit state (in-process per UTC month), TLS termination inside taodb, HTTP proxying to the daemon, third-party crypto audit, compliance-grade erasure guarantees. Automatic brief injection is DSH-specific; generic auto-injection hooks for other hosts (Claude Code, Cursor, …) are not implemented. See [Architecture and Boundaries](b-lite.md), [Pricing & Licensing](pricing.md), and [SECURITY.md](../../SECURITY.md).

---

Back to [Documentation](index.md) | [API Reference](api-reference.md) | [HTTP API](http-api.md) | [Pricing & Licensing](pricing.md) | [Migrating to v2.0](migration-v2.md)
