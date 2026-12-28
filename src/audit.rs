//! 审计日志（append-only 哈希链）— v2.0 契约 §6。
//!
//! ## 存储布局
//! - redb 表 `audit`：key = `seq` 的 u64 大端 8 字节；value = `AuditEvent` 的 JSON（UTF-8）。
//! - redb 表 `meta`：`audit_head_seq`（十进制文本，如 `"3"`）/ `audit_head_hash`（`sha256:...`）。
//!   链为空时两个键都可以不存在（`verify` 视作 `head_seq=0` / `head_hash=""`）。
//!
//! ## 哈希链规范（契约 §6，逐字节固定）
//! - 首个事件 `seq = 1`、`prev_hash = ""`；之后 `seq = prev_seq + 1`、`prev_hash = prev.hash`。
//! - `hash = "sha256:" + sha256_hex(canonical)`（小写 hex）。
//! - `canonical = prev_hash|seq|ts_ns|action|actor|sorted_targets|before_hash|after_hash|reason|detail_json`
//!   - `sorted_targets`：`event.target_ids` 按字节字典序升序后用 `,` 连接（空列表为空串；不去重）；
//!     **`event.target_ids` 本身保留调用方传入顺序**，排序只发生在规范化里，因此哈希与目标 ID 顺序无关。
//!   - `before_hash`/`after_hash`/`reason` 为 `None` 时用空串（`Some("")` 也是空串）。
//!   - `detail_json`：`detail` 的紧凑 JSON，对象键递归按字典序排序（见 [`canonical_detail_json`]）；
//!     `Value::Null` 序列化为 `null`，不是空串。
//!   - 各字段**不加转义/引号**直接以 `|` 连接（与契约一致；action/actor/reason 正常不含 `|`）。
//! - 不记录正文与查询文本：调用方只应把哈希/元数据放进 `before_hash`/`after_hash`/`detail`。
//!
//! ## 事务语义
//! [`append`] 在调用方传入的 `WriteTransaction` 内读取 meta head、写 `audit` 行、更新 meta head；
//! 与数据变更同事务，事务回滚则审计一起回滚。redb 同一事务不允许重复打开同一张表，因此**调用 `append`
//! 时不要在同一事务里继续持有 `meta` 或 `audit` 表的 `Table` guard**（请用 `{ ... }` 作用域提前释放）。
//!
//! ## 完整性边界（诚实声明）
//! 哈希链能发现**局部**篡改/删行/断链/meta 头不一致；它**不能**阻止拥有数据库完全写权限的攻击者
//! 重算整条链并改写 meta head（无外部锚点时这是固有局限）。需要更强保证时，请把每次 `verify` 得到的
//! `head_hash` 定期锚定到库外（只追加日志、远端、git 等）。
//! `read` 的契约为返回 `Vec<AuditEvent>`（不返回 `Result`）：表不存在/读取失败时返回空列表；
//! 损坏检测请用 [`verify`]。

use crate::hash::sha256_hex;
use anyhow::{Context, Result, bail};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 审计表名（key = seq u64 大端；value = `AuditEvent` JSON）。
pub const AUDIT_TABLE: &str = "audit";
/// meta 表名（与 `store.rs` 共用）。
pub const META_TABLE: &str = "meta";
/// meta 键：当前链头序号（十进制文本）。
pub const META_AUDIT_HEAD_SEQ: &str = "audit_head_seq";
/// meta 键：当前链头哈希（`sha256:...`）。
pub const META_AUDIT_HEAD_HASH: &str = "audit_head_hash";

/// 契约 §6 定义的审计 action（另含 §10 导入汇总 `import`）。
///
/// `append` 不强制校验 action 是否在此列表内（向前兼容）；这里仅作文档/调用方参考。
pub const KNOWN_ACTIONS: &[&str] = &[
    "remember",
    "update",
    "supersede",
    "retract",
    "link",
    "archive",
    "tombstone",
    "purge",
    "crypto_shred",
    "decay",
    "reindex",
    "migrate",
    "capture",
    "promote",
    "reject",
    "consolidate",
    "rollback_derived",
    "sweep_inbox",
    "timeline_define",
    "import",
];

