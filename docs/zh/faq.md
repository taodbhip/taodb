# 常见问题

> **状态：** 以下回答描述 **v2.1**（schema 2）。见 [设计哲学](philosophy.md)、[架构与边界](b-lite.md)、[迁移到 v2.0](migration-v2.md)。

## 基本概念

**Q: TaoDB 和向量数据库有什么区别？**

向量数据库（Pinecone、Qdrant、Weaviate）按语义相似度索引。你存 embedding，按"找相似向量"查询。TaoDB 按时间、容器、能量地板、supersession 链索引——加上一层轻量确定性词法 overlap 辅助特征。你存带时间戳和容器标签的原始记忆，按"auth 模块上个月发生了什么，现在还有效吗"查询。

向量数据库回答"什么跟 X 相似"。TaoDB 回答"什么时候在哪里发生了什么、显式规则是什么、什么被取代了"。它们是互补关系，不是竞争关系。TaoDB 不宣称对向量数据库有可复现的基准胜绩。

**Q: TaoDB 是搜索引擎吗？**

不是。TaoDB 没有语义搜索、embedding 索引、BM25 排序或 LLM 相关性判断。它确实有一层**确定性轻量词法 overlap 特征**（CJK bigram + ASCII 词/数字 token），在排序中作为文本分项参与打分（不扩大候选集合）。结果默认按时间序返回（`order=chronological`）。LLM 读原始证据并自行判断相关性。

**Q: TaoDB 内部使用 embedding 或 LLM 吗？**

默认路径不用：不联网、不调用 embedding、不调用 LLM。使用 redb（嵌入式 B-tree）、JSON envelope 记录（schema 2）、CRC32 完整性校验。内置确定性词法 overlap 特征；v2.0 可选 `hybrid` lane 是哈希 n-gram 向量（词法，**不是**语义 embedding），默认关闭、关闭时不改变结果。外部 embedding/rerank provider 延后（v2.2+）。

**Q: 没有 LLM agent 能用 TaoDB 吗？**

可以通过 HTTP API 或 CLI 从任何应用调用。但 TaoDB 设计目标是给 LLM agent 消费——记忆是原始文本，由模型读取和理解。当通用数据库用可以，但偏离了设计意图。

**Q: 这跟直接用 SQLite 加时间戳有什么区别？**

TaoDB 在原始存储之上加了多层：
- JSON envelope 记录：kind × scope × time × retention × provenance × version 正交轴、四元时间、具名 timeline、links、乐观并发
- 显式约束与 tier（`always`/`scoped`/`reference`），永不衰减，加确定性 token 预算 brief
- 能量地板 + 叙事时间衰减 + 仅会话内的召回 boost
- 结构化检索管线（时间/容器/能量/links/anchors/词法，mode、预算、cursor、explain、hints、分组、link 展开）
- 遗忘阶梯（supersede/retract/archive/tombstone/purge）、只追加审计、可选 experimental crypto-shredding
- 捕获收件箱 + 可回滚派生巩固
- MCP（7 工具 + 别名 + resources/prompts）+ 可选 HTTP（Team/ACL、`/v2`）+ daemon + CLI

你可以在 SQLite 上自己建这些。TaoDB 把它们打包成一个边界明确的目的性引擎。

**Q: 什么是 B-lite？**

B-lite 是产品/架构方向：确定性的零依赖 Core（本地优先、证据优先）+ 可选包。v1.21 是 Phase 0（契约与安全收口、旧 bincode 格式）。**v2.0** 已实现 schema v2（JSON envelope）、7 工具收敛 + 别名、约束分级 + brief、统一检索管线、遗忘阶梯 + 审计、捕获/巩固、daemon、Team/ACL 与 v1→v2 迁移。**v2.1** 新增 DSH 宿主插件（会话创建时把约束 brief 作为不可信数据自动注入）与 open-core 商业版许可（Community 免费；Team/Enterprise 门控 Team 功能、离线许可、402）。延后到 v2.2+：其他宿主的自动注入、外部 embedding/rerank provider、SSO/OIDC/SCIM/SDK、托管云同步、正面对比基准、crypto 第三方审计。见 [架构与边界](b-lite.md) 与 [定价](pricing.md)。

## 安装与配置

**Q: 需要安装 Rust 吗？**

不需要。安装脚本下载预编译二进制。无需 Rust 工具链。

**Q: macOS 提示"无法验证开发者"怎么办？**

TaoDB 二进制经过临时签名但未公证（公证需要 Apple Developer 账号）。在 Finder 中右键点击二进制 → 打开，或运行：

```bash
xattr -d com.apple.quarantine /usr/local/bin/taodb
```

**Q: TaoDB 会联网吗？**

