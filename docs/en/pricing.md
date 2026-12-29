# Pricing & Licensing

> **Status: v2.1.0, 2026-12-28 — released on GitHub (tag `v2.1.0`).** Prices on this page are **suggestions for validation**. **No payment is being collected yet**, there is no self-serve checkout, and a signed contract prevails over anything here. Previous public release: v1.20.1; v2.0 was never separately released. 中文版：[定价与许可（中文）](../zh/pricing.md).

This page covers the editions, feature matrix, suggested pricing, how to activate a license, and honest answers to common questions. For the open-core boundary and integrity statement see [COMMERCIAL.md](../../COMMERCIAL.md); for the license template see [TERMS.md](../../TERMS.md); for data handling see [PRIVACY.md](../../PRIVACY.md).

## Which edition is for me?

- **Just you → Community, $0, MIT forever.** Local MCP, personal HTTP, `/v2`, daemon, brief, audit, DSH integration — all included. No key, no expiry, no network.
- **A team sharing one taodb → Team.** Team spaces, team-owned projects, per-project sharing / ACL, tenant audit; default 25 seats / 10 teams. **$99/workspace/month** or **$12/seat/month**.
- **Organization-wide / private / custom → Enterprise.** Custom or unlimited seats and teams, private deployment assistance, roadmap partnership. **from $10k/year**.

**In one line: personal memory is free forever; team collaboration is what the license unlocks.** No per-memory, per-record or per-token charges — and no margin on model inference.

## Open-Source Core: Free Forever

**The taodb Core is MIT-licensed and free forever — not a trial, not a crippled community edition.**

- Local MCP stdio (7 core tools + aliases, resources, prompts), schema v2 storage, constraints and the token-budgeted brief, the unified retrieval pipeline, decay, the forgetting ladder, hash-chained audit, capture inbox, rollbackable consolidation, CLI, daemon, export/import, v1→v2 migration.
- Personal HTTP and `/v2` for your own projects, including quotas and rate limits.
- The DSH MCP bundle and (v2.1.0) the DSH host brief-injection plugin.
- No key, no expiry, no account, no telemetry, no network calls, no LLM/embedding calls on the default path.

