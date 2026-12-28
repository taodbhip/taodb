//! Optional experimental at-rest sealing (TAODB_MASTER_KEY) + crypto_shred retirement.
//! Kept in its own integration-test process because it mutates a process-wide env var.

use taodb::crypto::{is_sealed, master_key_from_passphrase};
use taodb::model::Memory;
use taodb::{RetireMode, Store};

const BASE: i64 = 1_700_000_000_000_000_000;
const SECRET: &str = "机密内容：token 轮换密钥是 alpha-7";

fn mem(text: &str) -> Memory {
    let mut m = Memory::from_text(text);
    m.time.absolute_ns = BASE;
    m.time.precision = "narrative".into();
    m
}

fn decoded_record(s: &Store, id: &str) -> Vec<u8> {
    let raw = s.raw_record_for_test(id).expect("raw record");
    let (data, status) = taodb::crc::decode_checked(&raw);
    assert_eq!(status, taodb::crc::CrcStatus::Verified, "record CRC must be valid");
    data
}

#[test]
fn sealed_storage_missing_key_and_crypto_shred_ladder() {
    // 0) sanity for the passphrase helper
    let k1 = master_key_from_passphrase("p");
    let k2 = master_key_from_passphrase("p");
    assert_eq!(k1, k2);
    assert_ne!(k1, master_key_from_passphrase("q"));

    // 1) plaintext store without key: crypto_shred must error (not silent tombstone/not-found)
    let root = tempdir::TempDir::new("taodb-crypto-shred").unwrap();
    unsafe { std::env::remove_var("TAODB_MASTER_KEY") };
    let plain_dir = root.path().join("plain");
    {
        let s = Store::open(&plain_dir).unwrap();
        let m = mem("普通明文内容");
        let id = m.id.to_string();
        s.put(&m).unwrap();
        let data = decoded_record(&s, &id);
        assert!(!is_sealed(&data), "without TAODB_MASTER_KEY records are plaintext JSON");
        let err = s
            .retire(&id, RetireMode::CryptoShred, None, Some("user:alice"))
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("crypto_shred_requires_master_key"),
            "unexpected error: {err}"
        );
        assert_eq!(
            s.get_record(&id).unwrap().status,
            "active",
            "failed crypto_shred must not mutate"
        );
        // crypto_shred on a missing id also reports the missing-key error first (contract)
        let err = s
            .retire("01ARZ3NDEKTSV4RRFFQ69G5FAV", RetireMode::CryptoShred, None, None)
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("crypto_shred_requires_master_key"), "{err}");
        // but tombstone (no key needed) still works
        let m2 = mem("可墓碑化的内容");
        let id2 = m2.id.to_string();
        s.put(&m2).unwrap();
        assert!(s.retire(&id2, RetireMode::Tombstone, None, None).unwrap().found);
        assert_eq!(s.get_record(&id2).unwrap().status, "tombstoned");
    }

    // 2) encrypted store: records are sealed on disk; plaintext absent from raw bytes
    let enc_dir = root.path().join("enc");
    unsafe { std::env::set_var("TAODB_MASTER_KEY", "unit-test-master-key") };
    let id;
    {
        let s = Store::open(&enc_dir).unwrap();
        let m = mem(SECRET);
        id = m.id.to_string();
        s.put(&m).unwrap();
        let data = decoded_record(&s, &id);
        assert!(is_sealed(&data), "with TAODB_MASTER_KEY records must be sealed");
        let raw_text = String::from_utf8_lossy(&data);
        assert!(!raw_text.contains("机密内容"), "ciphertext must not contain plaintext");
        assert!(
            !raw_text.contains("alpha-7"),
            "ciphertext must not contain plaintext fragments"
        );
        assert_eq!(s.get_by_id(&id).unwrap().events[0].what, SECRET);
    }

    // 3) without the key: encrypted records are skipped visibly (no panic, no plaintext leak)
    unsafe { std::env::remove_var("TAODB_MASTER_KEY") };
    {
        let s = Store::open(&enc_dir).unwrap();
        assert_eq!(s.count(), 0, "sealed records cannot be read without the key");
        assert!(s.skipped_records() >= 1, "skipped encrypted records must be counted");
        assert!(s.get_record(&id).is_none());
        assert!(
            s.verify_audit().ok,
            "audit table remains readable/verifiable without the key"
        );
    }

    // 4) with the key again: record loads; crypto_shred tombstone destroys content + audit chain valid
    unsafe { std::env::set_var("TAODB_MASTER_KEY", "unit-test-master-key") };
    {
        let s = Store::open(&enc_dir).unwrap();
        assert_eq!(s.count(), 1);
        assert_eq!(s.get_by_id(&id).unwrap().events[0].what, SECRET);
        let out = s
            .retire(&id, RetireMode::CryptoShred, None, Some("user:alice"))
            .unwrap();
        assert!(out.found && out.audit_seq.is_some());
        let rec = s.get_record(&id).unwrap();
        assert_eq!(rec.status, "tombstoned");
        assert!(rec.content.events.is_empty(), "content must be cleared");
        assert_eq!(rec.extensions.get("crypto_shred").and_then(|v| v.as_bool()), Some(true));
        assert!(s.get_by_id(&id).is_none());
        let data = decoded_record(&s, &id);
        assert!(
            !String::from_utf8_lossy(&data).contains("机密内容"),
            "no plaintext remains in the store"
        );
        let ev = s.audit_log(None, 100);
        let last_action = ev.last().map(|e| e.action.clone()).unwrap_or_default();
        assert_eq!(last_action, "crypto_shred");
        assert!(s.verify_audit().ok);
        assert!(
            !s.audit_log(None, 100)
                .iter()
                .any(|e| e.reason.as_deref().unwrap_or("").contains("alpha-7"))
        );
    }
    // 5) reopen with key: tombstone persists, still no content
    {
        let s = Store::open(&enc_dir).unwrap();
        let rec = s.get_record(&id).unwrap();
        assert_eq!(rec.status, "tombstoned");
        assert!(rec.content.events.is_empty());
        assert!(s.verify_audit().ok);
    }
    unsafe { std::env::remove_var("TAODB_MASTER_KEY") };
}
