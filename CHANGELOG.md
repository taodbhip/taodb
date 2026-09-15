# Changelog

All notable changes to taodb will be documented in this file.

## [1.20.1] - 2026-09-15

**主题：修 Rust 1.98 新增 lint 导致的 CI 失败。**

### Fixed

- **`cargo clippy --all-features --all-targets -- -D warnings` 在 Rust 1.98 下失败。**
  CI 使用 `dtolnay/rust-toolchain@stable`（滚动到最新的 1.98.1），带来了 1.97/1.98 才加入的 lint：

  | 位置 | lint | 修法 |
  |---|---|---|
  | `tests/deep_edge_cases.rs` | `useless_borrows_in_formatting` | `assert!` 格式化参数里的 `&req.dimensions` 引用冗余 → 去掉 `&` |
  | `examples/io_error_probe.rs` | `manual_clear` | `bytes.truncate(0)` → `bytes.clear()` |

  **为什么本地没发现**：本地工具链停在 1.96.0，这两个 lint 尚未加入。
  本地 `cargo clippy` 全绿、CI 却红 ——
  **验证 CI 相关改动时，必须用与 CI 相同的工具链（`rustup run <version>`），不能只跑本机默认版本。**

### Note

- 本次修订**不改任何运行时行为**，只消除新版本 lint 报错。
- CI 失败自 2026-07-29 起即存在（同日 push main 的 CI 已是 failure），非本次引入。

## [1.20.0] - 2026-09-15

**主题：仓库结构整理 —— 明确「上架物资」边界；版本序列延续。**

本版本按「是否需要随仓库分发」重新划分项目目录，并据此调整仓库内容。
**归档区 `archive/` 整体不随仓库分发**（本地保留），因此下表的清单即
本版本之后仓库内可见的内容边界。

### Changed

- **新建本地归档区 `archive/`**，把与对外发布无关、但仍有保留价值的文件从项目根移入。
  归档为**移动而非删除**，全部文件仍在项目目录内可取用。`.gitignore` 新增 `/archive/`，
  归档区不进入版本控制。

  | 归档内容 | 说明 |
  |---|---|
  | `archive/build/` | 构建产物（`target/`），可随时 `cargo build` 重建 |
  | `archive/internal-reports/` | 内部报告：自查审计 · 发布决策 · 根因分析 · 早期测试报告 |
  | `archive/notes/` | 论文研读笔记 |
  | `archive/experiments/` | 个人实验工具（`web-ide/`） |
  | `archive/local-misc/` | 本机杂物（macOS `.DS_Store`） |

- **`docs/marketing/` 的展示素材与制作工具保持原位，不归档。** 它们或被 README 内联引用
  （`demo.gif` / `side-by-side.png`），或用于重建演示物料（`demo.mp4` / `demo-keyframe.png` /
  `render-demo.py` / `record-demo.sh` / `demo_agent.py`）。

- **`PRE_LAUNCH_REPORT.md` 保留在仓库根目录。** 它是 v1.0.0 的发布检查记录，
  属于已公开的发布凭证。

- **代码与测试中的文档引用改为不指向归档路径**（`src/store.rs` 1 处、`tests/` 6 处）。
  被引用的内部报告不在仓库内，注释改为说明性文字，避免产生指向仓库外的失效链接。

- **版本号 1.12.0 → 1.20.0**，`Cargo.lock` 同步。版本序列保持单调递增。

### Not Changed

- **`CHANGELOG.md` 中历史条目的内容保留原样** —— 那些条目记录的是当时的事实，
  改写历史条目会破坏变更记录的可信度。

- **`.workbuddy/` 未动** —— WorkBuddy 项目会话数据，已在 `.gitignore`。

- 源码逻辑、测试断言、对外接口一律未变（`cargo test --all-features --locked`：248 passed）。

## [1.12.0] - 2026-09-15

**主题：`dimensions` 未识别值不再静默 —— 消灭一处存在已久的静默失效。**

### Added

- **`RecallWindow.unknown_dimensions: Vec<String>`** —— 回报 `dimensions` 里未识别的值。
  此前传一个拼错的维度名（`["foo"]`）会让所有 `dim()` 判为假 → 零候选 → 空结果，
  调用方拿不到任何线索，只能看到 `memories: []`。现在：
  - 非空时 `recall_paths` 增加一行 `⚠ 未识别的维度: [...] —— 合法值 [...]`
  - MCP `taodb_recall` 响应新增 `unknown_dimensions` 字段，非空时追加 `warning`
  - 值排序去重，保证确定性

- **`model::RECALL_DIMENSIONS`（5 个合法值）与 `model::WEIGHTED_DIMENSIONS`（4 个有权重的值）**
  —— 把「召回维度」与「权重维度」分开。此前二者混在同一个 `dimensions` 参数里，
  且 schema 与能力说明都没有区分，导致一个反直觉的结果：
  **`dimensions=["物"]` 不会给物件记忆加权，反而让其余四个维度全部落到默认权重**
  （时间 3.0 → 1.0，实测 top-k 从"近期 6 条"变成"130 回前的老记忆挤掉近期记忆"）。

