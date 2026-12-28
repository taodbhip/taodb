//! CLI contract tests for `taodb license status|activate|verify` (v2.1.0 open-core).
//!
//! Spawns the real `taodb` binary. `TAODB_LICENSE` / `TAODB_LICENSE_FILE` are cleared
//! per invocation (unless explicitly supplied) so host env cannot leak in; license keys
//! are signed with the configured secret the child binary also resolves.

use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};
use taodb::crypto::hmac_sha256;
use taodb::license::{self, Payload};
use tempdir::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_taodb")
}

fn run_env(args: &[&str], cwd: &Path, envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args)
        .current_dir(cwd)
        .env_remove("TAODB_LICENSE")
        .env_remove("TAODB_LICENSE_FILE");
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.output().expect("spawn taodb")
}

fn run(args: &[&str], cwd: &Path) -> Output {
    run_env(args, cwd, &[])
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn assert_success(output: &Output, what: &str) {
    assert!(
        output.status.success(),
        "{what}: exit={:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        stdout(output),
        stderr(output)
    );
}

fn assert_failure(output: &Output, what: &str) {
    assert!(
        !output.status.success(),
        "{what} unexpectedly succeeded:\nstdout: {}\nstderr: {}",
        stdout(output),
        stderr(output)
    );
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn sign_configured(payload: &Payload) -> String {
    let payload_hex = hex_encode(payload.canonical_json().as_bytes());
    let signed = format!("{}.{payload_hex}", license::KEY_PREFIX);
    let signature = hmac_sha256(license::signing_secret().as_bytes(), signed.as_bytes());
    format!("{signed}.{}", hex_encode(&signature))
}

fn team_key(sub: &str, seats: u32, teams: u32) -> String {
    sign_configured(&Payload::team(sub, Some(seats), Some(teams), 1_700_000_000, None))
}

#[test]
fn license_help_lists_subcommands() {
    let tmp = TempDir::new("taodb-cli-license-help").unwrap();
    let o = run(&["license", "--help"], tmp.path());
    assert_success(&o, "license --help");
    let out = stdout(&o);
    for expected in ["status", "activate", "verify"] {
        assert!(out.contains(expected), "missing {expected} in help: {out}");
    }
}

#[test]
fn status_without_license_reports_community_exit_zero() {
    let tmp = TempDir::new("taodb-cli-license-status").unwrap();
    let data = tmp.path().join("missing-data");
    let data_arg = data.to_str().unwrap();

    let o = run(&["license", "status", "--data", data_arg], tmp.path());
    assert_success(&o, "status without license");
    let out = stdout(&o);
    assert!(out.contains("Plan:       community"), "{out}");
    assert!(out.contains("Valid:      true"), "{out}");
    assert!(out.contains("Subject:    -"), "{out}");
    assert!(out.contains("Seats:      0"), "{out}");
    assert!(out.contains("Teams:      0"), "{out}");
    assert!(out.contains("Expires:    never"), "{out}");
    assert!(
        out.contains("Features:   team=false sharing=false tenant_audit=false"),
        "{out}"
    );
    assert!(!out.contains("Reason:"), "no reason for legitimate community: {out}");
    assert!(!data.exists(), "status must not create the data root");

    let o = run(&["license", "status", "--data", data_arg, "--json"], tmp.path());
    assert_success(&o, "status --json without license");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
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
    assert!(v.get("reason").is_none());
}

#[test]
fn activate_verify_and_status_roundtrip() {
    let tmp = TempDir::new("taodb-cli-license-roundtrip").unwrap();
    let data = tmp.path().join("taodb-data");
    let data_arg = data.to_str().unwrap();
    let payload = Payload::team("CLI Co", Some(4), Some(2), 1_700_000_000, None);
    let key = sign_configured(&payload);

    // verify --key: prints payload/plan and writes nothing.
    let o = run(&["license", "verify", "--key", &key], tmp.path());
    assert_success(&o, "verify --key");
    let out = stdout(&o);
    assert!(out.contains("License valid"), "{out}");
    assert!(out.contains("Plan:       team"), "{out}");
    assert!(out.contains("Subject:    CLI Co"), "{out}");
    assert!(out.contains("Seats:      4"), "{out}");
    assert!(out.contains("Teams:      2"), "{out}");
    assert!(out.contains("Expires at: never"), "{out}");
    assert!(out.contains(&payload.canonical_json()), "payload JSON: {out}");
    assert!(!data.exists(), "verify must not create a data root");
    assert!(!tmp.path().join("taodb-data").join("license.key").exists());

    // verify --key-file tolerates a trailing newline.
    let key_file = tmp.path().join("my-license.key");
    std::fs::write(&key_file, format!("{key}\n")).unwrap();
    let o = run(
        &["license", "verify", "--key-file", key_file.to_str().unwrap()],
        tmp.path(),
    );
    assert_success(&o, "verify --key-file");
    assert!(stdout(&o).contains("Plan:       team"), "{}", stdout(&o));
    assert!(!data.exists(), "verify --key-file must not create a data root");

    // activate --key --data creates <data>/license.key (0600).
    let o = run(&["license", "activate", "--key", &key, "--data", data_arg], tmp.path());
    assert_success(&o, "activate");
    let out = stdout(&o);
    assert!(out.contains("plan=team"), "{out}");
    assert!(out.contains("subject=CLI Co"), "{out}");
    assert!(out.contains("seats=4"), "{out}");
    assert!(out.contains("teams=2"), "{out}");
    let license_path = data.join("license.key");
    assert!(license_path.is_file(), "license.key must be written");
    assert_eq!(std::fs::read_to_string(&license_path).unwrap().trim(), key);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&license_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "license.key mode: {mode:o}");
        let dir_mode = std::fs::metadata(&data).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "created data root mode: {dir_mode:o}");
    }

    // status reads <data>/license.key.
    let o = run(&["license", "status", "--data", data_arg], tmp.path());
    assert_success(&o, "status with team license");
    let out = stdout(&o);
    assert!(out.contains("Plan:       team"), "{out}");
    assert!(out.contains("Valid:      true"), "{out}");
    assert!(out.contains("Subject:    CLI Co"), "{out}");
    assert!(out.contains("Seats:      4"), "{out}");
    assert!(out.contains("Teams:      2"), "{out}");
    assert!(
        out.contains("Features:   team=true sharing=true tenant_audit=true"),
        "{out}"
    );
    assert!(!out.contains("Reason:"), "{out}");

    let o = run(&["license", "status", "--data", data_arg, "--json"], tmp.path());
    assert_success(&o, "status --json with team license");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "team");
    assert_eq!(v["valid"], true);
    assert_eq!(v["subject"], "CLI Co");
    assert_eq!(v["seats"], 4);
    assert_eq!(v["teams"], 2);
    assert_eq!(v["expires_at"], Value::Null);
    assert_eq!(v["limits"], json!({"seats": 4, "teams": 2}));
    assert_eq!(
        v["features"],
        json!({"team": true, "sharing": true, "tenant_audit": true})
    );
    assert!(v.get("reason").is_none());
}

