//! Commercial Edition module (see COMMERCIAL.md / TERMS.md): licensed under separate
//! commercial terms, not MIT. Teams, membership, roles, team-owned projects and sharing.
//! Team configs + tenant audit log (v2.0 Team/ACL).
//!
//! - Teams persist as `<data>/teams/<team_id>.json` (0600, atomic replace).
//! - Team/ACL management audit is appended to `<data>/audit/tenant.jsonl` as a
//!   SHA-256 hash chain: `{ts, actor, action, target, detail, prev_hash, hash}`.
//!
//! Role semantics live in `crate::tenant::Role`; this module only stores the
//! raw team document and the audit chain.

use crate::hash::sha256_hex;
use crate::ids::validate_id;
use crate::tenant::{set_dir_private, write_json_private};
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Roles that may appear on a project share grant (never `owner`).
pub const SHARE_ROLES: [&str; 3] = ["admin", "editor", "reader"];
/// Subjects a project can be shared with.
pub const SHARE_SUBJECTS: [&str; 2] = ["user", "team"];
/// Roles that can be assigned to a non-owner team member.
pub const ASSIGNABLE_TEAM_ROLES: [&str; 3] = ["admin", "editor", "reader"];
/// Genesis `prev_hash` for the tenant audit chain.
pub const AUDIT_GENESIS_HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeamMember {
    pub user_id: String,
    /// `admin` | `editor` | `reader` (the owner is tracked by `TeamConfig::owner`).
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeamConfig {
    pub team_id: String,
    pub name: String,
    pub owner: String,
    pub created_at: i64,
    #[serde(default)]
    pub members: Vec<TeamMember>,
}

impl TeamConfig {
    /// The owner is always `owner`; non-owner members carry admin/editor/reader.
    pub fn role_of(&self, user_id: &str) -> Option<&str> {
        if self.owner == user_id {
            return Some("owner");
        }
        self.members
            .iter()
            .find(|m| m.user_id == user_id)
            .map(|m| m.role.as_str())
    }

    pub fn is_member(&self, user_id: &str) -> bool {
        self.role_of(user_id).is_some()
    }
}

/// Persistent store for team documents under `<data>/teams/`.
pub struct TeamStore {
    data_dir: PathBuf,
}

impl TeamStore {
    pub fn new<P: AsRef<Path>>(data_dir: P) -> Self {
        Self {
            data_dir: data_dir.as_ref().to_path_buf(),
        }
    }

    fn teams_root(&self) -> Result<PathBuf> {
        let root = self.data_dir.join("teams");
        std::fs::create_dir_all(&root).with_context(|| format!("create teams dir: {}", root.display()))?;
        set_dir_private(&root);
        let canon = std::fs::canonicalize(&root).with_context(|| format!("canonicalize {}", root.display()))?;
        Ok(canon)
    }

    fn team_path(&self, team_id: &str) -> Result<PathBuf> {
        validate_id("team", team_id)?;
        let root = self.teams_root()?;
        Ok(root.join(format!("{team_id}.json")))
    }

    /// True when the team file exists.
    pub fn exists(&self, team_id: &str) -> bool {
        self.team_path(team_id).map(|p| p.is_file()).unwrap_or(false)
    }

    /// Create a new team document. Fails if the team already exists.
    pub fn create_team(&self, cfg: &TeamConfig) -> Result<()> {
        validate_id("team", &cfg.team_id)?;
        validate_id("user", &cfg.owner)?;
        let path = self.team_path(&cfg.team_id)?;
        if path.exists() {
            bail!("conflict: team '{}' already exists", cfg.team_id);
        }
        let value = serde_json::to_value(cfg)?;
        write_json_private(&path, &value)?;
        Ok(())
    }

    /// Overwrite an existing team document atomically (0600).
    pub fn save_team(&self, cfg: &TeamConfig) -> Result<()> {
        let path = self.team_path(&cfg.team_id)?;
        if !path.is_file() {
            bail!("not_found: team not found: {}", cfg.team_id);
        }
        let value = serde_json::to_value(cfg)?;
        write_json_private(&path, &value)?;
        Ok(())
    }

    /// Read a team document; symlinked/escaping paths are rejected.
    pub fn get_team(&self, team_id: &str) -> Result<TeamConfig> {
        validate_id("team", team_id)?;
        let path = self.team_path(team_id)?;
        let meta = std::fs::symlink_metadata(&path).with_context(|| format!("team not found: {team_id}"))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("team config escapes teams root: {team_id}");
        }
        let canon = std::fs::canonicalize(&path).with_context(|| format!("team not found: {team_id}"))?;
        if canon != path {
            bail!("team config escapes teams root: {team_id}");
        }
        let data = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let cfg: TeamConfig = serde_json::from_str(&data).with_context(|| format!("parse {}", path.display()))?;
        if cfg.team_id != team_id {
            bail!("team config mismatch: file={team_id}, config={}", cfg.team_id);
        }
        Ok(cfg)
    }

    /// List every valid team document; unreadable/corrupt/symlinked entries are skipped.
    pub fn list_teams(&self) -> Result<Vec<TeamConfig>> {
        let root = self.data_dir.join("teams");
        if !root.exists() {
            return Ok(Vec::new());
        }
        let root = self.teams_root()?;
        let mut teams = Vec::new();
        for entry in std::fs::read_dir(&root)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(team_id) = name.strip_suffix(".json") else {
                continue;
            };
            if validate_id("team", team_id).is_err() {
                continue;
            }
            let path = entry.path();
            if std::fs::canonicalize(&path).ok().as_deref() != Some(path.as_path()) {
                continue;
            }
            if let Ok(data) = std::fs::read_to_string(&path)
                && let Ok(cfg) = serde_json::from_str::<TeamConfig>(&data)
                && cfg.team_id == team_id
            {
                teams.push(cfg);
            }
        }
        teams.sort_by(|a, b| a.team_id.cmp(&b.team_id));
        Ok(teams)
    }

    /// Delete a team document and return the removed config.
    pub fn delete_team(&self, team_id: &str) -> Result<TeamConfig> {
        let cfg = self.get_team(team_id)?;
        let path = self.team_path(team_id)?;
        std::fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        Ok(cfg)
    }
}

