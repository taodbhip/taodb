# 架构与边界

> 读者：贡献者、评测者，以及任何要把 taodb 与记忆/RAG 系统对比的人。
> 状态：反映 **v2.0 + v2.1** 实现（schema 2、DSH 宿主插件、商业版许可）。标注在 *未实现 / 延后* 下的内容不是已交付能力。这些选择背后的设计理念见 [设计哲学](philosophy.md)；v2 概念见 [核心概念](concepts.md)；升级见 [迁移到 v2.0](migration-v2.md)。

## taodb 是什么（不是什么）

taodb 是**面向 LLM agent 的本地优先、可验证、证据优先记忆基础设施**。它把事实、决策、事件与显式规则作为原始证据保存，附带显式时间、容器、能量地板与生命周期标签，并在清晰默认值以及（HTTP 下）显式配额、隔离与团队 ACL 下取回。

- **不是数据库。** 它是目的明确的记忆层；redb 只是实现细节。
- **不是搜索引擎，也不是向量存储。** 默认路径零外部依赖、零 LLM 调用、零 embedding。
- **不是 RAG 平台、知识图谱或 agent。** 宿主 LLM 读取返回的证据并自行判断相关性；taodb 不替用户做相关性裁决。
- **原始证据是唯一真相。** taodb 不自动摘要、不改写、不自动抽取记忆；巩固是显式派生、可回滚的层，捕获材料留在收件箱直到被晋升。

由此得到两个产品属性：

1. **默认零依赖路径。** 存储、索引、召回、衰减、审计与删除在单二进制内离线完成；不需要 API key、网络、embedding 模型或模型调用。可选 `hybrid` lane 是哈希 n-gram 向量（词法，不是语义），默认关闭。
2. **证据优先。** 每条返回的记忆都是原始文本 + 结构标签；不存在悄悄替代原文的"摘要记忆"。

## v2 记录模型

记录以 JSON envelope 存在 `records` 表（value = CRC32(JSON)），codec `json-envelope-v2+crc32`，`format=2`、`schema=2`。完整旧 `Memory` 载荷嵌入 `content`；`tags`、`anchors`、`time`、`id` 是写入时由同一内容派生的索引投影。

正交轴：

- **kind** —— 用户：`constraint`、`decision`、`event`、`fact`、`procedure`、`reference`；内部：`supersession`、`capture`。默认：constraint → `constraint`，narrative → `event`。内部 kind 不能直写。
- **tier** —— 仅约束：`always`、`scoped`（默认）、`reference`。`always` 要求已确认 `provenance.authority` ∈ {`user`, `user_confirmed`, `project_policy`}。
- **scope** —— `user`、`project`、`space`、`visibility`（默认 `project`）。
- **time** —— 四元：`occurred`（fabula：`clock`、`timeline`、`ordinal`、`label`、`absolute_ns`、`precision`）、`presentation`（syuzhet：`chapter_index`、`order`）、`recorded`（墙上时钟）、`valid`（`from_ns`、`to_ns`）。具名 timeline（`chapter`/`day`/`epoch`/`custom`）经 `taodb_maintain(op="timeline_add")` 定义并存于 meta。
- **retention** —— `policy`（`transient`/`standard`/`durable`/`permanent`）、`floor`、`decay_model`（`reciprocal-30d`）、`half_life_days`（30）、`review_by_ns`、`ttl_days`（仅 capture）。
- **provenance** —— `source`、`authority`、`actor`、`session`、`model`、`confidence`。用户可写 authority：`user`、`user_confirmed`、`project_policy`；`agent` 与 `auto_capture` 不可用于 `always`。
- **version** —— `revision`、`content_hash`（`sha256:` + serde JSON content 的 SHA-256）、`created_at_ns`、`updated_at_ns`。`expected_revision` 不匹配 → `version_conflict:`（MCP code `version_conflict`，HTTP 409）。
- **links** —— `supersedes`、`refines`、`derived_from`、`contradicts`、`depends_on`、`related`、`superseded_by`。`supersedes`/`superseded_by` 由引擎管理；`derived_from` 标记派生记录（默认排除）。
- **status** —— `active`、`superseded`、`retracted`、`archived`、`tombstoned`、`inbox`、`quarantined`、`rejected`。默认 recall/brief 只显示 `active`。
- **extensions** —— `consolidation`、`capture`、`notes`。

