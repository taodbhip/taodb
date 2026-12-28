# API 参考

> **使用注意：** 大多数用户只需要 **MCP 工具**——agent 通过 `.mcp.json` 发现 taodb，走本地 stdio 通信。不需要启动服务器。不需要配 token。
>
> **HTTP REST API** 是可选商业/团队通道（团队、远程、企业、多租户、系统集成）。运行 `taodb serve` 启用；见 [HTTP API](http-api.md)。

本页介绍 **MCP 工具**——你的 agent 通过本地 stdio 使用的主接口。**v2.0 暴露 7 个核心工具**；v1.21 的旧名保留为 dispatch 别名，供旧客户端继续调用。记录/envelope 模型见 [核心概念](concepts.md)；迁移见 [迁移到 v2.0](migration-v2.md)。

## 工具面与别名

| v2 核心工具 | 旧别名 | 用途 |
|---|---|---|
| `taodb_remember` | `taodb_memorize` | 存原始证据（v2 轴：kind/tier/scope/anchors/links/provenance/retention/valid_*/timeline/capture/expected_revision） |
| `taodb_recall` | `taodb_recent`、`taodb_recall_narrative`、`taodb_recall_sensory` | 统一检索管线（mode、过滤、预算/cursor/explain/hints/links/hybrid） |
| `taodb_get` | — | 按 ULID 取记录 envelope（含墓碑元数据；缺失 ID 单独列出） |
| `taodb_brief` | `taodb_recall_constraints` | token 预算约束 brief（always → scoped → reference）；旧别名返回旧约束列表形状 |
| `taodb_invalidate` | `taodb_supersede` | `op=supersede`（默认）/ `retract` / `link`，带 `expected_revision` 保护 |
| `taodb_forget` | `taodb_forget` | 遗忘阶梯：`mode=purge`（默认）/ `archive` / `tombstone` / `crypto_shred` |
| `taodb_maintain` | `taodb_stats`、`taodb_decay`、`taodb_reindex` | `op=stats`（默认）/decay/reindex/audit/verify_audit/inbox/promote/reject/sweep_inbox/consolidate/rollback_derived/timeline_add/timelines/migrate_info |

`tools/list` 只列出 7 个核心工具；旧名仍可经 dispatch 调用，并尽量保留旧参数/旧返回形状。给旧别名传未知参数仍会严格报错。

**Resources 与 Prompts**（MCP）：resources `taodb://project/constraints`（渲染后的 brief）、`taodb://project/stats`、模板 `taodb://memory/{id}`；prompts `session_start`（brief + 最近 5 条 + 用法）、`session_end`（记什么/不记/来源）、`constraint_review`。

## 约定（v2.0）

- **严格参数**：未知参数、类型错误、越界值返回工具错误（schema 使用 `additionalProperties: false`），不会静默忽略。
- **Envelope 轴**：每条记录有 `kind`、`tier`（仅约束）、`scope`、`time`（四元）、`links`、`provenance`、`retention`、`version`、`status`、`extensions`，以及索引投影 `tags`/`anchors`。`content` 保存完整旧 `Memory`。
- **默认排除**：默认 recall/brief 只含 `status=active`。被取代目标、supersession 记录、retracted/archived/tombstoned、派生记录（`derived_from`）、inbox/quarantined 捕获默认都排除，除非显式设置对应 `include_*`（`include_superseded`、`include_archived`、`include_derived`、`include_inbox`）。
- **顺序**：`taodb_recall` 默认 `chronological`（叙事时间升序，顺序即因果）；`recent_first` 可选。`rank=structural` 是默认选择；`rank=relevance` 按选择分降序/时间降序/id 升序输出。
- **记忆类型 vs kind**：`memory_type` 仍是 `narrative`（默认）或 `constraint`；`kind` 是 v2 用户类型（`constraint|decision|event|fact|procedure|reference`；内部 `supersession|capture`）。`memory_type=constraint` 或 `kind=constraint` 创建约束；`energy_floor` 永不把记忆提升为约束。
- **约束**：永不衰减；`tier` 仅适用于约束；`always` 要求已确认的 `provenance.authority`（`user` / `user_confirmed` / `project_policy`）。
- **版本**：同 id 更新与 `invalidate`/`forget` 接受 `expected_revision`；不匹配返回以 `version_conflict:` 开头的错误（HTTP 409，MCP code `version_conflict`）。
- **词法辅助**：`query` 可选，只增加确定性 CJK bigram / ASCII 词数字 overlap 打分项（权重 0.5；不扩大候选）。它不是语义搜索、embedding、BM25 或 LLM。可选 `hybrid` lane 是哈希 n-gram 向量（默认关闭；不是语义 embedding）。
- **有效能量 vs 持久化能量**：响应暴露 `energy` / `energy_effective`（含会话内召回 boost）与 `energy_persisted`（存储值）。
- **只有墙上时钟记忆的库与 30 天默认窗**：锚点回退为墙上时钟**现在**，默认 `narrative_span_days=30` 只覆盖最近 30 天。请传 `narrative_span_days=0`（不限）、更大 span 或 `context_time_ns` 取回更早记录。这是默认窗口语义，不是数据丢失。
- **限制**：`text` ≤ 64 KiB；`containers`/`senses`/`anchors`/`links` 各 ≤ 64；`reason` ≤ 64 KiB；`top_k` 1..=100（约束 1..=256）；`n` 0..=100；`narrative_span_days` 0..=36500（0=不限）；`chapter_span` 0..=1000（0=关）；`min_energy`/`energy_floor`/`min_floor` ∈ [0,1]；`time_ns` 在 ±6×10¹⁸ 内；`get`/`ids`/`candidate_ids` 1..=100；`token_budget` 0..=1,000,000；`max_chars_per_item` 1..=65,536（默认 2000）；`expand_links` 0..=16；`depth` 1..=8；audit/inbox `limit` 1..=1000（默认 100）。

