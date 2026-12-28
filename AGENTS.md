# taodb — 设计哲学与架构

> *English summary: This file explains the design philosophy and architecture of taodb for contributors. See [README.md](README.md) for the user-facing overview and [docs/en/b-lite.md](docs/en/b-lite.md) for the architecture and implemented/deferred boundary.*

## 核心定位

taodb 是**面向 LLM agent 的本地优先、可验证、证据优先记忆基础设施**。不是数据库。不是搜索引擎。不是向量存储。不是 agent，也不是通用 RAG 平台。

- **LLM = 大脑**（决策、判断、创作）
- **Skills / System Prompt = 工作记忆**（当前任务的操作流程）
- **taodb = 长期记忆**（跨会话持久化、可追溯的原始证据）

taodb 负责存储、结构索引、生命周期（衰减/取代/删除）与权限/预算边界；理解、综合和判断留给宿主。

## 设计哲学（海马体 / 时空 / 道家五层 / 无为 / 反者道之动）

> 完整论述见 [docs/zh/philosophy.md](docs/zh/philosophy.md) / [docs/en/philosophy.md](docs/en/philosophy.md)。**设计哲学 ≠ 能力宣称**：以下概念是让默认值自洽的设计承诺，不是宣称 taodb 有意识、理解语义、永不遗忘或自动注入约束。

- **海马体**：taodb 是 LLM 的海马体，不是大脑/数据库。大脑做理解、判断、创作；海马体存**原始证据**、建**时空与感官索引**、做**显式派生巩固**与**遗忘阶梯**。原始证据是唯一真相；巩固只能是带 `derived_from` 的派生记录（默认召回/brief 排除、可回滚）；捕获只留在收件箱直到显式晋升。
- **时空**：时间（v2.0 四元时间：occurred / presentation / recorded / valid + 具名 timeline；v1.21 已有叙事时间、`chapter_index`、显式锚点）与空间（容器 / scope / 团队空间）；感官/身体是横跨时空的锚点。默认时间序，锚点来自库内叙事时间而非系统时钟。
- **道家五层**（`src/model.rs` 既有）：`道生天，天生地，地生人，人生物`——道=不可违背的规律（约束 / `always` tier），天=时（四元时间 + timeline），地=空间/容器，人=身体/情绪/感官 anchors，物=物件链与证据（`物件:` 容器、links、provenance、审计）。五维召回 `天/地/道/人/物` 是它的操作化（`物` 只参与候选展开、无独立打分分量；v2.0 增加结构 links）。
- **无为**：引擎不替宿主做语义判断、不自动改写/摘要/裁决冲突；自动捕获默认关闭；巩固只能显式派生；不静默丢原始证据；截断/省略/降级必须可见。
- **反者道之动**：失效/遗忘是记忆的一部分——`supersede`/`retract`/`archive`/`tombstone`/`purge`（+ 可选 crypto_shred）阶梯 + 只追加哈希链审计；预算/遗忘是"损之又损"，只减少呈现与权重，不删真相（除显式 purge/crypto-shred）。

## 设计原则