- **MCP 响应新增 `weighted_dimensions`** —— 调用方可直接知道哪些值真的影响打分。

- **`recall_paths` 在传「物」时给出提示** —— `提示: 「物」只参与候选展开，无独立打分分量`。

- **`tests/dimension_validation.rs`（8 项断言）** —— 回归锁，其中两项专门钉死事实，
  防止误判复发：
  - `dim05` — 「物」维**已实现**：`["物"] + ["物件:筑"]` 必须能展开出候选
  - `dim07` — 「物」维**无打分权重**：传 `["物"]` 时 `narrative_proximity` 应为默认 1.0，
    显式激活「天」时才是 3.0

### Changed

- **MCP `taodb_recall` 的工具描述与能力说明重写** —— `dimensions` 的两个角色分开表述：
  `WEIGHTED`（道/天/地/人）vs `RECALL-ONLY`（物）；并明确
  "**列出子集等于给其余维度降权，完全不传才是最强制配置**"。

### Not Changed

- **打分公式与权重数值一字未动**。本次只消除**静默**与**歧义**，
  **不改变任何既有召回的排序结果** —— 因此没有任何行为回归。

### Note

- 本次修订的触发点是一次定性错误：第325回实跑报告初版把「物」维判为"从未实现"，
  依据仅仅是"权重表里只有 4 个 `dim()` 调用"。实际上物维的 hits 生成完整存在
  （实测 63 hits），当时的 `recall_paths` 也已写明，只是没有被读取。
  **这条教训与 C2 同类：把"我没验证"写成"引擎没有"。** 特此在回归锁里把事实钉住。

## [1.11.1] - 2026-09-15

**主题：修 `Cargo.lock` 与 `Cargo.toml` 的根包版本不一致 —— v1.11.0 在 `--locked` 下无法构建。**

### Fixed

- **`Cargo.lock` 未同步根包版本**。v1.11.0 把 `Cargo.toml` 的 `version` 提到 1.11.0，
  但 lock 里仍是 1.10.0。**依赖图没变时 Cargo 不会主动重写 lock**，所以
  `cargo build` / `cargo test` 都能通过，只有 `--locked` 会暴露：

      error: cannot update the lock file /.../Cargo.lock because --locked was passed to prevent this

  已用 `cargo update --offline -p taodb` 同步（1.10.0 → 1.11.0）。

  **注意这是同一类问题第二次出现** —— v1.10.0 那次是 `rmcp` 依赖版本被脚本误改。
  两次都发生在"改版本号"这一步：**改完 `Cargo.toml` 必须验证 `--locked` 构建**。

### Changed

- `.github/workflows/ci.yml` 收紧为与本地门禁一致：

  | 命令 | 改动 | 理由 |
  |---|---|---|
  | `cargo test --all-features --locked` | **加 `--locked`** | lock / manifest 不一致会在 CI 立即失败，而不是留到 `--locked` 构建时才炸 |
  | `cargo clippy --all-features --all-targets --locked -- -D warnings` | 加 `--all-targets` | 原配置**覆盖不到 `tests/` 与 `examples/` 的 clippy 告警** |
  | `cargo fmt --all -- --check` | 明确 `--all` | 与本地一致 |

### 验收

- `cargo test --all-features --locked`：**240 passed**
- `cargo clippy --all-features --all-targets --locked -D warnings`：clean
- `cargo fmt --all -- --check`：clean
- 三条命令与 CI 完全一致，已本地逐个跑过

### 说明

CI 的 `--locked` 改动**要 push 后才生效**（当前 `main` 与全部 tag 仍在本地）。

## [1.11.0] - 2026-09-15

**主题：修正容量估算的口径 —— 从「低估 9 倍」到「偏差 7%」。**

### 背景：先测量，再决定做什么

上一版留下两项"待拍板"的架构改造（B-6 分页/驱逐 · E2 reindex 分批）。续做判定
不靠推理，先补测量（新增 `examples/scale_probe.rs`，**两段式**测量使 `maxrss`
只反映加载后的常驻内存）。完整数据见 `SELF_AUDIT_v1.3.md` §十六：

| 指标 | 604 条（真实语料） | 6000 条（10×，容器密度对齐真实） |
|---|---|---|
| maxrss | 12.1 MB | 46.9 MB |
| `recall` p50 | 92µs | 3520µs（**严格 10.0× 线性**） |
| 写入（每 1000 条平均单条） | 3899µs | 4427µs（**无 N² 恶化**） |

**判定：B-6 与 E2 都不值得做** —— 用户真实场景天花板约 1 万条（内存 ~73 MB、
召回 ~6 ms，无压力），且 `docs/*/faq.md` 已如实披露容量特性（实测比文档还乐观）。
分页/驱逐会推翻 `load_all` 全量载入，而 v1.7 那次 **3.7× 召回提速**正建立于此。
触发重评的门槛（单库 > 10 万条 / 一台机器几十个项目 / 定位变为多租户共享库）已写入报告。

