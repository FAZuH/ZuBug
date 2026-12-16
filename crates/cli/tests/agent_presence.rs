mod common;
use common::*;
use serde_json::{json, Value};

const AGENT: &str = "hunter-a";

fn presence_json(t: &T, agent: &str) -> Value {
    let data: String = t
        .db()
        .query_row(
            "SELECT data FROM agent_presence WHERE agent = ?1",
            [agent],
            |row| row.get(0),
        )
        .unwrap_or_else(|e| panic!("agent_presence row for {}: {}", agent, e));
    serde_json::from_str(&data).unwrap()
}

#[test]
fn agent_status_upsert_is_restart_safe() {
    let t = T::new();
    t.init();
    let out = t.zb_ok(&[
        "agent", "status",
        "--agent", AGENT,
        "--machine", "machine-a",
        "--session", "session-a",
        "--project", "project-a",
        "--lane", "hunt1/video",
        "--lane", "hunt1/web",
        "--state", "busy",
        "--json",
    ]);
    let first: Value = serde_json::from_str(&out).expect("agent status --json prints JSON");
    assert_eq!(first["agent"], json!(AGENT));
    assert_eq!(first["machine"], json!("machine-a"));
    assert_eq!(first["session"], json!("session-a"));
    assert_eq!(first["project"], json!("project-a"));
    assert_eq!(first["lanes"], json!(["hunt1/video", "hunt1/web"]));
    assert_eq!(first["state"], json!("busy"));
    assert!(first["last_seen"].is_string(), "{}", first);
    assert_eq!(first["first_seen"], first["last_seen"], "{}", first);

    // A fresh connection sees the row: the presence lives in the store,
    // not in the calling process.
    assert_eq!(presence_json(&t, AGENT), first);

    // A later report updates state and lanes and keeps first_seen.
    let out = t.zb_ok(&[
        "agent", "status", "--agent", AGENT, "--state", "idle", "--lane", "hunt1/web", "--json",
    ]);
    let second: Value = serde_json::from_str(&out).expect("agent status --json prints JSON");
    assert_eq!(second["state"], json!("idle"));
    assert_eq!(second["lanes"], json!(["hunt1/web"]));
    assert_eq!(second["first_seen"], first["first_seen"]);
    assert!(
        second["last_seen"].as_str().unwrap() >= first["last_seen"].as_str().unwrap(),
        "last_seen must not go backwards: {} -> {}",
        first["last_seen"],
        second["last_seen"]
    );
    assert_eq!(presence_json(&t, AGENT), second);
}

#[test]
fn agent_status_defaults_machine_state_and_empty_lanes() {
    let t = T::new();
    t.init();
    let out = t.zb_ok(&["agent", "status", "--agent", AGENT, "--json"]);
    let record: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(record["state"], json!("idle"));
    assert_eq!(record["lanes"], json!([]));
    assert_eq!(record["session"], json!(null));
    assert_eq!(record["project"], json!(null));
    assert!(
        record["machine"].as_str().map(|m| !m.is_empty()).unwrap_or(false),
        "machine defaults to the host name: {}",
        record
    );
}

#[test]
fn agent_status_heartbeat_keeps_identity_fields() {
    let t = T::new();
    t.init();
    t.zb_ok(&[
        "agent", "status",
        "--agent", AGENT,
        "--machine", "machine-a",
        "--session", "session-a",
        "--project", "project-a",
        "--lane", "hunt1/video",
        "--state", "busy",
    ]);
    // A later state-only report must not reset machine, session or lanes.
    t.zb_ok(&["agent", "status", "--agent", AGENT, "--state", "idle"]);
    let record = presence_json(&t, AGENT);
    assert_eq!(record["machine"], json!("machine-a"), "{}", record);
    assert_eq!(record["session"], json!("session-a"), "{}", record);
    assert_eq!(record["project"], json!("project-a"), "{}", record);
    assert_eq!(record["lanes"], json!(["hunt1/video"]), "{}", record);
    assert_eq!(record["state"], json!("idle"), "{}", record);
}

#[test]
fn agent_status_plain_output_has_no_trailing_tab() {
    let t = T::new();
    t.init();
    let out = t.zb_ok(&["agent", "status", "--agent", AGENT, "--machine", "machine-a"]);
    let line = out.trim_end_matches('\n');
    assert!(!line.ends_with('\t'), "{:?}", line);
    assert_eq!(line, format!("{}\tidle\tmachine-a", AGENT));
}

#[test]
fn init_migrates_a_v1_store_to_the_current_schema() {
    let t = T::new();
    t.init();
    // Rewind the store to v1: no presence table, version 1.
    t.db().execute("DROP TABLE agent_presence", []).unwrap();
    t.db()
        .execute("UPDATE schema_version SET version = 1", [])
        .unwrap();
    let table: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_presence'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(table, 0, "the fixture really is a v1 store");
    let (code, out, _err) = t.run(&["doctor"]);
    assert_eq!(code, 1, "a v1 store is reported as behind: {}", out);
    assert!(out.contains("run zb init"), "{}", out);
    t.zb_ok(&["init"]);
    let version: i64 = t
        .db()
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, zb_core::store::SCHEMA_VERSION);
    t.zb_ok(&[
        "agent", "status", "--agent", AGENT, "--machine", "machine-a", "--state", "busy", "--json",
    ]);
    assert_eq!(presence_json(&t, AGENT)["state"], json!("busy"));
}

#[test]
fn agent_status_rejects_unknown_state_and_missing_agent() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["agent", "status", "--agent", AGENT, "--state", "zzz"]);
    assert_ne!(code, 0);
    assert!(err.contains("zzz") && err.contains("busy"), "{}", err);
    let (code, _out, err) = t.run(&["agent", "status", "--state", "busy"]);
    assert_ne!(code, 0);
    assert!(err.contains("--agent"), "{}", err);
}
