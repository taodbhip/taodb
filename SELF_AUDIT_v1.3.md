# taodb v1.3.0 自查自纠报告

> 审计范围：`src/` 全部 4514 行（store / recall / mcp / api / model / tenant / crc / main）
> 方法：静态审读 + **实测探针**（多进程互斥、锁顺序、能量持久化、跨协议可见性）
> 结论：**16 项缺陷，其中 4 项严重**。最关键的发现是一条因果链 ——
> 「多进程互斥」直接解释了真实语料中"衰减从未运行"的根因。

---

## 一、结论摘要

| 编号 | 缺陷 | 严重度 | 证据类型 |
|---|---|---|---|
| **A1** | 多进程互斥：第二个进程直接退出（HTTP / MCP / CLI 三者互斥） | **严重** | 实测 |
| **A3** | `flush_energy` 是死代码 → 召回增强永不持久化 | **严重** | 实测 |
| **B1** | 能量单调不减 → 衰减语义被破坏 | **严重** | 实测 |
| **C1** | HTTP 把所有错误吞成 200 + 空响应 | **严重** | 实测 |
| A2 | 锁获取顺序不统一（理论死锁对） | 中 | 静态 + 实测排除 |
| B2 | HTTP 约束层仍 `top_k=50` → 静默截断（v1.2 只修了 MCP 侧） | 中 | 静态 |
| B3 | 两协议默认值不一致（`within_days` 30 vs 3650） | 中 | 静态 |
| C2 | 只读路径静默吞错（8 处 `Err(_) => return vec![]`） | 中 | 静态 |
| C3 | 写入路径吞错（`let _ = txn.commit()`） | 中 | 静态 |
| **D1** | 每次召回 clone 全库 + O(N²) 无意义查找 | **严重** | 静态 |
| D2 | `matching_containers` 每次全库扫描 | 中 | 静态 |
| D3 | `boost_energy` / `get_cached` O(N×K) + 每元素字符串分配 | 中 | 静态 |
| D4 | `all()` 返回全量 clone，被高频调用 | 中 | 静态 |
| E1 | 内存无上限（全库常驻，无驱逐） | 中 | 静态 |
| E2 | `reindex` 峰值内存 2× | 低 | 静态 |
| F1 | bincode 位置编码无版本化 | 中 | 静态 |
| F2 | 枚举新增变体会破坏老库兼容 | 低 | 静态 |

---

## 二、并发安全

### A1【严重】多进程互斥 —— 第二个进程直接退出

**现象**：同一 `--data` 目录，第二个进程启动即失败。

**实测**（进程 A 保持存活 20 秒，再启动进程 B）：

```
$ ./target/release/taodb mcp --data /tmp/mp2   # 进程 A：正常
[mcp] taodb ready: user=default, project=default, memories=0

$ ./target/release/taodb mcp --data /tmp/mp2   # 进程 B
Error: Database already open. Cannot acquire lock.
exit=1
```

**影响**（这是本次审计最重要的发现）：

1. **用户开第二个 Claude Code 会话 → 第二个 MCP 起不来**，且错误信息不告诉他"是谁占着、该怎么办"。
2. **HTTP server 与 MCP 互斥** —— 而 `Cargo.toml` 的包描述写着 `MCP + HTTP dual protocols`，视为双协议并存。
3. **维护命令与在服务的进程互斥**：`taodb reindex` / `taodb decay` 在 MCP 运行时**无法执行**。
4. **这条链解释了真实语料中的历史现象**：通鉴世界 589 条记忆在 v1.1 时期 `pe ≡ energy_floor`（衰减从未运行）。我此前归因于"用户没跑 decay"，但真实原因是 —— **用户在 MCP 会话里，根本跑不了 decay**。v1.2 之后用户是通过我在会话中调用 `taodb_decay` 工具才触发的。

**修复方案**（三选一，按推荐度）：

| 方案 | 做法 | 代价 |
|---|---|---|
| **① 单进程多入口**（推荐） | `taodb serve` 同时挂载 HTTP 路由与 MCP stdio，共享同一个 `Arc<Store>`；MCP 不再是独立进程 | 中；需重构 `main.rs` 启动路径 |
| ② 本地 IPC | MCP 进程通过 unix socket 把请求转发给持有库的 server 进程 | 中高；引入新协议与故障面 |
| ③ 换存储 | redb → SQLite（WAL），原生支持多进程读写 | 高；存储层重写 |

**立即可做的缓解**：把错误信息改为可操作的提示（"库已被另一个 taodb 进程占用；请关闭其他会话，或改用 `taodb serve` 统一入口"），并在启动时做 3 次重试。

---

### A2【中】锁获取顺序不统一

**静态证据**：

| 方法 | 顺序 | 位置 |
|---|---|---|
| `put` | `begin_write → commit → cache.write()` | `store.rs:95,123,124` |
| `decay_all_narrative` / `decay_all` | `cache.write() → begin_write` | `store.rs:774,775,793,794` |
| `flush_energy` | `begin_write → cache.read()` | `store.rs:182,184` |
| `rebuild_sense_index` | `begin_write → cache.read()` | `store.rs:485,493` |

**实测**：`put` × `decay_all_narrative` 双线程跑 5 秒 —— **未死锁**（`put` 在 `commit` 后立即释放 DB 锁，不构成"持有并等待"）。

**但存在真实死锁对**：

```
线程 A: decay_all_narrative  → 持有 cache 写锁 → 等 begin_write(DB 写锁)
线程 B: flush_energy         → 持有 DB 写锁  → 等 cache.read()
```

**当前未触发的原因**：`flush_energy` 没有任何调用点（见 A3）。一旦接上就是定时炸弹。

**修复**：统一为「先 cache 后 DB」或「先 DB 后 cache」；更根本的原则是 **不持锁跨 IO** —— 在锁内只做内存操作，把序列化与 redb 写入移到锁外。

---

### A3【严重】`flush_energy` 是死代码 → 召回增强永不持久化

**现象**：`Store::flush_energy`（`store.rs:181`）定义了，但**全仓库零调用点**（`Grep flush_energy` 仅命中定义处）。

而 `boost_energy` 在**每次召回后**都会被调用（`recall.rs:563`，`RECONSOLIDATION_BOOST = 0.05`）。

**实测**：

```
初始      disk=0.0000  cache=0.0000
recall#1  命中=true  disk=0.0000  cache=0.0500
recall#2  命中=true  disk=0.0000  cache=0.1000
...
recall#6  命中=true  disk=0.0000  cache=0.3000
```

**影响**：
- 召回增强只活在内存，进程重启即丢
- cache 与磁盘**长期不一致**（差额随召回次数单调增长）
- 任何用 `get_by_id`（走磁盘）与 `get_cached` / `all()`（走内存）的程序会看到不同结果

**修复**：召回后调用 `flush_energy`（但**必须**先解决 A2 的锁顺序）；或按 B1 的方案改为不把 boost 写进 `potential_energy`。

---

## 三、功能正确性

### B1【严重】能量单调不减 —— 衰减语义被破坏

**代码**（`store.rs:792-812`）：

```rust
mem.potential_energy = f32::max(
    raw_energy,                                  // 公式值
    f32::max(mem.energy_floor, mem.potential_energy),  // ← 保留"当前值"
);
```

`mem.potential_energy` 里包含历史 boost（A3），因此 decay 变成**单调不减**。

**实测**（一条很旧的记忆，第 5 回）：

```
boost 到 0.30 后
decay_all_narrative(锚点=第100回)  →  pe = 0.3000   （公式值应为 0.5×1/(1+95/30)=0.1200）
decay_all_narrative(锚点=第200回)  →  pe = 0.3000   （公式值应为 0.5×1/(1+195/30)=0.0667）
```

**第二次 decay 也不下降。**

**影响**：
- 被频繁召回的"热点记忆"能量**永久抬升且不可逆**，与设计文档「叙事层随时间衰减」直接矛盾
- 与 15 分钟前我在第324回报告里观察到的"衰减曲线成立"（第 0–39 回 0.045 → 第 320–359 回 0.493）**部分冲突** —— 那条曲线是**从未被召回过的记忆**的形状；被召回过的记忆被钉在高位
- **真实语料已受影响**：第323、324回的物件条 `pe=0.5000`（全库最高），很可能是 10 次 boost 累积（10 × 0.05 = 0.5）而非公式值

