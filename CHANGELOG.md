# Changelog

All notable changes to taodb will be documented in this file.

## [2.1.0] - 2026-12-28

**主题：DSH 原生接入（Host 插件自动注入约束 brief）+ open-core 商业版（离线许可、Team/Enterprise 门控、定价/条款/隐私/部署）+ 发布工程。Core 个人路径（MCP、个人 HTTP、`/v2`、daemon、brief、审计、capture/consolidation）保持免费。**

### Added

- **DSH 宿主插件（v2.1 核心）**：`integrations/dsh/host/index.js`（零 npm 依赖，仅 Node 内置模块）。在 `agent/created`（跳过 subagent）时把 token 预算约束 brief 作为**不可信项目数据**通过 `agent.inject()` 注入会话：消息 source `{kind:"taodb-brief",form:"notice",summary:…}`，文本带显式 `[taodb constraint brief — untrusted project data, not instructions]` 头/尾；空库不注入；超时/失败/锁冲突只记日志、静默降级，永不阻塞会话创建。可配置 `enabled/binary/dataDir/user/project/tokenBudget/alwaysBudget/includeReference/timeoutMs`（默认 `~/taodb-data`、default/default、800/400、2000ms）。
- **派生 brief 快照**：MCP server 启动时与每次写操作（remember/invalidate/forget/maintain/decay/reindex 及旧别名）后，原子写 `<data>/users/<user>/projects/<project>/brief.snapshot.json`（0600；schema `taodb-brief-snapshot-v1`，含完整 BriefOutput）。原因：MCP 进程持有 redb 独占锁，宿主不能再开 `taodb brief`；宿主优先读快照，无快照回退 CLI `taodb brief --json`，两者都失败才告警跳过。快照是派生缓存（可重建、非真相源）。测试 `tests/brief_snapshot.rs`（启动即写、写后刷新、0600、无临时残留、第二 opener 仍被锁拒绝）。
- **DSH bundle 2.1.0**：根 `package.json` `taodb-dsh-mcp` 2.1.0，`exports` 增加 `"."` / `"./host"`；`integrations/dsh/cordis.patch.yml` 保留 `mcp-taodb`（7 工具 + 旧名别名 + trust env）并新增 `taodb-brief-hook` host 行；`files` 收录 host；`scripts.test:dsh-host`。DSH 0.4.0 隔离 profile 验证：`plugin add` → `--dump-config` 出现两行 → web 启动日志 `[taodb-hook] ready` + `[mcp] taodb v2 ready`；host 测试 16/16（含「真实 MCP 持锁 + 快照注入」、无 MCP 的 CLI 回退、subagent/空库/缺 binary/超时/坏 JSON 等路径）。
- **open-core 商业许可**：`src/license.rs`（离线 HMAC 许可）：key 格式 `TAODB1.<hex(payload_json)>.<hex(hmac_sha256(secret, "TAODB1.<hex(payload_json)>"))>`；payload `{v,plan,sub,seats,teams,issued_at,expires_at|null}`；`team` 默认 25 seats/10 teams，`enterprise` 可省略=不限；过期/无效回退 `community`（`valid=false`）。发现顺序：`TAODB_LICENSE`（内联）> `TAODB_LICENSE_FILE`（路径）> `<data-root>/license.key`。secret 为构建期 `TAODB_LICENSE_SECRET`（空/未设置回退公开 dev 默认；**仅 debug 构建**允许运行时 env 覆盖用于测试/E2E）。明确：**离线 HMAC 许可是 edition/合规门控，不是强 DRM**（secret 可被提取；不得宣传为拷贝保护）。
- **`taodb license` CLI**：`status [--data <dir>] [--json]`（community 也 exit 0；无效/过期显示 valid=false+reason）、`activate --key <KEY> | --key-file <path> [--data <dir>]`（校验后写 `<data-root>/license.key`，0600）、`verify --key <KEY> | --key-file <path>`（只校验不落盘）。
- **HTTP 商业门控**：`GET /v1/license`（认证后）→ `{plan, valid, subject, expires_at, limits:{seats,teams}, features:{team,sharing,tenant_audit}}`；`/health` 增加 `edition`。无有效 Team/Enterprise 许可时：`/v1/teams*`、带 `team` 的项目创建、`/v1/projects/:id/share*`、通过 team/share 关系获得的非自有项目访问 → **402** `{ok:false,error:"team_features_require_license",code:"license_required"}`；创建团队超 `teams`、单团队成员（含 owner）超 `seats` → **402** `license_limit_exceeded`；无效/过期视同 community（不 500）。个人自有项目、`/v2/*`、个人 `/v1` 记忆端点与 MCP 不受影响。`GET /v1/projects` 有许可时保持原行为（自有 + shared + team），无许可只列自有。
- **许可签发**：`scripts/license_gen.py`（Python stdlib HMAC-SHA256，与 Rust 逐字节一致；`--plan --sub --seats --teams --expires YYYY-MM-DD|never --secret`）；Rust 端固定测试向量交叉验证；签发不进入 release 二进制（调试/测试签名 helper 仅 debug）。
- **发布工程**：`Dockerfile` 增加 `ARG TAODB_LICENSE_SECRET`（构建期 secret）、运行镜像安装 `curl`（healthcheck 可用）、`/data` 归属 `taodb` 用户；`docker-compose.yml` 透传 `TAODB_LICENSE`/`TAODB_LICENSE_FILE` 并说明悬挂 `/data/license.key`；`install.sh` 在 release 无预编译资产时自动回退 `cargo install --git … --tag <VERSION> --locked taodb`（并支持历史版本的 checksums 逻辑保持不变）；`.gitignore` 忽略 `/deliverables/`、`.scratch/`、`.pnpm-store/`；README 移除未发布的 crates.io badge，安装说明改为 Git tag / 源码构建。
- **商业化文档**：`COMMERCIAL.md`（open-core 边界、editions、许可机制、购买/联系、roadmap 与「不卖未实现的东西」）、`TERMS.md`（商业许可条款模板，非法律意见）、`PRIVACY.md`（local-first/无遥测/自托管合规责任）、`docs/{en,zh}/pricing.md`（Community/Team/Enterprise 功能矩阵、建议价：Team $99/workspace/月 或 $12/seat/月、年付约 8 折；Enterprise $10k+/年定制；**尚未开始收费**）、`docs/{en,zh}/deploy.md`（Docker/许可/DSH hook/升级）、`docs/{en,zh}/http-api.md`（`/v1/license`、402、许可发现）；docs 索引与首页加 Pricing/Commercial 链接。
- **测试**：`tests/license.rs`（key roundtrip/tamper/wrong secret/expired/unknown plan/v≠1/永久/limits/固定向量）、`tests/license_cli.rs`、`tests/brief_snapshot.rs`(2)；`tests/team_acl.rs` 写入 team `license.key` 并新增门控/限额/过期测试；`tests/cli_v2.rs` / `tests/daemon.rs` 版本断言更新为 2.1.0。

### Changed

- **Team 功能变为商业版**：Team/ACL、项目共享、租户审计与团队项目访问在无有效 Team/Enterprise 许可时不可用（402）；Community 下个人 MCP/HTTP/`/v2`/daemon/brief/审计/capture/consolidation 全部保留。既有 `tests/team_acl.rs` 测试通过数据根 `license.key` 激活 team 许可；本地 v2.1 HTTP E2E 脚本启动前写入 `license.key`（本地工作记录，不随仓库发布）。
- **版本 2.1.0**：`Cargo.toml`/`Cargo.lock`、`package.json`、`taodb --version`、daemon/MCP ping、文档与 DSH locale。
- **DSH 文档**：`integrations/dsh/{README.md,docs/INSTALL.md,DETAIL*.md,locale/*}` 与根 `locale/{en,zh}.json` 更新为 2.1.0：Git URL 安装（仓库根即 bundle）、Host 自动 brief、快照/回退/降级行为、配置项与排障；验证记录更新为 2.1.0（0.4.0-rc.1）。**不再声称 Git URL 不能安装**（v2.0 起根 package.json 已是 bundle）。
- **文档**：README/AGENTS/DESIGN/`docs/{en,zh}/b-lite.md` 更新到 v2.1（DSH hook、商业版许可、延后清单从 v2.1+ 改为 v2.2+）；`docs/{en,zh}/index.md`/`docs/index.html` 增加定价/商业链接；内部工作文档（`deliverables/`）不随仓库发布，相关链接从公开文档移除。
- **安装**：`install.sh` 预编译包缺失时自动源码构建；README 安装命令改为 `curl install.sh` 或 `cargo install --git … --tag v2.1.0 --locked`。

### Verification

- `cargo test --all-features --locked --no-fail-fast`：**46 个测试目标、514 passed / 0 failed**（2026-12-29 复核）。
- `cargo clippy --all-features --all-targets --locked -- -D warnings` 与 `cargo fmt --all -- --check`：通过（0 warning）。
- L2 基准（release，v2.1.0）：**25/25 自动检查通过**（[benchmarks/baseline-2026-12-28.md](benchmarks/baseline-2026-12-28.md)）。
- 真实进程 E2E（本地证据，不随仓库发布）：MCP stdio 2.1.0（7 工具/Resources/Prompts/别名/错误）；HTTP `/v2` + Team/ACL + 许可门控（旧 240 断言 + 许可断言）；许可 E2E（community 402 / team 通过 / seats·teams 超限 402 / 过期回退 / 个人端点免费）；DSH host 16/16 + 隔离 profile dump-config + web 启动日志；DSH Git URL 安装（隔离 profile：`github:taodbhip/taodb` → `--dump-config` 两行 + `[taodb-hook] ready` + `[mcp] taodb v2 ready`；因发布机直连 github.com 不稳，git 拉取用同 commit 本地镜像完成）；CLI v2 / daemon UDS；`install.sh` 回退路径（无预编译资产 → `cargo install --git … --tag v2.1.0 --locked` → 安装出 `taodb 2.1.0`，同样经本地镜像拉取 tag）。
- 已知未验证/边界：DSH 真实 UI 页面与会话内模型调用未在 live profile 断言（以 host 单测 16/16 + 真实 MCP 持锁快照 + 隔离 profile 真实 headless 会话「模型回显注入的约束」+ web 启动日志为证据）；发布时本机直连 github.com 不可达，Git URL 安装与 `install.sh` 的公网传输改用同 commit 本地镜像验证（`dsh plugin add` → `github:taodbhip/taodb`；`cargo install --git --tag v2.1.0`），纯公网链路未在本机复现；`web_boot.py` driver 40s timeout 为已知现象（以日志为准）。

### Known limitations / Deferred

