//! Offline license contract tests (v2.1.0 open-core).
//!
//! Covers: Python-cross-validated fixed vectors (byte-for-byte canonical JSON + HMAC),
//! roundtrip/defaults/limits, tamper/wrong-secret/expired/unknown-plan/bad-version
//! rejection, discovery order + empty/missing robustness, status/HTTP JSON shapes,
//! seats/teams gate helpers, and `activate_license` 0600 persistence.
//!
//! Tests sign with a local helper using the configured secret (`signing_secret()`) so
//! they never mutate process env and remain safe under parallel test execution.

use serde_json::{Value, json};
use std::path::Path;
use taodb::crypto::hmac_sha256;
use taodb::license::{
    self, DEV_LICENSE_SECRET, Features, LicenseGateError, LicenseStatus, LimitKind, Limits, Payload, Plan,
    TEAM_DEFAULT_SEATS, TEAM_DEFAULT_TEAMS,
};
use tempdir::TempDir;

// Fixed vectors generated with scripts/license_gen.py (dev default secret):
//   python3 scripts/license_gen.py --plan team --sub "Acme Corp" --issued-at 1700000000 --expires never
//   python3 scripts/license_gen.py --plan team --sub "Limited Co" --seats 2 --teams 1 --issued-at 1700000000 --expires 2030-01-01
//   python3 scripts/license_gen.py --plan enterprise --sub "BigCo" --issued-at 1700000000 --expires never
//   python3 scripts/license_gen.py --plan enterprise --sub "CappedCo" --seats 5 --teams 3 --issued-at 1700000000 --expires 2030-01-01
const FIXED_TEAM_KEY: &str = "TAODB1.7b2276223a312c22706c616e223a227465616d222c22737562223a2241636d6520436f7270222c227365617473223a32352c227465616d73223a31302c226973737565645f6174223a313730303030303030302c22657870697265735f6174223a6e756c6c7d.46682dfb5ecd69aec1a860ddd6655e68d5d2cc3f9049803928e877dadba97981";
const FIXED_TEAM_LIMITED_KEY: &str = "TAODB1.7b2276223a312c22706c616e223a227465616d222c22737562223a224c696d6974656420436f222c227365617473223a322c227465616d73223a312c226973737565645f6174223a313730303030303030302c22657870697265735f6174223a313839333534323339397d.0bc7ee0f422afae075b3962a7c1c1b242e49ed9cd9404f330130f550e68df612";
const FIXED_ENTERPRISE_KEY: &str = "TAODB1.7b2276223a312c22706c616e223a22656e7465727072697365222c22737562223a22426967436f222c226973737565645f6174223a313730303030303030302c22657870697265735f6174223a6e756c6c7d.5c9e1fa2156ee573872cc71b651717fcd73e43d78f087dd2df2e350cfbf8886d";
const FIXED_ENTERPRISE_CAPPED_KEY: &str = "TAODB1.7b2276223a312c22706c616e223a22656e7465727072697365222c22737562223a22436170706564436f222c227365617473223a352c227465616d73223a332c226973737565645f6174223a313730303030303030302c22657870697265735f6174223a313839333534323339397d.397cd4ca2fff973cb0e629e67349f938b83370cf9c0d9a09fbcf6d17876c97d0";
const FIXED_ISSUED_AT: i64 = 1_700_000_000;
/// `2030-01-01 23:59:59 UTC` (end of the given UTC day).
const FIXED_LIMITED_EXPIRES: i64 = 1_893_542_399;

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Test-only signer mirroring scripts/license_gen.py (uses public primitives).
fn sign_with_secret(payload: &Payload, secret: &str) -> String {
    let payload_hex = hex_encode(payload.canonical_json().as_bytes());
    let signed = format!("{}.{payload_hex}", license::KEY_PREFIX);
    let signature = hmac_sha256(secret.as_bytes(), signed.as_bytes());
    format!("{signed}.{}", hex_encode(&signature))
}

fn sign_configured(payload: &Payload) -> String {
    sign_with_secret(payload, &license::signing_secret())
}

/// Sign arbitrary payload bytes (may be invalid JSON / wrong version / unknown plan).
fn raw_key(payload_json: &str, secret: &str) -> String {
    let payload_hex = hex_encode(payload_json.as_bytes());
    let signed = format!("{}.{payload_hex}", license::KEY_PREFIX);
    let signature = hmac_sha256(secret.as_bytes(), signed.as_bytes());
    format!("{signed}.{}", hex_encode(&signature))
}