**修复**（推荐）：

```rust
// 1) decay 只认公式与地板，不认当前值
mem.potential_energy = f32::max(raw_energy, mem.energy_floor);

// 2) boost 改为可重算的输入，而非累积到 pe
//    Memory 增加独立字段（或用独立表）：
//      recall_count: u32, last_recalled_ns: i64
//    公式里加一个饱和项：
//      intensity * (1 + 0.05 * ln(1 + recall_count)) * decay
```

这样 boost 是**可重算**的，衰减仍然单调下降，且"热度"有上限。

---

### B2【中】HTTP 约束层仍默认 `top_k=50` → 静默截断

**代码对照**：

| 路径 | 默认 top_k | 位置 |
|---|---|---|
| MCP | **64**（v1.2 已修） | `model.rs` `ConstraintRecallRequest::default()` |
| HTTP | **50**（硬编码，未修） | `api/mod.rs:312-313` `req.top_k.unwrap_or(50)` |

**影响**：v1.2 我声称修复的「约束层静默截断」（A3），**只修了 MCP 路径**。真实语料约束层 51 条 → 经 HTTP 访问会丢 1 条，且响应里没有 `truncated` 字段。

**修复**：HTTP handler 改用 `ConstraintRecallRequest::default().top_k`，并在响应体补 `total` / `truncated`。

---

### B3【中】两协议默认值不一致

| 参数 | MCP 默认 | HTTP 默认 | 位置 |
|---|---|---|---|
| `within_days` / `narrative_span_days` | **3650** | **30** | `mcp.rs:410` vs `api/mod.rs:212` |
| 约束层 `top_k` | 64 | 50（见 B2） | 同上 |

**影响**：同一个语义请求，经不同协议得到数量级不同的时间窗（30 天 vs 10 年）。

**修复**：抽到 `model.rs` 的共享常量，两个入口都引用。

---

## 四、异常处理

### C1【严重】HTTP 把所有错误吞成 200 + 空响应

**代码**（`api/mod.rs:283-293`）：

```rust
match result {
    Ok(r) => (StatusCode::OK, Json(r)),
    Err(_) => (
        StatusCode::OK,                      // ← 错误也返回 200
        Json(StatsResponse { memory_count: 0, storage_bytes: 0 }),
    ),
}
```

**实测**：不带 token 请求 `/v1/stats`：

```
$ curl -s http://127.0.0.1:18898/v1/stats
{"memory_count":0,"storage_bytes":0}
$ curl -o /dev/null -w "%{http_code}" ...
200
```

认证失败被**伪装成"空库"**。

**影响**：
- 客户端无法区分「库是空的」与「认证失败/库打不开」
- 监控与告警全部失效（永远 200）
- 排查成本极高：我本次审计时就被这个伪装误导了一轮

**同样模式还有**：`api/mod.rs:224`（recall 失败返回 `RecallWindow::empty()` + 200）。

**修复**：错误路径返回真实状态码（401 / 500）+ 结构化错误体；如需兼容旧客户端，至少加 `"error"` 字段。

---

### C2【中】只读路径静默吞错

**位置**（`store.rs`）：`:145, 149, 237, 241, 288, 292, 658, 662` 均为 `Err(_) => return vec![] / return result / return map`。
`Store::get_by_id`（`:134-136`）与 `superseded_by`（`:687-689`）用 `.ok()?` 吞掉事务错误。

**影响**：**数据库损坏 = "没有数据"**。用户会看到"记忆全没了"而没有任何错误提示。

**修复**：这些方法返回 `Result<Vec<Memory>>`；或在 `Store` 内记录 `last_error` 并由 `taodb_stats` 暴露。

---

### C3【中】写入路径吞错

**位置**：
- `store.rs:745` `let _ = sense_table.insert(...)`
- `store.rs:763` `let _ = st.remove(...)`
- `store.rs:769` `let _ = txn.commit()` —— `forget()` 在此之后 `return found`

**影响**：`taodb_forget` 返回 `true` 声称删除成功，但磁盘未删 → **重启后记忆复活**。

**修复**：传播错误；`forget` 改为 `Result<bool>`。

---

## 五、性能

### D1【严重】每次召回 clone 全库 + O(N²) 无意义查找

**位置**（`recall.rs:692-706`）：

```rust
let all = store.all();                          // ← ① 全库深拷贝
let candidates: Vec<&Memory> = all.iter().filter(|m| m.anchors_narrative_time()).collect();

if !containers.is_empty() {
    let matched = candidates.iter()
        .filter(|m| m.space.containers.iter().any(|c| containers.contains(c)))
        .filter_map(|m| candidates.iter().find(|x| x.id == m.id))   // ← ② O(N²)！
        .map(|m| m.time.absolute_ns)
        .max();
```

**两个问题**：
1. `store.all()`（`store.rs:278-280`）直接 `self.cache.read().clone()` —— 每次召回深拷贝整个库。
2. `filter_map(|m| candidates.iter().find(|x| x.id == m.id))` —— `m` **本来就是** `candidates` 里的元素，却又在 `candidates` 里线性查找同一个 id。纯粹的 O(N²) 空转。正确写法是直接 `.map(|m| m.time.absolute_ns).max()`。

**影响**：
- 604 条：每次召回拷贝 604 个 `Memory`（含 `Vec<String>` 容器、`Vec<Event>` 等），数万次分配
- 10 万条：单次召回拷贝 + O(N²) 查找 = 秒级延迟
- **每次召回都发生**（`recall_multidimensional` 与 `derive_narrative_anchor_ex` 都调）

**修复**：
```rust
// ① 提供不返回 owned 的遍历接口
pub fn with_cache<R>(&self, f: impl FnOnce(&[Memory]) -> R) -> R {
    let guard = self.cache.read();
    f(&guard)
}
// ② 删掉二次查找
.map(|m| m.time.absolute_ns).max()
```

---

### D2【中】`matching_containers` 每次全库扫描

**位置**（`store.rs:594-604`）：每次调用都遍历全库重建容器 `HashSet`。

**调用放大**：
- 写路径每个容器调 **2 次**（`normalize_container_for_write` + `sibling_containers`，`mcp.rs` 容器循环内）→ 一条 9 容器的记忆 = **18 次全库扫描**
- `resolve_containers`（`store.rs:639-644`）对每个 target 调一次 → **O(N × M)**

**修复**：维护容器倒排索引（`TABLE_CONTAINER_INDEX: container → ids`，写入时增量更新），或至少在 cache 里维护一个 `HashSet<String>` 容器集合，随 `put`/`forget` 增量维护。

---

### D3【中】`boost_energy` / `get_cached` O(N×K) + 每元素字符串分配

```rust
// store.rs:171-176
for mem in cache.iter_mut() {
    if ids.contains(&mem.id.to_string()) { ... }   // N 次 to_string + Vec 线性查找
}

// store.rs:274-276
self.cache.read().iter().find(|m| m.id.to_string() == id).cloned()   // 同上
```

`recall.rs` 在召回后对每个返回 id 调一次 `get_cached` → **O(N × K)** 且每次 N 个 `String` 分配。

**修复**：cache 改为 `HashMap<Ulid, Memory>` + `Vec<Ulid>` 保序；或加 `HashMap<String, usize>` 的 id→下标索引。

---

### D4【中】`all()` 返回全量 clone，被高频调用

**调用点**：`mcp.rs:643`（`taodb_stats`）、`main.rs:200-201`（**连续两次**）、`recall.rs:693`。

**修复**：同 D1 —— 用 `with_cache` 闭包接口替代返回 owned `Vec`。

---

## 六、资源管理与兼容性

### E1【中】内存无上限

`Store::load_all`（`store.rs:78-90`）把全库载入 `Vec<Memory>`，**没有分页、没有驱逐、没有上限**。

- 每条约 1–2 KB（含容器、事件、感官锚点）
- 10 万条 ≈ 100–200 MB 常驻；召回期间 clone 峰值再翻倍
- 无任何容量告警