### Fixed

- **`memory_bytes_estimate` 口径错误 —— 低估 12–23×。** v1.7 引入时它直接返回
  bincode 字节数：实测与真实常驻内存相差 **9.2×**（通鉴世界 604 条）。
  它进了 `taodb_stats` 后会被当作容量依据读 —— 按它外推 10 万条得到 ~88 MB，
  而实际 ~670 MB，**差 8 倍**。

  v1.11 起该字段返回**含结构开销的常驻估算**
  （`bincode × RESIDENT_OVERHEAD_FACTOR`，系数 10；标定依据与重新标定方法写在常量文档里）。
  磁盘字节口径移到新增的 `bincode_bytes_estimate`，两者可对照。

  实测吻合度（通鉴世界 604 条）：

  | 口径 | 值 | 与实测差 |
  |---|---|---|
  | 修正前 `memory_bytes_estimate` | **528 KB** | 低估 **9.2×** |
  | 修正后 `memory_bytes_estimate` | **5.16 MB** | **偏 7%** |
  | 实测净常驻（maxrss 12.1 MB − 基线 7.27 MB） | 4.83 MB | — |

### Added

- `Store::bincode_bytes_estimate()` —— 磁盘字节口径（即原 `memory_bytes_estimate` 的实现）
- `taodb_stats` 新增 `bincode_bytes_estimate`
- `tests/memory_estimate.rs`（7 条）：**核心一条锁"常驻必须显著大于磁盘字节"**
  —— v1.7–v1.10 的缺陷正是两者**相等**
- `examples/scale_probe.rs` —— 规模化行为探针（`write` 建库 / `measure` 测量）

### Changed

- `taodb_stats.memory_bytes_estimate` 的**值语义变化（约 10×）** ——
  客户端若有基于它的阈值判断需同步调整
- `docs/zh/faq.md` · `docs/en/faq.md`：容量说明改为实测口径，并明确
  **"存储层可到百万级，但内存是实际瓶颈"**（原表述容易被读成"百万条也没问题"）

### 验收

- `cargo test`：233 → **240 passed**
- `cargo fmt --check` / `cargo clippy --all-features --all-targets -D warnings`：clean
- 真实语料发布门禁：**7/7 PASS**（604 条）
- 离线构建：`cargo build --release --offline` 通过

### 仍待拍板

无 —— MCP-only 范围内 `SELF_AUDIT_v1.3.md` 的全部审计项已闭环或明确判定
（§十二 范围判定 · §十四 决策清单 · §十六 续做判定）。

## [1.10.0] - 2026-09-15

**主题：B-8 schema 版本化 —— 让「用错版本」不再静默。**

### 构建修复（本版必须前置解决）

**`rmcp` 依赖版本被发布脚本误伤，仓库一度无法构建。**

v1.8.0 / v1.9.0 两次发布用 Python 脚本把 `[package] version` 从 1.7.0 → 1.8.0 → 1.9.0，
脚本用的是**无差别字符串替换** —— 它同时命中了 `rmcp = { version = "…" }` 这一行。

| 版本 | 对 rmcp 的影响 | 后果 |
|---|---|---|
| v1.8.0 | 1.7.0 → 1.8.0 | crates.io 上存在（侥幸通过），但 `Cargo.lock` 被连带更新 |
| v1.9.0 | 1.8.0 → **1.9.0** | crates.io 上**不存在** → 任何人 clone 后 `cargo build` 失败 |

症状：`error: failed to select a version for the requirement \`rmcp = "^1.9.0"\``。
本版已改回 `1.8.0`（与 `Cargo.lock` 一致），并验证 `cargo build --release --offline` 可通过。
**后续版本号替换一律精确锚定 `[package]` 段。**

### B-8 · 为什么格式必须"主动声明"

前置实测（`examples/codec_probe.rs`，可复现）：

| 实测项 | 结果 |
|---|---|
| 枚举编码 | **u32 变体索引**（`Constraint=0`/`Narrative=1`/`Supersession=2`）；`#[serde(rename)]` 对 bincode **无效** |
| 尾部追加 8 字节 | **解析成功**（多余字节被静默忽略） |
| 尾部截断 8 字节 | 报错 `unexpected end of file` |
| 中间插入（20 个偏移扫描） | 19 报错 / **1 例静默通过** |
| **枚举中间插入变体** | 索引 1 从 `Narrative` 变成 `Injected`，**零报错** |

结论：**不能寄望于反序列化失败来发现版本不兼容。**

### 实现

- `model.rs`：`DATA_FORMAT_VERSION` / `CODEC_ID` / `ENUM_LAYOUT` + 纯函数 `enum_layout_is_compatible`
- `store.rs`：新增 `TABLE_META` 表；`open_inner` 在 **`load_all` 之前**校验；
  新增 `FormatInfo` 与 `Store::format_info()`