fn raw_key_configured(payload_json: &str) -> String {
    raw_key(payload_json, &license::signing_secret())
}

fn write_key(dir: &Path, key: &str) {
    std::fs::write(dir.join("license.key"), format!("{key}\n")).unwrap();
}

fn assert_all_features(status: &LicenseStatus) {
    assert_eq!(status.features(), Features::all());
}

fn assert_no_features(status: &LicenseStatus) {
    assert_eq!(status.features(), Features::none());
}

// ── 1. Fixed Python-cross-validated vectors ──────────────────

#[test]
fn fixed_python_vectors_pin_canonical_json_and_hmac() {
    // team with omitted seats/teams: defaults 25/10 are part of the signed canonical JSON.
    let team = Payload::team("Acme Corp", None, None, FIXED_ISSUED_AT, None);
    assert_eq!(
        team.canonical_json(),
        "{\"v\":1,\"plan\":\"team\",\"sub\":\"Acme Corp\",\"seats\":25,\"teams\":10,\"issued_at\":1700000000,\"expires_at\":null}"
    );
    assert_eq!(sign_with_secret(&team, DEV_LICENSE_SECRET), FIXED_TEAM_KEY);
    assert_eq!(
        hex_encode(team.canonical_json().as_bytes()),
        FIXED_TEAM_KEY.split('.').nth(1).unwrap(),
        "payload hex must match Python output byte-for-byte"
    );
    let parts: Vec<&str> = FIXED_TEAM_KEY.split('.').collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0], "TAODB1");
    assert_eq!(parts[1], parts[1].to_lowercase(), "payload hex must be lowercase");
    assert_eq!(parts[2], parts[2].to_lowercase(), "signature hex must be lowercase");
    assert_eq!(parts[2].len(), 64, "HMAC-SHA256 hex length");

    // Verify with explicit secret + explicit time (independent of build/runtime env).
    let verified = license::verify_key_with_secret_at(FIXED_TEAM_KEY, DEV_LICENSE_SECRET, FIXED_ISSUED_AT).unwrap();
    assert_eq!(verified, team.normalized());
    assert_eq!(verified.plan, Plan::Team);
    assert_eq!(verified.sub, "Acme Corp");
    assert_eq!(verified.seats, Some(TEAM_DEFAULT_SEATS));
    assert_eq!(verified.teams, Some(TEAM_DEFAULT_TEAMS));
    assert_eq!(verified.issued_at, FIXED_ISSUED_AT);
    assert_eq!(verified.expires_at, None);

    // Limited + dated team vector (expires 2030-01-01 23:59:59 UTC).
    let limited = Payload::team(
        "Limited Co",
        Some(2),
        Some(1),
        FIXED_ISSUED_AT,
        Some(FIXED_LIMITED_EXPIRES),
    );
    assert_eq!(sign_with_secret(&limited, DEV_LICENSE_SECRET), FIXED_TEAM_LIMITED_KEY);
    let verified =
        license::verify_key_with_secret_at(FIXED_TEAM_LIMITED_KEY, DEV_LICENSE_SECRET, FIXED_LIMITED_EXPIRES - 1)
            .unwrap();
    assert_eq!((verified.seats, verified.teams), (Some(2), Some(1)));
    assert_eq!(verified.expires_at, Some(FIXED_LIMITED_EXPIRES));
    // expires_at <= now is expired, including the exact boundary.
    for now in [FIXED_LIMITED_EXPIRES, FIXED_LIMITED_EXPIRES + 1] {
        let err = license::verify_key_with_secret_at(FIXED_TEAM_LIMITED_KEY, DEV_LICENSE_SECRET, now).unwrap_err();
        assert!(err.contains("expired"), "now={now}: {err}");
    }

    // enterprise without seats/teams: omitted from canonical JSON, unlimited on verify.
    let enterprise = Payload::enterprise("BigCo", None, None, FIXED_ISSUED_AT, None);
    assert_eq!(
        enterprise.canonical_json(),
        "{\"v\":1,\"plan\":\"enterprise\",\"sub\":\"BigCo\",\"issued_at\":1700000000,\"expires_at\":null}"
    );
    assert_eq!(sign_with_secret(&enterprise, DEV_LICENSE_SECRET), FIXED_ENTERPRISE_KEY);
    let verified =
        license::verify_key_with_secret_at(FIXED_ENTERPRISE_KEY, DEV_LICENSE_SECRET, FIXED_ISSUED_AT).unwrap();
    assert_eq!(verified.plan, Plan::Enterprise);
    assert_eq!(verified.seats, None);
    assert_eq!(verified.teams, None);

    // enterprise with explicit caps keeps them.
    let capped = Payload::enterprise(
        "CappedCo",
        Some(5),
        Some(3),
        FIXED_ISSUED_AT,
        Some(FIXED_LIMITED_EXPIRES),
    );
    assert_eq!(
        sign_with_secret(&capped, DEV_LICENSE_SECRET),
        FIXED_ENTERPRISE_CAPPED_KEY
    );
    let verified =
        license::verify_key_with_secret_at(FIXED_ENTERPRISE_CAPPED_KEY, DEV_LICENSE_SECRET, FIXED_ISSUED_AT).unwrap();
    assert_eq!((verified.seats, verified.teams), (Some(5), Some(3)));
}

