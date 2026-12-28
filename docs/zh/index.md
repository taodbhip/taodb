# TaoDB — 面向 LLM agent 的证据优先记忆基础设施

> **状态：** **v2.1.0**（schema 2）已发布（tag `v2.1.0`，2026-12-28）。v2.1.0 新增 DSH 宿主 brief 注入插件与 open-core 商业许可；v2.0 能力全部保留。设计理念见 [设计哲学](philosophy.md)，已实现与延后的边界见 [架构与边界](b-lite.md)，升级见 [迁移到 v2.0](migration-v2.md)，商业页面见下方。

**商业与许可：** open-core —— Core 永久 MIT 免费；Team/Enterprise 为商业许可（建议价，**尚未开始收费**）。见 [定价与许可](pricing.md) · [商业与许可](../../COMMERCIAL.md) · [商业许可条款（模板）](../../TERMS.md) · [隐私声明](../../PRIVACY.md)。English: [Pricing & Licensing](../en/pricing.md)。

## 问题

LLM agent 是失忆的。AI 写作者断了叙事线、AI 设计师忘了设计系统、AI 视频制作者每次都要重新交代客户 brief；Coding agent 打开项目，不知道上周修了什么、哪些架构决策导致了今天的代码结构。

向量数据库本身解决不了这个问题。它们给你"语义相似"的文本——但相似不等于连续。知道一段代码"关于认证"，和知道"我们在 sprint 3 修了 token rotation 的竞态条件，而且这个决策后来被 X 取代了"是两回事。

**LLM 需要的是记忆：证据优先、按时间与空间索引、带显式规则与诚实的失效历史。**

## TaoDB 是什么

TaoDB 是**面向 LLM agent 的本地优先、可验证、证据优先记忆基础设施**。它把原始记忆作为证据保存，通过结构索引——时间、容器、能量地板、supersession 链——加上一层轻量确定性词法 overlap 辅助特征来取回。

```
写入:  agent 产生记忆 → taoDB 保存原始文本 + 时间 + 容器 + 显式类型/地板
召回:  agent 需要上下文 → taoDB 返回该时间窗 + 空间范围内的原始证据，
        默认按时间序返回（可 recent_first）；LLM 自己读证据、自己判断相关性
```

TaoDB 做的事：

1. **时间索引** — 每条记录带四元时间（`occurred` / `presentation` / `recorded` / `valid`）与 envelope `timeline`（可定义具名 timeline）。按时间窗召回："最近 5 回 / 30 天发生了什么。" 锚点默认从库内记忆推导，或由调用方显式指定，不悄悄用系统时钟。
2. **空间索引** — 每条记录有容器标签：`module:auth`、`人物:桑安歌`、`场景:邯郸酒肆`，另有 `scope`。按空间范围召回，同族容器展开是显式行为。
3. **显式规则、分级与保留策略** — `memory_type=constraint` / `kind=constraint` 的规则永不衰减；tier `always` / `scoped` / `reference` 由 `taodb_brief` 编译成确定性 token 预算 brief（stale/omitted/truncated 可见）。叙事记忆按 `1 / (1 + dt / 30 叙事日)` 衰减并受 `energy_floor` 下限约束。`energy_floor` 本身不把记忆变成规则。
4. **生命周期与审计** — `taodb_invalidate` 做 supersede/retract/link 而不删除；`taodb_forget` 走遗忘阶梯（`archive` → `tombstone` → `purge` + 可选 experimental `crypto_shred`）。每次变更追加哈希链审计（`audit`/`verify_audit`）。捕获收件箱与派生巩固都是显式且可回滚的。
5. **统一检索管线** — mode（`narrative`/`search`/`constraint`/`anchor`/`recent`/`ids`/`links`）、kinds/timeline/anchor/as_of 过滤、`token_budget` + `cursor` 分页、`explain`、`hints`/`candidate_ids`、`group_by`、`expand_links`，以及可选哈希 n-gram `hybrid` lane（默认关闭；词法，非 embedding）。默认时间序输出。
6. **确定性词法辅助** — CJK bigram + ASCII 词/数字 token 在排序中作为文本分项参与打分（不扩大候选集合）。这不是语义搜索、embedding、BM25 或 LLM。

## 工作方式

TaoDB 是一个**本地 MCP 服务**。默认路径不联网、不占端口、不需要 API token。

```
taodb init           # 在项目里创建 .mcp.json
重启 agent           # agent 检测到 .mcp.json，通过 MCP stdio 拉起 taoDB
                     # taoDB 读写本地 taodb-memory/ 目录
                     # agent 有记忆了。不可见。
```

Agent 和 taoDB 之间走 stdin/stdout 通信——跟 agent 调用其他 MCP 工具完全一样。不需要启动服务器。不需要配 token。不需要开防火墙。

**HTTP 是可选商业/团队通道，不是个人主入口。** MCP stdio 是个人 agent 的主路径；可选 HTTP 服务（`taodb serve`）面向团队、远程访问、企业部署、多租户与系统集成——也是付费层基础设施可以落地的位置。默认绑定 `127.0.0.1:8765`，**无默认 admin token**，用户 token 哈希存储，项目必须显式创建，并执行配额/限流。v2.0 增加 `/v2` 端点、Team/ACL（角色、团队所属项目、按项目分享）、团队审计（`<data>/audit/tenant.jsonl`）与单所有者 daemon（`taodb daemon`；HTTP 不代理它）。见 [HTTP API](http-api.md)。

