//! HTTP 契约测试（B-lite / task-6）
//!
//! 用 `tower::ServiceExt::oneshot` 直接驱动真实 `api::router`，覆盖：
//! 鉴权 / admin guard / 路径穿越 / 缺失项目 / 项目与用户创建 / token 哈希落盘 /
//! ingest→recall→constraints→narrative→sensory→supersede→forget 端到端 /
//! 配额与限流 / body 限制 / 字段边界 / LRU。

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use taodb::TenantManager;
use taodb::api::{self, ApiLimits, ApiState};
use taodb::hash::sha256_hex;
use tempdir::TempDir;
use tower::ServiceExt;
use ulid::Ulid;

const ADMIN_TOKEN: &str = "tk_test_admin_0123456789abcdef_STRONG";
const T0: i64 = 1_700_000_000_000_000_000;
const DAY_NS: i64 = 86_400_000_000_000;
const BOB_SECRET_TEXT: &str = "bob-secret-memory";

// ── 测试脚手架 ──────────────────────────────────────────────

struct Resp {
    status: StatusCode,
    json: Value,
    text: String,
    headers: HeaderMap,
}

impl Resp {
    fn code(&self) -> &str {
        self.json["code"].as_str().unwrap_or("")
    }
    fn error(&self) -> &str {
        self.json["error"].as_str().unwrap_or("")
    }
    fn is_error_envelope(&self) -> bool {
        self.json.get("ok") == Some(&Value::Bool(false))
            && self.json.get("error").and_then(|v| v.as_str()).is_some()
            && self.json.get("code").and_then(|v| v.as_str()).is_some()
    }
}

fn base_limits() -> ApiLimits {
    ApiLimits {
        rate_limit_per_min: 600,
        max_body_bytes: api::DEFAULT_MAX_BODY_BYTES,
        store_lru_capacity: 32,
    }
}

struct Env {
    dir: TempDir,
    tenants: Arc<TenantManager>,
    state: ApiState,
    app: Router,
    alice: String,
    bob: String,
}

impl Env {
    fn new() -> Self {
        Self::with_limits(base_limits())
    }

    fn with_limits(limits: ApiLimits) -> Self {
        let dir = TempDir::new("taodb-http-contract").unwrap();
        let tenants = Arc::new(TenantManager::new(dir.path()));
        let alice = tenants.create_user("alice", "alice@example.com").unwrap().api_token;
        let bob = tenants.create_user("bob", "bob@example.com").unwrap().api_token;
        let state = ApiState::with_limits(tenants.clone(), ADMIN_TOKEN, limits);
        let app = api::router(state.clone());
        Self {
            dir,
            tenants,
            state,
            app,
            alice,
            bob,
        }
    }

    async fn call(&self, req: Request<Body>) -> Resp {
        call(&self.app, req).await
    }

    /// 通过 API 创建项目（验证 201 + ok:true）。
    async fn ensure_project(&self, token: &str, project_id: &str) {
        let r = self
            .call(bearer_req(
                "POST",
                "/v1/projects",
                Some(token),
                None,
                Some(json!({"project_id": project_id, "name": project_id})),
            ))
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "create project failed: {}", r.text);
    }

    fn create_project_direct(&self, user: &str, project_id: &str) {
        self.tenants.create_project(user, project_id, project_id).unwrap();
    }

    async fn ingest_text(&self, token: &str, project: &str, text: &str) -> String {
        let r = self
            .call(bearer_req(
                "POST",
                "/v1/memories",
                Some(token),
                Some(project),
                Some(json!({"text": text})),
            ))
            .await;
        assert_eq!(r.status, StatusCode::OK, "ingest failed: {}", r.text);
        assert_eq!(r.json["ok"], true);
        r.json["memory_id"].as_str().expect("memory_id").to_string()
    }

    async fn ingest_memory(&self, token: &str, project: &str, mem: &Value) -> Resp {
        self.call(bearer_req(
            "POST",
            "/v1/memories",
            Some(token),
            Some(project),
            Some(json!({ "memory": mem.clone() })),
        ))
        .await
    }

    async fn recall(&self, token: &str, project: &str, body: Value) -> Resp {
        self.call(bearer_req("POST", "/v1/recall", Some(token), Some(project), Some(body)))
            .await
    }

    fn set_user_limits(&self, user: &str, quota_mb: u64, recall_limit: u64) {
        let mut cfg = self.tenants.get_user(user).unwrap();
        cfg.storage_quota_mb = quota_mb;
        cfg.monthly_recall_limit = recall_limit;
        self.tenants.save_user(&cfg).unwrap();
    }
}

async fn call(app: &Router, req: Request<Body>) -> Resp {
    let resp = app.clone().oneshot(req).await.expect("router call");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.expect("collect body").to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    Resp {
        status,
        json,
        text,
        headers,
    }
}

fn bearer_req(
    method: &str,
    uri: &str,
    token: Option<&str>,
    project: Option<&str>,
    body: Option<Value>,
) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    if let Some(p) = project {
        b = b.header("x-project-id", p);
    }
    let body = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&v).unwrap())
        }
        None => Body::empty(),
    };
    b.body(body).unwrap()
}

