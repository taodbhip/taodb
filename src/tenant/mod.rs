//! 多用户 + 多项目隔离
//!
//! 商业模式核心：每个用户有多个项目，每个项目独立的数据 + 配置
//!
//! Tenant 层级：
//!   - System（root，admin）
//!   - User（个人开发者 / 网文作者）
//!   - Project（用户下的具体项目，如"chudao"、"tjworld"）
//!
//! 路径：
//!   {data_dir}/users/{user_id}/projects/{project_id}/db
//!
//! API token：
//!   - 每个 user 一个 API token；磁盘上只保存 `sha256_hex(token)`（api_token_hash），
//!     明文 `api_token` 只在 create_user 返回值里出现一次（供 CLI / HTTP 一次性展示）。
//!   - 认证用常量时间比较；旧版明文 config 在首次成功认证后自动迁移为哈希。
//!   - `find_user_by_token` 走内存索引（hash → user_id），索引未命中才回退扫描。
//!
//! 安全边界（B-lite / P0-1）：
//!   - user_id / project_id 只能是单个安全路径段（见 crate::ids）。
//!   - 所有基于已有目录的解析都先 canonicalize，再断言仍位于 users/<uid>/projects 下。
//!   - 配置文件权限 0600（unix），用户/项目目录 0700（unix）。

use crate::hash::{constant_time_eq, sha256_hex};
use crate::ids::{validate_id, validate_pair};
use crate::team::{
    ASSIGNABLE_TEAM_ROLES, SHARE_ROLES, SHARE_SUBJECTS, TeamConfig, TeamMember, TeamStore, TenantAuditLog,
};
use anyhow::{Context, Result, bail};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tenant {
    pub user_id: String,
    pub project_id: String,
}

/// 用户配置
///
/// `api_token_hash` 只在磁盘 config 里持久化（由 TenantManager 手工序列化写入），
/// 对 API 响应一律 `skip_serializing`，避免列表/响应泄露哈希。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserConfig {
    pub user_id: String,
    pub email: String,
    pub tier: String, // "free" | "standard" | "pro"
    /// 明文 token。新配置持久化时恒为空字符串；仅在 `create_user` 的返回值里出现一次。
    pub api_token: String,
    /// `sha256_hex(token)`（64 hex）。旧版明文配置加载后为 None，认证成功时迁移。
    #[serde(default, skip_serializing)]
    pub api_token_hash: Option<String>,
    pub created_at: i64,
    pub storage_quota_mb: u64,     // 存储配额
    pub monthly_recall_limit: u64, // 月召回限额
}

impl UserConfig {
    /// 用于列表/日志等对外展示的副本：不含明文 token，也不含哈希。
    pub fn redacted(&self) -> Self {
        let mut c = self.clone();
        c.api_token.clear();
        c.api_token_hash = None;
        c
    }

    /// 该配置是否仍带有旧版明文 token（需要迁移）。
    pub fn has_legacy_plaintext_token(&self) -> bool {
        !self.api_token.is_empty()
    }
}

/// 有效角色（ACL）：owner > admin > editor > reader。
///
/// - 读（recall/recent/stats/get/...) 需要 reader+；
/// - 写（remember/forget/supersede/decay/...) 需要 editor+；
/// - 分享/项目管理（share/member management）需要 admin+。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Reader,
    Editor,
    Admin,
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reader => "reader",
            Self::Editor => "editor",
            Self::Admin => "admin",
            Self::Owner => "owner",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "owner" => Some(Self::Owner),
            "admin" => Some(Self::Admin),
            "editor" => Some(Self::Editor),
            "reader" => Some(Self::Reader),
            _ => None,
        }
    }

    /// Project share grants may only carry reader/editor/admin (never owner).
    pub fn parse_share_role(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "admin" => Some(Self::Admin),
            "editor" => Some(Self::Editor),
            "reader" => Some(Self::Reader),
            _ => None,
        }
    }

    pub fn can_write(self) -> bool {
        self >= Self::Editor
    }

    pub fn can_admin(self) -> bool {
        self >= Self::Admin
    }
}

/// 项目共享授权：`subject` 为 `"user"` 或 `"team"`，`role` 为 reader/editor/admin。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectShare {
    pub subject: String,
    pub id: String,
    pub role: String,
}

/// 项目配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectConfig {
    pub project_id: String,
    pub user_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub created_at: i64,
    /// v2.0 Team/ACL：所属团队（可选）。团队成员的团队角色对项目生效；团队 owner 视为项目 owner。
    #[serde(default)]
    pub team: Option<String>,
    /// v2.0 Team/ACL：显式共享授权（旧 config 无此字段 → 空，兼容）。
    #[serde(default)]
    pub shared_with: Vec<ProjectShare>,
}

/// 租户管理器
pub struct TenantManager {
    data_dir: PathBuf,
    /// token hash → user_id 内存索引。仅加速查找；认证时仍会读取 config 并做常量时间校验。
    token_index: RwLock<HashMap<String, String>>,
    teams: TeamStore,
    audit: TenantAuditLog,
    /// 串行化团队/项目 ACL 配置的读-改-写（成员、分享、项目创建/删除）。
    acl_lock: Mutex<()>,
}

impl TenantManager {
    pub fn new<P: AsRef<Path>>(data_dir: P) -> Self {
        let data_dir = data_dir.as_ref().to_path_buf();
        Self {
            teams: TeamStore::new(&data_dir),
            audit: TenantAuditLog::new(&data_dir),
            data_dir,
            token_index: RwLock::new(HashMap::new()),
            acl_lock: Mutex::new(()),
        }
    }

    /// 数据根目录（同一目录供 `tenants`、`audit`、`teams` 使用）。
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// 团队文档存储（低层 CRUD；带鉴权的操作见 `create_team` 等）。
    pub fn teams(&self) -> &TeamStore {
        &self.teams
    }

    /// 团队/ACL 管理审计日志（`<data>/audit/tenant.jsonl`，hash 链）。
    pub fn tenant_audit(&self) -> &TenantAuditLog {
        &self.audit
    }

    // ── 路径原语 ──────────────────────────────────────────────

    /// `{data_dir}/users` 的规范化绝对路径。
    fn users_root(&self) -> Result<PathBuf> {
        let users = self.data_dir.join("users");
        std::fs::create_dir_all(&users).with_context(|| format!("create users dir: {}", users.display()))?;
        let canon = std::fs::canonicalize(&users).with_context(|| format!("canonicalize {}", users.display()))?;
        Ok(canon)
    }

    /// 校验 user_id 并返回**已存在**的用户目录（canonicalize + 逃逸检查）。
    pub fn try_user_dir(&self, user_id: &str) -> Result<PathBuf> {
        validate_id("user", user_id)?;
        let users_root = self.users_root()?;
        let expected = users_root.join(user_id);
        let canon = std::fs::canonicalize(&expected).with_context(|| format!("user not found: {user_id}"))?;
        if canon != expected {
            bail!("user directory escapes tenant root: {user_id}");
        }
        Ok(canon)
    }

