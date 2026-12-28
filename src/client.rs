//! Synchronous Unix-domain-socket client for the taodb daemon (contract §9).
//!
//! The daemon serves newline-delimited JSON over a UDS. This client is intentionally
//! simple and robust: every request opens a short-lived connection, writes one
//! newline-terminated JSON line, reads one response line and closes the socket.
//! That avoids shared-state/reconnect bugs and makes concurrent callers trivially safe.
//!
//! Wire protocol:
//! - request:  `{"id":u64,"op":"call_tool"|"maintain"|"ping"|"shutdown", ...}`
//! - response: `{"id":u64,"ok":true,"result":Value}` or
//!   `{"id":u64,"ok":false,"error":"...","code":"..."}`
//!
//! The MCP layer (`TaodbMcp` with `daemon: Some(DaemonClient)`) uses this client to
//! forward tool calls to the daemon process instead of opening a local `Store`.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Environment variable pointing at the daemon socket (`taodb mcp --socket` fallback).
pub const ENV_DAEMON_SOCKET: &str = "TAODB_DAEMON_SOCKET";
/// Default socket file name inside a data directory.
pub const DEFAULT_SOCKET_FILE: &str = "taodb.sock";
/// Default per-request timeout for synchronous client calls.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Upper bound for a single response line read from the daemon (defends against a
/// wedged/malicious peer streaming unbounded data).
const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// Wire response envelope. `ok` defaults to false so a malformed/empty response is
/// never mistaken for success.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonResponse {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// Argument conversion for client methods: accepts an owned `Value`, a `&Value`, or a
/// `serde_json::Map` (owned or by reference) so callers can pass `json!({...})` or a
/// borrowed argument map without cloning at the call site.
pub trait IntoJsonValue {
    fn into_json_value(self) -> Value;
}

impl IntoJsonValue for Value {
    fn into_json_value(self) -> Value {
        self
    }
}

impl IntoJsonValue for &Value {
    fn into_json_value(self) -> Value {
        self.clone()
    }
}

impl IntoJsonValue for Map<String, Value> {
    fn into_json_value(self) -> Value {
        Value::Object(self)
    }
}

impl IntoJsonValue for &Map<String, Value> {
    fn into_json_value(self) -> Value {
        Value::Object(self.clone())
    }
}

/// Synchronous client for the taodb daemon.
///
/// Cheap to clone (path + timeout + request-id counter); safe to share across threads.
#[derive(Debug, Clone)]
pub struct DaemonClient {
    socket_path: PathBuf,
    timeout: Duration,
    next_id: std::sync::Arc<AtomicU64>,
}

impl DaemonClient {
    /// Create a client bound to `path`.
    ///
    /// Verifies that the socket is currently connectable so misconfiguration fails
    /// fast (e.g. `taodb mcp --socket` pointed at a non-running daemon).
    pub fn connect(path: impl AsRef<Path>) -> Result<Self, String> {
        let socket_path = path.as_ref().to_path_buf();
        if socket_path.as_os_str().is_empty() {
            return Err("daemon socket path is empty".to_string());
        }
        let client = Self {
            socket_path,
            timeout: DEFAULT_TIMEOUT,
            next_id: std::sync::Arc::new(AtomicU64::new(1)),
        };
        // Probe connectivity once; per-request connections are opened later.
        let probe = UnixStream::connect(&client.socket_path)
            .map_err(|e| format!("daemon connect failed ({}): {e}", client.socket_path.display()))?;
        let _ = probe.set_read_timeout(Some(client.timeout));
        let _ = probe.set_write_timeout(Some(client.timeout));
        drop(probe);
        Ok(client)
    }

    /// Connect to `path` but without the eager connectivity probe (useful when the
    /// daemon is expected to start shortly after the client is constructed).
    pub fn connect_lazy(path: impl AsRef<Path>) -> Result<Self, String> {
        let socket_path = path.as_ref().to_path_buf();
        if socket_path.as_os_str().is_empty() {
            return Err("daemon socket path is empty".to_string());
        }
        Ok(Self {
            socket_path,
            timeout: DEFAULT_TIMEOUT,
            next_id: std::sync::Arc::new(AtomicU64::new(1)),
        })
    }

