# TaoDB 设计方案（v2.1）

> 状态：**v2.1（schema 2 + DSH 宿主插件 + 商业版许可）已发布（tag v2.1.0，2026-12-28）**。本文描述当前实现与明确延后的边界；未交付能力不写成现状。设计哲学详见 [docs/zh/philosophy.md](docs/zh/philosophy.md) / [docs/en/philosophy.md](docs/en/philosophy.md)；实现/延后边界见 [docs/zh/b-lite.md](docs/zh/b-lite.md)；概念见 [docs/zh/concepts.md](docs/zh/concepts.md)；迁移见 [docs/zh/migration-v2.md](docs/zh/migration-v2.md)。

## 零、定位：LLM 的海马体

TaoDB 是 LLM 的**海马体**，不是大脑，不是数据库，不是搜索引擎，不是向量存储，不是 agent，也不是通用 RAG 平台。

- LLM = 大脑（理解、判断、创作）
- Skills / System Prompt = 工作记忆（当前任务的操作流程）
- TaoDB = 海马体 / 长期记忆（跨会话的原始证据 + 时空/感官索引 + 生命周期）

taodb 是**面向 LLM agent 的本地优先、可验证、证据优先记忆基础设施**。它只做宿主不可靠的部分：**持久化原始证据、时间/容器/能量/失效链的结构索引、显式生命周期（衰减、supersede/retract/archive/tombstone/purge）、显式派生巩固、可校验审计、以及（HTTP 下）认证/隔离/配额/团队 ACL**。理解与综合归宿主。

## 一、设计哲学（设计承诺 ≠ 能力宣称）

这些概念是让默认值自洽的设计承诺，不是宣称 taodb 有意识、理解语义、永不遗忘或能自动注入约束。每个概念都对应具体字段、默认值或工具（详见 [设计哲学](docs/zh/philosophy.md)）：

| 概念 | 含义 | 具体机制 | v2.0 状态 |
|---|---|---|---|
| **海马体** | 大脑判断；海马体存原始证据、建索引、放手 | 原始证据唯一真相（envelope `content` 保存完整 `Memory`）；时空/感官索引；显式派生巩固（`derived_from`、可回滚）；遗忘阶梯 + 审计 | 已实现 |
| **时空** | 何时、何地；身体横跨两者 | 四元时间（occurred / presentation / recorded / valid）+ 具名 timeline；容器/scope；感官/通用 anchors | 已实现 |
| **道** | 不可违背的规律 | 显式约束永不衰减；`tier=always` 是"道"的操作化形式，要求已确认 authority；预算 brief 把 always 排在最前 | 已实现 |
| **天** | 时 | 四元时间 + 具名 timeline；锚点来自库内叙事时间；默认时间序；`as_of_ns` 有效时间过滤 | 已实现 |
| **地** | 空间 / 容器 | 容器与同族解析；`scope`；`group_by`；HTTP 团队空间/ACL | 已实现 |
| **人** | 身体 / 情绪 / 感官 | `senses`、`body_state`、`emotional_mark`、感官索引；通用 `anchors` | 已实现 |
| **物** | 物件链与证据 | `物件:` 容器、`links`（supersedes/refines/derived_from/contradicts/depends_on/related/superseded_by）、`mode=links`/`expand_links`、provenance、审计 | 已实现 |
| **无为** | 引擎不替宿主做语义判断 | 不自动抽取/摘要/改写/裁决冲突；自动捕获默认关闭；巩固只做显式派生；不静默丢原始证据；截断/省略/降级可见 | 已实现 |
| **反者道之动** | 失效与遗忘是记忆的一部分 | supersede/retract/archive/tombstone/purge 阶梯 + 可选 crypto_shred + 审计；预算与遗忘是"损之又损"，只减少呈现与权重、不删真相（显式 purge/crypto-shred 除外） | 已实现（crypto experimental） |

## 二、硬不变量

