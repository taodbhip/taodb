//! taodb daemon — a single process that owns every `Store` and serves newline-delimited
//! JSON over a Unix domain socket (contract §9).
//!
//! # Why a daemon
//!
//! A `redb` store can only be opened by one process at a time. The daemon owns each
//! project store (one `TaodbMcp` per `(user, project)`, opened lazily and cached as an
//! `Arc`), so many short-lived MCP stdio sessions, maintenance CLI calls and local
//! tools can share one process instead of fighting over the store lock.
//!
//! # Wire protocol (UDS, newline-delimited JSON)
//!
//! Request:
//! `{"id":u64,"op":"call_tool"|"maintain"|"ping"|"shutdown","user":"default","project":"default",
//!  "tool":"taodb_recall","args":{...},"maintain":{"op":"audit",...}}`
//!
//! Response:
//! - success: `{"id":u64,"ok":true,"result":Value}`
//! - failure: `{"id":u64,"ok":false,"error":"...","code":"..."}`
//!
//! Ops:
//! - `call_tool`: executes one MCP tool on the cached `TaodbMcp` for `(user, project)`.
//!   `result` is the parsed JSON payload of the tool's text output (if the tool emits
//!   non-JSON text, `result` is a JSON string holding that text). Tool errors keep the
//!   exact MCP error text in `error`; `code` is `tool_error` (or `unknown_tool`).
//! - `maintain`: forwards `{"op": <maintain op>, ...params}` to the same cached
//!   `TaodbMcp`'s `taodb_maintain` tool (same store, no second `Store::open`), so the
//!   daemon and stdio MCP share one implementation and response shape. Supported ops:
//!   `stats`, `decay`, `reindex`, `audit`, `verify_audit`, `migrate_info`, `sweep_inbox`,
//!   `inbox` (+ `promote`, `reject`, `consolidate`, `rollback_derived`, `timeline_add`,
//!   `timelines`). `maintain` may be an object with `op` (default `stats`) or a bare
//!   op string (then `args`/`params` supplies parameters).
//! - `ping`: `{ok, version, connections, total_connections, pid, data_dir, socket,
//!   uptime_ms, maintain_ops}`. `connections` counts currently open connections.
//! - `shutdown`: reply `{ok:true, shutting_down:true, version}` then stop accepting,
//!   drain in-flight connections (bounded), remove the socket file and return.
//!
//! Error codes: `invalid_request`, `unknown_op`, `unknown_maintain_op`, `unknown_tool`,
//! `tool_error`, `maintain_error`, `store_error`, `request_too_large`, `internal_error`.
//!
//! # Socket lifecycle & security
//!
//! - The socket is created with mode `0600` by default (`--socket-mode` can override).
//! - On startup an existing path is handled conservatively: a regular file/dir/symlink
//!   is an error (never removed); an existing Unix socket is probed with `ping` — if a
//!   live daemon answers, startup fails with "already running"; otherwise the stale
//!   socket is removed and replaced. The socket file is removed on graceful shutdown.
//! - The socket is same-user local IPC: there is no token/auth layer. Mode `0600` is
//!   the trust boundary (filesystem permissions), matching the CLI/MCP trust model.
//! - Each connection runs in its own task and may issue multiple sequential requests.
//!   Tool/maintain execution is dispatched to `spawn_blocking` so a slow store operation
//!   does not stall the accept loop or other connections.
//! - Requests are capped at 8 MiB; oversized lines get `request_too_large` and close
//!   the connection. Malformed JSON gets `invalid_request` and the connection stays open.

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{oneshot, watch};

use crate::client::DaemonResponse;
use crate::mcp::TaodbMcp;

/// Default socket file mode (`0600`, owner read/write only).
pub const DEFAULT_SOCKET_MODE: u32 = 0o600;
/// Maximum accepted request line size (bytes).
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
/// Crate version reported by `ping` and `shutdown`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// How long startup waits for the `ping` probe of an existing socket.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
/// Upper bound on waiting for in-flight connections during graceful shutdown.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
/// Maintain ops accepted by `op=maintain` (contract §9 required ops first, then the
/// other `taodb_maintain` ops the MCP tool exposes).
pub const MAINTAIN_OPS: &[&str] = &[
    "stats",
    "decay",
    "reindex",
    "audit",
    "verify_audit",
    "migrate_info",
    "sweep_inbox",
    "inbox",
    "promote",
    "reject",
    "consolidate",
    "rollback_derived",
    "timeline_add",
    "timelines",
];

