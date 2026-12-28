//! HTTP API
//!
//! POST   /v1/memories                     — 写入记忆（text 或完整 Memory）
//! DELETE /v1/memories/:memory_id          — 删除记忆（级联）
//! POST   /v1/memories/:memory_id/supersede— 取代记忆（原子）
//! POST   /v1/recall                       — 多维召回
//! POST   /v1/recall/constraints           — 约束层召回
//! POST   /v1/recall/sensory               — 感官触发召回
//! POST   /v1/recall/narrative             — 叙事时空召回
//! GET    /v1/recent                       — 最近记忆
//! POST   /v1/decay                        — 叙事锚点衰减
//! GET    /v1/stats                        — 统计
//! POST   /v1/users                        — 创建用户（admin）
//! GET    /v1/users                        — 列出用户（admin）
//! POST   /v1/projects                     — 创建项目
//! GET    /v1/projects                     — 列出项目
//! GET    /v1/projects/:project_id         — 获取项目
//! GET    /health                          — 健康检查（无需鉴权）
//!
//! 错误统一为 JSON `{ "ok": false, "error": "...", "code": "..." }` + 正确 HTTP 状态码。
//! 认证：`Authorization: Bearer <token>` 或 `x-api-token: <token>`；项目：`x-project-id: <project_id>`。
//! 项目必须已存在（不再自动创建）。

use crate::brief::BriefRequest;
use crate::hash::{constant_time_eq, sha256_hex};
use crate::ids::validate_id;
use crate::license::{LicenseGateError, LicenseStatus};
use crate::model::{
    BodyState, Event, Memory, MemoryType, NarrativeRecallRequest, Order, Query, RecallWindow, SpatialCoord,
};
use crate::pipeline::RecallRequestV2;
use crate::schema::{
    AnchorV2, ConsolidateOptions, LinkV2, ProvenanceV2, RecordEnvelope, RememberOptions, RetentionV2, RetireMode,
    RetireOutcome, ScopeV2, SupersedeOptions, SupersedeOutcome, TimelineDef, WriteResult, now_ns,
};
use crate::store::Store;
use crate::team::TeamConfig;
use crate::tenant::{ProjectConfig, Role, TenantManager, UserConfig};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query as AxumQuery, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

// ── 限制常量 ────────────────────────────────────────────────

pub const DEFAULT_RATE_LIMIT_PER_MIN: u32 = 600;
pub const DEFAULT_MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_STORE_LRU_CAPACITY: usize = 32;
const MAX_CHAPTER_SPAN: usize = 1000;
const MAX_CONTAINER_BYTES: usize = 256;
const MAX_EVENTS: usize = 256;
const MAX_TOTAL_TEXT_BYTES: usize = 256 * 1024;
const MAX_STRING_FIELD_BYTES: usize = 1024;
const MAX_CHAPTER_INDEX_BYTES: usize = 128;
const MAX_REASON_BYTES: usize = 8192;
const MAX_EMAIL_BYTES: usize = 320;
const MAX_NAME_BYTES: usize = 256;
const MAX_QUERY_BYTES: usize = 64 * 1024;
const MAX_RELATED_ITEMS: usize = 64;
/// ±4e18 ns ≈ 126 年，足以覆盖叙事/历史时间，同时保证 `time - anchor` 不会 i64 溢出。
const MAX_ABS_TIME_NS: i64 = 4_000_000_000_000_000_000;
const RATE_WINDOW: Duration = Duration::from_secs(60);

// ── 运行限制 ────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ApiLimits {
    /// 每 token 每分钟请求数；0 = 关闭限流。
    pub rate_limit_per_min: u32,
    /// 请求体上限（DefaultBodyLimit）。
    pub max_body_bytes: usize,
    /// 每个 (user, project) 的 Store 打开缓存容量（LRU）。
    pub store_lru_capacity: usize,
}

impl Default for ApiLimits {
    fn default() -> Self {
        let rate = std::env::var("TAODB_RATE_LIMIT_PER_MIN")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(DEFAULT_RATE_LIMIT_PER_MIN);
        let cap = std::env::var("TAODB_STORE_LRU_CAPACITY")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_STORE_LRU_CAPACITY);
        Self {
            rate_limit_per_min: rate,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            store_lru_capacity: cap,
        }
    }
}

// ── 统一错误 ────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry_after: Option<u64>,
    /// Optional extra top-level JSON fields merged into the error envelope (e.g. `limit`).
    extra: Option<Value>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
            extra: None,
        }
    }
    fn bad_request(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", msg)
    }
    fn unauthorized(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", msg)
    }
    fn forbidden(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", msg)
    }
    fn not_found(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", msg)
    }
    fn conflict(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", msg)
    }
    fn payload_too_large(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", msg)
    }
    fn unprocessable(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_json", msg)
    }
    fn too_many_requests(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", msg)
    }
    fn recall_quota_exceeded(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "recall_quota_exceeded", msg)
    }
    fn storage_quota_exceeded(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "storage_quota_exceeded", msg)
    }
    /// Team/Enterprise feature used without a valid paid license (HTTP 402).
    fn license_required() -> Self {
        Self::new(
            StatusCode::PAYMENT_REQUIRED,
            "license_required",
            "team_features_require_license",
        )
    }
    /// Valid Team/Enterprise license, but a `teams`/`seats` cap would be exceeded (HTTP 402).
    fn license_limit_exceeded(kind: &str, max: u32, current: u32) -> Self {
        Self {
            status: StatusCode::PAYMENT_REQUIRED,
            code: "license_limit_exceeded",
            message: "license_limit_exceeded".to_string(),
            retry_after: None,
            extra: Some(json!({"limit": {"kind": kind, "max": max, "current": current}})),
        }
    }
    fn internal(context: impl AsRef<str>, detail: impl std::fmt::Display) -> Self {
        eprintln!("[taodb-api] internal error ({}): {detail}", context.as_ref());
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "internal server error",
        )
    }
    fn with_retry_after(mut self, secs: u64) -> Self {
        self.retry_after = Some(secs);
        self
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {}", self.status, self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({"ok": false, "error": self.message, "code": self.code});
        if let Some(Value::Object(extra)) = self.extra {
            for (key, value) in extra {
                body[key] = value;
            }
        }
        let mut resp = (self.status, Json(body)).into_response();
        if let Some(secs) = self.retry_after
            && let Ok(v) = HeaderValue::from_str(&secs.to_string())
        {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        resp
    }
}

fn json_rejection(rej: JsonRejection) -> ApiError {
    let status = rej.status();
    let detail = rej.body_text();
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::payload_too_large("request body exceeds the configured size limit")
    } else if status == StatusCode::UNSUPPORTED_MEDIA_TYPE {
        ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "expected request with Content-Type: application/json",
        )
    } else {
        ApiError::unprocessable(format!("invalid JSON body: {detail}"))
    }
}

fn query_rejection(rej: QueryRejection) -> ApiError {
    ApiError::bad_request(format!("invalid query string: {}", rej.body_text()))
}

// ── 简单限流器（固定 60s 窗口，每 token 一个桶）──────────────

#[derive(Clone, Copy)]
struct RateBucket {
    window_start: Instant,
    count: u32,
}

struct RateLimiter {
    limit_per_min: u32,
    buckets: Mutex<HashMap<String, RateBucket>>,
}

impl RateLimiter {
    fn new(limit_per_min: u32) -> Self {
        Self {
            limit_per_min,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Ok = 放行；Err(retry_after_secs) = 429。
    fn check(&self, key: &str) -> Result<(), u64> {
        if self.limit_per_min == 0 {
            return Ok(());
        }
        let now = Instant::now();
        let mut buckets = self.buckets.lock();
        if buckets.len() > 4096 {
            buckets.retain(|_, b| now.duration_since(b.window_start) < RATE_WINDOW);
        }
        let entry = buckets.entry(key.to_string()).or_insert(RateBucket {
            window_start: now,
            count: 0,
        });
        if now.duration_since(entry.window_start) >= RATE_WINDOW {
            entry.window_start = now;
            entry.count = 0;
        }
        if entry.count >= self.limit_per_min {
            let elapsed = now.duration_since(entry.window_start);
            let retry_after = RATE_WINDOW.saturating_sub(elapsed).as_secs().max(1);
            return Err(retry_after);
        }
        entry.count += 1;
        Ok(())
    }
}

// ── Store LRU 缓存 ──────────────────────────────────────────

struct StoreSlot {
    store: Arc<Store>,
    last_used: u64,
}

struct StoreCache {
    map: HashMap<(String, String), StoreSlot>,
    tick: u64,
    capacity: usize,
}

impl StoreCache {
    fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            capacity: capacity.max(1),
        }
    }
}

// ── 状态 ────────────────────────────────────────────────────

#[derive(Clone)]
pub struct ApiState {
    pub tenants: Arc<TenantManager>,
    pub admin_token: String,
    pub limits: ApiLimits,
    /// Data root used for `<data-root>/license.key` discovery (derived from `tenants`).
    data_root: PathBuf,
    stores: Arc<Mutex<StoreCache>>,
    rate_limiter: Arc<RateLimiter>,
    recall_usage: Arc<Mutex<HashMap<(String, String), u64>>>,
}

impl ApiState {
    pub fn new(tenants: Arc<TenantManager>, admin_token: impl Into<String>) -> Self {
        Self::with_limits(tenants, admin_token, ApiLimits::default())
    }

