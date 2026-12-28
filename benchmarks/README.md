# taodb 可复现基准（L2 组件级）

本目录保存由 `examples/bench_baseline.rs` 生成的基线结果：

- `baseline-<date>.md` —— 人类可读的 Markdown 表格（摘要 + 返回明细 + 失败项）
- `baseline-<date>.json` —— 完整结构化结果（所有查询的 gold/returned/指标/延迟/存储统计）

## 复现

在仓库根目录：

``@bash
scripts/bench_baseline.sh                 # release 构建，写 benchmarks/baseline-<date>.md/.json
scripts/bench_baseline.sh --debug         # release 编译慢时用 debug（数值仅作参考）
# 等价于：
cargo run --release --example bench_baseline -- --date 2026-12-28
``@

环境变量 `TAODB_BENCH_DATE=YYYY-MM-DD` 可指定日期；示例程序另支持
`--out-dir DIR`、`--iterations N`、`--stdout`（只打印 Markdown）、
`--stdout-json`（只打印 JSON）、`--help`。
示例会自行创建并清理临时数据目录，不读写仓库中的 taodb 数据；不访问网络、不调用 LLM/embedding。

## 语料（合成、确定性）

- **76 条记忆**（72 条基础 + 4 条 Supersession 记录）：
  - 中文 coding：认证模块（互斥锁→原子交换 / token rotation）、设计系统（导航栏 48px 等）；
  - 英文 coding：token rotation deadlock、atomic swap；
  - 中文创作：第152回 桑安歌 / 邯郸酒肆 / 鼓腔泛音 / 筑弦，另有第150–155回干扰章回；
  - 干扰项：其他模块、其他项目、会议、生活记录等；
  - **10 条显式** `MemoryType::Constraint`（其中 1 条被取代），以及 2 条高 `energy_floor` 叙事记忆
    （floor=0.70 / 0.90），用于验证 `energy_floor` 不再自动转约束；
  - 4 条 supersede 关系（2 条 coding、1 条约束、1 条创作旧稿），4 条感官锚点查询相关记忆。
- 时间戳全部为常量：编码/约束使用墙上时钟（`precision=wallclock`，2026-12），
  创作用于叙事时间（`precision=narrative`，第 N 回 = 基准 + (N-140)×7 天 + 回内偏移）。
- ULID 由确定性序号生成；无随机数。

## 指标与口径

| 项 | 说明 |
|---|---|
| 中文 / 英文 / 创作查询 | 按查询携带作用域 `containers` 提示并显式 `order=recent_first`，以作用域内最新决策/结论为 gold；报告 Recall@3 / Recall@5 / MRR / Coverage@k |
| control-order | 同一创作查询改用默认 `chronological`，展示时间序对 MRR / Recall@3 的影响（其 PASS 只表示 gold 在 top5 内） |
| 容器查询 | `场景:邯郸酒肆`，top_k=10，gold=该容器全部有效记忆（9 条），检查覆盖与无 superseded 泄漏 |
| 时间查询 | `第152回 ±2 叙事日`，top_k=10，gold=该章回全部有效记忆（7 条） |
| 叙事召回 | `recall_narrative_with_options`：人物=桑安歌、场景=邯郸酒肆、±30 叙事日；检查覆盖、无约束/无 superseded 泄漏 |
| 感官触发 | `recall_sensory_with_options`：`泛音`（4 条 gold）与 `涩`（2 条 gold） |
| 约束召回 | `recall_constraints_with_meta_opts`：默认 / `include_superseded=true` / `min_floor=0.85` / `top_k=3` 截断；验证显式 Constraint、非约束泄漏、total/truncated 元信息与 gold 覆盖 |
| supersede | 默认召回排除被取代目标与 supersession 记录；`include_superseded=true` 返回历史（认证容器 13→17 条、第152回容器 9→11 条） |
| forget | 删除带感官锚点的 `forget_target` 后：get_by_id 为空、容器召回与感官召回均不再返回、count 76→75、二次 forget=false |
| top_k 截断 | 设计系统容器查询 `top_k=3`：返回 3 条，而 `top_k=64` 时候选 49 条 |
| 确定性 | 清空召回加成后连续两次快照比较 15 项（全部查询 + 约束 + 叙事 + 感官），要求逐项一致 |
| 延迟 | 独立临时库（同一语料 + 延迟测试条目）：memorize/recall/constraints/sensory 迭代 N（默认 200）；forget/supersede 为 N/2；decay 为 N/10；报告 p50/p95/mean/min/max（µs；p50/p95 采用 `round((n-1)*p)` 最近秩近似） |
| 存储 | count、类型计数、高 floor 叙事计数、时间精度计数、distinct containers、taodb.redb 文件字节、`bincode_bytes_estimate`、`memory_bytes_estimate`、主要容器分布 |