运行时零网络调用。二进制零遥测、零分析、零网络依赖。只读写本地文件（HTTP 模式只有在你启动 `taodb serve` 时才监听）。（安装脚本会调 GitHub API 查最新版本号，但那是安装脚本的行为，不是 TaoDB 本身。）

**Q: 能在 CI/CD 中用吗？**

可以。它是单个二进制、零依赖，适合 CI 环境。在 CI pipeline 中用安装脚本或直接从 GitHub Releases 下载。

**Q: 为什么 `.taodb/instructions.md` 没被加载？**

项目指令是 opt-in 的。只有 MCP 服务器进程环境变量 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`（或 `true`）时才会加载 `.taodb/instructions.md`。`taodb init` 会把这个变量写入 `.mcp.json`；如果移除它，或服务器从其他目录启动，文件不会被加载。加载时大小上限 32 KiB，并标记为低优先级的项目数据——绝不是系统指令。

## 使用

**Q: TaoDB 能存多少条记忆？**

redb **存储层**可扩展到百万级记录，但**全部记忆常驻内存**——实际可用规模取决于可用 RAM。

用 `examples/scale_probe.rs` 实测：每条约 **7–10 KB**。1 万条约 80–100 MB，10 万条约 0.8–1 GB。（这是常驻表示的工程容量估算，不是 agent 记忆基准。）

用 `taodb_stats` 的 `memory_bytes_estimate` 查当前库的常驻占用（边际口径，不含进程基线约 7 MB）；`bincode_bytes_estimate` 是对应的磁盘字节口径（约小 10 倍，误按它估算会低估 8 倍以上）。

**Q: 我用默认设置存了记忆，为什么 `taodb_recall` 找不到更早的记录？**

很可能是「只有墙上时钟记忆」的库碰到了默认 30 天窗。锚点从叙事时间记忆（显式/叙事 `time_ns`、`第N回` 容器）推导；如果所有记忆都是墙上时钟（如 HTTP `text` 写入，或 MCP `taodb_memorize` 未传 `time_ns`/无 `第N回`），锚点会回退为墙上时钟**现在**，默认 `narrative_span_days=30` 只返回距现在 ±30 天内的记忆。这是有意的默认窗口语义，不是数据丢失。请传 `narrative_span_days=0`（不限）、更大的 span，或显式锚点（MCP `context_time_ns` / HTTP `context_time`）。`taodb_recent` 没有时间窗，仍会按插入顺序返回最新记忆。

**Q: 什么时候该跑衰减？**

重要里程碑后：sprint 结束、卷完结、每月一次。不是每次会话。衰减是批量操作，使用叙事锚点与 `1/(1+dt/30 叙事日)` 曲线；30 天是半值点，365 天约 7.6%。约束不参与衰减。召回 boost 仅会话内有效，衰减会清空。

**Q: 为什么 `taodb_brief` / `taodb_recall_constraints` 不返回我 `energy_floor=0.7` 的记忆？**

因为它不是约束。写入时必须显式传 `memory_type=constraint` 或 `kind=constraint`；`energy_floor` 本身不把叙事记忆变成约束。被取代/撤回的约束默认排除——用 `include_superseded=true` 查看历史。对于 brief，还要检查 `stale`/`omitted`（过期的 `valid.to_ns`/`review_by_ns`、`scope_tags`、预算、`max_items`、`include_reference`、派生）。

**Q: Agent 没用 taoDB 工具，怎么排查？**

1. 项目根目录有 `.mcp.json` 且是合法 JSON？
2. `taodb` 在 PATH 中？运行 `which taodb`。
3. `taodb init` 后重启 agent 了？
4. 检查 agent 的 MCP 日志看连接错误。
5. 项目指令：确认 MCP env 中有 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`。

**Q: 多个 agent 能共享同一个 taoDB 吗？**

MCP 模式（本地）：redb store 被单个进程文件锁。要么每个 store 只保留一个 MCP 会话，要么运行**单所有者 daemon**（`taodb daemon --data <dir> --socket <path>`），客户端用 `taodb mcp --data <dir> --socket <path>` 连接；维护 CLI 也接受 `--socket`。socket 默认权限 `0600`。

HTTP 模式（服务器）：多个客户端连接 `taodb serve`；用户 API token + project ID + **Team/ACL**（团队 owner/admin/editor/reader、团队所属项目、按项目 `shared_with` 授权）控制访问。越权访问私有项目返回 404。HTTP 不代理 daemon；HTTP server 自己拥有 store。

**Q: 7 个 MCP 工具和旧名是什么？**