fn raw_json_req(
    method: &str,
    uri: &str,
    token: Option<&str>,
    project: Option<&str>,
    body: &str,
    content_type: Option<&str>,
) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    if let Some(p) = project {
        b = b.header("x-project-id", p);
    }
    if let Some(ct) = content_type {
        b = b.header(header::CONTENT_TYPE, ct);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

fn memory_json(text: &str, time_ns: i64, precision: &str) -> Value {
    json!({
        "id": Ulid::new().to_string(),
        "time": {
            "absolute_ns": time_ns,
            "era": "test",
            "relative": [],
            "cycle": null,
            "subjective": null,
            "precision": precision
        },
        "space": {
            "containers": [],
            "topology": [],
            "shape": null,
            "orientation": null,
            "geo": null
        },
        "events": [{
            "time_offset_ns": 0,
            "what": text,
            "who": null,
            "to": null,
            "with": null,
            "senses": []
        }],
        "bodies": [],
        "emotion": [],
        "potential": [],
        "potential_energy": 0.0,
        "energy_floor": 0.0,
        "memory_type": "narrative",
        "chapter_index": "",
        "senses": []
    })
}

fn ctx_space(containers: &[&str]) -> Value {
    json!({
        "containers": containers,
        "topology": [],
        "shape": null,
        "orientation": null,
        "geo": null
    })
}

fn ctx_time(ns: i64) -> Value {
    json!({
        "absolute_ns": ns,
        "era": "ctx",
        "relative": [],
        "cycle": null,
        "subjective": null,
        "precision": "context"
    })
}

fn memory_ids(v: &Value) -> Vec<String> {
    v["memories"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m["id"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn contains_id(v: &Value, id: &str) -> bool {
    memory_ids(v).iter().any(|x| x == id)
}

fn hash_tree(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let path = entry.path();
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_dir() {
                walk(root, &path, out);
            } else if ft.is_file() {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().to_string();
                let bytes = std::fs::read(&path).unwrap_or_default();
                out.insert(rel, sha256_hex(&bytes));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

// ── 1. /health 与错误信封 ───────────────────────────────────

#[tokio::test]
async fn health_is_public_and_unknown_routes_return_json_404() {
    let env = Env::new();
    let r = env.call(bearer_req("GET", "/health", None, None, None)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["status"], "ok");
    assert_eq!(r.json["service"], "taodb");

    let r = env.call(bearer_req("GET", "/nope", None, None, None)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.is_error_envelope(), "{}", r.text);
    assert_eq!(r.code(), "not_found");

    // 方法不允许也走统一 JSON
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;
    let r = env
        .call(bearer_req("GET", "/v1/memories", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(r.is_error_envelope(), "{}", r.text);
    assert_eq!(r.code(), "method_not_allowed");
}

// ── 2. 鉴权：无 token / 错 token 一律 401，不再 200 吞错 ──────

#[tokio::test]
async fn missing_or_wrong_token_returns_401_json_not_200() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;

    // 无 token：所有受保护端点 401
    let cases: Vec<(&str, &str, Option<Value>)> = vec![
        ("POST", "/v1/memories", Some(json!({"text": "x"}))),
        ("DELETE", "/v1/memories/01ARZ3NDEKTSV4RRFFQ69G5FAV", None),
        (
            "POST",
            "/v1/memories/01ARZ3NDEKTSV4RRFFQ69G5FAV/supersede",
            Some(json!({"reason": "x"})),
        ),
        ("POST", "/v1/recall", Some(json!({}))),
        ("POST", "/v1/recall/constraints", Some(json!({}))),
        ("POST", "/v1/recall/sensory", Some(json!({"senses": ["涩"]}))),
        ("POST", "/v1/recall/narrative", Some(json!({}))),
        ("GET", "/v1/recent", None),
        ("POST", "/v1/decay", None),
        ("GET", "/v1/stats", None),
        ("POST", "/v1/projects", Some(json!({"project_id": "p2", "name": "P2"}))),
        ("GET", "/v1/projects", None),
        ("GET", "/v1/projects/alpha", None),
        ("POST", "/v1/users", Some(json!({"user_id": "x", "email": "x@y.z"}))),
        ("GET", "/v1/users", None),
    ];
    for (method, uri, body) in &cases {
        let r = env
            .call(bearer_req(method, uri, None, Some("alpha"), body.clone()))
            .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {uri} => {}", r.text);
        assert!(r.is_error_envelope(), "{method} {uri}: {}", r.text);
        assert_eq!(r.code(), "unauthorized", "{method} {uri}");
        assert!(!r.error().is_empty());
        assert!(
            r.headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("application/json")),
            "{method} {uri} content-type"
        );
    }

    // 错 token 同样 401（而不是 200 + 空 RecallWindow / 全 0 stats / 404）
    let r = env.recall("tk_not_a_real_token", "alpha", json!({})).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    assert_eq!(r.code(), "unauthorized");
    let r = env
        .call(bearer_req("GET", "/v1/stats", Some("tk_wrong"), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = env
        .call(bearer_req("GET", "/v1/projects/alpha", Some("tk_wrong"), None, None))
        .await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "auth failure must not look like 404: {}",
        r.text
    );
    let r = env
        .call(bearer_req("GET", "/v1/recent", Some("tk_wrong"), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = env
        .call(bearer_req("POST", "/v1/decay", Some("tk_wrong"), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // 用错 token 的 admin 端点也是 401
    let r = env
        .call(bearer_req("GET", "/v1/users", Some("tk_wrong"), None, None))
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // x-api-token 头也支持
    let req = Request::builder()
        .method("GET")
        .uri("/v1/stats")
        .header("x-api-token", &env.alice)
        .header("x-project-id", "alpha")
        .body(Body::empty())
        .unwrap();
    let r = env.call(req).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

// ── 3. admin guard ───────────────────────────────────────────

#[tokio::test]
async fn admin_guard_separates_admin_and_user_tokens() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;

    // admin token 不能用于用户端点（403）
    for (method, uri, body) in [
        ("GET", "/v1/stats", None),
        ("GET", "/v1/recent", None),
        ("POST", "/v1/recall", Some(json!({}))),
        ("POST", "/v1/memories", Some(json!({"text": "x"}))),
        ("POST", "/v1/decay", None),
        ("GET", "/v1/projects", None),
    ] {
        let r = env
            .call(bearer_req(method, uri, Some(ADMIN_TOKEN), Some("alpha"), body))
            .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{method} {uri} => {}", r.text);
        assert!(r.is_error_envelope());
        assert_eq!(r.code(), "forbidden");
    }

    // 普通用户 token 不能用于 admin 端点（403）
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/users",
            Some(&env.alice),
            None,
            Some(json!({"user_id": "eve", "email": "eve@example.com"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    assert_eq!(r.code(), "forbidden");
    let r = env
        .call(bearer_req("GET", "/v1/users", Some(&env.alice), None, None))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // admin token 可以访问 admin 端点
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/users",
            Some(ADMIN_TOKEN),
            None,
            Some(json!({"user_id": "carol", "email": "carol@example.com"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert!(r.json["api_token"].as_str().is_some_and(|t| t.starts_with("tk_")));
    let r = env
        .call(bearer_req("GET", "/v1/users", Some(ADMIN_TOKEN), None, None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // admin token 校验函数
    assert!(api::validate_admin_token_with("", false).is_err());
    assert!(
        api::validate_admin_token_with("", true).is_err(),
        "empty token is always rejected"
    );
    assert!(api::validate_admin_token_with("tk_admin", false).is_err());
    assert!(api::validate_admin_token_with("tk_admin", true).is_ok());
    assert!(api::validate_admin_token_with("tk_strong_random_value", false).is_ok());

    // api::run 对空 admin token 直接拒绝（在 bind 之前）
    let tmp = TempDir::new("taodb-http-run-guard").unwrap();
    let res = api::run("127.0.0.1:0", tmp.path().to_path_buf(), String::new()).await;
    assert!(res.is_err(), "api::run must reject empty admin token");
    // 若环境未显式允许不安全默认值，tk_admin 也必须被拒绝
    if std::env::var("TAODB_ALLOW_INSECURE_DEFAULT_ADMIN").is_err() {
        let res = api::run("127.0.0.1:0", tmp.path().to_path_buf(), "tk_admin".to_string()).await;
        assert!(res.is_err(), "api::run must reject default tk_admin token");
    }
}

// ── 4. 创建用户 / 项目，token 哈希落盘 ───────────────────────

#[tokio::test]
async fn create_user_token_is_hashed_on_disk_and_duplicate_rejected() {
    let env = Env::new();
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/users",
            Some(ADMIN_TOKEN),
            None,
            Some(json!({"user_id": "carol", "email": "carol@example.com"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let token = r.json["api_token"].as_str().expect("plaintext token once").to_string();
    assert!(token.starts_with("tk_"), "{token}");
    assert_eq!(r.json["user_id"], "carol");
    assert_eq!(r.json["ok"], true);
    assert!(
        r.json.get("api_token_hash").is_none(),
        "create response must not expose hash"
    );
    assert!(!r.text.contains("api_token_hash"));
    let expected_hash = sha256_hex(token.as_bytes());
    assert_eq!(expected_hash.len(), 64);
    assert!(!r.text.contains(&expected_hash));

    // 磁盘：api_token 为空、api_token_hash = sha256_hex(token)、无明文 token
    let cfg_path = env.tenants.user_dir("carol").join("config.json");
    let raw = std::fs::read_to_string(&cfg_path).unwrap();
    let disk: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(disk["api_token"], "", "persisted api_token must be empty");
    assert_eq!(disk["api_token_hash"], expected_hash);
    assert!(!raw.contains(&token), "plaintext token must not be persisted");

    // find_user_by_token 走哈希查找且可用
    let found = env.tenants.find_user_by_token(&token).unwrap();
    assert_eq!(found.user_id, "carol");
    // 新的 TenantManager（空索引）也能通过哈希找到
    let fresh = TenantManager::new(env.dir.path());
    assert_eq!(fresh.find_user_by_token(&token).unwrap().user_id, "carol");
    assert!(fresh.find_user_by_token("tk_invalid").is_err());

    // 列表响应不泄露 token / hash
    let list = env
        .call(bearer_req("GET", "/v1/users", Some(ADMIN_TOKEN), None, None))
        .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text);
    assert_eq!(list.json["ok"], true);
    assert!(
        list.json["users"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["user_id"] == "carol")
    );
    assert!(!list.text.contains(&token), "list must not leak plaintext token");
    assert!(!list.text.contains("api_token_hash"));
    assert!(!list.text.contains(&expected_hash), "list must not leak token hash");
    for u in list.json["users"].as_array().unwrap() {
        assert!(u.get("api_token").is_none(), "list entries must not include api_token");
    }

    // 重复创建：409，且不会静默轮换 token
    let dup = env
        .call(bearer_req(
            "POST",
            "/v1/users",
            Some(ADMIN_TOKEN),
            None,
            Some(json!({"user_id": "carol", "email": "other@example.com"})),
        ))
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT, "{}", dup.text);
    assert!(dup.is_error_envelope());
    assert_eq!(dup.code(), "conflict");
    assert_eq!(env.tenants.find_user_by_token(&token).unwrap().user_id, "carol");
    assert_eq!(env.tenants.get_user("carol").unwrap().email, "carol@example.com");

    // 非法 user_id / email → 400
    let bad = env
        .call(bearer_req(
            "POST",
            "/v1/users",
            Some(ADMIN_TOKEN),
            None,
            Some(json!({"user_id": "../bob", "email": "x@y.z"})),
        ))
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.text);
    let bad = env
        .call(bearer_req(
            "POST",
            "/v1/users",
            Some(ADMIN_TOKEN),
            None,
            Some(json!({"user_id": "dave", "email": "not-an-email"})),
        ))
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.text);
}

#[tokio::test]
async fn project_must_exist_and_is_not_auto_created() {
    let env = Env::new();
    // 合法 project_id 但项目不存在：404，且不自动建目录
    let r = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    assert_eq!(r.code(), "not_found");
    assert!(env.tenants.get_project("alice", "alpha").is_err());
    assert!(env.tenants.try_project_dir("alice", "alpha").is_err());
    let r = env.recall(&env.alice, "alpha", json!({})).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "recall must not auto-create: {}",
        r.text
    );
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": "x"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    assert!(
        env.tenants.get_project("alice", "alpha").is_err(),
        "ingest must not auto-create project"
    );

    // 缺少 x-project-id → 400
    let r = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), None, None))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    assert_eq!(r.code(), "bad_request");

    // 创建项目 → 201；重复 → 409
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/projects",
            Some(&env.alice),
            None,
            Some(json!({"project_id": "alpha", "name": "Alpha"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["project_id"], "alpha");
    let dup = env
        .call(bearer_req(
            "POST",
            "/v1/projects",
            Some(&env.alice),
            None,
            Some(json!({"project_id": "alpha", "name": "Again"})),
        ))
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT, "{}", dup.text);
    assert_eq!(dup.code(), "conflict");
    // 非法 project_id / 空 name → 400
    for body in [
        json!({"project_id": "../bob", "name": "x"}),
        json!({"project_id": "ok", "name": "   "}),
        json!({"project_id": "é", "name": "x"}),
        json!({"project_id": "a/b", "name": "x"}),
        json!({"project_id": ".hidden", "name": "x"}),
        json!({"project_id": "", "name": "x"}),
    ] {
        let r = env
            .call(bearer_req("POST", "/v1/projects", Some(&env.alice), None, Some(body)))
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    }

    // 列出 / 获取项目；不能读取他人项目
    env.ensure_project(&env.bob, "secret").await;
    let r = env
        .call(bearer_req("GET", "/v1/projects/alpha", Some(&env.alice), None, None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["project_id"], "alpha");
    let r = env
        .call(bearer_req("GET", "/v1/projects/missing", Some(&env.alice), None, None))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env
        .call(bearer_req("GET", "/v1/projects/secret", Some(&env.alice), None, None))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "alice must not read bob's project");
    let r = env
        .call(bearer_req(
            "GET",
            "/v1/projects/../secret",
            Some(&env.alice),
            None,
            None,
        ))
        .await;
    assert!(
        r.status == StatusCode::BAD_REQUEST || r.status == StatusCode::NOT_FOUND,
        "{}",
        r.text
    );
    let r = env
        .call(bearer_req("GET", "/v1/projects", Some(&env.alice), None, None))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let list = r.json["projects"].as_array().unwrap();
    assert_eq!(list.len(), 1, "alice sees only own project: {}", r.text);
    assert_eq!(list[0]["project_id"], "alpha");
    assert_eq!(r.json["count"], 1);

    // 项目创建后 stats 正常
    let r = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["memory_count"], 0);
}

// ── 5. 路径穿越 / 跨租户写 ────────────────────────────────────

#[tokio::test]
async fn path_traversal_and_cross_tenant_requests_are_blocked_and_bob_data_unchanged() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;
    env.ensure_project(&env.bob, "secret").await;
    let bob_memory_id = env.ingest_text(&env.bob, "secret", BOB_SECRET_TEXT).await;

    let bob_dir = env.dir.path().join("users").join("bob");
    let before = hash_tree(&bob_dir);
    assert!(!before.is_empty());

    let bad_projects: Vec<String> = vec![
        "../../bob/projects/secret".into(),
        "../bob".into(),
        "../../../../escape".into(),
        "../../bob/projects/secret/db".into(),
        "..".into(),
        ".".into(),
        ".hidden".into(),
        "a/b".into(),
        "a\\b".into(),
        "bob/projects/secret".into(),
        "/absolute/path".into(),
        "x".repeat(65),
        "".into(),
        "has space".into(),
    ];

    for bad in &bad_projects {
        // ingest
        let r = env
            .call(bearer_req(
                "POST",
                "/v1/memories",
                Some(&env.alice),
                Some(bad),
                Some(json!({"text": "pwned"})),
            ))
            .await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "ingest with project {bad:?} => {}",
            r.text
        );
        assert!(r.is_error_envelope(), "{}", r.text);

        // stats / recent / recall / decay / forget / supersede 全部拒绝，且不能触达 bob
        let r = env
            .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some(bad), None))
            .await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "stats with project {bad:?} => {}",
            r.text
        );
        let r = env
            .call(bearer_req("GET", "/v1/recent", Some(&env.alice), Some(bad), None))
            .await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "recent with project {bad:?} => {}",
            r.text
        );
        let r = env.recall(&env.alice, bad, json!({})).await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "recall with project {bad:?} => {}",
            r.text
        );
        let r = env
            .call(bearer_req("POST", "/v1/decay", Some(&env.alice), Some(bad), None))
            .await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "decay with project {bad:?} => {}",
            r.text
        );
        let r = env
            .call(bearer_req(
                "DELETE",
                &format!("/v1/memories/{bob_memory_id}"),
                Some(&env.alice),
                Some(bad),
                None,
            ))
            .await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "forget with project {bad:?} => {}",
            r.text
        );
        let r = env
            .call(bearer_req(
                "POST",
                &format!("/v1/memories/{bob_memory_id}/supersede"),
                Some(&env.alice),
                Some(bad),
                Some(json!({"reason": "pwn"})),
            ))
            .await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "supersede with project {bad:?} => {}",
            r.text
        );
        let r = env
            .call(bearer_req(
                "POST",
                "/v1/projects",
                Some(&env.alice),
                None,
                Some(json!({"project_id": bad, "name": "x"})),
            ))
            .await;
        assert_eq!(
            r.status,
            StatusCode::BAD_REQUEST,
            "create project {bad:?} => {}",
            r.text
        );
    }

    // 合法 ID 但不是 alice 的项目 → 404（不能跨用户访问 bob 的 secret）
    for (method, uri, body) in [
        ("GET", "/v1/stats".to_string(), None),
        ("GET", "/v1/recent".to_string(), None),
        ("POST", "/v1/recall".to_string(), Some(json!({}))),
        ("POST", "/v1/decay".to_string(), None),
        ("DELETE", format!("/v1/memories/{bob_memory_id}"), None),
        (
            "POST",
            format!("/v1/memories/{bob_memory_id}/supersede"),
            Some(json!({"reason": "pwn"})),
        ),
        ("POST", "/v1/memories".to_string(), Some(json!({"text": "injected"}))),
    ] {
        let r = env
            .call(bearer_req(method, &uri, Some(&env.alice), Some("secret"), body))
            .await;
        assert_eq!(
            r.status,
            StatusCode::NOT_FOUND,
            "alice -> secret via {method} {uri}: {}",
            r.text
        );
        assert!(r.is_error_envelope(), "{}", r.text);
    }

    // bob 目录（配置 + db）逐字节哈希不变
    let after = hash_tree(&bob_dir);
    assert_eq!(
        before, after,
        "bob's files must be untouched by alice's traversal attempts"
    );

    // bob 仍能读到自己的记忆
    let r = env
        .call(bearer_req("GET", "/v1/recent", Some(&env.bob), Some("secret"), None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(contains_id(&r.json, &bob_memory_id), "bob recent: {}", r.text);
    let texts: Vec<&str> = r.json["memories"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["text"].as_str())
        .collect();
    assert!(texts.iter().any(|t| t.contains(BOB_SECRET_TEXT)), "{texts:?}");
    assert!(
        !texts.iter().any(|t| t.contains("injected")),
        "alice injection leaked: {texts:?}"
    );

    // 数据根下没有多出逃逸目录（users 下只应有 alice / bob）
    let mut names: Vec<String> = std::fs::read_dir(env.dir.path().join("users"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(names, vec!["alice", "bob"]);
    assert!(!env.dir.path().join("escape").exists());
    assert!(!env.dir.path().join("users").join("escape").exists());
}

// ── 6. 端到端：ingest → recall → constraints → narrative → sensory → decay ──

#[tokio::test]
async fn e2e_ingest_recall_constraints_narrative_sensory_and_decay() {
    let env = Env::new();
    env.ensure_project(&env.alice, "story").await;
    env.ensure_project(&env.bob, "secret").await;
    let bob_id = env.ingest_text(&env.bob, "secret", BOB_SECRET_TEXT).await;

    // 1) text 路径：默认 wallclock precision
    let text_id = env.ingest_text(&env.alice, "story", "plain wallclock note").await;

    // 2) constraint 记忆
    let mut constraint = memory_json("世界规则：立春前不可动土", T0, "narrative");
    constraint["space"]["containers"] = json!(["人物:桑安歌", "第1回"]);
    constraint["memory_type"] = json!("constraint");
    constraint["energy_floor"] = json!(0.7);
    constraint["potential_energy"] = json!(0.7);
    let con_id = constraint["id"].as_str().unwrap().to_string();
    let r = env.ingest_memory(&env.alice, "story", &constraint).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // 3) 第1回 叙事记忆（带感官）
    let mut ch1 = memory_json("第1回：木门涩响", T0, "narrative");
    ch1["space"]["containers"] = json!(["人物:桑安歌", "第1回"]);
    ch1["chapter_index"] = json!("第1回");
    ch1["senses"] = json!([{"kind": "触觉", "impression": "涩", "intensity": 0.8, "source": "木门"}]);
    let ch1_id = ch1["id"].as_str().unwrap().to_string();
    let r = env.ingest_memory(&env.alice, "story", &ch1).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // 4) 第5回 叙事记忆（更晚的叙事时间）
    let ch5_time = T0 + 4 * DAY_NS;
    let mut ch5 = memory_json("第5回：雨中长街", ch5_time, "narrative");
    ch5["space"]["containers"] = json!(["人物:桑安歌", "第5回"]);
    ch5["chapter_index"] = json!("第5回");
    let ch5_id = ch5["id"].as_str().unwrap().to_string();
    let r = env.ingest_memory(&env.alice, "story", &ch5).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // ── recall：锚点 = 容器内最新叙事记忆，wallclock 记忆不参与锚点也不在时间窗内 ──
    let r = env
        .recall(
            &env.alice,
            "story",
            json!({
                "query": "",
                "top_k": 10,
                "narrative_span_days": 30,
                "context_space": ctx_space(&["人物:桑安歌"])
            }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["anchor_ns"], ch5_time, "anchor={}", r.text);
    assert!(contains_id(&r.json, &ch1_id), "{}", r.text);
    assert!(contains_id(&r.json, &ch5_id), "{}", r.text);
    assert!(
        !contains_id(&r.json, &text_id),
        "wallclock memory must not be in narrative window: {}",
        r.text
    );
    // 文本 path 的 precision 必须是 wallclock
    let text_mem = r.json["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == text_id)
        .cloned();
    assert!(
        text_mem.is_none(),
        "text memory should be excluded by 30d window around narrative anchor"
    );
    // 全量时间窗（0=不限）时能拿到 text 记忆并检查 precision
    let all = env
        .recall(
            &env.alice,
            "story",
            json!({"top_k": 100, "narrative_span_days": 0, "context_space": ctx_space(&["人物:桑安歌"])}),
        )
        .await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.text);
    assert!(
        contains_id(&all.json, &text_id),
        "span=0 returns all candidates: {}",
        all.text
    );
    let text_mem = all.json["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == text_id)
        .expect("text memory present");
    assert_eq!(
        text_mem["time"]["precision"], "wallclock",
        "text ingest must set wallclock precision"
    );

    // ── recall：order / dimensions / context_time 锚点覆盖 ──
    let chrono = env
        .recall(
            &env.alice,
            "story",
            json!({
                "top_k": 10,
                "narrative_span_days": 0,
                "order": "chronological",
                "dimensions": ["天", "地"],
                "context_space": ctx_space(&["人物:桑安歌"])
            }),
        )
        .await;
    assert_eq!(chrono.status, StatusCode::OK, "{}", chrono.text);
    let times: Vec<i64> = chrono.json["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["time"]["absolute_ns"].as_i64().unwrap())
        .collect();
    let mut sorted = times.clone();
    sorted.sort();
    assert_eq!(times, sorted, "chronological order: {times:?}");

    let recent_first = env
        .recall(
            &env.alice,
            "story",
            json!({
                "top_k": 10,
                "narrative_span_days": 0,
                "order": "recent_first",
                "context_space": ctx_space(&["人物:桑安歌"])
            }),
        )
        .await;
    assert_eq!(recent_first.status, StatusCode::OK, "{}", recent_first.text);
    let times: Vec<i64> = recent_first.json["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["time"]["absolute_ns"].as_i64().unwrap())
        .collect();
    let mut reverse_sorted = times.clone();
    reverse_sorted.sort();
    reverse_sorted.reverse();
    assert_eq!(times, reverse_sorted, "recent_first order: {times:?}");

    // context_time 作为锚点覆盖：围绕 T0 ±2 天 → 第1回在窗内、第5回（T0+4d）不在
    let ctx = env
        .recall(
            &env.alice,
            "story",
            json!({
                "top_k": 10,
                "narrative_span_days": 2,
                "context_time": ctx_time(T0),
                "context_space": ctx_space(&["人物:桑安歌"])
            }),
        )
        .await;
    assert_eq!(ctx.status, StatusCode::OK, "{}", ctx.text);
    assert_eq!(ctx.json["anchor_ns"], T0, "context_time overrides anchor: {}", ctx.text);
    assert!(
        ctx.json["anchor_source"].as_str().unwrap_or("").contains("context"),
        "anchor_source={}",
        ctx.json["anchor_source"]
    );
    assert!(contains_id(&ctx.json, &ch1_id), "{}", ctx.text);
    assert!(!contains_id(&ctx.json, &ch5_id), "{}", ctx.text);

    // ── constraints：默认 top_k 64，返回 total/truncated/top_k ──
    let c = env
        .call(bearer_req(
            "POST",
            "/v1/recall/constraints",
            Some(&env.alice),
            Some("story"),
            Some(json!({})),
        ))
        .await;
    assert_eq!(c.status, StatusCode::OK, "{}", c.text);
    assert_eq!(c.json["ok"], true);
    assert_eq!(c.json["top_k"], 64);
    assert_eq!(c.json["total"], 1);
    assert_eq!(c.json["truncated"], false);
    assert_eq!(c.json["count"], 1);
    assert_eq!(c.json["memories"][0]["id"], con_id);
    assert!((c.json["memories"][0]["energy_floor"].as_f64().unwrap() - 0.7).abs() < 1e-6);
    assert_eq!(c.json["memories"][0]["memory_type"], "constraint");
    let c = env
        .call(bearer_req(
            "POST",
            "/v1/recall/constraints",
            Some(&env.alice),
            Some("story"),
            Some(json!({"min_floor": 0.9})),
        ))
        .await;
    assert_eq!(c.status, StatusCode::OK);
    assert_eq!(c.json["count"], 0);
    assert_eq!(c.json["total"], 0);
    assert_eq!(c.json["truncated"], false);

    // ── narrative：chapter_span 生效 + include_superseded 默认 false ──
    let n = env
        .call(bearer_req(
            "POST",
            "/v1/recall/narrative",
            Some(&env.alice),
            Some("story"),
            Some(json!({"persons": ["桑安歌"], "narrative_span_days": 30, "top_k": 10})),
        ))
        .await;
    assert_eq!(n.status, StatusCode::OK, "{}", n.text);
    assert!(contains_id(&n.json, &ch1_id), "{}", n.text);
    assert!(contains_id(&n.json, &ch5_id), "{}", n.text);
    assert!(
        !contains_id(&n.json, &con_id),
        "narrative recall excludes constraints: {}",
        n.text
    );
    assert_eq!(n.json["chapter_span"], 0);
    assert!(n.json["recall_paths"].is_array());

    let n = env
        .call(bearer_req(
            "POST",
            "/v1/recall/narrative",
            Some(&env.alice),
            Some("story"),
            Some(json!({"persons": ["桑安歌"], "narrative_span_days": 30, "chapter_span": 1, "top_k": 10})),
        ))
        .await;
    assert_eq!(n.status, StatusCode::OK, "{}", n.text);
    assert_eq!(n.json["chapter_span"], 1);
    assert!(contains_id(&n.json, &ch5_id), "anchor chapter 5 ±1: {}", n.text);
    assert!(
        !contains_id(&n.json, &ch1_id),
        "chapter 1 outside anchor chapter 5 ±1: {}",
        n.text
    );

    // ── sensory：按感官触发召回 ──
    let s = env
        .call(bearer_req(
            "POST",
            "/v1/recall/sensory",
            Some(&env.alice),
            Some("story"),
            Some(json!({"senses": ["涩"], "top_k": 10})),
        ))
        .await;
    assert_eq!(s.status, StatusCode::OK, "{}", s.text);
    assert!(
        contains_id(&s.json, &ch1_id),
        "sensory recall should hit 涩 memory: {}",
        s.text
    );
    let hit = s.json["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == ch1_id)
        .unwrap();
    assert!(hit["senses"].as_array().unwrap().iter().any(|v| v == "涩"));

    // ── decay：使用叙事锚点（最新叙事记忆 T0+4d），不是墙上时钟 ──
    let d = env
        .call(bearer_req("POST", "/v1/decay", Some(&env.alice), Some("story"), None))
        .await;
    assert_eq!(d.status, StatusCode::OK, "{}", d.text);
    assert_eq!(d.json["ok"], true);
    assert_eq!(
        d.json["anchor"], ch5_time,
        "decay must use narrative anchor: {}",
        d.text
    );
    assert_eq!(d.json["anchor_ns"], ch5_time);
    assert!(!d.json["anchor_source"].as_str().unwrap_or("").is_empty());
    assert!(d.json["memory_count"].as_u64().unwrap() >= 4);

    // stats
    let st = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("story"), None))
        .await;
    assert_eq!(st.status, StatusCode::OK, "{}", st.text);
    assert_eq!(st.json["ok"], true);
    assert_eq!(st.json["memory_count"], 4);
    assert!(st.json["storage_bytes"].as_u64().unwrap() > 0);

    // 隔离：alice 的库里不应出现 bob 的记忆
    let all = env
        .recall(&env.alice, "story", json!({"top_k": 100, "narrative_span_days": 0}))
        .await;
    assert!(
        !contains_id(&all.json, &bob_id),
        "bob's memory leaked into alice's project"
    );
    assert!(!all.text.contains(BOB_SECRET_TEXT));
}

// ── 7. supersede / forget / recent 过滤 ─────────────────────

#[tokio::test]
async fn supersede_forget_and_recent_filtering() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;

    let m1 = env.ingest_text(&env.alice, "alpha", "one").await;
    let m2 = env.ingest_text(&env.alice, "alpha", "two").await;
    let m3 = env.ingest_text(&env.alice, "alpha", "three").await;

    // 默认 recent：新→旧，默认排除 supersession 与被取代目标
    let r = env
        .call(bearer_req("GET", "/v1/recent", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(memory_ids(&r.json), vec![m3.clone(), m2.clone(), m1.clone()]);
    assert_eq!(r.json["count"], 3);
    assert_eq!(r.json["include_superseded"], false);
    let r = env
        .call(bearer_req(
            "GET",
            "/v1/recent?n=2",
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    assert_eq!(memory_ids(&r.json), vec![m3.clone(), m2.clone()]);

    // supersede m2：响应 energy_floor 0.3（与落盘一致）
    let sup = env
        .call(bearer_req(
            "POST",
            &format!("/v1/memories/{m2}/supersede"),
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"reason": "corrected"})),
        ))
        .await;
    assert_eq!(sup.status, StatusCode::OK, "{}", sup.text);
    assert_eq!(sup.json["ok"], true);
    assert_eq!(sup.json["supersedes"], m2);
    assert_eq!(sup.json["original_preserved"], true);
    let sup_id = sup.json["supersession_id"]
        .as_str()
        .expect("supersession_id")
        .to_string();
    assert_ne!(sup_id, m2);
    assert!(
        (sup.json["energy_floor"].as_f64().unwrap() - 0.3).abs() < 1e-6,
        "{}",
        sup.text
    );

    // supersession 记录本身不可再被 supersede → 400
    let r = env
        .call(bearer_req(
            "POST",
            &format!("/v1/memories/{sup_id}/supersede"),
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"reason": "again"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // 默认 recent：m2 与其 supersession 都被隐藏
    let r = env
        .call(bearer_req("GET", "/v1/recent", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(memory_ids(&r.json), vec![m3.clone(), m1.clone()], "{}", r.text);
    assert!(!contains_id(&r.json, &sup_id));
    // include_superseded=true：目标与 supersession 记录都出现
    let r = env
        .call(bearer_req(
            "GET",
            "/v1/recent?include_superseded=true",
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["include_superseded"], true);
    let ids = memory_ids(&r.json);
    assert!(ids.contains(&m2), "include_superseded must show target: {ids:?}");
    assert!(
        ids.contains(&sup_id),
        "include_superseded must show supersession: {ids:?}"
    );
    assert_eq!(ids.len(), 4);

    // supersede 校验：未知目标 404 / 非法 ULID 400 / 空 reason 400 / 缺字段 422
    let unknown = Ulid::new().to_string();
    let r = env
        .call(bearer_req(
            "POST",
            &format!("/v1/memories/{unknown}/supersede"),
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"reason": "x"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories/not-a-ulid/supersede",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"reason": "x"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .call(bearer_req(
            "POST",
            &format!("/v1/memories/{m2}/supersede"),
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"reason": "   "})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .call(bearer_req(
            "POST",
            &format!("/v1/memories/{m2}/supersede"),
            Some(&env.alice),
            Some("alpha"),
            Some(json!({})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text);
    assert!(r.is_error_envelope());

    // forget m2：级联删除其 supersession 记录；再次 forget → 404
    let f = env
        .call(bearer_req(
            "DELETE",
            &format!("/v1/memories/{m2}"),
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    assert_eq!(f.status, StatusCode::OK, "{}", f.text);
    assert_eq!(f.json["ok"], true);
    assert_eq!(f.json["deleted"], m2);
    let f2 = env
        .call(bearer_req(
            "DELETE",
            &format!("/v1/memories/{m2}"),
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    assert_eq!(f2.status, StatusCode::NOT_FOUND, "{}", f2.text);
    assert!(f2.is_error_envelope());
    assert_eq!(f2.code(), "not_found");
    let r = env
        .call(bearer_req(
            "GET",
            "/v1/recent?include_superseded=true",
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    let ids = memory_ids(&r.json);
    assert!(!ids.contains(&m2), "forgotten target must stay gone: {ids:?}");
    assert!(!ids.contains(&sup_id), "cascade must remove supersession text: {ids:?}");
    assert_eq!(ids, vec![m3.clone(), m1.clone()]);

    // 非法路径 id → 400
    let r = env
        .call(bearer_req(
            "DELETE",
            "/v1/memories/not-a-ulid",
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // recent 边界：n 默认 10 / 上限 100；非法 query → 400
    for (uri, expect) in [
        ("/v1/recent?n=100", StatusCode::OK),
        ("/v1/recent?n=101", StatusCode::BAD_REQUEST),
        ("/v1/recent?n=0", StatusCode::BAD_REQUEST),
        ("/v1/recent?n=abc", StatusCode::BAD_REQUEST),
        ("/v1/recent?include_superseded=maybe", StatusCode::BAD_REQUEST),
    ] {
        let r = env
            .call(bearer_req("GET", uri, Some(&env.alice), Some("alpha"), None))
            .await;
        assert_eq!(r.status, expect, "{uri} => {}", r.text);
    }
}

// ── 8. recall / constraints 的 include_superseded ────────────

#[tokio::test]
async fn recall_endpoints_respect_include_superseded() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;

    // 约束 + 叙事 + 感官记忆各一条
    let mut con = memory_json("旧规则", T0, "narrative");
    con["memory_type"] = json!("constraint");
    con["energy_floor"] = json!(0.7);
    con["potential_energy"] = json!(0.7);
    con["space"]["containers"] = json!(["人物:甲", "第1回"]);
    let con_id = con["id"].as_str().unwrap().to_string();
    assert_eq!(
        env.ingest_memory(&env.alice, "alpha", &con).await.status,
        StatusCode::OK
    );

    let mut nar = memory_json("旧叙事", T0 + DAY_NS, "narrative");
    nar["space"]["containers"] = json!(["人物:甲", "第1回"]);
    nar["senses"] = json!([{"kind": "触觉", "impression": "凉", "intensity": 0.6, "source": null}]);
    let nar_id = nar["id"].as_str().unwrap().to_string();
    assert_eq!(
        env.ingest_memory(&env.alice, "alpha", &nar).await.status,
        StatusCode::OK
    );

    // supersede 两者
    for id in [&con_id, &nar_id] {
        let r = env
            .call(bearer_req(
                "POST",
                &format!("/v1/memories/{id}/supersede"),
                Some(&env.alice),
                Some("alpha"),
                Some(json!({"reason": "updated"})),
            ))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    }

    // constraints：默认排除被取代目标；include_superseded=true 返回历史
    let c = env
        .call(bearer_req(
            "POST",
            "/v1/recall/constraints",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({})),
        ))
        .await;
    assert_eq!(c.status, StatusCode::OK, "{}", c.text);
    assert_eq!(c.json["count"], 0, "{}", c.text);
    assert_eq!(c.json["total"], 0);
    let c = env
        .call(bearer_req(
            "POST",
            "/v1/recall/constraints",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"include_superseded": true})),
        ))
        .await;
    assert_eq!(c.status, StatusCode::OK, "{}", c.text);
    assert_eq!(c.json["count"], 1, "{}", c.text);
    assert_eq!(c.json["memories"][0]["id"], con_id);

    // recall：默认排除被取代目标；include_superseded=true 返回（折扣后的）历史
    let base = json!({"top_k": 10, "narrative_span_days": 0, "context_space": ctx_space(&["人物:甲"])});
    let r = env.recall(&env.alice, "alpha", base.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        !contains_id(&r.json, &nar_id),
        "default recall must exclude superseded: {}",
        r.text
    );
    let mut inc = base.clone();
    inc["include_superseded"] = json!(true);
    let r = env.recall(&env.alice, "alpha", inc).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        contains_id(&r.json, &nar_id),
        "include_superseded=true must return history: {}",
        r.text
    );

    // narrative / sensory 默认过滤失效，include_superseded=true 才返回
    let n = env
        .call(bearer_req(
            "POST",
            "/v1/recall/narrative",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"persons": ["甲"], "narrative_span_days": 30})),
        ))
        .await;
    assert_eq!(n.status, StatusCode::OK, "{}", n.text);
    assert!(!contains_id(&n.json, &nar_id), "{}", n.text);
    let n = env
        .call(bearer_req(
            "POST",
            "/v1/recall/narrative",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"persons": ["甲"], "narrative_span_days": 30, "include_superseded": true})),
        ))
        .await;
    assert_eq!(n.status, StatusCode::OK, "{}", n.text);
    assert!(contains_id(&n.json, &nar_id), "{}", n.text);

    let s = env
        .call(bearer_req(
            "POST",
            "/v1/recall/sensory",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"senses": ["凉"]})),
        ))
        .await;
    assert_eq!(s.status, StatusCode::OK, "{}", s.text);
    assert_eq!(s.json["count"], 0, "{}", s.text);
    let s = env
        .call(bearer_req(
            "POST",
            "/v1/recall/sensory",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"senses": ["凉"], "include_superseded": true})),
        ))
        .await;
    assert_eq!(s.status, StatusCode::OK, "{}", s.text);
    assert!(contains_id(&s.json, &nar_id), "{}", s.text);

    // forget 目标 → 级联删除 supersession 文本；constraints include_superseded 为空
    assert_eq!(
        env.call(bearer_req(
            "DELETE",
            &format!("/v1/memories/{con_id}"),
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await
        .status,
        StatusCode::OK
    );
    let c = env
        .call(bearer_req(
            "POST",
            "/v1/recall/constraints",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"include_superseded": true})),
        ))
        .await;
    assert_eq!(c.status, StatusCode::OK, "{}", c.text);
    assert_eq!(
        c.json["count"], 0,
        "forget must remove target + supersession text: {}",
        c.text
    );
    let rec = env
        .call(bearer_req(
            "GET",
            "/v1/recent?include_superseded=true",
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    assert!(
        !rec.text.contains(&con_id),
        "supersession text should be cascaded: {}",
        rec.text
    );
    // 只剩 nar 的 supersession 记录（含 1 条 [SUPERSEDED）；con 的 supersession 应已随 forget 级联删除
    assert_eq!(
        rec.text.matches("[SUPERSEDED").count(),
        1,
        "only nar's supersession should remain: {}",
        rec.text
    );
}

// ── 8b. sensory 默认时间窗 = 30 叙事日（0 = 不限）───────────

#[tokio::test]
async fn sensory_default_narrative_span_is_30_days() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;

    let sense = json!([{"kind": "触觉", "impression": "涩", "intensity": 0.5, "source": null}]);
    // 新记忆在 T0，旧记忆在 T0-40d；两者共享容器与感官，锚点落在 T0。
    let mut newer = memory_json("newer 涩", T0, "narrative");
    newer["space"]["containers"] = json!(["人物:甲", "第1回"]);
    newer["senses"] = sense.clone();
    let newer_id = newer["id"].as_str().unwrap().to_string();
    assert_eq!(
        env.ingest_memory(&env.alice, "alpha", &newer).await.status,
        StatusCode::OK
    );

    let older_time = T0 - 40 * DAY_NS;
    let mut older = memory_json("older 涩", older_time, "narrative");
    older["space"]["containers"] = json!(["人物:甲", "第1回"]);
    older["senses"] = sense;
    let older_id = older["id"].as_str().unwrap().to_string();
    assert_eq!(
        env.ingest_memory(&env.alice, "alpha", &older).await.status,
        StatusCode::OK
    );

    // 默认（30 天）：只返回 T0 的新记忆
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/recall/sensory",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"senses": ["涩"], "top_k": 10})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(contains_id(&r.json, &newer_id), "{}", r.text);
    assert!(
        !contains_id(&r.json, &older_id),
        "default span 30d should exclude memory 40d away: {}",
        r.text
    );

    // 显式 0 = 不限：两条都返回
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/recall/sensory",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"senses": ["涩"], "top_k": 10, "narrative_span_days": 0})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(contains_id(&r.json, &newer_id), "{}", r.text);
    assert!(contains_id(&r.json, &older_id), "span=0 must be unlimited: {}", r.text);

    // 显式 50 天：两条都返回
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/recall/sensory",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"senses": ["涩"], "top_k": 10, "narrative_span_days": 50})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        contains_id(&r.json, &older_id),
        "span=50 should include 40d-old memory: {}",
        r.text
    );
}
// ── 9. 配额与限流 ────────────────────────────────────────────

#[tokio::test]
async fn rate_limit_is_per_token_and_returns_429() {
    let env = Env::with_limits(ApiLimits {
        rate_limit_per_min: 3,
        ..base_limits()
    });
    env.create_project_direct("alice", "alpha");
    env.create_project_direct("bob", "alpha");

    for i in 0..3 {
        let r = env
            .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("alpha"), None))
            .await;
        assert_eq!(r.status, StatusCode::OK, "request {i}: {}", r.text);
    }
    let r = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);
    assert!(r.is_error_envelope());
    assert_eq!(r.code(), "rate_limited");
    assert!(
        r.headers.get(header::RETRY_AFTER).is_some(),
        "429 should carry Retry-After"
    );

    // per-token：bob 不受 alice 的桶影响
    let r = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.bob), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // admin token 是独立桶
    let r = env
        .call(bearer_req("GET", "/v1/users", Some(ADMIN_TOKEN), None, None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

#[tokio::test]
async fn monthly_recall_limit_returns_429_for_recall_endpoints() {
    let env = Env::new();
    env.create_project_direct("alice", "alpha");
    env.create_project_direct("bob", "alpha");
    env.set_user_limits("alice", 100, 2);

    // 两次 recall 允许
    for i in 0..2 {
        let r = env.recall(&env.alice, "alpha", json!({})).await;
        assert_eq!(r.status, StatusCode::OK, "recall {i}: {}", r.text);
    }
    // 第三次起 429 recall_quota_exceeded
    let r = env.recall(&env.alice, "alpha", json!({})).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);
    assert!(r.is_error_envelope());
    assert_eq!(r.code(), "recall_quota_exceeded");
    // 所有 recall 类端点都计入
    for (uri, body) in [
        ("/v1/recall/constraints", json!({})),
        ("/v1/recall/sensory", json!({"senses": ["涩"]})),
        ("/v1/recall/narrative", json!({})),
    ] {
        let r = env
            .call(bearer_req("POST", uri, Some(&env.alice), Some("alpha"), Some(body)))
            .await;
        assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{uri}: {}", r.text);
        assert_eq!(r.code(), "recall_quota_exceeded", "{uri}");
    }
    // 非 recall 端点不受影响
    let r = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // 其他用户不受影响
    let r = env.recall(&env.bob, "alpha", json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "bob independent quota: {}", r.text);
    // 调整限额后恢复可用（计数保留）
    env.set_user_limits("alice", 100, 10);
    let r = env.recall(&env.alice, "alpha", json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

#[tokio::test]
async fn storage_quota_is_checked_on_ingest() {
    let env = Env::new();
    env.create_project_direct("alice", "alpha");
    env.create_project_direct("bob", "alpha");
    // v2 redb 基线文件本身约 1.0MB（records/audit 等表），因此配额用 2MB，
    // 占位文件撑到 >2MB 触发 413；移除占位后 DB 基线 + 新记忆 < 2MB 恢复可写。
    // 安全语义不变：配额仍按项目 db 目录字节数（含 DB 自身）强制检查。
    env.set_user_limits("alice", 2, 1000);

    // 把 alice 项目 db 目录撑到 > 2MB（近似配额检查基于 dir_size）
    let db_dir = env.tenants.try_project_db_path("alice", "alpha").unwrap();
    std::fs::create_dir_all(&db_dir).unwrap();
    let pad = db_dir.join("padding.bin");
    std::fs::write(&pad, vec![0u8; 2_200_000]).unwrap();

    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": "over quota"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", r.text);
    assert!(r.is_error_envelope());
    assert_eq!(r.code(), "storage_quota_exceeded");
    let st = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(st.status, StatusCode::OK, "{}", st.text);
    assert_eq!(st.json["memory_count"], 0, "rejected ingest must not persist");

    // 清掉占位文件后恢复可写
    std::fs::remove_file(&pad).unwrap();
    let id = env.ingest_text(&env.alice, "alpha", "within quota").await;
    assert!(!id.is_empty());
    let st = env
        .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some("alpha"), None))
        .await;
    assert_eq!(st.json["memory_count"], 1);

    // bob 默认 100MB 配额，不受 alice 影响
    let id = env.ingest_text(&env.bob, "alpha", "bob ok").await;
    assert!(!id.is_empty());
}

// ── 10. body 限制与 JSON 错误 ────────────────────────────────

#[tokio::test]
async fn body_limit_and_malformed_json_return_json_errors() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;

    // 默认 2MB body limit → 413 JSON
    let big = format!("{{\"text\":\"{}\"}}", "a".repeat(api::DEFAULT_MAX_BODY_BYTES));
    let r = env
        .call(raw_json_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            &big,
            Some("application/json"),
        ))
        .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", r.text);
    assert!(r.is_error_envelope(), "{}", r.text);
    assert_eq!(r.code(), "payload_too_large");

    // 小 body limit 下也能触发 413（可配置性）
    let small = Env::with_limits(ApiLimits {
        max_body_bytes: 128,
        ..base_limits()
    });
    small.ensure_project(&small.alice, "alpha").await;
    let r = small
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&small.alice),
            Some("alpha"),
            Some(json!({"text": "small ok"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "small body within limit: {}", r.text);
    let r = small
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&small.alice),
            Some("alpha"),
            Some(json!({"text": "x".repeat(500)})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", r.text);
    assert_eq!(r.code(), "payload_too_large");

    // 语法错误 JSON → 422 JSON（不再是纯文本）
    let r = env
        .call(raw_json_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            "{bad json",
            Some("application/json"),
        ))
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text);
    assert!(r.is_error_envelope(), "{}", r.text);
    assert_eq!(r.code(), "invalid_json");

    // 类型/字段错误 → 422 JSON
    let r = env
        .call(raw_json_req(
            "POST",
            "/v1/recall",
            Some(&env.alice),
            Some("alpha"),
            "{\"top_k\": \"abc\"}",
            Some("application/json"),
        ))
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text);
    assert!(r.is_error_envelope());
    assert_eq!(r.code(), "invalid_json");

    // 缺少 Content-Type → 415 JSON
    let r = env
        .call(raw_json_req(
            "POST",
            "/v1/recall",
            Some(&env.alice),
            Some("alpha"),
            "{}",
            None,
        ))
        .await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{}", r.text);
    assert!(r.is_error_envelope());

    // 非法 query 参数 → 400 JSON
    let r = env
        .call(bearer_req(
            "GET",
            "/v1/recent?n=%ZZ",
            Some(&env.alice),
            Some("alpha"),
            None,
        ))
        .await;
    assert!(
        r.status == StatusCode::BAD_REQUEST || r.status == StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        r.text
    );
    assert!(r.is_error_envelope(), "{}", r.text);
}

