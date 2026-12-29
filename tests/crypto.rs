//! 加密模块集成测试（契约 §6）— HMAC-SHA256 + SHA-256-CTR 的密封/打开/篡改/已知向量。
//!
//! 仅通过 `taodb::crypto` 公共 API 访问；已知向量由独立 Python 实现（`hashlib`/`hmac`）生成。

use serde_json::json;
use taodb::crypto::{
    self, ENC_ID, KEY_LEN, MASTER_KEY_ENV, NONCE_LEN, SEALED_VERSION, SealedBlob, SealedRecord, ctr_xor, hmac_sha256,
    is_sealed, master_key_from_env, master_key_from_passphrase, open, open_record, seal, seal_record,
};

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex length");
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let digit = |b: u8| -> u8 {
            match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => panic!("bad hex digit"),
            }
        };
        out.push((digit(pair[0]) << 4) | digit(pair[1]));
    }
    out
}

fn test_key() -> [u8; KEY_LEN] {
    master_key_from_passphrase("taodb-v2-test-master-key")
}

fn flip(bytes: &mut [u8], index: usize) {
    bytes[index] ^= 0x01;
}

// ── 已知向量（独立 Python 生成） ────────────────────────────────────────

/// 固定 `master_key` / `nonce` / `data_key` / 明文的完整构造向量：
/// `wrapped_key`/`ciphertext`/`tag` 由独立 Python 实现按契约公式算出。
const VECTOR_MASTER_HEX: &str = "fc1978ca762e8a7534b21c0a4e92318c1f3ac6d8868f5cdb16d9301b06836fa8";
const VECTOR_DATA_KEY_HEX: &str = "030a11181f262d343b424950575e656c737a81888f969da4abb2b9c0c7ced5dc";
const VECTOR_NONCE_HEX: &str = "05101b26313c47525d68737e89949faa";
const VECTOR_WRAPPED_HEX: &str = "46087eb5189584b21eb63dd6892f765a87bbc548ecfdf7190979d319f15e8c98";
const VECTOR_CIPHERTEXT_HEX: &str = "a52582a749f011acb44dfbec1b0d622659aa7313700fc86924a36df8c9809e0b62e64e9261c3";
const VECTOR_TAG_HEX: &str = "bb21e9e0d9fe6febaaca23ed726f8f8f935c6aed03d3150e3a17b80fa47a8842";
const VECTOR_PLAINTEXT: &[u8] = b"taodb v2 crypto known vector: \xe4\xbd\xa0\xe5\xa5\xbd\x00\xff";

#[test]
fn pinned_construction_vector_opens_and_matches_formula() {
    let master = master_key_from_passphrase("taodb-v2-test-master-key");
    assert_eq!(hex(&master), VECTOR_MASTER_HEX);
    assert_eq!(VECTOR_PLAINTEXT.len(), 38);

    let blob = SealedBlob {
        version: 1,
        nonce: unhex(VECTOR_NONCE_HEX),
        wrapped_key: unhex(VECTOR_WRAPPED_HEX),
        ciphertext: unhex(VECTOR_CIPHERTEXT_HEX),
        tag: unhex(VECTOR_TAG_HEX),
    };

    // 打开独立生成的向量 → 得到原明文。
    let plaintext = open(&blob, &master).expect("pinned vector must open");
    assert_eq!(plaintext, VECTOR_PLAINTEXT);

    // 按契约公式独立复核：wrapped_key → data_key → ciphertext → tag。
    let nonce: [u8; NONCE_LEN] = blob.nonce.as_slice().try_into().unwrap();
    let data_key_vec = ctr_xor(&master, &nonce, b"wrap", &blob.wrapped_key);
    assert_eq!(hex(&data_key_vec), VECTOR_DATA_KEY_HEX);
    let data_key: [u8; KEY_LEN] = data_key_vec.as_slice().try_into().unwrap();
    let ciphertext = ctr_xor(&data_key, &nonce, b"data", VECTOR_PLAINTEXT);
    assert_eq!(hex(&ciphertext), VECTOR_CIPHERTEXT_HEX);
    let mut mac_input = Vec::new();
    mac_input.extend_from_slice(&blob.nonce);
    mac_input.extend_from_slice(&blob.ciphertext);
    assert_eq!(hex(&hmac_sha256(&data_key, &mac_input)), VECTOR_TAG_HEX);
    // 反向：密文 XOR CTR 得到明文。
    assert_eq!(ctr_xor(&data_key, &nonce, b"data", &blob.ciphertext), VECTOR_PLAINTEXT);
}