    pub fn with_limits(tenants: Arc<TenantManager>, admin_token: impl Into<String>, limits: ApiLimits) -> Self {
        let rate_limiter = Arc::new(RateLimiter::new(limits.rate_limit_per_min));
        let stores = Arc::new(Mutex::new(StoreCache::new(limits.store_lru_capacity)));
        let data_root = tenants.data_dir().to_path_buf();
        Self {
            tenants,
            admin_token: admin_token.into(),
            limits,
            data_root,
            stores,
            rate_limiter,
            recall_usage: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Data root used for license discovery (`<data-root>/license.key`).
    pub fn data_root(&self) -> &std::path::Path {
        &self.data_root
    }

    /// Load + verify the license for this server's data root.
    ///
    /// Re-read on every call (no caching): activating or replacing `license.key`
    /// takes effect on the next request without restarting the server.
    pub fn license(&self) -> LicenseStatus {
        crate::license::load_license(&self.data_root)
    }

    /// 当前缓存中的 Store 数量（用于 LRU 行为测试/诊断）。
    pub fn cached_store_count(&self) -> usize {
        self.stores.lock().map.len()
    }

    fn get_or_open_store(&self, user_id: &str, project_id: &str) -> Result<Arc<Store>, ApiError> {
        let key = (user_id.to_string(), project_id.to_string());
        let mut cache = self.stores.lock();
        cache.tick = cache.tick.wrapping_add(1);
        let tick = cache.tick;
        if let Some(slot) = cache.map.get_mut(&key) {
            slot.last_used = tick;
            return Ok(slot.store.clone());
        }
        // 项目必须已存在且路径安全：try_project_db_path 已做 ID 校验 + canonicalize containment。
        let db_path = self
            .tenants
            .try_project_db_path(user_id, project_id)
            .map_err(|e| ApiError::not_found(format!("project not found: {user_id}/{project_id} ({e})")))?;
        std::fs::create_dir_all(&db_path).map_err(|e| ApiError::internal("create db dir", e))?;
        let store = Store::open(&db_path).map_err(|e| ApiError::internal("open store", e))?;
        let store = Arc::new(store);
        // 淘汰最久未用且当前无在途请求持有的 Store；若全部在途则临时允许超出上限。
        while cache.map.len() >= cache.capacity {
            let victim = cache
                .map
                .iter()
                .filter(|(_, slot)| Arc::strong_count(&slot.store) == 1)
                .min_by_key(|(_, slot)| slot.last_used)
                .map(|(k, _)| k.clone());
            match victim {
                Some(k) => {
                    cache.map.remove(&k);
                }
                None => break,
            }
        }
        cache.map.insert(
            key,
            StoreSlot {
                store: store.clone(),
                last_used: tick,
            },
        );
        Ok(store)
    }

    /// recall 类端点计数：每用户每月（UTC）不超过 `monthly_recall_limit`；0 = 不限。
    fn consume_recall(&self, user: &UserConfig) -> Result<(), ApiError> {
        let limit = user.monthly_recall_limit;
        if limit == 0 {
            return Ok(());
        }
        let month = chrono::Utc::now().format("%Y-%m").to_string();
        let key = (user.user_id.clone(), month);
        let mut usage = self.recall_usage.lock();
        let count = usage.entry(key).or_insert(0);
        if *count >= limit {
            return Err(ApiError::recall_quota_exceeded(format!(
                "monthly recall limit exceeded ({limit} calls/month for user '{}')",
                user.user_id
            )));
        }
        *count += 1;
        Ok(())
    }
}

// ── 请求/响应类型 ───────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct IngestRequest {
    text: Option<String>,
    memory: Option<Memory>,
    event_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RecallRequest {
    #[serde(default)]
    query: String,
    top_k: Option<usize>,
    within_days: Option<i64>,
    narrative_span_days: Option<i64>,
    min_energy: Option<f32>,
    context_time: Option<crate::model::TimeStamp>,
    context_space: Option<SpatialCoord>,
    dimensions: Option<Vec<String>>,
    order: Option<String>,
    include_superseded: Option<bool>,
    body_state: Option<BodyState>,
}

#[derive(Debug, Deserialize)]
struct ConstraintRecallHttpRequest {
    min_floor: Option<f32>,
    top_k: Option<usize>,
    include_superseded: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct SensoryRecallHttpRequest {
    #[serde(default)]
    senses: Vec<String>,
    top_k: Option<usize>,
    narrative_span_days: Option<i64>,
    include_superseded: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct NarrativeRecallHttpRequest {
    persons: Option<Vec<String>>,
    locations: Option<Vec<String>>,
    objects: Option<Vec<String>>,
    narrative_span_days: Option<i64>,
    chapter_span: Option<usize>,
    top_k: Option<usize>,
    dimensions: Option<Vec<String>>,
    include_superseded: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RecentQuery {
    n: Option<String>,
    include_superseded: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SupersedeRequest {
    reason: String,
}

#[derive(Debug, Deserialize)]
struct CreateUserRequest {
    user_id: String,
    email: String,
}

#[derive(Debug, Deserialize)]
struct CreateProjectRequest {
    project_id: String,
    name: String,
    /// v2.0：将项目归属到团队（要求调用者在该团队具备 admin+）。
    #[serde(default)]
    team: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct CreateTeamRequest {
    #[serde(default)]
    team_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AddTeamMemberRequest {
    user_id: String,
    role: String,
}

#[derive(Debug, Deserialize)]
struct ShareRequest {
    subject: String,
    id: String,
    role: String,
}

#[derive(Debug, Deserialize)]
struct ShareRoleRequest {
    role: String,
}

// ── 鉴权 ────────────────────────────────────────────────────

fn extract_token(headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get(header::AUTHORIZATION)
        && let Ok(s) = v.to_str()
        && let Some(stripped) = s.strip_prefix("Bearer ")
        && !stripped.is_empty()
    {
        return Some(stripped.to_string());
    }
    headers
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn require_token(headers: &HeaderMap) -> Result<String, ApiError> {
    extract_token(headers).ok_or_else(|| {
        ApiError::unauthorized("missing api token: send 'Authorization: Bearer <token>' or 'x-api-token: <token>'")
    })
}

fn check_rate_limit(state: &ApiState, token: &str) -> Result<(), ApiError> {
    let key = sha256_hex(token.as_bytes());
    match state.rate_limiter.check(&key) {
        Ok(()) => Ok(()),
        Err(retry_after) => Err(
            ApiError::too_many_requests("rate limit exceeded: too many requests for this token")
                .with_retry_after(retry_after),
        ),
    }
}

fn is_admin_token(state: &ApiState, token: &str) -> bool {
    !state.admin_token.is_empty() && constant_time_eq(token.as_bytes(), state.admin_token.as_bytes())
}

/// 认证普通用户 token；admin token 不允许用于用户端点（403）。
fn authenticate(state: &ApiState, headers: &HeaderMap) -> Result<UserConfig, ApiError> {
    let token = require_token(headers)?;
    check_rate_limit(state, &token)?;
    if is_admin_token(state, &token) {
        return Err(ApiError::forbidden("admin token not allowed for user endpoints"));
    }
    let user = state
        .tenants
        .find_user_by_token(&token)
        .map_err(|_| ApiError::unauthorized("invalid api token"))?;
    validate_id("user", &user.user_id).map_err(|e| ApiError::internal("invalid user id in config", e))?;
    Ok(user)
}

/// 仅 admin token 可通过；合法用户 token 访问 admin 端点返回 403。
fn require_admin(state: &ApiState, headers: &HeaderMap) -> Result<(), ApiError> {
    let token = require_token(headers)?;
    check_rate_limit(state, &token)?;
    if is_admin_token(state, &token) {
        return Ok(());
    }
    if state.tenants.find_user_by_token(&token).is_ok() {
        return Err(ApiError::forbidden("admin only"));
    }
    Err(ApiError::unauthorized("invalid api token"))
}

/// 认证 + 严格校验 `x-project-id` + ACL 解析（owned / team-owned / shared）。
///
/// 返回 `(caller, project_owner_uid, project_id, effective_role)`。
/// 未授权（含他人私有项目）统一 404，不泄露项目是否存在；写操作由调用方检查 `role.can_write()`。
fn require_user_project(state: &ApiState, headers: &HeaderMap) -> Result<(UserConfig, String, String, Role), ApiError> {
    let user = authenticate(state, headers)?;
    let raw = headers.get("x-project-id").ok_or_else(|| {
        ApiError::bad_request("missing x-project-id header. Add 'x-project-id' header with your project name.")
    })?;
    let project_id = raw
        .to_str()
        .map_err(|_| ApiError::bad_request("x-project-id header must be valid UTF-8"))?;
    if project_id.is_empty() {
        return Err(ApiError::bad_request("x-project-id header must not be empty"));
    }
    validate_id("project", project_id).map_err(|e| ApiError::bad_request(format!("invalid project id: {e}")))?;
    let resolved = state
        .tenants
        .resolve_project_access(&user.user_id, project_id)
        .map_err(map_acl_err)?;
    let Some((project, role)) = resolved else {
        return Err(ApiError::not_found(format!("project not found: {project_id}")));
    };
    Ok((user, project.user_id, project_id.to_string(), role))
}

fn require_write_role(role: Role) -> Result<(), ApiError> {
    if role.can_write() {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "project role 'reader' is read-only; editor role or higher is required",
        ))
    }
}

/// 团队/ACL 操作错误映射：TenantManager 以 `not_found:`/`forbidden:`/`bad_request:`/`conflict:` 前缀区分。
fn map_acl_err(e: anyhow::Error) -> ApiError {
    let msg = format!("{e:#}");
    if let Some(gate) = crate::license::parse_gate_error_message(&msg) {
        return license_gate_error(gate);
    }
    if let Some(rest) = msg.strip_prefix("not_found: ") {
        return ApiError::not_found(rest);
    }
    if let Some(rest) = msg.strip_prefix("forbidden: ") {
        return ApiError::forbidden(rest);
    }
    if let Some(rest) = msg.strip_prefix("bad_request: ") {
        return ApiError::bad_request(rest);
    }
    if let Some(rest) = msg.strip_prefix("conflict: ") {
        return ApiError::conflict(rest);
    }
    if msg.contains("already exists") {
        return ApiError::conflict(msg);
    }
    ApiError::internal("acl operation", e)
}

fn license_gate_error(err: LicenseGateError) -> ApiError {
    match err {
        LicenseGateError::LicenseRequired => ApiError::license_required(),
        LicenseGateError::LimitExceeded { kind, max, current } => {
            ApiError::license_limit_exceeded(kind.as_str(), max, current)
        }
    }
}

/// Require a valid Team/Enterprise license. Call after authentication and before any
/// team/project/share lookup so unlicensed callers cannot probe existence.
fn require_team_license(state: &ApiState) -> Result<(), ApiError> {
    crate::license::require_team(&state.license()).map_err(license_gate_error)
}

// ── 校验辅助 ────────────────────────────────────────────────

fn validate_unit_float(field: &str, v: f32) -> Result<(), ApiError> {
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(ApiError::bad_request(format!(
            "{field} must be a finite number in [0, 1], got {v}"
        )));
    }
    Ok(())
}

fn validate_finite_float(field: &str, v: f32) -> Result<(), ApiError> {
    if !v.is_finite() {
        return Err(ApiError::bad_request(format!("{field} must be finite, got {v}")));
    }
    Ok(())
}

fn validate_time_ns(field: &str, ns: i64) -> Result<(), ApiError> {
    if !(-MAX_ABS_TIME_NS..=MAX_ABS_TIME_NS).contains(&ns) {
        return Err(ApiError::bad_request(format!(
            "{field} out of supported range (±{MAX_ABS_TIME_NS} ns): {ns}"
        )));
    }
    Ok(())
}

fn validate_len(field: &str, value: &str, max_bytes: usize) -> Result<(), ApiError> {
    if value.len() > max_bytes {
        return Err(ApiError::bad_request(format!(
            "{field} is too long ({} bytes, max {max_bytes})",
            value.len()
        )));
    }
    Ok(())
}

fn validate_nonempty_len(field: &str, value: &str, max_bytes: usize) -> Result<(), ApiError> {
    if value.trim().is_empty() {
        return Err(ApiError::bad_request(format!("{field} must not be empty")));
    }
    validate_len(field, value, max_bytes)
}

fn validate_string_list(field: &str, list: &[String], max_items: usize, max_bytes: usize) -> Result<(), ApiError> {
    if list.len() > max_items {
        return Err(ApiError::bad_request(format!(
            "{field} has too many items ({} > max {max_items})",
            list.len()
        )));
    }
    for v in list {
        validate_len(field, v, max_bytes)?;
        if v.chars().any(|c| c.is_control()) {
            return Err(ApiError::bad_request(format!(
                "{field} must not contain control characters"
            )));
        }
    }
    Ok(())
}

fn validate_container(field: &str, c: &str) -> Result<(), ApiError> {
    validate_nonempty_len(field, c, MAX_CONTAINER_BYTES)?;
    if c.chars().any(|ch| ch.is_control()) {
        return Err(ApiError::bad_request(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

fn validate_containers(field: &str, containers: &[String]) -> Result<(), ApiError> {
    if containers.len() > crate::model::MAX_CONTAINERS {
        return Err(ApiError::bad_request(format!(
            "{field} has too many containers ({} > max {})",
            containers.len(),
            crate::model::MAX_CONTAINERS
        )));
    }
    for c in containers {
        validate_container(field, c)?;
    }
    Ok(())
}

fn validate_spatial(space: &SpatialCoord) -> Result<(), ApiError> {
    validate_containers("space.containers", &space.containers)?;
    if space.topology.len() > MAX_RELATED_ITEMS {
        return Err(ApiError::bad_request(format!(
            "space.topology has too many items ({} > max {MAX_RELATED_ITEMS})",
            space.topology.len()
        )));
    }
    for t in &space.topology {
        validate_len("space.topology[].direction", &t.direction, MAX_CONTAINER_BYTES)?;
        validate_len("space.topology[].target", &t.target, MAX_CONTAINER_BYTES)?;
        validate_len("space.topology[].distance", &t.distance, MAX_CONTAINER_BYTES)?;
    }
    if let Some(s) = &space.shape {
        validate_len("space.shape", s, MAX_STRING_FIELD_BYTES)?;
    }
    if let Some(s) = &space.orientation {
        validate_len("space.orientation", s, MAX_STRING_FIELD_BYTES)?;
    }
    if let Some((lat, lon)) = space.geo
        && (!lat.is_finite() || !lon.is_finite())
    {
        return Err(ApiError::bad_request("space.geo must contain finite numbers"));
    }
    Ok(())
}

fn validate_timestamp(ts: &crate::model::TimeStamp, allow_any_precision: bool) -> Result<(), ApiError> {
    validate_time_ns("time.absolute_ns", ts.absolute_ns)?;
    validate_len("time.era", &ts.era, MAX_STRING_FIELD_BYTES)?;
    validate_string_list("time.relative", &ts.relative, MAX_RELATED_ITEMS, MAX_STRING_FIELD_BYTES)?;
    if let Some(c) = &ts.cycle {
        validate_len("time.cycle", c, MAX_STRING_FIELD_BYTES)?;
    }
    if let Some(s) = &ts.subjective {
        validate_len("time.subjective", s, MAX_STRING_FIELD_BYTES)?;
    }
    validate_len("time.precision", &ts.precision, 64)?;
    if ts.precision.is_empty() {
        return Err(ApiError::bad_request("time.precision must not be empty"));
    }
    if !allow_any_precision {
        let allowed = [
            crate::model::PRECISION_WALLCLOCK,
            crate::model::PRECISION_NARRATIVE,
            "second",
            "秒",
            "回",
            "年",
        ];
        if !allowed.contains(&ts.precision.as_str()) {
            return Err(ApiError::bad_request(format!(
                "time.precision '{}' is not supported; use one of {:?}",
                ts.precision, allowed
            )));
        }
    }
    Ok(())
}

fn validate_sense_anchor(field: &str, s: &crate::model::SenseAnchor) -> Result<(), ApiError> {
    validate_len(&format!("{field}.kind"), &s.kind, MAX_CONTAINER_BYTES)?;
    validate_nonempty_len(&format!("{field}.impression"), &s.impression, MAX_CONTAINER_BYTES)?;
    if s.impression.chars().any(|c| c.is_control()) || s.kind.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request(format!(
            "{field} must not contain control characters"
        )));
    }
    validate_unit_float(&format!("{field}.intensity"), s.intensity)?;
    if let Some(src) = &s.source {
        validate_len(&format!("{field}.source"), src, MAX_STRING_FIELD_BYTES)?;
    }
    Ok(())
}

fn validate_body_state(field: &str, b: &BodyState) -> Result<(), ApiError> {
    validate_time_ns(&format!("{field}.time_offset_ns"), b.time_offset_ns)?;
    if let Some(p) = &b.posture {
        validate_len(&format!("{field}.posture"), p, MAX_STRING_FIELD_BYTES)?;
        if p.chars().any(|c| c.is_control()) {
            return Err(ApiError::bad_request(format!(
                "{field}.posture must not contain control characters"
            )));
        }
    }
    validate_string_list(
        &format!("{field}.sensations"),
        &b.sensations,
        MAX_RELATED_ITEMS,
        MAX_CONTAINER_BYTES,
    )?;
    validate_string_list(
        &format!("{field}.actions"),
        &b.actions,
        MAX_RELATED_ITEMS,
        MAX_CONTAINER_BYTES,
    )?;
    Ok(())
}
/// 完整 Memory 输入校验（B-lite：不允许直接写 Supersession / 越界能量 / 超大字段）。
fn validate_memory_input(mem: &Memory) -> Result<(), ApiError> {
    validate_unit_float("energy_floor", mem.energy_floor)?;
    validate_unit_float("potential_energy", mem.potential_energy)?;
    match mem.memory_type {
        MemoryType::Constraint | MemoryType::Narrative => {}
        MemoryType::Supersession => {
            return Err(ApiError::bad_request(
                "memory_type 'supersession' is engine-internal and cannot be written directly; use POST /v1/memories/:id/supersede",
            ));
        }
    }
    validate_timestamp(&mem.time, false)?;
    validate_spatial(&mem.space)?;
    validate_len("chapter_index", &mem.chapter_index, MAX_CHAPTER_INDEX_BYTES)?;
    if mem.chapter_index.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request(
            "chapter_index must not contain control characters",
        ));
    }

    if mem.events.is_empty() {
        return Err(ApiError::bad_request("memory.events must contain at least one event"));
    }
    if mem.events.len() > MAX_EVENTS {
        return Err(ApiError::bad_request(format!(
            "memory.events has too many items ({} > max {MAX_EVENTS})",
            mem.events.len()
        )));
    }
    let mut total_text = 0usize;
    for (i, ev) in mem.events.iter().enumerate() {
        validate_time_ns(&format!("events[{i}].time_offset_ns"), ev.time_offset_ns)?;
        validate_len(&format!("events[{i}].what"), &ev.what, crate::model::MAX_TEXT_BYTES)?;
        total_text = total_text.saturating_add(ev.what.len());
        if let Some(v) = &ev.who {
            validate_len(&format!("events[{i}].who"), v, MAX_STRING_FIELD_BYTES)?;
        }
        if let Some(v) = &ev.to {
            validate_len(&format!("events[{i}].to"), v, MAX_STRING_FIELD_BYTES)?;
        }
        if let Some(v) = &ev.with {
            validate_len(&format!("events[{i}].with"), v, MAX_STRING_FIELD_BYTES)?;
        }
        if ev.senses.len() > crate::model::MAX_SENSES {
            return Err(ApiError::bad_request(format!(
                "events[{i}].senses has too many items ({} > max {})",
                ev.senses.len(),
                crate::model::MAX_SENSES
            )));
        }
        for (j, s) in ev.senses.iter().enumerate() {
            validate_len(&format!("events[{i}].senses[{j}].kind"), &s.kind, MAX_CONTAINER_BYTES)?;
            validate_nonempty_len(
                &format!("events[{i}].senses[{j}].impression"),
                &s.impression,
                MAX_CONTAINER_BYTES,
            )?;
            validate_unit_float(&format!("events[{i}].senses[{j}].intensity"), s.intensity)?;
        }
    }
    if total_text == 0 {
        return Err(ApiError::bad_request("memory text must not be empty"));
    }
    if total_text > MAX_TOTAL_TEXT_BYTES {
        return Err(ApiError::bad_request(format!(
            "memory text is too long (total {total_text} bytes, max {MAX_TOTAL_TEXT_BYTES})"
        )));
    }

    if mem.bodies.len() > MAX_RELATED_ITEMS {
        return Err(ApiError::bad_request(format!(
            "memory.bodies has too many items ({} > max {MAX_RELATED_ITEMS})",
            mem.bodies.len()
        )));
    }
    for (i, b) in mem.bodies.iter().enumerate() {
        validate_body_state(&format!("bodies[{i}]"), b)?;
    }

    if mem.emotion.len() > MAX_RELATED_ITEMS {
        return Err(ApiError::bad_request(format!(
            "memory.emotion has too many items ({} > max {MAX_RELATED_ITEMS})",
            mem.emotion.len()
        )));
    }
    for (i, e) in mem.emotion.iter().enumerate() {
        validate_time_ns(&format!("emotion[{i}].time_offset_ns"), e.time_offset_ns)?;
        validate_len(&format!("emotion[{i}].label"), &e.label, MAX_CONTAINER_BYTES)?;
        validate_unit_float(&format!("emotion[{i}].intensity"), e.intensity)?;
    }

    if mem.potential.len() > MAX_RELATED_ITEMS {
        return Err(ApiError::bad_request(format!(
            "memory.potential has too many items ({} > max {MAX_RELATED_ITEMS})",
            mem.potential.len()
        )));
    }
    for (i, p) in mem.potential.iter().enumerate() {
        validate_len(&format!("potential[{i}].kind"), &p.kind, MAX_CONTAINER_BYTES)?;
        validate_len(&format!("potential[{i}].scope"), &p.scope, MAX_CONTAINER_BYTES)?;
        for (axis, v) in p.direction.iter().enumerate() {
            validate_finite_float(&format!("potential[{i}].direction[{axis}]"), *v)?;
        }
        validate_finite_float(&format!("potential[{i}].strength"), p.strength)?;
    }

    if mem.senses.len() > crate::model::MAX_SENSES {
        return Err(ApiError::bad_request(format!(
            "memory.senses has too many items ({} > max {})",
            mem.senses.len(),
            crate::model::MAX_SENSES
        )));
    }
    for (i, s) in mem.senses.iter().enumerate() {
        validate_sense_anchor(&format!("senses[{i}]"), s)?;
    }
    Ok(())
}

fn validate_dimensions(dims: &[String]) -> Result<(), ApiError> {
    if dims.len() > crate::model::RECALL_DIMENSIONS.len() {
        return Err(ApiError::bad_request(format!(
            "dimensions has too many items ({} > max {})",
            dims.len(),
            crate::model::RECALL_DIMENSIONS.len()
        )));
    }
    for d in dims {
        if !crate::model::RECALL_DIMENSIONS.contains(&d.as_str()) {
            return Err(ApiError::bad_request(format!(
                "unknown dimension '{d}'; valid dimensions: {:?}",
                crate::model::RECALL_DIMENSIONS
            )));
        }
    }
    Ok(())
}

fn parse_order(raw: &str) -> Result<Order, ApiError> {
    match raw {
        "chronological" | "asc" => Ok(Order::Chronological),
        "recent_first" | "recent" | "desc" => Ok(Order::RecentFirst),
        other => Err(ApiError::bad_request(format!(
            "invalid order '{other}': expected 'chronological' or 'recent_first'"
        ))),
    }
}

fn resolve_top_k(field: &str, raw: Option<usize>, default: usize, max: usize) -> Result<usize, ApiError> {
    let v = raw.unwrap_or(default);
    if v == 0 || v > max {
        return Err(ApiError::bad_request(format!(
            "{field} must be between 1 and {max}, got {v}"
        )));
    }
    Ok(v)
}

fn resolve_span_days(primary: Option<i64>, fallback: Option<i64>, default: i64) -> Result<i64, ApiError> {
    let v = primary.or(fallback).unwrap_or(default);
    if !(0..=crate::model::MAX_NARRATIVE_SPAN_DAYS).contains(&v) {
        return Err(ApiError::bad_request(format!(
            "narrative_span_days must be between 0 and {}, got {v}",
            crate::model::MAX_NARRATIVE_SPAN_DAYS
        )));
    }
    Ok(v)
}

fn resolve_unit_float(field: &str, raw: Option<f32>, default: f32) -> Result<f32, ApiError> {
    let v = raw.unwrap_or(default);
    validate_unit_float(field, v)?;
    Ok(v)
}

fn parse_bool_query(field: &str, raw: Option<&str>, default: bool) -> Result<bool, ApiError> {
    match raw {
        None => Ok(default),
        Some("true") | Some("1") => Ok(true),
        Some("false") | Some("0") => Ok(false),
        Some(other) => Err(ApiError::bad_request(format!(
            "invalid {field} '{other}': expected true or false"
        ))),
    }
}

fn parse_ulid_param(raw: &str) -> Result<String, ApiError> {
    ulid::Ulid::from_string(raw)
        .map(|u| u.to_string())
        .map_err(|_| ApiError::bad_request(format!("invalid memory id '{raw}': expected a 26-char ULID")))
}

fn validate_email(email: &str) -> Result<(), ApiError> {
    if email.is_empty() || email.len() > MAX_EMAIL_BYTES {
        return Err(ApiError::bad_request(format!(
            "email must be 1..={MAX_EMAIL_BYTES} bytes"
        )));
    }
    if email.chars().any(|c| c.is_whitespace() || c.is_control()) || !email.contains('@') {
        return Err(ApiError::bad_request("invalid email address"));
    }
    Ok(())
}

fn normalize_name(field: &str, raw: &str, max_bytes: usize) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request(format!("{field} must not be empty")));
    }
    if trimmed.len() > max_bytes {
        return Err(ApiError::bad_request(format!(
            "{field} is too long ({} bytes, max {max_bytes})",
            trimmed.len()
        )));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn check_storage_quota(
    tenants: &TenantManager,
    user: &UserConfig,
    uid: &str,
    pid: &str,
    incoming_bytes: u64,
) -> Result<(), ApiError> {
    let quota_mb = user.storage_quota_mb;
    if quota_mb == 0 {
        return Ok(());
    }
    let limit = quota_mb.saturating_mul(1024 * 1024);
    let db_path = tenants
        .try_project_db_path(uid, pid)
        .map_err(|e| ApiError::internal("resolve project db path", e))?;
    let current = dir_size(&db_path).map_err(|e| ApiError::internal("dir_size", e))?;
    if current.saturating_add(incoming_bytes) > limit {
        return Err(ApiError::storage_quota_exceeded(format!(
            "storage quota exceeded: current {current} bytes + incoming {incoming_bytes} bytes > quota {quota_mb} MB"
        )));
    }
    Ok(())
}

/// 在 blocking 线程池执行同步存储/文件操作，避免 redb 全量扫描/目录遍历阻塞 Tokio worker。
async fn spawn_blocking_api<T, F>(context: &'static str, f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ApiError> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(res) => res,
        Err(e) => Err(ApiError::internal(context, e)),
    }
}

// ── 路由 ────────────────────────────────────────────────────

pub fn router(state: ApiState) -> Router {
    let max_body = state.limits.max_body_bytes;
    Router::new()
        .route("/health", get(handle_health))
        .route("/v1/memories", post(handle_ingest))
        .route("/v1/memories/:memory_id", delete(handle_forget))
        .route("/v1/memories/:memory_id/supersede", post(handle_supersede))
        .route("/v1/recall", post(handle_recall))
        .route("/v1/recall/constraints", post(handle_recall_constraints))
        .route("/v1/recall/sensory", post(handle_recall_sensory))
        .route("/v1/recall/narrative", post(handle_recall_narrative))
        .route("/v1/recent", get(handle_recent))
        .route("/v1/decay", post(handle_decay))
        .route("/v1/stats", get(handle_stats))
        .route("/v2/memories", post(handle_v2_remember))
        .route(
            "/v2/memories/:memory_id",
            get(handle_v2_get_memory).delete(handle_v2_delete_memory),
        )
        .route("/v2/memories/:memory_id/invalidate", post(handle_v2_invalidate))
        .route("/v2/recall", post(handle_v2_recall))
        .route("/v2/brief", post(handle_v2_brief))
        .route("/v2/maintain", post(handle_v2_maintain))
        .route("/v1/projects", post(handle_create_project).get(handle_list_projects))
        .route("/v1/projects/:project_id", get(handle_get_project))
        .route(
            "/v1/projects/:project_id/share",
            post(handle_add_share).get(handle_list_shares),
        )
        .route(
            "/v1/projects/:project_id/share/:subject/:subject_id",
            post(handle_add_share_path).delete(handle_remove_share),
        )
        .route("/v1/teams", post(handle_create_team).get(handle_list_teams))
        .route("/v1/teams/:team_id", get(handle_get_team).delete(handle_delete_team))
        .route(
            "/v1/teams/:team_id/members",
            post(handle_add_team_member).get(handle_list_team_members),
        )
        .route("/v1/teams/:team_id/members/:user_id", delete(handle_remove_team_member))
        .route("/v1/users", post(handle_create_user).get(handle_list_users))
        .route("/v1/license", get(handle_license))
        .layer(DefaultBodyLimit::max(max_body))
        .fallback(handle_not_found)
        .method_not_allowed_fallback(handle_method_not_allowed)
        .with_state(state)
}

// ── 错误响应 ────────────────────────────────────────────────

async fn handle_not_found() -> ApiError {
    ApiError::not_found("route not found")
}

async fn handle_method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "method not allowed",
    )
}

// ── 健康检查 ────────────────────────────────────────────────

async fn handle_health(State(state): State<ApiState>) -> Json<Value> {
    // `edition` is additive; existing `status`/`service`/`version` fields are unchanged.
    let edition = state.license().plan.as_str();
    Json(json!({"status":"ok","service":"taodb","version": env!("CARGO_PKG_VERSION"),"edition": edition}))
}

// ── 许可信息（需已认证）────────────────────────────────────

async fn handle_license(State(state): State<ApiState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let _user = authenticate(&state, &headers)?;
    let status = state.license();
    Ok(Json(crate::license::http_status_json(&status)))
}

// ── 记忆写入 / 删除 / 取代 ──────────────────────────────────

async fn handle_ingest(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<IngestRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, role) = require_user_project(&state, &headers)?;
    require_write_role(role)?;
    let mut memory = match (req.text, req.memory) {
        (Some(text), None) => {
            if text.trim().is_empty() {
                return Err(ApiError::bad_request("text must not be empty"));
            }
            if text.len() > crate::model::MAX_TEXT_BYTES {
                return Err(ApiError::bad_request(format!(
                    "text is too long ({} bytes, max {})",
                    text.len(),
                    crate::model::MAX_TEXT_BYTES
                )));
            }
            let mut m = Memory::from_text(&text);
            // B-lite / P0-4：HTTP text 入库默认墙上时钟来源，不参与叙事锚点推导。
            m.time.precision = crate::model::PRECISION_WALLCLOCK.to_string();
            m
        }
        (None, Some(m)) => m,
        (Some(_), Some(_)) => {
            return Err(ApiError::bad_request("provide either 'text' or 'memory', not both"));
        }
        (None, None) => {
            return Err(ApiError::bad_request("either 'text' or 'memory' is required"));
        }
    };
    if let Some(eid) = &req.event_id {
        let ulid = ulid::Ulid::from_string(eid).map_err(|_| {
            ApiError::bad_request(format!(
                "invalid event_id '{eid}': ULID must be 26 chars from Crockford Base32 (0-9, A-H, J-N, P-T, V-Z), e.g. 01ARZ3NDEKTSV4RRFFQ69G5FAV"
            ))
        })?;
        memory.id = ulid;
    }
    validate_memory_input(&memory)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let id = memory.id.to_string();
    let tenants = state.tenants.clone();
    let user_for_quota = user.clone();
    let (uid2, pid2) = (uid.clone(), pid.clone());
    spawn_blocking_api("ingest", move || -> Result<(), ApiError> {
        let incoming = bincode::serialize(&memory).map(|b| b.len() as u64).unwrap_or(0);
        check_storage_quota(&tenants, &user_for_quota, &uid2, &pid2, incoming)?;
        store.put(&memory).map_err(|e| ApiError::internal("store.put", e))
    })
    .await?;
    Ok(Json(json!({"ok": true, "memory_id": id, "error": null})))
}

async fn handle_forget(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(memory_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (_, uid, pid, role) = require_user_project(&state, &headers)?;
    require_write_role(role)?;
    let target = parse_ulid_param(&memory_id)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let target_key = target.clone();
    let deleted = spawn_blocking_api("forget", move || -> Result<bool, ApiError> {
        store
            .forget(&target_key)
            .map_err(|e| ApiError::internal("store.forget", e))
    })
    .await?;
    match deleted {
        true => Ok(Json(json!({"ok": true, "deleted": target}))),
        false => Err(ApiError::not_found(format!("memory not found: {memory_id}"))),
    }
}

async fn handle_supersede(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(memory_id): Path<String>,
    body: Result<Json<SupersedeRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(json_rejection)?;
    let (_, uid, pid, role) = require_user_project(&state, &headers)?;
    require_write_role(role)?;
    let target = parse_ulid_param(&memory_id)?;
    let reason = normalize_name("reason", &body.reason, MAX_REASON_BYTES)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let sup_ulid = ulid::Ulid::new();
    let sup_id = sup_ulid.to_string();
    let target_key = target.clone();
    let reason_for_event = reason.clone();
    let memory_id_for_err = memory_id.clone();
    let created = spawn_blocking_api("supersede", move || -> Result<bool, ApiError> {
        let original = store
            .get_by_id(&target_key)
            .ok_or_else(|| ApiError::not_found(format!("memory not found: {memory_id_for_err}")))?;
        if original.is_supersession() {
            return Err(ApiError::bad_request("cannot supersede a supersession record"));
        }
        let original_text: String = original
            .events
            .iter()
            .map(|e| e.what.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        let mut containers: Vec<String> = vec!["__supersession__".to_string()];
        containers.extend(original.space.containers.iter().cloned());
        let supersession = Memory {
            id: sup_ulid,
            time: original.time.clone(),
            space: SpatialCoord {
                containers,
                topology: original.space.topology.clone(),
                shape: None,
                orientation: None,
                geo: None,
            },
            events: vec![Event {
                time_offset_ns: 0,
                what: format!("[SUPERSEDED {target_key}] {original_text} | REASON: {reason_for_event}"),
                who: None,
                to: None,
                with: None,
                senses: vec![],
            }],
            bodies: vec![],
            emotion: vec![],
            potential: vec![],
            potential_energy: 0.3,
            energy_floor: 0.3,
            memory_type: MemoryType::Supersession,
            chapter_index: String::new(),
            senses: vec![],
        };
        store
            .supersede(&target_key, &supersession)
            .map_err(|e| ApiError::internal("store.supersede", e))
    })
    .await?;
    if !created {
        return Err(ApiError::not_found(format!("memory not found: {memory_id}")));
    }
    Ok(Json(json!({
        "ok": true,
        "supersession_id": sup_id,
        "supersedes": target,
        "reason": reason,
        "original_preserved": true,
        "energy_floor": 0.3
    })))
}

// ── 召回 ────────────────────────────────────────────────────

async fn handle_recall(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<RecallRequest>, JsonRejection>,
) -> Result<Json<RecallWindow>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, _) = require_user_project(&state, &headers)?;
    let top_k = resolve_top_k("top_k", req.top_k, 10, crate::model::MAX_TOP_K)?;
    let days = resolve_span_days(req.narrative_span_days, req.within_days, 30)?;
    let min_energy = resolve_unit_float("min_energy", req.min_energy, 0.0)?;
    validate_len("query", &req.query, MAX_QUERY_BYTES)?;
    let dimensions = req.dimensions.unwrap_or_default();
    validate_dimensions(&dimensions)?;
    let order = match req.order.as_deref() {
        None => Order::Chronological,
        Some(s) => parse_order(s)?,
    };
    let include_superseded = req.include_superseded.unwrap_or(false);
    let (context_time, anchor_override_ns) = match req.context_time {
        Some(ts) => {
            validate_timestamp(&ts, true)?;
            let ns = ts.absolute_ns;
            (ts, Some(ns))
        }
        None => (crate::model::TimeStamp::now(), None),
    };
    let context_space = req.context_space.unwrap_or_default();
    validate_spatial(&context_space)?;
    if let Some(bs) = &req.body_state {
        validate_body_state("body_state", bs)?;
    }
    state.consume_recall(&user)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let query = Query {
        text: req.query,
        context_time,
        context_space,
        body_state: req.body_state,
    };
    let window = spawn_blocking_api("recall", move || -> Result<RecallWindow, ApiError> {
        Ok(crate::recall::recall_multidimensional_with_options(
            &store,
            &query,
            top_k,
            days,
            min_energy,
            &dimensions,
            order,
            anchor_override_ns,
            include_superseded,
        ))
    })
    .await?;
    Ok(Json(window))
}

fn constraint_memory_json(m: Memory) -> Value {
    let text = m.events.first().map(|e| e.what.as_str()).unwrap_or("");
    json!({
        "id": m.id.to_string(),
        "text": text,
        "energy_floor": m.energy_floor,
        "memory_type": m.memory_type.as_str(),
        "containers": m.space.containers,
        "time_ns": m.time.absolute_ns,
    })
}

async fn handle_recall_constraints(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<ConstraintRecallHttpRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, _) = require_user_project(&state, &headers)?;
    let min_floor = resolve_unit_float("min_floor", req.min_floor, 0.5)?;
    let top_k = resolve_top_k("top_k", req.top_k, 64, crate::model::MAX_CONSTRAINT_TOP_K)?;
    let include_superseded = req.include_superseded.unwrap_or(false);
    state.consume_recall(&user)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let creq = crate::model::ConstraintRecallRequest { min_floor, top_k };
    let result = spawn_blocking_api(
        "recall_constraints",
        move || -> Result<crate::model::ConstraintRecallResult, ApiError> {
            Ok(crate::recall::recall_constraints_with_meta_opts(
                &store,
                &creq,
                include_superseded,
            ))
        },
    )
    .await?;
    let total = result.total;
    let top_k = result.top_k;
    let truncated = result.truncated;
    let memories: Vec<Value> = result.memories.into_iter().map(constraint_memory_json).collect();
    Ok(Json(json!({
        "ok": true,
        "count": memories.len(),
        "total": total,
        "top_k": top_k,
        "truncated": truncated,
        "include_superseded": include_superseded,
        "memories": memories
    })))
}

