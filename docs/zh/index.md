# TaoDB — 给你的 AI 一台不会忘事的海马体

> **v2.1.0 已发布**（tag `v2.1.0`，2026-12-28）：DSH 原生 + 开放核心商业版。设计理念见 [设计哲学](philosophy.md)，实现与延后边界见 [架构与边界](b-lite.md)，升级见 [迁移到 v2.0](migration-v2.md)。
>
> **商业与许可**：Community 永久 **MIT** 免费；Team/Enterprise 为商业许可（建议价，**尚未开始收费**）。[定价与许可](pricing.md) · [商业与许可](../../COMMERCIAL.md) · [条款（模板）](../../TERMS.md) · [隐私声明](../../PRIVACY.md)。English: [Pricing & Licensing](../en/pricing.md)。

## 你的 agent 不该从零开始

周五收工前，auth 模块终于跑通了。周一早上你说"接着改 refresh token"——agent 从头读了一遍代码库，然后建议你用 mutex。

那个你上周试过、死锁了、最后换成 atomic swap 的 mutex。又来了。

**LLM agent 是失忆的。** AI 写作者断了叙事线，AI 设计师忘了设计系统，AI 视频制作者每次都要重新交代客户 brief，coding agent 打开项目不知道上周修了什么、哪些架构决策造就了今天的代码。

**向量数据库解决不了这个问题。** 它给你"语义相似"的文本——但相似不等于连续。知道一段代码"关于认证"，和知道"我们在 sprint 3 修了 token rotation 的竞态，而且这个方案后来被取代了"，是两回事。

**LLM 需要的是记忆：证据优先、按时间与空间索引、带显式规则与诚实的失效历史。**

## 为什么是 TaoDB

- **记得住。** 按时间、容器、关系取回原始证据——发生过什么、什么时候、属于哪个模块、哪条规则还在生效、哪个决定后来被取代了。
- **规矩不会忘。** 显式约束（`always` / `scoped` / `reference` 分级）永不衰减；`taodb_brief` 确定性地把它们编译成有 token 预算的 brief，截断和省略都可见。
- **历史诚实。** `supersede` 而不是覆盖；`archive → tombstone → purge` 有阶梯、有哈希链审计；不静默改写原文，也不悄悄丢证据。
- **零配置，本地优先。** 一个 Rust 二进制、一个本地 redb 文件、MCP stdio。默认不联网、不开端口、不需要 API key、不调用 LLM、不用 embedding。
- **一个工具，接入所有 MCP agent。** Claude Code、Cursor、Windsurf、Hermes、OpenCode、DeepSeek Harness——或你自己的 agent。

## v2.1 上线（2026-12-28）：记忆，在你开口之前就到了

### 1. DSH 宿主插件——会话一开始就带着你的规矩

把本仓库装成 DeepSeek Harness 的 bundle 即可：之后每个新会话（非 subagent）**自动**拿到你的约束 brief——有 token 预算、明确标注为**不可信项目数据**（不是指令）。

- 优先读 MCP 维护的派生快照 `brief.snapshot.json`（MCP 持库锁时也能用）；
- 没有 MCP 时回退 `taodb brief --json` CLI；
- 超时/出错只记日志，**绝不会让会话创建失败**；空库不注入；
- 其他宿主的自动注入 hooks 在 v2.2 路线图上。

### 2. 开放核心（open-core）：个人免费，团队就绪

| | **Community** | **Team** | **Enterprise** |
|---|---|---|---|
| 价格（建议价，尚未收费） | **$0**，永久免费 | **$99/workspace/月** 或 **$12/seat/月**；年付 $990 / $120/seat | 定制，**$10k/年起** |
| 适合谁 | 个人、评估者、个人项目 | 需要团队空间 / ACL / 租户审计的团队 | 需要定制额度、私有部署与路线图合作的组织 |
| Team 功能（团队、团队项目、共享、租户审计） | ❌（402 `license_required`） | ✅ | ✅ |
| 本地 MCP、个人 HTTP、`/v2`、daemon、brief、审计、DSH | ✅ | ✅ | ✅ |
| 席位 / 团队数 | — | 默认 25 / 10 | 任意或自定义 |

- 许可为**离线 HMAC key**，本地校验，无遥测、无回连。
- **没有撤回任何 MIT 代码**：Community 保留已有全部能力。
- 详见 [定价与许可](pricing.md) · [商业与许可](../../COMMERCIAL.md) · [定价（英文）](../en/pricing.md)。