- `mcp.rs`：`taodb_stats` 新增 `format_info` / `supported_format`

meta 键：`format` / `codec` / `written_by` / `written_at` / `enum_layout`

校验规则（全部在 `load_all` 之前执行，失败即拒绝打开）：

| 情形 | 处置 |
|---|---|
| 无 `format` 键（v1.9 及更早写入的库） | 判为 legacy，**补写**声明，`origin = "inferred-legacy"` |
| `format` > 支持版本 | **拒绝** —— 库由更新版本的 taodb 写入 |
| `format` < 支持版本 | **拒绝** —— 需迁移（本版未实现迁移路径） |
| `codec` 不符 | **拒绝** —— 字节无法可靠解读 |
| `format` 值畸形 | **拒绝** —— 明确报"无法解析"，不当作缺失 |
| `codec` / `enum_layout` 缺失 | 放行（不阻断） |
| `enum_layout` 不符 | **拒绝** —— 点名错位的变体 |

**`enum_layout` 的判定规则是本版关键**：`recorded` 中每一对 `名=索引` 必须在 `current`
中存在且索引相同。于是：**末尾追加变体 → 放行**（老数据索引含义不变；v1.2 新增
`Supersession` 正是此类）；**中间插入 / 重排 / 删除 → 拒绝**（静默错位风险）。

### Added

- `FormatInfo` · `Store::format_info()` · `set_meta_for_test` / `read_meta_for_test` / `remove_meta_for_test`
- `tests/schema_version.rs`（13 条）
- `examples/codec_probe.rs`（bincode 行为探针）
- `examples/make_format_mismatch.rs`（演练拒绝路径：5 种 mode）

### 端到端实测（MCP）

| mode | exit | 行为 |
|---|---|---|
| `future-format`（999） | **1** | `拒绝打开：库的数据格式版本为 999，本程序只支持到 1。该库由更新版本的 taodb 写入…（<完整路径>）` |
| `older-format`（0） | **1** | `拒绝打开：…这需要迁移，而当前版本未实现迁移路径…` |
| `foreign-codec` | **1** | `拒绝打开：库的编码为 "bincode-9.9-varint"，本程序按 "bincode-1.3-fixint+crc32" 解释字节流…` |
| `enum-reordered` | **1** | `拒绝打开：枚举布局不兼容 —— 变体 \`Narrative\` 的索引已变：库内记录为 2，当前代码为 1…` |
| `enum-appended` | **0** | 正常打开（向后兼容，符合设计） |

exit=1 时 `initialize` 无响应 —— 是**优雅退出**，不是崩溃。

### 真库实测（通鉴世界 604 条）

| 轮次 | `origin` | `memory_count` | 其它 |
|---|---|---|---|
| 第 1 次（v1.9 写入的库） | `inferred-legacy` | **604** | 补写声明，零警告 |
| 第 2 次 | `recorded` | **604** | meta 未被改写（`written_by` 不变） |

`skipped_records=0` · `crc_mismatch_count=0` · `degraded_reason=null` · 发布门禁 **7/7 PASS**

### 边界（本机制防不住什么，诚实标注）

**无法保护"旧程序读新库"。** v1.9 及更早的程序不认识 `meta` 表，不会读格式声明。
因此发生**不兼容**的格式变更时，除了递增 `DATA_FORMAT_VERSION`，**还必须同时改表名
或库文件名** —— 旧程序找不到表/文件时会新建空的，至少不会误读已有数据。
本条已写入 `model.rs` 中 `DATA_FORMAT_VERSION` 的文档注释。

### 验收

- `cargo test`：220 → **233 passed**
- `cargo fmt --check` / `cargo clippy --all-features --all-targets -D warnings`：clean
- 真实语料发布门禁：**7/7 PASS**
- **离线可构建**（`cargo build --release --offline`）—— 修完 rmcp 后不再依赖网络

### 仍待拍板

B-6 分页/驱逐 · E2 `reindex` 分批提交

## [1.9.0] - 2026-09-14

**主题：B-3 / B-4 —— 让"静默全失"可见，让"进程崩溃"可处理。**

### B-3 · 截断/空文件的静默数据全失

**问题**：文件被截断为 0 后，redb 会把它**当作新库初始化** —— `open` 成功、
`loaded 0 memories`、`memory_count = 0`、**零告警**。与"这个项目还没有记忆"
完全无法区分。

**修法**（选项 C，零成本特判）：在 redb 初始化**之前**检查「文件存在且长度为 0」。
实测：全新库即使从未写入也有 **1 MB** 初始结构，因此 0 字节只可能是被截断/清空。

- `Store::degraded_reason()` + `taodb_stats.degraded_reason`
- `tests/degraded_startup.rs`（5 条）。**核心一条：全新库不得误报** ——
  误报会让真实告警失去意义。

### B-4 · redb panic 隔离

**前置评估**（`examples/panic_recovery_probe.rs`，60 次单页破坏）：