const TABLE_AUDIT: TableDefinition<&[u8], &[u8]> = TableDefinition::new(AUDIT_TABLE);
const TABLE_META: TableDefinition<&[u8], &[u8]> = TableDefinition::new(META_TABLE);

/// 一条审计事件（落盘 JSON 即此结构；字段顺序与契约 §6 一致）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// 链内序号，从 1 开始连续递增。
    pub seq: u64,
    /// 事件时间（墙上时钟纳秒，由调用方给出）。
    pub ts_ns: i64,
    /// 动作，见 [`KNOWN_ACTIONS`]。
    pub action: String,
    /// 执行者（如 `agent`/`user`/`local`/`system`）。
    pub actor: String,
    /// 受影响记录 ID；哈希规范化时会排序，本字段保留传入顺序。
    pub target_ids: Vec<String>,
    /// 变更前 content_hash（无则 `None`）。
    pub before_hash: Option<String>,
    /// 变更后 content_hash（无则 `None`）。
    pub after_hash: Option<String>,
    /// 原因（无则 `None`）。
    pub reason: Option<String>,
    /// 结构化细节（**不要放正文/查询文本**；只放计数、模式、ID 等元数据）。
    pub detail: Value,
    /// 前一条事件的 `hash`；链首为 `""`。
    pub prev_hash: String,
    /// `"sha256:" + sha256_hex(canonical)`。
    pub hash: String,
}

/// `append` 的输入（`ts_ns` 由调用方给出；`Default` 时 `ts_ns=0`、`detail=null`）。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AuditInput {
    pub action: String,
    pub actor: String,
    pub target_ids: Vec<String>,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub reason: Option<String>,
    pub detail: Value,
    pub ts_ns: i64,
}

impl AuditInput {
    /// 新建一个最小输入（`detail = Value::Null`，其余可选字段为 `None`）。
    pub fn new(action: impl Into<String>, actor: impl Into<String>, ts_ns: i64) -> Self {
        Self {
            action: action.into(),
            actor: actor.into(),
            ts_ns,
            ..Self::default()
        }
    }

    /// 用当前系统时间（Unix 纳秒）作为 `ts_ns`。
    pub fn now(action: impl Into<String>, actor: impl Into<String>) -> Self {
        Self::new(action, actor, now_ns())
    }

    /// 追加单个目标 ID。
    pub fn with_target(mut self, id: impl Into<String>) -> Self {
        self.target_ids.push(id.into());
        self
    }

    /// 追加一组目标 ID。
    pub fn with_targets<I, S>(mut self, ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.target_ids.extend(ids.into_iter().map(Into::into));
        self
    }

    /// 设置 `before_hash`。
    pub fn with_before_hash(mut self, hash: impl Into<String>) -> Self {
        self.before_hash = Some(hash.into());
        self
    }

    /// 设置 `after_hash`。
    pub fn with_after_hash(mut self, hash: impl Into<String>) -> Self {
        self.after_hash = Some(hash.into());
        self
    }

    /// 设置 `reason`。
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// 设置 `detail`。
    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = detail;
        self
    }
}

/// 当前 Unix 时间（纳秒，饱和到 `i64::MAX`；时钟早于 epoch 时为 0）。
pub fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// `verify` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuditVerification {
    /// 整条链 + meta head 均一致时为 `true`。
    pub ok: bool,
    /// `audit` 表扫描到的行数（`ok` 时等于链长）。
    pub count: u64,
    /// 第一个不一致的位置：
    /// - 断链/缺行：缺失的 seq（如只有 1、3 时是 `Some(2)`）；删掉尾部时为 `last_seq + 1`；
    /// - 某行 JSON 损坏/`seq` 与 key 不符/`hash` 或 `prev_hash` 不匹配：该行 seq；
    /// - 链本身完整但 meta 头哈希不一致：最后一条事件的 seq（空链为 `Some(0)`）；
    /// - meta `audit_head_seq` 小于实际行数：`head_seq + 1`；
    /// - meta head 元信息损坏（非数字/非 UTF-8）：`Some(0)`。
    pub first_bad_seq: Option<u64>,
    /// 按链重算得到的头哈希（空链为 `""`）；`ok` 时等于最后一条事件的 `hash` 与 meta `audit_head_hash`。
    pub head_hash: String,
}