async fn handle_recall_sensory(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<SensoryRecallHttpRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, _) = require_user_project(&state, &headers)?;
    if req.senses.is_empty() {
        return Err(ApiError::bad_request("senses must not be empty"));
    }
    if req.senses.len() > crate::model::MAX_SENSES {
        return Err(ApiError::bad_request(format!(
            "senses has too many items ({} > max {})",
            req.senses.len(),
            crate::model::MAX_SENSES
        )));
    }
    for s in &req.senses {
        validate_nonempty_len("senses[]", s, MAX_CONTAINER_BYTES)?;
        if s.chars().any(|c| c.is_control()) {
            return Err(ApiError::bad_request("senses[] must not contain control characters"));
        }
    }
    let top_k = resolve_top_k("top_k", req.top_k, 10, crate::model::MAX_TOP_K)?;
    // 与 recall / narrative 一致：默认 30 叙事日（0 = 不限）。
    let span = resolve_span_days(req.narrative_span_days, None, 30)?;
    let include_superseded = req.include_superseded.unwrap_or(false);
    state.consume_recall(&user)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let sreq = crate::model::SensoryRecallRequest {
        senses: req.senses,
        top_k,
        narrative_span_days: span,
    };
    let hits = spawn_blocking_api("recall_sensory", move || -> Result<Vec<Memory>, ApiError> {
        Ok(crate::recall::recall_sensory_with_options(
            &store,
            &sreq,
            include_superseded,
        ))
    })
    .await?;
    let memories: Vec<Value> = hits
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id.to_string(),
                "text": m.events.first().map(|e| e.what.as_str()).unwrap_or(""),
                "senses": m.senses.iter().map(|s| s.impression.as_str()).collect::<Vec<_>>(),
                "containers": m.space.containers,
                "memory_type": m.memory_type.as_str(),
                "time_ns": m.time.absolute_ns,
            })
        })
        .collect();
    Ok(Json(json!({
        "ok": true,
        "count": memories.len(),
        "include_superseded": include_superseded,
        "memories": memories
    })))
}

