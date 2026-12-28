//! Daemon + UDS client integration tests (v2.0 contract §9).
//!
//! Each test starts a real daemon (`daemon::run_daemon`) on a tempdir socket, drives it
//! through the synchronous `DaemonClient` (and raw sockets for malformed protocol cases),
//! then shuts it down through `op=shutdown`.
//!
//! The `call_tool` / maintain tests exercise the daemon's cached `TaodbMcp` (v2 tool
//! surface) end to end: remember → recall → brief → get → invalidate → forget,
//! maintain audit/decay/inbox, per-(user,project) isolation, concurrent connections.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener as StdUnixListener, UnixStream as StdUnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use taodb::client::DaemonClient;
use tempdir::TempDir;

const USER: &str = "daemon_tester";
const PROJECT: &str = "daemon_project";
const READY_TIMEOUT: Duration = Duration::from_secs(20);

struct RunningDaemon {
    dir: TempDir,
    socket: PathBuf,
    handle: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl RunningDaemon {
    fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }
}

/// Start a daemon (mode 0600) on a fresh tempdir, wait for readiness, return its handle.
async fn start_daemon() -> RunningDaemon {
    let dir = TempDir::new("taodb-daemon-test").expect("tempdir");
    let socket = dir.path().join("taodb.sock");
    let data = dir.path().join("data");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let data_for_daemon = data.clone();
    let socket_for_daemon = socket.clone();
    let handle =
        tokio::spawn(async move { taodb::daemon::run_daemon(data_for_daemon, socket_for_daemon, Some(tx)).await });
    tokio::time::timeout(READY_TIMEOUT, rx)
        .await
        .expect("daemon ready timeout")
        .expect("daemon readiness channel closed (startup failed)");
    RunningDaemon { dir, socket, handle }
}

/// Send `op=shutdown`, assert the graceful shutdown contract, and wait for the daemon task.
async fn shutdown_daemon(mut daemon: RunningDaemon, client: &DaemonClient) {
    let res = client.shutdown().expect("shutdown request");
    assert_eq!(res["ok"], json!(true), "shutdown result: {res}");
    assert_eq!(res["shutting_down"], json!(true));
    assert_eq!(res["version"], json!(env!("CARGO_PKG_VERSION")));
    let joined = tokio::time::timeout(READY_TIMEOUT, &mut daemon.handle)
        .await
        .expect("daemon exit timeout");
    let res = joined.expect("daemon task join");
    res.expect("daemon returned an error on shutdown");
    assert!(
        !daemon.socket.exists(),
        "socket file must be removed after graceful shutdown"
    );
    // After shutdown the daemon no longer accepts connections.
    assert!(
        DaemonClient::connect(&daemon.socket).is_err(),
        "connect must fail after daemon shutdown"
    );
}

/// Raw socket connection that can issue several requests sequentially (tests framing and
/// error recovery on a single connection).
struct RawConn {
    stream: StdUnixStream,
}

impl RawConn {
    fn connect(socket: &Path) -> Self {
        let stream = StdUnixStream::connect(socket).expect("raw connect");
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
        Self { stream }
    }

    fn send(&mut self, line: &str) -> Value {
        self.stream.write_all(line.as_bytes()).expect("raw write");
        self.stream.write_all(b"\n").expect("raw newline");
        self.stream.flush().expect("raw flush");
        let mut reader = BufReader::new(&self.stream);
        let mut buf = String::new();
        let n = reader.read_line(&mut buf).expect("raw read");
        assert!(n > 0, "daemon closed connection without response");
        serde_json::from_str(buf.trim_end()).unwrap_or_else(|e| panic!("daemon returned invalid JSON: {e}: {buf:?}"))
    }
}

fn wallclock_now_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before unix epoch")
        .as_nanos() as i64
}

fn record_text(rec: &Value) -> String {
    for path in [
        rec.get("text"),
        rec.get("content").and_then(|c| c.get("text")),
        rec.get("memory").and_then(|c| c.get("text")),
    ] {
        if let Some(Value::String(s)) = path
            && !s.is_empty()
        {
            return s.clone();
        }
    }
    String::new()
}

