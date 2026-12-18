mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn setup(t: &T) -> String {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    hunt_component(t, "lane1")
}

fn hunt_component(t: &T, reference: &str) -> String {
    let dir = t.zb_ok(&["path", "--hunt", reference]).trim().to_string();
    Path::new(&dir)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string()
}

fn lane_file(t: &T, hunt: &str, kind: &str) -> PathBuf {
    t.root
        .join("lanes")
        .join(hunt)
        .join(format!("{}.json", kind))
}

fn record(t: &T, hunt: &str, kind: &str) -> Value {
    t.read_json(&lane_file(t, hunt, kind))
}

fn edit_record(t: &T, hunt: &str, kind: &str, edit: impl FnOnce(&mut Value)) {
    let path = lane_file(t, hunt, kind);
    let mut value = t.read_json(&path);
    edit(&mut value);
    t.write_json(&path, &value);
}

fn lease_seconds_from_now(t: &T, hunt: &str, kind: &str, seconds: i64) {
    edit_record(t, hunt, kind, |value| {
        let lease = (chrono::Utc::now() + chrono::Duration::seconds(seconds))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        value["claim"]["lease_until"] = json!(lease);
    });
}

fn events(t: &T) -> Vec<Value> {
    std::fs::read_to_string(t.root.join("lanes/events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("lane event is JSON"))
        .collect()
}

fn event_count(t: &T, action: &str) -> usize {
    events(t)
        .iter()
        .filter(|e| e["action"] == json!(action))
        .count()
}

fn walk_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        out.push(path.clone());
        if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
            walk_paths(&path, out);
        }
    }
}

fn nonce_of(claim: &Value) -> String {
    claim["nonce"].as_str().expect("claim nonce").to_string()
}

#[test]
fn lane_open_list_show_roundtrip_with_atomic_storage() {
    let t = T::new();
    let hunt = setup(&t);
    let path = t
        .zb_ok(&[
            "lane",
            "open",
            "lane1",
            "--kind",
            "video",
            "--priority",
            "high",
            "--source-event",
            "poc_video_pass",
            "--requires",
            "lane1/poc",
        ])
        .trim()
        .to_string();
    let expected = lane_file(&t, &hunt, "video");
    assert_eq!(PathBuf::from(&path), expected);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["version"], json!(1));
    assert_eq!(value["lane"], json!(format!("{}/video", hunt)));
    assert_eq!(value["hunt"], json!(hunt));
    assert_eq!(value["kind"], json!("video"));
    assert_eq!(value["state"], json!("open"));
    assert_eq!(value["priority"], json!("high"));
    assert_eq!(value["part"], Value::Null);
    assert_eq!(value["parent"], Value::Null);
    assert_eq!(value["source_event"]["event"], json!("poc_video_pass"));
    assert_eq!(value["requires"], json!([format!("{}/poc", hunt)]));
    assert_eq!(value["claim"], Value::Null);
    assert_eq!(value["inputs"], json!([]));
    assert_eq!(value["outputs"], json!([]));
    assert_eq!(value["result"], Value::Null);
    assert!(value["created_at"].as_str().unwrap().ends_with('Z'));

    let mut paths = vec![];
    walk_paths(&t.root.join("lanes"), &mut paths);
    for path in &paths {
        assert!(
            !path
                .file_name()
                .map(|n| n.to_string_lossy().starts_with(".zb-tmp-"))
                .unwrap_or(false),
            "atomic writes leave no temp files: {}",
            path.display()
        );
    }
    let listed: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "list", "--json"])).expect("list JSON");
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["lane"], value["lane"]);
    let text = t.zb_ok(&["lane", "list"]);
    assert!(text.contains(&format!("{}/video", hunt)), "{}", text);
    assert!(text.contains("open"), "{}", text);
    assert_eq!(
        serde_json::from_str::<Value>(&t.zb_ok(&["lane", "list", "--kind", "video", "--json"]))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    for empty in [
        vec!["lane", "list", "--kind", "poc", "--json"],
        vec!["lane", "list", "--hunt", "other", "--json"],
        vec!["lane", "list", "--state", "done", "--json"],
    ] {
        let listed: Value = serde_json::from_str(&t.zb_ok(&empty)).unwrap();
        assert_eq!(listed, json!([]), "{:?}", empty);
    }
    assert_eq!(
        serde_json::from_str::<Value>(&t.zb_ok(&[
            "lane",
            "list",
            "--hunt",
            "lane1",
            "--state",
            "open",
            "--available",
            "--json"
        ]))
        .unwrap()
        .as_array()
        .unwrap()
        .len(),
        1
    );

    let shown: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "show", &format!("{}/video", hunt), "--json"]))
            .unwrap();
    assert_eq!(shown, value);
    let text = t.zb_ok(&["lane", "show", &format!("{}/video", hunt)]);
    assert!(text.contains(&format!("lane: {}/video", hunt)), "{}", text);
    assert!(text.contains("state: open"), "{}", text);

    let (code, _, err) = t.run(&["lane", "show", &format!("{}/missing", hunt)]);
    assert_eq!(code, 1);
    assert!(err.contains("lane not found"), "{}", err);
    let (code, _, err) = t.run(&["lane", "open", "lane1", "--kind", "video"]);
    assert_eq!(code, 1);
    assert!(err.contains("lane already exists"), "{}", err);
    let (code, _, err) = t.run(&["lane", "open", "nope", "--kind", "video"]);
    assert_eq!(code, 1);
    assert!(err.contains("hunt not found"), "{}", err);
}