#[test]
fn activate_accepts_env_sources_and_key_file() {
    let tmp = TempDir::new("taodb-cli-license-env").unwrap();
    let key = sign_configured(&Payload::enterprise("Env Co", None, None, 1_700_000_000, None));

    // `activate` with no flags reads TAODB_LICENSE (inline).
    let d1 = tmp.path().join("d1");
    let d1_arg = d1.to_str().unwrap();
    let o = run_env(
        &["license", "activate", "--data", d1_arg],
        tmp.path(),
        &[("TAODB_LICENSE", &key)],
    );
    assert_success(&o, "activate from TAODB_LICENSE");
    assert!(stdout(&o).contains("plan=enterprise"), "{}", stdout(&o));
    assert_eq!(std::fs::read_to_string(d1.join("license.key")).unwrap().trim(), key);

    // Discovery: TAODB_LICENSE inline is used by status/verify and reports enterprise/unlimited.
    let o = run_env(
        &["license", "status", "--data", d1_arg, "--json"],
        tmp.path(),
        &[("TAODB_LICENSE", &key)],
    );
    assert_success(&o, "status from TAODB_LICENSE");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "enterprise");
    assert_eq!(v["valid"], true);
    assert_eq!(v["limits"], json!({"seats": null, "teams": null}));
    let o = run_env(&["license", "verify"], tmp.path(), &[("TAODB_LICENSE", &key)]);
    assert_success(&o, "verify from TAODB_LICENSE");
    let out = stdout(&o);
    assert!(out.contains("Plan:       enterprise"), "{out}");
    assert!(out.contains("Seats:      unlimited"), "{out}");
    assert!(out.contains("Teams:      unlimited"), "{out}");

    // `activate` with no flags reads TAODB_LICENSE_FILE.
    let env_file = tmp.path().join("env-license.key");
    let file_key = team_key("File Env Co", 9, 4);
    std::fs::write(&env_file, format!("{file_key}\n")).unwrap();
    let d2 = tmp.path().join("d2");
    let d2_arg = d2.to_str().unwrap();
    let env_file_arg = env_file.to_str().unwrap();
    let o = run_env(
        &["license", "activate", "--data", d2_arg],
        tmp.path(),
        &[("TAODB_LICENSE_FILE", env_file_arg)],
    );
    assert_success(&o, "activate from TAODB_LICENSE_FILE");
    assert!(stdout(&o).contains("plan=team"), "{}", stdout(&o));
    assert_eq!(
        std::fs::read_to_string(d2.join("license.key")).unwrap().trim(),
        file_key
    );
    let o = run_env(
        &["license", "status", "--data", d2_arg, "--json"],
        tmp.path(),
        &[("TAODB_LICENSE_FILE", env_file_arg)],
    );
    assert_success(&o, "status from TAODB_LICENSE_FILE");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "team");
    assert_eq!(v["subject"], "File Env Co");
    assert_eq!(v["limits"], json!({"seats": 9, "teams": 4}));

    // `activate --key-file` works too.
    let d3 = tmp.path().join("d3");
    let o = run(
        &[
            "license",
            "activate",
            "--key-file",
            env_file_arg,
            "--data",
            d3.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert_success(&o, "activate --key-file");
    assert!(d3.join("license.key").is_file());
    assert_eq!(
        std::fs::read_to_string(d3.join("license.key")).unwrap().trim(),
        file_key
    );
}

#[test]
fn discovery_precedence_and_empty_missing_env_robustness() {
    let tmp = TempDir::new("taodb-cli-license-discovery").unwrap();
    let data = tmp.path().join("disc");
    std::fs::create_dir_all(&data).unwrap();
    let data_key = team_key("Data Key", 3, 2);
    std::fs::write(data.join("license.key"), format!("{data_key}\n")).unwrap();
    let env_key = sign_configured(&Payload::enterprise("Env Key", None, None, 1_700_000_000, None));
    let data_arg = data.to_str().unwrap();

    // TAODB_LICENSE wins over <data>/license.key.
    let o = run_env(
        &["license", "status", "--json", "--data", data_arg],
        tmp.path(),
        &[("TAODB_LICENSE", &env_key)],
    );
    assert_success(&o, "status inline precedence");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "enterprise");
    assert_eq!(v["subject"], "Env Key");

    // Empty env vars are treated as unset -> data root key.
    let o = run_env(
        &["license", "status", "--json", "--data", data_arg],
        tmp.path(),
        &[("TAODB_LICENSE", ""), ("TAODB_LICENSE_FILE", "")],
    );
    assert_success(&o, "status empty env");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "team");
    assert_eq!(v["subject"], "Data Key");
    assert_eq!(v["limits"], json!({"seats": 3, "teams": 2}));

    // Nonexistent TAODB_LICENSE_FILE is treated as not provided -> data root key.
    let missing = tmp.path().join("nope.key");
    let missing_arg = missing.to_str().unwrap();
    let o = run_env(
        &["license", "status", "--json", "--data", data_arg],
        tmp.path(),
        &[("TAODB_LICENSE_FILE", missing_arg)],
    );
    assert_success(&o, "status missing env file falls through");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["subject"], "Data Key");

    // Nonexistent TAODB_LICENSE_FILE + no data-root key -> community (no error/panic).
    let empty = tmp.path().join("empty-data");
    let o = run_env(
        &["license", "status", "--json", "--data", empty.to_str().unwrap()],
        tmp.path(),
        &[("TAODB_LICENSE_FILE", missing_arg)],
    );
    assert_success(&o, "status community with missing env file");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], true);
    assert!(v.get("reason").is_none());

    // TAODB_LICENSE_FILE wins over <data>/license.key.
    let env_file = tmp.path().join("env-file.key");
    let file_key = team_key("Env File Key", 4, 3);
    std::fs::write(&env_file, format!("{file_key}\n")).unwrap();
    let o = run_env(
        &["license", "status", "--json", "--data", data_arg],
        tmp.path(),
        &[("TAODB_LICENSE_FILE", env_file.to_str().unwrap())],
    );
    assert_success(&o, "status env file precedence");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["subject"], "Env File Key");

    // Invalid inline key is authoritative: no fall-through to the valid data-root key.
    let o = run_env(
        &["license", "status", "--json", "--data", data_arg],
        tmp.path(),
        &[("TAODB_LICENSE", "TAODB1.bad.bad")],
    );
    assert_success(&o, "status invalid inline");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], false);
    assert_eq!(v["reason"], "malformed_key");
}