## 当前基线（2026-12-28，release，macOS aarch64，taodb 2.1.0）

命令：`scripts/bench_baseline.sh --date 2026-12-28`（taodb 2.1.0，延迟迭代 200）。
本基线在 **schema 2（JSON envelope）** 存储上运行；71 条旧记录经 `Store::put` + 4 条 supersession 写入，语义与 v1.21 基线同口径。
该示例直接调用兼容召回内核（`recall_multidimensional_with_options` / `recall_constraints_with_meta_opts` /
`recall_sensory_with_options` / `recall_narrative_with_options`）与 `Store` 的 put/forget/supersede/decay；
v2 的 `brief` / 统一 `pipeline` / `hybrid` / 审计另有功能测试与 E2E（见下「v2.0 配置目录」），**不在本 L2 延迟表内**。

- 自动检查：**25/25 通过**；语料 76 条（Constraint 10 / Narrative 62 / Supersession 4）；redb 文件 557,056 bytes；
  `bincode_bytes_estimate` 29,944 bytes；`memory_bytes_estimate` 299,440 bytes。forget 后 75 条。
- 相关性查询（recent_first）：中文 3 条、英文 2 条全部 Recall@3=Recall@5=MRR=1.000；
  control-order（chronological）：Recall@3=0.000、Recall@5=1.000、MRR=0.250（时间序把 gold 排到第 4/5 位）。
- 容器/时间/叙事（时间序）：Coverage@k=1.000；因为输出按时间排序，Recall@3/@5 分别为
  0.333/0.556（容器 9 条）、0.429/0.714（时间 7 条）、0.429/0.714（叙事 7 条）。
- 约束：默认 9/9、include_superseded 10/10、min_floor=0.85 3/3、top_k=3 返回 3/9 且 `truncated=true`；无高 floor 叙事泄漏。
- 延迟 p50 / p95（µs，release，单次现场测量）：memorize 5087.5 / 11901.6；recall 568.2 / 683.7；
  constraints 92.0 / 95.0；sensory 15.2 / 15.4；forget 5322.5 / 10959.7；supersede 5459.1 / 18081.5；decay 4147.0 / 6159.6。
  （延迟为单机现场测量，随机器/负载/构建变化；以重新运行结果为准。v1.21 基线为红黑树格式的旧记录，
  与 v2 的 JSON envelope + CRC32 写入路径不同，**不要跨版本直接比较绝对延迟**。）
- 完整数据见 [baseline-2026-12-28.md](baseline-2026-12-28.md) / [baseline-2026-12-28.json](baseline-2026-12-28.json)。

## v2.0 / v2.1 配置目录（catalog）

本基准只覆盖 `bench_baseline.rs` 中的 L2 检索/写入/删除项目；v2 新增能力在对应入口下有独立的功能验证。
下表把「配置 → 入口 → 当前证据 → 复现」对齐，避免把未测项当成基准结论：

