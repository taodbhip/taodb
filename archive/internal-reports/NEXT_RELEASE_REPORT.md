# taodb 下一版本发布建议报告

> **实施状态：已落地（v1.2.0，2026-09-14）**
>
> 本报告 §三 的 8 项建议全部实现并合入。发布门禁实测：
>
> | 门禁 | 目标 | 实测 |
> |---|---|---|
> | `cargo test` | ≥116 | **143 passed**（基线 92，新增 51）|
> | `cargo fmt --all -- --check` | clean | clean |
> | `cargo clippy --all-features --all-targets -- -D warnings` | clean | clean（并清掉了 12 处历史遗留告警）|
> | 真实语料门禁（`examples/verify_corpus`） | 7/7 | **7/7 PASS** |
> | 既有 v1.1 库兼容 | 无需迁移 | 直接打开，589 条完好 |
>
> 真实语料升级前后对比（通鉴世界 589 条 / 320 回）：
>
> | 指标 | v1.1 | v1.2 |
> |---|---|---|
> | `recall_sensory(["凉","颤"])` | 0 条 | **17 条** |
> | `人` 维度命中 | 0 | **69** |
> | `物件:筑` 召回 | 0 条 | **58 条命中** |
> | 返回顺序单调性 | 0/76 | **3 次运行完全一致** |
> | `ef=0.0` 记忆 pe=0 的条数 | 408/408 | **0/408** |
> | 25 个人物锚点越界 | 2 处（974 / 1001 回）| **0 处** |
> | senses / body 字段填充 | 0 / 0 | **129 / 143** |
>
> 实现中额外补齐的一项（报告 §三 未列）：**存量数据回填**（`taodb reindex`）——
> 投影只在写入时生效，存量库需要一次性补齐，否则 R2 只对新数据有效。

---

> 版本基线：v1.1.0（commit `e07cecf`）· `cargo test` = 92 passed
> 依据：真实语料实测（通鉴世界 584 条记忆 / 320 回）+ 第321回真实创作实跑 + 两篇论文研读
> 日期：2026-09-14
> 用途：v1.2.0 发布决策

---

## 零、决策摘要

### 0.1 一句话结论

**taodb 不缺能力，缺"接线"。** 引擎有 `sense_index` + `recall_sensory`，但权威用法只写容器，于是感官层 0 条；引擎有 30 日半衰公式，但强度来源只有一个可选字段，于是衰减恒等于 0；引擎有模糊匹配，但只在写路径调用，于是读路径查不到东西。

**v1.2.0 的定位应是"让已有机制真的生效"——不新增任何概念、不改 API、向后兼容。** 论文层面的新能力（图、状态、组合优化）都不该进这个版本。

### 0.2 发布建议

| | 结论 |
|---|---|
| **是否建议发 v1.2.0** | **建议发**，范围限定为 8 项"接线修复" |
| **是否建议同时发论文方向的新能力** | **不建议**。两篇论文的能力层（LLM verifier / 组合优化 / 递归演化）与 taodb 的三条硬边界冲突 |
| **阻塞性缺陷** | 4 项（下面标 ★★★），其中 **读写路径不对称** 与 **衰减单点故障** 是必须先修的 |
| **验收基线** | 测试 92 → **≥116**；真实语料回归 7 项缺陷不复现 |

---

## 一、测试暴露的问题与短板

### 1.1 缺陷总表（按层 / 按严重度）

严重度：★★★ 阻塞发布 · ★★ 应在本版修 · ★ 可在下版修

#### A. 索引层