## taodb_remember

存储原始证据。别名：`taodb_memorize`（保留旧参数/旧返回字段）。

```
taodb_remember(
  text: string,                       // 必填；原始证据（非空，≤64 KiB）
  time_ns?: integer,                  // 显式发生时间；否则由 第N回 推导或墙上时钟
  containers?: string[], memory_type?: "narrative" | "constraint", energy_floor?: number,
  chapter_index?: string, era?: string, relative_time?: string,
  body_state?: string, emotional_mark?: string, potential_field?: string, topology?: string,
  senses?: string[],
  kind?: "constraint" | "decision" | "event" | "fact" | "procedure" | "reference",
  tier?: "always" | "scoped" | "reference",
  scope?: { user?: string|null, project?: string|null, space?: string|null, visibility?: string },
  anchors?: [{ ns: string, key: string, weight?: number, source?: string|null }],
  links?: [{ type: "refines"|"contradicts"|"depends_on"|"related", target: string }],
  provenance?: { source?, authority?, actor?, session?, model?, confidence? },
  retention?: { policy?, floor?, decay_model?, half_life_days?, review_by_ns?, ttl_days? },
  valid_from_ns?: integer, valid_to_ns?: integer, review_by_ns?: integer,
  timeline?: string, presentation_order?: integer,
  capture?: boolean, quarantine?: boolean, ttl_days?: integer,
  expected_revision?: integer
)
```

关键语义：

- `memory_type=constraint` / `kind=constraint`：约束（永不衰减）。`kind` 对约束默认 `constraint`、对叙事默认 `event`。`tier` 默认 `scoped`；`always` 要求已确认 authority，否则以 `always_requires_confirmed_authority...` 失败；非约束传 `tier` 失败（`tier_only_for_constraint`）。同时给 `memory_type` 与 `kind` 时必须一致。
- `provenance` 默认：MCP → `source=agent_inferred`、`authority=agent`、`actor=agent`。`links` 只允许用户 link 类型（`refines`、`contradicts`、`depends_on`、`related`）；`supersedes`/`superseded_by` 由引擎管理（用 `taodb_invalidate(op=supersede)`），`derived_from` 由 consolidation 写入。
- `retention`：若同时给 `retention.floor` 与 `energy_floor` 必须一致；只给 `retention.floor` 时会同步 `energy_floor`。policy 默认：constraint → `permanent`；floor ≥ 0.5 → `durable`；floor > 0 → `standard`；否则 `transient`。`ttl_days` 仅对 capture 有效（默认 7）。
- `capture=true` → `kind=capture`、`status=inbox`（或 `quarantined`）、`provenance=auto_capture`，默认不进 recall/brief。捕获不能带 `tier` 或 `memory_type=constraint`；`quarantine` 需要 `capture=true`。
- `valid_from_ns ≤ valid_to_ns`；非法时间范围被拒绝。
- `possible_duplicates` / `possible_conflicts` 只是确定性候选（同 kind/scope + 词法 Jaccard ≥ 0.8 或相似 tags/内容，或同 tags 同 kind ∈ constraint/decision/fact 的冲突记录）；引擎不裁决。