**升级。** 打开 v1 库会先把库复制为 `taodb.redb.v1.bak`（若不存在），在原库内把 `memories` + `supersession` 迁为 `records`，旧 `memories` 表保留为只读备份，写 meta `migrated_from=v1` 与 `migrate` 审计事件，并报告被跳过的损坏记录。`taodb migrate --dry-run` 在临时副本上预览。`format > 2`、`format=0`、codec 不符或枚举布局不兼容都会明确报错拒绝。见 [迁移到 v2.0](migration-v2.md)。

## 哪些是结构索引，哪些是词法辅助

taodb 的结构索引是**时间、容器/scope、能量地板、links/supersession 与 anchors**。

- **时间**是一等索引：召回锚点默认从库内叙事记忆推导（或显式锚点），而非墙上时钟，除非调用方显式传入墙上时间锚点；默认时间序输出（顺序即因果）。
- **容器**是一等空间标签；同族容器展开与 `人物:`/`场景:`/`物件:` 家族解析是引擎的显式行为。
- **能量地板**是保留/优先级轴，不是类型；它约束衰减下限并用于 `min_energy`。
- **links 与 supersession** 是结构化历史：`taodb_invalidate(op=supersede)` 保留目标为历史并链接两者；`retract`、`archive`、`tombstone`、`purge`、`crypto_shred` 扩展了阶梯。
- **Anchors** 通用化感官触发（`senses` / `感官:` 投影产生 `ns=sensory` anchors）；显式 anchors 可用其他命名空间（如 `place`）。anchor 过滤要求精确 `ns+key` 命中。

**词法**层是确定性辅助：CJK bigram + ASCII 词/数字 token 作为打分项（权重 0.5），不扩大候选。**可选 `hybrid` lane**（默认关闭，也可由 `TAODB_HYBRID=1` 启用）把 CJK unigram/bigram + ASCII token 哈希到 512 维计数向量、L2 归一化、对全库文本算 cosine，并给选择分加 `1.0 × cosine`。它是**哈希 n-gram 向量，不是语义 embedding**；关闭时不改变任何结果。外部 embedding provider 不属于 v2.0。

召回流程：按 mode 取候选 → 硬过滤（状态/排除开关、kind、timeline、anchors、as_of、容器、时间窗、章回窗、能量、persons/locations/objects）→ 打分 → 选择（structural 按分取 top-k，或 relevance）→ 输出排序 → 预算打包（字符截断、token 预算、cursor）→ 可选 link 展开 / 分组。`warnings`、`recall_paths`、`scoring_breakdown`、`explain`、`lanes`、`truncated`、`omitted_*`、`next_cursor`、`capabilities` 全部可见。

## 约束、分级与 Brief

- `memory_type=constraint` 或 `kind=constraint` 必须显式；`energy_floor >= 0.5` 的叙事记忆仍是叙事。
- **约束永不衰减。** 其存储能量不被衰减；退役方式是用 supersede/retract。
- 分级：`always`（最先，受 `always_budget` 限制；要求已确认 authority）、`scoped`（默认；`scope_tags` 相交；空 tags = 全局）、`reference`（最后，仅 `include_reference=true`）。
- `taodb_brief` 确定性且带 token 预算（`token_budget` 1200、`always_budget` 400、`max_items` 64）。stale 约束（`valid.to_ns` 或 `review_by_ns` 已过期）以及因 `budget` / `reference_not_included` / `stale` / `max_items` / `derived` 被省略的条目都会报告；相同 `content_hash` 去重并保留更高 tier。token 估算为 `heuristic-v1`：CJK ≈ 1 token/字，其他 ceil(n/4)，非空 ≥ 1。
- **不宣称自动注入。** brief 产出文本与 `expand` IDs；在会话开始调用并注入是宿主 agent 的职责（skills / instructions / hooks）。通过 hooks/DSH 插件在宿主侧自动注入在 v2.0 **未实现**。旧别名 `taodb_recall_constraints` 保留旧列表形状。