// ── 11. 字段边界 ─────────────────────────────────────────────

#[tokio::test]
async fn ingest_memory_validation_boundaries() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;

    // 合法基线
    let base = memory_json("ok memory", T0, "narrative");
    assert_eq!(
        env.ingest_memory(&env.alice, "alpha", &base).await.status,
        StatusCode::OK
    );

    // energy_floor / potential_energy：finite ∈ [0,1]
    for (field, v) in [
        ("energy_floor", json!(1.5)),
        ("energy_floor", json!(-0.1)),
        ("potential_energy", json!(1.5)),
        ("potential_energy", json!(-0.01)),
    ] {
        let mut m = memory_json("bad energy", T0, "narrative");
        m[field] = v;
        let r = env.ingest_memory(&env.alice, "alpha", &m).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{field}: {}", r.text);
        assert!(r.is_error_envelope());
        assert_eq!(r.code(), "bad_request");
    }
    // 边界值 0/1 接受
    for (field, v) in [
        ("energy_floor", json!(0.0)),
        ("energy_floor", json!(1.0)),
        ("potential_energy", json!(1.0)),
    ] {
        let mut m = memory_json("edge energy", T0, "narrative");
        m[field] = v.clone();
        let r = env.ingest_memory(&env.alice, "alpha", &m).await;
        assert_eq!(r.status, StatusCode::OK, "{field}={v}: {}", r.text);
    }

    // memory_type 仅 constraint / narrative 可写
    let mut m = memory_json("bad type", T0, "narrative");
    m["memory_type"] = json!("supersession");
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let mut m = memory_json("unknown type", T0, "narrative");
    m["memory_type"] = json!("bogus");
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text);
    let mut m = memory_json("constraint memory", T0, "narrative");
    m["memory_type"] = json!("constraint");
    m["energy_floor"] = json!(0.7);
    m["potential_energy"] = json!(0.7);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // time.absolute_ns 范围 / precision 枚举
    for ns in [i64::MAX, i64::MIN, 5_000_000_000_000_000_000] {
        let m = memory_json("bad time", ns, "narrative");
        let r = env.ingest_memory(&env.alice, "alpha", &m).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "time_ns={ns}: {}", r.text);
    }
    let m = memory_json("bad precision", T0, "weird-precision");
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let m = memory_json("wallclock precision", T0, "wallclock");
    assert_eq!(env.ingest_memory(&env.alice, "alpha", &m).await.status, StatusCode::OK);

    // text 大小：≤64KB
    let big_text = "x".repeat(64 * 1024 + 1);
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": big_text})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let ok_text = "x".repeat(64 * 1024);
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": ok_text})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "64KB text should be accepted: {}", r.text);
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": "   "})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // event what 大小 / 总文本大小 / 空 events
    let mut m = memory_json("x", T0, "narrative");
    m["events"][0]["what"] = json!("y".repeat(64 * 1024 + 1));
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let mut m = memory_json("x", T0, "narrative");
    let ev_template = m["events"][0].clone();
    let mut events = Vec::new();
    for _ in 0..5 {
        let mut ev = ev_template.clone();
        ev["what"] = json!("z".repeat(60 * 1024));
        events.push(ev);
    }
    m["events"] = json!(events);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "total event text > 256KB: {}",
        r.text
    );
    let mut m = memory_json("x", T0, "narrative");
    m["events"] = json!([]);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // containers 数量/大小限制
    let mut m = memory_json("containers", T0, "narrative");
    let many: Vec<String> = (0..65).map(|i| format!("c{i}")).collect();
    m["space"]["containers"] = json!(many);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "65 containers must be rejected: {}",
        r.text
    );
    let mut m = memory_json("containers ok", T0, "narrative");
    let many: Vec<String> = (0..64).map(|i| format!("c{i}")).collect();
    m["space"]["containers"] = json!(many);
    assert_eq!(env.ingest_memory(&env.alice, "alpha", &m).await.status, StatusCode::OK);
    let mut m = memory_json("container too long", T0, "narrative");
    m["space"]["containers"] = json!(["c".repeat(257)]);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let mut m = memory_json("empty container", T0, "narrative");
    m["space"]["containers"] = json!([""]);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // senses 数量/字段限制
    let sense = json!({"kind": "触觉", "impression": "涩", "intensity": 0.5, "source": null});
    let mut m = memory_json("senses too many", T0, "narrative");
    m["senses"] = json!(vec![sense.clone(); 65]);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let mut m = memory_json("senses ok", T0, "narrative");
    m["senses"] = json!(vec![sense.clone(); 64]);
    assert_eq!(env.ingest_memory(&env.alice, "alpha", &m).await.status, StatusCode::OK);
    let mut m = memory_json("sense bad intensity", T0, "narrative");
    m["senses"] = json!([{"kind": "触觉", "impression": "涩", "intensity": 1.5, "source": null}]);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let mut m = memory_json("sense empty impression", T0, "narrative");
    m["senses"] = json!([{"kind": "触觉", "impression": "", "intensity": 0.5, "source": null}]);
    let r = env.ingest_memory(&env.alice, "alpha", &m).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // text / memory 互斥与必填；event_id 合法 ULID 覆盖
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": "a", "memory": memory_json("b", T0, "narrative")})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": "x", "event_id": "not-a-ulid"})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let fixed = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": "event id override", "event_id": fixed})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["memory_id"], fixed);
    // 同一 event_id 覆盖（upsert）仍 200
    let r = env
        .call(bearer_req(
            "POST",
            "/v1/memories",
            Some(&env.alice),
            Some("alpha"),
            Some(json!({"text": "event id override 2", "event_id": fixed})),
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["memory_id"], fixed);
}