    /// Override the per-request read/write timeout (default: 30s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The socket path this client talks to.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Ping the daemon. Returns `{ok, version, connections, ...}`.
    pub fn ping(&self) -> Result<Value, String> {
        let resp = self.send(json!({"op": "ping"}))?;
        Ok(resp)
    }

    /// Forward one MCP tool invocation to the daemon (`op=call_tool`).
    ///
    /// `args` must be a JSON object (or null, treated as `{}`). Returns the parsed
    /// tool JSON payload; tool errors are returned as `Err(<exact tool error text>)`.
    pub fn call_tool<A: IntoJsonValue>(&self, user: &str, project: &str, tool: &str, args: A) -> Result<Value, String> {
        let args = match args.into_json_value() {
            Value::Null => Value::Object(Map::new()),
            Value::Object(map) => Value::Object(map),
            other => {
                return Err(format!(
                    "call_tool args must be a JSON object, got {}",
                    json_type(&other)
                ));
            }
        };
        if tool.is_empty() {
            return Err("call_tool requires a non-empty tool name".to_string());
        }
        self.send(json!({
            "op": "call_tool",
            "user": user,
            "project": project,
            "tool": tool,
            "args": args,
        }))
    }

    /// Run a daemon maintenance operation (`op=maintain`).
    ///
    /// `op` is one of `stats/decay/reindex/audit/verify_audit/migrate_info/
    /// sweep_inbox/inbox` (plus the other `taodb_maintain` ops); `params` is an
    /// optional JSON object of operation parameters (without `op`).
    pub fn maintain<P: IntoJsonValue>(&self, user: &str, project: &str, op: &str, params: P) -> Result<Value, String> {
        let mut map = match params.into_json_value() {
            Value::Null => Map::new(),
            Value::Object(map) => map,
            other => {
                return Err(format!(
                    "maintain params must be a JSON object, got {}",
                    json_type(&other)
                ));
            }
        };
        map.insert("op".to_string(), Value::String(op.to_string()));
        self.send(json!({
            "op": "maintain",
            "user": user,
            "project": project,
            "maintain": Value::Object(map),
        }))
    }

    /// Run a maintenance operation given a full `maintain` payload (object with
    /// `op`, or a bare op string). Extra top-level request fields are not supported
    /// in this helper; use [`DaemonClient::maintain`] for the normal path.
    pub fn maintain_value<M: IntoJsonValue>(&self, user: &str, project: &str, maintain: M) -> Result<Value, String> {
        self.send(json!({
            "op": "maintain",
            "user": user,
            "project": project,
            "maintain": maintain.into_json_value(),
        }))
    }

    /// Ask the daemon to shut down gracefully. The daemon replies before exiting.
    pub fn shutdown(&self) -> Result<Value, String> {
        self.send(json!({"op": "shutdown"}))
    }

    /// Low-level: send one request object (without `id`) and return the `result`
    /// payload of a successful response; non-ok responses become `Err(error)`.
    pub fn send(&self, mut request: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let obj = request
            .as_object_mut()
            .ok_or_else(|| "daemon request must be a JSON object".to_string())?;
        obj.insert("id".to_string(), Value::from(id));
        let resp = self.exchange(&request, id)?;
        if resp.ok {
            Ok(resp.result)
        } else {
            Err(resp.error.unwrap_or_else(|| "daemon error".to_string()))
        }
    }

