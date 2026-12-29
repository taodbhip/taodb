//! 可选静态加密 + crypto-shredding 原语（**experimental**）— v2.0 契约 §6。
//!
//! > ⚠️ **experimental：自行组合的 HMAC-SHA256 + SHA-256-CTR 方案，未经第三方密码学审计。**
//! > 它只为 taodb 的可选 crypto-shredding 提供「删掉 master key / 单条 data key 后密文不可恢复」这一
//! > 有限保证；不提供密钥管理、抗侧信道/抗内存转储、nonce 误用防护或合规级加密。
//! > 生产/合规场景请使用经审计的加密层（磁盘加密、KMS 等）。DB 历史页与备份仍可能残留旧密文。
//!
//! ## 构造（逐字节固定，契约 §6）
//! - `KEY_LEN = 32`，`NONCE_LEN = 16`，`SEALED_VERSION = 1`。
//! - 每条记录随机 32B `data_key` + 随机 16B `nonce`：`ulid::Ulid::new()`×2 + 墙上时间 + 进程内计数器
//!   + 块序号经 SHA-256 扩展（无新增依赖；不依赖 `rand` 的线程状态）。
//! - CTR 流：第 `i` 块（`i: u64`，大端，从 0 开始）的 32B 密钥流块 =
//!   `SHA256(key_32 || domain || 0x00 || nonce_16 || i_u64_be)`；与输入逐字节 XOR（空输入→空输出）。
//! - `wrapped_key = CTR(master_key, nonce, "wrap") XOR data_key`（32B）
//! - `ciphertext  = plaintext XOR CTR(data_key, nonce, "data")`
//! - `tag = HMAC-SHA256(data_key, nonce || ciphertext)`（32B，encrypt-then-MAC）
//! - 打开顺序：校验长度/版本 → 解包 `data_key` → 常量时间比较 `tag` → 解密（MAC 失败即拒绝，不返回明文）。
//! - 记录信封：`{"enc":"sha256-ctr-hmac-v1","blob":{...}}`；`SealedBlob` 的字节字段以**小写 hex 字符串**
//!   序列化（`nonce`/`wrapped_key`/`ciphertext`/`tag`），无 base64 依赖。
//!
//! ## 给 Store 的接线建议
//! - 启用：`TAODB_MASTER_KEY` 非空 → [`master_key_from_env`]；写入时 `seal_record(&plaintext_json, &key)`
//!   （返回可直接落盘的 JSON 字节 `{"enc":"sha256-ctr-hmac-v1","blob":{...}}`）。
//! - 读取：`is_sealed(bytes)` 为 `true` → `open_record(&bytes, &key)` 解密；否则按明文处理。
//!   `open_record` 对非信封字节（明文 JSON / v1 bincode）**原样返回**，也可直接对每条记录调用；
//!   未知 `enc` 或信封损坏则返回 `Err`。
//! - 解密失败请跳过并计数，不要 panic；crypto-shred 失败时需保留 key 以便恢复（见契约 §6）。

use crate::hash::{constant_time_eq, sha256};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

/// 记录信封的加密方案标识（`SealedRecord.enc`）。
pub const ENC_ID: &str = "sha256-ctr-hmac-v1";
/// 从环境变量读取 master key 时使用的变量名。
pub const MASTER_KEY_ENV: &str = "TAODB_MASTER_KEY";
/// 对称密钥长度（字节）。
pub const KEY_LEN: usize = 32;
/// nonce 长度（字节）。
pub const NONCE_LEN: usize = 16;
/// `SealedBlob.version` 的当前取值。
pub const SEALED_VERSION: u8 = 1;

const CTR_BLOCK_LEN: usize = 32;
const HMAC_BLOCK_LEN: usize = 64;

/// 密封后的记录（`open` 的输入）。
///
/// JSON 形态（字节字段为小写 hex）：
/// `{"version":1,"nonce":"…","wrapped_key":"…","ciphertext":"…","tag":"…"}`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedBlob {
    /// 方案版本，当前仅支持 [`SEALED_VERSION`]（1）。
    pub version: u8,
    /// 16B nonce（hex）。
    #[serde(with = "hex_bytes")]
    pub nonce: Vec<u8>,
    /// 32B 被包裹的 data key（hex）。
    #[serde(with = "hex_bytes")]
    pub wrapped_key: Vec<u8>,
    /// 密文（hex；长度等于明文长度）。
    #[serde(with = "hex_bytes")]
    pub ciphertext: Vec<u8>,
    /// 32B HMAC-SHA256 标签（hex）。
    #[serde(with = "hex_bytes")]
    pub tag: Vec<u8>,
}

