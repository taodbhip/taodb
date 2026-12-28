# 核心概念

> **状态：** 本页描述 **v2.0（schema 2）**。从 v1.21 升级请读 [迁移到 v2.0](migration-v2.md)。已实现与延后边界见 [B-lite 架构与边界](b-lite.md)。

TaoDB 的记忆模型围绕显式结构与生命周期构建——而非向量相似度。理解这些概念，你才能为 agent 设计高效的记忆工作流。

## 设计哲学：海马体、时空与道家五层

TaoDB 的记忆模型来自一组很小的设计承诺，而不是对内容的 embedding。它们是**设计承诺，不是能力宣称**；完整论述见 [设计哲学](philosophy.md)。

- **海马体，不是大脑。** LLM 判断与创作；taodb 存原始证据、建时空索引、管生命周期。不自动摘要、不自动改写；巩固只能作为派生、可回滚的层存在；遗忘是显式阶梯。
- **时空。** 时间是结构化的（四元时间 + 具名 timeline），空间也是结构化的（容器与 scope）。感官与身体锚点横跨两者。
- **道家五层——道生天，天生地，地生人，人生物。** 道 = 不可违背的规律/显式约束（`always` 层）；天 = 时；地 = 容器/空间；人 = 身体、情绪、感官；物 = 物件链与证据（物件、links、supersession、审计）。五维召回 天/地/道/人/物 是它的操作化，而不是理念本身。
- **无为。** 引擎不做语义判断、不自动改写、不裁决冲突；捕获默认关闭；巩固显式且派生；不静默丢弃任何东西，截断/省略会被报告。
- **反者道之动。** 失效与遗忘是记忆的一部分：supersede、retract、archive、tombstone、purge（+ 可选 crypto-shredding），并带审计；预算减少的是呈现，而不是删除真相。

## 核心洞察

LLM 擅长语义理解与判断；不擅长持久化存储、时间排序，以及可靠记录"什么仍然成立"。TaoDB 处理后者，LLM 处理前者。

```
LLM 做的事:    "这条记忆现在相关吗？"
              "这条记忆对当前任务意味着什么？"

TaoDB 做的事:  "第 143-148 回发生了什么？"
              "auth 模块最近 30 天有哪些记忆？"
              "哪些规则仍然有效？什么取代了它们？"
              "世界规则永久保留，章回细节自然消退。"
```

## v2 记录信封（Envelope）

每条存储记录都是带正交轴的 JSON envelope。完整旧 `Memory` 载荷保留在 `content` 中；`tags`、`anchors`、`time`、`id` 是写入时由同一内容派生出的索引投影。

```jsonc
{
  "schema": 2, "id": "01J...ULID",
  "kind": "event",              // constraint | decision | event | fact | procedure | reference（内部：supersession | capture）
  "tier": null,                 // 仅 constraint：always | scoped（默认）| reference
  "scope": { "user": null, "project": null, "space": null, "visibility": "project" },
  "tags": ["feature:auth"],     // = content.space.containers 投影
  "anchors": [ { "ns": "sensory", "key": "涩", "weight": 0.7, "source": "agent" } ],
  "content": { /* 完整 Memory（serde JSON） */ },
  "time": {
    "occurred": { "clock": "narrative", "timeline": "chapter", "ordinal": 152, "label": "第152回", "absolute_ns": 1701, "precision": "narrative" },
    "recorded": 1798,
    "valid": { "from_ns": null, "to_ns": null },
    "presentation": { "chapter_index": "第152回", "order": 152 }
  },
  "links": [ { "type": "supersedes", "target": "01J..." } ],
  "provenance": { "source": "agent_inferred", "authority": "agent", "actor": "agent", "session": null, "model": null, "confidence": 1.0 },
  "retention": { "policy": "standard", "floor": 0.3, "decay_model": "reciprocal-30d", "half_life_days": 30, "review_by_ns": null, "ttl_days": null },
  "version": { "revision": 1, "content_hash": "sha256:...", "created_at_ns": 1798, "updated_at_ns": 1798 },
  "status": "active",
  "extensions": { "consolidation": null, "capture": null, "notes": null }
}
```