async fn handle_recall_narrative(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<NarrativeRecallHttpRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, _) = require_user_project(&state, &headers)?;
    let persons = req.persons.unwrap_or_default();
    let locations = req.locations.unwrap_or_default();
    let objects = req.objects.unwrap_or_default();
    for (field, list) in [("persons", &persons), ("locations", &locations), ("objects", &objects)] {
        if list.len() > crate::model::MAX_CONTAINERS {
            return Err(ApiError::bad_request(format!(
                "{field} has too many items ({} > max {})",
                list.len(),
                crate::model::MAX_CONTAINERS
            )));
        }
        for item in list {
            validate_nonempty_len(field, item, MAX_CONTAINER_BYTES)?;
            if item.chars().any(|c| c.is_control()) {
                return Err(ApiError::bad_request(format!(
                    "{field} must not contain control characters"
                )));
            }
        }
    }
    let span = resolve_span_days(req.narrative_span_days, None, 30)?;
    let chapter_span = req.chapter_span.unwrap_or(0);
    if chapter_span > MAX_CHAPTER_SPAN {
        return Err(ApiError::bad_request(format!(
            "chapter_span must be between 0 and {MAX_CHAPTER_SPAN}, got {chapter_span}"
        )));
    }
    let top_k = resolve_top_k("top_k", req.top_k, 10, crate::model::MAX_TOP_K)?;
    let dimensions = req.dimensions.unwrap_or_default();
    validate_dimensions(&dimensions)?;
    let include_superseded = req.include_superseded.unwrap_or(false);
    state.consume_recall(&user)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let nreq = NarrativeRecallRequest {
        persons,
        locations,
        objects,
        narrative_span_days: span,
        chapter_span,
        top_k,
        dimensions,
    };
    let mut window = spawn_blocking_api("recall_narrative", move || -> Result<RecallWindow, ApiError> {
        Ok(crate::recall::recall_narrative_with_options(
            &store,
            &nreq,
            include_superseded,
        ))
    })
    .await?;
    let recall_paths = std::mem::take(&mut window.recall_paths);
    let unknown_dimensions = std::mem::take(&mut window.unknown_dimensions);
    let memories: Vec<Value> = window
        .memories
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id.to_string(),
                "text": m.events.first().map(|e| e.what.as_str()).unwrap_or(""),
                "containers": m.space.containers,
                "senses": m.senses.iter().map(|s| s.impression.as_str()).collect::<Vec<_>>(),
                "memory_type": m.memory_type.as_str(),
                "energy_floor": m.energy_floor,
                "time_ns": m.time.absolute_ns,
                "chapter_index": m.chapter_index,
            })
        })
        .collect();
    Ok(Json(json!({
        "ok": true,
        "count": memories.len(),
        "chapter_span": chapter_span,
        "include_superseded": include_superseded,
        "memories": memories,
        "recall_paths": recall_paths,
        "unknown_dimensions": unknown_dimensions
    })))
}