| ID | 缺陷 | 严重度 | 证据 |
|---|---|---|---|
| **A1** | **读写路径的容器规范化不对称** | ★★★ | `fuzzy_match_container` 只在写路径被调用（`mcp.rs:219`）；读路径原样透传（`mcp.rs:325`）；`地`维度做精确集合成员判断（`recall.rs:209`）。实测 `containers=["物件:筑"]` → **0 条**，而库内有 39 条 `物件:筑弦` |
| **A2** | **返回顺序非确定** | ★★★ | `recall.rs:474-475` 用 `HashSet<String>` 重建 window。实测同库同查询**跑 4 次得 4 种顺序**；76 回回放**顺序单调性 0/76** |
| A3 | 约束层静默截断 | ★★ | `model.rs:198-205` `top_k` 默认 50。实测库内 54 条 → 返回 50 → **丢 4 条不可预期**（tie-break 依赖 cache 插入顺序）|
| A4 | 叙事层召回未接入 MCP | ★★ | `recall_narrative` 只在 HTTP 暴露（`api/mod.rs:143`）；9 个 MCP 工具里没有它。而它是唯一支持 `persons/locations/objects/chapter_span` 结构化过滤的入口 |
| A5 | 物维度实际不可达 | ★★ | `recall.rs:271-279` 依赖 `events[].with`；`mcp.rs:108-119` schema **无** `who/to/with` 参数 → 该分支恒为 `None`。文档承诺的五维实际是四维 |
| A6 | syuzhet 索引半死 | ★ | `chapter_index` 只写不读（`model.rs:25` / `mcp.rs:274`）；`chapter_span` 端到端死参数（`api/mod.rs:408` 传入 → `recall.rs` 不读）|

#### B. 记忆动力学层

| ID | 缺陷 | 严重度 | 证据 |
|---|---|---|---|
| **B1** | **衰减强度来源单点故障** | ★★★ | `model.rs:145` 的强度来源**只有** `emotion[].intensity`；为空则公式恒等于 0 → `pe = max(0, energy_floor) = energy_floor`。实测 584 条全部吻合（约束层 pe≡ef；叙事层 pe∈{0,0.3,0.35,0.4}≡ef）。真实项目 `emotion` 填充率 **0.0%** |
| **B2** | **叙事锚点被墙上时钟污染** | ★★★ | `derive_narrative_anchor` 取 `max(absolute_ns)`（`recall.rs:565-594`）；`taodb_supersede` 写 `Utc::now()`（`mcp.rs:459`）且复制原容器（`mcp.rs:458`）→ `人物:刺昂小兵` 锚点 = 第 **1001** 回（实际 317）。更隐蔽：`BASE=1700000000000000000` 恰是 2023-11-14，**真实日期会被静默映射成看起来合理的章回号**（2024-07-20 建的记忆 → 第 250 回）|
| B3 | 锚点污染对衰减的二次压制 | ★★ | A/B 受控实验：补齐 `emotional_mark` 后跑 decay，ef=0.0 记忆 pe 从 0 → **0.0359**（而非应有的 ~0.85）。因锚点在 1001 回、记忆在 321 回 → dt=680 天、半衰 30 天、系数 **0.042**。**衰减被压制约 25 倍** |
| B4 | 召回增强从不持久化 | ★ | `boost_energy` 只改内存缓存（`store.rs:168-175`）；`flush_energy` 无任何调用者；`taodb_decay` 从未运行 → 每条记忆的被调用历史全部丢失 |

#### C. 接口层

| ID | 缺陷 | 严重度 | 证据 |
|---|---|---|---|
| **C2** | **感官/身体双通道互不相通** | ★★★ | 引擎同时提供两套平行机制：容器 `感官:X`（走 `地`维度）+ 字段 `senses`（走 `sense_index` → `recall_sensory`）。**写一套不激活另一套。** 实测：库内有 163 个感官容器、221 个身体标记容器，而 `recall_sensory` 恒返回 **0 条**、`人`维度 `has_body/emotion → 0 hits` |
| C1 | 参数名漂移（静默失效） | ★★ | `main.rs:79,84` 生成的 instructions 模板 + 15 处文档教 agent 用 `within_days`；MCP schema 只有 `narrative_span_days`（`mcp.rs:96-103`）；`within_days` 只在 HTTP（`api/mod.rs:71`）→ **参数被忽略，静默落到默认 3650 天**，文档承诺的"近期上下文"退化为"全历史" |
| C3 | supersede 语义落空 | ★★ | 失效关系写成文本 `"[SUPERSEDED {id}]"`（`mcp.rs:480`），不可索引；实际处理是 `"let the LLM judge"`（`mcp.rs:505`）；且 `energy_floor=0.7` 使其进入约束层（`mcp.rs:491-492`），与真实约束争抢那 50 个名额 |
| C4 | 死字段 / 摆设（7 项） | ★ | `TopoRel`/`space.topology`（只写不读）· `chapter_index` · `chapter_span` · `Query.body_state`（恒 None）· `emergent_associations`（恒空）· `field_density`（硬编码 0/1）· `mem.potential`（只输出布尔，不参与打分）|

