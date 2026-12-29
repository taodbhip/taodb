# 设计哲学——海马体、时空与道家五层

> **不造一个更好的搜索引擎。给你的 agent 造一套记忆的生理结构。**

> **状态：** **v2.0 + v2.1** 已实现，并以 tag **v2.1.0** 发布。本页把设计哲学映射到已交付的机制；标注 *延后（v2.2+）* 的内容尚未实现。机制名与默认值以发布后的代码与 [API 参考](api-reference.md) 为准。
>
> 本文解释 taodb 背后的设计哲学，并把每个概念映射到具体机制。它不是营销文案：隐喻只有在能推出具体默认值、字段或工具时才有意义。参见 [核心概念](concepts.md)、[架构与边界](b-lite.md)、[为什么不是向量数据库？](../why-not-vector-db.md)。

## 设计哲学 ≠ 能力宣称

taodb 的语汇借自海马体、时空与道家思想（道生天，天生地，地生人，人生物 / 无为 / 反者道之动）。这些是让系统默认值自洽的**设计承诺**，**不是**在宣称 taodb：

- 有意识、有感受，或拥有人类式记忆；
- "理解"文本、推理意义或裁决真相；
- 自动把每条约束注入模型上下文；
- 永不遗忘，或记住一切；
- 在基准上战胜向量数据库，或复现某个已发表的科学结论。

文档中关于行为的每一句话都必须能在代码与测试中找到依据。实现比隐喻更薄的地方，我们直接说明。

## 一、海马体，不是大脑

taodb 是 LLM agent 的**海马体**——不是大脑，不是数据库，不是 agent。

| 组件 | 角色 |
|---|---|
| **LLM** | 大脑：理解、判断、创作、综合 |
| **Skills / system prompt** | 工作记忆：当前任务的操作流程 |
| **taodb** | 海马体 / 长期记忆：原始证据、结构索引、生命周期 |

这个隐喻只承诺四件事：

1. **原始证据是唯一真相。** 记忆按写入时的文本保存；taodb 不自动摘要、不改写、不合并、不悄悄替换原文。v2 envelope 的 `content` 即完整旧 `Memory` 载荷。
2. **时空与感官索引。** 记忆按"何时、何地、身体与感官在做什么"建索引，而不是按内容的 embedding。（时间、容器、`senses`、v2 通用化 `anchors`。）
3. **显式巩固，作为派生层。** 巩固（由宿主 LLM 生成的摘要/综合）只能作为**派生**记录存在：带 `derived_from` 指回来源、默认召回/brief 排除、可 `rollback_derived`。派生记录永远不会变成新的真相。（v2.0 已实现；v1.21 没有 consolidation。）
4. **遗忘阶梯。** 记忆通过显式阶段管理——supersede、retract、archive、tombstone、purge（及可选 crypto-shredding）——并带只追加哈希链审计日志。（v2.0 已实现；v1.21 只有 supersede 与 forget。）

这个隐喻**不**承诺：语义理解、自动抽取、自动捕获、自动相关性裁决、自动注入约束，也不承诺宿主一定能召回正确的东西。大脑做决定；海马体负责索引、绑定，以及放手。

## 二、时空（天 / 地）

### 时间不是一只钟

v2.0 实现了**四元时间模型**与**具名 timeline**：

| 时间面 | 回答的问题 | v2.0 字段 | v1.21 对应 |
|---|---|---|---|
| **occurred**（fabula 发生时间） | 它在故事/项目时间线的何时发生？ | `time.occurred`（`clock`、`timeline`、`ordinal`、`label`、`absolute_ns`、`precision`） | 叙事 `time_ns`、`第N回` 容器 |
| **presentation**（syuzhet 呈现顺序） | 它按什么顺序被讲述/呈现？ | `time.presentation`（`chapter_index`、`order`） | `chapter_index` + `chapter_span` |
| **recorded**（记录时间） | 引擎何时写入它？ | `time.recorded`（墙上时钟 ns） | 引擎插入时间 |
| **valid**（有效窗口） | 这条断言在什么时间窗内成立/生效？ | `time.valid`（`from_ns`、`to_ns`） | 未表示（仅有 supersession） |

