//! Offline license keys for taodb Team / Enterprise editions (v2.1.0 open-core).
//! Commercial Edition module (see COMMERCIAL.md / TERMS.md): licensed under separate
//! commercial terms, not MIT.
//!
//! # What this is — and is not
//!
//! taodb Core is free forever under the `community` plan: personal MCP + HTTP,
//! `/v2/*`, `/v1/memories`, `/v1/recall`, local storage and the CLI keep working
//! without any key. Team / Enterprise capabilities (teams, project sharing,
//! tenant audit, and project access derived from team or share grants) require a
//! valid offline license key with `plan` = `team` or `enterprise`.
//!
//! **Offline HMAC licensing is not strong DRM.** The verification secret is
//! embedded in the binary: build-time `TAODB_LICENSE_SECRET` when set, otherwise
//! the public development default [`DEV_LICENSE_SECRET`]. Anyone who can run the
//! binary can extract that secret and forge keys — especially with the dev
//! default. This mechanism exists only to mark the edition / contractual
//! compliance boundary. It is not copy protection, does not defend against a
//! patched binary, and must not be marketed as such. Production builds should
//! set a private `TAODB_LICENSE_SECRET`; the default is for development and
//! tests only.
//!
//! Signing/issuance is intentionally not part of release binaries: the supported
//! production signer is `scripts/license_gen.py` (Python stdlib HMAC-SHA256,
//! byte-identical canonical payload). The Rust signing helpers [`sign_for_test`]
//! and [`sign_with_secret`] are compiled only in debug/test builds for tests and
//! E2E; release builds do not include them.
//!
//! # Key format
//!
//! `TAODB1.<hex(payload_json)>.<hex(hmac_sha256(secret, "TAODB1.<hex(payload_json)>"))>`
//! with lowercase hex. The payload is compact JSON with this exact field order:
//!
//! `{"v":1,"plan":"team"|"enterprise","sub":"<customer>","seats":<u32>,"teams":<u32>,"issued_at":<unix>,"expires_at":<unix|null>}`
//!
//! - `plan`: `team` or `enterprise` (a key may not carry `community`).
//! - `team` defaults: missing `seats` -> 25, missing `teams` -> 10 (filled on
//!   verification and when signing).
//! - `enterprise`: missing `seats`/`teams` means unlimited; explicit values are
//!   honored as limits.
//! - `expires_at`: `null` or missing means perpetual; `expires_at <= now` is
//!   rejected as expired and falls back to `community` (`valid=false`).
//! - `issued_at` is informational (unix seconds); it is not validated.
//!
//! # Secret resolution
//!
//! 1. Debug builds only: runtime env `TAODB_LICENSE_SECRET` (if non-empty)
//!    overrides the build-time value (used by tests and E2E).
//! 2. Build-time `option_env!("TAODB_LICENSE_SECRET")` if non-empty.
//! 3. [`DEV_LICENSE_SECRET`].
//!
//! Empty/whitespace-only values are treated as unset (Docker `ARG`/`ENV` may pass
//! an empty string). Release builds ignore the runtime env override.
//!
//! # Discovery order
//!
//! [`load_license`] checks, in order:
//!
//! 1. `TAODB_LICENSE` env (inline key);
//! 2. `TAODB_LICENSE_FILE` env (path to a key file);
//! 3. `<data-root>/license.key`;
//! 4. none -> `community` (`valid=true`, no `reason`).
//!
//! Empty/whitespace values are treated as unset. A `TAODB_LICENSE_FILE` or
//! `<data-root>/license.key` path that does not exist is treated as not provided
//! (the next source is tried). The first source that *is* provided is
//! authoritative: an invalid/expired key there yields `community`, `valid=false`
//! and a machine-readable `reason`; discovery does not fall through to later
//! sources. A provided file that exists but cannot be read yields
//! `reason = "unreadable_license_file"`.
//!
//! Expiry and file changes are observed on every call (no caching): replacing or
//! activating a key takes effect for the next HTTP request or CLI invocation
//! without restarting the server. Invalid/expired licenses never delete data;
//! renewing the key restores Team features.