**修复**：短期加启动期容量阈值告警（`taodb_stats` 暴露 `memory_bytes_estimate`）；中期评估 `HashMap` + 按需加载或 mmap。

### E2【低】`reindex` 峰值内存 2×

`backfill_structural_projection`（`store.rs:521-554`）先 `cache.write()` 原地改，再 clone 出 `updated: Vec<Memory>` 统一写盘 → 峰值 2× 库大小。

**修复**：分批提交（每 N 条一个事务）。

### F1【中】bincode 位置编码无版本化

bincode 是**位置编码**：给 `Memory` 加任何字段，老库直接反序列化失败。v1.3 已因此把 `supersedes`/`superseded_by` 塞进**独立 redb 表**规避。

**问题**：当前**没有 schema 版本号**。未来每次字段变更都要重复"绕道"，且没有机制在打开老库时给出**明确的升级指引**。

**修复**：新增 `TABLE_META`，存 `{"schema_version": 3, "created_by": "1.3.0"}`；`Store::open` 时校验：高于当前版本 → 明确报错"该库由更新版本创建，请升级 taodb"；低于 → 走迁移路径。

### F2【低】枚举新增变体破坏兼容

`MemoryType` 加变体（如 v1.3 的 `Supersession`）在 bincode 下同样是位置编码。当前 `Supersession` 能加上，是因为它复用了已有字段位（`memory_type` 是枚举，bincode 用 u32 编码 variant index）。**再加第 4 个变体时需重新验证**。

---

## 七、优化路线图

### v1.4.0（稳定性与正确性，必须同版发）

| 项 | 内容 | 依赖 |
|---|---|---|
| B1 | 能量公式去掉 `current`；boost 改为可重算字段 | 需 `TABLE_META` 或独立表（F1） |
| A3 | `flush_energy` 接上（或按 B1 直接废弃该路径） | 依赖 A2 |
| A2 | 统一锁顺序；锁内不跨 IO | — |
| C1 | HTTP 错误返回真实状态码 | — |
| C3 | `forget` 等写入路径传播错误 | — |
| B2/B3 | 两协议默认值统一 | — |

**发布门禁**：新增回归锁 —— ① `recall × N` 后 `disk == cache`；② `decay` 两次后 `pe` 单调下降；③ HTTP 未认证返回 401；④ HTTP/MCP 约束层返回条数一致。

### v1.5.0（性能）

D1（去掉 `all()` 与 O(N²)）→ D2（容器倒排索引）→ D3（cache 换 HashMap）→ D4。
建议先建**性能回归基线**：在 604 条真实语料上测 `recall` p50/p99，改动后对比。

### v2.0.0（架构）

A1 的三选一（推荐「单进程多入口」）；E1 的容量策略；F1 的 schema 版本化。

---

## 八、本次未验证的项（诚实标注）

| 项 | 原因 |
|---|---|
| HTTP 全链路（带 token 的写/读/召回） | 需先建 user 并持 token；本次只验证了未认证路径 |
| `tenant` 模块的隔离边界 | 231 行，未逐行审（已知每 project 一个独立 redb） |
| `crc` 的容错策略（`decode_tolerant`） | 121 行，未逐行审 |
| A1 的修复在 macOS/Linux 上的行为差异 | 只在本机 macOS 验证；redb 的锁语义在 NFS 等文件系统上可能不同 |
| D1 的量化延迟 | 未在 10 万条规模上压测（真实语料只有 604 条） |

---

## 九、复现方式

```bash
# A1 多进程互斥
(sleep 20 | taodb mcp --data /tmp/mp &) ; sleep 2
taodb mcp --data /tmp/mp        # → Error: Database already open

# A3 + B1 能量持久化
# 探针：/tmp/taodb-session-tools/boost_probe.rs

# A2 锁顺序
# 探针：/tmp/taodb-session-tools/deadlock_probe.rs

# C1 HTTP 错误伪装
taodb serve --data /tmp/dual --addr 127.0.0.1:18898 --admin-token tk &
curl -s http://127.0.0.1:18898/v1/stats     # → 200 {"memory_count":0}
```

---

## 十、v1.4.0 处置结果（2026-09-14 同日闭环）

**范围前提**：HTTP 接口未开放，**HTTP 相关缺陷（B2 / B3 / C1）整体移出本版范围**，不处理。

| 编号 | 缺陷 | 状态 | 处置 |
|---|---|---|---|
| **A1** | 多进程互斥 | **已缓解（MCP 侧）** | 新增 `taodb_reindex` MCP 工具（维护不必再抢库）+ 可操作的占用错误提示。架构级修复（单进程多入口）留 v2.0 |
| **A2** | 锁顺序不统一 | **已修** | `decay_all*` / `rebuild_sense_index` 均改为「锁内计算 + 序列化，锁外写 redb」。新增并发不死锁回归锁 |
| **A3** | `flush_energy` 死代码 | **已修** | 移除；boost 改为独立会话态 `Store::recall_boost` + `effective_energy` |
| **B1** | 能量单调不减 | **已修** | `pe = max(公式值, energy_floor)`；`current` 不再参与 |
| **D3** | `boost_energy` O(N×K) | **部分已修** | boost 不再遍历 cache（改为 HashMap entry 更新，O(K)）；`get_cached` 待性能轮 |
| B2 | HTTP 约束层 top_k=50 | **超范围** | HTTP 未开放 |
| B3 | 两协议默认值不一致 | **超范围** | 同上 |
| C1 | HTTP 吞错 | **超范围** | 同上 |
| C2 | 只读路径静默吞错 | **未做** | 涉及 8 处签名改 `Result`，单独一轮 |
| C3 | `forget` 吞 commit 错误 | **未做** | 同上 |
| D1 | 召回 clone 全库 + O(N²) | **未做** | 性能轮（建议先建 p50/p99 基线） |
| D2 | `matching_containers` 全库扫描 | **未做** | 同上（容器倒排索引） |
| D4 | `all()` 全量 clone | **未做** | 同上 |
| E1 | 内存无上限 | **未做** | v2.0（容量策略） |
| E2 | `reindex` 峰值 2× | **未做** | — |
| F1 | bincode 无 schema 版本 | **未做** | v2.0 |
| F2 | 枚举变体兼容 | **未做** | — |

### 真库自愈实测（通鉴世界 604 条）

修复后一次 `taodb_decay`：

| 章回 | pe 前（v1.3，被 boost 钉住） | pe 后（v1.4，公式值） | 变化 |
|---|---|---|---|
| 第321回（物件·空筑） | 0.5000 | **0.4550** | −0.0450 |
| 第322回（物件·空筑） | 0.5000 | **0.4690** | −0.0310 |
| 第323回（物件·空筑） | 0.5000 | **0.4840** | −0.0160 |

新值精确匹配 `0.5 × 1/(1+dt/30天)`（dt = 3 / 2 / 1 天）。
第 300 回以后 ef=0.0 的记忆：**下降 81 条 · 不变 1 条 · 上升 0 条**。

**被 boost 污染的数据一次 decay 即自愈。**这是 A3 + B1 联合修复的直接证据。

### 验收

| 门禁 | 结果 |
|---|---|
| `cargo test` | 165 → **174 passed** |
| fmt / clippy(`-D warnings`) | clean |
| 真实语料发布门禁 | **7/7 PASS**（604 条） |
| MCP 工具数 | 10 → **11**（`taodb_reindex`） |
| 库兼容 | 604 条直接打开，零迁移 |
| 全库 `pe = 0` 的条数 | **0** |

### 本轮最有价值的副产品：查出两条"锁错对象"的回归锁

`tests/v5_four_layer.rs` 的两条测试**断言的是缺陷行为本身**：

- `test_boost_energy_persists_across_restart` 的注释写着「recall 一次（boost +0.05，写入 disk）」——
  但 `boost_energy` 从不写 disk。它能通过，**唯一原因是** `decay_all` 的
  `max(raw, max(ef, current))` 把 boost 固化进了持久化值 —— 那正是 B1。
- 已重写为 `test_recall_boost_accumulates_in_session_only`
  与 `test_recall_boost_does_not_survive_decay`，断言正确的契约。