#[test]
fn wrong_master_key_cannot_open_pinned_vector() {
    let blob = SealedBlob {
        version: 1,
        nonce: unhex(VECTOR_NONCE_HEX),
        wrapped_key: unhex(VECTOR_WRAPPED_HEX),
        ciphertext: unhex(VECTOR_CIPHERTEXT_HEX),
        tag: unhex(VECTOR_TAG_HEX),
    };
    let wrong = master_key_from_passphrase("not-the-right-key");
    let err = open(&blob, &wrong).unwrap_err();
    assert!(err.to_string().contains("authentication failed"), "unexpected: {err}");
}

// ── Roundtrip ───────────────────────────────────────────────────────────

#[test]
fn seal_open_roundtrip_for_varied_inputs() {
    let key = test_key();
    let binary: Vec<u8> = (0..=255u8).cycle().take(1024).collect();
    let unicode = "海马体 · taodb v2 · 记忆 🧠\n".as_bytes().to_vec();
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"a".to_vec(),
        b"hello taodb".to_vec(),
        unicode,
        binary,
        vec![0u8; 4096],
    ];
    for plaintext in cases {
        let blob = seal(&plaintext, &key).expect("seal");
        assert_eq!(blob.version, SEALED_VERSION);
        assert_eq!(blob.nonce.len(), NONCE_LEN);
        assert_eq!(blob.wrapped_key.len(), KEY_LEN);
        assert_eq!(blob.tag.len(), KEY_LEN);
        assert_eq!(blob.ciphertext.len(), plaintext.len(), "CTR keeps length");
        let opened = open(&blob, &key).expect("open");
        assert_eq!(opened, plaintext);
    }
}

#[test]
fn seal_is_randomized() {
    let key = test_key();
    let plaintext = b"same plaintext, different nonce/data key";
    let a = seal(plaintext, &key).unwrap();
    let b = seal(plaintext, &key).unwrap();
    assert_ne!(a.nonce, b.nonce, "nonce must be fresh per seal");
    assert_ne!(a.wrapped_key, b.wrapped_key, "data key must be fresh per seal");
    assert_ne!(a.ciphertext, b.ciphertext);
    assert_ne!(a.tag, b.tag);
    assert_eq!(open(&a, &key).unwrap(), plaintext);
    assert_eq!(open(&b, &key).unwrap(), plaintext);
    // 不同记录的 data key 不共享：一条的 wrapped_key 不能解开另一条的密文。
    let cross = SealedBlob {
        version: a.version,
        nonce: b.nonce.clone(),
        wrapped_key: a.wrapped_key.clone(),
        ciphertext: b.ciphertext.clone(),
        tag: b.tag.clone(),
    };
    assert!(open(&cross, &key).is_err());
}

#[test]
fn empty_input_roundtrip_and_tag_still_present() {
    let key = test_key();
    let blob = seal(b"", &key).unwrap();
    assert!(blob.ciphertext.is_empty());
    assert_eq!(blob.tag.len(), KEY_LEN);
    assert_eq!(open(&blob, &key).unwrap(), Vec::<u8>::new());
    // 空密文仍受 MAC 保护：篡改 tag / wrapped_key / nonce 均失败。
    let mut bad = blob.clone();
    flip(&mut bad.tag, 0);
    assert!(open(&bad, &key).is_err());
    let mut bad = blob.clone();
    flip(&mut bad.nonce, 0);
    assert!(open(&bad, &key).is_err());
    let mut bad = blob;
    flip(&mut bad.wrapped_key, 0);
    assert!(open(&bad, &key).is_err());
}