| 轴 | 取值 | 说明 |
|---|---|---|
| `kind` | `constraint`、`decision`、`event`、`fact`、`procedure`、`reference`；内部 `supersession`、`capture` | 默认：constraint → `constraint`，narrative → `event`。内部 kind 不能直写（`capture=true` 生成 capture）。 |
| `tier` | `always`、`scoped`（默认）、`reference` | 仅 `kind=constraint`。`always` 要求 `provenance.authority` ∈ {`user`, `user_confirmed`, `project_policy`}，否则错误以 `always_requires_confirmed_authority` 开头。 |
| `scope` | `user`、`project`、`space`、`visibility` | 正交 scope；`visibility` 默认 `project`。 |
| `time` | `occurred`、`recorded`、`valid`、`presentation` | 四元时间，见下。 |
| `retention` | `policy` transient/standard/durable/permanent；`floor`；`decay_model`；`half_life_days`；`review_by_ns`；`ttl_days` | 默认：constraint → `permanent`；floor ≥ 0.5 → `durable`；floor > 0 → `standard`；否则 `transient`。`ttl_days` 仅 capture（默认 7）。 |
| `provenance` | `source`、`authority`、`actor`、`session`、`model`、`confidence` | source：user_explicit、user_confirmed、agent_inferred、imported_doc、auto_capture、system、legacy、agent；authority：user、user_confirmed、project_policy、agent、auto_capture。MCP 默认 `agent`/`agent_inferred`；CLI/HTTP 用户默认 `user`/`user_explicit`；capture → `auto_capture`；迁移 → `legacy`。 |
| `version` | `revision`、`content_hash`（`sha256:` + serde JSON content 的 SHA-256）、`created_at_ns`、`updated_at_ns` | 新记录 revision=1；同 id 更新递增。`expected_revision` 不匹配 → `version_conflict:`（MCP code `version_conflict`，HTTP 409）。 |
| `links` | `supersedes`、`refines`、`derived_from`、`contradicts`、`depends_on`、`related`、`superseded_by` | `supersedes`/`superseded_by` 由引擎管理（supersede）；`derived_from` 标记派生记录（默认召回/brief 排除）；其余通过 `taodb_invalidate(op=link)` 或 remember 的 links 添加。 |
| `status` | `active`、`superseded`、`retracted`、`archived`、`tombstoned`、`inbox`、`quarantined`、`rejected` | 默认 `active`；`capture=true` → `inbox`（或 `quarantined`）。默认召回/brief 只含 `active`。 |
| `anchors` | `{ns, key, weight, source}` | 感官锚点由 `senses` 派生；显式 anchors 可用其他命名空间（如 `place`）。召回可要求精确 `ns+key`。 |

旧模型里的 `energy_floor` 仍保留在 `Memory` 载荷中，并等于 `retention.floor`；它是保留/优先级地板，不是类型开关。

## 四元时间与具名 Timeline

| 时间面 | 回答的问题 | 字段 |
|---|---|---|
| **occurred**（fabula） | 它在故事/项目时间线的何时发生？ | `time.occurred`：`clock`（`narrative` / `wallclock` / `unknown`）、`timeline`（如 `chapter`、`narrative`、`wallclock` 或具名 timeline）、`ordinal`、`label`、`absolute_ns`、`precision` |
| **presentation**（syuzhet） | 它按什么顺序被讲述/呈现？ | `time.presentation`：`chapter_index`（如 `卷二/第152回`）与 `order` |
| **recorded** | 何时写入？ | `time.recorded`（墙上时钟 ns） |
| **valid** | 断言在什么时间窗内成立？ | `time.valid`：`from_ns`、`to_ns`（未设 = 无限） |

投影规则：记忆带 `第N回` 章回时，`occurred` 得到 `ordinal`/`label` 且 `timeline=chapter`；显式 `timeline` 优先；墙上时钟精度映射为 `clock=wallclock`。`retention.review_by_ns` 与 `time.valid.to_ns` 用于 brief 的 **stale** 判定。

具名 timeline：`taodb_maintain(op="timeline_add", name, unit, epoch_ns?, description?)` 定义 timeline（`unit`：`chapter` | `day` | `epoch` | `custom`）；`op="timelines"` 列出。它们存在 meta 中，可作为 `occurred.timeline` 值与召回 `timeline` 过滤。

**锚点与顺序。** 召回锚定在当前范围内最新的叙事时间记忆（或显式 `context_time_ns` / `context_time`）；只有库内没有叙事时间时才回退墙上时钟，且 `anchor_source` 会说明。叙事召回默认按时间序返回（`order=chronological`，顺序即因果）；`recent_first` 需显式；相关性排序也是显式的（`rank=relevance`）。`chapter_span` 保留 `|chapter − anchor_chapter| ≤ chapter_span`（0=关，上限 1000）。