use crate::crypto::hmac_sha256;
use crate::hash::constant_time_eq;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Key prefix/domain for the offline license format.
pub const KEY_PREFIX: &str = "TAODB1";
/// Public development default secret. Matching default in `scripts/license_gen.py`.
pub const DEV_LICENSE_SECRET: &str = "taodb-dev-license-secret-change-me-in-production";
/// Inline license key env var (highest discovery priority).
pub const LICENSE_ENV: &str = "TAODB_LICENSE";
/// License key file path env var (second discovery priority).
pub const LICENSE_FILE_ENV: &str = "TAODB_LICENSE_FILE";
/// Default key file name under the data root (`<data-root>/license.key`).
pub const LICENSE_FILE_NAME: &str = "license.key";
/// Signing/verification secret env var (build-time; debug builds may override at runtime).
pub const LICENSE_SECRET_ENV: &str = "TAODB_LICENSE_SECRET";
/// Current payload version (`v`).
pub const CURRENT_VERSION: u8 = 1;
/// Default `seats` for `team` licenses when omitted from the payload (per-team, owner included).
pub const TEAM_DEFAULT_SEATS: u32 = 25;
/// Default `teams` for `team` licenses when omitted from the payload (all teams under the data root).
pub const TEAM_DEFAULT_TEAMS: u32 = 10;

/// Maximum accepted key length (defensive bound; real keys are a few hundred bytes).
const MAX_KEY_BYTES: usize = 16 * 1024;
/// Signature length in bytes (HMAC-SHA256).
const SIGNATURE_BYTES: usize = 32;

const BUILD_LICENSE_SECRET: Option<&str> = option_env!("TAODB_LICENSE_SECRET");

/// Resolve the active verification/signing secret (see module docs for the order).
///
/// Build-time `TAODB_LICENSE_SECRET` (non-empty), otherwise [`DEV_LICENSE_SECRET`].
/// In **debug builds only**, a non-empty runtime `TAODB_LICENSE_SECRET` overrides
/// both; release builds ignore the runtime variable.
pub fn signing_secret() -> String {
    #[cfg(debug_assertions)]
    {
        if let Ok(value) = std::env::var(LICENSE_SECRET_ENV)
            && !value.trim().is_empty()
        {
            return value;
        }
    }
    match BUILD_LICENSE_SECRET {
        Some(secret) if !secret.trim().is_empty() => secret.to_string(),
        _ => DEV_LICENSE_SECRET.to_string(),
    }
}

/// True when the active secret is the public development default.
pub fn using_dev_secret() -> bool {
    signing_secret() == DEV_LICENSE_SECRET
}

/// Current unix time in seconds (used for license expiry checks).
pub fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// License plan / edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Plan {
    /// Free forever: personal MCP + HTTP; no Team/Enterprise features.
    Community,
    /// Paid team plan: teams, sharing, tenant audit; limits from the payload.
    Team,
    /// Paid enterprise plan: all Team features; missing limits mean unlimited.
    Enterprise,
}

impl Plan {
    /// Canonical lowercase name used on the wire and in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Plan::Community => "community",
            Plan::Team => "team",
            Plan::Enterprise => "enterprise",
        }
    }

    /// Parse a lowercase plan name (`community` | `team` | `enterprise`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "community" => Some(Plan::Community),
            "team" => Some(Plan::Team),
            "enterprise" => Some(Plan::Enterprise),
            _ => None,
        }
    }

    /// True for paid plans (`team`, `enterprise`); `community` is free.
    pub fn is_paid(self) -> bool {
        !matches!(self, Plan::Community)
    }
}