#### D. 文档与规范层

| ID | 问题 | 证据 |
|---|---|---|
| D1 | 定位文档与实现不符 | `DESIGN.md:22,44-45` 声称 "Dual time index（fabula/syuzhet）"——syuzhet 半死（A6）。`DESIGN.md` 的论文洞察表写"摄入时用惊异度检测事件边界"，而 §五 明确列出"**不做**自动事件分割"——**同一文件自相矛盾** |
| D2 | 自引 4 篇论文的实现审计 | 见 §2.3 |

### 1.2 一个必须说清的边界：什么不是缺陷

真实语料实测（通鉴世界）显示，**引擎的核心作用是真的**：

| 指标 | 结果 |
|---|---|
| 写第321回时的上回覆盖 | **4/4**（上一回全部记忆都取回）|
| 跨回状态承接 | **8/8 = 100%** |
| 伏笔链 `伏笔:唱尽姓名` 召回 | 5 条完整覆盖 316→321 |
| 落盘保真度（记忆 ⇄ 正文） | 项目均值 **34.5%**（记忆是正文的骨架，不是事后笔记）|

**容器索引是 taodb 最成功的部分**——它甚至天然支撑了"因果链"（`伏笔:X` 一次取回整条线），这一点比定位文档承诺的更好。**v1.2.0 的所有改动都应避免碰坏它。**

---

## 二、论文及相关论文的可结合点

### 2.1 GraphMemix（arXiv:2608.26983，北大王选 & MemoraX AI）

| 它的构件 | 性质 | 对 taodb |
|---|---|---|
| 多视图 embedding 召回（gme-Qwen2-VL，1536 维）| 语义理解 | ✗ 违反"零外部依赖/不做 embedding" |
| 节点验证器 + ECV 六角色（每 query 两次 listwise LLM 调用）| **判断** | ✗ 违反"不做语义理解" |
| Kruskal + 1-Swap + 1,023 子集枚举 | **判断的优化** | ✗ 违反"不做相关性排序" |
| **按组件与树内顺序序列化，交给 Reader** | **索引层的整理** | **✓ 唯一可借鉴** |

论文原话："**最后交给 Reader 的不再是一个松散的 Top-K 列表，而是经过结构化组织的证据树。系统按组件与树内顺序进行序列化，使回答模型更容易理解不同事实之间的补充关系。**"

**作为契约测试**：GraphMemix 问的是"给 Reader 的输入被组织过吗？"
→ taodb 对这个问题只有一个合法答案：**"有界 + 有序"**。目前它只做到了"有界"（时间/容器 bound 住），**"有序"被 A2 破坏了**。

**注意**：GraphMemix 要花两个 VLM + 4.02 小时生命周期（ATM 11,034 条记忆）才能*发现*结构。taodb 的容器与时间序**已经在索引里**（timeline 表按 `time_ns_BE + ULID` 排序），只是在最后一步被 `HashSet` 洗掉了。**所以 taodb 修正 A2 的成本远低于论文，收益方向一致。**

### 2.2 Recuris（arXiv:2608.24876，NUS/Princeton/Stanford/Oxford）

| 它的机制 | 归属 | 对 taodb |
|---|---|---|
| WM 状态（pending/done/blocked）| harness | ✗ 判"完成"需 checker 查工具回执（§C_k），是执行层逻辑 |
| 证据门控（无证据不算 done）| harness | ✗ **判断** |
| 组件级失败定位 + 补丁算子 ⊕ | harness | ✗ 需评测集与 dev/holdout split |
| 递归演化 loop | harness | ✗ 需 Meta-Agent，且论文自承"关键机制是域的性质而非架构的性质" |

**但它的三条实验结论对 taodb 是通用的**：

1. **WM only +23.9 vs EM only +2.0**（τ²-Retail）→ **接口/状态的边际价值远高于库存条数。**
2. **Model-controlled 低 18 分**（携带**字节相同的 10 个技能**，差异仅在调用控制）→ **"给了"不等于"给对了形式"。**
3. **truth guard 从不重要**——"已执行的写入已经改变了环境，事后审计只能记录错误而无法撤销"→ **事后审计无用，前置整理有用。**