/// 把 `detail` 规范化为紧凑 JSON：对象键递归按字典序排序，其余与 `serde_json` 一致。
///
/// 独立于 `serde_json` 是否启用 `preserve_order`，保证 `detail_json` 逐字节确定。
pub fn canonical_detail_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string()),
        Value::Array(items) => {
            let mut out = String::from("[");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_detail_json(item));
            }
            out.push(']');
            out
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            let mut out = String::from("{");
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string()));
                out.push(':');
                out.push_str(&canonical_detail_json(&map[*key]));
            }
            out.push('}');
            out
        }
    }
}

/// 规范化字符串（契约 §6）：`prev_hash|seq|ts_ns|action|actor|sorted_targets|before_hash|after_hash|reason|detail_json`。
///
/// 注意：`prev_hash` 取 `event.prev_hash`；`event.hash` 不参与规范化。
pub fn canonical_string(event: &AuditEvent) -> String {
    let mut targets: Vec<&str> = event.target_ids.iter().map(String::as_str).collect();
    targets.sort_unstable();
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        event.prev_hash,
        event.seq,
        event.ts_ns,
        event.action,
        event.actor,
        targets.join(","),
        event.before_hash.as_deref().unwrap_or(""),
        event.after_hash.as_deref().unwrap_or(""),
        event.reason.as_deref().unwrap_or(""),
        canonical_detail_json(&event.detail),
    )
}

/// 按契约重算事件哈希：`"sha256:" + sha256_hex(canonical_string(event))`（忽略 `event.hash`）。
pub fn compute_event_hash(event: &AuditEvent) -> String {
    format!("sha256:{}", sha256_hex(canonical_string(event).as_bytes()))
}

/// 读取 meta 中的链头（写事务版本）；非法值返回错误（避免在损坏的头上继续追加）。
fn read_head_for_write(txn: &redb::WriteTransaction) -> Result<(u64, String)> {
    let meta = txn.open_table(TABLE_META)?;
    let seq = match meta.get(META_AUDIT_HEAD_SEQ.as_bytes())? {
        Some(v) => {
            let s = std::str::from_utf8(v.value()).context("meta audit_head_seq is not UTF-8")?;
            s.trim()
                .parse::<u64>()
                .with_context(|| format!("meta audit_head_seq is corrupt: {s:?}"))?
        }
        None => 0,
    };
    let hash = match meta.get(META_AUDIT_HEAD_HASH.as_bytes())? {
        Some(v) => std::str::from_utf8(v.value())
            .context("meta audit_head_hash is not UTF-8")?
            .to_string(),
        None => String::new(),
    };
    Ok((seq, hash))
}

