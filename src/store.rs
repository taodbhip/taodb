//! 存储层 — redb + 时间索引
//!
//! 表:
//!   memories  — key=ULID, value=CRC(bincode(Memory))
//!   timeline  — key=time_ns_BE+ULID, value=ULID (按时间排序)
//!
//! 存: put(memory)
//! 取: get_by_id(id) / recent(n) / time_range(from, to, limit)

use crate::audit::{AuditEvent, AuditInput, AuditVerification};
use crate::crypto::master_key_from_env;
use crate::model::{
    CODEC_ID, DATA_FORMAT_VERSION, ENUM_LAYOUT, LEGACY_CODEC_ID, LEGACY_DATA_FORMAT_VERSION, Memory, potential_energy,
    potential_energy_narrative,
};
use crate::schema::{
    ConsolidateOptions, InboxItem, LinkV2, RecordEnvelope, RecordMeta, RememberOptions, RetireMode, RetireOutcome,
    SupersedeOptions, SupersedeOutcome, TimelineDef, WriteResult,
};
use anyhow::{Context, Result};
use parking_lot::{Mutex, RwLock};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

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
/// 插入顺序索引 (v1.21) — key = seq(u64 BE), value = ULID 字符串。
/// 使 taodb_recent 在重启后仍保持真实的插入顺序（不再依赖 redb 的 key 顺序）。
const TABLE_ORDER: TableDefinition<&[u8], &[u8]> = TableDefinition::new("insertion_order");
/// v2.0 records — key=ULID, value=CRC32(JSON RecordEnvelope)（启用 TAODB_MASTER_KEY 时为密封信封）。
const TABLE_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("records");
/// v1 遗留记录表（只读备份；v2 只读取用于迁移/兼容测试）。
const TABLE_MEMORIES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("memories");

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
/// meta 表键：时间索引编码版本（v1.21 改为符号位翻转，可正确排序负时间）
const META_TIMELINE_SORT: &str = "timeline_sort";
const TIMELINE_SORT_V1: &str = "i64-flip-v1";
/// meta 表键：插入顺序索引版本
const META_ORDER_VERSION: &str = "order_version";
const ORDER_VERSION_V1: &str = "1";
/// v2 schema 版本（十进制文本）
const META_SCHEMA_VERSION: &str = "schema_version";
/// v2：从 v1 迁移而来时记录来源
const META_MIGRATED_FROM: &str = "migrated_from";
const META_MIGRATED_AT: &str = "migrated_at";
/// v2：具名 timeline 定义（JSON 数组）
const META_TIMELINES: &str = "timelines";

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
    /// 串行化所有写入（v1.21）：单写者 + commit 成功后再更新内存，
    /// 避免 cache 与 redb 分裂、并发 put/decay 丢失更新。
    write_lock: Mutex<()>,
    /// 下一个插入序号（由 TABLE_ORDER 持久化，用于 taodb_recent）。
    next_seq: AtomicU64,
    /// v2：记录元数据缓存（id → RecordMeta），含所有状态（tombstoned 元数据也保留）。
    meta_cache: RwLock<HashMap<String, RecordMeta>>,
    /// v2：可选静态加密 master key（来自 TAODB_MASTER_KEY）；Some 时新写/更新记录密封落盘。
    crypto_key: Option<[u8; 32]>,
}

/// 把有符号 i64 映射成可无符号排序的 u64（符号位翻转）：
/// 负时间 < 零 < 正时间，且 64 位大端字节序可直接用于 redb range。
fn sortable_time_ns(time_ns: i64) -> u64 {
    (time_ns as u64) ^ (1u64 << 63)
}

const NS_PER_DAY: i64 = 86_400_000_000_000;

/// 天数 → 纳秒跨度（i128，saturing/clamped；days<=0 视为 0）。
pub(crate) fn narrative_span_ns(days: i64) -> i128 {
    let d = days.clamp(0, crate::model::MAX_NARRATIVE_SPAN_DAYS) as i128;
    d * NS_PER_DAY as i128
}

fn timeline_key(time_ns: i64, id: &str) -> Vec<u8> {
    let mut k = Vec::with_capacity(8 + id.len());
    k.extend_from_slice(&sortable_time_ns(time_ns).to_be_bytes());
    k.extend_from_slice(id.as_bytes());
    k
}

fn timeline_start(time_ns: i64) -> Vec<u8> {
    let mut k = Vec::with_capacity(8);
    k.extend_from_slice(&sortable_time_ns(time_ns).to_be_bytes());
    k
}