**作为契约测试**：Recuris 问的是"记忆接口紧凑可靠吗？"
→ taodb 现在有 **3 个接口缺陷**：C1（参数名漂移）、A2（顺序随机）、C3（失效语义靠读文本）。**这三个都是"接口不可靠"，不是"记忆不够"。**

### 2.3 taodb 自引 4 篇论文的实现审计

`AGENTS.md` / `DESIGN.md` 把 taodb 建立在 4 篇论文上。实测对照：

| 论文 | 文档声称 | 实测实现状态 |
|---|---|---|
| **EM-LLM** | 贝叶斯惊异度做事件分割；两阶段检索（相似度+时间邻接）| ⚠ **不做**（`DESIGN.md` §五 明确列为"不做"），但洞察表又说"摄入时用惊异度检测事件边界"→ **文档自相矛盾**。时间邻接检索 ✓ |
| **Shadow-Loom** | fabula/syuzhet 双时间索引；约束化简报→渲染→审计 | ⚠ **半实现**：fabula ✓（`time.absolute_ns`）；**syuzhet ✗**（`chapter_index` 只写不读，A6）。约束层 ✓ |
| **Proust** | 感官触发比主动检索更强；感官索引是一等公民 | ⚠ **表在数据无**：`sense_index` 表存在、`recall_sensory` 已实现，但真实库 584 条**零填充**（C2 是成因）|
| **CoALA** | 模块化记忆：工作/情景/语义/程序 | ⚠ 约束层≈语义 ✓、叙事层≈情景 ✓；**"工作记忆"只有名字**（`docs/zh/concepts.md:26` 把它实现为一个时间窗查询）|

**结论：4 篇自引论文里，只有 Shadow-Loom 的约束层与 CoALA 的两层被完整实现。** 这不必然是问题（"不做"也是选择），但**文档里写着做了、实际没做的那几项，应当在本版处理掉（接通或改写文档）**。

### 2.4 一个更根本的论文级观察

两篇论文都在回答"长期记忆怎么组织"，而 taodb 的回答是"**不组织，交给 LLM**"。这个赌注是**成立的**——因为：

- GraphMemix 用 2 个 VLM + 4 小时证明结构化输入有用 → 说明**形式**是主要变量，而"形式"可以在索引层零成本获得；
- Recuris 用 +23.9 vs +2.0 证明接口/状态比库存重要 → 说明 taodb 该把力气花在**接口可靠性**上。

**但这两个赌注各自有一个必须成立的前提**：

| taodb 的回答 | 前提 | 实测 |
|---|---|---|
| "不排序，按时间+容器 bound 住" | **返回必须有序** | ✗ A2 破坏 |
| "索引优先，不扩库存" | **索引必须真的被用上** | ✗ A5/A6/C2 三处空转 |

**→ v1.2.0 的本质，是去补上这两个前提。**

---

## 三、具体改进建议

每条格式：问题 → 方案 → 改动面 → 风险 → 验收。

### R1（A1）读路径补上容器规范化与扩展 ★★★

**问题**：写路径会把 `物件:筑` 规范化成 `物件:筑弦`（`mcp.rs:219`），读路径原样精确匹配（`recall.rs:209`）。同一个用户，**写进去能自动纠正，读出来查不到**。

**方案**：新增 `Store::resolve_containers(&[String]) -> Vec<String>`，语义是"把每个查询容器扩展为**所有 fuzzy 命中的既有容器**"（不是只取第一个）；在 `taodb_recall` / `recall_constraints` 的入口统一调用。

- `物件:筑` → `[物件:筑, 物件:筑弦, 物件:筑/细弦, 物件:筑/粗弦, 物件:那把筑, ...]`
- 复用现有前缀匹配逻辑，**纯字符串操作，零判断**
- `fuzzy_match_container`（写路径的"归一为单数"）保持不变

**改动面**：`store.rs` +1 方法（~30 行）、`mcp.rs` 2 处调用、`recall.rs` 无需改（它只做集合成员判断）。

**风险**：低。可能召回变多（去重逻辑已有）。可加 `resolve: bool = true` 开关。

**验收**：`containers=["物件:筑"]` 在真实语料上返回 ≥20 条；且不引入原结果集中不存在的记忆。

---

### R2（C2）结构化容器前缀自动投影 ★★★