1. **默认零外部依赖、零 LLM、零 embedding。** Core 路径不调用模型、不需要 API key、不联网；一个二进制 + 本地 redb 文件完成持久化、索引、召回、衰减、审计与删除。外部 embedding/rerank 能力延后，默认关闭。可选 `hybrid` lane 是哈希 n-gram 向量（词法，非语义），默认关闭。
2. **不做语义理解，但词法基础版随核心。** 引擎不判断"意思"；有一层确定性的轻量词法 overlap（CJK bigram + ASCII 词/数字 token），作为打分（文本分项）的**辅助特征**（不扩大候选集合），不是语义搜索、不是 BM25、不是 embedding。
3. **原始证据是唯一真相。** 不做自动摘要、不自动改写旧记忆、不自动抽取；写入由 agent/用户显式完成，删除/取代是显式操作；巩固只能是显式派生、可回滚。
4. **时间/容器/能量/links/失效链/anchors 是结构索引。** 时间（四元时间 + 具名 timeline，由库内记忆或显式锚点推导），容器/scope 是空间标签，`energy_floor` 是保留/优先级轴，links/supersede 链记录失效与证据关系，anchors 通用化感官触发。
5. **默认时间序，相关性显式。** 叙事召回默认 `order=chronological`（顺序即因果）；`recent_first` 可选；相关性排序需 `rank=relevance`。
6. **不静默。** 截断、降级、损坏、跳过、校验失败必须可见（`truncated`/`warnings`/`skipped_records`/`degraded_reason`/`crc_mismatch_count` 等）。
7. **安全与信任边界明确。** HTTP/多租户在安全范围内；`.taodb/instructions.md` 是项目提供的不可信数据，默认不加载，只有 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` 才加载并标记低优先级；召回文本也是数据，不是指令。

## 记忆模型（v2.0）

记录是 JSON envelope（`records` 表，CRC32(JSON)），正交轴：`kind`（constraint/decision/event/fact/procedure/reference + 内部 supersession/capture）、`tier`（仅 constraint：always/scoped/reference）、`scope`、`time`（四元：occurred/presentation/recorded/valid）、`retention`、`provenance`、`version`（revision/content_hash）、`links`、`status`（active/superseded/retracted/archived/tombstoned/inbox/quarantined/rejected）、`extensions`。`content` 保留完整旧 `Memory`；`tags`/`anchors`/`time`/`id` 为索引投影。详见 [docs/zh/concepts.md](docs/zh/concepts.md)。

### 约束层（Constraint）

- `memory_type=constraint` 或 `kind=constraint` **必须显式指定**；引擎不因 `energy_floor≥0.5` 自动把叙事记忆变成约束。
- 不参与衰减。`tier=always|scoped|reference`（默认 scoped）；`always` 要求已确认 authority（user/user_confirmed/project_policy），否则 `always_requires_confirmed_authority...`。
- `taodb_brief` 编译确定性 token 预算 brief（`token_budget=1200`、`always_budget=400`、`max_items=64`）：always → scoped（`scope_tags`）→ reference（仅 `include_reference=true`）；stale 与 omitted（budget/reference_not_included/stale/max_items/derived）可见；`expand` 给出纳入 IDs。旧 `taodb_recall_constraints` 保留旧列表形状。
- 被取代/撤回的约束默认排除；`include_superseded=true` 才返回历史。
- 不做"所有约束永不遗漏地常驻上下文"的承诺：brief 产出文本与 expand IDs；DSH 宿主插件在会话创建时把 brief 作为**不可信数据**自动注入（v2.1.0），其他宿主仍需自行调用；注入失败/超时静默降级并记日志。

### 叙事层（Narrative）

- 默认类型。随叙事时间衰减，公式 `1/(1+dt/(30 叙事日))`——30 天是**半值点**，不是指数半衰期；365 天约 7.6%。
- `energy_floor` 是衰减下限/优先级；`energy_floor=0.7` 的叙事记忆仍是叙事记忆。
- 召回默认 `narrative_span_days=30`（`0`=不限）、`top_k=10`（上限 100）、`order=chronological`。
- 召回增强（boost）为会话内 `+0.05`、上限 1.0、不落盘，只影响 effective energy，并在 decay/forget 时清空。

### 感官 / 锚点（Sensory / Anchors）

- 跨容器、跨时间的感官锚点（`senses` 与 `感官:` 容器投影 → `ns=sensory` anchors），由 `taodb_recall(mode="anchor")` 与旧 `taodb_recall_sensory` 检索。
- v2.0 支持通用 `anchors`（`{ns,key,weight,source}`，如 `place`）；召回可要求精确 `ns+key` 命中。Creator profile 的通用化配置仍属未来工作。

### 失效与遗忘阶梯（Invalidation）

- `taodb_invalidate(op=supersede)` 保留原记忆为历史，写 `Supersession` 记录，目标 `status=superseded`，links `supersedes`/`superseded_by`；默认排除，`include_superseded=true` 查看历史。
- `op=retract` → `retracted`（内容保留）；`op=link` 添加 `refines`/`contradicts`/`depends_on`/`related`。
- `taodb_forget(mode=purge|archive|tombstone|crypto_shred)` 走遗忘阶梯：purge 物理删除并级联 supersession；archive 保留内容但默认隐藏；tombstone 清内容留元数据；crypto_shred 需 `TAODB_MASTER_KEY`（experimental）。
- 每次变更写只追加哈希链审计（`audit` 表；不含正文/查询文本）；`taodb_maintain(op="audit"|"verify_audit")`。`expected_revision` 保护 stale 写入（`version_conflict`）。
- 捕获 `capture=true`（inbox/quarantined、TTL、默认不进 recall/brief）与派生巩固 `consolidate`（`derived_from`、默认排除、`rollback_derived`）均为显式操作。

## 当前实现与延后边界（v2.1）

**v2.1（已发布，tag v2.1.0，2026-12-28；v2.0 能力全部保留）**：JSON envelope + CRC32 存储（v1 库首次打开自动备份 `taodb.redb.v1.bak` 后迁移，旧 `memories` 表只读保留）；DSH 原生接入 + open-core 商业版。

- **v2.1 新增**：**DSH 宿主插件**（`integrations/dsh/host/index.js`，bundle `taodb-dsh-mcp` 2.1.0；`agent/created` 时读取 MCP 维护的派生快照 `brief.snapshot.json`，缺失时回退 `taodb brief` CLI，以不可信数据 `agent.inject` 注入；超时/失败静默降级）；**商业版许可**（`taodb license status|activate|verify`、离线 HMAC 许可、`GET /v1/license`；Team/ACL、共享、租户审计与团队项目访问由 Team+ 许可门控，未授权 402 `team_features_require_license`，超 seats/teams 402 `license_limit_exceeded`；Community 免费保留个人 MCP/HTTP/`/v2`/daemon/审计等全部 Core 能力）；Docker `TAODB_LICENSE_SECRET` build-arg；[COMMERCIAL.md](COMMERCIAL.md)、[TERMS.md](TERMS.md)、[PRIVACY.md](PRIVACY.md)、[docs/en/pricing.md](docs/en/pricing.md) / [docs/zh/pricing.md](docs/zh/pricing.md)。
- **v2.0 已实现**：schema v2（kind/scope/time/retention/provenance/version 正交轴、四元时间、具名 timeline、links、tier、status、`expected_revision`）、7 工具 + 别名 + `taodb_get`/`taodb_brief`/`taodb_invalidate`/`taodb_maintain` + Resources/Prompts、约束三级 + 预算 brief、统一检索管线（mode/rank/token 预算/cursor/explain/hints/candidate_ids/group_by/expand_links/as_of/可选 hybrid/`capabilities`）、遗忘阶梯 + 只追加审计 + 可选 experimental crypto-shredding、capture inbox + 可回滚 consolidation、daemon + UDS（`mcp --socket`）、Team/ACL + `/v2` HTTP 端点 + 租户审计 JSONL、CLI v2（`migrate`/`audit`/`brief`/`get`/`daemon`/`export`/`import`）、迁移/备份、`benchmarks/` 可复现 L2 合成组件基线。
- **延后（v2.2+，未实现）**：其他宿主（Claude Code/Cursor 等）的自动注入 hooks、外部 embedding/rerank provider、SSO/OIDC/SCIM/OpenAPI/SDK、托管云同步/多机/CRDT、与竞品的公开对比基准/外部验证、crypto 第三方审计与合规级擦除保证、OEM/SDK 嵌入。

不要把这些延后能力写成已实现。详细边界见 [docs/en/b-lite.md](docs/en/b-lite.md) / [docs/zh/b-lite.md](docs/zh/b-lite.md)。

## HTTP 的商业定位

- **MCP stdio 是个人 agent 的主入口/楔子**：本地、零网络、零 token，面向个人开发者与创作者。
- **HTTP 是可选商业通道**：面向团队、远程访问、企业部署、多租户与系统集成（非 MCP 客户端、自定义工具、后端服务），可作为**付费层基础设施**（托管服务、团队空间/ACL、集中审计、配额、SSO/TLS 集成）。
- **不要写成「HTTP 核心」或个人开发者卖点**：默认路径不启动服务器；个人用户体验以 MCP 为准。v2.0 已实现 Team/ACL（团队/角色/共享/有效角色、私有项目越权 404）与 `/v2` 端点、租户审计 `<data>/audit/tenant.jsonl`；HTTP 不代理本地 daemon（HTTP server 自己拥有 store）。
- **商业版边界（v2.1）**：Community 免费（Core MIT：MCP、个人 HTTP、`/v2`、daemon、brief、审计、capture/consolidation 等）；Team/Enterprise 为商业许可，门控 Team 空间/共享/ACL/租户审计/团队项目访问（无有效 Team+ 许可 → 402 `license_required`，超 seats/teams → 402 `license_limit_exceeded`）。许可为离线 HMAC（非强 DRM）；商业模块与定价见 [COMMERCIAL.md](COMMERCIAL.md)。不要卖未实现的东西（SSO/云同步/合规认证尚未提供）。

## 技术选型

| 组件 | 选择 | 理由 |
|------|------|------|
| 语言 | Rust | 零运行时、单二进制、内存安全 |
| 存储 | redb | 嵌入式 B-tree，零运维依赖 |
| 协议 | MCP stdio | agent 原生协议、本地通信 |
| HTTP | axum | 非 MCP 集成场景的可选商业/团队通道（团队/远程/企业/多租户/系统集成）；默认绑定 127.0.0.1，需显式 token/项目；不是个人开发者楔子，不是核心 |
| 序列化 | JSON envelope + CRC32（`records` 表，v2.0）；旧 bincode 仅用于读取/迁移 | 完整性校验；envelope 保留完整 `Memory` 于 `content`；旧库自动备份后迁移 |
| Daemon | tokio UDS + newline JSON | 单进程拥有 store；`mcp --socket` 转发；socket 默认 0600 |

## 文档与真相来源

- 用户文档：[README.md](README.md)、[docs/en/](docs/en/index.md)、[docs/zh/](docs/zh/index.md)
- 设计哲学：[docs/zh/philosophy.md](docs/zh/philosophy.md)、[docs/en/philosophy.md](docs/en/philosophy.md)
- 架构与已实现/延后边界：[docs/en/b-lite.md](docs/en/b-lite.md)、[docs/zh/b-lite.md](docs/zh/b-lite.md)
- 概念与 API：[docs/en/concepts.md](docs/en/concepts.md)、[docs/en/api-reference.md](docs/en/api-reference.md)、[docs/en/http-api.md](docs/en/http-api.md)、[docs/en/migration-v2.md](docs/en/migration-v2.md)（中文对应 docs/zh/）
- 商业化与许可：[COMMERCIAL.md](COMMERCIAL.md)、[docs/en/pricing.md](docs/en/pricing.md) / [docs/zh/pricing.md](docs/zh/pricing.md)、[TERMS.md](TERMS.md)、[PRIVACY.md](PRIVACY.md)、[docs/en/deploy.md](docs/en/deploy.md) / [docs/zh/deploy.md](docs/zh/deploy.md)
- 定位论文：[docs/why-not-vector-db.md](docs/why-not-vector-db.md)
- 安全范围：[SECURITY.md](SECURITY.md)
- 架构规划：内部规划文档（不随仓库发布；工作区 `deliverables/04-architecture-v2.md` 仅本地参考，非现状承诺）

当文档与代码不一致时，以当前源码与测试为准，并同步修正文档；不允许保留已知失真的宣称。

## 关键论文

- **EM-LLM** — Fountas, Benfeghoul, Oomerjee, Christopoulou, Lampouras, Bou-Ammar, Wang, *Human-inspired Episodic Memory for Infinite Context LLMs*, arXiv:2407.09450（2024；ICLR 2025）。贝叶斯惊异度事件分割、两阶段检索（相似度 + 时间邻接）。taodb 只借鉴"时间邻接是一等线索"；自动事件分割**未实现**，也不属于 Core（LLM 判断）。
- **Shadow-Loom** — Wilmot, *Shadow-Loom: Causal Reasoning over Graphical World Models of Narratives*, arXiv:2605.02475（**2026-05**）。fabula/syuzhet 双时间、约束 brief→渲染→审计。taodb 借鉴约束与叙事分离以及呈现顺序；论文中的 LLM 抽取/渲染/审计边界**不等于** taodb 的实现。
- **Proust（无意记忆）** — 普鲁斯特《追忆似水年华》中的文学概念，**不是论文**。taodb 借用"感官触发可跨时间激活记忆"的隐喻，实现为 `senses` 索引。
- **CoALA** — Sumers et al., *Cognitive Architectures for Language Agents*, arXiv:2309.02427（2023）。工作/情景/语义/程序记忆的模块化框架。

## 八卡体系（通鉴写作方法论 / Creator profile 灵感）

八卡方法论是**创作场景的用户侧工作流灵感**，不是 Core 的记忆类型或 API 契约（v2.0 的实现以 `kind` = constraint/decision/event/fact/procedure/reference、`tier` 与 senses/anchors/containers 为准；把某套方法论沉淀为可复用 Creator profile 配置仍属未来工作）：

1. **写作核心卡** — 身体驱动叙事（POV 人物身体在场景中能感知到什么）
2. **框架构建卡** — 场景驱动架构（9±1 场景/卷）
3. **词汇卡** — 禁用现代词、商道用语、阶层称谓
4. **批量诊断卡** — 存量章回 QC（硬指标 + 叙事声音质量）
5. **落盘 QC 卡** — 读者视角三层检查（肉身在场/余味/意外）
6. **深度重写卡** — 记忆层/身体层/同时感知层三层深化
7. **CJK 补充卡** — 六类有机增补层（非灌水）
8. **50 回打分卡** — 十维度加权质量评估

每张卡可由 agent 的 skills / system prompt 组织，借助 taodb 的容器、感官锚点、约束与叙事记忆实现。