/// A protocol-level request failure: `code` is the machine-readable error code and
/// `message` is the human-readable (for tool errors: exact MCP tool error text).
#[derive(Debug, Clone)]
struct RequestError {
    code: &'static str,
    message: String,
}

impl RequestError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }
}

/// Shared daemon state across the accept loop and connection tasks.
struct DaemonState {
    data_dir: PathBuf,
    socket_path: PathBuf,
    socket_mode: u32,
    /// Lazily-created `TaodbMcp` per `(user, project)`; one `Store` owner each.
    mcp_cache: Mutex<HashMap<(String, String), Arc<TaodbMcp>>>,
    /// `true` once `op=shutdown` (or an internal stop) has been requested.
    shutdown_tx: watch::Sender<bool>,
    active_connections: AtomicU64,
    total_connections: AtomicU64,
    started_at: Instant,
}

impl DaemonState {
    /// Fetch or lazily create the cached `TaodbMcp` for `(user, project)`.
    ///
    /// The cache lock is held across creation so two concurrent first requests for the
    /// same project cannot race to open the same redb store (the second `Store::open`
    /// would fail with "already open").
    fn mcp_for(&self, user: &str, project: &str) -> Result<Arc<TaodbMcp>, String> {
        let key = (user.to_string(), project.to_string());
        let mut cache = self.mcp_cache.lock();
        if let Some(existing) = cache.get(&key) {
            return Ok(Arc::clone(existing));
        }
        let mcp =
            TaodbMcp::new(self.data_dir.clone(), user.to_string(), project.to_string()).map_err(|e| e.to_string())?;
        let mcp = Arc::new(mcp);
        cache.insert(key, Arc::clone(&mcp));
        Ok(mcp)
    }

    fn ping_result(&self) -> Value {
        json!({
            "ok": true,
            "version": VERSION,
            "connections": self.active_connections.load(Ordering::SeqCst),
            "total_connections": self.total_connections.load(Ordering::SeqCst),
            "pid": std::process::id(),
            "data_dir": self.data_dir.display().to_string(),
            "socket": self.socket_path.display().to_string(),
            "socket_mode": format!("{:04o}", self.socket_mode),
            "uptime_ms": self.started_at.elapsed().as_millis() as u64,
            "maintain_ops": MAINTAIN_OPS,
        })
    }
}