`taodb_remember`、`taodb_recall`、`taodb_get`、`taodb_brief`、`taodb_invalidate`、`taodb_forget`、`taodb_maintain`。v1.21 旧名（`taodb_memorize`、`taodb_recent`、`taodb_recall_narrative`、`taodb_recall_sensory`、`taodb_recall_constraints`、`taodb_supersede`、`taodb_stats`、`taodb_decay`、`taodb_reindex`）仍作为别名 dispatch，保留旧参数/旧形状。`taodb_get` 是 v2.0 新增。Resources：`taodb://project/constraints`、`taodb://project/stats`、`taodb://memory/{id}`；prompts：`session_start`、`session_end`、`constraint_review`。

**Q: 约束分级与 brief 怎么工作？**

约束带 `tier`：`always`（不可违背；需已确认 authority——`user`/`user_confirmed`/`project_policy`）、`scoped`（默认；由 `scope_tags` 匹配，空 tags = 全局）、`reference`（背景；仅 `include_reference=true`）。`taodb_brief` 在 `token_budget`（默认 1200；`always_budget` 400；`max_items` 64）内编译确定性 brief：always 先、再 scoped、最后 reference，每行 `[id] (tier) text`，并报告 stale/omitted/truncated 与 `expand` IDs。taodb 不自动注入；由 agent/skills/hooks 放进上下文。

**Q: 失效与遗忘阶梯怎么工作？**

`taodb_invalidate(op="supersede")` 保留目标为历史并写带 `supersedes`/`superseded_by` 的 supersession 记录；默认都隐藏（`include_superseded=true` 看历史）。`op="retract"` 标记撤回、保留内容；`op="link"` 添加 `refines`/`contradicts`/`depends_on`/`related`。`taodb_forget(mode=...)`：`archive`（隐藏、保留内容）、`tombstone`（清内容、留元数据；`taodb_get` 只返回元数据）、`purge`（默认；物理删除 + 级联）、`crypto_shred`（需要 `TAODB_MASTER_KEY`）。每次变更写审计；`taodb_maintain(op="verify_audit")` 校验哈希链。`expected_revision` 保护 stale 写入（`version_conflict`）。

**Q: 捕获与巩固是什么？**

两者都显式、可选。`taodb_remember(capture=true)` 把 `kind=capture` 存进 inbox/quarantined，带 TTL（默认 7 天）；默认不进 recall/brief，直到 `taodb_maintain(op="promote")`；`reject` 保留记录并审计；`sweep_inbox` purge 过期捕获。`taodb_maintain(op="consolidate", text, derived_from=[...])` 创建带 `derived_from` 的*派生*记录，默认排除（`include_derived=true` 查看），可由 `rollback_derived` 删除。两者都不替代原始证据。

**Q: daemon 是什么，何时使用？**

一个拥有数据目录下所有 store 的进程，通过 Unix socket 提供换行分隔 JSON（`taodb daemon --data <dir> --socket <path>`）。当多个本地客户端（多个 MCP 会话、CLI 维护、hooks）需要共享 store 又不想撞 redb 锁时使用。`taodb mcp --socket` 转发工具调用；`decay`/`reindex`/`audit` 支持 `--socket`。socket 默认权限 `0600`；stale socket 仅在是 socket 且 ping 失败时替换；非 socket 路径被拒绝。HTTP 不代理 daemon。

**Q: 怎么从 v1.21 迁移？**

直接用 v2 打开 store（任意命令/工具）或运行 `taodb migrate`。首次打开会把库复制为 `taodb.redb.v1.bak`（若不存在），在原库内把 `memories` + `supersession` 迁为 `records`，旧 `memories` 表只读保留，并写 `migrate` 审计事件。可用 `taodb migrate --dry-run` 在临时副本上预览。回滚：停止 taodb，用 `.v1.bak` 恢复 `taodb.redb`，并用 v1.21 二进制。见 [迁移到 v2.0](migration-v2.md)。

**Q: `hybrid` lane 是语义搜索吗？**

不是。`hybrid=true`（或 `TAODB_HYBRID=1`）增加 512 维哈希 n-gram 向量 lane（CJK unigram/bigram + ASCII token，L2 归一化，cosine），并给选择分加 `1.0 × cosine`。它是词法、默认关闭、关闭时不改变结果，不是 embedding/语义模型。外部 embedding provider 延后。

**Q: 有团队角色与 ACL 吗？**

有，v2.0 的 HTTP 提供：团队角色 owner/admin/editor/reader；团队所属项目；按项目 `shared_with` 授权（subject `user` 或 `team`，role `reader`/`editor`/`admin`）；有效角色取所有权/团队/分享中最高。写需 `editor+`，分享管理需项目 `admin+`，团队管理需 owner/admin。私有项目对未授权者返回 404。管理动作追加到 `<data>/audit/tenant.jsonl`（哈希链 JSONL）。尚无 SSO/OIDC。