fn timeline_end(time_ns: i64) -> Vec<u8> {
    let mut k = Vec::with_capacity(9);
    k.extend_from_slice(&sortable_time_ns(time_ns).to_be_bytes());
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

// ── 事务内索引辅助函数（v1.21）──
// 所有 mutator 共用：内存/持久化索引在同一 redb 事务内更新。

fn sense_add_ids(txn: &redb::WriteTransaction, impressions: &[String], mem_id: &str) -> Result<()> {
    if impressions.is_empty() {
        return Ok(());
    }
    let mut si = txn.open_table(TABLE_SENSE_INDEX)?;
    let mut seen = HashSet::new();
    for imp in impressions {
        if !seen.insert(imp.as_str()) {
            continue;
        }
        let mut existing: Vec<String> = match si.get(imp.as_bytes())? {
            Some(v) => bincode::deserialize(v.value()).unwrap_or_default(),
            None => Vec::new(),
        };
        if !existing.iter().any(|id| id == mem_id) {
            existing.push(mem_id.to_string());
            let encoded = bincode::serialize(&existing)?;
            si.insert(imp.as_bytes(), encoded.as_slice())?;
        }
    }
    Ok(())
}

fn sense_remove_ids(txn: &redb::WriteTransaction, impressions: &[String], mem_id: &str) -> Result<()> {
    if impressions.is_empty() {
        return Ok(());
    }
    let mut si = txn.open_table(TABLE_SENSE_INDEX)?;
    let mut seen = HashSet::new();
    for imp in impressions {
        if !seen.insert(imp.as_str()) {
            continue;
        }
        let existing: Option<Vec<String>> = {
            let guard = si.get(imp.as_bytes())?;
            guard.map(|v| bincode::deserialize(v.value()).unwrap_or_default())
        };
        if let Some(mut ids) = existing {
            let before = ids.len();
            ids.retain(|id| id != mem_id);
            if ids.len() != before {
                if ids.is_empty() {
                    si.remove(imp.as_bytes())?;
                } else {
                    let encoded = bincode::serialize(&ids)?;
                    si.insert(imp.as_bytes(), encoded.as_slice())?;
                }
            }
        }
    }
    Ok(())
}

fn sense_impressions(senses: &[crate::model::SenseAnchor]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for s in senses {
        if seen.insert(s.impression.clone()) {
            out.push(s.impression.clone());
        }
    }
    out
}

/// 把 v2 envelope 编码成落盘字节（可选密封；CRC 由调用方包装）。
fn encode_record_bytes(env: &RecordEnvelope, crypto_key: Option<&[u8; 32]>) -> Result<Vec<u8>> {
    let raw = serde_json::to_vec(env)?;
    match crypto_key {
        Some(k) => crate::crypto::seal_record(&raw, k),
        None => Ok(raw),
    }
}

fn env_from_meta(meta: &RecordMeta, content: Memory) -> RecordEnvelope {
    RecordEnvelope {
        schema: meta.schema,
        id: meta.id.clone(),
        kind: meta.kind.clone(),
        tier: meta.tier.clone(),
        scope: meta.scope.clone(),
        tags: meta.tags.clone(),
        anchors: meta.anchors.clone(),
        content,
        time: meta.time.clone(),
        links: meta.links.clone(),
        provenance: meta.provenance.clone(),
        retention: meta.retention.clone(),
        version: meta.version.clone(),
        status: meta.status.clone(),
        extensions: meta.extensions.clone(),
    }
}

/// 在给定事务内写入/覆盖一条 v2 记录及其派生索引（records/timeline/sense）。
fn txn_put_record(
    txn: &redb::WriteTransaction,
    env: &RecordEnvelope,
    old: Option<&Memory>,
    crypto_key: Option<&[u8; 32]>,
) -> Result<()> {
    let stored = encode_record_bytes(env, crypto_key)?;
    let with_crc = crate::crc::encode_with_crc(&stored);
    let id = env.id.clone();
    {
        let mut table = txn.open_table(TABLE_RECORDS)?;
        table.insert(id.as_bytes(), with_crc.as_slice())?;
    }
    {
        let mut tl = txn.open_table(TABLE_TIMELINE)?;
        if let Some(old) = old {
            tl.remove(timeline_key(old.time.absolute_ns, &id).as_slice())?;
        }
        tl.insert(
            timeline_key(env.content.time.absolute_ns, &id).as_slice(),
            id.as_bytes(),
        )?;
    }
    if let Some(old) = old {
        sense_remove_ids(txn, &sense_impressions(&old.senses), &id)?;
    }
    sense_add_ids(txn, &sense_impressions(&env.content.senses), &id)?;
    Ok(())
}

fn txn_put_order(txn: &redb::WriteTransaction, seq: u64, id: &str) -> Result<()> {
    let mut ot = txn.open_table(TABLE_ORDER)?;
    ot.insert(seq.to_be_bytes().as_slice(), id.as_bytes())?;
    Ok(())
}

/// 在给定事务内删除记录本身、其派生索引，以及指向/来自它们的失效关系。
fn txn_delete_memory_entries(
    txn: &redb::WriteTransaction,
    memories: &[Memory],
    id_set: &HashSet<String>,
) -> Result<()> {
    {
        let mut rt = txn.open_table(TABLE_RECORDS)?;
        for m in memories {
            rt.remove(m.id.to_string().as_bytes())?;
        }
    }
    {
        let mut tl = txn.open_table(TABLE_TIMELINE)?;
        for m in memories {
            tl.remove(timeline_key(m.time.absolute_ns, &m.id.to_string()).as_slice())?;
        }
    }
    {
        // 全表扫描感官索引，保证即使历史索引存在轻微不一致也能彻底清理。
        let mut si = txn.open_table(TABLE_SENSE_INDEX)?;
        let mut updates: Vec<(Vec<u8>, Vec<String>)> = Vec::new();
        let mut removes: Vec<Vec<u8>> = Vec::new();
        for item in si.iter()?.flatten() {
            let (k, v) = item;
            let key = k.value().to_vec();
            if let Ok(mut ids) = bincode::deserialize::<Vec<String>>(v.value()) {
                let before = ids.len();
                ids.retain(|id| !id_set.contains(id));
                if ids.len() != before {
                    if ids.is_empty() {
                        removes.push(key);
                    } else {
                        updates.push((key, ids));
                    }
                }
            }
        }
        for key in removes {
            si.remove(key.as_slice())?;
        }
        for (key, ids) in updates {
            let encoded = bincode::serialize(&ids)?;
            si.insert(key.as_slice(), encoded.as_slice())?;
        }
    }
    {
        let mut ot = txn.open_table(TABLE_ORDER)?;
        let mut keys: Vec<Vec<u8>> = Vec::new();
        for item in ot.iter()?.flatten() {
            let (k, v) = item;
            if std::str::from_utf8(v.value())
                .map(|s| id_set.contains(s))
                .unwrap_or(false)
            {
                keys.push(k.value().to_vec());
            }
        }
        for k in keys {
            ot.remove(k.as_slice())?;
        }
    }
    {
        let mut st = txn.open_table(TABLE_SUPERSESSION)?;
        let mut keys: Vec<Vec<u8>> = Vec::new();
        for item in st.iter()?.flatten() {
            let (k, v) = item;
            let ks = std::str::from_utf8(k.value()).unwrap_or("");
            let vs = std::str::from_utf8(v.value()).unwrap_or("");
            if id_set.contains(ks) || id_set.contains(vs) {
                keys.push(k.value().to_vec());
            }
        }
        for k in keys {
            st.remove(k.as_slice())?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append_audit(
    txn: &redb::WriteTransaction,
    action: &str,
    actor: &str,
    target_ids: &[String],
    before_hash: Option<String>,
    after_hash: Option<String>,
    reason: Option<&str>,
    detail: serde_json::Value,
    ts_ns: i64,
) -> Result<u64> {
    let ev = crate::audit::append(
        txn,
        &AuditInput {
            action: action.to_string(),
            actor: actor.to_string(),
            target_ids: target_ids.to_vec(),
            before_hash,
            after_hash,
            reason: reason.map(str::to_string),
            detail,
            ts_ns,
        },
    )?;
    Ok(ev.seq)
}

fn read_supersession_map_raw(db: &Database) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(txn) = db.begin_read() else { return map };
    let Ok(table) = txn.open_table(TABLE_SUPERSESSION) else {
        return map;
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

fn now_ns() -> i64 {
    crate::schema::now_ns()
}

/// Migration: convert v1 `memories` + `supersession` into v2 `records` envelopes in place.
/// The legacy `memories` table is kept as a read-only backup; the caller has already
/// copied the whole DB file to `taodb.redb.v1.bak`.
fn migrate_v1_records(db: &Database, backup_path: &Path) -> Result<(usize, usize)> {
    let now = now_ns();
    let mut envelopes: Vec<RecordEnvelope> = Vec::new();
    let mut skipped = 0usize;
    {
        let txn = db.begin_read()?;
        let map = read_supersession_map_raw(db);
        let mut reverse: HashMap<String, String> = HashMap::new();
        for (t, s) in &map {
            reverse.insert(s.clone(), t.clone());
        }
        let table = txn.open_table(TABLE_MEMORIES)?;
        let iter = table.iter()?;
        for item in iter {
            let (key, val) = item?;
            let key_str = String::from_utf8_lossy(key.value()).to_string();
            let (raw, status) = crate::crc::decode_checked(val.value());
            if status == crate::crc::CrcStatus::Corrupted {
                skipped += 1;
                eprintln!("[taodb][migrate] 跳过损坏记录（CRC32 校验失败）: {key_str}");
                continue;
            }
            match bincode::deserialize::<Memory>(&raw) {
                Ok(m) => {
                    let mut env = crate::schema::envelope_from_legacy(&m, now, None, "legacy");
                    let id = env.id.clone();
                    if let Some(sup) = map.get(&id) {
                        env.status = "superseded".to_string();
                        env.links.push(LinkV2::new("superseded_by", sup));
                    }
                    if let Some(target) = reverse.get(&id) {
                        env.links.push(LinkV2::new("supersedes", target));
                    }
                    env.anchors = crate::schema::derive_anchors(&env.content, &[]);
                    envelopes.push(env);
                }
                Err(e) => {
                    skipped += 1;
                    eprintln!("[taodb][migrate] 跳过无法解析的记录 {key_str}: {e}");
                }
            }
        }
    }
    let crypto_key = master_key_from_env();
    let txn = db.begin_write()?;
    {
        let mut rt = txn.open_table(TABLE_RECORDS)?;
        for env in &envelopes {
            let stored = encode_record_bytes(env, crypto_key.as_ref())?;
            let with_crc = crate::crc::encode_with_crc(&stored);
            rt.insert(env.id.as_bytes(), with_crc.as_slice())?;
        }
    }
    {
        let mut meta = txn.open_table(TABLE_META)?;
        let entries: [(&str, String); 7] = [
            (META_FORMAT, DATA_FORMAT_VERSION.to_string()),
            (META_CODEC, CODEC_ID.to_string()),
            (META_SCHEMA_VERSION, crate::schema::SCHEMA_VERSION.to_string()),
            (META_MIGRATED_FROM, "v1".to_string()),
            (META_MIGRATED_AT, now.to_string()),
            (META_WRITTEN_BY, env!("CARGO_PKG_VERSION").to_string()),
            (META_WRITTEN_AT, now.to_string()),
        ];
        for (k, v) in entries {
            meta.insert(k.as_bytes(), v.as_bytes())?;
        }
    }
    append_audit(
        &txn,
        "migrate",
        "migration",
        &[],
        None,
        None,
        None,
        serde_json::json!({
            "from_format": LEGACY_DATA_FORMAT_VERSION,
            "to_format": DATA_FORMAT_VERSION,
            "schema": crate::schema::SCHEMA_VERSION,
            "records": envelopes.len(),
            "skipped": skipped,
            "backup": backup_path.file_name().and_then(|s| s.to_str()).unwrap_or("taodb.redb.v1.bak"),
        }),
        now,
    )?;
    txn.commit()?;
    Ok((envelopes.len(), skipped))
}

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
            for table in [
                "records",
                "timeline",
                "sense_index",
                "supersession",
                "meta",
                "insertion_order",
                "memories",
            ] {
                let opened = match table {
                    "records" => txn.open_table(TABLE_RECORDS).map(|_| ()),
                    "memories" => txn.open_table(TABLE_MEMORIES).map(|_| ()),
                    "timeline" => txn.open_table(TABLE_TIMELINE).map(|_| ()),
                    "sense_index" => txn.open_table(TABLE_SENSE_INDEX).map(|_| ()),
                    "supersession" => txn.open_table(TABLE_SUPERSESSION).map(|_| ()),
                    "insertion_order" => txn.open_table(TABLE_ORDER).map(|_| ()),
                    _ => txn.open_table(TABLE_META).map(|_| ()),
                };
                opened.with_context(|| format!("打开表 {table} 失败（库可能已损坏）：{}", db_path.display()))?;
            }
            txn.commit()
                .with_context(|| format!("初始化表结构失败：{}", db_path.display()))?;
        }

        // ── 格式检测（读任何记录之前）──
        let (recorded_format, recorded_codec, recorded_layout, has_memories, has_records) = {
            let txn = db
                .begin_read()
                .with_context(|| format!("开启读事务失败：{}", db_path.display()))?;
            let (rf, rc, rl) = {
                let meta = txn
                    .open_table(TABLE_META)
                    .with_context(|| format!("打开表 meta 失败：{}", db_path.display()))?;
                let rd = |k: &str| {
                    meta.get(k.as_bytes())
                        .ok()
                        .flatten()
                        .and_then(|v| std::str::from_utf8(v.value()).ok().map(str::to_string))
                };
                (rd(META_FORMAT), rd(META_CODEC), rd(META_ENUM_LAYOUT))
            };
            let has_memories = {
                let t = txn
                    .open_table(TABLE_MEMORIES)
                    .with_context(|| format!("打开表 memories 失败：{}", db_path.display()))?;
                let mut it = t
                    .iter()
                    .with_context(|| format!("扫描表 memories 失败：{}", db_path.display()))?;
                it.next().is_some()
            };
            let has_records = {
                let t = txn
                    .open_table(TABLE_RECORDS)
                    .with_context(|| format!("打开表 records 失败：{}", db_path.display()))?;
                let mut it = t
                    .iter()
                    .with_context(|| format!("扫描表 records 失败：{}", db_path.display()))?;
                it.next().is_some()
            };
            (rf, rc, rl, has_memories, has_records)
        };
        let fmt_val: Option<u32> = match &recorded_format {
            None => None,
            Some(s) => Some(
                s.trim()
                    .parse::<u32>()
                    .map_err(|_| anyhow::anyhow!("库内记录的数据格式版本无法解析：{s:?}（{}）", db_path.display()))?,
            ),
        };
        if let Some(f) = fmt_val {
            if f > DATA_FORMAT_VERSION {
                return Err(anyhow::anyhow!(
                    "拒绝打开：库的数据格式版本为 {f}，本程序只支持到 {DATA_FORMAT_VERSION}。该库由更新版本的 taodb 写入，请升级 taodb 后再打开（{}）。",
                    db_path.display()
                ));
            }
            if f == 0 {
                return Err(anyhow::anyhow!(
                    "拒绝打开：库的数据格式版本为 0（过旧/非法；本程序支持 {DATA_FORMAT_VERSION}，可迁移的 v1 库应为版本 1）（{}）。",
                    db_path.display()
                ));
            }
        }

        let mut origin = "fresh-v2";
        let mut mode = "fresh";
        if fmt_val == Some(DATA_FORMAT_VERSION) || (fmt_val.is_none() && has_records) {
            if let Some(c) = &recorded_codec
                && c != CODEC_ID
            {
                return Err(anyhow::anyhow!(
                    "拒绝打开：库的编码为 {c:?}，本程序按 {CODEC_ID:?} 解释记录（{}）。",
                    db_path.display()
                ));
            }
            if fmt_val == Some(DATA_FORMAT_VERSION) {
                mode = "recorded";
                origin = "recorded";
            }
        } else {
            // v1 legacy (format 1 / undeclared with v1 memories / empty legacy)
            if let Some(c) = &recorded_codec
                && c != LEGACY_CODEC_ID
            {
                return Err(anyhow::anyhow!(
                    "拒绝打开：库的编码为 {c:?}，本程序按旧 bincode 编码 {LEGACY_CODEC_ID:?} 迁移（{}）。",
                    db_path.display()
                ));
            }
            if let Some(l) = &recorded_layout {
                // Migration: every variant of the current legacy layout must exist at the same index
                // in the recorded layout (trailing variants beyond the current enum are tolerated;
                // records using them fail bincode parse and are skipped visibly).
                crate::model::enum_layout_is_compatible(ENUM_LAYOUT, l)
                    .map_err(|e| anyhow::anyhow!("拒绝打开：枚举布局不兼容 —— {e}（{}）", db_path.display()))?;
            }
            if has_memories {
                let name = db_path.file_name().and_then(|s| s.to_str()).unwrap_or("taodb.redb");
                let backup = db_path.with_file_name(format!("{name}.v1.bak"));
                if !backup.exists() {
                    std::fs::copy(&db_path, &backup)
                        .with_context(|| format!("备份 v1 库失败：{} → {}", db_path.display(), backup.display()))?;
                }
                let (n, skipped) = migrate_v1_records(&db, &backup)?;
                eprintln!(
                    "[taodb] 已将 v1 库迁移到 schema v2（{n} 条记录{}；旧 memories 表保留为只读备份；备份文件：{}）",
                    if skipped > 0 {
                        format!("，跳过 {skipped} 条损坏记录")
                    } else {
                        String::new()
                    },
                    backup.display()
                );
                mode = "migrated";
                origin = "migrated-v1";
            }
        }

        let now = now_ns();
        {
            let txn = db
                .begin_write()
                .with_context(|| format!("开启格式校验写事务失败：{}", db_path.display()))?;
            {
                let mut meta = txn
                    .open_table(TABLE_META)
                    .with_context(|| format!("打开表 meta 失败：{}", db_path.display()))?;
                if mode != "migrated" {
                    let keys = [
                        META_FORMAT,
                        META_CODEC,
                        META_SCHEMA_VERSION,
                        META_WRITTEN_BY,
                        META_WRITTEN_AT,
                        META_TIMELINE_SORT,
                        META_ORDER_VERSION,
                    ];
                    let mut existing: Vec<String> = Vec::new();
                    for k in keys {
                        if meta.get(k.as_bytes()).ok().flatten().is_some() {
                            existing.push(k.to_string());
                        }
                    }
                    let entries: [(&str, String); 7] = [
                        (META_FORMAT, DATA_FORMAT_VERSION.to_string()),
                        (META_CODEC, CODEC_ID.to_string()),
                        (META_SCHEMA_VERSION, crate::schema::SCHEMA_VERSION.to_string()),
                        (META_WRITTEN_BY, env!("CARGO_PKG_VERSION").to_string()),
                        (META_WRITTEN_AT, now.to_string()),
                        (META_TIMELINE_SORT, TIMELINE_SORT_V1.to_string()),
                        (META_ORDER_VERSION, ORDER_VERSION_V1.to_string()),
                    ];
                    for (k, v) in entries {
                        if mode == "fresh" || !existing.iter().any(|e| e == k) {
                            meta.insert(k.as_bytes(), v.as_bytes())
                                .with_context(|| format!("写入格式元信息 {k} 失败：{}", db_path.display()))?;
                        }
                    }
                }
            }
            txn.commit()
                .with_context(|| format!("提交格式元信息失败：{}", db_path.display()))?;
        }
        let written_by = {
            let txn = db.begin_read()?;
            let meta = txn.open_table(TABLE_META)?;
            meta.get(META_WRITTEN_BY.as_bytes())?
                .and_then(|v| std::str::from_utf8(v.value()).ok().map(str::to_string))
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
        };
        let format_info = FormatInfo {
            format: DATA_FORMAT_VERSION,
            codec: CODEC_ID.to_string(),
            written_by,
            origin: origin.to_string(),
        };

        let store = Self {
            db: Some(db),
            cache: RwLock::new(Vec::new()),
            meta_cache: RwLock::new(HashMap::new()),
            recall_boost: RwLock::new(std::collections::HashMap::new()),
            last_error: RwLock::new(None),
            db_path,
            crc_mismatch_count: AtomicUsize::new(0),
            container_counts: RwLock::new(HashMap::new()),
            skipped_records: AtomicUsize::new(0),
            degraded_reason: RwLock::new(degraded_reason),
            format_info,
            write_lock: Mutex::new(()),
            next_seq: AtomicU64::new(0),
            crypto_key: master_key_from_env(),
        };
        store.load_all()?;
        store.finalize_open()?;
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
            .open_table(TABLE_RECORDS)
            .with_context(|| format!("打开表 records 失败（库可能已损坏）：{path}"))?;
        let mut cache = self.cache.write();
        let mut metas: HashMap<String, RecordMeta> = HashMap::new();
        let mut index = 0usize;
        let mut mismatched = 0usize;
        let mut skipped = 0usize;
        let iter = table
            .iter()
            .with_context(|| format!("扫描表 records 失败（库可能已损坏）：{path}"))?;
        for item in iter {
            let (key, val) =
                item.with_context(|| format!("读取第 {index} 条记录失败（已成功加载 {} 条）：{path}", cache.len()))?;
            let record = val.value();
            let key_str = String::from_utf8_lossy(key.value()).to_string();
            let (raw, status) = crate::crc::decode_checked(record);
            match status {
                crate::crc::CrcStatus::Corrupted => {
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
                crate::crc::CrcStatus::Legacy => {}
                crate::crc::CrcStatus::Verified => {}
            }
            let plain: Vec<u8> = if crate::crypto::is_sealed(&raw) {
                match &self.crypto_key {
                    Some(k) => match crate::crypto::open_record(&raw, k) {
                        Ok(p) => p,
                        Err(e) => {
                            skipped += 1;
                            eprintln!("[taodb] 解密记录失败：{path} record key = {key_str}: {e}");
                            *self.last_error.write() =
                                Some(format!("load_all: 解密记录失败（record key = {key_str}）：{e}"));
                            index += 1;
                            continue;
                        }
                    },
                    None => {
                        skipped += 1;
                        eprintln!("[taodb] 记录已加密但未设置 TAODB_MASTER_KEY：{path} record key = {key_str}");
                        *self.last_error.write() = Some(format!(
                            "load_all: 加密记录无法读取（缺少 TAODB_MASTER_KEY），record key = {key_str}"
                        ));
                        index += 1;
                        continue;
                    }
                }
            } else {
                raw
            };
            let env_opt: Option<RecordEnvelope> = match serde_json::from_slice::<RecordEnvelope>(&plain) {
                Ok(e) => Some(e),
                Err(_) => match bincode::deserialize::<Memory>(&plain) {
                    Ok(m) => Some(crate::schema::envelope_from_legacy(&m, now_ns(), None, "raw-legacy")),
                    Err(_) => None,
                },
            };
            let Some(env) = env_opt else {
                skipped += 1;
                eprintln!(
                    "[taodb] 跳过无法解析的记录：{path}\n  record key = {key_str}\n  字节数 = {}",
                    plain.len()
                );
                *self.last_error.write() = Some(format!("load_all: 跳过 1 条无法解析的记录（record key = {key_str}）"));
                index += 1;
                continue;
            };
            if env.schema != crate::schema::SCHEMA_VERSION {
                skipped += 1;
                eprintln!(
                    "[taodb] 跳过 schema 不受支持的记录：{path} record key = {key_str} schema = {}",
                    env.schema
                );
                *self.last_error.write() = Some(format!(
                    "load_all: 跳过 schema 不受支持的记录（record key = {key_str}, schema = {}）",
                    env.schema
                ));
                index += 1;
                continue;
            }
            let id = env.id.clone();
            let meta = env.meta();
            cache.push(env.content);
            metas.insert(id, meta);
            index += 1;
        }
        if mismatched > 0 {
            self.crc_mismatch_count.store(mismatched, Ordering::Relaxed);
        }
        if skipped > 0 {
            self.skipped_records.store(skipped, Ordering::Relaxed);
            eprintln!(
                "[taodb] 警告：{skipped}/{index} 条记录因损坏/无法解析被**跳过**（{path}），已加载 {} 条。\n        详情见 taodb_stats.skipped_records 与 last_error。",
                cache.len()
            );
        }
        // supersession map → 同步目标状态与链接（兼容 v1 直接写 map 的记录/原始记录）
        let map = read_supersession_map_raw(self.db());
        for (target, sup) in &map {
            if let Some(m) = metas.get_mut(target) {
                if m.status == "active" {
                    m.status = "superseded".to_string();
                }
                if !m.links.iter().any(|l| l.link_type == "superseded_by") {
                    m.links.push(LinkV2::new("superseded_by", sup));
                }
            }
        }
        {
            let mut cc = self.container_counts.write();
            cc.clear();
            for mem in cache.iter() {
                let unique: HashSet<&String> = mem.space.containers.iter().collect();
                for c in unique {
                    *cc.entry(c.clone()).or_insert(0) += 1;
                }
            }
        }
        *self.meta_cache.write() = metas;
        eprintln!("loaded {} memories", cache.len());
        Ok(())
    }

    /// 打开后的派生索引校验/迁移（v1.21）。
    ///
    /// - timeline 编码版本：v1.21 起使用符号位翻转（负时间可正确排序）。
    ///   旧库的 timeline 是派生物，直接从 memories 重建即可，无需改 Memory 格式。
    /// - insertion_order：持久化插入序号；旧库首次打开时按既有顺序建立。
    fn finalize_open(&self) -> Result<()> {
        let _g = self.write_lock.lock();
        self.ensure_timeline_encoding_locked()?;
        self.ensure_order_index_locked()?;
        Ok(())
    }

    fn ensure_timeline_encoding_locked(&self) -> Result<()> {
        let current = {
            let txn = self.db().begin_read()?;
            let meta = txn.open_table(TABLE_META)?;
            meta.get(META_TIMELINE_SORT.as_bytes())?
                .and_then(|v| std::str::from_utf8(v.value()).ok().map(str::to_string))
        };
        if current.as_deref() == Some(TIMELINE_SORT_V1) {
            return Ok(());
        }
        let entries: Vec<(Vec<u8>, String)> = {
            let cache = self.cache.read();
            cache
                .iter()
                .map(|m| (timeline_key(m.time.absolute_ns, &m.id.to_string()), m.id.to_string()))
                .collect()
        };
        let txn = self.db().begin_write()?;
        {
            let mut tl = txn.open_table(TABLE_TIMELINE)?;
            let keys: Vec<Vec<u8>> = tl.iter()?.flatten().map(|(k, _)| k.value().to_vec()).collect();
            for k in keys {
                tl.remove(k.as_slice())?;
            }
            for (k, id) in &entries {
                tl.insert(k.as_slice(), id.as_bytes())?;
            }
            let mut meta = txn.open_table(TABLE_META)?;
            meta.insert(META_TIMELINE_SORT.as_bytes(), TIMELINE_SORT_V1.as_bytes())?;
        }
        txn.commit()?;
        Ok(())
    }

    fn ensure_order_index_locked(&self) -> Result<()> {
        let (recorded, order_entries): (Option<String>, Vec<(u64, String)>) = {
            let txn = self.db().begin_read()?;
            let meta = txn.open_table(TABLE_META)?;
            let recorded = meta
                .get(META_ORDER_VERSION.as_bytes())?
                .and_then(|v| std::str::from_utf8(v.value()).ok().map(str::to_string));
            let table = txn.open_table(TABLE_ORDER)?;
            let mut entries = Vec::new();
            for item in table.iter()?.flatten() {
                let (k, v) = item;
                if k.value().len() == 8
                    && let Ok(seq) = <[u8; 8]>::try_from(k.value()).map(u64::from_be_bytes)
                    && let Ok(id) = std::str::from_utf8(v.value())
                {
                    entries.push((seq, id.to_string()));
                }
            }
            (recorded, entries)
        };
        let mut cache = self.cache.write();
        let mut valid = recorded.as_deref() == Some(ORDER_VERSION_V1) && order_entries.len() == cache.len();
        if valid {
            let mut seen = HashSet::new();
            for (_, id) in &order_entries {
                if !seen.insert(id.clone()) || !cache.iter().any(|m| m.id.to_string() == *id) {
                    valid = false;
                    break;
                }
            }
        }
        if valid {
            let max_seq = order_entries.iter().map(|(s, _)| *s).max();
            let mut by_id: HashMap<String, Memory> = cache.drain(..).map(|m| (m.id.to_string(), m)).collect();
            let mut ordered = Vec::with_capacity(order_entries.len());
            for (_, id) in order_entries {
                if let Some(m) = by_id.remove(&id) {
                    ordered.push(m);
                }
            }
            // 理论上不会有余项；若出现（并发损坏/外部修改），保留它们并重建顺序。
            let had_leftover = !by_id.is_empty();
            if had_leftover {
                ordered.extend(by_id.into_values());
            }
            *cache = ordered;
            self.next_seq
                .store(max_seq.map(|s| s.saturating_add(1)).unwrap_or(0), Ordering::SeqCst);
            if had_leftover {
                drop(cache);
                return self.rebuild_order_index_locked();
            }
            Ok(())
        } else {
            drop(cache);
            self.rebuild_order_index_locked()
        }
    }

    fn rebuild_order_index_locked(&self) -> Result<()> {
        let cache = self.cache.read();
        let ids: Vec<String> = cache.iter().map(|m| m.id.to_string()).collect();
        drop(cache);
        let txn = self.db().begin_write()?;
        {
            let mut ot = txn.open_table(TABLE_ORDER)?;
            let keys: Vec<Vec<u8>> = ot.iter()?.flatten().map(|(k, _)| k.value().to_vec()).collect();
            for k in keys {
                ot.remove(k.as_slice())?;
            }
            for (i, id) in ids.iter().enumerate() {
                ot.insert((i as u64).to_be_bytes().as_slice(), id.as_bytes())?;
            }
            let mut meta = txn.open_table(TABLE_META)?;
            meta.insert(META_ORDER_VERSION.as_bytes(), ORDER_VERSION_V1.as_bytes())?;
        }
        txn.commit()?;
        self.next_seq.store(ids.len() as u64, Ordering::SeqCst);
        Ok(())
    }

    /// 取一个内存中的完整 envelope（内容来自 cache，元数据来自 meta_cache）。
    fn envelope_of(&self, id: &str) -> Option<RecordEnvelope> {
        let content = self.cache.read().iter().find(|m| m.id.to_string() == id).cloned()?;
        let meta = self.meta_cache.read().get(id).cloned()?;
        Some(env_from_meta(&meta, content))
    }

    /// v2：按 ID 取完整 envelope（tombstoned 返回元数据 + 空 content；purged 返回 None）。
    pub fn get_record(&self, id: &str) -> Option<RecordEnvelope> {
        self.envelope_of(id)
    }

    /// v2：取记录元数据（所有状态，含 tombstoned / archived / inbox / derived）。
    pub fn meta(&self, id: &str) -> Option<RecordMeta> {
        self.meta_cache.read().get(id).cloned()
    }

    /// v2：在 meta 读锁内访问全部元数据。
    pub fn with_meta<R>(&self, f: impl FnOnce(&HashMap<String, RecordMeta>) -> R) -> R {
        let guard = self.meta_cache.read();
        f(&guard)
    }

    /// v2：全部记录（含所有状态；tombstoned 为已脱敏 content）。顺序 = cache 插入顺序。
    pub fn all_records(&self) -> Vec<RecordEnvelope> {
        let cache = self.cache.read();
        let metas = self.meta_cache.read();
        cache
            .iter()
            .filter_map(|m| {
                let id = m.id.to_string();
                let meta = metas.get(&id)?;
                Some(env_from_meta(meta, m.clone()))
            })
            .collect()
    }

    pub fn audit_log(&self, after_seq: Option<u64>, limit: usize) -> Vec<AuditEvent> {
        crate::audit::read(self.db(), after_seq, limit)
    }

    pub fn verify_audit(&self) -> AuditVerification {
        crate::audit::verify(self.db())
    }

    /// v2：列表/详情用的迁移/格式摘要。
    pub fn migration_info(&self) -> serde_json::Value {
        let mut by_kind: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        let mut by_status: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        for meta in self.meta_cache.read().values() {
            *by_kind.entry(meta.kind.clone()).or_insert(0) += 1;
            *by_status.entry(meta.status.clone()).or_insert(0) += 1;
        }
        let (head_seq, head_hash, migrated_from, migrated_at) = {
            let txn = self.db().begin_read().ok();
            let read = |k: &str| -> Option<String> {
                let txn = txn.as_ref()?;
                let meta = txn.open_table(TABLE_META).ok()?;
                meta.get(k.as_bytes())
                    .ok()
                    .flatten()
                    .and_then(|v| std::str::from_utf8(v.value()).ok().map(str::to_string))
            };
            (
                read(crate::audit::META_AUDIT_HEAD_SEQ),
                read(crate::audit::META_AUDIT_HEAD_HASH),
                read(META_MIGRATED_FROM),
                read(META_MIGRATED_AT),
            )
        };
        let name = self
            .db_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("taodb.redb");
        let backup = self.db_path.with_file_name(format!("{name}.v1.bak"));
        serde_json::json!({
            "schema_version": crate::schema::SCHEMA_VERSION,
            "format": self.format_info.format,
            "codec": self.format_info.codec,
            "written_by": self.format_info.written_by,
            "origin": self.format_info.origin,
            "migrated_from": migrated_from,
            "migrated_at": migrated_at,
            "backup_path": backup.file_name().and_then(|s| s.to_str()).unwrap_or("taodb.redb.v1.bak"),
            "backup_exists": backup.exists(),
            "memory_count": self.count(),
            "counts_by_kind": by_kind,
            "counts_by_status": by_status,
            "timelines": self.timelines().iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            "audit_head_seq": head_seq,
            "audit_head_hash": head_hash,
        })
    }

    // ── v2 timelines ──

    pub fn timelines(&self) -> Vec<TimelineDef> {
        let txn = match self.db().begin_read() {
            Ok(t) => t,
            Err(_) => return Vec::new(),
        };
        let Ok(meta) = txn.open_table(TABLE_META) else {
            return Vec::new();
        };
        let raw = meta
            .get(META_TIMELINES.as_bytes())
            .ok()
            .flatten()
            .and_then(|v| std::str::from_utf8(v.value()).ok().map(str::to_string));
        raw.and_then(|s| serde_json::from_str::<Vec<TimelineDef>>(&s).ok())
            .unwrap_or_default()
    }

    pub fn define_timeline(&self, def: &TimelineDef) -> Result<()> {
        if def.name.trim().is_empty() || def.name.len() > 64 {
            anyhow::bail!("invalid_timeline: name must be 1..=64 bytes");
        }
        if def.name.contains('|') || def.name.chars().any(|c| c.is_control()) {
            anyhow::bail!("invalid_timeline: name must not contain '|' or control characters");
        }
        let _g = self.write_lock.lock();
        let now = now_ns();
        let mut list = self.timelines();
        let mut d = def.clone();
        d.created_at_ns = if def.created_at_ns == 0 { now } else { def.created_at_ns };
        if let Some(slot) = list.iter_mut().find(|t| t.name == d.name) {
            *slot = d.clone();
        } else {
            list.push(d.clone());
        }
        let encoded = serde_json::to_string(&list)?;
        let txn = self.db().begin_write()?;
        {
            let mut meta = txn.open_table(TABLE_META)?;
            meta.insert(META_TIMELINES.as_bytes(), encoded.as_bytes())?;
        }
        let audit_seq = append_audit(
            &txn,
            "timeline_define",
            "local",
            &[],
            None,
            None,
            None,
            serde_json::json!({"name": d.name, "unit": d.unit}),
            now,
        )?;
        txn.commit()?;
        let _ = audit_seq;
        Ok(())
    }

    // ── v2 remember / write ──

    /// 确定性重复/冲突候选发现（不裁决、不改写）。
    fn find_related_locked(&self, env: &RecordEnvelope) -> (Vec<String>, Vec<String>) {
        let mut dups = Vec::new();
        let mut conflicts = Vec::new();
        if env.kind == "supersession"
            || env.kind == "capture"
            || env.links.iter().any(|l| l.link_type == "derived_from")
        {
            return (dups, conflicts);
        }
        let new_text = crate::schema::text_of_memory(&env.content);
        if new_text.trim().is_empty() {
            return (dups, conflicts);
        }
        let new_tags: HashSet<&String> = env.tags.iter().collect();
        let cache = self.cache.read();
        let metas = self.meta_cache.read();
        for m in cache.iter() {
            let id = m.id.to_string();
            if id == env.id {
                continue;
            }
            let Some(meta) = metas.get(&id) else { continue };
            if meta.status == "tombstoned" || meta.is_derived() || meta.is_inbox() || meta.kind == "supersession" {
                continue;
            }
            if meta.kind != env.kind {
                continue;
            }
            let old_text = crate::schema::text_of_memory(m);
            let (_, ratio) = crate::recall::lexical_overlap(&new_text, &old_text);
            let tags_overlap = m.space.containers.iter().any(|t| new_tags.contains(t));
            if tags_overlap && ratio >= 0.8 {
                if dups.len() < 5 {
                    dups.push(id);
                }
            } else if tags_overlap
                && matches!(env.kind.as_str(), "constraint" | "decision" | "fact")
                && ratio >= 0.3
                && env.version.content_hash != meta.version.content_hash
                && conflicts.len() < 5
            {
                conflicts.push(id);
            }
        }
        (dups, conflicts)
    }

    fn apply_env_after_commit(&self, env: &RecordEnvelope, old: Option<&RecordEnvelope>, seq: Option<u64>) {
        {
            let mut cache = self.cache.write();
            if let Some(existing) = cache.iter_mut().find(|m| m.id.to_string() == env.id) {
                *existing = env.content.clone();
            } else {
                cache.push(env.content.clone());
            }
        }
        self.meta_cache.write().insert(env.id.clone(), env.meta());
        if let Some(s) = seq {
            self.next_seq.store(s.saturating_add(1), Ordering::SeqCst);
        }
        if let Some(old) = old {
            self.dec_container_refs(&old.content.space.containers);
        }
        self.inc_container_refs(&env.content.space.containers);
    }

    /// v2 写入：构建 envelope（正交轴 + 四元时间 + 版本）、单事务写记录/索引/审计。
    pub fn remember(&self, mem: &Memory, opts: &RememberOptions) -> Result<WriteResult> {
        let _g = self.write_lock.lock();
        let id = mem.id.to_string();
        let prev = self.envelope_of(&id);
        if let Some(p) = &prev
            && p.status == "tombstoned"
        {
            anyhow::bail!("tombstoned_record_not_writable: {id} (use taodb_get to inspect metadata)");
        }
        match (opts.expected_revision, prev.as_ref()) {
            (Some(r), Some(p)) if p.version.revision != r => {
                anyhow::bail!(
                    "version_conflict: expected revision {r}, current {}",
                    p.version.revision
                );
            }
            (Some(r), None) if r != 0 => {
                anyhow::bail!("version_conflict: record not found for expected revision {r}");
            }
            _ => {}
        }
        let now = opts.now_ns.unwrap_or_else(now_ns);
        let env = crate::schema::build_envelope(mem, prev.as_ref(), opts, now).map_err(|e| anyhow::anyhow!(e))?;
        let (dups, conflicts) = self.find_related_locked(&env);
        let seq = if prev.is_none() {
            Some(self.next_seq.load(Ordering::SeqCst))
        } else {
            None
        };
        let action = if opts.capture {
            "capture"
        } else if prev.is_some() {
            "update"
        } else {
            "remember"
        };
        let actor = opts.actor.clone().unwrap_or_else(|| env.provenance.actor.clone());
        let detail = serde_json::json!({
            "kind": env.kind, "tier": env.tier, "revision": env.version.revision, "status": env.status,
            "capture": opts.capture, "possible_duplicates": dups, "possible_conflicts": conflicts,
        });
        let txn = self.db().begin_write()?;
        txn_put_record(&txn, &env, prev.as_ref().map(|p| &p.content), self.crypto_key.as_ref())?;
        if let Some(s) = seq {
            txn_put_order(&txn, s, &env.id)?;
        }
        let audit_seq = append_audit(
            &txn,
            action,
            &actor,
            std::slice::from_ref(&id),
            prev.as_ref().map(|p| p.version.content_hash.clone()),
            Some(env.version.content_hash.clone()),
            None,
            detail,
            now,
        )?;
        txn.commit()?;
        self.apply_env_after_commit(&env, prev.as_ref(), seq);
        let mut warnings = Vec::new();
        if opts.capture {
            warnings.push(format!(
                "captured to inbox (status={}); not visible to recall until promoted; expires in {} day(s)",
                env.status,
                env.retention.ttl_days.unwrap_or(7)
            ));
        }
        Ok(WriteResult {
            record: env,
            warnings,
            possible_duplicates: dups,
            possible_conflicts: conflicts,
            audit_seq: Some(audit_seq),
        })
    }

    pub fn put(&self, mem: &Memory) -> Result<()> {
        self.remember(mem, &RememberOptions::default()).map(|_| ())
    }

    /// v2 import：尽量按 envelope 原样写入（保留 id/version/status/timeline 等；校验 schema）。
    pub fn import_record(&self, env: &RecordEnvelope) -> Result<RecordEnvelope> {
        crate::schema::validate_envelope(env).map_err(|e| anyhow::anyhow!("import_error: {e}"))?;
        let _g = self.write_lock.lock();
        let now = now_ns();
        let prev = self.envelope_of(&env.id);
        let mut env = env.clone();
        env.version.content_hash = crate::schema::content_hash(&env.content);
        if env.time.recorded == 0 {
            env.time.recorded = now;
        }
        if env.version.created_at_ns == 0 {
            env.version.created_at_ns = env.time.recorded;
        }
        if env.version.updated_at_ns == 0 {
            env.version.updated_at_ns = env.version.created_at_ns;
        }
        let seq = if prev.is_none() {
            Some(self.next_seq.load(Ordering::SeqCst))
        } else {
            None
        };
        let txn = self.db().begin_write()?;
        txn_put_record(&txn, &env, prev.as_ref().map(|p| &p.content), self.crypto_key.as_ref())?;
        if let Some(s) = seq {
            txn_put_order(&txn, s, &env.id)?;
        }
        {
            let mut st = txn.open_table(TABLE_SUPERSESSION)?;
            for l in &env.links {
                if l.link_type == "supersedes" {
                    st.insert(l.target.as_bytes(), env.id.as_bytes())?;
                }
            }
        }
        let audit_seq = append_audit(
            &txn,
            "remember",
            "import",
            &[env.id.clone()],
            prev.as_ref().map(|p| p.version.content_hash.clone()),
            Some(env.version.content_hash.clone()),
            None,
            serde_json::json!({"import": true}),
            now,
        )?;
        txn.commit()?;
        self.apply_env_after_commit(&env, prev.as_ref(), seq);
        let _ = audit_seq;
        Ok(env)
    }

    // ── v2 supersede / retract / link ──

    /// v2 原子取代（带 expected_revision 与 reason）：supersession 记录 + 目标状态/链接 + map + 审计同一事务。
    pub fn supersede_checked(
        &self,
        target_id: &str,
        supersession: &Memory,
        opts: &SupersedeOptions,
    ) -> Result<SupersedeOutcome> {
        let _g = self.write_lock.lock();
        let now = opts.now_ns.unwrap_or_else(now_ns);
        let actor = opts.actor.clone().unwrap_or_else(|| "local".to_string());
        let Some(target) = self.envelope_of(target_id) else {
            anyhow::bail!("not_found: target memory not found: {target_id}");
        };
        if target.kind == "supersession" || target.content.is_supersession() {
            anyhow::bail!("cannot supersede a supersession record: {target_id}");
        }
        if target.status == "tombstoned" {
            anyhow::bail!("not_found: target memory is tombstoned: {target_id}");
        }
        if let Some(r) = opts.expected_revision
            && target.version.revision != r
        {
            anyhow::bail!(
                "version_conflict: expected revision {r}, current {}",
                target.version.revision
            );
        }
        let sup_id = supersession.id.to_string();
        if sup_id == target_id {
            anyhow::bail!("supersession memory id must differ from target id");
        }
        let reason = opts.reason.clone().unwrap_or_else(|| "superseded".to_string());
        let prev_sup = self.envelope_of(&sup_id);
        let mut sup_mem = supersession.clone();
        sup_mem.memory_type = crate::model::MemoryType::Supersession;
        let ropts = RememberOptions {
            links: vec![LinkV2::new("supersedes", target_id)],
            actor: Some(actor.clone()),
            now_ns: Some(now),
            ..Default::default()
        };
        let sup_env =
            crate::schema::build_envelope(&sup_mem, prev_sup.as_ref(), &ropts, now).map_err(|e| anyhow::anyhow!(e))?;
        let mut target_new = target.clone();
        target_new.links.retain(|l| l.link_type != "superseded_by");
        target_new.links.push(LinkV2::new("superseded_by", &sup_id));
        target_new.status = "superseded".to_string();
        target_new.version.revision = target.version.revision.saturating_add(1);
        target_new.version.updated_at_ns = now;
        let sup_seq = if prev_sup.is_none() {
            Some(self.next_seq.load(Ordering::SeqCst))
        } else {
            None
        };
        let txn = self.db().begin_write()?;
        txn_put_record(
            &txn,
            &sup_env,
            prev_sup.as_ref().map(|p| &p.content),
            self.crypto_key.as_ref(),
        )?;
        if let Some(s) = sup_seq {
            txn_put_order(&txn, s, &sup_id)?;
        }
        txn_put_record(&txn, &target_new, Some(&target.content), self.crypto_key.as_ref())?;
        {
            let mut st = txn.open_table(TABLE_SUPERSESSION)?;
            st.insert(target_id.as_bytes(), sup_id.as_bytes())?;
        }
        append_audit(
            &txn,
            "supersede",
            &actor,
            &[target_id.to_string(), sup_id.clone()],
            Some(target.version.content_hash.clone()),
            Some(sup_env.version.content_hash.clone()),
            Some(&reason),
            serde_json::json!({"supersession_id": sup_id, "target_id": target_id, "target_revision": target_new.version.revision}),
            now,
        )?;
        txn.commit()?;
        self.apply_env_after_commit(&sup_env, prev_sup.as_ref(), sup_seq);
        self.apply_env_after_commit(&target_new, Some(&target), None);
        Ok(SupersedeOutcome {
            supersession_id: sup_id,
            target_id: target_id.to_string(),
            revision: target_new.version.revision,
        })
    }

    pub fn retract(
        &self,
        target_id: &str,
        reason: &str,
        expected_revision: Option<u64>,
        actor: &str,
        provenance: Option<crate::schema::ProvenanceV2>,
    ) -> Result<bool> {
        let _g = self.write_lock.lock();
        let Some(prev) = self.envelope_of(target_id) else {
            return Ok(false);
        };
        if prev.kind == "supersession" || prev.content.is_supersession() {
            anyhow::bail!("cannot retract a supersession record: {target_id}");
        }
        if prev.status == "tombstoned" {
            anyhow::bail!("not_found: record is tombstoned: {target_id}");
        }
        if let Some(r) = expected_revision
            && prev.version.revision != r
        {
            anyhow::bail!(
                "version_conflict: expected revision {r}, current {}",
                prev.version.revision
            );
        }
        let now = now_ns();
        let mut env = prev.clone();
        env.status = "retracted".to_string();
        env.version.revision = prev.version.revision.saturating_add(1);
        env.version.updated_at_ns = now;
        if let Some(p) = provenance {
            env.provenance = p;
        }
        let txn = self.db().begin_write()?;
        txn_put_record(&txn, &env, Some(&prev.content), self.crypto_key.as_ref())?;
        append_audit(
            &txn,
            "retract",
            actor,
            &[target_id.to_string()],
            Some(prev.version.content_hash.clone()),
            Some(env.version.content_hash.clone()),
            Some(reason),
            serde_json::json!({"revision": env.version.revision}),
            now,
        )?;
        txn.commit()?;
        self.apply_env_after_commit(&env, Some(&prev), None);
        Ok(true)
    }

    /// v2 添加轻量 link（supersede/retract 之外的边：refines/derived_from/contradicts/depends_on/related）。
    pub fn add_link(
        &self,
        from_id: &str,
        to_id: &str,
        link_type: &str,
        expected_revision: Option<u64>,
        actor: &str,
    ) -> Result<()> {
        let allowed = ["refines", "derived_from", "contradicts", "depends_on", "related"];
        if !allowed.contains(&link_type) {
            anyhow::bail!(
                "invalid_link_type: {link_type:?} (use invalidate op=supersede for supersedes; allowed: {allowed:?})"
            );
        }
        if from_id == to_id {
            anyhow::bail!("invalid_link: self-links are not allowed");
        }
        let _g = self.write_lock.lock();
        let Some(from) = self.envelope_of(from_id) else {
            anyhow::bail!("not_found: {from_id}");
        };
        let Some(to) = self.envelope_of(to_id) else {
            anyhow::bail!("not_found: {to_id}");
        };
        if from.status == "tombstoned" || to.status == "tombstoned" {
            anyhow::bail!("invalid_link: tombstoned records cannot be linked");
        }
        if let Some(r) = expected_revision
            && from.version.revision != r
        {
            anyhow::bail!(
                "version_conflict: expected revision {r}, current {}",
                from.version.revision
            );
        }
        if from.links.iter().any(|l| l.link_type == link_type && l.target == to_id) {
            return Ok(());
        }
        let now = now_ns();
        let mut env = from.clone();
        env.links.push(LinkV2::new(link_type, to_id));
        env.version.revision = from.version.revision.saturating_add(1);
        env.version.updated_at_ns = now;
        let txn = self.db().begin_write()?;
        txn_put_record(&txn, &env, Some(&from.content), self.crypto_key.as_ref())?;
        append_audit(
            &txn,
            "link",
            actor,
            &[from_id.to_string(), to_id.to_string()],
            Some(from.version.content_hash.clone()),
            Some(env.version.content_hash.clone()),
            None,
            serde_json::json!({"link_type": link_type, "from": from_id, "to": to_id}),
            now,
        )?;
        txn.commit()?;
        self.apply_env_after_commit(&env, Some(&from), None);
        Ok(())
    }

    // ── v2 forgetting ladder ──

    /// v2 遗忘阶梯：archive / tombstone / purge / crypto_shred。
    pub fn retire(
        &self,
        memory_id: &str,
        mode: RetireMode,
        expected_revision: Option<u64>,
        actor: Option<&str>,
    ) -> Result<RetireOutcome> {
        self.retire_with_reason(memory_id, mode, expected_revision, actor, None)
    }

    /// v2 遗忘阶梯（带 reason 写审计）。
    pub fn retire_with_reason(
        &self,
        memory_id: &str,
        mode: RetireMode,
        expected_revision: Option<u64>,
        actor: Option<&str>,
        reason: Option<&str>,
    ) -> Result<RetireOutcome> {
        let _g = self.write_lock.lock();
        let now = now_ns();
        let actor = actor.unwrap_or("local").to_string();
        if mode == RetireMode::CryptoShred && self.crypto_key.is_none() {
            anyhow::bail!(
                "crypto_shred_requires_master_key: set TAODB_MASTER_KEY to enable at-rest sealing before using crypto_shred"
            );
        }
        let Some(prev) = self.envelope_of(memory_id) else {
            return Ok(RetireOutcome {
                found: false,
                mode,
                id: memory_id.to_string(),
                revision: None,
                audit_seq: None,
            });
        };
        if let Some(r) = expected_revision
            && prev.version.revision != r
        {
            anyhow::bail!(
                "version_conflict: expected revision {r}, current {}",
                prev.version.revision
            );
        }
        match mode {
            RetireMode::Archive => {
                let mut env = prev.clone();
                env.status = "archived".to_string();
                env.version.revision = prev.version.revision.saturating_add(1);
                env.version.updated_at_ns = now;
                let txn = self.db().begin_write()?;
                txn_put_record(&txn, &env, Some(&prev.content), self.crypto_key.as_ref())?;
                let audit_seq = append_audit(
                    &txn,
                    "archive",
                    &actor,
                    std::slice::from_ref(&prev.id),
                    Some(prev.version.content_hash.clone()),
                    Some(env.version.content_hash.clone()),
                    reason,
                    serde_json::json!({"mode":"archive","revision":env.version.revision}),
                    now,
                )?;
                txn.commit()?;
                self.apply_env_after_commit(&env, Some(&prev), None);
                Ok(RetireOutcome {
                    found: true,
                    mode,
                    id: prev.id.clone(),
                    revision: Some(env.version.revision),
                    audit_seq: Some(audit_seq),
                })
            }
            RetireMode::Tombstone | RetireMode::CryptoShred => {
                if mode == RetireMode::CryptoShred && self.crypto_key.is_none() {
                    anyhow::bail!(
                        "crypto_shred_requires_master_key: set TAODB_MASTER_KEY to enable at-rest sealing before using crypto_shred"
                    );
                }
                let env = crate::schema::tombstone_envelope(&prev, now, mode == RetireMode::CryptoShred);
                let action = if mode == RetireMode::CryptoShred {
                    "crypto_shred"
                } else {
                    "tombstone"
                };
                let txn = self.db().begin_write()?;
                txn_put_record(&txn, &env, Some(&prev.content), self.crypto_key.as_ref())?;
                let audit_seq = append_audit(
                    &txn,
                    action,
                    &actor,
                    std::slice::from_ref(&prev.id),
                    Some(prev.version.content_hash.clone()),
                    Some(env.version.content_hash.clone()),
                    reason,
                    serde_json::json!({"mode": mode.as_str(), "revision": env.version.revision, "crypto_shred": mode == RetireMode::CryptoShred}),
                    now,
                )?;
                txn.commit()?;
                self.apply_env_after_commit(&env, Some(&prev), None);
                Ok(RetireOutcome {
                    found: true,
                    mode,
                    id: prev.id.clone(),
                    revision: Some(env.version.revision),
                    audit_seq: Some(audit_seq),
                })
            }
            RetireMode::Purge => {
                let is_sup = prev.kind == "supersession" || prev.content.is_supersession();
                let (victims, revived): (Vec<RecordEnvelope>, Vec<RecordEnvelope>) = if is_sup {
                    let map = self.superseded_map();
                    let mut revived = Vec::new();
                    for (t, s) in &map {
                        if s == &prev.id
                            && let Some(te) = self.envelope_of(t)
                        {
                            let mut ne = te.clone();
                            ne.links
                                .retain(|l| !(l.link_type == "superseded_by" && l.target == prev.id));
                            if ne.status == "superseded" {
                                ne.status = "active".to_string();
                            }
                            ne.version.revision = ne.version.revision.saturating_add(1);
                            ne.version.updated_at_ns = now;
                            revived.push(ne);
                        }
                    }
                    (vec![prev.clone()], revived)
                } else {
                    let mut ids: HashSet<String> = HashSet::new();
                    ids.insert(prev.id.clone());
                    if let Some(sup_id) = self.superseded_by(&prev.id) {
                        ids.insert(sup_id);
                    }
                    {
                        let cache = self.cache.read();
                        for m in cache.iter() {
                            if m.is_supersession() && m.events.iter().any(|e| e.what.contains(&prev.id)) {
                                ids.insert(m.id.to_string());
                            }
                        }
                    }
                    let victims: Vec<RecordEnvelope> = ids.iter().filter_map(|id| self.envelope_of(id)).collect();
                    (victims, Vec::new())
                };
                let id_set: HashSet<String> = victims.iter().map(|v| v.id.clone()).collect();
                let hashes: Vec<String> = victims.iter().map(|v| v.version.content_hash.clone()).collect();
                let txn = self.db().begin_write()?;
                let victims_mem: Vec<Memory> = victims.iter().map(|v| v.content.clone()).collect();
                txn_delete_memory_entries(&txn, &victims_mem, &id_set)?;
                for ne in &revived {
                    let old = self.envelope_of(&ne.id);
                    txn_put_record(&txn, ne, old.as_ref().map(|o| &o.content), self.crypto_key.as_ref())?;
                }
                let audit_seq = append_audit(
                    &txn,
                    "purge",
                    &actor,
                    &id_set.iter().cloned().collect::<Vec<_>>(),
                    Some(hashes.join(",")),
                    None,
                    reason,
                    serde_json::json!({"mode":"purge","cascaded": victims.len().saturating_sub(1), "revived": revived.iter().map(|r| r.id.clone()).collect::<Vec<_>>()}),
                    now,
                )?;
                txn.commit()?;
                {
                    let mut cache = self.cache.write();
                    cache.retain(|m| !id_set.contains(&m.id.to_string()));
                }
                {
                    let mut metas = self.meta_cache.write();
                    for id in &id_set {
                        metas.remove(id);
                    }
                }
                for v in &victims {
                    self.dec_container_refs(&v.content.space.containers);
                }
                for ne in &revived {
                    if let Some(slot) = self.cache.write().iter_mut().find(|m| m.id.to_string() == ne.id) {
                        *slot = ne.content.clone();
                    }
                    self.meta_cache.write().insert(ne.id.clone(), ne.meta());
                }
                self.recall_boost.write().retain(|k, _| !id_set.contains(k));
                Ok(RetireOutcome {
                    found: true,
                    mode,
                    id: prev.id.clone(),
                    revision: None,
                    audit_seq: Some(audit_seq),
                })
            }
        }
    }

    // ── v2 capture inbox ──

    pub fn inbox(&self, now: i64) -> Vec<InboxItem> {
        let cache = self.cache.read();
        let metas = self.meta_cache.read();
        let mut out: Vec<InboxItem> = Vec::new();
        for (id, meta) in metas.iter() {
            if !meta.is_inbox() {
                continue;
            }
            let Some(m) = cache.iter().find(|m| m.id.to_string() == *id) else {
                continue;
            };
            let expires_at_ns = meta.capture_expires_at_ns();
            out.push(InboxItem {
                id: id.clone(),
                kind: meta.kind.clone(),
                status: meta.status.clone(),
                text: crate::schema::text_of_memory(m),
                captured_at_ns: meta.captured_at_ns().unwrap_or(meta.time.recorded),
                expires_at_ns,
                expired: expires_at_ns.is_some_and(|e| e < now),
                tags: meta.tags.clone(),
                source: meta.provenance.source.clone(),
                revision: meta.version.revision,
            });
        }
        out.sort_by(|a, b| a.captured_at_ns.cmp(&b.captured_at_ns).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn promote_inbox(
        &self,
        ids: &[String],
        authority: &str,
        kind: Option<&str>,
        tier: Option<&str>,
        actor: &str,
    ) -> Result<Vec<String>> {
        if !matches!(authority, "user" | "user_confirmed" | "project_policy") {
            anyhow::bail!(
                "invalid_authority: promote requires authority in [user, user_confirmed, project_policy], got {authority:?}"
            );
        }
        if let Some(k) = kind
            && !crate::schema::is_user_kind(k)
        {
            anyhow::bail!("invalid_kind: {k:?} (expected one of {:?})", crate::schema::USER_KINDS);
        }
        if let Some(t) = tier
            && !crate::schema::is_valid_tier(t)
        {
            anyhow::bail!("invalid_tier: {t:?}");
        }
        if ids.is_empty() {
            anyhow::bail!("invalid_ids: ids must not be empty");
        }
        let _g = self.write_lock.lock();
        let now = now_ns();
        let mut plans: Vec<(RecordEnvelope, RecordEnvelope)> = Vec::new();
        for id in ids {
            let Some(prev) = self.envelope_of(id) else {
                anyhow::bail!("not_found: {id}");
            };
            if !prev.meta().is_inbox() {
                anyhow::bail!("not_inbox: {id} (status={})", prev.status);
            }
            let new_kind = kind.map(str::to_string).unwrap_or_else(|| "event".to_string());
            if tier.is_some() && new_kind != "constraint" {
                anyhow::bail!("tier_only_for_constraint: tier requires kind=constraint on promote");
            }
            if new_kind == "constraint" && tier == Some("always") && !crate::schema::authority_can_always(authority) {
                anyhow::bail!("always_requires_confirmed_authority: got {authority:?}");
            }
            let mut env = prev.clone();
            env.kind = new_kind.clone();
            env.status = "active".to_string();
            env.tier = if new_kind == "constraint" {
                Some(tier.unwrap_or("scoped").to_string())
            } else {
                None
            };
            env.provenance.source = "user_confirmed".to_string();
            env.provenance.authority = authority.to_string();
            env.content.memory_type = if new_kind == "constraint" {
                crate::model::MemoryType::Constraint
            } else {
                crate::model::MemoryType::Narrative
            };
            env.tags = env.content.space.containers.clone();
            env.anchors = crate::schema::derive_anchors(&env.content, &env.anchors);
            env.retention.floor = env.content.energy_floor;
            if new_kind == "constraint" {
                env.retention.policy = "permanent".to_string();
            }
            if let Some(obj) = env.extensions.as_object_mut() {
                obj.remove("capture");
            }
            env.version.revision = prev.version.revision.saturating_add(1);
            env.version.updated_at_ns = now;
            env.version.content_hash = crate::schema::content_hash(&env.content);
            plans.push((prev, env));
        }
        let promoted: Vec<String> = plans.iter().map(|(p, _)| p.id.clone()).collect();
        let txn = self.db().begin_write()?;
        for (prev, env) in &plans {
            txn_put_record(&txn, env, Some(&prev.content), self.crypto_key.as_ref())?;
        }
        append_audit(
            &txn,
            "promote",
            actor,
            &promoted,
            None,
            None,
            None,
            serde_json::json!({"authority": authority, "kind": kind, "tier": tier}),
            now,
        )?;
        txn.commit()?;
        for (prev, env) in &plans {
            self.apply_env_after_commit(env, Some(prev), None);
        }
        Ok(promoted)
    }

    pub fn reject_inbox(
        &self,
        ids: &[String],
        reason: Option<&str>,
        actor: &str,
        now_ns: Option<i64>,
    ) -> Result<usize> {
        if ids.is_empty() {
            anyhow::bail!("invalid_ids: ids must not be empty");
        }
        let _g = self.write_lock.lock();
        let now = now_ns.unwrap_or_else(crate::schema::now_ns);
        let mut plans: Vec<(RecordEnvelope, RecordEnvelope)> = Vec::new();
        for id in ids {
            let Some(prev) = self.envelope_of(id) else {
                anyhow::bail!("not_found: {id}");
            };
            if !prev.meta().is_inbox() {
                anyhow::bail!("not_inbox: {id} (status={})", prev.status);
            }
            let mut env = prev.clone();
            env.status = "rejected".to_string();
            env.version.revision = prev.version.revision.saturating_add(1);
            env.version.updated_at_ns = now;
            plans.push((prev, env));
        }
        let rejected: Vec<String> = plans.iter().map(|(p, _)| p.id.clone()).collect();
        let txn = self.db().begin_write()?;
        for (prev, env) in &plans {
            txn_put_record(&txn, env, Some(&prev.content), self.crypto_key.as_ref())?;
        }
        append_audit(
            &txn,
            "reject",
            actor,
            &rejected,
            None,
            None,
            reason,
            serde_json::json!({"count": plans.len()}),
            now,
        )?;
        txn.commit()?;
        for (prev, env) in &plans {
            self.apply_env_after_commit(env, Some(prev), None);
        }
        Ok(plans.len())
    }

    /// 清理过期 inbox（显式维护操作；不在 open 时隐式删除）。
    pub fn sweep_expired_inbox(&self, now: i64, actor: &str) -> Result<usize> {
        let _g = self.write_lock.lock();
        let expired: Vec<RecordEnvelope> = self
            .all_records()
            .into_iter()
            .filter(|e| {
                let m = e.meta();
                m.is_inbox() && m.capture_expires_at_ns().is_some_and(|x| x < now)
            })
            .collect();
        if expired.is_empty() {
            return Ok(0);
        }
        let id_set: HashSet<String> = expired.iter().map(|e| e.id.clone()).collect();
        let txn = self.db().begin_write()?;
        let mems: Vec<Memory> = expired.iter().map(|e| e.content.clone()).collect();
        txn_delete_memory_entries(&txn, &mems, &id_set)?;
        append_audit(
            &txn,
            "sweep_inbox",
            actor,
            &id_set.iter().cloned().collect::<Vec<_>>(),
            None,
            None,
            None,
            serde_json::json!({"count": expired.len()}),
            now,
        )?;
        txn.commit()?;
        self.cache.write().retain(|m| !id_set.contains(&m.id.to_string()));
        {
            let mut metas = self.meta_cache.write();
            for id in &id_set {
                metas.remove(id);
            }
        }
        for e in &expired {
            self.dec_container_refs(&e.content.space.containers);
        }
        Ok(expired.len())
    }

    // ── v2 consolidation ──

    pub fn consolidate(&self, mem: &Memory, derived_from: &[String], opts: &ConsolidateOptions) -> Result<WriteResult> {
        if derived_from.is_empty() {
            anyhow::bail!("invalid_derived_from: at least one source id is required");
        }
        if derived_from.len() > 64 {
            anyhow::bail!("invalid_derived_from: too many sources (max 64)");
        }
        let kind = opts.kind.clone().unwrap_or_else(|| "fact".to_string());
        if !["fact", "decision", "procedure", "reference", "event"].contains(&kind.as_str()) {
            anyhow::bail!(
                "invalid_kind: consolidation kind must be one of fact|decision|procedure|reference|event, got {kind:?}"
            );
        }
        {
            let cache = self.cache.read();
            let metas = self.meta_cache.read();
            for src in derived_from {
                let Some(meta) = metas.get(src) else {
                    anyhow::bail!("not_found: source {src}");
                };
                if meta.is_derived() {
                    anyhow::bail!("invalid_derived_from: source {src} is itself derived");
                }
                if meta.status == "tombstoned" {
                    anyhow::bail!("invalid_derived_from: source {src} is tombstoned");
                }
                if cache.iter().all(|m| m.id.to_string() != *src) {
                    anyhow::bail!("not_found: source {src}");
                }
            }
        }
        let mut m = mem.clone();
        if m.memory_type == crate::model::MemoryType::Constraint {
            anyhow::bail!("invalid_kind: consolidation cannot be a constraint");
        }
        m.memory_type = crate::model::MemoryType::Narrative;
        let mut prov = opts.provenance.clone().unwrap_or_default();
        prov.source = "agent_inferred".to_string();
        let actor = opts.actor.clone().unwrap_or_else(|| prov.actor.clone());
        let links: Vec<LinkV2> = derived_from.iter().map(|s| LinkV2::new("derived_from", s)).collect();
        let ropts = RememberOptions {
            kind: Some(kind.clone()),
            links,
            provenance: Some(prov.clone()),
            actor: Some(actor.clone()),
            now_ns: opts.now_ns,
            expected_revision: opts.expected_revision,
            extensions: Some(
                serde_json::json!({"consolidation": {"model": prov.model, "prompt": opts.prompt, "source_ids": derived_from}}),
            ),
            ..Default::default()
        };
        let mut result = self.remember(&m, &ropts)?;
        // Contract: consolidation is an explicit audited action (in addition to the record write).
        {
            let _g = self.write_lock.lock();
            let now2 = opts.now_ns.unwrap_or_else(now_ns);
            let txn = self.db().begin_write()?;
            let seq = append_audit(
                &txn,
                "consolidate",
                &actor,
                &[result.record.id.clone()],
                None,
                Some(result.record.version.content_hash.clone()),
                None,
                serde_json::json!({
                    "kind": result.record.kind,
                    "source_ids": derived_from,
                    "model": prov.model,
                    "prompt": opts.prompt,
                }),
                now2,
            )?;
            txn.commit()?;
            result.audit_seq = Some(seq);
        }
        Ok(result)
    }

    pub fn rollback_derived(&self, ids: Option<&[String]>, actor: &str) -> Result<usize> {
        let _g = self.write_lock.lock();
        let targets: Vec<RecordEnvelope> = match ids {
            Some(list) => {
                let mut out = Vec::new();
                for id in list {
                    let Some(e) = self.envelope_of(id) else {
                        anyhow::bail!("not_found: {id}");
                    };
                    if !e.meta().is_derived() {
                        anyhow::bail!("not_derived: {id}");
                    }
                    out.push(e);
                }
                out
            }
            None => self
                .all_records()
                .into_iter()
                .filter(|e| e.meta().is_derived())
                .collect(),
        };
        if targets.is_empty() {
            return Ok(0);
        }
        let id_set: HashSet<String> = targets.iter().map(|t| t.id.clone()).collect();
        let hashes: Vec<String> = targets.iter().map(|t| t.version.content_hash.clone()).collect();
        let now = now_ns();
        let txn = self.db().begin_write()?;
        let mems: Vec<Memory> = targets.iter().map(|t| t.content.clone()).collect();
        txn_delete_memory_entries(&txn, &mems, &id_set)?;
        append_audit(
            &txn,
            "rollback_derived",
            actor,
            &id_set.iter().cloned().collect::<Vec<_>>(),
            Some(hashes.join(",")),
            None,
            None,
            serde_json::json!({"count": targets.len()}),
            now,
        )?;
        txn.commit()?;
        self.cache.write().retain(|m| !id_set.contains(&m.id.to_string()));
        {
            let mut metas = self.meta_cache.write();
            for id in &id_set {
                metas.remove(id);
            }
        }
        for t in &targets {
            self.dec_container_refs(&t.content.space.containers);
        }
        self.recall_boost.write().retain(|k, _| !id_set.contains(k));
        Ok(targets.len())
    }

    /// 增加容器引用计数（v1.7 D2）。
    fn inc_container_refs(&self, containers: &[String]) {
        if containers.is_empty() {
            return;
        }
        let unique: HashSet<&String> = containers.iter().collect();
        let mut cc = self.container_counts.write();
        for c in unique {
            *cc.entry(c.clone()).or_insert(0) += 1;
        }
    }

    /// 减少容器引用计数，归零即从集合移除（v1.7 D2）。
    fn dec_container_refs(&self, containers: &[String]) {
        if containers.is_empty() {
            return;
        }
        let unique: HashSet<&String> = containers.iter().collect();
        let mut cc = self.container_counts.write();
        for c in unique {
            if let Some(n) = cc.get_mut(c) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    cc.remove(c);
                }
            }
        }
    }

    /// 按 ID 取记忆（tombstoned 返回 None；archived/inbox 等可由 v2 pipeline/get_record 取）。
    pub fn get_by_id(&self, id: &str) -> Option<Memory> {
        let tomb = self.meta_cache.read().get(id).is_some_and(|m| m.status == "tombstoned");
        if tomb {
            return None;
        }
        self.cache.read().iter().find(|m| m.id.to_string() == id).cloned()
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

    /// 返回高能记忆（按 effective energy 降序，取前 limit 条）。
    ///
    /// v1.21 修复：旧实现按 cache 插入序 take(limit)，返回的并非最高能量记忆。
    pub fn energy_range(&self, min_energy: f32, limit: usize) -> Vec<Memory> {
        if limit == 0 {
            return Vec::new();
        }
        let boost = self.recall_boost.read();
        let cache = self.cache.read();
        let metas = self.meta_cache.read();
        let mut scored: Vec<(f32, &Memory)> = cache
            .iter()
            .filter_map(|m| {
                let id = m.id.to_string();
                if let Some(meta) = metas.get(&id)
                    && (meta.status != "active" || meta.is_derived())
                {
                    return None;
                }
                let delta = boost.get(&id).copied().unwrap_or(0.0);
                let eff = (m.potential_energy + delta).min(1.0);
                (eff > min_energy).then_some((eff, m))
            })
            .collect();
        scored.sort_by(|(ea, a), (eb, b)| {
            eb.total_cmp(ea)
                .then_with(|| b.time.absolute_ns.cmp(&a.time.absolute_ns))
                .then_with(|| a.id.cmp(&b.id))
        });
        scored.into_iter().take(limit).map(|(_, m)| m.clone()).collect()
    }

    /// 返回最近 N 条记忆（按持久化插入顺序，最新在前）。
    ///
    /// v1.21：cache 在打开时按 insertion_order 重排；默认排除 supersession 记录
    /// 与被取代目标（它们是历史，不是「最近的有效状态」）。
    pub fn indexed_recent(&self, n: usize) -> Vec<Memory> {
        self.indexed_recent_filtered(n, false)
    }

    /// 可按需包含失效历史（include_superseded=true）的最近列表。
    pub fn indexed_recent_filtered(&self, n: usize, include_superseded: bool) -> Vec<Memory> {
        if n == 0 {
            return vec![];
        }
        let superseded = if include_superseded {
            HashMap::new()
        } else {
            self.superseded_map()
        };
        let cache = self.cache.read();
        let metas = self.meta_cache.read();
        cache
            .iter()
            .rev()
            .filter(|m| {
                let id = m.id.to_string();
                if let Some(meta) = metas.get(&id) {
                    if meta.is_derived()
                        || matches!(
                            meta.status.as_str(),
                            "archived" | "tombstoned" | "retracted" | "inbox" | "quarantined" | "rejected"
                        )
                    {
                        return false;
                    }
                    if include_superseded {
                        return true;
                    }
                    if m.is_supersession() || meta.status == "superseded" {
                        return false;
                    }
                    return !superseded.contains_key(&id);
                }
                if include_superseded {
                    return true;
                }
                if m.is_supersession() {
                    return false;
                }
                !superseded.contains_key(&id)
            })
            .take(n)
            .cloned()
            .collect()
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
                let span = narrative_span_ns(days);
                let from = (seed.time.absolute_ns as i128 - span).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
                let to = (seed.time.absolute_ns as i128 + span).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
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

    /// 用感官锚点查询共享记忆的 ID 列表（v1.21：扫描全部 impressions 后合并去重，不再按单个 impression 截断）。
    /// `limit == 0` 表示不限制。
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
            if let Ok(Some(val)) = table.get(imp.as_bytes()) {
                // Value is bincode-encoded Vec<String> of ULIDs
                if let Ok(ids) = bincode::deserialize::<Vec<String>>(val.value()) {
                    for id in ids {
                        if seen.insert(id.clone()) {
                            results.push(id);
                        }
                    }
                }
            }
            if limit > 0 && results.len() >= limit {
                break;
            }
        }
        if limit > 0 {
            results.truncate(limit);
        }
        results
    }

    /// 更新感官索引 — 为每个 impression 添加 memory ID
    pub fn update_sense_index(&self, mem: &Memory) -> Result<()> {
        let _g = self.write_lock.lock();
        self.update_sense_index_locked(mem)
    }

    fn update_sense_index_locked(&self, mem: &Memory) -> Result<()> {
        if mem.senses.is_empty() {
            return Ok(());
        }
        let txn = self.db().begin_write()?;
        sense_add_ids(&txn, &sense_impressions(&mem.senses), &mem.id.to_string())?;
        txn.commit()?;
        Ok(())
    }

    /// 按感官触发查询完整 Memory（v1.21：全量候选 → 过滤 → 排序 → 截断）。
    ///
    /// 默认排除 supersession 记录与被取代目标；时间窗以库内最新时间为锚。
    pub fn sensory_recall(&self, impressions: &[String], top_k: usize, narrative_span_days: i64) -> Vec<Memory> {
        if impressions.is_empty() || top_k == 0 {
            return vec![];
        }
        let superseded = self.superseded_map();
        let anchor = self.latest_time();
        let span_ns = narrative_span_ns(narrative_span_days);
        let ids = self.get_ids_by_senses(impressions, 0);
        let mut memories: Vec<Memory> = Vec::new();
        for id in ids {
            if superseded.contains_key(&id) {
                continue;
            }
            let Some(mem) = self.get_by_id(&id) else { continue };
            if mem.is_supersession() {
                continue;
            }
            if narrative_span_days > 0 {
                let dist = (mem.time.absolute_ns as i128 - anchor as i128).abs();
                if dist > span_ns {
                    continue;
                }
            }
            memories.push(mem);
        }
        let count = |m: &Memory| -> usize {
            m.senses
                .iter()
                .filter(|s| impressions.iter().any(|i| i == &s.impression))
                .count()
        };
        let intensity = |m: &Memory| -> f32 {
            m.senses
                .iter()
                .filter(|s| impressions.iter().any(|i| i == &s.impression))
                .map(|s| s.intensity)
                .fold(0.0f32, f32::max)
        };
        memories.sort_by(|a, b| {
            count(b)
                .cmp(&count(a))
                .then_with(|| intensity(b).total_cmp(&intensity(a)))
                .then_with(|| {
                    let a_dist = (a.time.absolute_ns as i128 - anchor as i128).abs();
                    let b_dist = (b.time.absolute_ns as i128 - anchor as i128).abs();
                    a_dist.cmp(&b_dist)
                })
                .then_with(|| b.time.absolute_ns.cmp(&a.time.absolute_ns))
                .then_with(|| a.id.cmp(&b.id))
        });
        memories.truncate(top_k);
        memories
    }

    pub(crate) fn latest_time(&self) -> i64 {
        self.cache.read().iter().map(|m| m.time.absolute_ns).max().unwrap_or(0)
    }

    /// 最近 N 条（最新在前，排除失效历史）。与 indexed_recent 方向统一。
    pub fn recent(&self, n: usize) -> Vec<Memory> {
        self.indexed_recent(n)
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
    #[doc(hidden)]
    pub fn put_raw_record_for_test(&self, id: &str, bytes: &[u8]) -> Result<()> {
        let _g = self.write_lock.lock();
        let txn = self.db().begin_write()?;
        {
            let mut table = txn.open_table(TABLE_RECORDS)?;
            table.insert(id.as_bytes(), bytes)?;
        }
        txn.commit()?;
        Ok(())
    }

    /// **仅供测试**：读取指定 id 的落盘原始字节（含校验尾）。
    #[doc(hidden)]
    pub fn raw_record_for_test(&self, id: &str) -> Option<Vec<u8>> {
        let txn = self.db().begin_read().ok()?;
        let table = txn.open_table(TABLE_RECORDS).ok()?;
        let v = table.get(id.as_bytes()).ok()??;
        Some(v.value().to_vec())
    }

    /// 容器分布统计（LLM schema 感知）
    pub fn container_distribution(&self) -> Vec<crate::model::ContainerStats> {
        let cache = self.cache.read();
        let mut map: std::collections::HashMap<String, (usize, i64)> = std::collections::HashMap::new();
        for mem in cache.iter() {
            let unique: HashSet<&String> = mem.space.containers.iter().collect();
            for c in unique {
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
        let mut seen = std::collections::HashSet::new();
        let mut result = Vec::new();
        for mem in self.indexed_recent_filtered(n, false) {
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
        let _g = self.write_lock.lock();
        self.rebuild_sense_index_locked(false)
    }

    /// 内部：重建感官索引。`always` 为 true 时即使 cache 中没有 senses 也清空旧索引
    /// （用于 backfill 后的无条件修复，避免旧索引残留）。
    fn rebuild_sense_index_locked(&self, always: bool) -> Result<usize> {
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
        if n == 0 && !always {
            // 没有可索引记忆且不强制重建：保留旧行为（避免清空历史索引）
            return Ok(0);
        }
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
    /// v2：对库内全部记忆重跑结构化容器前缀投影，更新 envelope 与感官索引（写审计 reindex）。
    pub fn backfill_structural_projection(&self) -> Result<(usize, usize, usize, usize)> {
        let _g = self.write_lock.lock();
        let now = now_ns();
        let mut processed = 0usize;
        let mut senses_added = 0usize;
        let mut body_added = 0usize;
        let mut emotion_added = 0usize;
        let mut plans: Vec<(RecordEnvelope, RecordEnvelope)> = Vec::new();
        {
            let cache = self.cache.read();
            let metas = self.meta_cache.read();
            for m in cache.iter() {
                processed += 1;
                let id = m.id.to_string();
                let Some(meta) = metas.get(&id) else { continue };
                if meta.status == "tombstoned" {
                    continue;
                }
                let mut clone = m.clone();
                let stats = crate::model::project_structural_containers(&mut clone);
                if stats.total() > 0 {
                    senses_added += stats.senses;
                    body_added += stats.body;
                    emotion_added += stats.emotion;
                    let mut new_meta = meta.clone();
                    new_meta.tags = clone.space.containers.clone();
                    new_meta.anchors = crate::schema::derive_anchors(&clone, &[]);
                    new_meta.version.revision = meta.version.revision.saturating_add(1);
                    new_meta.version.updated_at_ns = now;
                    new_meta.version.content_hash = crate::schema::content_hash(&clone);
                    plans.push((env_from_meta(meta, m.clone()), env_from_meta(&new_meta, clone)));
                }
            }
        }
        if !plans.is_empty() {
            let txn = self.db().begin_write()?;
            for (old, new) in &plans {
                txn_put_record(&txn, new, Some(&old.content), self.crypto_key.as_ref())?;
            }
            append_audit(
                &txn,
                "reindex",
                "maintenance",
                &plans.iter().map(|(_, n)| n.id.clone()).collect::<Vec<_>>(),
                None,
                None,
                None,
                serde_json::json!({"count": plans.len(), "senses_added": senses_added, "body_added": body_added, "emotion_added": emotion_added}),
                now,
            )?;
            txn.commit()?;
            for (old, new) in &plans {
                self.apply_env_after_commit(new, Some(old), None);
            }
        }
        // 无条件重建感官索引，修复历史索引缺项/多项
        self.rebuild_sense_index_locked(true)?;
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
    /// （内部审计报告 §六 E1）。"库占多少内存"必须可见 —— 这是 v1.7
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

    /// 记录一条失效指向（旧 API；兼容旧测试/导入）：写 map + 更新目标 status/链接 + 审计。
    pub fn record_supersession(&self, target_id: &str, supersession_id: &str) -> Result<()> {
        let _g = self.write_lock.lock();
        let now = now_ns();
        let prev = self.envelope_of(target_id);
        let txn = self.db().begin_write()?;
        {
            let mut st = txn.open_table(TABLE_SUPERSESSION)?;
            st.insert(target_id.as_bytes(), supersession_id.as_bytes())?;
        }
        let mut updated: Option<RecordEnvelope> = None;
        if let Some(prev) = &prev
            && prev.status != "tombstoned"
        {
            let mut env = prev.clone();
            env.links.retain(|l| l.link_type != "superseded_by");
            env.links.push(LinkV2::new("superseded_by", supersession_id));
            if env.status == "active" {
                env.status = "superseded".to_string();
            }
            env.version.revision = prev.version.revision.saturating_add(1);
            env.version.updated_at_ns = now;
            txn_put_record(&txn, &env, Some(&prev.content), self.crypto_key.as_ref())?;
            updated = Some(env);
        }
        append_audit(
            &txn,
            "supersede",
            "local",
            &[target_id.to_string(), supersession_id.to_string()],
            prev.as_ref().map(|p| p.version.content_hash.clone()),
            None,
            None,
            serde_json::json!({"legacy_map": true, "supersession_id": supersession_id}),
            now,
        )?;
        txn.commit()?;
        if let Some(env) = &updated {
            self.apply_env_after_commit(env, prev.as_ref(), None);
        }
        Ok(())
    }

    /// 旧 API 取代：目标不存在返回 Ok(false)；语义由 `Store::supersede_checked` 实现。
    pub fn supersede(&self, target_id: &str, supersession: &Memory) -> Result<bool> {
        if self.envelope_of(target_id).is_none() {
            return Ok(false);
        }
        self.supersede_checked(target_id, supersession, &SupersedeOptions::default())?;
        Ok(true)
    }

    /// 若该记忆已被取代，返回取代它的 supersession id（读失效指向表）。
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
                if n < 1 {
                    return None;
                }
                // time_ns(第N回) = BASE + (N-1) × 86400 × 10^9
                let base: i64 = 1700000000000000000;
                let days = n.checked_sub(1)?;
                let offset = days.checked_mul(NS_PER_DAY)?;
                return base.checked_add(offset);
            }
        }
        None
    }

    /// 旧 API：物理删除（= retire(Purge)），级联删除关联 supersession 文本/索引。
    pub fn forget(&self, memory_id: &str) -> Result<bool> {
        Ok(self.retire(memory_id, RetireMode::Purge, None, None)?.found)
    }

    /// v2：按墙上时钟重算能量（跳过约束与 tombstoned；更新 envelope 版本并写审计）。
    pub fn decay_all(&self) -> Result<()> {
        let now_wall = now_ns();
        self.decay_common(
            |m| potential_energy(m.time.absolute_ns, crate::model::decay_intensity(m), 1.0),
            now_wall,
            serde_json::json!({"clock": "wallclock"}),
        )
    }

    /// v2：以叙事锚点重算能量（非墙上时钟）；修正同 `Store::decay_all`。
    pub fn decay_all_narrative(&self, anchor_ns: i64) -> Result<()> {
        let now_wall = now_ns();
        self.decay_common(
            |m| potential_energy_narrative(anchor_ns, m.time.absolute_ns, crate::model::decay_intensity(m), 1.0),
            now_wall,
            serde_json::json!({"clock": "narrative", "anchor_ns": anchor_ns}),
        )
    }

    fn decay_common(&self, calc: impl Fn(&Memory) -> f32, now_wall: i64, mut detail: serde_json::Value) -> Result<()> {
        let _g = self.write_lock.lock();
        let plans: Vec<(RecordEnvelope, RecordEnvelope)> = {
            let cache = self.cache.read();
            let metas = self.meta_cache.read();
            let mut plans = Vec::new();
            for m in cache.iter() {
                let id = m.id.to_string();
                let Some(meta) = metas.get(&id) else { continue };
                if meta.status == "tombstoned" || m.is_constraint() {
                    continue;
                }
                let raw_energy = calc(m);
                let new_pe = f32::max(raw_energy, m.energy_floor);
                if (new_pe - m.potential_energy).abs() < 1e-9 {
                    continue;
                }
                let mut new_content = m.clone();
                new_content.potential_energy = new_pe;
                let mut new_meta = meta.clone();
                new_meta.version.revision = meta.version.revision.saturating_add(1);
                new_meta.version.updated_at_ns = now_wall;
                new_meta.version.content_hash = crate::schema::content_hash(&new_content);
                plans.push((env_from_meta(meta, m.clone()), env_from_meta(&new_meta, new_content)));
            }
            plans
        };
        let ids: Vec<String> = plans.iter().map(|(_, n)| n.id.clone()).collect();
        let txn = self.db().begin_write()?;
        for (old, new) in &plans {
            txn_put_record(&txn, new, Some(&old.content), self.crypto_key.as_ref())?;
        }
        if let Some(obj) = detail.as_object_mut() {
            obj.insert("count".to_string(), serde_json::json!(plans.len()));
        }
        append_audit(&txn, "decay", "maintenance", &ids, None, None, None, detail, now_wall)?;
        txn.commit()?;
        for (old, new) in &plans {
            self.apply_env_after_commit(new, Some(old), None);
        }
        self.recall_boost.write().clear();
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