/// Decrements the active connection counter when a connection task ends (including
/// panics/early returns).
struct ActiveConnGuard(Arc<DaemonState>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.active_connections.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Start the daemon with the default `0600` socket mode. Testable entrypoint:
/// `ready_tx` fires after the listener is bound and its permissions applied.
pub async fn run_daemon(
    data_dir: PathBuf,
    socket_path: PathBuf,
    ready_tx: Option<oneshot::Sender<()>>,
) -> anyhow::Result<()> {
    run_daemon_with_mode(data_dir, socket_path, DEFAULT_SOCKET_MODE, ready_tx).await
}

/// CLI entrypoint: `taodb daemon --data <dir> --socket <path> [--socket-mode 0600]`.
/// `socket_mode` is the numeric mode (e.g. `0o600` parsed from an octal string by the CLI).
pub async fn run(data_dir: PathBuf, socket_path: PathBuf, socket_mode: u32) -> anyhow::Result<()> {
    run_daemon_with_mode(data_dir, socket_path, socket_mode, None).await
}

/// Start the daemon with an explicit socket mode and optional readiness signal.
pub async fn run_daemon_with_mode(
    data_dir: PathBuf,
    socket_path: PathBuf,
    socket_mode: u32,
    ready_tx: Option<oneshot::Sender<()>>,
) -> anyhow::Result<()> {
    if socket_mode > 0o777 {
        anyhow::bail!("socket mode {socket_mode:#o} out of range (expected 0..=0o777)");
    }
    if socket_path.as_os_str().is_empty() {
        anyhow::bail!("daemon socket path must not be empty");
    }
    if data_dir.as_os_str().is_empty() {
        anyhow::bail!("daemon data dir must not be empty");
    }
    std::fs::create_dir_all(&data_dir).with_context(|| format!("create daemon data dir {}", data_dir.display()))?;
    prepare_socket_path(&socket_path)?;

    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("bind daemon unix socket {}", socket_path.display()))?;
    // Apply the requested mode immediately (before signalling readiness), so the socket
    // is never observed with umask-derived permissions by a client.
    if let Err(e) = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(socket_mode)) {
        drop(listener);
        let _ = std::fs::remove_file(&socket_path);
        return Err(anyhow::anyhow!(
            "chmod daemon socket {} to {:04o} failed: {e}",
            socket_path.display(),
            socket_mode
        ));
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let state = Arc::new(DaemonState {
        data_dir: data_dir.clone(),
        socket_path: socket_path.clone(),
        socket_mode,
        mcp_cache: Mutex::new(HashMap::new()),
        shutdown_tx,
        active_connections: AtomicU64::new(0),
        total_connections: AtomicU64::new(0),
        started_at: Instant::now(),
    });
    eprintln!(
        "[daemon] taodb {VERSION} listening on {} (mode {:04o}; data {})",
        socket_path.display(),
        socket_mode,
        data_dir.display()
    );
    if let Some(tx) = ready_tx {
        let _ = tx.send(());
    }

    let mut conn_tasks: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
    let mut accept_shutdown = shutdown_rx.clone();
    loop {
        if *accept_shutdown.borrow() {
            break;
        }
        // Reap finished connection tasks so long-running daemons do not accumulate
        // completed task entries in the JoinSet.
        while let Some(joined) = conn_tasks.try_join_next() {
            if let Err(e) = joined {
                eprintln!("[daemon] connection task ended abnormally: {e}");
            }
        }
        tokio::select! {
            biased;
            _ = accept_shutdown.changed() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _addr)) => {
                    state.total_connections.fetch_add(1, Ordering::SeqCst);
                    let conn_state = Arc::clone(&state);
                    conn_tasks.spawn(async move {
                        handle_connection(conn_state, stream).await;
                    });
                }
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    // Transient accept failures (e.g. EMFILE) must not kill the daemon.
                    eprintln!("[daemon] accept error: {e}");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
    }

    // Graceful shutdown: stop accepting, wake every connection task, drain in-flight
    // work with a bound, then remove the socket file.
    drop(listener);
    let drain = async { while conn_tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(DRAIN_TIMEOUT, drain).await.is_err() {
        conn_tasks.abort_all();
        while conn_tasks.join_next().await.is_some() {}
    }
    if let Err(e) = std::fs::remove_file(&socket_path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("[daemon] could not remove socket {}: {e}", socket_path.display());
    }
    eprintln!("[daemon] shut down; socket removed");
    Ok(())
}