#[test]
fn large_input_roundtrip_and_tamper_detection() {
    let key = test_key();
    let size = 1024 * 1024 + 37; // 跨多个 32B CTR 块的非对齐大输入
    let mut plaintext = Vec::with_capacity(size);
    for i in 0..size {
        plaintext.push(((i * 31 + 7) % 251) as u8);
    }
    let blob = seal(&plaintext, &key).unwrap();
    assert_eq!(blob.ciphertext.len(), plaintext.len());
    assert_ne!(blob.ciphertext, plaintext);
    assert_eq!(open(&blob, &key).unwrap(), plaintext);

    // 大输入任意位置翻转一位 → MAC 失败。
    for index in [0usize, 32, 1024, size / 2, size - 1] {
        let mut bad = blob.clone();
        flip(&mut bad.ciphertext, index);
        let err = open(&bad, &key).unwrap_err();
        assert!(
            err.to_string().contains("authentication failed"),
            "index {index}: {err}"
        );
    }
    // 截断/追加密文也失败。
    let mut truncated = blob.clone();
    truncated.ciphertext.pop();
    assert!(open(&truncated, &key).is_err());
    let mut extended = blob.clone();
    extended.ciphertext.push(0);
    assert!(open(&extended, &key).is_err());
}

// ── 篡改 / 错误密钥 ─────────────────────────────────────────────────────

#[test]
fn tampered_tag_fails() {
    let key = test_key();
    let blob = seal(b"authenticated payload", &key).unwrap();
    for index in [0usize, 15, KEY_LEN - 1] {
        let mut bad = blob.clone();
        flip(&mut bad.tag, index);
        let err = open(&bad, &key).unwrap_err();
        assert!(
            err.to_string().contains("authentication failed"),
            "tag index {index}: {err}"
        );
    }
    let mut truncated_tag = blob;
    truncated_tag.tag.pop();
    let err = open(&truncated_tag, &key).unwrap_err();
    assert!(err.to_string().contains("tag"), "unexpected: {err}");
}

#[test]
fn tampered_ciphertext_fails() {
    let key = test_key();
    let blob = seal(b"authenticated payload", &key).unwrap();
    for index in [0usize, 5, blob.ciphertext.len() - 1] {
        let mut bad = blob.clone();
        flip(&mut bad.ciphertext, index);
        let err = open(&bad, &key).unwrap_err();
        assert!(
            err.to_string().contains("authentication failed"),
            "ct index {index}: {err}"
        );
    }
}

#[test]
fn tampered_nonce_fails() {
    let key = test_key();
    let blob = seal(b"authenticated payload", &key).unwrap();
    for index in [0usize, NONCE_LEN - 1] {
        let mut bad = blob.clone();
        flip(&mut bad.nonce, index);
        let err = open(&bad, &key).unwrap_err();
        assert!(
            err.to_string().contains("authentication failed"),
            "nonce index {index}: {err}"
        );
    }
    // nonce 长度非法。
    let mut short_nonce = blob;
    short_nonce.nonce.pop();
    let err = open(&short_nonce, &key).unwrap_err();
    assert!(err.to_string().contains("nonce"), "unexpected: {err}");
}

#[test]
fn tampered_wrapped_key_fails() {
    let key = test_key();
    let blob = seal(b"authenticated payload", &key).unwrap();
    for index in [0usize, 16, KEY_LEN - 1] {
        let mut bad = blob.clone();
        flip(&mut bad.wrapped_key, index);
        let err = open(&bad, &key).unwrap_err();
        assert!(
            err.to_string().contains("authentication failed"),
            "wrapped index {index}: {err}"
        );
    }
    let mut long_wrapped = blob;
    long_wrapped.wrapped_key.push(0);
    let err = open(&long_wrapped, &key).unwrap_err();
    assert!(err.to_string().contains("wrapped_key"), "unexpected: {err}");
}

#[test]
fn wrong_key_fails_with_authentication_error() {
    let blob = seal(b"secret payload", &test_key()).unwrap();
    for passphrase in ["", "taodb-v2-test-master-key ", "TaoDB-v2-test-master-key", "wrong"] {
        let wrong = master_key_from_passphrase(passphrase);
        if wrong == test_key() {
            continue;
        }
        let err = open(&blob, &wrong).unwrap_err();
        assert!(
            err.to_string().contains("authentication failed"),
            "passphrase {passphrase:?}: {err}"
        );
    }
    // 错误 key 不能恢复出任何明文（错误信息也不含明文）。
    let err = open(&blob, &master_key_from_passphrase("nope")).unwrap_err();
    assert!(!err.to_string().contains("secret payload"));
}

