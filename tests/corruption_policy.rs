//! B-1 / B-2 回归锁 —— 损坏记录的处理策略
//!
//! ## 策略（v1.7 定案）
//!
//! **B-1（CRC 校验失败）**：`SECURITY.md` §Design Notes 承诺
//! *"mismatches return a corruption error rather than silently returning bad data"*。
//! 因此校验不匹配的记录**不返回数据**：
//!   - `load_all` → 不加载（跳过）
//!   - `get_by_id` → 返回 `None`
//!
//! **B-2（无法反序列化）**：此前 `load_all` 用 `?` 上抛 —— **一条坏记录 = 全库打不开**。
//! 现改为跳过并计数，且**跳过必须可见**（stderr + `last_error` +
//! `taodb_stats.skipped_records`）。
//!
//! ## 为什么区分"无校验尾"与"校验不匹配"
//!
//! 记录短于 4 字节时**不可能含校验尾**，无法校验，按兼容策略放行（`CrcStatus::Legacy`）；
//! 只有"含校验尾但校验不匹配"才判为损坏（`CrcStatus::Corrupted`）。
//!
//! ## 测试手法
//!
//! `put` 总会写入正确的校验尾，因此无法用它构造损坏记录。
//! 本文件用 `#[doc(hidden)]` 的 `put_raw_record_for_test` / `raw_record_for_test`
//! 直接读写落盘字节 —— 这是唯一能真实构造出这两类损坏的手段。

use taodb::Store;
use taodb::crc::encode_with_crc;
use taodb::model::Memory;

/// 建库写入 `n` 条，返回 (库目录, 各条 id)
fn seed(n: usize) -> (tempdir::TempDir, Vec<String>) {
    let dir = tempdir::TempDir::new("taodb-corrupt").expect("tempdir");
    let mut ids = Vec::new();
    {
        let s = Store::open(dir.path()).expect("open");
        for i in 1..=n {
            let m = Memory::from_text(&format!("第{i}回 正常记录"));
            ids.push(m.id.to_string());
            s.put(&m).unwrap();
        }
    }
    (dir, ids)
}

#[test]
fn b1_b2_healthy_db_reports_clean_counters() {
    let (dir, ids) = seed(3);
    let s = Store::open(dir.path()).expect("reopen");
    assert_eq!(s.count(), 3);
    assert_eq!(s.crc_mismatch_count(), 0, "健康库不得报告 CRC 失败");
    assert_eq!(s.skipped_records(), 0, "健康库不得报告跳过");
    assert!(s.last_error().is_none());
    assert!(s.get_by_id(&ids[0]).is_some(), "健康记录可正常读取");
}

#[test]
fn b1_corrupted_checksum_is_skipped_and_not_returned() {
    let (dir, ids) = seed(3);
    let victim = ids[1].clone();
    {
        let s = Store::open(dir.path()).expect("reopen");
        let mut raw = s.raw_record_for_test(&victim).expect("应能读到落盘字节");
        let n = raw.len();
        raw[n - 1] ^= 0xFF; // 只破坏校验尾
        s.put_raw_record_for_test(&victim, &raw).unwrap();
    }

    let s = Store::open(dir.path()).expect("reopen after corruption");
    assert_eq!(s.count(), 2, "损坏记录不得进入 cache");
    assert_eq!(s.skipped_records(), 1, "跳过必须可见");
    assert_eq!(s.crc_mismatch_count(), 1, "CRC 失败必须计数");
    assert!(
        s.last_error().is_some(),
        "跳过必须留下原因，不能是新的静默：last_error={:?}",
        s.last_error()
    );
    assert!(s.get_by_id(&victim).is_none(), "B-1：校验失败的记录不得返回数据");
    // 健康记录不受影响 —— 这是 B-2 的核心价值：一条坏不再阻断全库
    assert!(s.get_by_id(&ids[0]).is_some());
    assert!(s.get_by_id(&ids[2]).is_some());
}

