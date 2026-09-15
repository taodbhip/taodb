//! A-4 回归锁 —— CRC32 校验结果必须**可被感知**
//!
//! 背景（`archive/internal-reports/C2_ROOT_CAUSE_ANALYSIS.md` §E7）：`decode_tolerant` 在 CRC 校验失败时
//! **静默**返回原始字节；`crc.rs` 的文档注释却写着"CRC 失败时…打印警告"，
//! 实现里并没有警告。而 `SECURITY.md` §Design Notes 明文承诺：
//!
//! > CRC32 integrity: Every serialized memory carries a CRC32 checksum;
//! > **mismatches return a corruption error rather than silently returning bad data.**
//!
//! A-4 的修法是**让校验结果可见**，而**不改变解码返回值**（保持老库兼容）：
//!   - `decode_with_status()` 返回 `(字节, crc_ok)`
//!   - `decode_tolerant()` 语义完全不变（等价于 `decode_with_status().0`）
//!   - `Store::crc_mismatch_count()` 暴露自打开以来的累计失败次数，
//!     经 `taodb_stats.crc_mismatch_count` 呈现
//!
//! **已知局限**：无法在测试中构造"redb 校验通过但 CRC32 失败"的落盘记录
//! （redb 自身有页级校验，精确篡改单条 value 不可行）。因此本文件锁定的是
//! **解码层的契约**与**计数器的存在性/健康态**，而非"计数真的被触发过"。

use taodb::Store;
use taodb::crc::{decode_tolerant, decode_with_status, encode_with_crc};
use taodb::model::Memory;

#[test]
fn a4_intact_payload_reports_ok_and_strips_checksum_tail() {
    let data = b"hello world payload";
    let encoded = encode_with_crc(data);
    assert_eq!(encoded.len(), data.len() + 4);

    let (out, ok) = decode_with_status(&encoded);
    assert!(ok, "完整数据的校验必须通过");
    assert_eq!(out, data, "通过校验时应剥掉 4 字节校验尾");
    assert_eq!(out.len(), encoded.len() - 4);
}

#[test]
fn a4_corrupted_checksum_reports_failure() {
    let data = b"hello world payload";
    let mut encoded = encode_with_crc(data);
    let n = encoded.len();
    encoded[n - 1] ^= 0xFF; // 只破坏校验尾，数据体完好

    let (out, ok) = decode_with_status(&encoded);
    assert!(!ok, "校验尾被破坏必须报告失败（此前是静默的）");
    assert_eq!(
        out.len(),
        encoded.len(),
        "容忍路径返回全部原始字节（含校验尾）—— 这是既有兼容行为，不得改变"
    );
    assert_eq!(out.len(), data.len() + 4);
}

#[test]
fn a4_corrupted_body_reports_failure() {
    let data = b"hello world payload";
    let mut encoded = encode_with_crc(data);
    encoded[3] ^= 0xFF; // 破坏数据体，校验尾不变

    let (_, ok) = decode_with_status(&encoded);
    assert!(!ok, "数据体被破坏同样必须报告失败");
}

#[test]
fn a4_short_payload_reports_failure() {
    // 短于 4 字节无法容纳校验尾
    let (_, ok) = decode_with_status(b"hi");
    assert!(!ok);
}

#[test]
fn a4_tolerant_behaviour_is_unchanged() {
    // decode_tolerant 必须是 decode_with_status 的字节部分 —— 语义零变化
    let data = b"abc";

    let intact = encode_with_crc(data);
    assert_eq!(
        decode_tolerant(&intact),
        decode_with_status(&intact).0,
        "完整数据路径必须一致"
    );
    assert_eq!(decode_tolerant(&intact), data);

    let mut broken = encode_with_crc(data);
    broken[1] ^= 0xFF;
    assert_eq!(
        decode_tolerant(&broken),
        decode_with_status(&broken).0,
        "损坏数据路径必须一致"
    );
    assert_eq!(decode_tolerant(&broken), broken, "容忍模式返回原始字节");
}

#[test]
fn a4_legacy_payload_without_checksum_still_readable() {
    // 老库（无 CRC 尾）必须仍可解码 —— 这是容忍模式的初衷
    let legacy = b"old format data without crc tail";
    let (out, ok) = decode_with_status(legacy);
    assert!(!ok, "无校验尾 ⇒ 无法验证 ⇒ 报告失败");
    assert_eq!(out, legacy, "但字节必须原样返回，保证老库可读");
}

#[test]
fn a4_store_exposes_a_clean_counter_for_a_healthy_db() {
    let dir = tempdir::TempDir::new("taodb-a4").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    s.put(&Memory::from_text("第1回 健康记录")).unwrap();
    // 重新载入一次（走 load_all 路径），计数器仍须为 0
    drop(s);
    let s = Store::open(dir.path()).expect("reopen");
    assert_eq!(s.count(), 1);
    assert_eq!(
        s.crc_mismatch_count(),
        0,
        "健康库的自打开计数必须为 0；非 0 表示有记录未通过完整性校验"
    );
}