**问题**：引擎有两套并行的感官/身体机制，互不相通。这是**引擎的 API 面缺陷**，不是用户操作问题。

**方案**：在 `memorize` 写入时做**纯字符串投影**：

| 容器前缀 | 投影到 |
|---|---|
| `感官:<词>` | `Memory.senses[]` + `sense_index` 表 |
| `身体标记:<词>` | `Memory.bodies[].sensations[]` |

理由：**容器名本身就是 LLM 在写入时做出的显式语义声明**，投影是"把已有声明复制到另一个索引"，不是引擎在做理解。与 `DESIGN.md` 的"LLM 在 memorize 时自己提供感官锚点"完全一致。

**改动面**：`mcp.rs` memorize 分支 +40 行；`store.rs` 无需改（`put` 已写 sense_index）。

**风险**：低。需保留显式 `senses` 参数（显式优先于投影）。要加"前缀白名单"，避免误投影（只有 `感官:` / `身体标记:` 两个前缀）。

**验收**：写入含 `感官:凉` 容器的记忆后，`recall_sensory(["凉"])` 立即返回它；`人`维度 `has_body/emotion` 命中数从 0 变正。

> **补充**：R2 与 R1 应当成对交付。R2 让**新写**的记忆双通道通；R1 让**已有**记忆能被容器查到。二者合起来，真实库的 163 个感官容器立刻可用。

---

### R3（A2）返回确定性时间序 ★★★

**问题**：`recall.rs:474-475` 从 `HashSet` 重建 window。

**方案**：
1. 重建时按 `(time.absolute_ns, id)` 排序（3 行改动）
2. `space_scope` 同样改为有序（`recall.rs:513, 537-542`）
3. 新增 MCP 参数 `order: "chronological"（默认）| "recent_first"` —— **排序键由调用者选，不是 taodb 打分**

**改动面**：`recall.rs` ~10 行、`mcp.rs` schema +1 字段。

**风险**：低，但**会改变现有输出顺序**，属行为变更。需按"先补回归锁再改"的纪律执行。

**验收**：同容器 6 条 → 严格时间序；**跨进程跑 3 次结果一致**；`order=recent_first` 反序。

> **注意**：真实项目已有补偿约定——记忆文本以"第N回"开头。这个约定有效，**修好顺序之后应保留**，作为冗余保险。

---

### R4（B1）衰减强度加兜底，不再静默归零 ★★★

**问题**：`intensity` 的唯一来源是 `emotion[].intensity`。为空则 `pe = 0`，且**零告警**——用户完全察觉不到（pe 看起来等于自己设的 floor，很正常）。

**方案**：
1. `model.rs:145` 改为 `intensity = max(emotion.max_intensity, DECAY_BASE_DEFAULT)`，`DECAY_BASE_DEFAULT = 0.5`（未声明情绪的普通记忆既不特别强也不特别弱）
2. `memorize` 在未传 `emotional_mark` 时返回 `warnings: ["未设 emotional_mark，衰减将使用默认强度 0.5"]`
3. 保留 `energy_floor` 永远优先（floor 是 LLM 的显式声明，优先级高于兜底）

**改动面**：`model.rs` 2 行、`recall.rs` 无、`mcp.rs` 1 处 warning。

**风险**：中——**改变已有数据的 energy 语义**。需 migration 说明：老数据在下次 `taodb_decay` 后 pe 会从 0 跳到 0.5×decay。建议加 `TAODB_DECAY_LEGACY=1` 环境变量保留旧行为一个版本。

**验收**：无 `emotion` 的记忆 `pe ≠ 0`；`energy_floor=0.3` 仍被保护；锚点正确时 `pe ≈ 0.5`。

---

### R5（B2）时间来源显式化，锚点只认叙事时间 ★★★

**问题**：`derive_narrative_anchor` 取全库 `max(absolute_ns)`，任何墙钟时间的记忆都会把锚点拉到未来。

**方案**（最小改动，复用已有字段）：`TimeStamp` 已有 `precision: String` 字段（当前被零散赋值为 `"秒"`/`"second"`/`"回"`/`"年"`），把它明确为**时间来源标记**：

