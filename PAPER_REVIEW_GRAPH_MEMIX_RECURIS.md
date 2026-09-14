# taodb 定位复核 · 论文借鉴结论修正

> 复核对象：taodb v1.1.0（commit `e07cecf`），基线 `cargo test` = **92 passed**
> 相关论文：
> 1. GraphMemix: Query-Aware Evidence Forests for Long-Term Multimodal Agent Memory — 北大王选研究所 & MemoraX AI，arXiv:2608.26983
> 2. Recursive Experiential–Working Memory Evolution for Long-Horizon Agent Harnesses (Recuris) — NUS / Princeton / Stanford / Oxford，arXiv:2608.24876
>
> 本文取代初版分析的判断部分。初版把 taodb 当作"通用 agent 记忆系统"来对标论文，方向错了；taodb 的定位是**索引层**，它明确拒绝排序与判断。以下逐条修正。

---

## 零、修正说明

| 初版结论 | 修正后 | 依据 |
|---|---|---|
| A1 把 5 类共现关系"升格为显式边" | **推翻 4/5**。容器、时间、物件、感官**四条已经是索引**，缺的不是"边"而是"输出的顺序与分组"。只有 supersede 那条真正埋在文本里 | `docs/why-not-vector-db.md:96-124`（索引定义）；实测顺序随机（§2.2）|
| A2 接入折扣 / 森林组合优化 | **推翻**。直接违反"不做相关性排序"。taodb 对"预算"的答案本来就是"按时间+容器 bound 住，LLM 判断" | `docs/zh/index.md`："不做 BM25，不做相关性排序，不理解你的内容"；`docs/why-not-vector-db.md:197` |
| B1 写入时声明边类型（new_fact/clarification） | **推翻**。边类型是**解释**，会让 taodb 变成"第二真相源"。LLM 读回原文时自己就能判断这是澄清 | `docs/why-not-vector-db.md:147`："A storage layer that 'understands' would be a second source of truth" |
| B2 状态层（status / evidence 门控 / recall_open_goals） | **推翻**。判"是否完成"需要 checker 查工具回执，那是 harness 的职责。agent 想记"X 未完成"，直接 memorize 一条即可，零改动 | `docs/zh/index.md`："TaoDB **不是**智能体。不做任何决策"；论文 §C_k 定义 |
| B3 provenance | **降级为可选**。收益边际，不解决 taodb 独有的问题 | — |
| A3 supersede 结构化 + 移出约束层 | **保留并强化**。这是纯索引层职责，不需要任何判断 | `mcp.rs:457, 480, 491-492, 505` |
| A4 参数名漂移 | **保留** | `main.rs:79,84` vs `mcp.rs:96-103` |
| — | **新增 C1（第一优先）：恢复确定性时间序** | 实测：6 次运行 6 种顺序（§2.2）|
| — | **新增 C2：按容器分组序列化** | 这是 GraphMemix 唯一可借鉴的一环（§3.1）|
| — | **新增 C3：物维度接线，或降级文档声明** | `events[].who/to/with` 在 MCP 无写入路径（§2.3）|

---

## 一、taodb 的定位（文档原文）

### 1.1 三条硬边界

`src/lib.rs:1-3` 把边界写在 crate doc 里：

```rust
//! taodb — LLM's Hippocampus
//! Store raw memories. Retrieve by time and space. No semantic understanding.
```

| 边界 | 原文 | 出处 |
|---|---|---|
| 不做语义理解 | "TaoDB **不是**搜索引擎。不做 BM25，不做相关性排序，不理解你的内容。理解是 LLM 的事。" | `docs/zh/index.md` |
| 不做决策 | "TaoDB **不是**智能体。不做任何决策。不自动提取、不自动摘要、不自动触发。你的 agent 驱动整个循环。TaoDB 是记忆，不是大脑。" | `docs/zh/index.md` |
| 不做 embedding | "No external API dependencies. Embedding models require API keys, costs, and network... making it depend on a remote service is a category error." | `docs/why-not-vector-db.md:149` |
| 0 LLM in the loop | "keeping taodb's **'0 LLM in the loop'** philosophy intact" | v1.1.0 commit message |
| LLM 判断相关性 | "taoDB never reads the text. It filters by time, container, and energy. The LLM reads the returned slice and decides what's relevant." | `docs/why-not-vector-db.md:124` |
| 存储层不解释 | "taoDB returns raw memories, not interpretations... A storage layer that 'understands' would be a **second source of truth**" | `docs/why-not-vector-db.md:147` |