#[test]
fn lane_ids_reject_traversal_and_invalid_tokens() {
    let t = T::new();
    setup(&t);
    for args in [
        vec!["lane", "open", "lane1", "--kind", "../x"],
        vec!["lane", "open", "lane1", "--kind", "Video"],
        vec!["lane", "open", "lane1", "--kind", "vid eo"],
        vec!["lane", "show", "../video"],
        vec!["lane", "show", "lane1/.."],
        vec!["lane", "show", "lane1/video/../../x"],
        vec!["lane", "show", "/abs/video"],
        vec!["lane", "claim", "lane1/../x", "--agent", "a/b"],
    ] {
        let (code, _, err) = t.run(&args);
        assert_eq!(code, 1, "{:?} must be refused: {}", args, err);
        assert!(
            err.contains("invalid lane"),
            "{:?} names the invalid lane: {}",
            args,
            err
        );
    }
    let (code, _, err) = t.run(&["lane", "open", "../evil", "--kind", "video"]);
    assert_eq!(code, 1);
    assert!(err.contains("invalid hunt ref"), "{}", err);
    assert!(
        !t.root.join("lanes").join("..").join("evil").exists(),
        "no path outside lanes is created"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&t.zb_ok(&["lane", "list", "--json"])).unwrap(),
        json!([])
    );
}

#[test]
fn lane_claim_heartbeat_release_roundtrip() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    let claim: Value = serde_json::from_str(&t.zb_ok(&[
        "lane",
        "claim",
        &lane,
        "--agent",
        "a/video",
        "--ttl",
        "1h",
        "--session",
        "ses_1",
        "--json",
    ]))
    .expect("claim JSON");
    assert_eq!(claim["attempt"], json!(1));
    assert_eq!(claim["ttl_seconds"], json!(3600));
    let nonce = nonce_of(&claim);
    assert_eq!(nonce.len(), 32);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["state"], json!("claimed"));
    assert_eq!(value["claim"]["agent"], json!("a/video"));
    assert_eq!(value["claim"]["session"], json!("ses_1"));
    assert_eq!(value["claim"]["attempt"], json!(1));

    let (code, _, err) = t.run(&["lane", "claim", &lane, "--agent", "b/video"]);
    assert_eq!(code, 1);
    assert!(err.contains("lane claimed by a/video"), "{}", err);

    let (code, _, err) = t.run(&["lane", "heartbeat", &lane, "--nonce", "deadbeef"]);
    assert_eq!(code, 1);
    assert!(err.contains("claim lost (fenced)"), "{}", err);

    let out = t.zb_ok(&[
        "lane",
        "heartbeat",
        &lane,
        "--nonce",
        &nonce,
        "--phase",
        "record",
        "--percent",
        "40",
        "--note",
        "recording",
    ]);
    assert!(out.contains("expires_in_seconds="), "{}", out);
    assert!(out.contains("expiring=false"), "{}", out);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["state"], json!("working"));
    assert_eq!(value["progress"]["phase"], json!("record"));
    assert_eq!(value["progress"]["percent"], json!(40));
    assert_eq!(value["progress"]["note"], json!("recording"));

    let (code, _, err) = t.run(&["lane", "release", &lane, "--nonce", "deadbeef"]);
    assert_eq!(code, 1);
    assert!(err.contains("claim lost (fenced)"), "{}", err);

    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce,
        "--outcome",
        "done",
        "--note",
        "shipped",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["claim"], Value::Null);
    assert_eq!(value["state"], json!("done"));
    assert_eq!(value["result"]["outcome"], json!("done"));
    assert_eq!(value["result"]["note"], json!("shipped"));
    assert_eq!(value["result"]["by"], json!("a/video"));
    let (code, _, err) = t.run(&["lane", "claim", &lane, "--agent", "b/video"]);
    assert_eq!(code, 1);
    assert!(err.contains("not claimable"), "{}", err);

    // A release without an outcome returns the lane to the pool.
    t.zb_ok(&["lane", "open", "lane1", "--kind", "review"]);
    let review = format!("{}/review", hunt);
    let claim: Value = serde_json::from_str(
        &t.zb_ok(&["lane", "claim", &review, "--agent", "a/review", "--json"]),
    )
    .unwrap();
    t.zb_ok(&["lane", "release", &review, "--nonce", &nonce_of(&claim)]);
    assert_eq!(record(&t, &hunt, "review")["state"], json!("open"));
    // Attempts stay strictly increasing across a release even though the
    // claim (and its attempt) is cleared from the record: the event log is
    // the lane's memory.
    let again: Value = serde_json::from_str(
        &t.zb_ok(&["lane", "claim", &review, "--agent", "b/review", "--json"]),
    )
    .unwrap();
    assert_eq!(again["attempt"], json!(2));
}