/// `sign_for_test` (debug/test-only helper) must produce the same bytes as Python for the dev secret.
#[cfg(debug_assertions)]
#[test]
fn sign_for_test_helper_matches_python_vector() {
    let payload = Payload::team("Acme Corp", None, None, FIXED_ISSUED_AT, None);
    let signed = license::sign_for_test(&payload);
    if license::signing_secret() == DEV_LICENSE_SECRET {
        assert_eq!(signed, FIXED_TEAM_KEY);
    }
    assert_eq!(
        license::verify_key_with_secret(&signed, &license::signing_secret())
            .unwrap()
            .sub,
        "Acme Corp"
    );
}

/// With the dev secret active, reading the pinned Python vector from `<data>/license.key` works.
#[test]
fn fixed_vector_loads_from_data_root_when_dev_secret_active() {
    if license::signing_secret() != DEV_LICENSE_SECRET {
        return;
    }
    let dir = TempDir::new("taodb-license-fixed").unwrap();
    write_key(dir.path(), FIXED_TEAM_KEY);
    let status = license::load_license_at(dir.path(), FIXED_ISSUED_AT);
    assert_eq!(status.plan, Plan::Team);
    assert!(status.valid);
    assert_eq!(status.subject.as_deref(), Some("Acme Corp"));
    assert_eq!((status.seats, status.teams), (Some(25), Some(10)));
    assert_eq!(status.expires_at, None);
    assert!(status.reason.is_none());
}

// ── 2. Roundtrip / defaults / limits ─────────────────────────

#[test]
fn key_roundtrip_team_defaults_limits_and_enterprise() {
    let team = Payload::team("Roundtrip Co", None, None, FIXED_ISSUED_AT, None);
    let key = sign_configured(&team);
    assert_eq!(key.split('.').count(), 3);
    assert!(key.starts_with("TAODB1."));
    let verified = license::verify_key(&key).unwrap();
    assert_eq!(verified, team.normalized());
    assert_eq!(verified.plan, Plan::Team);
    assert_eq!(verified.seats, Some(25));
    assert_eq!(verified.teams, Some(10));

    let limited = Payload::team("Small Team", Some(3), Some(2), FIXED_ISSUED_AT, None);
    let verified = license::verify_key(&sign_configured(&limited)).unwrap();
    assert_eq!((verified.seats, verified.teams), (Some(3), Some(2)));
    assert_eq!(verified.sub, "Small Team");

    // Explicit payload JSON that omits seats/teams for team also gets defaults.
    let omitted = raw_key_configured(
        "{\"v\":1,\"plan\":\"team\",\"sub\":\"Omitted Co\",\"issued_at\":1700000000,\"expires_at\":null}",
    );
    let verified = license::verify_key(&omitted).unwrap();
    assert_eq!((verified.seats, verified.teams), (Some(25), Some(10)));
    assert_eq!(verified.sub, "Omitted Co");

    let enterprise = Payload::enterprise("Enterprise Co", None, None, FIXED_ISSUED_AT, None);
    let verified = license::verify_key(&sign_configured(&enterprise)).unwrap();
    assert_eq!(verified.plan, Plan::Enterprise);
    assert_eq!((verified.seats, verified.teams), (None, None));

    // Optional expiry/perpetual: expires_at null and omitted both mean perpetual.
    let perpetual = raw_key_configured(
        "{\"v\":1,\"plan\":\"team\",\"sub\":\"Perpetual Co\",\"seats\":2,\"teams\":1,\"issued_at\":1700000000}",
    );
    assert_eq!(license::verify_key(&perpetual).unwrap().expires_at, None);
    let unicode = Payload::team("上海创作工作室 \"A\"", Some(2), Some(1), FIXED_ISSUED_AT, None);
    let verified = license::verify_key(&sign_configured(&unicode)).unwrap();
    assert_eq!(verified.sub, "上海创作工作室 \"A\"");
    assert_eq!(verified, unicode.normalized());
}

