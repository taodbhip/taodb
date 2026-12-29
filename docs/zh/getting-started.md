# 快速入门

> **30 秒，给你的 AI 装上记忆。**
>
> 状态：v2.1（schema 2）。见 [设计哲学](philosophy.md)、[架构与边界](b-lite.md)；从 v1.21 升级见 [迁移到 v2.0](migration-v2.md)。

## 前提条件

- 终端（macOS 或 Linux）
- 一个 MCP 兼容的 LLM agent：Claude Code、Cursor、Windsurf、DeepSeek Harness（DSH），或任何 MCP 客户端
- 不需要 Rust 工具链。不需要 API Key。不需要注册账号。

> **不需要配置任何服务器或 API。** `taodb init` 后，agent 通过 `.mcp.json` 发现 taoDB，走本地 stdio 通信——零网络、零 token。

## 安装

```bash
curl -fsSL https://raw.githubusercontent.com/taodbhip/taodb/main/install.sh | bash
```

下载预编译二进制，安装到 `/usr/local/bin/taodb`。

验证：

```bash
taodb --version   # → taodb 2.1.0
```

## 初始化项目

```bash
cd your-project
taodb init
```

这会在项目目录创建：

```
your-project/
├── .mcp.json                  # agent 自动发现 taoDB（包含 project instructions 的 opt-in）
├── .taodb/instructions.md     # 项目行为指南（项目提供的数据；仅 opt-in 时加载）
└── taodb-memory/              # 记忆存储目录（已加入 .gitignore）
```

`.mcp.json` 告诉 agent"这里有个 taoDB"，并在服务器 env 中写入 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`。`.taodb/instructions.md` 告诉 agent **怎么用**——什么时候召回，什么时候记忆。

**信任边界：** 项目指令文件之所以会被加载，只是因为 `taodb init` 加了这个 env，并且它被标记为低优先级的项目数据。克隆不信任的仓库时，启动 agent 前请检查 `.mcp.json` 与 `.taodb/instructions.md`，或移除 env / 文件。

你可以按项目需求自定义 `.taodb/instructions.md`；它可以提交到 git，供团队共享工作流提示。

## 首次会话

重启你的 agent（Claude Code、Cursor、Windsurf、DSH 等）。agent 通过 `.mcp.json` 发现 taoDB，按照 instructions 流程执行：

**第一步 — agent 检查记忆状态**

```
Agent 调用: taodb_maintain(op="stats")   （旧别名：taodb_stats）
结果: memory_count = 0
```

**第二步 — agent 提示导入**

```
Agent 说: "taodb 记忆为空。要导入项目内容吗？"
你说: 好
```

**第三步 — agent 读取文件，记忆关键事实**

agent 对每个重要文件调用 `taodb_remember()`，传入如下参数：

```json
// 不可违背的规则（always 层约束）——需要已确认 authority
{
  "text": "项目采用 Clean Architecture。Service 层不直接访问数据库。",
  "containers": ["architecture", "design-decision"],
  "kind": "constraint", "tier": "always", "memory_type": "constraint",
  "energy_floor": 0.7,
  "provenance": {"source": "user_confirmed", "authority": "user_confirmed"}
}

// 领域规则（scoped 约束，默认 tier）
{
  "text": "Auth 中间件在限流之前执行。",
  "containers": ["module:auth", "rule:ordering"],
  "memory_type": "constraint", "energy_floor": 0.7
}

// 模块说明 / 决策（叙事，高保留优先级）
{
  "text": "Auth 模块处理 JWT token 和 OAuth2 流程。位于 src/auth/。",
  "containers": ["module:auth", "tech-stack"], "kind": "fact", "energy_floor": 0.5
}

// 已有章回 / 代码文件（正常衰减，带时间）
{
  "text": "第1回：主角进城，注意到城门上的行会徽记。",
  "containers": ["chapter", "chapter:1", "scene:city-gate"],
  "energy_floor": 0.0, "time_ns": 1700000000000000000
}
```

注意显式 `memory_type`/`kind`：叙事记忆即使设 `energy_floor: 0.7` 也**不会**变成约束。`always` 层只留给已确认 authority 的规则；普通领域规则默认 `scoped`。

**第四步 — 之后每次会话召回上下文**

```
会话开始:
  taodb_maintain(op="stats")          → "224 条记忆、format、审计头、inbox、timelines"
  taodb_brief(scope_tags=["<tags>"])  → 在 token 预算内给出 always → scoped 规则
  taodb_recall(containers=["<当前上下文标签>"], narrative_span_days=30, top_k=10) → 近期证据
  taodb_recall(mode="recent", top_k=1) → 按插入顺序的最新记忆
  taodb_get(ids=["01J..."])           → 查看某条具体记录
```

`taodb_brief` 会报告 stale/omitted/truncated 与 `expand` IDs，不静默丢弃。`taodb_recall` 默认值：`narrative_span_days=30`（0=不限）、`top_k=10`（上限 100）、时间序，默认排除 superseded/archived/derived/inbox 记录；用对应 `include_*` 开关查看历史。

## 自定义 Agent 行为

编辑 `.taodb/instructions.md`。模板覆盖了会话启动、写前召回、写后记忆。按你的工作流调整。注意只有 MCP env 中存在 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1` 时它才会被加载。

网文/写代码示例：

```markdown
## 会话启动
1. taodb_maintain(op="stats")
2. count=0：提示导入 ARCHITECTURE.md、README、关键文档
3. count>0：taodb_brief(scope_tags=['feature:x']); taodb_recall(mode="recent", top_k=1); taodb_recall(containers=['feature:x'], narrative_span_days=14)

## 写前
taodb_recall(containers=["人物:<POV>"], narrative_span_days=5, top_k=10)
taodb_recall(query="<涉及的世界设定>", min_energy=0.3, top_k=5)

## 写后（每回落盘）
taodb_remember(text="<关键事件摘要>",
  containers=["chapter","人物:<POV>","场景:<地点>"],
  kind="event", energy_floor=0.0)
# 新规则：
# taodb_remember(text="<新规则>", containers=["world_rule"], kind="constraint", tier="always", memory_type="constraint", energy_floor=0.7, provenance={"source":"user_confirmed","authority":"user_confirmed"})
# 失效但不删除：
# taodb_invalidate(op="supersede", memory_id="01J...", reason="被新规则取代")
```

## 常见问题

**Agent 没使用 taoDB 工具**
- 检查 `.mcp.json` 是合法 JSON
- 检查 `taodb` 在 PATH 中（`which taodb`）
- 重启 agent

**Agent 没有理会 `.taodb/instructions.md`**
- 确认 MCP env 中有 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`（`init` 模板会写），然后重启 agent。

**每次会话都提示"taodb memory is empty"**
- 检查 `taodb-memory/` 目录存在且有文件
- agent 可能无权读取该目录

**macOS 提示"无法验证开发者"**
```bash
xattr -d com.apple.quarantine /usr/local/bin/taodb
```

---

**下一步：** [核心概念](concepts.md) — 理解 v2 记忆模型 · [使用指南](usage.md) — 工作流 · [迁移到 v2.0](migration-v2.md)。