/// Validate/replace the socket path before binding.
///
/// - absent: ok
/// - existing Unix socket: probe with `ping`; a live daemon -> error, otherwise stale ->
///   remove and proceed (contract §9)
/// - existing non-socket path (regular file, dir, symlink): error, never removed
fn prepare_socket_path(socket_path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = socket_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create daemon socket parent dir {}", parent.display()))?;
    }
    match std::fs::symlink_metadata(socket_path) {
        Ok(meta) => {
            if meta.file_type().is_socket() {
                if probe_existing_socket(socket_path) {
                    anyhow::bail!(
                        "daemon already running on {} (socket answered ping); refusing to replace it",
                        socket_path.display()
                    );
                }
                std::fs::remove_file(socket_path)
                    .with_context(|| format!("remove stale daemon socket {}", socket_path.display()))?;
                eprintln!(
                    "[daemon] removed stale socket {} (existing socket did not answer ping)",
                    socket_path.display()
                );
            } else {
                anyhow::bail!(
                    "socket path exists and is not a Unix socket: {} (refusing to remove)",
                    socket_path.display()
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(anyhow::anyhow!("stat socket path {}: {e}", socket_path.display())),
    }
    Ok(())
}

/// Probe an existing socket path with a synchronous `ping`. Returns `true` only when a
/// daemon accepts the connection and answers a well-formed `ok:true` response.
fn probe_existing_socket(path: &Path) -> bool {
    let Ok(mut stream) = StdUnixStream::connect(path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    if stream.write_all(b"{\"id\":1,\"op\":\"ping\"}\n").is_err() {
        return false;
    }
    let _ = stream.flush();
    let mut reader = std::io::BufReader::new((&stream).take(8192));
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(n) if n > 0 => match serde_json::from_str::<Value>(line.trim_end()) {
            Ok(v) => v.get("ok").and_then(Value::as_bool) == Some(true),
            Err(_) => false,
        },
        _ => false,
    }
}

/// Serve one connection until EOF, a write error, or daemon shutdown.
async fn handle_connection(state: Arc<DaemonState>, stream: UnixStream) {
    state.active_connections.fetch_add(1, Ordering::SeqCst);
    let _active = ActiveConnGuard(Arc::clone(&state));
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let mut buf: Vec<u8> = Vec::new();
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let read_res = tokio::select! {
            biased;
            _ = shutdown_rx.changed() => break,
            r = read_request_line(&mut reader, &mut buf) => r,
        };
        let n = match read_res {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                let resp = error_response(0, e.to_string(), "request_too_large");
                let _ = write_response(&mut write_half, &resp).await;
                break;
            }
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        let line = match std::str::from_utf8(&buf) {
            Ok(s) => s.trim(),
            Err(_) => {
                let resp = error_response(0, "invalid request: body is not valid UTF-8", "invalid_request");
                if write_response(&mut write_half, &resp).await.is_err() {
                    break;
                }
                continue;
            }
        };
        if line.is_empty() {
            continue;
        }
        let (resp, should_shutdown) = handle_request(&state, line).await;
        if write_response(&mut write_half, &resp).await.is_err() {
            break;
        }
        if should_shutdown {
            break;
        }
    }
    let _ = write_half.shutdown().await;
}

fn ok_response(id: u64, result: Value) -> DaemonResponse {
    DaemonResponse {
        id,
        ok: true,
        result,
        error: None,
        code: None,
    }
}

fn error_response(id: u64, error: impl Into<String>, code: &str) -> DaemonResponse {
    DaemonResponse {
        id,
        ok: false,
        result: Value::Null,
        error: Some(error.into()),
        code: Some(code.to_string()),
    }
}

async fn write_response(write_half: &mut OwnedWriteHalf, resp: &DaemonResponse) -> std::io::Result<()> {
    let mut line = serde_json::to_string(resp).unwrap_or_else(|_| {
        "{\"id\":0,\"ok\":false,\"error\":\"failed to serialize daemon response\",\"code\":\"internal_error\"}"
            .to_string()
    });
    line.push('\n');
    write_half.write_all(line.as_bytes()).await?;
    write_half.flush().await
}

/// Read one newline-terminated request line (bounded by [`MAX_REQUEST_BYTES`]).
///
/// Returns the number of bytes read (`0` = clean EOF). Oversized lines return
/// `InvalidData` and the caller closes the connection.
async fn read_request_line(reader: &mut BufReader<OwnedReadHalf>, out: &mut Vec<u8>) -> std::io::Result<usize> {
    out.clear();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(total);
        }
        let (chunk_len, found_newline) = match available.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };
        if total + chunk_len > MAX_REQUEST_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("request exceeds {MAX_REQUEST_BYTES} bytes"),
            ));
        }
        out.extend_from_slice(&available[..chunk_len]);
        reader.consume(chunk_len);
        total += chunk_len;
        if found_newline {
            return Ok(total);
        }
    }
}