| 值 | 含义 | 赋值处 |
|---|---|---|
| `"narrative"` | 由 `第N回` 容器推导，或显式传 `time_ns` | `mcp.rs` memorize 推导分支 |
| `"wallclock"` | 未提供叙事时间，落墙上时钟 | `mcp.rs` 兜底分支、`mcp.rs:468` supersede |
| `"context"` | 召回时构造的查询时间戳 | `mcp.rs:341` |

然后：
1. `derive_narrative_anchor` **只考虑 `precision == "narrative"` 的记忆**；若一条都没有，返回 `None` 并让调用方显式报错（而不是静默 fallback 到墙钟）
2. `taodb_supersede` 继承原记忆的 `time.absolute_ns` 与 `precision`（不再 `Utc::now()`）
3. 无匹配时的 fallback 目标改为"最近一次**叙事**记忆"，并写进 `recall_paths` 供 LLM 看见

**改动面**：`mcp.rs` 3 处 + `recall.rs` 锚点函数。~40 行。

**风险**：低-中。行为变更点：无叙事记忆的库，锚点行为从"静默取墙钟"变为"显式报错"——**这是期望的**，因为它把静默错误变成了可见错误。

**验收**：含墙钟记忆的库，锚点不受其影响；supersede 后锚点不变；无叙事记忆时返回明确诊断而非静默结果。

---

### R6（A3 + C3）约束层不再静默截断，supersession 不入约束层 ★★

**方案**：
1. `recall_constraints` 返回 `{memories, total, truncated: bool}`；`truncated=true` 时 MCP 响应带 `warning`
2. `top_k` 默认 50 → **64**
3. supersession 记忆改用独立 `MemoryType::Supersession`（`energy_floor` 降到 0.3），**不参与 `recall_constraints`**
4. 失效关系升级为结构化：`Memory.supersedes: Option<Ulid>` 替代文本 `"[SUPERSEDED {id}]"`；召回时被 supersede 的记忆默认降权（确定性规则，不再"let the LLM judge"）

**改动面**：`model.rs` +1 枚举变体 +1 字段（`#[serde(default)]` 向后兼容）、`recall.rs` 约束过滤、`mcp.rs` supersede 分支。

**风险**：低。`supersedes` 用 `Option` + default，老数据可读。

**验收**：54 条约束时返回 54 条或显式 warning；supersession 不出现在约束层；被 supersede 的记忆在召回中降权。

---

### R7（C1）参数名统一 ★★

**方案**：MCP schema 同时接受 `narrative_span_days`（主）与 `within_days`（别名，deprecated）；修 `main.rs:79,84` 的 instructions 模板；docs 全面替换。
**改动面**：`mcp.rs` schema + 参数解析、`main.rs` 2 行、docs ~18 处。
**风险**：极低。
**验收**：模板与 schema 的参数字符串一致（加字符串断言测试）。

---

### R8（A4）叙事层召回接入 MCP ★★

**方案**：新增第 10 个 MCP 工具 `taodb_recall_narrative`（wrap 已实现的 `recall_narrative`），暴露 `persons/locations/objects/chapter_span/dimensions`。
**改动面**：`mcp.rs` +1 工具（~50 行，函数已存在）。
**风险**：极低。纯暴露。
**验收**：工具数 9 → 10；`persons` 交集过滤生效（已有 44 个测试覆盖底层逻辑）。

---

## 四、落地路线图

### 4.1 v1.2.0「接线版」——建议作为下一版本发布

**主题：让已有机制真的生效。零 API 变更，向后兼容（除 R3 顺序）。**

| 序号 | 项 | 对应缺陷 | 改动量 | 风险 | 阻塞 |
|---|---|---|---|---|---|
| 1 | 读路径容器规范化与扩展 | A1 | S | 低 | **是** |
| 2 | 结构化容器前缀自动投影 | C2 | S | 低 | **是** |
| 3 | 返回确定性时间序 + `order` | A2 | S | 低 | **是** |
| 4 | 衰减强度兜底 + 未设情绪告警 | B1 | S | 中 | **是** |
| 5 | 时间来源标记 + 锚点只认叙事时间 + supersede 继承时间 | B2 | M | 低-中 | **是** |
| 6 | 约束层不静默截断 + supersession 独立类型 + `supersedes` 字段 | A3/C3 | M | 低 | 否 |
| 7 | 参数名统一 | C1 | S | 极低 | 否 |
| 8 | 叙事层召回接入 MCP（第 10 个工具） | A4 | S | 极低 | 否 |