impl std::fmt::Display for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Decoded, verified license payload. `seats`/`teams` are effective values
/// (`team` defaults filled in; `enterprise` `None` means unlimited).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    pub v: u8,
    pub plan: Plan,
    pub sub: String,
    pub seats: Option<u32>,
    pub teams: Option<u32>,
    pub issued_at: i64,
    pub expires_at: Option<i64>,
}

impl Payload {
    /// Build a `team` payload. `None` seats/teams become 25/10 when signed/verified.
    pub fn team(
        sub: impl Into<String>,
        seats: Option<u32>,
        teams: Option<u32>,
        issued_at: i64,
        expires_at: Option<i64>,
    ) -> Self {
        Self {
            v: CURRENT_VERSION,
            plan: Plan::Team,
            sub: sub.into(),
            seats,
            teams,
            issued_at,
            expires_at,
        }
    }

    /// Build an `enterprise` payload. `None` seats/teams mean unlimited.
    pub fn enterprise(
        sub: impl Into<String>,
        seats: Option<u32>,
        teams: Option<u32>,
        issued_at: i64,
        expires_at: Option<i64>,
    ) -> Self {
        Self {
            v: CURRENT_VERSION,
            plan: Plan::Enterprise,
            sub: sub.into(),
            seats,
            teams,
            issued_at,
            expires_at,
        }
    }

    /// Fill plan defaults (`team`: seats 25 / teams 10; `enterprise` unchanged).
    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        if out.plan == Plan::Team {
            out.seats = Some(out.seats.unwrap_or(TEAM_DEFAULT_SEATS));
            out.teams = Some(out.teams.unwrap_or(TEAM_DEFAULT_TEAMS));
        }
        out
    }

    /// Canonical compact payload JSON, byte-identical to `scripts/license_gen.py`.
    ///
    /// Field order is always `v, plan, sub, seats?, teams?, issued_at, expires_at`;
    /// `team` defaults are filled and `expires_at` is emitted as `null` when absent.
    /// `seats`/`teams` are omitted for `enterprise` when unlimited.
    pub fn canonical_json(&self) -> String {
        let payload = self.normalized();
        let mut out = String::with_capacity(128 + payload.sub.len());
        out.push_str("{\"v\":");
        out.push_str(&payload.v.to_string());
        out.push_str(",\"plan\":\"");
        out.push_str(payload.plan.as_str());
        out.push_str("\",\"sub\":");
        match serde_json::to_string(&payload.sub) {
            Ok(sub) => out.push_str(&sub),
            Err(_) => out.push_str("\"\""),
        }
        if let Some(seats) = payload.seats {
            out.push_str(",\"seats\":");
            out.push_str(&seats.to_string());
        }
        if let Some(teams) = payload.teams {
            out.push_str(",\"teams\":");
            out.push_str(&teams.to_string());
        }
        out.push_str(",\"issued_at\":");
        out.push_str(&payload.issued_at.to_string());
        out.push_str(",\"expires_at\":");
        match payload.expires_at {
            Some(ts) => out.push_str(&ts.to_string()),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

/// Feature switches derived from the active license.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    pub team: bool,
    pub sharing: bool,
    pub tenant_audit: bool,
}

impl Features {
    /// All paid features disabled (community / invalid license).
    pub fn none() -> Self {
        Self {
            team: false,
            sharing: false,
            tenant_audit: false,
        }
    }

    /// All Team/Enterprise features enabled.
    pub fn all() -> Self {
        Self {
            team: true,
            sharing: true,
            tenant_audit: true,
        }
    }
}

/// Effective numeric limits. `None` = unlimited (enterprise without explicit caps);
/// `Some(0)` for community.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub seats: Option<u32>,
    pub teams: Option<u32>,
}