/// Parse and dispatch one request line. Returns the response envelope and whether the
/// connection loop should stop (only `op=shutdown`).
async fn handle_request(state: &Arc<DaemonState>, line: &str) -> (DaemonResponse, bool) {
    let value: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return (
                error_response(0, format!("invalid JSON request: {e}"), "invalid_request"),
                false,
            );
        }
    };
    let Some(obj) = value.as_object() else {
        return (
            error_response(0, "invalid request: expected a JSON object", "invalid_request"),
            false,
        );
    };
    let Some(id) = obj.get("id").and_then(Value::as_u64) else {
        return (
            error_response(0, "invalid request: missing or non-u64 \"id\" field", "invalid_request"),
            false,
        );
    };
    let op = match obj.get("op").and_then(Value::as_str) {
        Some(op) => op,
        None => {
            let raw = obj
                .get("op")
                .map(Value::to_string)
                .unwrap_or_else(|| "<missing>".to_string());
            return (
                error_response(
                    id,
                    format!(
                        "invalid request: \"op\" must be a string (got {raw}); expected call_tool|maintain|ping|shutdown"
                    ),
                    "invalid_request",
                ),
                false,
            );
        }
    };
    match op {
        "ping" => (ok_response(id, state.ping_result()), false),
        "shutdown" => {
            // Signal the accept loop/connections first; the caller still writes this response.
            let _ = state.shutdown_tx.send(true);
            (
                ok_response(id, json!({"ok": true, "shutting_down": true, "version": VERSION})),
                true,
            )
        }
        "call_tool" => match handle_call_tool(state, obj).await {
            Ok(result) => (ok_response(id, result), false),
            Err(e) => (error_response(id, e.message, e.code), false),
        },
        "maintain" => match handle_maintain(state, obj).await {
            Ok(result) => (ok_response(id, result), false),
            Err(e) => (error_response(id, e.message, e.code), false),
        },
        other => (
            error_response(
                id,
                format!("unknown op: {other:?}; expected one of call_tool, maintain, ping, shutdown"),
                "unknown_op",
            ),
            false,
        ),
    }
}

fn optional_string<'a>(obj: &'a Map<String, Value>, key: &str, default: &'a str) -> Result<&'a str, RequestError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(other) => Err(RequestError::invalid(format!(
            "\"{key}\" must be a string, got {}",
            json_type(other)
        ))),
    }
}

/// Map a `TaodbMcp::new` failure to a protocol error (bad user/project ids vs store issues).
fn map_store_error(message: String) -> RequestError {
    let code = if message.contains("invalid TAODB_USER") || message.contains("invalid user") {
        "invalid_request"
    } else {
        "store_error"
    };
    RequestError::new(code, message)
}

/// Execute `op=call_tool` on the cached `TaodbMcp` for `(user, project)`.
async fn handle_call_tool(state: &Arc<DaemonState>, obj: &Map<String, Value>) -> Result<Value, RequestError> {
    let user = optional_string(obj, "user", "default")?;
    let project = optional_string(obj, "project", "default")?;
    let tool = match obj.get("tool") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        Some(Value::String(_)) => return Err(RequestError::invalid("call_tool \"tool\" must not be empty")),
        Some(other) => {
            return Err(RequestError::invalid(format!(
                "call_tool requires string field \"tool\", got {}",
                json_type(other)
            )));
        }
        None => return Err(RequestError::invalid("call_tool requires field \"tool\"")),
    };
    let args: Map<String, Value> = match obj.get("args") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(other) => {
            return Err(RequestError::invalid(format!(
                "call_tool \"args\" must be a JSON object, got {}",
                json_type(other)
            )));
        }
    };
    let mcp = state.mcp_for(user, project).map_err(map_store_error)?;
    let mcp_task = Arc::clone(&mcp);
    let tool_task = tool.trim().to_string();
    let joined = tokio::task::spawn_blocking(move || mcp_task.call_tool_json(&tool_task, args)).await;
    match joined {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => {
            let code = if message.starts_with("unknown tool") {
                "unknown_tool"
            } else {
                "tool_error"
            };
            Err(RequestError::new(code, message))
        }
        Err(join_err) => Err(RequestError::new(
            "internal_error",
            format!("tool execution task failed: {join_err}"),
        )),
    }
}