**Q: 怎么备份记忆？**

停止 taodb 进程后复制整个数据目录（或单个 `taodb.redb`），或用 `taodb export` 导出可移植 JSONL 快照。v1→v2 迁移会在库旁留下 `taodb.redb.v1.bak`。备份会保留 purge 前的正文，以及（启用密封时的）密文；请管理其生命周期。`audit_head_seq`/`audit_head_hash` 可另存为外部锚点用于审计校验。

**Q: 能在不同机器间迁移记忆吗？**

把数据目录复制到新机器，或在源机 `taodb export` 再在目标机 `taodb import`。v2 导出行为 `record` + `supersession` + `audit`；`import` 跳过 audit 行（绝不伪造链）、先校验全部行，并写一条 `import` 审计事件。MCP 服务器下次启动时加载该 store。

## 设计

**Q: 为什么用 redb 而不是 SQLite？**

redb 是纯 Rust 嵌入式 B-tree 引擎。提供 ACID 事务但无 SQL 开销，契合"零依赖"理念，对 TaoDB 的键值访问模式语义更简单。

**Q: 为什么不在可选功能里加向量搜索？**

语义搜索是合理的可选扩展，但不放在 Core 默认路径上：它会给零依赖默认路径引入外部依赖/成本。v2.0 提供可选 `hybrid` lane，它是**哈希 n-gram 向量**（词法、默认关闭、可重建）——不是语义 embedding。外部 embedding/rerank provider 延后。如果你需要语义向量搜索，在 TaoDB 旁边加一个向量数据库——它们服务于不同目的。

**Q: 为什么用 MCP 而不直接用 HTTP？**

MCP（Model Context Protocol）是 LLM agent 工具集成的标准。MCP stdio 传输意味着零网络开销、零配置、零认证搭建。agent 通过 `.mcp.json` 发现 TaoDB，即刻开始使用。**MCP 是个人 agent 的主入口。** HTTP 是可选**商业/团队通道**，面向非 MCP 集成、团队、远程/企业部署、多租户服务与系统集成——付费层基础设施可以建在这里——带显式认证、项目、配额与 Team/ACL。它不是个人开发者楔子，也不是"核心"；默认路径从不启动服务器。

**Q: "能量"到底在算什么？**

能量是 0.0–1.0 的浮点数，由原始记忆的情绪强度、与叙事锚点的时间距离、关联强度计算。衰减曲线为 `1 / (1 + dt / 30 叙事日)`；**30 天是半值点**，不是指数半衰期（365 天约 7.6%）。`energy_floor` 是硬下限——`energy_floor = 0.7` 的记忆无论多旧，能量始终 ≥ 0.7。召回会加仅会话内的 `+0.05` 有效能量 boost（上限 1.0，不落盘，decay/forget 清空）。约束（`memory_type=constraint`）完全不参与衰减。

**Q: 有审计日志或静态加密吗？**

v2.0 有，但有注意事项。每个 store 有只追加哈希链审计日志（`audit` 表；不存记忆/查询正文），用 `taodb_maintain(op="audit")` 读取、`op="verify_audit"` 校验。链能发现本地编辑、删除、断档与头不一致，但没有外部锚点时不能抵御全量重写所有行 + meta 头。可选静态密封（`TAODB_MASTER_KEY`）使用自研 HMAC-SHA256 + SHA-256-CTR 方案，**experimental、未经第三方审计**；`crypto_shred` 需要它，且不保证备份/历史页被物理擦除。团队/ACL 管理审计在 `<data>/audit/tenant.jsonl`。见 [SECURITY.md](../../SECURITY.md) 与 [架构与边界](b-lite.md)。

## 贡献

**Q: 怎么报 bug？**

在 GitHub 开 issue。附上 taoDB 版本（`taodb --version`）和复现步骤。

**Q: 能贡献代码吗？**

可以。见 [CONTRIBUTING.md](../../CONTRIBUTING.md)。欢迎 PR——特别是容器 schema 模板、不同工作流的 agent instructions、平台支持。

**Q: 有路线图吗？**

设计理念见 [DESIGN.md](../../DESIGN.md) 与 [设计哲学](philosophy.md)；已实现与延后边界见 [架构与边界](b-lite.md) / [English](../en/b-lite.md)。v2.1.0 已在 GitHub 发布（tag v2.1.0）；延后到 v2.2+：其他宿主（Claude Code/Cursor 等）的自动注入 hooks、外部 embedding/rerank provider、SSO/OIDC/SCIM/OpenAPI/SDK、托管云同步/多机同步、正面对比基准、crypto 第三方审计。