1. **默认路径零外部依赖**：无网络、无 API key、无 embedding、无 LLM；单二进制 + 本地 redb 文件。可选 hybrid 为哈希 n-gram 向量（默认关闭、非语义）。
2. **原始证据是唯一真相**：不自动摘要、不自动改写、不自动抽取；写入由 agent/用户显式完成；巩固只能是显式派生且可回滚；捕获只在收件箱直到显式晋升。
3. **不静默**：截断、降级、损坏、跳过、校验失败、省略、拒绝必须可见（`truncated`、`warnings`、`omitted_count`/`omitted_ids`、`skipped_records`、`degraded_reason`、`crc_mismatch_count`、`stale` 等）。
4. **不替宿主判断**：引擎不做真相裁决、规划或输出 QC；`possible_conflicts` 只是确定性候选。
5. **顺序即因果**：叙事召回默认时间序；`recent_first` 可选；相关性排序需显式 `rank=relevance`。
6. **错误/安全优先**：ID 校验、路径 containment、token 哈希、默认绑定本地、项目必须存在、配额/限流、指令信任边界、ACL 不泄露私有项目存在性。
7. **可迁移/可回滚**：v2 引入 JSON envelope 时自动备份（`taodb.redb.v1.bak`）、`migrate --dry-run`、旧 `memories` 表只读保留、迁移审计；格式高于本二进制或布局不兼容时拒绝打开。

## 三、v2.0 架构

### 3.1 记录模型（schema 2）

`records` 表：key = ULID，value = CRC32(JSON `RecordEnvelope`)；`format=2`、`schema=2`、codec `json-envelope-v2+crc32`。envelope 包含：`schema/id/kind/tier/scope/tags/anchors/content/time/links/provenance/retention/version/status/extensions`。`content` 是完整旧 `Memory`（不丢 v1 字段）；`tags`/`anchors`/`time`/`id` 是写入时由同一内容派生的索引投影。

- **kind**：用户 `constraint|decision|event|fact|procedure|reference`；内部 `supersession|capture`（不可直写）。默认：constraint→constraint，narrative→event。
- **tier**：仅 constraint；`always|scoped|reference`，默认 scoped；`always` 要求 `authority ∈ {user, user_confirmed, project_policy}`，否则 `always_requires_confirmed_authority...`。
- **time**：`occurred`（clock/timeline/ordinal/label/absolute_ns/precision）、`presentation`（chapter_index/order）、`recorded`、`valid`（from_ns/to_ns）；具名 timeline 存在 meta（`timeline_add`/`timelines`）。
- **retention**：`policy`（constraint→permanent；floor≥0.5→durable；floor>0→standard；否则 transient）、`floor`、`decay_model: reciprocal-30d`、`half_life_days: 30`、`review_by_ns`、`ttl_days`（仅 capture，默认 7）。
- **provenance**：source/authority/actor/session/model/confidence；MCP 默认 `agent`/`agent_inferred`；CLI/HTTP 用户默认 `user`/`user_explicit`；capture→`auto_capture`；迁移→`legacy`。
- **version**：revision、`content_hash = sha256:`+SHA-256(content JSON)、created/updated ns；`expected_revision` 不匹配 → `version_conflict:`（HTTP 409 / MCP code `version_conflict`）。
- **links**：`supersedes`/`superseded_by` 由引擎管理（supersede）；`derived_from` 由 consolidation 写入；用户可通过 remember 或 `op=link` 加 `refines`/`contradicts`/`depends_on`/`related`。
- **status**：`active|superseded|retracted|archived|tombstoned|inbox|quarantined|rejected`；默认召回/brief 只含 `active`。

### 3.2 索引与召回

结构索引（道家五层的操作化：天/地/道/人/物）：

- **时间（天）**：叙事时间索引 + 四元时间投影；锚点取自库内叙事记忆或显式锚点；负时间符号位翻转；`insertion_order` 持久化；`chapter_span` 章回窗；`as_of_ns` 有效时间过滤。
- **容器（地）**：倒排/计数索引 + 同族展开；`persons/locations/objects` 裸名映射 `人物:`/`场景:`/`物件:` 家族；`scope` 与 HTTP Team/ACL。
- **能量（道）**：有效能量打分（权重 2.0）与 `min_energy` 过滤；`energy_range` 取真实 topN。
- **失效链（物）**：supersession map + envelope `status`/`links`；默认排除 superseded/supersession；`include_superseded` 看历史。
- **感官/锚点（人）**：`senses` + `感官:` 投影的 sense_index；通用 anchors（ns/key/weight/source）。
- **links**：`mode=links` BFS（`depth`、`link_types`）；`expand_links` 主结果后 1 跳追加。

