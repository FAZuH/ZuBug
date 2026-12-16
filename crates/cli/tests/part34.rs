mod common;
use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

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

fn lane_file(t: &T, hunt: &str, stem: &str) -> PathBuf {
    t.root
        .join("lanes")
        .join(hunt)
        .join(format!("{}.json", stem))
}

fn record(t: &T, hunt: &str, stem: &str) -> Value {
    t.read_json(&lane_file(t, hunt, stem))
}

fn record_text(t: &T, hunt: &str, stem: &str) -> String {
    std::fs::read_to_string(lane_file(t, hunt, stem)).unwrap_or_default()
}

fn edit_record(t: &T, hunt: &str, stem: &str, edit: impl FnOnce(&mut Value)) {
    let path = lane_file(t, hunt, stem);
    let mut value = t.read_json(&path);
    edit(&mut value);
    t.write_json(&path, &value);
}

fn lease_seconds_from_now(t: &T, hunt: &str, stem: &str, seconds: i64) {
    edit_record(t, hunt, stem, |value| {
        let lease = (chrono::Utc::now() + chrono::Duration::seconds(seconds))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        value["claim"]["lease_until"] = json!(lease);
    });
}

fn nonce_of(claim: &Value) -> String {
    claim["nonce"].as_str().expect("claim nonce").to_string()
}

fn rows(t: &T, args: &[&str]) -> Vec<Value> {
    serde_json::from_str::<Value>(&t.zb_ok(args))
        .unwrap_or_else(|e| panic!("zb {:?} is not JSON: {}", args, e))
        .as_array()
        .expect("JSON array")
        .clone()
}

fn columns(line: &str) -> Vec<String> {
    line.split('\t').map(str::to_string).collect()
}

fn board(t: &T, args: &[&str]) -> Vec<Vec<String>> {
    t.zb_ok(args).lines().map(columns).collect()
}

fn find_lane<'a>(rows: &'a [Value], lane: &str) -> &'a Value {
    rows.iter()
        .find(|row| row["lane"] == json!(lane))
        .unwrap_or_else(|| panic!("lane {} in {:?}", lane, rows))
}

fn rows_from(text: &str) -> Vec<Value> {
    serde_json::from_str::<Value>(text)
        .unwrap_or_else(|e| panic!("not JSON: {}", e))
        .as_array()
        .expect("JSON array")
        .clone()
}

fn run_as(t: &T, ws: &Path, agent: &str, args: &[&str]) -> (i32, String, String) {
    t.run_opts(args, true, Some(ws), &[("ZB_AGENT_ID", agent)])
}

fn ok_as(t: &T, ws: &Path, agent: &str, args: &[&str]) -> String {
    let (code, out, err) = run_as(t, ws, agent, args);
    assert_eq!(code, 0, "{}: zb {:?} failed: {}", agent, args, err);
    out
}

#[test]
fn board_text_has_fixed_columns_with_claimable_first_sort() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&[
        "lane", "open", "lane1", "--kind", "video", "--focus", "IDOR",
    ]);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "poc",
        "--priority",
        "high",
    ]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "review"]);
    let _: Value = serde_json::from_str(&t.zb_ok(&[
        "lane",
        "claim",
        "lane1/review",
        "--agent",
        "a/review",
        "--json",
    ]))
    .unwrap();

    let lines = board(&t, &["lane", "list"]);
    assert_eq!(lines.len(), 3);
    for line in &lines {
        assert_eq!(line.len(), 14, "every row has 14 fields: {:?}", line);
    }
    // Claimable lanes first, high priority before normal, then the rest by id.
    assert_eq!(lines[0][0], format!("{}/poc", hunt));
    assert_eq!(lines[1][0], format!("{}/video", hunt));
    assert_eq!(lines[2][0], format!("{}/review", hunt));
    assert_eq!(lines[0][4], "hackerone/acme", "program from the hunt");
    assert_eq!(lines[1][5], "idor", "focus is normalised at write");
    assert_eq!(lines[0][10], "1", "open lanes are available");
    assert_eq!(lines[2][10], "0", "a live claim is not available");
    assert!(lines[2][2].starts_with("a/review@"), "{}", lines[2][2]);
    assert!(lines[2][2].ends_with("attempt 1"), "{}", lines[2][2]);
    assert_eq!(lines[2][3], "claimed");
    assert!(lines[2][11].parse::<i64>().unwrap() > 0);
    assert_eq!(lines[2][12], "0");
    assert_eq!(lines[0][13], "-");
}