（S ≈ 半天内，M ≈ 1 天）

**为什么这 8 项必须同版发布**：第 4 项（衰减兜底）不配合第 5 项（锚点修正）只会产出被压制 25 倍的假值（§1.1 B3 实测）；第 2 项（新写记忆投影）不配合第 1 项（已有记忆可查）只能让新数据双通道通、老数据继续空转。

### 4.2 v1.3.0「契约版」——v1.2 发布并观察一个迭代后

**主题：让引擎的承诺与实现一致。**

- C4 死字段清零：`TopoRel` / `chapter_span` / `Query.body_state` / `emergent_associations` / `field_density` / `mem.potential` —— **要么接通，要么从 schema 与文档移除。不接受"留着不动"**
- A5 物维度接线（`memorize` 加 `who/to/with`）或文档把"五维"改回"四维"
- A6 syuzhet 接通（`chapter_span` 生效）或删除 `chapter_index` 并改写 `DESIGN.md`
- **按容器分组序列化**（GraphMemix 唯一可借鉴项）：返回按 `containers` 分组、组内时间序
- `taodb_stats` 增加自检：**结构化字段填充率**（senses/body/emotion 各占多少）+ **容器前缀长尾分布**（每个前缀下容器数与单例比例）—— 纯计数，零判断，让用户看得见自己哪些通道没在用
- D1/D2 文档修正：`DESIGN.md` 内部矛盾（事件分割）、自引 4 篇的实现审计结论写进文档

### 4.3 v2.0.0「契约升级」——需重新论证，非当前优先

- **`recall(as_of=...)` 显式锚点**：调用者声明"我在第几回"，取代 `max` 推导。这是 breaking change，但一次性消除整类锚点问题（R5 的启发式可退化为兼容层）
- **容器命名空间治理**：写入时校验/建议 canonical 容器（**只建议，不自动合并**——合并是判断）
- **（研究项）跨容器因果链**：需先用真实语料证明"容器 + 时间序"确实不够。**当前实测显示容器已经够用**（伏笔链一次取回 5 条），所以这一项**暂不建议启动**

### 4.4 明确不做（防止范围蔓延）

| 不做 | 理由 |
|---|---|
| embedding / 向量召回 | 违反 `AGENTS.md` 设计原则 |
| LLM verifier（节点验证器 / ECV）| 违反"不做语义理解"，且每 query 两次 LLM 调用 |
| 组合优化 / Kruskal / 子集枚举 | 违反"不做相关性排序"；且论文自认不保证全局最优 |
| 递归自我改进 / Meta-Agent | taodb 无评测集、无权改 harness |
| 任务状态机（pending/done/blocked）| 违反"不是智能体，不做任何决策" |
| 任何形式的输出 QC | `DESIGN.md` §五 已明确排除 |
| 图结构（显式边表）| 实测容器标签已足够支撑因果链；建图是过度设计 |

---

## 五、发布门禁（v1.2.0）

### 5.1 量化基线

| 门禁 | 基线 | v1.2 目标 |
|---|---|---|
| `cargo test` | **92 passed** | **≥116 passed**（新增 ≥24）|
| `cargo fmt --check` | clean | clean |
| `cargo clippy --all-features -- -D warnings` | clean | clean |
| 真实语料回归 | — | 7 项缺陷全部不复现 |

### 5.2 回归锁清单（每条修复一个锁）

