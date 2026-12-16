mod common;
use common::*;
use serde_json::{json, Value};
use std::path::Path;

const AGENT: &str = "hunter-a";

fn setup(t: &T) -> String {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    let dir = t.zb_ok(&["path", "--hunt", "lane1"]).trim().to_string();
    Path::new(&dir)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string()
}

fn set_lease(t: &T, hunt: &str, stem: &str, seconds: i64) {
    let path = t.root.join("lanes").join(hunt).join(format!("{}.json", stem));
    let mut record: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    record["claim"]["lease_until"] = json!(
        (chrono::Utc::now() + chrono::Duration::seconds(seconds))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    );
    std::fs::write(&path, serde_json::to_string(&record).unwrap()).unwrap();
}

fn poll(t: &T, agent: &str) -> Value {
    let out = t.zb_ok(&["agent", "events", "--agent", agent, "--json"]);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("agent events --json: {}: {}", e, out))
}

fn event_list(poll: &Value) -> &Vec<Value> {
    poll["events"].as_array().expect("events array")
}

#[test]
fn claim_expiry_producer_emits_one_event_per_window() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&[
        "lane", "claim", "lane1/video", "--agent", AGENT, "--ttl", "2h",
    ]);
    // Inside the warning window: min(ttl/4, 900) = 900 for the default 2h.
    set_lease(&t, &hunt, "video", 600);

    let first = poll(&t, AGENT);
    let list = event_list(&first);
    assert_eq!(list.len(), 1, "{}", first);
    assert_eq!(list[0]["kind"], json!("claim_expiring"));
    let payload = &list[0]["payload"];
    assert_eq!(payload["lane"], json!(format!("{}/video", hunt)));
    assert_eq!(payload["agent"], json!(AGENT));
    assert_eq!(payload["attempt"], json!(1));
    assert_eq!(payload["warning_window_seconds"], json!(900));
    let expires_in = payload["expires_in_seconds"].as_i64().unwrap();
    assert!((0..=900).contains(&expires_in), "{}", payload);

    // The unacked event is redelivered, but the producer does not enqueue a
    // second one for the same claim window.
    let second = poll(&t, AGENT);
    assert_eq!(event_list(&second).len(), 1, "{}", second);
    assert_eq!(event_list(&second)[0]["seq"], list[0]["seq"]);

    // A moved lease deadline is a new window: one more warning, about the
    // new deadline only.
    set_lease(&t, &hunt, "video", 500);
    let third = poll(&t, AGENT);
    assert_eq!(event_list(&third).len(), 2, "{}", third);
    assert_ne!(event_list(&third)[1]["seq"], list[0]["seq"]);
    let path = t.root.join("lanes").join(&hunt).join("video.json");
    let record: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        event_list(&third)[1]["payload"]["lease_until"],
        record["claim"]["lease_until"]
    );
}

#[test]
fn claim_expiry_producer_ignores_claims_outside_the_window() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&[
        "lane", "claim", "lane1/video", "--agent", AGENT, "--ttl", "2h",
    ]);
    // Two hours left is far outside the 900s window.
    set_lease(&t, &hunt, "video", 7200);
    assert!(event_list(&poll(&t, AGENT)).is_empty());
    // An expired claim is not a warning: the lease already passed.
    set_lease(&t, &hunt, "video", -60);
    assert!(event_list(&poll(&t, AGENT)).is_empty());
}

#[test]
fn agent_events_are_addressed_and_acked() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    t.zb_ok(&[
        "lane", "claim", "lane1/video", "--agent", "hunter-a", "--ttl", "2h",
    ]);
    t.zb_ok(&[
        "lane", "claim", "lane1/poc", "--agent", "hunter-b", "--ttl", "2h",
    ]);
    set_lease(&t, &hunt, "video", 600);
    set_lease(&t, &hunt, "poc", 600);

    let a = poll(&t, "hunter-a");
    let b = poll(&t, "hunter-b");
    assert_eq!(event_list(&a).len(), 1, "{}", a);
    assert_eq!(event_list(&b).len(), 1, "{}", b);
    assert_eq!(event_list(&a)[0]["payload"]["agent"], json!("hunter-a"));
    assert_eq!(event_list(&b)[0]["payload"]["agent"], json!("hunter-b"));

    // Ack A's event: it stops being redelivered, B's event is untouched.
    let seq = event_list(&a)[0]["seq"].as_i64().unwrap();
    let acked: Value = serde_json::from_str(&t.zb_ok(&[
        "agent", "events", "--agent", "hunter-a", "--ack", &seq.to_string(), "--json",
    ]))
    .unwrap();
    assert_eq!(acked["acked_through"], json!(seq));
    assert!(event_list(&acked).is_empty(), "{}", acked);
    assert!(event_list(&poll(&t, "hunter-a")).is_empty());
    assert_eq!(event_list(&poll(&t, "hunter-b")).len(), 1);
}

#[test]
fn agent_events_cursor_older_than_retention_errors() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&[
        "lane", "claim", "lane1/video", "--agent", AGENT, "--ttl", "2h",
    ]);
    set_lease(&t, &hunt, "video", 600);
    let first = poll(&t, AGENT);
    assert_eq!(event_list(&first).len(), 1, "{}", first);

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