**Commitment:** everything released under MIT stays MIT. v2.0 was never separately committed, tagged, pushed or released (it first ships with v2.1.0), so no previously released code is being relicensed; Team features were never part of a release. See [Open-Core Boundary](../../COMMERCIAL.md#open-core-boundary).

The paid **Commercial Edition** adds Team/Enterprise governance features and the license machinery. It does not remove anything from Core.

## Editions at a Glance

| | **Community** | **Team** | **Enterprise** |
|---|---|---|---|
| Who it is for | Individuals, small teams evaluating taodb, personal projects | Teams that need shared spaces, roles, ACL and tenant audit | Organizations needing custom limits, private/offline deployment and a commercial relationship |
| Price (suggested, not yet charged) | **$0**, forever | **$99/workspace/month** or **$12/seat/month**; annual **$990/workspace/year** or **$120/seat/year** | Custom, **from $10k/year** |
| License | None | Offline HMAC key, `plan=team` | Offline HMAC key, `plan=enterprise` |
| Team features | Not available (HTTP 402) | Included | Included |
| Seats / teams | n/a | Default **25 seats / 10 teams**, configurable in the license | Unlimited when omitted, or custom |
| Core, MCP, personal HTTP, `/v2`, daemon, DSH | Included | Included | Included |
| Private/offline self-hosting | Yes | Yes | Yes, with deployment assistance by agreement |
| Support / SLA | Community (GitHub) | To be defined | Support, roadmap priority and SLA **to be defined in a contract**; no SLA today |

**OEM / embedding:** from **$10k/year**, by negotiation. Not a packaged offering today — see [Roadmap](#roadmap-and-not-available-today).

## Feature Matrix

Legend: ✅ available today in v2.1.0 · 🔒 requires a valid Team or Enterprise license (HTTP 402 otherwise) · 🗺️ roadmap only — **not implemented, not sold**.

| Capability | Community | Team | Enterprise | Status |
|---|---|---|---|---|
| MCP stdio: 7 core tools, aliases, resources, prompts | ✅ | ✅ | ✅ | Implemented |
| Local redb store, schema v2, four-part time, timelines, containers, anchors | ✅ | ✅ | ✅ | Implemented |
| Constraints, tiers, deterministic token-budgeted brief | ✅ | ✅ | ✅ | Implemented |
| Unified retrieval pipeline, optional hashed-ngram `hybrid` lane | ✅ | ✅ | ✅ | Implemented |
| Forgetting ladder, hash-chained audit, capture inbox, rollbackable consolidation | ✅ | ✅ | ✅ | Implemented |
| CLI, daemon (Unix socket), export/import, v1→v2 migration | ✅ | ✅ | ✅ | Implemented |
| Personal HTTP `/v1` + `/v2` on your own projects, quotas, rate limits | ✅ | ✅ | ✅ | Implemented |
| DSH MCP bundle + DSH host brief injection | ✅ | ✅ | ✅ | Implemented (v2.1.0; bundle 2.1.0) |
| Experimental at-rest sealing (`TAODB_MASTER_KEY`) + `crypto_shred` | ✅ | ✅ | ✅ | Experimental, unaudited |
| License CLI and `GET /v1/license` | ✅ (status/verify; community by default) | ✅ | ✅ | Implemented in v2.1.0 |
| Team spaces, membership, roles (owner/admin/editor/reader) | 🔒 402 `license_required` | ✅ | ✅ | Implemented, gated |
| Team-owned projects | 🔒 402 `license_required` | ✅ | ✅ | Implemented, gated |
| Project sharing / per-project ACL / effective roles | 🔒 402 `license_required` | ✅ | ✅ | Implemented, gated |
| Access to projects via team relationship or `shared_with` | 🔒 402 `license_required` | ✅ | ✅ | Implemented, gated |
| Tenant audit log (`<data>/audit/tenant.jsonl`) for team/share actions | 🔒 gated with Team features | ✅ | ✅ | Implemented, gated |
| Seat / team limits enforcement (`license_limit_exceeded`) | n/a | ✅ | ✅ | Implemented, gated |
| Custom license limits (seats/teams, unlimited) | — | — | ✅ | Implemented (enterprise plan) |
| Private/offline self-hosted deployment (Docker or binary) | ✅ | ✅ | ✅ | Implemented |
| Private deployment assistance, support, roadmap input | — | To be defined | Contract-defined | Services/contract, not a software feature |
| SSO / OIDC / SCIM | — | 🗺️ | 🗺️ | Not implemented, not sold |
| Hosted cloud sync, cross-device sync, managed backup, web viewer, billing portal | — | 🗺️ | 🗺️ | Not implemented, not sold |
| Compliance certifications (SOC 2 / ISO 27001), DPA, audit retention/legal hold | — | — | 🗺️ | Not implemented, not provided |
| SLA, 24/7 support, KMS/BYOK, key rotation, signed builds | — | — | 🗺️ / contract-defined | Not offered today |
| OpenAPI spec, Python/TS SDK, hosted API, OEM/embedded package | — | — | 🗺️ | Not implemented; OEM discussed by negotiation |
| External embedding/rerank providers, LLM-based consolidation | — | 🗺️ | 🗺️ | Not implemented; Core is zero-LLM |

### What the license gates (HTTP)

Without a valid Team or Enterprise license, these return **HTTP 402**: `/v1/teams*` (create/list/get/delete, members), creating a team-owned project (`POST /v1/projects` with `team`), `/v1/projects/:id/share*`, and access to non-owned projects obtained through a team relationship or `shared_with` (`GET /v1/projects` lists only owned projects). Exceeding seat/team limits returns 402 `license_limit_exceeded`.

```json
{"ok":false,"error":"team_features_require_license","code":"license_required"}
```

```json
{"ok":false,"error":"license_limit_exceeded","code":"license_limit_exceeded","limit":{"kind":"seats","max":25,"current":25}}
```

**Never gated:** MCP stdio, your own projects (`/v1/memories`, `/v1/recall`, `/v2/*`), daemon, brief, audit, export/import, DSH. An invalid or expired key falls back to community and never produces a 500. Details: [HTTP API](http-api.md#license-endpoints-and-team-gating-v210).

## Suggested Pricing

> **Suggested prices — not yet charged; for validation only; a signed contract prevails.** There is no online checkout today. Annual billing is about two months free.

| Edition | Monthly | Annual | Notes |
|---|---|---|---|
| **Community** | **$0** | **$0** | Free forever; no key needed. |
| **Team** | **$99/workspace/month** or **$12/seat/month** | **$990/workspace/year** or **$120/seat/year** | Default 25 seats / 10 teams per license; license limits configurable. |
| **Enterprise** | Custom | **From $10k/year** | Custom or unlimited seats/teams; private/offline deployment; support and roadmap priority by contract. No SLA/DPA/compliance documents today. |
| **OEM / embedding** | — | **From $10k/year**, negotiated | Roadmap-stage; no packaged SDK/OEM offering today. |

**How units are counted (v2.1.0 implementation):**

- **Workspace** — one self-hosted taodb deployment/data root covered by one license.
- **Seat** — a member counted against the per-team member limit. `seats` caps the number of members in **one team** (the team owner is included); adding a new member when the team is already at the cap returns 402 `license_limit_exceeded` with `limit.kind = "seats"`. Updating an existing member's role does not consume another seat.
- **Team** — `teams` caps the **total number of teams** under the data root; creating another team at the cap returns 402 `license_limit_exceeded` with `limit.kind = "teams"`.
- **Limits** — the signed license key carries `seats` and `teams`. A `team` key defaults to 25 seats / 10 teams when omitted; an `enterprise` key may omit them for unlimited (`null` in the API), or set custom limits. The server enforces them at team creation and member addition and returns 402 `license_limit_exceeded` when an operation would exceed a limit; nothing is deleted on a limit error.

**What we do not charge for:**

- **No per-memory, per-record or per-token pricing.** Store as many memories as you like; capacity is bounded by your own disk (HTTP storage quotas are per-user defaults you can configure).
- **No inference margin.** Core makes zero LLM calls; optional embedding/rerank/LLM features are not shipped. When they exist, you will bring your own provider or pass through cost.
- **No paywall on your data:** export/import, audit, sync-free local use and the forgetting ladder are Core.

## How to Activate a License

The license is **offline**: a signed key that the local binary verifies. There is no activation server and no phone-home. Discovery order, highest priority first:

1. `TAODB_LICENSE` — the key inline in the environment.
2. `TAODB_LICENSE_FILE` — a path to a key file.
3. `<data-root>/license.key` — the default location written by `taodb license activate` (`<data-root>` is `--data`, default `./taodb-data`; for Docker with `--data /data`, `/data/license.key`).
4. No source → `community`.

Empty values are treated as unset. A missing `TAODB_LICENSE_FILE` path falls through to the next source; the first source that **is** provided is authoritative — an invalid or expired key there is reported (`community`, `valid:false`, `reason`) rather than silently skipped in favor of a lower-priority key.

The license is re-read on every call (no caching): replacing or activating a key takes effect on the next HTTP request or CLI invocation — **no server restart required**. Expiry is evaluated against the host clock, so keep it accurate.

### CLI

```bash
# 1. Inspect the current state (exit 0 for community, invalid or expired too)
taodb license status --data ./taodb-data
taodb license status --data ./taodb-data --json

# 2. Verify a key without saving it
taodb license verify --key "$TAODB_KEY"
taodb license verify --key-file ./license.key

# 3. Activate: verify + write <data-root>/license.key
taodb license activate --key "$TAODB_KEY" --data ./taodb-data
taodb license activate --key-file ./license.key --data ./taodb-data
```

- `status` prints plan, validity, subject, seats/teams, expiry and feature flags; invalid or expired keys are shown as `community` with `valid: false` and a `reason`. `--json` emits the same fields as `GET /v1/license` (without `ok`) plus flat `seats`/`teams`.
- `activate` exits non-zero on a bad key and prints the resulting plan on success.
- `verify` never writes; it exits non-zero when the key is invalid or expired.
- `--data` defaults to `./taodb-data`.

### HTTP

Any authenticated user can inspect the effective license:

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

- **Community / no key:** `plan: "community"`, `valid: true`, `limits: {seats: 0, teams: 0}`, all features `false`, `subject`/`expires_at` `null`.
- **Invalid or expired:** `plan: "community"`, `valid: false`, `reason` present, limits `0/0`, all features `false`.
- **Enterprise with unlimited limits:** `limits.seats` and `limits.teams` are `null`.
- No token → 401; an admin token → 403 (use a user token). To activate over HTTP, run `taodb license activate` against the same data root or supply the env/file; the change is picked up on the next request, then confirm with `GET /v1/license`.

### Environment variables

| Variable | Meaning |
|---|---|
| `TAODB_LICENSE` | Inline license key (highest priority). |
| `TAODB_LICENSE_FILE` | Path to a license key file. |
| `TAODB_LICENSE_SECRET` | **Build-time** HMAC signing secret (read at compile time; a release build ignores runtime overrides; debug builds allow a runtime override). Not needed at runtime by customers. |
| `TAODB_DATA_DIR` | Does **not** exist; the data root is always `--data`. |

### Docker and Compose

With `--data /data` (the image default), the default license path is `/data/license.key`. Two equivalent options:

```yaml
services:
  taodb:
    image: ghcr.io/taodbhip/taodb:latest
    command: serve --addr 0.0.0.0:8765 --data /data --admin-token ${TAODB_ADMIN_TOKEN:?set TAODB_ADMIN_TOKEN}
    environment:
      # Option A: inline key from the host environment
      TAODB_LICENSE: ${TAODB_LICENSE:-}
    volumes:
      - taodb-data:/data
      # Option B: mount the key file; must be readable by the container's `taodb` user
      # - ./license.key:/data/license.key:ro
```

- **Option A** (env) keeps the key out of the volume; be careful with `docker inspect`, shell history and CI logs. **Option B** (mount) puts it at the default discovery path; make sure file permissions allow the non-root `taodb` user in the image to read it (`chown`/`chmod` or Docker secrets).
- Do not use both at once; if both are present, `TAODB_LICENSE` wins.
- The v2.1.0 compose file forwards `TAODB_LICENSE` and `TAODB_LICENSE_FILE` from the host environment, and the `Dockerfile` takes `TAODB_LICENSE_SECRET` as a build arg; the discovery order and file path above are the contract to rely on regardless of how you inject the key.
- **Building your own image:** the HMAC secret is compiled in from `TAODB_LICENSE_SECRET` at build time. Official images are built with the vendor's production secret. A build without it falls back to a development secret (demo keys only; never production). Pass the build-time secret only in trusted CI/build environments and never publish an image with your production secret. See [Deploy](deploy.md#commercial-licensing-v210).

### DSH

The DSH integration (MCP bundle and host brief injection) is free in every edition and needs no license. The hook makes no network calls; the brief it injects is local until it becomes part of the session context sent to your model provider, like any `taodb_recall` result (see [PRIVACY.md](../../PRIVACY.md)). It is DSH-specific and works from a derived snapshot or the local CLI fallback; see [Deploy — DSH host plugin](deploy.md#dsh-host-plugin-v210) for snapshot/fallback limits. Verified on DSH 0.4.0-rc.1 + taodb 2.1.0 (macOS arm64); other DSH versions/platforms are untested (see the DSH install guide for Git URL install status).

## FAQ

**Q: What happens when my Team license expires?**
A: The key is treated as invalid: `taodb license status` and `GET /v1/license` report `plan: community`, `valid: false` with a `reason` (expiry is visible, not silent), and Team endpoints return 402 `license_required`. Your Core/personal usage keeps working, and **data is not deleted**: team and share state remains on disk and becomes usable again as soon as you install a valid key (the license is re-read on every call — no restart needed). Renew by replacing the key. No grace period is promised unless your contract says so.

**Q: What happens if I exceed seats or teams?**
A: Creating a team beyond the `teams` cap, or adding a new member to a team already at the `seats` cap, is rejected with HTTP 402 `{"ok":false,"error":"license_limit_exceeded","code":"license_limit_exceeded","limit":{"kind":"seats"|"teams","max":N,"current":M}}`. Nothing is deleted; upgrade the license to raise the limit. `seats` counts members in one team (owner included; updating an existing member does not consume a seat); `teams` counts all teams under the data root.

**Q: Does the license work offline?**
A: Yes. Keys are HMAC-signed and verified locally; there is no activation server, no phone-home and no online revocation. Offline also means expiry is evaluated against the local host clock — keep the host clock accurate. The trade-off: keys cannot be revoked or reissued remotely except by contract and expiry, and seat/team limits are enforced only by the software you run.

**Q: Is the license strong DRM?**
A: **No.** The license check runs in a binary (and source) you control; anyone can modify, rebuild or reverse-engineer it to bypass the check. It is an offline, contract-backed mechanism with honest seat/team accounting, not tamper-proof enforcement. It gates features, not data access, and it does not encrypt or protect your data. Using a self-built binary to bypass license checks is prohibited by [TERMS.md](../../TERMS.md) §5; a source build with the default development secret only accepts demo keys and is not a purchased license.

**Q: Can I get a refund?**
A: No refund policy is published yet because no payment is being collected. Refund terms must be stated in a contract before any charge; statutory rights are unaffected. `[待定 / to be defined]`

**Q: Do I need a license to use MCP, the daemon, personal HTTP, `/v2` or DSH?**
A: No. Those are Core and stay free. A license only unlocks Team features (teams, team-owned projects, sharing/ACL, tenant audit) and raises/sets their limits.

**Q: Can I use Team features on my own build with the development secret?**
A: The development secret is public in the source and exists for local demos and tests. Keys signed with it are demo keys, not a license; production keys are signed with the vendor's build-time secret. See the DRM question above and [COMMERCIAL.md](../../COMMERCIAL.md#build-time-signing-secret-for-operators-and-builders).

**Q: Can I move my license to another server?**
A: A license covers one workspace/data root (or the number of workspaces in your contract). To move it, remove the key from the old deployment and install it in the new one; do not run more workspaces than licensed. Check your Order for the exact allowance. `[待确认 / to be confirmed]`

**Q: Does taodb charge per memory or take a cut of model costs?**
A: No. There is no per-memory, per-record or per-token pricing, and Core makes no LLM calls, so there is no inference margin. Optional embedding/rerank/LLM features are not shipped today.

**Q: Is there a free trial or self-serve checkout?**
A: Not today. There is no online checkout, billing portal or self-serve trial. For evaluation or design-partner arrangements, open a [GitHub Discussion](https://github.com/taodbhip/taodb/discussions) or [Issue](https://github.com/taodbhip/taodb/issues).

**Q: What about Community — can it be taken away later?**
A: The Core is MIT and free forever. Already-released MIT code stays MIT (v1.20.1 is the last release and contains no Team/license modules). No feature that shipped under MIT is moving behind the license.

**Q: What is not included today?**
A: SSO/OIDC/SCIM, hosted cloud sync, OpenAPI/SDK, an OEM/embedded package, compliance certifications (SOC 2/ISO 27001), DPA, SLA, KMS/BYOK, an admin UI, and third-party crypto audit/compliance-grade erasure. These are roadmap items only — do not buy taodb expecting them today. Enterprise can buy a commercial license, private-deployment assistance and a support/roadmap conversation under a contract to be defined.

## Roadmap and Not Available Today

**Roadmap only — not implemented, not sold, no delivery dates:**

- SSO/OIDC/SCIM and an admin web UI.
- Hosted/managed cloud sync, cross-device sync, managed backups, web viewer, billing portal/self-serve checkout.
- Compliance certifications (SOC 2, ISO 27001), DPA, audit retention/legal hold, compliance-grade erasure, third-party crypto audit.
- SLA, 24/7 support, KMS/BYOK, key rotation, signed builds, security-review packages.
- Per-endpoint OpenAPI spec, Python/TS SDK, hosted API, packaged OEM/embedded offering.
- External embedding/rerank providers, LLM-based consolidation.
- Automatic brief-injection hooks for other hosts (Claude Code, Cursor, …) — auto-injection is DSH-only in v2.1.0.

`crypto` (at-rest sealing and `crypto_shred`) is **experimental and unaudited**, and is not a compliance-grade erasure guarantee. The audit hash chain is tamper-evident, not tamper-proof against a full rewrite.

## How to Buy or Ask Questions

- **No online checkout yet.** Use the repository's [GitHub Discussions](https://github.com/taodbhip/taodb/discussions) or [Issues](https://github.com/taodbhip/taodb/issues) at [github.com/taodbhip/taodb](https://github.com/taodbhip/taodb).
- No email, phone or chat handle has been published yet; [TERMS.md](../../TERMS.md) has placeholders to complete before any signed agreement.
- Never post license keys, tokens or memory content in public issues.
- For evaluation, `taodb license status` and `GET /v1/license` show the effective plan. Have counsel review [TERMS.md](../../TERMS.md) before signing.

---

**See also:** [定价与许可（中文）](../zh/pricing.md) · [COMMERCIAL.md](../../COMMERCIAL.md) · [TERMS.md](../../TERMS.md) · [PRIVACY.md](../../PRIVACY.md) · [Deploy](deploy.md) · [HTTP API](http-api.md) · [Architecture and Boundaries](b-lite.md) · [Documentation](index.md)
