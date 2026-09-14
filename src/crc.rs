//! CRC32 完整性校验
//!
//! 编码: bincode(Memory) + CRC32_le_bytes(4字节)
//! 解码: 读最后4字节CRC → 校验 → bincode反序列化
//! 向後兼容: 无CRC的旧数据直接 bincode 反序列化

/// 编码 Memory 字节流，追加 CRC32 校验尾。
/// 返回 `[原始 bincode 数据][4字节 CRC32 LE]`
pub fn encode_with_crc(data: &[u8]) -> Vec<u8> {
    let crc = crc32fast::hash(data);
    let mut out = Vec::with_capacity(data.len() + 4);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

/// 解码带 CRC 尾的字节流。
/// 如果数据末尾 4 字节 CRC 校验通过，返回原始数据（不含 CRC 尾）。
/// 如果 CRC 校验失败或数据不足 4 字节，返回 `Err(CrcError)`。
/// 对于旧格式数据（无 CRC），使用 `decode_tolerant`。
pub fn decode_with_crc(raw: &[u8]) -> Result<Vec<u8>, CrcError> {
    if raw.len() < 4 {
        return Err(CrcError { stored: 0, computed: 0 });
    }

    let data = &raw[..raw.len() - 4];
    let stored_crc = u32::from_le_bytes([
        raw[raw.len() - 4],
        raw[raw.len() - 3],
        raw[raw.len() - 2],
        raw[raw.len() - 1],
    ]);
    let computed_crc = crc32fast::hash(data);

    if stored_crc == computed_crc {
        Ok(data.to_vec())
    } else {
        Err(CrcError {
            stored: stored_crc,
            computed: computed_crc,
        })
    }
}

/// 解码并容忍 CRC 错误（用于读取旧数据）。
///
/// **本函数不报告校验失败。** CRC 失败时返回 `raw` 的**全部字节**
/// （含末尾 4 字节校验尾，因此比成功路径多 4 字节）；bincode 反序列化会忽略
/// 多余的尾字节，所以调用方通常察觉不到差异 —— 这是一个刻意的向后兼容取舍
/// （老库无 CRC 尾，必须容忍）。
///
/// 需要感知损坏请用 [`decode_with_status`]。
pub fn decode_tolerant(raw: &[u8]) -> Vec<u8> {
    decode_with_status(raw).0
}

/// 解码并**返回 CRC 校验状态**。
///
/// 返回 `(解码后的字节, crc_ok)`：
/// - `crc_ok == true`：校验通过，字节已剥掉末尾 4 字节校验尾
/// - `crc_ok == false`：校验失败或数据不足 4 字节。为保证老库可读，仍返回
///   **原始字节（含校验尾）**，由调用方决定如何处理
///
/// 需要区分"无校验尾"与"校验不匹配"请用 [`decode_checked`]。
pub fn decode_with_status(raw: &[u8]) -> (Vec<u8>, bool) {
    let (bytes, status) = decode_checked(raw);
    (bytes, status == CrcStatus::Verified)
}

/// 一条落盘记录的完整性状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrcStatus {
    /// 校验通过 —— 字节完整。
    Verified,
    /// 记录短于 4 字节，**不可能含校验尾**（v1.0 之前的历史格式）。
    /// 无法校验，但也不可能是"校验失败"，因此按兼容策略放行。
    Legacy,
    /// 含校验尾但**校验不匹配** —— 数据已损坏。
    ///
    /// `SECURITY.md` §Design Notes 承诺 *"mismatches return a corruption error
    /// rather than silently returning bad data"*，因此存储层对 `Corrupted`
    /// **不返回数据**（见 `Store` 的处置策略）。
    Corrupted,
}

/// 解码并给出**三态**完整性判定。
///
/// - `raw.len() < 4` → [`CrcStatus::Legacy`]（无法容纳校验尾）
/// - 校验通过 → [`CrcStatus::Verified`]（字节已剥尾）
/// - 校验不匹配 → [`CrcStatus::Corrupted`]（字节未剥尾，供调用方按需处理）
pub fn decode_checked(raw: &[u8]) -> (Vec<u8>, CrcStatus) {
    match decode_with_crc(raw) {
        Ok(data) => (data, CrcStatus::Verified),
        Err(_) if raw.len() < 4 => (raw.to_vec(), CrcStatus::Legacy),
        Err(_) => (raw.to_vec(), CrcStatus::Corrupted),
    }
}

#[derive(Debug, Clone)]
pub struct CrcError {
    pub stored: u32,
    pub computed: u32,
}

impl std::fmt::Display for CrcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "CRC mismatch: stored=0x{:08x} computed=0x{:08x}",
            self.stored, self.computed
        )
    }
}

impl std::error::Error for CrcError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_roundtrip() {
        let data = b"hello world";
        let encoded = encode_with_crc(data);
        assert_eq!(encoded.len(), data.len() + 4);
        let decoded = decode_with_crc(&encoded).unwrap();
        assert_eq!(decoded, data);
    }

    #[test]
    fn old_format_no_crc() {
        // 旧格式：无 CRC 尾 — 用 tolerant 模式
        let data = b"old format data";
        let decoded = decode_tolerant(data);
        assert_eq!(decoded, data);
    }

    #[test]
    fn short_data_rejected() {
        // 短于 4 字节的数据无法通过 CRC 校验
        let data = b"hi";
        assert!(decode_with_crc(data).is_err());
    }

    #[test]
    fn crc_mismatch_detected() {
        let data = b"some data";
        let mut encoded = encode_with_crc(data);
        // 篡改数据
        encoded[0] ^= 0xFF;
        assert!(decode_with_crc(&encoded).is_err());
    }

    #[test]
    fn tolerant_handles_corruption() {
        let data = b"some data";
        let mut encoded = encode_with_crc(data);
        encoded[0] ^= 0xFF;
        // tolerant 模式不 panic
        let decoded = decode_tolerant(&encoded);
        assert!(!decoded.is_empty());
    }
}