#[test]
fn expired_lease_is_claimable_and_fences_the_old_holder() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    let first: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "a/video", "--ttl", "1s", "--json",
    ]))
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let available: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "list", "--available", "--json"])).unwrap();
    assert_eq!(
        available.as_array().unwrap().len(),
        1,
        "expired leases are available"
    );
    let second: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "b/video", "--ttl", "1h", "--json",
    ]))
    .unwrap();
    assert_eq!(second["attempt"], json!(2));
    assert_ne!(nonce_of(&first), nonce_of(&second));
    for args in [
        vec!["lane", "heartbeat", &lane, "--nonce", &nonce_of(&first)],
        vec!["lane", "release", &lane, "--nonce", &nonce_of(&first)],
    ] {
        let (code, _, err) = t.run(&args);
        assert_eq!(code, 1, "{:?}", args);
        assert!(err.contains("claim lost (fenced)"), "{}", err);
    }
    assert_eq!(event_count(&t, "expire"), 1);
    assert_eq!(event_count(&t, "claim"), 2);
}

#[test]
fn lane_load_groups_claims_by_machine() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    let video = format!("{}/video", hunt);
    let poc = format!("{}/poc", hunt);
    t.zb_ok(&["lane", "claim", &video, "--agent", "a/video", "--ttl", "1h"]);
    t.zb_ok(&["lane", "claim", &poc, "--agent", "b/poc", "--ttl", "1h"]);
    // One claim moves to another machine; the other records progress.
    edit_record(&t, &hunt, "poc", |value| {
        value["claim"]["machine"] = json!("m2")
    });
    edit_record(&t, &hunt, "video", |value| {
        let claimed = (chrono::Utc::now() - chrono::Duration::seconds(60))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        value["claim"]["claimed_at"] = json!(claimed);
        value["claim"]["heartbeat_at"] = json!(claimed);
        value["progress"] = json!({
            "updated_at": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
        });
    });
    let rows: Value = serde_json::from_str(&t.zb_ok(&["lane", "load", "--json"])).unwrap();
    let rows = rows.as_array().unwrap();
    let m2 = rows.iter().find(|r| r["machine"] == json!("m2")).unwrap();
    assert_eq!(m2["live"], json!(1));
    assert_eq!(m2["claimed"], json!(1));
    assert_eq!(m2["working"], json!(0));
    let other: Vec<&Value> = rows
        .iter()
        .filter(|r| r["machine"] != json!("m2"))
        .collect();
    assert_eq!(other.len(), 1);
    assert_eq!(other[0]["live"], json!(1));
    assert_eq!(other[0]["working"], json!(1));
    // An expired claim is counted apart and does not load the machine.
    lease_seconds_from_now(&t, &hunt, "poc", -5);
    let rows: Value = serde_json::from_str(&t.zb_ok(&["lane", "load", "--json"])).unwrap();
    let m2 = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["machine"] == json!("m2"))
        .unwrap();
    assert_eq!(m2["live"], json!(0));
    assert_eq!(m2["expired"], json!(1));
    let text = t.zb_ok(&["lane", "load"]);
    assert!(
        text.starts_with("machine\tlive\tworking\tclaimed\texpired\n"),
        "{}",
        text
    );
    assert!(text.contains("m2\t0\t0\t0\t1"), "{}", text);
}

