# C2 根因排查报告 —— 是验证方法的问题，还是源码从未正确实现？

> 日期：2026-09-14 · 版本：v1.5.0（`a4a55c9`，未 push）
> 起因：v1.5.0 交付时我声明「C2 的真实 IO 错误路径未能在测试中构造」。
> 该声明的两条隐含断言 ——（a）构造不出、（b）因此只能锁定契约 —— 都是未经证实的。
> 本报告用探针把这两条查到底。

---

## 一、结论先行

| 命题 | 判定 | 依据 |
|---|---|---|
| `record_error` 机制"没实现" | **不成立** | 6 个只读方法共 **16 个 `record_error` 记录点**，编译进产物；`taodb_stats.last_error` 实测可读 |
| 我上一轮的"验证局限"表述 | **不准确** | 破坏**很容易做**（5 种方式全部有效）。正确结论不是"构造不出"，而是"**该分支在真实条件下不可达**" |
| **真正的病灶** | **源码：错误可见性的设计挂错了对象** | 最危险的故障发生在 `Store` 实例**可用之前**，而 `last_error` 是**实例级**状态 |
| 附带缺陷 | **CRC 校验在整条链路上形同虚设** | `decode_tolerant` 丢弃校验结果，实测 CRC 错仍能反序列化成功 |

**一句话**：v1.5 的 C2 修复本身正确，但它修的是**实际不可达的分支**；**实际必达的路径（open 阶段）从来不在覆盖范围内**。我上一轮用"无法构造"这个说法，给一个**未被识别的结构性盲区**做了一个**错误的解释**。

---

## 二、排查思路（假设驱动）

```
H0  「record_error 只是摆设，从未被实现」
     └─ 查：调用点是否存在、是否在生产路径 → 证伪（见 E1）

H1  「只读路径的 Err 分支可达，只是我上一轮没构造出来」
     ├─ 问：破坏文件算不算"损坏的存储层"？ → 算，试 5 种破坏
     └─ 查：破坏之后只读路径报错吗？ → 报错了吗？没有（见 E2）
                                        └─ 为什么？ → 双重缓存遮蔽（见 E3）

H2  「既然运行中不可达，那真实故障发生在哪里？」
     └─ 查：进程重启 / MCP 端到端 → 故障全在 open 阶段（见 E4/E5）

H3  「open 阶段的错误为什么没被 last_error 记录？」
     └─ 查：错误槽的宿主是谁 → 结构性问题（见 E8）

H4  「有没有第二层静默？」
     └─ 查：CRC 校验器是否真的在起作用 → 没有（见 E7）
```

---

## 三、证据

### E1 · 调用图：不是死代码

6 个只读方法在生产路径（`src/recall.rs` / `src/mcp.rs` / `src/store.rs` 内部）**确实被调用**：

| 方法 | 生产调用点 | record_error 记录点 |
|---|---|---|
| `get_by_id` | 7 处（mcp.rs:559 · recall.rs:277 · store.rs:284/311/324/426 · api/mod.rs:475） | 4 |
| `time_range` | 1 处（recall.rs:272） | 3 |
| `window_memories` | 1 处（recall.rs:508） | 2 |
| `get_ids_by_senses` | 1 处（store.rs:420） | 2 |
| `superseded_map` | 2 处（mcp.rs:477 · recall.rs:407） | 2 |
| `superseded_by` | **0 处（仅测试调用）** | 3 |

> 更正 v1.5 CHANGELOG 的措辞：那里写"8 处"，实际修复后是 **16 个记录点 / 6 个方法**。
> 顺带发现：`superseded_by` **没有生产调用点**，只有测试在用 —— 它的 3 个记录点在结构上不可达。

**H0 证伪。**

---

### E2 · 运行中破坏文件 → 只读路径**全部正常**，`last_error` 恒 `None`

探针 `examples/io_error_probe.rs`，在**已打开的 Store 实例**上破坏文件后调用 6 个方法：

