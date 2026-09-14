//! 存储层 — redb + 时间索引
//!
//! 表:
//!   memories  — key=ULID, value=CRC(bincode(Memory))
//!   timeline  — key=time_ns_BE+ULID, value=ULID (按时间排序)
//!
//! 存: put(memory)
//! 取: get_by_id(id) / recent(n) / time_range(from, to, limit)

use crate::model::{Memory, potential_energy, potential_energy_narrative};
use anyhow::Result;
use parking_lot::RwLock;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use std::collections::HashSet;
use std::path::Path;

const TABLE_MEMORIES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("memories");
const TABLE_TIMELINE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("timeline");
/// 感官索引 — impression → ULID列表
/// Proust: 感官触发召回 — "涩"激活所有共享涩感的记忆
const TABLE_SENSE_INDEX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("sense_index");
/// 失效指向索引 (v1.2) — key=被取代的记忆 id, value=supersession 记忆 id
const TABLE_SUPERSESSION: TableDefinition<&[u8], &[u8]> = TableDefinition::new("supersession");

pub struct Store {
    db: Database,
    cache: RwLock<Vec<Memory>>,
    /// 会话内的召回增强（v1.4）—— **不写入 `potential_energy`**。
    ///
    /// v1.3 及更早把 boost 直接加到 `Memory::potential_energy` 上，导致两个问题：
    ///   1. 内存里的 pe 与磁盘长期不等（boost 从未持久化）
    ///   2. decay 的 `max(raw, max(ef, current))` 把 boost 钉住 → **能量只涨不跌**
    ///
    /// 现在 boost 是独立会话态，`pe` 永远是公式值（disk == cache）。
    recall_boost: RwLock<std::collections::HashMap<String, f32>>,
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

impl Store {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let base = path.as_ref();
        if !base.exists() {
            std::fs::create_dir_all(base)?;
        }
        let db_path = if base.is_dir() {
            base.join("taodb.redb")
        } else {
            base.to_path_buf()
        };
        let db = Database::create(&db_path)?;
        {
            let txn = db.begin_write()?;
            txn.open_table(TABLE_MEMORIES)?;
            txn.open_table(TABLE_TIMELINE)?;
            txn.open_table(TABLE_SENSE_INDEX)?;
            txn.open_table(TABLE_SUPERSESSION)?; // v1.2: 不存在则创建，老库自动升级
            txn.commit()?;
        }
        let store = Self {
            db,
            cache: RwLock::new(Vec::new()),
            recall_boost: RwLock::new(std::collections::HashMap::new()),
        };
        store.load_all()?;
        Ok(store)
    }