#[test]
fn unsupported_version_or_bad_lengths_are_rejected() {
    let key = test_key();
    let blob = seal(b"payload", &key).unwrap();

    let mut bad_version = blob.clone();
    bad_version.version = 2;
    let err = open(&bad_version, &key).unwrap_err();
    assert!(err.to_string().contains("version"), "unexpected: {err}");

    let mut bad_nonce = blob.clone();
    bad_nonce.nonce.clear();
    assert!(open(&bad_nonce, &key).is_err());

    let mut bad_tag = blob.clone();
    bad_tag.tag.clear();
    assert!(open(&bad_tag, &key).is_err());

    let mut bad_wrapped = blob;
    bad_wrapped.wrapped_key.clear();
    assert!(open(&bad_wrapped, &key).is_err());
}

// ── 密文不含明文 ────────────────────────────────────────────────────────

#[test]
fn ciphertext_and_record_do_not_contain_plaintext() {
    let key = test_key();
    let marker = "TOPSECRET-MARKER-7f3a9c: the quick brown fox jumps over the lazy dog; 海马体秘密";
    let plaintext = marker.as_bytes();
    let blob = seal(plaintext, &key).unwrap();
    assert_ne!(blob.ciphertext, plaintext);
    assert!(
        !blob.ciphertext.windows(plaintext.len()).any(|w| w == plaintext),
        "ciphertext must not contain the plaintext"
    );
    // 短 ASCII 子串也不出现在密文中（流加密，概率可忽略）。
    assert!(!blob.ciphertext.windows(b"TOPSECRET".len()).any(|w| w == b"TOPSECRET"));
    // 落盘信封 JSON 与 hex 字段同样不含明文。
    let record = seal_record(plaintext, &key).unwrap();
    let json = String::from_utf8(record.clone()).unwrap();
    assert!(!json.contains("TOPSECRET"));
    assert!(!json.contains(marker));
    assert!(json.starts_with("{\"enc\":\"sha256-ctr-hmac-v1\",\"blob\":{"));
    assert!(!hex(&blob.ciphertext).contains("544f50534543524554")); // hex("TOPSECRET")
    // 密文长度 = 明文长度（CTR，无填充）。
    assert_eq!(blob.ciphertext.len(), plaintext.len());
}

// ── SealedRecord 信封 ───────────────────────────────────────────────────

#[test]
fn sealed_record_json_roundtrip_and_accessors() {
    let key = test_key();
    let plaintext = b"record envelope payload";
    let blob = seal(plaintext, &key).unwrap();
    let record = SealedRecord::from_blob(blob.clone());
    assert_eq!(record.enc, ENC_ID);
    assert_eq!(record.blob(), &blob);

    let value = record.to_json_value();
    assert_eq!(value["enc"], json!("sha256-ctr-hmac-v1"));
    assert_eq!(value["blob"]["version"], json!(1));
    assert_eq!(value["blob"]["nonce"], json!(hex(&blob.nonce)));
    assert_eq!(value["blob"]["wrapped_key"], json!(hex(&blob.wrapped_key)));
    assert_eq!(value["blob"]["ciphertext"], json!(hex(&blob.ciphertext)));
    assert_eq!(value["blob"]["tag"], json!(hex(&blob.tag)));

    let from_value = SealedRecord::from_json_value(&value).expect("from_json_value");
    assert_eq!(from_value, record);
    assert_eq!(from_value.open(&key).unwrap(), plaintext);

    let json_str = record.to_json_string().unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&json_str).unwrap(), value);
    assert!(json_str.starts_with("{\"enc\":\"sha256-ctr-hmac-v1\",\"blob\":{\"version\":1,\"nonce\":"));
    let from_str = SealedRecord::from_json_str(&json_str).unwrap();
    assert_eq!(from_str, record);
    assert_eq!(from_str.open(&key).unwrap(), plaintext);

    // 直接 serde 反序列化也可用。
    let via_serde: SealedRecord = serde_json::from_str(&json_str).unwrap();
    assert_eq!(via_serde, record);

    // 通过落盘字节主入口（每次 seal 随机化，故重新密封后只比较可往返性/形态）。
    let bytes = seal_record(plaintext, &key).unwrap();
    assert!(is_sealed(&bytes));
    assert!(crypto::is_sealed_record(&bytes));
    let parsed = crypto::parse_sealed_record(&bytes).expect("parse_sealed_record");
    assert_eq!(parsed.enc, ENC_ID);
    assert_eq!(parsed.blob().ciphertext.len(), plaintext.len());
    assert_eq!(bytes, parsed.to_json_string().unwrap().into_bytes());
    assert_eq!(open_record(&bytes, &key).unwrap(), plaintext);
    assert_eq!(
        crypto::open_record_json(&parsed.to_json_string().unwrap(), &key).unwrap(),
        plaintext
    );
}