| 问题 | 结果 |
|---|---|
| redb 内部 panic 发生率 | **8~13%** |
| 拦截后健康库能否继续用 | **5/5 成功，0 失败** |
| 反复 panic 是否泄漏 fd | 否（9 → 9） |
| 重试同一个坏库 | 行为一致（内部状态未被污染） |

**实施**：

- `Store::open` 外层 `catch_unwind` → 崩溃转为可读的 `Err`
  （含**完整库文件路径** + redb 的原始 panic 信息）
- 隔离期间**临时静音 panic hook** —— 否则 stderr 会打出
  `thread 'main' panicked at ...`，让读日志的人以为 taodb 自己崩了
- **`Store` 的 `drop` 也必须隔离**：实测 80 次破坏中有 **2 次** panic 发生在
  drop 阶段（redb 的清理写回）。不拦会与外层 panic 叠加成 double panic →
  **直接 abort，进程无法恢复**。因此 `db` 改为 `Option<Database>` + 手动 `Drop`
- `tests/panic_isolation.rs`（3 条）。手法：破坏输入后直接调 `Store::open` ——
  **隔离失效的话测试自己就会 panic 失败**

**端到端**（同一个会触发 redb 崩溃的库）：

| | v1.8 及更早 | v1.9 |
|---|---|---|
| exit code | **101（panic 崩溃）** | **1（优雅退出）** |
| stderr | `thread 'main' panicked at buddy_allocator.rs:134` | `Error: 打开 taodb 数据库时存储层内部崩溃（已拦截，进程未退出）：<完整路径> / 详情：<redb 原始信息>` |

### 真库回归

604 条 · `skipped_records=0` · `crc_mismatch_count=0` · `degraded_reason=null` ·
真实语料门禁 **7/7 PASS** —— 两项改动对健康数据零影响。

### 验收

- `cargo test`：212 → **220 passed**
- fmt / clippy(`-D warnings`) clean
- 新增 `tests/degraded_startup.rs`(5) · `tests/panic_isolation.rs`(3) ·
  `examples/panic_recovery_probe.rs` · `examples/make_corrupt_db.rs`（新增 `panic` 模式）

### 明确边界（未做，非遗漏）

`catch_unwind` 只覆盖 **`Store::open` 与 `Store::drop`**。运行期的
`put` / `recall` / `decay` 等路径**未隔离** —— 实测未观察到那些路径 panic
（数据在内存 cache 中，写入走新页），但未做穷尽验证。

### 仍待拍板

B-6 分页/驱逐 · B-8 schema 版本化 · E2 reindex 分批提交

## [1.8.0] - 2026-09-14

**主题：B-1 / B-2 —— 损坏记录不再全库阻断，也不再静默返回。**

### 定案的策略

| 情形 | v1.7 及更早 | v1.8 |
|---|---|---|
| **CRC 校验不匹配** | 容忍返回（可能把损坏数据交给调用方） | **不返回**：`load_all` 跳过 · `get_by_id` 返回 `None` |
| **无法反序列化** | `?` 上抛 → **一条坏记录 = 全库打不开** | **跳过并计数**（库仍能打开） |
| 记录短于 4 字节 | 容忍 | 容忍（`Legacy` —— 不可能含校验尾，无法校验） |

依据：`SECURITY.md` §Design Notes 明文承诺
*"mismatches return a corruption error rather than silently returning bad data"*。
v1.8 是**兑现该承诺**，而不是引入新策略。

**为什么区分"短记录"与"校验不匹配"**：记录短于 4 字节时不可能容纳校验尾，
强行判为损坏会误杀 v1.0 之前的历史数据。只有"含校验尾且校验失败"才算损坏。
（已核实：`git log -S encode_with_crc` 显示 v1.0.0 起所有写入都带校验尾，
真库 604 条 `crc_mismatch_count = 0`，因此该分支对现有数据是纯理论路径。）

### Changed（行为变更）

- 新增 `crc::CrcStatus::{Verified, Legacy, Corrupted}` 与 `crc::decode_checked`
- `load_all`：`Corrupted` → 跳过 + 逐条 stderr 告警 + 汇总告警；
  反序列化失败 → 跳过（不再 `?` 上抛）。两种情况都写 `last_error`
- `get_by_id`：`Corrupted` → 返回 `None`（不再返回可能损坏的数据）
- `Store::forget` …（无变化）

### Added

- `Store::skipped_records()`
- `taodb_stats` 新增 `skipped_records`
- `#[doc(hidden)] Store::put_raw_record_for_test` / `raw_record_for_test` ——
  **唯一**能构造"CRC 不匹配 / 无法反序列化"落盘记录的手段
  （`put` 总会写入正确的校验尾，否则无法为这两条策略写回归锁）
- `tests/corruption_policy.rs`（7 条）
- `examples/make_corrupt_db.rs` —— 构造含损坏记录的库，用于端到端验证

### 端到端实测（同一个含 2 条损坏记录的库）