/// 追加一条审计事件：读 meta head → 生成 `seq/prev_hash/hash` → 写 `audit` 行 → 更新 meta head。
///
/// 全部在传入的 `txn` 内完成（与数据变更同事务）。`input.ts_ns` 原样使用。
/// 调用前不要在同一事务中持有 `meta` / `audit` 表的 guard（redb 限制）。
pub fn append(txn: &redb::WriteTransaction, input: &AuditInput) -> Result<AuditEvent> {
    if input.action.trim().is_empty() {
        bail!("audit action must not be empty");
    }
    let (head_seq, prev_hash) = read_head_for_write(txn)?;
    let seq = head_seq
        .checked_add(1)
        .context("audit sequence overflow: audit_head_seq is u64::MAX")?;

    let mut event = AuditEvent {
        seq,
        ts_ns: input.ts_ns,
        action: input.action.clone(),
        actor: input.actor.clone(),
        target_ids: input.target_ids.clone(),
        before_hash: input.before_hash.clone(),
        after_hash: input.after_hash.clone(),
        reason: input.reason.clone(),
        detail: input.detail.clone(),
        prev_hash,
        hash: String::new(),
    };
    event.hash = compute_event_hash(&event);

    {
        let mut audit = txn.open_table(TABLE_AUDIT)?;
        let key = seq.to_be_bytes();
        let value = serde_json::to_vec(&event).context("serialize audit event")?;
        audit.insert(key.as_slice(), value.as_slice())?;
    }
    {
        let mut meta = txn.open_table(TABLE_META)?;
        meta.insert(META_AUDIT_HEAD_SEQ.as_bytes(), seq.to_string().as_bytes())?;
        meta.insert(META_AUDIT_HEAD_HASH.as_bytes(), event.hash.as_bytes())?;
    }
    Ok(event)
}