词法辅助：确定性 CJK bigram + ASCII 词/数字 token overlap（权重 0.5；不扩大候选；非语义/embedding/BM25/LLM）。五维 `dimensions` 固定权重：天 3.0 / 地 2.0 / 道 2.0 / 人 2.0 / 词法 0.5；`物` 只展开物件候选。

**统一检索管线**（`src/pipeline.rs`）：mode=`narrative`（默认）/`search`/`constraint`/`anchor`/`recent`/`ids`/`links`；过滤 kinds/timeline/anchors/as_of/include_*/containers/time/chapter/persons/locations/objects/senses；`rank=structural|relevance`；`order=chronological|recent_first`；`token_budget` + `max_chars_per_item` 打包（`…` + `text_truncated`）；不透明 `cursor` 分页（不重不漏）；`explain`；`hints`/`candidate_ids`；`group_by`（tag/kind/timeline）；`expand_links`；`hybrid`（可选 512 维哈希 n-gram 向量 + cosine，权重 1.0；默认关闭，`TAODB_HYBRID=1` 可启用；关闭时结果不变）；`capabilities`。`truncated`/`omitted_count`/`omitted_ids`/`next_cursor`/`warnings` 可见。

### 3.3 约束分级与 brief

`src/brief.rs`：`compile_brief(&Store, &BriefRequest) -> BriefOutput`。`token_budget=1200`、`always_budget=400`、`max_items=64`、`include_reference=false`、`include_derived=false`、`scope_tags`。排序 always → scoped → reference；stale（`valid.to_ns`/`review_by_ns` 过期）不进 brief 但列入 `stale`/`omitted`；同 `content_hash` 去重保留更高 tier；每行 `[id] (tier) text`；标题 `# Constraints brief`；token 估算 `heuristic-v1`（CJK≈1/字，其他 ceil(n/4)，非空≥1）；`omitted` 原因 `budget|reference_not_included|stale|max_items|derived`；`expand` 为纳入 IDs。旧 `taodb_recall_constraints` 保留旧返回。

### 3.4 生命周期：失效、遗忘阶梯、审计、crypto

- **supersede**：保留目标为历史，写 supersession 记录（`kind=supersession`、floor 0.3、继承叙事时间），目标 `status=superseded`，links `supersedes`/`superseded_by`；默认两者都排除。
- **retract**：`status=retracted`，内容保留。**archive**：`status=archived`，内容保留。**tombstone**：`status=tombstoned`，清空内容、保留元数据/links/审计。**purge**：物理删除 + 级联派生索引与关联 supersession。**crypto_shred**：需 `TAODB_MASTER_KEY`；否则 `crypto_shred_requires_master_key` 且不删记录。
- **审计**（`src/audit.rs`）：`audit` 表（key=seq u64 BE，value=AuditEvent JSON）+ meta `audit_head_seq`/`audit_head_hash`；`hash = sha256:`+sha256_hex(`prev_hash|seq|ts_ns|action|actor|sorted_targets|before_hash|after_hash|reason|detail_json`)；不记录正文/查询文本；`verify_audit` 从头重算检测断链/篡改/删除/头不一致。局限：不能抵御同时重写所有行与 meta 头的攻击者。
- **crypto**（`src/crypto.rs`，experimental）：HMAC-SHA256 + SHA-256-CTR 流加密；每条记录随机 32B data key；wrapped key；encrypt-then-MAC tag；`TAODB_MASTER_KEY` 非空时新写/更新密封；解密失败跳过并计数；**未经第三方审计**；备份/历史页可能残留密文。

### 3.5 捕获与巩固