/// 落盘记录信封：`{"enc":"sha256-ctr-hmac-v1","blob":{...}}`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedRecord {
    /// 加密方案标识；应为 [`ENC_ID`]。
    pub enc: String,
    /// 密封数据。
    pub blob: SealedBlob,
}

impl SealedRecord {
    /// 用 `blob` 构造信封（`enc` 固定为 [`ENC_ID`]）。
    pub fn from_blob(blob: SealedBlob) -> Self {
        Self {
            enc: ENC_ID.to_string(),
            blob,
        }
    }

    /// 取内部 `SealedBlob` 引用。
    pub fn blob(&self) -> &SealedBlob {
        &self.blob
    }

    /// 转为 `serde_json::Value`（`{"enc":…,"blob":{…}}`）。
    pub fn to_json_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    /// 从 `serde_json::Value` 解析并校验 `enc == ENC_ID`。
    pub fn from_json_value(value: &serde_json::Value) -> Result<Self> {
        let record: SealedRecord =
            serde_json::from_value(value.clone()).map_err(|e| anyhow!("invalid sealed record JSON: {e}"))?;
        record.validate()?;
        Ok(record)
    }

    /// 序列化为紧凑 JSON 字符串（行内信封）。
    pub fn to_json_string(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| anyhow!("serialize sealed record: {e}"))
    }

    /// 从 JSON 字符串解析并校验 `enc == ENC_ID`。
    pub fn from_json_str(json: &str) -> Result<Self> {
        let record: SealedRecord =
            serde_json::from_str(json).map_err(|e| anyhow!("invalid sealed record JSON: {e}"))?;
        record.validate()?;
        Ok(record)
    }

    /// 用 master key 打开信封（校验 `enc`，再 [`open`]）。
    pub fn open(&self, master_key: &[u8; KEY_LEN]) -> Result<Vec<u8>> {
        self.validate()?;
        open(&self.blob, master_key)
    }

    fn validate(&self) -> Result<()> {
        if self.enc != ENC_ID {
            bail!("unsupported sealed record scheme: {:?} (expected {ENC_ID:?})", self.enc);
        }
        Ok(())
    }
}

/// 从 passphrase / 环境变量值派生 32B master key：`SHA256(passphrase_bytes)`。
///
/// 注意：这是单次 SHA-256，**不是**慢速 KDF；master key 应来自高熵秘密。
pub fn master_key_from_passphrase(passphrase: &str) -> [u8; KEY_LEN] {
    sha256(passphrase.as_bytes())
}

/// 读取 `TAODB_MASTER_KEY`：非空 → `Some(SHA256(value_bytes))`；未设置或为空串 → `None`。
///
/// 值不做 trim（原样按字节哈希）；非 UTF-8 的原始字节在 Unix 上同样可用。
pub fn master_key_from_env() -> Option<[u8; KEY_LEN]> {
    let value = std::env::var_os(MASTER_KEY_ENV)?;
    let bytes = value.as_encoded_bytes();
    if bytes.is_empty() {
        return None;
    }
    Some(sha256(bytes))
}