async fn handle_recent(
    State(state): State<ApiState>,
    headers: HeaderMap,
    q: Result<AxumQuery<RecentQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let AxumQuery(q) = q.map_err(query_rejection)?;
    let (_, uid, pid, _) = require_user_project(&state, &headers)?;
    let n = match q.n.as_deref() {
        None => 10,
        Some(raw) => {
            let v: usize = raw.trim().parse().map_err(|_| {
                ApiError::bad_request(format!(
                    "invalid n '{raw}': expected an integer between 1 and {}",
                    crate::model::MAX_RECENT
                ))
            })?;
            if v == 0 || v > crate::model::MAX_RECENT {
                return Err(ApiError::bad_request(format!(
                    "n must be between 1 and {}, got {v}",
                    crate::model::MAX_RECENT
                )));
            }
            v
        }
    };
    let include_superseded = parse_bool_query("include_superseded", q.include_superseded.as_deref(), false)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let mems = spawn_blocking_api("recent", move || -> Result<Vec<Memory>, ApiError> {
        Ok(store.indexed_recent_filtered(n, include_superseded))
    })
    .await?;
    let memories: Vec<Value> = mems
        .iter()
        .map(|m| {
            let text: String = m.events.iter().map(|e| e.what.as_str()).collect::<Vec<_>>().join("; ");
            json!({
                "id": m.id.to_string(),
                "time_ns": m.time.absolute_ns,
                "space": m.space.containers,
                "text": text,
                "memory_type": m.memory_type.as_str(),
                "energy_floor": m.energy_floor,
            })
        })
        .collect();
    Ok(Json(json!({
        "ok": true,
        "memories": memories,
        "count": memories.len(),
        "include_superseded": include_superseded
    })))
}

// ── 衰减 / 统计 ─────────────────────────────────────────────

async fn handle_decay(State(state): State<ApiState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let (_, uid, pid, role) = require_user_project(&state, &headers)?;
    require_write_role(role)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let (anchor, source, n) = spawn_blocking_api(
        "decay",
        move || -> Result<(i64, crate::recall::AnchorSource, usize), ApiError> {
            let (anchor, source) = crate::recall::derive_narrative_anchor_ex(&store, &[]);
            store
                .decay_all_narrative(anchor)
                .map_err(|e| ApiError::internal("decay_all_narrative", e))?;
            Ok((anchor, source, store.count()))
        },
    )
    .await?;
    Ok(Json(json!({
        "ok": true,
        "memory_count": n,
        "anchor": anchor,
        "anchor_ns": anchor,
        "anchor_source": source.as_str()
    })))
}

async fn handle_stats(State(state): State<ApiState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let (_, uid, pid, _) = require_user_project(&state, &headers)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let tenants = state.tenants.clone();
    let (memory_count, storage_bytes) = spawn_blocking_api("stats", move || -> Result<(usize, u64), ApiError> {
        let db_path = tenants
            .try_project_db_path(&uid, &pid)
            .map_err(|e| ApiError::internal("resolve project db path", e))?;
        let storage_bytes = dir_size(&db_path).map_err(|e| ApiError::internal("dir_size", e))?;
        Ok((store.count(), storage_bytes))
    })
    .await?;
    Ok(Json(json!({
        "ok": true,
        "memory_count": memory_count,
        "storage_bytes": storage_bytes
    })))
}

fn dir_size(path: &std::path::Path) -> std::io::Result<u64> {
    let mut total = 0u64;
    if path.is_dir() {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let m = entry.metadata()?;
            if m.is_dir() {
                total = total.saturating_add(dir_size(&entry.path())?);
            } else {
                total = total.saturating_add(m.len());
            }
        }
    } else if path.is_file() {
        total = std::fs::metadata(path)?.len();
    }
    Ok(total)
}

// ── 用户 / 项目 ─────────────────────────────────────────────

fn user_json(u: &UserConfig, include_token: bool) -> Value {
    let mut obj = json!({
        "user_id": u.user_id,
        "email": u.email,
        "tier": u.tier,
        "created_at": u.created_at,
        "storage_quota_mb": u.storage_quota_mb,
        "monthly_recall_limit": u.monthly_recall_limit,
    });
    // 绝不输出 api_token_hash；明文 token 仅在 create_user 响应里一次性返回。
    if include_token && !u.api_token.is_empty() {
        obj["api_token"] = json!(u.api_token);
    }
    obj
}

async fn handle_create_user(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<CreateUserRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    require_admin(&state, &headers)?;
    validate_id("user", &req.user_id).map_err(|e| ApiError::bad_request(format!("invalid user id: {e}")))?;
    validate_email(&req.email)?;
    if state.tenants.get_user(&req.user_id).is_ok() {
        return Err(ApiError::conflict(format!("user '{}' already exists", req.user_id)));
    }
    let user = match state.tenants.create_user(&req.user_id, &req.email) {
        Ok(u) => u,
        Err(e) if e.to_string().contains("already exists") => {
            return Err(ApiError::conflict(format!("user '{}' already exists", req.user_id)));
        }
        Err(e) => return Err(ApiError::internal("create_user", e)),
    };
    let mut value = user_json(&user, true);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
    }
    Ok((StatusCode::CREATED, Json(value)))
}

async fn handle_list_users(State(state): State<ApiState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let users = state
        .tenants
        .list_users()
        .map_err(|e| ApiError::internal("list_users", e))?;
    let users: Vec<Value> = users.iter().map(|u| user_json(u, false)).collect();
    let count = users.len();
    Ok(Json(json!({"ok": true, "users": users, "count": count})))
}

fn project_json(p: &ProjectConfig, role: Option<Role>) -> Value {
    let mut v = json!({
        "project_id": p.project_id,
        "user_id": p.user_id,
        "name": p.name,
        "description": p.description,
        "created_at": p.created_at,
        "team": p.team,
        "shared_with": p.shared_with.iter().map(|s| json!({"subject": s.subject, "id": s.id, "role": s.role})).collect::<Vec<_>>(),
    });
    if let Some(role) = role {
        v["role"] = json!(role.as_str());
    }
    if let Some(obj) = v.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
    }
    v
}

fn team_json(t: &TeamConfig, role: Option<Role>) -> Value {
    let mut v = json!({
        "team_id": t.team_id,
        "name": t.name,
        "owner": t.owner,
        "created_at": t.created_at,
        "members": t.members.iter().map(|m| json!({"user_id": m.user_id, "role": m.role})).collect::<Vec<_>>(),
    });
    if let Some(role) = role {
        v["role"] = json!(role.as_str());
    }
    v
}

fn share_json(s: &crate::tenant::ProjectShare) -> Value {
    json!({"subject": s.subject, "id": s.id, "role": s.role})
}

fn shares_json(p: &ProjectConfig) -> Vec<Value> {
    p.shared_with.iter().map(share_json).collect()
}

async fn handle_create_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<CreateProjectRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let user = authenticate(&state, &headers)?;
    if req.team.is_some() {
        // 带 team 字段创建项目属于 Team+ 功能；先 license 检查，再查重/查团队。
        require_team_license(&state)?;
    }
    validate_id("project", &req.project_id).map_err(|e| ApiError::bad_request(format!("invalid project id: {e}")))?;
    let name = normalize_name("name", &req.name, MAX_NAME_BYTES)?;
    if let Some(team_id) = &req.team {
        validate_id("team", team_id).map_err(|e| ApiError::bad_request(format!("invalid team id: {e}")))?;
    }
    if state.tenants.get_project(&user.user_id, &req.project_id).is_ok() {
        return Err(ApiError::conflict(format!(
            "project '{}' already exists for user '{}'",
            req.project_id, user.user_id
        )));
    }
    let project =
        match state
            .tenants
            .create_project_for_user(&user.user_id, &req.project_id, &name, req.team.as_deref())
        {
            Ok(p) => p,
            Err(e) if format!("{e:#}").contains("already exists") => {
                return Err(ApiError::conflict(format!(
                    "project '{}' already exists for user '{}'",
                    req.project_id, user.user_id
                )));
            }
            Err(e) => return Err(map_acl_err(e)),
        };
    Ok((StatusCode::CREATED, Json(project_json(&project, Some(Role::Owner)))))
}

async fn handle_list_projects(State(state): State<ApiState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    let projects = state
        .tenants
        .list_accessible_projects(&user.user_id)
        .map_err(|e| ApiError::internal("list_projects", e))?;
    let projects: Vec<Value> = projects.iter().map(|(p, role)| project_json(p, Some(*role))).collect();
    let count = projects.len();
    Ok(Json(json!({"ok": true, "projects": projects, "count": count})))
}

async fn handle_get_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    validate_id("project", &project_id).map_err(|e| ApiError::bad_request(format!("invalid project id: {e}")))?;
    let resolved = state
        .tenants
        .resolve_project_access(&user.user_id, &project_id)
        .map_err(map_acl_err)?;
    let Some((project, role)) = resolved else {
        return Err(ApiError::not_found(format!("project not found: {project_id}")));
    };
    Ok(Json(project_json(&project, Some(role))))
}

// ── 团队 / ACL 端点（v2.0）─────────────────────────────────

async fn handle_create_team(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<CreateTeamRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    let team_id = match req.team_id.as_deref() {
        Some(raw) => {
            validate_id("team", raw).map_err(|e| ApiError::bad_request(format!("invalid team id: {e}")))?;
            Some(raw.to_string())
        }
        None => None,
    };
    let name = match req.name.as_deref() {
        Some(raw) => normalize_name("name", raw, MAX_NAME_BYTES)?,
        None => match &team_id {
            Some(id) => id.clone(),
            None => return Err(ApiError::bad_request("'name' is required when 'team_id' is omitted")),
        },
    };
    let team = state
        .tenants
        .create_team(&user.user_id, team_id.as_deref(), &name)
        .map_err(map_acl_err)?;
    let mut v = team_json(&team, Some(Role::Owner));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
    }
    Ok((StatusCode::CREATED, Json(v)))
}

async fn handle_list_teams(State(state): State<ApiState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    let teams = state
        .tenants
        .list_teams_for_user(&user.user_id)
        .map_err(|e| ApiError::internal("list_teams", e))?;
    let teams: Vec<Value> = teams
        .iter()
        .map(|t| {
            let role = TenantManager::team_role(t, &user.user_id);
            team_json(t, role)
        })
        .collect();
    let count = teams.len();
    Ok(Json(json!({"ok": true, "teams": teams, "count": count})))
}

async fn handle_get_team(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(team_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("team", &team_id).map_err(|e| ApiError::bad_request(format!("invalid team id: {e}")))?;
    let accessible = state
        .tenants
        .accessible_team(&user.user_id, &team_id)
        .map_err(map_acl_err)?;
    let Some((team, role)) = accessible else {
        return Err(ApiError::not_found(format!("team not found: {team_id}")));
    };
    let mut v = team_json(&team, Some(role));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
    }
    Ok(Json(v))
}