/// Parse the `maintain` part of an `op=maintain` request into `(op, params)`.
fn parse_maintain(obj: &Map<String, Value>) -> Result<(String, Map<String, Value>), RequestError> {
    let maintain = match obj.get("maintain") {
        Some(v) => v,
        None => {
            return Err(RequestError::invalid(
                "maintain requires \"maintain\": {\"op\": \"stats\"|\"decay\"|...}",
            ));
        }
    };
    let (op, mut params) = match maintain {
        Value::Object(m) => {
            let op = match m.get("op") {
                None | Some(Value::Null) => "stats".to_string(),
                Some(Value::String(s)) => s.clone(),
                Some(other) => {
                    return Err(RequestError::invalid(format!(
                        "maintain \"op\" must be a string, got {}",
                        json_type(other)
                    )));
                }
            };
            let mut params = m.clone();
            params.remove("op");
            (op, params)
        }
        Value::String(s) => {
            let params = match obj.get("args").or_else(|| obj.get("params")) {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(m)) => m.clone(),
                Some(other) => {
                    return Err(RequestError::invalid(format!(
                        "maintain \"args\"/\"params\" must be a JSON object, got {}",
                        json_type(other)
                    )));
                }
            };
            (s.clone(), params)
        }
        other => {
            return Err(RequestError::invalid(format!(
                "\"maintain\" must be an object with \"op\" or an op string, got {}",
                json_type(other)
            )));
        }
    };
    let op = op.trim().to_string();
    if op.is_empty() {
        return Err(RequestError::invalid("maintain \"op\" must not be empty"));
    }
    if !MAINTAIN_OPS.contains(&op.as_str()) {
        return Err(RequestError::new(
            "unknown_maintain_op",
            format!("unknown maintain op: {op:?}; supported: {}", MAINTAIN_OPS.join(", ")),
        ));
    }
    params.remove("user");
    params.remove("project");
    Ok((op, params))
}

/// Execute `op=maintain` by forwarding to `taodb_maintain` on the same cached `TaodbMcp`.
async fn handle_maintain(state: &Arc<DaemonState>, obj: &Map<String, Value>) -> Result<Value, RequestError> {
    let user = optional_string(obj, "user", "default")?;
    let project = optional_string(obj, "project", "default")?;
    let (op, mut params) = parse_maintain(obj)?;
    params.insert("op".to_string(), Value::String(op));
    let mcp = state.mcp_for(user, project).map_err(map_store_error)?;
    let mcp_task = Arc::clone(&mcp);
    let joined = tokio::task::spawn_blocking(move || mcp_task.call_tool_json("taodb_maintain", params)).await;
    match joined {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => Err(RequestError::new("maintain_error", message)),
        Err(join_err) => Err(RequestError::new(
            "internal_error",
            format!("maintain task failed: {join_err}"),
        )),
    }
}