**教训**：回归锁只能锁定"已确认正确的行为"。一条测试如果从未被质疑过，
它可能正在保护一个缺陷。

---

## 十一、v1.5.0 处置结果 —— C2 / C3（2026-09-14 同日闭环）

| 编号 | 缺陷 | 状态 | 处置 |
|---|---|---|---|
| **C3** | 写入路径吞错 | **已修** | `Store::forget` 由 `bool` 改 `Result<bool>`；三类结果分离（成功/不存在/写入失败）；sense_index 与 supersession 的清理失败改为传播；**cache 更新移到 commit 成功之后** |
| **C2** | 只读路径吞错 | **已修（方案降级）** | 8 处吞错点改为记录 `Store::last_error()`；`taodb_stats` 新增 `last_error` 字段；`TAODB_STRICT_ERRORS=1` 可打到 stderr |

### 为什么 C2 不按原方案（返回 `Result`）实现

审计时建议"把只读路径全部改为 `Result`"。实施前实测统计调用面：

| 方法 | 调用点 |
|---|---|
| `get_by_id` | 29 |
| `time_range` | 1 |
| `window_memories` | 1 |
| `get_ids_by_senses` | 2 |
| `superseded_map` | 4 |
| `superseded_by` | 5 |
| **合计** | **约 40 处（含约 30 处测试）** |

改用 `last_error` 槽 —— **同样达到"错误可见"的目标，且零破坏**。
这是一次**主动降级**，已在此明确标注；若后续需要强类型错误传播，可作为 v2.0 的独立重构。

### 一个副产品（值得记下来）

MCP 冒烟时暴露：验证脚本起初假设**所有** tool 响应都是 JSON，结果在
"删除不存在的记忆"这步崩了 —— 因为 `err()` 返回的是**纯文本 + `isError:true`**。

这不是缺陷（符合 MCP 规范），但意味着：
**客户端必须同时处理两种响应结构**。`taodb_recall` 等成功响应是 JSON，
`memory not found` 之类错误是文本。任何"先 json.loads 再看 isError"的写法都会炸。

### 验收

| 门禁 | 结果 |
|---|---|
| `cargo test` | 174 → **182 passed** |
| 新增 | `tests/error_visibility.rs`(6) · `tests/mcp_surface.rs` +2 |
| fmt / clippy(`-D warnings`) | clean |
| 真实语料门禁 | **7/7 PASS** |
| MCP 冒烟 | `forget` 三分支正确；健康库 `stats.last_error = null` |

### C2 的验证局限（**已于同日被推翻，见下**）

> **⚠️ 2026-09-14 更正**：以下"未能在测试中构造"的表述**不成立**。
> 破坏存储层很容易做，真正的结论是**这些 Err 分支在真实条件下不可达**
> （redb 默认 1 GiB 页缓存遮蔽 + `last_error` 是实例级状态）。
> 完整证据见 `C2_ROOT_CAUSE_ANALYSIS.md`。

**真实 IO 错误路径未能在测试中构造**（需要损坏的 redb 存储层）。
`tests/error_visibility.rs` 锁定的是**契约与机制**（签名语义、健康库不污染错误槽、
只读路径返回空而不 panic），不是"错误真的被记录下来了"。
若要覆盖后者，需要一个能注入 IO 失败的存储抽象层 —— 那属于 v2.0 的可测试性改造。

---

## 十二、修订范围判定（以 taodb 自身定义为唯一判据）

> 2026-09-14。本节先确立边界，再据此逐条判定全部缺陷 ——
> **不按"技术上能不能改"排序，只按"taodb 的定义管不管"排序。**

### 判据（全部为 taodb 自身文字的引用）

| # | 来源 | 原文 | 推出的边界 |
|---|---|---|---|
| J1 | `src/lib.rs:1-3` | `Store raw memories. Retrieve by time and space. No semantic understanding.` | 职责边界：只做存储 + 时空索引；**不做语义理解、不做相关性判断** |
| J2 | `AGENTS.md` 核心定位 | 只做 LLM 做不到的事：**持久化存储 + 时空索引 + 记忆衰减** | 三件事之外不扩张 |
| J3 | `SECURITY.md` §Scope | **In scope**: Memory data integrity (**CRC32 verification, file tampering**) · **redb / storage-corruption bugs** | **完整性边界：文件篡改与存储损坏明确在范围内** |
| J4 | `SECURITY.md` §Design Notes | `CRC32 integrity: ...mismatches return a corruption error rather than silently returning bad data.` | CRC 失败**必须可感知** —— 当前实现偏离此承诺 |
| J5 | `SECURITY.md` §Scope | **Out of scope**: Self-hosted deployments（`taodb serve` 暴露公网需自担 TLS / 鉴权） | **接口边界：HTTP 部署相关不在范围** |
| J6 | 用户前提（2026-09-14） | HTTP 接口未开放，MCP 是唯一可用的接口方式 | 同上：HTTP 路径的缺陷本轮不处理 |

**三条边界**：
1. **职责**：持久化 / 时空索引 / 衰减 / 召回编排 → 在；语义理解、相关性排序、内容判断 → 不在
2. **接口**：MCP → 在；HTTP → 不在（J5 + J6）
3. **完整性**：`SECURITY.md` 明列的 In scope 项（CRC 校验、文件篡改、存储损坏）→ 在（J3 + J4）

### 逐项判定（22 项 = §二~§六 的 17 项 + `C2_ROOT_CAUSE_ANALYSIS.md` 的 5 项新发现）

| 缺陷 | 摘要 | 判定 | 依据 |
|---|---|---|---|
| A1 | 多进程互斥 | ✅ 已缓解（v1.4）· 架构级修复属 🟡 | J3（嵌入式单租户场景） |
| A2 | 锁顺序不统一 | ✅ 已修（v1.4） | J2 |
| A3 | `flush_energy` 死代码 | ✅ 已修（v1.4） | J2 |
| B1 | 能量单调不减 | ✅ 已修（v1.4） | J2 |
| B2 | HTTP 约束层 `top_k=50` | ⛔ 超范围 | J5 + J6 |
| B3 | 两协议默认值不一致 | ⛔ 超范围 | J5 + J6 |
| C1 | HTTP 把所有错误吞成 200 | ⛔ 超范围 | J5 + J6 |
| C2 | 只读路径静默吞错 | ✅ 已修（v1.5）+ 根因重定位 | J3 + J4 |
| C3 | 写入路径吞错（`forget`） | ✅ 已修（v1.5） | J2 |
| D1① | 召回 clone 全库 | 🟡 需拍板 | J2（性能属职责内，但修法要改接口） |
| D1② | 召回路径 O(N²) 空转查找 | 🟢 **在范围 · 本轮修** | J2（纯缺陷，零语义变化） |
| D2 | `matching_containers` 全库扫描 | 🟡 需拍板 | J2（修法要新增索引结构） |
| D3 | `boost_energy` / `get_cached` O(N×K) | 🟡 需拍板 | J2（同 D2） |
| D4 | `all()` 全量 clone 高频 | 🟢 **在范围 · 本轮修（部分）** | J2（仅合并冗余调用，不接口重构） |
| E1 | 内存无上限 | 🟡 需拍板 | J2（分页/驱逐会改变"全量载入"设计） |
| E2 | `reindex` 峰值内存 2× | 🟡 需拍板 | J2（分批提交涉及事务边界与锁顺序） |
| F1 | bincode 无 schema 版本化 | 🟡 需拍板 | J3（兼容性属完整性范围） |
| F2 | 枚举变体破坏兼容 | 🟡 需拍板 | 同 F1 |
| **N1** | open 阶段错误无定位信息 | 🟢 **在范围 · 本轮修** | **J3**（storage-corruption bugs） |
| **N2** | CRC 校验静默容忍 | 🟢 **在范围 · 本轮修** | **J4**（明文承诺"不静默返回坏数据"） |
| **N3** | 单条坏记录 → 全库不可用 | 🟡 需拍板 | J3（"跳过 vs 拒绝启动"是数据安全策略） |
| **N4** | 截断/空文件静默 0 条 | 🟡 需拍板 | J3（修法要引入状态哨兵） |
| **N5** | redb 内部 panic（13.3%） | 🟡 需拍板 | J3（隔离手段需评估） |