### 1.2 只做三件事

> TaoDB 只做三件事：**按感官索引存储、按感官触发召回、约束层与叙事层分离。**
> —— `DESIGN.md:13`

> TaoDB 做三件事：**时间索引 / 空间索引 / 能量模型**（衰减）
> —— `docs/zh/index.md`

> 只做 LLM 做不到的事：**持久化存储 + 时空索引 + 记忆衰减**。
> —— `AGENTS.md`

### 1.3 记忆的单位是 event，不是 content

> Vector search assumes the **content itself is the unit of memory**. In agent memory, the unit is an **event** — _something that happened at a time, in a place, with a consequence_.
> —— `docs/why-not-vector-db.md:84`

### 1.4 taodb 自述的痛点——**因果链**

这是全文最要紧的一段，因为它定义了 taodb 承诺要交付的价值：

> **3. Causality gets lost.** A sequence of events — _we tried X → it failed because Y → we switched to Z_ — is a **chain**, not a set of similar items. Vector search returns the Z item, the X item, and the Y item as separate, equally-weighted, **possibly out-of-order** hits. **The agent has to reconstruct the chain blind.**
> —— `docs/why-not-vector-db.md:90`

taodb 对因果链的答案是：**容器 + 时间序**。同一条链上的记忆共享 `containers`，并带递增的 `time_ns`；一次容器范围内的召回把它们一起取回，**顺序即因果**。这是对的，也是 taodb 唯一站得住的设计。

**但这个答案有一个前提：返回必须有序。** 见 §2.2。

---

## 二、实证：实现偏离了定位

### 2.1 做了它声明不做的两件事

| # | 偏离 | 证据 |
|---|---|---|
| 1 | **做了相关性排序** | `recall.rs:326-410`：五维加权打分 → `sort_by(score desc)` → `take(top_k)`；MCP 响应含 `score` 与完整 `scoring_breakdown`（`mcp.rs:399-415`）|
| 2 | **做了词法匹配（类 BM25）** | `w_text = 0.5`（`recall.rs:316`）+ `token_overlap / query_tokens.len()`（`recall.rs:356-369`），query 按空白/标点切分、只留 ≥2 字符 token（`recall.rs:319-324`）|

文档明说"不做相关性排序""不做 BM25"，但实现既排了序也做了词法匹配。这不是"多做了功能"，而是**方向性偏离**——taodb 在往一个（做得很差的）搜索引擎的方向漂。

### 2.2 致命项：返回顺序是随机的

**成因**（`recall.rs:470-475`）：

```rust
// 重新巩固
let recalled_ids: Vec<String> = window.iter().map(|m| m.id.to_string()).collect();
store.boost_energy(&recalled_ids, RECONSOLIDATION_BOOST);

// 从 cache 重读 boosted values
let id_set: HashSet<String> = recalled_ids.into_iter().collect();
window = id_set.iter().filter_map(|id| store.get_cached(id)).collect();   // ← 顺序被洗掉
```

`window` 在返回前被从 `HashSet<String>` 重建。`std::collections::HashSet` 使用进程级随机种子（RandomState），**每个进程的迭代顺序都不同**。同一文件 `recall.rs:412` 的 `seed_ids: HashSet` 进入 `store.window_memories`（`store.rs:224, 242`）又洗一次。此外 `space_scope` 两处也是 `HashSet → collect`（`recall.rs:513, 537-542`），同样随机。

**实测**（探针：`examples/recall_order_probe.rs`，6 条同容器、时间递增 `CH1..CH6`，连续运行 6 次）：