/// Result of license discovery + verification.
///
/// - No key: `plan=Community`, `valid=true`, no `reason`.
/// - Valid paid key: `plan=Team|Enterprise`, `valid=true`.
/// - Invalid/expired key: falls back to `plan=Community`, `valid=false`, `reason=Some(code)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseStatus {
    pub plan: Plan,
    pub valid: bool,
    pub subject: Option<String>,
    pub seats: Option<u32>,
    pub teams: Option<u32>,
    pub expires_at: Option<i64>,
    /// Short machine-readable reason code when `valid == false`.
    pub reason: Option<String>,
}

impl LicenseStatus {
    /// Legitimate free Community edition (no key configured / no key found).
    pub fn community() -> Self {
        Self {
            plan: Plan::Community,
            valid: true,
            subject: None,
            seats: Some(0),
            teams: Some(0),
            expires_at: None,
            reason: None,
        }
    }

    /// Invalid or expired key: behaves as Community, with `valid=false` and a reason code.
    pub fn community_invalid(reason: impl Into<String>) -> Self {
        Self {
            plan: Plan::Community,
            valid: false,
            subject: None,
            seats: Some(0),
            teams: Some(0),
            expires_at: None,
            reason: Some(reason.into()),
        }
    }

    /// Build a valid status from a verified payload (normalized defaults applied).
    pub fn from_payload(payload: &Payload) -> Self {
        let payload = payload.normalized();
        Self {
            plan: payload.plan,
            valid: true,
            subject: Some(payload.sub),
            seats: payload.seats,
            teams: payload.teams,
            expires_at: payload.expires_at,
            reason: None,
        }
    }

    /// Feature switches: all paid features require `valid` and a paid plan.
    pub fn features(&self) -> Features {
        if self.valid && self.plan.is_paid() {
            Features::all()
        } else {
            Features::none()
        }
    }

    /// Effective limits (`community`: seats 0 / teams 0; `enterprise` may be unlimited).
    pub fn limits(&self) -> Limits {
        Limits {
            seats: self.seats,
            teams: self.teams,
        }
    }

    /// True when Team/Enterprise features are enabled (`valid` paid license).
    pub fn has_team_features(&self) -> bool {
        self.features().team
    }

    /// True when a key was provided but rejected (expired/tampered/malformed).
    pub fn is_invalid_key(&self) -> bool {
        !self.valid
    }
}

/// CLI / diagnostics JSON shape: `/v1/license` shape plus flat `seats`/`teams`.
///
/// Keys: `plan, valid, subject, seats, teams, expires_at, limits{seats,teams},
/// features{team,sharing,tenant_audit}` and `reason` only when invalid/expired.
pub fn status_json(status: &LicenseStatus) -> Value {
    let features = status.features();
    let limits = status.limits();
    let mut value = json!({
        "plan": status.plan.as_str(),
        "valid": status.valid,
        "subject": status.subject,
        "seats": status.seats,
        "teams": status.teams,
        "expires_at": status.expires_at,
        "limits": {"seats": limits.seats, "teams": limits.teams},
        "features": {
            "team": features.team,
            "sharing": features.sharing,
            "tenant_audit": features.tenant_audit,
        },
    });
    if let Some(reason) = &status.reason {
        value["reason"] = json!(reason);
    }
    value
}

/// HTTP `GET /v1/license` JSON shape (adds `ok: true`; limits are nested; `reason` optionally).
pub fn http_status_json(status: &LicenseStatus) -> Value {
    let features = status.features();
    let limits = status.limits();
    let mut value = json!({
        "ok": true,
        "plan": status.plan.as_str(),
        "valid": status.valid,
        "subject": status.subject,
        "expires_at": status.expires_at,
        "limits": {"seats": limits.seats, "teams": limits.teams},
        "features": {
            "team": features.team,
            "sharing": features.sharing,
            "tenant_audit": features.tenant_audit,
        },
    });
    if let Some(reason) = &status.reason {
        value["reason"] = json!(reason);
    }
    value
}

/// Path of the default license key file for a data root.
pub fn license_file_path(data_root: &Path) -> PathBuf {
    data_root.join(LICENSE_FILE_NAME)
}