async fn handle_delete_team(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(team_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("team", &team_id).map_err(|e| ApiError::bad_request(format!("invalid team id: {e}")))?;
    let (team, unlinked) = state
        .tenants
        .delete_team(&user.user_id, &team_id)
        .map_err(map_acl_err)?;
    Ok(Json(json!({
        "ok": true,
        "deleted": team.team_id,
        "unlinked_projects": unlinked,
    })))
}

async fn handle_add_team_member(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(team_id): Path<String>,
    body: Result<Json<AddTeamMemberRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("team", &team_id).map_err(|e| ApiError::bad_request(format!("invalid team id: {e}")))?;
    validate_id("user", &req.user_id).map_err(|e| ApiError::bad_request(format!("invalid user id: {e}")))?;
    let team = state
        .tenants
        .add_or_update_team_member(&user.user_id, &team_id, &req.user_id, &req.role)
        .map_err(map_acl_err)?;
    let member = team
        .members
        .iter()
        .find(|m| m.user_id == req.user_id)
        .map(|m| json!({"user_id": m.user_id, "role": m.role}))
        .unwrap_or(Value::Null);
    Ok(Json(json!({
        "ok": true,
        "team_id": team.team_id,
        "member": member,
        "members": team.members.iter().map(|m| json!({"user_id": m.user_id, "role": m.role})).collect::<Vec<_>>(),
    })))
}

async fn handle_list_team_members(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(team_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("team", &team_id).map_err(|e| ApiError::bad_request(format!("invalid team id: {e}")))?;
    let accessible = state
        .tenants
        .accessible_team(&user.user_id, &team_id)
        .map_err(map_acl_err)?;
    let Some((team, role)) = accessible else {
        return Err(ApiError::not_found(format!("team not found: {team_id}")));
    };
    if !role.can_admin() {
        return Err(ApiError::forbidden("team admin role required to list members"));
    }
    let members: Vec<Value> = team
        .members
        .iter()
        .map(|m| json!({"user_id": m.user_id, "role": m.role}))
        .collect();
    let count = members.len();
    Ok(Json(json!({
        "ok": true,
        "team_id": team.team_id,
        "role": role.as_str(),
        "members": members,
        "count": count,
    })))
}

async fn handle_remove_team_member(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path((team_id, user_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let actor = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("team", &team_id).map_err(|e| ApiError::bad_request(format!("invalid team id: {e}")))?;
    validate_id("user", &user_id).map_err(|e| ApiError::bad_request(format!("invalid user id: {e}")))?;
    let team = state
        .tenants
        .remove_team_member(&actor.user_id, &team_id, &user_id)
        .map_err(map_acl_err)?;
    Ok(Json(json!({
        "ok": true,
        "team_id": team.team_id,
        "removed": user_id,
        "members": team.members.iter().map(|m| json!({"user_id": m.user_id, "role": m.role})).collect::<Vec<_>>(),
    })))
}

// ── 项目分享端点（project admin+）───────────────────────────

async fn handle_add_share(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Result<Json<ShareRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("project", &project_id).map_err(|e| ApiError::bad_request(format!("invalid project id: {e}")))?;
    let (project, share) = state
        .tenants
        .add_project_share(&user.user_id, &project_id, &req.subject, &req.id, &req.role)
        .map_err(map_acl_err)?;
    Ok(Json(json!({
        "ok": true,
        "project_id": project.project_id,
        "share": share_json(&share),
        "shared_with": shares_json(&project),
    })))
}

async fn handle_add_share_path(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path((project_id, subject, subject_id)): Path<(String, String, String)>,
    body: Result<Json<ShareRoleRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("project", &project_id).map_err(|e| ApiError::bad_request(format!("invalid project id: {e}")))?;
    let (project, share) = state
        .tenants
        .add_project_share(&user.user_id, &project_id, &subject, &subject_id, &req.role)
        .map_err(map_acl_err)?;
    Ok(Json(json!({
        "ok": true,
        "project_id": project.project_id,
        "share": share_json(&share),
        "shared_with": shares_json(&project),
    })))
}

async fn handle_list_shares(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("project", &project_id).map_err(|e| ApiError::bad_request(format!("invalid project id: {e}")))?;
    let (project, role) = state
        .tenants
        .list_project_shares(&user.user_id, &project_id)
        .map_err(map_acl_err)?;
    let shared_with = shares_json(&project);
    let count = shared_with.len();
    Ok(Json(json!({
        "ok": true,
        "project_id": project.project_id,
        "role": role.as_str(),
        "shared_with": shared_with,
        "count": count,
    })))
}

async fn handle_remove_share(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path((project_id, subject, subject_id)): Path<(String, String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user = authenticate(&state, &headers)?;
    require_team_license(&state)?;
    validate_id("project", &project_id).map_err(|e| ApiError::bad_request(format!("invalid project id: {e}")))?;
    let project = state
        .tenants
        .remove_project_share(&user.user_id, &project_id, &subject, &subject_id)
        .map_err(map_acl_err)?;
    Ok(Json(json!({
        "ok": true,
        "project_id": project.project_id,
        "removed": {"subject": subject, "id": subject_id},
        "shared_with": shares_json(&project),
    })))
}

// ── v2 请求类型 ─────────────────────────────────────────────

#[derive(Debug, Deserialize, Default)]
struct V2RememberRequest {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    memory: Option<Memory>,
    #[serde(default)]
    event_id: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    scope: Option<ScopeV2>,
    #[serde(default)]
    anchors: Vec<AnchorV2>,
    #[serde(default)]
    links: Vec<LinkV2>,
    #[serde(default)]
    provenance: Option<ProvenanceV2>,
    #[serde(default)]
    retention: Option<RetentionV2>,
    #[serde(default)]
    valid_from_ns: Option<i64>,
    #[serde(default)]
    valid_to_ns: Option<i64>,
    #[serde(default)]
    review_by_ns: Option<i64>,
    #[serde(default)]
    timeline: Option<String>,
    #[serde(default)]
    presentation_order: Option<i64>,
    #[serde(default)]
    capture: bool,
    #[serde(default)]
    quarantine: bool,
    #[serde(default)]
    ttl_days: Option<i64>,
    #[serde(default)]
    expected_revision: Option<u64>,
    #[serde(default)]
    extensions: Option<Value>,
    /// 回放/测试用 now 覆盖（不传用系统时钟）。
    #[serde(default)]
    now_ns: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
struct GetMemoryQuery {
    include_content: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct V2DeleteQuery {
    mode: Option<String>,
    reason: Option<String>,
    expected_revision: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct V2InvalidateRequest {
    #[serde(default)]
    op: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    expected_revision: Option<u64>,
    #[serde(default)]
    from_id: Option<String>,
    #[serde(default)]
    to_id: Option<String>,
    #[serde(default)]
    link_type: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    provenance: Option<ProvenanceV2>,
}

// ── v2 错误映射 / 小工具 ────────────────────────────────────

/// Store 域错误 → HTTP 状态：`version_conflict:` → 409；
/// `always_requires_confirmed_authority` / `crypto_shred_requires_master_key` → 400；
/// `not found` → 404；其余校验错误 → 400；存储/内部错误 → 500。
fn map_domain_err(e: anyhow::Error) -> ApiError {
    let msg = format!("{e:#}");
    if msg.starts_with("version_conflict:") {
        return ApiError::new(StatusCode::CONFLICT, "version_conflict", msg);
    }
    if msg.contains("always_requires_confirmed_authority") {
        return ApiError::bad_request(msg);
    }
    if msg.contains("crypto_shred_requires_master_key") {
        return ApiError::bad_request(msg);
    }
    if msg.starts_with("not_found:") || msg.contains("not found") || msg.contains("memory not found") {
        return ApiError::not_found(msg);
    }
    let lower = msg.to_ascii_lowercase();
    if lower.contains("redb")
        || lower.contains("database")
        || lower.contains("i/o")
        || lower.contains("io error")
        || lower.contains("commit")
        || lower.contains("corrupt")
        || lower.contains("txn")
    {
        return ApiError::internal("store operation", e);
    }
    ApiError::bad_request(msg)
}

fn capabilities_json() -> Value {
    let hybrid = std::env::var("TAODB_HYBRID")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false);
    json!({
        "schema": crate::schema::SCHEMA_VERSION,
        "lexical": true,
        "vector": false,
        "hints": true,
        "links": true,
        "hybrid": hybrid,
        "brief": true,
        "audit": true,
    })
}

fn body_u64(body: &Value, key: &str) -> Result<Option<u64>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| ApiError::bad_request(format!("invalid {key}: expected a non-negative integer"))),
        Some(Value::String(s)) => s
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| ApiError::bad_request(format!("invalid {key} '{s}': expected an integer"))),
        Some(_) => Err(ApiError::bad_request(format!("invalid {key}: expected an integer"))),
    }
}

fn body_i64(body: &Value, key: &str) -> Result<Option<i64>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| ApiError::bad_request(format!("invalid {key}: expected an integer"))),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(|_| ApiError::bad_request(format!("invalid {key} '{s}': expected an integer"))),
        Some(_) => Err(ApiError::bad_request(format!("invalid {key}: expected an integer"))),
    }
}

fn body_str<'a>(body: &'a Value, key: &str) -> Result<Option<&'a str>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(ApiError::bad_request(format!("invalid {key}: expected a string"))),
    }
}

fn body_ids(body: &Value, key: &str) -> Result<Option<Vec<String>>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            let mut ids = Vec::with_capacity(arr.len());
            for v in arr {
                let s = v
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request(format!("invalid {key}: expected an array of strings")))?;
                ids.push(parse_ulid_param(s)?);
            }
            Ok(Some(ids))
        }
        Some(_) => Err(ApiError::bad_request(format!(
            "invalid {key}: expected an array of strings"
        ))),
    }
}

fn body_string_list(body: &Value, key: &str) -> Result<Vec<String>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                let s = v
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request(format!("invalid {key}: expected an array of strings")))?;
                out.push(s.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(ApiError::bad_request(format!(
            "invalid {key}: expected an array of strings"
        ))),
    }
}

// ── v2 记忆写入 / 读取 / 失效 / 删除 ────────────────────────

async fn handle_v2_remember(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<V2RememberRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, role) = require_user_project(&state, &headers)?;
    require_write_role(role)?;
    let mut memory = match (req.text, req.memory) {
        (Some(text), None) => {
            if text.trim().is_empty() {
                return Err(ApiError::bad_request("text must not be empty"));
            }
            if text.len() > crate::model::MAX_TEXT_BYTES {
                return Err(ApiError::bad_request(format!(
                    "text is too long ({} bytes, max {})",
                    text.len(),
                    crate::model::MAX_TEXT_BYTES
                )));
            }
            let mut m = Memory::from_text(&text);
            // HTTP text 入库默认墙上时钟来源，不参与叙事锚点推导（同 v1）。
            m.time.precision = crate::model::PRECISION_WALLCLOCK.to_string();
            m
        }
        (None, Some(m)) => m,
        (Some(_), Some(_)) => {
            return Err(ApiError::bad_request("provide either 'text' or 'memory', not both"));
        }
        (None, None) => {
            return Err(ApiError::bad_request("either 'text' or 'memory' is required"));
        }
    };
    if let Some(eid) = &req.event_id {
        let ulid = ulid::Ulid::from_string(eid).map_err(|_| {
            ApiError::bad_request(format!(
                "invalid event_id '{eid}': ULID must be 26 chars from Crockford Base32 (0-9, A-H, J-N, P-T, V-Z), e.g. 01ARZ3NDEKTSV4RRFFQ69G5FAV"
            ))
        })?;
        memory.id = ulid;
    }
    validate_memory_input(&memory)?;
    for (field, value) in [
        ("valid_from_ns", req.valid_from_ns),
        ("valid_to_ns", req.valid_to_ns),
        ("review_by_ns", req.review_by_ns),
        ("now_ns", req.now_ns),
    ] {
        if let Some(v) = value {
            validate_time_ns(field, v)?;
        }
    }
    if let (Some(from), Some(to)) = (req.valid_from_ns, req.valid_to_ns)
        && from > to
    {
        return Err(ApiError::bad_request("valid_from_ns must be <= valid_to_ns"));
    }
    if let Some(tier) = &req.tier
        && !crate::schema::is_valid_tier(tier)
    {
        return Err(ApiError::bad_request(format!(
            "invalid tier '{tier}'; expected one of {:?}",
            crate::schema::TIERS
        )));
    }
    if let Some(kind) = &req.kind
        && !crate::schema::is_user_kind(kind)
    {
        return Err(ApiError::bad_request(format!(
            "invalid kind '{kind}'; expected one of {:?}",
            crate::schema::USER_KINDS
        )));
    }
    // HTTP 用户 token 写入默认 provenance：user_explicit / user / actor=user_id。
    let provenance = req.provenance.unwrap_or_else(|| ProvenanceV2 {
        source: "user_explicit".to_string(),
        authority: "user".to_string(),
        actor: user.user_id.clone(),
        session: None,
        model: None,
        confidence: 1.0,
    });
    let actor = user.user_id.clone();
    let opts = RememberOptions {
        kind: req.kind,
        tier: req.tier,
        scope: req.scope,
        anchors: req.anchors,
        links: req.links,
        provenance: Some(provenance),
        retention: req.retention,
        valid_from_ns: req.valid_from_ns,
        valid_to_ns: req.valid_to_ns,
        review_by_ns: req.review_by_ns,
        timeline: req.timeline,
        presentation_order: req.presentation_order,
        capture: req.capture,
        quarantine: req.quarantine,
        ttl_days: req.ttl_days,
        expected_revision: req.expected_revision,
        extensions: req.extensions,
        actor: Some(actor),
        now_ns: req.now_ns,
    };
    let store = state.get_or_open_store(&uid, &pid)?;
    let tenants = state.tenants.clone();
    let user_for_quota = user.clone();
    let (uid2, pid2) = (uid.clone(), pid.clone());
    let incoming = serde_json::to_vec(&memory).map(|v| v.len() as u64).unwrap_or(0);
    let result: WriteResult = spawn_blocking_api("v2_remember", move || -> Result<WriteResult, ApiError> {
        check_storage_quota(&tenants, &user_for_quota, &uid2, &pid2, incoming)?;
        store.remember(&memory, &opts).map_err(map_domain_err)
    })
    .await?;
    let rec = &result.record;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "memory_id": rec.id,
            "id": rec.id,
            "kind": rec.kind,
            "tier": rec.tier,
            "status": rec.status,
            "revision": rec.version.revision,
            "content_hash": rec.version.content_hash,
            "time_ns": rec.time.occurred.absolute_ns,
            "warnings": result.warnings,
            "possible_duplicates": result.possible_duplicates,
            "possible_conflicts": result.possible_conflicts,
            "audit_seq": result.audit_seq,
            "record": rec,
        })),
    ))
}

async fn handle_v2_get_memory(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(memory_id): Path<String>,
    q: Result<AxumQuery<GetMemoryQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let AxumQuery(q) = q.map_err(query_rejection)?;
    let include_content = parse_bool_query("include_content", q.include_content.as_deref(), true)?;
    let (_, uid, pid, _) = require_user_project(&state, &headers)?;
    let target = parse_ulid_param(&memory_id)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let target2 = target.clone();
    let record: Option<RecordEnvelope> =
        spawn_blocking_api("v2_get", move || -> Result<Option<RecordEnvelope>, ApiError> {
            Ok(store.get_record(&target2))
        })
        .await?;
    let Some(record) = record else {
        return Err(ApiError::not_found(format!("memory not found: {memory_id}")));
    };
    let mut resp = json!({"ok": true, "id": record.id});
    if include_content {
        resp["record"] = json!(record);
    } else {
        resp["meta"] = json!(record.meta());
    }
    Ok(Json(resp))
}