// ── 3. Tamper / malformed / wrong secret ─────────────────────

#[test]
fn tampered_payload_signature_and_malformed_keys_are_rejected() {
    let key = sign_configured(&Payload::team("Tamper Co", Some(3), Some(2), FIXED_ISSUED_AT, None));
    let parts: Vec<&str> = key.split('.').collect();
    assert_eq!(parts.len(), 3);

    // Tamper one signature character: signature is checked over the transmitted prefix+payload hex.
    let flipped = if parts[2].starts_with("0") { "1" } else { "0" };
    let bad_sig = format!("{}.{}.{}{}", parts[0], parts[1], flipped, &parts[2][1..]);
    let err = license::verify_key(&bad_sig).unwrap_err();
    assert!(err.contains("invalid license signature"), "{err}");

    // Tamper payload without re-signing: rejected as invalid signature.
    let flipped_payload = if parts[1].starts_with("7") { "6" } else { "7" };
    let bad_payload = format!("{}.{}{}.{}", parts[0], flipped_payload, &parts[1][1..], parts[2]);
    let err = license::verify_key(&bad_payload).unwrap_err();
    assert!(err.contains("invalid license signature"), "{err}");

    // Whitespace around a valid key is tolerated (key files often end with a newline).
    let padded = format!("  {key}\n");
    assert_eq!(license::verify_key(&padded).unwrap().sub, "Tamper Co");

    // Malformed shapes never panic and never verify.
    let malformed_cases = [
        String::new(),
        "   ".to_string(),
        "not-a-key".to_string(),
        "TAODB1.abc".to_string(),
        "TAODB1..".to_string(),
        "TAODB1.zz.zz".to_string(),
        "TAODB1.abc.def".to_string(),
        "TAODB2.abc.def".to_string(),
        format!("{key}.extra"),
        format!("{}.{}.{}", parts[0], parts[1], "00"),
        format!("{}.{}.{}", parts[0], parts[1], "zz".repeat(32)),
        format!("{}.{}.{}", parts[0], &parts[1][..parts[1].len() - 1], parts[2]),
    ];
    for bad in &malformed_cases {
        let err = license::verify_key(bad).unwrap_err();
        assert!(!err.is_empty(), "malformed case {bad:?} must produce an error message");
    }
    // Specific shape errors.
    assert!(license::verify_key("not-a-key").unwrap_err().contains("format"));
    assert!(license::verify_key("TAODB2.abc.def").unwrap_err().contains("prefix"));
    assert!(license::verify_key("TAODB1.zz.zz").unwrap_err().contains("hex"));
    assert!(
        license::verify_key(&format!("{}.{}.{}", parts[0], parts[1], "00"))
            .unwrap_err()
            .contains("signature length")
    );
}

#[test]
fn wrong_secret_is_rejected() {
    let payload = Payload::team("Wrong Secret Co", None, None, FIXED_ISSUED_AT, None);
    let key = sign_with_secret(&payload, "another-secret");
    let err = license::verify_key_with_secret(&key, DEV_LICENSE_SECRET).unwrap_err();
    assert!(err.contains("invalid license signature"), "{err}");
    let ok = license::verify_key_with_secret(&key, "another-secret").unwrap();
    assert_eq!(ok.sub, "Wrong Secret Co");
    if license::signing_secret() != "another-secret" {
        assert!(license::verify_key(&key).is_err());
    }
}

// ── 4. Version / plan / payload validation ───────────────────