```
run1  narrative : CH6(d6) > CH3(d3) > CH2(d2) > CH1(d1) > CH5(d5) > CH4(d4)
      mcp_recall: CH1(d1) > CH3(d3) > CH6(d6) > CH2(d2) > CH5(d5) > CH4(d4)
run2  narrative : CH5(d5) > CH4(d4) > CH2(d2) > CH1(d1) > CH6(d6) > CH3(d3)
      mcp_recall: CH1(d1) > CH3(d3) > CH2(d2) > CH4(d4) > CH5(d5) > CH6(d6)
run3  narrative : CH4(d4) > CH1(d1) > CH6(d6) > CH2(d2) > CH5(d5) > CH3(d3)
      mcp_recall: CH3(d3) > CH6(d6) > CH2(d2) > CH1(d1) > CH5(d5) > CH4(d4)
run4  narrative : CH4(d4) > CH2(d2) > CH3(d3) > CH6(d6) > CH5(d5) > CH1(d1)
      mcp_recall: CH5(d5) > CH3(d3) > CH1(d1) > CH2(d2) > CH4(d4) > CH6(d6)
run5  narrative : CH6(d6) > CH3(d3) > CH5(d5) > CH2(d2) > CH4(d4) > CH1(d1)
      mcp_recall: CH6(d6) > CH3(d3) > CH2(d2) > CH5(d5) > CH1(d1) > CH4(d4)
run6  narrative : CH6(d6) > CH5(d5) > CH4(d4) > CH1(d1) > CH3(d3) > CH2(d2)
      mcp_recall: CH5(d5) > CH2(d2) > CH1(d1) > CH3(d3) > CH6(d6) > CH4(d4)
```

复现：`cargo build --example recall_order_probe && for i in $(seq 6); do target/debug/examples/recall_order_probe; done`

**六次运行，六种顺序；两条路径同样随机；CH1→CH2→…→CH6 一次都没按序返回。**

后果：
- `docs/why-not-vector-db.md:90` 承诺的"因果链不需要盲着重建"，**在实现里不成立**——agent 拿到的正是那句 "possibly out-of-order hits"。
- 对写作者最直观：问"最近 5 回发生了什么"，拿回 5 条乱序的章回。
- **现有 92 个测试中，0 个断言返回顺序**（`grep -n "memories\[0\]\|windows(2)\|is_sorted" tests/*.rs` 无匹配）→ 该缺陷从未被测到。

一个反讽的细节：`scoring_breakdown` 来自 `scored`（**已按分数排序**，`recall.rs:409`），而 `memories` 是随机序。**调试信息比载荷更有序。**

### 2.3 索引没被用上：三处

| 索引 | 文档承诺 | 实现 | 证据 |
|---|---|---|---|
| **物**（物件链） | 五维之一（道/天/地/人/物）| `events[].who/to/with` 在 MCP **无写入路径** → 分支退化为容器匹配 | `mcp.rs:108-119` schema 无 `who/to/with`；`recall.rs:271-279` 的 `ev.with` 恒为 `None` |
| **syuzhet**（叙事呈现序）| "Dual time index"（`DESIGN.md:22,44-45`）| `chapter_index` 只写不读；`chapter_span` HTTP 收、传入、recall 不读 | `model.rs:25` 零引用；`api/mod.rs:408` → `recall.rs:50-125` |
| **失效指向** | "supersession event is what tells future recalls 'this was invalidated'"（`mcp.rs:128`）| 写成 `"[SUPERSEDED {id}]"` 字符串，**不可索引**；实际处理是 "let the LLM judge" | `mcp.rs:480, 505` |

叠加 §2.1 的"做了排序"：**taodb 用文档禁止的排序机制，换掉了文档承诺的顺序；同时文档承诺使用的三个索引里有两个是死的。**

---

## 三、论文重新定位

### 3.1 GraphMemix：不该抄它的判断层，该抄它的序列化层

**它的三层设施是什么性质：**

| 设施 | 性质 | 对 taodb |
|---|---|---|
| 多视图 embedding 召回（gme-Qwen2-VL，1536 维）| 语义理解 | ✗ 违反边界 |
| 节点验证器 + ECV 六角色（两次 listwise LLM 调用）| **判断** | ✗ 违反边界 |
| Kruskal + 1-Swap + 1,023 子集枚举 | **判断的优化** | ✗ 违反边界 |
| **按组件与树内顺序序列化，交给 Reader** | **索引层的整理** | **✓ 唯一可借鉴** |