### 本轮执行 · A 类（零语义变化、零策略争议、纯增益）

| 项 | 内容 | 对应缺陷 |
|---|---|---|
| **A-1** | `Store::open` / `load_all` 失败补上下文（库路径 + 已加载条数 + 失败在第几条） | N1 |
| **A-2** | 删除召回锚点推导中的 O(N²) 空转查找 | D1② |
| **A-3** | 合并 `main.rs` 冗余的连续两次 `all()` | D4（部分） |
| **A-4** | CRC 校验结果可见化：注释与实现对仚 + 失败计数暴露到 `taodb_stats` | N2 |

**A 类的边界纪律**：
- 只做**零语义变化**的修改 —— A-1 不改任何返回值语义，A-2 是纯等价改写，A-3 是去冗余，A-4 **不改变解码返回值**（保持 bincode 兼容），只让校验结果**可观测**
- 每项配回归锁；改完跑 `cargo test` + fmt + clippy + 真实语料 7 项门禁
- **不触碰**：HTTP 路径、B 类任何策略性改动、D2/D3 的索引重构、F 系列的 schema 改造

### 待拍板 · B 类（在范围内，但涉及策略或接口变更）

| 项 | 内容 | 为什么必须由用户定 |
|---|---|---|
| B-1 | CRC 失败是否**拒绝返回**数据（严格模式） | 直接决定"坏一条 → 读不到"vs"读到可疑数据"，是数据安全取舍 |
| B-2 | 坏记录：**跳过并计数** vs **拒绝启动** | 同上；且"跳过"若不可见就是新的静默 |
| B-3 | 截断/空文件静默丢失 | 需引入状态哨兵文件，改变"单文件零运维"特性 |
| B-4 | redb panic 隔离（`catch_unwind` 范围） | 需先验证拦截后进程内状态可继续性（当前未测） |
| B-5 | D1①/D2/D3/D4 性能重构（`with_cache` + 容器倒排索引 + id 索引） | 改内部接口，牵动面较广 |
| B-6 | E1 容量策略（可见性告警 vs 分页/驱逐） | 分页会改变 `load_all` 的全量载入设计 |
| B-7 | E2 `reindex` 分批提交 | 涉及事务边界与 v1.4 建立的锁顺序契约 |
| B-8 | F1 + F2 schema 版本化 | 引入 `TABLE_META` 与迁移路径，属架构改造 |

### 不做 · C 类（超出 taodb 定义）

| 项 | 理由 |
|---|---|
| B2 / B3 / C1 | HTTP 部署相关，`SECURITY.md` 明列 Out of scope，且接口未开放（J5 + J6） |
| 语义排序 / embedding / 相关性打分类改造 | 违反 J1、J2 的核心定位 |

### 本轮处置结果（v1.6.0，2026-09-14 同日闭环）

| 项 | 状态 | 落点 | 回归锁 |
|---|---|---|---|
| **A-1** | ✅ 已修 | `store.rs`：`Store` 新增 `db_path`；`open` 的四步（建目录 / 建库 / 开表 / 提交）与 `load_all` 的逐条读取全部 `with_context` | `tests/open_diagnostics.rs`（4 条） |
| **A-2** | ✅ 已修 | `recall.rs`：删除 `filter_map(\|m\| candidates.iter().find(..))` 空转层 | `tests/anchor_equivalence.rs`（5 条，锁"行为不变"） |
| **A-3** | ✅ 已修 | `main.rs`：`reindex` 的两次 `store.all()` 合并为一次 | 无测试 harness（二进制入口），经 CLI 实跑核验 —— **见下方局限说明** |
| **A-4** | ✅ 已修 | `crc.rs` 新增 `decode_with_status` + 注释纠正；`store.rs` 累计计数；`mcp.rs` 暴露 `crc_mismatch_count` / `db_path` | `tests/crc_visibility.rs`（7 条） |

**实测对比（A-1，MCP 端到端，损坏库）**

v1.5：

```
Error: I/O error: invalid data
```

v1.6：

```
Error: 打开 taodb 数据库失败：/tmp/.../users/default/projects/default/db/taodb.redb
  可能原因：文件已损坏、被其它 taodb 进程占用、或路径不可写。

Caused by:
    I/O error: invalid data
```

**真库完整性自检（A-4 的直接证据）**

```
memory_count       = 604
crc_mismatch_count = 0        ← 604 条全部通过 CRC32 校验
last_error         = None
db_path            = .../tongjian/db/taodb.redb
```

**验收**

| 门禁 | 结果 |
|---|---|
| `cargo test` | 182 → **198 passed** |
| `cargo fmt --check` / `clippy -D warnings` | clean |
| 真实语料发布门禁 | **7/7 PASS**（604 条） |

**本轮验证局限（诚实标注）**

1. **A-3 没有自动化回归锁** —— `main.rs` 是二进制入口，集成测试无法覆盖其内部；
   改动经 CLI 实跑 + diff 核验，未纳入测试套件。这是本轮唯一的"手工验证项"。
2. **A-4 无法构造"redb 校验通过但 CRC32 失败"的落盘记录**（redb 自身有页级校验，
   精确篡改单条 value 不可行）。`crc_visibility.rs` 锁定的是**解码层契约**与
   **计数器的健康态**，不是"计数真的被触发过"。要覆盖后者需要可控的存储抽象层。
3. **A-1/A-2 的行为等价性有测试**，但**性能改善未做基准测量** ——
   A-2 删除的是 O(N²) 空转，理论上收益显著，未测 p50/p99（无基准设施）。

**A 类完成后的边界状态**

- ✅ 已闭环：A1(缓解) · A2 · A3 · B1 · C2 · C3 · **A-1 · A-2 · A-3 · A-4**
- 🟡 待拍板：B-1 ~ B-8（见上表）
- ⛔ 不做：HTTP 相关三项 + 语义排序类改造

---

## 十三、v1.7.0 处置结果 —— B 类技术项（2026-09-14 同日闭环）

**分组原则**：B 类中"**纯内部实现变更、对外语义不变**"的项本轮执行；
涉及**数据安全策略**的项保持不动（下节列决策清单）。

| 项 | 状态 | 落点 | 实测收益 |
|---|---|---|---|
| **D2** | ✅ 已修 | `store.rs`：`container_counts: HashMap<container, refcount>`，`load_all` 建立 / `put`·`forget` 增量维护 | `resolve` 141→81µs；写路径 9 容器探测 **2514→1180µs（2.1×）** |
| **D1①** | ✅ 已修 | `store.rs` 新增 `with_cache`；`recall.rs` 5 处改为读锁内过滤 | **recall 564→152µs（3.7×）· p99 1696→293µs（5.8×）· anchor 191→11µs（17×）** |
| **E1**（可见性部分） | ✅ 已修 | `Store::memory_bytes_estimate` + `taodb_stats` 暴露 | 真库 604 条 = 528 KB（下界） |
| **D3** | ⛔ 测量后不做 | — | 实测 20 次线性查找仅 **9µs**，收益可忽略 |
| **D4** | ⛔ 测量后不做 | — | 其余调用点（`taodb_stats` / `main.rs`）均低频人工操作 |
| **E2** | 🟡 保持待拍板 | — | 涉及事务边界与 v1.4 锁顺序契约，不在"技术项"内擅自动 |

**新增能力**

- `Store::with_cache` / `distinct_container_count` / `memory_bytes_estimate`
- `taodb_stats` 新增 `memory_bytes_estimate` / `distinct_container_count`
- `examples/bench_hot_paths.rs` —— 热路径基准（p50/p99/mean），
  **使后续任何性能声明都可被量化，而非凭感觉**
- `tests/container_index.rs`（6 条）—— 核心手法：
  **索引结果与就地暴力扫描参照实现逐项比对**（增量索引最易错在引用计数增删不同步）

**验收**：`cargo test` 198 → **205 passed** · fmt/clippy clean · 真实语料门禁 **7/7** ·
真库 604 条 · 983 distinct 容器 · `crc_mismatch_count` 0