## 衰减与重新巩固

```text
能量 = 强度 x 关联度 / (1 + dt / (30 叙事日))
```

- **30 叙事日是半值点**，不是指数半衰期：30 天 → 1/2，60 天 → 1/3，365 天约 **7.6%**。
- 衰减受 `energy_floor` 下限约束；约束不参与。衰减改变权重，不改变证据。
- **召回 boost** 为每次 `+0.05`、上限 1.0、**仅会话内**（存在内存、不落盘、只影响 effective energy），并在 decay/forget 清空。
- `taodb_maintain(op="decay")`（或旧 `taodb_decay` / CLI `taodb decay`）按叙事锚点物化衰减；这是维护操作，不需要每次会话运行。

## 遗忘阶梯、审计与 crypto-shredding

- **Supersede** 保留历史；目标与 supersession 记录默认都排除，`include_superseded=true` 可见。**Retract** 标记 `retracted` 并保留内容。**Archive** 标记 `archived`（保留内容）。**Tombstone** 清除内容但保留元数据/links/审计。**Purge** 物理删除记录、派生索引及关联 supersession 记录。**Crypto-shred** 需要 `TAODB_MASTER_KEY` 与密封存储（见下）。
- `taodb_forget`（默认 `mode=purge`）接受 `expected_revision`；失败的 `crypto_shred` 不会删除记录。
- **审计**是 `audit` 表中只追加哈希链（key = 序号）。每条事件存 `seq, ts_ns, action, actor, target_ids, before_hash, after_hash, reason, detail, prev_hash, hash`；`hash = "sha256:" + sha256_hex(prev_hash|seq|ts_ns|action|actor|sorted_targets|before_hash|after_hash|reason|detail_json)`（None → 空串）。**不记录记忆正文或查询文本。** `taodb_maintain(op="audit")` 用 `after_seq`/`limit` 读取；`op="verify_audit"` 重算并校验链。每次变更（remember/update/supersede/retract/link/archive/tombstone/purge/crypto_shred/decay/reindex/migrate/capture/promote/reject/consolidate/rollback_derived/sweep_inbox/timeline_define/import）都追加事件。
- **审计局限：** 链能发现未重写整条链的编辑、删除、断档与头不一致；但**不能**抵御同时重写所有行与 meta 头的攻击者；需要更强保证时在外部保存 `audit_head_seq`/`audit_head_hash` 锚点。备份（含 `.v1.bak`）可能保留 purge 前的正文与密文。

### Crypto-shredding（experimental）

- `src/crypto.rs` 实现依赖无关的组合：HMAC-SHA256 + SHA-256-CTR 流加密；每条记录随机 32 字节 data key；wrapped key（`CTR(master_key, nonce, "wrap") XOR data_key`）；密文（`plaintext XOR CTR(data_key, nonce, "data")`）；tag（`HMAC(data_key, nonce||ciphertext)`；encrypt-then-MAC）。
- 启用：设置 `TAODB_MASTER_KEY`（非空）→ `SHA-256(value)` 作为 32 字节 master key。新写/更新记录静态密封；读取时解密；解密失败会跳过并计数，不会 panic。未启用时存储仍是明文 JSON。请将 key 与数据库分开备份：丢失 key 即丢失密封记录。
- `taodb_forget(mode="crypto_shred")` 需要 key；没有 key 时调用以 `crypto_shred_requires_master_key` 失败且记录保持完整。有 key 时记录变为墓碑元数据、内容清空、密文/密钥丢弃，并写 `crypto_shred` 审计。
- **限制：** 这是**自行组合、未经第三方密码学审计**的方案，标记为 experimental。redb/备份页可能残留旧密文；crypto-shredding 不保证每个备份或历史页被物理擦除。把它当作务实的密钥销毁机制，而不是合规级擦除证书。

## 捕获收件箱与巩固