#[test]
fn unknown_plan_bad_version_and_malformed_payload_are_rejected() {
    let cases: [(&str, &str); 7] = [
        (
            "{\"v\":1,\"plan\":\"gold\",\"sub\":\"X\",\"issued_at\":1700000000,\"expires_at\":null}",
            "unknown license plan",
        ),
        (
            "{\"v\":1,\"plan\":\"community\",\"sub\":\"X\",\"issued_at\":1700000000,\"expires_at\":null}",
            "not a paid plan",
        ),
        (
            "{\"v\":2,\"plan\":\"team\",\"sub\":\"X\",\"issued_at\":1700000000,\"expires_at\":null}",
            "unsupported license version",
        ),
        (
            "{\"v\":1,\"plan\":\"team\",\"sub\":\"   \",\"issued_at\":1700000000,\"expires_at\":null}",
            "subject",
        ),
        (
            "{\"v\":1,\"plan\":\"team\",\"sub\":\"X\",\"expires_at\":null}",
            "invalid license payload JSON",
        ),
        (
            "{\"v\":1,\"plan\":\"team\",\"sub\":\"X\",\"issued_at\":1700000000,\"expires_at\":null,\"extra\":1}",
            "invalid license payload JSON",
        ),
        (
            "{\"v\":1,\"plan\":\"team\",\"sub\":\"X\",\"seats\":-1,\"issued_at\":1700000000,\"expires_at\":null}",
            "invalid license payload JSON",
        ),
    ];
    for (payload_json, expected) in cases {
        let key = raw_key_configured(payload_json);
        let err = license::verify_key(&key).unwrap_err();
        assert!(err.contains(expected), "payload {payload_json}: {err}");
    }
    let not_json = raw_key_configured("not json at all");
    assert!(
        license::verify_key(&not_json)
            .unwrap_err()
            .contains("invalid license payload JSON")
    );
    // Empty payload bytes can only be signed by hand; verify must reject without panicking.
    let empty_payload = format!("TAODB1..{}", "00".repeat(32));
    assert!(license::verify_key(&empty_payload).is_err());
}

// ── 5. Expiry + community fallback ───────────────────────────

#[test]
fn expired_license_falls_back_to_community_with_reason() {
    let expired = Payload::team("Expired Co", Some(2), Some(1), 1, Some(1));
    let expired_key = sign_configured(&expired);
    let err = license::verify_key(&expired_key).unwrap_err();
    assert!(err.contains("expired"), "{err}");
    assert!(
        license::verify_key_at(&expired_key, 1).is_err(),
        "expires_at == now is expired"
    );
    assert!(license::verify_key_at(&expired_key, 2).is_err());

    let dir = TempDir::new("taodb-license-expired").unwrap();
    write_key(dir.path(), &expired_key);
    let status = license::load_license_at(dir.path(), 2);
    assert_eq!(status.plan, Plan::Community);
    assert!(!status.valid);
    assert_eq!(status.subject, None);
    assert_eq!(status.expires_at, None);
    assert_eq!((status.seats, status.teams), (Some(0), Some(0)));
    assert_eq!(status.reason.as_deref(), Some("expired"));
    assert_eq!(
        status.limits(),
        Limits {
            seats: Some(0),
            teams: Some(0)
        }
    );
    assert_no_features(&status);
    assert_eq!(license::require_team(&status), Err(LicenseGateError::LicenseRequired));

    // Perpetual (expires_at null) never expires.
    let perpetual = sign_configured(&Payload::team("Forever Co", None, None, FIXED_ISSUED_AT, None));
    assert!(license::verify_key_at(&perpetual, i64::MAX / 2).is_ok());
}

// ── 6. Discovery order + empty/missing robustness ────────────