**返回：** `{ok, memory_id, kind, tier, status, revision, content_hash, time_ns, time, timeline, memory_type, energy_floor, potential_energy, energy_effective, time_precision, chapter_index, containers, senses_count, body_sensations, anchors, links, scope, provenance, retention, valid, presentation, audit_seq, possible_duplicates, possible_conflicts, warnings?, suggestions?}`。`warnings`/`suggestions` 暴露墙上时钟回退、容器投影、约束 floor 提示、不静默提升类型、capture 提醒。

## taodb_recall

统一检索管线。别名：`taodb_recent`（旧参数/旧形状）、`taodb_recall_narrative`（persons/locations/objects/chapter_span）、`taodb_recall_sensory`（senses）。

```
taodb_recall(
  mode?: "narrative" | "constraint" | "anchor" | "recent" | "ids" | "links" | "search",  // 默认 narrative
  query?: string, containers?: string[],
  anchors?: [{ ns, key, weight?, source? }], kinds?: string[], timeline?: string,
  persons?: string[], locations?: string[], objects?: string[], senses?: string[],
  narrative_span_days?: integer, within_days?: integer, chapter_span?: integer,
  context_time_ns?: integer, min_energy?: number,
  order?: "chronological" | "recent_first", rank?: "structural" | "relevance",
  top_k?: integer, token_budget?: integer, max_chars_per_item?: integer, cursor?: string,
  explain?: boolean, hints?: { terms?: string[], entities?: string[], tags?: string[] },
  candidate_ids?: string[], group_by?: "tag" | "kind" | "timeline", expand_links?: integer,
  include_superseded?: boolean, include_archived?: boolean, include_derived?: boolean, include_inbox?: boolean,
  as_of_ns?: integer, ids?: string[], link_types?: string[], depth?: integer,
  hybrid?: boolean, dimensions?: string[]
)
```

**Mode**

| mode | 候选来源 |
|---|---|
| `narrative`（默认） | 非约束记忆，走多维内核（时间/空间/能量/身体 + 词法） |
| `search` | 叙事内核上的词法查询检索 |
| `constraint` | 约束记录，按 brief 优先级排序（不应用预算） |
| `anchor` | `senses` + sensory anchors（`ns=sensory`） |
| `recent` | 按插入顺序的最新记录（`top_k`） |
| `ids` | 显式 `ids`（保序、去重） |
| `links` | 从 `ids` 沿 `link_types` BFS，深度 `depth`（默认 1） |

**参数**

| 参数 | 默认 | 说明 |
|---|---|---|
| `query` | 无 | 词法 overlap 子分（CJK bigram + ASCII token；权重 0.5）；非语义、非硬过滤 |
| `containers` | [] | 空间标签（≤64；同族展开） |
| `narrative_span_days` / `within_days` | 30 | 时间窗；0=不限；上限 36500。两者都给时 `narrative_span_days` 优先 |
| `chapter_span` | 0 | 保留 `|chapter − anchor_chapter| ≤ chapter_span`；0=关，上限 1000 |
| `context_time_ns` | 推导 | 显式锚点覆盖 |
| `min_energy` | 0.0 | 有效能量过滤（`> min_energy`） |
| `dimensions` | 全部 | 旧 `天/地/道/人/物` 子集：只控制候选展开，权重固定；未知值回报 |
| `order` | `chronological` | `chronological` 或 `recent_first` |
| `rank` | `structural` | `structural` = 旧选择顺序；`relevance` = 分降序、时间降序、id 升序 |
| `top_k` | 10 | 最多返回条数（1..=100） |
| `token_budget` | 无 | 可选的返回文本预算；超限停止选择并报告截断 |
| `max_chars_per_item` | 2000 | 文本超过该字符数安全截断（加 `…`、`text_truncated=true`） |
| `cursor` | 无 | 来自 `next_cursor` 的不透明游标；分页不重不漏 |
| `explain` | false | 填充逐项 `explain` |
| `hints` | 无 | 软性词法/子串/标签提示（加分 `2.0 × hit_ratio`）；只影响选择与 `rank=relevance` |
| `candidate_ids` | 无 | 显式候选 ID（校验+过滤；加入 `candidate` lane） |
| `group_by` | 无 | `tag` / `kind` / `timeline` → `groups` |
| `expand_links` | 0 | 主结果后追加最多 N 个 1 跳 link 项（上限 16） |
| `include_superseded` | false | 纳入被取代目标（及适用的 supersession 记录） |
| `include_archived` / `include_derived` / `include_inbox` | false | 纳入 archived / derived / inbox+quarantined 记录 |
| `as_of_ns` | 无 | 有效时间过滤：`valid.from_ns ≤ as_of_ns ≤ valid.to_ns`（未设=无限） |
| `ids`、`link_types`、`depth` | 无 / 全部 / 1 | `mode=ids`/`links` 的种子与遍历 |
| `hybrid` | false | 可选哈希 n-gram 向量 lane（`TAODB_HYBRID=1` 也可启用）；默认关闭 |