| 破坏方式 | time_range | get_by_id | window_memories | get_ids_by_senses | superseded_map | last_error |
|---|---|---|---|---|---|---|
| none（对照） | 8 | Some(...) | 8 | 8 | 0 | `None` |
| head（头 8KB 清零） | 8 | Some(...) | 8 | 8 | 0 | `None` |
| mid（中段 64B） | 8 | Some(...) | 8 | 8 | 0 | `None` |
| zero（全文清零） | 8 | Some(...) | 8 | 8 | 0 | `None` |
| trunc（截断为 0） | 8 | Some(...) | 8 | 8 | 0 | `None` |

**文件被清零、被截断，读路径依然返回全部 8 条数据，一次错误都没记录。**
→ H1 的"可达"部分被证伪：**不是我没构造出来，是这个分支在实测条件下不会触发。**

---

### E3 · 为什么不可达：双重缓存遮蔽

1. **`Store.cache`**：`load_all` 在 open 时把全库反序列化进内存 `Vec<Memory>`
2. **redb 页缓存**：`Builder::new()` 默认 `cache_size: 1024 * 1024 * 1024`（**1 GiB**，源码 `redb-4.1.0/src/db.rs:1126`）

库文件规模对照：

| 库 | 大小 |
|---|---|
| 探针库（8 / 20 条） | 60 KB（15 页） |
| MCP 冒烟库（1 条） | 1.03 MB |
| **通鉴世界真库（604 条）** | **1.8 MB** |

**1.8 MB vs 1 GiB** —— 只要库小于缓存容量且进程不重启，`get` / `range` / `begin_read` 的 IO 路径**根本不执行**，自然不产生 IO 错误。

补充证据：`redb-4.1.0/src/error.rs` 的 `DatabaseError` 只有 5 个变体（`DatabaseAlreadyOpen` / `RepairAborted` / `UpgradeRequired` / `TransactionInProgress` / `Storage`），**没有任何一个对应"运行中数据损坏"**。

---

### E4 · MCP 端到端：真实故障全在 open 阶段

MCP 是唯一开放接口，所以在 MCP 上复测（先写库 → 破坏 → 重启会话）：

| 损坏形态 | MCP 行为 | 客户端可见性 |
|---|---|---|
| none（对照） | exit=0 · `stats`=1 条 | 正常 |
| **head（文件头 8KB 清零）** | **exit=1** · stderr `Error: I/O error: invalid data` · **对 initialize 无响应** | 连接失败，**无任何定位信息**（无路径、无表名、无第几条） |
| mid（中段 64B） | exit=0 · 数据完好 | 正常（破坏落在未承载数据的页） |
| **trunc（截断为 0）** | **exit=0** · stderr `loaded 0 memories` · `stats.memory_count = 0` · `last_error = null` | **完全正常的外观，数据全失** ← 最严重 |

`trunc` 这一行是 C2 的**同一病理**（"失败"伪装成"没有数据"）在 **open 路径**上的复现 —— 而 open 路径恰恰是 v1.5 没有触碰的地方。

---

### E5 · 部分损坏的后果分布（60 次单页随机破坏）

探针 `examples/panic_guard_probe.rs`（固定种子，可复现）：

| 结果 | 次数 | 占比 |
|---|---|---|
| 正常（20/20 条可读） | 48 | 80.0% |
| open 返回 Err（可处理） | 4 | 6.7% |
| **redb 内部 panic** | **8** | **13.3%** |
| panic 逃逸（未捕获） | 0 | 0% |

panic 位置散布在 4 处（均在 redb 内部）：
`page_store/bitmap.rs:110` · `tree_store/table_tree_base.rs:427` · `tree_store/btree_iters.rs:760` · `tree_store/btree.rs:905`

**含义**：**13% 的部分损坏会让进程崩溃**，MCP 客户端只看到连接断开。注意 80% 的"正常"不代表安全 —— 只说明破坏落在了未承载查询数据的页上。

---

### E6 · panic 可拦截（修复方案可行性）