论文原话：**"最后交给 Reader 的不再是一个松散的 Top-K 列表，而是经过结构化组织的证据树。系统按组件与树内顺序进行序列化，使回答模型更容易理解不同事实之间的补充关系。"**

这正是 taodb 缺的、且 taodb 有资格做的那一环——**它不需要任何判断，只需要把索引里已有的两个结构（容器、时间）在返回时保留下来**。

而 taodb 需要的比 GraphMemix 少得多：GraphMemix 要花两个 VLM + 4.02 小时生命周期（ATM 11,034 条记忆）去*发现*结构；taodb 的容器与时间序**已经在索引里**（`store.rs:17-18` 的 timeline 表按 `time_ns_BE + ULID` 排序），只在最后一步被 `HashSet` 洗掉了。

**结论：GraphMemix 对 taodb 的价值不是"方法"，而是"对照"——它证明了给 Reader 的"结构"决定答案质量，而 taodb 目前交出去的是随机序。**

### 3.2 Recuris：不该抄它的 WM，该抄它的"接口可靠性"结论

**它的机制为什么不属于 taodb：**

| 机制 | 归属 | 理由 |
|---|---|---|
| WM 状态（pending/done/blocked）| harness | 判"完成"需要 checker 查工具回执（§C_k）→ 是执行层逻辑，不是存储层 |
| 证据门控（无证据不算 done）| harness | **判断**，taodb 明确拒绝 |
| 组件级失败定位 + 补丁算子 ⊕| harness | 需要评测集与 dev/holdout split |
| 递归演化 loop | harness | 需 Meta-Agent，且论文自承"关键机制是域的性质而非架构的性质" |

**但它的三条实验结论对 taodb 是通用的：**

1. **WM only +23.9 vs EM only +2.0**（τ²-Retail）→ **接口/状态的边际价值远高于库存条数。** 对 taodb 的映射：召回接口的可靠性（参数名、顺序、失效语义）比"再加一维索引"重要得多。
2. **Model-controlled 低 18 分**（携带**字节相同的 10 个技能**，差异仅在调用控制）→ **"给了"不等于"给对了形式"。** taodb 已经把所有候选都给了 LLM，但给的是随机序 + 一个假分数（`w_text` 类 BM25，对中文按空白切分）。
3. **truth guard 从不重要**——"已执行的写入已经改变了环境，事后审计只能记录错误而无法撤销"→ **事后审计无用，前置整理有用。** taodb 不做判断，所以等价物不是"门控"，而是**返回前的结构整理**：那还没被消费。

---

## 四、修正后的核心判断

**不是"taodb 该不该借鉴这两篇"，而是 taodb 对它们所回答的两个问题的现有答案，前提都不成立。**

| 问题 | taodb 的答案 | 该答案的前提 | 实际 |
|---|---|---|---|
| 检索该怎么组织？ | "不做排序，按时间 + 容器 bound 住，LLM 判断" | **返回必须有序** | ✗ 实测随机（§2.2）|
| 记忆的瓶颈在哪？ | "不在条数，在时空索引" | **索引必须真的被用上** | ✗ 物维度不可达、syuzhet 半死、失效关系埋在文本（§2.3）|

taodb 的两个赌注（"不排序"和"索引优先"）本身是**可以成立的**——两篇论文都不构成反驳：GraphMemix 用 2 个 VLM + 4 小时证明结构化输入有用，恰好说明"组织方式"是主要变量；Recuris 用 +23.9 vs +2.0 证明"接口/状态"比"库存"重要。**但 taodb 现在是在"不排序"的名义下交出了乱序，在"索引优先"的名义下让三个索引空转。**

---

## 五、修正后的行动清单