#[test]
fn discovery_order_and_robustness_without_env_mutation() {
    let root = TempDir::new("taodb-license-discovery").unwrap();
    let env_file = root.path().join("env-license.key");
    let now = FIXED_ISSUED_AT + 1;
    let data_key = sign_configured(&Payload::team("Data Root Co", Some(3), Some(2), FIXED_ISSUED_AT, None));
    let file_key = sign_configured(&Payload::team("Env File Co", Some(4), Some(3), FIXED_ISSUED_AT, None));
    let inline_key = sign_configured(&Payload::enterprise("Inline Co", None, None, FIXED_ISSUED_AT, None));
    write_key(root.path(), &data_key);
    std::fs::write(&env_file, format!("{file_key}\n")).unwrap();
    let env_file_str = env_file.to_str().unwrap();

    // 3) <data-root>/license.key
    let status = license::resolve_license(None, None, root.path(), now);
    assert_eq!(status.plan, Plan::Team);
    assert!(status.valid);
    assert_eq!(status.subject.as_deref(), Some("Data Root Co"));
    assert_eq!((status.seats, status.teams), (Some(3), Some(2)));
    assert_all_features(&status);

    // 1) TAODB_LICENSE inline wins over file env and data root.
    let status = license::resolve_license(Some(&inline_key), Some(env_file_str), root.path(), now);
    assert_eq!(status.plan, Plan::Enterprise);
    assert_eq!(status.subject.as_deref(), Some("Inline Co"));
    assert_eq!((status.seats, status.teams), (None, None));
    assert_all_features(&status);

    // 2) TAODB_LICENSE_FILE wins over data root.
    let status = license::resolve_license(None, Some(env_file_str), root.path(), now);
    assert_eq!(status.plan, Plan::Team);
    assert_eq!(status.subject.as_deref(), Some("Env File Co"));
    assert_eq!((status.seats, status.teams), (Some(4), Some(3)));

    // Empty/whitespace inline & file env are treated as unset -> data root.
    let status = license::resolve_license(Some("   "), Some("  "), root.path(), now);
    assert_eq!(status.subject.as_deref(), Some("Data Root Co"));

    // Missing TAODB_LICENSE_FILE is treated as not provided -> data root.
    let missing = root.path().join("does-not-exist.key");
    let missing_str = missing.to_str().unwrap();
    let status = license::resolve_license(None, Some(missing_str), root.path(), now);
    assert_eq!(status.subject.as_deref(), Some("Data Root Co"));

    // Missing file env + no data-root key -> legitimate community (valid=true, no reason).
    let empty = TempDir::new("taodb-license-empty").unwrap();
    let status = license::resolve_license(None, Some(missing_str), empty.path(), now);
    assert_eq!(status, LicenseStatus::community());
    assert!(status.valid);
    assert!(status.reason.is_none());
    assert_eq!((status.seats, status.teams), (Some(0), Some(0)));
    assert_no_features(&status);

    // First provided source is authoritative: invalid inline does NOT fall through.
    let status = license::resolve_license(Some("TAODB1.bad.bad"), None, root.path(), now);
    assert_eq!(status.plan, Plan::Community);
    assert!(!status.valid);
    assert_eq!(status.reason.as_deref(), Some("malformed_key"));
    assert_no_features(&status);

    // Expired inline is authoritative with reason=expired.
    let expired = sign_configured(&Payload::team("Old Co", Some(2), Some(1), 1, Some(1)));
    let status = license::resolve_license(Some(&expired), None, root.path(), now);
    assert_eq!(status.plan, Plan::Community);
    assert!(!status.valid);
    assert_eq!(status.reason.as_deref(), Some("expired"));

    // A provided file that exists but is unreadable (a directory) -> invalid + reason.
    let dir_as_file = root.path().join("license-dir");
    std::fs::create_dir_all(&dir_as_file).unwrap();
    let status = license::resolve_license(None, Some(dir_as_file.to_str().unwrap()), root.path(), now);
    assert_eq!(status.plan, Plan::Community);
    assert!(!status.valid);
    assert_eq!(status.reason.as_deref(), Some("unreadable_license_file"));

    // <data-root>/license.key that is a directory -> unreadable, not panic/500.
    let bad_root = TempDir::new("taodb-license-bad-root").unwrap();
    std::fs::create_dir_all(bad_root.path().join("license.key")).unwrap();
    let status = license::resolve_license(None, None, bad_root.path(), now);
    assert_eq!(status.plan, Plan::Community);
    assert!(!status.valid);
    assert_eq!(status.reason.as_deref(), Some("unreadable_license_file"));

    // data-root key signed by the configured secret loads via load_license_at.
    let status = license::load_license_at(root.path(), now);
    assert_eq!(status.subject.as_deref(), Some("Data Root Co"));
}

// ── 7. status_json / http_status_json shapes ─────────────────

