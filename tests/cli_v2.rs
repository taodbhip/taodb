//! v2 CLI contract: --version, brief/get/audit, v2 export/import, migrate, daemon + --socket.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use taodb::schema::ProvenanceV2;
use taodb::{Memory, MemoryType, RememberOptions, Store};

const BASE: i64 = 1_700_000_000_000_000_000;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_taodb")
}

fn run(args: &[&str], cwd: &Path) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(args)
        .current_dir(cwd)
        .env_remove("TAODB_MASTER_KEY")
        .env_remove("TAODB_DAEMON_SOCKET");
    cmd.output().expect("spawn taodb")
}

fn stdout(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}
fn stderr(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

/// Seed a v2 store at <root>/users/default/projects/default/db. Returns (constraint_id, narrative_id).
fn seed(root: &Path) -> (String, String) {
    let db = root.join("users/default/projects/default/db");
    std::fs::create_dir_all(&db).unwrap();
    let s = Store::open(&db).unwrap();
    let mut c = Memory::from_text("安全红线：禁止把 token 写进日志。");
    c.memory_type = MemoryType::Constraint;
    c.energy_floor = 0.9;
    c.time.absolute_ns = BASE;
    c.time.precision = "narrative".into();
    let cid = c.id.to_string();
    s.remember(
        &c,
        &RememberOptions {
            tier: Some("always".into()),
            provenance: Some(ProvenanceV2 {
                source: "user_confirmed".into(),
                authority: "user_confirmed".into(),
                actor: "user:alice".into(),
                session: None,
                model: None,
                confidence: 1.0,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let mut n = Memory::from_text("修复了 token 轮换的竞态条件。");
    n.time.absolute_ns = BASE + 100_000_000_000;
    n.time.precision = "narrative".into();
    n.space.containers = vec!["feature:auth".into()];
    let nid = n.id.to_string();
    s.put(&n).unwrap();
    (cid, nid)
}

#[test]
fn version_is_2_0_0() {
    let tmp = tempdir::TempDir::new("taodb-cli-v2").unwrap();
    let o = run(&["--version"], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o).trim(), "taodb 2.1.0");
}

#[test]
fn init_writes_v2_template_and_trust_env() {
    let tmp = tempdir::TempDir::new("taodb-cli-v2-init").unwrap();
    let proj = tmp.path().join("proj");
    let o = run(&["init", "--project-dir", proj.to_str().unwrap()], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    let mcp: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(proj.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(
        mcp["mcpServers"]["taodb"]["env"]["TAODB_TRUST_PROJECT_INSTRUCTIONS"],
        "1"
    );
    let instructions = std::fs::read_to_string(proj.join(".taodb/instructions.md")).unwrap();
    assert!(
        instructions.contains("taodb_brief"),
        "v2 instructions should mention brief"
    );
    assert!(instructions.contains("taodb_get"), "v2 instructions should mention get");
    assert!(
        instructions.contains("taodb_remember"),
        "v2 instructions should mention remember"
    );
    assert!(
        instructions.contains("taodb_maintain"),
        "v2 instructions should mention maintain"
    );
    assert!(
        !instructions.contains("taodb_memorize("),
        "old memorize() call should be retired from template (name kept only as alias)"
    );
}

#[test]
fn brief_get_audit_export_import_and_migrate() {
    let tmp = tempdir::TempDir::new("taodb-cli-v2-ops").unwrap();
    let root = tmp.path().join("a");
    let root2 = tmp.path().join("b");
    std::fs::create_dir_all(&root).unwrap();
    let (cid, nid) = seed(&root);

    // brief --json
    let o = run(&["brief", "--data", root.to_str().unwrap(), "--json"], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    let b: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(b["items"][0]["tier"], "always");
    assert_eq!(b["items"][0]["id"], cid);
    assert!(b["used_tokens"].as_u64().unwrap() > 0);
    assert_eq!(b["truncated"], false);
    // brief plain text
    let o = run(&["brief", "--data", root.to_str().unwrap()], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("安全红线"), "{}", stdout(&o));

    // get --json
    let o = run(
        &["get", "--data", root.to_str().unwrap(), "--id", &nid, "--json"],
        tmp.path(),
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let g: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(g["records"][0]["id"], nid);
    assert_eq!(g["records"][0]["kind"], "event");
    assert_eq!(g["records"][0]["status"], "active");
    assert_eq!(g["missing"].as_array().unwrap().len(), 0);
    // get missing → non-zero exit
    let o = run(
        &[
            "get",
            "--data",
            root.to_str().unwrap(),
            "--id",
            "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "--json",
        ],
        tmp.path(),
    );
    assert!(!o.status.success());
    let g: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(g["missing"].as_array().unwrap().len(), 1);

    // audit --verify
    let o = run(&["audit", "--data", root.to_str().unwrap(), "--verify"], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["ok"], true);
    assert!(v["count"].as_u64().unwrap() >= 2);
    // audit list (JSONL)
    let o = run(
        &["audit", "--data", root.to_str().unwrap(), "--limit", "10"],
        tmp.path(),
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let lines: Vec<serde_json::Value> = stdout(&o)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert!(
        lines.iter().any(|e| e["action"] == "remember"),
        "audit actions: {:?}",
        lines.iter().map(|e| e["action"].clone()).collect::<Vec<_>>()
    );
    assert!(
        lines
            .iter()
            .all(|e| e.get("hash").is_some() && e.get("prev_hash").is_some())
    );

    // export v2 → records + audit lines
    let exp = tmp.path().join("export.jsonl");
    let o = run(
        &[
            "export",
            "--data",
            root.to_str().unwrap(),
            "--output",
            exp.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let exp_lines: Vec<serde_json::Value> = std::fs::read_to_string(&exp)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let recs: Vec<&serde_json::Value> = exp_lines.iter().filter(|l| l["kind"] == "record").collect();
    assert_eq!(recs.len(), 2, "two records exported");
    assert_eq!(recs[0]["record"]["schema"], 2);
    assert_eq!(recs[0]["record"]["kind"], "constraint");
    assert!(
        exp_lines.iter().any(|l| l["kind"] == "audit"),
        "audit lines exported for inspection"
    );
    assert!(
        exp_lines
            .iter()
            .any(|l| l["kind"] == "record" && l["record"]["id"] == cid)
    );

    // import into a fresh root; export back and compare record ids
    let o = run(
        &[
            "import",
            "--data",
            root2.to_str().unwrap(),
            "--input",
            exp.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let exp2 = tmp.path().join("export2.jsonl");
    let o = run(
        &[
            "export",
            "--data",
            root2.to_str().unwrap(),
            "--output",
            exp2.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let exp2_lines: Vec<serde_json::Value> = std::fs::read_to_string(&exp2)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let mut ids1: Vec<String> = exp_lines
        .iter()
        .filter(|l| l["kind"] == "record")
        .map(|l| l["record"]["id"].as_str().unwrap().to_string())
        .collect();
    let mut ids2: Vec<String> = exp2_lines
        .iter()
        .filter(|l| l["kind"] == "record")
        .map(|l| l["record"]["id"].as_str().unwrap().to_string())
        .collect();
    ids1.sort();
    ids2.sort();
    assert_eq!(ids1, ids2, "roundtrip must preserve record ids");
    let imported = exp2_lines
        .iter()
        .find(|l| l["kind"] == "record" && l["record"]["id"] == cid)
        .unwrap();
    assert_eq!(imported["record"]["tier"], "always");
    assert_eq!(imported["record"]["version"]["revision"], 1);
    assert_eq!(imported["record"]["provenance"]["authority"], "user_confirmed");
    assert_eq!(imported["record"]["status"], "active");

    // migrate: already-v2 root reports schema 2; dry-run works on a copy and does not mutate
    let o = run(&["migrate", "--data", root.to_str().unwrap(), "--dry-run"], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    let m: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(m["schema_version"], 2);
    assert!(
        matches!(m["origin"].as_str(), Some("recorded") | Some("fresh-v2")),
        "origin={}",
        m["origin"]
    );
    let o = run(&["migrate", "--data", root.to_str().unwrap()], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("schema v2"));

    // invalid import aborts before writing anything
    let root3 = tmp.path().join("c");
    let bad = tmp.path().join("bad.jsonl");
    let good_line = exp_lines.iter().find(|l| l["kind"] == "record").unwrap().to_string();
    let mut bad_rec = exp_lines.iter().find(|l| l["kind"] == "record").unwrap().clone();
    let bad_id = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    bad_rec["record"]["id"] = serde_json::json!(bad_id);
    bad_rec["record"]["content"]["id"] = serde_json::json!(bad_id);
    bad_rec["record"]["schema"] = serde_json::json!(9);
    std::fs::write(&bad, format!("{good_line}\n{bad_rec}\n")).unwrap();
    let o = run(
        &[
            "import",
            "--data",
            root3.to_str().unwrap(),
            "--input",
            bad.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert!(!o.status.success(), "invalid record must abort import");
    assert!(stderr(&o).contains("导入中止"), "{}", stderr(&o));
    let o = run(&["export", "--data", root3.to_str().unwrap()], tmp.path());
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o).trim(), "", "failed import must not write any record");
}

#[test]
fn daemon_socket_audit_verify_and_shutdown() {
    let tmp = tempdir::TempDir::new("taodb-cli-v2-daemon").unwrap();
    let root = tmp.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    seed(&root);
    let sock = tmp.path().join("taodb.sock");
    let mut child = Command::new(bin())
        .args([
            "daemon",
            "--data",
            root.to_str().unwrap(),
            "--socket",
            sock.to_str().unwrap(),
        ])
        .current_dir(tmp.path())
        .env_remove("TAODB_MASTER_KEY")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn daemon");
    // wait for socket
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sock.exists() {
        if Instant::now() > deadline {
            panic!("daemon socket did not appear");
        }
        if let Ok(Some(st)) = child.try_wait() {
            panic!("daemon exited early: {st:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let client = taodb::DaemonClient::connect(&sock).expect("connect daemon");
    let pong = client.ping().expect("ping");
    assert_eq!(pong["ok"], true);
    assert_eq!(pong["version"], "2.1.0");
    let audit = client
        .maintain("default", "default", "audit", serde_json::json!({"limit": 10}))
        .expect("maintain audit");
    assert!(audit.is_object() || audit.is_array());
    // CLI via --socket: audit --verify (must send no extra args) and decay
    let o = run(
        &[
            "audit",
            "--data",
            root.to_str().unwrap(),
            "--socket",
            sock.to_str().unwrap(),
            "--verify",
        ],
        tmp.path(),
    );
    assert!(o.status.success(), "stderr={}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let o = run(
        &[
            "decay",
            "--data",
            root.to_str().unwrap(),
            "--user",
            "default",
            "--project",
            "default",
            "--socket",
            sock.to_str().unwrap(),
        ],
        tmp.path(),
    );
    assert!(o.status.success(), "stderr={}", stderr(&o));
    // graceful shutdown
    let _ = client.shutdown();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match child.try_wait().unwrap() {
            Some(status) => {
                assert!(status.success(), "daemon exit: {status:?}");
                break;
            }
            None => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    panic!("daemon did not shut down");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    assert!(!sock.exists(), "socket removed on shutdown");
}