#[test]
fn sealed_record_rejects_other_schemes() {
    let key = test_key();
    let record = SealedRecord::from_blob(seal(b"payload", &key).unwrap());
    let mut value = record.to_json_value();
    value["enc"] = json!("aes-gcm-v9");
    let err = SealedRecord::from_json_value(&value).unwrap_err();
    assert!(
        err.to_string().contains("unsupported sealed record scheme"),
        "unexpected: {err}"
    );
    let err = SealedRecord::from_json_str(&value.to_string()).unwrap_err();
    assert!(
        err.to_string().contains("unsupported sealed record scheme"),
        "unexpected: {err}"
    );
    // open_record 对未知 enc 报错，而不是当明文透传。
    let err = open_record(value.to_string().as_bytes(), &key).unwrap_err();
    assert!(
        err.to_string().contains("unsupported sealed record scheme"),
        "unexpected: {err}"
    );
    // is_sealed 仅认 ENC_ID。
    assert!(!is_sealed(value.to_string().as_bytes()));
    assert!(crypto::parse_sealed_record(value.to_string().as_bytes()).is_none());
}

#[test]
fn is_sealed_and_open_record_pass_through_plaintext_bytes() {
    let key = test_key();
    // 明文 v2 JSON 记录不是 sealed；open_record 原样返回。
    let plaintext_json = br#"{"schema":2,"id":"01J","kind":"event","content":{"text":"hi"}}"#;
    assert!(!is_sealed(plaintext_json));
    assert!(!crypto::is_sealed_record(plaintext_json));
    assert!(crypto::parse_sealed_record(plaintext_json).is_none());
    assert_eq!(open_record(plaintext_json, &key).unwrap(), plaintext_json.to_vec());

    // 非 JSON 字节（例如 v1 bincode 旧记录）同样原样返回。
    let raw = [0u8, 1, 2, 255, 254, 10, 13];
    assert!(!is_sealed(&raw));
    assert_eq!(open_record(&raw, &key).unwrap(), raw.to_vec());

    // 空字节。
    assert!(!is_sealed(b""));
    assert_eq!(open_record(b"", &key).unwrap(), Vec::<u8>::new());

    // 带空格/换行的信封仍被识别为 sealed。
    let sealed_bytes = seal_record(b"payload", &key).unwrap();
    let pretty = format!("  \n{}", String::from_utf8(sealed_bytes.clone()).unwrap());
    assert!(is_sealed(pretty.as_bytes()));
    assert_eq!(open_record(pretty.as_bytes(), &key).unwrap(), b"payload");

    // 截断到不再是合法 JSON：is_sealed=false，open_record 按非信封字节原样透传
    // （Store 下游 JSON 解析会失败并计入 skipped，不会把损坏信封当有效记录）。
    let truncated = &sealed_bytes[..sealed_bytes.len() - 10];
    assert!(!is_sealed(truncated));
    assert_eq!(open_record(truncated, &key).unwrap(), truncated.to_vec());
}