#[test]
fn status_json_shapes_for_community_team_enterprise_and_invalid() {
    // Community (no key).
    let community = LicenseStatus::community();
    let v = license::status_json(&community);
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], true);
    assert_eq!(v["subject"], Value::Null);
    assert_eq!(v["seats"], 0);
    assert_eq!(v["teams"], 0);
    assert_eq!(v["expires_at"], Value::Null);
    assert_eq!(v["limits"], json!({"seats": 0, "teams": 0}));
    assert_eq!(
        v["features"],
        json!({"team": false, "sharing": false, "tenant_audit": false})
    );
    assert!(
        v.get("reason").is_none(),
        "no reason for a legitimate community edition"
    );
    let h = license::http_status_json(&community);
    assert_eq!(h["ok"], true);
    assert_eq!(h["plan"], "community");
    assert_eq!(h["valid"], true);
    assert_eq!(h["limits"], json!({"seats": 0, "teams": 0}));
    assert!(h.get("seats").is_none(), "HTTP shape uses nested limits only: {h}");
    assert!(h.get("teams").is_none(), "HTTP shape uses nested limits only: {h}");
    assert!(h.get("reason").is_none());

    // Valid team status from the data root.
    let dir = TempDir::new("taodb-license-status").unwrap();
    let key = sign_configured(&Payload::team(
        "Status Co",
        Some(5),
        Some(2),
        FIXED_ISSUED_AT,
        Some(1_800_000_000),
    ));
    write_key(dir.path(), &key);
    let team = license::load_license_at(dir.path(), FIXED_ISSUED_AT + 1);
    let v = license::status_json(&team);
    assert_eq!(v["plan"], "team");
    assert_eq!(v["valid"], true);
    assert_eq!(v["subject"], "Status Co");
    assert_eq!(v["seats"], 5);
    assert_eq!(v["teams"], 2);
    assert_eq!(v["expires_at"], 1_800_000_000);
    assert_eq!(v["limits"], json!({"seats": 5, "teams": 2}));
    assert_eq!(
        v["features"],
        json!({"team": true, "sharing": true, "tenant_audit": true})
    );
    assert!(v.get("reason").is_none());
    let h = license::http_status_json(&team);
    assert_eq!(h["ok"], true);
    assert_eq!(h["limits"], json!({"seats": 5, "teams": 2}));
    assert_eq!(
        h["features"],
        json!({"team": true, "sharing": true, "tenant_audit": true})
    );
    assert!(h.get("seats").is_none());
    assert!(h.get("teams").is_none());

    // Enterprise unlimited: limits are null (not 0).
    let enterprise = LicenseStatus::from_payload(&Payload::enterprise("Ent Co", None, None, FIXED_ISSUED_AT, None));
    let v = license::status_json(&enterprise);
    assert_eq!(v["plan"], "enterprise");
    assert_eq!(v["valid"], true);
    assert_eq!(v["limits"], json!({"seats": null, "teams": null}));
    assert_eq!(v["seats"], Value::Null);
    assert_eq!(v["teams"], Value::Null);
    assert_all_features(&enterprise);

    // Invalid/expired: community + valid=false + reason, features all false.
    let invalid = LicenseStatus::community_invalid("expired");
    let v = license::status_json(&invalid);
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], false);
    assert_eq!(v["subject"], Value::Null);
    assert_eq!(v["reason"], "expired");
    assert_eq!(v["limits"], json!({"seats": 0, "teams": 0}));
    assert_eq!(
        v["features"],
        json!({"team": false, "sharing": false, "tenant_audit": false})
    );
    let h = license::http_status_json(&invalid);
    assert_eq!(h["ok"], true, "the license endpoint itself still succeeds");
    assert_eq!(h["valid"], false);
    assert_eq!(h["reason"], "expired");
}

// ── 8. seats / teams gate helpers ────────────────────────────

#[test]
fn gate_helpers_enforce_features_teams_and_seats() {
    let community = LicenseStatus::community();
    assert_eq!(
        license::require_team(&community),
        Err(LicenseGateError::LicenseRequired)
    );
    assert_eq!(
        license::check_team_count(&community, 0),
        Err(LicenseGateError::LicenseRequired)
    );
    assert_eq!(
        license::check_seat_count(&community, 0, true),
        Err(LicenseGateError::LicenseRequired)
    );
    let invalid = LicenseStatus::community_invalid("expired");
    assert_eq!(license::require_team(&invalid), Err(LicenseGateError::LicenseRequired));

    // team: seats=2 per team (owner included), teams=1 total.
    let team = LicenseStatus::from_payload(&Payload::team("Limit Co", Some(2), Some(1), 0, None));
    assert_eq!(license::require_team(&team), Ok(()));
    assert_eq!(license::check_team_count(&team, 0), Ok(()));
    let err = license::check_team_count(&team, 1).unwrap_err();
    assert_eq!(
        err,
        LicenseGateError::LimitExceeded {
            kind: LimitKind::Teams,
            max: 1,
            current: 1,
        }
    );
    assert_eq!(err.to_string(), "license_limit_exceeded: kind=teams;max=1;current=1");
    assert_eq!(err.error_text(), "license_limit_exceeded");
    assert_eq!(err.code(), "license_limit_exceeded");
    assert_eq!(license::parse_gate_error_message(&err.to_string()), Some(err));

    assert_eq!(license::check_seat_count(&team, 0, true), Ok(()));
    assert_eq!(license::check_seat_count(&team, 1, true), Ok(()));
    assert_eq!(
        license::check_seat_count(&team, 2, false),
        Ok(()),
        "updating an existing member never consumes a new seat"
    );
    let err = license::check_seat_count(&team, 2, true).unwrap_err();
    assert_eq!(
        err,
        LicenseGateError::LimitExceeded {
            kind: LimitKind::Seats,
            max: 2,
            current: 2,
        }
    );
    assert_eq!(err.to_string(), "license_limit_exceeded: kind=seats;max=2;current=2");
    assert_eq!(license::parse_gate_error_message(&err.to_string()), Some(err));

    // Enterprise without caps is unlimited; explicit caps are honored.
    let enterprise = LicenseStatus::from_payload(&Payload::enterprise("Ent", None, None, 0, None));
    assert_eq!(license::require_team(&enterprise), Ok(()));
    assert_eq!(license::check_team_count(&enterprise, 1_000_000), Ok(()));
    assert_eq!(license::check_seat_count(&enterprise, 1_000_000, true), Ok(()));
    let capped = LicenseStatus::from_payload(&Payload::enterprise("Cap", Some(1), Some(1), 0, None));
    assert!(license::check_team_count(&capped, 1).is_err());
    assert!(license::check_seat_count(&capped, 1, true).is_err());
    assert_eq!(license::check_seat_count(&capped, 1, false), Ok(()));

    // Gate message parsing / rendering.
    let required = LicenseGateError::LicenseRequired;
    assert_eq!(required.error_text(), "team_features_require_license");
    assert_eq!(required.code(), "license_required");
    assert_eq!(
        required.to_string(),
        "license_required: team features require a valid Team or Enterprise license"
    );
    assert_eq!(
        license::parse_gate_error_message("license_required: whatever"),
        Some(LicenseGateError::LicenseRequired)
    );
    assert_eq!(
        license::parse_gate_error_message("license_limit_exceeded: kind=bogus;max=1;current=1"),
        None
    );
    assert_eq!(license::parse_gate_error_message("forbidden: nope"), None);
}