| 修复 | 测试文件 | 用例 | 核心断言 |
|---|---|---|---|
| R1 容器扩展 | `tests/container_resolve.rs` | 6 | `物件:筑` 命中 `物件:筑弦`；不引入集合外记忆；无前缀不扩展；空库不 panic |
| R2 前缀投影 | `tests/prefix_projection.rs` | 6 | `感官:凉` → sense_index 可召回；`身体标记:X` → bodies 非空；显式 `senses` 优先；非白名单前缀不投影 |
| R3 顺序 | `tests/recall_order.rs` | 6 | 同容器 6 条严格时间序；**跨进程 3 次一致**；`order=recent_first`；同 time 按 ULID |
| R4 衰减兜底 | `tests/decay_base.rs` | 5 | 无 emotion 时 pe ≠ 0；floor 优先；锚点正确时 pe ≈ 0.5；legacy 环境变量保留旧行为 |
| R5 时间来源 | `tests/anchor_provenance.rs` | 6 | 墙钟记忆不参与锚点；supersede 继承时间；无叙事记忆时显式报错；`recall_paths` 含来源说明 |
| R6 约束层 | `tests/constraints_boundary.rs` | 5 | 54 条返回 54 或 warning；supersession 不在约束层；被 supersede 记忆降权；`supersedes` 字段往返 |
| R7 参数名 | `tests/e2e.rs`（扩充）| 3 | schema 与 instructions 模板参数字符串一致 |
| R8 叙事层 MCP | `tests/e2e.rs`（扩充）| 3 | 工具数 = 10；`taodb_recall_narrative` 可用 |
| **合计** | | **+40 → 132** | |

> 其中 R1–R5 是阻塞项（≥24 用例，含在 116 门禁内）；R6–R8 的 16 用例计入门禁余量。
> **纪律：R1–R6 涉及召回行为变更，必须先提交回归锁 PR，再提交实现 PR。**

### 5.3 真实语料验收（新增门禁）

以通鉴世界 584 条记忆为 fixture（导出为 `tests/fixtures/tjworld.ndjson`），断言：

1. `recall(containers=["物件:筑"])` → ≥20 条（当前 0）
2. `recall_sensory(["涩","凉","颤"])` → >0 条（当前 0）
3. 锚点对全部 52 个人物均落在其真实最晚章回 ±3 回内（当前 2 个人物漂移到 974/1001 回）
4. `recall_constraints` 返回 `truncated` 标志
5. 任一 recall 连跑 3 次顺序一致（当前 4 次 4 种）
6. 无 `emotion` 的记忆 `pe ≠ 0`（当前 ≡ floor）

**这 6 条不过，不发版。**

---

## 附 A：证据索引

| 结论 | 位置 |
|---|---|
| 写路径 fuzzy，读路径不 fuzzy | `mcp.rs:219`（唯一调用点）vs `mcp.rs:325` + `recall.rs:209` |
| HashSet 重建导致乱序 | `recall.rs:474-475`、`recall.rs:513, 537-542` |
| 锚点取 max | `recall.rs:565-594` |
| supersede 写墙钟 + 复制容器 + ef 0.7 | `mcp.rs:458, 459, 491-492` |
| "let the LLM judge" | `mcp.rs:505` |
| 衰减强度唯一来源 | `model.rs:127-132, 145` |
| 约束层 top_k 50 | `model.rs:198-205` |
| `precision` 字段现状 | `model.rs:63`；赋值见 `mcp.rs:341, 468`、`model.rs:325, 363`、`api/mod.rs:494` |
| 物维度依赖 `ev.with`（无写入路径）| `recall.rs:271-279`；`mcp.rs:108-119` |
| 叙事层仅 HTTP | `api/mod.rs:143, 395-412` |
| 参数漂移 | `main.rs:79, 84` vs `mcp.rs:96-103` |
| 死字段清单 | `model.rs:69, 76`（TopoRel）· `model.rs:234`（chapter_span）· `model.rs:258`（Query.body_state）· `model.rs:266-267`（field_density / emergent_associations）|

## 附 B：真实语料实测原始数据

| 项 | 数值 |
|---|---|
| 语料 | 通鉴世界 584 条（约束层 54 / 叙事层 530），章回 1–320 |
| `senses` / `body_state` / `emotional_mark` 填充率 | **0.0% / 0.0% / 0.0%** |
| 感官容器 / 身体标记容器 | 163 / 221（15 / 99 个不同值）|
| `recall_sensory(["涩","凉","颤","甜","紧"])` | **0 条** |
| 71 回忠实回放 · 顺序单调性 | **0 / 71** |
| 71 回忠实回放 · 上回覆盖 | 多为 3/3、4/4、5/5（**有效**）|
| A/B 实验（补齐字段前 → 后）| `recall_sensory` 0 → **5 条**；decay 后 `pe` 0.0000 → **0.0359**（应有 ~0.85）|
| 第321回真实创作 · 落盘保真度 | 按规范写摘要 0.7% → 照抄正文原句 **20.4%**（项目均值 34.5%）|