// ───────────────────────────── daemon lifecycle / protocol ─────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ping_reports_version_and_socket_is_0600_then_shutdown_cleans_up() {
    let daemon = start_daemon().await;
    // Data dir is created by the daemon.
    assert!(daemon.data_dir().is_dir(), "data dir should exist");
    // Socket is a Unix socket with mode 0600.
    let meta = std::fs::symlink_metadata(&daemon.socket).expect("socket metadata");
    assert!(meta.file_type().is_socket(), "socket path must be a Unix socket");
    assert_eq!(
        meta.permissions().mode() & 0o777,
        0o600,
        "daemon socket must be 0600 by default"
    );

    let client = DaemonClient::connect(&daemon.socket).expect("client connect");
    assert_eq!(client.socket_path(), daemon.socket.as_path());
    let pong = client.ping().expect("ping");
    assert_eq!(pong["ok"], json!(true));
    assert_eq!(pong["version"], json!("2.1.0"), "ping version: {pong}");
    assert_eq!(pong["version"], json!(env!("CARGO_PKG_VERSION")));
    assert!(
        pong["connections"].as_u64().unwrap_or(0) >= 1,
        "ping must count the current connection: {pong}"
    );
    assert_eq!(pong["data_dir"], json!(daemon.data_dir().display().to_string()));
    assert_eq!(pong["socket"], json!(daemon.socket.display().to_string()));
    let ops = pong["maintain_ops"].as_array().expect("maintain_ops");
    for required in [
        "stats",
        "decay",
        "reindex",
        "audit",
        "verify_audit",
        "migrate_info",
        "sweep_inbox",
        "inbox",
    ] {
        assert!(
            ops.iter().any(|o| o == &json!(required)),
            "ping maintain_ops must include {required}: {ops:?}"
        );
    }

    // Short-lived per-request connections: a second request still works and totals rise.
    let pong2 = client.ping().expect("second ping");
    assert_eq!(pong2["ok"], json!(true));
    assert!(
        pong2["total_connections"].as_u64().unwrap() > pong["total_connections"].as_u64().unwrap(),
        "each client request uses a fresh connection: {pong} -> {pong2}"
    );

    shutdown_daemon(daemon, &client).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn socket_mode_can_be_overridden() {
    let dir = TempDir::new("taodb-daemon-mode").expect("tempdir");
    let socket = dir.path().join("mode.sock");
    let data = dir.path().join("data");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let data_for_daemon = data.clone();
    let socket_for_daemon = socket.clone();
    let handle = tokio::spawn(async move {
        taodb::daemon::run_daemon_with_mode(data_for_daemon, socket_for_daemon, 0o640, Some(tx)).await
    });
    tokio::time::timeout(READY_TIMEOUT, rx)
        .await
        .expect("ready timeout")
        .expect("ready channel");
    let mode = std::fs::symlink_metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o640, "explicit socket mode must be applied");
    let client = DaemonClient::connect(&socket).expect("connect");
    let res = client.shutdown().expect("shutdown");
    assert_eq!(res["shutting_down"], json!(true));
    handle.await.expect("join").expect("daemon result");
    assert!(!socket.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_socket_is_replaced_and_non_socket_path_is_refused() {
    let dir = TempDir::new("taodb-daemon-stale").expect("tempdir");
    let data = dir.path().join("data");
    let socket = dir.path().join("stale.sock");
    // Simulate a crashed daemon: bind then drop the listener, leaving the socket file.
    {
        let listener = StdUnixListener::bind(&socket).expect("bind stale socket");
        drop(listener);
    }
    let stale_meta = std::fs::symlink_metadata(&socket).expect("stale metadata");
    assert!(
        stale_meta.file_type().is_socket(),
        "precondition: stale path must be a socket"
    );

    let (tx, rx) = tokio::sync::oneshot::channel();
    let data_for_daemon = data.clone();
    let socket_for_daemon = socket.clone();
    let handle =
        tokio::spawn(async move { taodb::daemon::run_daemon(data_for_daemon, socket_for_daemon, Some(tx)).await });
    tokio::time::timeout(READY_TIMEOUT, rx)
        .await
        .expect("daemon should replace a stale socket and become ready")
        .expect("ready channel");
    let client = DaemonClient::connect(&socket).expect("connect after stale replacement");
    assert_eq!(client.ping().expect("ping")["ok"], json!(true));
    let res = client.shutdown().expect("shutdown");
    assert_eq!(res["shutting_down"], json!(true));
    handle.await.expect("join").expect("daemon result");
    assert!(!socket.exists());

    // A regular file at the socket path is refused and never deleted.
    let regular = dir.path().join("regular.sock");
    std::fs::write(&regular, b"do not delete me").expect("write regular file");
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        taodb::daemon::run_daemon(data.clone(), regular.clone(), None),
    )
    .await
    .expect("daemon must fail fast on a non-socket path");
    let err = result.expect_err("daemon must refuse to overwrite a non-socket file");
    assert!(err.to_string().contains("not a Unix socket"), "{err}");
    assert_eq!(std::fs::read(&regular).unwrap(), b"do not delete me");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_daemon_on_live_socket_is_refused_and_first_stays_healthy() {
    let daemon = start_daemon().await;
    let client = DaemonClient::connect(&daemon.socket).expect("connect");
    let other_data = daemon.dir.path().join("data2");
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        taodb::daemon::run_daemon(other_data, daemon.socket.clone(), None),
    )
    .await
    .expect("second daemon must fail fast");
    let err = result.expect_err("second daemon must not replace a live socket");
    assert!(err.to_string().contains("already running"), "{err}");
    // The first daemon is untouched.
    assert_eq!(client.ping().expect("ping")["ok"], json!(true));
    // Socket mode is still 0600 (not recreated).
    let mode = std::fs::symlink_metadata(&daemon.socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    shutdown_daemon(daemon, &client).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_unknown_and_invalid_requests_return_errors_and_connection_recovers() {
    let daemon = start_daemon().await;
    let mut conn = RawConn::connect(&daemon.socket);

    // 1. Invalid JSON -> invalid_request with id 0; connection stays usable.
    let resp = conn.send("{this is not json");
    assert_eq!(resp["ok"], json!(false), "{resp}");
    assert_eq!(resp["code"], json!("invalid_request"));
    assert!(resp["id"].is_u64(), "error response still carries an id: {resp}");
    assert!(resp["error"].as_str().unwrap_or("").contains("invalid JSON"), "{resp}");

    // 2. Unknown op -> unknown_op echoing the request id.
    let resp = conn.send(r#"{"id":5,"op":"bogus"}"#);
    assert_eq!(resp["id"], json!(5));
    assert_eq!(resp["ok"], json!(false));
    assert_eq!(resp["code"], json!("unknown_op"));
    assert!(resp["error"].as_str().unwrap_or("").contains("unknown op"), "{resp}");

    // 3. Missing op -> invalid_request.
    let resp = conn.send(r#"{"id":6}"#);
    assert_eq!(resp["id"], json!(6));
    assert_eq!(resp["ok"], json!(false));
    assert_eq!(resp["code"], json!("invalid_request"));

    // 4. Missing id -> invalid_request.
    let resp = conn.send(r#"{"op":"ping"}"#);
    assert_eq!(resp["ok"], json!(false));
    assert_eq!(resp["code"], json!("invalid_request"));

    // 5. Non-object JSON -> invalid_request.
    let resp = conn.send("[1,2,3]");
    assert_eq!(resp["ok"], json!(false));
    assert_eq!(resp["code"], json!("invalid_request"));

    // 6. call_tool without a tool name / with non-object args.
    let resp = conn.send(r#"{"id":7,"op":"call_tool","args":{}}"#);
    assert_eq!(resp["id"], json!(7));
    assert_eq!(resp["code"], json!("invalid_request"));
    let resp = conn.send(r#"{"id":8,"op":"call_tool","tool":"taodb_recall","args":[1]}"#);
    assert_eq!(resp["id"], json!(8));
    assert_eq!(resp["code"], json!("invalid_request"));

    // 7. maintain with unknown op / malformed body.
    let resp = conn.send(r#"{"id":9,"op":"maintain","maintain":{"op":"bogus"}}"#);
    assert_eq!(resp["id"], json!(9));
    assert_eq!(resp["code"], json!("unknown_maintain_op"));
    assert!(resp["error"].as_str().unwrap_or("").contains("bogus"), "{resp}");
    let resp = conn.send(r#"{"id":10,"op":"maintain"}"#);
    assert_eq!(resp["id"], json!(10));
    assert_eq!(resp["code"], json!("invalid_request"));

    // 8. The same connection is still healthy after all those errors.
    let resp = conn.send(r#"{"id":11,"op":"ping"}"#);
    assert_eq!(resp["id"], json!(11));
    assert_eq!(resp["ok"], json!(true));
    assert_eq!(resp["result"]["ok"], json!(true));
    assert_eq!(resp["result"]["version"], json!("2.1.0"));

    // 9. Blank lines are ignored (no response); a following valid request still works.
    conn.stream.write_all(b"\n").expect("write blank line");
    conn.stream.flush().expect("flush");
    let resp = conn.send(r#"{"id":12,"op":"ping"}"#);
    assert_eq!(resp["id"], json!(12));
    assert_eq!(resp["ok"], json!(true));

    // 10. Unknown tool call is a tool error, not a protocol error.
    let resp = conn.send(r#"{"id":13,"op":"call_tool","tool":"taodb_no_such_tool","args":{}}"#);
    assert_eq!(resp["id"], json!(13));
    assert_eq!(resp["ok"], json!(false));
    assert_eq!(resp["code"], json!("unknown_tool"), "{resp}");
    assert!(
        resp["error"].as_str().unwrap_or("").starts_with("unknown tool"),
        "exact MCP unknown-tool text expected: {resp}"
    );

    // 11. Unknown project against the real MCP path: invalid ids surface as invalid_request.
    let resp = conn.send(r#"{"id":14,"op":"call_tool","user":"../evil","project":"p","tool":"taodb_stats","args":{}}"#);
    assert_eq!(resp["id"], json!(14));
    assert_eq!(resp["ok"], json!(false));
    assert_eq!(resp["code"], json!("invalid_request"), "{resp}");

    let client = DaemonClient::connect(&daemon.socket).expect("connect");
    shutdown_daemon(daemon, &client).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_open_connections_can_interleave_requests() {
    let daemon = start_daemon().await;
    let mut a = RawConn::connect(&daemon.socket);
    let mut b = RawConn::connect(&daemon.socket);
    let ra = a.send(r#"{"id":1,"op":"ping"}"#);
    assert_eq!(ra["ok"], json!(true));
    let rb = b.send(r#"{"id":2,"op":"ping"}"#);
    assert_eq!(rb["ok"], json!(true));
    // Both connections are still open and independently usable.
    let ra2 = a.send(r#"{"id":3,"op":"ping"}"#);
    assert_eq!(ra2["id"], json!(3));
    let rb2 = b.send(r#"{"id":4,"op":"ping"}"#);
    assert_eq!(rb2["id"], json!(4));
    // Ping sees at least the two open connections.
    assert!(
        rb2["result"]["connections"].as_u64().unwrap_or(0) >= 2,
        "connections should count both open raw connections: {rb2}"
    );
    let client = DaemonClient::connect(&daemon.socket).expect("connect");
    shutdown_daemon(daemon, &client).await;
}

#[test]
fn client_times_out_when_peer_never_answers() {
    let dir = TempDir::new("taodb-daemon-timeout").expect("tempdir");
    let socket = dir.path().join("silent.sock");
    let listener = StdUnixListener::bind(&socket).expect("bind silent server");
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept probe");
        let mut buf = [0u8; 256];
        let _ = stream.read(&mut buf); // consume the connect-probe EOF
        std::thread::sleep(Duration::from_millis(800));
        drop(stream);
    });
    // connect() probes the socket; the probe is accepted by the fake server.
    let client = DaemonClient::connect(&socket)
        .expect("connect")
        .with_timeout(Duration::from_millis(120));
    let started = std::time::Instant::now();
    let err = client.ping().expect_err("ping must time out against a silent peer");
    assert!(err.contains("timed out"), "expected timeout error, got: {err}");
    assert!(
        started.elapsed() < Duration::from_millis(700),
        "client must honor its short timeout (elapsed {:?})",
        started.elapsed()
    );
    handle.join().expect("fake server thread");
}

// ───────────────────────────── call_tool through the daemon ─────────────────────────────

/// Read `id` from a `taodb_get` response (records array).
fn get_record<'a>(got: &'a Value, id: &str) -> Option<&'a Value> {
    got["records"].as_array()?.iter().find(|r| r["id"].as_str() == Some(id))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn call_tool_roundtrip_remember_recall_brief_get_invalidate_forget() {
    let daemon = start_daemon().await;
    let client = DaemonClient::connect(&daemon.socket).expect("connect");

    // remember: narrative memory in container 第152回.
    let mem = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_remember",
            json!({
                "text": "林墨在雨夜抵达渡口，灯笼在风里摇晃。",
                "memory_type": "narrative",
                "containers": ["第152回"],
            }),
        )
        .expect("remember narrative");
    let id = mem["memory_id"].as_str().expect("memory_id").to_string();
    assert!(!id.is_empty());
    assert_eq!(mem["kind"], json!("event"));
    assert_eq!(mem["status"], json!("active"));
    assert_eq!(mem["revision"], json!(1));
    assert_eq!(mem["memory_type"], json!("narrative"));

    // recall: the new memory is returned by the unified recall tool.
    let recalled = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_recall",
            json!({"query": "渡口", "containers": ["第152回"], "top_k": 10}),
        )
        .expect("recall");
    let memories = recalled["memories"].as_array().expect("memories array");
    assert!(
        memories.iter().any(|m| m["id"].as_str() == Some(id.as_str())),
        "recall must include the remembered id {id}: {recalled}"
    );

    // remember: constraint with confirmed authority + always tier, so it must appear in brief.
    let cons = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_remember",
            json!({
                "text": "任何角色不得使用现代词汇。",
                "memory_type": "constraint",
                "kind": "constraint",
                "tier": "always",
                "provenance": {"source": "user_confirmed", "authority": "user_confirmed"},
            }),
        )
        .expect("remember constraint");
    let cid = cons["memory_id"].as_str().expect("constraint memory_id").to_string();
    assert_eq!(cons["kind"], json!("constraint"));
    assert_eq!(cons["tier"], json!("always"));

    // brief: always-tier constraint appears in the rendered brief and items.
    let brief = client
        .call_tool(USER, PROJECT, "taodb_brief", json!({"token_budget": 600}))
        .expect("brief");
    let brief_text = brief["brief"].as_str().expect("brief text");
    assert!(brief_text.contains("# Constraints brief"), "brief: {brief_text}");
    assert!(
        brief_text.contains(&cid),
        "always constraint {cid} must be rendered in brief: {brief_text}"
    );
    let items = brief["items"].as_array().expect("brief items");
    assert!(
        items.iter().any(|i| i["id"].as_str() == Some(cid.as_str())),
        "brief items must include {cid}: {brief}"
    );
    assert_eq!(brief["counts"]["always"].as_u64(), Some(1), "counts: {brief}");

    // get: envelope view with content; missing ids are reported explicitly.
    let missing_id = "01JNONEXISTENT0000000000000";
    let got = client
        .call_tool(USER, PROJECT, "taodb_get", json!({"ids": [id, missing_id]}))
        .expect("get");
    let rec = get_record(&got, &id).unwrap_or_else(|| panic!("get must return record {id}: {got}"));
    assert!(
        record_text(rec).contains("林墨"),
        "get record must include content text: {got}"
    );
    assert_eq!(rec["kind"], json!("event"));
    assert!(
        got["missing"]
            .as_array()
            .map(|m| m.iter().any(|x| x.as_str() == Some(missing_id)))
            .unwrap_or(false),
        "get must list missing ids: {got}"
    );

    // invalidate op=supersede: supersession record created, target excluded by default recall.
    let inv = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_invalidate",
            json!({"op": "supersede", "memory_id": id, "reason": "daemon test supersede"}),
        )
        .expect("invalidate supersede");
    let sup_id = inv["supersession_id"].as_str().expect("supersession_id").to_string();
    assert!(!sup_id.is_empty());
    assert_eq!(inv["supersedes"], json!(id));
    let recalled2 = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_recall",
            json!({"containers": ["第152回"], "top_k": 10}),
        )
        .expect("recall after supersede");
    let memories2 = recalled2["memories"].as_array().expect("memories array");
    assert!(
        !memories2.iter().any(|m| m["id"].as_str() == Some(id.as_str())),
        "superseded target must be excluded by default recall: {recalled2}"
    );
    // include_superseded=true exposes the history (target and/or supersession record).
    let history = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_recall",
            json!({"containers": ["第152回"], "top_k": 10, "include_superseded": true}),
        )
        .expect("recall include_superseded");
    let hist_ids: Vec<&str> = history["memories"]
        .as_array()
        .expect("history memories")
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(
        hist_ids.contains(&id.as_str()) || hist_ids.contains(&sup_id.as_str()),
        "include_superseded=true should expose superseded history: {history}"
    );

    // forget: purge the constraint; get then reports it as missing.
    let forgotten = client
        .call_tool(USER, PROJECT, "taodb_forget", json!({"memory_id": cid}))
        .expect("forget");
    assert_eq!(forgotten["ok"], json!(true), "forget result: {forgotten}");
    assert!(
        forgotten["deleted"] == json!(true) || forgotten["deleted"] == json!(cid),
        "forget must report deletion (bool or id): {forgotten}"
    );
    assert_eq!(forgotten["mode"], json!("purge"), "forget result: {forgotten}");
    let got2 = client
        .call_tool(USER, PROJECT, "taodb_get", json!({"ids": [cid]}))
        .expect("get after forget");
    assert!(
        got2["records"].as_array().map(|r| r.is_empty()).unwrap_or(false),
        "purged record must not be returned: {got2}"
    );
    assert!(
        got2["missing"]
            .as_array()
            .map(|m| m.iter().any(|x| x.as_str() == Some(cid.as_str())))
            .unwrap_or(false),
        "purged record must be listed missing: {got2}"
    );

    // Tool errors are relayed with the exact MCP error text as Err(String).
    let err = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_forget",
            json!({"memory_id": "01JNOPE00000000000000000000"}),
        )
        .unwrap_err();
    assert!(err.contains("not found"), "missing-record forget error: {err}");
    let bad = client
        .call_tool(USER, PROJECT, "taodb_get", json!({"ids": []}))
        .unwrap_err();
    assert!(!bad.is_empty(), "empty ids must be a visible tool error");

    shutdown_daemon(daemon, &client).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn call_tool_isolates_stores_per_user_and_project() {
    let daemon = start_daemon().await;
    let client = DaemonClient::connect(&daemon.socket).expect("connect");
    let mem = client
        .call_tool(
            "alice",
            "project_a",
            "taodb_remember",
            json!({"text": "alice 的秘密", "memory_type": "narrative"}),
        )
        .expect("remember alice/project_a");
    let id = mem["memory_id"].as_str().expect("memory_id").to_string();

    // Same user, other project: does not see alice/project_a memory.
    let other_project = client
        .call_tool("alice", "project_b", "taodb_get", json!({"ids": [id]}))
        .expect("get alice/project_b");
    assert!(
        other_project["records"]
            .as_array()
            .map(|r| r.is_empty())
            .unwrap_or(false),
        "project_b must not see project_a records: {other_project}"
    );
    // Other user, same project name: separate store as well.
    let other_user = client
        .call_tool("bob", "project_a", "taodb_get", json!({"ids": [id]}))
        .expect("get bob/project_a");
    assert!(
        other_user["records"].as_array().map(|r| r.is_empty()).unwrap_or(false),
        "bob must not see alice's records: {other_user}"
    );
    // Original store still has it.
    let same = client
        .call_tool("alice", "project_a", "taodb_get", json!({"ids": [id]}))
        .expect("get alice/project_a");
    assert!(
        get_record(&same, &id).is_some(),
        "alice/project_a should see its record: {same}"
    );
    // Default user/project when omitted on the wire: a call_tool request without user/project
    // uses "default"/"default" (verified through a raw socket).
    let mut conn = RawConn::connect(&daemon.socket);
    let resp = conn.send(
        r#"{"id":1,"op":"call_tool","tool":"taodb_remember","args":{"text":"默认库记忆","memory_type":"narrative"}}"#,
    );
    assert_eq!(resp["ok"], json!(true), "default user/project call: {resp}");
    assert!(resp["result"]["memory_id"].is_string());
    let def = client
        .call_tool(
            "default",
            "default",
            "taodb_get",
            json!({"ids": [resp["result"]["memory_id"].clone()]}),
        )
        .expect("get default/default");
    assert_eq!(def["records"].as_array().map(|r| r.len()), Some(1));

    shutdown_daemon(daemon, &client).await;
}

// ───────────────────────────── maintain through the daemon ─────────────────────────────

/// Recursively collect all string values under any key named `key` in a JSON value.
fn collect_field<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a str>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k == key
                    && let Value::String(s) = val
                {
                    out.push(s.as_str());
                }
                collect_field(val, key, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_field(item, key, out);
            }
        }
        _ => {}
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn maintain_audit_verify_decay_reindex_stats_inbox_sweep() {
    let daemon = start_daemon().await;
    let client = DaemonClient::connect(&daemon.socket).expect("connect");

    // stats on a fresh store works and reports v2 schema/capabilities.
    let stats = client
        .maintain(USER, PROJECT, "stats", json!({}))
        .expect("maintain stats");
    assert!(stats.is_object(), "stats result: {stats}");
    assert_eq!(stats["schema_version"], json!(2), "stats result: {stats}");
    assert_eq!(stats["capabilities"]["schema"], json!(2), "stats result: {stats}");
    assert_eq!(stats["memory_count"], json!(0), "fresh store stats: {stats}");

    // Remember something so the audit log has a `remember` event (and an inbox capture).
    let mem = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_remember",
            json!({"text": "审计用记忆", "memory_type": "narrative", "containers": ["第152回"]}),
        )
        .expect("remember");
    let id = mem["memory_id"].as_str().expect("memory_id").to_string();
    // A long-lived capture (ttl 365 days) that must survive the inbox sweep below.
    let cap = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_remember",
            json!({"text": "捕获箱里的一条候选记忆", "capture": true, "ttl_days": 365}),
        )
        .expect("remember capture");
    let cap_id = cap["memory_id"].as_str().expect("capture memory_id").to_string();
    assert_eq!(cap["status"], json!("inbox"), "capture starts in inbox: {cap}");

    // audit: contains the remember events; passing after_seq/limit is relayed.
    let audit = client
        .maintain(USER, PROJECT, "audit", json!({"limit": 100}))
        .expect("maintain audit");
    let mut actions = Vec::new();
    collect_field(&audit, "action", &mut actions);
    assert!(
        actions.contains(&"remember"),
        "audit must include a remember event, got actions {actions:?}: {audit}"
    );
    assert!(
        actions.contains(&"capture"),
        "audit must include a capture event, got actions {actions:?}: {audit}"
    );

    // verify_audit: chain valid.
    let verify = client
        .maintain(USER, PROJECT, "verify_audit", json!({}))
        .expect("maintain verify_audit");
    assert_eq!(verify["ok"], json!(true), "audit chain must verify: {verify}");
    assert_eq!(verify["valid"], json!(true), "verify_audit valid flag: {verify}");
    assert!(
        verify["count"].as_u64().unwrap_or(0) >= 2,
        "verify_audit count should cover remember+capture: {verify}"
    );

    // decay: runs and returns a result object; the narrative record still exists.
    let decay = client
        .maintain(USER, PROJECT, "decay", json!({}))
        .expect("maintain decay");
    assert!(decay.is_object(), "decay result: {decay}");
    let got = client
        .call_tool(USER, PROJECT, "taodb_get", json!({"ids": [id, cap_id]}))
        .expect("get after decay");
    assert_eq!(
        got["records"].as_array().map(|r| r.len()),
        Some(2),
        "decay must not delete records: {got}"
    );

    // reindex: runs and returns a result object.
    let reindex = client
        .maintain(USER, PROJECT, "reindex", json!({}))
        .expect("maintain reindex");
    assert!(reindex.is_object(), "reindex result: {reindex}");

    // inbox: lists the pending capture.
    let inbox = client
        .maintain(USER, PROJECT, "inbox", json!({}))
        .expect("maintain inbox");
    assert!(
        inbox.to_string().contains(&cap_id),
        "inbox must list capture {cap_id}: {inbox}"
    );
    assert_eq!(inbox["ok"], json!(true), "inbox result: {inbox}");
    assert!(inbox["count"].as_u64().unwrap_or(0) >= 1, "inbox count: {inbox}");

    // migrate_info: reports schema/format info.
    let migrate = client
        .maintain(USER, PROJECT, "migrate_info", json!({}))
        .expect("maintain migrate_info");
    assert_eq!(migrate["ok"], json!(true), "migrate_info result: {migrate}");
    assert_eq!(
        migrate["schema_version"],
        json!(2),
        "migrate_info should report schema_version 2: {migrate}"
    );

    // capture inbox sweep: one capture with ttl_days=1 expires, one with ttl_days=365 survives.
    let old_cap = client
        .call_tool(
            USER,
            PROJECT,
            "taodb_remember",
            json!({"text": "过期的捕获", "capture": true, "ttl_days": 1}),
        )
        .expect("remember short-ttl capture");
    let old_id = old_cap["memory_id"].as_str().expect("old capture id").to_string();
    // "now" = wallclock + ~11.6 days: past the 1-day TTL, well before the 365-day TTL.
    let sweep_now = wallclock_now_ns() + 1_000_000_000_000_000;
    let inbox2 = client
        .maintain(USER, PROJECT, "inbox", json!({"now_ns": sweep_now}))
        .expect("maintain inbox with now_ns");
    let inbox2_text = inbox2.to_string();
    assert!(
        inbox2_text.contains(&old_id) && inbox2_text.contains(&cap_id),
        "inbox should list both captures: {inbox2}"
    );
    assert!(
        inbox2["expired"].as_u64().unwrap_or(0) >= 1,
        "short-ttl capture must be flagged expired: {inbox2}"
    );
    let sweep = client
        .maintain(USER, PROJECT, "sweep_inbox", json!({"now_ns": sweep_now}))
        .expect("maintain sweep_inbox");
    assert_eq!(sweep["ok"], json!(true), "sweep_inbox result: {sweep}");
    assert!(
        sweep["swept"].as_u64().unwrap_or(0) >= 1,
        "sweep_inbox must sweep the expired capture: {sweep}"
    );
    // The short-ttl capture was purged; the 365-day capture stays.
    let got_after_sweep = client
        .call_tool(USER, PROJECT, "taodb_get", json!({"ids": [old_id, cap_id]}))
        .expect("get after sweep_inbox");
    assert!(
        get_record(&got_after_sweep, &old_id).is_none(),
        "expired 1-day capture should be swept: {got_after_sweep}"
    );
    assert!(
        get_record(&got_after_sweep, &cap_id).is_some(),
        "non-expired capture must survive sweep_inbox: {got_after_sweep}"
    );
    // The sweep itself is audited and the hash chain still verifies.
    let audit_after = client
        .maintain(USER, PROJECT, "audit", json!({"limit": 200}))
        .expect("maintain audit after sweep");
    let mut actions_after = Vec::new();
    collect_field(&audit_after, "action", &mut actions_after);
    assert!(
        actions_after.contains(&"sweep_inbox"),
        "audit must record sweep_inbox, got {actions_after:?}: {audit_after}"
    );
    let verify_after = client
        .maintain(USER, PROJECT, "verify_audit", json!({}))
        .expect("verify_audit after sweep");
    assert_eq!(
        verify_after["ok"],
        json!(true),
        "audit chain after sweep: {verify_after}"
    );

    // maintain also accepts the bare-string form: {"maintain":"stats"} + args.
    let mut conn = RawConn::connect(&daemon.socket);
    let resp = conn.send(
        r#"{"id":1,"op":"maintain","user":"daemon_tester","project":"daemon_project","maintain":{"op":"stats"}}"#,
    );
    assert_eq!(resp["ok"], json!(true), "object-form maintain: {resp}");
    let resp = conn.send(
        r#"{"id":2,"op":"maintain","user":"daemon_tester","project":"daemon_project","maintain":"inbox","args":{"limit":5}}"#,
    );
    assert_eq!(resp["ok"], json!(true), "string-form maintain: {resp}");

    shutdown_daemon(daemon, &client).await;
}

// ───────────────────────────── concurrency ─────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_connections_both_succeed() {
    let daemon = start_daemon().await;
    let client = DaemonClient::connect(&daemon.socket).expect("connect");
    let socket = daemon.socket.clone();
    let threads: Vec<_> = (0..2)
        .map(|i| {
            let socket = socket.clone();
            std::thread::spawn(move || {
                let c = DaemonClient::connect(&socket).expect("thread client connect");
                let text = format!("并发写入的记忆-{i}");
                let mem = c
                    .call_tool(
                        USER,
                        PROJECT,
                        "taodb_remember",
                        json!({"text": text, "memory_type": "narrative", "containers": ["第152回"]}),
                    )
                    .expect("concurrent remember");
                let id = mem["memory_id"].as_str().expect("memory_id").to_string();
                let pong = c.ping().expect("concurrent ping");
                assert_eq!(pong["ok"], json!(true));
                id
            })
        })
        .collect();
    let ids: Vec<String> = threads.into_iter().map(|h| h.join().expect("worker thread")).collect();
    assert_ne!(ids[0], ids[1], "concurrent writes must get distinct ids");

    // Both writes are visible and the store is intact after the concurrent connections closed.
    let got = client
        .call_tool(USER, PROJECT, "taodb_get", json!({"ids": ids}))
        .expect("get both concurrent records");
    assert_eq!(
        got["records"].as_array().map(|r| r.len()),
        Some(2),
        "both concurrent writes must be visible: {got}"
    );
    let pong = client.ping().expect("ping after concurrency");
    assert!(
        pong["total_connections"].as_u64().unwrap_or(0) >= 4,
        "totals should reflect all client connections: {pong}"
    );

    shutdown_daemon(daemon, &client).await;
}

// ───────────────────────────── optional MCP proxy ─────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_daemon_proxy_forwards_tool_calls_through_socket() {
    // The MCP forwarding server (`taodb mcp --socket` / `mcp::run_with_socket`) uses
    // TaodbMcp with `daemon: Some(DaemonClient)`. It must not open a local Store; calls go
    // over the socket to the daemon. Skip only if mcp-v2 has not exposed the proxy constructor.
    let daemon = start_daemon().await;
    let client = DaemonClient::connect(&daemon.socket).expect("connect");
    // Forwarding server: no local Store is opened; every call goes over the socket.
    let proxy = taodb::mcp::TaodbMcp::new_daemon_proxy(client.clone(), USER.to_string(), PROJECT.to_string())
        .expect("new_daemon_proxy");
    let mem = proxy
        .call_tool_json(
            "taodb_remember",
            json!({"text": "经 daemon 代理写入", "memory_type": "narrative"})
                .as_object()
                .expect("object")
                .clone(),
        )
        .expect("proxy remember");
    let id = mem["memory_id"].as_str().expect("memory_id").to_string();
    let got = proxy
        .call_tool_json("taodb_get", json!({"ids": [id]}).as_object().unwrap().clone())
        .expect("proxy get");
    assert_eq!(got["records"].as_array().map(|r| r.len()), Some(1), "proxy get: {got}");
    shutdown_daemon(daemon, &client).await;
}