- **捕获**（`capture=true`）：`kind=capture`、`status=inbox`（`quarantine=true` 时为 `quarantined`）、provenance `auto_capture`、`retention.ttl_days` 默认 7（expires at recorded + ttl_days）。捕获不能带 `tier` 或 `memory_type=constraint`。捕获永不进入默认 recall/brief；收件箱由 `taodb_maintain(op="inbox")` 列出（带 `expired` 标记）；`promote` 将其变为 active 并设已确认 authority（默认 `user_confirmed`；可改成 constraint 并设 tier）；`reject` 标记 `rejected` 同时保留内容并写审计；`sweep_inbox` 显式 purge 过期捕获（打开库时不自动运行）。
- **巩固**（`maintain op="consolidate"`）：新的派生记录，带 `derived_from` 链接到每个来源（来源必须存在且自身不是派生/墓碑），`kind` 默认 `fact`（永不 `constraint`），provenance 默认 `agent_inferred`/`agent`，`extensions.consolidation={model,prompt,source_ids}`。派生记录默认排除（`include_derived=true` 可查看），可由 `rollback_derived` 删除（仅派生记录；有审计）。巩固永不替代原始证据。

## 接口面

### MCP（个人 agent 主入口）

7 个核心工具：`taodb_remember`、`taodb_recall`、`taodb_get`、`taodb_brief`、`taodb_invalidate`、`taodb_forget`、`taodb_maintain`。旧别名仍可 dispatch：`taodb_memorize`、`taodb_recent`、`taodb_recall_narrative`、`taodb_recall_sensory`、`taodb_recall_constraints`、`taodb_supersede`、`taodb_stats`、`taodb_decay`、`taodb_reindex`。Resources `taodb://project/constraints`、`taodb://project/stats`、`taodb://memory/{id}`；prompts `session_start`、`session_end`、`constraint_review`。见 [API 参考](api-reference.md)。

### HTTP（可选商业/团队通道）

MCP stdio 是个人 agent 的主入口；HTTP 是面向团队、远程/企业部署、多租户与系统集成的可选商业通道。保持默认路径无需启动服务器。HTTP v2 包含：

- `/v1` 端点（兼容）与 `/v2` 端点：`POST /v2/memories`、`GET /v2/memories/:id`、`POST /v2/memories/:id/invalidate`、`DELETE /v2/memories/:id`、`POST /v2/recall`、`POST /v2/brief`、`POST /v2/maintain`。
- Team/ACL：团队（owner/admin/editor/reader）、团队所属项目、按项目 `shared_with` 授权（user/team × reader/editor/admin）、有效角色解析；越权访问私有项目返回 404。团队文件在 `<data>/teams/<id>.json`（0600）；管理动作追加到 `<data>/audit/tenant.jsonl`（哈希链 JSONL）。**商业版（v2.1）**：Team 功能需要有效 Team/Enterprise 许可（`taodb license ...`、`TAODB_LICENSE`、`TAODB_LICENSE_FILE` 或 `<data>/license.key`）；否则门控端点返回 402 `team_features_require_license`，seats/teams 超限返回 402 `license_limit_exceeded`；`GET /v1/license` 返回 plan/limits/features。个人项目、`/v2/*` 与 MCP 在 Community 下免费可用。
- 安全：默认绑定 `127.0.0.1:8765`；无默认 admin token；用户 token 以 SHA-256 哈希存储、常量时间比较；项目必须显式创建；ID/路径校验与 containment；JSON 错误信封 + 状态码（400/401/403/404/405/409/413/415/422/429/500）；配额（月召回 1000/用户/月 → 429；存储 100 MB/用户 → 413）、限流（600 请求/分钟/token → 429 + `Retry-After`）、2 MB 请求体上限；store LRU 32。
- HTTP **不**代理本地 daemon；HTTP server 自己拥有 store（每个 store 一个进程）。
- v2.1 未实现：SSO/OIDC/SCIM、逐端点 OpenAPI 规范/SDK、持久化/分布式限流与配额状态（当前进程内、按 UTC 月）、跨区域复制、托管云同步。

见 [HTTP API](http-api.md) 与 [SECURITY.md](../../SECURITY.md)。

### CLI