// ── Tenant audit log (JSONL hash chain) ─────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TenantAuditEntry {
    /// Unix timestamp in nanoseconds (monotonic within the log).
    pub ts: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: Value,
    pub prev_hash: String,
    pub hash: String,
}

/// Canonical hash of one tenant audit entry:
/// `sha256(prev_hash|ts|actor|action|target|detail_json)`.
pub fn tenant_audit_hash(prev_hash: &str, ts: i64, actor: &str, action: &str, target: &str, detail: &Value) -> String {
    let detail_json = serde_json::to_string(detail).unwrap_or_else(|_| "null".to_string());
    let canonical = format!("{prev_hash}|{ts}|{actor}|{action}|{target}|{detail_json}");
    format!("sha256:{}", sha256_hex(canonical.as_bytes()))
}

/// Append-only writer/reader for `<data>/audit/tenant.jsonl`.
pub struct TenantAuditLog {
    data_dir: PathBuf,
    lock: Mutex<()>,
}

impl TenantAuditLog {
    pub fn new<P: AsRef<Path>>(data_dir: P) -> Self {
        Self {
            data_dir: data_dir.as_ref().to_path_buf(),
            lock: Mutex::new(()),
        }
    }

    /// Path of the JSONL audit file (may not exist yet).
    pub fn path(&self) -> PathBuf {
        self.data_dir.join("audit").join("tenant.jsonl")
    }

    fn audit_dir(&self) -> Result<PathBuf> {
        let dir = self.data_dir.join("audit");
        std::fs::create_dir_all(&dir).with_context(|| format!("create audit dir: {}", dir.display()))?;
        set_dir_private(&dir);
        let canon = std::fs::canonicalize(&dir).with_context(|| format!("canonicalize {}", dir.display()))?;
        Ok(canon)
    }

    fn read_entries_file(path: &Path) -> Result<Vec<TenantAuditEntry>> {
        if !path.exists() {
            return Ok(Vec::new());
        }
        let meta = std::fs::symlink_metadata(path).with_context(|| format!("stat {}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("tenant audit log escapes audit root: {}", path.display());
        }
        let data = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let mut entries = Vec::new();
        for (idx, line) in data.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: TenantAuditEntry =
                serde_json::from_str(line).with_context(|| format!("parse tenant audit line {}", idx + 1))?;
            entries.push(entry);
        }
        Ok(entries)
    }

    /// Read every audit entry in order.
    pub fn read_all(&self) -> Result<Vec<TenantAuditEntry>> {
        let path = self.path();
        Self::read_entries_file(&path)
    }

    /// Append one entry, extending the hash chain. Serialized within this process.
    pub fn append(&self, actor: &str, action: &str, target: &str, detail: Value) -> Result<TenantAuditEntry> {
        let _guard = self.lock.lock();
        let dir = self.audit_dir()?;
        let path = dir.join("tenant.jsonl");
        let existing = Self::read_entries_file(&path)?;
        let prev_hash = existing
            .last()
            .map(|e| e.hash.clone())
            .unwrap_or_else(|| AUDIT_GENESIS_HASH.to_string());
        let now_ns = chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp().saturating_mul(1_000_000_000));
        let ts = existing.last().map(|e| e.ts.max(now_ns)).unwrap_or(now_ns);
        let hash = tenant_audit_hash(&prev_hash, ts, actor, action, target, &detail);
        let entry = TenantAuditEntry {
            ts,
            actor: actor.to_string(),
            action: action.to_string(),
            target: target.to_string(),
            detail,
            prev_hash,
            hash,
        };
        let line = serde_json::to_string(&entry)?;
        let mut bytes = line.into_bytes();
        bytes.push(b'\n');
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&path)
                .with_context(|| format!("open {} for append", path.display()))?;
            f.write_all(&bytes)?;
            f.flush()?;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        #[cfg(not(unix))]
        {
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .with_context(|| format!("open {} for append", path.display()))?;
            f.write_all(&bytes)?;
            f.flush()?;
        }
        Ok(entry)
    }

    /// Verify the whole hash chain (returns `false` on any tamper/gap).
    pub fn verify(&self) -> Result<bool> {
        let entries = self.read_all()?;
        Ok(Self::verify_entries(&entries))
    }

    /// Pure chain verification helper (also used by tests).
    pub fn verify_entries(entries: &[TenantAuditEntry]) -> bool {
        let mut prev = AUDIT_GENESIS_HASH.to_string();
        for entry in entries {
            if entry.prev_hash != prev {
                return false;
            }
            let expected = tenant_audit_hash(
                &entry.prev_hash,
                entry.ts,
                &entry.actor,
                &entry.action,
                &entry.target,
                &entry.detail,
            );
            if entry.hash != expected {
                return false;
            }
            prev = entry.hash.clone();
        }
        true
    }
}