| 配置 / 能力 | 入口 | 当前基线覆盖 | 复现 / 证据 |
|---|---|---|---|
| schema 2 / JSON envelope | 新库默认 `format=2`、`codec=json-envelope-v2+crc32`；旧库首次打开迁移 | **是**（本基线全部查询在 schema 2 上） | `scripts/bench_baseline.sh --date 2026-12-28`；`cargo test --test schema_version` |
| 默认时间序 | 旧内核默认 `order=chronological` | **是**（control-order、容器/时间/叙事查询） | 同上 |
| 相关性显式 | `order=recent_first` / `rank=relevance` | 旧内核 `recent_first` **是**；`pipeline` `rank=relevance` 由集成测试覆盖 | `cargo test --test pipeline` |
| 约束分级 + 预算 brief | `taodb_brief` / `POST /v2/brief` / `compile_brief`（`token_budget=1200`、`always_budget=400`） | 否（无延迟数）；正确性由测试/E2E 覆盖 | `cargo test --test brief`；`cargo test --test schema_v2`；`deliverables/evidence/v2/mcp`、`http` |
| 统一 pipeline（token_budget / cursor / explain / hints / group_by / expand_links / as_of） | `taodb_recall` / `POST /v2/recall` / `pipeline::recall_v2` | 否（无延迟数）；正确性由 22 项 pipeline 测试 + MCP/HTTP E2E 覆盖 | `cargo test --test pipeline`；`deliverables/evidence/v2/mcp_v2_e2e.py`；`http_v2_e2e.py` |
| hybrid lane（hashed n-gram，非语义） | `TAODB_HYBRID=1` 或 `hybrid=true`（默认关闭） | 否（无延迟数）；默认关闭对基线零影响 | `cargo test --test pipeline`（off/on 对比与分数测试） |
| 遗忘阶梯 + 审计 / crypto_shred | `taodb_forget` / `taodb_maintain(op="audit"\|"verify_audit")` / `taodb audit --verify` | forget 延迟 **是**；审计/密码学由测试与 E2E 覆盖 | `cargo test --test audit --test crypto --test crypto_shred`；`cargo test --test cli_v2` |
| 迁移 / 备份 | `taodb migrate --dry-run`；v1 库首次打开自动备份 `.v1.bak` | 否（迁移 3 条记录的功能测试） | `cargo test --test schema_version`；`cargo test --test cli_v2` |
| daemon UDS | `taodb daemon` / `mcp --socket` | 否 | `cargo test --test daemon`（12）；`deliverables/evidence/v2` |
| Team/ACL + `/v2` HTTP | `serve`；`/v1/teams`、`/v1/projects/:id/share` | 否 | `cargo test --test http_contract --test team_acl`；`deliverables/evidence/v2.1/http/http-v2.json`（250 断言） |
| 商业版许可 + Team 门控 | `taodb license ...`；`GET /v1/license`；`TAODB_LICENSE`/`<data>/license.key` | 否（功能 E2E，无性能数字） | `cargo test --test license --test license_cli --test team_acl`；`deliverables/evidence/v2.1/license/license-e2e.json`（58 断言） |

**v2.0 证据索引**：测试/clippy/fmt 日志在 `deliverables/evidence/v2/checks/`；MCP 在 `deliverables/evidence/v2/mcp/`；
HTTP 在 `deliverables/evidence/v2/http/`；DSH 隔离复测在 `deliverables/evidence/v2/dsh/`；实施报告见
`deliverables/08-v2-implementation.md`。

## 诚实边界

- 这是 **L2 组件级合成基线**：不是语义 QA、不是 SOTA、不是 L3 端到端任务评测，不可与 LoCoMo / LongMemEval 等直接比较。
- taodb Core 不做语义理解；相关性查询的命中主要来自**容器/时间 + 轻量 CJK/ASCII 词法 overlap**，
  且模拟了 agent 给出作用域容器提示。查询构造成 gold 为最新证据，结果**不可外推**为任意自然语言问答能力。
- 默认输出顺序是 `chronological`；若调用方需要按相关性看，请使用 `recent_first` 或读取 `scoring_breakdown`（本基准的 MRR 按返回顺序计算）。
- **未覆盖**：纯文本改写且无容器/时间提示的语义检索。Core 不做语义理解，该设置下不保证命中；本基准没有把这类查询算作通过项。
- **v2 未覆盖的基准项**：预算 brief、统一 pipeline（token_budget/cursor/explain/hints/group_by/expand_links/as_of）、hybrid lane、审计链验证、daemon、Team/ACL/HTTP 的**延迟/吞吐**不在本 L2 基线中；它们只有功能测试与真实进程 E2E，没有性能数字。不要把本基线的 25/25 当成这些能力的性能结论。
- 本目录的基线数字只代表该固定语料与当前实现；upstream 若改变打分/排序/默认值，应重新生成并对比，而不是沿用旧数字。