#[tokio::test]
async fn recall_endpoint_parameter_boundaries() {
    let env = Env::new();
    env.ensure_project(&env.alice, "alpha").await;
    env.ingest_text(&env.alice, "alpha", "hello world").await;

    let recall_cases: Vec<(Value, StatusCode, &str)> = vec![
        (json!({}), StatusCode::OK, "defaults"),
        (json!({"top_k": 0}), StatusCode::BAD_REQUEST, "top_k=0"),
        (json!({"top_k": 101}), StatusCode::BAD_REQUEST, "top_k=101"),
        (json!({"top_k": 100}), StatusCode::OK, "top_k=100"),
        (json!({"within_days": -1}), StatusCode::BAD_REQUEST, "within_days=-1"),
        (
            json!({"within_days": 36501}),
            StatusCode::BAD_REQUEST,
            "within_days=36501",
        ),
        (json!({"within_days": 0}), StatusCode::OK, "within_days=0"),
        (json!({"within_days": 36500}), StatusCode::OK, "within_days=36500"),
        (
            json!({"narrative_span_days": 36501}),
            StatusCode::BAD_REQUEST,
            "span=36501",
        ),
        (json!({"min_energy": 1.5}), StatusCode::BAD_REQUEST, "min_energy=1.5"),
        (json!({"min_energy": -0.1}), StatusCode::BAD_REQUEST, "min_energy=-0.1"),
        (json!({"min_energy": 1.0}), StatusCode::OK, "min_energy=1.0"),
        (
            json!({"dimensions": ["foo"]}),
            StatusCode::BAD_REQUEST,
            "unknown dimension",
        ),
        (
            json!({"dimensions": ["天", "地", "人", "物", "道"]}),
            StatusCode::OK,
            "all dimensions",
        ),
        (json!({"order": "sideways"}), StatusCode::BAD_REQUEST, "bad order"),
        (json!({"order": "recent_first"}), StatusCode::OK, "recent_first"),
        (json!({"order": "chronological"}), StatusCode::OK, "chronological"),
        (
            json!({"context_time": ctx_time(5_000_000_000_000_000_000_i64)}),
            StatusCode::BAD_REQUEST,
            "bad context_time",
        ),
        (
            json!({"query": "q".repeat(64 * 1024 + 1)}),
            StatusCode::BAD_REQUEST,
            "query too long",
        ),
        (
            json!({"context_space": {"containers": (0..65).map(|i| format!("c{i}")).collect::<Vec<_>>(), "topology": [], "shape": null, "orientation": null, "geo": null}}),
            StatusCode::BAD_REQUEST,
            "too many context containers",
        ),
    ];
    for (body, expect, label) in recall_cases {
        let r = env.recall(&env.alice, "alpha", body).await;
        assert_eq!(r.status, expect, "{label}: {}", r.text);
        if expect != StatusCode::OK {
            assert!(r.is_error_envelope(), "{label}: {}", r.text);
        }
    }

    // constraints 边界（top_k 默认 64，上限 256）
    for (body, expect, label) in [
        (json!({}), StatusCode::OK, "defaults"),
        (json!({"top_k": 256}), StatusCode::OK, "top_k=256"),
        (json!({"top_k": 257}), StatusCode::BAD_REQUEST, "top_k=257"),
        (json!({"top_k": 0}), StatusCode::BAD_REQUEST, "top_k=0"),
        (json!({"min_floor": 1.5}), StatusCode::BAD_REQUEST, "min_floor=1.5"),
        (json!({"min_floor": -0.1}), StatusCode::BAD_REQUEST, "min_floor=-0.1"),
        (json!({"min_floor": 1.0}), StatusCode::OK, "min_floor=1.0"),
    ] {
        let r = env
            .call(bearer_req(
                "POST",
                "/v1/recall/constraints",
                Some(&env.alice),
                Some("alpha"),
                Some(body),
            ))
            .await;
        assert_eq!(r.status, expect, "constraints {label}: {}", r.text);
    }

    // narrative 边界（chapter_span 0..=1000）
    for (body, expect, label) in [
        (json!({}), StatusCode::OK, "defaults"),
        (json!({"chapter_span": 1000}), StatusCode::OK, "chapter_span=1000"),
        (
            json!({"chapter_span": 1001}),
            StatusCode::BAD_REQUEST,
            "chapter_span=1001",
        ),
        (json!({"top_k": 101}), StatusCode::BAD_REQUEST, "top_k=101"),
        (json!({"narrative_span_days": -1}), StatusCode::BAD_REQUEST, "span=-1"),
        (
            json!({"persons": (0..65).map(|i| format!("p{i}")).collect::<Vec<_>>()}),
            StatusCode::BAD_REQUEST,
            "too many persons",
        ),
        (json!({"persons": [""]}), StatusCode::BAD_REQUEST, "empty person"),
        (
            json!({"dimensions": ["nope"]}),
            StatusCode::BAD_REQUEST,
            "unknown dimension",
        ),
        (
            json!({"locations": ["邯郸"], "objects": ["木门"]}),
            StatusCode::OK,
            "filters",
        ),
    ] {
        let r = env
            .call(bearer_req(
                "POST",
                "/v1/recall/narrative",
                Some(&env.alice),
                Some("alpha"),
                Some(body),
            ))
            .await;
        assert_eq!(r.status, expect, "narrative {label}: {}", r.text);
    }

    // sensory 边界
    for (body, expect, label) in [
        (json!({"senses": ["涩"]}), StatusCode::OK, "valid"),
        (json!({}), StatusCode::BAD_REQUEST, "missing senses"),
        (json!({"senses": []}), StatusCode::BAD_REQUEST, "empty senses"),
        (json!({"senses": [""]}), StatusCode::BAD_REQUEST, "blank sense"),
        (
            json!({"senses": (0..65).map(|i| format!("s{i}")).collect::<Vec<_>>()}),
            StatusCode::BAD_REQUEST,
            "too many senses",
        ),
        (
            json!({"senses": ["涩"], "top_k": 0}),
            StatusCode::BAD_REQUEST,
            "top_k=0",
        ),
        (
            json!({"senses": ["涩"], "top_k": 101}),
            StatusCode::BAD_REQUEST,
            "top_k=101",
        ),
        (
            json!({"senses": ["涩"], "narrative_span_days": -1}),
            StatusCode::BAD_REQUEST,
            "span=-1",
        ),
        (
            json!({"senses": ["涩"], "narrative_span_days": 36501}),
            StatusCode::BAD_REQUEST,
            "span=36501",
        ),
    ] {
        let r = env
            .call(bearer_req(
                "POST",
                "/v1/recall/sensory",
                Some(&env.alice),
                Some("alpha"),
                Some(body),
            ))
            .await;
        assert_eq!(r.status, expect, "sensory {label}: {}", r.text);
    }
}

// ── 12. stores LRU ───────────────────────────────────────────

#[tokio::test]
async fn store_cache_is_bounded_by_lru_capacity() {
    let env = Env::with_limits(ApiLimits {
        store_lru_capacity: 2,
        ..base_limits()
    });
    for p in ["p1", "p2", "p3"] {
        env.create_project_direct("alice", p);
    }
    for p in ["p1", "p2", "p3"] {
        let r = env
            .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some(p), None))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{p}: {}", r.text);
        assert!(
            env.state.cached_store_count() <= 2,
            "cache must stay bounded (len={}) after {p}",
            env.state.cached_store_count()
        );
    }
    assert_eq!(env.state.cached_store_count(), 2);
    // 被淘汰的项目可以重新打开
    for p in ["p1", "p2", "p3", "p1"] {
        let r = env
            .call(bearer_req("GET", "/v1/stats", Some(&env.alice), Some(p), None))
            .await;
        assert_eq!(r.status, StatusCode::OK, "reopen {p}: {}", r.text);
        assert!(env.state.cached_store_count() <= 2);
    }
}