- **capture**：`capture=true` → `kind=capture`、`status=inbox`（`quarantine=true` → `quarantined`）、`provenance=auto_capture`、TTL 默认 7 天（expires = recorded + ttl_days）；禁 tier/constraint；默认不进 recall/brief；`inbox`/`promote`/`reject`/`sweep_inbox`；打开库不自动清理。
- **consolidation**：`consolidate` 强制 kind ∈ {fact,decision,procedure,reference,event}（禁 constraint）、`derived_from` 链接到每个来源、来源必须存在且非 derived/tombstoned、provenance 默认 `agent_inferred`/`agent`、`extensions.consolidation={model,prompt,source_ids}`；默认排除，`include_derived=true` 可见；`rollback_derived` 仅删除派生记录；全部审计。

### 3.6 并发与多进程：daemon

redb 单写者；单进程单库。`taodb daemon --data <dir> --socket <path>` 用 Unix socket 换行 JSON 协议（`call_tool`/`maintain`/`ping`/`shutdown`）独占所有 store，按 `(user, project)` 懒创建并缓存 `TaodbMcp`；`taodb mcp --socket` 转发工具调用；`decay`/`reindex`/`audit` 支持 `--socket`；socket 默认 `0600`；stale socket 仅在是 socket 且 ping 失败时替换；非 socket 路径报错；每连接 task；`spawn_blocking` 执行工具；优雅关闭排空并删 socket；请求上限 8 MiB。HTTP 不代理 daemon。

### 3.7 Team/ACL 与 HTTP v2

- Team：`TeamConfig{team_id,name,owner,created_at,members:[{user_id,role}]}`，role ∈ owner/admin/editor/reader；`<data>/teams/<id>.json` 0600。
- 项目配置增 `team`、`shared_with: [{subject: user|team, id, role: reader|editor|admin}]`；有效角色取最高（owner/admin/editor/reader）；未授权私有项目 → 404；写需 editor+；分享/管理需 admin+。
- `/v1` 兼容 + `/v2` 端点（memories/recall/brief/invalidate/delete/maintain）；错误映射 `version_conflict`→409、`always_requires_confirmed_authority`/`crypto_shred_requires_master_key`→400、missing→404。
- 团队/ACL 管理审计：`<data>/audit/tenant.jsonl`（0600 JSONL；`{ts,actor,action,target,detail,prev_hash,hash}`；`hash=sha256(prev_hash|ts|actor|action|target|detail_json)`；动作 team.create/team.member.*/team.delete/project.create/project.share.*）。

### 3.8 迁移、备份与导出

- 打开 v1 库：先复制 `taodb.redb.v1.bak`（若不存在），原库内迁移 `memories`+`supersession` → `records`，旧 `memories` 表只读保留；meta `format=2/codec/schema_version=2/migrated_from=v1/migrated_at`；审计 `migrate`。
- `taodb migrate --dry-run` 在临时副本上预览；`format>2`/`format=0`/codec 不符/枚举布局不兼容拒绝。
- `export` JSONL：`record` + `supersession` + `audit` 行；`import` 接受 record/memory/supersession，跳过 audit 行（不恢复链），校验全部行后写入，并写 `import` 审计。

## 四、接口面