#[test]
fn board_json_carries_derived_fields_and_parts_rollup() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video", "--parts", "2"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    let _: Value = serde_json::from_str(&t.zb_ok(&[
        "lane",
        "claim",
        "lane1/poc",
        "--agent",
        "a/poc",
        "--json",
    ]))
    .unwrap();
    let listed = rows(&t, &["lane", "list", "--json"]);
    let parent = find_lane(&listed, &format!("{}/video", hunt));
    assert_eq!(parent["display_state"], json!("split"));
    assert_eq!(parent["available"], json!(false));
    assert_eq!(parent["parts"], json!({"done": 0, "total": 2}));
    assert_eq!(parent["program"], json!("hackerone/acme"));
    assert_eq!(parent["focus"], Value::Null);
    assert_eq!(parent["title"], Value::Null);
    assert_eq!(parent["handoff"], Value::Null);
    assert!(parent["last_activity_at"].is_string());
    let claimed = find_lane(&listed, &format!("{}/poc", hunt));
    assert!(claimed["expires_in_seconds"].as_i64().unwrap() > 0);
    assert_eq!(claimed["expiring"], json!(false));
    assert_eq!(claimed["display_state"], json!("claimed"));
    // Split parent sorts after its claimable parts in the text board.
    let lines = board(&t, &["lane", "list"]);
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[3][0], format!("{}/video", hunt));
    assert_eq!(lines[3][3], "split");
    assert_eq!(lines[3][13], "0/2 done");
    // Expired claims keep the stored state, show the expired overlay and are
    // claimable again.
    lease_seconds_from_now(&t, &hunt, "poc", -5);
    let listed = rows(&t, &["lane", "list", "--json"]);
    let expired = find_lane(&listed, &format!("{}/poc", hunt));
    assert_eq!(expired["state"], json!("claimed"));
    assert_eq!(expired["display_state"], json!("expired"));
    assert_eq!(expired["available"], json!(true));
    assert_eq!(
        rows(&t, &["lane", "list", "--state", "claimed", "--json"]).len(),
        1
    );
    let (code, _, err) = t.run(&["lane", "list", "--state", "expired"]);
    assert_eq!(code, 1, "expired is a display state, not a filter value");
    assert!(err.contains("invalid lane state"), "{}", err);
}