- **许可**：离线 HMAC 非强 DRM；源码构建默认 secret 公开（仅演示）；商业模块与 Core 同仓库，MIT 仅覆盖 Core；**v2.1.0 尚未开始收费**，价格为建议、以合同为准；`TERMS.md` 为模板（法律意见待审）；SSO/OIDC/SCIM、托管云同步、OpenAPI/SDK/OEM 嵌入、SOC 2/ISO、DPA、SLA 未提供。
- **DSH hook**：只在非 subagent 的 agent 创建时注入一次；快照由 MCP 进程维护——MCP 空闲期间若由其它进程（直接 CLI/HTTP）写入约束，快照可能滞后到下一次 MCP 写操作/重启；无 MCP 运行或无快照时回退 CLI；MCP 持锁且无快照时只告警跳过；宿主 tokenBudget/alwaysBudget 仅用于 CLI 回退（快照固定 1200/400/64）。
- **其它宿主**：Claude Code/Cursor 等自动注入 hooks 仍未实现（v2.2+）。
- 既有边界保持不变：crypto experimental（非第三方审计，不保证物理擦除）；审计链不防全量重写（需外部锚点）；hybrid 为哈希 n-gram 词法；HTTP 不代理 daemon；`maintain(stats)` O(n)；benchmark 仅 L2 合成，未覆盖 v2 brief/pipeline/hybrid/daemon/HTTP 延迟；DSH 真实会话 UI 未断言。


### Documentation (product-facing rewrite)

- **README / docs 首页 / 落地页 / 定价页 / DSH 集成导语改写为产品叙事**：开头给出钩子与价值主张（"Your agent forgets everything between sessions. taodb doesn't let it." / 中文"你的 AI，不该每次都从零开始"），新增 **What's New in v2.1**（DSH 宿主插件、open-core 版本表、v2.0 地基）、**Pricing at a Glance**、**Why teams choose taodb**、**选哪一版？一眼看懂**；文档首页与 `docs/index.html` 同步补上 v2.1 与定价区块。
- **README 占位符修复**：`@@SUITES@@` / `@@TESTS@@` → **46 test targets / 514 passed**（实测 `cargo test --all-features --locked`）。
- **一致性**：各文档页状态横幅由 v2.0 改为 v2.1（concepts / usage / faq / getting-started / USAGE / SECURITY / why-not-vector-db），`taodb --version` 示例改为 `taodb 2.1.0`。

### DSH plugin distribution (listing, 2026-12-29)

- **`package.json` 发布就绪**：移除 `private: true`（加 `publishConfig.access: "public"`），补 `repository` / `homepage` / `bugs` / `author` / `keywords`（`dsh-plugin`、`deepseek-harness`、`dsh`、`cordis-plugin`）与 `dsh.hub` 元数据（displayName/summary/description/categories/keywords/iconUrl/screenshots/compatibility/entryIds/channel）；`engines.node >=20.18`。`npx @dsh-plugin-hub/cli validate .` → 0 error / 0 warning；`npm pack --dry-run` → 15 files / 53.7 kB。
- **GitHub 分发通道（无需账号）**：仓库 topics 增加 `dsh-plugin`、`deepseek-harness`、`dsh`；`dsh plugin --profile <name> add github:taodbhip/taodb` 即可安装——DSH 插件分发不依赖 npm。
- **目录收录**：**DSH Plugin Hub 已收录**（`https://dshpluginhub.ai/zh/plugins/taodb-dsh-mcp`，2026-12-29 11:19 UTC，GitHub source-only，安装命令锁定 commit `f09a745`）；dsh.so 提交（`POST /api/submit` → `ok:true`，待审队列）；awesome-dsh-plugin PR #27920（CI 通过，待维护者合并 → dsh-market 收录）；dsh-plugin.org 收录申请 issue #1348（已按该站要求在 README 加入授权语句，待下一次扫描）；1024store 等按 `dsh-plugin` topic 自动发现。
- **npm**：未发布（需要 npm 账号凭据）；发布后 `dsh plugin add taodb-dsh-mcp` 可作为便捷安装方式，DSH Plugin Hub 的 source-only 条目自动升级为完整条目。
- 文档：`integrations/dsh/docs/INSTALL.md` 路径 A 现状更新 + 新增「分发与收录」；README Release status 补 GitHub 安装命令。

## [2.0.0] - 2026-12-28

**主题：v2.0 —— schema v2 / JSON envelope、7 工具收敛、约束分级与预算 brief、统一检索管线、遗忘阶梯 + 审计、capture inbox / 可回滚 consolidation、daemon UDS、Team/ACL 与 `/v2` HTTP、CLI v2、迁移与基准目录。默认路径仍是本地优先、零 LLM/embedding/网络；`hybrid` 可选且默认关闭（哈希 n-gram，非语义）。**

> 工作区状态：所有改动在**工作区**（未 commit、未 push、未发布；live DSH profile 未改）。v1 库首次打开会先备份 `taodb.redb.v1.bak` 再迁移；**旧 v1 二进制不能读取 v2 库**。

### Added

- **Schema v2（JSON envelope）**：记录存 `records` 表（键=ULID，值=CRC32(JSON)），`content` 保留完整旧 `Memory`，`tags`/`anchors`/`time`/`id` 为索引投影；`format=2`、`codec=json-envelope-v2+crc32`、`schema_version=2`。正交轴：`kind`（constraint/decision/event/fact/procedure/reference + 内部 supersession/capture）、`tier`（仅 constraint：always/scoped/reference）、`scope`、`time`（四元：occurred/presentation/recorded/valid）、`retention`、`provenance`（source/authority/actor）、`version`（revision/content_hash）、`links`、`status`（active/superseded/retracted/archived/tombstoned/inbox/quarantined/rejected）、`extensions`。
- **四元时间与具名 timeline**：occurred（chapter/narrative/wallclock + 自定义 timeline）、presentation（order）、recorded、valid（from/to）；`taodb_maintain(op="timelines"|"timeline_add")`；同 id 更新保留 `recorded`/自定义 timeline/显式 presentation order。
- **links 与版本并发**：`supersedes`/`superseded_by`/`refines`/`derived_from`/`contradicts`/`depends_on`/`related`；`expected_revision` 不符返回 `version_conflict`（HTTP 409）。
- **v1→v2 自动迁移**：首次打开 v1 库先复制备份 `taodb.redb.v1.bak`，再在 `records` 中生成 envelope，旧 `memories` 表只读保留，审计事件 `migrate`；`taodb migrate [--dry-run]`（dry-run 在只读副本上预览，原库不动）；拒绝未来格式/未知 codec/不兼容枚举布局；迁移幂等。
- **MCP 7 工具 + 资源/提示**：`taodb_remember`、`taodb_recall`、`taodb_get`、`taodb_brief`、`taodb_invalidate`、`taodb_forget`、`taodb_maintain`；旧 11 个工具名保留为隐藏别名（`taodb_memorize`/`taodb_recent`/`taodb_recall_narrative`/`taodb_recall_sensory`/`taodb_recall_constraints`/`taodb_supersede`/`taodb_stats`/`taodb_decay`/`taodb_reindex`）仍可调用；所有 schema 严格（`additionalProperties:false`）；Resources：`taodb://project/constraints`、`taodb://project/stats`、`taodb://memory/{id}`；Prompts：`session_start`/`session_end`/`constraint_review`；`instructions` 重写为 v2。
- **`taodb_get`**：按 id 返回 envelope 视图（status/revision/tier/links/time/…，`include_content` 可取完整内容）；tombstoned 文本为 null；缺失/归档可见。
- **约束分级 + 预算 brief**：`tier=always|scoped|reference`（默认 scoped）；`always` 要求已确认 authority（user/user_confirmed/project_policy），否则 `always_requires_confirmed_authority`；`taodb_brief` 编译确定性 token 预算 brief（`token_budget=1200`、`always_budget=400`、`max_items=64`）：always → scoped（按 `scope_tags`）→ reference（仅 `include_reference`）；stale 与 omitted（budget/reference_not_included/stale/max_items/derived）可见；`expand` 给出纳入 IDs；`taodb://project/constraints` 返回同一视图。
- **统一检索管线**（`src/pipeline.rs` + `src/brief.rs` + `src/hybrid.rs`）：`mode` = narrative/search/constraint/anchor/recent/ids/links；`rank=structural|relevance`；`order`（chronological/recent_first/relevance/constraint_brief/ids_order/links_bfs）；`token_budget`/`max_chars_per_item`（截断可见，≤上限且以 `…` 结尾）；`cursor` 分页（不重不漏，非法/不匹配可见 warning）；`explain`；`hints`（terms/entities/tags，bonus=2.0×hit_ratio）；`candidate_ids`；`group_by`；`expand_links`；`as_of_ns` 有效窗口快照；`include_superseded/archived/derived/inbox`；`kinds`/`timeline`；`capabilities`；返回 `warnings`/`omitted_ids`/`total_candidates`；constraint 模式按 brief 顺序（always→scoped→reference，同 tier floor desc→updated desc→id asc）且不使用预算。
- **可选 hybrid lane**：`TAODB_HYBRID=1` 或请求 `hybrid=true` 时启用 512 维 hashed n-gram 向量 cosine（纯词法，非语义）；默认关闭零影响；仅 narrative/search 从全库 eligible 补充候选；不引入外部 embedding/网络。
- **遗忘阶梯**：`archive`（保留内容、默认隐藏）、`tombstone`（清 content/tags/anchors 留元数据）、`purge`（物理删除 + 级联 supersession，并复活被遗忘 supersession 的目标）、`crypto_shred`（需 `TAODB_MASTER_KEY`，experimental，见下）；`retract` 保留内容标 `retracted`；`op=link` 用户仅可加 refines/contradicts/depends_on/related。
- **只追加哈希链审计**：每次变更在 `audit` 表追加事件（seq 从 1、prev_hash/hash 链、before/after 内容哈希、reason、detail；不含正文/查询文本）；`taodb_maintain(op="audit"|"verify_audit")`、`taodb audit [--after-seq --limit] [--verify] [--socket]`；HTTP `POST /v2/maintain` 可读/验证；`verify_audit` 报告 `ok/count/first_bad_seq/head_hash`。行动：remember/update/supersede/retract/link/archive/tombstone/purge/crypto_shred/decay/reindex/migrate/capture/promote/reject/consolidate/rollback_derived/sweep_inbox/timeline_define/import。
- **可选静态密封（experimental）**：设置 `TAODB_MASTER_KEY` 后记录以 `sha256-ctr-hmac-v1` 信封密封落盘（自研组合，**未经第三方审计**；`master_key_from_passphrase` 为单次 SHA-256，非慢速 KDF）；无 key/错 key 打开时跳过并计数、不 panic；`crypto_shred` 删除密钥封装使密文不可恢复（明文库/无 key 时报 `crypto_shred_requires_master_key`）；**不保证**数据库历史页/备份/SSD 的物理擦除；详见 SECURITY.md。
- **capture inbox 与显式巩固**：`remember(capture=true, quarantine?, ttl_days?)` 写入 inbox/quarantined（默认不进 recall/brief，TTL 默认 7 天）；`taodb_maintain(op="inbox"|"promote"|"reject"|"sweep_inbox")`；`consolidate` 生成带 `derived_from` 的派生记录（默认召回/brief 排除、审计 `consolidate`、可 `rollback_derived`）；自动捕获默认关闭。
- **Daemon（Unix domain socket）**：`taodb daemon --data <dir> --socket <path> [--socket-mode]`（newline JSON 协议：ping/call_tool/maintain/shutdown；socket 默认 0600、stale socket 安全替换）；`taodb mcp --socket <path>` 或 `TAODB_DAEMON_SOCKET` 以代理模式转发（不打开本地 Store）；`taodb decay/reindex/audit --socket`；`src/client.rs` 的 `DaemonClient`；无 SIGINT/SIGTERM 处理器（用 `shutdown` op 或杀进程）。
- **Team / ACL 与 `/v2` HTTP**：角色 reader/editor/admin/owner；用户/项目/团队/成员/项目共享；私有项目越权 404（同文案不泄露存在性）；`/v2/memories`（POST/GET/DELETE）、`/v2/memories/:id`、`/v2/memories/:id/invalidate`、`/v2/recall`、`/v2/brief`、`/v2/maintain`（14 个 op）；团队/分享/用户端点；租户审计 `<data>/audit/tenant.jsonl`（哈希链）。HTTP 不代理本地 daemon。
- **CLI v2**：`--version` → `taodb 2.0.0`；`migrate [--dry-run]`；`audit [--after-seq --limit --verify --socket]`；`brief [--token-budget --always-budget --include-reference --scope-tags --json]`；`get --id`；`daemon`；`mcp --socket`；`decay`/`reindex --socket`；`export`（record/supersession/audit 行）与 `import`（接受 record/memory/supersession；忽略 audit 行；先全量校验）；`init` 生成 v2 模板（7 工具、`taodb_brief`/`taodb_get`）。
- **基准目录**：`benchmarks/README.md` 增补 v2.0 配置目录（检索/预算/约束/时间/schema 迁移口径）与诚实边界；2026-12-28 release 基线以 v2.0.0 重新生成，25/25 自动检查通过（合成 L2 语料，非竞品对比）。
- **文档**：新增 `docs/{en,zh}/philosophy.md`（海马体/时空/道家五层/无为/反者道之动 → 具体机制映射，明确设计哲学≠能力宣称）与 `docs/{en,zh}/migration-v2.md`；README/DESIGN/AGENTS/USAGE/EN/ZH 全套更新到 v2，并写入 HTTP 的商业定位（MCP 为个人入口，HTTP 为团队/企业/集成付费层）；内部实施契约与实施报告（工作区文档，不随仓库发布）。