**返回（节选）：** `{memories: [{id, text, memory_type, kind, tier, status, revision, content_hash, time_ns, time, era, chapter_index, containers, tags, anchors, links, senses, energy, energy_effective, energy_persisted, energy_floor, has_body, has_emotion, has_potential, score, why, lanes, tokens, text_truncated, superseded_by, scope, provenance, retention, valid, presentation, derived}], count, mode, rank, order, anchor_ns, anchor_source, anchor_override_ns, days, min_energy, top_k, dimensions_used, unknown_dimensions, weighted_dimensions, include_superseded, include_archived, include_derived, include_inbox, recall_paths, recall_paths_truncated, scoring_breakdown, groups, budget: {token_budget, used_tokens, token_estimate}, token_budget, used_tokens, total_candidates, truncated, omitted_count, omitted_ids, next_cursor, explain, capabilities, warnings, filter, warning?}`。

`capabilities` = `{schema:2, lexical:true, vector:false, hints:true, links:true, hybrid:<bool>, brief:true, audit:true}`。`anchor_source` 是可读标签（如 `叙事锚点·容器匹配`、`叙事锚点·全库最晚（无容器匹配）`、`⚠ 墙上时钟退回（库内无叙事记忆）`、`显式 context_time 锚点`）。`omitted_ids` 列出前 50 个省略 ID。预算下一条都选不出时 `next_cursor=null`，`omitted_count` 为候选数。

## taodb_get

按 ULID 取记录 envelope。

```
taodb_get(ids: string[1..=100], include_content?: boolean)   // include_content 默认 true
```

**返回：** `{records: [...], count, found, missing, include_content}`。每个记录视图包含 envelope（`kind`、`tier`、`status`、`scope`、`tags`、`anchors`、`time`、`links`、`provenance`、`retention`、`version`、`extensions`）、`tombstoned`、`revision`、`content_hash`；非墓碑且 `include_content=true` 时还有 `text`、`content`、`memory`。`include_content=false` 去掉载荷并把 `text` 置 null。墓碑记录只返回元数据（`text=null`，无 `content`）；purge/未知 ID 进 `missing`。

## taodb_brief

编译确定性的 token 预算约束 brief。旧别名 `taodb_recall_constraints` 保留旧 `{count, total, top_k, truncated, min_floor, include_superseded, memories, warning?}` 形状。

```
taodb_brief(
  token_budget?: integer,      // 默认 1200
  always_budget?: integer,     // 默认 400（预留 always 层）
  include_reference?: boolean, // 默认 false
  scope_tags?: string[],       // 非空：scoped 约束需标签相交；空 tags = 全局
  max_items?: integer,         // 默认 64（1..=256）
  include_derived?: boolean    // 默认 false
)
```

候选是 active、非派生的约束；stale（`valid.to_ns < now` 或 `review_by_ns < now`）不进 brief，但会列在 `stale` 与 `omitted`（原因 `stale`）；相同 `content_hash` 去重并保留更高 tier。顺序：`always`（≤ `always_budget`），再 `scoped` 用剩余预算，最后仅当 `include_reference=true` 时纳入 `reference`。每行是 `[id] (tier) text`；brief 以 `# Constraints brief` 开头。

**返回：** `{brief, items: [{id, tier, text, tokens, kind, tags, floor, stale, expires_at_ns, revision}], stale, omitted: [{id, tier, reason: "budget"|"reference_not_included"|"stale"|"max_items"|"derived", tokens}], budget, used_tokens, token_estimate: {method: "heuristic-v1", tokens}, truncated, counts: {candidates, always, scoped, reference, omitted, stale, deduplicated}, expand, generated_at_ns}`。`token_estimate`：CJK ≈ 1 token/字，其他字符 ceil(n/4)，非空 ≥ 1。