#[test]
fn board_filters_compose_with_and() {
    let t = T::new();
    setup(&t);
    t.zb_ok(&[
        "lane", "open", "lane1", "--kind", "video", "--focus", "idor",
    ]);
    t.zb_ok(&[
        "lane", "open", "lane1", "--kind", "review", "--focus", "idor",
    ]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc", "--focus", "sqli"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "draft"]);
    let _: Value = serde_json::from_str(&t.zb_ok(&[
        "lane",
        "claim",
        "lane1/review",
        "--agent",
        "a/review",
        "--json",
    ]))
    .unwrap();

    assert_eq!(
        rows(&t, &["lane", "list", "--focus", " IDOR ", "--json"]).len(),
        2
    );
    assert_eq!(
        rows(&t, &["lane", "list", "--focus", "ideo", "--json"]).len(),
        0
    );
    assert_eq!(
        rows(&t, &["lane", "list", "--program", "acme", "--json"]).len(),
        4
    );
    assert_eq!(
        rows(&t, &["lane", "list", "--program", "nope", "--json"]).len(),
        0
    );
    assert_eq!(
        rows(&t, &["lane", "list", "--agent", "a/review", "--json"]).len(),
        1
    );
    assert_eq!(
        rows(
            &t,
            &[
                "lane",
                "list",
                "--agent",
                "a/review",
                "--available",
                "--json"
            ]
        )
        .len(),
        0,
        "a live claim is not available"
    );
    // Every pair ANDs; nothing is mutually exclusive.
    assert_eq!(
        rows(
            &t,
            &[
                "lane",
                "list",
                "--program",
                "acme",
                "--focus",
                "idor",
                "--available",
                "--json"
            ]
        )
        .len(),
        1
    );
    assert_eq!(
        rows(
            &t,
            &[
                "lane",
                "list",
                "--program",
                "acme",
                "--focus",
                "idor",
                "--kind",
                "poc",
                "--json"
            ]
        )
        .len(),
        0
    );
    assert_eq!(
        rows(
            &t,
            &[
                "lane",
                "list",
                "--program",
                "acme",
                "--state",
                "claimed",
                "--focus",
                "idor",
                "--agent",
                "a/review",
                "--json"
            ]
        )
        .len(),
        1
    );
    let mine: Value = serde_json::from_str(&t.zb_ok_env(
        &["lane", "list", "--mine", "--agent", "a/review", "--json"],
        &[("ZB_AGENT_ID", "a/review")],
    ))
    .unwrap();
    assert_eq!(mine.as_array().unwrap().len(), 1);
    let other: Value = serde_json::from_str(&t.zb_ok_env(
        &["lane", "list", "--mine", "--agent", "a/review", "--json"],
        &[("ZB_AGENT_ID", "b/review")],
    ))
    .unwrap();
    assert_eq!(other, json!([]));
}

#[test]
fn focus_overlap_is_advisory_and_needs_another_agent() {
    let t = T::new();
    let hunt = setup(&t);
    let video = format!("{}/video", hunt);
    let review = format!("{}/review", hunt);
    let poc = format!("{}/poc", hunt);
    let draft = format!("{}/draft", hunt);
    t.zb_ok(&[
        "lane", "open", "lane1", "--kind", "video", "--focus", "idor",
    ]);
    t.zb_ok(&[
        "lane", "open", "lane1", "--kind", "review", "--focus", "idor",
    ]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc", "--focus", "idor"]);
    t.zb_ok(&[
        "lane", "open", "lane1", "--kind", "draft", "--focus", "sqli",
    ]);
    t.zb_ok(&["lane", "claim", &video, "--agent", "a/x", "--focus", "idor"]);
    let listed = rows(&t, &["lane", "list", "--json"]);
    assert_eq!(find_lane(&listed, &video)["focus_overlap"], json!(false));
    // Same agent, same focus: still no overlap.
    t.zb_ok(&[
        "lane", "claim", &review, "--agent", "a/x", "--focus", "idor",
    ]);
    let listed = rows(&t, &["lane", "list", "--json"]);
    assert_eq!(find_lane(&listed, &video)["focus_overlap"], json!(false));
    // Another agent on the same program + focus flags both, and blocks nothing.
    t.zb_ok(&["lane", "claim", &poc, "--agent", "b/x", "--focus", "idor"]);
    let listed = rows(&t, &["lane", "list", "--json"]);
    for lane in [&video, &review, &poc] {
        assert_eq!(
            find_lane(&listed, lane)["focus_overlap"],
            json!(true),
            "{}",
            lane
        );
    }
    // Different focus and unclaimed lanes never overlap.
    assert_eq!(find_lane(&listed, &draft)["focus_overlap"], json!(false));
    // An expired claim is no longer live, so it stops counting.
    lease_seconds_from_now(&t, &hunt, "poc", -5);
    let listed = rows(&t, &["lane", "list", "--json"]);
    assert_eq!(find_lane(&listed, &video)["focus_overlap"], json!(false));
    assert_eq!(find_lane(&listed, &review)["focus_overlap"], json!(false));
}

#[test]
fn handoff_survives_claim_until_first_progress_or_release() {
    let t = T::new();
    let hunt = setup(&t);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--focus",
        "idor",
        "--title",
        "IDOR on export",
    ]);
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
        "--note",
        "tried tenant",
    ]);

    // No-outcome release with a note is the handoff: open, clean, handoff stored.
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce,
        "--note",
        "login done; next: export",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["state"], json!("open"));
    assert_eq!(value["handoff"]["note"], json!("login done; next: export"));
    assert_eq!(value["handoff"]["by"], json!("a/video"));
    assert!(value["handoff"]["at"].is_string());
    assert_eq!(value["progress"], Value::Null);
    assert_eq!(value["result"], Value::Null);
    assert_eq!(value["focus"], json!("idor"), "focus survives a handoff");
    assert_eq!(
        value["title"],
        json!("IDOR on export"),
        "title is immutable"
    );

    // The next claim preserves the handoff and starts from clean progress.
    let claim: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "b/video", "--focus", "poc", "--json",
    ]))
    .unwrap();
    let nonce = nonce_of(&claim);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["handoff"]["note"], json!("login done; next: export"));
    assert_eq!(value["focus"], json!("poc"), "claim overwrites focus");
    assert_eq!(value["progress"], Value::Null);
    // A focus-only heartbeat keeps the handoff.
    t.zb_ok(&[
        "lane",
        "heartbeat",
        &lane,
        "--nonce",
        &nonce,
        "--focus",
        "export",
    ]);
    assert_eq!(
        record(&t, &hunt, "video")["handoff"]["note"],
        json!("login done; next: export")
    );
    // The first progress heartbeat clears it.
    t.zb_ok(&[
        "lane",
        "heartbeat",
        &lane,
        "--nonce",
        &nonce,
        "--percent",
        "10",
    ]);
    assert_eq!(record(&t, &hunt, "video")["handoff"], Value::Null);

    // A fresh release note replaces the handoff...
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce,
        "--note",
        "second handoff",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["handoff"]["note"], json!("second handoff"));
    assert_eq!(value["handoff"]["by"], json!("b/video"));
    // ...and a release without a note clears it.
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "c/video", "--json"]))
            .unwrap();
    t.zb_ok(&["lane", "release", &lane, "--nonce", &nonce_of(&claim)]);
    assert_eq!(record(&t, &hunt, "video")["handoff"], Value::Null);

    // An outcome clears it too, and parked stays claimable.
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "d/video", "--json"]))
            .unwrap();
    let nonce = nonce_of(&claim);
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce,
        "--note",
        "temporary handoff",
    ]);
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "e/video", "--json"]))
            .unwrap();
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce_of(&claim),
        "--outcome",
        "parked",
        "--note",
        "paused",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["handoff"], Value::Null);
    assert_eq!(value["result"]["outcome"], json!("parked"));
    t.zb_ok(&["lane", "claim", &lane, "--agent", "f/video"]);
}

