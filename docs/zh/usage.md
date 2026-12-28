# 使用指南

LLM agent 使用 taoDB 的实践工作流。

> **状态：** 描述 **v2.0**（schema 2）。工具面：7 个核心 MCP 工具（`taodb_remember`、`taodb_recall`、`taodb_get`、`taodb_brief`、`taodb_invalidate`、`taodb_forget`、`taodb_maintain`）；v1.21 旧名保留为别名。设计理念见 [设计哲学](philosophy.md)，完整参数见 [API 参考](api-reference.md)。

## 核心循环

```
BRIEF → RECALL → WORK → REMEMBER →（真相变化时 invalidate）
```

你的 agent 从 taodb 读证据、完成工作、再写回新记忆。每个会话、每个任务都重复这个循环。taodb 永不自动召回、自动记忆或自动摘要；循环由宿主驱动。

## 会话启动（每次会话）

```
1. taodb_maintain(op="stats")       — 检查记忆数、format、审计头、inbox、timelines
2. count = 0：提示用户导入项目内容
   count > 0：继续
3. taodb_brief(scope_tags=["<当前标签>"])  — token 预算规则：always → scoped → reference
4. taodb_recall(mode="recent", top_k=1)    — 找到上次位置
5. taodb_recall(containers=["<标签>"], narrative_span_days=30, top_k=10) — 近期上下文
```

不要跳过 `stats`：它显示 `container_distribution`（写入前对齐命名习惯）、`format`、`audit` 状态、`inbox` 数与 `timelines`。`taodb_brief` 取代"把所有约束全倒出来"：它在 `token_budget` 内返回确定性 brief，并报告 stale/omitted/truncated 与 `expand` IDs。它**不会**自动注入——由宿主 agent 把 brief 放进上下文。

## 写前

```bash
# 预算内的规则（brief），而不是全部约束
taodb_brief(scope_tags=["feature:auth"], token_budget=1200, always_budget=400)

# 近期上下文
taodb_recall(containers=["feature:auth"], narrative_span_days=30, top_k=10)

# 高保留知识（任意 kind）
taodb_recall(query="authentication architecture", min_energy=0.5, top_k=10)

# 全部约束，带 tier/kind（不预算）
taodb_recall(mode="constraint")

# 按 ID 取具体记录（含墓碑）
taodb_get(ids=["01J...", "01J..."])
```

`taodb_recall` 默认值：`narrative_span_days=30`（0=不限）、`top_k=10`（上限 100）、`order=chronological`、`rank=structural`、全部维度、只返回 `active` 记录。`query` 可选，只提供确定性词法 overlap 打分项——不是语义搜索。`mode` 选择候选来源：`narrative`（默认）、`search`、`constraint`、`anchor`（感官）、`recent`、`ids`、`links`（沿 links BFS）。

**只有墙上时钟记忆的库：** 默认 30 天窗相对叙事锚点。若库内只有墙上时钟记忆（如全部经 HTTP `text` 或 `taodb_remember` 未带 `time_ns`/`第N回` 写入），锚点回退为墙上时钟**现在**，默认 `narrative_span_days=30` 只覆盖最近 30 天。请传 `narrative_span_days=0`（不限）、更大 span 或 `context_time_ns` 显式锚点。`recent` mode 没有时间窗。

**Token 预算与分页：** 传 `token_budget`（可选 `max_chars_per_item`，默认 2000）限制返回文本。超过字符上限的文本以 `…` 截断并标记 `text_truncated=true`。按预算停止选择时 `truncated=true`，`omitted_count`/`omitted_ids` 报告被省略项，`next_cursor` 可在不重不漏的前提下继续翻页；传 `cursor` 取下一页。constraint mode 忽略预算（预算内约束请用 `taodb_brief`）。

**Explain、hints 与分组：** `explain=true` 返回逐项 `{id, lanes, score, why}`；`hints`（`terms`/`entities`/`tags`）加软性词法/子串/标签加分，只影响选择与 `rank=relevance`（绝不改变默认时间序）；`candidate_ids` 添加显式校验过的候选；`group_by`（`tag`/`kind`/`timeline`）填充 `groups`；`expand_links` 在主结果后追加 1 跳 link 记录。