## taodb_invalidate

失效或链接，不静默改写。旧别名 `taodb_supersede(memory_id, reason)` 保留旧 supersede 参数/返回。

```
taodb_invalidate(
  op?: "supersede" | "retract" | "link",   // 默认 supersede
  memory_id?: string, reason?: string, expected_revision?: integer,
  from_id?: string, to_id?: string, link_type?: "refines"|"contradicts"|"depends_on"|"related"
)
```

- **supersede**（默认）：必填 `memory_id` + `reason`。原子写入 supersession 记录（`kind=supersession`、`energy_floor=0.3`，继承目标叙事时间），目标 `status=superseded` 并加 `supersedes`/`superseded_by` 链接；目标保留为历史。返回 `{ok, op:"supersede", supersession_id, supersedes, target_id, reason, original_preserved:true, atomic:true, energy_floor:0.3, memory_type:"supersession", time_inherited_ns, revision, note}`（`revision` 是目标递增后的 revision）。对 supersession 记录再 supersede 会失败。
- **retract**：`memory_id`（+ 可选 `reason`，默认 `retracted`）。`status=retracted`，内容保留，revision 递增。返回 `{ok, op:"retract", id, retracted, reason, status, revision, original_preserved:true}`。
- **link**：`from_id`、`to_id`、`link_type`（仅用户 link 类型；`supersedes`/`superseded_by` 由引擎管理）。不能链接自身。递增源记录 revision。返回 `{ok, op:"link", from_id, to_id, link_type, revision}`。
- `expected_revision`（≥1）保护三种 op；不匹配 → `version_conflict:` 错误。

## taodb_forget

按遗忘阶梯退役记录。

```
taodb_forget(id?: string, memory_id?: string, mode?: "purge"|"archive"|"tombstone"|"crypto_shred", reason?: string, expected_revision?: integer)
```

| mode | 效果 | 响应 `status` |
|---|---|---|
| `purge`（默认） | 物理删除 + 级联派生索引与关联 supersession 记录 | `purged`（`deleted`=id，`cascade:true`） |
| `archive` | `status=archived`；内容保留；默认 recall 隐藏 | `archived`（`deleted:null`） |
| `tombstone` | `status=tombstoned`；内容清除，元数据/links/审计保留 | `tombstoned`（`deleted:null`） |
| `crypto_shred` | 需要启用 `TAODB_MASTER_KEY` 密封；墓碑化元数据并丢弃密文/密钥；审计 `crypto_shred` | `tombstoned`（未启用时以 `crypto_shred_requires_master_key` 失败，记录保持完整） |

**返回：** `{ok, deleted, mode, id, status, revision, audit_seq, cascade, reason, note, crypto_shred?}`。`id` 与 `memory_id` 是别名；都给时必须一致。目标不存在返回 `memory not found: <id>`；`expected_revision` 不匹配返回 `version_conflict:`。purge 不可逆（备份可能残留旧字节）。

## taodb_maintain

```
taodb_maintain(op?: "stats"|"decay"|"reindex"|"audit"|"verify_audit"|"inbox"|"promote"|"reject"|"sweep_inbox"|"consolidate"|"rollback_derived"|"timeline_add"|"timelines"|"migrate_info", ...)
```

旧别名 `taodb_stats`、`taodb_decay`、`taodb_reindex` 保留旧参数与旧返回字段（v2 增加 `schema_version`、`capabilities`、`format`、`audit`、`inbox`、`timelines`、`record_counts`、`limits`）。