| | v1.7 及更早 | v1.8 |
|---|---|---|
| MCP 进程 | **exit=1** | exit=0 |
| 错误 | `Error: 第 1 条记录反序列化失败`（全库打不开） | — |
| stderr | — | 逐条 `跳过损坏记录（CRC32 校验失败）…` + 汇总告警 |
| `memory_count` | — | **3**（5 条中健康的 3 条） |
| `skipped_records` | — | **2** |
| `crc_mismatch_count` | — | **2** |

### 真库回归（严格策略不得影响健康数据）

| 指标 | 值 |
|---|---|
| `memory_count` | **604**（不变） |
| `skipped_records` | **0** |
| `crc_mismatch_count` | **0** |
| stderr 跳过告警 | 无 |
| 真实语料发布门禁 | **7/7 PASS** |

### 验收

- `cargo test`：205 → **212 passed**
- fmt / clippy(`-D warnings`) clean

### 仍待拍板

B-3 截断/空文件的状态哨兵 · B-4 redb panic 隔离 · B-6 分页/驱逐 · B-8 schema 版本化 ·
E2 reindex 分批提交

## [1.7.0] - 2026-09-14

**主题：B 类技术项 —— 用测量代替猜测，消除重复的全库扫描。**

范围判据不变（`SELF_AUDIT_v1.3.md` §十二）。B 类里**纯内部实现变更、对外语义不变**
的部分本轮执行；涉及**数据安全策略**的部分（CRC 严格模式、坏记录处置、状态哨兵、
panic 隔离、schema 版本化）**仍待拍板**，不动。

### Performance

- **D2 容器索引**：`matching_containers` 此前每次调用都遍历全库重建容器集合。
  写路径每个容器要调它 2 次（`normalize_container_for_write` + `sibling_containers`），
  一条 9 容器的记忆 = **18 次全库扫描**。改为增量维护
  `HashMap<container, refcount>`（`load_all` 一次性建立，`put`/`forget` 增量维护，
  覆盖写入先减旧引用）。
  实测（604 条库）：`resolve_containers` **141 -> 81µs**；
  写路径 9 容器探测 **2514 -> 1180µs（2.1x）**。
- **D1① `with_cache`**：新增零拷贝访问接口。recall 路径的 5 处从
  "`all()` 深拷贝全库再过滤"改为"读锁内过滤、只 clone 命中项"。
  实测：**recall 564 -> 152µs（3.7x）· p99 1696 -> 293µs（5.8x）**；
  **anchor 191 -> 11µs（17x）**。

### Added

- `Store::with_cache` / `Store::distinct_container_count` / `Store::memory_bytes_estimate`
- `taodb_stats` 新增 `memory_bytes_estimate`（E1 容量可见性）与 `distinct_container_count`
- `examples/bench_hot_paths.rs` —— 热路径基准工具（p50/p99/mean），
  使后续任何性能改动都能被量化，而非凭感觉声称"更快"
- 回归锁 `tests/container_index.rs`（6 条）。核心手法：
  **把索引结果与一个就地暴力扫描的参照实现逐项比对** ——
  增量索引最容易错在引用计数增删不同步（覆盖写入 / 删除 / 共享容器）。

### 经测量后判定不做（记录理由，不是遗漏）

- **D3 `get_cached` 的 O(N)**：实测 20 次线性查找仅 **9µs**（604 条库）——
  收益可忽略，改造索引不划算。
- **D4 `all()` 的其余调用点**：`taodb_stats` 与 `main.rs` 均为低频人工操作。
- **E2 `reindex` 分批提交**：低频维护操作 + 涉及事务边界与 v1.4 的锁顺序契约 →
  归入待拍板，不在"技术项"内擅自动。

### 验收

| 门禁 | 结果 |
|---|---|
| `cargo test` | 198 -> **205 passed** |
| fmt / clippy(`-D warnings`) | clean |
| 真实语料发布门禁 | **7/7 PASS**（604 条） |
| 真库观测 | 604 条 · `memory_bytes_estimate` 528 KB（下界）· **983 个 distinct 容器** · `crc_mismatch_count` 0 |

### 仍待拍板（B 类策略项）

B-1 CRC 失败是否拒绝返回 · B-2 坏记录"跳过 vs 拒绝启动" · B-3 截断/空文件的状态哨兵 ·
B-4 redb panic 隔离 · B-6 分页/驱逐 · B-8 schema 版本化

## [1.6.0] - 2026-09-14

**主题：按 taodb 自身定义框定范围后，执行 A 类零风险修订。**

范围判据（唯一依据，见 `SELF_AUDIT_v1.3.md` §十二）：
`src/lib.rs` 的职责声明 · `AGENTS.md` 的三件事 · **`SECURITY.md` Scope**
（*In scope: Memory data integrity (CRC32 verification, file tampering) ·
redb / storage-corruption bugs*）。

### Fixed