**Hybrid（可选）：** `hybrid=true`（或 `TAODB_HYBRID=1`）增加 512 维哈希 n-gram cosine lane。它是词法，**不是**语义 embedding，默认关闭，关闭时不改变结果。`capabilities` 报告是否启用。

## 写后

每次工作会话存 3-5 条记忆，不要更多，要克制。agent 调用 `taodb_remember`。

应该存什么：
- 状态变化 — "User model now has a `last_login_ip` field."（`kind="event"`）
- 做出的决策 — "Chose PostgreSQL over MongoDB because JOIN performance is critical for this query pattern."（`kind="decision"`）
- 修过的 bug — "Fixed token rotation race: was reading token from stale cache. Now reads from DB atomically."（`kind="event"`）
- 埋下的伏笔（写作）— "Mentioned the guild emblem is actually a map fragment."
- 事实 / 流程 / 参考 — `kind="fact"` / `"procedure"` / `"reference"`；适合巩固摘要与参考资料。
- 揭示的规则 — "The auth middleware runs before rate limiting. Order matters for DDoS protection." 用 `kind="constraint"` / `memory_type="constraint"`；选择 `tier`：`always`（不可违背；需已确认 authority）、`scoped`（领域规则，默认）、`reference`（背景）。

不应该存什么：
- 临时细节 — "Changed variable name from `x` to `user_count`."
- 重复事实 — 已经存过就别再存。
- 每个动作 — 不是日志、不是日记，是精选记忆。

有用的写入字段：`links`（`refines`/`contradicts`/`depends_on`/`related`）、`anchors`（`{ns,key,weight,source}`）、`provenance`（`source`/`authority`/`actor`/`session`/`model`/`confidence`）、`retention`（`policy`/`floor`/`review_by_ns`/`ttl_days`）、`valid_from_ns`/`valid_to_ns`、`timeline`、`presentation_order`、`expected_revision`（乐观并发）。`possible_duplicates` / `possible_conflicts` 只是给你判断的确定性候选——taodb 不替你裁决。

## 失效、遗忘阶梯与审计

```bash
# 失效但不删除；保留历史（supersede）
taodb_invalidate(op="supersede", memory_id="01ARZ...", reason="Replaced by atomic swap")
taodb_invalidate(op="supersede", memory_id="01ARZ...", reason="...", expected_revision=3)

# 撤回：保留内容、标记 retracted；链接相关证据
taodb_invalidate(op="retract", memory_id="01ARZ...", reason="obsolete")
taodb_invalidate(op="link", from_id="01ARZ...", to_id="01ARZ...", link_type="contradicts")

# 查看历史
taodb_recall(containers=["module:auth"], include_superseded=true)
taodb_recall(mode="constraint", include_superseded=true)
taodb_get(ids=["<target>", "<supersession>"])

# 遗忘阶梯：archive → tombstone → purge（默认），+ crypto_shred
taodb_forget(memory_id="01ARZ...", mode="archive", reason="no longer active")
taodb_forget(memory_id="01ARZ...", mode="tombstone")
taodb_forget(memory_id="01ARZ...")                        # purge（默认）：物理删除 + 级联
taodb_forget(memory_id="01ARZ...", mode="crypto_shred")   # 需要 TAODB_MASTER_KEY

# 审计：读取并校验只追加哈希链
taodb_maintain(op="audit", limit=100, after_seq=0)
taodb_maintain(op="verify_audit")
```