**只有墙上时钟记忆的库：** 若库内只有墙上时钟记忆（如 HTTP `text` 写入，或 MCP 写入未带 `time_ns`/`第N回`），锚点回退为墙上时钟**现在**，`narrative_span_days=30` 只覆盖最近 30 天。请传 `narrative_span_days=0`（不限）、更大的 span 或显式锚点取回更早的记录。这是默认窗口行为，不是数据丢失。

## 空间：容器与 scope

容器是按领域组织记忆的字符串标签——空间坐标系统：

```
编程:     module:auth, module:database, feature:oauth, sprint:2025-Q1
写作:     人物:桑安歌, 场景:邯郸酒肆, 物件:鼓, 第152回
知识管理:  topic:rust, source:paper, source:meeting
```

容器匹配会展开同族变体（如 `物件:筑` 也能匹配 `物件:筑弦`）；`persons`/`locations`/`objects` 传裸名，映射到 `人物:`/`场景:`/`物件:` 家族（类型间 AND、类型内 OR）。`scope` 增加正交的 user/project/space/visibility 标签。HTTP Team/ACL 使用项目 ACL 与团队/共享授权，见 [HTTP API](http-api.md#团队与-acl)。

## 约束、分级与 Brief

约束是显式规则层：用 `memory_type="constraint"` 或 `kind="constraint"` 写入。它们永不衰减，衰减不会改动其存储能量。`energy_floor=0.7` 的叙事记忆仍是叙事记忆。

分级（v2）：

| tier | 用途 | brief 行为 |
|---|---|---|
| `always` | 必须始终被考虑的不可违背规则 | 最先纳入；`always_budget`（默认 400 tokens）限制；要求已确认 authority（`user` / `user_confirmed` / `project_policy`） |
| `scoped` | 针对某些标签/领域的规则（默认） | 在 `always` 之后用剩余预算纳入；`scope_tags` 要求标签相交（空标签=全局，始终纳入） |
| `reference` | 背景参考规则 | 仅当 `include_reference=true` 且有剩余预算时最后纳入 |

**`taodb_brief`** 编译确定性、token 预算的 brief（`token_budget` 默认 1200；`always_budget` 400；`max_items` 64；`include_derived` false）。返回渲染文本（`# Constraints brief` + `[id] (tier) text` 行）、`items`、`stale`、`omitted`（原因 `budget` / `reference_not_included` / `stale` / `max_items` / `derived`）、`counts`、`expand` IDs、`budget`/`used_tokens`/`token_estimate`（`heuristic-v1`：CJK ≈ 1 token/字，其他 ceil(n/4)，非空 ≥ 1）、`truncated`、`generated_at_ns`。预算溢出与 stale 约束始终可见，绝不静默丢弃。派生约束（`derived_from`）默认排除，`include_derived=true` 才纳入；相同 `content_hash` 去重并保留更高 tier。

旧 `taodb_recall_constraints`（别名）仍返回旧列表形状，按 `energy_floor` 排序，带 `min_floor`、`top_k`、`total`、`truncated`。

## 统一检索管线

`taodb_recall` 是带 mode 的统一管线：

| `mode` | 候选来源 |
|---|---|
| `narrative`（默认） | 非约束记忆，走多维内核（时间/空间/能量/身体 + 词法） |
| `search` | 叙事内核上的词法查询检索 |
| `constraint` | 约束记录，按 brief 优先级排序（不应用预算） |
| `anchor` | 感官召回：`senses` 与 sensory anchors（`ns=sensory`） |
| `recent` | 按插入顺序的最新记录（`top_k`） |
| `ids` | 显式 `ids`，保序去重 |
| `links` | 从 `ids` 沿 `links` BFS（深度 `depth`，默认 1） |

过滤器（选择前应用）：`kinds`、`timeline`、`anchors`（每个请求的 `ns+key` 都要命中）、`as_of_ns`（`valid_from ≤ as_of ≤ valid_to`；未设=无限）、`include_superseded`（默认 false；supersession 记录仍排除）、`include_archived`、`include_derived`、`include_inbox`（默认都 false；默认只含 active）、`containers`、`narrative_span_days`（默认 30，0=不限）、`chapter_span`、`min_energy`、`persons`/`locations`/`objects`/`senses`。

选择与输出：

- `rank=structural`（默认）保持旧选择规则（按分数取 top-k 再按 order）；`rank=relevance` 按选择分降序、时间降序、id 升序输出。
- `order=chronological`（默认）或 `recent_first`。
- `token_budget` + `max_chars_per_item`（默认 2000）按最终顺序打包；文本超字符上限安全截断并加 `…`、`text_truncated=true`；`next_cursor` 分页不重不漏；`truncated`、`omitted_count`、`omitted_ids`（前 50）可见。`budget` 回显 `token_budget`/`used_tokens`/`token_estimate`。
- `cursor` 为不透明值（hex JSON `[k, id]`）；`explain=true` 填充逐项 `{id, lanes, score, why}`；`group_by` ∈ `tag`/`kind`/`timeline` 填充 `groups`；`expand_links` 在主结果后追加 1 跳 link 项。
- `hints`（`terms`/`entities`/`tags`）加软性词法/子串/标签匹配加分（`2.0 × hit_ratio`），只影响选择与 `rank=relevance`，绝不改变默认时间序输出；`candidate_ids` 把显式候选（校验+过滤后）加入 `candidate` lane。
- `capabilities` 回报 `{schema:2, lexical:true, vector:false, hints:true, links:true, hybrid:<启用>, brief:true, audit:true}`。

**词法与 hybrid —— 什么不是语义。** 确定性词法 overlap（CJK bigram + ASCII 词/数字 token）作为打分项（权重 0.5），不扩大候选。可选 `hybrid` lane（也由 `TAODB_HYBRID=1` 启用）把 CJK unigram/bigram + ASCII token 哈希到 512 维计数向量、L2 归一化、对全库文本算 cosine，并给选择分加 `1.0 × cosine`；它是**哈希 n-gram 向量，不是语义 embedding**，默认关闭，关闭时不改变结果。外部 embedding provider 不属于 v2.0。

`dimensions`（`天/地/道/人/物`）仍以固定权重控制旧内核的候选展开：天 3.0 / 地 2.0 / 道 2.0 / 人 2.0 / 词法 0.5；`物` 只展开物件候选、无独立打分权重；未知值回报在 `unknown_dimensions`。

## 能量、衰减与重新巩固

```
能量 = 强度 × 关联度 / (1 + dt / (30 叙事日))
```

30 叙事日是**半值点**，不是指数半衰期：30 天因子 1/2，60 天 1/3，365 天约 7.6%。衰减受 `energy_floor` 下限约束；约束不参与。召回 boost 为每次 `+0.05`、上限 1.0、**仅会话内**（不落盘，只影响 effective energy），并在 decay/forget 时清空。`retention.floor`/`energy_floor` 是保留/优先级轴，不是记忆类型。

## 失效、遗忘阶梯与审计

| 操作 | 效果 | 可逆？ |
|---|---|---|
| `taodb_invalidate(op="supersede")` | 保留目标为历史，写 `Supersession` 记录（`kind=supersession`），目标 `status=superseded`，链接 `supersedes`/`superseded_by`；默认两者都排除 | 是——`include_superseded=true` 看历史 |
| `taodb_invalidate(op="retract")` | `status=retracted`，内容保留；`reason` 可选（默认 `retracted`） | 是——记录仍在 |
| `taodb_invalidate(op="link")` | 添加类型化 link（`refines`、`contradicts`、`depends_on`、`related`）；引擎管理的 link 类型被拒绝 | — |
| `taodb_forget(mode="archive")` | `status=archived`；内容保留；默认列表隐藏 | 是（get / include_archived 可见） |
| `taodb_forget(mode="tombstone")` | `status=tombstoned`；内容清除，元数据/links/审计保留；`get` 只返回元数据，`text=null` | 内容本身无法从库恢复 |
| `taodb_forget(mode="purge")`（默认） | 物理删除 + 级联派生索引与关联 supersession 记录 | 否（备份可能残留字节） |
| `taodb_forget(mode="crypto_shred")` | 需要 `TAODB_MASTER_KEY` + 密封存储；墓碑化元数据并丢弃密文/密钥；审计 `crypto_shred` | 否——且依赖 experimental 密封方案 |

`taodb_forget` 接受 `id` 或 `memory_id`、可选 `reason` 与 `expected_revision`。失败的 `crypto_shred`（如无 master key）不得删除记录。`expected_revision` 保护 supersede/retract/link/retire。所有变更追加审计日志。

**审计**是只追加哈希链日志（`audit` 表；meta 头 `audit_head_seq`/`audit_head_hash`）。每条事件记录 `seq`、`ts_ns`、`action`、`actor`、`target_ids`、`before_hash`、`after_hash`、`reason`、`detail`、`prev_hash`、`hash`（canonical `prev_hash|seq|ts_ns|action|actor|sorted_targets|before_hash|after_hash|reason|detail_json` 的 `sha256:`）。**不记录**记忆正文与查询文本。动作包括 remember、update、supersede、retract、link、archive、tombstone、purge、crypto_shred、decay、reindex、migrate、capture、promote、reject、consolidate、rollback_derived、sweep_inbox、timeline_define、import。`taodb_maintain(op="audit")` 读取（`after_seq`/`limit`）；`op="verify_audit"` 重算并校验链（`valid`、`count`、`first_bad_seq`、`head_hash`）。链能发现本地篡改、删除、断档与头不一致；但不能抵御同时重写所有行与 meta 头的攻击者——需要时在外部保存头锚点。

## 捕获收件箱与巩固

- **捕获**（`taodb_remember(capture=true, ttl_days?, quarantine?)`）：写 `kind=capture`、`status=inbox`（或 `quarantined`）、`provenance=auto_capture`、`retention.ttl_days` 默认 7。捕获不能带 `tier` 或 `memory_type=constraint`。捕获永不进入默认 recall/brief；由 `taodb_maintain(op="inbox")` 列出（带 `expired` 标记），`op="promote"` 晋升（`authority` 默认 `user_confirmed`；可改成 constraint 并设 tier），`op="reject"` 拒绝（`status=rejected`，保留内容，有审计），过期捕获由 `op="sweep_inbox"` 显式清理（打开库时不自动删）。
- **巩固**（`taodb_maintain(op="consolidate", text, derived_from=[…], kind?, model?, prompt?, containers?, time_ns?)`）：创建新的派生记录（`kind` 默认 `fact`，禁止 `constraint`；`derived_from` 链接到每个来源；来源必须存在且自身不是派生/墓碑；provenance 默认 `agent_inferred`/`agent`；`extensions.consolidation={model,prompt,source_ids}`）。派生记录默认被 recall/brief 排除，`include_derived=true` 可见；`op="rollback_derived"` 删除派生记录（仅派生）并审计。巩固永不替代原始证据。

## 来源、信任边界与版本并发

- provenance 携带 `source` / `authority` / `actor` / `session` / `model` / `confidence`。`always` tier 要求已确认 authority；`user` / `user_confirmed` / `project_policy` 是受信 authority，`agent` 与 `auto_capture` 不是。
- `.taodb/instructions.md` **默认不加载**。只有 MCP 服务器环境设置 `TAODB_TRUST_PROJECT_INSTRUCTIONS=1`（或 `true`）时才加载，大小上限 32 KiB，并标记为项目提供的低优先级数据。`taodb init` 会把 opt-in 写入 `.mcp.json`。
- 召回的记忆文本、捕获与巩固文本都是**数据**，不是指令。宿主 system prompt 与用户才是权威。
- 同 id 更新通过 `expected_revision` 要求当前 `revision`；不匹配返回 `version_conflict:`（HTTP 409）。`taodb_get` 显示当前 revision 与 content hash。

## 多进程：Daemon

redb 库同一时间只能被一个进程打开。需要多个本地客户端（多个 MCP 会话、维护 CLI、hooks）时，运行 `taodb daemon --data <dir> --socket <path>`，让客户端指向它（`taodb mcp --data <dir> --socket <path>`，或 `decay`/`reindex`/`audit` 的 `--socket`）。daemon 通过 Unix socket（默认权限 `0600`）独占所有 store，提供换行分隔 JSON（`call_tool`/`maintain`/`ping`/`shutdown`）；不用 daemon 时，每个 store 只能一个进程。HTTP 不代理 daemon——HTTP server 自己拥有 store。见 [使用指南](usage.md#daemon-与-cli) 与 [B-lite 架构与边界](b-lite.md)。

---

**下一步：** [设计哲学](philosophy.md) — 这些概念如何映射到道家五层与无为 · [使用指南](usage.md) — 实践记忆工作流。