    /// 安全解析项目目录：校验 ID、canonicalize，并确保位于 `users/<uid>/projects/` 下且不是该目录本身。
    pub fn try_project_dir(&self, user_id: &str, project_id: &str) -> Result<PathBuf> {
        validate_pair(user_id, project_id)?;
        let user_dir = self.try_user_dir(user_id)?;
        let projects_dir = user_dir.join("projects");
        let canon_projects = std::fs::canonicalize(&projects_dir)
            .with_context(|| format!("projects dir not found for user: {user_id}"))?;
        if canon_projects != projects_dir {
            bail!("projects directory escapes user root: {user_id}");
        }
        let project_dir = projects_dir.join(project_id);
        let canon = std::fs::canonicalize(&project_dir)
            .with_context(|| format!("project not found: {user_id}/{project_id}"))?;
        // 必须是 projects 下的真实目录：拒绝符号链接/别名（即使目标仍在同一用户目录内）。
        if canon != project_dir {
            bail!("project path escapes tenant root: {user_id}/{project_id}");
        }
        Ok(canon)
    }

    /// 安全解析项目 db 目录：确保 db 目录（若存在）也位于项目目录内。
    pub fn try_project_db_path(&self, user_id: &str, project_id: &str) -> Result<PathBuf> {
        let project_dir = self.try_project_dir(user_id, project_id)?;
        let db = project_dir.join("db");
        if db.exists() {
            let canon = std::fs::canonicalize(&db).with_context(|| format!("canonicalize db dir: {}", db.display()))?;
            if canon != db {
                bail!("project db path escapes project root: {user_id}/{project_id}");
            }
            return Ok(canon);
        }
        Ok(db)
    }

    // ── 配置文件读写（私有权限 / 原子替换）───────────────────

    fn read_user_config_from(&self, user_dir: &Path, expected_user_id: &str) -> Result<UserConfig> {
        let path = user_dir.join("config.json");
        let data = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let cfg: UserConfig = serde_json::from_str(&data).with_context(|| format!("parse {}", path.display()))?;
        if cfg.user_id != expected_user_id {
            bail!("user config mismatch: dir={expected_user_id}, config={}", cfg.user_id);
        }
        Ok(cfg)
    }

    /// 持久化用户配置：`api_token_hash` 手工写回（字段本身 skip_serializing），明文 token 不落盘。
    fn write_user_config(&self, user_dir: &Path, cfg: &UserConfig) -> Result<()> {
        let mut value = serde_json::to_value(cfg)?;
        if let Some(obj) = value.as_object_mut() {
            match &cfg.api_token_hash {
                Some(h) if !h.is_empty() => {
                    obj.insert("api_token_hash".to_string(), serde_json::Value::String(h.clone()));
                }
                _ => {
                    obj.remove("api_token_hash");
                }
            }
        }
        write_json_private(&user_dir.join("config.json"), &value)
    }

    fn write_project_config(&self, project_dir: &Path, cfg: &ProjectConfig) -> Result<()> {
        let value = serde_json::to_value(cfg)?;
        write_json_private(&project_dir.join("config.json"), &value)
    }

    // ── 用户 ────────────────────────────────────────────────

    /// 创建用户。
    ///
    /// - 重复 user_id 直接报错（不会静默轮换已有 token）。
    /// - token 明文只出现在返回值 `api_token` 中一次；磁盘只存 `api_token_hash`。
    pub fn create_user(&self, user_id: &str, email: &str) -> Result<UserConfig> {
        validate_id("user", user_id)?;
        let users_root = self.users_root()?;
        let user_dir = users_root.join(user_id);
        match std::fs::create_dir(&user_dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                bail!("user '{user_id}' already exists");
            }
            Err(e) => return Err(e).with_context(|| format!("create user dir {}", user_dir.display())),
        }
        set_dir_private(&user_dir);

        let token = generate_token();
        let token_hash = sha256_hex(token.as_bytes());
        let cfg = UserConfig {
            user_id: user_id.to_string(),
            email: email.to_string(),
            tier: "free".into(),
            api_token: String::new(),
            api_token_hash: Some(token_hash.clone()),
            created_at: chrono::Utc::now().timestamp(),
            storage_quota_mb: 100,
            monthly_recall_limit: 1000,
        };
        if let Err(e) = self.write_user_config(&user_dir, &cfg) {
            // 回滚刚创建的目录，避免留下半成品用户
            let _ = std::fs::remove_dir_all(&user_dir);
            return Err(e);
        }
        self.token_index.write().insert(token_hash, user_id.to_string());