---

## 十四、B 类策略项 —— 决策清单（待拍板）

> 以下各项**都在 taodb 定义范围内**（J3/J4），但都涉及**数据语义或兼容性策略**，
> 不是"改法问题"而是"取舍问题"，因此不动手。

### 已决（2026-09-14，v1.8.0 / v1.9.0）

| 项 | 定案 | 理由 |
|---|---|---|
| **B-3**（v1.9.0） | **选 C（零字节特判）** —— 文件存在且长度为 0 时记 `degraded_reason` 并告警；**不引入**状态哨兵文件 | 实测全新库即使从未写入也有 **1 MB** 初始结构 ⇒ 0 字节是可靠信号；哨兵会改变"单文件零运维"特性 |
| **B-4**（v1.9.0） | **实施 `catch_unwind` 隔离**（覆盖 `Store::open` **与 `Store::drop`**） | 前置评估通过：拦截后健康库 **5/5 可用**、反复 panic **无 fd 泄漏**、重试同一坏库状态未污染 |
| **B-1** | **选 B（严格）** —— CRC 校验不匹配 → `load_all` 跳过、`get_by_id` 返回 `None`。**不选 C**（拒绝启动），因为一条坏不该让其余记录不可读 | `SECURITY.md` §Design Notes 明文承诺 *"mismatches return a corruption error rather than silently returning bad data"* —— 严格是**兑现承诺**，容忍是偏离 |
| **B-2** | **选 B（跳过 + 计数可见）** | 现状"一条坏 → 全库打不开"会把完好的记录一起锁死；跳过必须可见（stderr + `last_error` + `stats.skipped_records`），否则就是换一种静默 |

**实现要点**：区分 `CrcStatus::{Verified, Legacy, Corrupted}` 三态 ——
短于 4 字节的记录**不可能含校验尾**（`Legacy`），判为损坏会误杀 v1.0 之前的历史数据；
只有"含校验尾且校验失败"才算 `Corrupted`。

**已核实该分支对现有数据是纯理论路径**：`git log -S encode_with_crc` 显示 v1.0.0 起
所有写入都带校验尾；真库 604 条 `crc_mismatch_count = 0`。

**端到端实测（同一含 2 条损坏记录的库）**：v1.7 及更早 → MCP **exit=1**（全库打不开）；
v1.8 → exit=0，`memory_count=3` / `skipped_records=2` / `crc_mismatch_count=2`，stderr 逐条告警。

**真库回归**（v1.8.0 + v1.9.0 后）：604 条 · `skipped_records=0` · `crc_mismatch_count=0` ·
`degraded_reason=null` · 门禁 7/7 —— 两项改动对健康数据零影响。

**B-4 的实测边界**：`catch_unwind` **只覆盖 `open` 与 `drop`**。运行期
（`put` / `recall` / `decay`）未隔离 —— 实测未观察到那些路径 panic
（数据在内存 cache、写入走新页），但未做穷尽验证。

**B-4 的关键细节（差点漏掉）**：`Store` 的 **`drop` 阶段也会 panic**
（80 次破坏中 2 次，redb 的清理写回）。若只包 `open` 不包 `drop`，
drop 的 panic 会与外层叠加成 double panic → **abort**。因此 `db` 改为
`Option<Database>` + 手动 `Drop`。最初我只包了 `open`，测试立刻抓出来了。

### 待拍板（B 类其余：B-6 分页/驱逐 · E2 reindex 分批）

### B-1 · CRC 校验失败时是否拒绝返回数据

| 选项 | 行为 | 代价 | 回滚 |
|---|---|---|---|
| **A**（现状 + v1.6 计数） | 容忍返回，`crc_mismatch_count` 可见 | 坏数据仍会被读出，只是**可观测** | — |
| **B** 严格 | `stored != computed` → 该条不可读 + 记 `last_error` | 需先区分"无 CRC 尾（老格式）"与"校验不匹配（真损坏）"；前者必须继续容忍 | 一行开关 |
| **C** 严格 + 拒绝启动 | 任何校验不匹配 → `open` 失败 | 一条坏 → 全库不可用（用户无法只读其它记录） | 一行开关 |

**技术前提**：`crc::decode_with_crc` 已能算出 `stored`/`computed`，区分 B/C 与老格式
是可行的（`raw.len() < 4` 视为老格式）。**这是取舍，不是能力问题。**

### B-2 · 坏记录（bincode 反序列化失败）如何处置

| 选项 | 行为 | 代价 |
|---|---|---|
| **A**（现状） | `load_all` 用 `?` → **全库打不开**（v1.6 已让错误可定位） | 一条坏记录阻断整个项目 |
| **B** 跳过 + 计数 | 跳过该条，`skipped_records` 计数并在 stats 暴露 | 库能打开，但**必须可见**，否则就是新的静默 |

### B-3 · 截断/空文件导致的静默全失 → **已决（v1.9.0，选 C）**

现状：文件被截断为 0 → `open` 成功、`loaded 0 memories`、`stats.memory_count = 0`、
`last_error = null` —— 与"新项目还没有记忆"完全无法区分。

| 选项 | 行为 | 代价 |
|---|---|---|
| **A** | 不处理 | 风险自担 |
| **B** 状态哨兵 | 数据目录加一个 `.taodb-state`（记录 count + 最后写入时间），open 时对不上即告警 | **改变"单文件零运维"特性**（数据目录多一个文件） |
| **C** 零字节特判 | 仅"文件存在且长度 0"时告警 | 零成本，但覆盖不到部分损坏 |

### B-4 · redb 内部 panic 隔离 → **已决（v1.9.0，实施）**

实测：60 次单页破坏中 **13.3% 触发 redb 内部 panic**；`catch_unwind` 包住完整生命周期
（含 `Store` 的 drop）可 **8/8 拦截、0 逃逸**。

| 选项 | 行为 | 待验证 |
|---|---|---|
| **A** | 不处理（进程崩溃，客户端见连接断开） | — |
| **B** `catch_unwind` | 转成可处理的 `Err` | **拦截后进程内 redb 状态能否继续使用 —— 未测**（探针每轮用独立目录，未回答） |

### B-6 · 容量策略

| 选项 | 行为 |
|---|---|
| **A**（v1.7 已做） | 可见性：`memory_bytes_estimate` 进 stats |
| **B** | 阈值告警（超过 N MB 时 stderr 警告） |
| **C** | 分页/驱逐 —— **会改变 `load_all` 的全量载入设计**，属架构改造 |

### B-8 · schema 版本化（F1 + F2）→ **已决（v1.10.0，选 B「只校验不迁移」）**

bincode 位置编码，加字段即破坏老库兼容（v1.3 已因此把 `supersedes` 绕进独立表）。

| 选项 | 行为 | 代价 |
|---|---|---|
| **A** | 不处理，继续"绕道" | 每次字段变更重复一次绕道 |
| **B** ✅ | `TABLE_META` 存格式声明；open 时**只校验不迁移**（不兼容则明确报错） | 小，但需要一次全库补写声明 |
| **C** | B + 迁移路径 | 大，需要按版本分支的历史结构体 |

**建议**：先做 B-1/B-2（同一件事的两面：**"容忍"必须伴随"可见"，且不能再有全库阻断**），
B-3/B-6 次之，B-8 最后。

---

## 十五、v1.10.0 处置结果 —— B-8 schema 版本化（2026-09-15）

### 动手前的两项前置工作

**(1) 先实测 bincode 的确切行为 —— 不猜。** `examples/codec_probe.rs`：

| 实测项 | 结果 |
|---|---|
| 枚举编码 | **u32 变体索引**（`Constraint=0`/`Narrative=1`/`Supersession=2`）；`#[serde(rename)]` 对 bincode 无效 |
| 尾部追加 8 字节 | **解析成功**（多余字节被静默忽略） |
| 尾部截断 | 报错 `unexpected end of file` |
| 中间插入（20 偏移扫描） | 19 报错 / **1 例静默通过** |
| **枚举中间插入变体** | 索引 1 从 `Narrative` 变成 `Injected`，**零报错** |

