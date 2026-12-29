# Commercial & Licensing

> **Status (v2.1.0, released 2026-12-28):** v2.1.0 is released on GitHub (tag `v2.1.0`; source only — crates.io/npm are not published yet). The previous public release was **v1.20.1**; v2.0 was never separately released. Prices are **proposals, not yet charged, and a signed contract prevails**. See [Pricing (English)](docs/en/pricing.md) / [定价（中文）](docs/zh/pricing.md), [Commercial License Terms (template)](TERMS.md), and [Privacy Statement](PRIVACY.md).

**中文摘要：** taodb 采用 open-core：**Core 永久 MIT**（本地 MCP、个人 HTTP、`/v2`、daemon、brief、审计、capture/consolidation 等全部保留），**Commercial Edition 只包含 Team/Enterprise 的团队功能与许可校验**（`src/team.rs`、`src/license.rs` 及 `src/api/mod.rs`、`src/tenant/mod.rs` 中 team/share/license 路径）。v2.1.0 新增：DSH 宿主插件（会话启动自动注入约束 brief，作为不可信数据）与离线商业许可（`taodb license ...`、`GET /v1/license`、402 门控）。建议价：Community 免费；Team **$99/workspace/月** 或 **$12/seat/月**（年付 $990/年 或 $120/seat/年，约省 2 个月）；Enterprise **$10k+/年** 定制；OEM/嵌入 $10k+/年另议。**尚未开始收费**，价格待验证、以合同为准。企业当前可买的是**商业许可 + 私有化部署协助 + 支持/路线图协商（合同待定义）**；SSO/OIDC/SCIM、托管云同步、OpenAPI/SDK/OEM 成品、SOC 2/ISO、DPA、SLA 等**尚未实现/未提供**，只写进 Roadmap。许可为离线 HMAC 校验，**不是强 DRM**。详见 [定价（中文）](docs/zh/pricing.md)。

## Why teams choose taodb

- **Shared memory, not shared guesswork.** One taodb deployment, team-owned projects, per-project sharing with reader / editor / admin / owner roles — every teammate's agent works from the same evidence.
- **Audit without a separate stack.** Team and sharing changes land in `<data>/audit/tenant.jsonl`; every memory mutation sits in the hash-chained audit log. No extra logging system to run.
- **Deploy anywhere, own your data.** A binary or Docker. Offline license keys: no phone-home, no telemetry, no vendor lock-in. If you stop paying, the Core keeps working and your data stays on disk.
- **What the license never gates:** MCP tools, your own projects, `/v2`, the daemon, brief, audit, export/import, migrations. Community is MIT and free forever.

## What taodb Is

taodb is local-first, evidence-first memory infrastructure for LLM agents. The default path is one Rust binary, one local redb database, MCP stdio (7 core tools), no API keys, no LLM calls, no embeddings, no network. An optional HTTP server adds a team channel: users, projects, teams, roles, sharing, tenant audit, quotas and rate limits. v2.1.0 adds two things on top of v2.0:

1. **DSH host integration.** A DeepSeek Harness host plugin starts the taodb constraint brief at session start and injects it into the session as **untrusted data** (bundle `taodb-dsh-mcp` 2.1.0; `integrations/dsh/host/index.js`). The brief is produced locally — from the derived brief snapshot the taodb MCP server maintains, or by running the local `taodb brief` CLI as a fallback; taodb makes no network calls to produce it. Once injected, the brief is part of the session context sent to your model provider like any other context (see [PRIVACY.md](PRIVACY.md)). See [Deploy: DSH host plugin](docs/en/deploy.md#dsh-host-plugin-v210) / [部署：DSH 宿主插件](docs/zh/deploy.md#dsh-宿主插件v210).
2. **Commercial licenses.** A free `community` plan keeps all Core functionality. Paid `team` and `enterprise` plans unlock Team features (teams, team-owned projects, sharing/ACL, tenant audit) through an offline signed license key with seat and team limits. Personal own projects, MCP, `/v2` and the daemon do **not** require a license — ever.

## Open-Core Boundary

taodb is open-core. The boundary is between the **Core** (MIT, free forever) and the **Commercial Edition** (commercial terms, [TERMS.md](TERMS.md)).

### Core — MIT, free forever

Everything not listed under *Commercial Edition* below is Core and remains under the repository's [MIT License](LICENSE), including:

- MCP stdio: 7 core tools (`taodb_remember`, `taodb_recall`, `taodb_get`, `taodb_brief`, `taodb_invalidate`, `taodb_forget`, `taodb_maintain`), legacy tool aliases, resources and prompts.
- Local storage and retrieval: redb, schema v2 JSON envelopes, four-part time and named timelines, containers/scope, constraints and tiers, deterministic token-budgeted brief, unified retrieval pipeline, optional hashed-ngram `hybrid` lane, decay.
- Lifecycle: forgetting ladder (`supersede`/`retract`/`archive`/`tombstone`/`purge` + experimental `crypto_shred`), append-only hash-chained audit, capture inbox, rollbackable derived consolidation.
- CLI, single-owner daemon over a Unix socket, export/import, v1→v2 migration, benchmarks, tests, documentation.
- Personal HTTP: `/v1` and `/v2` endpoints for a user's own projects, users/projects/tokens, quotas, rate limits, security defaults.
- DSH integration: the MCP bundle and (v2.1.0) the host brief-injection plugin.
- Experimental at-rest sealing (`TAODB_MASTER_KEY`) — still experimental and **not** a compliance product.

### Commercial Edition — paid, under commercial terms

The Commercial Edition is limited to these modules and code paths:

| Path | What it covers |
|---|---|
| `src/team.rs` | Teams, membership, roles (owner/admin/editor/reader), team-owned projects, per-project sharing, effective-role resolution. |
| `src/license.rs` | License key format and HMAC verification, plan/limit/feature resolution, license discovery (`TAODB_LICENSE` → `TAODB_LICENSE_FILE` → `<data-root>/license.key`), CLI support. |
| Team/share/license paths in `src/api/mod.rs` | `GET /v1/license`; 402 gating of Team endpoints; Team/share route handlers; seat/team limit errors. |
| Team/share/license paths in `src/tenant/mod.rs` | Team and share relationships in project access, team files and limits, tenant audit actions for team/share management. |

Everything else — including personal project ownership, authentication, personal `/v1`/`/v2` memory endpoints, quotas and audit — is Core and MIT. The Enterprise plan is a licensing/term configuration of these same modules (custom seats/teams, unlimited limits, offline deployment), not a separate codebase.

### No MIT code is being withdrawn

- The last released version is **v1.20.1**. It contains no team or license modules (verified against the `v1.20.1` tag: no `src/team.rs`, no `src/license.rs`).
- **v2.0 was never separately committed, tagged, pushed or released; its work first ships together with v2.1.0.** Its Team/ACL work existed only in the working tree before this release. Gating Team features in v2.1.0 therefore does not relicense or withdraw anything that users or contributors ever received under MIT.
- In this repository the Commercial Edition files sit alongside Core in the same repository. A future release may package them separately (for example a dedicated commercial directory or repository), but the boundary above is the commitment: **already-released MIT code stays MIT, and Core functionality is not moved behind a license**.
- The Commercial Edition files are not licensed to you under MIT; your use of them is governed by [TERMS.md](TERMS.md).

If you are evaluating this repository: the Core is everything you need for local MCP memory, personal HTTP, the daemon, audit, brief and migration. None of it expires, phones home, or requires a key.

## Editions at a Glance

| | **Community** | **Team** | **Enterprise** |
|---|---|---|---|
| Price (suggested, not yet charged) | **$0**, forever | **$99/workspace/month** or **$12/seat/month**; annual **$990/workspace/year** or **$120/seat/year** (about 2 months free) | Custom, **from $10k/year** |
| License | None needed | Offline HMAC license key, `plan=team` | Offline HMAC license key, `plan=enterprise` |
| Team features (teams, team projects, sharing/ACL, tenant audit) | Not available (HTTP 402) | Yes | Yes |
| Seats / teams | n/a | Default **25 seats / 10 teams**, configurable in the license | Unlimited when omitted in the license, or custom limits |
| MCP, local store, brief, audit, daemon, export/import, personal HTTP & `/v2` | Yes | Yes | Yes |
| DSH MCP bundle + host brief injection | Yes | Yes | Yes |
| Private/offline self-hosting (Docker or binary) | Yes | Yes | Yes, with deployment assistance by agreement |
| Support / roadmap input | Community (GitHub) | To be defined | Support/roadmap priority and SLA **to be defined in a contract**; no SLA is offered today |
| SSO/OIDC/SCIM, hosted cloud sync, OpenAPI/SDK/OEM package, compliance certificates | Roadmap only — not implemented, not sold | Roadmap only | Roadmap only |

**OEM / embedding:** discussed from **$10k+/year**, by negotiation. There is **no OEM/SDK package today**; see the roadmap below.

Full feature matrix, purchasing FAQ and activation guide: [Pricing (English)](docs/en/pricing.md) · [定价（中文）](docs/zh/pricing.md).

## How Licensing Works

### Plans and what changes

| Effective plan | How it is selected | What it enables |
|---|---|---|
| `community` | Default; no key, or a key that fails verification / has expired | All Core functionality. Team endpoints return **402** `license_required`; paid feature flags are `false`. |
| `team` | A valid `TEAM` key | Core + Team features; limits default to **25 seats / 10 teams** unless the payload sets other values. |
| `enterprise` | A valid Enterprise key | Core + Team features; limits are **unlimited** when omitted from the payload, or the custom values in the key. |

An invalid or expired key never crashes the server: taodb falls back to `community` and reports `valid:false` with a `reason` (see below). Existing personal data stays usable; Team-relationship endpoints answer 402 until a valid key is installed.

### License key format

```text
TAODB1.<hex(payload_json)>.<hex(hmac_sha256(secret, "TAODB1.<hex(payload_json)>"))>
```

The payload is JSON:

```json
{"v":1,"plan":"team","sub":"<licensee subject>","seats":25,"teams":10,"issued_at":1735000000,"expires_at":1766536000}
```

- `v` — payload version (`1`).
- `plan` — `team` or `enterprise`.
- `sub` — subject (licensee identifier); shown by `license status` and `GET /v1/license`.
- `seats` / `teams` — integer limits. For `team`, omitted values default to **25** and **10**. For `enterprise`, omitted values mean **unlimited** (`null` in the API response); explicit values set custom limits.
- `issued_at` / `expires_at` — Unix timestamps; `expires_at: null` means the key does not expire.
- The signature is HMAC-SHA256 over the literal first two segments (`TAODB1.<hex(payload)>`), hex-encoded, using the build-time secret. Keys are verified locally; there is no activation server and no phone-home.

### License discovery order

The license is resolved from the process environment and the data root, highest priority first:

1. `TAODB_LICENSE` — the license key inline (environment variable).
2. `TAODB_LICENSE_FILE` — filesystem path to a key file.
3. `<data-root>/license.key` — the default location written by `taodb license activate`; `<data-root>` is the `--data` directory (default `./taodb-data`; for Docker with `--data /data` it is `/data/license.key`).
4. No source → `community`.

Empty values are treated as unset. A missing `TAODB_LICENSE_FILE` path falls through to the next source; the first source that **is** provided is authoritative — if its key is invalid or expired, taodb reports `community` with `valid:false` and a `reason` instead of silently falling back to a lower-priority key. The license is re-read on every call (no caching): activating or replacing a key takes effect on the next HTTP request or CLI invocation — no restart needed.

### CLI

```bash
# Inspect the effective license (exit 0 even for community / invalid / expired)
taodb license status --data ./taodb-data
taodb license status --data ./taodb-data --json

# Activate a key: verifies it and writes <data-root>/license.key
taodb license activate --key "$TAODB_KEY" --data ./taodb-data
taodb license activate --key-file ./license.key --data ./taodb-data

# Verify without saving (useful for pre-flight checks)
taodb license verify --key "$TAODB_KEY"
taodb license verify --key-file ./license.key
```

- `status` prints plan, validity, subject, seats/teams, expiry and feature flags. An invalid or expired key is shown as `community` with `valid: false` and a `reason` (it is not silent). `--json` emits the same fields as `GET /v1/license` (without `ok`) plus flat `seats`/`teams` fields.
- `activate` verifies the key before writing; it exits non-zero on a bad key and prints the resulting plan on success.
- `verify` never writes; it exits non-zero when the key is invalid or expired.
- `--data` defaults to `./taodb-data`.

### HTTP

`GET /v1/license` requires a valid user token (any authenticated user; no token → 401). It reports the effective license:

```bash
curl -s http://127.0.0.1:8765/v1/license -H "x-api-token: $USER_TOKEN"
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

- **No key (community):** `plan: "community"`, `valid: true` (nothing is wrong; the community plan is in effect), `limits: {seats: 0, teams: 0}`, all `features` false. `subject` is `null` and `expires_at` is `null`.
- **Invalid or expired key:** `plan: "community"`, `valid: false`, a `reason` string, `limits: {seats: 0, teams: 0}`, all `features` false. The server still works for Core/personal use.
- **Valid `team`:** `plan: "team"`, `valid: true`, `limits` from the payload (default 25/10), all `features` true.
- **Valid `enterprise`:** `plan: "enterprise"`, `valid: true`; `limits.seats` / `limits.teams` are `null` when unlimited, or the custom numbers.
- No telemetry: the key is verified locally; the server never contacts the vendor.
- `GET /v1/license` needs a valid user token (no token → 401; an admin token → 403). The HTTP response has nested `limits` only; flat `seats`/`teams` appear in the CLI `--json` output.

### What the license gates

Team features are gated only when there is **no valid Team or Enterprise license** (community, invalid or expired key). Affected HTTP routes return **402**:

| Gated without a valid license | Response |
|---|---|
| `/v1/teams` (`POST`, `GET`), `/v1/teams/:id` (`GET`, `DELETE`), `/v1/teams/:id/members` (`POST`, `GET`), `/v1/teams/:id/members/:user_id` (`DELETE`) | 402 `{"ok":false,"error":"team_features_require_license","code":"license_required"}` |
| `POST /v1/projects` with a `team` field (team-owned project) | 402 `license_required` |
| `/v1/projects/:id/share` and `/v1/projects/:id/share/:subject/:subject_id` (`GET`, `POST`, `DELETE`) | 402 `license_required` |
| Access to a project through a **team relationship** or a `shared_with` grant (non-owned projects, including memory endpoints via `x-project-id`); `GET /v1/projects` lists only owned projects while unlicensed | 402 `license_required` |
| Creating a team beyond the **teams** cap (total teams under the data root), or adding a new member to a team already at the **seats** cap (members per team, owner included; updating an existing member does not consume a seat) | 402 `{"ok":false,"error":"license_limit_exceeded","code":"license_limit_exceeded","limit":{"kind":"seats"\|"teams","max":N,"current":M}}` |

**Not gated — ever:** MCP stdio tools, your own projects (`/v1/memories`, `/v1/recall`, `/v2/*`, `/v2/maintain`, etc.), user/project creation and listing of owned projects, the daemon, brief, export/import, audit, capture/consolidation, and the DSH integration. Invalid or expired keys fall back to community; they never produce a 500. See [HTTP API](docs/en/http-api.md) / [HTTP API（中文）](docs/zh/http-api.md).

### Build-time signing secret (for operators and builders)

- The HMAC secret is fixed at **build time** via the `TAODB_LICENSE_SECRET` environment variable read with `option_env!`. A release build ignores a runtime `TAODB_LICENSE_SECRET` override (only debug builds allow it).
- If unset, the binary falls back to a **development secret** for demos and tests. A release build does not fail without a secret, so **production builds must set a real secret**; the vendor's issuance tooling warns when the dev secret would be used.
- The reference issuance tool is included in this repository (§scripts/license_gen.py§) so contributors and self-hosters can test the edition gate. It is **not** a customer-facing feature: production keys must be signed with your private §TAODB_LICENSE_SECRET§ (build-time and §--secret§), which never ships in the repository. The public dev secret can only produce keys for dev-secret builds — never treat those as production licenses. Customers receive signed keys, never the production secret.
- **Honest limitation — this is not strong DRM.** License checks run locally in a binary (and in source) you control; anyone can modify, rebuild or reverse-engineer it to bypass the check. The license is an offline, contract-backed mechanism (plus honest seat/team accounting by the server), not tamper-proof enforcement. It gates features, not data access, and it does not encrypt or protect your data. Offline keys cannot be revoked remotely; expiry and contract terms are the revocation mechanism.

### Renewal and expiry

- Keys are offline and self-contained; there is no auto-renewal, activation server, or online revocation. Renew by obtaining a new key and replacing the old one (`taodb license activate`, the file at `<data-root>/license.key`, or the env variable).
- Keys are re-read on every call (no caching); replacing or activating a key takes effect on the next request or CLI invocation — no restart needed.
- Expiry is encoded in the signed payload (`expires_at`) and checked locally. An expired or invalid key is treated as `community`: Team routes return 402, `status` and `GET /v1/license` show `valid:false` with a `reason`, and Core/personal use continues to work.
- Expiry does **not** delete data: team and share state stays in the data directory and becomes usable again once a valid key is installed. Renewal is a key replacement, not a migration.
- No grace period is promised unless your contract says so; plan renewals before `expires_at`.

## Pricing Summary (Suggested — Not Yet Charging)

| Edition | Suggested price | Includes |
|---|---|---|
| **Community** | **$0**, free forever | Core (MIT): MCP, local store/brief/audit, daemon, personal HTTP and `/v2`, DSH integration. Team features unavailable. |
| **Team** | **$99/workspace/month** or **$12/seat/month**; annual **$990/workspace/year** or **$120/seat/year** (about 2 months free) | Core + Team spaces, team-owned projects, sharing/ACL, tenant audit; default 25 seats / 10 teams per license (configurable). |
| **Enterprise** | Custom, **from $10k/year** | Core + Team features with custom license limits (or unlimited), private/offline deployment assistance, support and roadmap priority **as agreed in a contract**; SLA/DPA/compliance documents are not offered today. |
| **OEM / embedding** | From **$10k/year**, negotiated | Roadmap-stage; no packaged SDK/OEM offering today. |

- **We do not charge per memory, per record, or per token**, and we do not take a margin on model inference — Core has zero LLM calls. Optional embedding/rerank/LLM features are not shipped today.
- **These are proposed prices, not an offer.** No payment is being collected yet; there is no self-serve checkout. Final pricing, billing terms and refund terms will be stated in a contract before any charge.
- Definitions used above: a *workspace* is one self-hosted deployment/data root covered by one license; *seats* is the per-team member cap (the owner is included; updating an existing member does not consume a seat); *teams* is the total number of teams allowed under the data root. Both limits are enforced by the server with HTTP 402 `license_limit_exceeded`.

Full details, feature matrix, activation walkthrough and FAQ: **[Pricing (English)](docs/en/pricing.md)** · **[定价（中文）](docs/zh/pricing.md)**.

## How to Buy or Contact

- There is **no online checkout today**. To discuss Team or Enterprise licensing, evaluations, private deployment assistance or roadmap needs, use the repository: open a [GitHub Discussion](https://github.com/taodbhip/taodb/discussions) or [Issue](https://github.com/taodbhip/taodb/issues) at [github.com/taodbhip/taodb](https://github.com/taodbhip/taodb).
- No email address, phone number or chat handle has been published yet; the contact details in [TERMS.md](TERMS.md) are placeholders to be filled before any signed agreement. Do not send payment or secrets through public issues.
- For evaluation, build from tag `v2.1.0` or use the docs; `taodb license status` and `GET /v1/license` show the effective plan. Demo keys signed with the development secret are for local testing only and are not valid for production builds.
- Before signing anything, have counsel review [TERMS.md](TERMS.md) (it is a template, not legal advice).

## Roadmap and What We Do Not Sell

**Not implemented and not sold today** (roadmap only; no dates or delivery commitments):

- **Identity and access:** SSO / OIDC / SCIM, formal RBAC beyond the current team roles, admin web UI.
- **Managed cloud:** hosted sync, cross-device sync, managed backup, web viewer, version history, billing portal/self-serve checkout.
- **Compliance:** SOC 2 / ISO 27001 or other certifications, DPA, audit retention/legal hold, compliance-grade erasure, third-party crypto audit. Experimental `crypto_shred` is **not** a compliance-grade erasure guarantee.
- **Enterprise ops:** KMS/BYOK, key rotation, signed builds, 99.9%–99.95% SLA, 24/7 support, DPA, security review packages.
- **Developer platform:** per-endpoint OpenAPI spec, Python/TS SDK, hosted API, packaged OEM/embedded offering. OEM/embedding is discussed from $10k+/year, by negotiation only.
- **Retrieval extras:** external embedding/rerank providers, LLM-based consolidation. Core is zero-LLM by design.
- **Proof claims:** head-to-head benchmark wins, external validation, customer logos or revenue figures — none exist yet and none are claimed.

**What Enterprise can buy today (v2.1.0):** a commercial license for the Enterprise plan (custom seats/teams or unlimited, offline/private deployment), private-deployment assistance, and support/roadmap conversations — all under a contract to be defined. SSO, cloud sync, compliance certifications, DPA and SLA are **not** available today and are not included in any quote.

**v2.1.0 changes:** DSH host brief injection (DSH-specific; other hosts still drive `taodb_brief` via their own skills/instructions) and the commercial license layer described above. Both are released in v2.1.0.

## Integrity Statement for Buyers and Evaluators

- **Release status:** v2.1.0 is released on GitHub (tag `v2.1.0`, source only; crates.io/npm not published). v2.0 was never separately released. Prices and roadmap items are not shipped offers until contracted.
- **DSH host plugin status:** verified on DSH 0.4.0-rc.1 + taodb 2.1.0 (macOS arm64) with host unit tests and a headless session. Git URL installation was verified against the pushed tag (`v2.1.0` / commit `8257621`) through an isolated DSH profile using a local mirror of the same commit (github.com itself was unreachable from the release machine); see [integrations/dsh/docs/INSTALL.md](integrations/dsh/docs/INSTALL.md). Other DSH versions and platforms are untested; nothing is published to a marketplace. The hook is DSH-specific and reads a derived snapshot (or falls back to the local CLI); generic auto-injection hooks for other hosts are not implemented. Snapshot staleness and daemon-proxy/HTTP limitations are documented in [Deploy](docs/en/deploy.md#dsh-host-plugin-v210).
- **No withdrawn MIT code:** v1.20.1 is the last released version and contains no Team/license modules. Team features were never released under MIT. Core stays MIT and free forever; no already-released feature will be relicensed.
- **Honest licensing:** the offline HMAC license is not strong DRM, cannot be revoked remotely, and can be bypassed by modifying a binary you control. We rely on the license terms and honest accounting, not on hiding this. There is no telemetry and no phone-home.
- **Honest limits:** no compliance certifications, DPA, SLA, SSO, cloud sync, SDK/OEM package or third-party crypto audit exist today. `crypto` is experimental and un-audited. The audit hash chain is tamper-evident, not tamper-proof against a full rewrite. HTTP is an optional channel; the default MCP path never starts a server.
- **Pricing is a proposal:** prices are validated hypotheses and may change before any charge; no customer has been billed. Where a contract and this document differ, the contract prevails; where this document and the source/tests differ, the source and tests are the truth and the documentation will be corrected.
- **Data portability:** your data stays in your own redb files and audit logs; export/import is Core and free. If you stop paying, Core keeps working and your local data remains on disk; only Team features are gated. There is no lock-in mechanism in the MIT Core.
- **Report discrepancies:** open an [Issue](https://github.com/taodbhip/taodb/issues) if any claim here does not match the implementation. Corrections are part of the product.

---

**See also:** [Pricing (English)](docs/en/pricing.md) · [定价（中文）](docs/zh/pricing.md) · [Commercial License Terms (template)](TERMS.md) · [Privacy Statement](PRIVACY.md) · [Deploy](docs/en/deploy.md) · [HTTP API](docs/en/http-api.md) · [Architecture and Boundaries](docs/en/b-lite.md) · [Security Policy](SECURITY.md) · [Documentation](docs/en/index.md) · [文档（中文）](docs/zh/index.md)