- **MCP**：7 核心工具 `taodb_remember`、`taodb_recall`、`taodb_get`、`taodb_brief`、`taodb_invalidate`、`taodb_forget`、`taodb_maintain`；旧名别名 `taodb_memorize`/`taodb_recent`/`taodb_recall_narrative`/`taodb_recall_sensory`/`taodb_recall_constraints`/`taodb_supersede`/`taodb_stats`/`taodb_decay`/`taodb_reindex`。Resources `taodb://project/constraints`、`taodb://project/stats`、`taodb://memory/{id}`；Prompts `session_start`、`session_end`、`constraint_review`。
- **HTTP**（可选商业/团队通道）：默认 `127.0.0.1:8765`；无默认 admin token；token SHA-256 哈希 + 常量时间比较；项目必须显式创建；ID/路径校验与 containment；JSON 错误信封 + 状态码；配额/限流/请求体上限；`/v2` 端点与 Team/ACL。
- **CLI**：`mcp --socket`、`daemon`、`migrate`、`audit`、`brief`、`get`、`export`/`import` v2、`decay`/`reindex`（可 `--socket`）、`serve`、`init`、`user-create`/`project-create`/列表；`taodb --version` → `2.0.0`。
- **Project instructions**：默认不加载；仅 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`（或 true）时加载 `.taodb/instructions.md`（≤32 KiB），标记为不可信项目数据。

## 五、从论文与实践中借鉴（准确引用）

| 来源 | 借鉴点 | 现状/边界 |
|---|---|---|
| **EM-LLM** — Fountas et al., arXiv:2407.09450 (2024; ICLR 2025) | 时间邻接是一等线索；事件分割的贝叶斯惊异度 | 只借鉴时间邻接；**不做**自动事件分割（LLM 判断） |
| **Shadow-Loom** — Wilmot, arXiv:2605.02475 (2026-05) | fabula/syuzhet 双时间；约束与叙事分离；约束 brief→渲染→审计 | 借鉴双时间、约束/叙事分离；v2.0 实现约束分级 + brief + 审计；**不做**论文中的 LLM 抽取/渲染 |
| **Proust（无意记忆）** — 文学概念，不是论文 | 感官触发跨时间激活记忆 | 实现为 `senses` 索引与 `mode=anchor`；v2.0 扩展为通用 `anchors` |
| **CoALA** — Sumers et al., arXiv:2309.02427 (2023) | 工作/情景/语义/程序记忆的模块化视角 | 启发式框架，不是数据模型 1:1 映射 |
| 通鉴写作实践（八卡） | 创作场景的工作流/容器/感官命名 | Creator profile 灵感；不是 Core 记忆类型或 API 契约 |
| 道家语汇 | 道生天，天生地，地生人，人生物 / 无为 / 反者道之动 | taodb 自己的五层设计表述（`src/model.rs`），非古籍原文；设计哲学，不是能力宣称 |

## 六、路线图

### v1.21（B-lite Phase 0，历史基线）

显式约束、supersede 默认排除与 forget 级联、准确衰减/boost、统一召回默认值、CJK 词法辅助、HTTP 安全/配额/状态码、project instructions opt-in、CLI `--version`/`export`/`import`/`--user --project`。

### v2.0（随 v2.1.0 一同发布）

schema v2 / JSON envelope / 四元时间 / 具名 timeline / links / 版本并发；7 工具 + `taodb_get` + brief + Resources/Prompts；约束分级 + 预算 brief；统一检索管线（预算/cursor/explain/hints/candidate_ids/group_by/expand_links/可选 hybrid）；遗忘阶梯 + 审计 + 可选 crypto-shredding；capture inbox + 可回滚 consolidation；daemon + 本地 socket；Team/ACL + HTTP v2；迁移/备份；可复现基准目录。

### v2.1（工作区已实现：DSH 原生 + 商业版许可）

DSH 宿主插件（`integrations/dsh/host/index.js`）：会话创建时把约束 brief 作为不可信数据注入（读取 MCP 维护的派生快照 `brief.snapshot.json`，无快照回退 `taodb brief`）；open-core 商业许可（`taodb license`、离线 HMAC、`GET /v1/license`、Team/ACL/共享/租户审计门控与 seats/teams 限额、402 错误；Community 免费保留全部 Core）；Docker `TAODB_LICENSE_SECRET`；[COMMERCIAL.md](COMMERCIAL.md)、[docs/en/pricing.md](docs/en/pricing.md) / [docs/zh/pricing.md](docs/zh/pricing.md)、[TERMS.md](TERMS.md)、[PRIVACY.md](PRIVACY.md)。

### v2.2+（延后 / 未实现）

- 其他宿主（Claude Code/Cursor 等）的自动注入 hooks 与更多 IDE/agent 集成（DSH 宿主插件已在 v2.1 实现）。
- 外部 embedding/rerank provider 包（默认关闭、成本预算与回退）；当前 hybrid 只是哈希 n-gram 向量。
- HTTP v2 的 OpenAPI、Idempotency、If-Match 完善与 SDK；SSO/OIDC/SCIM；持久化/分布式配额与限流。
- 与竞品的公开对比基准、外部验证与社区基准目录；crypto 方案第三方审计与合规级擦除保证。

## 七、明确不做 / 延后

- 不做多机同步/CRDT；不做核心内置 LLM 抽取/摘要；不做图数据库；不做通用 RAG；不做输出 QC。
- 不做"不做任何相关性"的绝对宣称，也不做"never reads text"的绝对宣称：有确定性词法辅助与打分，默认时间序；hybrid 是哈希 n-gram 向量、默认关闭；不做语义理解/embedding/LLM。
- 不宣称"所有约束永不遗漏地自动注入上下文"：v2.1 的 DSH 宿主插件只在会话创建时注入一次 brief（不可信数据），失败静默降级；其他宿主仍需自行调用；没有"永不遗漏"保证。
- 不宣称与竞品的可复现对比结论；仓库提供合成语料上的 L2 组件基线（非正面对比）。0/5 vs 5/5 的旧对比已撤下。
- crypto-shredding 是 experimental、自研组合、未经第三方审计；不承诺备份/历史页的物理擦除；审计链不抵御全量重写 + meta 头重写（除非有外部锚点）。

## 八、HTTP 的商业定位与商业版许可

- **MCP 是个人 agent 的主入口 / 楔子**：本地 stdio、零网络、零 token，是个人开发者与创作者的使用路径，也是开源传播的主路径。
- **HTTP 是可选商业通道**：面向团队、远程访问、企业部署、多租户与系统集成（非 MCP 客户端、自定义工具、后端服务）。它**不是**个人开发者楔子，也**不是**核心；默认路径仍不启动服务器。
- **付费层基础设施**：托管多租户服务、团队空间与 ACL、集中审计、配额/限流、SSO/TLS/反向代理集成等商业能力建立在 HTTP 通道之上（v2.0 已提供 Team/ACL 与 `/v2` 端点；v2.1 起由商业许可门控）。
- **Edition 与许可（v2.1）**：Community 免费（Core MIT：MCP、个人 HTTP、`/v2`、daemon、brief、审计、capture/consolidation）；Team（$99/workspace/月 或 $12/seat/月，建议价）与 Enterprise（定制）为商业许可，解锁 Team 空间/共享/ACL/租户审计/团队项目访问与 seats/teams 限额。`taodb license status|activate|verify`；`GET /v1/license`；未授权 402 `team_features_require_license`，超限 402 `license_limit_exceeded`。离线 HMAC 许可（非强 DRM；构建期 `TAODB_LICENSE_SECRET`）。详见 [COMMERCIAL.md](COMMERCIAL.md) 与 [docs/en/pricing.md](docs/en/pricing.md)。
- **不卖未实现的东西**：SSO/OIDC/SCIM、托管云同步、OpenAPI/SDK、合规认证（SOC2/ISO）、DPA/SLA 目前未提供，只能列为 roadmap。

## 九、Creator profile 与八卡

八卡方法论描述的是创作场景中 agent 如何使用 skills/system prompt 组织"写前召回、写中触发、写后落盘"的工作流；TaoDB 提供容器、感官锚点、约束与叙事记忆作为支撑。通用化 anchors 属于 v2.0 实现范围；通用 Creator profile（把某套方法论沉淀为可复用 profile 配置）仍属未来工作，不是 Core API 契约。

## 十、验证与真相来源

- 行为回归：`cargo test --all-features --locked`（unit + integration：schema/迁移、审计、crypto、brief、pipeline、MCP v2、HTTP contract + Team/ACL、daemon、CLI）。
- 文档与代码一致性属于发布门禁的一部分：宣称必须能在源码/测试中找到对应行为。
- 未验证/待验证项应显式记录，而不是写成能力（见 [docs/zh/b-lite.md](docs/zh/b-lite.md)）。