具名 timeline（`timeline: narrative | wallclock | chapter | <name>`）让项目通过 `taodb_maintain(op="timeline_add")` 声明自己的时钟——章回、日、纪元或自定义——而不必把 `time_ns` 当万用字段。

把时间当作结构索引，推出两条默认值：

- **锚点来自证据，不来自系统时钟。** 召回锚定在当前范围内最新的叙事时间记忆（或显式 `context_time_ns` / `context_time`）；只有库内没有叙事时间时才回退到墙上时钟，且 `anchor_source` 会说明。
- **顺序即因果。** 叙事召回默认按时间序返回；`recent_first` 需显式选择。相关性排序也是显式的（`rank=relevance`），绝不是隐藏的默认。

### 空间是容器 / scope 层

空间用**容器**表达——如 `module:auth`、`人物:桑安歌`、`场景:邯郸酒肆`、`物件:鼓` 的字符串标签，带显式的同族容器展开，以及 `人物:`/`场景:`/`物件:` 的家族解析。v2.0 增加正交的 `scope`（user / project / space / visibility）以及 HTTP 上的 Team/ACL（团队与共享项目）。

### 身体横跨两者

感官与身体锚点是唯一刻意**横跨**时空的索引：一种质地、一种身体状态、一个情绪标记，可以从任意章回、任意地点、任意角色激活记忆。这是普鲁斯特"无意记忆"的思想，实现为 `senses` 索引与 `感官:` 容器投影；v2.0 扩展为通用 `anchors`（sensory 之外的命名空间，如 `place`）。

## 三、道家五层：道生天，天生地，地生人，人生物

`src/model.rs` 把模型描述为五层结构：**道 / 天 / 地 / 人 / 物**。"道生天，天生地，地生人，人生物" 是 **taodb 自己的表述**，受道家宇宙论启发，并非某句古籍原文。它表达的是记忆得以扎根的依赖次序：

| 层 | 释义 | 机制 | v2.0 状态 |
|---|---|---|---|
| **道** | 不可违背的规律 | 显式约束永不衰减；`tier=always` 是"道"的操作化形式，要求已确认 authority；预算 brief 把 always 层排在最前 | 已实现（v2.0：分级 + brief；v1.21：显式约束） |
| **天** | 时 | 四元时间 + 具名 timeline；叙事锚点；`chapter_span`；默认时间序；`as_of_ns` 有效时间过滤 | 已实现 |
| **地** | 空间 / 场所 | 容器与家族解析；`scope`；`group_by`；HTTP 团队空间 / ACL | 已实现 |
| **人** | 身体、情绪、感官 | `senses`、`body_state`、`emotional_mark`、`感官:` 投影、`taodb_recall(mode=anchor)` / 旧感官召回；通用 `anchors` | 已实现 |
| **物** | 物件链与证据对象 | `物件:` 容器、`links`（`supersedes`、`refines`、`derived_from`、`contradicts`、`depends_on`、`related`、`superseded_by`）、`expand_links`、`mode=links`、provenance、consolidation 来源链接、审计 | 已实现 |

**五维召回是五层的操作化，而不是五层本身。** 旧内核的 `dimensions` = `天/地/道/人/物`：天 = 时间邻近（权重 3.0），地 = 容器重叠（2.0），道 = 有效能量（2.0），人 = 身体/情绪（2.0），另加确定性词法文本分项（0.5）。`物` 通过 `物件:` 容器参与候选展开，没有独立打分分量；v2.0 增加结构化 `links` 与 `mode=links` / `expand_links`。v2 管线把它推广为模式（`narrative`、`constraint`、`anchor`、`recent`、`ids`、`links`、`search`）、过滤器与 link 展开。

为什么是这个次序（道 → 天 → 地 → 人 → 物）？因为记忆只有扎根才有意义：规律决定什么可以为真；时间给事件排序；空间把它们安置；身体/感官把经验绑定到人；物件链与证据让断言可追溯。这是选择默认值的设计次序，不是形而上学断言。

