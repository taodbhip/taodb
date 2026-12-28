# Privacy Statement

> **Status:** v2.1.0 (released as tag `v2.1.0`, 2026-12-28). This statement describes the software's actual data behavior. It is not legal advice; self-hosted operators are responsible for their own compliance. See [SECURITY.md](SECURITY.md) for the security model.

**中文摘要：** taodb 本地优先。**Core 没有遥测、不发起网络调用、不调用 LLM 或 embedding**；数据只落在本地 redb 数据库、审计 JSONL、团队/用户配置与可选许可证文件中。DSH 插件只在本机读取 brief 快照或执行 `taodb brief`，不向 taodb 厂商发送数据；但 brief 被注入会话后会随会话进入模型上下文，由 DSH 与模型提供商按其政策处理。自托管 HTTP 时，**运营者即数据控制者**，需自行承担 GDPR/PIPL 等合规义务。`crypto` 静态加密是 experimental、未经第三方审计，`crypto_shred` 不是合规级擦除。许可证文件含 plan/subject/限额；`GET /v1/license` 会向已认证用户显示这些字段。联系方式待填写。

## Summary

- **taodb Core is local-first and offline by default.** No telemetry, no analytics, no crash reporting, no remote license checks, no network calls, no LLM or embedding calls. The default MCP stdio path opens no ports and contacts no servers.
- **Your memory data stays on your machine.** Memories, indexes, audit logs and configuration live in the data directory you choose (`--data`). There is no vendor cloud, no account and no sync service.
- **DSH integration sends nothing to the vendor.** The host plugin reads the brief snapshot derived by the local MCP server (or falls back to running the local `taodb brief` command) and injects the result into the session as untrusted data. Once injected (or once `taodb_recall` returns memories), that text is part of the model's context and is handled by DSH and your model provider under their policies.
- **HTTP is self-hosted.** If you run `taodb serve`, you are the operator and data controller for the users, memories, teams and audit logs on that server. You are responsible for GDPR, PIPL, CCPA or other applicable law, and for securing and retaining the data.
- **The commercial license is offline.** The license key is verified locally; nothing is transmitted to the vendor. The key file contains the plan, subject identifier and limits.
- **Experimental encryption is not a compliance product.** `TAODB_MASTER_KEY`/`crypto_shred` are experimental, not third-party audited, and not a compliance-grade erasure guarantee.

## What taodb Stores (and Where)

All paths below are under the data root passed as `--data` (default `./taodb-data`). Exact layout is implementation detail and may change.

| Data | Location (typical) | Purpose |
|---|---|---|
| Memory records (raw evidence, indexes, metadata) | `<data>/users/<user>/projects/<project>/db/taodb.redb` | The core store: memories, projections, versions, links, status. |
| Per-store audit log | `audit` table inside each store; readable with `taodb audit` / `taodb_maintain(op="audit")` | Append-only hash-chained record of mutations (`remember`, `forget`, `supersede`, `decay`, `migrate`, …). Stores action, actor, target IDs, reasons, content hashes, timestamps — **not memory text or query text** (see [Architecture and Boundaries](docs/en/b-lite.md) for the exact event fields). |
| v1→v2 migration backup | `taodb.redb.v1.bak` next to the database | Preserves pre-migration data; may retain content deleted later. |
| Brief snapshot (v2.1.0) | `<data>/users/<user>/projects/<project>/brief.snapshot.json` (mode `0600`, atomic write) | Derived cache of the default constraint brief, written by the local MCP server at startup and after write tools and read by the DSH host hook (so it need not open the locked redb store). **Contains brief text derived from your memories**; it is not a source of truth and may be stale if the MCP server is not running (external CLI/`import` writes do not refresh it). Deleting it is safe — the MCP server regenerates it. |
| User and project configuration | `<data>/users/...`, project config files | User IDs, email (if you supplied one), hashed API tokens, quotas. Tokens are stored as SHA-256 hashes; plaintext tokens are returned once at creation. |
| Teams and sharing | `<data>/teams/<team_id>.json` (mode `0600`), project `shared_with` config | Team names, members and roles; per-project share grants. |
| Tenant audit log | `<data>/audit/tenant.jsonl` (mode `0600`, hash-chained JSONL) | Team/share management actions (create/update/remove team, member, share, team project) for deployments with an active Team/Enterprise license. |
| License file | `<data>/license.key` (written with mode `0600` by `taodb license activate`; or the path in `TAODB_LICENSE_FILE`, or inline `TAODB_LICENSE`) | The offline license key. Its signed payload includes `plan`, `sub` (licensee subject), seat/team limits and timestamps. |
| Daemon socket | Path passed to `taodb daemon --socket` (mode `0600` default) | Same-user local IPC; no network listener. |
| Optional project instructions | `.taodb/instructions.md` (only loaded with `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`) | Project-provided text, treated as untrusted data; not uploaded. |
| Optional encryption key | `TAODB_MASTER_KEY` environment variable (not stored by taodb) | Enables experimental at-rest sealing; keep it separate from backups. |

