//! 存储层 — redb + 时间索引
//!
//! 表:
//!   memories  — key=ULID, value=CRC(bincode(Memory))
//!   timeline  — key=time_ns_BE+ULID, value=ULID (按时间排序)
//!
//! 存: put(memory)
//! 取: get_by_id(id) / recent(n) / time_range(from, to, limit)

use crate::model::{CODEC_ID, DATA_FORMAT_VERSION, ENUM_LAYOUT, Memory, potential_energy, potential_energy_narrative};
use anyhow::{Context, Result};
use parking_lot::RwLock;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const TABLE_MEMORIES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("memories");
const TABLE_TIMELINE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("timeline");
/// 感官索引 — impression → ULID列表
/// Proust: 感官触发召回 — "涩"激活所有共享涩感的记忆
const TABLE_SENSE_INDEX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("sense_index");
/// 失效指向索引 (v1.2) — key=被取代的记忆 id, value=supersession 记忆 id
const TABLE_SUPERSESSION: TableDefinition<&[u8], &[u8]> = TableDefinition::new("supersession");
/// 格式元信息表 (v1.10 · B-8) — 声明这个库的字节布局属于哪个版本。
///
/// 存在意义：bincode 是位置编码，**字节流里没有任何自描述信息**
/// （实测清单见 `model.rs` 中 `DATA_FORMAT_VERSION` 的文档）。
/// 没有这张表，一个"用错版本的程序"可能在**零报错**的情况下读出错位的数据。
const TABLE_META: TableDefinition<&[u8], &[u8]> = TableDefinition::new("meta");

/// meta 表键：数据格式版本（u32 的十进制文本）
const META_FORMAT: &str = "format";
/// meta 表键：编码标识
const META_CODEC: &str = "codec";
/// meta 表键：写入该元信息的 taodb 版本
const META_WRITTEN_BY: &str = "written_by";
/// meta 表键：写入时间（纳秒，仅供人查看）
const META_WRITTEN_AT: &str = "written_at";
/// meta 表键：枚举布局指纹
const META_ENUM_LAYOUT: &str = "enum_layout";

/// 库的数据格式元信息（v1.10 · B-8）。`open` 时读出或补写，之后只读。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormatInfo {
    /// 库内记录的数据格式版本
    pub format: u32,
    /// 编码标识（`model::CODEC_ID`）
    pub codec: String,
    /// 写入该元信息的 taodb 版本
    pub written_by: String,
    /// 元信息来源：`"recorded"`（库内原本就有）| `"inferred-legacy"`（本版补写）
    pub origin: String,
}

pub struct Store {
    /// redb 句柄。用 `Option` 包装是为了在 `Drop` 中**手动**释放 ——
    /// `Database::drop` 会做清理写回，在损坏的库上可能 panic（见 `impl Drop`）。
    db: Option<Database>,
    cache: RwLock<Vec<Memory>>,
    /// 最近一次被吞掉的存储层错误（v1.4）。
    ///
    /// 只读路径历史上用 `Err(_) => return vec![]` 静默吞错 ——
    /// **库损坏与"没有数据"长得一模一样**。这里把错误留下来，由 `taodb_stats` 暴露。
    last_error: RwLock<Option<String>>,
    /// 会话内的召回增强（v1.4）—— **不写入 `potential_energy`**。
    ///
    /// v1.3 及更早把 boost 直接加到 `Memory::potential_energy` 上，导致两个问题：
    ///   1. 内存里的 pe 与磁盘长期不等（boost 从未持久化）
    ///   2. decay 的 `max(raw, max(ef, current))` 把 boost 钉住 → **能量只涨不跌**
    ///
    /// 现在 boost 是独立会话态，`pe` 永远是公式值（disk == cache）。
    recall_boost: RwLock<std::collections::HashMap<String, f32>>,
    /// 数据库文件路径 —— 用于给 open / 加载失败的错误补上**定位信息**（v1.6）。
    ///
    /// 此前 `Store::open` 失败只抛出裸的 `I/O error: invalid data`，
    /// 既不含文件路径，也不含"失败在第几条"。`SECURITY.md` 把
    /// *redb / storage-corruption bugs* 列为 In scope，诊断信息是其一部分。
    db_path: PathBuf,
    /// CRC32 校验失败计数（v1.6）。
    ///
    /// `SECURITY.md` §Design Notes 承诺 *"mismatches return a corruption error
    /// rather than silently returning bad data"*。为保持老库（无 CRC 尾）可读，
    /// 解码仍是容忍式的，但**失败必须可见** —— 计数由
    /// `taodb_stats.crc_mismatch_count` 暴露。
    crc_mismatch_count: AtomicUsize,
    /// 容器引用计数（v1.7 D2）—— key = 容器名，value = 引用它的记忆条数。
    ///
    /// `matching_containers` 此前**每次调用都遍历全库**重建容器集合：
    /// 写路径每条记忆的每个容器要调 2 次（`normalize_container_for_write` +
    /// `sibling_containers`），一条 9 容器的记忆 = **18 次全库扫描**。
    /// 604 条库实测单条落盘的容器探测耗时 **2.5ms**。
    /// 改为增量维护后为 O(distinct 容器数)，且与库内记忆数解耦。
    container_counts: RwLock<HashMap<String, usize>>,
    /// 因损坏而未加载的记录数（v1.7 B-2）。
    ///
    /// 此前 `load_all` 在反序列化失败时用 `?` 上抛 —— **一条坏记录 = 全库打不开**。
    /// 现在改为跳过并计数：库能打开，但**跳过必须可见**（stderr + `last_error` +
    /// `taodb_stats.skipped_records`），否则就是换了一种静默。
    skipped_records: AtomicUsize,
    /// 启动时检测到的降级原因（v1.9 B-3）。
    ///
    /// 目前只有一种情形：**库文件存在但长度为 0**。
    /// 实测：全新库即使从未写入也有 **1 MB** 初始结构（redb 的页布局），
    /// 因此 0 字节只可能是被截断 / 清空。而 redb 会把空文件**当作新库初始化**
    /// （`Builder::create` 的文档明说），于是打开后 `loaded 0 memories`、
    /// `memory_count = 0`，与"这个项目还没有记忆"**完全无法区分**。
    ///
    /// 本字段让这种"静默全失"变得可见 —— 由 `taodb_stats.degraded_reason` 暴露。
    degraded_reason: RwLock<Option<String>>,
    /// 库的数据格式元信息（v1.10 · B-8）。`open` 时确定，之后不变。
    format_info: FormatInfo,
}

fn timeline_key(time_ns: i64, id: &str) -> Vec<u8> {
    let mut k = Vec::with_capacity(8 + id.len());
    k.extend_from_slice(&time_ns.to_be_bytes());
    k.extend_from_slice(id.as_bytes());
    k
}

fn timeline_start(time_ns: i64) -> Vec<u8> {
    let mut k = Vec::with_capacity(8);
    k.extend_from_slice(&time_ns.to_be_bytes());
    k
}

fn timeline_end(time_ns: i64) -> Vec<u8> {
    let mut k = Vec::with_capacity(9);
    k.extend_from_slice(&time_ns.to_be_bytes());
    k.push(0xff);
    k
}

/// 常驻内存相对 bincode 字节数的经验系数（v1.11）。
///
/// 实测来源（2026-09-15，`examples/scale_probe.rs`，可复现）：
///   · 真实语料 604 条：bincode 528 KB → 净常驻 4.83 MB → **9.2×**
///   · 合成 6000 条：  bincode 3.90 MB → 净常驻 39.6 MB → **10.2×**
///
/// 差额来自 `Vec<Memory>` 的对齐填充、`Vec` 的容量余量、`String` 的独立堆分配
/// 与分配器元数据。取 10 作为居中值。
///
/// ⚠️ 这是**经验值**，会随 Rust 版本 / 分配器 / `Memory` 字段结构变化而漂移。
/// 只用于容量预判与阈值告警；精确数字以进程 RSS 为准。
/// 重新标定方法：跑 `scale_probe` 取两个规模点，用「净常驻 ÷ bincode」更新本值。
const RESIDENT_OVERHEAD_FACTOR: f64 = 10.0;

