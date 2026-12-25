mod common;
use common::*;
use serde_json::{json, Value};

const AGENT: &str = "hunter-a";

fn queue(t: &T, agent: &str) {
    zb_core::store::Store::new(t.root.clone())
        .agent_event_append(agent, "control", &json!({"action": "pause"}), None)
        .unwrap();
}

fn poll(t: &T, agent: &str) -> Value {
    let out = t.zb_ok(&["agent", "events", "--agent", agent, "--json"]);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("agent events --json: {}: {}", e, out))
}

fn event_list(poll: &Value) -> &Vec<Value> {
    poll["events"].as_array().expect("events array")
}

#[test]
fn agent_events_are_addressed_and_acked() {
    let t = T::new();
    t.init();
    for agent in ["hunter-a", "hunter-a", "hunter-b", "hunter-b"] {
        queue(&t, agent);
    }

    let a = poll(&t, "hunter-a");
    assert_eq!(event_list(&a).len(), 2, "{}", a);
    assert_eq!(event_list(&poll(&t, "hunter-b")).len(), 2);

    // Ack A through its last event: A stops being redelivered, B is untouched.
    let seq = event_list(&a).last().unwrap()["seq"].as_i64().unwrap();
    let acked: Value = serde_json::from_str(&t.zb_ok(&[
        "agent", "events", "--agent", "hunter-a", "--ack", &seq.to_string(), "--json",
    ]))
    .unwrap();
    assert_eq!(acked["acked_through"], json!(seq));
    assert!(event_list(&acked).is_empty(), "{}", acked);
    assert!(event_list(&poll(&t, "hunter-a")).is_empty());
    assert_eq!(event_list(&poll(&t, "hunter-b")).len(), 2);
}

#[test]
fn agent_events_cursor_older_than_retention_errors() {
    let t = T::new();
    t.init();
    queue(&t, AGENT);
    assert_eq!(event_list(&poll(&t, AGENT)).len(), 1);

    // Age the event past retention; the next poll prunes it and refuses the
    // old cursor instead of silently skipping the event.
    t.db()
        .execute(
            "UPDATE agent_events SET created_at = '2000-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    let (code, _out, err) = t.run(&[
        "agent", "events", "--agent", AGENT, "--cursor", "0",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("retention"), "{}", err);
    assert!(err.contains("cursor 0"), "{}", err);
}

#[test]
fn init_migrates_a_v2_store_to_the_current_schema() {
    let t = T::new();
    t.init();
    // Rewind to v2, the presence schema: no agent events yet.
    let conn = t.db();
    conn.execute_batch(
        "DROP TABLE agent_events;
         DROP TABLE agent_event_meta;
         DROP TABLE agent_control_audit;
         UPDATE schema_version SET version = 2;",
    )
    .unwrap();
    t.zb_ok(&["init"]);
    let audit: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_control_audit'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(audit, 1, "the v4 migration created the audit table");
    let version: i64 = t
        .db()
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, zb_core::store::SCHEMA_VERSION);
    let indexes: Vec<String> = t
        .db()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'agent_events' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    for name in [
        "agent_events_agent_seq",
        "agent_events_created",
        "agent_events_dedupe",
    ] {
        assert!(indexes.iter().any(|index| index == name), "{}: {:?}", name, indexes);
    }
    let out = t.zb_ok(&["agent", "events", "--agent", AGENT, "--json"]);
    let page: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(page["agent"], json!(AGENT));
    assert!(event_list(&page).is_empty());
}

#[test]
fn agent_events_rejects_bad_input() {
    let t = T::new();
    t.init();
    for limit in ["0", "1001"] {
        let (code, _out, err) =
            t.run(&["agent", "events", "--agent", AGENT, "--limit", limit]);
        assert_ne!(code, 0, "limit {}", limit);
        assert!(err.contains("limit"), "{}", err);
    }
    let (code, _out, err) = t.run(&["agent", "events", "--agent", AGENT, "--cursor", "-1"]);
    assert_ne!(code, 0);
    assert!(err.contains("cursor"), "{}", err);
    let (code, _out, err) = t.run(&["agent", "events"]);
    assert_ne!(code, 0);
    assert!(err.contains("--agent"), "{}", err);
}