        let mut returned = cfg;
        returned.api_token = token; // 一次性明文展示
        Ok(returned)
    }

    /// 更新用户配置（配额等）。不改变 token；若传入明文 token 会自动转哈希。
    pub fn save_user(&self, cfg: &UserConfig) -> Result<()> {
        validate_id("user", &cfg.user_id)?;
        let user_dir = self.try_user_dir(&cfg.user_id)?;
        let old = self.read_user_config_from(&user_dir, &cfg.user_id).ok();
        let mut cfg = cfg.clone();
        if cfg.api_token_hash.is_none() && !cfg.api_token.is_empty() {
            cfg.api_token_hash = Some(sha256_hex(cfg.api_token.as_bytes()));
        }
        // 调用方只改配额（未带 token 字段）时保留原有哈希，避免意外清空凭据。
        if cfg.api_token_hash.is_none() {
            cfg.api_token_hash = old.as_ref().and_then(|o| o.api_token_hash.clone());
        }
        cfg.api_token.clear();
        self.write_user_config(&user_dir, &cfg)?;
        let mut index = self.token_index.write();
        if let Some(old_hash) = old.as_ref().and_then(|o| o.api_token_hash.as_ref()) {
            index.remove(old_hash);
        }
        if let Some(new_hash) = cfg.api_token_hash.as_ref() {
            index.insert(new_hash.clone(), cfg.user_id.clone());
        }
        Ok(())
    }

    /// 列出所有用户（内部表示，可能包含待迁移的旧明文 token / hash；对外响应请用 `redacted()`）。
    pub fn list_users(&self) -> Result<Vec<UserConfig>> {
        let users_dir = self.data_dir.join("users");
        if !users_dir.exists() {
            return Ok(Vec::new());
        }
        let users_root = self.users_root()?;
        let mut users = Vec::new();
        for entry in std::fs::read_dir(&users_root)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(user_id) = name.to_str() else { continue };
            if validate_id("user", user_id).is_err() {
                continue;
            }
            let user_dir = entry.path();
            if std::fs::canonicalize(&user_dir).ok().as_deref() != Some(user_dir.as_path()) {
                // 符号链接 / 逃逸入口：不纳入列表
                continue;
            }
            if let Ok(cfg) = self.read_user_config_from(&user_dir, user_id) {
                users.push(cfg);
            }
        }
        users.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        Ok(users)
    }

    /// 获取用户
    pub fn get_user(&self, user_id: &str) -> Result<UserConfig> {
        validate_id("user", user_id)?;
        let user_dir = self.try_user_dir(user_id)?;
        self.read_user_config_from(&user_dir, user_id)
    }

    // ── 项目 ────────────────────────────────────────────────

    /// 创建项目（个人项目，不归属团队）。保留旧签名。
    pub fn create_project(&self, user_id: &str, project_id: &str, name: &str) -> Result<ProjectConfig> {
        self.create_project_for_user(user_id, project_id, name, None)
    }

    /// 创建项目；`team` 非空时要求调用者（= 项目 owner）在该团队中具备 admin+ 角色。
    /// 项目目录仍位于 owner 的 `users/<owner>/projects/` 下。
    pub fn create_project_for_user(
        &self,
        user_id: &str,
        project_id: &str,
        name: &str,
        team: Option<&str>,
    ) -> Result<ProjectConfig> {
        let _guard = self.acl_lock.lock();
        if team.is_some() {
            // 团队归属项目属于 Team+ 功能：无有效 license 时在任何查询前拒绝。
            crate::license::require_team(&crate::license::load_license(&self.data_dir))?;
        }
        let team_id = match team {
            Some(raw) => {
                validate_id("team", raw)?;
                let team_cfg = match self.teams.get_team(raw) {
                    Ok(t) => t,
                    Err(_) => bail!("not_found: team not found: {raw}"),
                };
                let role = match Self::team_role(&team_cfg, user_id) {
                    Some(r) => r,
                    None => bail!("not_found: team not found: {raw}"),
                };
                if !role.can_admin() {
                    bail!("forbidden: team admin role required to create a team project");
                }
                Some(raw.to_string())
            }
            None => None,
        };
        validate_pair(user_id, project_id)?;
        let user_dir = self.try_user_dir(user_id)?;
        let projects_dir = user_dir.join("projects");
        let created_projects_dir = !projects_dir.exists();
        std::fs::create_dir_all(&projects_dir)?;
        if created_projects_dir {
            set_dir_private(&projects_dir);
        }
        let canon_projects = std::fs::canonicalize(&projects_dir)?;
        if canon_projects != projects_dir {
            bail!("projects directory escapes user root: {user_id}");
        }
        let project_dir = projects_dir.join(project_id);
        match std::fs::create_dir(&project_dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                bail!("project '{project_id}' already exists for user '{user_id}'");
            }
            Err(e) => return Err(e).with_context(|| format!("create project dir {}", project_dir.display())),
        }
        set_dir_private(&project_dir);
        let cfg = ProjectConfig {
            project_id: project_id.to_string(),
            user_id: user_id.to_string(),
            name: name.to_string(),
            description: String::new(),
            created_at: chrono::Utc::now().timestamp(),
            team: team_id,
            shared_with: Vec::new(),
        };
        let setup = (|| -> Result<()> {
            self.write_project_config(&project_dir, &cfg)?;
            for sub in ["db", "docs", "cache"] {
                let dir = project_dir.join(sub);
                std::fs::create_dir_all(&dir)?;
                set_dir_private(&dir);
            }
            Ok(())
        })();
        if let Err(e) = setup {
            let _ = std::fs::remove_dir_all(&project_dir);
            return Err(e);
        }
        // 团队归属的项目创建属于团队/ACL 管理审计范围（个人项目不写审计）。
        if let Some(tid) = cfg.team.as_deref()
            && let Err(e) = self.audit.append(
                user_id,
                "project.create",
                &format!("project:{user_id}/{project_id}"),
                serde_json::json!({"team": tid, "owner": user_id}),
            )
        {
            let _ = std::fs::remove_dir_all(&project_dir);
            return Err(e);
        }
        Ok(cfg)
    }

    /// 列出用户的所有项目
    pub fn list_projects(&self, user_id: &str) -> Result<Vec<ProjectConfig>> {
        validate_id("user", user_id)?;
        let user_dir = match self.try_user_dir(user_id) {
            Ok(d) => d,
            Err(_) => return Ok(Vec::new()),
        };
        let projects_dir = user_dir.join("projects");
        if !projects_dir.exists() {
            return Ok(Vec::new());
        }
        let canon_projects = std::fs::canonicalize(&projects_dir)?;
        if canon_projects != projects_dir {
            bail!("projects directory escapes user root: {user_id}");
        }
        let mut projects = Vec::new();
        for entry in std::fs::read_dir(&projects_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(project_id) = name.to_str() else { continue };
            if validate_id("project", project_id).is_err() {
                continue;
            }
            let project_dir = entry.path();
            let Ok(canon) = std::fs::canonicalize(&project_dir) else {
                continue;
            };
            if canon != project_dir {
                continue;
            }
            let path = project_dir.join("config.json");
            if !path.exists() {
                continue;
            }
            if let Ok(data) = std::fs::read_to_string(&path)
                && let Ok(cfg) = serde_json::from_str::<ProjectConfig>(&data)
                && cfg.user_id == user_id
                && cfg.project_id == project_id
            {
                projects.push(cfg);
            }
        }
        projects.sort_by(|a, b| a.project_id.cmp(&b.project_id));
        Ok(projects)
    }

    /// 获取项目
    pub fn get_project(&self, user_id: &str, project_id: &str) -> Result<ProjectConfig> {
        let project_dir = self.try_project_dir(user_id, project_id).context("project not found")?;
        let path = project_dir.join("config.json");
        let data = std::fs::read_to_string(&path).context("project not found")?;
        let cfg: ProjectConfig = serde_json::from_str(&data).context("project config is corrupt")?;
        if cfg.user_id != user_id || cfg.project_id != project_id {
            bail!("project config mismatch: {user_id}/{project_id}");
        }
        Ok(cfg)
    }

    // ── 团队 / ACL（v2.0）────────────────────────────────────

    /// 团队内角色：`team.owner` → owner；成员仅 admin/editor/reader 生效。
    pub fn team_role(team: &TeamConfig, user_id: &str) -> Option<Role> {
        if team.owner == user_id {
            return Some(Role::Owner);
        }
        team.members
            .iter()
            .find(|m| m.user_id == user_id)
            .and_then(|m| match m.role.as_str() {
                "admin" => Some(Role::Admin),
                "editor" => Some(Role::Editor),
                "reader" => Some(Role::Reader),
                _ => None,
            })
    }

    /// 用户对项目的有效角色（项目 owner / team owner / team 成员 / shared_with 取最高）。
    pub fn effective_role(&self, user_id: &str, project: &ProjectConfig) -> Option<Role> {
        let mut best: Option<Role> = None;
        let mut bump = |role: Role| {
            best = Some(match best {
                Some(cur) => cur.max(role),
                None => role,
            });
        };
        if project.user_id == user_id {
            bump(Role::Owner);
        }
        if let Some(team_id) = project.team.as_deref()
            && let Ok(team) = self.teams.get_team(team_id)
            && let Some(role) = Self::team_role(&team, user_id)
        {
            bump(role);
        }
        for share in &project.shared_with {
            let applies = match share.subject.as_str() {
                "user" => share.id == user_id,
                "team" => self
                    .teams
                    .get_team(&share.id)
                    .ok()
                    .and_then(|team| Self::team_role(&team, user_id))
                    .is_some(),
                _ => false,
            };
            if applies && let Some(role) = Role::parse_share_role(&share.role) {
                bump(role);
            }
        }
        best
    }

    /// 扫描所有用户下的所有项目（只读、路径安全校验；跳过符号链接/损坏 config）。
    fn scan_all_projects(&self) -> Result<Vec<ProjectConfig>> {
        let users_root = self.users_root()?;
        let mut projects = Vec::new();
        for user_entry in std::fs::read_dir(&users_root)? {
            let user_entry = user_entry?;
            if !user_entry.file_type()?.is_dir() {
                continue;
            }
            let user_name = user_entry.file_name();
            let Some(uid) = user_name.to_str() else { continue };
            if validate_id("user", uid).is_err() {
                continue;
            }
            let user_dir = user_entry.path();
            if std::fs::canonicalize(&user_dir).ok().as_deref() != Some(user_dir.as_path()) {
                continue;
            }
            let projects_dir = user_dir.join("projects");
            if !projects_dir.exists() {
                continue;
            }
            let Ok(canon_projects) = std::fs::canonicalize(&projects_dir) else {
                continue;
            };
            if canon_projects != projects_dir {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&projects_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let name = entry.file_name();
                let Some(pid) = name.to_str() else { continue };
                if validate_id("project", pid).is_err() {
                    continue;
                }
                let dir = entry.path();
                if std::fs::canonicalize(&dir).ok().as_deref() != Some(dir.as_path()) {
                    continue;
                }
                let path = dir.join("config.json");
                let Ok(data) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(cfg) = serde_json::from_str::<ProjectConfig>(&data) else {
                    continue;
                };
                if cfg.user_id != uid || cfg.project_id != pid {
                    continue;
                }
                projects.push(cfg);
            }
        }
        projects.sort_by(|a, b| a.user_id.cmp(&b.user_id).then_with(|| a.project_id.cmp(&b.project_id)));
        Ok(projects)
    }

    /// 当前用户可访问的全部项目（owned + team + shared），附有效角色。
    pub fn list_accessible_projects(&self, user_id: &str) -> Result<Vec<(ProjectConfig, Role)>> {
        validate_id("user", user_id)?;
        // 无有效 Team+ license 时只列自有项目（team / shared 关系访问被门控）。
        let team_features = crate::license::load_license(&self.data_dir).has_team_features();
        let mut out: Vec<(ProjectConfig, Role)> = self
            .scan_all_projects()?
            .into_iter()
            .filter_map(|p| {
                if !team_features && p.user_id != user_id {
                    return None;
                }
                let role = self.effective_role(user_id, &p)?;
                Some((p, role))
            })
            .collect();
        out.sort_by(|(a, _), (b, _)| a.project_id.cmp(&b.project_id).then_with(|| a.user_id.cmp(&b.user_id)));
        Ok(out)
    }

    /// 按 x-project-id 解析可访问项目：(project, role)。私有项目对未授权用户返回 `None`
    /// （调用方统一映射 404，不泄露项目是否存在）。
    pub fn resolve_project_access(&self, user_id: &str, project_id: &str) -> Result<Option<(ProjectConfig, Role)>> {
        validate_pair(user_id, project_id)?;
        // 1) 自己的项目优先（保持旧行为与 x-project-id 的归属直觉）。
        if let Ok(project) = self.get_project(user_id, project_id)
            && let Some(role) = self.effective_role(user_id, &project)
        {
            return Ok(Some((project, role)));
        }
        // 2) team / shared 项目：确定性选择（owner uid 升序）。
        // 无有效 Team+ license 时，通过 team 关系或 shared_with 获得的非自有项目访问
        // 一律要求 license（API 映射为 402 license_required），不泄露也不放行。
        let team_features = crate::license::load_license(&self.data_dir).has_team_features();
        let candidates: Vec<(ProjectConfig, Role)> = self
            .scan_all_projects()?
            .into_iter()
            .filter(|p| p.project_id == project_id)
            .filter_map(|p| {
                let role = self.effective_role(user_id, &p)?;
                Some((p, role))
            })
            .collect();
        match candidates.into_iter().next() {
            Some((project, role)) => {
                if project.user_id != user_id && !team_features {
                    return Err(crate::license::LicenseGateError::LicenseRequired.into());
                }
                Ok(Some((project, role)))
            }
            None => Ok(None),
        }
    }

    pub fn get_team(&self, team_id: &str) -> Result<TeamConfig> {
        self.teams.get_team(team_id)
    }

    pub fn list_teams(&self) -> Result<Vec<TeamConfig>> {
        self.teams.list_teams()
    }

    /// 当前用户所属团队（owner 或成员）。
    pub fn list_teams_for_user(&self, user_id: &str) -> Result<Vec<TeamConfig>> {
        validate_id("user", user_id)?;
        Ok(self
            .teams
            .list_teams()?
            .into_iter()
            .filter(|t| Self::team_role(t, user_id).is_some())
            .collect())
    }

    /// 团队可见性：成员可见并返回团队内角色；非成员/不存在 → `None`（API 映射 404）。
    pub fn accessible_team(&self, user_id: &str, team_id: &str) -> Result<Option<(TeamConfig, Role)>> {
        validate_id("user", user_id)?;
        validate_id("team", team_id)?;
        let team = match self.teams.get_team(team_id) {
            Ok(t) => t,
            Err(_) => return Ok(None),
        };
        match Self::team_role(&team, user_id) {
            Some(role) => Ok(Some((team, role))),
            None => Ok(None),
        }
    }

    /// 创建团队：创建者为 owner（自动写入 members）。
    pub fn create_team(&self, owner: &str, team_id: Option<&str>, name: &str) -> Result<TeamConfig> {
        let _guard = self.acl_lock.lock();
        let license = crate::license::load_license(&self.data_dir);
        crate::license::require_team(&license)?;
        validate_id("user", owner)?;
        self.try_user_dir(owner)?;
        let name = name.trim();
        if name.is_empty() {
            bail!("bad_request: team name must not be empty");
        }
        if name.len() > 256 {
            bail!("bad_request: team name is too long ({} bytes, max 256)", name.len());
        }
        if name.chars().any(|c| c.is_control()) {
            bail!("bad_request: team name must not contain control characters");
        }
        let team_id = match team_id {
            Some(raw) => {
                validate_id("team", raw)?;
                raw.to_string()
            }
            None => ulid::Ulid::new().to_string(),
        };
        if self.teams.exists(&team_id) {
            bail!("conflict: team '{team_id}' already exists");
        }
        // teams 上限按 data root 下全部团队数计算（含所有 owner）。
        let existing_teams = self.teams.list_teams()?.len();
        crate::license::check_team_count(&license, existing_teams)?;
        let cfg = TeamConfig {
            team_id: team_id.clone(),
            name: name.to_string(),
            owner: owner.to_string(),
            created_at: chrono::Utc::now().timestamp(),
            members: vec![TeamMember {
                user_id: owner.to_string(),
                role: "owner".to_string(),
            }],
        };
        self.teams.create_team(&cfg).map_err(|e| {
            let msg = format!("{e:#}");
            if msg.contains("already exists") {
                anyhow::anyhow!("conflict: {msg}")
            } else {
                e
            }
        })?;
        self.audit.append(
            owner,
            "team.create",
            &format!("team:{team_id}"),
            serde_json::json!({"name": cfg.name, "owner": owner}),
        )?;
        Ok(cfg)
    }

    /// 添加/更新团队成员（owner/admin 可管理；admin 不能授予/修改 admin；owner 不可被改角色）。
    pub fn add_or_update_team_member(
        &self,
        actor: &str,
        team_id: &str,
        target_user: &str,
        role: &str,
    ) -> Result<TeamConfig> {
        let _guard = self.acl_lock.lock();
        let license = crate::license::load_license(&self.data_dir);
        crate::license::require_team(&license)?;
        validate_id("user", actor)?;
        validate_id("team", team_id)?;
        validate_id("user", target_user)?;
        let role = role.trim().to_ascii_lowercase();
        if !ASSIGNABLE_TEAM_ROLES.contains(&role.as_str()) {
            bail!("bad_request: invalid role '{role}'; expected one of {ASSIGNABLE_TEAM_ROLES:?}");
        }
        let mut team = match self.teams.get_team(team_id) {
            Ok(t) => t,
            Err(_) => bail!("not_found: team not found: {team_id}"),
        };
        let actor_role = match Self::team_role(&team, actor) {
            Some(r) => r,
            None => bail!("not_found: team not found: {team_id}"),
        };
        if !actor_role.can_admin() {
            bail!("forbidden: team admin role required to manage members");
        }
        if target_user == team.owner {
            bail!("bad_request: the team owner's role cannot be changed");
        }
        if self.get_user(target_user).is_err() {
            bail!("not_found: user not found: {target_user}");
        }
        let existing = team.members.iter().find(|m| m.user_id == target_user).cloned();
        if actor_role == Role::Admin {
            if role == "admin" {
                bail!("forbidden: admin cannot grant the admin role");
            }
            if let Some(m) = &existing
                && m.role == "admin"
            {
                bail!("forbidden: admin cannot modify another admin member");
            }
        }
        // seats 上限按单团队成员总数（含 owner）计算；更新既有成员不占新席位。
        crate::license::check_seat_count(&license, team.members.len(), existing.is_none())?;
        let previous = existing.as_ref().map(|m| m.role.clone());
        match existing {
            Some(_) => {
                if let Some(m) = team.members.iter_mut().find(|m| m.user_id == target_user) {
                    m.role = role.clone();
                }
            }
            None => team.members.push(TeamMember {
                user_id: target_user.to_string(),
                role: role.clone(),
            }),
        }
        self.teams.save_team(&team)?;
        let action = if previous.is_some() {
            "team.member.update"
        } else {
            "team.member.add"
        };
        self.audit.append(
            actor,
            action,
            &format!("team:{team_id}"),
            serde_json::json!({
                "user_id": target_user,
                "role": role,
                "previous_role": previous,
            }),
        )?;
        Ok(team)
    }

    /// 移除团队成员（owner/admin；owner 不可移除；admin 不能移除其他 admin；允许 admin 自移除）。
    pub fn remove_team_member(&self, actor: &str, team_id: &str, target_user: &str) -> Result<TeamConfig> {
        let _guard = self.acl_lock.lock();
        validate_id("user", actor)?;
        validate_id("team", team_id)?;
        validate_id("user", target_user)?;
        let mut team = match self.teams.get_team(team_id) {
            Ok(t) => t,
            Err(_) => bail!("not_found: team not found: {team_id}"),
        };
        let actor_role = match Self::team_role(&team, actor) {
            Some(r) => r,
            None => bail!("not_found: team not found: {team_id}"),
        };
        if !actor_role.can_admin() {
            bail!("forbidden: team admin role required to manage members");
        }
        if target_user == team.owner {
            bail!("forbidden: the team owner cannot be removed");
        }
        let Some(pos) = team.members.iter().position(|m| m.user_id == target_user) else {
            bail!("not_found: team member not found: {target_user}");
        };
        let previous = team.members[pos].role.clone();
        if actor_role == Role::Admin && target_user != actor && previous == "admin" {
            bail!("forbidden: admin cannot remove another admin member");
        }
        team.members.remove(pos);
        self.teams.save_team(&team)?;
        self.audit.append(
            actor,
            "team.member.remove",
            &format!("team:{team_id}"),
            serde_json::json!({"user_id": target_user, "previous_role": previous}),
        )?;
        Ok(team)
    }

    /// 删除团队（owner/admin）。引用该团队的项目会被解除团队归属（项目保留在各自 owner 目录）。
    /// 返回 (删除的团队, 被解除归属的项目列表 `owner/project`)。
    pub fn delete_team(&self, actor: &str, team_id: &str) -> Result<(TeamConfig, Vec<String>)> {
        let _guard = self.acl_lock.lock();
        validate_id("user", actor)?;
        validate_id("team", team_id)?;
        let team = match self.teams.get_team(team_id) {
            Ok(t) => t,
            Err(_) => bail!("not_found: team not found: {team_id}"),
        };
        let actor_role = match Self::team_role(&team, actor) {
            Some(r) => r,
            None => bail!("not_found: team not found: {team_id}"),
        };
        if !actor_role.can_admin() {
            bail!("forbidden: team admin role required to delete the team");
        }
        let mut unlinked = Vec::new();
        let mut removed_team_shares = Vec::new();
        for mut project in self.scan_all_projects()? {
            let mut changed = false;
            if project.team.as_deref() == Some(team_id) {
                project.team = None;
                unlinked.push(format!("{}/{}", project.user_id, project.project_id));
                changed = true;
            }
            // 同时清理指向该团队的分享授权，避免团队 ID 复用后旧 share 意外生效。
            let before = project.shared_with.len();
            project
                .shared_with
                .retain(|s| !(s.subject == "team" && s.id == team_id));
            if project.shared_with.len() != before {
                removed_team_shares.push(format!("{}/{}", project.user_id, project.project_id));
                changed = true;
            }
            if changed {
                self.write_project_cfg(&project)?;
            }
        }
        self.teams.delete_team(team_id)?;
        self.audit.append(
            actor,
            "team.delete",
            &format!("team:{team_id}"),
            serde_json::json!({
                "name": team.name,
                "owner": team.owner,
                "unlinked_projects": unlinked,
                "removed_team_shares": removed_team_shares,
            }),
        )?;
        Ok((team, unlinked))
    }

    fn write_project_cfg(&self, project: &ProjectConfig) -> Result<()> {
        let dir = self.try_project_dir(&project.user_id, &project.project_id)?;
        self.write_project_config(&dir, project)
    }

    /// 添加/更新项目分享（project admin+）。返回更新后的项目与 share。
    pub fn add_project_share(
        &self,
        actor: &str,
        project_id: &str,
        subject: &str,
        subject_id: &str,
        role: &str,
    ) -> Result<(ProjectConfig, ProjectShare)> {
        let _guard = self.acl_lock.lock();
        crate::license::require_team(&crate::license::load_license(&self.data_dir))?;
        validate_id("user", actor)?;
        let Some((mut project, actor_role)) = self.resolve_project_access(actor, project_id)? else {
            bail!("not_found: project not found: {project_id}");
        };
        if !actor_role.can_admin() {
            bail!("forbidden: project admin role required to manage sharing");
        }
        let subject = subject.trim().to_ascii_lowercase();
        if !SHARE_SUBJECTS.contains(&subject.as_str()) {
            bail!("bad_request: invalid share subject '{subject}'; expected 'user' or 'team'");
        }
        validate_id(&subject, subject_id).map_err(|e| anyhow::anyhow!("bad_request: {e}"))?;
        let role = role.trim().to_ascii_lowercase();
        if !SHARE_ROLES.contains(&role.as_str()) {
            bail!("bad_request: invalid share role '{role}'; expected one of {SHARE_ROLES:?}");
        }
        if subject == "user" {
            if self.get_user(subject_id).is_err() {
                bail!("not_found: user not found: {subject_id}");
            }
        } else if self.teams.get_team(subject_id).is_err() {
            bail!("not_found: team not found: {subject_id}");
        }
        let existing = project
            .shared_with
            .iter()
            .find(|s| s.subject == subject && s.id == subject_id)
            .cloned();
        let previous_role = existing.as_ref().map(|s| s.role.clone());
        match existing {
            Some(_) => {
                if let Some(s) = project
                    .shared_with
                    .iter_mut()
                    .find(|s| s.subject == subject && s.id == subject_id)
                {
                    s.role = role.clone();
                }
            }
            None => project.shared_with.push(ProjectShare {
                subject: subject.clone(),
                id: subject_id.to_string(),
                role: role.clone(),
            }),
        }
        self.write_project_cfg(&project)?;
        let action = if previous_role.is_some() {
            "project.share.update"
        } else {
            "project.share.add"
        };
        self.audit.append(
            actor,
            action,
            &format!("project:{}/{}", project.user_id, project.project_id),
            serde_json::json!({
                "subject": subject,
                "id": subject_id,
                "role": role,
                "previous_role": previous_role,
            }),
        )?;
        let share = ProjectShare {
            subject,
            id: subject_id.to_string(),
            role,
        };
        Ok((project, share))
    }

    /// 列出项目分享（project admin+）。
    pub fn list_project_shares(&self, actor: &str, project_id: &str) -> Result<(ProjectConfig, Role)> {
        crate::license::require_team(&crate::license::load_license(&self.data_dir))?;
        let Some((project, actor_role)) = self.resolve_project_access(actor, project_id)? else {
            bail!("not_found: project not found: {project_id}");
        };
        if !actor_role.can_admin() {
            bail!("forbidden: project admin role required to view sharing");
        }
        Ok((project, actor_role))
    }

    /// 撤销项目分享（project admin+）。返回更新后的项目。
    pub fn remove_project_share(
        &self,
        actor: &str,
        project_id: &str,
        subject: &str,
        subject_id: &str,
    ) -> Result<ProjectConfig> {
        let _guard = self.acl_lock.lock();
        crate::license::require_team(&crate::license::load_license(&self.data_dir))?;
        validate_id("user", actor)?;
        let Some((mut project, actor_role)) = self.resolve_project_access(actor, project_id)? else {
            bail!("not_found: project not found: {project_id}");
        };
        if !actor_role.can_admin() {
            bail!("forbidden: project admin role required to manage sharing");
        }
        let subject = subject.trim().to_ascii_lowercase();
        if !SHARE_SUBJECTS.contains(&subject.as_str()) {
            bail!("bad_request: invalid share subject '{subject}'; expected 'user' or 'team'");
        }
        let Some(pos) = project
            .shared_with
            .iter()
            .position(|s| s.subject == subject && s.id == subject_id)
        else {
            bail!("not_found: share not found: {subject}/{subject_id}");
        };
        let removed = project.shared_with.remove(pos);
        self.write_project_cfg(&project)?;
        self.audit.append(
            actor,
            "project.share.remove",
            &format!("project:{}/{}", project.user_id, project.project_id),
            serde_json::json!({"subject": removed.subject, "id": removed.id, "role": removed.role}),
        )?;
        Ok(project)
    }

    // ── Token 查找 / 迁移 ────────────────────────────────────

    fn token_matches(user: &UserConfig, token: &str, token_hash: &str) -> bool {
        match user.api_token_hash.as_deref() {
            Some(h) if !h.is_empty() => constant_time_eq(h.as_bytes(), token_hash.as_bytes()),
            _ => {
                // 旧版明文配置：常量时间比较 token 本身
                !user.api_token.is_empty() && constant_time_eq(user.api_token.as_bytes(), token.as_bytes())
            }
        }
    }

    /// 旧明文配置在成功认证后迁移为哈希存储；失败只告警，不影响本次认证。
    fn migrate_legacy_token(&self, user: &UserConfig, token_hash: &str) -> UserConfig {
        let hash = user
            .api_token_hash
            .clone()
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| token_hash.to_string());
        let mut updated = user.clone();
        updated.api_token.clear();
        updated.api_token_hash = Some(hash.clone());
        match self.save_user(&updated) {
            Ok(()) => updated,
            Err(e) => {
                eprintln!("warn: failed to migrate plaintext token for user {}: {e}", user.user_id);
                user.clone()
            }
        }
    }

    /// 通过 API token 找到用户。
    ///
    /// 走 `token_index`（sha256 → user_id）快速路径；未命中时扫描全部用户并重建索引。
    /// 认证始终对 token 哈希做常量时间比较；旧明文配置成功认证后自动迁移。
    pub fn find_user_by_token(&self, token: &str) -> Result<UserConfig> {
        if token.is_empty() {
            bail!("invalid api token");
        }
        let token_hash = sha256_hex(token.as_bytes());

        // 快速路径：索引命中
        let indexed_uid = self.token_index.read().get(&token_hash).cloned();
        if let Some(uid) = indexed_uid {
            if let Ok(user) = self.get_user(&uid)
                && Self::token_matches(&user, token, &token_hash)
            {
                if user.api_token_hash.is_none() || !user.api_token.is_empty() {
                    return Ok(self.migrate_legacy_token(&user, &token_hash));
                }
                return Ok(user);
            }
            // 索引过期（用户被删除/替换）：移除后走慢路径
            self.token_index.write().remove(&token_hash);
        }

        // 慢路径：扫描所有用户，同时刷新索引
        let users = self.list_users()?;
        let mut rebuilt: Vec<(String, String)> = Vec::new();
        let mut matched: Option<UserConfig> = None;
        for user in &users {
            let hash = user.api_token_hash.clone().filter(|h| !h.is_empty()).or_else(|| {
                if user.has_legacy_plaintext_token() {
                    Some(sha256_hex(user.api_token.as_bytes()))
                } else {
                    None
                }
            });
            if let Some(h) = &hash {
                rebuilt.push((h.clone(), user.user_id.clone()));
            }
            if matched.is_none() && Self::token_matches(user, token, &token_hash) {
                matched = Some(user.clone());
            }
        }
        if !rebuilt.is_empty() {
            let mut index = self.token_index.write();
            for (h, uid) in rebuilt {
                index.insert(h, uid);
            }
        }
        match matched {
            Some(user) => {
                if user.api_token_hash.is_none() || !user.api_token.is_empty() {
                    Ok(self.migrate_legacy_token(&user, &token_hash))
                } else {
                    Ok(user)
                }
            }
            None => bail!("invalid api token"),
        }
    }

    /// 获取项目数据目录（兼容旧签名；非法 ID 返回安全的不存在路径，合法 ID 走安全解析，不存在时回退为校验后的期望路径）。
    pub fn project_db_path(&self, user_id: &str, project_id: &str) -> PathBuf {
        if validate_pair(user_id, project_id).is_err() {
            return self
                .data_dir
                .join("users")
                .join("__invalid__")
                .join("invalid")
                .join("db");
        }
        match self.try_project_db_path(user_id, project_id) {
            Ok(p) => p,
            Err(_) => self
                .data_dir
                .join("users")
                .join(user_id)
                .join("projects")
                .join(project_id)
                .join("db"),
        }
    }

    /// 用户目录（兼容旧签名；非法 ID 返回安全的不存在路径）。
    pub fn user_dir(&self, user_id: &str) -> PathBuf {
        if validate_id("user", user_id).is_err() {
            return self.data_dir.join("users").join("__invalid__");
        }
        self.data_dir.join("users").join(user_id)
    }
}