    /// Low-level: send one request object (without `id`) and return the full
    /// response envelope, including `code` on failure. Transport/protocol errors
    /// (including id mismatch or timeout) are `Err(String)`; protocol-level
    /// `ok:false` responses are `Ok(DaemonResponse { ok: false, .. })`.
    pub fn exchange_raw(&self, mut request: Value) -> Result<DaemonResponse, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let obj = request
            .as_object_mut()
            .ok_or_else(|| "daemon request must be a JSON object".to_string())?;
        obj.insert("id".to_string(), Value::from(id));
        self.exchange(&request, id)
    }

    fn exchange(&self, request: &Value, expected_id: u64) -> Result<DaemonResponse, String> {
        let mut stream = UnixStream::connect(&self.socket_path)
            .map_err(|e| format!("daemon connect failed ({}): {e}", self.socket_path.display()))?;
        stream
            .set_read_timeout(Some(self.timeout))
            .map_err(|e| format!("daemon set_read_timeout failed: {e}"))?;
        stream
            .set_write_timeout(Some(self.timeout))
            .map_err(|e| format!("daemon set_write_timeout failed: {e}"))?;

        let mut line = serde_json::to_string(request).map_err(|e| format!("daemon request encode failed: {e}"))?;
        line.push('\n');
        stream
            .write_all(line.as_bytes())
            .and_then(|_| stream.flush())
            .map_err(|e| map_io_err("write", e, self.timeout))?;

        // Cap the response size while reading a single newline-terminated line.
        let mut reader = BufReader::new((&stream).take(MAX_RESPONSE_BYTES));
        let mut buf = String::new();
        let n = reader
            .read_line(&mut buf)
            .map_err(|e| map_io_err("read", e, self.timeout))?;
        if n == 0 {
            return Err("daemon closed connection without sending a response".to_string());
        }
        if !buf.ends_with('\n') && buf.len() as u64 >= MAX_RESPONSE_BYTES {
            return Err(format!("daemon response exceeded {MAX_RESPONSE_BYTES} bytes"));
        }
        let resp: DaemonResponse =
            serde_json::from_str(buf.trim_end()).map_err(|e| format!("daemon returned invalid JSON response: {e}"))?;
        if resp.id != expected_id {
            return Err(format!(
                "daemon response id mismatch: expected {expected_id}, got {}",
                resp.id
            ));
        }
        if !resp.ok && resp.error.is_none() {
            return Err("daemon returned ok=false without an error message".to_string());
        }
        Ok(resp)
    }
}

fn map_io_err(phase: &str, e: std::io::Error, timeout: Duration) -> String {
    match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            format!("daemon {phase} timed out after {timeout:?}")
        }
        std::io::ErrorKind::Interrupted => format!("daemon {phase} interrupted: {e}"),
        _ => format!("daemon {phase} failed: {e}"),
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

/// `TAODB_DAEMON_SOCKET` as a path, or `None` when unset/blank.
pub fn socket_path_from_env() -> Option<PathBuf> {
    std::env::var(ENV_DAEMON_SOCKET)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Default socket path inside a data directory (`<data>/taodb.sock`).
pub fn default_socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DEFAULT_SOCKET_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_envelope_defaults_are_failure() {
        let r: DaemonResponse = serde_json::from_str("{}").unwrap();
        assert!(!r.ok);
        assert_eq!(r.id, 0);
        assert!(r.result.is_null());
    }

    #[test]
    fn response_envelope_roundtrips_error_code() {
        let r = DaemonResponse {
            id: 7,
            ok: false,
            result: Value::Null,
            error: Some("boom".into()),
            code: Some("tool_error".into()),
        };
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("\"error\":\"boom\""));
        assert!(s.contains("\"code\":\"tool_error\""));
        let back: DaemonResponse = serde_json::from_str(&s).unwrap();
        assert_eq!(back.id, 7);
        assert!(!back.ok);
        assert_eq!(back.error.as_deref(), Some("boom"));
        assert_eq!(back.code.as_deref(), Some("tool_error"));
    }

    #[test]
    fn connect_rejects_missing_socket() {
        let err = DaemonClient::connect("/nonexistent/taodb/task13.sock").unwrap_err();
        assert!(err.contains("daemon connect failed"), "{err}");
    }

    #[test]
    fn connect_rejects_empty_path() {
        assert!(DaemonClient::connect("").is_err());
    }

    #[test]
    fn default_socket_path_is_inside_data_dir() {
        assert_eq!(
            default_socket_path(Path::new("/tmp/taodb-data")),
            PathBuf::from("/tmp/taodb-data/taodb.sock")
        );
    }

    #[test]
    fn call_tool_rejects_non_object_args_before_connecting() {
        let c = DaemonClient::connect_lazy("/nonexistent/taodb/task13.sock").unwrap();
        let err = c.call_tool("u", "p", "taodb_recall", json!([1, 2, 3])).unwrap_err();
        assert!(err.contains("args must be a JSON object"), "{err}");
        assert!(c.call_tool("u", "p", "", json!({})).is_err());
        assert!(c.maintain("u", "p", "audit", json!("nope")).is_err());
    }
}