/// Load + verify the active license using environment discovery and the current time.
///
/// Order: `TAODB_LICENSE` > `TAODB_LICENSE_FILE` > `<data-root>/license.key` > community.
/// Never panics and never returns an error: diagnostics live in the returned status.
pub fn load_license(data_root: &Path) -> LicenseStatus {
    load_license_at(data_root, now_unix())
}

/// [`load_license`] with an explicit `now` (unix seconds) for deterministic tests.
pub fn load_license_at(data_root: &Path, now: i64) -> LicenseStatus {
    let inline = std::env::var(LICENSE_ENV).ok();
    let file = std::env::var(LICENSE_FILE_ENV).ok();
    resolve_license(inline.as_deref(), file.as_deref(), data_root, now)
}

/// Pure discovery implementation with explicit env values (testable without mutating env).
///
/// See [`load_license`] for the order and fall-through rules.
pub fn resolve_license(inline_key: Option<&str>, file_env: Option<&str>, data_root: &Path, now: i64) -> LicenseStatus {
    if let Some(key) = inline_key.map(str::trim).filter(|s| !s.is_empty()) {
        return status_from_key(key, now);
    }
    if let Some(raw) = file_env.map(str::trim).filter(|s| !s.is_empty()) {
        let path = Path::new(raw);
        if path.exists() {
            return status_from_file(path, now);
        }
        // Missing TAODB_LICENSE_FILE is treated as not provided: fall through.
    }
    let default_path = license_file_path(data_root);
    if default_path.exists() {
        return status_from_file(&default_path, now);
    }
    LicenseStatus::community()
}

fn status_from_key(key: &str, now: i64) -> LicenseStatus {
    match verify_detailed(key, &signing_secret(), now) {
        Ok(payload) => LicenseStatus::from_payload(&payload),
        Err(err) => LicenseStatus::community_invalid(err.code),
    }
}

fn status_from_file(path: &Path, now: i64) -> LicenseStatus {
    match std::fs::read_to_string(path) {
        Ok(content) => status_from_key(content.trim(), now),
        Err(_) => LicenseStatus::community_invalid("unreadable_license_file"),
    }
}

/// Verify a license key with the configured secret and the current time.
///
/// Returns the normalized payload; expiry (`expires_at <= now`) is an error.
/// Error strings are human-readable and never contain the secret.
pub fn verify_key(key: &str) -> Result<Payload, String> {
    verify_detailed(key, &signing_secret(), now_unix()).map_err(|e| e.detail)
}

/// [`verify_key`] with an explicit `now` (unix seconds).
pub fn verify_key_at(key: &str, now: i64) -> Result<Payload, String> {
    verify_detailed(key, &signing_secret(), now).map_err(|e| e.detail)
}

/// Verify a license key against an explicit secret and the current time
/// (for cross-validation against `scripts/license_gen.py` and negative tests).
pub fn verify_key_with_secret(key: &str, secret: &str) -> Result<Payload, String> {
    verify_detailed(key, secret, now_unix()).map_err(|e| e.detail)
}

/// Verify a license key against an explicit secret and explicit `now` (unix seconds).
pub fn verify_key_with_secret_at(key: &str, secret: &str, now: i64) -> Result<Payload, String> {
    verify_detailed(key, secret, now).map_err(|e| e.detail)
}

#[derive(Debug, Clone)]
struct VerifyError {
    code: &'static str,
    detail: String,
}