#[test]
fn invalid_tampered_and_expired_keys_fail_and_status_reports_reason() {
    let tmp = TempDir::new("taodb-cli-license-invalid").unwrap();
    let good_key = team_key("Bad Key Co", 3, 2);
    let parts: Vec<&str> = good_key.split('.').collect();
    let flipped = if parts[2].starts_with("0") { "1" } else { "0" };
    let bad_key = format!("{}.{}.{}{}", parts[0], parts[1], flipped, &parts[2][1..]);

    // verify: tampered key -> non-zero, error mentions signature, no success output.
    let o = run(&["license", "verify", "--key", &bad_key], tmp.path());
    assert_failure(&o, "verify tampered key");
    assert!(stderr(&o).contains("invalid license signature"), "{}", stderr(&o));
    assert!(stdout(&o).is_empty(), "no success output expected: {}", stdout(&o));

    // activate: tampered key -> non-zero and no data root/license.key created.
    let bad_data = tmp.path().join("bad-data");
    let o = run(
        &[
            "license",
            "activate",
            "--key",
            &bad_key,
            "--data",
            bad_data.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert_failure(&o, "activate tampered key");
    assert!(!bad_data.exists(), "invalid activate must not create the data root");
    assert!(!bad_data.join("license.key").exists());

    // malformed key.
    let o = run(&["license", "verify", "--key", "not-a-key"], tmp.path());
    assert_failure(&o, "verify malformed key");
    assert!(stderr(&o).contains("format"), "{}", stderr(&o));

    // expired key: verify and activate fail; existing good license is untouched.
    let expired_key = sign_configured(&Payload::team("Expired CLI Co", Some(2), Some(1), 1, Some(1)));
    let o = run(&["license", "verify", "--key", &expired_key], tmp.path());
    assert_failure(&o, "verify expired key");
    assert!(stderr(&o).contains("expired"), "{}", stderr(&o));
    let data = tmp.path().join("good-data");
    let data_arg = data.to_str().unwrap();
    let o = run(
        &["license", "activate", "--key", &good_key, "--data", data_arg],
        tmp.path(),
    );
    assert_success(&o, "activate good key");
    let o = run(
        &["license", "activate", "--key", &expired_key, "--data", data_arg],
        tmp.path(),
    );
    assert_failure(&o, "activate expired key");
    assert_eq!(
        std::fs::read_to_string(data.join("license.key")).unwrap().trim(),
        good_key,
        "failed activation must not overwrite an existing valid key"
    );

    // Tampered key on disk: status exits 0 and reports community/valid=false/reason.
    std::fs::write(data.join("license.key"), format!("{bad_key}\n")).unwrap();
    let o = run(&["license", "status", "--data", data_arg], tmp.path());
    assert_success(&o, "status with tampered key");
    let out = stdout(&o);
    assert!(out.contains("Plan:       community"), "{out}");
    assert!(out.contains("Valid:      false"), "{out}");
    assert!(out.contains("Subject:    -"), "{out}");
    assert!(out.contains("Seats:      0"), "{out}");
    assert!(out.contains("Teams:      0"), "{out}");
    assert!(out.contains("Reason:     invalid_signature"), "{out}");
    assert!(
        out.contains("Features:   team=false sharing=false tenant_audit=false"),
        "{out}"
    );
    let o = run(&["license", "status", "--json", "--data", data_arg], tmp.path());
    assert_success(&o, "status --json with tampered key");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], false);
    assert_eq!(v["subject"], Value::Null);
    assert_eq!(v["reason"], "invalid_signature");
    assert_eq!(v["limits"], json!({"seats": 0, "teams": 0}));
    assert_eq!(
        v["features"],
        json!({"team": false, "sharing": false, "tenant_audit": false})
    );

    // Expired key on disk -> community/valid=false/reason=expired, exit 0.
    std::fs::write(data.join("license.key"), format!("{expired_key}\n")).unwrap();
    let o = run(&["license", "status", "--json", "--data", data_arg], tmp.path());
    assert_success(&o, "status --json with expired key");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], false);
    assert_eq!(v["reason"], "expired");

    // Malformed key file -> community/valid=false/reason=malformed_key, exit 0.
    std::fs::write(data.join("license.key"), "garbage\n").unwrap();
    let o = run(&["license", "status", "--json", "--data", data_arg], tmp.path());
    assert_success(&o, "status --json with malformed key");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], false);
    assert_eq!(v["reason"], "malformed_key");

    // No key file -> community/valid=true (no reason) even if a previous key was invalid.
    std::fs::remove_file(data.join("license.key")).unwrap();
    let o = run(&["license", "status", "--json", "--data", data_arg], tmp.path());
    assert_success(&o, "status --json after removing key");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["plan"], "community");
    assert_eq!(v["valid"], true);
    assert!(v.get("reason").is_none());
}

#[test]
fn conflicting_key_flags_and_missing_key_are_errors() {
    let tmp = TempDir::new("taodb-cli-license-errors").unwrap();
    let key = team_key("Flag Co", 2, 1);
    let key_file = tmp.path().join("k.key");
    std::fs::write(&key_file, format!("{key}\n")).unwrap();
    let o = run(
        &[
            "license",
            "verify",
            "--key",
            &key,
            "--key-file",
            key_file.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert_failure(&o, "conflicting --key/--key-file");

    let data = tmp.path().join("no-key-data");
    let o = run(&["license", "activate", "--data", data.to_str().unwrap()], tmp.path());
    assert_failure(&o, "activate without any key source");
    let err = stderr(&o);
    assert!(err.contains("license key") || err.contains("--key"), "{err}");
    assert!(!data.exists(), "failed activate must not create the data root");

    let o = run(&["license", "verify"], tmp.path());
    assert_failure(&o, "verify without any key source");
}
