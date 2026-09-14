# Changelog

All notable changes to taodb will be documented in this file.

## [1.3.0] - 2026-09-14

**主题：消除写入侧的有损改写，补上衰减强度的来源，并把"写了也不生效"的字段通道修通。**

v1.2 在真实语料上实跑后暴露三处遗留：写路径仍会**语义改写**用户输入的容器标签；
衰减虽已启动，但 594 条记忆的强度**全部相同**；而更隐蔽的是第三处 ——
`emotional_mark` / `body_state` 这类手写 JSON 参数**结构上就写不对**，写了也被静默丢弃。
本版三处都修，均为纯字符串 / 反序列化层改动，零语义判断。

### Fixed

- **写路径容器规范化会语义改写（R9）**：`fuzzy_match_container` 取**字典序第一个**
  前缀族命中 —— 真实语料中 `物件:筑` 有 9 个同族命名，写 `物件:筑` 会被改写成
  `物件:两根弦的筑`（第 281 回的旧名），而第 322 回筑上十二弦已全断、是空筑。
  这不只是多余，而是**语义错误**。改为 `Store::normalize_container_for_write`：
  只有精确命中 / 仅大小写差异才规范化（真正的拼写纠错），前缀族命中**保留原容器**，
  并转为 `Store::sibling_containers` 提示，由调用方决定是否统一命名。
  读路径本就按前缀族扩展，召回不受影响。
- **显式字段通道静默失效（R11）**：`body_state` / `emotional_mark` / `potential_field` /
  `topology` 是**调用方手写的 JSON**，但这些结构的所有字段都是必填 ——
  而没人会写 `time_offset_ns` / `actions` / `scope` 这类内部字段。
  `serde_json::from_str` 失败后，调用点用 `if let Ok(..)` **静默跳过**，字段永远是空的。
  这解释了真实语料中 `emotional_mark` 0/594 的另一半原因：
  不只"没写"，也是**"写了也不生效"**。
  给 `TopoRel` / `SenseFrame` / `BodyState` / `EmotionalMark` / `PotentialField`
  的所有字段加 `#[serde(default)]`。**对 bincode 存储无影响**（位置编码，字段恒全），
  既有库直接打开。

### Added

- **情绪容器投影（R10）**：`情绪:<标签>` → `emotion` 字段。此前 `potential_energy`
  的强度唯一来源是显式 `emotion[].intensity`，而真实用法只写容器 →
  594 条记忆的衰减强度**全部相同**（机制在跑，但没有区分度）。
  情绪现走与 `感官:` / `身体标记:` 完全相同的投影路径，`taodb reindex` 可回填存量。
- `Store::normalize_container_for_write` / `Store::sibling_containers`
- `model::EMOTION_CONTAINER_PREFIX` / `model::PROJECTED_EMOTION_INTENSITY`
- `ProjectionStats.emotion`；`Store::backfill_structural_projection` 返回四元组

### Changed

- `taodb_memorize` 响应新增情绪投影提示；"未设强度"告警对 `情绪:` 容器同步生效
- `taodb reindex` 输出新增 emotion 填充统计
- `Store::fuzzy_match_container` **移除**（语义已拆分到上述两个方法）

### Upgrade notes

- `backfill_structural_projection` 返回值由三元组变**四元组**（破坏性，仅影响直接
  调用该 API 的代码；CLI 不受影响）
- 数据无需迁移：既有库直接打开

## [1.2.0] - 2026-09-14

**主题：让已有机制真的生效。** 本版不新增概念，只把引擎已经声明、但在真实语料上
没有真正运行的机制接上。全部改动向后兼容 —— 既有 v1.1 数据库可直接打开，无需迁移。

依据：真实语料实测（589 条记忆 / 320 回）+ 第321回真实创作实跑 + 两篇论文研读。
详见 `NEXT_RELEASE_REPORT.md`。

### Fixed

- **读路径容器规范化缺失（A1）**：`fuzzy_match_container` 只在**写**路径被调用，
  读路径原样精确匹配 —— 写 `物件:筑` 会被规范化成 `物件:筑弦`，读 `物件:筑` 返回 0 条。
  新增 `Store::resolve_containers` / `Store::matching_containers`，读路径把查询容器扩展为
  所有同族容器的并集。真实语料实测：`物件:筑` 由 0 条 → 58 条命中。
- **返回顺序非确定（A2）**：window 在 boost 之后由 `HashSet` 重建，顺序随进程随机种子变化
  （实测同库同查询跑 4 次得 4 种顺序）。改为按 `(time_ns, ulid)` 排序，`space_scope` 同样有序。
- **衰减强度单点故障（B1）**：`potential_energy` 的强度来源只有 `emotion[].intensity`，
  为空则公式恒等于 0，且零告警 —— 记忆衰减静默失效（真实语料 589 条全部 pe ≡ ef）。
  新增 `DECAY_BASE_DEFAULT = 0.5` 兜底与 `decay_intensity()`；`TAODB_DECAY_LEGACY=1` 可回退旧行为。
- **叙事锚点被墙上时钟污染（B2）**：锚点取全库 `max(absolute_ns)`，`taodb_supersede` 写
  `Utc::now()` 并复制原容器 → 该容器锚点被拉到未来（实测 `人物:刺昂小兵` 锚点=第 1001 回，
  实际最晚 317 回）。新增 `Memory::anchors_narrative_time()` 与 `AnchorSource`，
  锚点只认叙事来源记忆并回显来源。