Server stdout/stderr (for example a generated admin token at startup, or error diagnostics) stays on the host and is controlled by the operator. `TAODB_STRICT_ERRORS` can surface additional read-path error details on stderr.

## What taodb Does Not Do

- **No telemetry, analytics, crash reporting or usage pings** in the Core binary, CLI, daemon or DSH plugin.
- **No network calls on the default path.** MCP stdio, local CLI, daemon and the DSH plugin work offline. The optional HTTP server listens on an address you configure (default `127.0.0.1:8765`); that is the only network listener taodb provides.
- **No LLM, embedding or rerank calls** in Core. The optional `hybrid` lane is deterministic hashed n-gram vectors (lexical, not semantic), computed locally and off by default. External embedding/rerank providers are not implemented.
- **No vendor accounts, cloud sync, hosted storage or remote revocation.** The license is verified offline; there is no activation server or kill switch.
- **No hidden copies.** taodb writes only where you point it: the data root, the socket path, and standard output/error. (Backups you or your tools create are your responsibility.)
- **No third-party trackers in the documentation.** The repository's docs are static files; `docs/index.html` contains no analytics scripts.

## DSH Host Plugin (v2.1.0)

- The DSH host plugin (`integrations/dsh/host/index.js`, bundle `taodb-dsh-mcp` 2.1.0) reads the **derived brief snapshot** maintained by the local MCP server (falling back to running the **local** `taodb brief` command) to produce the constraint brief at session start, then injects that brief into the DSH session as **untrusted data**. It does not send data to taodb's vendor; taodb has no server to send to. Its `[taodb-hook]` log lines include counts, paths, budgets and agent IDs, not the brief text.
- **What the snapshot contains and when it is used.** The snapshot file holds the rendered brief text (constraint rules and scope-matched items) derived from your local memories. It is local, mode `0600`, and only a missing or invalid snapshot makes the hook fall back to the local CLI. A valid snapshot may be stale when the MCP server is not running: writes made by an external CLI or `import` do not refresh it. In `taodb mcp --socket` (daemon-proxy) and HTTP-server modes the snapshot is not written. Only non-subagent DSH sessions receive the injection. Delete the snapshot at any time; the MCP server recreates it. It is covered by the same backup and access controls as your data root.
- **Important:** the brief is compiled from your local memories (rules, constraints and scope-matched items). Once injected into a session, it becomes part of the conversation context sent to the model and processed by DSH and your model provider under their privacy policies, just like any `taodb_recall` result the agent requests. Do not store secrets in taodb memories if you do not want them in model context.
- DSH and your model provider are third parties for this purpose; their telemetry, logging and data handling are governed by their own policies and settings. taodb itself makes no network calls.
- You can disable or uninstall the plugin in DSH; the local taodb data stays on disk. Running the MCP server without the host plugin still works (the agent calls `taodb_brief` itself).

## Self-Hosted HTTP: You Are the Operator

When you run `taodb serve` (directly, in Docker, or behind a reverse proxy), you determine what data is collected and why, and you are the **data controller/operator** for it:

- **What the server holds:** user records (user ID, optional email, hashed API tokens, quotas), project configs, teams and shares, tenant audit (`<data>/audit/tenant.jsonl`), per-store memory and audit data, and the license file. See the table above.
- **What the server exposes:** authenticated users can read their accessible projects and, via `GET /v1/license`, the license `plan`, `subject`, limits and expiry. Admins can create users and receive each user's API token once. Team/share actions are recorded in the tenant audit log.
- **Your obligations:** provide notices and a lawful basis, handle data-subject requests (access, correction, deletion, export), set retention periods, secure the host and backups, and enter into any required data-processing agreements with your own users and sub-processors. taodb does not provide a DPA, compliance certification and cannot act as your processor for data it never receives.
- **Deletion:** use the forgetting ladder (`taodb_forget` with `purge` / `tombstone` / `archive` / `crypto_shred`, `taodb_invalidate` with `retract`, or `DELETE /v2/memories/:id`) and remove backups. **Purge is physical deletion from the live store; backups (including `taodb.redb.v1.bak`), Docker volumes/snapshots, disk or SSD remnants, and any exported files may retain copies.** `crypto_shred` is experimental and not a compliance-grade erasure certificate.
- **Location and retention:** you choose where the data root lives, how long backups are kept, and whether data crosses borders. The vendor receives none of it.
- **Logs and monitoring:** server stdout/stderr and your reverse proxy/container logs are yours to configure and retain. Avoid logging tokens or memory content in proxies and monitoring.
- **License file:** the key (including the `subject` identifier) is stored in `<data-root>/license.key`, or supplied via environment variables. The subject is visible to authenticated users through `GET /v1/license` and to anyone who can read the data directory. Use a company name or other non-sensitive identifier as the license subject.

## Encryption, Audit and Erasure Limits

- **At rest:** storage is plaintext JSON envelopes in redb **unless** you set `TAODB_MASTER_KEY`. With it, records are sealed with a self-composed HMAC-SHA256 + SHA-256-CTR scheme (`sha256-ctr-hmac-v1`) that has **not** been third-party audited. The master key is derived from the environment value via a single SHA-256 (not a slow KDF); losing it makes sealed records unreadable. Experimental — do not treat it as a compliance control.
- **Audit:** per-store audit and the tenant audit JSONL are append-only hash chains; they store metadata and content hashes, not memory text. They are tamper-evident, not tamper-proof against an attacker who rewrites the whole chain and head; keep external anchors if you need stronger evidence. Audit logs may still reveal who did what and when, so protect them like operational data.
- **Crypto-shred:** `taodb_forget(mode="crypto_shred")` requires `TAODB_MASTER_KEY`; it destroys the record's wrapped key and ciphertext so the content is unrecoverable **from the live sealed data**. redb pages, backups and old ciphertext may still exist. It is not a guarantee of physical erasure and not a compliance-grade erasure certificate.
- **Backups:** backups retain pre-purge content (and ciphertext if sealed). Protect and expire backups according to your own policy.

## Third Parties

- **DSH / DeepSeek Harness:** when you use the DSH bundle or host plugin, DSH runs the local taodb binary and includes brief/recall output in the session context. DSH's own data practices are governed by its policies and the settings of the installation you use.
- **Model providers:** the LLM that reads taodb output is provided by you (or your host). Memories and briefs that enter the model context are processed under that provider's terms. taodb does not call any model provider.
- **Container registry / package hosts / GitHub:** pulling images, installing binaries or browsing the repository is governed by those services' policies and exposes only what any download does (for example, your IP to the host).
- **No data sharing by the vendor:** the taodb project has no server that receives your data. If you contact us through GitHub Discussions or Issues, GitHub's terms apply and anything you post is public — do not include secrets or personal data.

## Your Choices

- Run entirely offline with MCP stdio; never start the HTTP server or enable DSH host injection.
- Choose the data root with `--data`; keep it on storage you control.
- Delete data with the forgetting ladder and remove the data directory and backups; export with `taodb export` before deleting.
- On HTTP: deactivate users, revoke shares and teams, delete projects; review team and tenant audit logs.
- On DSH: uninstall or disable the plugin; the agent can still use the MCP tools directly.
- Remove the license file/env variables to return to community; no data is deleted by expiry.

## Contact

Privacy questions and requests: `[CONTACT NAME / EMAIL — TO BE FILLED BEFORE RELEASE]`. Until then, use the repository's [GitHub Issues](https://github.com/taodbhip/taodb/issues) for non-sensitive questions; do not post personal data or secrets there. Security reports: see [SECURITY.md](SECURITY.md).

## Changes

This statement describes v2.1.0 and may change in future releases and as the software changes. Material changes will be recorded in the repository (for example in [CHANGELOG.md](CHANGELOG.md) or this file). If a future version adds telemetry, network calls, or a hosted service, it will be opt-in and disclosed here first — the current code does none of those.

---

**See also:** [COMMERCIAL.md](COMMERCIAL.md) · [TERMS.md](TERMS.md) · [Pricing (English)](docs/en/pricing.md) · [定价（中文）](docs/zh/pricing.md) · [Deploy](docs/en/deploy.md) · [Security Policy](SECURITY.md) · [Architecture and Boundaries](docs/en/b-lite.md)