#[test]
fn open_record_detects_tampered_envelope_and_wrong_key() {
    let key = test_key();
    let bytes = seal_record(b"envelope payload", &key).unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    // 篡改密文 hex 的一个字符。
    let mut ct = value["blob"]["ciphertext"].as_str().unwrap().to_string();
    let mut chars: Vec<char> = ct.chars().collect();
    chars[2] = if chars[2] == '0' { '1' } else { '0' };
    ct = chars.into_iter().collect();
    value["blob"]["ciphertext"] = json!(ct);
    let tampered = serde_json::to_vec(&value).unwrap();
    assert!(is_sealed(&tampered));
    let err = open_record(&tampered, &key).unwrap_err();
    assert!(err.to_string().contains("authentication failed"), "unexpected: {err}");

    let err = open_record(&bytes, &master_key_from_passphrase("wrong")).unwrap_err();
    assert!(err.to_string().contains("authentication failed"), "unexpected: {err}");

    // 非法 hex / 非法 blob JSON → 报错，不 panic。
    let mut bad_hex = value.clone();
    bad_hex["blob"]["tag"] = json!("zz");
    assert!(open_record(serde_json::to_vec(&bad_hex).unwrap().as_slice(), &key).is_err());
    let mut bad_shape = value;
    bad_shape["blob"] = json!("nope");
    assert!(open_record(serde_json::to_vec(&bad_shape).unwrap().as_slice(), &key).is_err());

    // 截断 hex（奇数长度）。
    let mut odd = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
    odd["blob"]["nonce"] = json!("abc");
    assert!(open_record(serde_json::to_vec(&odd).unwrap().as_slice(), &key).is_err());
}

// ── master key 派生 / 环境变量 ──────────────────────────────────────────

#[test]
fn master_key_from_passphrase_is_sha256_of_utf8() {
    assert_eq!(
        hex(&master_key_from_passphrase("taodb-v2-test-master-key")),
        VECTOR_MASTER_HEX
    );
    // sha256("abc") 已知向量。
    assert_eq!(
        hex(&master_key_from_passphrase("abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    // 空串也可派生（SHA256("")），但 Store 层把空 TAODB_MASTER_KEY 视为未启用。
    assert_eq!(
        hex(&master_key_from_passphrase("")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    // 确定性 + 对 UTF-8 字节敏感。
    assert_eq!(
        master_key_from_passphrase("海马体"),
        master_key_from_passphrase("海马体")
    );
    assert_ne!(master_key_from_passphrase("a"), master_key_from_passphrase("A"));
}

#[test]
fn master_key_from_env_reads_non_empty_variable_only() {
    // 该测试是 tests/crypto.rs 中唯一读写 TAODB_MASTER_KEY 的测试；保存并恢复原值。
    let original = std::env::var_os(MASTER_KEY_ENV);
    // SAFETY: 单线程内串行修改环境变量；同测试二进制内没有其他测试读取该变量。
    unsafe { std::env::remove_var(MASTER_KEY_ENV) };
    assert_eq!(master_key_from_env(), None);

    unsafe { std::env::set_var(MASTER_KEY_ENV, "") };
    assert_eq!(master_key_from_env(), None, "empty value disables encryption");

    unsafe { std::env::set_var(MASTER_KEY_ENV, "taodb-v2-test-master-key") };
    assert_eq!(master_key_from_env(), Some(test_key()));
    assert_eq!(
        master_key_from_env().unwrap(),
        master_key_from_passphrase("taodb-v2-test-master-key")
    );

    // 值不做 trim：含空格的值按原字节哈希。
    unsafe { std::env::set_var(MASTER_KEY_ENV, "  spaced secret  ") };
    assert_eq!(
        master_key_from_env(),
        Some(master_key_from_passphrase("  spaced secret  "))
    );
    assert_ne!(master_key_from_env(), Some(master_key_from_passphrase("spaced secret")));

    // 恢复环境。
    match &original {
        Some(v) => unsafe { std::env::set_var(MASTER_KEY_ENV, v) },
        None => unsafe { std::env::remove_var(MASTER_KEY_ENV) },
    }
    let restored = master_key_from_env();
    match &original {
        Some(v) if !v.is_empty() => {
            if let Some(s) = v.to_str() {
                assert_eq!(restored, Some(master_key_from_passphrase(s)));
            }
        }
        _ => assert_eq!(restored, None),
    }
}

#[test]
fn constants_match_contract() {
    assert_eq!(ENC_ID, "sha256-ctr-hmac-v1");
    assert_eq!(KEY_LEN, 32);
    assert_eq!(NONCE_LEN, 16);
    assert_eq!(SEALED_VERSION, 1);
    assert_eq!(MASTER_KEY_ENV, "TAODB_MASTER_KEY");
}