fn json_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener as StdUnixListener;

    #[test]
    fn preflight_rejects_non_socket_path_without_removing_it() {
        let dir = tempdir::TempDir::new("taodb-daemon-unit").unwrap();
        let path = dir.path().join("not-a-socket");
        std::fs::write(&path, b"keep me").unwrap();
        let err = prepare_socket_path(&path).unwrap_err().to_string();
        assert!(err.contains("not a Unix socket"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), b"keep me");
    }

    #[test]
    fn preflight_replaces_stale_socket_file() {
        let dir = tempdir::TempDir::new("taodb-daemon-unit").unwrap();
        let path = dir.path().join("stale.sock");
        {
            let _listener = StdUnixListener::bind(&path).unwrap();
        }
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_socket());
        prepare_socket_path(&path).unwrap();
        assert!(!path.exists(), "stale socket should have been removed");
    }

    #[test]
    fn preflight_keeps_live_socket_and_errors() {
        let dir = tempdir::TempDir::new("taodb-daemon-unit").unwrap();
        let path = dir.path().join("live.sock");
        let listener = StdUnixListener::bind(&path).unwrap();
        // A minimal fake-daemon thread answering one ping with ok:true.
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"{\"id\":1,\"ok\":true,\"result\":{\"ok\":true}}\n");
            let _ = stream.flush();
            // Keep listener alive until the probe is done; drop happens on return.
        });
        let err = prepare_socket_path(&path).unwrap_err().to_string();
        assert!(err.contains("already running"), "{err}");
        assert!(path.exists(), "live socket must not be removed");
        handle.join().unwrap();
    }

    #[test]
    fn parse_maintain_accepts_object_and_string_forms() {
        let mut obj = Map::new();
        obj.insert("maintain".into(), json!({"op": "audit", "limit": 5}));
        let (op, params) = parse_maintain(&obj).unwrap();
        assert_eq!(op, "audit");
        assert_eq!(params.get("limit"), Some(&json!(5)));
        assert!(params.get("op").is_none());

        let mut obj = Map::new();
        obj.insert("maintain".into(), json!("inbox"));
        obj.insert("args".into(), json!({"limit": 3}));
        let (op, params) = parse_maintain(&obj).unwrap();
        assert_eq!(op, "inbox");
        assert_eq!(params.get("limit"), Some(&json!(3)));

        let mut obj = Map::new();
        obj.insert("maintain".into(), json!({}));
        let (op, params) = parse_maintain(&obj).unwrap();
        assert_eq!(op, "stats");
        assert!(params.is_empty());
    }

    #[test]
    fn parse_maintain_rejects_unknown_and_malformed() {
        let mut obj = Map::new();
        obj.insert("maintain".into(), json!({"op": "bogus"}));
        let err = parse_maintain(&obj).unwrap_err();
        assert_eq!(err.code, "unknown_maintain_op");
        assert!(err.message.contains("bogus"), "{}", err.message);

        let obj = Map::new();
        assert_eq!(parse_maintain(&obj).unwrap_err().code, "invalid_request");

        let mut obj = Map::new();
        obj.insert("maintain".into(), json!({"op": 9}));
        assert_eq!(parse_maintain(&obj).unwrap_err().code, "invalid_request");

        let mut obj = Map::new();
        obj.insert("maintain".into(), json!(false));
        assert_eq!(parse_maintain(&obj).unwrap_err().code, "invalid_request");
    }

    #[test]
    fn read_request_line_handles_utf8_and_crlf() {
        // Drive read_request_line through a blocked-on helper by using a runtime.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let dir = tempdir::TempDir::new("taodb-daemon-unit").unwrap();
            let path = dir.path().join("line.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let client = tokio::spawn(async move {
                let mut s = tokio::net::UnixStream::connect(&path).await.unwrap();
                use tokio::io::AsyncWriteExt as _;
                s.write_all("{\"id\":1,\"op\":\"ping\"}\r\n".as_bytes()).await.unwrap();
                s.flush().await.unwrap();
                s
            });
            let (stream, _) = listener.accept().await.unwrap();
            let (rh, _) = stream.into_split();
            let mut reader = BufReader::new(rh);
            let mut buf = Vec::new();
            let sent = "{\"id\":1,\"op\":\"ping\"}\r\n";
            let n = read_request_line(&mut reader, &mut buf).await.unwrap();
            assert_eq!(n, sent.len());
            assert_eq!(
                String::from_utf8(buf.clone()).unwrap().trim(),
                "{\"id\":1,\"op\":\"ping\"}"
            );
            let _ = client.await.unwrap();
            // Oversized line -> InvalidData.
            let dir2 = tempdir::TempDir::new("taodb-daemon-unit").unwrap();
            let path2 = dir2.path().join("big.sock");
            let listener2 = UnixListener::bind(&path2).unwrap();
            let client2 = tokio::spawn(async move {
                let mut s = tokio::net::UnixStream::connect(&path2).await.unwrap();
                use tokio::io::AsyncWriteExt as _;
                let big = vec![b'x'; MAX_REQUEST_BYTES + 16];
                let _ = s.write_all(&big).await;
                let _ = s.flush().await;
                s
            });
            let (stream2, _) = listener2.accept().await.unwrap();
            let (rh2, _) = stream2.into_split();
            let mut reader2 = BufReader::new(rh2);
            let mut buf2 = Vec::new();
            let err = read_request_line(&mut reader2, &mut buf2).await.unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
            assert!(err.to_string().contains("exceeds"), "{err}");
            let _ = client2.await.unwrap();
        });
    }
}