#[test]
fn b1_corrupted_body_is_also_rejected() {
    let (dir, ids) = seed(2);
    let victim = ids[0].clone();
    {
        let s = Store::open(dir.path()).expect("reopen");
        let mut raw = s.raw_record_for_test(&victim).unwrap();
        raw[10] ^= 0xFF; // 破坏数据体，校验尾不变
        s.put_raw_record_for_test(&victim, &raw).unwrap();
    }
    let s = Store::open(dir.path()).expect("reopen");
    assert_eq!(s.count(), 1);
    assert_eq!(s.crc_mismatch_count(), 1);
    assert!(s.get_by_id(&victim).is_none());
}

#[test]
fn b2_undecodable_record_is_skipped_not_fatal() {
    // 校验尾**正确**但内容不是合法的 Memory → 走 B-2（反序列化失败）分支
    let (dir, ids) = seed(2);
    let junk = encode_with_crc(b"this is not a bincode Memory at all");
    {
        let s = Store::open(dir.path()).expect("reopen");
        s.put_raw_record_for_test("01JUNKRECORD000000000000XX", &junk).unwrap();
    }

    let s = Store::open(dir.path()).expect("有坏记录时库仍必须能打开");
    assert_eq!(s.count(), 2, "两条健康记录必须照常加载");
    assert_eq!(s.skipped_records(), 1, "无法解析的记录必须计数");
    assert_eq!(
        s.crc_mismatch_count(),
        0,
        "校验尾正确 ⇒ 不算 CRC 失败；这是两个计数语义分离之处"
    );
    assert!(s.last_error().is_some());
    assert!(s.get_by_id(&ids[0]).is_some());
}

#[test]
fn b1_short_record_is_legacy_not_corrupted() {
    // 短于 4 字节 ⇒ 不可能含校验尾 ⇒ Legacy（放行），不计 CRC 失败。
    // 但它不是合法 Memory，因此仍会被 B-2 跳过 —— 两个计数应当分离。
    let (dir, _ids) = seed(1);
    {
        let s = Store::open(dir.path()).expect("reopen");
        s.put_raw_record_for_test("01SHORT000000000000000000XX", b"ab").unwrap();
    }
    let s = Store::open(dir.path()).expect("reopen");
    assert_eq!(
        s.crc_mismatch_count(),
        0,
        "短记录无法校验，不得判为 CRC 失败（否则老格式会被误杀）"
    );
    assert_eq!(s.skipped_records(), 1, "但它仍不是合法记录，应被跳过");
}

#[test]
fn b2_multiple_corruptions_do_not_block_the_library() {
    // 混合场景：5 条健康 + 3 条损坏 → 必须能打开，且健康的 5 条可读
    let (dir, ids) = seed(5);
    {
        let s = Store::open(dir.path()).expect("reopen");
        for (i, victim) in ids.iter().take(2).enumerate() {
            let mut raw = s.raw_record_for_test(victim).unwrap();
            let n = raw.len();
            raw[n - 1 - i] ^= 0xFF;
            s.put_raw_record_for_test(victim, &raw).unwrap();
        }
        s.put_raw_record_for_test("01JUNK00000000000000000000", &encode_with_crc(b"garbage payload"))
            .unwrap();
    }

    let s = Store::open(dir.path()).expect("3 条损坏不得阻断 5 条健康数据");
    assert_eq!(s.count(), 3, "5 条健康中又有 2 条被损坏 ⇒ 剩 3 条");
    assert_eq!(s.skipped_records(), 3, "2 条 CRC 坏 + 1 条无法解析");
    assert_eq!(s.crc_mismatch_count(), 2, "只有 2 条是 CRC 失败");
    assert!(s.get_by_id(&ids[4]).is_some(), "最后一条健康记录必须可读");
}

#[test]
fn b1_repeated_load_does_not_double_count() {
    let (dir, ids) = seed(2);
    {
        let s = Store::open(dir.path()).expect("reopen");
        let mut raw = s.raw_record_for_test(&ids[0]).unwrap();
        let n = raw.len();
        raw[n - 1] ^= 0xFF;
        s.put_raw_record_for_test(&ids[0], &raw).unwrap();
    }
    for _ in 0..2 {
        let s = Store::open(dir.path()).expect("reopen");
        assert_eq!(s.skipped_records(), 1, "计数是每次打开重新统计的，不得跨实例累积");
    }
}