### 3. v2.0 的地基，全部保留

schema v2（四元时间 + 具名 timeline、links、乐观并发）、7 个核心 MCP 工具（`remember` / `recall` / `get` / `brief` / `invalidate` / `forget` / `maintain`，旧 11 名保留别名）、约束分级 + 确定性 token 预算 brief、统一检索管线（`explain` / `cursor` / `token_budget` / `hints` / `group_by` / `expand_links` / 可选哈希 n-gram hybrid）、遗忘阶梯 + 追加式哈希链审计、capture inbox + 可回滚 consolidation、UDS daemon、Team/ACL HTTP、CLI v2、v1→v2 自动迁移（`.v1.bak` 备份）。

## 30 秒开始

```bash
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash
cd your-project && taodb init
# 重启 agent。完毕。
```

不需要 API key、不需要注册账号、不需要云服务。agent 通过 `.mcp.json` 发现 taodb，本地 stdio 通信——零网络、零 token。详见 [快速入门](getting-started.md) · [使用指南](usage.md) · [API 参考](api-reference.md)。

## 它对一个项目意味着什么

| 你在做… | 你的 agent 会记得… |
|---|---|
| **写代码** | 架构决策、bug 模式、模块历史、被取代的方案 |
| **写作 / 长文** | 研究线索、草稿演变、章回大纲、人物连续性、世界规则 |
| **设计** | 设计系统规则、组件迭代、客户反馈 |
| **视频 / 广告** | 项目 brief、剪辑决策、平台规格、客户修改意见 |

## 它跟别人不一样在哪

| | TaoDB | 向量数据库 | Mem0 / Zep |
|---|---|---|---|
| **索引** | 四元时间 + 容器/scope + 能量 + links/失效链 + anchors（+ 轻量词法辅助、可选哈希 n-gram hybrid） | 向量相似度 | 抽取事实 / 时序图 |
| **取回** | "auth 模块上周发生了什么，还生效吗？" | "跟这段文本相似的内容" | "跟这条消息语义相关的内容" |
| **衰减** | 有——能量地板 + 叙事时间衰减；约束不衰减 | 无 | 视实现 |
| **显式规则** | 有——约束分级 + token 预算 brief | 无 | 无 |
| **生命周期** | supersede / retract / archive / tombstone / purge + 哈希链审计 | 删除 / 重建索引 | 更新 / 删除 |
| **协议** | MCP stdio（主入口）+ 可选 HTTP 商业/团队通道 + 本地 daemon | REST / gRPC | REST |
| **依赖** | 默认路径零依赖（嵌入式 redb） | 云端 / embedding 模型 | PostgreSQL / 云端 / LLM |

TaoDB 不宣称在基准上战胜向量数据库；仓库提供的是合成语料上的 **L2 组件基线**（25/25 通过），不是正面对比。见 [为什么不是向量数据库？](../why-not-vector-db.md) 与 [架构与边界](b-lite.md)。

## 它不是什么

- **不是向量数据库**：没有 embedding，没有语义相似度搜索。
- **不是搜索引擎或 LLM**：不做语义理解、不做自动摘要；有一个轻量确定性词法辅助分项，但默认按时间序返回。
- **不是智能体**：不做决策，不后台自动捕获（capture 需显式 opt-in 进收件箱）。
- **不是通用 RAG 平台或知识图谱**：只做持续演进的项目/agent 记忆。

## 适合谁

**Vibe coder** · **网文 / 长文作者** · **知识工作者** · **AI 设计师** · **视频与广告制作者** · **Agent 开发者**

任何把 LLM agent 当作长期协作伙伴的人。详见 [为什么不是向量数据库？](../why-not-vector-db.md) 与 [设计哲学](philosophy.md)。

## 立刻开始

- [快速入门](getting-started.md) — 走一遍首次会话
- [使用指南](usage.md) — 7 个工具与工作流
- [HTTP API](http-api.md) — 团队/集成通道
- [部署](deploy.md) — Docker、许可、DSH 宿主插件
- [定价](pricing.md) — Community / Team / Enterprise

---

**商业与许可：** [定价与许可](pricing.md) · [商业与许可](../../COMMERCIAL.md) · [条款（模板）](../../TERMS.md) · [隐私声明](../../PRIVACY.md) · [部署](deploy.md)