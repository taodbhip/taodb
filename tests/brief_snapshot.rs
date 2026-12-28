//! Derived brief snapshot written by the MCP server for host-side auto-injection.
//!
//! The MCP server holds redb's exclusive lock, so a host plugin cannot run a second
//! opener (e.g. `taodb brief`) while MCP is alive. The server therefore writes
//! `<project>/brief.snapshot.json` at startup and after every mutating tool call.
//! These tests pin the file contract (schema, refresh, permissions, atomic replace).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use taodb::mcp::TaodbMcp;

const SNAPSHOT_SCHEMA: &str = "taodb-brief-snapshot-v1";

fn snapshot_path(data: &Path, user: &str, project: &str) -> PathBuf {
    data.join("users")
        .join(user)
        .join("projects")
        .join(project)
        .join("brief.snapshot.json")
}

fn read_snapshot(path: &Path) -> Value {
    let raw = fs::read_to_string(path).unwrap_or_else(|e| panic!("read snapshot {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("snapshot is valid JSON")
}

fn args(v: Value) -> serde_json::Map<String, Value> {
    v.as_object().expect("object args").clone()
}

#[test]
fn mcp_writes_snapshot_at_startup_and_refreshes_after_mutations() {
    let dir = tempdir::TempDir::new("taodb-brief-snapshot").expect("tempdir");
    let data = dir.path().join("data");
    let path = snapshot_path(&data, "u1", "p1");

    let mcp = TaodbMcp::new(data.clone(), "u1".into(), "p1".into()).expect("mcp server");

    // 1) Fresh library: the snapshot exists and is empty but well-formed.
    assert!(
        path.exists(),
        "snapshot must exist right after MCP startup: {}",
        path.display()
    );
    let snap = read_snapshot(&path);
    assert_eq!(snap["schema"], SNAPSHOT_SCHEMA);
    assert_eq!(snap["user"], "u1");
    assert_eq!(snap["project"], "p1");
    assert!(snap["generated_at_ns"].as_i64().unwrap_or(0) > 0);
    assert_eq!(snap["brief"]["items"].as_array().expect("items").len(), 0);
    assert!(
        snap["brief"]["brief"]
            .as_str()
            .unwrap_or("")
            .contains("Constraints brief")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600,
            "snapshot must be 0600"
        );
    }

    // 2) A constraint written through the MCP tool is reflected in the snapshot while the
    //    server still holds the exclusive store lock (the DSH host plugin reads the file).
    let res = mcp
        .call_tool_json(
            "taodb_remember",
            args(json!({
                "text": "快照约束：禁止把 token 写进日志",
                "memory_type": "constraint",
                "kind": "constraint",
                "tier": "always",
                "provenance": {"source": "user_confirmed", "authority": "user_confirmed"},
            })),
        )
        .expect("remember via MCP");
    let id = res["memory_id"].as_str().expect("memory_id").to_string();

    let snap = read_snapshot(&path);
    let items = snap["brief"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "brief should contain the new always constraint: {snap}");
    assert_eq!(items[0]["id"], id);
    assert_eq!(items[0]["tier"], "always");
    assert!(
        snap["brief"]["brief"]
            .as_str()
            .unwrap_or("")
            .contains("禁止把 token 写进日志"),
        "rendered brief text missing constraint: {snap}"
    );
    assert_eq!(snap["brief"]["counts"]["always"], 1);

    // 3) A second opener still fails (the lock is real) — the snapshot is the bridge.
    let second = TaodbMcp::new(data.clone(), "u1".into(), "p1".into());
    assert!(
        second.is_err(),
        "second MCP opener on the same data dir must fail while the first is alive"
    );
    // ...and the file remains readable without any store access.
    let snap_again = read_snapshot(&path);
    assert_eq!(snap_again["brief"]["items"].as_array().unwrap().len(), 1);

    // 4) Archiving the constraint removes it from the brief and the snapshot is refreshed.
    mcp.call_tool_json("taodb_forget", args(json!({"id": id, "mode": "archive"})))
        .expect("archive via MCP");
    let snap = read_snapshot(&path);
    assert!(
        snap["brief"]["items"].as_array().unwrap().is_empty(),
        "archived constraint must leave the brief: {snap}"
    );

    // 5) No temp files are left behind by the atomic replace.
    let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
    drop(mcp);
}

#[test]
fn snapshot_reflects_scoped_constraints_by_default_and_stays_valid_json() {
    let dir = tempdir::TempDir::new("taodb-brief-snapshot2").expect("tempdir");
    let data = dir.path().join("data");
    let path = snapshot_path(&data, "u1", "p1");
    let mcp = TaodbMcp::new(data.clone(), "u1".into(), "p1".into()).expect("mcp server");

    mcp.call_tool_json(
        "taodb_remember",
        args(json!({
            "text": "scoped rule: run cargo fmt before commit",
            "kind": "constraint",
            "tier": "scoped",
            "memory_type": "constraint",
        })),
    )
    .expect("remember scoped constraint");

    let snap = read_snapshot(&path);
    let items = snap["brief"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["tier"], "scoped");
    assert_eq!(snap["brief"]["counts"]["scoped"], 1);
    // Non-constraint memories never enter the brief snapshot.
    mcp.call_tool_json(
        "taodb_remember",
        args(json!({"text": "an ordinary event", "kind": "event"})),
    )
    .expect("remember event");
    let snap = read_snapshot(&path);
    assert_eq!(snap["brief"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(snap["brief"]["counts"]["candidates"], 1);
    drop(mcp);
}