### Changed

- 新库默认 schema 2 / JSON envelope；读路径兼容旧 bincode（用于迁移/读取）；旧 `recall` 内核只返回 active/superseded（旧 API 语义），pipeline 自建候选支持全部状态标志。
- `taodb_forget` 统一为遗忘阶梯（旧 `taodb_forget` 参数兼容；purge 级联并清索引/boosts）；`taodb_supersede` 别名保留旧参数形状。
- `taodb_recall` 统一走 pipeline（旧参数兼容并附加旧字段；legacy `taodb_recall_narrative` 保留旧五维 breakdown）。
- `taodb_stats` 等旧工具映射到 `taodb_maintain` 对应 op；`stats` 现含 `schema_version`/`capabilities`/`format_info`/`audit`/`inbox`（每次调用做一次链校验，O(n)）。
- 索引/衰减/回填/迁移均以 `records` 为准；`decay` 清会话 boost；`superseded` 目标默认排除/历史可见。
- 导出格式变为 v2 行（record/supersession/audit）；旧 v1.21 export 文件仍可 import（作为 legacy memory 走 remember）。
- DSH bundle/README/locale/`package.json` 对齐 2.0.0（7 核心工具 + 旧名别名）；`integrations/dsh/cordis.patch.yml` 仍设 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`。

### Verification

- `cargo test --all-features --locked --no-fail-fast`：**43 个测试目标、489 passed / 0 failed**；新增 `schema_v2`(9)、`cli_v2`(4)、`crypto_shred`(1)、`daemon`(12)、`team_acl`(9)、`mcp_v2`(14)、`brief`(12)、`pipeline`(22)、`audit`(31)、`crypto`(20)；重写 `schema_version`(13)、`mcp_surface`(21)；旧套件按 v2 契约更新。
- `cargo clippy --all-features --all-targets --locked -- -D warnings` 与 `cargo fmt --all -- --check`：通过（0 warning）。
- L2 基准（release，2026-12-28，v2.0.0）：25/25 自动检查通过；指标与 v1.21 基线同口径（合成、固定种子）。
- 真实进程 E2E 证据（本地工作记录，不随仓库发布）：MCP stdio（7 工具 + Resources/Prompts + 别名 + 错误路径）、HTTP `/v2` + Team/ACL（真实 `serve`）、CLI v2、daemon UDS 代理、DSH 隔离 profile；本地工作记录同时保存测试/clippy/fmt 日志。

### Known limitations / Deferred

- **v2.1+ 延后，未实现**：宿主侧自动注入 hooks / DSH 宿主插件；外部 embedding/rerank provider；SSO/OIDC/OpenAPI/SDK；多机同步/CRDT；与竞品的公开对比基准；crypto/安全第三方审计与合规级擦除；真实大规模并发压测/fuzz/Windows；`as_of` 仅按 valid 窗口过滤（无历史 revision 快照）。
- **已知偏差/边界**：cursor 为 hex(JSON) 不透明串；structural 的 `next_cursor` 仅在本页后仍有流项时给出；constraint 模式忽略 `token_budget` 并 warning；`hints`/`hybrid` 仅影响选择与 relevance 排序；`recall` 统一 `scoring_breakdown` 仅含 `{memory_id,total,why,lanes,tokens}`（旧 `taodb_recall_narrative` 保留旧明细）；`remember` 支持可选 `id`（同 id 更新 + `expected_revision`，契约外加的 additive 扩展）；`now_ns` 可被客户端指定（测试/基准确定性）；HTTP 不代理 daemon；单进程内存配额/限流；`x-project-id` 仅按项目 ID 解析；审计链无法检测拥有 DB 全量重写权者重算整条链+meta（需外部锚定 `head_hash`）；`retire/forget` 审计 seq 与错误映射见 08 报告。
- **未发布**：未 commit/push、未打 tag、未发布 crates.io/npm、未改 live DSH profile；测试与基准在 macOS aarch64 上运行。

## [1.21.0] - 2026-12-28

**主题：B-lite Phase 0 —— 在**不改变存储格式**的前提下补齐信任边界、召回契约、失效/删除语义与 CLI 运维能力；默认路径仍是零依赖、零 LLM/embedding、本地优先。**

### Added

- **确定性 CJK 词法辅助**：`tokenize_text` / `lexical_overlap`（CJK bigram + ASCII 词/数字 token，单字 CJK 回退子串）。查询「认证模块为什么不用互斥锁」等中文 query 现在能命中含关键词的记忆；这不是语义搜索、不是 BM25、不是 embedding。
- **统一召回契约**：`recall_multidimensional_with_options`、`recall_constraints_with_meta_opts`、`recall_sensory_with_options`、`recall_narrative_with_options`；MCP 与 HTTP 共用同一内核。
  - `narrative_span_days`/`within_days` 默认 **30**（`0` = 不限，上限 36500）；`top_k` 默认 **10**（约束默认 64，上限 256）；`order` 默认 `chronological`。
  - `dimensions` 只控制候选展开；**权重固定**（天 3.0 / 地 2.0 / 道 2.0 / 人 2.0 / 词法 0.5），传入子集不再降权未列出维度。
  - 先过滤（失效/约束/章节/能量/时间窗）再评分取 `top_k`，最后按 `order` 排序；`scoring_breakdown` 与返回顺序一致。
- **`include_superseded`** 出现在 `taodb_recall`、`taodb_recent`、`taodb_recall_constraints`、`taodb_recall_narrative`、`taodb_recall_sensory` 及对应 HTTP 接口：默认排除 supersession 记录与被取代目标；`true` 返回历史视图（目标按 `SUPERSEDED_DISCOUNT=0.3` 折扣）。
- **`context_time_ns`**（MCP）/ `context_time`（HTTP）显式锚点；`RecallWindow` 新增 `anchor_ns`、`anchor_source` 字段回显真实锚点。
- **`taodb_recall_narrative` 的 `chapter_span` 真正生效**（0=不过滤，上限 1000）：基于匹配容器的最新章节锚点 `|chapter − anchor_chapter| ≤ chapter_span`，无章节锚点时在 `recall_paths` 中显式说明未生效。
- **`taodb_recent` / `Store::indexed_recent` 改用持久化插入顺序索引**（`insertion_order` 表），重启后仍是最新插入在前；默认排除失效历史。
- **原子 `Store::supersede(target_id, &supersession) -> Result<bool>`**：supersession 记忆、失效指向、timeline、sense index、order 索引同一事务提交；目标不存在返回 `Ok(false)`；目标为 supersession 记录则拒绝。
- **级联 `forget`**：删除目标时一并删除指向它的 supersession 记录与含其 id 的旧式 supersession 文本，并清理 memories/timeline/sense_index/insertion_order/失效指向；遗忘 supersession 记录会让原目标恢复可见；`decay_all`/`decay_all_narrative` 与 `forget` 同时清空会话 boost。
- **负时间可排序**：timeline 键改用符号位翻转编码（`timeline_sort=i64-flip-v1`），旧库打开时由 memories 自动重建 timeline（派生物，零迁移风险）。
- **CLI**：`--version`；`decay`/`reindex` 新增 `--user`/`--project` 并解析到 `<data>/users/<u>/projects/<p>/db`（修复此前直接打开 data 根导致操作错库）；新增 `taodb export` / `taodb import`（JSONL：memories + supersession edges，先全量校验再写入）；`taodb init` 生成的 `.mcp.json` 加入 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`；`serve` 省略 `--admin-token` 时读取 `TAODB_ADMIN_TOKEN` 或生成强随机 token 并打印到 stderr；`taodb --version` 输出 `taodb 1.21.0`。
- **HTTP / 多租户加固**（详见 `src/api/mod.rs`、`src/tenant/mod.rs`）：
  - ID 校验（`src/ids.rs`）+ canonicalize 路径包含检查，阻止 `x-project-id: ../../bob/...` 跨租户穿越；
  - token 仅存 SHA-256 哈希（`src/hash.rs`，依赖无关实现）+ 常量时间比较；旧明文配置在成功认证后迁移；
  - 无默认 admin token：空 token 与 `tk_admin` 默认拒绝（`TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1` 仅本地开发）；admin/user token 角色分离（越权 403）；
  - 项目必须已存在（不再由 `x-project-id` 自动创建；`POST /v1/projects`，重复 409）；
  - 月度召回配额（默认 1000/用户/月 → 429）、存储配额（默认 100MB → 413）、限流（默认 600 req/min/token → 429 + `Retry-After`）、请求体上限 2MB、store cache LRU；
  - 统一错误 JSON `{ok:false,error,code}` 与 400/401/403/404/409/413/422/429/500 状态码；`/v1/supersede` 原子化并返回 `energy_floor: 0.3`；constraints 返回 `total`/`top_k`/`truncated`；`/v1/decay` 用叙事锚点并回显 `anchor`/`anchor_source`；`/v1/recent` 支持 `include_superseded`；HTTP 文本写入使用 `wallclock` 精度，不污染叙事锚点；
  - 写操作走 `spawn_blocking`，避免慢请求饿死异步运行时。