同一探针把 **Store 的完整生命周期（建库 → 破坏 → open → drop）** 包进 `catch_unwind`：

- **8 次 panic 全部被拦下，0 次逃逸**

反证了一件事：早期版本（只包 `open`、不包 `drop`）出现 **exit=101 未捕获崩溃** —— 说明 **`Store` 的 drop 阶段（redb 清理写回）也会 panic**，且它天然在 `catch_unwind` 之外。

---

### E7 · 第二层静默：CRC 校验形同虚设

`crate::crc::decode_tolerant` 有 2 处生产调用：`store.rs:99`（`load_all`）、`store.rs:165`（`get_by_id`）。探针 `examples/crc_probe.rs`：

| 场景 | `decode_tolerant` 返回 | 严格 `decode_with_crc` | bincode 反序列化 |
|---|---|---|---|
| 正常 | 230 字节（剥掉 CRC 尾） | Ok | Ok |
| **CRC 尾损坏** | **234 字节（含 CRC 尾，多 4 字节）** | **Err(CrcError)** | **Ok（照常成功）** |
| **数据体损坏** | 234 字节 | **Err(CrcError)** | **Ok（静默接受）** |

三个问题：

1. **校验结果被丢弃** —— 调用方拿不到"这条数据已损坏"的信号
2. **返回长度不一致** —— 成功路径 230 字节、失败路径 234 字节（实现里 `raw.to_vec()` 未剥 CRC 尾）
3. **注释与实现不符** —— `crc.rs:45` 注明"CRC 失败时…打印警告"，实现中**没有任何警告**

叠加效应：`load_all` 里 `bincode::deserialize(&raw)?` 用 `?` 上抛 ——
**一条记录损坏且恰好无法反序列化 → 整个库打不开**；能反序列化 → 损坏被静默接受。

---

### E8 · 结构性原因（根本）

```rust
// store.rs:64-91
pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
    ...
    let store = Self { db, cache, recall_boost, last_error: RwLock::new(None) };
    store.load_all()?;      // ← 失败在这里返回
    Ok(store)

fn load_all(&self) -> Result<()> {
    ...
    let mem: Memory = bincode::deserialize(&raw)?;   // 单条坏 → 全库 Err
    ...
}
```

两个结构性事实：

1. **`last_error` 是 `Store` 实例级状态，而 open 阶段失败时 `store` 立即被 drop** —— 记录在它身上的任何东西都随实例消失，调用方只能拿到一个裸 `anyhow` 错误（不含路径）。
   → **"错误可见性"依附于一个"只有成功才能被访问"的对象**。这不是插入点遗漏，是设计层面的悖论。
2. **`record_error` 是 `&self` 方法** —— 它**在语法上就无法服务于"实例尚未成功构造"的场景**。

---

## 四、归属判定

| 项 | 归属 | 说明 |
|---|---|---|
| `record_error` 未实现 | ❌ | 已实现，16 个记录点，位置正确 |
| 我"构造不出 IO 错误" | ⚠️ **表述错误** | 破坏容易做；正确结论是**分支不可达**。方法与工具无误，**结论定性错** |
| 只读路径"吞错" | ⚠️ **症状描述不准** | 更准确：**这些分支不会被触发**，所以谈不上吞 |
| open 阶段错误不可见 | ✅ **源码问题** | 实例级错误槽无法覆盖实例创建前的失败 |
| 崩溃不可控（13% panic） | ✅ **源码问题**（依赖层） | redb 内部 `unreachable!`；taodb 未做隔离 |
| CRC 校验空转 | ✅ **源码问题** | 容忍逻辑丢弃校验结果，且注释与实现不符 |
| 单条坏记录 → 全库不可用 | ✅ **源码问题** | `load_all` 的 `?` 无逐条隔离 |

**回答用户的问题**：**主要矛盾在源码，而且不在"是否实现"，在"覆盖对象错了"。** 验证方法上我犯的是**定性错误**（把"不可达"说成"构造不出"），不是工具缺陷。

---