/// HMAC-SHA256（RFC 2104；块长 64B，key > 64B 先哈希）。
///
/// 公开供测试/自检与调用方复核；属于 experimental 方案的一部分。
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; HMAC_BLOCK_LEN];
    if key.len() > HMAC_BLOCK_LEN {
        block[..KEY_LEN].copy_from_slice(&sha256(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(HMAC_BLOCK_LEN + data.len());
    inner.extend(block.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);
    let mut outer = Vec::with_capacity(HMAC_BLOCK_LEN + KEY_LEN);
    outer.extend(block.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

/// SHA-256-CTR 流：对 `input` 与密钥流逐字节 XOR（空输入→空输出）。
///
/// 第 `i` 块（`i: u64` 大端）密钥流 = `SHA256(key_32 || domain || 0x00 || nonce_16 || i_be)`。
/// `domain` 用于域分离（本方案用 `b"wrap"` 与 `b"data"`）。低层原语，仅公开供测试/自检。
pub fn ctr_xor(key: &[u8; KEY_LEN], nonce: &[u8; NONCE_LEN], domain: &[u8], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for (block_index, chunk) in input.chunks(CTR_BLOCK_LEN).enumerate() {
        let mut block_input = Vec::with_capacity(KEY_LEN + domain.len() + 1 + NONCE_LEN + 8);
        block_input.extend_from_slice(key);
        block_input.extend_from_slice(domain);
        block_input.push(0);
        block_input.extend_from_slice(nonce);
        block_input.extend_from_slice(&(block_index as u64).to_be_bytes());
        let keystream = sha256(&block_input);
        for (i, plain) in chunk.iter().enumerate() {
            out.push(plain ^ keystream[i]);
        }
    }
    out
}

static RANDOM_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 生成 `n` 字节随机量：`ulid::Ulid::new()`×2 + 墙上时间 + 计数器 + 块序号 → SHA-256 扩展。
fn random_bytes(n: usize) -> Vec<u8> {
    if n == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n.div_ceil(CTR_BLOCK_LEN) * CTR_BLOCK_LEN);
    let mut block_index: u64 = 0;
    while out.len() < n {
        let u1 = ulid::Ulid::new();
        let u2 = ulid::Ulid::new();
        let now_ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let counter = RANDOM_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut seed = Vec::with_capacity(26 * 2 + 16 + 8 + 8);
        seed.extend_from_slice(u1.to_string().as_bytes());
        seed.extend_from_slice(u2.to_string().as_bytes());
        seed.extend_from_slice(&now_ns.to_le_bytes());
        seed.extend_from_slice(&counter.to_le_bytes());
        seed.extend_from_slice(&block_index.to_le_bytes());
        out.extend_from_slice(&sha256(&seed));
        block_index = block_index.wrapping_add(1);
    }
    out.truncate(n);
    out
}

fn fixed_array<const N: usize>(bytes: &[u8], what: &str) -> Result<[u8; N]> {
    let len = bytes.len();
    let Ok(arr) = <[u8; N]>::try_from(bytes) else {
        bail!("invalid sealed blob: {what} must be {N} bytes (got {len})");
    };
    Ok(arr)
}

/// 密封 `plaintext`：生成随机 nonce + data key，按契约 §6 计算 `wrapped_key`/`ciphertext`/`tag`。
///
/// 每次调用使用新的随机 nonce 与 data key，因此同一明文两次密封的结果不同。
pub fn seal(plaintext: &[u8], master_key: &[u8; KEY_LEN]) -> Result<SealedBlob> {
    let random = random_bytes(NONCE_LEN + KEY_LEN);
    let nonce: [u8; NONCE_LEN] = fixed_array(&random[..NONCE_LEN], "nonce")?;
    let data_key: [u8; KEY_LEN] = fixed_array(&random[NONCE_LEN..], "data_key")?;
    let wrapped_key = ctr_xor(master_key, &nonce, b"wrap", &data_key);
    let ciphertext = ctr_xor(&data_key, &nonce, b"data", plaintext);
    let mut mac_input = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    mac_input.extend_from_slice(&nonce);
    mac_input.extend_from_slice(&ciphertext);
    let tag = hmac_sha256(&data_key, &mac_input).to_vec();
    Ok(SealedBlob {
        version: SEALED_VERSION,
        nonce: nonce.to_vec(),
        wrapped_key,
        ciphertext,
        tag,
    })
}

/// 打开 [`SealedBlob`]：校验版本/长度 → 解包 data key → 校验 tag（常量时间）→ 解密。
///
/// 错误密钥、篡改 `tag`/`ciphertext`/`nonce`/`wrapped_key`、版本不符或长度非法都返回 `Err`；
/// 失败时不返回任何明文。错误信息不包含密钥或明文。
pub fn open(blob: &SealedBlob, master_key: &[u8; KEY_LEN]) -> Result<Vec<u8>> {
    if blob.version != SEALED_VERSION {
        bail!(
            "unsupported sealed blob version: {} (expected {SEALED_VERSION})",
            blob.version
        );
    }
    let nonce: [u8; NONCE_LEN] = fixed_array(&blob.nonce, "nonce")?;
    let wrapped_key: [u8; KEY_LEN] = fixed_array(&blob.wrapped_key, "wrapped_key")?;
    let tag: [u8; KEY_LEN] = fixed_array(&blob.tag, "tag")?;
    let data_key_bytes = ctr_xor(master_key, &nonce, b"wrap", &wrapped_key);
    let data_key: [u8; KEY_LEN] = fixed_array(&data_key_bytes, "data_key")?;
    let mut mac_input = Vec::with_capacity(NONCE_LEN + blob.ciphertext.len());
    mac_input.extend_from_slice(&nonce);
    mac_input.extend_from_slice(&blob.ciphertext);
    let expected_tag = hmac_sha256(&data_key, &mac_input);
    if !constant_time_eq(&expected_tag, &tag) {
        bail!("sealed blob authentication failed (wrong master key or tampered blob)");
    }
    Ok(ctr_xor(&data_key, &nonce, b"data", &blob.ciphertext))
}

/// 密封并包装为落盘信封 [`SealedRecord`]。
pub fn seal_record_struct(plaintext: &[u8], master_key: &[u8; KEY_LEN]) -> Result<SealedRecord> {
    Ok(SealedRecord::from_blob(seal(plaintext, master_key)?))
}

/// 密封并返回**可直接落盘的信封 JSON 字节**：`{"enc":"sha256-ctr-hmac-v1","blob":{...}}`。
///
/// 这是 Store 写路径的主入口；读取请用 [`open_record`]（或先 [`is_sealed`] 再 [`open_record`]）。
pub fn seal_record(plaintext: &[u8], master_key: &[u8; KEY_LEN]) -> Result<Vec<u8>> {
    let record = seal_record_struct(plaintext, master_key)?;
    serde_json::to_vec(&record).map_err(|e| anyhow!("serialize sealed record: {e}"))
}

/// 密封并直接序列化为信封 JSON 字符串（[`seal_record`] 的字符串形式）。
pub fn seal_record_json(plaintext: &[u8], master_key: &[u8; KEY_LEN]) -> Result<String> {
    seal_record_struct(plaintext, master_key)?.to_json_string()
}

/// 解析信封 JSON 字符串并用 master key 打开（校验 `enc`）。
pub fn open_record_json(json: &str, master_key: &[u8; KEY_LEN]) -> Result<Vec<u8>> {
    SealedRecord::from_json_str(json)?.open(master_key)
}

/// 打开一条落盘记录的字节：
///
/// - 是 `enc == "sha256-ctr-hmac-v1"` 的信封 → 解密并返回明文（认证失败/损坏/长度非法 → `Err`）；
/// - 是带其他 `enc` 值的 JSON 对象 → `Err`（不支持的方案，避免把未来方案当明文）；
/// - 否则（普通明文 JSON、v1 bincode 旧记录、任意非信封字节）→ **原样返回**（`Ok(bytes.to_vec())`）。
///
/// 因此 Store 读取路径可以直接 `open_record(&stored_bytes, &key)`，未加密旧记录会透传。
/// 快速路径：不含信封形状（首非空白字节非 `{` 或不含 `"enc"`）的字节直接透传，不做 JSON 解析。
pub fn open_record(bytes: &[u8], master_key: &[u8; KEY_LEN]) -> Result<Vec<u8>> {
    if !has_envelope_shape(bytes) {
        return Ok(bytes.to_vec());
    }
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(v) => v,
        Err(_) => return Ok(bytes.to_vec()),
    };
    let Some(enc) = value.get("enc").and_then(|v| v.as_str()) else {
        return Ok(bytes.to_vec());
    };
    if enc != ENC_ID {
        bail!("unsupported sealed record scheme: {enc:?} (expected {ENC_ID:?})");
    }
    let record: SealedRecord = serde_json::from_value(value).map_err(|e| anyhow!("invalid sealed record JSON: {e}"))?;
    record.open(master_key)
}

/// 尝试把字节解析为信封（要求 `enc == ENC_ID`）；不是加密信封（明文 JSON / 损坏 / 其他方案）返回 `None`。
pub fn parse_sealed_record(bytes: &[u8]) -> Option<SealedRecord> {
    let record: SealedRecord = serde_json::from_slice(bytes).ok()?;
    if record.enc == ENC_ID { Some(record) } else { None }
}

/// 快速判断字节是否为 `enc == "sha256-ctr-hmac-v1"` 的密封信封。
///
/// 先做 O(n) 的关键字预检（首非空白字节为 `{` 且包含 `"enc"`），再完整解析校验，避免对明文记录做多余反序列化。
pub fn is_sealed(bytes: &[u8]) -> bool {
    if !has_envelope_shape(bytes) {
        return false;
    }
    parse_sealed_record(bytes).is_some()
}

/// 信封形状预检：首非空白字节为 `{` 且包含 `"enc"` 键字面量。
fn has_envelope_shape(bytes: &[u8]) -> bool {
    let Some(first) = bytes.iter().find(|b| !b.is_ascii_whitespace()) else {
        return false;
    };
    *first == b'{' && contains_subslice(bytes, b"\"enc\"")
}

/// [`is_sealed`] 的别名。
pub fn is_sealed_record(bytes: &[u8]) -> bool {
    is_sealed(bytes)
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(s: &str) -> Result<Vec<u8>> {
    let bytes = s.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        bail!("invalid hex: odd length {}", bytes.len());
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0]).ok_or_else(|| anyhow!("invalid hex character"))?;
        let lo = hex_nibble(pair[1]).ok_or_else(|| anyhow!("invalid hex character"))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

mod hex_bytes {
    use serde::de::Error as DeError;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&super::hex_encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(deserializer)?;
        super::hex_decode(&s).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_rfc4231_vectors() {
        // RFC 4231 test cases 1-4, 6 (case 5/7 are truncated-output variants).
        let cases: [(&[u8], &[u8], &str); 5] = [
            (
                &[0x0b; 20],
                b"Hi There",
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                b"Jefe",
                b"what do ya want for nothing?",
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                &[0xaa; 20],
                &[0xdd; 50],
                "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            ),
            (
                &[
                    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
                ],
                &[0xcd; 50],
                "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
            ),
            (
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First",
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
        ];
        for (key, data, expected) in cases {
            assert_eq!(hex_encode(&hmac_sha256(key, data)), expected);
        }
    }

    #[test]
    fn ctr_xor_known_vector_and_involution() {
        let mut key = [0u8; KEY_LEN];
        for (i, b) in key.iter_mut().enumerate() {
            *b = i as u8;
        }
        let mut nonce = [0u8; NONCE_LEN];
        for (i, b) in nonce.iter_mut().enumerate() {
            *b = (0x10 + i) as u8;
        }
        let input = b"The quick brown fox jumps over the lazy dog. taodb-v2 sha256-ctr known-answer vector 0123456789";
        let expected = "701324e5a4ad0c4754f49f2e70b95ff9d631ee306d317c0e22776d6e8e1a04fbd1c561851c47d363a27247dfd6cdd824aa806af625da022e7c29a1866816c7524c7bf2d3acdeaefa78a7143ff49fc034d9a866515ecef8c9859d52eb11d931";
        let out = ctr_xor(&key, &nonce, b"data", input);
        assert_eq!(hex_encode(&out), expected);
        assert_eq!(ctr_xor(&key, &nonce, b"data", &out), input.to_vec());
        assert!(ctr_xor(&key, &nonce, b"data", &[]).is_empty());
        assert_ne!(
            ctr_xor(&key, &nonce, b"data", input),
            ctr_xor(&key, &nonce, b"wrap", input)
        );
    }

    #[test]
    fn hex_helpers_roundtrip_and_reject_bad_input() {
        assert_eq!(hex_encode(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(hex_decode("000fa5ff").unwrap(), vec![0x00, 0x0f, 0xa5, 0xff]);
        assert_eq!(hex_decode("0AfF").unwrap(), vec![0x0a, 0xff]);
        assert_eq!(hex_decode("").unwrap(), Vec::<u8>::new());
        assert!(hex_decode("0").is_err());
        assert!(hex_decode("zz").is_err());
        assert!(hex_decode("00 11").is_err());
    }

    #[test]
    fn random_bytes_shape_and_uniqueness() {
        assert!(random_bytes(0).is_empty());
        assert_eq!(random_bytes(1).len(), 1);
        assert_eq!(random_bytes(16).len(), 16);
        let a = random_bytes(48);
        let b = random_bytes(48);
        assert_eq!(a.len(), 48);
        assert_eq!(b.len(), 48);
        assert_ne!(a, b);
        assert_ne!(a[..16], b[..16]);
        assert_ne!(a[16..], b[16..]);
    }

    #[test]
    fn master_key_from_passphrase_is_sha256() {
        assert_eq!(
            hex_encode(&master_key_from_passphrase("taodb-v2-test-master-key")),
            "fc1978ca762e8a7534b21c0a4e92318c1f3ac6d8868f5cdb16d9301b06836fa8"
        );
        assert_eq!(master_key_from_passphrase("abc"), master_key_from_passphrase("abc"));
        assert_eq!(
            hex_encode(&master_key_from_passphrase("abc")),
            crate::hash::sha256_hex(b"abc")
        );
    }
}