**这一步推翻了我原先的预设。** 我原以为"中间插入必然静默误读"，实测是
"19/20 会报错"。但 ⑨ 证明**枚举索引错位 100% 静默** —— 所以结论仍然成立：
**不能寄望于反序列化失败来发现版本不兼容**，只是理由更精确了。
（这就是为什么要扫分布而不是测个例。）

**(2) 顺手发现并修复一个构建阻塞 —— 是我自己引入的。**

`Cargo.toml` 的 `rmcp` 被发布脚本误伤为不存在的 `1.9.0`。见 CHANGELOG `[1.10.0]`
的"构建修复"一节。修法：改回 `1.8.0`（与 `Cargo.lock` 一致），并验证
`cargo build --release --offline` 可通过。

### 处置表

| 项 | 状态 | 落点 |
|---|---|---|
| **B-8（F1）** | ✅ 已修 | `model.rs` 的三个常量 + `enum_layout_is_compatible`；`store.rs` 的 `TABLE_META` / `FormatInfo` / `open_inner` 校验；`mcp.rs` 的 stats 暴露 |
| **B-8（F2）** | ✅ 已修 | 同上 —— 枚举布局指纹 + **允许末尾追加、拒绝中间插入/重排/删除** 的判定规则 |
| 构建阻塞（rmcp） | ✅ 已修 | `Cargo.toml` |

### 设计要点（为什么是"只校验不迁移"）

`DATA_FORMAT_VERSION = 1` 是本版引入的**首个格式声明**。因此：

- **v1.9 及更早写入的库**（无 `format` 键）与**全新库**都无法区分 —— 但二者都等价于
  "格式 1"，因此补写声明即可，**不需要迁移路径**。
- 一旦将来发生不兼容变更，`format` 递增，旧程序会被**拒绝打开**（而不是读错数据）。
- 迁移路径（选项 C）留待真正需要时再做 —— 现在做就是给一个不存在的需求写代码。

**`enum_layout` 的判定是本版的核心设计**：不是比较整串，而是
"`recorded` 中每一对 `名=索引` 必须在 `current` 中存在且索引相同"。
于是"末尾追加变体"（真实历史：v1.2 新增 `Supersession`）被**放行**，
而"中间插入 / 重排 / 删除"被**拒绝**。纯字符串比对，零语义推断。

### 端到端实测（MCP，5 种模式）

| mode | exit | 行为 |
|---|---|---|
| `future-format`（999） | **1** | `拒绝打开：库的数据格式版本为 999，本程序只支持到 1。该库由更新版本的 taodb 写入…（<完整路径>）` |
| `older-format`（0） | **1** | `拒绝打开：…这需要迁移，而当前版本未实现迁移路径…` |
| `foreign-codec` | **1** | `拒绝打开：库的编码为 "bincode-9.9-varint"，本程序按 "bincode-1.3-fixint+crc32" 解释字节流…` |
| `enum-reordered` | **1** | `拒绝打开：枚举布局不兼容 —— 变体 `Narrative` 的索引已变：库内记录为 2，当前代码为 1…` |
| `enum-appended` | **0** | 正常打开（向后兼容，符合设计预期） |

exit=1 时 `initialize` 无响应 —— **优雅退出，不是崩溃**。

### 真库实测（通鉴世界 604 条）

| 轮次 | `origin` | `memory_count` | 其它 |
|---|---|---|---|
| 第 1 次（v1.9 写入的库） | `inferred-legacy` | **604** | 补写声明，**零警告** |
| 第 2 次 | `recorded` | **604** | meta 未被改写（`written_by` 不变） |

`skipped_records=0` · `crc_mismatch_count=0` · `degraded_reason=null` · 门禁 **7/7 PASS**

### 本机制的边界（防不住什么）

**无法保护"旧程序读新库"。** v1.9 及更早的程序不认识 `meta` 表，不会读格式声明。
因此发生**不兼容**变更时，除了递增 `DATA_FORMAT_VERSION`，**还必须同时改表名或文件名** ——
旧程序找不到表/文件时会新建空的，至少不会误读已有数据。本条已写入
`model.rs` 中 `DATA_FORMAT_VERSION` 的文档注释。

### 一个验证过程中的弯路（值得记下）

第一次端到端演练时**五种模式全部"正常打开"**，看起来像校验完全没生效。
根因不是代码 —— 是**我传的路径不对**：我用的是 data 顶层目录，而 MCP 按租户解析到
`users/<user>/projects/<project>/db/taodb.redb`。Rust 工具改的是顶层 `taodb.redb`，
MCP 读的是租户下的那个，**两个不同的文件**。

**教训**：taodb 的 `--data` 是"数据根"，而 `Store::open(path)` 是"具体目录/文件"。
两者语义不同，端到端验证时必须对齐到同一个文件。

### 验收

| 门禁 | 结果 |
|---|---|
| `cargo test` | 220 → **233 passed** |
| fmt / clippy(`-D warnings`) | clean |
| 真实语料发布门禁 | **7/7 PASS** |
| 离线构建 | `cargo build --release --offline` 通过 |
| 真库兼容 | 604 条零影响，零迁移 |

### 剩余待拍板

B-6 分页/驱逐 · E2 `reindex` 分批提交 —— 这两项都涉及架构改造而非修 bug。

---

## 十六、B-6 / E2 的续做判定 —— 用实测回答「值不值得」（2026-09-15）

### 为什么先测量

B-6（分页/驱逐）与 E2（`reindex` 分批）都属**架构改造**：前者会推翻 `load_all` 的
全量载入设计，后者要动事务边界与 v1.4 建立的锁顺序契约。判断它们是否值得做，
关键不在"代码能不能改"，而在**规模天花板在哪** —— 而这一点此前只有静态推断。

新增 `examples/scale_probe.rs`（两段式：先建库、再单独测量，使 `maxrss` 只反映
加载后的常驻内存）。合成数据的关键特征是**容器密度对齐真实语料**：每条记忆带一个
唯一容器，于是 distinct 容器数随条数线性增长（通鉴世界 604 条 → 983 容器 ≈ 1.63 个新容器/条）。

### 实测数据

| 指标 | 10 条 | 604 条（真实语料） | 600 条 | 6000 条（10×） |
|---|---|---|---|---|
| distinct 容器 | 61 | 983 | 877 | 8077 |
| **maxrss** | **7.27 MB** | 12.1 MB | 11.5 MB | 46.9 MB |
| `memory_bytes_estimate` | — | 528 KB | 390 KB | 3.9 MB |
| `recall` p50 | — | **92µs** | 351µs | **3520µs** |
| `anchor` p50 | — | 8µs | 8µs | 80µs |
| `resolve` p50 | — | 68µs | 42µs | 395µs |
| `write-probe×9` p50 | — | 1216µs | 757µs | 7064µs |
| `all()` p50 | — | 212µs | 272µs | 2715µs |
| open（含 `load_all`） | — | — | 12.5 ms | 25.1 ms |

写入每 1000 条的平均单条耗时（合成）：3899 → 3913 → 3817 → 3800 → 4027 → **4427 µs**
—— **基本平坦**，10× 规模下**没有出现 N² 恶化**。

复现：

    cargo run --release --example scale_probe -- write   /tmp/scale-6000 6000
    /usr/bin/time -l cargo run --release --example scale_probe -- measure /tmp/scale-6000 50

### 数据说明三件事

**① 内存边际成本 ≈ 6.6–8.0 KB/条**（基线与两点回归）：
`(46.9−7.27)/6000 = 6.6 KB`（合成）· `(12.1−7.27)/604 = 8.0 KB`（真实，文本更长）。

| 规模 | 常驻内存（外推） |
|---|---|
| 1 万条 | **~73 MB** |
| 3 万条 | ~205 MB |
| 10 万条 | ~670 MB |

**`docs/zh/faq.md` 声明的「1 万条 100MB / 10 万条 1GB」是保守而准确的** —— 实测比文档
还乐观。也就是说：**不存在"文档承诺但做不到"的情况**（与 C2 的 CRC「承诺与实现不符」性质不同）。

**② 召回耗时随规模严格线性**（600 → 6000 条：351 → 3520 µs，**10.0×**）。
外推 1 万条 ≈ 5.9 ms —— 对 LLM agent 而言（单次 LLM 调用是秒级）**无感**。