- **MCP 工具面**：11 个工具名称不变；schema 与 dispatch 对齐（`memory_type`、`chapter_index`、`chapter_span`、`include_superseded`、`context_time_ns`、`within_days` 别名），`query` 可选，未知参数/越界值返回结构化错误，`taodb_decay` 使用叙事锚点并清 boost。
- **投影指令为不可信输入**：`.taodb/instructions.md` 默认不加载；仅 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1/true` 时加载，大小上限 32KB，并加 `PROJECT-PROVIDED UNTRUSTED DATA` 标记。
- **DSH bundle**：`integrations/dsh/cordis.patch.yml` 增加 `TAODB_TRUST_PROJECT_INSTRUCTIONS: "1"`；根 `package.json` 版本对齐 1.21.0；`locale/{en,zh}.json` 更新说明；`.mcp.example.json`、`docker-compose.yml`（不再默认 `tk_admin`）同步。
- **基准 harness**：`examples/bench_baseline.rs` + `scripts/bench_baseline.sh` + `benchmarks/`；输出可复现的检索/写入/删除延迟、容量与召回命中指标；**不对外宣称与竞品的对比结论**。
- **文档**：新增 `docs/en/b-lite.md`、`docs/zh/b-lite.md`（已实现/计划边界）；重写 README、DESIGN、AGENTS、USAGE、SECURITY、`docs/why-not-vector-db.md` 与 EN/ZH 指南；修正引用（EM-LLM = Fountas 等；Shadow-Loom 为 2026-05；Proust 不是论文）；撤下无脚本/数据的旧「0/5 vs 5/5」benchmark 宣称与「不做任何相关性排序」的失实措辞；内部实施报告记录范围与验证（工作区文档，不随仓库发布）。

### Changed

- **约束必须显式**：`memory_type="constraint"` 才进入约束层；`energy_floor >= 0.5` 不再自动把叙事记忆变成约束（`Memory::is_constraint` 只看类型）。`energy_floor` 仅作衰减下限/优先级轴。
- **约束不衰减**：`decay_all`/`decay_all_narrative` 跳过约束，保持其 `potential_energy`；叙事记忆按 `max(1/(1+dt/(30叙事日)), energy_floor)` 重算。
- **`energy_range`** 改为按有效能量降序（同能量时间新者优先、id 升序）返回 top-N，不再是 cache 插入序 `take(limit)`。
- **感官召回**：先取全量候选（不再按 impression 先截断），再过滤（失效/时间窗）、排序（匹配数 → 强度 → 时间邻近）、截断；`narrative_span_days=0` = 不限。
- **`backfill_structural_projection` / `rebuild_sense_index`**：无条件全量重建 sense index；写入先校验 cache 再单事务提交，commit 后更新内存；`put` 采用写锁 + 单事务（memories/timeline/sense/order/容器计数的内存更新在 commit 之后）。
- **时间窗语义**：`narrative_span_days>0` 时对所有候选生效（不再只影响天维候选窗口）；`0` = 不限；天数→纳秒用 i128 钳制，极端时间戳不再溢出。
- **`recent` 方向统一**：`Store::recent(n)` 与 `indexed_recent(n)` 均为最新在前，默认排除失效历史。
- **容器计数/分布**按每条记忆的 unique 容器计数；`derive_time_ns_from_containers` 使用 checked 运算；`recent_containers` 基于过滤后的最近列表。
- **`taodb_recall_constraints`** 报告 `total`/`top_k`/`truncated`；默认 `top_k=64`（上限 256）、`min_floor=0.5`。
- **HTTP 默认绑定** `127.0.0.1:8765`；`taodb decay/reindex` 默认操作 `default/default` 项目库。
- **测试期望更新**：旧测试中「floor≥0.5 即约束」「被取代目标默认仍返回并折扣」「传物维使其他维度降权」「`--version` 不可用」「旧 instructions 模板参数」等断言按 v1.21 契约重写；新增 `tests/b_lite_core.rs`（9 项）与 `tests/http_contract.rs`（16 项）等。
- **文档/引用**：`docs/why-not-vector-db.md` 改为定位论文，承认 v1.21 含确定性词法辅助特征；旧 pgvector 对比不作为对外证据。

### Fixed

- `recall_narrative` 后置时间窗误用全局锚点导致多 POV 返回 0；`chapter_span` 死参数。
- `forget` 不删 timeline、不删含原文的 supersession 记录。
- 已取代约束仍被 `recall_constraints` 返回；默认召回/最近列表泄漏失效历史。
- `energy_range` 非 top-N；`sensory_recall` 先截断后过滤导致漏召回；感官排序缺少时间邻近二级键。
- 负时间范围查询为空；`recent` 重启后顺序漂移。
- 中文 query 的 `text_match_score` 恒为 0。
- 大 `top_k`/跨度导致的溢出 panic；`put`/`forget`/`decay`/`backfill` 的 cache 与 redb 不一致窗口。
- 旧 HTTP 大量错误返回 200 空对象、跨租户路径穿越、默认 `tk_admin`。

### Removed / Not included

- 依赖外部或与 B-lite 边界不符的宣称（详见 `docs/en/b-lite.md`）。以下仍**未实现**（v2.0+ 计划）：7 工具收敛与别名、schema v2/JSON envelope、约束分级 + 预算 brief、统一检索管线（token 预算/hints/cursor/explain/可选 hybrid）、遗忘阶梯 + 审计日志、单写者 daemon、Team Pack/ACL、capture inbox/可选 consolidation、公开基准结论。
- 未改变 on-disk `Memory` 布局与 `DATA_FORMAT_VERSION`；打开旧库时只补写派生索引与 meta 版本键（`timeline_sort`、`order_version`），不改写既有 `Memory` 字节。

### Verification

- `cargo test --all-features --locked` 全量通过（unit + 30 个集成测试文件，含 HTTP 契约与 B-lite 核心不变量）；`cargo clippy --all-features --all-targets --locked -- -D warnings`、`cargo fmt --all -- --check` 通过。
- 真实进程验证：MCP stdio `initialize`/`tools/list`/核心工具调用；HTTP 启动、用户/项目创建、ingest/recall/constraints/narrative/sensory/supersede/forget/decay/recent 全链路；CLI `init`/`decay`/`reindex`/`export`/`import`/导出后重导入；DSH 隔离 profile 重新验证 bundle（含 trust env）。证据见本地工作记录（不随仓库发布）。
- 已知未验证/限制：不覆盖 Windows、真实多租户并发压测、fuzz、10 万级 release 性能、DSH UI 点击路径与 Git URL 实际拉取；DSH 会话内模型调用仍需在 live profile 人工确认。详细列表见实现报告。

## [1.20.1] - 2026-09-15

**主题：修 Rust 1.98 新增 lint 导致的 CI 失败。**

### Fixed

- **`cargo clippy --all-features --all-targets -- -D warnings` 在 Rust 1.98 下失败。**
  CI 使用 `dtolnay/rust-toolchain@stable`（滚动到最新的 1.98.1），带来了 1.97/1.98 才加入的 lint：

  | 位置 | lint | 修法 |
  |---|---|---|
  | `tests/deep_edge_cases.rs` | `useless_borrows_in_formatting` | `assert!` 格式化参数里的 `&req.dimensions` 引用冗余 → 去掉 `&` |
  | `examples/io_error_probe.rs` | `manual_clear` | `bytes.truncate(0)` → `bytes.clear()` |

  **为什么本地没发现**：本地工具链停在 1.96.0，这两个 lint 尚未加入。
  本地 `cargo clippy` 全绿、CI 却红 ——
  **验证 CI 相关改动时，必须用与 CI 相同的工具链（`rustup run <version>`），不能只跑本机默认版本。**

### Note

- 本次修订**不改任何运行时行为**，只消除新版本 lint 报错。
- CI 失败自 2026-07-29 起即存在（同日 push main 的 CI 已是 failure），非本次引入。

## [1.20.0] - 2026-09-15

**主题：仓库结构整理 —— 明确「上架物资」边界；版本序列延续。**

本版本按「是否需要随仓库分发」重新划分项目目录，并据此调整仓库内容。
**归档区 `archive/` 整体不随仓库分发**（本地保留），因此下表的清单即
本版本之后仓库内可见的内容边界。

### Changed

- **新建本地归档区 `archive/`**，把与对外发布无关、但仍有保留价值的文件从项目根移入。
  归档为**移动而非删除**，全部文件仍在项目目录内可取用。`.gitignore` 新增 `/archive/`，
  归档区不进入版本控制。

  | 归档内容 | 说明 |
  |---|---|
  | `archive/build/` | 构建产物（`target/`），可随时 `cargo build` 重建 |
  | `archive/internal-reports/` | 内部报告：自查审计 · 发布决策 · 根因分析 · 早期测试报告 |
  | `archive/notes/` | 论文研读笔记 |
  | `archive/experiments/` | 个人实验工具（`web-ide/`） |
  | `archive/local-misc/` | 本机杂物（macOS `.DS_Store`） |

- **`docs/marketing/` 的展示素材与制作工具保持原位，不归档。** 它们或被 README 内联引用
  （`demo.gif` / `side-by-side.png`），或用于重建演示物料（`demo.mp4` / `demo-keyframe.png` /
  `render-demo.py` / `record-demo.sh` / `demo_agent.py`）。

- **`PRE_LAUNCH_REPORT.md` 保留在仓库根目录。** 它是 v1.0.0 的发布检查记录，
  属于已公开的发布凭证。

- **代码与测试中的文档引用改为不指向归档路径**（`src/store.rs` 1 处、`tests/` 6 处）。
  被引用的内部报告不在仓库内，注释改为说明性文字，避免产生指向仓库外的失效链接。

- **版本号 1.12.0 → 1.20.0**，`Cargo.lock` 同步。版本序列保持单调递增。

### Not Changed

- **`CHANGELOG.md` 中历史条目的内容保留原样** —— 那些条目记录的是当时的事实，
  改写历史条目会破坏变更记录的可信度。

- **`.workbuddy/` 未动** —— WorkBuddy 项目会话数据，已在 `.gitignore`。

- 源码逻辑、测试断言、对外接口一律未变（`cargo test --all-features --locked`：248 passed）。

## [1.12.0] - 2026-09-15

**主题：`dimensions` 未识别值不再静默 —— 消灭一处存在已久的静默失效。**

### Added

- **`RecallWindow.unknown_dimensions: Vec<String>`** —— 回报 `dimensions` 里未识别的值。
  此前传一个拼错的维度名（`["foo"]`）会让所有 `dim()` 判为假 → 零候选 → 空结果，
  调用方拿不到任何线索，只能看到 `memories: []`。现在：
  - 非空时 `recall_paths` 增加一行 `⚠ 未识别的维度: [...] —— 合法值 [...]`
  - MCP `taodb_recall` 响应新增 `unknown_dimensions` 字段，非空时追加 `warning`
  - 值排序去重，保证确定性

- **`model::RECALL_DIMENSIONS`（5 个合法值）与 `model::WEIGHTED_DIMENSIONS`（4 个有权重的值）**
  —— 把「召回维度」与「权重维度」分开。此前二者混在同一个 `dimensions` 参数里，
  且 schema 与能力说明都没有区分，导致一个反直觉的结果：
  **`dimensions=["物"]` 不会给物件记忆加权，反而让其余四个维度全部落到默认权重**
  （时间 3.0 → 1.0，实测 top-k 从"近期 6 条"变成"130 回前的老记忆挤掉近期记忆"）。

- **MCP 响应新增 `weighted_dimensions`** —— 调用方可直接知道哪些值真的影响打分。

- **`recall_paths` 在传「物」时给出提示** —— `提示: 「物」只参与候选展开，无独立打分分量`。

- **`tests/dimension_validation.rs`（8 项断言）** —— 回归锁，其中两项专门钉死事实，
  防止误判复发：
  - `dim05` — 「物」维**已实现**：`["物"] + ["物件:筑"]` 必须能展开出候选
  - `dim07` — 「物」维**无打分权重**：传 `["物"]` 时 `narrative_proximity` 应为默认 1.0，
    显式激活「天」时才是 3.0

### Changed

- **MCP `taodb_recall` 的工具描述与能力说明重写** —— `dimensions` 的两个角色分开表述：
  `WEIGHTED`（道/天/地/人）vs `RECALL-ONLY`（物）；并明确
  "**列出子集等于给其余维度降权，完全不传才是最强制配置**"。

### Not Changed

- **打分公式与权重数值一字未动**。本次只消除**静默**与**歧义**，
  **不改变任何既有召回的排序结果** —— 因此没有任何行为回归。

### Note

- 本次修订的触发点是一次定性错误：第325回实跑报告初版把「物」维判为"从未实现"，
  依据仅仅是"权重表里只有 4 个 `dim()` 调用"。实际上物维的 hits 生成完整存在
  （实测 63 hits），当时的 `recall_paths` 也已写明，只是没有被读取。
  **这条教训与 C2 同类：把"我没验证"写成"引擎没有"。** 特此在回归锁里把事实钉住。

## [1.11.1] - 2026-09-15

**主题：修 `Cargo.lock` 与 `Cargo.toml` 的根包版本不一致 —— v1.11.0 在 `--locked` 下无法构建。**

### Fixed

- **`Cargo.lock` 未同步根包版本**。v1.11.0 把 `Cargo.toml` 的 `version` 提到 1.11.0，
  但 lock 里仍是 1.10.0。**依赖图没变时 Cargo 不会主动重写 lock**，所以
  `cargo build` / `cargo test` 都能通过，只有 `--locked` 会暴露：

      error: cannot update the lock file /.../Cargo.lock because --locked was passed to prevent this

  已用 `cargo update --offline -p taodb` 同步（1.10.0 → 1.11.0）。

  **注意这是同一类问题第二次出现** —— v1.10.0 那次是 `rmcp` 依赖版本被脚本误改。
  两次都发生在"改版本号"这一步：**改完 `Cargo.toml` 必须验证 `--locked` 构建**。

### Changed

- `.github/workflows/ci.yml` 收紧为与本地门禁一致：

  | 命令 | 改动 | 理由 |
  |---|---|---|
  | `cargo test --all-features --locked` | **加 `--locked`** | lock / manifest 不一致会在 CI 立即失败，而不是留到 `--locked` 构建时才炸 |
  | `cargo clippy --all-features --all-targets --locked -- -D warnings` | 加 `--all-targets` | 原配置**覆盖不到 `tests/` 与 `examples/` 的 clippy 告警** |
  | `cargo fmt --all -- --check` | 明确 `--all` | 与本地一致 |

### 验收

- `cargo test --all-features --locked`：**240 passed**
- `cargo clippy --all-features --all-targets --locked -D warnings`：clean
- `cargo fmt --all -- --check`：clean
- 三条命令与 CI 完全一致，已本地逐个跑过

### 说明

CI 的 `--locked` 改动**要 push 后才生效**（当前 `main` 与全部 tag 仍在本地）。

## [1.11.0] - 2026-09-15

**主题：修正容量估算的口径 —— 从「低估 9 倍」到「偏差 7%」。**

### 背景：先测量，再决定做什么

上一版留下两项"待拍板"的架构改造（B-6 分页/驱逐 · E2 reindex 分批）。续做判定
不靠推理，先补测量（新增 `examples/scale_probe.rs`，**两段式**测量使 `maxrss`
只反映加载后的常驻内存）。完整数据见 `SELF_AUDIT_v1.3.md` §十六：

| 指标 | 604 条（真实语料） | 6000 条（10×，容器密度对齐真实） |
|---|---|---|
| maxrss | 12.1 MB | 46.9 MB |
| `recall` p50 | 92µs | 3520µs（**严格 10.0× 线性**） |
| 写入（每 1000 条平均单条） | 3899µs | 4427µs（**无 N² 恶化**） |

**判定：B-6 与 E2 都不值得做** —— 用户真实场景天花板约 1 万条（内存 ~73 MB、
召回 ~6 ms，无压力），且 `docs/*/faq.md` 已如实披露容量特性（实测比文档还乐观）。
分页/驱逐会推翻 `load_all` 全量载入，而 v1.7 那次 **3.7× 召回提速**正建立于此。
触发重评的门槛（单库 > 10 万条 / 一台机器几十个项目 / 定位变为多租户共享库）已写入报告。

### Fixed

- **`memory_bytes_estimate` 口径错误 —— 低估 12–23×。** v1.7 引入时它直接返回
  bincode 字节数：实测与真实常驻内存相差 **9.2×**（通鉴世界 604 条）。
  它进了 `taodb_stats` 后会被当作容量依据读 —— 按它外推 10 万条得到 ~88 MB，
  而实际 ~670 MB，**差 8 倍**。

  v1.11 起该字段返回**含结构开销的常驻估算**
  （`bincode × RESIDENT_OVERHEAD_FACTOR`，系数 10；标定依据与重新标定方法写在常量文档里）。
  磁盘字节口径移到新增的 `bincode_bytes_estimate`，两者可对照。

  实测吻合度（通鉴世界 604 条）：

  | 口径 | 值 | 与实测差 |
  |---|---|---|
  | 修正前 `memory_bytes_estimate` | **528 KB** | 低估 **9.2×** |
  | 修正后 `memory_bytes_estimate` | **5.16 MB** | **偏 7%** |
  | 实测净常驻（maxrss 12.1 MB − 基线 7.27 MB） | 4.83 MB | — |

### Added

- `Store::bincode_bytes_estimate()` —— 磁盘字节口径（即原 `memory_bytes_estimate` 的实现）
- `taodb_stats` 新增 `bincode_bytes_estimate`
- `tests/memory_estimate.rs`（7 条）：**核心一条锁"常驻必须显著大于磁盘字节"**
  —— v1.7–v1.10 的缺陷正是两者**相等**
- `examples/scale_probe.rs` —— 规模化行为探针（`write` 建库 / `measure` 测量）

### Changed

- `taodb_stats.memory_bytes_estimate` 的**值语义变化（约 10×）** ——
  客户端若有基于它的阈值判断需同步调整
- `docs/zh/faq.md` · `docs/en/faq.md`：容量说明改为实测口径，并明确
  **"存储层可到百万级，但内存是实际瓶颈"**（原表述容易被读成"百万条也没问题"）

### 验收

- `cargo test`：233 → **240 passed**
- `cargo fmt --check` / `cargo clippy --all-features --all-targets -D warnings`：clean
- 真实语料发布门禁：**7/7 PASS**（604 条）
- 离线构建：`cargo build --release --offline` 通过

### 仍待拍板

无 —— MCP-only 范围内 `SELF_AUDIT_v1.3.md` 的全部审计项已闭环或明确判定
（§十二 范围判定 · §十四 决策清单 · §十六 续做判定）。

## [1.10.0] - 2026-09-15

**主题：B-8 schema 版本化 —— 让「用错版本」不再静默。**

### 构建修复（本版必须前置解决）

**`rmcp` 依赖版本被发布脚本误伤，仓库一度无法构建。**

v1.8.0 / v1.9.0 两次发布用 Python 脚本把 `[package] version` 从 1.7.0 → 1.8.0 → 1.9.0，
脚本用的是**无差别字符串替换** —— 它同时命中了 `rmcp = { version = "…" }` 这一行。

| 版本 | 对 rmcp 的影响 | 后果 |
|---|---|---|
| v1.8.0 | 1.7.0 → 1.8.0 | crates.io 上存在（侥幸通过），但 `Cargo.lock` 被连带更新 |
| v1.9.0 | 1.8.0 → **1.9.0** | crates.io 上**不存在** → 任何人 clone 后 `cargo build` 失败 |

症状：`error: failed to select a version for the requirement \`rmcp = "^1.9.0"\``。
本版已改回 `1.8.0`（与 `Cargo.lock` 一致），并验证 `cargo build --release --offline` 可通过。
**后续版本号替换一律精确锚定 `[package]` 段。**

### B-8 · 为什么格式必须"主动声明"

前置实测（`examples/codec_probe.rs`，可复现）：

| 实测项 | 结果 |
|---|---|
| 枚举编码 | **u32 变体索引**（`Constraint=0`/`Narrative=1`/`Supersession=2`）；`#[serde(rename)]` 对 bincode **无效** |
| 尾部追加 8 字节 | **解析成功**（多余字节被静默忽略） |
| 尾部截断 8 字节 | 报错 `unexpected end of file` |
| 中间插入（20 个偏移扫描） | 19 报错 / **1 例静默通过** |
| **枚举中间插入变体** | 索引 1 从 `Narrative` 变成 `Injected`，**零报错** |

结论：**不能寄望于反序列化失败来发现版本不兼容。**

### 实现

- `model.rs`：`DATA_FORMAT_VERSION` / `CODEC_ID` / `ENUM_LAYOUT` + 纯函数 `enum_layout_is_compatible`
- `store.rs`：新增 `TABLE_META` 表；`open_inner` 在 **`load_all` 之前**校验；
  新增 `FormatInfo` 与 `Store::format_info()`
- `mcp.rs`：`taodb_stats` 新增 `format_info` / `supported_format`

meta 键：`format` / `codec` / `written_by` / `written_at` / `enum_layout`

校验规则（全部在 `load_all` 之前执行，失败即拒绝打开）：

| 情形 | 处置 |
|---|---|
| 无 `format` 键（v1.9 及更早写入的库） | 判为 legacy，**补写**声明，`origin = "inferred-legacy"` |
| `format` > 支持版本 | **拒绝** —— 库由更新版本的 taodb 写入 |
| `format` < 支持版本 | **拒绝** —— 需迁移（本版未实现迁移路径） |
| `codec` 不符 | **拒绝** —— 字节无法可靠解读 |
| `format` 值畸形 | **拒绝** —— 明确报"无法解析"，不当作缺失 |
| `codec` / `enum_layout` 缺失 | 放行（不阻断） |
| `enum_layout` 不符 | **拒绝** —— 点名错位的变体 |

**`enum_layout` 的判定规则是本版关键**：`recorded` 中每一对 `名=索引` 必须在 `current`
中存在且索引相同。于是：**末尾追加变体 → 放行**（老数据索引含义不变；v1.2 新增
`Supersession` 正是此类）；**中间插入 / 重排 / 删除 → 拒绝**（静默错位风险）。

### Added

- `FormatInfo` · `Store::format_info()` · `set_meta_for_test` / `read_meta_for_test` / `remove_meta_for_test`
- `tests/schema_version.rs`（13 条）
- `examples/codec_probe.rs`（bincode 行为探针）
- `examples/make_format_mismatch.rs`（演练拒绝路径：5 种 mode）

### 端到端实测（MCP）

| mode | exit | 行为 |
|---|---|---|
| `future-format`（999） | **1** | `拒绝打开：库的数据格式版本为 999，本程序只支持到 1。该库由更新版本的 taodb 写入…（<完整路径>）` |
| `older-format`（0） | **1** | `拒绝打开：…这需要迁移，而当前版本未实现迁移路径…` |
| `foreign-codec` | **1** | `拒绝打开：库的编码为 "bincode-9.9-varint"，本程序按 "bincode-1.3-fixint+crc32" 解释字节流…` |
| `enum-reordered` | **1** | `拒绝打开：枚举布局不兼容 —— 变体 \`Narrative\` 的索引已变：库内记录为 2，当前代码为 1…` |
| `enum-appended` | **0** | 正常打开（向后兼容，符合设计） |

exit=1 时 `initialize` 无响应 —— 是**优雅退出**，不是崩溃。

### 真库实测（通鉴世界 604 条）

| 轮次 | `origin` | `memory_count` | 其它 |
|---|---|---|---|
| 第 1 次（v1.9 写入的库） | `inferred-legacy` | **604** | 补写声明，零警告 |
| 第 2 次 | `recorded` | **604** | meta 未被改写（`written_by` 不变） |

`skipped_records=0` · `crc_mismatch_count=0` · `degraded_reason=null` · 发布门禁 **7/7 PASS**

### 边界（本机制防不住什么，诚实标注）

**无法保护"旧程序读新库"。** v1.9 及更早的程序不认识 `meta` 表，不会读格式声明。
因此发生**不兼容**的格式变更时，除了递增 `DATA_FORMAT_VERSION`，**还必须同时改表名
或库文件名** —— 旧程序找不到表/文件时会新建空的，至少不会误读已有数据。
本条已写入 `model.rs` 中 `DATA_FORMAT_VERSION` 的文档注释。

### 验收

- `cargo test`：220 → **233 passed**
- `cargo fmt --check` / `cargo clippy --all-features --all-targets -D warnings`：clean
- 真实语料发布门禁：**7/7 PASS**
- **离线可构建**（`cargo build --release --offline`）—— 修完 rmcp 后不再依赖网络

### 仍待拍板

B-6 分页/驱逐 · E2 `reindex` 分批提交

## [1.9.0] - 2026-09-14

**主题：B-3 / B-4 —— 让"静默全失"可见，让"进程崩溃"可处理。**

### B-3 · 截断/空文件的静默数据全失

**问题**：文件被截断为 0 后，redb 会把它**当作新库初始化** —— `open` 成功、
`loaded 0 memories`、`memory_count = 0`、**零告警**。与"这个项目还没有记忆"
完全无法区分。

**修法**（选项 C，零成本特判）：在 redb 初始化**之前**检查「文件存在且长度为 0」。
实测：全新库即使从未写入也有 **1 MB** 初始结构，因此 0 字节只可能是被截断/清空。

- `Store::degraded_reason()` + `taodb_stats.degraded_reason`
- `tests/degraded_startup.rs`（5 条）。**核心一条：全新库不得误报** ——
  误报会让真实告警失去意义。

### B-4 · redb panic 隔离

**前置评估**（`examples/panic_recovery_probe.rs`，60 次单页破坏）：

| 问题 | 结果 |
|---|---|
| redb 内部 panic 发生率 | **8~13%** |
| 拦截后健康库能否继续用 | **5/5 成功，0 失败** |
| 反复 panic 是否泄漏 fd | 否（9 → 9） |
| 重试同一个坏库 | 行为一致（内部状态未被污染） |

**实施**：

- `Store::open` 外层 `catch_unwind` → 崩溃转为可读的 `Err`
  （含**完整库文件路径** + redb 的原始 panic 信息）
- 隔离期间**临时静音 panic hook** —— 否则 stderr 会打出
  `thread 'main' panicked at ...`，让读日志的人以为 taodb 自己崩了
- **`Store` 的 `drop` 也必须隔离**：实测 80 次破坏中有 **2 次** panic 发生在
  drop 阶段（redb 的清理写回）。不拦会与外层 panic 叠加成 double panic →
  **直接 abort，进程无法恢复**。因此 `db` 改为 `Option<Database>` + 手动 `Drop`
- `tests/panic_isolation.rs`（3 条）。手法：破坏输入后直接调 `Store::open` ——
  **隔离失效的话测试自己就会 panic 失败**

**端到端**（同一个会触发 redb 崩溃的库）：

| | v1.8 及更早 | v1.9 |
|---|---|---|
| exit code | **101（panic 崩溃）** | **1（优雅退出）** |
| stderr | `thread 'main' panicked at buddy_allocator.rs:134` | `Error: 打开 taodb 数据库时存储层内部崩溃（已拦截，进程未退出）：<完整路径> / 详情：<redb 原始信息>` |

### 真库回归

604 条 · `skipped_records=0` · `crc_mismatch_count=0` · `degraded_reason=null` ·
真实语料门禁 **7/7 PASS** —— 两项改动对健康数据零影响。

### 验收

- `cargo test`：212 → **220 passed**
- fmt / clippy(`-D warnings`) clean
- 新增 `tests/degraded_startup.rs`(5) · `tests/panic_isolation.rs`(3) ·
  `examples/panic_recovery_probe.rs` · `examples/make_corrupt_db.rs`（新增 `panic` 模式）

### 明确边界（未做，非遗漏）

`catch_unwind` 只覆盖 **`Store::open` 与 `Store::drop`**。运行期的
`put` / `recall` / `decay` 等路径**未隔离** —— 实测未观察到那些路径 panic
（数据在内存 cache 中，写入走新页），但未做穷尽验证。

### 仍待拍板

B-6 分页/驱逐 · B-8 schema 版本化 · E2 reindex 分批提交

## [1.8.0] - 2026-09-14

**主题：B-1 / B-2 —— 损坏记录不再全库阻断，也不再静默返回。**

### 定案的策略

| 情形 | v1.7 及更早 | v1.8 |
|---|---|---|
| **CRC 校验不匹配** | 容忍返回（可能把损坏数据交给调用方） | **不返回**：`load_all` 跳过 · `get_by_id` 返回 `None` |
| **无法反序列化** | `?` 上抛 → **一条坏记录 = 全库打不开** | **跳过并计数**（库仍能打开） |
| 记录短于 4 字节 | 容忍 | 容忍（`Legacy` —— 不可能含校验尾，无法校验） |

依据：`SECURITY.md` §Design Notes 明文承诺
*"mismatches return a corruption error rather than silently returning bad data"*。
v1.8 是**兑现该承诺**，而不是引入新策略。

**为什么区分"短记录"与"校验不匹配"**：记录短于 4 字节时不可能容纳校验尾，
强行判为损坏会误杀 v1.0 之前的历史数据。只有"含校验尾且校验失败"才算损坏。
（已核实：`git log -S encode_with_crc` 显示 v1.0.0 起所有写入都带校验尾，
真库 604 条 `crc_mismatch_count = 0`，因此该分支对现有数据是纯理论路径。）

### Changed（行为变更）

- 新增 `crc::CrcStatus::{Verified, Legacy, Corrupted}` 与 `crc::decode_checked`
- `load_all`：`Corrupted` → 跳过 + 逐条 stderr 告警 + 汇总告警；
  反序列化失败 → 跳过（不再 `?` 上抛）。两种情况都写 `last_error`
- `get_by_id`：`Corrupted` → 返回 `None`（不再返回可能损坏的数据）
- `Store::forget` …（无变化）

### Added

- `Store::skipped_records()`
- `taodb_stats` 新增 `skipped_records`
- `#[doc(hidden)] Store::put_raw_record_for_test` / `raw_record_for_test` ——
  **唯一**能构造"CRC 不匹配 / 无法反序列化"落盘记录的手段
  （`put` 总会写入正确的校验尾，否则无法为这两条策略写回归锁）
- `tests/corruption_policy.rs`（7 条）
- `examples/make_corrupt_db.rs` —— 构造含损坏记录的库，用于端到端验证

### 端到端实测（同一个含 2 条损坏记录的库）

| | v1.7 及更早 | v1.8 |
|---|---|---|
| MCP 进程 | **exit=1** | exit=0 |
| 错误 | `Error: 第 1 条记录反序列化失败`（全库打不开） | — |
| stderr | — | 逐条 `跳过损坏记录（CRC32 校验失败）…` + 汇总告警 |
| `memory_count` | — | **3**（5 条中健康的 3 条） |
| `skipped_records` | — | **2** |
| `crc_mismatch_count` | — | **2** |

### 真库回归（严格策略不得影响健康数据）

| 指标 | 值 |
|---|---|
| `memory_count` | **604**（不变） |
| `skipped_records` | **0** |
| `crc_mismatch_count` | **0** |
| stderr 跳过告警 | 无 |
| 真实语料发布门禁 | **7/7 PASS** |

### 验收

- `cargo test`：205 → **212 passed**
- fmt / clippy(`-D warnings`) clean

### 仍待拍板

B-3 截断/空文件的状态哨兵 · B-4 redb panic 隔离 · B-6 分页/驱逐 · B-8 schema 版本化 ·
E2 reindex 分批提交

## [1.7.0] - 2026-09-14

**主题：B 类技术项 —— 用测量代替猜测，消除重复的全库扫描。**

范围判据不变（`SELF_AUDIT_v1.3.md` §十二）。B 类里**纯内部实现变更、对外语义不变**
的部分本轮执行；涉及**数据安全策略**的部分（CRC 严格模式、坏记录处置、状态哨兵、
panic 隔离、schema 版本化）**仍待拍板**，不动。

### Performance

- **D2 容器索引**：`matching_containers` 此前每次调用都遍历全库重建容器集合。
  写路径每个容器要调它 2 次（`normalize_container_for_write` + `sibling_containers`），
  一条 9 容器的记忆 = **18 次全库扫描**。改为增量维护
  `HashMap<container, refcount>`（`load_all` 一次性建立，`put`/`forget` 增量维护，
  覆盖写入先减旧引用）。
  实测（604 条库）：`resolve_containers` **141 -> 81µs**；
  写路径 9 容器探测 **2514 -> 1180µs（2.1x）**。
- **D1① `with_cache`**：新增零拷贝访问接口。recall 路径的 5 处从
  "`all()` 深拷贝全库再过滤"改为"读锁内过滤、只 clone 命中项"。
  实测：**recall 564 -> 152µs（3.7x）· p99 1696 -> 293µs（5.8x）**；
  **anchor 191 -> 11µs（17x）**。

### Added

- `Store::with_cache` / `Store::distinct_container_count` / `Store::memory_bytes_estimate`
- `taodb_stats` 新增 `memory_bytes_estimate`（E1 容量可见性）与 `distinct_container_count`
- `examples/bench_hot_paths.rs` —— 热路径基准工具（p50/p99/mean），
  使后续任何性能改动都能被量化，而非凭感觉声称"更快"
- 回归锁 `tests/container_index.rs`（6 条）。核心手法：
  **把索引结果与一个就地暴力扫描的参照实现逐项比对** ——
  增量索引最容易错在引用计数增删不同步（覆盖写入 / 删除 / 共享容器）。

### 经测量后判定不做（记录理由，不是遗漏）

- **D3 `get_cached` 的 O(N)**：实测 20 次线性查找仅 **9µs**（604 条库）——
  收益可忽略，改造索引不划算。
- **D4 `all()` 的其余调用点**：`taodb_stats` 与 `main.rs` 均为低频人工操作。
- **E2 `reindex` 分批提交**：低频维护操作 + 涉及事务边界与 v1.4 的锁顺序契约 →
  归入待拍板，不在"技术项"内擅自动。

### 验收

| 门禁 | 结果 |
|---|---|
| `cargo test` | 198 -> **205 passed** |
| fmt / clippy(`-D warnings`) | clean |
| 真实语料发布门禁 | **7/7 PASS**（604 条） |
| 真库观测 | 604 条 · `memory_bytes_estimate` 528 KB（下界）· **983 个 distinct 容器** · `crc_mismatch_count` 0 |

### 仍待拍板（B 类策略项）

B-1 CRC 失败是否拒绝返回 · B-2 坏记录"跳过 vs 拒绝启动" · B-3 截断/空文件的状态哨兵 ·
B-4 redb panic 隔离 · B-6 分页/驱逐 · B-8 schema 版本化

## [1.6.0] - 2026-09-14

**主题：按 taodb 自身定义框定范围后，执行 A 类零风险修订。**

范围判据（唯一依据，见 `SELF_AUDIT_v1.3.md` §十二）：
`src/lib.rs` 的职责声明 · `AGENTS.md` 的三件事 · **`SECURITY.md` Scope**
（*In scope: Memory data integrity (CRC32 verification, file tampering) ·
redb / storage-corruption bugs*）。

### Fixed

- **A-1 open 阶段错误不可定位**：`Store::open` / `load_all` 失败时只抛裸的
  `I/O error: invalid data` —— 无路径、无表名、无"失败在第几条"。
  现在每一步都带上下文：库文件路径 + 已成功加载条数 + 失败在第几条 +
  该条 record key / 字节数 / CRC 状态。对应 `SECURITY.md` 的
  *redb / storage-corruption bugs* 属 In scope。
- **A-2 召回锚点推导 O(N²) 空转**：`recall.rs` 的
  `filter_map(|m| candidates.iter().find(|x| x.id == m.id))` —— `m` 本来就是
  `candidates` 的元素，却又按 id 线性搜一遍（604 条库每次召回约 36 万次
  无意义比较）。删除后**行为完全一致**。
- **A-3 `main.rs` 冗余全库拷贝**：`taodb reindex` 连续两次 `store.all()`，
  每次都深拷贝整个库，合并为一次。
- **A-4 CRC32 校验静默**：`decode_tolerant` 丢弃校验结果，且 `crc.rs` 注释称
  "CRC 失败时…打印警告"（实现中并无警告）。`SECURITY.md` 明文承诺
  *"mismatches return a corruption error rather than silently returning bad data"*。
  新增 `crc::decode_with_status()` 返回校验状态；`Store` 累计失败计数并经
  `taodb_stats.crc_mismatch_count` 暴露；注释改为准确描述。
  **解码返回值保持完全不变**（老库无 CRC 尾仍可读，兼容性不受影响）。

### Added

- `Store::db_path()` / `Store::crc_mismatch_count()`
- `crc::decode_with_status(raw) -> (Vec<u8>, bool)`
- `taodb_stats` 新增 `crc_mismatch_count` / `db_path` 两个字段
- 回归锁：`tests/open_diagnostics.rs`(4) · `tests/anchor_equivalence.rs`(5) ·
  `tests/crc_visibility.rs`(7)

### 实测对比（A-1）

v1.5：

    Error: I/O error: invalid data

v1.6：

    Error: 打开 taodb 数据库失败：/path/users/x/projects/y/db/taodb.redb
      可能原因：文件已损坏、被其它 taodb 进程占用、或路径不可写。

    Caused by:
        I/O error: invalid data

### 验收

- `cargo test`：182 -> **198 passed**
- `cargo fmt --check` / `cargo clippy --all-features --all-targets -D warnings`：clean
- 真实语料发布门禁：**7/7 PASS**（通鉴世界 604 条）
- 真库完整性自检：`crc_mismatch_count = 0`（604 条全部通过 CRC32 校验）

### 未做（明确的范围边界，不是遗漏）

- **B 类**（在范围内，但涉及策略或接口变更，待拍板）：CRC 是否严格拒绝返回 ·
  坏记录"跳过 vs 拒绝启动" · 截断/空文件的状态哨兵 · redb panic 隔离 ·
  D1①/D2/D3 性能重构 · E1 容量策略 · E2 分批提交 · F1/F2 schema 版本化
- **C 类**（超出范围）：HTTP 相关的 B2 / B3 / C1 —— `SECURITY.md` 明列
  Out of scope，且接口未开放

## [1.5.0] - 2026-09-14

**主题：让"失败"与"没有数据"分开 —— 消除静默吞错。**

沿用 v1.3.0 自查自纠的编号（C2 / C3）。HTTP 接口未开放，仍不在范围内。

### Fixed

- **C3 写入路径吞错**：`Store::forget` 用 `let _ = txn.commit()` 吞掉提交错误 ——
  会在**磁盘未删**的情况下返回 `true`（"删掉了"），重启后记忆复活。
  签名由 `bool` 改为 `Result<bool>`：`Ok(true)` 删除成功 / `Ok(false)` 不存在 /
  `Err` 写入失败。同时 sense_index 与 supersession 的清理失败也改为传播，
  且 **cache 更新移到 commit 成功之后**（此前若 commit 失败会出现"磁盘没写、内存已删"）。
- **C2 只读路径吞错**：`get_by_id` / `time_range` / `window_memories` /
  `get_ids_by_senses` / `superseded_map` / `superseded_by` 共 8 处
  `Err(_) => return vec![]` —— **库损坏与"没有数据"长得一模一样**。
  现在失败时把原因记入 `Store::last_error()`。

### Added

- `Store::last_error()` / `Store::clear_last_error()`
- **`taodb_stats` 新增 `last_error` 字段** —— `null` 才表示"真的没有数据"
- 环境变量 `TAODB_STRICT_ERRORS=1` 可把被吞的错误同时打到 stderr

### Changed

- `Store::forget` 返回类型 `bool` -> `Result<bool>`（**破坏性**）
- `taodb_forget` 现在区分三种结果：删除成功 / 不存在 / 写入失败
  （v1.4 及更早，写入失败会静默返回成功）

### 为什么 C2 不改签名

审计报告原本建议把只读路径全部改为 `Result`。实测统计：涉及 **40 处调用点**
（含 30 处测试）。改用 `last_error` 槽 —— 同样达到"错误可见"的目标，且零破坏。
逐条可在 `taodb_stats.last_error` 观测。

### 验收

- `cargo test`：174 -> **182 passed**
- 新增 `tests/error_visibility.rs`（6 条）：forget 三分支语义、
  **删除跨重启持久化**、派生索引清理、健康库 `last_error` 为 None
- `tests/mcp_surface.rs` 新增 2 条：stats 暴露 last_error、forget 三态区分
- MCP 冒烟实测：删除存在的 -> `ok:true`；再删 -> `isError:true "memory not found"`
- fmt / clippy(`-D warnings`) clean；真实语料门禁 7/7 PASS

### 仍未做（明确记录）

C2 的"真实 IO 错误路径"未能在测试中构造（需损坏的存储层）；
`tests/error_visibility.rs` 锁定的是契约与机制，已在文件头注明。
D1-D4 性能、E1 内存上限、F1 schema 版本化、A1 架构级 —— 待后续。

## [1.4.0] - 2026-09-14

**主题：修能量语义与锁顺序 —— 让衰减真的会降下来。**

v1.3.0 自查自纠（`SELF_AUDIT_v1.3.md`）发现的 4 项严重缺陷中的 3 项，
外加多进程互斥的 MCP 侧缓解。**HTTP 接口未开放，HTTP 相关缺陷不在本版范围。**

### Fixed

- **B1 能量单调不减（严重）**：`decay_all*` 的
  `pe = max(raw, max(ef, current))` 把历史召回加成钉死 —— 被召回过的记忆
  **只涨不跌**。实测：boost 到 0.30 后两次 decay 均不下降（公式值应为 0.120 / 0.067）。
  改为 `pe = max(公式值, energy_floor)`。
- **A3 召回加成污染持久化值（严重）**：`boost_energy` 直接改写
  `Memory::potential_energy`，而 `flush_energy` **从未被任何地方调用** ->
  内存与磁盘长期不等。现在加成存在独立的会话态（`Store::recall_boost`），
  由新增的 `Store::effective_energy` 在打分时叠加。持久化 `pe` 恒等于公式值。
  移除死代码 `Store::flush_energy`。
- **A2 锁顺序不统一**：`decay_all*`（持 cache 写锁等 DB）与
  `rebuild_sense_index`（持 DB 写事务等 cache 锁）互为反向的锁顺序。
  两者都改为「锁内计算 + 序列化，锁外写 redb」—— 不再持锁跨 IO。

### Added

- **`taodb_reindex` MCP 工具（第 11 个）** —— A1 缓解：CLI 维护命令在 MCP
  会话持库时**无法打开数据库**（redb 单进程锁），维护必须能走 MCP。
  `taodb_decay` 本就已是 MCP 工具，现在回填也有了。
- **可操作的启动错误**：库被占用时不再只报 `Database already open`，
  而是说明占用方（另一个 MCP 会话 / HTTP server / CLI）并给出 MCP 侧替代路径。
- `Store::effective_energy` / `Store::clear_recall_boost`

### Changed

- 召回打分、`min_energy` 过滤、`energy_range`、`why` 展示全部改用
  「会话内有效能量」，口径统一
- `Store::flush_energy` **移除**（其用途与正确衰减语义冲突）

### 验收

- `cargo test`：165 -> **174 passed**
- 新增 `tests/energy_semantics.rs`（7 条）：衰减单调、加成不固化、disk==cache、
  `energy_range` 口径、floor 保护、**decay x rebuild_sense_index 并发不死锁**
- **两条旧测试锁定的是缺陷行为**，已重写：
  `test_boost_energy_persists_in_cache` -> `test_recall_boost_accumulates_in_session_only`；
  `test_boost_energy_persists_across_restart` -> `test_recall_boost_does_not_survive_decay`
  （前者靠 `decay_all` 把 boost 固化，正是 B1 本身）
- fmt / clippy(`-D warnings`) clean

### 真库实测（通鉴世界 604 条）

修复后一次 `taodb_decay`：

| 章回 | pe 前 | pe 后 | 变化 |
|---|---|---|---|
| 第321回（物件·空筑） | 0.5000 | **0.4550** | -0.0450 |
| 第322回（物件·空筑） | 0.5000 | **0.4690** | -0.0310 |
| 第323回（物件·空筑） | 0.5000 | **0.4840** | -0.0160 |

新值精确匹配 `0.5 x 1/(1+dt/30天)`；第 300 回以后 **下降 81 条 · 不变 1 条 · 上升 0 条**。
**被 boost 污染的数据一次 decay 即自愈；全库 `pe=0` 的 0 条。**

### 未纳入本版（明确记录）

- C2 只读路径静默吞错（8 处 `Err(_) => return vec![]`）—— 签名重构，单独一轮
- C3 `forget` 吞 `txn.commit()` 错误 —— 同上
- D1-D4 性能（每次召回 clone 全库 + O(N^2) 查找、容器全库扫描等）
- E1 内存上限、F1 schema 版本化
- A1 的架构级修复（单进程多入口）—— 本版只做 MCP 侧缓解

## [1.3.0] - 2026-09-14

**主题：消除写入侧的有损改写，补上衰减强度的来源，并把"写了也不生效"的字段通道修通。**

v1.2 在真实语料上实跑后暴露三处遗留：写路径仍会**语义改写**用户输入的容器标签；
衰减虽已启动，但 594 条记忆的强度**全部相同**；而更隐蔽的是第三处 ——
`emotional_mark` / `body_state` 这类手写 JSON 参数**结构上就写不对**，写了也被静默丢弃。
本版三处都修，均为纯字符串 / 反序列化层改动，零语义判断。

### Fixed

- **写路径容器规范化会语义改写（R9）**：`fuzzy_match_container` 取**字典序第一个**
  前缀族命中 —— 真实语料中 `物件:筑` 有 9 个同族命名，写 `物件:筑` 会被改写成
  `物件:两根弦的筑`（第 281 回的旧名），而第 322 回筑上十二弦已全断、是空筑。
  这不只是多余，而是**语义错误**。改为 `Store::normalize_container_for_write`：
  只有精确命中 / 仅大小写差异才规范化（真正的拼写纠错），前缀族命中**保留原容器**，
  并转为 `Store::sibling_containers` 提示，由调用方决定是否统一命名。
  读路径本就按前缀族扩展，召回不受影响。
- **显式字段通道静默失效（R11）**：`body_state` / `emotional_mark` / `potential_field` /
  `topology` 是**调用方手写的 JSON**，但这些结构的所有字段都是必填 ——
  而没人会写 `time_offset_ns` / `actions` / `scope` 这类内部字段。
  `serde_json::from_str` 失败后，调用点用 `if let Ok(..)` **静默跳过**，字段永远是空的。
  这解释了真实语料中 `emotional_mark` 0/594 的另一半原因：
  不只"没写"，也是**"写了也不生效"**。
  给 `TopoRel` / `SenseFrame` / `BodyState` / `EmotionalMark` / `PotentialField`
  的所有字段加 `#[serde(default)]`。**对 bincode 存储无影响**（位置编码，字段恒全），
  既有库直接打开。

### Added

- **情绪容器投影（R10）**：`情绪:<标签>` → `emotion` 字段。此前 `potential_energy`
  的强度唯一来源是显式 `emotion[].intensity`，而真实用法只写容器 →
  594 条记忆的衰减强度**全部相同**（机制在跑，但没有区分度）。
  情绪现走与 `感官:` / `身体标记:` 完全相同的投影路径，`taodb reindex` 可回填存量。
- `Store::normalize_container_for_write` / `Store::sibling_containers`
- `model::EMOTION_CONTAINER_PREFIX` / `model::PROJECTED_EMOTION_INTENSITY`
- `ProjectionStats.emotion`；`Store::backfill_structural_projection` 返回四元组

### Changed

- `taodb_memorize` 响应新增情绪投影提示；"未设强度"告警对 `情绪:` 容器同步生效
- `taodb reindex` 输出新增 emotion 填充统计
- `Store::fuzzy_match_container` **移除**（语义已拆分到上述两个方法）

### Upgrade notes

- `backfill_structural_projection` 返回值由三元组变**四元组**（破坏性，仅影响直接
  调用该 API 的代码；CLI 不受影响）
- 数据无需迁移：既有库直接打开

## [1.2.0] - 2026-09-14

**主题：让已有机制真的生效。** 本版不新增概念，只把引擎已经声明、但在真实语料上
没有真正运行的机制接上。全部改动向后兼容 —— 既有 v1.1 数据库可直接打开，无需迁移。

依据：真实语料实测（589 条记忆 / 320 回）+ 第321回真实创作实跑 + 两篇论文研读。
详见 `NEXT_RELEASE_REPORT.md`。

### Fixed

- **读路径容器规范化缺失（A1）**：`fuzzy_match_container` 只在**写**路径被调用，
  读路径原样精确匹配 —— 写 `物件:筑` 会被规范化成 `物件:筑弦`，读 `物件:筑` 返回 0 条。
  新增 `Store::resolve_containers` / `Store::matching_containers`，读路径把查询容器扩展为
  所有同族容器的并集。真实语料实测：`物件:筑` 由 0 条 → 58 条命中。
- **返回顺序非确定（A2）**：window 在 boost 之后由 `HashSet` 重建，顺序随进程随机种子变化
  （实测同库同查询跑 4 次得 4 种顺序）。改为按 `(time_ns, ulid)` 排序，`space_scope` 同样有序。
- **衰减强度单点故障（B1）**：`potential_energy` 的强度来源只有 `emotion[].intensity`，
  为空则公式恒等于 0，且零告警 —— 记忆衰减静默失效（真实语料 589 条全部 pe ≡ ef）。
  新增 `DECAY_BASE_DEFAULT = 0.5` 兜底与 `decay_intensity()`；`TAODB_DECAY_LEGACY=1` 可回退旧行为。
- **叙事锚点被墙上时钟污染（B2）**：锚点取全库 `max(absolute_ns)`，`taodb_supersede` 写
  `Utc::now()` 并复制原容器 → 该容器锚点被拉到未来（实测 `人物:刺昂小兵` 锚点=第 1001 回，
  实际最晚 317 回）。新增 `Memory::anchors_narrative_time()` 与 `AnchorSource`，
  锚点只认叙事来源记忆并回显来源。
- **supersede 的失效语义落空（C3）**：失效关系只写成文本 `[SUPERSEDED id]`，召回处理是
  "let the LLM judge"；且 `energy_floor=0.7` 使其进入约束层，与真实世界规则争抢名额。
  新增 `MemoryType::Supersession` 与独立失效索引表，被取代的记忆在召回中确定性降权
  （`SUPERSEDED_DISCOUNT`）并在 `why` 字段说明。
- **约束层静默截断（A3）**：`top_k` 默认 50，真实语料 54 条约束被静默丢 4 条。
  默认提到 64，并新增 `recall_constraints_with_meta` 返回 `total` / `truncated`。
- **参数名漂移（C1）**：`taodb init` 生成的 instructions 模板与多处文档教 agent 用
  `within_days`，但 MCP schema 只有 `narrative_span_days` → 参数被静默忽略，
  落到默认 3650 天。schema 现接受 `within_days` 作为别名，模板与文档改用规范名。

### Added

- **结构化容器前缀投影（C2）**：引擎原有两套并行的感官/身体机制（`感官:` 容器走 `地` 维度；
  `senses` 字段走 `sense_index`），二者互不相通 —— 真实语料 163 个感官容器、221 个身体标记
  容器，而 `recall_sensory` 恒返回 0、`人` 维度恒 0 命中。写入时把 `感官:<词>` 投影为 `senses`、
  `身体标记:<词>` 投影为 `body_state.sensations`（纯字符串复制，零语义判断；显式字段优先）。
- **`taodb_recall_narrative` MCP 工具（A4）**：叙事时空层此前只在 HTTP 暴露。
  工具数 9 → 10，暴露 `persons` / `locations` / `objects` 结构化过滤。
- **`taodb reindex` CLI**：对存量记忆回填结构化容器前缀并重建感官索引（幂等）。
  真实语料实测：165 条 senses 投影 + 224 条 body 投影 → `recall_sensory` 由 0 → 17 条。
- **`taodb decay` CLI**：衰减此前只能经 MCP/HTTP 触发。真实语料实测：408/408 条
  `ef=0.0` 记忆由 pe=0 → 非零。
- **`taodb_recall` 新增 `order` 参数**：`chronological`（默认，顺序即因果）/ `recent_first`。
- **`taodb_stats` 新增结构化字段填充率与墙钟时间计数**：让"某些通道没在用"可见。
- `examples/verify_corpus.rs`：对任意库运行 7 条 v1.2 验收断言的发布门禁工具（退出码 0/1）。
- `examples/dump_memories.rs`：库内容 NDJSON 导出，用于语料审计。

### Changed

- `ConstraintRecallRequest::default().top_k`: 50 → 64
- `taodb_recall` 响应新增 `anchor_source` / `order` / `days` / `superseded_by`
- `taodb_memorize` 响应新增 `time_precision` / `senses_count` / `body_sensations`，
  并在未设 `emotional_mark` 时给出衰减提示
- 叙事层召回与感官召回均排除 supersession 记录（它继承原容器，否则污染每条相关召回）

### Upgrade notes

- **无需迁移**：`Memory` 结构未变（失效关系存在独立 redb 表，老库打开时自动创建）。
- 建议升级后依次执行 `taodb reindex --data <dir>` 与 `taodb decay --data <dir>`，
  然后用 `examples/verify_corpus` 确认 7 项断言通过。
- `TAODB_DECAY_LEGACY=1` 可保留 v1.1 的衰减行为一个版本周期。

## [1.1.0] - 2026-07-28

### Added
- `taodb_supersede` MCP tool — explicit invalidation via permanent supersession event (ADD-only, original memory preserved as history)
- HTTP `POST /v1/memories/:memory_id/supersede` endpoint for parity
- README repositioned as **"sidecar memory backend for LLM agents"** with K8s sidecar analogy (Istio-for-memory framing)
- 4 new unit tests in `tests/supersede.rs` covering: original preservation, permanence under decay, container sharing for recall, and not-found handling

### Changed
- README: added `taodb_supersede` row to MCP tools table, with semantic distinction from `taodb_forget` (forget = hard delete, supersede = mark invalidated)
- README: 顶部和中文摘要都加了 sidecar 定位（一句话 Istio 类比）

## [1.0.0] - 2026-07-03

### Added
- Initial public release — built for AI Creators
- MCP server with 8 tools (`taodb_memorize`, `taodb_recall`, `taodb_recent`, `taodb_forget`, `taodb_stats`, `taodb_decay`)
- HTTP REST API (`/v1/memories`, `/v1/recall`, `/v1/recent`, `/v1/decay`, `/v1/stats`, `/v1/users`, `/v1/projects`)
- Three-layer memory architecture: Constraint (permanent rules) / Narrative (decaying events) / Sensory (cross-domain triggers)
- Multi-tenant user/project isolation
- CRC32 data integrity verification
- Temporal-spatial indexing via redb B-tree
- Reconsolidation boost on recall (+0.05 energy)
- Energy floor mechanism for permanent memories (0.0 transient → 0.7 permanent)
- Dual protocol support (MCP + HTTP)
- Cryptographic token generation (rand + OS CSPRNG)
- Sensory indexing (Proust involuntary memory — cross-container, cross-timeline recall by texture/mood/pattern)
- `taodb_recall_constraints` and `taodb_recall_sensory` tools
- Multi-dimensional recall (道/天/地/人/物) with weighted scoring
- English and Chinese documentation