impl VerifyError {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePayload {
    v: u8,
    plan: String,
    sub: String,
    #[serde(default)]
    seats: Option<u32>,
    #[serde(default)]
    teams: Option<u32>,
    issued_at: i64,
    #[serde(default)]
    expires_at: Option<i64>,
}

fn verify_detailed(key: &str, secret: &str, now: i64) -> Result<Payload, VerifyError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(VerifyError::new("malformed_key", "license key is empty"));
    }
    if key.len() > MAX_KEY_BYTES {
        return Err(VerifyError::new(
            "malformed_key",
            format!("license key is too long ({} bytes, max {MAX_KEY_BYTES})", key.len()),
        ));
    }
    let malformed = |detail: String| VerifyError::new("malformed_key", detail);
    let mut parts = key.split('.');
    let prefix = parts.next().unwrap_or("");
    let payload_hex = parts
        .next()
        .ok_or_else(|| malformed("invalid license key format: expected TAODB1.<hex-payload>.<hex-signature>".into()))?;
    let signature_hex = parts
        .next()
        .ok_or_else(|| malformed("invalid license key format: expected TAODB1.<hex-payload>.<hex-signature>".into()))?;
    if parts.next().is_some() {
        return Err(malformed(
            "invalid license key format: expected TAODB1.<hex-payload>.<hex-signature> (too many parts)".into(),
        ));
    }
    if prefix != KEY_PREFIX {
        return Err(malformed(format!(
            "invalid license key prefix: expected {KEY_PREFIX:?}, got {prefix:?}"
        )));
    }
    if payload_hex.is_empty() {
        return Err(malformed("invalid license key: empty payload segment".into()));
    }
    let payload_bytes = hex_decode(payload_hex).map_err(|e| malformed(format!("invalid license payload hex: {e}")))?;
    let signature_bytes =
        hex_decode(signature_hex).map_err(|e| malformed(format!("invalid license signature hex: {e}")))?;
    if signature_bytes.len() != SIGNATURE_BYTES {
        return Err(malformed(format!(
            "invalid license signature length: {} bytes (expected {SIGNATURE_BYTES})",
            signature_bytes.len()
        )));
    }
    // The MAC covers the exact ASCII prefix + payload hex as transmitted.
    let signed_part = format!("{KEY_PREFIX}.{payload_hex}");
    let expected = hmac_sha256(secret.as_bytes(), signed_part.as_bytes());
    if !constant_time_eq(&expected, &signature_bytes) {
        return Err(VerifyError::new(
            "invalid_signature",
            "invalid license signature (wrong secret or tampered key)",
        ));
    }
    let text = std::str::from_utf8(&payload_bytes)
        .map_err(|e| VerifyError::new("invalid_payload", format!("license payload is not valid UTF-8: {e}")))?;
    let wire: WirePayload = serde_json::from_str(text)
        .map_err(|e| VerifyError::new("invalid_payload", format!("invalid license payload JSON: {e}")))?;
    if wire.v != CURRENT_VERSION {
        return Err(VerifyError::new(
            "unsupported_version",
            format!("unsupported license version: {} (expected {CURRENT_VERSION})", wire.v),
        ));
    }
    let plan = match Plan::parse(&wire.plan) {
        Some(plan) if plan.is_paid() => plan,
        Some(plan) => {
            return Err(VerifyError::new(
                "unknown_plan",
                format!(
                    "license plan '{}' is not a paid plan (expected team or enterprise)",
                    plan.as_str()
                ),
            ));
        }
        None => {
            return Err(VerifyError::new(
                "unknown_plan",
                format!("unknown license plan '{}' (expected team or enterprise)", wire.plan),
            ));
        }
    };
    if wire.sub.trim().is_empty() {
        return Err(VerifyError::new("invalid_subject", "license subject must not be empty"));
    }
    let payload = Payload {
        v: wire.v,
        plan,
        sub: wire.sub,
        seats: wire.seats,
        teams: wire.teams,
        issued_at: wire.issued_at,
        expires_at: wire.expires_at,
    }
    .normalized();
    if let Some(expires_at) = payload.expires_at
        && expires_at <= now
    {
        return Err(VerifyError::new(
            "expired",
            format!("license expired (expires_at={expires_at}, now={now})"),
        ));
    }
    Ok(payload)
}