`mcp --socket`、`daemon --socket`、`migrate [--dry-run]`、`audit [--after-seq N] [--limit N] [--verify] [--socket]`、`brief [--token-budget N] [--always-budget N] [--include-reference] [--scope-tags ...] [--json]`、`get --id <id> [--json]`、`license status|activate|verify`、`export`/`import`（v2 JSONL）、`decay`/`reindex`（支持 `--socket`）、`serve`、`init`、`user-create`/`project-create`/列表。`taodb --version` → `taodb 2.1.0`。

### Daemon（单所有者本地 socket）

- `taodb daemon --data <dir> --socket <path> [--socket-mode 0600]`。单进程拥有数据目录下所有 store，让多个 MCP 会话、维护 CLI 与 hooks 共享一个所有者，而不是争抢 redb 锁。
- 协议：Unix domain socket 上换行分隔 JSON。请求 `{id, op: "call_tool"|"maintain"|"ping"|"shutdown", user, project, tool, args, maintain}`；响应 `{id, ok:true, result}` 或 `{id, ok:false, error, code}`。错误码：`invalid_request`、`unknown_op`、`unknown_tool`、`tool_error`、`unknown_maintain_op`、`maintain_error`、`store_error`、`request_too_large`、`internal_error`。请求上限 8 MiB。
- `taodb mcp --data <dir> --socket <path>`（或 `TAODB_DAEMON_SOCKET`）把工具调用转发到 daemon，不在本地开 store；daemon 还接受 `maintain`（stats/decay/reindex/audit/verify_audit/migrate_info/sweep_inbox/inbox/promote/reject/consolidate/rollback_derived/timeline_add/timelines）、`ping`、`shutdown`。
- 安全：socket 默认权限 `0600`（同用户 IPC；无 token 层）。已有非 socket 文件/目录/符号链接 → 报错（绝不删除）；stale socket 仅在它是 socket 且 `ping` 失败时才替换；活着的 daemon 会拒绝第二个 daemon 占用同一 socket。每连接一个 task；工具/维护工作跑在 `spawn_blocking`；优雅关闭会排空在途工作并移除 socket。

## 项目指令是不可信输入