## 四、无为——引擎不替宿主做事

无为是 taodb 的边界纪律。引擎**不**：

- 理解或裁决语义；
- 改写、合并、摘要或自动裁决冲突记忆；
- 默认在后台捕获记忆；
- 把捕获或派生的材料"晋升"为真相；
- 悄悄丢弃、隐藏或截断证据。

引擎**做**的是确定性记账：显式索引、生命周期机制、预算、配额与 ACL 边界——并让每一次截断、省略、降级或拒绝都可见（`truncated`、`warnings`、`omitted_count`、`omitted_ids`、`degraded_reason`、`crc_mismatch_count` 等）。

设计上的推论：

- **捕获需显式开启**（`capture=true`），落在隔离的 inbox/quarantined 中，默认召回/brief 永不返回，必须显式 `promote`、`reject` 或 `sweep_inbox`。
- **巩固是显式且派生的**：新记录带 `derived_from` 链接，默认召回/brief 排除、可回滚。
- **hints 只是提示**：调用方传入的 `hints` / `candidate_ids` 影响选择，但不构成真相或语义裁决，也不改变默认时间序。
- **冲突处理不裁决**：`possible_duplicates` / `possible_conflicts` 是确定性候选，决定权在宿主。

无为而无不为：引擎的克制，正是其证据可信的原因。判断什么重要，仍然是宿主 LLM 的责任。

## 五、反者道之动——失效与遗忘是记忆的一部分

"反"是运动的方式。只能增加的系统不是记忆，是囤积。taodb 把**失效当作一等公民**：

- **supersede 保留历史。** `taodb_invalidate(op=supersede)` 把目标保留为历史，写入 supersession 记录并链接两者（`supersedes` / `superseded_by`）；默认列表都排除，`include_superseded=true` 可见。
- **撤回与遗忘阶梯。** `taodb_invalidate(op=retract)` 标记 `retracted`（内容保留）；`taodb_forget(mode=…)` 走 `archive` → `tombstone` → `purge`（及可选 `crypto_shred`），并带只追加审计日志与 `verify_audit`。
- **预算与遗忘是"损之又损"**：token 预算、`max_items`、截断与衰减减少的是*呈现*与*权重*，不删除底层证据。原始证据只由显式 purge（或 crypto-shred）移除，绝不作为排序、衰减或预算的副作用被删。
- **审计让反转可见。** 每次变更写入可校验的哈希链只追加日志；`invalidate`/`retire` 与 consolidation 回滚都是可审计事件。链能发现本地编辑、删除、断档与头不一致；但不能抵御重写所有行与 meta 头（需要更强保证时在外部保存锚点）。

衰减也是"反"的一种：能量随叙事时间向地板消退；约束永不衰减。衰减改变的是*权重*，不是证据。必须真正遗忘时，显式执行、并留痕。

## 六、从理念到默认值——具体映射

| 理念 | 具体机制 / 字段 / 默认值 | v2.0 |
|---|---|---|
| 海马体：原始证据为真相 | `content` 中的原始文本；不自动摘要 | 已实现 |
| 海马体：时空 + 感官索引 | 时间、容器、`senses`、`anchors`；锚点取自库内叙事时间 | 已实现 |
| 海马体：显式巩固 | 派生记录带 `derived_from`，默认排除，可回滚 | 已实现 |
| 海马体：遗忘阶梯 | supersede/retract/archive/tombstone/purge + 审计 + crypto_shred | 已实现（crypto experimental） |
| 道：不可违背的规律 | `memory_type=constraint` 永不衰减；`tier=always` 要求已确认 authority；brief 优先 always | 已实现 |
| 天：时间 | 四元时间、具名 timeline、默认时间序、`as_of_ns` | 已实现 |
| 地：空间 | 容器、scope、HTTP 团队/ACL | 已实现 |
| 人：身体/感官 | `senses`、身体/情绪、感官索引、通用 `anchors` | 已实现 |
| 物：物件/证据 | 物件、`links`、`expand_links`、provenance、审计 | 已实现 |
| 无为 | 不自动抽取/摘要/裁决；捕获默认关；只做派生；不静默丢证据 | 已实现 |
| 反者道之动 | supersede/retract/archive/tombstone/purge + 审计；预算减少呈现而非真相 | 已实现（crypto experimental） |
| Daemon（单 store 所有者） | UDS daemon + `mcp --socket`；单进程拥有 store | 已实现 |
| 宿主侧自动注入（DSH 宿主插件） | 会话创建时 DSH 宿主 hook 把 brief 作为不可信数据注入（快照 + CLI 回退；失败静默降级） | DSH 已实现（v2.1）；其他宿主延后（v2.2+） |