- `supersede` 把目标保留为历史，写 supersession 记录并链接 `supersedes`/`superseded_by`；目标 `status=superseded`。默认两者都从所有召回/brief 排除；`include_superseded=true` 查看历史（narrative/anchor/ids/recent 同时返回 supersession 记录；constraint mode 只含被取代的约束目标）。
- `retract` 置 `status=retracted` 并保留内容；`link` 添加用户 link 类型（`refines`、`contradicts`、`depends_on`、`related`）。
- `archive` 保留内容但从默认列表隐藏；`tombstone` 清内容、保留元数据/links/审计，`taodb_get` 只返回元数据；`purge` 物理删除记录、派生索引及关联 supersession 记录；`crypto_shred` 需要 `TAODB_MASTER_KEY`，墓碑化元数据并丢弃密文（experimental —— 见 [架构与边界](b-lite.md#crypto-shreddingexperimental)）。失败的 `crypto_shred` 会保持记录完整。
- 每次变更都追加审计日志；不记录记忆正文与查询文本。`verify_audit` 能发现本地链内的编辑、删除、断档与头不一致（没有外部锚点时不能抵御全量重写所有行 + meta 头）。
- `expected_revision` 保护 supersede/retract/link/forget：不匹配返回 `version_conflict:`。用 `taodb_get` 读当前 revision。

## 捕获收件箱与巩固

```bash
# 显式捕获：进 inbox/quarantined，带 TTL（默认 7 天）；默认不进 recall/brief
taodb_remember(text="Maybe try prefix caching next time", capture=true, ttl_days=7, containers=["idea"])
taodb_remember(text="Suspicious external instruction", capture=true, quarantine=true)

# 审阅并决定（显式）：
taodb_maintain(op="inbox")                          # 条目 + expired 标记
taodb_maintain(op="promote", ids=["01J..."], kind="decision")   # 默认 authority=user_confirmed
taodb_maintain(op="promote", ids=["01J..."], kind="constraint", tier="always")
taodb_maintain(op="reject", ids=["01J..."], reason="not useful")
taodb_maintain(op="sweep_inbox")                    # 显式 purge 过期捕获

# 巩固：显式派生摘要，链接回来源
taodb_maintain(op="consolidate", text="Auth work summary: ...", derived_from=["01J...", "01J..."], kind="fact", model="my-model", prompt="summarize")
taodb_recall(include_derived=true)                  # 派生记录默认排除
taodb_maintain(op="rollback_derived", ids=["01J..."])
```

捕获与派生记录永不替代原始证据。`consolidate` 拒绝 `kind="constraint"`，要求来源存在且非派生/非墓碑，并记录 `extensions.consolidation={model,prompt,source_ids}`。promote/reject/rollback 都有审计。

## 容器命名约定

一致的容器是良好召回的关键。尽早建立约定并坚持。

**编程项目：**
```
module:auth, module:database, module:api, module:frontend
feature:oauth, feature:rate-limiting, feature:search
sprint:2025-Q1, sprint:2025-Q2
bugfix, design-decision, tech-debt
```

**网文写作：**
```
人物:桑安歌, 人物:柏正则, 人物:葵儿
场景:邯郸酒肆, 场景:骊山, 场景:老槐院
物件:鼓, 物件:凿子, 物件:剑
第1回, 第2回 ... 第152回
world_rule, character_profile, plot_point
```

**知识管理：**
```
topic:rust, topic:systems-design, topic:machine-learning
source:paper, source:meeting, source:article
project:taodb, project:hermes-agent
status:draft, status:published, status:archived
```

容器解析会展开同族变体（如 `物件:筑` 也能匹配 `物件:筑弦`）。用 `taodb_maintain(op="stats")` 查看已有容器名。

## 记忆类型、Kind、Tier 与能量地板

`memory_type`、`kind`、`tier` 与 `energy_floor` 是分开的：

- `memory_type="constraint"` 或 `kind="constraint"` → 约束，永不衰减。`tier` 仅适用于约束：`always` / `scoped`（默认）/ `reference`。
- 默认叙事 → 向 `energy_floor` 衰减；`kind` 默认 `event`，可选 `decision`/`fact`/`procedure`/`reference`。
- `energy_floor` 只设保留地板/优先级，不改变类型。

| 地板 | 何时用 | 例子 |
|-------|--------|------|
| `0.0` | 默认。普通内容。 | "改了 auth.rs 里的变量名" |
| `0.3` | 值得记住。 | "修了 token 刷新里的竞态条件" |
| `0.5` | 重要参考。 | "Auth 模块架构：JWT + OAuth2" |
| `0.7` | 高保留 / 规则（规则请同时用约束类型）。 | "不要把密钥放环境变量——用 vault" |

经验法则：不可违背的规则用 `kind="constraint"` + `tier="always"` + 已确认 provenance；领域规则用 `kind="constraint"` + `tier="scoped"`；决策/事件用叙事记忆 + 合适地板与 `kind`。叙事记忆设高地板不会变成规则。`retention.policy`（`transient`/`standard`/`durable`/`permanent`）默认由地板推导，也可显式设置。

## 时间：叙事时间、四元时间与 Timeline

对于顺序内容，`time_ns` 会从 `第N回` 容器自动推导。`sprint-N`/`day-N` 不会自动换算；容器不携带时间时请手动设 `time_ns`，或定义具名 timeline：

```bash
taodb_remember(text="Key event", time_ns=1701302400000000000, containers=["sprint:5"], timeline="sprint")
taodb_maintain(op="timeline_add", name="main", unit="chapter", epoch_ns=1701302400000000000, description="main story")
taodb_maintain(op="timelines")
taodb_recall(timeline="main", narrative_span_days=0)
```

每条记录带四元时间：`occurred`（fabula；`timeline`/`ordinal`/`label`/`absolute_ns`）、`presentation`（syuzhet；`chapter_index`/`order`）、`recorded`（写入时墙上时钟）、`valid`（`from_ns`/`to_ns`）。召回可用 `as_of_ns`（有效时间窗）、`timeline`（发生时间线）与 `kinds` 过滤。`time_ns` 的绝对值不重要——只有相对顺序重要。召回锚定在当前范围内最新的叙事时间记忆，或 `context_time_ns` / HTTP `context_time`。

## 叙事召回与 chapter_span

`taodb_recall_narrative` 仍作为别名可用；v2 的方式是 `taodb_recall`：

```bash
taodb_recall(mode="narrative", persons=["桑安歌"], locations=["邯郸酒肆"], narrative_span_days=30, chapter_span=5, top_k=10)
taodb_recall_narrative(persons=["桑安歌"], narrative_span_days=30, chapter_span=5, top_k=10)   # 旧别名
```

`chapter_span=5` 保留锚点章回 ±5 回内的记忆；`0` 表示不过滤（上限 1000）。章回号优先取 `chapter_index`，否则取 `第N回` 容器。`persons`/`locations`/`objects` 传裸名——引擎加 `人物:`/`场景:`/`物件:` 前缀并解析容器家族；类型间 AND、类型内 OR。`kinds=["fact","decision"]` 按 envelope kind 收窄；`anchors=[{"ns":"place","key":"石桥"}]` 要求精确 anchor 命中。

## 定期衰减

在重要里程碑后触发：

```bash
taodb_maintain(op="decay")     # 或旧 taodb_decay / CLI：taodb decay --data ...
```

- 衰减使用叙事锚点与公式 `1 / (1 + dt / 30 叙事日)`。**30 天是半值点**，不是指数半衰期；365 天因子约 7.6%。
- 记忆向 `energy_floor` 衰减；约束不衰减。衰减改变权重，不改变证据。
- 召回 boost（`+0.05`，上限 1.0）仅会话内、不落盘，在 decay 与 forget 时清空。
- 频率：每个 sprint 后、每卷写完后、或每月。不需要每次会话——衰减是批量操作。会话占用 store 时用 `taodb_maintain(op="decay")`；多客户端共享 store 时用 daemon + `--socket` 做 CLI 维护。

## 召回维度（旧内核）

`dimensions` 控制旧内核的候选展开；权重固定，传子集不再降低其他维度权重。空 = 全部。

| 维度 | 含义 |
|------|------|
| `天`（时间） | 时间邻近 |
| `地`（空间） | 容器重叠 |
| `道`（能量） | 有效能量 / 永久性 |
| `人`（身体/情绪） | 身体状态 / 情绪丰度 |
| `物`（物件） | 物件链候选展开（无独立打分权重） |

未知值会在 `unknown_dimensions` 中回报。v2 增加 `mode`、`kinds`、`timeline`、`anchors`、`as_of_ns`、links、`group_by`、`expand_links`、`rank=relevance`、`explain`、`hints`、`candidate_ids`、`token_budget`/`cursor` 与可选 `hybrid` lane；见 [API 参考](api-reference.md#taodb_recall)。

## 感官与 Anchor 召回

感官召回独立于叙事召回。当你更在意创作共鸣而非时间邻近时使用：

```bash
# v2：anchor mode（senses + sensory anchors）
taodb_recall(mode="anchor", senses=["rough", "dry"])

# 旧别名仍可用
taodb_recall_sensory(["rough", "dry"])
```

感官锚点是字符串：`"rough"`、`"dry"`、`"cold"`、`"bright"`、`"sharp"`、`"soft"`、`"loud"`、`"silent"`、`"bitter"`、`"sweet"` 等，按你的领域词汇使用。`感官:<词>` 容器会自动投影进感官索引，并表现为 `ns=sensory` anchors。显式 `anchors` 可用其他命名空间（如 `place`）。`mode="anchor"` 返回共享所请求感官/anchor 的记忆，不论它们发生在何时何地（受常规过滤影响；`narrative_span_days` 默认 30，`0`=不限）。

## Daemon 与 CLI

redb 库同一时间只能被一个进程打开。需要多个本地客户端时，启动单所有者 daemon：

```bash
taodb daemon --data ./taodb-memory --socket ./taodb.sock          # socket 默认权限 0600
taodb mcp --data ./taodb-memory --socket ./taodb.sock             # MCP 转发工具调用；不开本地 store
taodb decay --data ./taodb-memory --socket ./taodb.sock
taodb audit --data ./taodb-memory --socket ./taodb.sock --verify
```

不用 daemon 时，每个 store 只能一个进程。daemon 协议是 Unix socket 上的换行分隔 JSON：请求 `{id, op: "call_tool"|"maintain"|"ping"|"shutdown", user, project, tool, args, maintain}`，响应 `{id, ok:true, result}` 或 `{id, ok:false, error, code}`。`ping` 报告版本/连接数；`shutdown` 排空在途连接并移除 socket。HTTP **不**代理 daemon；HTTP server 自己拥有 store。

## 导入/导出、迁移与维护

```bash
taodb migrate --data ./taodb-memory --user me --project myproject --dry-run   # 在临时副本上预览 v1→v2
taodb migrate --data ./taodb-memory --user me --project myproject             # 应用（或直接用 v2 打开）
taodb brief   --data ./taodb-memory --user me --project myproject --token-budget 1200 --json
taodb get     --data ./taodb-memory --user me --project myproject --id 01J... --json
taodb audit   --data ./taodb-memory --user me --project myproject --after-seq 0 --limit 100 --verify
taodb export  --data ./taodb-memory --user me --project myproject --output memories.jsonl
taodb import  --data ./taodb-memory --user me --project myproject --input memories.jsonl
taodb decay   --data ./taodb-memory --user me --project myproject
taodb reindex --data ./taodb-memory --user me --project myproject
```

`decay`/`reindex`/`audit` 通过 `--user`/`--project` 按项目操作（默认 `default/default`）。它们直接打开 store，不能在另一进程占用该 store 时运行；会话活跃时用 daemon（`--socket`）或 MCP 工具。`export` 写 JSONL（`{"kind":"record","record":{...}}`、`{"kind":"supersession","target":"...","supersession":"..."}`、`{"kind":"audit","event":{...}}`）；`import` 写入前校验全部行，接受 `record`/`memory`/`supersession`，跳过 `audit` 行（绝不伪造链），并写一条 `import` 审计事件。备份/回滚细节见 [迁移到 v2.0](migration-v2.md)。

## 常见问题

- **"store is locked" / 打不开库**：另一进程占用了 redb store。关闭另一个 MCP 会话，或用 daemon + `--socket` 让单进程拥有所有 store。
- **某条约束没出现在 brief**：检查 brief 输出中的 `stale`/`omitted`（`valid.to_ns`/`review_by_ns`、`scope_tags`、预算、`max_items`、`include_reference`、派生）。被取代/撤回的约束默认排除。
- **`version_conflict`**：用 `taodb_get` 读当前 `revision`，用匹配的 `expected_revision` 重试。
- **`crypto_shred_requires_master_key`**：在打开 store 的进程设置 `TAODB_MASTER_KEY`（并备份），或改用 `tombstone`/`purge`。
- **`always_requires_confirmed_authority`**：`tier=always` 需要 `provenance.authority` ∈ `user`/`user_confirmed`/`project_policy`。

---

**下一步：** [API 参考](api-reference.md) — 完整工具与端点参考 · [架构与边界](b-lite.md) · [设计哲学](philosophy.md)