`.taodb/instructions.md` **默认不加载**。只有 MCP 服务器环境设置 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`（或 `true`）时才加载，大小上限 32 KiB，并标记为项目提供的低优先级数据。`taodb init` 会把 opt-in 写入 `.mcp.json`。召回的记忆文本、捕获文本与巩固文本同样是数据；宿主 system prompt 与用户才是权威。

## 已实现与未实现

### v2.0 + v2.1 已实现

- Schema v2 JSON envelope：`kind/tier/scope/time/retention/provenance/version/status/links/extensions`；四元时间；具名 timelines；`expected_revision`/`version_conflict`；v1→v2 自动迁移（`.v1.bak` 备份 + `--dry-run`）；`export`/`import` v2 JSONL。
- 7 工具面 + 旧别名 + `taodb_get`；Resources/Prompts；更新后的 instructions。
- 约束分级（`always`/`scoped`/`reference`）+ 确定性 token 预算 `taodb_brief`，带 stale/omitted/truncated 可见性与 `expand` IDs。
- 统一检索管线：mode narrative/constraint/anchor/recent/ids/links/search；过滤器；`rank`；`token_budget`/`max_chars_per_item`/`cursor`；`explain`；`hints`/`candidate_ids`；`group_by`；`expand_links`；`as_of_ns`；可选哈希 n-gram `hybrid` lane（默认关闭）；`capabilities`。
- 遗忘阶梯：supersede/retract/archive/tombstone/purge（有 key 时 crypto_shred）；`expected_revision`；只追加审计日志 + `verify_audit`；可选 experimental crypto-shredding。
- 捕获收件箱（`capture`、`quarantine`、TTL、`inbox`/`promote`/`reject`/`sweep_inbox`）与派生巩固（`consolidate`/`rollback_derived`、`derived_from` 链接）。
- Daemon + UDS 客户端（单 store 所有者；`mcp --socket`；经 daemon 做维护）。
- Team/ACL + `/v2` HTTP 端点 + 租户审计 JSONL；HTTP `/v1` 兼容。
- CLI v2（`migrate`、`audit`、`brief`、`get`、`daemon`、`mcp --socket`、`export`/`import` v2）；版本 2.0.0。
- `benchmarks/` 下的可复现组件基线 harness（见下）；v2 文档与哲学页面。
- **DSH 原生接入（v2.1）**：仓库根是 DSH bundle（`taodb-dsh-mcp` 2.1.0）：MCP stdio（7 工具 + 旧名别名）+ **Host 插件**（`integrations/dsh/host/index.js`）。在 `agent/created`（非 subagent）时把 token 预算约束 brief 作为不可信数据通过 `agent.inject()` 注入。它读取 MCP server 启动时及写操作后维护的派生快照 `brief.snapshot.json`（MCP 持有 redb 独占锁，第二个 opener 会失败），无快照时回退 `taodb brief --json` CLI，超时/失败仅记日志并静默降级。快照是派生缓存，不是真相源。
- **商业版与许可（v2.1）**：Community（免费；Core MIT）/ Team / Enterprise。离线 HMAC 许可（`TAODB1.<hex payload>.<hex mac>`）、`taodb license status|activate|verify`、`GET /v1/license`；Team 功能（团队、共享、ACL、租户审计、团队项目访问）门控为 402 `team_features_require_license` / `license_limit_exceeded`；seats/teams 限额来自许可。HMAC 密钥为构建期值（`TAODB_LICENSE_SECRET`；空/未设置时源码构建回退演示用 dev secret）。这是 edition/合规门控，**不是强 DRM**。见 [COMMERCIAL.md](../../COMMERCIAL.md)、[定价](pricing.md)、[条款](../../TERMS.md)、[隐私](../../PRIVACY.md)。

### 未实现 / 延后（v2.2+）

- 其他宿主（Claude Code/Cursor 等）的自动注入 hooks；**DSH 宿主插件已在 v2.1 实现**（会话创建时注入一次 brief，不可信数据，失败静默降级）。MCP resources/prompts 仍可供其他宿主调用。
- 外部 embedding/rerank provider（只有内置哈希 n-gram hybrid lane；默认关闭）。
- 多机同步/CRDT；图数据库；通用 RAG；输出 QC。
- SSO/OIDC/SCIM；逐端点 OpenAPI + SDK；持久化/分布式限流或配额状态（进程内按 UTC 月）；HTTP 代理 daemon；托管云同步/托管服务；合规认证（SOC2/ISO）、DPA、SLA；OEM 嵌入。
- 与竞品的正面对比基准、厂商数字复现与外部验证；仓库的 L2 合成基线不能替代这些。
- 对 crypto/密封方案的第三方审计；合规级擦除保证。
- "约束永不遗漏"的注入保证；超出确定性词法/哈希向量 lane 的语义/多语言召回保证。

## 基准与证据卫生

- `benchmarks/` 保存由 `examples/bench_baseline.rs` / `scripts/bench_baseline.sh` 生成的可复现 **L2 组件基线**：确定性合成语料、中/英/创作查询的 recall@k/MRR/coverage、容器/时间/叙事/感官/约束查询、supersede 排除、forget、截断、确定性、时延分位、存储大小。当前基线与注意事项见 [benchmarks/README.md](../../benchmarks/README.md)。
- 它是**组件级合成基线**：不是语义 QA、不是 SOTA、不是 L3 端到端任务评测，不可与 LoCoMo/LongMemEval 直接比较。相关性查询依赖容器/时间提示与轻量词法 overlap；不可外推为任意自然语言问答能力。
- 不要引用旧 `pgvector` "0/5 vs 5/5" 对比：仓库没有可复现脚本或数据，已撤下。不要把厂商自报数字（如 Mem0、Zep）当作独立事实或正面对比。
- 参考：EM-LLM 为 Fountas 等（arXiv:2407.09450）；Shadow-Loom 为 arXiv:2605.02475（2026-05）；普鲁斯特无意记忆是文学概念，不是论文。见 [为什么不是向量数据库？](../why-not-vector-db.md#references)。

---

返回 [文档首页](index.md) · [设计哲学](philosophy.md) · [迁移到 v2.0](migration-v2.md)