## 五、是否修改？—— 分级建议（本轮**不改代码**）

### A 类 · 零风险纯增益，建议直接做

| 编号 | 内容 | 效果 |
|---|---|---|
| **A1** | `Store::open` 失败时补上下文：文件路径 + 已加载条数 + 失败在第几条 | `Error: I/O error: invalid data` → `打开 /path/taodb.redb 失败：读到第 37 条时 I/O error` |
| **A2** | `load_all` 逐条 `map_err` 带上 index（保留现有 `?` 语义） | 使 A1 的定位信息成立 |
| **A3** | `crc.rs` 注释与实现对齐（要么加警告，要么改注释） | 消除文档说谎 |

### B 类 · 涉及数据安全策略，**需要你拍板**

| 编号 | 内容 | 关键取舍 |
|---|---|---|
| **B1** | **截断/空文件的静默数据丢失**（MCP 正常起来报 0 条） | 要解决需引入"状态哨兵"（如 `.taodb-state` 记录 memory_count + 最后写入时间），open 时对不上即告警 —— **会在数据目录里多一个文件** |
| **B2** | **坏记录：跳过还是拒绝启动** | 现状"一条坏 → 全库打不开"。改"跳过 + 计数可见"是另一种取舍，**不能只跳过不告知**（那是新的静默） |
| **B3** | CRC 是否启用严格模式 | 需与 B2 配套（跳过条数必须可见） |

### C 类 · 需评估后做

| 编号 | 内容 | 实测依据 |
|---|---|---|
| **C1** | `catch_unwind` 包住完整 open 生命周期（含 drop） | E6：8/8 拦截、0 逃逸。**未验证**：拦截后进程内 redb 状态能否继续使用（探针每轮用独立目录，未回答） |

### 关于 v1.5 的 C2 修复是否回退

**建议保留，不回退。** 理由：零成本、语义正确，且在真实 IO 故障（磁盘坏道、文件系统错误）下仍会走到。但应在 CHANGELOG 注明其**覆盖的场景与真实故障形态不匹配**。

---

## 六、复现方法

```bash
cd /Users/xmfh-1/taodb
cargo build --release --example io_error_probe --example crc_probe --example panic_guard_probe

# E2：运行中破坏文件后调用只读路径（6 种破坏：none/head/mid/tail/zero/trunc）
./target/release/examples/io_error_probe live  zero  demo1
./target/release/examples/io_error_probe live  trunc demo2

# E4：重启打开被破坏的库
./target/release/examples/io_error_probe reopen head  demo3   # → open Err
./target/release/examples/io_error_probe reopen trunc demo4   # → open Ok，0 条 ★静默
./target/release/examples/io_error_probe reopen mid   demo5   # → 可能 panic

# E5/E6：60 次单页破坏的后果分布（含 panic 可拦截性）
./target/release/examples/panic_guard_probe 60

# E7：CRC 容忍解码行为
./target/release/examples/crc_probe
```

三个探针为**诊断工具**，与被破坏对象隔离（全部在 `/tmp` 下建库）；**通鉴世界真库未被触碰**（真库最后修改 21:37，本轮实验无写入）。

---

## 七、未验证项（诚实标注）

1. **redb 页缓存的实际驻留策略**：默认上限 1 GiB 是源码事实；但"全驻留"是我从"库 1.8 MB ≪ 1 GiB + 实测零 IO 错误"反推的，**未直接读取 `cache_stats()` 验证**（需启用 `cache_metrics` feature）。
2. **C1 拦截 panic 后的可继续性**：未测。
3. **`decode_tolerant` 长度不一致是否会导致真实字段错位**：探针中损坏字节落在尾部未使用区，bincode 忽略多余尾字节；**未构造"损坏导致字段错位但 bincode 仍成功"的用例**。
4. **E5 的破坏模型**：单页随机 64 字节写入，不等于真实磁盘坏道形态（后者常为整扇区/连续区域）。
5. `superseded_by` 无生产调用点 —— 是历史遗留还是预留 API，未追溯。