| op | 参数 | 返回（关键字段） |
|---|---|---|
| `stats`（默认） | `top?`（默认 20，0..=100） | 旧 stats 字段 + `schema_version:2`、`capabilities`、`format`、`record_counts: {by_kind, by_status}`、`audit: {ok, count, head_hash, head_seq}`、`inbox: {count, expired}`、`timelines`、`limits` |
| `decay` | — | `{ok, memory_count, anchor_ns, anchor_source, note}`（跳过约束、清空会话 boost） |
| `reindex` | — | `{ok, scanned, senses_projected, body_projected, emotion_projected, senses_filled, emotion_filled, memory_count, note}`（幂等） |
| `audit` | `after_seq?`、`limit?`（默认 100，上限 1000） | `{ok, op:"audit", count, events:[{seq, ts_ns, action, actor, target_ids, before_hash, after_hash, reason, detail, prev_hash, hash}], next_after_seq, limit}` —— 不记录正文/查询文本 |
| `verify_audit` | — | `{ok, op:"verify_audit", valid, count, head_hash, first_bad_seq}` |
| `inbox` | `limit?`、`now_ns?` | `{ok, op:"inbox", inbox, quarantined, count, expired, items:[{id, kind, status, text, captured_at_ns, expires_at_ns, expired, tags, source, revision}], limit, now_ns}` |
| `promote` | `ids`、`authority?`（默认 `user_confirmed`）、`kind?`、`tier?` | `{ok, op:"promote", count, promoted:[ids], authority, kind, tier}` —— 把 inbox/quarantined 记录变为 active，provenance 设为 `user_confirmed`；只有 inbox/quarantined 可晋升（否则 `not_inbox`）；晋升时可改为 constraint 并设 tier；`authority` 必须是受信 authority（否则 `invalid_authority`） |
| `reject` | `ids`、`reason?` | `{ok, op:"reject", rejected, count, reason?}` —— `status=rejected`，保留内容，有审计；不再出现在 `inbox` |
| `sweep_inbox` | `now_ns?` | `{ok, op:"sweep_inbox", swept, now_ns}` —— 过期捕获被 purge + 审计；打开库时绝不自动清理 |
| `consolidate` | `text`、`derived_from:[ids]`、`kind?`（默认 `fact`）、`model?`、`prompt?`、`containers?`、`time_ns?` | `{ok, op:"consolidate", memory_id, kind, status, revision, derived_from, content_hash, ...}` —— 派生记录带 `derived_from` 链接，provenance `agent_inferred`/`agent`，`extensions.consolidation={model,prompt,source_ids}`；拒绝 `kind=constraint`；来源必须存在且非派生/墓碑 |
| `rollback_derived` | `ids?` | `{ok, op:"rollback_derived", removed, count}` —— 仅派生记录可删（否则 `not_derived`）；有审计 |
| `timeline_add` | `name`、`unit`（`chapter`|`day`|`epoch`|`custom`，默认 custom）、`epoch_ns?`、`description?` | `{ok, op:"timeline_add", timeline:{name, unit, epoch_ns, description, created_at_ns}}` |
| `timelines` | — | `{ok, op:"timelines", count, timelines:[...]}` |
| `migrate_info` | — | `{ok, op:"migrate_info", schema_version, format, codec, origin, migrated_from, migrated_at, backup_path, backup_exists, memory_count, counts_by_kind, counts_by_status, timelines, audit_head_seq, audit_head_hash, written_by}` |

未知 op 与未知参数都会报错。`decay`/`reindex` 是维护操作，不需要每次会话运行。

## 旧别名行为（v1.21 兼容）

- `taodb_memorize`：旧参数与旧返回字段（v2 增加 `kind`/`tier`/`status`/`revision` 等，但不删旧字段）。
- `taodb_recent(n?, include_superseded?)`：旧"按插入顺序最新在前"返回（`memories`、`count`、`n`、`include_superseded`、`order:"recent_first"`）。
- `taodb_recall_narrative(persons, locations, objects, narrative_span_days, chapter_span, top_k, dimensions, include_superseded)`：旧叙事返回形状。
- `taodb_recall_sensory(senses, top_k, narrative_span_days, include_superseded)`：旧感官返回形状。
- `taodb_recall_constraints(min_floor=0.5, top_k=64, include_superseded=false)`：旧约束列表形状，按 `energy_floor` 降序，带 `total`/`truncated`/`warning`。
- `taodb_supersede(memory_id, reason)`：旧 supersede 参数与返回（含 `note`）；无 `expected_revision`。
- `taodb_stats(top?)`、`taodb_decay()`、`taodb_reindex()`：旧参数与旧返回形状。

所有工具都返回结构化错误文本（以相关错误 id 为前缀，如 `version_conflict:`、`always_requires_confirmed_authority...`、`crypto_shred_requires_master_key...`），不会 panic 或静默忽略非法输入。

---

**HTTP API：** 见 [HTTP API](http-api.md) —— v2 端点（`/v2/memories`、`/v2/recall`、`/v2/brief`、`/v2/maintain` 等）与 Team/ACL。 · **设计：** [核心概念](concepts.md) · [设计哲学](philosophy.md) · [B-lite 架构与边界](b-lite.md)