#[test]
fn fence_errors_name_missing_claim_and_nonce_mismatch() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    let video = format!("{}/video", hunt);
    let poc = format!("{}/poc", hunt);
    let claim: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &video, "--agent", "a/video", "--ttl", "1h", "--json",
    ]))
    .unwrap();
    let nonce = nonce_of(&claim);
    // No claim on the poc lane: the error says so, not a generic fence.
    let (code, _, err) = t.run(&["lane", "heartbeat", &poc, "--nonce", "abc123"]);
    assert_ne!(code, 0, "{}", err);
    assert!(err.contains("no live claim"), "{}", err);
    assert!(err.contains("lane_show --json"), "{}", err);
    // A wrong nonce on the claimed lane names the attempt and the recovery.
    let (code, _, err) = t.run(&[
        "lane",
        "release",
        &video,
        "--nonce",
        "deadbeef",
        "--outcome",
        "done",
    ]);
    assert_ne!(code, 0, "{}", err);
    assert!(err.contains("nonce mismatch on attempt 1"), "{}", err);
    assert!(err.contains("lane_show --json"), "{}", err);
    // Both refusals left the record and event log untouched.
    let record = record(&t, &hunt, "video");
    assert_eq!(record["claim"]["nonce"], json!(nonce));
    assert_eq!(record["state"], json!("claimed"));
    assert_eq!(event_count(&t, "release"), 0);
    // The real nonce still works.
    t.zb_ok(&["lane", "heartbeat", &video, "--nonce", &nonce]);
}

#[test]
fn expiry_warning_fires_once_per_attempt() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    let claim: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "a/video", "--ttl", "60s", "--json",
    ]))
    .unwrap();
    let nonce = nonce_of(&claim);
    lease_seconds_from_now(&t, &hunt, "video", 5);
    let out = t.zb_ok(&["lane", "heartbeat", &lane, "--nonce", &nonce]);
    assert!(out.contains("expiring=true"), "{}", out);
    assert!(out.contains("WARNING"), "{}", out);
    assert!(out.contains("expires_in_seconds="), "{}", out);
    assert_eq!(
        event_count(&t, "expiring"),
        1,
        "one expiring event per attempt"
    );
    // The heartbeat renewed the lease, so the next one is no longer inside the window.
    let out = t.zb_ok(&["lane", "heartbeat", &lane, "--nonce", &nonce]);
    assert!(out.contains("expiring=false"), "{}", out);
    lease_seconds_from_now(&t, &hunt, "video", 5);
    t.zb_ok(&["lane", "heartbeat", &lane, "--nonce", &nonce]);
    assert_eq!(event_count(&t, "expiring"), 1, "still one per attempt");
    // A new claim attempt gets its own warning.
    lease_seconds_from_now(&t, &hunt, "video", -5);
    let claim: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "b/video", "--ttl", "60s", "--json",
    ]))
    .unwrap();
    assert_eq!(claim["attempt"], json!(2));
    lease_seconds_from_now(&t, &hunt, "video", 5);
    t.zb_ok(&["lane", "heartbeat", &lane, "--nonce", &nonce_of(&claim)]);
    assert_eq!(event_count(&t, "expiring"), 2, "one per attempt");
    let shown: Value = serde_json::from_str(&t.zb_ok(&["lane", "show", &lane, "--json"])).unwrap();
    assert_eq!(shown["expiring"], json!(false));
}