/// 读取 `seq > after_seq` 的审计事件（升序，最多 `limit` 条）。
///
/// - `after_seq = None` 等价于从头读（`seq >= 1`）；`limit = 0` 返回空。
/// - `audit` 表尚不存在（新库 / 未迁移的 v1 库）或读取失败时返回空列表；
///   无法解析的行被跳过。完整性校验请调用 [`verify`]。
pub fn read(db: &Database, after_seq: Option<u64>, limit: usize) -> Vec<AuditEvent> {
    if limit == 0 {
        return Vec::new();
    }
    let start = match after_seq {
        None => 1u64,
        Some(s) => match s.checked_add(1) {
            Some(n) => n,
            None => return Vec::new(),
        },
    };
    let Ok(txn) = db.begin_read() else {
        return Vec::new();
    };
    let Ok(table) = txn.open_table(TABLE_AUDIT) else {
        return Vec::new();
    };
    let start_key = start.to_be_bytes();
    let Ok(range) = table.range(start_key.as_slice()..) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in range {
        let Ok((_key, value)) = item else {
            continue;
        };
        if let Ok(event) = serde_json::from_slice::<AuditEvent>(value.value()) {
            out.push(event);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
struct HeadMeta {
    seq: u64,
    hash: String,
    corrupt: bool,
}

fn read_head_for_verify(txn: &redb::ReadTransaction) -> HeadMeta {
    let mut head = HeadMeta::default();
    let meta = match txn.open_table(TABLE_META) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return head,
        Err(_) => {
            head.corrupt = true;
            return head;
        }
    };
    match meta.get(META_AUDIT_HEAD_SEQ.as_bytes()) {
        Ok(Some(v)) => {
            let parsed = std::str::from_utf8(v.value())
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok());
            match parsed {
                Some(n) => head.seq = n,
                None => head.corrupt = true,
            }
        }
        Ok(None) => {}
        Err(_) => head.corrupt = true,
    }
    match meta.get(META_AUDIT_HEAD_HASH.as_bytes()) {
        Ok(Some(v)) => match std::str::from_utf8(v.value()) {
            Ok(s) => head.hash = s.to_string(),
            Err(_) => head.corrupt = true,
        },
        Ok(None) => {}
        Err(_) => head.corrupt = true,
    }
    head
}

/// 从链头重算哈希链并核对 meta head。
///
/// 检测：缺行/断链、行内 JSON 损坏、`event.seq` 与 key 不一致、`prev_hash` 不连续、
/// 重算哈希与存储 `hash` 不一致、尾部/头部缺失或多余行、meta head 哈希/序号不一致、
/// meta head 元信息损坏。空日志（无 `audit` 表且无 head）返回 `ok = true, count = 0, head_hash = ""`。
///
/// 局限：无外部锚点时无法发现「拥有完全写权限者重算整条链并改写 meta head」的篡改。
pub fn verify(db: &Database) -> AuditVerification {
    let txn = match db.begin_read() {
        Ok(t) => t,
        Err(_) => {
            return AuditVerification {
                ok: false,
                count: 0,
                first_bad_seq: Some(0),
                head_hash: String::new(),
            };
        }
    };
    let head = read_head_for_verify(&txn);
    let mut count: u64 = 0;
    let mut first_bad: Option<u64> = None;
    let mut last_seen_seq: Option<u64> = None;
    let mut expected_prev: Option<String> = Some(String::new());
    let mut computed_head = String::new();

    match txn.open_table(TABLE_AUDIT) {
        Ok(table) => match table.iter() {
            Ok(iter) => {
                for item in iter {
                    let (key, value) = match item {
                        Ok(kv) => kv,
                        Err(_) => {
                            let expected_next = last_seen_seq.map(|s| s.saturating_add(1)).unwrap_or(1);
                            first_bad.get_or_insert(expected_next);
                            break;
                        }
                    };
                    count = count.saturating_add(1);
                    let key_bytes = key.value();
                    if key_bytes.len() != 8 {
                        let expected_next = last_seen_seq.map(|s| s.saturating_add(1)).unwrap_or(1);
                        first_bad.get_or_insert(expected_next);
                        continue;
                    }
                    let key_seq = u64::from_be_bytes([
                        key_bytes[0],
                        key_bytes[1],
                        key_bytes[2],
                        key_bytes[3],
                        key_bytes[4],
                        key_bytes[5],
                        key_bytes[6],
                        key_bytes[7],
                    ]);
                    let expected_next = last_seen_seq.map(|s| s.saturating_add(1)).unwrap_or(1);
                    if key_seq != expected_next {
                        let bad = if key_seq > expected_next {
                            expected_next
                        } else {
                            key_seq
                        };
                        first_bad.get_or_insert(bad);
                    }
                    last_seen_seq = Some(key_seq);

                    let event: AuditEvent = match serde_json::from_slice(value.value()) {
                        Ok(ev) => ev,
                        Err(_) => {
                            first_bad.get_or_insert(key_seq);
                            expected_prev = None;
                            continue;
                        }
                    };
                    if event.seq != key_seq {
                        first_bad.get_or_insert(key_seq);
                    }
                    if let Some(prev) = &expected_prev
                        && &event.prev_hash != prev
                    {
                        first_bad.get_or_insert(key_seq);
                    }
                    let recomputed = compute_event_hash(&event);
                    if recomputed != event.hash {
                        first_bad.get_or_insert(key_seq);
                    }
                    computed_head = recomputed;
                    expected_prev = Some(event.hash);
                }
            }
            Err(_) => {
                first_bad.get_or_insert(1);
            }
        },
        Err(redb::TableError::TableDoesNotExist(_)) => {}
        Err(_) => {
            first_bad.get_or_insert(0);
        }
    }

    if head.corrupt {
        first_bad.get_or_insert(0);
    }
    let actual_last_seq = last_seen_seq.unwrap_or(0);
    if actual_last_seq != head.seq {
        let bad = if head.seq > actual_last_seq {
            actual_last_seq.saturating_add(1)
        } else {
            head.seq.saturating_add(1)
        };
        first_bad.get_or_insert(bad);
    }
    if computed_head != head.hash {
        let bad = if actual_last_seq > 0 { actual_last_seq } else { 0 };
        first_bad.get_or_insert(bad);
    }
    AuditVerification {
        ok: first_bad.is_none(),
        count,
        first_bad_seq: first_bad,
        head_hash: computed_head,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_event() -> AuditEvent {
        AuditEvent {
            seq: 3,
            ts_ns: 1_700_000_000_000_000_000,
            action: "remember".to_string(),
            actor: "agent".to_string(),
            target_ids: vec!["b".to_string(), "a".to_string()],
            before_hash: Some("sha256:before".to_string()),
            after_hash: None,
            reason: Some("r".to_string()),
            detail: json!({"b": 1, "a": [true, null]}),
            prev_hash: "sha256:prev".to_string(),
            hash: String::new(),
        }
    }

    #[test]
    fn canonical_string_matches_contract_order() {
        let ev = sample_event();
        assert_eq!(
            canonical_string(&ev),
            "sha256:prev|3|1700000000000000000|remember|agent|a,b|sha256:before||r|{\"a\":[true,null],\"b\":1}"
        );
    }

    #[test]
    fn canonical_targets_are_sorted_and_order_independent() {
        let mut a = sample_event();
        a.target_ids = vec!["b".into(), "a".into()];
        let mut b = sample_event();
        b.target_ids = vec!["a".into(), "b".into()];
        assert_eq!(canonical_string(&a), canonical_string(&b));
        assert_eq!(compute_event_hash(&a), compute_event_hash(&b));
    }

    #[test]
    fn none_option_fields_become_empty_strings() {
        let mut ev = sample_event();
        ev.target_ids.clear();
        ev.before_hash = None;
        ev.after_hash = None;
        ev.reason = None;
        ev.detail = Value::Null;
        assert_eq!(
            canonical_string(&ev),
            "sha256:prev|3|1700000000000000000|remember|agent|||||null"
        );
    }

    #[test]
    fn hash_is_prefixed_sha256_of_canonical() {
        let ev = sample_event();
        let expected = format!("sha256:{}", sha256_hex(canonical_string(&ev).as_bytes()));
        assert_eq!(compute_event_hash(&ev), expected);
        assert_eq!(expected.len(), 7 + 64);
        assert!(expected.starts_with("sha256:"));
    }

    #[test]
    fn canonical_detail_json_sorts_keys_recursively() {
        let v = json!({"z": {"y": 1, "x": [3, {"b": 2, "a": 1}]}, "a": "q\"|\\"});
        assert_eq!(
            canonical_detail_json(&v),
            r#"{"a":"q\"|\\","z":{"x":[3,{"a":1,"b":2}],"y":1}}"#
        );
        assert_eq!(canonical_detail_json(&Value::Null), "null");
        assert_eq!(canonical_detail_json(&json!([])), "[]");
    }

    #[test]
    fn detail_changes_change_hash() {
        let a = sample_event();
        let mut b = sample_event();
        b.detail = json!({"b": 1, "a": [true, false]});
        assert_ne!(compute_event_hash(&a), compute_event_hash(&b));
    }

    #[test]
    fn audit_input_builder_sets_fields() {
        let input = AuditInput::new("remember", "agent", 42)
            .with_target("id1")
            .with_targets(["id2".to_string(), "id3".to_string()])
            .with_before_hash("sha256:b")
            .with_after_hash("sha256:a")
            .with_reason("why")
            .with_detail(json!({"n": 1}));
        assert_eq!(input.action, "remember");
        assert_eq!(input.actor, "agent");
        assert_eq!(input.ts_ns, 42);
        assert_eq!(input.target_ids, vec!["id1", "id2", "id3"]);
        assert_eq!(input.before_hash.as_deref(), Some("sha256:b"));
        assert_eq!(input.after_hash.as_deref(), Some("sha256:a"));
        assert_eq!(input.reason.as_deref(), Some("why"));
        assert_eq!(input.detail, json!({"n": 1}));
        let default = AuditInput::default();
        assert_eq!(default.detail, Value::Null);
        assert!(default.target_ids.is_empty());
    }

    #[test]
    fn known_actions_cover_contract_list() {
        for action in [
            "remember",
            "update",
            "supersede",
            "retract",
            "link",
            "archive",
            "tombstone",
            "purge",
            "crypto_shred",
            "decay",
            "reindex",
            "migrate",
            "capture",
            "promote",
            "reject",
            "consolidate",
            "rollback_derived",
            "sweep_inbox",
            "timeline_define",
            "import",
        ] {
            assert!(KNOWN_ACTIONS.contains(&action), "missing action {action}");
        }
    }
}