    fn load_all(&self) -> Result<()> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(TABLE_MEMORIES)?;
        let mut cache = self.cache.write();
        for item in table.iter()? {
            let (_, val) = item?;
            let raw = crate::crc::decode_tolerant(val.value());
            let mem: Memory = bincode::deserialize(&raw)?;
            cache.push(mem);
        }
        eprintln!("loaded {} memories", cache.len());
        Ok(())
    }

    pub fn put(&self, mem: &Memory) -> Result<()> {
        let raw = bincode::serialize(mem)?;
        let with_crc = crate::crc::encode_with_crc(&raw);
        let txn = self.db.begin_write()?;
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
        let mut cache = self.cache.write();
        if let Some(existing) = cache.iter_mut().find(|m| m.id == mem.id) {
            *existing = mem.clone();
        } else {
            cache.push(mem.clone());
        }
        Ok(())
    }

    pub fn get_by_id(&self, id: &str) -> Option<Memory> {
        let txn = self.db.begin_read().ok()?;
        let table = txn.open_table(TABLE_MEMORIES).ok()?;
        let val = table.get(id.as_bytes()).ok()??;
        let data = crate::crc::decode_tolerant(val.value());
        bincode::deserialize(&data).ok()
    }

    /// 按时间范围查询记忆 ID（O(log n + k)）
    pub fn time_range(&self, from_ns: i64, to_ns: i64, limit: usize) -> Vec<String> {
        let txn = match self.db.begin_read() {
            Ok(t) => t,
            Err(_) => return vec![],
        };
        let table = match txn.open_table(TABLE_TIMELINE) {
            Ok(t) => t,
            Err(_) => return vec![],
        };
        let start = timeline_start(from_ns);
        let end = timeline_end(to_ns);
        let mut ids = Vec::new();
        if let Ok(range) = table.range(start.as_slice()..end.as_slice()) {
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
        let txn = match self.db.begin_read() {
            Ok(t) => t,
            Err(_) => return result,
        };
        let table = match txn.open_table(TABLE_TIMELINE) {
            Ok(t) => t,
            Err(_) => return result,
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

    // ── 感官索引 (Proust: involuntary sensory-triggered recall) ──

    /// 用感官锚点查询共享记忆的 ID 列表
    pub fn get_ids_by_senses(&self, impressions: &[String], limit: usize) -> Vec<String> {
        let txn = match self.db.begin_read() {
            Ok(t) => t,
            Err(_) => return vec![],
        };
        let table = match txn.open_table(TABLE_SENSE_INDEX) {
            Ok(t) => t,
            Err(_) => return vec![],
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
        let txn = self.db.begin_write()?;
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
        let txn = self.db.begin_write()?;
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
            let txn = self.db.begin_write()?;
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
        let cache = self.cache.read();
        let target_lower = target.to_lowercase();
        let mut all: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for mem in cache.iter() {
            for c in &mem.space.containers {
                all.insert(c.as_str());
            }
        }
        let mut out: Vec<String> = Vec::new();
        // 1) 精确
        if all.contains(target) {
            out.push(target.to_string());
        }
        // 2) 忽略大小写
        for c in &all {
            if c.to_lowercase() == target_lower && *c != target {
                out.push((*c).to_string());
            }
        }
        // 3) 前缀 + 后缀包含
        if let Some(colon) = target.find(':') {
            let prefix = &target[..colon + 1];
            let suffix = &target[colon + 1..];
            if !suffix.is_empty() {
                let suffix_lower = suffix.to_lowercase();
                for c in &all {
                    if c.starts_with(prefix) && c.to_lowercase().contains(&suffix_lower) && *c != target {
                        out.push((*c).to_string());
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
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
        let txn = match self.db.begin_read() {
            Ok(t) => t,
            Err(_) => return map,
        };
        let table = match txn.open_table(TABLE_SUPERSESSION) {
            Ok(t) => t,
            Err(_) => return map,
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
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(TABLE_SUPERSESSION)?;
            table.insert(target_id.as_bytes(), supersession_id.as_bytes())?;
        }
        txn.commit()?;
        Ok(())
    }

    /// 若该记忆已被取代，返回取代它的 supersession id（v1.2）
    pub fn superseded_by(&self, memory_id: &str) -> Option<String> {
        let txn = self.db.begin_read().ok()?;
        let table = txn.open_table(TABLE_SUPERSESSION).ok()?;
        let v = table.get(memory_id.as_bytes()).ok()??;
        std::str::from_utf8(v.value()).ok().map(|s| s.to_string())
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

    /// 删除一条记忆（从 cache 和 MEMORIES 表移除；timeline 索引接受少量残留）
    pub fn forget(&self, memory_id: &str) -> bool {
        let txn = match self.db.begin_write() {
            Ok(t) => t,
            Err(_) => return false,
        };
        let found = {
            let mut table = match txn.open_table(TABLE_MEMORIES) {
                Ok(t) => t,
                Err(_) => return false,
            };
            matches!(table.remove(memory_id.as_bytes()), Ok(Some(_)))
        };
        if found {
            // Clean sense_index: remove this memory ID from all impression lists
            {
                let mut sense_table = match txn.open_table(TABLE_SENSE_INDEX) {
                    Ok(t) => t,
                    Err(_) => return found,
                };
                // Iterate all sense entries and prune the deleted ID
                let mut to_update: Vec<(String, Vec<String>)> = Vec::new();
                if let Ok(iter) = sense_table.iter() {
                    for item in iter {
                        if let Ok((key, val)) = item
                            && let Ok(impression) = std::str::from_utf8(key.value())
                            && let Ok(mut ids) = bincode::deserialize::<Vec<String>>(val.value())
                        {
                            let before = ids.len();
                            ids.retain(|id| id != memory_id);
                            if ids.len() != before {
                                to_update.push((impression.to_string(), ids));
                            }
                        }
                    }
                }
                for (impression, ids) in to_update {
                    if let Ok(encoded) = bincode::serialize(&ids) {
                        let _ = sense_table.insert(impression.as_bytes(), encoded.as_slice());
                    }
                }
            }
            // v1.2: 清理失效索引中指向/来自该记忆的条目
            if let Ok(mut st) = txn.open_table(TABLE_SUPERSESSION) {
                let mut drop_keys: Vec<String> = Vec::new();
                if let Ok(iter) = st.iter() {
                    for item in iter.flatten() {
                        let (k, v) = (item.0, item.1);
                        let ks = std::str::from_utf8(k.value()).unwrap_or("");
                        let vs = std::str::from_utf8(v.value()).unwrap_or("");
                        if ks == memory_id || vs == memory_id {
                            drop_keys.push(ks.to_string());
                        }
                    }
                }
                for k in drop_keys {
                    let _ = st.remove(k.as_bytes());
                }
            }
            let mut cache = self.cache.write();
            cache.retain(|m| m.id.to_string() != memory_id);
        }
        let _ = txn.commit();
        found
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
        let txn = self.db.begin_write()?;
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
        let txn = self.db.begin_write()?;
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