- **supersede 的失效语义落空（C3）**：失效关系只写成文本 `[SUPERSEDED id]`，召回处理是
  "let the LLM judge"；且 `energy_floor=0.7` 使其进入约束层，与真实世界规则争抢名额。
  新增 `MemoryType::Supersession` 与独立失效索引表，被取代的记忆在召回中确定性降权
  （`SUPERSEDED_DISCOUNT`）并在 `why` 字段说明。
- **约束层静默截断（A3）**：`top_k` 默认 50，真实语料 54 条约束被静默丢 4 条。
  默认提到 64，并新增 `recall_constraints_with_meta` 返回 `total` / `truncated`。
- **参数名漂移（C1）**：`taodb init` 生成的 instructions 模板与多处文档教 agent 用
  `within_days`，但 MCP schema 只有 `narrative_span_days` → 参数被静默忽略，
  落到默认 3650 天。schema 现接受 `within_days` 作为别名，模板与文档改用规范名。

### Added

- **结构化容器前缀投影（C2）**：引擎原有两套并行的感官/身体机制（`感官:` 容器走 `地` 维度；
  `senses` 字段走 `sense_index`），二者互不相通 —— 真实语料 163 个感官容器、221 个身体标记
  容器，而 `recall_sensory` 恒返回 0、`人` 维度恒 0 命中。写入时把 `感官:<词>` 投影为 `senses`、
  `身体标记:<词>` 投影为 `body_state.sensations`（纯字符串复制，零语义判断；显式字段优先）。
- **`taodb_recall_narrative` MCP 工具（A4）**：叙事时空层此前只在 HTTP 暴露。
  工具数 9 → 10，暴露 `persons` / `locations` / `objects` 结构化过滤。
- **`taodb reindex` CLI**：对存量记忆回填结构化容器前缀并重建感官索引（幂等）。
  真实语料实测：165 条 senses 投影 + 224 条 body 投影 → `recall_sensory` 由 0 → 17 条。
- **`taodb decay` CLI**：衰减此前只能经 MCP/HTTP 触发。真实语料实测：408/408 条
  `ef=0.0` 记忆由 pe=0 → 非零。
- **`taodb_recall` 新增 `order` 参数**：`chronological`（默认，顺序即因果）/ `recent_first`。
- **`taodb_stats` 新增结构化字段填充率与墙钟时间计数**：让"某些通道没在用"可见。
- `examples/verify_corpus.rs`：对任意库运行 7 条 v1.2 验收断言的发布门禁工具（退出码 0/1）。
- `examples/dump_memories.rs`：库内容 NDJSON 导出，用于语料审计。

### Changed

- `ConstraintRecallRequest::default().top_k`: 50 → 64
- `taodb_recall` 响应新增 `anchor_source` / `order` / `days` / `superseded_by`
- `taodb_memorize` 响应新增 `time_precision` / `senses_count` / `body_sensations`，
  并在未设 `emotional_mark` 时给出衰减提示
- 叙事层召回与感官召回均排除 supersession 记录（它继承原容器，否则污染每条相关召回）

### Upgrade notes

- **无需迁移**：`Memory` 结构未变（失效关系存在独立 redb 表，老库打开时自动创建）。
- 建议升级后依次执行 `taodb reindex --data <dir>` 与 `taodb decay --data <dir>`，
  然后用 `examples/verify_corpus` 确认 7 项断言通过。
- `TAODB_DECAY_LEGACY=1` 可保留 v1.1 的衰减行为一个版本周期。

## [1.1.0] - 2026-07-28

### Added
- `taodb_supersede` MCP tool — explicit invalidation via permanent supersession event (ADD-only, original memory preserved as history)
- HTTP `POST /v1/memories/:memory_id/supersede` endpoint for parity
- README repositioned as **"sidecar memory backend for LLM agents"** with K8s sidecar analogy (Istio-for-memory framing)
- 4 new unit tests in `tests/supersede.rs` covering: original preservation, permanence under decay, container sharing for recall, and not-found handling

### Changed
- README: added `taodb_supersede` row to MCP tools table, with semantic distinction from `taodb_forget` (forget = hard delete, supersede = mark invalidated)
- README: 顶部和中文摘要都加了 sidecar 定位（一句话 Istio 类比）

## [1.0.0] - 2026-07-03

### Added
- Initial public release — built for AI Creators
- MCP server with 8 tools (`taodb_memorize`, `taodb_recall`, `taodb_recent`, `taodb_forget`, `taodb_stats`, `taodb_decay`)
- HTTP REST API (`/v1/memories`, `/v1/recall`, `/v1/recent`, `/v1/decay`, `/v1/stats`, `/v1/users`, `/v1/projects`)
- Three-layer memory architecture: Constraint (permanent rules) / Narrative (decaying events) / Sensory (cross-domain triggers)
- Multi-tenant user/project isolation
- CRC32 data integrity verification
- Temporal-spatial indexing via redb B-tree
- Reconsolidation boost on recall (+0.05 energy)
- Energy floor mechanism for permanent memories (0.0 transient → 0.7 permanent)
- Dual protocol support (MCP + HTTP)
- Cryptographic token generation (rand + OS CSPRNG)
- Sensory indexing (Proust involuntary memory — cross-container, cross-timeline recall by texture/mood/pattern)
- `taodb_recall_constraints` and `taodb_recall_sensory` tools
- Multi-dimensional recall (道/天/地/人/物) with weighted scoring
- English and Chinese documentation