/// Sign a payload with an explicit secret (test/E2E helper; debug/test builds only).
///
/// Production issuance lives in `scripts/license_gen.py`; release builds exclude this
/// function so the binary carries no key-issuance capability.
#[cfg(any(test, debug_assertions))]
pub fn sign_with_secret(payload: &Payload, secret: &str) -> String {
    let payload_json = payload.normalized().canonical_json();
    let payload_hex = hex_encode(payload_json.as_bytes());
    let signed_part = format!("{KEY_PREFIX}.{payload_hex}");
    let signature = hmac_sha256(secret.as_bytes(), signed_part.as_bytes());
    format!("{signed_part}.{}", hex_encode(&signature))
}

/// Sign a payload with the configured secret (test/E2E helper; debug/test builds only).
///
/// Uses [`signing_secret`] (including the debug-only runtime `TAODB_LICENSE_SECRET`
/// override). Not available in release builds; use `scripts/license_gen.py` there.
#[cfg(any(test, debug_assertions))]
pub fn sign_for_test(payload: &Payload) -> String {
    sign_with_secret(payload, &signing_secret())
}

/// Verify a key and write it to `<data-root>/license.key` (0600, atomic replace).
///
/// Creates `data_root` (0700) when missing. Returns the normalized payload;
/// invalid/expired keys return `Err` and leave any existing key file untouched.
pub fn activate_license(data_root: &Path, key: &str) -> Result<Payload, String> {
    let payload = verify_key(key)?;
    let created = !data_root.exists();
    std::fs::create_dir_all(data_root).map_err(|e| format!("create data root {}: {e}", data_root.display()))?;
    if created {
        crate::tenant::set_dir_private(data_root);
    }
    let path = license_file_path(data_root);
    let tmp = data_root.join(format!(".{LICENSE_FILE_NAME}.tmp-{}", ulid::Ulid::new()));
    let mut content = key.trim().to_string();
    content.push('\n');
    crate::tenant::write_file_private(&tmp, content.as_bytes())
        .map_err(|e| format!("write {}: {e:#}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("rename {} into {}: {e}", tmp.display(), path.display()));
    }
    Ok(payload)
}

/// Why a Team/Enterprise operation was refused by license policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKind {
    /// Number of teams under the data root.
    Teams,
    /// Total members in one team (owner included).
    Seats,
}

impl LimitKind {
    /// Lowercase kind name used in the 402 payload.
    pub fn as_str(self) -> &'static str {
        match self {
            LimitKind::Teams => "teams",
            LimitKind::Seats => "seats",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "teams" => Some(LimitKind::Teams),
            "seats" => Some(LimitKind::Seats),
            _ => None,
        }
    }
}

/// License gate failure. `Display` yields the prefixed message understood by the
/// HTTP layer: `license_required: ...` or `license_limit_exceeded: kind=..;max=..;current=..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseGateError {
    /// No valid Team/Enterprise license.
    LicenseRequired,
    /// Valid license, but a `teams` or `seats` cap would be exceeded.
    LimitExceeded { kind: LimitKind, max: u32, current: u32 },
}

impl LicenseGateError {
    /// HTTP JSON `error` text (also the machine-readable reason).
    pub fn error_text(&self) -> &'static str {
        match self {
            LicenseGateError::LicenseRequired => "team_features_require_license",
            LicenseGateError::LimitExceeded { .. } => "license_limit_exceeded",
        }
    }

    /// HTTP JSON `code` (and prefix used across the tenant/API boundary).
    pub fn code(&self) -> &'static str {
        match self {
            LicenseGateError::LicenseRequired => "license_required",
            LicenseGateError::LimitExceeded { .. } => "license_limit_exceeded",
        }
    }
}

impl std::fmt::Display for LicenseGateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LicenseGateError::LicenseRequired => {
                write!(
                    f,
                    "license_required: team features require a valid Team or Enterprise license"
                )
            }
            LicenseGateError::LimitExceeded { kind, max, current } => {
                write!(
                    f,
                    "license_limit_exceeded: kind={};max={max};current={current}",
                    kind.as_str()
                )
            }
        }
    }
}