**③ `memory_bytes_estimate` 严重低估实际内存 —— 本轮唯一值得修的小项。**

| 库 | stats 报 | 实际 maxrss | 低估倍数 |
|---|---|---|---|
| 通鉴世界（604 条） | **528 KB** | 12.1 MB | **23×** |
| 合成（6000 条） | 3.9 MB | 46.9 MB | 12× |

若按 stats 的 528 KB 外推 10 万条会得到 ~88 MB（实际 ~670 MB），**差 8 倍**。
而 `docs/zh/faq.md` 的口径（10KB/条）反而接近实测（6.6–8 KB/条）——
**stats 与文档口径不一致**。该字段本身是"bincode 字节数的下界"，代码注释里也这么写了，
但放在 stats 里会被当作容量依据读。

### 判定

| 项 | 判定 | 依据 |
|---|---|---|
| **B-6 分页/驱逐** | ⛔ **不值得做** | 用户真实场景天花板是 1 万条级（通鉴 1.86 条/回，5000 回 ≈ 9300 条），此时内存 ~73 MB、召回 ~6 ms，**无压力**。而分页/驱逐会推翻 `load_all` 全量载入 —— v1.7 那次 **3.7× 召回提速**正是建立在"全量在内存、零 IO"之上，改造会让**已有收益回退**。 |
| **E2 `reindex` 分批** | ⛔ **不值得做** | `reindex` 是低频维护操作（升级后跑一次）。峰值 2× 在万条级只是 ~150 MB，且为一次性。动事务边界 + v1.4 锁顺序契约的成本远大于收益。 |
| **`memory_bytes_estimate` 口径** | 🟢 **值得做（小）** | 见上 ③。零架构改动 —— 让 stats 同时给出「bincode 下界」与「实测校准的常驻估算」。 |

### 重新评估的触发条件（不是"永不"，而是有明确门槛）

- 单库 > **10 万条**（此时 ~670 MB 内存 + 召回 ~60 ms）
- 一台机器上并行运行几十个项目的库（每库各占 ~70 MB 起）
- taodb 定位从「单项目本地记忆层」扩展为「多租户共享库」

以上任一成立时，B-6 才从"过度设计"变为"真实需求"。在那之前实施它，
属于**为不存在的需求写代码** —— 与 v1.10 拒绝实现"迁移路径"（选项 C）是同一条原则。

---

## 十七、v1.11.0 处置结果 —— 容量估算口径修正（2026-09-15）

依据 §十六 的判定（B-6 / E2 不值得做，唯一值得做的是口径），本版**只做那一项**。

### 处置表

| 项 | 状态 | 落点 |
|---|---|---|
| **`memory_bytes_estimate` 口径** | ✅ 已修 | `store.rs` 新增 `RESIDENT_OVERHEAD_FACTOR` 常量与 `bincode_bytes_estimate()`；`memory_bytes_estimate` 改为常驻口径；`mcp.rs` stats 暴露两者；`docs/zh/faq.md` · `docs/en/faq.md` 同步 |

### 修正效果（真库实测）

| 口径 | 值 | 与实测差 |
|---|---|---|
| 修正前 `memory_bytes_estimate` | **528 KB** | 低估 **9.2×** |
| 修正后 `memory_bytes_estimate` | **5.16 MB** | **偏 7%** |
| 实测净常驻（maxrss 12.1 MB − 基线 7.27 MB） | 4.83 MB | — |

### 系数是怎么定的（可重新标定）

`RESIDENT_OVERHEAD_FACTOR = 10.0` 来自两个实测点：

- 真实语料 604 条：bincode 528 KB → 净常驻 4.83 MB → **9.2×**
- 合成 6000 条：bincode 3.90 MB → 净常驻 39.6 MB → **10.2×**

差额来自 `Vec<Memory>` 的对齐填充、`Vec` 的容量余量、`String` 的独立堆分配与分配器元数据。
**它是经验值**，会随 Rust 版本 / 分配器 / `Memory` 字段结构漂移 —— 常量文档里写了
重新标定方法（跑 `scale_probe` 取两点，用「净常驻 ÷ bincode」更新本值）。

`tests/memory_estimate.rs` 里有一条**精确断言** `resident == disk × 10` ——
将来若调整系数它会失败并强制同步，避免系数悄悄漂移。

### 验收

| 门禁 | 结果 |
|---|---|
| `cargo test` | 233 → **240 passed** |
| fmt / clippy(`-D warnings`) | clean |
| 真实语料门禁 | **7/7 PASS** |
| 离线构建 | `cargo build --release --offline` 通过 |

### 收尾状态

MCP-only 范围内 `SELF_AUDIT_v1.3.md` 的审计项**全部闭环或明确判定**：

- **已闭环**：A1(缓解) · A2 · A3 · B1 · C2 · C3 · A-1~A-4 · D1①/D2 · E1(可见性) ·
  B-1~B-4 · B-8 · 容量估算口径
- **判定不做（含重评门槛）**：B-6 分页/驱逐 · E2 `reindex` 分批
- **超出定义**：HTTP 相关三项 · 语义排序/embedding 类改造

---

## 十八、v1.11.1 处置 —— 构建一致性（2026-09-15）

### 发现

v1.11.0 提交后核对改动清单，注意到 **`Cargo.lock` 不在其中** —— 而它本该随
`Cargo.toml` 的版本号一起变。核查：

    $ sed -n '1031,1032p' Cargo.lock
    name = "taodb"
    version = "1.10.0"          ← 而 Cargo.toml 已是 1.11.0

    $ cargo build --locked
    error: cannot update the lock file because --locked was passed to prevent this

**即 v1.11.0 在 `--locked` 下无法构建。**

### 根因

**依赖图未变时，Cargo 不会主动重写 `Cargo.lock`。** 本次改的只是根包自己的版本号，
依赖集合一个没动 —— 于是 `cargo build` / `cargo test` / `cargo clippy` 全部通过，
lock 里那个过期的版本号一直留着。只有 `--locked`（或 `--frozen`）会检查一致性。

### 修法

    cargo update --offline -p taodb      # 1.10.0 → 1.11.0

### 同一类问题的第二次出现（这才是重点）

| 版本 | 症状 | 根因 |
|---|---|---|
| v1.10.0 | `failed to select a version for the requirement rmcp = "^1.9.0"` | 发布脚本的**无差别字符串替换**误改了依赖版本 |
| v1.11.0 | `cannot update the lock file because --locked was passed` | 改版本号后**未同步 lock** |

**两次都发生在"改版本号"这一步**，且两次都不是"写错代码"，而是"发布流程缺一步校验"。

### 顺带收紧 CI

`.github/workflows/ci.yml` 原来与本地门禁不一致 —— 两处缺口：

| 原配置 | 问题 |
|---|---|
| `cargo test --all-features` | 无 `--locked` —— **本次这类不一致 CI 抓不到** |
| `cargo clippy -- -D warnings` | 无 `--all-targets` —— **覆盖不到 `tests/` 与 `examples/` 的告警** |
| `cargo fmt --check` | 未指定 `--all` |

已改为与本地一致的三条：

    cargo test --all-features --locked
    cargo clippy --all-features --all-targets --locked -- -D warnings
    cargo fmt --all -- --check

（需 push 后才在 GitHub 生效 —— 当前 `main` 与全部 tag 仍在本地。）

### 版本号变更后的自检清单（固化到项目记忆）

1. `sed -n '3p;28p' Cargo.toml` —— 确认 `[package] version` 与依赖版本**未被连带修改**
2. `cargo update --offline -p taodb` —— 同步 lock 里的根包版本
3. `cargo test --all-features --locked` —— 验证 lock / manifest 一致
4. `cargo fmt --all -- --check` + `cargo clippy --all-features --all-targets -- -D warnings`

### 验收

| 命令（与 CI 完全一致） | 结果 |
|---|---|
| `cargo test --all-features --locked` | **240 passed** |
| `cargo clippy --all-features --all-targets --locked` | clean |
| `cargo fmt --all -- --check` | clean |