impl Store {
    /// 库的数据格式元信息（v1.10 · B-8）。
    ///
    /// `origin` 为 `"inferred-legacy"` 表示：打开时该库尚无格式声明
    /// （由 v1.9 及更早的 taodb 写入），本版已补写。由 `taodb_stats` 暴露。
    pub fn format_info(&self) -> &FormatInfo {
        &self.format_info
    }

    /// 取 redb 句柄（`Drop` 之外恒为 `Some`）。
    fn db(&self) -> &Database {
        self.db.as_ref().expect("taodb: db 已释放")
    }

    /// 打开（或创建）一个库。
    ///
    /// **本方法不会 panic** —— 内部的存储层崩溃会被拦截并转成 `Err`（v1.9 B-4）。
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        // v1.9（B-4）：redb 在遇到部分损坏时会走 `unreachable!()` **直接 panic**
        // （60 次单页破坏实测 **8~13%**）。若不拦截，MCP 进程会崩溃退出，
        // 客户端只看到连接断开，完全拿不到"库已损坏"这个信息。
        //
        // 前置评估（`examples/panic_recovery_probe.rs`，60 次）：
        //   · 拦截后健康库仍可读写 —— 5/5 成功，0 失败
        //   · 反复 panic 无文件描述符泄漏（9 → 9）
        //   · 再次打开同一个坏库行为一致（内部状态未被污染）
        //
        // 已知局限：若 panic 发生在 redb 更深的内部状态里，unwind 期间的 `Drop`
        // 可能再次 panic（double panic → abort）。实测未出现，但无法排除。
        // 这里是**隔离**而非修复 —— `unreachable!()` 属 redb 上游问题。
        // 隔离期间临时静音 panic hook：否则 stderr 会出现
        // `thread 'main' panicked at ...`，让读日志的人以为 taodb 自己崩了 ——
        // 而实际上这正是被拦截下来的存储层崩溃，信息已收进返回的 Err。
        //
        // 竞态限制：panic hook 是**进程级**的。若恰好在此期间其它线程 panic，
        // 其输出会被静音（unwind 行为不受影响）。`Store::open` 是单线程短调用，
        // 且 open 期间 taodb 不派生线程，因此窗口可忽略。
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Self::open_inner(&path)));
        std::panic::set_hook(prev_hook);

        match outcome {
            Ok(result) => result,
            Err(payload) => {
                let detail = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "未知原因".into());
                // 给出**实际的库文件路径**（open_inner 会把它拼在 base 目录下），
                // 而不是调用方传入的目录 —— 否则用户拿到的路径无法直接定位文件。
                let db_file = if path.is_dir() {
                    path.join("taodb.redb")
                } else {
                    path.clone()
                };
                Err(anyhow::anyhow!(
                    "打开 taodb 数据库时存储层内部崩溃（已拦截，进程未退出）：{}\n  详情：{detail}\n  这通常意味着库文件已损坏。请从备份恢复，或运行 `taodb` 的诊断工具定位。",
                    db_file.display()
                ))
            }
        }
    }

    /// [`Store::open`] 的实现体（不含 panic 隔离层）。
    fn open_inner(base: &Path) -> Result<Self> {
        if !base.exists() {
            std::fs::create_dir_all(base).with_context(|| format!("创建 taodb 数据目录失败：{}", base.display()))?;
        }
        let db_path = if base.is_dir() {
            base.join("taodb.redb")
        } else {
            base.to_path_buf()
        };
        // v1.9（B-3）：在 redb 把空文件当作新库初始化**之前**检测 —— 之后文件就非空了。
        let degraded_reason: Option<String> = match std::fs::metadata(&db_path) {
            Ok(meta) if meta.len() == 0 => Some(format!(
                "数据库文件存在但长度为 0（{}）。正常库即使从未写入也有 MB 级初始结构，0 字节通常意味着文件被截断或清空；redb 会把它当作新库初始化，因此本次将按「空库」运行。若这里本应有数据，请从备份恢复。",
                db_path.display()
            )),
            _ => None,
        };
        if let Some(reason) = &degraded_reason {
            eprintln!("[taodb] 警告：{reason}");
        }

        // v1.6: 每一步失败都带上库路径 —— 此前只有裸的 "I/O error: invalid data"
        let db = Database::create(&db_path).with_context(|| {
            format!(
                "打开 taodb 数据库失败：{}\n  可能原因：文件已损坏、被其它 taodb 进程占用、或路径不可写。",
                db_path.display()
            )
        })?;
        {
            let txn = db
                .begin_write()
                .with_context(|| format!("开启写事务失败：{}", db_path.display()))?;
            for table in ["memories", "timeline", "sense_index", "supersession", "meta"] {
                let opened = match table {
                    "memories" => txn.open_table(TABLE_MEMORIES).map(|_| ()),
                    "timeline" => txn.open_table(TABLE_TIMELINE).map(|_| ()),
                    "sense_index" => txn.open_table(TABLE_SENSE_INDEX).map(|_| ()),
                    "supersession" => txn.open_table(TABLE_SUPERSESSION).map(|_| ()),
                    _ => txn.open_table(TABLE_META).map(|_| ()),
                };
                opened.with_context(|| format!("打开表 {table} 失败（库可能已损坏）：{}", db_path.display()))?;
            }
            txn.commit()
                .with_context(|| format!("初始化表结构失败：{}", db_path.display()))?;
        }

        // ── v1.10（B-8）：数据格式版本校验 ──
        //
        // 时机很关键：必须在 `load_all` **之前**。格式不兼容时，用错误的布局
        // 去解释字节流本身就是危险的 —— 应当在读入任何数据之前就拒绝。
        let format_info = {
            let txn = db
                .begin_write()
                .with_context(|| format!("开启格式校验写事务失败：{}", db_path.display()))?;
            let info = {
                let mut meta = txn
                    .open_table(TABLE_META)
                    .with_context(|| format!("打开表 meta 失败：{}", db_path.display()))?;

                // 读（每个借用都在语句内结束，不跨越后面的 insert）
                let read = |table: &mut redb::Table<&[u8], &[u8]>, key: &str| -> Option<String> {
                    table
                        .get(key.as_bytes())
                        .ok()
                        .flatten()
                        .and_then(|v| std::str::from_utf8(v.value()).ok().map(str::to_string))
                };
                let recorded_format = read(&mut meta, META_FORMAT);
                let recorded_codec = read(&mut meta, META_CODEC);
                let recorded_layout = read(&mut meta, META_ENUM_LAYOUT);

                match recorded_format {
                    // 没有格式声明 —— v1.9 及更早写入的库，或全新库。
                    // 二者无法区分，但都不影响：`DATA_FORMAT_VERSION` 恰好是首个版本，
                    // 因此"未声明"与"声明为 1"等价。补写之后即成为显式声明。
                    None => {
                        let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
                        let writer = env!("CARGO_PKG_VERSION");
                        let entries: [(&str, String); 5] = [
                            (META_FORMAT, DATA_FORMAT_VERSION.to_string()),
                            (META_CODEC, CODEC_ID.to_string()),
                            (META_WRITTEN_BY, writer.to_string()),
                            (META_WRITTEN_AT, now.to_string()),
                            (META_ENUM_LAYOUT, ENUM_LAYOUT.to_string()),
                        ];
                        for (k, v) in entries {
                            meta.insert(k.as_bytes(), v.as_bytes())
                                .with_context(|| format!("写入格式元信息 {k} 失败：{}", db_path.display()))?;
                        }
                        FormatInfo {
                            format: DATA_FORMAT_VERSION,
                            codec: CODEC_ID.to_string(),
                            written_by: writer.to_string(),
                            origin: "inferred-legacy".to_string(),
                        }
                    }
                    Some(v) => {
                        let where_ = db_path.display();
                        let fmt: u32 = v
                            .trim()
                            .parse()
                            .map_err(|_| anyhow::anyhow!("库内记录的数据格式版本无法解析：{v:?}（{where_}）"))?;
                        if fmt > DATA_FORMAT_VERSION {
                            return Err(anyhow::anyhow!(
                                "拒绝打开：库的数据格式版本为 {fmt}，本程序只支持到 {DATA_FORMAT_VERSION}。\
                                 该库由更新版本的 taodb 写入，请升级 taodb 后再打开（{where_}）。"
                            ));
                        }
                        if fmt < DATA_FORMAT_VERSION {
                            return Err(anyhow::anyhow!(
                                "拒绝打开：库的数据格式版本为 {fmt}，本程序支持 {DATA_FORMAT_VERSION}。\
                                 这需要迁移，而当前版本未实现迁移路径（{where_}）。"
                            ));
                        }
                        if let Some(c) = &recorded_codec
                            && c != CODEC_ID
                        {
                            return Err(anyhow::anyhow!(
                                "拒绝打开：库的编码为 {c:?}，本程序按 {CODEC_ID:?} 解释字节流。\
                                 编码不同则字节无法可靠解读（{where_}）。"
                            ));
                        }
                        if let Some(l) = &recorded_layout {
                            crate::model::enum_layout_is_compatible(l, ENUM_LAYOUT)
                                .map_err(|e| anyhow::anyhow!("拒绝打开：枚举布局不兼容 —— {e}（{where_}）"))?;
                        }
                        FormatInfo {
                            format: fmt,
                            codec: recorded_codec.unwrap_or_else(|| "(未记录)".to_string()),
                            written_by: read(&mut meta, META_WRITTEN_BY).unwrap_or_else(|| "(未记录)".to_string()),
                            origin: "recorded".to_string(),
                        }
                    }
                }
            };
            txn.commit()
                .with_context(|| format!("提交格式元信息失败：{}", db_path.display()))?;
            info
        };

        let store = Self {
            db: Some(db),
            cache: RwLock::new(Vec::new()),
            recall_boost: RwLock::new(std::collections::HashMap::new()),
            last_error: RwLock::new(None),
            db_path,
            crc_mismatch_count: AtomicUsize::new(0),
            container_counts: RwLock::new(HashMap::new()),
            skipped_records: AtomicUsize::new(0),
            degraded_reason: RwLock::new(degraded_reason),
            format_info,
        };
        store.load_all()?;
        Ok(store)
    }

    /// 载入全库到内存 cache。
    ///
    /// v1.6：失败时给出**可定位**的错误 —— 库路径、已成功加载条数、失败在第几条、
    /// 该条记录的 key 与字节数、CRC 是否通过。此前只有一个裸的
    /// `I/O error: invalid data`。
    fn load_all(&self) -> Result<()> {
        let path = self.db_path.display().to_string();
        let txn = self
            .db()
            .begin_read()
            .with_context(|| format!("开启读事务失败：{path}"))?;
        let table = txn
            .open_table(TABLE_MEMORIES)
            .with_context(|| format!("打开表 memories 失败（库可能已损坏）：{path}"))?;
        let mut cache = self.cache.write();
        let mut index = 0usize;
        let mut mismatched = 0usize;
        let mut skipped = 0usize;
        let iter = table
            .iter()
            .with_context(|| format!("扫描表 memories 失败（库可能已损坏）：{path}"))?;
        for item in iter {
            let (key, val) =
                item.with_context(|| format!("读取第 {index} 条记录失败（已成功加载 {} 条）：{path}", cache.len()))?;
            let record = val.value();
            let key_str = String::from_utf8_lossy(key.value()).to_string();
            let (raw, status) = crate::crc::decode_checked(record);

            match status {
                crate::crc::CrcStatus::Corrupted => {
                    // v1.7（B-1）：含校验尾但校验不匹配 ⇒ 数据损坏，**不加载**。
                    // 兑现 SECURITY.md "不静默返回坏数据"的承诺。
                    mismatched += 1;
                    skipped += 1;
                    eprintln!(
                        "[taodb] 跳过损坏记录（CRC32 校验失败）：{path}\n  record key = {key_str}\n  字节数 = {}",
                        record.len()
                    );
                    *self.last_error.write() = Some(format!(
                        "load_all: 跳过 1 条 CRC32 校验失败的记录（record key = {key_str}）"
                    ));
                    index += 1;
                    continue;
                }
                crate::crc::CrcStatus::Legacy => {
                    // 短于 4 字节，不可能含校验尾 —— 无法校验，按兼容策略放行
                }
                crate::crc::CrcStatus::Verified => {}
            }

            let mem: Memory = match bincode::deserialize(&raw) {
                Ok(m) => m,
                Err(e) => {
                    // v1.7（B-2）：反序列化失败 ⇒ 跳过并计数，不再阻断全库
                    skipped += 1;
                    eprintln!(
                        "[taodb] 跳过无法解析的记录：{path}\n  record key = {key_str}\n  字节数 = {}（CRC 校验{}）\n  原因：{e}",
                        raw.len(),
                        if status == crate::crc::CrcStatus::Verified {
                            "通过"
                        } else {
                            "不适用"
                        }
                    );
                    *self.last_error.write() = Some(format!(
                        "load_all: 跳过 1 条无法反序列化的记录（record key = {key_str}）：{e}"
                    ));
                    index += 1;
                    continue;
                }
            };
            cache.push(mem);
            index += 1;
        }
        if mismatched > 0 {
            self.crc_mismatch_count.store(mismatched, Ordering::Relaxed);
        }
        if skipped > 0 {
            self.skipped_records.store(skipped, Ordering::Relaxed);
            eprintln!(
                "[taodb] 警告：{skipped}/{index} 条记录因损坏被**跳过**（{path}），已加载 {} 条。\n        详情见 taodb_stats.skipped_records 与 last_error。",
                cache.len()
            );
            if skipped * 2 > index {
                eprintln!("[taodb] 提示：跳过比例超过一半 —— 若这是 v1.0 之前的旧库，可能整体缺少 CRC 校验尾。");
            }
        }
        // v1.7(D2): 打开时一次性建立容器引用计数，之后由 put/forget 增量维护
        {
            let mut cc = self.container_counts.write();
            cc.clear();
            for mem in cache.iter() {
                for c in &mem.space.containers {
                    *cc.entry(c.clone()).or_insert(0) += 1;
                }
            }
        }
        eprintln!("loaded {} memories", cache.len());
        Ok(())
    }

    pub fn put(&self, mem: &Memory) -> Result<()> {
        let raw = bincode::serialize(mem)?;
        let with_crc = crate::crc::encode_with_crc(&raw);
        let txn = self.db().begin_write()?;
        {
            let mut table = txn.open_table(TABLE_MEMORIES)?;
            table.insert(mem.id.to_string().as_bytes(), with_crc.as_slice())?;
            let mut tl = txn.open_table(TABLE_TIMELINE)?;
            tl.insert(
                timeline_key(mem.time.absolute_ns, &mem.id.to_string()).as_slice(),
                mem.id.to_string().as_bytes(),
            )?;
            // P1-2: update sense_index atomically within the same transaction
            if !mem.senses.is_empty() {
                let mut si = txn.open_table(TABLE_SENSE_INDEX)?;
                for sense in &mem.senses {
                    let key = sense.impression.as_bytes();
                    let mut existing: Vec<String> = if let Ok(Some(val)) = si.get(key) {
                        bincode::deserialize(val.value()).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let mem_id = mem.id.to_string();
                    if !existing.contains(&mem_id) {
                        existing.push(mem_id);
                        let encoded = bincode::serialize(&existing)?;
                        si.insert(key, encoded.as_slice())?;
                    }
                }
            }
        }
        txn.commit()?;
        // v1.7(D2): 同步维护容器引用计数 —— 覆盖写入时须先减掉旧版本的引用。
        // 锁不嵌套（先释放 cache 写锁，再动计数锁），避免任何锁顺序风险。
        let old_containers: Option<Vec<String>> = {
            let mut cache = self.cache.write();
            let old = cache
                .iter()
                .find(|m| m.id == mem.id)
                .map(|m| m.space.containers.clone());
            if let Some(existing) = cache.iter_mut().find(|m| m.id == mem.id) {
                *existing = mem.clone();
            } else {
                cache.push(mem.clone());
            }
            old
        };
        if let Some(old) = old_containers {
            self.dec_container_refs(&old);
        }
        self.inc_container_refs(&mem.space.containers);
        Ok(())
    }

    /// 增加容器引用计数（v1.7 D2）。
    fn inc_container_refs(&self, containers: &[String]) {
        if containers.is_empty() {
            return;
        }
        let mut cc = self.container_counts.write();
        for c in containers {
            *cc.entry(c.clone()).or_insert(0) += 1;
        }
    }

    /// 减少容器引用计数，归零即从集合移除（v1.7 D2）。
    fn dec_container_refs(&self, containers: &[String]) {
        if containers.is_empty() {
            return;
        }
        let mut cc = self.container_counts.write();
        for c in containers {
            if let Some(n) = cc.get_mut(c) {
                *n -= 1;
                if *n == 0 {
                    cc.remove(c);
                }
            }
        }
    }

    pub fn get_by_id(&self, id: &str) -> Option<Memory> {
        let txn = match self.db().begin_read() {
            Ok(t) => t,
            Err(e) => {
                self.record_error("get_by_id/begin_read", e);
                return None;
            }
        };
        let table = match txn.open_table(TABLE_MEMORIES) {
            Ok(t) => t,
            Err(e) => {
                self.record_error("get_by_id/open_table", e);
                return None;
            }
        };
        match table.get(id.as_bytes()) {
            Ok(Some(val)) => {
                let (data, status) = crate::crc::decode_checked(val.value());
                if status == crate::crc::CrcStatus::Corrupted {
                    // v1.7（B-1）：校验不匹配 ⇒ **不返回数据**（兑现 SECURITY.md 承诺）
                    self.crc_mismatch_count.fetch_add(1, Ordering::Relaxed);
                    self.record_error(
                        "get_by_id/crc",
                        format!("记忆 {id} 的 CRC32 校验失败，已按损坏处理（不返回数据）"),
                    );
                    return None;
                }
                match bincode::deserialize(&data) {
                    Ok(m) => Some(m),
                    Err(e) => {
                        self.record_error("get_by_id/deserialize", e);
                        None
                    }
                }
            }
            Ok(None) => None,
            Err(e) => {
                self.record_error("get_by_id/get", e);
                None
            }
        }
    }

    /// 按时间范围查询记忆 ID（O(log n + k)）
    pub fn time_range(&self, from_ns: i64, to_ns: i64, limit: usize) -> Vec<String> {
        let txn = match self.db().begin_read() {
            Ok(t) => t,
            Err(e) => {
                self.record_error("time_range/begin_read", e);
                return vec![];
            }
        };
        let table = match txn.open_table(TABLE_TIMELINE) {
            Ok(t) => t,
            Err(e) => {
                self.record_error("time_range/open_table", e);
                return vec![];
            }
        };
        let start = timeline_start(from_ns);
        let end = timeline_end(to_ns);
        let mut ids = Vec::new();
        match table.range(start.as_slice()..end.as_slice()) {
            Ok(range) => {
                for item in range {
                    if ids.len() >= limit {
                        break;
                    }
                    if let Ok((_, val)) = item
                        && let Ok(s) = std::str::from_utf8(val.value())
                    {
                        ids.push(s.to_string());
                    }
                }
            }
            Err(e) => self.record_error("time_range/range", e),
        }
        ids
    }

    /// 回忆增强（重巩固）：被 recall 触发的记忆在本**会话内**获得能量加成。
    ///
    /// v1.4 起不再改写 `Memory::potential_energy` —— 加成存在独立会话态里，
    /// 由 [`Store::effective_energy`] 在打分时叠加。这样：
    ///   - 持久化的 `pe` 永远是公式值，`disk == cache`
    ///   - `decay` 只按公式重算，**不再被历史加成钉住**
    ///   - 加成不跨会话（v1.3 的 `flush_energy` 从未被调用过，本就等价于此）
    pub fn boost_energy(&self, ids: &[String], delta: f32) {
        let mut boost = self.recall_boost.write();
        for id in ids {
            let e = boost.entry(id.clone()).or_insert(0.0);
            *e = f32::min(*e + delta, 1.0);
        }
    }

    /// 会话内有效能量 = 持久化的 `potential_energy` + 本次会话的召回加成（上限 1.0）。
    ///
    /// 召回打分、`min_energy` 过滤、`why` 展示都应使用本方法；直接读
    /// `Memory::potential_energy` 会漏掉未持久化的会话加成。
    pub fn effective_energy(&self, id: &str, potential_energy: f32) -> f32 {
        let delta = self.recall_boost.read().get(id).copied().unwrap_or(0.0);
        f32::min(potential_energy + delta, 1.0)
    }

    /// 清空会话内的召回加成（测试与长会话重置用）。
    pub fn clear_recall_boost(&self) {
        self.recall_boost.write().clear();
    }

    /// 返回高能记忆（不限时间，potential_energy > min_energy）
    pub fn energy_range(&self, min_energy: f32, limit: usize) -> Vec<Memory> {
        // v1.4: 过滤按"会话内有效能量"，与 recall 打分口径一致
        let boost = self.recall_boost.read();
        let cache = self.cache.read();
        cache
            .iter()
            .filter(|m| {
                let delta = boost.get(&m.id.to_string()).copied().unwrap_or(0.0);
                f32::min(m.potential_energy + delta, 1.0) > min_energy
            })
            .take(limit)
            .cloned()
            .collect()
    }

    /// 返回最近 N 条记忆（从 cache 尾部取，O(1)）
    pub fn indexed_recent(&self, n: usize) -> Vec<Memory> {
        let cache = self.cache.read();
        let len = cache.len();
        if len == 0 {
            return vec![];
        }
        let start = len.saturating_sub(n);
        let mut result: Vec<Memory> = cache[start..].to_vec();
        result.reverse(); // 最近在前
        result
    }

    /// 返回时空窗口内的记忆（带 limit）
    pub fn window_memories(&self, seed_ids: &HashSet<String>, days: i64, limit: usize) -> Vec<Memory> {
        let mut result = Vec::new();
        let mut seen: HashSet<String> = seed_ids.iter().cloned().collect();

        // 先加种子
        for id in seed_ids {
            if let Some(m) = self.get_by_id(id) {
                seen.insert(id.clone());
                result.push(m);
            }
        }

        // 按时间范围扫描
        let txn = match self.db().begin_read() {
            Ok(t) => t,
            Err(e) => {
                self.record_error("window_memories/begin_read", e);
                return result;
            }
        };
        let table = match txn.open_table(TABLE_TIMELINE) {
            Ok(t) => t,
            Err(e) => {
                self.record_error("window_memories/open_table", e);
                return result;
            }
        };

        // 从种子的时间范围扫描
        for seed_id in seed_ids {
            if result.len() >= limit {
                break;
            }
            if let Some(seed) = self.get_by_id(seed_id) {
                let from = seed.time.absolute_ns - days * 86400 * 1_000_000_000_i64;
                let to = seed.time.absolute_ns + days * 86400 * 1_000_000_000_i64;
                if let Ok(range) = table.range(timeline_start(from).as_slice()..timeline_end(to).as_slice()) {
                    for item in range {
                        if result.len() >= limit {
                            break;
                        }
                        if let Ok((_, val)) = item
                            && let Ok(s) = std::str::from_utf8(val.value())
                            && !seen.contains(s)
                        {
                            seen.insert(s.to_string());
                            if let Some(m) = self.get_by_id(s) {
                                result.push(m);
                            }
                        }
                    }
                }
            }
        }
        result
    }

    /// 从 cache 取指定 ID 的记忆（O(n) 扫描，用于小量读取）
    pub fn get_cached(&self, id: &str) -> Option<Memory> {
        self.cache.read().iter().find(|m| m.id.to_string() == id).cloned()
    }

    pub fn all(&self) -> Vec<Memory> {
        self.cache.read().clone()
    }

    /// 在**不拷贝全库**的前提下访问 cache（v1.7 D1①）。
    ///
    /// `all()` 会把整个库深拷贝成 `Vec<Memory>`（604 条实测 185µs），而多数
    /// 调用方只是"过滤 + 取少量结果"。本方法把闭包放进读锁内执行，
    /// 只对真正命中的条目做 clone。
    ///
    /// **约束**：闭包内不得调用任何会获取 `cache` 写锁的方法（`put` / `forget` /
    /// `decay_all` / `backfill_*` 等），否则死锁。只读方法（`get_cached` 除外，
    /// 它自己会拿读锁 —— 读锁可重入性由 `parking_lot` 保证，但请避免嵌套）。
    ///
    /// 需要 owned 的全量副本时仍用 [`Store::all`]。
    pub fn with_cache<R>(&self, f: impl FnOnce(&[Memory]) -> R) -> R {
        let guard = self.cache.read();
        f(&guard)
    }

    // ── 感官索引 (Proust: involuntary sensory-triggered recall) ──

    /// 用感官锚点查询共享记忆的 ID 列表
    pub fn get_ids_by_senses(&self, impressions: &[String], limit: usize) -> Vec<String> {
        let txn = match self.db().begin_read() {
            Ok(t) => t,
            Err(e) => {
                self.record_error("get_ids_by_senses/begin_read", e);
                return vec![];
            }
        };
        let table = match txn.open_table(TABLE_SENSE_INDEX) {
            Ok(t) => t,
            Err(e) => {
                self.record_error("get_ids_by_senses/open_table", e);
                return vec![];
            }
        };
        let mut seen = HashSet::new();
        let mut results = Vec::new();
        for imp in impressions {
            if results.len() >= limit {
                break;
            }
            if let Ok(Some(val)) = table.get(imp.as_bytes()) {
                // Value is bincode-encoded Vec<String> of ULIDs
                if let Ok(ids) = bincode::deserialize::<Vec<String>>(val.value()) {
                    for id in ids {
                        if results.len() >= limit {
                            break;
                        }
                        if seen.insert(id.clone()) {
                            results.push(id);
                        }
                    }
                }
            }
        }
        results
    }

    /// 更新感官索引 — 为每个 impression 添加 memory ID
    pub fn update_sense_index(&self, mem: &Memory) -> Result<()> {
        if mem.senses.is_empty() {
            return Ok(());
        }
        let txn = self.db().begin_write()?;
        let mut table = txn.open_table(TABLE_SENSE_INDEX)?;
        for sense in &mem.senses {
            let key = sense.impression.as_bytes();
            let mut existing: Vec<String> = if let Ok(Some(val)) = table.get(key) {
                bincode::deserialize(val.value()).unwrap_or_default()
            } else {
                Vec::new()
            };
            let mem_id = mem.id.to_string();
            if !existing.contains(&mem_id) {
                existing.push(mem_id);
                let encoded = bincode::serialize(&existing)?;
                table.insert(key, encoded.as_slice())?;
            }
        }
        drop(table);
        txn.commit()?;
        Ok(())
    }

    /// 按感官触发查询完整 Memory (按匹配感官数量 + 时间邻接排序)
    pub fn sensory_recall(&self, impressions: &[String], top_k: usize, narrative_span_days: i64) -> Vec<Memory> {
        let mut memories: Vec<Memory> = Vec::new();
        let mut seen = HashSet::new();
        // 按感官匹配数降序排列 impressions — 更多记忆共享的感官权重更高
        for imp in impressions {
            if memories.len() >= top_k * 2 {
                break;
            }
            let ids = self.get_ids_by_senses(std::slice::from_ref(imp), 100);
            for id in ids {
                if memories.len() >= top_k * 2 {
                    break;
                }
                if seen.insert(id.clone())
                    && let Some(mem) = self.get_by_id(&id)
                {
                    // 应用叙事时间窗过滤
                    if narrative_span_days > 0 {
                        let anchor = self.latest_time();
                        let span_ns = narrative_span_days * 86400 * 1_000_000_000_i64;
                        let dist = (mem.time.absolute_ns - anchor).abs();
                        if dist > span_ns {
                            continue;
                        }
                    }
                    memories.push(mem);
                }
            }
        }
        // 按匹配感官数量 DESC + 时间邻接 DESC 排序
        let anchor = self.latest_time();
        memories.sort_by(|a, b| {
            let a_count = a.senses.iter().filter(|s| impressions.contains(&s.impression)).count();
            let b_count = b.senses.iter().filter(|s| impressions.contains(&s.impression)).count();
            b_count.cmp(&a_count).then_with(|| {
                let a_dist = (a.time.absolute_ns - anchor).abs();
                let b_dist = (b.time.absolute_ns - anchor).abs();
                a_dist.cmp(&b_dist)
            })
        });
        memories.truncate(top_k);
        memories
    }

    fn latest_time(&self) -> i64 {
        self.cache.read().iter().map(|m| m.time.absolute_ns).max().unwrap_or(0)
    }

    pub fn recent(&self, n: usize) -> Vec<Memory> {
        let cache = self.cache.read();
        let len = cache.len();
        if len <= n {
            cache.clone()
        } else {
            cache[len - n..].to_vec()
        }
    }

    pub fn count(&self) -> usize {
        self.cache.read().len()
    }

    /// 记录一次被吞掉的存储层错误（覆盖式，只保留最近一次）。
    ///
    /// 设 `TAODB_STRICT_ERRORS=1` 可同时打印到 stderr，便于排查。
    fn record_error(&self, ctx: &str, e: impl std::fmt::Display) {
        let msg = format!("{ctx}: {e}");
        if std::env::var("TAODB_STRICT_ERRORS").is_ok() {
            eprintln!("[taodb][store-error] {msg}");
        }
        *self.last_error.write() = Some(msg);
    }

    /// 最近一次被吞掉的存储层错误（v1.4）。`None` = 打开以来未发生。
    ///
    /// 只读路径（`get_by_id` / `time_range` / `window_memories` /
    /// `get_ids_by_senses` / `superseded_map` / `superseded_by`）失败时返回空结果，
    /// 但会把原因记在这里 —— 由 `taodb_stats.last_error` 暴露给调用方。
    pub fn last_error(&self) -> Option<String> {
        self.last_error.read().clone()
    }

    /// 清除错误记录。
    pub fn clear_last_error(&self) {
        *self.last_error.write() = None;
    }

    /// 自打开以来累计的 CRC32 校验失败次数（v1.6）。
    ///
    /// 非零表示库内有记录未通过完整性校验 —— 由 `taodb_stats` 暴露。
    /// `SECURITY.md` 承诺"不静默返回坏数据"，本计数是该承诺的可观测面。
    pub fn crc_mismatch_count(&self) -> usize {
        self.crc_mismatch_count.load(Ordering::Relaxed)
    }

    /// 数据库文件路径（v1.6，用于诊断信息）。
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// 启动时检测到的降级原因（v1.9 B-3）。`None` = 未检测到异常。
    ///
    /// 非 `None` 当前只有一种情形：库文件存在但长度为 0（被截断/清空）。
    /// 由 `taodb_stats.degraded_reason` 暴露。
    pub fn degraded_reason(&self) -> Option<String> {
        self.degraded_reason.read().clone()
    }

    /// 自打开以来因损坏而**未加载**的记录数（v1.7 B-2）。
    ///
    /// 非零表示库内有记录被跳过 —— 由 `taodb_stats.skipped_records` 暴露。
    /// 与 `crc_mismatch_count` 的关系：校验失败的记录必然被跳过，因此
    /// `skipped_records >= crc_mismatch_count`；差额来自"校验通过但结构无法解析"
    /// 的记录（例如字段布局不兼容）。
    pub fn skipped_records(&self) -> usize {
        self.skipped_records.load(Ordering::Relaxed)
    }

    /// **仅供测试**：直接向落盘表写入原始字节（绕过 CRC 包装）。
    ///
    /// 用于验证 B-1/B-2 的损坏处置策略 —— 否则无法构造"CRC 不匹配"或
    /// "无法反序列化"的落盘记录（`put` 总会写入正确的校验尾）。
    /// **生产代码不要调用。**
    #[doc(hidden)]
    pub fn put_raw_record_for_test(&self, id: &str, bytes: &[u8]) -> Result<()> {
        let txn = self.db().begin_write()?;
        {
            let mut table = txn.open_table(TABLE_MEMORIES)?;
            table.insert(id.as_bytes(), bytes)?;
        }
        txn.commit()?;
        Ok(())
    }

    /// **仅供测试**：读取指定 id 的落盘原始字节（含校验尾）。
    #[doc(hidden)]
    pub fn raw_record_for_test(&self, id: &str) -> Option<Vec<u8>> {
        let txn = self.db().begin_read().ok()?;
        let table = txn.open_table(TABLE_MEMORIES).ok()?;
        let v = table.get(id.as_bytes()).ok()??;
        Some(v.value().to_vec())
    }

    /// 容器分布统计（LLM schema 感知）
    pub fn container_distribution(&self) -> Vec<crate::model::ContainerStats> {
        let cache = self.cache.read();
        let mut map: std::collections::HashMap<String, (usize, i64)> = std::collections::HashMap::new();
        for mem in cache.iter() {
            for c in &mem.space.containers {
                let entry = map.entry(c.clone()).or_insert((0, 0));
                entry.0 += 1;
                if mem.time.absolute_ns > entry.1 {
                    entry.1 = mem.time.absolute_ns;
                }
            }
        }
        let mut stats: Vec<crate::model::ContainerStats> = map
            .into_iter()
            .map(|(name, (count, latest_time_ns))| crate::model::ContainerStats {
                name,
                count,
                latest_time_ns,
            })
            .collect();
        stats.sort_by_key(|b| std::cmp::Reverse(b.count));
        stats
    }

    /// 全局时间跨度
    pub fn time_span(&self) -> Option<(i64, i64)> {
        let cache = self.cache.read();
        let min = cache.iter().map(|m| m.time.absolute_ns).min()?;
        let max = cache.iter().map(|m| m.time.absolute_ns).max()?;
        Some((min, max))
    }

    /// energy_floor 分布
    pub fn energy_floor_distribution(&self) -> Vec<crate::model::EnergyFloorBucket> {
        let cache = self.cache.read();
        let mut map: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
        for mem in cache.iter() {
            // 按 0.1 分桶
            let bucket = (mem.energy_floor * 10.0).round() as i64;
            *map.entry(bucket).or_insert(0) += 1;
        }
        let mut buckets: Vec<crate::model::EnergyFloorBucket> = map
            .into_iter()
            .map(|(bucket, count)| crate::model::EnergyFloorBucket {
                floor: bucket as f32 / 10.0,
                count,
            })
            .collect();
        buckets.sort_by(|a, b| a.floor.partial_cmp(&b.floor).unwrap_or(std::cmp::Ordering::Equal));
        buckets
    }

    /// 最近使用的 containers（最近 10 条）
    pub fn recent_containers(&self, n: usize) -> Vec<String> {
        let cache = self.cache.read();
        let len = cache.len();
        if len == 0 {
            return vec![];
        }
        let start = len.saturating_sub(n);
        let mut seen = std::collections::HashSet::new();
        let mut result = Vec::new();
        for mem in cache[start..].iter().rev() {
            for c in &mem.space.containers {
                if seen.insert(c.clone()) {
                    result.push(c.clone());
                }
            }
        }
        result
    }

    /// 重建感官索引（v1.2 backfill 用）
    ///
    /// v1.1 及更早写入的记忆可能带 `感官:` 容器却没有 `senses` 字段经过投影。
    /// 本方法先清空 sense_index，再按当前 `senses` 字段全量重建。
    /// 返回重建后索引到的记忆条数。
    pub fn rebuild_sense_index(&self) -> Result<usize> {
        // v1.4：先在锁内收集映射，再开写事务 —— 不在持有 DB 写事务时等 cache 锁
        let (n, map): (usize, std::collections::HashMap<String, Vec<String>>) = {
            let cache = self.cache.read();
            let mut n = 0usize;
            let mut map: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
            for mem in cache.iter() {
                if mem.senses.is_empty() {
                    continue;
                }
                n += 1;
                let mem_id = mem.id.to_string();
                for sense in &mem.senses {
                    let ids = map.entry(sense.impression.clone()).or_default();
                    if !ids.contains(&mem_id) {
                        ids.push(mem_id.clone());
                    }
                }
            }
            (n, map)
        };
        let txn = self.db().begin_write()?;
        {
            let mut si = txn.open_table(TABLE_SENSE_INDEX)?;
            let keys: Vec<Vec<u8>> = si.iter()?.flatten().map(|(k, _)| k.value().to_vec()).collect();
            for k in keys {
                si.remove(k.as_slice())?;
            }
            for (impression, ids) in &map {
                si.insert(impression.as_bytes(), bincode::serialize(ids)?.as_slice())?;
            }
        }
        txn.commit()?;
        Ok(n)
    }

    /// 对库内全部记忆重跑结构化容器前缀投影，并把结果写回（v1.2 backfill / v1.3 含情绪）
    ///
    /// 返回 (处理的记忆数, 新增 senses 数, 新增 body sensations 数, 新增 emotion 数)。
    pub fn backfill_structural_projection(&self) -> Result<(usize, usize, usize, usize)> {
        let mut processed = 0usize;
        let mut senses_added = 0usize;
        let mut body_added = 0usize;
        let mut emotion_added = 0usize;
        let mut updated: Vec<Memory> = Vec::new();
        {
            let mut cache = self.cache.write();
            for mem in cache.iter_mut() {
                processed += 1;
                let stats = crate::model::project_structural_containers(mem);
                if stats.total() > 0 {
                    senses_added += stats.senses;
                    body_added += stats.body;
                    emotion_added += stats.emotion;
                    updated.push(mem.clone());
                }
            }
        }
        if !updated.is_empty() {
            let txn = self.db().begin_write()?;
            {
                let mut table = txn.open_table(TABLE_MEMORIES)?;
                for mem in &updated {
                    let raw = bincode::serialize(mem)?;
                    let with_crc = crate::crc::encode_with_crc(&raw);
                    table.insert(mem.id.to_string().as_bytes(), with_crc.as_slice())?;
                }
            }
            txn.commit()?;
        }
        if senses_added > 0 {
            self.rebuild_sense_index()?;
        }
        Ok((processed, senses_added, body_added, emotion_added))
    }

    /// 写路径容器规范化（v1.3 收紧）：只做**无损纠错**。
    ///
    /// v1.2 及更早用 `matching_containers(...).next()` 取字典序第一个前缀族命中，
    /// 会把 `物件:筑` 改写成 `物件:两根弦的筑` —— 那是一次隐式语义判断，而且会选错
    /// （真实语料中 `物件:筑` 有 9 个同族命名；第 322 回筑上十二根弦已全断，
    /// 却被改写成第 281 回的旧名）。
    ///
    /// v1.3：只有**精确命中**或**仅大小写差异**才规范化（真正的拼写纠错）；
    /// 前缀族命中一律保留原容器，改由 [`Store::sibling_containers`] 在响应里提示。
    /// 读路径本就按前缀族扩展（[`Store::resolve_containers`]），召回不受影响。
    ///
    /// 返回 `None` = 原样保留。
    pub fn normalize_container_for_write(&self, target: &str) -> Option<String> {
        let lower = target.to_lowercase();
        self.matching_containers(target)
            .into_iter()
            .find(|c| c != target && c.to_lowercase() == lower)
    }

    /// 同族容器（同前缀 + 后缀被包含），排除自身与大小写变体。
    ///
    /// 写入时用于**提示**调用方"库里有同族命名"，不做任何改写（v1.3）。
    pub fn sibling_containers(&self, target: &str) -> Vec<String> {
        let lower = target.to_lowercase();
        self.matching_containers(target)
            .into_iter()
            .filter(|c| c.to_lowercase() != lower)
            .collect()
    }

    /// 返回所有模糊命中的既有 container，按名称排序（确定性）。
    ///
    /// 匹配规则（自宽到严）：
    /// 1. 精确同名
    /// 2. 忽略大小写同名
    /// 3. 同前缀 + 目标后缀被包含（如 `物件:筑` → `物件:筑弦`、`物件:筑/细弦`）
    pub fn matching_containers(&self, target: &str) -> Vec<String> {
        // v1.7(D2): 读增量维护的容器集合，不再遍历全库。
        // 匹配规则与判定顺序和 v1.6 完全一致（见上方文档）。
        let counts = self.container_counts.read();
        let target_lower = target.to_lowercase();
        let mut out: Vec<String> = Vec::new();
        // 1) 精确
        if counts.contains_key(target) {
            out.push(target.to_string());
        }
        // 2) 忽略大小写
        for c in counts.keys() {
            if c.to_lowercase() == target_lower && c != target {
                out.push(c.clone());
            }
        }
        // 3) 前缀 + 后缀包含
        if let Some(colon) = target.find(':') {
            let prefix = &target[..colon + 1];
            let suffix = &target[colon + 1..];
            if !suffix.is_empty() {
                let suffix_lower = suffix.to_lowercase();
                for c in counts.keys() {
                    if c.starts_with(prefix) && c.to_lowercase().contains(&suffix_lower) && c != target {
                        out.push(c.clone());
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// 当前库内 distinct 容器数量（v1.7 D2，供 `taodb_stats` 观测）。
    pub fn distinct_container_count(&self) -> usize {
        self.container_counts.read().len()
    }

    /// bincode 序列化字节数的估算（v1.11）。
    ///
    /// 方法：对前 64 条做 bincode 序列化求均值，再乘总条数。
    ///
    /// 这是**磁盘字节**的口径 —— 不含 Rust 结构的对齐填充、`Vec` 的容量余量、
    /// `String` 的独立堆分配与分配器元数据。**不要用它估算内存占用**；
    /// 内存口径请用 [`Store::memory_bytes_estimate`]。
    pub fn bincode_bytes_estimate(&self) -> usize {
        self.with_cache(|cache| {
            if cache.is_empty() {
                return 0;
            }
            let sample = cache.len().min(64);
            let mut total = 0usize;
            let mut counted = 0usize;
            for m in cache.iter().take(sample) {
                if let Ok(bytes) = bincode::serialize(m) {
                    total += bytes.len();
                    counted += 1;
                }
            }
            if counted == 0 {
                return 0;
            }
            (total / counted) * cache.len()
        })
    }

    /// 常驻内存的估算（字节）（v1.7 引入，**v1.11 修正口径**）。
    ///
    /// 背景：`load_all` 把全库载入 `Vec<Memory>`，**没有分页、没有驱逐、没有上限**
    /// （`archive/internal-reports/SELF_AUDIT_v1.3.md` §六 E1）。"库占多少内存"必须可见 —— 这是 v1.7
    /// 引入本字段的初衷。
    ///
    /// **v1.7–v1.10 的实现有缺陷**：它直接返回 bincode 字节数，导致**低估 12–23×**
    /// （实测：真实语料该字段报 528 KB，实际常驻 12.1 MB）。放在 `taodb_stats` 里
    /// 会被当作容量依据读 —— 按它外推 10 万条会得到 ~88 MB（实际 ~670 MB），差 8 倍。
    ///
    /// v1.11 起返回**含结构开销**的常驻估算：
    /// `bincode 字节数 × RESIDENT_OVERHEAD_FACTOR`（bincode 口径见
    /// [`Store::bincode_bytes_estimate`]）。
    ///
    /// 口径说明：
    ///   · 这是**边际**内存 —— 不含进程与运行时的固定基线（实测约 7.3 MB）
    ///   · 不含 redb 自身的页缓存（那部分由 redb 管理）
    ///   · 仍是**估算**：系数为经验值，随 Rust 版本 / 分配器漂移
    pub fn memory_bytes_estimate(&self) -> usize {
        (self.bincode_bytes_estimate() as f64 * RESIDENT_OVERHEAD_FACTOR) as usize
    }

    /// 把查询容器扩展为「所有既有同族容器」的并集（v1.2 读路径规范化）。
    ///
    /// 自 v1.1 起写路径会做容器规范化（`物件:筑` → `物件:筑弦`），但读路径
    /// 只做精确集合成员判断 —— 导致**同一个人写进去能自动纠正、读出来查不到**。
    /// 本方法让读路径与写路径对齐：原容器始终保留，另外并入所有模糊命中项。
    ///
    /// 纯字符串操作，不做任何语义判断。
    pub fn resolve_containers(&self, targets: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in targets {
            out.push(t.clone());
            out.extend(self.matching_containers(t));
        }
        out.sort();
        out.dedup();
        out
    }

    /// 收集全部失效指向：返回 (被取代的记忆 id → 取代它的 supersession id)（v1.2）
    ///
    /// 失效关系存在独立索引表里，不写进 `Memory` 结构 —— bincode 是位置编码的，
    /// 给 `Memory` 增字段会让既有 v1.1 数据库无法反序列化。独立表可随时新增，零迁移。
    pub fn superseded_map(&self) -> std::collections::HashMap<String, String> {
        let mut map = std::collections::HashMap::new();
        let txn = match self.db().begin_read() {
            Ok(t) => t,
            Err(e) => {
                self.record_error("superseded_map/begin_read", e);
                return map;
            }
        };
        let table = match txn.open_table(TABLE_SUPERSESSION) {
            Ok(t) => t,
            Err(e) => {
                self.record_error("superseded_map/open_table", e);
                return map;
            }
        };
        if let Ok(iter) = table.iter() {
            for item in iter.flatten() {
                if let (Ok(k), Ok(v)) = (std::str::from_utf8(item.0.value()), std::str::from_utf8(item.1.value())) {
                    map.insert(k.to_string(), v.to_string());
                }
            }
        }
        map
    }

    /// 记录一条失效指向（v1.2）：target 被 supersession 取代
    pub fn record_supersession(&self, target_id: &str, supersession_id: &str) -> Result<()> {
        let txn = self.db().begin_write()?;
        {
            let mut table = txn.open_table(TABLE_SUPERSESSION)?;
            table.insert(target_id.as_bytes(), supersession_id.as_bytes())?;
        }
        txn.commit()?;
        Ok(())
    }

    /// 若该记忆已被取代，返回取代它的 supersession id（v1.2）
    pub fn superseded_by(&self, memory_id: &str) -> Option<String> {
        let txn = match self.db().begin_read() {
            Ok(t) => t,
            Err(e) => {
                self.record_error("superseded_by/begin_read", e);
                return None;
            }
        };
        let table = match txn.open_table(TABLE_SUPERSESSION) {
            Ok(t) => t,
            Err(e) => {
                self.record_error("superseded_by/open_table", e);
                return None;
            }
        };
        match table.get(memory_id.as_bytes()) {
            Ok(Some(v)) => std::str::from_utf8(v.value()).ok().map(|s| s.to_string()),
            Ok(None) => None,
            Err(e) => {
                self.record_error("superseded_by/get", e);
                None
            }
        }
    }

    /// 从 containers 推导叙事时间
    /// 识别 "第N回" 模式，自动计算 time_ns
    pub fn derive_time_ns_from_containers(&self, containers: &[String]) -> Option<i64> {
        for c in containers {
            // 匹配 "第N回" 或 "第N回_XXX"
            if let Some(n) = crate::model::parse_chapter_number(c) {
                // time_ns(第N回) = BASE + (N-1) × 86400 × 10^9
                let base: i64 = 1700000000000000000;
                return Some(base + (n - 1) * 86400 * 1_000_000_000_i64);
            }
        }
        None
    }

    /// 删除一条记忆（从 cache 和 MEMORIES 表移除；timeline 索引接受少量残留）。
    ///
    /// v1.4（C3）：签名由 `bool` 改为 `Result<bool>`。此前用 `let _ = txn.commit()`
    /// 吞掉提交错误 —— 会在**磁盘未删**的情况下返回 `true`（"删掉了"），
    /// 重启后记忆复活。sense_index / supersession 的清理失败同样改为传播。
    ///
    /// `Ok(true)` = 确实删除了一条；`Ok(false)` = 该 id 不存在。
    /// `Err(_)` = 写入失败，**未被删除**。
    pub fn forget(&self, memory_id: &str) -> Result<bool> {
        let txn = self.db().begin_write()?;
        let found = {
            let mut table = txn.open_table(TABLE_MEMORIES)?;
            table.remove(memory_id.as_bytes())?.is_some()
        };
        if found {
            // 清理 sense_index：把该 ID 从所有 impression 列表里摘掉
            {
                let mut sense_table = txn.open_table(TABLE_SENSE_INDEX)?;
                let mut to_update: Vec<(String, Vec<String>)> = Vec::new();
                for item in sense_table.iter()? {
                    let (key, val) = item?;
                    if let Ok(impression) = std::str::from_utf8(key.value())
                        && let Ok(mut ids) = bincode::deserialize::<Vec<String>>(val.value())
                    {
                        let before = ids.len();
                        ids.retain(|id| id != memory_id);
                        if ids.len() != before {
                            to_update.push((impression.to_string(), ids));
                        }
                    }
                }
                for (impression, ids) in to_update {
                    let encoded = bincode::serialize(&ids)?;
                    sense_table.insert(impression.as_bytes(), encoded.as_slice())?;
                }
            }
            // 清理失效索引中指向 / 来自该记忆的条目
            {
                let mut st = txn.open_table(TABLE_SUPERSESSION)?;
                let mut drop_keys: Vec<String> = Vec::new();
                for item in st.iter()? {
                    let (k, v) = item?;
                    let ks = std::str::from_utf8(k.value()).unwrap_or("");
                    let vs = std::str::from_utf8(v.value()).unwrap_or("");
                    if ks == memory_id || vs == memory_id {
                        drop_keys.push(ks.to_string());
                    }
                }
                for k in drop_keys {
                    st.remove(k.as_bytes())?;
                }
            }
        }
        txn.commit()?;
        // commit 成功后才动内存 —— 避免"磁盘没写、内存已删"
        if found {
            let removed: Option<Vec<String>> = {
                let mut cache = self.cache.write();
                let r = cache
                    .iter()
                    .find(|m| m.id.to_string() == memory_id)
                    .map(|m| m.space.containers.clone());
                cache.retain(|m| m.id.to_string() != memory_id);
                r
            };
            // v1.7(D2): 同步回收容器引用
            if let Some(r) = removed {
                self.dec_container_refs(&r);
            }
        }
        Ok(found)
    }

    /// 按墙上时钟重算全部能量。
    ///
    /// v1.4 两处修正：
    ///   - `pe = max(公式值, floor)` —— 不再保留"当前值"。v1.3 的
    ///     `max(raw, max(ef, current))` 会把历史召回加成钉死，使能量只涨不跌。
    ///   - 序列化在锁内、redb 写入在**锁外** —— 不再"持有 cache 写锁跨 IO"。
    pub fn decay_all(&self) -> Result<()> {
        let payload: Vec<(String, Vec<u8>)> = {
            let mut cache = self.cache.write();
            let mut out = Vec::with_capacity(cache.len());
            for mem in cache.iter_mut() {
                let raw_energy = potential_energy(mem.time.absolute_ns, crate::model::decay_intensity(mem), 1.0);
                mem.potential_energy = f32::max(raw_energy, mem.energy_floor);
                let raw = bincode::serialize(&*mem)?;
                out.push((mem.id.to_string(), crate::crc::encode_with_crc(&raw)));
            }
            out
        };
        let txn = self.db().begin_write()?;
        {
            let mut table = txn.open_table(TABLE_MEMORIES)?;
            for (id, bytes) in &payload {
                table.insert(id.as_bytes(), bytes.as_slice())?;
            }
        }
        txn.commit()?;
        Ok(())
    }

    /// 以叙事锚点执行能量衰减（非墙上时钟）。修正同 [`Store::decay_all`]。
    pub fn decay_all_narrative(&self, anchor_ns: i64) -> Result<()> {
        let payload: Vec<(String, Vec<u8>)> = {
            let mut cache = self.cache.write();
            let mut out = Vec::with_capacity(cache.len());
            for mem in cache.iter_mut() {
                let raw_energy = potential_energy_narrative(
                    anchor_ns,
                    mem.time.absolute_ns,
                    crate::model::decay_intensity(mem),
                    1.0,
                );
                mem.potential_energy = f32::max(raw_energy, mem.energy_floor);
                let raw = bincode::serialize(&*mem)?;
                out.push((mem.id.to_string(), crate::crc::encode_with_crc(&raw)));
            }
            out
        };
        let txn = self.db().begin_write()?;
        {
            let mut table = txn.open_table(TABLE_MEMORIES)?;
            for (id, bytes) in &payload {
                table.insert(id.as_bytes(), bytes.as_slice())?;
            }
        }
        txn.commit()?;
        Ok(())
    }
}

/// **仅供测试**：直接改写库的 meta 表，**绕过** `Store::open` 的格式校验。
///
/// 存在理由：要验证"格式不兼容时拒绝打开"，就必须先造出一个不兼容的库 ——
/// 而 `open` 一旦校验失败就不会让你改回去。本函数单独打开 redb 写一个键，
/// 不经过任何校验。
///
/// 用法：先 `Store::open` 建库并 **drop**（释放锁），再调本函数改写，再 `open` 观察。
#[doc(hidden)]
pub fn set_meta_for_test(dir: &Path, key: &str, value: &str) -> Result<()> {
    let db_path = if dir.is_dir() {
        dir.join("taodb.redb")
    } else {
        dir.to_path_buf()
    };
    let db = Database::create(&db_path)?;
    let txn = db.begin_write()?;
    {
        let mut meta = txn.open_table(TABLE_META)?;
        meta.insert(key.as_bytes(), value.as_bytes())?;
    }
    txn.commit()?;
    Ok(())
}

/// **仅供测试**：读出库的 meta 表全部键值。
#[doc(hidden)]
pub fn read_meta_for_test(dir: &Path) -> Result<Vec<(String, String)>> {
    let db_path = if dir.is_dir() {
        dir.join("taodb.redb")
    } else {
        dir.to_path_buf()
    };
    let db = Database::create(&db_path)?;
    let txn = db.begin_read()?;
    let table = txn.open_table(TABLE_META)?;
    let mut out = Vec::new();
    for item in table.iter()? {
        let (k, v) = item?;
        out.push((
            String::from_utf8_lossy(k.value()).to_string(),
            String::from_utf8_lossy(v.value()).to_string(),
        ));
    }
    out.sort();
    Ok(out)
}

/// **仅供测试**：删除 meta 表的一个键。返回是否确实删掉了。
///
/// 用于模拟"v1.9 及更早写入的库"（当时 meta 表里没有任何键）——
/// 否则 `Store::open` 会自动补写，无法构造出 legacy 状态。
#[doc(hidden)]
pub fn remove_meta_for_test(dir: &Path, key: &str) -> Result<bool> {
    let db_path = if dir.is_dir() {
        dir.join("taodb.redb")
    } else {
        dir.to_path_buf()
    };
    let db = Database::create(&db_path)?;
    let txn = db.begin_write()?;
    let removed = {
        let mut meta = txn.open_table(TABLE_META)?;
        meta.remove(key.as_bytes())?.is_some()
    };
    txn.commit()?;
    Ok(removed)
}

impl Drop for Store {
    /// redb 的 `Database::drop` 会做清理写回，在**损坏的库上可能 panic**
    /// —— 实测 80 次随机单页破坏中有 **2 次** panic 发生在 drop 阶段
    /// （位置在 redb 的 `page_store/bitmap.rs`）。
    ///
    /// 若不在这里拦住，它会与外层 panic 叠加成 double panic ——
    /// **double panic 会直接 abort，进程无法恢复**。
    /// 此刻进程正在释放资源，drop 阶段的失败无需上报，吞掉即可。
    fn drop(&mut self) {
        if let Some(db) = self.db.take() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(db)));
        }
    }
}