| 优先级 | 项 | 内容 | 为什么 |
|---|---|---|---|
| **P0** | **C1 恢复确定性时间序** | `recall.rs:474-475` 不再用 `HashSet` 重建 window；排序键 `(time.absolute_ns, id)`；对外暴露 `order: "chronological"（默认）\| "recent_first"` 让调用者选——**排序键由调用者定，不是 taodb 打分** | 直接恢复 taodb 自述的核心价值；纯索引层，零判断，零依赖 |
| **P0** | **C1b 顺序回归锁** | 现有 92 个测试**无一断言顺序**。先补顺序断言（同容器 6 条 → 断言严格时间序、跨进程稳定）| 无锁不能改排序 |
| **P1** | **A3 失效关系结构化** | `Memory.supersedes: Option<Ulid>` 替代 `"[SUPERSEDED {id}]"` 文本；supersession 不再设 `energy_floor=0.7`（移出约束层，避免 >50 条时静默截断真实约束）| 修掉一个真实缺陷 + 让失效可被索引 |
| **P1** | **A4 接口参数对齐** | `main.rs:79,84` + docs 的 `within_days` 与 MCP schema 的 `narrative_span_days` 统一 | Recuris 的 misalignment 在这里真实命中 |
| **P2** | **C2 容器分组序列化** | 返回按 `containers` 分组、组内时间序（GraphMemix 唯一可借鉴的一环）| 零成本暴露已有结构 |
| **P2** | **C3 物维度接线或降级** | 要么给 `memorize` 加 `who/to/with` 让物维度可达，要么在文档把"五维"改回"四维" | 消除文档与实现的不一致 |
| ✗ | ~~A1 建图~~ / ~~A2 组合优化~~ / ~~B1 边类型~~ / ~~B2 状态层~~ | 推翻 | 违反 §1.1 的三条边界 |

---

## 六、验收基线

| 项 | 数值 |
|---|---|
| 当前测试（`cargo test`） | **92 passed**（lib 15 / deep_edge_cases 15 / e2e 6 / supersede 4 / v2_three_layer 44 / v5_four_layer 8；doc-tests 0）|
| 断言返回顺序的测试 | **0** |
| 断言跨进程顺序稳定的测试 | **0** |
| C1 完成后应达到 | 92 + 顺序断言（建议 ≥6：时间升序、recent_first、同 time 按 ULID、跨进程稳定、空窗口、单条）|
| C1 前置条件 | 92 个既有测试零回归 |

---

## 附 A：证据索引

| 结论 | 位置 |
|---|---|
| 定位：No semantic understanding | `src/lib.rs:1-3` |
| 定位：不做相关性排序 / BM25 / 决策 | `docs/zh/index.md`「TaoDB 不是什么」 |
| 定位：三件事（时间/空间/能量） | `docs/zh/index.md`；`AGENTS.md`；`DESIGN.md:13` |
| 单位是 event；因果链会丢；agent 盲着重建 | `docs/why-not-vector-db.md:84-92` |
| 存储层不做解释（第二真相源）| `docs/why-not-vector-db.md:147` |
| "taoDB never reads the text" | `docs/why-not-vector-db.md:124` |
| 五维加权打分 + sort + truncate | `recall.rs:326-410` |
| 词法匹配 `w_text` | `recall.rs:316, 319-324, 356-369` |
| **HashSet 重建导致乱序** | `recall.rs:474-475`；`recall.rs:412` → `store.rs:219-268` |
| `space_scope` 乱序 | `recall.rs:513, 537-542` |
| timeline 表本身是时间有序的 | `store.rs:17-18, 28-46` |
| 物维度依赖 `ev.with`（MCP 无法写入）| `recall.rs:271-279`；`mcp.rs:108-119` |
| `chapter_index` 只写不读 | `model.rs:25`；`mcp.rs:273-275` |
| `chapter_span` 端到端死参数 | `model.rs:234`；`api/mod.rs:408` |
| supersede 用文本存失效关系 | `mcp.rs:480` |
| supersession 进约束层 + 静默截断 | `mcp.rs:491-492`；`model.rs:348-350`；`recall.rs:19-32`；`model.rs:198-205` |
| "let the LLM judge" | `mcp.rs:505` |
| `within_days` vs `narrative_span_days` | `main.rs:79,84` vs `mcp.rs:96-103` |
| 定位：0 LLM in the loop | v1.1.0 commit message |

## 附 B：复现命令

```bash
cargo test                                                    # 92 passed
cargo build --example recall_order_probe
for i in $(seq 6); do target/debug/examples/recall_order_probe; done   # 顺序随机
grep -rn "memories\[0\]\|windows(2)\|is_sorted" tests/*.rs    # 无匹配 = 无序断言
```