- **A-1 open 阶段错误不可定位**：`Store::open` / `load_all` 失败时只抛裸的
  `I/O error: invalid data` —— 无路径、无表名、无"失败在第几条"。
  现在每一步都带上下文：库文件路径 + 已成功加载条数 + 失败在第几条 +
  该条 record key / 字节数 / CRC 状态。对应 `SECURITY.md` 的
  *redb / storage-corruption bugs* 属 In scope。
- **A-2 召回锚点推导 O(N²) 空转**：`recall.rs` 的
  `filter_map(|m| candidates.iter().find(|x| x.id == m.id))` —— `m` 本来就是
  `candidates` 的元素，却又按 id 线性搜一遍（604 条库每次召回约 36 万次
  无意义比较）。删除后**行为完全一致**。
- **A-3 `main.rs` 冗余全库拷贝**：`taodb reindex` 连续两次 `store.all()`，
  每次都深拷贝整个库，合并为一次。
- **A-4 CRC32 校验静默**：`decode_tolerant` 丢弃校验结果，且 `crc.rs` 注释称
  "CRC 失败时…打印警告"（实现中并无警告）。`SECURITY.md` 明文承诺
  *"mismatches return a corruption error rather than silently returning bad data"*。
  新增 `crc::decode_with_status()` 返回校验状态；`Store` 累计失败计数并经
  `taodb_stats.crc_mismatch_count` 暴露；注释改为准确描述。
  **解码返回值保持完全不变**（老库无 CRC 尾仍可读，兼容性不受影响）。

### Added

- `Store::db_path()` / `Store::crc_mismatch_count()`
- `crc::decode_with_status(raw) -> (Vec<u8>, bool)`
- `taodb_stats` 新增 `crc_mismatch_count` / `db_path` 两个字段
- 回归锁：`tests/open_diagnostics.rs`(4) · `tests/anchor_equivalence.rs`(5) ·
  `tests/crc_visibility.rs`(7)

### 实测对比（A-1）

v1.5：

    Error: I/O error: invalid data

v1.6：

    Error: 打开 taodb 数据库失败：/path/users/x/projects/y/db/taodb.redb
      可能原因：文件已损坏、被其它 taodb 进程占用、或路径不可写。

    Caused by:
        I/O error: invalid data

### 验收

- `cargo test`：182 -> **198 passed**
- `cargo fmt --check` / `cargo clippy --all-features --all-targets -D warnings`：clean
- 真实语料发布门禁：**7/7 PASS**（通鉴世界 604 条）
- 真库完整性自检：`crc_mismatch_count = 0`（604 条全部通过 CRC32 校验）

### 未做（明确的范围边界，不是遗漏）

- **B 类**（在范围内，但涉及策略或接口变更，待拍板）：CRC 是否严格拒绝返回 ·
  坏记录"跳过 vs 拒绝启动" · 截断/空文件的状态哨兵 · redb panic 隔离 ·
  D1①/D2/D3 性能重构 · E1 容量策略 · E2 分批提交 · F1/F2 schema 版本化
- **C 类**（超出范围）：HTTP 相关的 B2 / B3 / C1 —— `SECURITY.md` 明列
  Out of scope，且接口未开放

## [1.5.0] - 2026-09-14

**主题：让"失败"与"没有数据"分开 —— 消除静默吞错。**

沿用 v1.3.0 自查自纠的编号（C2 / C3）。HTTP 接口未开放，仍不在范围内。

### Fixed

- **C3 写入路径吞错**：`Store::forget` 用 `let _ = txn.commit()` 吞掉提交错误 ——
  会在**磁盘未删**的情况下返回 `true`（"删掉了"），重启后记忆复活。
  签名由 `bool` 改为 `Result<bool>`：`Ok(true)` 删除成功 / `Ok(false)` 不存在 /
  `Err` 写入失败。同时 sense_index 与 supersession 的清理失败也改为传播，
  且 **cache 更新移到 commit 成功之后**（此前若 commit 失败会出现"磁盘没写、内存已删"）。
- **C2 只读路径吞错**：`get_by_id` / `time_range` / `window_memories` /
  `get_ids_by_senses` / `superseded_map` / `superseded_by` 共 8 处
  `Err(_) => return vec![]` —— **库损坏与"没有数据"长得一模一样**。
  现在失败时把原因记入 `Store::last_error()`。

### Added

- `Store::last_error()` / `Store::clear_last_error()`
- **`taodb_stats` 新增 `last_error` 字段** —— `null` 才表示"真的没有数据"
- 环境变量 `TAODB_STRICT_ERRORS=1` 可把被吞的错误同时打到 stderr

### Changed

- `Store::forget` 返回类型 `bool` -> `Result<bool>`（**破坏性**）
- `taodb_forget` 现在区分三种结果：删除成功 / 不存在 / 写入失败
  （v1.4 及更早，写入失败会静默返回成功）

### 为什么 C2 不改签名

审计报告原本建议把只读路径全部改为 `Result`。实测统计：涉及 **40 处调用点**
（含 30 处测试）。改用 `last_error` 槽 —— 同样达到"错误可见"的目标，且零破坏。
逐条可在 `taodb_stats.last_error` 观测。