/// 生成 token — uses OS CSPRNG via rand::rng()
fn generate_token() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    let a: u64 = rng.random();
    let b: u64 = rng.random();
    format!("tk_{:016x}_{:016x}", a, b)
}

// ── 私有权限 / 原子写 ───────────────────────────────────────

pub(crate) fn write_json_private(path: &Path, value: &serde_json::Value) -> Result<()> {
    let content = serde_json::to_string_pretty(value)?;
    let tmp = path.with_extension(format!("json.tmp-{}", ulid::Ulid::new()));
    if let Err(e) = write_file_private(&tmp, content.as_bytes()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("rename config into {}", path.display()));
    }
    Ok(())
}

pub(crate) fn write_file_private(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("open {} for write", path.display()))?;
        f.write_all(bytes)?;
        f.flush()?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

pub(crate) fn set_dir_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempdir::TempDir;

    #[test]
    fn create_user_and_project() {
        let dir = TempDir::new("taodb-tenant-test").unwrap();
        let mgr = TenantManager::new(dir.path());
        let user = mgr.create_user("alice", "alice@example.com").unwrap();
        assert!(!user.api_token.is_empty());
        assert!(user.api_token_hash.is_some());

        let proj = mgr.create_project("alice", "chudao", "触道归墟").unwrap();
        assert_eq!(proj.project_id, "chudao");

        let projects = mgr.list_projects("alice").unwrap();
        assert_eq!(projects.len(), 1);

        let found = mgr.find_user_by_token(&user.api_token).unwrap();
        assert_eq!(found.user_id, "alice");

        let db_path = mgr.project_db_path("alice", "chudao");
        assert!(db_path.to_string_lossy().contains("chudao"));
        println!("✓ 多用户+多项目隔离工作");
    }

    #[test]
    fn tenant_isolation() {
        let dir = TempDir::new("taodb-tenant-iso").unwrap();
        let mgr = TenantManager::new(dir.path());
        mgr.create_user("alice", "alice@x.com").unwrap();
        mgr.create_user("bob", "bob@x.com").unwrap();

        mgr.create_project("alice", "p1", "P1").unwrap();
        mgr.create_project("bob", "p2", "P2").unwrap();

        // alice 看不到 bob 的项目
        let alice_projects = mgr.list_projects("alice").unwrap();
        let bob_projects = mgr.list_projects("bob").unwrap();
        assert_eq!(alice_projects.len(), 1);
        assert_eq!(bob_projects.len(), 1);
        assert_eq!(alice_projects[0].project_id, "p1");
        assert_eq!(bob_projects[0].project_id, "p2");
        println!("✓ 租户隔离：alice 看不到 bob 的项目");
    }

    #[test]
    fn duplicate_user_errors_and_does_not_rotate_token() {
        let dir = TempDir::new("taodb-tenant-dup").unwrap();
        let mgr = TenantManager::new(dir.path());
        let first = mgr.create_user("alice", "alice@x.com").unwrap();
        let token = first.api_token.clone();
        let err = mgr.create_user("alice", "other@x.com").unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        // 旧 token 仍可认证，且未被轮换
        let found = mgr.find_user_by_token(&token).unwrap();
        assert_eq!(found.user_id, "alice");
        assert_eq!(mgr.get_user("alice").unwrap().email, "alice@x.com");
    }

    #[test]
    fn token_is_stored_hashed_and_plaintext_is_not_persisted() {
        let dir = TempDir::new("taodb-tenant-hash").unwrap();
        let mgr = TenantManager::new(dir.path());
        let user = mgr.create_user("alice", "alice@x.com").unwrap();
        let token = user.api_token.clone();
        let expected_hash = sha256_hex(token.as_bytes());
        assert_eq!(expected_hash.len(), 64);

        let raw = std::fs::read_to_string(mgr.user_dir("alice").join("config.json")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["api_token"], "");
        assert_eq!(value["api_token_hash"], expected_hash);
        assert!(!raw.contains(&token), "plaintext token must not be on disk");

        // 重新构造 manager（空索引）后仍能通过哈希查找
        let mgr2 = TenantManager::new(dir.path());
        let found = mgr2.find_user_by_token(&token).unwrap();
        assert_eq!(found.user_id, "alice");
        assert!(mgr2.find_user_by_token("tk_wrong").is_err());

        // 对外 JSON 不泄露哈希
        let serialized = serde_json::to_string(&found).unwrap();
        assert!(!serialized.contains("api_token_hash"));
        assert!(!serialized.contains(&expected_hash));
        let redacted = serde_json::to_string(&found.redacted()).unwrap();
        assert!(!redacted.contains(&token));
        assert!(!redacted.contains("api_token_hash"));
    }

    #[test]
    fn legacy_plaintext_config_is_migrated_on_successful_auth() {
        let dir = TempDir::new("taodb-tenant-legacy").unwrap();
        let mgr = TenantManager::new(dir.path());
        mgr.create_user("alice", "alice@x.com").unwrap();
        // 手工写回旧版明文配置
        let legacy_token = "tk_legacy_plaintext_token";
        let cfg_path = mgr.user_dir("alice").join("config.json");
        let legacy = serde_json::json!({
            "user_id": "alice",
            "email": "alice@x.com",
            "tier": "free",
            "api_token": legacy_token,
            "created_at": 1700000000,
            "storage_quota_mb": 100,
            "monthly_recall_limit": 1000
        });
        std::fs::write(&cfg_path, serde_json::to_string_pretty(&legacy).unwrap()).unwrap();
        assert!(mgr.get_user("alice").unwrap().api_token_hash.is_none());

        let found = mgr.find_user_by_token(legacy_token).unwrap();
        assert_eq!(found.user_id, "alice");
        // 磁盘已迁移：明文清空、哈希落盘
        let raw = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(!raw.contains(legacy_token), "plaintext must be removed after migration");
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["api_token"], "");
        assert_eq!(value["api_token_hash"], sha256_hex(legacy_token.as_bytes()));
        // 迁移后旧 token 仍可认证（新 manager 验证哈希路径）
        let mgr2 = TenantManager::new(dir.path());
        assert_eq!(mgr2.find_user_by_token(legacy_token).unwrap().user_id, "alice");
        assert!(mgr2.find_user_by_token("tk_wrong").is_err());
    }

    #[test]
    fn ids_are_validated_and_duplicate_project_rejected() {
        let dir = TempDir::new("taodb-tenant-ids").unwrap();
        let mgr = TenantManager::new(dir.path());
        assert!(mgr.create_user("../bob", "b@x.com").is_err());
        assert!(mgr.create_user("alice", "a@x.com").is_ok());
        assert!(mgr.create_project("alice", "../bob", "x").is_err());
        assert!(mgr.create_project("alice", "p1", "P1").is_ok());
        let err = mgr.create_project("alice", "p1", "again").unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert!(mgr.get_project("alice", "../bob").is_err());
        assert!(mgr.list_projects("../bob").is_err());
        // 不存在的用户不能建项目
        assert!(mgr.create_project("nobody", "p1", "P1").is_err());
        // 安全路径仍在 users/alice/projects 下
        let db = mgr.try_project_db_path("alice", "p1").unwrap();
        assert!(db.ends_with("p1/db"), "{}", db.display());
        assert!(db.starts_with(std::fs::canonicalize(dir.path().join("users")).unwrap()));
    }

    #[test]
    fn save_user_updates_quota_without_losing_hash() {
        let dir = TempDir::new("taodb-tenant-save").unwrap();
        let mgr = TenantManager::new(dir.path());
        let created = mgr.create_user("alice", "a@x.com").unwrap();
        let token = created.api_token.clone();
        let mut cfg = mgr.get_user("alice").unwrap();
        cfg.storage_quota_mb = 5;
        cfg.monthly_recall_limit = 2;
        mgr.save_user(&cfg).unwrap();
        let reloaded = mgr.get_user("alice").unwrap();
        assert_eq!(reloaded.storage_quota_mb, 5);
        assert_eq!(reloaded.monthly_recall_limit, 2);
        assert!(reloaded.api_token_hash.is_some());
        assert!(reloaded.api_token.is_empty());
        let mgr2 = TenantManager::new(dir.path());
        assert_eq!(mgr2.find_user_by_token(&token).unwrap().user_id, "alice");
    }

    #[test]
    fn legacy_user_without_projects_dir_still_lists_empty() {
        let dir = TempDir::new("taodb-tenant-legacy-proj").unwrap();
        let mgr = TenantManager::new(dir.path());
        let user = mgr.create_user("alice", "a@x.com").unwrap();
        std::fs::remove_dir_all(mgr.user_dir("alice").join("projects")).ok();
        assert!(mgr.list_projects("alice").unwrap().is_empty());
        // 仍可创建项目
        assert!(mgr.create_project("alice", "p1", "P1").is_ok());
        assert_eq!(mgr.list_projects("alice").unwrap().len(), 1);
        let _ = user;
    }

    #[cfg(unix)]
    #[test]
    fn config_files_are_private_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("taodb-tenant-perm").unwrap();
        let mgr = TenantManager::new(dir.path());
        mgr.create_user("alice", "a@x.com").unwrap();
        mgr.create_project("alice", "p1", "P1").unwrap();
        let user_cfg = mgr.user_dir("alice").join("config.json");
        let mode = std::fs::metadata(&user_cfg).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "user config mode: {mode:o}");
        let project_cfg = std::fs::canonicalize(mgr.try_project_dir("alice", "p1").unwrap())
            .unwrap()
            .join("config.json");
        let mode = std::fs::metadata(&project_cfg).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "project config mode: {mode:o}");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_project_escaping_tenant_root_is_rejected() {
        let dir = TempDir::new("taodb-tenant-symlink").unwrap();
        let mgr = TenantManager::new(dir.path());
        mgr.create_user("alice", "a@x.com").unwrap();
        mgr.create_user("bob", "b@x.com").unwrap();
        mgr.create_project("bob", "secret", "S").unwrap();
        let bob_project = mgr.try_project_dir("bob", "secret").unwrap();
        let alice_projects = mgr.try_user_dir("alice").unwrap().join("projects");
        std::fs::create_dir_all(&alice_projects).unwrap();
        std::os::unix::fs::symlink(&bob_project, alice_projects.join("leak")).unwrap();
        assert!(mgr.try_project_dir("alice", "leak").is_err());
        assert!(mgr.try_project_db_path("alice", "leak").is_err());
        assert!(mgr.get_project("alice", "leak").is_err());
        let listed = mgr.list_projects("alice").unwrap();
        assert!(listed.iter().all(|p| p.project_id != "leak"));
        // bob 数据不受影响
        assert!(mgr.get_project("bob", "secret").is_ok());
    }

    #[test]
    fn legacy_project_config_without_acl_fields_loads_and_stays_private() {
        let dir = TempDir::new("taodb-tenant-legacy-acl").unwrap();
        let mgr = TenantManager::new(dir.path());
        mgr.create_user("alice", "a@x.com").unwrap();
        mgr.create_user("bob", "b@x.com").unwrap();
        mgr.create_project("alice", "p1", "P1").unwrap();
        // 写回 v1.21 旧 config：没有 team / shared_with 字段（serde default 兼容）
        let pdir = mgr.try_project_dir("alice", "p1").unwrap();
        let legacy = serde_json::json!({
            "project_id": "p1",
            "user_id": "alice",
            "name": "P1",
            "description": "",
            "created_at": 1700000000
        });
        std::fs::write(pdir.join("config.json"), serde_json::to_string_pretty(&legacy).unwrap()).unwrap();
        let loaded = mgr.get_project("alice", "p1").unwrap();
        assert_eq!(loaded.project_id, "p1");
        assert_eq!(loaded.team, None);
        assert!(loaded.shared_with.is_empty());
        assert_eq!(mgr.effective_role("alice", &loaded), Some(Role::Owner));
        assert_eq!(mgr.effective_role("bob", &loaded), None);
        assert!(mgr.resolve_project_access("bob", "p1").unwrap().is_none());
        assert!(mgr.list_accessible_projects("bob").unwrap().is_empty());
        let listed = mgr.list_accessible_projects("alice").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].1, Role::Owner);
        // 旧 config 上的 ACL 写操作会写入新字段且保留旧字段
        // 分享属于 Team+ 功能：在测试数据根写入一份 team license。
        let key = crate::license::sign_for_test(&crate::license::Payload::team("Test Team", None, None, 0, None));
        std::fs::write(dir.path().join("license.key"), format!("{key}\n")).unwrap();
        let (updated, share) = mgr.add_project_share("alice", "p1", "user", "bob", "reader").unwrap();
        assert_eq!(share.role, "reader");
        assert_eq!(mgr.effective_role("bob", &updated), Some(Role::Reader));
        let reloaded = mgr.get_project("alice", "p1").unwrap();
        assert_eq!(reloaded.shared_with.len(), 1);
        assert_eq!(reloaded.description, "");
    }
}