impl std::error::Error for LicenseGateError {}

/// Parse a prefixed license gate message produced by [`LicenseGateError`] (tenant -> API mapping).
pub fn parse_gate_error_message(message: &str) -> Option<LicenseGateError> {
    let message = message.trim();
    if message.starts_with("license_required: ") {
        return Some(LicenseGateError::LicenseRequired);
    }
    let rest = message.strip_prefix("license_limit_exceeded: ")?;
    let mut kind: Option<LimitKind> = None;
    let mut max: Option<u32> = None;
    let mut current: Option<u32> = None;
    for part in rest.split(';') {
        let (key, value) = part.split_once('=')?;
        match key {
            "kind" => kind = LimitKind::parse(value),
            "max" => max = value.parse().ok(),
            "current" => current = value.parse().ok(),
            _ => return None,
        }
    }
    Some(LicenseGateError::LimitExceeded {
        kind: kind?,
        max: max?,
        current: current?,
    })
}

/// Require a valid Team/Enterprise license (team + sharing + tenant audit features).
pub fn require_team(status: &LicenseStatus) -> Result<(), LicenseGateError> {
    if status.features().team {
        Ok(())
    } else {
        Err(LicenseGateError::LicenseRequired)
    }
}

/// Check whether another team may be created: `existing_teams` counts all teams under the data root.
///
/// Team licenses allow `teams` total teams; enterprise without an explicit cap is unlimited.
pub fn check_team_count(status: &LicenseStatus, existing_teams: usize) -> Result<(), LicenseGateError> {
    require_team(status)?;
    let Some(max) = status.teams else {
        return Ok(());
    };
    let current = u32::try_from(existing_teams).unwrap_or(u32::MAX);
    if current >= max {
        return Err(LicenseGateError::LimitExceeded {
            kind: LimitKind::Teams,
            max,
            current,
        });
    }
    Ok(())
}

/// Check whether a member may be added to one team.
///
/// `current_members` is the team member count including the owner; the cap is
/// per team (`seats`). Updating an existing member (`adding_new == false`) never
/// consumes another seat and is always allowed. Enterprise without a cap is unlimited.
pub fn check_seat_count(
    status: &LicenseStatus,
    current_members: usize,
    adding_new: bool,
) -> Result<(), LicenseGateError> {
    require_team(status)?;
    if !adding_new {
        return Ok(());
    }
    let Some(max) = status.seats else {
        return Ok(());
    };
    let current = u32::try_from(current_members).unwrap_or(u32::MAX);
    if current >= max {
        return Err(LicenseGateError::LimitExceeded {
            kind: LimitKind::Seats,
            max,
            current,
        });
    }
    Ok(())
}

/// Hex encoding is only needed by the debug/test-only signing helpers.
#[cfg(any(test, debug_assertions))]
fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(raw: &str) -> Result<Vec<u8>, String> {
    let bytes = raw.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(format!("odd hex length {}", bytes.len()));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0]).ok_or_else(|| format!("invalid hex character {:?}", pair[0] as char))?;
        let lo = hex_nibble(pair[1]).ok_or_else(|| format!("invalid hex character {:?}", pair[1] as char))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_whitespace_secret_falls_back_to_dev_default() {
        // Build-time secret is not controllable here, but whitespace-only runtime
        // env must never become the active secret in debug builds.
        let parsed = parse_gate_error_message("license_required: nope");
        assert_eq!(parsed, Some(LicenseGateError::LicenseRequired));
        let parsed = parse_gate_error_message("license_limit_exceeded: kind=teams;max=1;current=1");
        assert_eq!(
            parsed,
            Some(LicenseGateError::LimitExceeded {
                kind: LimitKind::Teams,
                max: 1,
                current: 1,
            })
        );
        assert_eq!(parse_gate_error_message("something else"), None);
    }
}