## 一段话的设计哲学

taodb 是 LLM agent 的**海马体**，不是大脑：LLM 理解与决策，taodb 保存原始证据、按时空与感官建索引、管理生命周期。模型遵循**道家五层：道生天，天生地，地生人，人生物**——道 = 不可违背的规律（显式约束、永不衰减；`always` 层），天 = 时（四元时间 + 具名 timeline），地 = 容器/空间，人 = 身体/情绪/感官（anchors），物 = 物件链与证据（links、provenance、审计）。**无为**：引擎不替宿主判断语义、不自动改写、不静默丢证据；**反者道之动**：失效与遗忘是记忆的一部分（supersede/retract/archive/tombstone/purge 阶梯 + 审计，预算只减少呈现不删真相）。这些是设计承诺，不是能力宣称。字段/默认值/边界的完整映射见 [设计哲学](philosophy.md)。

## TaoDB 不是什么

TaoDB **不是**向量数据库。默认路径没有 embedding，没有语义相似度搜索。如果你需要"找语义上和这段相似的段落"——用 Pinecone、Qdrant 或本地向量索引。

TaoDB **不是**搜索引擎，也不是 LLM。它不做语义理解、LLM 抽取或自动摘要。它确实用轻量确定性词法 overlap 作为打分辅助；结果默认按时间序返回（`order=chronological`）。理解是 LLM 的事。

TaoDB **不是**智能体。不做任何决策。不自动提取、不自动摘要、不后台自动捕获（捕获需显式 opt-in 进收件箱；巩固是显式派生记录）。你的 agent 驱动整个循环。TaoDB 是记忆基础设施，不是大脑。

TaoDB **不是**通用 RAG 平台或知识图谱，而是为持续演进的项目/agent 记忆设计的专用层：显式时间、容器、规则与失效。

## 谁在用

TaoDB 适合任何把 LLM agent 当作长期协作伙伴的人。

**Vibe coder** — agent 记住你改过哪些模块、修过哪些 bug、做过哪些架构决策（以及哪些被取代了）。不用每次都重新解释代码库。

**网文作者** — 写作 agent 记得角色状态、物件历史、第 50 回埋的伏笔。叙事时间天然对应章回编号，`chapter_span` 可按呈现顺序过滤。

**知识工作者** — 研究项目、会议记录、学习笔记全部按时间索引。agent 能回答"3 月份我学过哪些关于这个话题的内容"，无需你手动整理。

**AI 设计师** — agent 记住设计系统规则、组件迭代、客户反馈。每次改版都有上下文。

**视频/广告制作者** — 项目 brief、剪辑决策、平台规格、客户修改意见。跨项目、跨 campaign、跨平台的管线连续性。

**Agent 开发者** — 构建需要跨会话持久记忆的 agent。MCP 原生、本地优先、单二进制。丢进去 agent 就有记忆层。

## 它跟别人不一样在哪

| | TaoDB | 向量数据库 (Pinecone/Qdrant) | Mem0 / Zep |
|---|---|---|---|
| **索引** | 四元时间 + 容器/scope + 能量 + links/supersession + anchors（+ 确定性词法辅助 + 可选哈希 n-gram hybrid） | 向量相似度（+ 元数据） | 抽取事实 / 时序图 |
| **取回方式** | "auth 模块上周发生了什么，现在还有效吗？" | "和这段文本相似的内容" | "跟这条消息语义相关的内容" |
| **衰减** | 有——能量地板 + 叙事时间衰减；约束不衰减 | 无 | 无（因实现而异） |
| **显式规则** | 有——约束带 `always`/`scoped`/`reference` 分级 + token 预算 brief | 无 | 无（抽取式） |
| **生命周期** | supersede/retract/archive/tombstone/purge + 哈希链审计；捕获收件箱；可回滚派生巩固 | 删除 / 重建索引 | 更新 / 删除（因实现而异） |
| **协议** | MCP（agent 原生，stdio）主入口；可选 HTTP 商业/团队通道；本地 daemon | REST / gRPC | REST |
| **依赖** | 默认路径零依赖（嵌入式 redb） | 云端 / 外部 embedding 模型 | PostgreSQL / 云端 / LLM |

TaoDB 不宣称对向量数据库有基准胜绩；仓库提供的是合成数据上的 L2 组件基线，不是正面对比。见 [为什么不是向量数据库？](../why-not-vector-db.md)、[设计哲学](philosophy.md) 与 [架构与边界](b-lite.md)（已实现/延后边界）。

## 快速开始

```bash
# 安装
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash

# 初始化项目
cd my-project
taodb init

# 重启 agent。完毕。
```

不需要 API Key。不需要注册。不需要云服务。agent 通过 MCP 协议自动发现 taoDB，即刻开始使用。

---

**下一步：** [快速入门](getting-started.md) → 首次会话演练。

**商业：** [定价与许可](pricing.md) · [商业与许可](../../COMMERCIAL.md) · [商业许可条款（模板）](../../TERMS.md) · [隐私声明](../../PRIVACY.md) · [部署](deploy.md)
