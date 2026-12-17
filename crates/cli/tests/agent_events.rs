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

fn events_of<'a>(poll: &'a Value, kind: &str) -> Vec<&'a Value> {
    event_list(poll)
        .iter()
        .filter(|event| event["kind"] == json!(kind))
        .collect()
}

fn lane_record(t: &T, hunt: &str, stem: &str) -> Value {
    let path = t.root.join("lanes").join(hunt).join(format!("{}.json", stem));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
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
    let list = events_of(&first, "claim_expiring");
    assert_eq!(list.len(), 1, "{}", first);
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
    let redelivered = events_of(&second, "claim_expiring");
    assert_eq!(redelivered.len(), 1, "{}", second);
    assert_eq!(redelivered[0]["seq"], list[0]["seq"]);

    // A moved lease deadline is a new window: one more warning, about the
    // new deadline only.
    set_lease(&t, &hunt, "video", 500);
    let third = poll(&t, AGENT);
    let warnings = events_of(&third, "claim_expiring");
    assert_eq!(warnings.len(), 2, "{}", third);
    assert_ne!(warnings[1]["seq"], list[0]["seq"]);
    let record = lane_record(&t, &hunt, "video");
    assert_eq!(
        warnings[1]["payload"]["lease_until"],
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
    assert!(events_of(&poll(&t, AGENT), "claim_expiring").is_empty());
    // An expired claim is not a warning: the lease already passed.
    set_lease(&t, &hunt, "video", -60);
    assert!(events_of(&poll(&t, AGENT), "claim_expiring").is_empty());
}

#[test]
fn lane_claim_enqueues_one_assignment_event_for_the_claiming_agent() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "claim", "lane1/video", "--agent", AGENT, "--ttl", "2h"]);

    let page = poll(&t, AGENT);
    let assignments = events_of(&page, "assignment");
    assert_eq!(assignments.len(), 1, "{}", page);
    let payload = &assignments[0]["payload"];
    let record = lane_record(&t, &hunt, "video");
    assert_eq!(payload["lane"], json!(format!("{}/video", hunt)));
    assert_eq!(payload["hunt"], json!(hunt));
    assert_eq!(payload["agent"], json!(AGENT));
    assert_eq!(payload["attempt"], json!(1));
    assert_eq!(payload["nonce"], record["claim"]["nonce"]);
    assert_eq!(payload["lease_until"], record["claim"]["lease_until"]);

    // Addressed to the holder: another agent's channel is empty.
    assert!(event_list(&poll(&t, "hunter-b")).is_empty());

    // A redelivered page repeats the same event, never a second one.
    let again = poll(&t, AGENT);
    let repeated = events_of(&again, "assignment");
    assert_eq!(repeated.len(), 1, "{}", again);
    assert_eq!(repeated[0]["seq"], assignments[0]["seq"]);

    // Reassignment: once the lease expired, the next agent to claim gets its
    // own assignment (attempt 2) and the old holder's event is untouched.
    set_lease(&t, &hunt, "video", -60);
    t.zb_ok(&["lane", "claim", "lane1/video", "--agent", "hunter-b", "--ttl", "2h"]);
    let b = poll(&t, "hunter-b");
    let b_assignments = events_of(&b, "assignment");
    assert_eq!(b_assignments.len(), 1, "{}", b);
    assert_eq!(b_assignments[0]["payload"]["agent"], json!("hunter-b"));
    assert_eq!(b_assignments[0]["payload"]["attempt"], json!(2));
    assert_eq!(events_of(&poll(&t, AGENT), "assignment").len(), 1);
}

#[test]
fn a_failed_assignment_append_rolls_the_claim_back() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    // Force the wake append to fail after the claim was written.
    t.db().execute("DROP TABLE agent_events", []).unwrap();
    let (code, _out, err) = t.run(&[
        "lane", "claim", "lane1/video", "--agent", AGENT, "--ttl", "2h",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("assignment event failed"), "{}", err);
    let record = lane_record(&t, &hunt, "video");
    assert!(record["claim"].is_null(), "the claim rolled back: {}", record);
    assert_eq!(record["state"], json!("open"));
}

#[test]
fn a_failed_reassignment_append_restores_the_previous_claim() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "claim", "lane1/video", "--agent", AGENT, "--ttl", "2h"]);
    // The lease expired: another agent may take the lane.
    set_lease(&t, &hunt, "video", -60);
    let before = lane_record(&t, &hunt, "video");
    // Force the wake append of the reassignment to fail.
    t.db().execute("DROP TABLE agent_events", []).unwrap();
    let (code, _out, err) = t.run(&[
        "lane", "claim", "lane1/video", "--agent", "hunter-b", "--ttl", "2h",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("assignment event failed"), "{}", err);
    // Exactly the previous claim: same holder, nonce, attempt and state.
    let after = lane_record(&t, &hunt, "video");
    assert_eq!(after, before);
    assert_eq!(after["claim"]["agent"], json!(AGENT));
    assert_eq!(after["claim"]["nonce"], before["claim"]["nonce"]);
    assert_eq!(after["claim"]["attempt"], json!(1));
    assert_eq!(after["state"], json!("claimed"));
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
    // The claim queued an assignment and the poll a claim warning: two
    // addressed events each, none for the other agent.
    assert_eq!(event_list(&a).len(), 2, "{}", a);
    assert_eq!(event_list(&b).len(), 2, "{}", b);
    assert!(event_list(&a)
        .iter()
        .all(|event| event["payload"]["agent"] == json!("hunter-a")));
    assert!(event_list(&b)
        .iter()
        .all(|event| event["payload"]["agent"] == json!("hunter-b")));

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
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&[
        "lane", "claim", "lane1/video", "--agent", AGENT, "--ttl", "2h",
    ]);
    set_lease(&t, &hunt, "video", 600);
    let first = poll(&t, AGENT);
    // The claim's assignment plus its claim warning.
    assert_eq!(event_list(&first).len(), 2, "{}", first);

    // Age the events past retention; the next poll prunes it and refuses the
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