async fn handle_v2_invalidate(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(memory_id): Path<String>,
    body: Result<Json<V2InvalidateRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, role) = require_user_project(&state, &headers)?;
    require_write_role(role)?;
    let target = parse_ulid_param(&memory_id)?;
    let op = req.op.as_deref().unwrap_or("supersede").trim().to_ascii_lowercase();
    let store = state.get_or_open_store(&uid, &pid)?;
    let actor = user.user_id.clone();
    let expected_revision = req.expected_revision;
    match op.as_str() {
        "supersede" => {
            let reason = match req.reason.as_deref() {
                Some(r) => normalize_name("reason", r, MAX_REASON_BYTES)?,
                None => "superseded".to_string(),
            };
            let custom_text = match req.text.as_deref() {
                Some(t) => {
                    if t.trim().is_empty() {
                        return Err(ApiError::bad_request("text must not be empty"));
                    }
                    if t.len() > crate::model::MAX_TEXT_BYTES {
                        return Err(ApiError::bad_request(format!(
                            "text is too long ({} bytes, max {})",
                            t.len(),
                            crate::model::MAX_TEXT_BYTES
                        )));
                    }
                    Some(t.to_string())
                }
                None => None,
            };
            let target2 = target.clone();
            let reason2 = reason.clone();
            let actor2 = actor.clone();
            let outcome: SupersedeOutcome =
                spawn_blocking_api("v2_supersede", move || -> Result<SupersedeOutcome, ApiError> {
                    let original = store
                        .get_by_id(&target2)
                        .ok_or_else(|| ApiError::not_found(format!("memory not found: {target2}")))?;
                    if original.is_supersession() {
                        return Err(ApiError::bad_request("cannot supersede a supersession record"));
                    }
                    let original_text = crate::schema::text_of_memory(&original);
                    let what = match &custom_text {
                        Some(t) => t.clone(),
                        None => format!("[SUPERSEDED {target2}] {original_text} | REASON: {reason2}"),
                    };
                    let mut containers: Vec<String> = vec!["__supersession__".to_string()];
                    containers.extend(original.space.containers.iter().cloned());
                    let mut sup = original.clone();
                    sup.id = ulid::Ulid::new();
                    sup.space = SpatialCoord {
                        containers,
                        topology: original.space.topology.clone(),
                        shape: None,
                        orientation: None,
                        geo: None,
                    };
                    sup.events = vec![Event {
                        time_offset_ns: 0,
                        what,
                        who: None,
                        to: None,
                        with: None,
                        senses: vec![],
                    }];
                    sup.bodies = vec![];
                    sup.emotion = vec![];
                    sup.potential = vec![];
                    sup.potential_energy = 0.3;
                    sup.energy_floor = 0.3;
                    sup.memory_type = MemoryType::Supersession;
                    sup.chapter_index = String::new();
                    sup.senses = vec![];
                    let opts = SupersedeOptions {
                        reason: Some(reason2),
                        expected_revision,
                        actor: Some(actor2),
                        now_ns: None,
                    };
                    store.supersede_checked(&target2, &sup, &opts).map_err(map_domain_err)
                })
                .await?;
            Ok(Json(json!({
                "ok": true,
                "op": "supersede",
                "supersession_id": outcome.supersession_id,
                "supersedes": outcome.target_id,
                "target_id": outcome.target_id,
                "revision": outcome.revision,
                "reason": reason,
                "original_preserved": true,
            })))
        }
        "retract" => {
            let reason = match req.reason.as_deref() {
                Some(r) if !r.trim().is_empty() => normalize_name("reason", r, MAX_REASON_BYTES)?,
                _ => return Err(ApiError::bad_request("'reason' is required for op=retract")),
            };
            let provenance = req.provenance.unwrap_or_else(|| ProvenanceV2 {
                source: "user_explicit".to_string(),
                authority: "user".to_string(),
                actor: actor.clone(),
                session: None,
                model: None,
                confidence: 1.0,
            });
            let target2 = target.clone();
            let reason2 = reason.clone();
            let actor2 = actor.clone();
            let retracted = spawn_blocking_api("v2_retract", move || -> Result<bool, ApiError> {
                store
                    .retract(&target2, &reason2, expected_revision, &actor2, Some(provenance))
                    .map_err(map_domain_err)
            })
            .await?;
            if !retracted {
                return Err(ApiError::not_found(format!("memory not found: {memory_id}")));
            }
            Ok(Json(json!({
                "ok": true,
                "op": "retract",
                "id": target,
                "retracted": true,
                "reason": reason,
            })))
        }
        "link" => {
            let from = match req.from_id.as_deref() {
                Some(f) => parse_ulid_param(f)?,
                None => target.clone(),
            };
            let to = match req.to_id.as_deref() {
                Some(t) => parse_ulid_param(t)?,
                None => return Err(ApiError::bad_request("'to_id' is required for op=link")),
            };
            let link_type = req
                .link_type
                .as_deref()
                .unwrap_or("related")
                .trim()
                .to_ascii_lowercase();
            // 用户可写的 link 类型（派生 derived_from 由 consolidate 维护，不走手工 link）。
            const USER_LINK_TYPES: [&str; 4] = ["refines", "contradicts", "depends_on", "related"];
            if !USER_LINK_TYPES.contains(&link_type.as_str()) {
                return Err(ApiError::bad_request(format!(
                    "invalid link_type '{link_type}'; expected one of {USER_LINK_TYPES:?}"
                )));
            }
            let from2 = from.clone();
            let to2 = to.clone();
            let link_type2 = link_type.clone();
            let actor2 = actor.clone();
            spawn_blocking_api("v2_link", move || -> Result<(), ApiError> {
                store
                    .add_link(&from2, &to2, &link_type2, expected_revision, &actor2)
                    .map_err(map_domain_err)
            })
            .await?;
            Ok(Json(json!({
                "ok": true,
                "op": "link",
                "from_id": from,
                "to_id": to,
                "link_type": link_type,
            })))
        }
        other => Err(ApiError::bad_request(format!(
            "unknown invalidate op '{other}'; expected supersede|retract|link"
        ))),
    }
}

async fn handle_v2_delete_memory(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(memory_id): Path<String>,
    q: Result<AxumQuery<V2DeleteQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let AxumQuery(q) = q.map_err(query_rejection)?;
    let (user, uid, pid, role) = require_user_project(&state, &headers)?;
    require_write_role(role)?;
    let target = parse_ulid_param(&memory_id)?;
    let mode = match q.mode.as_deref() {
        None => RetireMode::Purge,
        Some(raw) => RetireMode::parse(raw).ok_or_else(|| {
            ApiError::bad_request(format!(
                "invalid mode '{raw}'; expected purge|archive|tombstone|crypto_shred"
            ))
        })?,
    };
    let expected_revision = match q.expected_revision.as_deref() {
        None => None,
        Some(raw) => Some(raw.trim().parse::<u64>().map_err(|_| {
            ApiError::bad_request(format!(
                "invalid expected_revision '{raw}': expected a non-negative integer"
            ))
        })?),
    };
    let reason = match q.reason.as_deref() {
        Some(r) => Some(normalize_name("reason", r, MAX_REASON_BYTES)?),
        None => None,
    };
    let store = state.get_or_open_store(&uid, &pid)?;
    let actor = user.user_id.clone();
    let target2 = target.clone();
    let outcome: RetireOutcome = spawn_blocking_api("v2_retire", move || -> Result<RetireOutcome, ApiError> {
        store
            .retire_with_reason(&target2, mode, expected_revision, Some(&actor), reason.as_deref())
            .map_err(map_domain_err)
    })
    .await?;
    if !outcome.found {
        return Err(ApiError::not_found(format!("memory not found: {memory_id}")));
    }
    Ok(Json(json!({
        "ok": true,
        "id": outcome.id,
        "mode": outcome.mode.as_str(),
        "revision": outcome.revision,
        "audit_seq": outcome.audit_seq,
        "deleted": outcome.mode == RetireMode::Purge,
    })))
}

// ── v2 召回 / brief ─────────────────────────────────────────

async fn handle_v2_recall(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<RecallRequestV2>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, _) = require_user_project(&state, &headers)?;
    state.consume_recall(&user)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let out = spawn_blocking_api("v2_recall", move || -> Result<Value, ApiError> {
        let output = crate::pipeline::recall_v2(&store, &req);
        serde_json::to_value(output).map_err(|e| ApiError::internal("serialize recall output", e))
    })
    .await?;
    Ok(Json(out))
}

async fn handle_v2_brief(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<BriefRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(json_rejection)?;
    let (user, uid, pid, _) = require_user_project(&state, &headers)?;
    state.consume_recall(&user)?;
    let store = state.get_or_open_store(&uid, &pid)?;
    let out = spawn_blocking_api("v2_brief", move || -> Result<Value, ApiError> {
        let output = crate::brief::compile_brief(&store, &req);
        serde_json::to_value(output).map_err(|e| ApiError::internal("serialize brief output", e))
    })
    .await?;
    Ok(Json(out))
}

// ── v2 维护 ─────────────────────────────────────────────────

const V2_READ_OPS: [&str; 6] = ["stats", "audit", "verify_audit", "inbox", "timelines", "migrate_info"];
const V2_WRITE_OPS: [&str; 8] = [
    "decay",
    "reindex",
    "promote",
    "reject",
    "sweep_inbox",
    "consolidate",
    "rollback_derived",
    "timeline_add",
];