// ── 9. activate_license persistence ──────────────────────────

#[test]
fn activate_license_writes_0600_and_rejects_invalid_keys() {
    let tmp = TempDir::new("taodb-license-activate").unwrap();
    let data = tmp.path().join("nested").join("data");
    let payload = Payload::team("Activate Co", Some(7), Some(3), FIXED_ISSUED_AT, None);
    let key = sign_configured(&payload);
    assert!(!data.exists());

    let saved = license::activate_license(&data, &format!("  {key}\n")).unwrap();
    assert_eq!(saved, payload.normalized());
    let path = license::license_file_path(&data);
    assert!(path.is_file(), "license.key must exist at {:?}", path);
    let raw = std::fs::read_to_string(&path).unwrap();
    assert_eq!(raw.trim(), key);
    assert_eq!(raw, format!("{key}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "license.key mode: {mode:o}");
        let dir_mode = std::fs::metadata(&data).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "created data root mode: {dir_mode:o}");
    }
    let status = license::load_license_at(&data, FIXED_ISSUED_AT + 1);
    assert_eq!(status.plan, Plan::Team);
    assert_eq!(status.subject.as_deref(), Some("Activate Co"));
    assert_eq!((status.seats, status.teams), (Some(7), Some(3)));

    // Invalid key: error, no data dir created, existing key untouched.
    let other = tmp.path().join("other-data");
    assert!(license::activate_license(&other, "TAODB1.bad.bad").is_err());
    assert!(!other.exists(), "invalid activation must not create the data root");
    assert!(!license::license_file_path(&other).exists());
    let before = std::fs::read_to_string(&path).unwrap();
    assert!(license::activate_license(&data, "garbage").is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert_eq!(license::load_license_at(&data, FIXED_ISSUED_AT + 1).plan, Plan::Team);

    // Expired key is rejected at activation too.
    let expired = sign_configured(&Payload::team("Old Co", Some(2), Some(1), 1, Some(1)));
    assert!(license::activate_license(&data, &expired).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

    // Re-activate with enterprise: atomic replacement, no temp files left behind.
    let enterprise_key = sign_configured(&Payload::enterprise("Ent Activate", None, None, FIXED_ISSUED_AT, None));
    license::activate_license(&data, &enterprise_key).unwrap();
    let status = license::load_license_at(&data, FIXED_ISSUED_AT + 1);
    assert_eq!(status.plan, Plan::Enterprise);
    assert_eq!(status.subject.as_deref(), Some("Ent Activate"));
    assert_eq!((status.seats, status.teams), (None, None));
    let leftovers: Vec<String> = std::fs::read_dir(&data)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .filter(|name| name != "license.key")
        .collect();
    assert!(
        leftovers.is_empty(),
        "no temp files expected under data root: {leftovers:?}"
    );
}