#[test]
fn lane_list_mine_reports_expiry_and_needs_agent_identity() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "review"]);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "a/video", "--ttl", "60s", "--json",
    ]);
    let (code, _, err) = t.run_env(&["lane", "list", "--mine"], &[("ZB_AGENT_ID", "")]);
    assert_eq!(code, 1);
    assert!(err.contains("ZB_AGENT_ID"), "{}", err);
    let mine: Value = serde_json::from_str(&t.zb_ok_env(
        &["lane", "list", "--mine", "--json"],
        &[("ZB_AGENT_ID", "a/video")],
    ))
    .unwrap();
    assert_eq!(mine.as_array().unwrap().len(), 1);
    assert_eq!(mine[0]["lane"], json!(lane));
    assert!(mine[0]["expires_in_seconds"].as_i64().unwrap() > 0);
    assert_eq!(mine[0]["expiring"], json!(false));
    let other: Value = serde_json::from_str(&t.zb_ok_env(
        &["lane", "list", "--mine", "--json"],
        &[("ZB_AGENT_ID", "b/video")],
    ))
    .unwrap();
    assert_eq!(other, json!([]));
    // Filters compose: a live claim is not available, an expired one is.
    let (code, out, err) = t.run_env(
        &["lane", "list", "--mine", "--available"],
        &[("ZB_AGENT_ID", "a/video")],
    );
    assert_eq!(code, 0, "{}", err);
    assert_eq!(out.trim(), "", "a live claim is not available");
    lease_seconds_from_now(&t, &hunt, "video", 5);
    let mine: Value = serde_json::from_str(&t.zb_ok_env(
        &["lane", "list", "--mine", "--json"],
        &[("ZB_AGENT_ID", "a/video")],
    ))
    .unwrap();
    assert_eq!(mine[0]["expiring"], json!(true));
    let text = t.zb_ok_env(&["lane", "list", "--mine"], &[("ZB_AGENT_ID", "a/video")]);
    let columns: Vec<&str> = text.trim_end().split('\t').collect();
    assert_eq!(columns.len(), 14, "{}", text);
    assert_eq!(columns[12], "1", "expiring column: {}", text);
    lease_seconds_from_now(&t, &hunt, "video", -5);
    let expired: Value = serde_json::from_str(&t.zb_ok_env(
        &[
            "lane",
            "list",
            "--agent",
            "a/video",
            "--available",
            "--json",
        ],
        &[],
    ))
    .unwrap();
    assert_eq!(
        expired.as_array().unwrap().len(),
        1,
        "--agent A --available finds A's expired claim"
    );
}

#[test]
fn lane_ttl_is_bounded_from_cli_and_config() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    for ttl in ["9223372036854775807", "1000000000000000", "31d"] {
        let (code, _, err) = t.run(&["lane", "claim", &lane, "--agent", "a/video", "--ttl", ttl]);
        assert_eq!(code, 1, "ttl {ttl} must be refused");
        assert!(err.contains("too large"), "ttl {ttl}: {}", err);
    }
    assert_eq!(record(&t, &hunt, "video")["claim"], Value::Null);
    // The configured default is bounded the same way, not just the flag.
    let config_path = t.root.join("config.json");
    let original = std::fs::read_to_string(&config_path).ok();
    let mut config = original
        .as_deref()
        .map(|text| serde_json::from_str::<Value>(text).unwrap())
        .unwrap_or_else(|| json!({}));
    config["lanes"] = json!({"default_ttl_seconds": 9223372036854775807i64});
    t.write_json(&config_path, &config);
    let (code, _, err) = t.run(&["lane", "claim", &lane, "--agent", "a/video"]);
    assert_eq!(code, 1);
    assert!(err.contains("default_ttl_seconds"), "{}", err);
    match original {
        Some(text) => t.write_text(&config_path, &text),
        None => std::fs::remove_file(&config_path).unwrap(),
    }
    let claim: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "a/video", "--ttl", "30d", "--json",
    ]))
    .unwrap();
    assert_eq!(claim["ttl_seconds"], json!(2592000));
}