async fn handle_v2_maintain(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(json_rejection)?;
    if !body.is_object() {
        return Err(ApiError::bad_request("maintain body must be a JSON object"));
    }
    let (user, uid, pid, role) = require_user_project(&state, &headers)?;
    let op = body
        .get("op")
        .and_then(|v| v.as_str())
        .unwrap_or("stats")
        .trim()
        .to_ascii_lowercase();
    let is_read = V2_READ_OPS.contains(&op.as_str());
    let is_write = V2_WRITE_OPS.contains(&op.as_str());
    if !is_read && !is_write {
        return Err(ApiError::bad_request(format!(
            "unknown maintain op '{op}'; expected one of {:?}",
            V2_READ_OPS.iter().chain(V2_WRITE_OPS.iter()).collect::<Vec<_>>()
        )));
    }
    if is_write {
        require_write_role(role)?;
    }
    let store = state.get_or_open_store(&uid, &pid)?;
    let actor = user.user_id.clone();
    let limits = state.limits.clone();
    match op.as_str() {
        "stats" => {
            let tenants = state.tenants.clone();
            let store2 = store.clone();
            let uid2 = uid.clone();
            let pid2 = pid.clone();
            let out = spawn_blocking_api("v2_maintain_stats", move || -> Result<Value, ApiError> {
                let db_path = tenants
                    .try_project_db_path(&uid2, &pid2)
                    .map_err(|e| ApiError::internal("resolve project db path", e))?;
                let storage_bytes = dir_size(&db_path).map_err(|e| ApiError::internal("dir_size", e))?;
                let now = now_ns();
                let inbox = store2.inbox(now);
                let timelines = store2.timelines();
                let verification = store2.verify_audit();
                let format = store2.format_info();
                let hybrid = capabilities_json();
                let records = store2.all_records();
                let mut by_kind: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                let mut by_status: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                let mut derived = 0usize;
                for rec in &records {
                    *by_kind.entry(rec.kind.clone()).or_insert(0) += 1;
                    *by_status.entry(rec.status.clone()).or_insert(0) += 1;
                    if rec.links.iter().any(|l| l.link_type == "derived_from") {
                        derived += 1;
                    }
                }
                let inbox_open = inbox.iter().filter(|i| i.status == "inbox").count();
                let quarantined = inbox.iter().filter(|i| i.status == "quarantined").count();
                let expired = inbox.iter().filter(|i| i.expired).count();
                Ok(json!({
                    "ok": true,
                    "op": "stats",
                    "memory_count": store2.count(),
                    "storage_bytes": storage_bytes,
                    "schema": crate::schema::SCHEMA_VERSION,
                    "schema_version": crate::schema::SCHEMA_VERSION,
                    "supported_format": crate::schema::DATA_FORMAT_VERSION_V2,
                    "capabilities": hybrid,
                    "limits": {
                        "rate_limit_per_min": limits.rate_limit_per_min,
                        "max_body_bytes": limits.max_body_bytes,
                        "store_lru_capacity": limits.store_lru_capacity,
                    },
                    "audit": {
                        "ok": verification.ok,
                        "count": verification.count,
                        "first_bad_seq": verification.first_bad_seq,
                        "head_hash": verification.head_hash,
                    },
                    "inbox": {
                        "count": inbox.len(),
                        "inbox": inbox_open,
                        "quarantined": quarantined,
                        "expired": expired,
                        "now_ns": now,
                        "items": inbox,
                    },
                    "timelines": timelines,
                    "record_counts": {
                        "total": records.len(),
                        "by_kind": by_kind,
                        "by_status": by_status,
                        "derived": derived,
                    },
                    "format": {
                        "format": format.format,
                        "codec": format.codec,
                        "schema": crate::schema::SCHEMA_VERSION,
                        "written_by": format.written_by,
                        "origin": format.origin,
                    },
                }))
            })
            .await?;
            Ok(Json(out))
        }
        "decay" => {
            let store2 = store.clone();
            let out = spawn_blocking_api("v2_maintain_decay", move || -> Result<Value, ApiError> {
                let (anchor, source) = crate::recall::derive_narrative_anchor_ex(&store2, &[]);
                store2
                    .decay_all_narrative(anchor)
                    .map_err(|e| ApiError::internal("decay_all_narrative", e))?;
                Ok(json!({
                    "ok": true,
                    "op": "decay",
                    "anchor": anchor,
                    "anchor_ns": anchor,
                    "anchor_source": source.as_str(),
                    "memory_count": store2.count(),
                }))
            })
            .await?;
            Ok(Json(out))
        }
        "reindex" => {
            let store2 = store.clone();
            let out = spawn_blocking_api("v2_maintain_reindex", move || -> Result<Value, ApiError> {
                let (processed, senses, body, emotion) = store2
                    .backfill_structural_projection()
                    .map_err(|e| ApiError::internal("backfill_structural_projection", e))?;
                let sense_index = store2
                    .rebuild_sense_index()
                    .map_err(|e| ApiError::internal("rebuild_sense_index", e))?;
                Ok(json!({
                    "ok": true,
                    "op": "reindex",
                    "processed": processed,
                    "senses": senses,
                    "body": body,
                    "emotion": emotion,
                    "scanned": processed,
                    "senses_projected": senses,
                    "body_projected": body,
                    "emotion_projected": emotion,
                    "sense_index": sense_index,
                    "memory_count": store2.count(),
                }))
            })
            .await?;
            Ok(Json(out))
        }
        "audit" => {
            let after_seq = body_u64(&body, "after_seq")?;
            let limit = body_u64(&body, "limit")?
                .map(|v| v as usize)
                .unwrap_or(100)
                .clamp(1, 1000);
            let store2 = store.clone();
            let events = spawn_blocking_api(
                "v2_maintain_audit",
                move || -> Result<Vec<crate::audit::AuditEvent>, ApiError> { Ok(store2.audit_log(after_seq, limit)) },
            )
            .await?;
            let count = events.len();
            let next_after_seq = events.last().map(|e| e.seq);
            Ok(Json(json!({
                "ok": true,
                "op": "audit",
                "after_seq": after_seq,
                "limit": limit,
                "events": events,
                "count": count,
                "next_after_seq": next_after_seq,
            })))
        }
        "verify_audit" => {
            let store2 = store.clone();
            let verification =
                spawn_blocking_api("v2_maintain_verify_audit", move || Ok(store2.verify_audit())).await?;
            let valid = verification.ok;
            let count = verification.count;
            let first_bad_seq = verification.first_bad_seq;
            let head_hash = verification.head_hash.clone();
            Ok(Json(json!({
                "ok": true,
                "op": "verify_audit",
                "verified": valid,
                "valid": valid,
                "count": count,
                "first_bad_seq": first_bad_seq,
                "head_hash": head_hash,
                "audit": verification,
            })))
        }
        "inbox" => {
            let now = body_i64(&body, "now_ns")?.unwrap_or_else(now_ns);
            validate_time_ns("now_ns", now)?;
            let limit = body_u64(&body, "limit")?
                .map(|v| v as usize)
                .unwrap_or(100)
                .clamp(1, 1000);
            let store2 = store.clone();
            let items = spawn_blocking_api("v2_maintain_inbox", move || Ok(store2.inbox(now))).await?;
            let total = items.len();
            let inbox_n = items.iter().filter(|i| i.status == "inbox").count();
            let quarantined = items.iter().filter(|i| i.status == "quarantined").count();
            let expired = items.iter().filter(|i| i.expired).count();
            let truncated = total > limit;
            let items: Vec<_> = items.into_iter().take(limit).collect();
            let count = items.len();
            Ok(Json(json!({
                "ok": true,
                "op": "inbox",
                "now_ns": now,
                "items": items,
                "count": count,
                "total": total,
                "inbox": inbox_n,
                "quarantined": quarantined,
                "expired": expired,
                "truncated": truncated,
            })))
        }
        "promote" => {
            let ids =
                body_ids(&body, "ids")?.ok_or_else(|| ApiError::bad_request("'ids' is required for op=promote"))?;
            if ids.is_empty() {
                return Err(ApiError::bad_request("'ids' must not be empty"));
            }
            let authority = body_str(&body, "authority")?.unwrap_or("user_confirmed").to_string();
            let kind = body_str(&body, "kind")?.map(str::to_string);
            let tier = body_str(&body, "tier")?.map(str::to_string);
            let authority_resp = authority.clone();
            let kind_resp = kind.clone();
            let tier_resp = tier.clone();
            let store2 = store.clone();
            let actor2 = actor.clone();
            let promoted = spawn_blocking_api("v2_maintain_promote", move || -> Result<Vec<String>, ApiError> {
                store2
                    .promote_inbox(&ids, &authority, kind.as_deref(), tier.as_deref(), &actor2)
                    .map_err(map_domain_err)
            })
            .await?;
            let count = promoted.len();
            Ok(Json(json!({
                "ok": true,
                "op": "promote",
                "promoted": promoted,
                "count": count,
                "authority": authority_resp,
                "kind": kind_resp,
                "tier": tier_resp,
            })))
        }
        "reject" => {
            let ids =
                body_ids(&body, "ids")?.ok_or_else(|| ApiError::bad_request("'ids' is required for op=reject"))?;
            if ids.is_empty() {
                return Err(ApiError::bad_request("'ids' must not be empty"));
            }
            let reason = body_str(&body, "reason")?.map(str::to_string);
            let now = body_i64(&body, "now_ns")?;
            let ids_resp = ids.clone();
            let reason_resp = reason.clone();
            let store2 = store.clone();
            let actor2 = actor.clone();
            let rejected = spawn_blocking_api("v2_maintain_reject", move || -> Result<usize, ApiError> {
                store2
                    .reject_inbox(&ids, reason.as_deref(), &actor2, now)
                    .map_err(map_domain_err)
            })
            .await?;
            Ok(Json(json!({
                "ok": true,
                "op": "reject",
                "rejected": rejected,
                "count": rejected,
                "ids": ids_resp,
                "reason": reason_resp,
            })))
        }
        "sweep_inbox" => {
            let now = body_i64(&body, "now_ns")?.unwrap_or_else(now_ns);
            validate_time_ns("now_ns", now)?;
            let store2 = store.clone();
            let actor2 = actor.clone();
            let swept = spawn_blocking_api("v2_maintain_sweep_inbox", move || -> Result<usize, ApiError> {
                store2.sweep_expired_inbox(now, &actor2).map_err(map_domain_err)
            })
            .await?;
            Ok(Json(
                json!({"ok": true, "op": "sweep_inbox", "swept": swept, "count": swept, "now_ns": now}),
            ))
        }
        "consolidate" => {
            let text = body_str(&body, "text")?
                .ok_or_else(|| ApiError::bad_request("'text' is required for op=consolidate"))?
                .to_string();
            if text.trim().is_empty() {
                return Err(ApiError::bad_request("'text' must not be empty"));
            }
            if text.len() > crate::model::MAX_TEXT_BYTES {
                return Err(ApiError::bad_request(format!(
                    "text is too long ({} bytes, max {})",
                    text.len(),
                    crate::model::MAX_TEXT_BYTES
                )));
            }
            let derived_from = body_ids(&body, "derived_from")?
                .ok_or_else(|| ApiError::bad_request("'derived_from' is required for op=consolidate"))?;
            if derived_from.is_empty() {
                return Err(ApiError::bad_request("'derived_from' must not be empty"));
            }
            let kind = body_str(&body, "kind")?.map(str::to_string);
            if let Some(k) = &kind
                && !crate::schema::is_user_kind(k)
            {
                return Err(ApiError::bad_request(format!(
                    "invalid kind '{k}'; expected one of {:?}",
                    crate::schema::USER_KINDS
                )));
            }
            let model = body_str(&body, "model")?.map(str::to_string);
            if let Some(m) = &model {
                validate_len("model", m, MAX_STRING_FIELD_BYTES)?;
            }
            let prompt = body_str(&body, "prompt")?.map(str::to_string);
            if let Some(p) = &prompt {
                validate_len("prompt", p, MAX_REASON_BYTES)?;
            }
            let containers = body_string_list(&body, "containers")?;
            validate_containers("containers", &containers)?;
            let time_ns = body_i64(&body, "time_ns")?;
            if let Some(t) = time_ns {
                validate_time_ns("time_ns", t)?;
            }
            let now = now_ns();
            let mut mem = Memory::from_text(&text);
            mem.space.containers = containers;
            mem.time.absolute_ns = time_ns.unwrap_or(now);
            mem.time.precision = crate::model::PRECISION_WALLCLOCK.to_string();
            let provenance = ProvenanceV2 {
                source: "agent_inferred".to_string(),
                authority: "agent".to_string(),
                actor: actor.clone(),
                session: None,
                model: model.clone(),
                confidence: 1.0,
            };
            let opts = ConsolidateOptions {
                kind,
                provenance: Some(provenance),
                now_ns: None,
                actor: Some(actor.clone()),
                expected_revision: None,
                prompt,
            };
            let derived_resp = derived_from.clone();
            let store2 = store.clone();
            let result: WriteResult =
                spawn_blocking_api("v2_maintain_consolidate", move || -> Result<WriteResult, ApiError> {
                    store2.consolidate(&mem, &derived_from, &opts).map_err(map_domain_err)
                })
                .await?;
            let memory_id = result.record.id.clone();
            let kind = result.record.kind.clone();
            let status = result.record.status.clone();
            let revision = result.record.version.revision;
            let content_hash = result.record.version.content_hash.clone();
            let derived_links: Vec<String> = result
                .record
                .links
                .iter()
                .filter(|l| l.link_type == "derived_from")
                .map(|l| l.target.clone())
                .collect();
            Ok(Json(json!({
                "ok": true,
                "op": "consolidate",
                "memory_id": memory_id,
                "kind": kind,
                "status": status,
                "revision": revision,
                "content_hash": content_hash,
                "derived_from": if derived_links.is_empty() { derived_resp } else { derived_links },
                "record": result.record,
                "warnings": result.warnings,
                "possible_duplicates": result.possible_duplicates,
                "possible_conflicts": result.possible_conflicts,
                "audit_seq": result.audit_seq,
            })))
        }
        "rollback_derived" => {
            let ids = body_ids(&body, "ids")?;
            let ids_resp = ids.clone();
            let store2 = store.clone();
            let actor2 = actor.clone();
            let removed = spawn_blocking_api("v2_maintain_rollback", move || -> Result<usize, ApiError> {
                store2.rollback_derived(ids.as_deref(), &actor2).map_err(map_domain_err)
            })
            .await?;
            Ok(Json(json!({
                "ok": true,
                "op": "rollback_derived",
                "removed": removed,
                "count": removed,
                "ids": ids_resp,
            })))
        }
        "timeline_add" => {
            let raw_name = body_str(&body, "name")?
                .ok_or_else(|| ApiError::bad_request("'name' is required for op=timeline_add"))?;
            let name = normalize_name("name", raw_name, 64)?;
            let unit = body_str(&body, "unit")?.unwrap_or("custom").trim().to_ascii_lowercase();
            if !["chapter", "day", "epoch", "custom"].contains(&unit.as_str()) {
                return Err(ApiError::bad_request(format!(
                    "invalid unit '{unit}'; expected chapter|day|epoch|custom"
                )));
            }
            let epoch_ns = body_i64(&body, "epoch_ns")?;
            if let Some(e) = epoch_ns {
                validate_time_ns("epoch_ns", e)?;
            }
            let description = body_str(&body, "description")?.map(str::to_string);
            if let Some(d) = &description {
                validate_len("description", d, MAX_STRING_FIELD_BYTES)?;
            }
            let def = TimelineDef {
                name,
                unit,
                epoch_ns,
                description,
                created_at_ns: now_ns(),
            };
            let store2 = store.clone();
            let def2 = def.clone();
            spawn_blocking_api("v2_maintain_timeline_add", move || -> Result<(), ApiError> {
                store2.define_timeline(&def2).map_err(map_domain_err)
            })
            .await?;
            Ok(Json(json!({"ok": true, "op": "timeline_add", "timeline": def})))
        }
        "timelines" => {
            let store2 = store.clone();
            let timelines = spawn_blocking_api("v2_maintain_timelines", move || Ok(store2.timelines())).await?;
            let count = timelines.len();
            Ok(Json(
                json!({"ok": true, "op": "timelines", "timelines": timelines, "count": count}),
            ))
        }
        "migrate_info" => {
            let store2 = store.clone();
            let info = spawn_blocking_api("v2_maintain_migrate_info", move || Ok(store2.migration_info())).await?;
            Ok(Json(json!({"ok": true, "op": "migrate_info", "info": info})))
        }
        _ => unreachable!("op validated above"),
    }
}

// ── 启动 / admin token guard ────────────────────────────────

/// 校验 admin token（纯函数，便于测试）：拒绝空 token；默认拒绝 `tk_admin`，除非显式允许不安全默认值。
pub fn validate_admin_token_with(token: &str, allow_insecure_default: bool) -> anyhow::Result<()> {
    if token.trim().is_empty() {
        anyhow::bail!("admin token must not be empty; pass a strong --admin-token (or set TAODB_ADMIN_TOKEN)");
    }
    if token == "tk_admin" && !allow_insecure_default {
        anyhow::bail!(
            "refusing insecure default admin token 'tk_admin'; pass a strong --admin-token (or set TAODB_ALLOW_INSECURE_DEFAULT_ADMIN=1 for local development only)"
        );
    }
    Ok(())
}

/// 从环境变量 `TAODB_ALLOW_INSECURE_DEFAULT_ADMIN` 读取是否允许不安全默认 admin token，并校验。
pub fn validate_admin_token(token: &str) -> anyhow::Result<()> {
    let allow = std::env::var("TAODB_ALLOW_INSECURE_DEFAULT_ADMIN")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false);
    validate_admin_token_with(token, allow)?;
    if token == "tk_admin" {
        eprintln!(
            "warning: TAODB_ALLOW_INSECURE_DEFAULT_ADMIN is enabled; using insecure default admin token 'tk_admin'"
        );
    }
    Ok(())
}

pub async fn run(addr: &str, data_dir: std::path::PathBuf, admin_token: String) -> anyhow::Result<()> {
    validate_admin_token(&admin_token)?;
    let tenants = Arc::new(TenantManager::new(&data_dir));
    std::fs::create_dir_all(&data_dir)?;
    let state = ApiState::new(tenants, admin_token);
    let app = router(state);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("taodb listening on {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