### 验收

- `cargo test`：174 -> **182 passed**
- 新增 `tests/error_visibility.rs`（6 条）：forget 三分支语义、
  **删除跨重启持久化**、派生索引清理、健康库 `last_error` 为 None
- `tests/mcp_surface.rs` 新增 2 条：stats 暴露 last_error、forget 三态区分
- MCP 冒烟实测：删除存在的 -> `ok:true`；再删 -> `isError:true "memory not found"`
- fmt / clippy(`-D warnings`) clean；真实语料门禁 7/7 PASS

### 仍未做（明确记录）

C2 的"真实 IO 错误路径"未能在测试中构造（需损坏的存储层）；
`tests/error_visibility.rs` 锁定的是契约与机制，已在文件头注明。
D1-D4 性能、E1 内存上限、F1 schema 版本化、A1 架构级 —— 待后续。

## [1.4.0] - 2026-09-14

**主题：修能量语义与锁顺序 —— 让衰减真的会降下来。**

v1.3.0 自查自纠（`SELF_AUDIT_v1.3.md`）发现的 4 项严重缺陷中的 3 项，
外加多进程互斥的 MCP 侧缓解。**HTTP 接口未开放，HTTP 相关缺陷不在本版范围。**

### Fixed

- **B1 能量单调不减（严重）**：`decay_all*` 的
  `pe = max(raw, max(ef, current))` 把历史召回加成钉死 —— 被召回过的记忆
  **只涨不跌**。实测：boost 到 0.30 后两次 decay 均不下降（公式值应为 0.120 / 0.067）。
  改为 `pe = max(公式值, energy_floor)`。
- **A3 召回加成污染持久化值（严重）**：`boost_energy` 直接改写
  `Memory::potential_energy`，而 `flush_energy` **从未被任何地方调用** ->
  内存与磁盘长期不等。现在加成存在独立的会话态（`Store::recall_boost`），
  由新增的 `Store::effective_energy` 在打分时叠加。持久化 `pe` 恒等于公式值。
  移除死代码 `Store::flush_energy`。
- **A2 锁顺序不统一**：`decay_all*`（持 cache 写锁等 DB）与
  `rebuild_sense_index`（持 DB 写事务等 cache 锁）互为反向的锁顺序。
  两者都改为「锁内计算 + 序列化，锁外写 redb」—— 不再持锁跨 IO。

### Added

- **`taodb_reindex` MCP 工具（第 11 个）** —— A1 缓解：CLI 维护命令在 MCP
  会话持库时**无法打开数据库**（redb 单进程锁），维护必须能走 MCP。
  `taodb_decay` 本就已是 MCP 工具，现在回填也有了。
- **可操作的启动错误**：库被占用时不再只报 `Database already open`，
  而是说明占用方（另一个 MCP 会话 / HTTP server / CLI）并给出 MCP 侧替代路径。
- `Store::effective_energy` / `Store::clear_recall_boost`

### Changed

- 召回打分、`min_energy` 过滤、`energy_range`、`why` 展示全部改用
  「会话内有效能量」，口径统一
- `Store::flush_energy` **移除**（其用途与正确衰减语义冲突）

### 验收

- `cargo test`：165 -> **174 passed**
- 新增 `tests/energy_semantics.rs`（7 条）：衰减单调、加成不固化、disk==cache、
  `energy_range` 口径、floor 保护、**decay x rebuild_sense_index 并发不死锁**
- **两条旧测试锁定的是缺陷行为**，已重写：
  `test_boost_energy_persists_in_cache` -> `test_recall_boost_accumulates_in_session_only`；
  `test_boost_energy_persists_across_restart` -> `test_recall_boost_does_not_survive_decay`
  （前者靠 `decay_all` 把 boost 固化，正是 B1 本身）
- fmt / clippy(`-D warnings`) clean

### 真库实测（通鉴世界 604 条）

修复后一次 `taodb_decay`：

| 章回 | pe 前 | pe 后 | 变化 |
|---|---|---|---|
| 第321回（物件·空筑） | 0.5000 | **0.4550** | -0.0450 |
| 第322回（物件·空筑） | 0.5000 | **0.4690** | -0.0310 |
| 第323回（物件·空筑） | 0.5000 | **0.4840** | -0.0160 |

新值精确匹配 `0.5 x 1/(1+dt/30天)`；第 300 回以后 **下降 81 条 · 不变 1 条 · 上升 0 条**。
**被 boost 污染的数据一次 decay 即自愈；全库 `pe=0` 的 0 条。**

### 未纳入本版（明确记录）

- C2 只读路径静默吞错（8 处 `Err(_) => return vec![]`）—— 签名重构，单独一轮
- C3 `forget` 吞 `txn.commit()` 错误 —— 同上
- D1-D4 性能（每次召回 clone 全库 + O(N^2) 查找、容器全库扫描等）
- E1 内存上限、F1 schema 版本化
- A1 的架构级修复（单进程多入口）—— 本版只做 MCP 侧缓解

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