#[test]
fn lane_progress_merges_and_clears_with_attempts() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "a/video", "--json"]))
            .unwrap();
    let nonce = nonce_of(&claim);
    t.zb_ok(&[
        "lane",
        "heartbeat",
        &lane,
        "--nonce",
        &nonce,
        "--phase",
        "poc",
        "--percent",
        "40",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["progress"]["phase"], json!("poc"));
    assert_eq!(value["progress"]["percent"], json!(40));
    // --note only updates the note; it must not null phase/percent.
    t.zb_ok(&[
        "lane",
        "heartbeat",
        &lane,
        "--nonce",
        &nonce,
        "--note",
        "halfway",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["progress"]["phase"], json!("poc"));
    assert_eq!(value["progress"]["percent"], json!(40));
    assert_eq!(value["progress"]["note"], json!("halfway"));
    // Release back to open drops the finished attempt's progress.
    t.zb_ok(&["lane", "release", &lane, "--nonce", &nonce]);
    assert_eq!(record(&t, &hunt, "video")["progress"], Value::Null);
    // A release with an outcome keeps it as part of the result...
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "b/video", "--json"]))
            .unwrap();
    let nonce = nonce_of(&claim);
    t.zb_ok(&[
        "lane",
        "heartbeat",
        &lane,
        "--nonce",
        &nonce,
        "--phase",
        "review",
    ]);
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce,
        "--outcome",
        "parked",
    ]);
    assert_eq!(
        record(&t, &hunt, "video")["progress"]["phase"],
        json!("review")
    );
    // ...but the next claim starts clean.
    let _: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "c/video", "--json"]))
            .unwrap();
    assert_eq!(record(&t, &hunt, "video")["progress"], Value::Null);
}

fn zb_command(t: &T, args: &[&str]) -> Command {
    let mut cmd = Command::new(zb_bin());
    cmd.arg("--root")
        .arg(&t.root)
        .args(args)
        .env("HOME", &t.home)
        .env("ZUBUG_DATA", "")
        .env("ZUBUG_CACHE", "")
        .env("USER", "tester")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env_remove("ZUBUG_INSTALL_REEXEC")
        .current_dir(&t.tmp);
    cmd
}

fn race_claims(t: &T, lane: &str, agents: usize) -> Vec<(usize, bool, String)> {
    let mut children = vec![];
    for i in 0..agents {
        let agent = format!("agent-{}/video", i);
        let mut cmd = zb_command(
            t,
            &[
                "lane", "claim", lane, "--agent", &agent, "--ttl", "1h", "--json",
            ],
        );
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        children.push((i, cmd.spawn().expect("spawn claim")));
    }
    let mut out = vec![];
    for (i, child) in children {
        let result = child.wait_with_output().expect("wait claim");
        out.push((
            i,
            result.status.success(),
            String::from_utf8_lossy(&result.stdout).to_string(),
        ));
    }
    out
}

#[test]
fn parallel_claims_exactly_one_wins_without_lost_updates() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    let results = race_claims(&t, &lane, 8);
    let winners: Vec<&(usize, bool, String)> = results.iter().filter(|r| r.1).collect();
    assert_eq!(winners.len(), 1, "exactly one claim wins: {:?}", results);
    let claimed: Value = serde_json::from_str(&winners[0].2).expect("winner claim JSON");
    let value = record(&t, &hunt, "video");
    assert_eq!(value["claim"]["nonce"], claimed["nonce"], "no lost update");
    assert_eq!(value["claim"]["agent"], claimed["agent"]);
    assert_eq!(value["claim"]["attempt"], json!(1));
    assert_eq!(event_count(&t, "claim"), 1);

    // A second wave against the expired lease must also pick exactly one.
    lease_seconds_from_now(&t, &hunt, "video", -5);
    let results = race_claims(&t, &lane, 8);
    let winners: Vec<&(usize, bool, String)> = results.iter().filter(|r| r.1).collect();
    assert_eq!(winners.len(), 1, "exactly one takeover wins: {:?}", results);
    let claimed: Value = serde_json::from_str(&winners[0].2).expect("winner claim JSON");
    let value = record(&t, &hunt, "video");
    assert_eq!(value["claim"]["nonce"], claimed["nonce"], "no lost update");
    assert_eq!(value["claim"]["attempt"], json!(2), "attempt increases");
    assert_eq!(event_count(&t, "expire"), 1);
    assert_eq!(event_count(&t, "claim"), 2);
    // Every event line is valid JSONL with the pinned shape.
    for event in events(&t) {
        for key in [
            "ts", "lane", "hunt", "kind", "action", "agent", "machine", "nonce", "attempt", "data",
        ] {
            assert!(event.get(key).is_some(), "event key {}: {}", key, event);
        }
        assert_eq!(event["lane"], json!(lane));
    }
}

