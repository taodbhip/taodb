//! Team/ACL + HTTP v2 contract tests (v2.0, task-12).
//!
//! Drives the real `api::router` through `tower::ServiceExt::oneshot`.
//! Covers: team CRUD + members/roles (owner/admin/editor/reader), team-owned
//! projects, share grants (user/team, reader/editor/admin), share revocation,
//! x-project-id ACL resolution (private projects still 404), tenant.jsonl audit
//! hash chain, and `/v2` memory/recall/brief/invalidate/delete/maintain endpoints.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use taodb::TenantManager;
use taodb::api::{self, ApiLimits, ApiState};
use taodb::license::{self, Payload};
use taodb::team::TenantAuditLog;
use tempdir::TempDir;
use tower::ServiceExt;
use ulid::Ulid;

const ADMIN_TOKEN: &str = "tk_test_admin_0123456789abcdef_STRONG";
const T0: i64 = 1_700_000_000_000_000_000;
const DAY_NS: i64 = 86_400_000_000_000;

struct Resp {
    status: StatusCode,
    json: Value,
    text: String,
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

struct Env {
    dir: TempDir,
    tenants: Arc<TenantManager>,
    app: Router,
    alice: String,
    bob: String,
    carol: String,
    dave: String,
    zed: String,
    frank: String,
    eve: String,
}

fn base_limits() -> ApiLimits {
    ApiLimits {
        rate_limit_per_min: 600,
        max_body_bytes: api::DEFAULT_MAX_BODY_BYTES,
        store_lru_capacity: 32,
    }
}

fn hex_encode_license(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Sign with the same configured secret the server resolves (debug builds may override via
/// `TAODB_LICENSE_SECRET`; tests never mutate process env, so no parallel-env races).
fn sign_license(payload: &Payload) -> String {
    let payload_hex = hex_encode_license(payload.canonical_json().as_bytes());
    let signed = format!("{}.{payload_hex}", license::KEY_PREFIX);
    let signature = taodb::crypto::hmac_sha256(license::signing_secret().as_bytes(), signed.as_bytes());
    format!("{signed}.{}", hex_encode_license(&signature))
}

fn default_team_payload() -> Payload {
    Payload::team("Test Team", Some(25), Some(10), 1_700_000_000, None)
}

impl Env {
    fn new() -> Self {
        Self::with_limits(base_limits())
    }

    fn with_limits(limits: ApiLimits) -> Self {
        Self::with_limits_and_license(limits, Some(&default_team_payload()))
    }

    fn without_license() -> Self {
        Self::with_limits_and_license(base_limits(), None)
    }

    fn with_license_payload(payload: &Payload) -> Self {
        Self::with_limits_and_license(base_limits(), Some(payload))
    }

    fn with_limits_and_license(limits: ApiLimits, payload: Option<&Payload>) -> Self {
        let dir = TempDir::new("taodb-team-acl").unwrap();
        // Team/ACL tests run with a valid team license at `<data>/license.key`
        // (file discovery avoids parallel env races between integration tests).
        if let Some(payload) = payload {
            let key = sign_license(payload);
            std::fs::write(dir.path().join("license.key"), format!("{key}\n")).unwrap();
        }
        let tenants = Arc::new(TenantManager::new(dir.path()));
        let mut tokens = Vec::new();
        for user in ["alice", "bob", "carol", "dave", "zed", "frank", "eve"] {
            tokens.push(
                tenants
                    .create_user(user, &format!("{user}@example.com"))
                    .unwrap()
                    .api_token,
            );
        }
        let state = ApiState::with_limits(tenants.clone(), ADMIN_TOKEN, limits);
        let app = api::router(state);
        Self {
            dir,
            tenants,
            app,
            alice: tokens[0].clone(),
            bob: tokens[1].clone(),
            carol: tokens[2].clone(),
            dave: tokens[3].clone(),
            zed: tokens[4].clone(),
            frank: tokens[5].clone(),
            eve: tokens[6].clone(),
        }
    }

    fn install_license(&self, payload: &Payload) {
        let key = sign_license(payload);
        std::fs::write(self.dir.path().join("license.key"), format!("{key}\n")).unwrap();
    }

    fn install_raw_license(&self, content: &str) {
        std::fs::write(self.dir.path().join("license.key"), content).unwrap();
    }

    fn remove_license(&self) {
        let _ = std::fs::remove_file(self.dir.path().join("license.key"));
    }

    fn req(method: &str, uri: &str, token: Option<&str>, project: Option<&str>, body: Option<Value>) -> Request<Body> {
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

    async fn call_req(&self, req: Request<Body>) -> Resp {
        let resp = self.app.clone().oneshot(req).await.expect("router call");
        let status = resp.status();
        let bytes = resp.into_body().collect().await.expect("collect body").to_bytes();
        let text = String::from_utf8_lossy(&bytes).to_string();
        let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Resp { status, json, text }
    }

    async fn get(&self, uri: &str, token: Option<&str>, project: Option<&str>) -> Resp {
        self.call_req(Self::req("GET", uri, token, project, None)).await
    }

    async fn post(&self, uri: &str, token: Option<&str>, project: Option<&str>, body: Value) -> Resp {
        self.call_req(Self::req("POST", uri, token, project, Some(body))).await
    }

    async fn delete(&self, uri: &str, token: Option<&str>, project: Option<&str>) -> Resp {
        self.call_req(Self::req("DELETE", uri, token, project, None)).await
    }

    async fn create_team(&self, token: &str, team_id: &str, name: &str) -> Resp {
        self.post(
            "/v1/teams",
            Some(token),
            None,
            json!({"team_id": team_id, "name": name}),
        )
        .await
    }

    async fn add_member(&self, token: &str, team_id: &str, user_id: &str, role: &str) -> Resp {
        self.post(
            &format!("/v1/teams/{team_id}/members"),
            Some(token),
            None,
            json!({"user_id": user_id, "role": role}),
        )
        .await
    }

    async fn share(&self, token: &str, project_id: &str, subject: &str, id: &str, role: &str) -> Resp {
        self.post(
            &format!("/v1/projects/{project_id}/share"),
            Some(token),
            None,
            json!({"subject": subject, "id": id, "role": role}),
        )
        .await
    }

    async fn create_project(&self, token: &str, project_id: &str, team: Option<&str>) -> Resp {
        let mut body = json!({"project_id": project_id, "name": project_id});
        if let Some(team) = team {
            body["team"] = json!(team);
        }
        self.post("/v1/projects", Some(token), None, body).await
    }

    async fn ingest(&self, token: &str, project: &str, text: &str) -> Resp {
        self.post("/v1/memories", Some(token), Some(project), json!({"text": text}))
            .await
    }

    fn set_user_limits(&self, user: &str, quota_mb: u64, recall_limit: u64) {
        let mut cfg = self.tenants.get_user(user).unwrap();
        cfg.storage_quota_mb = quota_mb;
        cfg.monthly_recall_limit = recall_limit;
        self.tenants.save_user(&cfg).unwrap();
    }

    fn audit(&self) -> Vec<taodb::team::TenantAuditEntry> {
        let log = TenantAuditLog::new(self.dir.path());
        let entries = log.read_all().expect("read tenant audit log");
        assert!(
            log.verify().expect("verify tenant audit log"),
            "tenant audit hash chain must verify"
        );
        entries
    }

    fn audit_actions(&self) -> Vec<String> {
        self.audit().into_iter().map(|e| e.action).collect()
    }

    fn project_roles(&self, resp: &Resp) -> std::collections::BTreeMap<String, String> {
        resp.json["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["project_id"].as_str().unwrap().to_string(),
                    p["role"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    }
}

fn resp_json_list_ids(resp: &Resp) -> Vec<String> {
    resp.json["memories"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| m["id"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Build a full v2 `Memory` payload for `POST /v2/memories {memory: ...}`.
fn memory_v2(text: &str, time_ns: i64, precision: &str, containers: &[&str], chapter_index: &str) -> Value {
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
            "containers": containers,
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
        "chapter_index": chapter_index,
        "senses": []
    })
}

/// Extract `items[].memory.id` from a `/v2/recall` PipelineOutput.
fn pipeline_item_ids(resp: &Resp) -> Vec<String> {
    resp.json["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|it| it["memory"]["id"].as_str().or_else(|| it["meta"]["id"].as_str()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn brief_item_ids(resp: &Resp) -> Vec<String> {
    resp.json["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|it| it["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

async fn remember_v2(env: &Env, token: &str, project: &str, text: &str) -> String {
    let r = env
        .post("/v2/memories", Some(token), Some(project), json!({"text": text}))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    r.json["memory_id"].as_str().unwrap().to_string()
}

// ── 1. 团队 CRUD / 成员角色 / 审计链 ────────────────────────

#[tokio::test]
async fn team_lifecycle_members_roles_and_audit_chain() {
    let env = Env::new();
    let r = env.create_team(&env.alice, "t1", "Team One").await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["team_id"], "t1");
    assert_eq!(r.json["owner"], "alice");
    assert_eq!(r.json["role"], "owner");
    assert_eq!(r.json["members"].as_array().unwrap().len(), 1);
    assert_eq!(r.json["members"][0]["user_id"], "alice");
    assert_eq!(r.json["members"][0]["role"], "owner");

    let team_file = env.dir.path().join("teams").join("t1.json");
    assert!(
        team_file.is_file(),
        "team config must live under <data>/teams/<id>.json"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&team_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "team config mode: {mode:o}");
    }
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(&team_file).unwrap()).unwrap();
    assert_eq!(raw["team_id"], "t1");
    assert_eq!(raw["owner"], "alice");

    // duplicate → 409; invalid id / empty name → 400
    let r = env.create_team(&env.alice, "t1", "Again").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.text);
    assert_eq!(r.code(), "conflict");
    let r = env.create_team(&env.alice, "../x", "Bad").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post(
            "/v1/teams",
            Some(&env.alice),
            None,
            json!({"team_id": "t2", "name": "   "}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    // name defaults to team_id; team_id generated (ULID) when omitted
    let r = env
        .post("/v1/teams", Some(&env.alice), None, json!({"team_id": "t-default"}))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["name"], "t-default");
    let r = env
        .post("/v1/teams", Some(&env.alice), None, json!({"name": "Generated"}))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let gen_id = r.json["team_id"].as_str().unwrap().to_string();
    assert_eq!(gen_id.len(), 26, "generated ULID team id: {gen_id}");

    let r = env.get("/v1/teams", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["count"], 3);
    let ids: Vec<&str> = r.json["teams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["team_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"t1"));
    let r = env.get("/v1/teams", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["count"], 0, "non-member sees no teams");

    // non-member: team endpoints → 404 (do not leak team existence)
    for (method, uri, body) in [
        ("GET", "/v1/teams/t1".to_string(), None),
        ("DELETE", "/v1/teams/t1".to_string(), None),
        ("GET", "/v1/teams/t1/members".to_string(), None),
        (
            "POST",
            "/v1/teams/t1/members".to_string(),
            Some(json!({"user_id": "carol", "role": "reader"})),
        ),
        ("DELETE", "/v1/teams/t1/members/alice".to_string(), None),
    ] {
        let r = env.call_req(Env::req(method, &uri, Some(&env.bob), None, body)).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "bob {method} {uri} => {}", r.text);
        assert!(r.is_error_envelope(), "{}", r.text);
    }
    let r = env.get("/v1/teams/nope", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // add bob as editor
    let r = env.add_member(&env.alice, "t1", "bob", "editor").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["member"]["role"], "editor");
    assert_eq!(r.json["members"].as_array().unwrap().len(), 2);
    let r = env.get("/v1/teams/t1", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["role"], "editor");
    assert_eq!(r.json["owner"], "alice");
    let r = env.get("/v1/teams", Some(&env.bob), None).await;
    assert_eq!(r.json["count"], 1);
    let r = env.get("/v1/teams/t1/members", Some(&env.bob), None).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "editor cannot list members: {}",
        r.text
    );

    // editor cannot manage members; owner role immutable; invalid role; unknown user
    let r = env.add_member(&env.bob, "t1", "carol", "reader").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    assert_eq!(r.code(), "forbidden");
    let r = env.add_member(&env.alice, "t1", "alice", "reader").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env.add_member(&env.alice, "t1", "bob", "owner").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env.add_member(&env.alice, "t1", "carol", "superuser").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env.add_member(&env.alice, "t1", "ghost", "reader").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);

    // promote bob to admin
    let r = env.add_member(&env.alice, "t1", "bob", "admin").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["member"]["role"], "admin");
    let r = env.get("/v1/teams/t1/members", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "admin can list members: {}", r.text);
    assert_eq!(r.json["count"], 2);
    // admin cannot grant admin / touch owner; can add+update editor/reader
    let r = env.add_member(&env.bob, "t1", "carol", "admin").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.add_member(&env.bob, "t1", "alice", "reader").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env.add_member(&env.bob, "t1", "carol", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.add_member(&env.bob, "t1", "carol", "editor").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["member"]["role"], "editor");
    // owner cannot be removed; admin cannot modify/remove another admin
    let r = env.delete("/v1/teams/t1/members/alice", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.add_member(&env.alice, "t1", "dave", "admin").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.add_member(&env.bob, "t1", "dave", "reader").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.delete("/v1/teams/t1/members/dave", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    // removing a non-member → 404; admin can remove editor
    let r = env.delete("/v1/teams/t1/members/zed", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env.delete("/v1/teams/t1/members/carol", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/teams/t1", Some(&env.carol), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "removed member loses access");

    // tenant audit: hash chain + actions + perms
    let entries = env.audit();
    let actions = env.audit_actions();
    for expected in [
        "team.create",
        "team.member.add",
        "team.member.update",
        "team.member.remove",
    ] {
        assert!(
            actions.iter().any(|a| a == expected),
            "missing audit action {expected}: {actions:?}"
        );
    }
    let create = entries
        .iter()
        .find(|e| e.action == "team.create" && e.target == "team:t1")
        .expect("team.create audit entry");
    assert_eq!(create.actor, "alice");
    assert_eq!(create.detail["name"], "Team One");
    let add = entries
        .iter()
        .find(|e| e.action == "team.member.add" && e.detail["user_id"] == "bob")
        .expect("team.member.add audit entry");
    assert_eq!(add.detail["role"], "editor");
    assert_eq!(add.target, "team:t1");
    // tamper detection on the chain
    let mut tampered = entries.clone();
    tampered[0].detail = json!({"tampered": true});
    assert!(!TenantAuditLog::verify_entries(&tampered));
    let audit_file = env.dir.path().join("audit").join("tenant.jsonl");
    assert!(audit_file.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&audit_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "tenant audit mode: {mode:o}");
    }

    // reader cannot delete team; owner can
    let r = env.add_member(&env.alice, "t1", "carol", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.delete("/v1/teams/t1", Some(&env.carol), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.delete("/v1/teams/t1", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["deleted"], "t1");
    assert!(!team_file.exists(), "team file removed");
    let r = env.get("/v1/teams/t1", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(env.audit_actions().iter().any(|a| a == "team.delete"));
}

// ── 2. 团队项目 ACL：读写/只读/越权/分享/撤销/x-project-id ──

#[tokio::test]
async fn team_project_roles_share_revocation_and_x_project_id() {
    let env = Env::new();
    // team: alice owner, bob editor, carol reader, dave admin
    assert_eq!(
        env.create_team(&env.alice, "t1", "Story Team").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "bob", "editor").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "carol", "reader").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "dave", "admin").await.status,
        StatusCode::OK
    );

    // team-owned project lives under the creator's users/<owner>/projects/
    let r = env.create_project(&env.alice, "story", Some("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["project_id"], "story");
    assert_eq!(r.json["user_id"], "alice");
    assert_eq!(r.json["team"], "t1");
    assert_eq!(r.json["role"], "owner");
    assert!(env.dir.path().join("users/alice/projects/story/config.json").is_file());

    // editor (bob) writes + reads
    let r = env.ingest(&env.bob, "story", "bob-editor-note").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let bob_note = r.json["memory_id"].as_str().unwrap().to_string();
    let r = env.get("/v1/recent", Some(&env.bob), Some("story")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(resp_json_list_ids(&r).contains(&bob_note));

    // reader (carol) reads but cannot write / decay / forget / supersede
    let r = env.get("/v1/recent", Some(&env.carol), Some("story")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(resp_json_list_ids(&r).contains(&bob_note));
    let r = env
        .post("/v1/recall", Some(&env.carol), Some("story"), json!({"query": "bob"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/stats", Some(&env.carol), Some("story")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.ingest(&env.carol, "story", "reader-write").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    assert_eq!(r.code(), "forbidden");
    let r = env.post("/v1/decay", Some(&env.carol), Some("story"), json!({})).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .delete(&format!("/v1/memories/{bob_note}"), Some(&env.carol), Some("story"))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .post(
            &format!("/v1/memories/{bob_note}/supersede"),
            Some(&env.carol),
            Some("story"),
            json!({"reason": "nope"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    // still there after denied writes
    let r = env.get("/v1/recent", Some(&env.alice), Some("story")).await;
    assert!(resp_json_list_ids(&r).contains(&bob_note));

    // admin (dave) writes (admin ≥ editor) and owner writes
    assert_eq!(
        env.ingest(&env.dave, "story", "dave-admin-note").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.ingest(&env.alice, "story", "alice-owner-note").await.status,
        StatusCode::OK
    );
    // editor can delete
    let r = env
        .delete(&format!("/v1/memories/{bob_note}"), Some(&env.bob), Some("story"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // outsider (zed) gets 404 everywhere on the team project (no existence leak)
    let missing = env.get("/v1/recent", Some(&env.zed), Some("definitely-missing")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    for (method, uri, body) in [
        ("GET", "/v1/recent".to_string(), None),
        ("GET", "/v1/stats".to_string(), None),
        ("POST", "/v1/recall".to_string(), Some(json!({}))),
        ("POST", "/v1/memories".to_string(), Some(json!({"text": "injected"}))),
        ("POST", "/v1/decay".to_string(), None),
    ] {
        let r = env
            .call_req(Env::req(method, &uri, Some(&env.zed), Some("story"), body))
            .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "zed {method} {uri} => {}", r.text);
        assert_eq!(
            r.error().replace("story", "X"),
            missing.error().replace("definitely-missing", "X"),
            "no existence leak"
        );
    }
    let r = env.get("/v1/projects/story", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env.get("/v1/projects", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!env.project_roles(&r).contains_key("story"));

    // project listing includes effective roles
    let r = env.get("/v1/projects", Some(&env.alice), None).await;
    assert_eq!(env.project_roles(&r).get("story").map(String::as_str), Some("owner"));
    let r = env.get("/v1/projects", Some(&env.bob), None).await;
    assert_eq!(env.project_roles(&r).get("story").map(String::as_str), Some("editor"));
    let r = env.get("/v1/projects", Some(&env.carol), None).await;
    assert_eq!(env.project_roles(&r).get("story").map(String::as_str), Some("reader"));
    let r = env.get("/v1/projects", Some(&env.dave), None).await;
    assert_eq!(env.project_roles(&r).get("story").map(String::as_str), Some("admin"));
    // GET /v1/projects/:id role
    let r = env.get("/v1/projects/story", Some(&env.carol), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["role"], "reader");
    assert_eq!(r.json["team"], "t1");

    // share management requires project admin+ (editor bob / reader carol denied)
    let r = env.share(&env.bob, "story", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.get("/v1/projects/story/share", Some(&env.carol), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.get("/v1/projects/story/share", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);

    // admin (dave) shares with zed as reader
    let r = env.share(&env.dave, "story", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["share"]["subject"], "user");
    assert_eq!(r.json["share"]["id"], "zed");
    assert_eq!(r.json["share"]["role"], "reader");
    assert_eq!(r.json["shared_with"].as_array().unwrap().len(), 1);
    let r = env.get("/v1/recent", Some(&env.zed), Some("story")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.ingest(&env.zed, "story", "zed-reader-write").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.get("/v1/projects", Some(&env.zed), None).await;
    assert_eq!(env.project_roles(&r).get("story").map(String::as_str), Some("reader"));
    let r = env.get("/v1/projects/story", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["role"], "reader");

    // upgrade via path form: zed becomes editor → writes allowed
    let r = env
        .post(
            "/v1/projects/story/share/user/zed",
            Some(&env.dave),
            None,
            json!({"role": "editor"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["share"]["role"], "editor");
    let r = env.ingest(&env.zed, "story", "zed-editor-note").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let zed_note = r.json["memory_id"].as_str().unwrap().to_string();
    let r = env.get("/v1/recent", Some(&env.alice), Some("story")).await;
    assert!(resp_json_list_ids(&r).contains(&zed_note), "owner sees editor's note");
    // editor cannot share
    let r = env.share(&env.zed, "story", "user", "frank", "reader").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    // grant zed admin → zed can share with frank (reader)
    let r = env.share(&env.alice, "story", "user", "zed", "admin").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.share(&env.zed, "story", "user", "frank", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/recent", Some(&env.frank), Some("story")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.ingest(&env.frank, "story", "frank-write-denied").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);

    // team share: team t2 (alice owner, eve reader); eve has no access before share
    assert_eq!(
        env.create_team(&env.alice, "t2", "Readers").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        env.add_member(&env.alice, "t2", "eve", "reader").await.status,
        StatusCode::OK
    );
    let r = env.get("/v1/recent", Some(&env.eve), Some("story")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env.share(&env.alice, "story", "team", "t2", "editor").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["share"]["subject"], "team");
    let r = env.get("/v1/recent", Some(&env.eve), Some("story")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.ingest(&env.eve, "story", "eve-team-share-note").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // revoke team share → eve loses access
    let r = env
        .delete("/v1/projects/story/share/team/t2", Some(&env.alice), None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/recent", Some(&env.eve), Some("story")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env.ingest(&env.eve, "story", "eve-after-revoke").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);

    // revoke user share (zed) → 404; downstream frank share persists until revoked
    let r = env.share(&env.alice, "story", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::OK);
    let r = env
        .delete("/v1/projects/story/share/user/zed", Some(&env.alice), None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/recent", Some(&env.zed), Some("story")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env.ingest(&env.zed, "story", "zed-after-revoke").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env.get("/v1/recent", Some(&env.frank), Some("story")).await;
    assert_eq!(r.status, StatusCode::OK, "frank's own share survives zed's revocation");
    let r = env
        .delete("/v1/projects/story/share/user/zed", Some(&env.alice), None)
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "removing a missing share → 404");
    let r = env
        .delete("/v1/projects/story/share/user/frank", Some(&env.alice), None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/recent", Some(&env.frank), Some("story")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // invalid share requests
    let r = env.share(&env.alice, "story", "group", "x", "reader").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env.share(&env.alice, "story", "user", "zed", "owner").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env.share(&env.alice, "story", "user", "ghost", "reader").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env.share(&env.alice, "story", "team", "ghost-team", "reader").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    // non-member cannot manage shares of someone else's project → 404
    let r = env.share(&env.zed, "story", "user", "frank", "reader").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);

    // private project of bob: alice still gets 404 and cannot share it
    assert_eq!(
        env.create_project(&env.bob, "bob-priv", None).await.status,
        StatusCode::CREATED
    );
    let before = std::fs::read_to_string(env.dir.path().join("users/bob/projects/bob-priv/config.json")).unwrap();
    let r = env.get("/v1/recent", Some(&env.alice), Some("bob-priv")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env.get("/v1/projects/bob-priv", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env.share(&env.alice, "bob-priv", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env.get("/v1/projects/bob-priv/share", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let after = std::fs::read_to_string(env.dir.path().join("users/bob/projects/bob-priv/config.json")).unwrap();
    assert_eq!(before, after, "alice's denied attempts must not modify bob's config");
    let r = env.get("/v1/recent", Some(&env.bob), Some("bob-priv")).await;
    assert_eq!(r.status, StatusCode::OK);

    // missing / malformed x-project-id → 400
    let r = env.get("/v1/recent", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = env.get("/v1/recent", Some(&env.alice), Some("../bob")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // audit: share/team actions recorded + chain verifies
    let actions = env.audit_actions();
    let check = env.audit();
    for expected in [
        "team.create",
        "team.member.add",
        "project.create",
        "project.share.add",
        "project.share.update",
        "project.share.remove",
    ] {
        assert!(
            actions.iter().any(|a| a == expected),
            "missing audit action {expected}: {actions:?}"
        );
    }
    assert!(
        check
            .iter()
            .any(|e| e.action == "project.create" && e.detail["team"] == "t1"),
        "project.create audit carries team"
    );
    let share_add = check
        .iter()
        .find(|e| e.action == "project.share.add" && e.detail["id"] == "zed")
        .expect("project.share.add audit");
    assert_eq!(share_add.actor, "dave");
    assert_eq!(share_add.target, "project:alice/story");
    assert_eq!(share_add.detail["subject"], "user");
    assert_eq!(share_add.detail["role"], "reader");
    assert!(!env.dir.path().join("escape").exists());
}

// ── 3. 团队项目创建权限 + 团队归属/解除 + 删除团队级联 ──────

#[tokio::test]
async fn team_project_creation_team_ownership_and_delete_cascade() {
    let env = Env::new();
    assert_eq!(
        env.create_team(&env.alice, "t1", "Team One").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "bob", "editor").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "carol", "reader").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "dave", "admin").await.status,
        StatusCode::OK
    );

    // team projects require team admin+: editor/reader 403, non-member 404, bad/missing team 400/404
    let r = env.create_project(&env.bob, "p-bob", Some("t1")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.create_project(&env.carol, "p-carol", Some("t1")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.create_project(&env.zed, "p-zed", Some("t1")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env.create_project(&env.alice, "p-bad", Some("../x")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env.create_project(&env.alice, "p-missing", Some("nope")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    assert!(!env.dir.path().join("users/bob/projects/p-bob").exists());

    // team owner (alice) and team admin (dave) can create team-owned projects
    let r = env.create_project(&env.alice, "p-alice", Some("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["team"], "t1");
    assert_eq!(r.json["role"], "owner");
    assert!(
        env.dir
            .path()
            .join("users/alice/projects/p-alice/config.json")
            .is_file()
    );
    let r = env.create_project(&env.dave, "p-dave", Some("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["user_id"], "dave");
    assert_eq!(r.json["team"], "t1");
    assert_eq!(r.json["role"], "owner");
    // project directory stays under the creator's (owner's) users dir
    assert!(env.dir.path().join("users/dave/projects/p-dave/config.json").is_file());
    assert!(!env.dir.path().join("users/alice/projects/p-dave").exists());

    // effective roles: project owner → owner; team owner → owner; team members per role
    let r = env.get("/v1/projects/p-dave", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["role"], "owner", "team owner sees owner on team project");
    let r = env.get("/v1/projects/p-dave", Some(&env.dave), None).await;
    assert_eq!(r.json["role"], "owner");
    let r = env.get("/v1/projects/p-dave", Some(&env.bob), None).await;
    assert_eq!(r.json["role"], "editor");
    let r = env.get("/v1/projects/p-dave", Some(&env.carol), None).await;
    assert_eq!(r.json["role"], "reader");
    let r = env.get("/v1/projects/p-dave", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // list projects: owned + team (+ shared)
    let r = env.get("/v1/projects", Some(&env.bob), None).await;
    let roles = env.project_roles(&r);
    assert_eq!(roles.get("p-alice").map(String::as_str), Some("editor"));
    assert_eq!(roles.get("p-dave").map(String::as_str), Some("editor"));
    let r = env.get("/v1/projects", Some(&env.alice), None).await;
    let roles = env.project_roles(&r);
    assert_eq!(roles.get("p-alice").map(String::as_str), Some("owner"));
    assert_eq!(roles.get("p-dave").map(String::as_str), Some("owner"));
    let r = env.get("/v1/projects", Some(&env.zed), None).await;
    assert_eq!(r.json["count"], 0);

    // team editor (bob) writes to a team-admin's project; reader denied
    let r = env.ingest(&env.bob, "p-dave", "bob-edits-team-project").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.ingest(&env.carol, "p-dave", "carol-denied").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);

    // team owner (alice) is project admin+ on team project → can share; dave (owner) can revoke
    let r = env.share(&env.alice, "p-dave", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/recent", Some(&env.zed), Some("p-dave")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .delete("/v1/projects/p-dave/share/user/zed", Some(&env.dave), None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/recent", Some(&env.zed), Some("p-dave")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // team editor bob cannot share dave's project
    let r = env.share(&env.bob, "p-dave", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);

    // personal projects (no team) still work and stay private
    // share p-alice with team t1 itself; deleting the team must also drop team shares
    let r = env.share(&env.alice, "p-alice", "team", "t1", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let cfg_before: Value = serde_json::from_str(
        &std::fs::read_to_string(env.dir.path().join("users/alice/projects/p-alice/config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(cfg_before["shared_with"][0]["subject"], "team");
    assert_eq!(cfg_before["shared_with"][0]["id"], "t1");

    let r = env.create_project(&env.bob, "bob-personal", None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert!(r.json["team"].is_null());
    assert_eq!(r.json["role"], "owner");
    let r = env.get("/v1/recent", Some(&env.alice), Some("bob-personal")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // delete team: admin dave may; team projects are unlinked (kept under their owners)
    let r = env.delete("/v1/teams/t1", Some(&env.carol), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env.delete("/v1/teams/t1", Some(&env.dave), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let unlinked: Vec<&str> = r.json["unlinked_projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(unlinked.contains(&"alice/p-alice"), "unlinked: {unlinked:?}");
    assert!(unlinked.contains(&"dave/p-dave"), "unlinked: {unlinked:?}");
    // team members lose access; project owners keep their projects
    let r = env.get("/v1/recent", Some(&env.bob), Some("p-dave")).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "team editor loses access after team delete"
    );
    let r = env.get("/v1/recent", Some(&env.carol), Some("p-alice")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = env.get("/v1/recent", Some(&env.alice), Some("p-alice")).await;
    assert_eq!(r.status, StatusCode::OK, "owner keeps own project after team delete");
    let r = env.get("/v1/recent", Some(&env.dave), Some("p-dave")).await;
    assert_eq!(r.status, StatusCode::OK);
    let cfg: Value = serde_json::from_str(
        &std::fs::read_to_string(env.dir.path().join("users/dave/projects/p-dave/config.json")).unwrap(),
    )
    .unwrap();
    assert!(cfg["team"].is_null(), "team attribution cleared on team delete");
    let cfg_alice: Value = serde_json::from_str(
        &std::fs::read_to_string(env.dir.path().join("users/alice/projects/p-alice/config.json")).unwrap(),
    )
    .unwrap();
    assert!(
        cfg_alice["shared_with"].as_array().unwrap().is_empty(),
        "team shares cleaned up on team delete: {}",
        cfg_alice["shared_with"]
    );
    let audit = env.audit();
    let del = audit
        .iter()
        .find(|e| e.action == "team.delete" && e.target == "team:t1")
        .expect("team.delete audit");
    assert_eq!(del.actor, "dave");
    let listed = del.detail["unlinked_projects"].as_array().unwrap();
    assert!(listed.iter().any(|v| v == "alice/p-alice"));
    assert!(listed.iter().any(|v| v == "dave/p-dave"));
    let removed_shares = del.detail["removed_team_shares"].as_array().unwrap();
    assert!(removed_shares.iter().any(|v| v == "alice/p-alice"));
}

// ── 4. 团队成员自移除 / 团队文件权限 / 安全边界 ────────────

#[tokio::test]
async fn team_member_self_leave_and_team_file_hygiene() {
    let env = Env::new();
    assert_eq!(
        env.create_team(&env.alice, "t1", "Self Leave").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "dave", "admin").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "bob", "editor").await.status,
        StatusCode::OK
    );
    // admin may remove self
    let r = env.delete("/v1/teams/t1/members/dave", Some(&env.dave), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/teams/t1", Some(&env.dave), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // admin removing another admin is forbidden (owner grants admin to carol)
    assert_eq!(
        env.add_member(&env.alice, "t1", "dave", "admin").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "carol", "admin").await.status,
        StatusCode::OK
    );
    let r = env.delete("/v1/teams/t1/members/carol", Some(&env.dave), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    // owner removes admin
    let r = env.delete("/v1/teams/t1/members/carol", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // team config survives a fresh manager instance (reloaded from disk)
    let fresh = TenantManager::new(env.dir.path());
    assert_eq!(env.tenants.get_team("t1").unwrap().owner, "alice");
    let team = fresh.get_team("t1").unwrap();
    assert_eq!(team.owner, "alice");
    assert_eq!(team.role_of("alice"), Some("owner"));
    assert_eq!(team.role_of("dave"), Some("admin"));
    assert_eq!(team.role_of("bob"), Some("editor"));
    assert_eq!(team.role_of("carol"), None);
    // unknown team id validation on disk helpers
    assert!(fresh.get_team("../x").is_err());
    assert!(fresh.teams().list_teams().is_ok());
    assert_eq!(fresh.list_teams_for_user("bob").unwrap().len(), 1);
    assert!(fresh.list_teams_for_user("zed").unwrap().is_empty());
    // filesystem hygiene: teams dir 0700, team json 0600
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(env.dir.path().join("teams"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "teams dir mode: {dir_mode:o}");
    }
    assert!(env.dir.path().join("teams/t1.json").is_file());
    assert!(
        !env.dir.path().join("teams/t1.json.tmp").exists(),
        "no temp files left behind"
    );
}

// ── 5. HTTP v2: remember / get / revision / validation ─────

#[tokio::test]
async fn v2_remember_get_revision_and_validation() {
    let env = Env::new();
    assert_eq!(
        env.create_project(&env.alice, "alpha", None).await.status,
        StatusCode::CREATED
    );

    // 201 + envelope fields + HTTP default provenance (user / user_explicit / actor=alice)
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "v2 hello world"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    let id = r.json["memory_id"].as_str().expect("memory_id").to_string();
    assert_eq!(id.len(), 26);
    assert_eq!(r.json["id"], id);
    assert_eq!(r.json["kind"], "event");
    assert_eq!(r.json["status"], "active");
    assert_eq!(r.json["revision"], 1);
    assert_eq!(r.json["tier"], Value::Null);
    let hash = r.json["content_hash"].as_str().unwrap();
    assert!(hash.starts_with("sha256:"), "content_hash: {hash}");
    assert!(r.json["audit_seq"].is_u64(), "audit_seq: {}", r.json["audit_seq"]);
    let rec = &r.json["record"];
    assert_eq!(rec["schema"], 2);
    assert_eq!(rec["id"], id);
    assert_eq!(rec["kind"], "event");
    assert_eq!(rec["status"], "active");
    assert_eq!(rec["version"]["revision"], 1);
    assert_eq!(rec["provenance"]["source"], "user_explicit");
    assert_eq!(rec["provenance"]["authority"], "user");
    assert_eq!(rec["provenance"]["actor"], "alice");
    assert_eq!(rec["content"]["events"][0]["what"], "v2 hello world");
    assert_eq!(rec["time"]["occurred"]["clock"], "wallclock");
    assert!(r.json["warnings"].is_array());
    assert!(r.json["possible_duplicates"].is_array());
    assert!(r.json["possible_conflicts"].is_array());

    // GET /v2/memories/:id (record envelope) + meta-only view
    let r = env
        .get(&format!("/v2/memories/{id}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["id"], id);
    assert_eq!(r.json["record"]["id"], id);
    assert_eq!(r.json["record"]["content"]["events"][0]["what"], "v2 hello world");
    let r = env
        .get(
            &format!("/v2/memories/{id}?include_content=false"),
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        r.json.get("record").is_none(),
        "include_content=false omits record: {}",
        r.text
    );
    assert_eq!(r.json["meta"]["id"], id);
    assert_eq!(r.json["meta"]["kind"], "event");
    let r = env
        .get(
            "/v2/memories/01ARZ3NDEKTSV4RRFFQ69G5FAV",
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    assert_eq!(r.code(), "not_found");
    assert!(r.is_error_envelope());
    let r = env
        .get("/v2/memories/not-a-ulid", Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // update same id with expected_revision=1 → revision 2; stale expected_revision → 409 version_conflict
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "v2 hello updated", "event_id": id, "expected_revision": 1}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["memory_id"], id);
    assert_eq!(r.json["revision"], 2);
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "stale write", "event_id": id, "expected_revision": 1}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.text);
    assert_eq!(r.code(), "version_conflict");
    assert!(r.error().contains("version_conflict"), "{}", r.text);
    let r = env
        .get(&format!("/v2/memories/{id}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.json["record"]["version"]["revision"], 2);
    assert_eq!(r.json["record"]["content"]["events"][0]["what"], "v2 hello updated");

    // constraint tiers: HTTP user authority can create always; agent authority cannot
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "Always rule", "kind": "constraint", "tier": "always"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["kind"], "constraint");
    assert_eq!(r.json["tier"], "always");
    assert_eq!(r.json["record"]["provenance"]["authority"], "user");
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({
                "text": "Agent always",
                "kind": "constraint",
                "tier": "always",
                "provenance": {"source": "agent_inferred", "authority": "agent", "actor": "agent", "confidence": 1.0}
            }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    assert!(r.error().contains("always_requires_confirmed_authority"), "{}", r.text);
    assert!(r.is_error_envelope());

    // full Memory input path + explicit kind decision
    let mem = memory_v2("decision by full memory", T0, "narrative", &["sprint:1"], "第2回");
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"memory": mem, "kind": "decision"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["kind"], "decision");
    assert_eq!(r.json["record"]["time"]["occurred"]["timeline"], "chapter");
    assert_eq!(r.json["record"]["time"]["occurred"]["ordinal"], 2);
    assert_eq!(r.json["record"]["time"]["occurred"]["label"], "第2回");
    assert_eq!(r.json["record"]["time"]["presentation"]["order"], 2);
    assert_eq!(r.json["record"]["tags"][0], "sprint:1");

    // scope / anchors carry through to the envelope
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "scoped note", "scope": {"project": "alpha", "visibility": "team"}}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["record"]["scope"]["project"], "alpha");
    assert_eq!(r.json["record"]["scope"]["visibility"], "team");
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "anchored note", "anchors": [{"ns": "sensory", "key": "涩", "weight": 0.8, "source": "agent"}]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let anchors = r.json["record"]["anchors"].as_array().unwrap();
    assert!(
        anchors.iter().any(|a| a["ns"] == "sensory" && a["key"] == "涩"),
        "anchors: {}",
        r.json["record"]["anchors"]
    );

    // capture (inbox, auto_capture provenance, ttl/expires_at from now_ns)
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "capture note", "capture": true, "ttl_days": 1, "now_ns": T0}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["kind"], "capture");
    assert_eq!(r.json["status"], "inbox");
    assert_eq!(r.json["record"]["retention"]["ttl_days"], 1);
    assert_eq!(r.json["record"]["provenance"]["source"], "auto_capture");
    assert_eq!(r.json["record"]["provenance"]["authority"], "auto_capture");
    assert_eq!(r.json["record"]["extensions"]["capture"]["expires_at_ns"], T0 + DAY_NS);
    assert_eq!(r.json["record"]["extensions"]["capture"]["captured_at_ns"], T0);

    // invalid inputs → 400 / 422
    for (body, expected) in [
        (json!({"text": "x", "kind": "supersession"}), StatusCode::BAD_REQUEST),
        (json!({"text": "x", "kind": "bogus"}), StatusCode::BAD_REQUEST),
        (
            json!({"text": "x", "kind": "event", "tier": "always"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"text": "x", "kind": "constraint", "tier": "top"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"text": "x", "capture": true, "kind": "constraint"}),
            StatusCode::BAD_REQUEST,
        ),
        (json!({}), StatusCode::BAD_REQUEST),
        (json!({"text": "   "}), StatusCode::BAD_REQUEST),
        (
            json!({"text": "a", "memory": memory_v2("b", T0, "narrative", &[], "")}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let r = env
            .post("/v2/memories", Some(&env.alice), Some("alpha"), body.clone())
            .await;
        assert_eq!(r.status, expected, "body={body} => {}", r.text);
        assert!(r.is_error_envelope(), "{}", r.text);
    }
    // expected_revision on a brand-new id must be 0
    let fresh = Ulid::new().to_string();
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "new with revision", "event_id": fresh, "expected_revision": 3}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.text);
    assert_eq!(r.code(), "version_conflict");
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "new with revision", "event_id": fresh, "expected_revision": 0}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
}

// ── 6. HTTP v2: recall pipeline + brief ─────────────────────

#[tokio::test]
async fn v2_recall_and_brief_end_to_end() {
    let env = Env::new();
    assert_eq!(
        env.create_project(&env.alice, "alpha", None).await.status,
        StatusCode::CREATED
    );

    // narrative memory at T0 with containers + chapter index
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"memory": memory_v2("林间小径 第一章 遇见", T0, "narrative", &["场景:山林"], "第1回"), "kind": "event"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let narr_id = r.json["memory_id"].as_str().unwrap().to_string();

    // three recent wall-clock memories (for recent mode / cursor pagination)
    let mut recent_ids = Vec::new();
    for i in 0..3 {
        let r = env
            .post(
                "/v2/memories",
                Some(&env.alice),
                Some("alpha"),
                json!({"text": format!("recent note {i}")}),
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
        recent_ids.push(r.json["memory_id"].as_str().unwrap().to_string());
    }

    // constraints: always / scoped (tagged) / reference
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "Always obey X", "kind": "constraint", "tier": "always"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let always_id = r.json["memory_id"].as_str().unwrap().to_string();
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({
                "memory": memory_v2("Scoped auth rule", T0, "wallclock", &["feature:auth"], ""),
                "kind": "constraint",
                "tier": "scoped"
            }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let scoped_id = r.json["memory_id"].as_str().unwrap().to_string();
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({"text": "Reference note", "kind": "constraint", "tier": "reference"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let ref_id = r.json["memory_id"].as_str().unwrap().to_string();

    // narrative mode: controlled anchor + containers/query
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({
                "mode": "narrative",
                "query": "林间",
                "containers": ["场景:山林"],
                "anchor_override_ns": T0,
                "narrative_span_days": 30,
                "top_k": 10,
                "explain": true
            }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["mode"], "narrative");
    assert!(pipeline_item_ids(&r).contains(&narr_id), "items: {}", r.text);
    assert_eq!(r.json["capabilities"]["schema"], 2);
    assert_eq!(r.json["capabilities"]["lexical"], true);
    assert_eq!(r.json["capabilities"]["vector"], false);
    assert_eq!(r.json["capabilities"]["hints"], true);
    assert_eq!(r.json["capabilities"]["links"], true);
    assert_eq!(r.json["capabilities"]["brief"], true);
    assert_eq!(r.json["capabilities"]["audit"], true);
    assert!(r.json["rank"].is_string());
    assert!(r.json["order"].is_string());
    assert!(r.json["filter"].is_object());
    assert!(!r.json["explain"].as_array().unwrap().is_empty(), "explain populated");
    assert!(r.json["recall_paths"].is_array());
    assert!(r.json["token_estimate"]["method"] == "heuristic-v1");

    // ids mode preserves requested order
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [recent_ids[1], recent_ids[0]]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["mode"], "ids");
    assert_eq!(
        pipeline_item_ids(&r),
        vec![recent_ids[1].clone(), recent_ids[0].clone()]
    );

    // constraint mode: constraint brief ordering (always first), explain + groups
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "constraint", "top_k": 10, "explain": true, "group_by": "kind"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let cids = pipeline_item_ids(&r);
    assert!(cids.contains(&always_id), "constraint mode items: {}", r.text);
    assert!(cids.contains(&scoped_id), "constraint mode items: {}", r.text);
    let items = r.json["items"].as_array().unwrap();
    let always_item = items
        .iter()
        .find(|it| it["meta"]["id"] == always_id.as_str())
        .expect("always constraint present");
    assert_eq!(always_item["meta"]["tier"], "always");
    assert_eq!(
        r.json["order"], "constraint_brief",
        "constraint mode echoes brief order: {}",
        r.text
    );
    assert!(!r.json["explain"].as_array().unwrap().is_empty());
    assert!(
        r.json["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["key"] == "constraint")
    );
    assert!(r.json["warnings"].is_array());

    // recent mode + cursor pagination (token_budget stops packing early inside the top_k window)
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "recent", "top_k": 10, "token_budget": 9}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let page1 = pipeline_item_ids(&r);
    assert!(!page1.is_empty() && page1.len() < 7, "page1: {page1:?} {}", r.text);
    assert_eq!(r.json["truncated"], true, "{}", r.text);
    assert!(r.json["omitted_count"].as_u64().unwrap() >= 1);
    assert!(!r.json["omitted_ids"].as_array().unwrap().is_empty());
    assert_eq!(r.json["token_budget"], 9);
    let cursor = r.json["next_cursor"].as_str().expect("next_cursor").to_string();
    let r2 = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "recent", "top_k": 10, "token_budget": 9, "cursor": cursor}),
        )
        .await;
    assert_eq!(r2.status, StatusCode::OK, "{}", r2.text);
    let page2 = pipeline_item_ids(&r2);
    assert!(!page2.is_empty(), "second page: {}", r2.text);
    assert!(
        page2.iter().all(|id| !page1.contains(id)),
        "pages must not overlap: {page1:?} vs {page2:?}"
    );

    // max_chars_per_item safely truncates text and flags it
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [narr_id], "max_chars_per_item": 4}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let item = &r.json["items"][0];
    assert_eq!(item["text_truncated"], true, "{}", item);
    let text = item["memory"]["events"][0]["what"].as_str().unwrap();
    assert!(text.ends_with('…'), "truncated text should end with ellipsis: {text:?}");
    assert!(text.chars().count() <= 5, "text: {text:?}");

    // brief: default excludes reference; scoped included with empty scope_tags
    let r = env.post("/v2/brief", Some(&env.alice), Some("alpha"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        r.json["brief"].as_str().unwrap().contains("# Constraints brief"),
        "{}",
        r.text
    );
    assert_eq!(r.json["budget"], 1200);
    assert_eq!(r.json["token_estimate"]["method"], "heuristic-v1");
    assert_eq!(r.json["counts"]["always"], 1);
    let ids = brief_item_ids(&r);
    assert!(ids.contains(&always_id), "brief ids: {ids:?}");
    assert!(
        ids.contains(&scoped_id),
        "scoped included when scope_tags empty: {ids:?}"
    );
    assert!(!ids.contains(&ref_id), "reference excluded by default: {ids:?}");
    let brief_text = r.json["brief"].as_str().unwrap();
    assert!(brief_text.contains(&always_id), "brief text: {brief_text}");
    assert!(brief_text.contains("(always)"), "brief text: {brief_text}");
    let omitted = r.json["omitted"].as_array().unwrap();
    assert!(
        omitted
            .iter()
            .any(|o| o["id"] == ref_id.as_str() && o["reason"] == "reference_not_included"),
        "omitted: {}",
        r.json["omitted"]
    );
    assert!(
        r.json["expand"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == always_id.as_str())
    );

    // scope_tags filter: matching tag includes scoped; non-matching excludes it
    let r = env
        .post(
            "/v2/brief",
            Some(&env.alice),
            Some("alpha"),
            json!({"scope_tags": ["feature:other"]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let ids = brief_item_ids(&r);
    assert!(ids.contains(&always_id));
    assert!(
        !ids.contains(&scoped_id),
        "tagged scoped excluded for other scope: {ids:?}"
    );
    let r = env
        .post(
            "/v2/brief",
            Some(&env.alice),
            Some("alpha"),
            json!({"scope_tags": ["feature:auth"]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(brief_item_ids(&r).contains(&scoped_id));

    // include_reference=true pulls the reference tier in
    let r = env
        .post(
            "/v2/brief",
            Some(&env.alice),
            Some("alpha"),
            json!({"include_reference": true}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let ids = brief_item_ids(&r);
    assert!(ids.contains(&ref_id), "reference included on request: {ids:?}");
    assert_eq!(r.json["counts"]["reference"], 1);

    // tiny budget → visible truncation + omitted reason=budget
    let r = env
        .post(
            "/v2/brief",
            Some(&env.alice),
            Some("alpha"),
            json!({"token_budget": 5, "always_budget": 5}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["truncated"], true, "{}", r.text);
    assert!(
        r.json["omitted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["reason"] == "budget"),
        "omitted: {}",
        r.json["omitted"]
    );
    assert_eq!(r.json["budget"], 5);
}

// ── 7. HTTP v2: invalidate (supersede/retract/link) + delete ladder ──

#[tokio::test]
async fn v2_invalidate_and_delete_ladder() {
    let env = Env::new();
    assert_eq!(
        env.create_project(&env.alice, "alpha", None).await.status,
        StatusCode::CREATED
    );

    // supersede: target becomes superseded, supersession record links back
    let a = remember_v2(&env, &env.alice, "alpha", "target to supersede").await;
    let r = env
        .post(
            &format!("/v2/memories/{a}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "supersede", "reason": "replaced by newer evidence"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["op"], "supersede");
    assert_eq!(r.json["supersedes"], a);
    assert_eq!(r.json["original_preserved"], true);
    assert_eq!(r.json["reason"], "replaced by newer evidence");
    let sup_id = r.json["supersession_id"].as_str().expect("supersession_id").to_string();
    assert_eq!(sup_id.len(), 26);
    let r = env
        .get(&format!("/v2/memories/{a}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["record"]["status"], "superseded");
    assert!(
        r.json["record"]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "superseded_by" && l["target"] == sup_id.as_str()),
        "target links: {}",
        r.json["record"]["links"]
    );
    let r = env
        .get(&format!("/v2/memories/{sup_id}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["record"]["kind"], "supersession");
    assert_eq!(r.json["record"]["status"], "active");
    assert!(
        r.json["record"]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "supersedes" && l["target"] == a.as_str()),
        "supersession links: {}",
        r.json["record"]["links"]
    );
    assert!(
        r.json["record"]["content"]["events"][0]["what"]
            .as_str()
            .unwrap()
            .contains("replaced by newer evidence"),
        "{}",
        r.json["record"]["content"]
    );

    // default recall excludes superseded target; include_superseded re-includes it
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [a]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        pipeline_item_ids(&r).is_empty(),
        "superseded excluded by default: {}",
        r.text
    );
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [a], "include_superseded": true}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(pipeline_item_ids(&r).contains(&a), "include_superseded: {}", r.text);

    // supersede errors: stale revision → 409; superseding a supersession → 400; missing → 404
    let e = remember_v2(&env, &env.alice, "alpha", "expected revision target").await;
    let r = env
        .post(
            &format!("/v2/memories/{e}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "supersede", "expected_revision": 99}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.text);
    assert_eq!(r.code(), "version_conflict");
    let r = env
        .post(
            &format!("/v2/memories/{sup_id}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "supersede"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post(
            "/v2/memories/01ARZ3NDEKTSV4RRFFQ69G5FAV/invalidate",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "supersede"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    // custom supersession text
    let f = remember_v2(&env, &env.alice, "alpha", "custom supersession target").await;
    let r = env
        .post(
            &format!("/v2/memories/{f}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "supersede", "text": "custom supersession body", "reason": "r"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let custom_sup = r.json["supersession_id"].as_str().unwrap().to_string();
    let r = env
        .get(&format!("/v2/memories/{custom_sup}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(
        r.json["record"]["content"]["events"][0]["what"],
        "custom supersession body"
    );

    // retract
    let g = remember_v2(&env, &env.alice, "alpha", "to be retracted").await;
    let r = env
        .post(
            &format!("/v2/memories/{g}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "retract", "reason": "wrong fact"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["op"], "retract");
    assert_eq!(r.json["retracted"], true);
    assert_eq!(r.json["reason"], "wrong fact");
    let r = env
        .get(&format!("/v2/memories/{g}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["record"]["status"], "retracted");
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [g]}),
        )
        .await;
    assert!(pipeline_item_ids(&r).is_empty(), "retracted excluded: {}", r.text);
    let r = env
        .post(
            &format!("/v2/memories/{g}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "retract"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "retract requires reason: {}", r.text);

    // link
    let h = remember_v2(&env, &env.alice, "alpha", "link source").await;
    let i = remember_v2(&env, &env.alice, "alpha", "link target").await;
    let r = env
        .post(
            &format!("/v2/memories/{h}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "link", "to_id": i, "link_type": "related"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["op"], "link");
    assert_eq!(r.json["from_id"], h);
    assert_eq!(r.json["to_id"], i);
    assert_eq!(r.json["link_type"], "related");
    let r = env
        .get(&format!("/v2/memories/{h}"), Some(&env.alice), Some("alpha"))
        .await;
    assert!(
        r.json["record"]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["type"] == "related" && l["target"] == i.as_str()),
        "links: {}",
        r.json["record"]["links"]
    );
    let r = env
        .post(
            &format!("/v2/memories/{h}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "link", "to_id": i, "link_type": "not_a_link"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post(
            &format!("/v2/memories/{h}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "link", "to_id": i, "link_type": "derived_from"}),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "derived_from is engine-managed (consolidate), not a user link: {}",
        r.text
    );
    let r = env
        .post(
            &format!("/v2/memories/{h}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "link"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "link requires to_id: {}", r.text);
    let r = env
        .post(
            &format!("/v2/memories/{h}/invalidate"),
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "explode"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // DELETE archive: record kept, hidden from default recall, visible with include_archived
    let j = remember_v2(&env, &env.alice, "alpha", "to archive").await;
    let r = env
        .delete(
            &format!("/v2/memories/{j}?mode=archive&reason=keep-for-audit"),
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["mode"], "archive");
    assert_eq!(r.json["deleted"], false);
    assert_eq!(r.json["revision"], 2);
    assert!(r.json["audit_seq"].is_u64());
    let r = env
        .get(&format!("/v2/memories/{j}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.json["record"]["status"], "archived");
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [j]}),
        )
        .await;
    assert!(
        pipeline_item_ids(&r).is_empty(),
        "archived excluded by default: {}",
        r.text
    );
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [j], "include_archived": true}),
        )
        .await;
    assert!(pipeline_item_ids(&r).contains(&j), "include_archived: {}", r.text);

    // DELETE tombstone: metadata remains, content cleared
    let k = remember_v2(&env, &env.alice, "alpha", "to tombstone").await;
    let r = env
        .delete(
            &format!("/v2/memories/{k}?mode=tombstone"),
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["mode"], "tombstone");
    assert_eq!(r.json["deleted"], false);
    let r = env
        .get(&format!("/v2/memories/{k}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "tombstoned get returns metadata: {}", r.text);
    assert_eq!(r.json["record"]["status"], "tombstoned");
    assert!(
        r.json["record"]["content"]["events"]
            .as_array()
            .map(|a| a.is_empty())
            .unwrap_or(false),
        "tombstoned content must be empty: {}",
        r.json["record"]["content"]
    );
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [k]}),
        )
        .await;
    assert!(pipeline_item_ids(&r).is_empty(), "tombstoned excluded: {}", r.text);

    // DELETE purge (default mode): gone
    let l = remember_v2(&env, &env.alice, "alpha", "to purge").await;
    let r = env
        .delete(
            &format!("/v2/memories/{l}?reason=user-requested"),
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["mode"], "purge");
    assert_eq!(r.json["deleted"], true);
    assert_eq!(r.json["id"], l);
    let r = env
        .get(&format!("/v2/memories/{l}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env
        .delete(&format!("/v2/memories/{l}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);

    // DELETE expected_revision → 409; invalid mode → 400
    let m = remember_v2(&env, &env.alice, "alpha", "revision guarded delete").await;
    let r = env
        .delete(
            &format!("/v2/memories/{m}?expected_revision=99"),
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.text);
    assert_eq!(r.code(), "version_conflict");
    let r = env
        .get(&format!("/v2/memories/{m}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "failed delete must keep record");
    let r = env
        .delete(
            &format!("/v2/memories/{m}?expected_revision=1"),
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .delete(&format!("/v2/memories/{h}?mode=bogus"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .delete(
            "/v2/memories/01ARZ3NDEKTSV4RRFFQ69G5FAV",
            Some(&env.alice),
            Some("alpha"),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);

    // audit trail records retire mode + reason; crypto_shred without master key → 400
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "audit", "limit": 500}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let events = r.json["events"].as_array().unwrap();
    let has_target = |e: &Value, id: &str| -> bool {
        e["target_ids"]
            .as_array()
            .map(|a| a.iter().any(|t| t == id))
            .unwrap_or(false)
    };
    let archive_ev = events
        .iter()
        .find(|e| e["action"] == "archive" && has_target(e, &j))
        .expect("archive audit event");
    assert_eq!(archive_ev["reason"], "keep-for-audit");
    let purge_ev = events
        .iter()
        .find(|e| e["action"] == "purge" && has_target(e, &l))
        .expect("purge audit event");
    assert_eq!(purge_ev["reason"], "user-requested");
    if std::env::var("TAODB_MASTER_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .is_none()
    {
        let x = remember_v2(&env, &env.alice, "alpha", "crypto shred target").await;
        let r = env
            .delete(
                &format!("/v2/memories/{x}?mode=crypto_shred"),
                Some(&env.alice),
                Some("alpha"),
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
        assert!(r.error().contains("crypto_shred_requires_master_key"), "{}", r.text);
        let r = env
            .get(&format!("/v2/memories/{x}"), Some(&env.alice), Some("alpha"))
            .await;
        assert_eq!(r.status, StatusCode::OK, "failed crypto_shred must keep the record");
    }

    // reader role: read allowed, v2 writes/invalidate/delete denied
    let r = env.share(&env.alice, "alpha", "user", "carol", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .get(&format!("/v2/memories/{h}"), Some(&env.carol), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post(
            &format!("/v2/memories/{h}/invalidate"),
            Some(&env.carol),
            Some("alpha"),
            json!({"op": "supersede"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .delete(&format!("/v2/memories/{h}"), Some(&env.carol), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
}

// ── 8. HTTP v2: maintain (stats/audit/inbox/consolidate/timeline/decay/reindex) ──

#[tokio::test]
async fn v2_maintain_ops_inbox_consolidation_audit_and_timelines() {
    let env = Env::new();
    assert_eq!(
        env.create_project(&env.alice, "alpha", None).await.status,
        StatusCode::CREATED
    );
    let m1 = remember_v2(&env, &env.alice, "alpha", "source memory one").await;
    let m2 = remember_v2(&env, &env.alice, "alpha", "source memory two").await;

    // stats
    let r = env
        .post("/v2/maintain", Some(&env.alice), Some("alpha"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["op"], "stats", "missing op defaults to stats");
    assert_eq!(r.json["schema"], 2);
    assert_eq!(r.json["capabilities"]["schema"], 2);
    assert_eq!(r.json["capabilities"]["brief"], true);
    assert_eq!(r.json["capabilities"]["audit"], true);
    assert_eq!(r.json["format"]["format"], 2);
    assert!(
        r.json["format"]["codec"].as_str().unwrap().contains("json-envelope-v2"),
        "format: {}",
        r.json["format"]
    );
    assert!(r.json["memory_count"].as_u64().unwrap() >= 2);
    assert_eq!(r.json["audit"]["ok"], true);
    assert!(r.json["audit"]["count"].as_u64().unwrap() >= 2);
    assert_eq!(r.json["inbox"]["count"], 0);
    assert!(r.json["limits"]["rate_limit_per_min"].is_u64());
    assert!(r.json["storage_bytes"].is_u64());
    assert!(r.json["timelines"].is_array());

    // audit read + verify
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "audit", "after_seq": 0, "limit": 100}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["op"], "audit");
    let events = r.json["events"].as_array().unwrap();
    assert!(events.len() >= 2, "events: {}", r.json["events"]);
    assert_eq!(events[0]["seq"], 1);
    assert!(events[0]["hash"].as_str().unwrap().starts_with("sha256:"));
    assert!(events.iter().any(|e| e["action"] == "remember"));
    assert!(!events.iter().any(|e| e["action"] == "recall"), "reads are not audited");
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "verify_audit"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["verified"], true);
    assert_eq!(r.json["audit"]["ok"], true);
    assert!(r.json["audit"]["head_hash"].as_str().unwrap().starts_with("sha256:"));

    // timelines: add + list + remember with named timeline + filter
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "timeline_add", "name": "book1", "unit": "chapter", "description": "main timeline"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["timeline"]["name"], "book1");
    assert_eq!(r.json["timeline"]["unit"], "chapter");
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "timelines"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["count"], 1);
    assert_eq!(r.json["timelines"][0]["name"], "book1");
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("alpha"),
            json!({
                "memory": memory_v2("第3回 山间夜行", T0, "narrative", &["场景:山"], "第3回"),
                "timeline": "book1"
            }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let timed_id = r.json["memory_id"].as_str().unwrap().to_string();
    let rec = &r.json["record"];
    assert_eq!(rec["time"]["occurred"]["timeline"], "book1");
    assert_eq!(rec["time"]["occurred"]["ordinal"], 3);
    assert_eq!(rec["time"]["occurred"]["label"], "第3回");
    assert_eq!(rec["time"]["presentation"]["order"], 3);
    assert_eq!(rec["time"]["presentation"]["chapter_index"], "第3回");
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "recent", "timeline": "book1", "top_k": 20}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let tids = pipeline_item_ids(&r);
    assert!(tids.contains(&timed_id), "timeline filter items: {tids:?}");
    assert!(tids.iter().all(|id| id == &timed_id), "only book1 items: {tids:?}");
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "recent", "timeline": "other", "top_k": 20}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(pipeline_item_ids(&r).is_empty());

    // consolidate derived record
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({
                "op": "consolidate",
                "text": "derived summary of two sources",
                "derived_from": [m1, m2],
                "kind": "fact",
                "model": "test-model",
                "prompt": "summarize",
                "containers": ["derived:test"],
                "time_ns": T0
            }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["op"], "consolidate");
    let derived_id = r.json["memory_id"].as_str().unwrap().to_string();
    let rec = &r.json["record"];
    assert_eq!(rec["kind"], "fact");
    assert_eq!(rec["status"], "active");
    assert_eq!(rec["provenance"]["source"], "agent_inferred");
    assert_eq!(rec["provenance"]["authority"], "agent");
    assert_eq!(rec["provenance"]["model"], "test-model");
    assert_eq!(rec["extensions"]["consolidation"]["model"], "test-model");
    assert_eq!(rec["extensions"]["consolidation"]["prompt"], "summarize");
    let source_ids: Vec<&str> = rec["extensions"]["consolidation"]["source_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(source_ids.contains(&m1.as_str()) && source_ids.contains(&m2.as_str()));
    let link_targets: Vec<&str> = rec["links"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["type"] == "derived_from")
        .map(|l| l["target"].as_str().unwrap())
        .collect();
    assert!(link_targets.contains(&m1.as_str()) && link_targets.contains(&m2.as_str()));
    // derived excluded from default recall, visible with include_derived
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [derived_id]}),
        )
        .await;
    assert!(
        pipeline_item_ids(&r).is_empty(),
        "derived excluded by default: {}",
        r.text
    );
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [derived_id], "include_derived": true}),
        )
        .await;
    assert!(
        pipeline_item_ids(&r).contains(&derived_id),
        "include_derived: {}",
        r.text
    );
    // rollback derived
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "rollback_derived", "ids": [derived_id]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["removed"], 1);
    let r = env
        .get(&format!("/v2/memories/{derived_id}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // rollback non-derived → 400
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "rollback_derived", "ids": [m1]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    // consolidate validation
    for body in [
        json!({"op": "consolidate", "text": "x", "derived_from": []}),
        json!({"op": "consolidate", "text": "x"}),
        json!({"op": "consolidate", "text": "  ", "derived_from": [m1]}),
        json!({"op": "consolidate", "text": "x", "derived_from": [m1], "kind": "constraint"}),
    ] {
        let r = env
            .post("/v2/maintain", Some(&env.alice), Some("alpha"), body.clone())
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "body={body} => {}", r.text);
    }
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "consolidate", "text": "x", "derived_from": ["01ARZ3NDEKTSV4RRFFQ69G5FAV"]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);

    // capture inbox lifecycle
    let t_cap: i64 = 1_750_000_000_000_000_000;
    let post_capture = |body: Value| {
        let env = &env;
        async move { env.post("/v2/memories", Some(&env.alice), Some("alpha"), body).await }
    };
    let r = post_capture(json!({"text": "capture one", "capture": true, "ttl_days": 1, "now_ns": t_cap})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let cap1 = r.json["memory_id"].as_str().unwrap().to_string();
    assert_eq!(r.json["status"], "inbox");
    let r = post_capture(json!({"text": "capture two", "capture": true, "quarantine": true, "now_ns": t_cap})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let cap2 = r.json["memory_id"].as_str().unwrap().to_string();
    assert_eq!(r.json["status"], "quarantined");
    let r = post_capture(json!({"text": "capture three", "capture": true, "ttl_days": 1, "now_ns": t_cap})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let cap3 = r.json["memory_id"].as_str().unwrap().to_string();
    let r = post_capture(json!({"text": "capture four", "capture": true, "ttl_days": 1, "now_ns": t_cap})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let cap4 = r.json["memory_id"].as_str().unwrap().to_string();

    // captures hidden from default recall; visible with include_inbox
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "recent", "top_k": 50}),
        )
        .await;
    let ids = pipeline_item_ids(&r);
    for c in [&cap1, &cap2, &cap3, &cap4] {
        assert!(!ids.contains(c), "capture {c} leaked into default recall: {ids:?}");
    }
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "recent", "top_k": 50, "include_inbox": true}),
        )
        .await;
    let ids = pipeline_item_ids(&r);
    assert!(ids.contains(&cap1), "include_inbox should include capture: {ids:?}");

    // inbox listing
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "inbox", "now_ns": t_cap}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let items = r.json["items"].as_array().unwrap();
    let item = items.iter().find(|i| i["id"] == cap1.as_str()).expect("cap1 in inbox");
    assert_eq!(item["status"], "inbox");
    assert_eq!(item["text"], "capture one");
    assert_eq!(item["expired"], false);
    assert_eq!(item["expires_at_ns"], t_cap + DAY_NS);
    assert!(
        items
            .iter()
            .any(|i| i["id"] == cap2.as_str() && i["status"] == "quarantined")
    );

    // promote capture1 → fact (active, user_confirmed), recallable
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "promote", "ids": [cap1], "kind": "fact", "authority": "user_confirmed"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["promoted"][0], cap1.as_str());
    assert_eq!(r.json["count"], 1);
    let r = env
        .get(&format!("/v2/memories/{cap1}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.json["record"]["status"], "active");
    assert_eq!(r.json["record"]["kind"], "fact");
    assert_eq!(r.json["record"]["provenance"]["source"], "user_confirmed");
    assert_eq!(r.json["record"]["provenance"]["authority"], "user_confirmed");
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [cap1]}),
        )
        .await;
    assert!(
        pipeline_item_ids(&r).contains(&cap1),
        "promoted capture recallable: {}",
        r.text
    );

    // reject capture2 → rejected, never recalled
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "reject", "ids": [cap2], "reason": "spam"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["rejected"], 1);
    let r = env
        .get(&format!("/v2/memories/{cap2}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.json["record"]["status"], "rejected");
    let r = env
        .post(
            "/v2/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"mode": "ids", "ids": [cap2], "include_inbox": true}),
        )
        .await;
    assert!(pipeline_item_ids(&r).is_empty(), "rejected never recalled: {}", r.text);

    // promote capture3 as always constraint (user_confirmed authority) → shows in brief
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "promote", "ids": [cap3], "kind": "constraint", "tier": "always", "authority": "user_confirmed"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .get(&format!("/v2/memories/{cap3}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.json["record"]["kind"], "constraint");
    assert_eq!(r.json["record"]["tier"], "always");
    let r = env.post("/v2/brief", Some(&env.alice), Some("alpha"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        brief_item_ids(&r).contains(&cap3),
        "promoted constraint in brief: {}",
        r.text
    );

    // promote errors
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "promote", "ids": [m1], "kind": "fact"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "promote non-inbox → 400: {}", r.text);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "promote", "ids": ["01ARZ3NDEKTSV4RRFFQ69G5FAV"]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "promote", "ids": [cap4], "authority": "agent"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "promote", "ids": []}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // sweep_expired_inbox: not yet expired at t_cap → 0; expired at t_cap + 2d → cap4 purged
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "sweep_inbox", "now_ns": t_cap}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["swept"], 0);
    let r = env
        .get(&format!("/v2/memories/{cap4}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "sweep_inbox", "now_ns": t_cap + 2 * DAY_NS}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["swept"], 1);
    let r = env
        .get(&format!("/v2/memories/{cap4}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "expired capture purged: {}", r.text);

    // decay / reindex / migrate_info / unknown op
    let r = env
        .post("/v2/maintain", Some(&env.alice), Some("alpha"), json!({"op": "decay"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert!(r.json["anchor_ns"].is_i64());
    assert!(r.json["anchor_source"].is_string());
    assert!(r.json["memory_count"].is_u64());
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "reindex"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert!(r.json["processed"].is_u64());
    assert!(r.json["sense_index"].is_u64());
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "migrate_info"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["info"]["schema_version"], 2);
    assert_eq!(r.json["info"]["format"], 2);
    assert!(r.json["info"]["codec"].as_str().unwrap().contains("json-envelope-v2"));
    assert!(r.json["info"]["memory_count"].is_u64());
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "timeline_add", "name": "x", "unit": "bogus"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.alice),
            Some("alpha"),
            json!({"op": "timeline_add"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post("/v2/maintain", Some(&env.alice), Some("alpha"), json!({"op": "nope"}))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post("/v2/maintain", Some(&env.alice), Some("alpha"), json!([]))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // reader share: read ops allowed, write ops forbidden
    let r = env.share(&env.alice, "alpha", "user", "carol", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    for (op, extra) in [
        ("stats", json!({})),
        ("audit", json!({"limit": 5})),
        ("verify_audit", json!({})),
        ("inbox", json!({"now_ns": t_cap})),
        ("timelines", json!({})),
        ("migrate_info", json!({})),
    ] {
        let mut body = extra;
        body["op"] = json!(op);
        let r = env.post("/v2/maintain", Some(&env.carol), Some("alpha"), body).await;
        assert_eq!(r.status, StatusCode::OK, "reader maintain op={op}: {}", r.text);
    }
    for (op, extra) in [
        ("decay", json!({})),
        ("reindex", json!({})),
        ("promote", json!({"ids": [cap4]})),
        ("reject", json!({"ids": [cap4]})),
        ("sweep_inbox", json!({})),
        ("consolidate", json!({"text": "x", "derived_from": [m1]})),
        ("rollback_derived", json!({})),
        ("timeline_add", json!({"name": "reader-line", "unit": "custom"})),
    ] {
        let mut body = extra;
        body["op"] = json!(op);
        let r = env.post("/v2/maintain", Some(&env.carol), Some("alpha"), body).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "reader maintain op={op}: {}", r.text);
    }
    // reader cannot write / invalidate / delete via v2 but can read / recall / brief
    let r = env
        .post(
            "/v2/memories",
            Some(&env.carol),
            Some("alpha"),
            json!({"text": "reader write"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .post(
            &format!("/v2/memories/{m1}/invalidate"),
            Some(&env.carol),
            Some("alpha"),
            json!({"op": "supersede"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .delete(&format!("/v2/memories/{m1}"), Some(&env.carol), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .post(
            "/v2/recall",
            Some(&env.carol),
            Some("alpha"),
            json!({"mode": "recent", "top_k": 5}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.post("/v2/brief", Some(&env.carol), Some("alpha"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .get(&format!("/v2/memories/{m1}"), Some(&env.carol), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

// ── 9. HTTP v2: ACL roles / no-access 404 / recall quota ────

#[tokio::test]
async fn v2_acl_roles_no_access_and_recall_quota() {
    let env = Env::new();
    assert_eq!(
        env.create_project(&env.alice, "alpha", None).await.status,
        StatusCode::CREATED
    );
    let m1 = remember_v2(&env, &env.alice, "alpha", "acl seed memory").await;
    assert_eq!(
        env.share(&env.alice, "alpha", "user", "bob", "reader").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.share(&env.alice, "alpha", "user", "dave", "editor").await.status,
        StatusCode::OK
    );

    // reader bob: reads allowed, all writes denied
    let r = env
        .get(&format!("/v2/memories/{m1}"), Some(&env.bob), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post("/v2/recall", Some(&env.bob), Some("alpha"), json!({"mode": "recent"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.post("/v2/brief", Some(&env.bob), Some("alpha"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post("/v2/maintain", Some(&env.bob), Some("alpha"), json!({"op": "stats"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post("/v2/maintain", Some(&env.bob), Some("alpha"), json!({"op": "audit"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post(
            "/v2/memories",
            Some(&env.bob),
            Some("alpha"),
            json!({"text": "reader write"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .post(
            &format!("/v2/memories/{m1}/invalidate"),
            Some(&env.bob),
            Some("alpha"),
            json!({"op": "supersede"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .delete(&format!("/v2/memories/{m1}"), Some(&env.bob), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .post("/v2/maintain", Some(&env.bob), Some("alpha"), json!({"op": "decay"}))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.bob),
            Some("alpha"),
            json!({"op": "consolidate", "text": "x", "derived_from": [m1]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    // reader cannot see shares (project admin+)
    let r = env.get("/v1/projects/alpha/share", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);

    // editor dave: writes allowed; share management still admin+ (403)
    let r = env
        .post(
            "/v2/memories",
            Some(&env.dave),
            Some("alpha"),
            json!({"text": "editor write"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let m2 = r.json["memory_id"].as_str().unwrap().to_string();
    let r = env
        .post(
            &format!("/v2/memories/{m2}/invalidate"),
            Some(&env.dave),
            Some("alpha"),
            json!({"op": "supersede", "reason": "editor supersede"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .delete(&format!("/v2/memories/{m2}"), Some(&env.dave), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post("/v2/maintain", Some(&env.dave), Some("alpha"), json!({"op": "decay"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.dave),
            Some("alpha"),
            json!({"op": "timeline_add", "name": "dave-line", "unit": "custom"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.dave),
            Some("alpha"),
            json!({"op": "consolidate", "text": "editor derived", "derived_from": [m1]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let derived = r.json["memory_id"].as_str().unwrap().to_string();
    let r = env
        .post(
            "/v2/maintain",
            Some(&env.dave),
            Some("alpha"),
            json!({"op": "rollback_derived", "ids": [derived]}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["removed"], 1);
    let r = env.share(&env.dave, "alpha", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "editor cannot share: {}", r.text);

    // outsider zed: every /v2 endpoint → 404 (no project existence leak)
    let cases: Vec<(&str, String, Option<Value>)> = vec![
        ("POST", "/v2/memories".to_string(), Some(json!({"text": "zed write"}))),
        ("POST", "/v2/recall".to_string(), Some(json!({}))),
        ("POST", "/v2/brief".to_string(), Some(json!({}))),
        ("GET", format!("/v2/memories/{m1}"), None),
        (
            "POST",
            format!("/v2/memories/{m1}/invalidate"),
            Some(json!({"op": "supersede"})),
        ),
        ("DELETE", format!("/v2/memories/{m1}"), None),
        ("POST", "/v2/maintain".to_string(), Some(json!({"op": "stats"}))),
    ];
    for (method, uri, body) in &cases {
        let r = env
            .call_req(Env::req(method, uri, Some(&env.zed), Some("alpha"), body.clone()))
            .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "zed {method} {uri} => {}", r.text);
        assert!(r.is_error_envelope(), "{}", r.text);
        assert!(r.error().starts_with("project not found:"), "{}", r.text);
    }
    // data untouched by zed's denied attempts
    let r = env
        .get(&format!("/v2/memories/{m1}"), Some(&env.alice), Some("alpha"))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["record"]["content"]["events"][0]["what"], "acl seed memory");

    // missing / malformed x-project-id → 400
    let r = env
        .post("/v2/memories", Some(&env.alice), None, json!({"text": "no header"}))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let r = env
        .post(
            "/v2/memories",
            Some(&env.alice),
            Some("../x"),
            json!({"text": "bad header"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // recall/brief quota (per user/month): 2 calls allowed, third → 429 recall_quota_exceeded
    let env2 = Env::new();
    env2.set_user_limits("alice", 100, 2);
    assert_eq!(
        env2.create_project(&env2.alice, "alpha", None).await.status,
        StatusCode::CREATED
    );
    let _ = remember_v2(&env2, &env2.alice, "alpha", "quota seed").await;
    let r = env2
        .post("/v2/recall", Some(&env2.alice), Some("alpha"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env2
        .post("/v2/brief", Some(&env2.alice), Some("alpha"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env2
        .post("/v2/recall", Some(&env2.alice), Some("alpha"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);
    assert_eq!(r.code(), "recall_quota_exceeded");
    let r = env2
        .post("/v2/brief", Some(&env2.alice), Some("alpha"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);
    assert_eq!(r.code(), "recall_quota_exceeded");
    // non-recall v2 reads/writes still work after recall quota exhaustion
    let r = env2.get("/v2/memories", Some(&env2.alice), Some("alpha")).await;
    assert_eq!(
        r.status,
        StatusCode::METHOD_NOT_ALLOWED,
        "GET /v2/memories (collection) not a route"
    );
    let r = env2
        .post("/v2/maintain", Some(&env2.alice), Some("alpha"), json!({"op": "stats"}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

// ── 10. v2.1 license gating ─────────────────────────────────

fn assert_license_required(resp: &Resp, what: &str) {
    assert_eq!(resp.status, StatusCode::PAYMENT_REQUIRED, "{what} => {}", resp.text);
    assert!(resp.is_error_envelope(), "{what} => {}", resp.text);
    assert_eq!(resp.error(), "team_features_require_license", "{what} => {}", resp.text);
    assert_eq!(resp.code(), "license_required", "{what} => {}", resp.text);
}

fn assert_limit_exceeded(resp: &Resp, what: &str, kind: &str, max: u32, current: u32) {
    assert_eq!(resp.status, StatusCode::PAYMENT_REQUIRED, "{what} => {}", resp.text);
    assert!(resp.is_error_envelope(), "{what} => {}", resp.text);
    assert_eq!(resp.error(), "license_limit_exceeded", "{what} => {}", resp.text);
    assert_eq!(resp.code(), "license_limit_exceeded", "{what} => {}", resp.text);
    assert_eq!(
        resp.json["limit"],
        json!({"kind": kind, "max": max, "current": current}),
        "{what} => {}",
        resp.text
    );
}

#[tokio::test]
async fn license_required_gates_team_share_and_relationship_access() {
    // ── Phase 1: no license at all (legitimate community edition) ──
    let env = Env::without_license();
    // GET /v1/license requires auth.
    let r = env.get("/v1/license", None, None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    assert_eq!(r.code(), "unauthorized");
    let r = env.get("/v1/license", Some("tk_wrong"), None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    let r = env.get("/v1/license", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["plan"], "community");
    assert_eq!(r.json["valid"], true);
    assert_eq!(r.json["subject"], Value::Null);
    assert_eq!(r.json["expires_at"], Value::Null);
    assert_eq!(r.json["limits"], json!({"seats": 0, "teams": 0}));
    assert_eq!(
        r.json["features"],
        json!({"team": false, "sharing": false, "tenant_audit": false})
    );
    assert!(r.json.get("reason").is_none(), "{}", r.text);
    assert!(r.json.get("seats").is_none(), "HTTP shape nests limits: {}", r.text);
    assert!(r.json.get("teams").is_none(), "HTTP shape nests limits: {}", r.text);

    // /health keeps existing fields and adds edition.
    let r = env.get("/health", None, None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["status"], "ok");
    assert_eq!(r.json["service"], "taodb");
    assert_eq!(r.json["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(r.json["edition"], "community");

    // Team/share endpoints → 402 license_required, even for nonexistent resources
    // (license check precedes any team/project lookup, so nothing leaks).
    let gated: Vec<(&str, &str, Option<Value>)> = vec![
        ("POST", "/v1/teams", Some(json!({"team_id": "t1", "name": "Team One"}))),
        (
            "POST",
            "/v1/teams",
            Some(json!({"team_id": "missing-team", "name": "Nope"})),
        ),
        ("GET", "/v1/teams", None),
        ("GET", "/v1/teams/missing", None),
        ("DELETE", "/v1/teams/missing", None),
        ("GET", "/v1/teams/missing/members", None),
        (
            "POST",
            "/v1/teams/missing/members",
            Some(json!({"user_id": "bob", "role": "reader"})),
        ),
        ("DELETE", "/v1/teams/missing/members/bob", None),
        (
            "POST",
            "/v1/projects",
            Some(json!({"project_id": "team-proj", "name": "Team Proj", "team": "missing-team"})),
        ),
        (
            "POST",
            "/v1/projects",
            Some(json!({"project_id": "team-proj2", "name": "Team Proj 2", "team": "t1"})),
        ),
        (
            "POST",
            "/v1/projects/missing/share",
            Some(json!({"subject": "user", "id": "bob", "role": "reader"})),
        ),
        ("GET", "/v1/projects/missing/share", None),
        ("DELETE", "/v1/projects/missing/share/user/bob", None),
        (
            "POST",
            "/v1/projects/missing/share/user/bob",
            Some(json!({"role": "reader"})),
        ),
    ];
    for (method, uri, body) in &gated {
        let r = env
            .call_req(Env::req(method, uri, Some(&env.alice), None, body.clone()))
            .await;
        assert_license_required(&r, &format!("unlicensed {method} {uri}"));
        assert!(!r.text.to_lowercase().contains("missing"), "no lookup leak: {}", r.text);
    }
    // Auth precedes license: unauthenticated team calls remain 401, not 402.
    let r = env.get("/v1/teams", None, None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    let r = env.get("/v1/teams/t1", None, None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    // Denied calls created no teams, wrote no audit entries, and wrote no shared project.
    assert!(!env.dir.path().join("teams").join("t1.json").exists());
    assert!(!env.dir.path().join("teams").join("missing-team.json").exists());
    assert!(
        env.audit_actions().is_empty(),
        "denied team calls must not audit: {:?}",
        env.audit_actions()
    );
    assert!(env.tenants.get_project("alice", "team-proj").is_err());
    assert!(env.tenants.get_project("alice", "team-proj2").is_err());

    // Personal project creation is free (no team field persisted).
    let r = env.create_project(&env.alice, "alpha", None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["team"], Value::Null);
    assert_eq!(r.json["ok"], true);
    // Free personal endpoints: /v1/memories, /v1/recall, /v2/*, stats, list/get project.
    let r = env.ingest(&env.alice, "alpha", "community personal memory").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/stats", Some(&env.alice), Some("alpha")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env
        .post(
            "/v1/recall",
            Some(&env.alice),
            Some("alpha"),
            json!({"query": "personal"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let m = remember_v2(&env, &env.alice, "alpha", "community v2 memory").await;
    assert!(!m.is_empty());
    let r = env.post("/v2/recall", Some(&env.alice), Some("alpha"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/projects", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["count"], 1, "{}", r.text);
    assert_eq!(r.json["projects"][0]["project_id"], "alpha");
    let r = env.get("/v1/projects/alpha", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["role"], "owner");
    // Another user private project is still a plain 404 (no relationship, no license involved).
    assert_eq!(
        env.create_project(&env.bob, "bob-priv", None).await.status,
        StatusCode::CREATED
    );
    let r = env.get("/v1/projects/bob-priv", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    assert_eq!(r.code(), "not_found");

    // ── Phase 2: build real team/share relations while licensed, then remove the key ──
    env.install_license(&default_team_payload());
    assert_eq!(
        env.create_team(&env.alice, "t1", "Team One").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        env.add_member(&env.alice, "t1", "bob", "editor").await.status,
        StatusCode::OK
    );
    assert_eq!(
        env.create_team(&env.alice, "t2", "Team Two").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        env.add_member(&env.alice, "t2", "eve", "reader").await.status,
        StatusCode::OK
    );
    // alice creates team project "story" (owned by alice, team t1).
    let r = env.create_project(&env.alice, "story", Some("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["team"], "t1");
    // bob (team member) can access the team project while licensed.
    let r = env.get("/v1/projects/story", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["role"], "editor");
    // team share t2 → eve on story; user share alpha → zed.
    let r = env.share(&env.alice, "story", "team", "t2", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.share(&env.alice, "alpha", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        env.ingest(&env.alice, "story", "team story memory").await.status,
        StatusCode::OK
    );
    // eve via team share, zed via user share can access while licensed.
    let r = env.get("/v1/projects/story", Some(&env.eve), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/projects/alpha", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["role"], "reader");
    // With a license GET /v1/projects keeps listing owned + team + shared projects.
    let r = env.get("/v1/projects", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let roles = env.project_roles(&r);
    assert_eq!(
        roles.get("story").map(String::as_str),
        Some("editor"),
        "bob lists the team project while licensed: {:?}",
        roles
    );
    let r = env.get("/v1/projects", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let roles = env.project_roles(&r);
    assert_eq!(
        roles.get("alpha").map(String::as_str),
        Some("reader"),
        "zed lists the shared project while licensed: {:?}",
        roles
    );

    // Remove the license file (hot reload, no restart): data stays on disk, features fall back.
    env.remove_license();
    let r = env.get("/v1/license", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["plan"], "community");
    assert_eq!(r.json["valid"], true, "no key = legitimate community");
    assert_eq!(
        r.json["features"],
        json!({"team": false, "sharing": false, "tenant_audit": false})
    );
    let r = env.get("/health", None, None).await;
    assert_eq!(r.json["status"], "ok");
    assert_eq!(r.json["edition"], "community");
    // All team/share routes → 402 again, before any lookup (existing teams hidden).
    for (method, uri, body) in [
        ("GET", "/v1/teams", None),
        ("GET", "/v1/teams/t1", None),
        ("DELETE", "/v1/teams/t1", None),
        ("GET", "/v1/teams/t1/members", None),
        (
            "POST",
            "/v1/teams/t1/members",
            Some(json!({"user_id": "carol", "role": "reader"})),
        ),
        ("DELETE", "/v1/teams/t1/members/bob", None),
        ("GET", "/v1/projects/story/share", None),
        (
            "POST",
            "/v1/projects/alpha/share",
            Some(json!({"subject": "user", "id": "frank", "role": "reader"})),
        ),
        ("DELETE", "/v1/projects/alpha/share/user/zed", None),
        (
            "POST",
            "/v1/projects",
            Some(json!({"project_id": "story2", "name": "Story 2", "team": "t1"})),
        ),
    ] {
        let r = env.call_req(Env::req(method, uri, Some(&env.alice), None, body)).await;
        assert_license_required(&r, &format!("license revoked {method} {uri}"));
    }
    // Team data, project data, and audit log were not deleted by license removal.
    assert!(env.dir.path().join("teams").join("t1.json").is_file());
    assert!(env.dir.path().join("teams").join("t2.json").is_file());
    assert!(env.dir.path().join("audit").join("tenant.jsonl").is_file());
    assert!(env.tenants.get_project("alice", "story").is_ok());
    let team = env.tenants.get_team("t1").unwrap();
    assert_eq!(team.members.len(), 2);
    // GET /v1/projects without a license lists only own projects.
    let r = env.get("/v1/projects", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let roles = env.project_roles(&r);
    assert_eq!(roles.len(), 1, "only bob own project listed: {:?}", roles);
    assert_eq!(roles.get("bob-priv").map(String::as_str), Some("owner"));
    assert!(
        !roles.contains_key("story"),
        "bob team project hidden without license: {}",
        r.text
    );
    let r = env.get("/v1/projects", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        r.json["count"], 0,
        "zed shared project hidden without license: {}",
        r.text
    );
    assert_eq!(
        env.create_project(&env.bob, "bob-own", None).await.status,
        StatusCode::CREATED
    );
    let r = env.get("/v1/projects", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let roles = env.project_roles(&r);
    assert_eq!(roles.len(), 2, "only own projects listed: {:?}", roles);
    assert_eq!(roles.get("bob-own").map(String::as_str), Some("owner"));
    assert_eq!(roles.get("bob-priv").map(String::as_str), Some("owner"));
    assert!(!roles.contains_key("story"), "{}", r.text);
    // The owner still sees own projects (including own team-owned project) and can use them.
    let r = env.get("/v1/projects/story", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "own project stays free: {}", r.text);
    assert_eq!(r.json["role"], "owner");
    let r = env.get("/v1/projects", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let roles = env.project_roles(&r);
    assert_eq!(roles.get("alpha").map(String::as_str), Some("owner"));
    assert_eq!(roles.get("story").map(String::as_str), Some("owner"));
    assert_eq!(roles.len(), 2, "alice sees own projects only: {:?}", roles);
    // Relationship-based access (team for bob, user share for zed) → 402 on project endpoints.
    for (method, uri, body) in [
        ("GET", "/v1/projects/story", None),
        ("GET", "/v1/stats", None),
        ("POST", "/v1/memories", Some(json!({"text": "should be blocked"}))),
        ("POST", "/v2/recall", Some(json!({}))),
    ] {
        let r = env
            .call_req(Env::req(method, uri, Some(&env.bob), Some("story"), body))
            .await;
        assert_license_required(&r, &format!("bob relation access {method} {uri}"));
    }
    let r = env.get("/v1/projects/alpha", Some(&env.zed), None).await;
    assert_license_required(&r, "zed shared project GET");
    let r = env
        .post(
            "/v1/memories",
            Some(&env.zed),
            Some("alpha"),
            json!({"text": "zed blocked"}),
        )
        .await;
    assert_license_required(&r, "zed shared project ingest");
    // A stranger with no relationship still gets 404 (no team/project existence leak).
    let r = env.get("/v1/projects/story", Some(&env.carol), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    // Own project stays fully usable for bob without a license.
    let r = env.get("/v1/projects/bob-own", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.ingest(&env.bob, "bob-own", "bob own memory").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // Re-activate a license: access returns immediately (hot reload), data survived.
    env.install_license(&default_team_payload());
    let r = env.get("/v1/projects/story", Some(&env.bob), None).await;
    assert_eq!(r.status, StatusCode::OK, "renewal restores team access: {}", r.text);
    let r = env.get("/v1/projects/alpha", Some(&env.zed), None).await;
    assert_eq!(r.status, StatusCode::OK, "renewal restores share access: {}", r.text);
    let r = env.get("/v1/teams/t1", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/teams", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["count"], 2, "{}", r.text);
    let r = env.post("/v2/recall", Some(&env.bob), Some("story"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        !pipeline_item_ids(&r).is_empty(),
        "team memory survives license removal + renewal: {}",
        r.text
    );
}

#[tokio::test]
async fn team_license_limits_teams_and_seats_and_share_flows() {
    let env = Env::with_license_payload(&Payload::team("Limit Co", Some(2), Some(2), 1_700_000_000, None));
    // /v1/license reports the team license with nested limits and all features.
    let r = env.get("/v1/license", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["plan"], "team");
    assert_eq!(r.json["valid"], true);
    assert_eq!(r.json["subject"], "Limit Co");
    assert_eq!(r.json["expires_at"], Value::Null);
    assert_eq!(r.json["limits"], json!({"seats": 2, "teams": 2}));
    assert_eq!(
        r.json["features"],
        json!({"team": true, "sharing": true, "tenant_audit": true})
    );
    assert!(r.json.get("reason").is_none(), "{}", r.text);
    assert!(r.json.get("seats").is_none(), "HTTP shape nests limits: {}", r.text);
    assert!(r.json.get("teams").is_none(), "HTTP shape nests limits: {}", r.text);
    let r = env.get("/health", None, None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["status"], "ok");
    assert_eq!(r.json["edition"], "team");

    // teams limit = 2 across the data root.
    assert_eq!(
        env.create_team(&env.alice, "t1", "Team One").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        env.create_team(&env.alice, "t2", "Team Two").await.status,
        StatusCode::CREATED
    );
    let r = env.create_team(&env.alice, "t3", "Team Three").await;
    assert_limit_exceeded(&r, "third team", "teams", 2, 2);
    assert!(
        !env.dir.path().join("teams").join("t3.json").exists(),
        "team beyond the limit must not be created"
    );
    let creates = env.audit().into_iter().filter(|e| e.action == "team.create").count();
    assert_eq!(creates, 2, "only the two allowed teams were audited");

    // seats limit = 2 per team (owner included, single-team scope).
    let r = env.add_member(&env.alice, "t1", "bob", "editor").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.add_member(&env.alice, "t1", "carol", "reader").await;
    assert_limit_exceeded(&r, "third member in t1", "seats", 2, 2);
    let team = env.tenants.get_team("t1").unwrap();
    assert_eq!(team.members.len(), 2, "carol must not be added beyond the seat cap");
    // Updating an existing member at the cap is allowed (no new seat consumed).
    let r = env.add_member(&env.alice, "t1", "bob", "admin").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["member"]["role"], "admin");
    // Seats are per team: t2 (alice owner + carol) fits even though t1 is full.
    let r = env.add_member(&env.alice, "t2", "carol", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "per-team seats reset for t2: {}", r.text);
    let r = env.add_member(&env.alice, "t2", "dave", "reader").await;
    assert_limit_exceeded(&r, "third member in t2", "seats", 2, 2);
    // Removing a member frees a seat.
    let r = env.delete("/v1/teams/t1/members/bob", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.add_member(&env.alice, "t1", "carol", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "seat freed by removal: {}", r.text);
    // Deleting a team frees a team slot.
    let r = env.delete("/v1/teams/t2", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.create_team(&env.alice, "t3", "Team Three").await;
    assert_eq!(r.status, StatusCode::CREATED, "team slot freed by delete: {}", r.text);
    // Deleting a team also frees its seats for the removed team only; t1 unaffected.
    let r = env.add_member(&env.alice, "t3", "dave", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // Team project + share flows work under a team license.
    let r = env.create_project(&env.alice, "story", Some("t1")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let r = env.share(&env.alice, "story", "user", "zed", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/projects/story/share", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["count"], 1, "{}", r.text);
    let r = env
        .delete("/v1/projects/story/share/user/zed", Some(&env.alice), None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["shared_with"].as_array().unwrap().len(), 0, "{}", r.text);
    let r = env.get("/v1/projects/story", Some(&env.zed), None).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "revoked share loses access: {}",
        r.text
    );

    // Enterprise without explicit caps: unlimited teams and seats.
    let ent = Env::with_license_payload(&Payload::enterprise("Big Ent", None, None, 1_700_000_000, None));
    let r = ent.get("/v1/license", Some(&ent.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["plan"], "enterprise");
    assert_eq!(r.json["valid"], true);
    assert_eq!(r.json["subject"], "Big Ent");
    assert_eq!(r.json["limits"], json!({"seats": null, "teams": null}));
    assert_eq!(
        r.json["features"],
        json!({"team": true, "sharing": true, "tenant_audit": true})
    );
    let r = ent.get("/health", None, None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["edition"], "enterprise");
    // 12 teams exceeds the team-plan default (10): enterprise has no team cap.
    for i in 0..12 {
        let r = ent
            .create_team(&ent.alice, &format!("ent-team-{i}"), &format!("Ent {i}"))
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "enterprise team {i}: {}", r.text);
    }
    let r = ent.get("/v1/teams", Some(&ent.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["count"], 12, "{}", r.text);
    // Unlimited seats: adding a member is never capped by the team-plan default (25).
    let r = ent.add_member(&ent.alice, "ent-team-0", "bob", "reader").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let team = ent.tenants.get_team("ent-team-0").unwrap();
    assert_eq!(team.members.len(), 2);
}

#[tokio::test]
async fn expired_and_invalid_license_fall_back_to_community() {
    // Expired team license (expires_at=1 is in the past).
    let expired = Payload::team("Expired Co", Some(5), Some(3), 1, Some(1));
    let env = Env::with_license_payload(&expired);
    let r = env.get("/v1/license", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "expired license must not 500: {}", r.text);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["plan"], "community");
    assert_eq!(r.json["valid"], false);
    assert_eq!(r.json["reason"], "expired");
    assert_eq!(r.json["subject"], Value::Null);
    assert_eq!(r.json["expires_at"], Value::Null);
    assert_eq!(r.json["limits"], json!({"seats": 0, "teams": 0}));
    assert_eq!(
        r.json["features"],
        json!({"team": false, "sharing": false, "tenant_audit": false})
    );
    let r = env.get("/health", None, None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["status"], "ok");
    assert_eq!(r.json["edition"], "community");
    // Team operations → 402 license_required (not 500).
    let r = env.create_team(&env.alice, "t1", "Team One").await;
    assert_license_required(&r, "expired license create team");
    let r = env.get("/v1/teams", Some(&env.alice), None).await;
    assert_license_required(&r, "expired license list teams");
    let r = env.create_project(&env.alice, "team-proj", Some("t1")).await;
    assert_license_required(&r, "expired license team project");
    // Share gate runs before project lookup: missing project is still 402, not 404.
    let r = env.share(&env.alice, "alpha", "user", "bob", "reader").await;
    assert_license_required(&r, "expired license share missing project");
    // Personal project + memory endpoints stay free.
    let r = env.create_project(&env.alice, "alpha", None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let r = env.ingest(&env.alice, "alpha", "expired license personal memory").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = env.get("/v1/projects", Some(&env.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["count"], 1, "{}", r.text);

    // Tampered license file: community/valid=false/reason=invalid_signature, still no 500.
    let env2 = Env::new(); // starts with a valid team license
    let key = std::fs::read_to_string(env2.dir.path().join("license.key")).unwrap();
    let trimmed = key.trim();
    let parts: Vec<&str> = trimmed.split('.').collect();
    let flipped = if parts[2].starts_with("0") { "1" } else { "0" };
    let tampered = format!("{}.{}.{}{}", parts[0], parts[1], flipped, &parts[2][1..]);
    env2.install_raw_license(&format!("{tampered}\n"));
    let r = env2.get("/v1/license", Some(&env2.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["plan"], "community");
    assert_eq!(r.json["valid"], false);
    assert_eq!(r.json["reason"], "invalid_signature");
    assert_eq!(
        r.json["features"],
        json!({"team": false, "sharing": false, "tenant_audit": false})
    );
    let r = env2.create_team(&env2.alice, "t1", "Team One").await;
    assert_license_required(&r, "tampered license create team");
    // Malformed key file → reason=malformed_key, exit-200 license endpoint.
    env2.install_raw_license("garbage\n");
    let r = env2.get("/v1/license", Some(&env2.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["plan"], "community");
    assert_eq!(r.json["valid"], false);
    assert_eq!(r.json["reason"], "malformed_key");
    // Restoring a valid key takes effect immediately (hot reload), no restart.
    env2.install_license(&default_team_payload());
    let r = env2.get("/v1/license", Some(&env2.alice), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["plan"], "team");
    assert_eq!(r.json["valid"], true);
    let r = env2.create_team(&env2.alice, "t1", "Team One").await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
}