#[test]
fn blank_release_note_leaves_no_handoff_and_the_lane_readable() {
    let t = T::new();
    let hunt = setup(&t);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "a/video", "--json"]))
            .unwrap();
    // The regression: a blank --note used to be stored as handoff.note "",
    // which the record validator rejects on every later read.
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce_of(&claim),
        "--note",
        "",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["handoff"], Value::Null, "blank note is no handoff");
    assert_eq!(value["state"], json!("open"));
    // The lane is readable again: show, list and claim all succeed.
    let shown: Value = serde_json::from_str(&t.zb_ok(&["lane", "show", &lane, "--json"])).unwrap();
    assert_eq!(shown["lane"], json!(lane));
    assert_eq!(rows(&t, &["lane", "list", "--json"]).len(), 1);
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "b/video", "--json"]))
            .unwrap();
    // Whitespace-only is blank too.
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce_of(&claim),
        "--note",
        "   ",
    ]);
    assert_eq!(record(&t, &hunt, "video")["handoff"], Value::Null);
    t.zb_ok(&["lane", "show", &lane]);
}

#[test]
fn invalid_focus_and_secret_text_are_refused_without_writes() {
    let t = T::new();
    let hunt = setup(&t);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let long = "a".repeat(49);
    for bad in ["IDOR!", "-idor", "id or", "id_or", long.as_str()] {
        let (code, _, err) = t.run(&["lane", "open", "lane1", "--kind", "poc", "--focus", bad]);
        assert_eq!(code, 1, "{:?}", bad);
        assert!(err.contains("invalid focus"), "{}: {}", bad, err);
        assert!(
            !lane_file(&t, &hunt, "poc").exists(),
            "nothing created: {}",
            bad
        );
    }
    // Secret-looking text is refused like the event path, before any write.
    for (kind, text) in [
        ("poc", "record ghp_abcdefgh1234"),
        ("draft", "AKIAABCD2345ABCD2345"),
    ] {
        let (code, _, err) = t.run(&["lane", "open", "lane1", "--kind", kind, "--title", text]);
        assert_eq!(code, 1, "{}", text);
        assert!(
            err.contains("refusing to write secret-looking data"),
            "{}",
            err
        );
        assert!(!lane_file(&t, &hunt, kind).exists());
    }
    // A refused claim leaves the record byte-identical.
    let before = record_text(&t, &hunt, "video");
    let (code, _, err) = t.run(&["lane", "claim", &lane, "--agent", "a/x", "--focus", "-idor"]);
    assert_eq!(code, 1);
    assert!(err.contains("invalid focus"), "{}", err);
    assert_eq!(record_text(&t, &hunt, "video"), before);
    // A refused handoff note leaves the record byte-identical too.
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "a/x", "--json"]))
            .unwrap();
    let before = record_text(&t, &hunt, "video");
    let (code, _, err) = t.run(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce_of(&claim),
        "--note",
        "token sk-abcdefgh1234",
    ]);
    assert_eq!(code, 1);
    assert!(
        err.contains("refusing to write secret-looking data"),
        "{}",
        err
    );
    assert_eq!(record_text(&t, &hunt, "video"), before);
}