#[test]
fn doctor_names_lane_problems_and_fine_when_absent() {
    let t = T::new();
    t.init();
    let (code, out, _) = t.run(&["doctor", "--json"]);
    assert_eq!(code, 0);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["errors"], json!([]), "a missing lanes dir is fine");

    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    let hunt = hunt_component(&t, "lane1");
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "a/video", "--ttl", "1h", "--json",
    ]);
    lease_seconds_from_now(&t, &hunt, "video", -5);
    t.write_text(
        &t.root.join("lanes").join(&hunt).join("bad.json"),
        "{\"version\": 2}\n",
    );
    t.write_text(&t.root.join("lanes").join(&hunt).join("orphan.lock"), "1\n");
    let (code, out, _) = t.run(&["doctor"]);
    assert_eq!(code, 1);
    assert!(out.contains("malformed lane record"), "{}", out);
    assert!(out.contains("expired claim by a/video"), "{}", out);
    assert!(out.contains("orphan lock"), "{}", out);
    let (_, out, _) = t.run(&["doctor", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    let errors = report["errors"].as_array().unwrap();
    assert!(errors
        .iter()
        .any(|e| e.as_str().unwrap().contains("malformed lane record")));
    let warnings = report["warnings"].as_array().unwrap();
    assert!(warnings
        .iter()
        .any(|e| e.as_str().unwrap().contains("expired claim")));
    assert!(warnings
        .iter()
        .any(|e| e.as_str().unwrap().contains("orphan lock")));
}

fn req_line(id: Value, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

fn run_mcp(t: &T, lines: &[String]) -> (i32, Vec<Value>, String) {
    let mut child = Command::new(zb_bin())
        .args(["--root", &t.root.display().to_string(), "mcp"])
        .env("HOME", &t.home)
        .env("ZUBUG_DATA", "")
        .env("USER", "tester")
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp");
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        for line in lines {
            writeln!(stdin, "{}", line).expect("write mcp line");
        }
    }
    let out = child.wait_with_output().expect("wait zb mcp");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let mut responses = vec![];
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        responses.push(serde_json::from_str::<Value>(line).expect("MCP response JSON"));
    }
    (
        out.status.code().unwrap_or(1),
        responses,
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn call(id: i64, name: &str, arguments: Value) -> String {
    req_line(
        json!(id),
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
}

fn text_of(response: &Value) -> String {
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn mcp_lane_twins_cover_every_leaf() {
    let t = T::new();
    let hunt = setup(&t);
    let lane = format!("{}/video", hunt);
    let lines = vec![
        req_line(
            json!(1),
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {"zb_api": {"protocol": 1, "api": "0.3.0", "min_protocol": 1, "max_protocol": 1}}, "clientInfo": {"name": "lane-test", "version": "0"}}),
        ),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        req_line(json!(2), "tools/list", json!({})),
        call(3, "lane_open", json!({"hunt": "lane1", "kind": "video"})),
        call(4, "lane_list", json!({})),
        call(5, "lane_show", json!({"lane": lane, "json": true})),
        call(
            6,
            "lane_claim",
            json!({"lane": lane, "agent": "m/video", "ttl": "1h", "json": true}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "{}", stderr);
    assert_eq!(responses.len(), 6, "notification stays silent");
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 90);
    for name in [
        "lane_open",
        "lane_list",
        "lane_show",
        "lane_claim",
        "lane_heartbeat",
        "lane_release",
    ] {
        assert!(
            tools.iter().any(|tool| tool["name"] == json!(name)),
            "{}",
            name
        );
    }
    for response in &responses[3..] {
        assert_eq!(response["result"]["isError"], json!(false), "{}", response);
    }
    let claim: Value = serde_json::from_str(&text_of(&responses[5])).expect("claim JSON");
    let nonce = nonce_of(&claim);
    let lines = vec![
        req_line(
            json!(1),
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {"zb_api": {"protocol": 1, "api": "0.3.0", "min_protocol": 1, "max_protocol": 1}}, "clientInfo": {"name": "lane-test", "version": "0"}}),
        ),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        call(
            2,
            "lane_heartbeat",
            json!({"lane": lane, "nonce": nonce, "percent": 50}),
        ),
        call(
            3,
            "lane_release",
            json!({"lane": lane, "nonce": nonce, "outcome": "done"}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "{}", stderr);
    let heartbeat = text_of(&responses[1]);
    assert!(heartbeat.contains("expires_in_seconds="), "{}", heartbeat);
    let release = text_of(&responses[2]);
    assert!(release.contains("state=done"), "{}", release);
}