## 七、这一哲学不宣称什么

- **不是认知科学结论。** 衰减曲线 `1 / (1 + dt / 30 叙事日)` 是设计选择，不是经过验证的人类遗忘模型；30 天是半值点，不是指数半衰期。
- **不是语义理解。** 核心是确定性的。词法 overlap 是 CJK bigram + ASCII token。可选 `hybrid` lane 是哈希 n-gram 向量，不是语义 embedding，默认关闭，关闭时不改变任何结果。外部 embedding provider 延后到 v2.2+。
- **不是对所有宿主自动注入上下文。** 约束分级与 token 预算 brief 产出 brief 与 `expand` IDs。v2.1 起 DSH 宿主插件在会话创建时把 brief 作为不可信数据注入一次（显式不可信框架；快照/CLI 回退；失败静默降级）；其他宿主仍需自行调用（skills/instructions/hooks）；taodb 不承诺某条约束"永不遗漏"。
- **不是无限记忆或完美召回。** token 预算、`max_items`、top-k 上限与截断都是显式的并会被报告；`truncated` / `omitted_*` 属于契约的一部分。
- **不是基准或 SOTA 宣称。** 仓库提供的是可复现的合成组件基线，不是与其他系统的正面对比。
- **不是密码学或合规保证。** crypto-shredding 是自行组合、未经审计的 experimental 方案；备份/历史页可能残留密文。没有外部锚点时，审计链无法发现对每一行与 meta 头的完整重写。
- **不是对延后功能的承诺。** 标注 *延后（v2.2+）* 的内容尚未实现。

## 八、参考

- **EM-LLM** — Fountas、Benfeghoul、Oomerjee、Christopoulou、Lampouras、Bou-Ammar、Wang，*Human-inspired Episodic Memory for Infinite Context LLMs*，arXiv:2407.09450（2024；ICLR 2025）。taodb 借鉴"时间邻接是一等线索"；**不做**基于惊异度的事件分割（交给 LLM）。
- **Shadow-Loom** — Wilmot，*Shadow-Loom: Causal Reasoning over Graphical World Models of Narratives*，arXiv:2605.02475（2026-05）。taodb 借鉴 fabula/syuzhet 双时间、约束/叙事分离以及 brief → render → audit；论文中的 LLM 抽取/渲染/审计边界**不等于** taodb 的实现。
- **普鲁斯特的无意记忆** — 《追忆似水年华》中的文学概念，**不是论文**。taodb 借鉴"感官触发可跨时间激活记忆"的隐喻，实现为 `senses` 索引。
- **CoALA** — Sumers 等，*Cognitive Architectures for Language Agents*，arXiv:2309.02427（2023）。工作/情景/语义/程序记忆的模块化视角；是启发，不是 1:1 数据模型映射。
- **道家语汇** — "道生天，天生地，地生人，人生物" 是 taodb 自己的五层表述（`src/model.rs`），受道家宇宙论启发（参《道德经》"人法地，地法天，天法道，道法自然"与"道生一，一生二，二生三，三生万物"）。无为与反者道之动（《道德经》第四十章）作为"不妄为"与"反转/失效之必要"的设计隐喻使用——不是宗教或哲学权威。

---

返回 [文档首页](index.md) · [核心概念](concepts.md) · [架构与边界](b-lite.md)