#[test]
fn pre_takeover_heartbeat_renews_but_post_takeover_nonce_is_fenced() {
    let t = T::new();
    let hunt = setup(&t);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let claim: Value = serde_json::from_str(&t.zb_ok(&[
        "lane", "claim", &lane, "--agent", "a/video", "--ttl", "60s", "--json",
    ]))
    .unwrap();
    let nonce = nonce_of(&claim);
    // Decision for the open question in the spec: before any takeover the
    // holder may renew its own expired lease (the nonce still matches, so
    // nobody else has claimed). Simpler, and it matches docs/zb.md.
    lease_seconds_from_now(&t, &hunt, "video", -5);
    let out = t.zb_ok(&["lane", "heartbeat", &lane, "--nonce", &nonce]);
    assert!(out.contains("expires_in_seconds="), "{}", out);
    assert_eq!(record(&t, &hunt, "video")["claim"]["nonce"], json!(nonce));

    // Once another agent takes over, the old nonce is fenced forever.
    lease_seconds_from_now(&t, &hunt, "video", -5);
    let takeover: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "b/video", "--json"]))
            .unwrap();
    assert_eq!(takeover["attempt"], json!(2));
    let after = record(&t, &hunt, "video");
    for args in [
        vec!["lane", "heartbeat", &lane, "--nonce", &nonce],
        vec!["lane", "release", &lane, "--nonce", &nonce],
    ] {
        let (code, _, err) = t.run(&args);
        assert_eq!(code, 1, "{:?}", args);
        assert!(err.contains("claim lost (fenced)"), "{}", err);
    }
    assert_eq!(
        record(&t, &hunt, "video"),
        after,
        "fenced attempts write nothing"
    );
}

#[test]
fn records_from_older_binaries_read_as_absent_and_keep_new_fields() {
    let t = T::new();
    let hunt = setup(&t);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    // An older writer never knew the board fields: strip them from the record.
    edit_record(&t, &hunt, "video", |value| {
        for key in ["focus", "title", "handoff"] {
            value.as_object_mut().unwrap().remove(key);
        }
    });
    let listed = rows(&t, &["lane", "list", "--json"]);
    assert_eq!(listed[0]["focus"], Value::Null);
    assert_eq!(listed[0]["title"], Value::Null);
    assert_eq!(listed[0]["handoff"], Value::Null);
    let text = t.zb_ok(&["lane", "show", &lane]);
    assert!(!text.contains("focus:"), "{}", text);
    assert!(!text.contains("handoff:"), "{}", text);
    // Old-style operations still work on the old fixture.
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", &lane, "--agent", "a/x", "--json"]))
            .unwrap();
    t.zb_ok(&["lane", "heartbeat", &lane, "--nonce", &nonce_of(&claim)]);

    // A newer writer's fields survive those read-modify-write operations.
    edit_record(&t, &hunt, "video", |value| {
        value["focus"] = json!("idor");
        value["title"] = json!("IDOR on export");
        value["handoff"] =
            json!({"note": "next: export", "by": "a/x", "at": "2026-01-01T00:00:00Z"});
        value["future_field"] = json!({"kept": true});
    });
    t.zb_ok(&[
        "lane",
        "heartbeat",
        &lane,
        "--nonce",
        &nonce_of(&claim),
        "--focus",
        "export",
    ]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["focus"], json!("export"));
    assert_eq!(value["title"], json!("IDOR on export"));
    assert_eq!(value["handoff"]["note"], json!("next: export"));
    assert_eq!(value["future_field"], json!({"kept": true}));
    t.zb_ok(&["lane", "release", &lane, "--nonce", &nonce_of(&claim)]);
    let value = record(&t, &hunt, "video");
    assert_eq!(value["title"], json!("IDOR on export"));
    assert_eq!(value["future_field"], json!({"kept": true}));
    assert_eq!(
        value["handoff"],
        Value::Null,
        "release without a note clears it"
    );
}

#[test]
fn two_workspaces_share_one_store_journey() {
    let t = T::new();
    let hunt = setup(&t);
    // Two agent workspaces: separate cwd and identity, one store (--root).
    let ws_a = t.tmp.join("ws-a");
    let ws_b = t.tmp.join("ws-b");
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();
    let idor = format!("{}/hunt-idor", hunt);
    let video = format!("{}/poc-video", hunt);
    let recheck = format!("{}/hunt-idor-recheck", hunt);

    // A posts and claims the idor area; B reads the board by program.
    ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &[
            "lane",
            "open",
            "lane1",
            "--kind",
            "hunt-idor",
            "--focus",
            "idor",
            "--title",
            "IDOR on order export",
        ],
    );
    let claim_a: Value = serde_json::from_str(&ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &[
            "lane", "claim", &idor, "--agent", "hunter-a", "--focus", "idor", "--json",
        ],
    ))
    .unwrap();
    let nonce_a = nonce_of(&claim_a);

    // B cannot take A's live card: the claim, not the board snapshot, decides.
    let (code, _, err) = run_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "claim", &idor, "--agent", "hunter-b"],
    );
    assert_eq!(code, 1);
    assert!(err.contains("claimed by hunter-a"), "{}", err);

    let listed = rows_from(&ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "list", "--program", "acme", "--json"],
    ));
    let row = find_lane(&listed, &idor);
    assert_eq!(row["program"], json!("hackerone/acme"));
    assert_eq!(row["focus"], json!("idor"));
    assert_eq!(row["available"], json!(false));
    assert_eq!(row["display_state"], json!("claimed"));
    assert!(row["expires_in_seconds"].as_i64().unwrap() > 0);
    assert_eq!(row["expiring"], json!(false));

    // A posts the poc-video card unclaimed and keeps hunting on its own card.
    ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &[
            "lane",
            "open",
            "lane1",
            "--kind",
            "poc-video",
            "--focus",
            "poc-video",
            "--title",
            "record PoC: IDOR on account export",
            "--priority",
            "high",
        ],
    );
    ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &[
            "lane",
            "heartbeat",
            &idor,
            "--nonce",
            &nonce_a,
            "--phase",
            "test",
            "--note",
            "still hunting",
        ],
    );

    // B picks the video card off the board while A moves on.
    let available = rows_from(&ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &[
            "lane",
            "list",
            "--available",
            "--kind",
            "poc-video",
            "--json",
        ],
    ));
    assert_eq!(available.len(), 1);
    assert_eq!(available[0]["lane"], json!(video));
    assert_eq!(
        available[0]["title"],
        json!("record PoC: IDOR on account export")
    );
    let claim_b: Value = serde_json::from_str(&ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &[
            "lane",
            "claim",
            &video,
            "--agent",
            "hunter-b",
            "--focus",
            "poc-video",
            "--json",
        ],
    ))
    .unwrap();
    let nonce_b = nonce_of(&claim_b);
    assert_eq!(
        record(&t, &hunt, "hunt-idor")["claim"]["nonce"],
        json!(nonce_a),
        "B's claim leaves A's card alone"
    );

    // A hands off; the card is open and claimable at once.
    let handoff = "login done; next: export endpoint; repro at findings/acme/idor/repro.txt";
    ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &[
            "lane", "release", &idor, "--nonce", &nonce_a, "--note", handoff,
        ],
    );
    let handed = record(&t, &hunt, "hunt-idor");
    assert_eq!(handed["state"], json!("open"));
    assert_eq!(handed["progress"], Value::Null);
    assert_eq!(handed["handoff"]["note"], json!(handoff));
    assert_eq!(handed["handoff"]["by"], json!("hunter-a"));
    assert_eq!(handed["focus"], json!("idor"));
    assert_eq!(handed["title"], json!("IDOR on order export"));

    // The board shows it available with the handoff as its note.
    let listed = rows_from(&ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "list", "--program", "acme", "--json"],
    ));
    let row = find_lane(&listed, &idor);
    assert_eq!(row["available"], json!(true));
    assert_eq!(row["handoff"]["note"], json!(handoff));
    let text = ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "list", "--program", "acme"],
    );
    let line = text.lines().find(|line| line.starts_with(&idor)).unwrap();
    assert_eq!(columns(line)[13], handoff, "board_note is the handoff");

    // B claims: progress starts clean and the handoff survives.
    let claim_b2: Value = serde_json::from_str(&ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "claim", &idor, "--agent", "hunter-b", "--json"],
    ))
    .unwrap();
    assert_eq!(claim_b2["attempt"], json!(2), "attempts strictly increase");
    let nonce_b2 = nonce_of(&claim_b2);
    assert_eq!(record(&t, &hunt, "hunt-idor")["progress"], Value::Null);
    assert_eq!(
        record(&t, &hunt, "hunt-idor")["handoff"]["note"],
        json!(handoff)
    );

    // A claims a complementary lane on the same focus: overlap is visible, not blocking.
    ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &[
            "lane",
            "open",
            "lane1",
            "--kind",
            "hunt-idor-recheck",
            "--focus",
            "idor",
        ],
    );
    ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &["lane", "claim", &recheck, "--agent", "hunter-a", "--json"],
    );
    let listed = rows_from(&ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &[
            "lane",
            "list",
            "--program",
            "acme",
            "--focus",
            "idor",
            "--json",
        ],
    ));
    assert_eq!(listed.len(), 2);
    for lane in [&idor, &recheck] {
        assert_eq!(
            find_lane(&listed, lane)["focus_overlap"],
            json!(true),
            "{}",
            lane
        );
    }

    // B corrects its focus: the handoff stays, the overlap clears.
    ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &[
            "lane",
            "heartbeat",
            &idor,
            "--nonce",
            &nonce_b2,
            "--focus",
            "export",
        ],
    );
    assert_eq!(
        record(&t, &hunt, "hunt-idor")["handoff"]["note"],
        json!(handoff)
    );
    let listed = rows_from(&ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "list", "--program", "acme", "--json"],
    ));
    assert_eq!(find_lane(&listed, &idor)["focus_overlap"], json!(false));
    // The first progress heartbeat ends the handoff.
    ok_as(
        &t,
        &ws_b,
        "hunter-b",
        &[
            "lane",
            "heartbeat",
            &idor,
            "--nonce",
            &nonce_b2,
            "--percent",
            "20",
        ],
    );
    assert_eq!(record(&t, &hunt, "hunt-idor")["handoff"], Value::Null);

    // B's video claim expires; A takes over and fences B's old nonce.
    lease_seconds_from_now(&t, &hunt, "poc-video", -5);
    let takeover: Value = serde_json::from_str(&ok_as(
        &t,
        &ws_a,
        "hunter-a",
        &["lane", "claim", &video, "--agent", "hunter-a", "--json"],
    ))
    .unwrap();
    assert_eq!(takeover["attempt"], json!(2));
    let after = record(&t, &hunt, "poc-video");
    let (code, _, err) = run_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "heartbeat", &video, "--nonce", &nonce_b],
    );
    assert_eq!(code, 1);
    assert!(err.contains("claim lost (fenced)"), "{}", err);
    let (code, _, err) = run_as(
        &t,
        &ws_b,
        "hunter-b",
        &["lane", "release", &video, "--nonce", &nonce_b],
    );
    assert_eq!(code, 1);
    assert!(err.contains("claim lost (fenced)"), "{}", err);
    assert_eq!(
        record(&t, &hunt, "poc-video"),
        after,
        "fenced writes nothing"
    );

    // Every board row is 14 fixed columns in both workspaces.
    for ws in [&ws_a, &ws_b] {
        for line in ok_as(&t, ws, "hunter-a", &["lane", "list"]).lines() {
            assert_eq!(columns(line).len(), 14, "{}", line);
        }
    }
}
