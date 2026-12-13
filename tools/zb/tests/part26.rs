mod common;
use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn events(t: &T) -> Vec<Value> {
    std::fs::read_to_string(t.root.join("lanes/events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("lane event is JSON"))
        .collect()
}

fn nonce_of(claim: &Value) -> String {
    claim["nonce"].as_str().expect("claim nonce").to_string()
}

fn claim_part(t: &T, lane: &str, agent: &str) -> String {
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", lane, "--agent", agent, "--json"]))
            .expect("claim JSON");
    nonce_of(&claim)
}

const FINDING: &str = "hackerone/acme/cache-poison";
const FINDING_DIR: &str = "findings/hackerone/acme/cache-poison";

fn setup_finding(t: &T) -> String {
    let hunt = setup(t);
    t.zb_ok(&[
        "finding",
        "new",
        FINDING,
        "--title",
        "Cache poisoning",
        "--hunt",
        "lane1",
    ]);
    t.write_text(&t.root.join(FINDING_DIR).join("FORM.md"), "form v1\n");
    t.write_text(&t.root.join(FINDING_DIR).join("POC.mp4"), "poc bytes v1");
    hunt
}

fn claim_lane(t: &T, lane: &str) -> String {
    claim_part(t, lane, "a/video")
}

fn spawn_zb(t: &T, args: &[&str]) -> std::process::Child {
    let mut argv: Vec<String> = vec!["--root".to_string(), t.root.display().to_string()];
    argv.extend(args.iter().map(|a| a.to_string()));
    Command::new(zb_bin())
        .args(&argv)
        .env("HOME", &t.home)
        .env("ZUBUG_DATA", "")
        .env("USER", "tester")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .current_dir(&t.tmp)
        .spawn()
        .expect("spawn zb")
}

fn program_events(t: &T) -> Vec<Value> {
    std::fs::read_to_string(t.root.join("programs/hackerone/acme/events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("program event is JSON"))
        .collect()
}

#[test]
fn lane_open_parts_creates_a_parent_and_independent_part_records() {
    let t = T::new();
    let hunt = setup(&t);
    let out = t.zb_ok(&["lane", "open", "lane1", "--kind", "video", "--parts", "2"]);
    let paths: Vec<PathBuf> = out
        .lines()
        .map(|line| PathBuf::from(line.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    assert_eq!(
        paths,
        vec![
            lane_file(&t, &hunt, "video"),
            lane_file(&t, &hunt, "video-p1-2"),
            lane_file(&t, &hunt, "video-p2-2"),
        ]
    );

    let parent = record(&t, &hunt, "video");
    assert_eq!(parent["lane"], json!(format!("{}/video", hunt)));
    assert_eq!(parent["part"], Value::Null);
    assert_eq!(parent["parent"], Value::Null);

    for (index, stem) in [(1, "video-p1-2"), (2, "video-p2-2")] {
        let part = record(&t, &hunt, stem);
        assert_eq!(part["lane"], json!(format!("{}/video#{}/2", hunt, index)));
        assert_eq!(part["part"], json!({"index": index, "total": 2}));
        assert_eq!(part["parent"], json!(format!("{}/video", hunt)));
        assert_eq!(part["state"], json!("open"));
    }

    let shown: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "show", &format!("{}/video", hunt), "--json"]))
            .unwrap();
    assert_eq!(shown["parts"], json!({"done": 0, "total": 2}));
    let text = t.zb_ok(&["lane", "show", &format!("{}/video", hunt)]);
    assert!(text.contains("parts: 0/2 done"), "{}", text);
}

#[test]
fn lane_open_parts_canonicalizes_requires_to_the_hunt_directory() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--parts",
        "2",
        "--requires",
        "lane1/poc",
    ]);
    for stem in ["video", "video-p1-2", "video-p2-2"] {
        assert_eq!(
            record(&t, &hunt, stem)["requires"],
            json!([format!("{}/poc", hunt)]),
            "{}",
            stem
        );
    }
    // The canonical form and the alias name the same lane.
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "review",
        "--requires",
        &format!("{}/poc", hunt),
    ]);
    assert_eq!(
        record(&t, &hunt, "review")["requires"],
        json!([format!("{}/poc", hunt)])
    );
}

#[test]
fn lane_parts_claim_independently_and_the_parent_rolls_up_when_all_are_done() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video", "--parts", "2"]);
    let parent = format!("{}/video", hunt);
    let part1 = format!("{}/video#1/2", hunt);
    let part2 = format!("{}/video#2/2", hunt);

    let (code, _, err) = t.run(&["lane", "claim", &parent, "--agent", "a/video"]);
    assert_eq!(code, 1);
    assert!(err.contains("split into 2 parts"), "{}", err);

    let n1 = claim_part(&t, &part1, "a/video");
    let n2 = claim_part(&t, &part2, "b/video");
    assert_eq!(
        record(&t, &hunt, "video-p1-2")["claim"]["agent"],
        json!("a/video")
    );
    assert_eq!(
        record(&t, &hunt, "video-p2-2")["claim"]["agent"],
        json!("b/video")
    );

    // One part done: the parent is not done and shows half the progress.
    t.zb_ok(&[
        "lane",
        "release",
        &part1,
        "--nonce",
        &n1,
        "--outcome",
        "done",
    ]);
    let mid = record(&t, &hunt, "video");
    assert_eq!(mid["state"], json!("open"));
    assert_eq!(mid["progress"]["percent"], json!(50));
    assert_eq!(mid["progress"]["note"], json!("1/2 parts done"));
    let shown: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "show", &parent, "--json"])).unwrap();
    assert_eq!(shown["parts"], json!({"done": 1, "total": 2}));

    // Every part done: the parent rolls up to done with a done event.
    t.zb_ok(&[
        "lane",
        "release",
        &part2,
        "--nonce",
        &n2,
        "--outcome",
        "done",
    ]);
    let done = record(&t, &hunt, "video");
    assert_eq!(done["state"], json!("done"));
    assert_eq!(done["result"]["outcome"], json!("done"));
    assert_eq!(done["result"]["note"], json!("all 2 parts done"));
    let parent_done_events = events(&t)
        .iter()
        .filter(|e| e["action"] == json!("done") && e["lane"] == json!(parent))
        .count();
    assert_eq!(parent_done_events, 1, "the parent records one done event");
}

#[test]
fn concurrent_part_releases_roll_the_parent_up_once() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video", "--parts", "2"]);
    let parent = format!("{}/video", hunt);
    let part1 = format!("{}/video#1/2", hunt);
    let part2 = format!("{}/video#2/2", hunt);
    let n1 = claim_part(&t, &part1, "a/video");
    let n2 = claim_part(&t, &part2, "b/video");

    // Both releases race on the parent lock; each holds its own part lock.
    let first = spawn_zb(
        &t,
        &[
            "lane",
            "release",
            &part1,
            "--nonce",
            &n1,
            "--outcome",
            "done",
        ],
    );
    let second = spawn_zb(
        &t,
        &[
            "lane",
            "release",
            &part2,
            "--nonce",
            &n2,
            "--outcome",
            "done",
        ],
    );
    let first = first.wait_with_output().expect("first release");
    let second = second.wait_with_output().expect("second release");
    assert!(
        first.status.success(),
        "first release: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(
        second.status.success(),
        "second release: {}",
        String::from_utf8_lossy(&second.stderr)
    );

    let done = record(&t, &hunt, "video");
    assert_eq!(done["state"], json!("done"));
    let parent_done_events = events(&t)
        .iter()
        .filter(|e| e["action"] == json!("done") && e["lane"] == json!(parent))
        .count();
    assert_eq!(
        parent_done_events, 1,
        "the parent records exactly one done event under concurrent releases"
    );
    let mirrored = program_events(&t)
        .iter()
        .filter(|e| e["event"] == json!("lane_done") && e["data"]["lane"] == json!(parent))
        .count();
    assert_eq!(
        mirrored, 1,
        "the rollup mirrors exactly one lane_done for the parent"
    );
}

#[test]
fn lane_list_available_and_watch_skip_split_parents() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video", "--parts", "2"]);
    let parent = format!("{}/video", hunt);
    claim_part(&t, &format!("{}/video#1/2", hunt), "a/video");
    claim_part(&t, &format!("{}/video#2/2", hunt), "b/video");

    // The parts are claimed and the parent is coordination only: nothing is
    // available, and the watcher must not wake on the parent.
    let available: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "list", "--available", "--json"])).unwrap();
    assert_eq!(available, json!([]));
    let (code, out, err) = t.run(&["watch", "lane", "--timeout", "1s"]);
    assert_eq!(code, 8, "watch times out on a split parent: {}", err);
    assert!(
        out.trim().is_empty(),
        "watch prints no split parent: {}",
        out
    );

    // A single lane is available and watched normally.
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    let poc = format!("{}/poc", hunt);
    let available: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "list", "--available", "--json"])).unwrap();
    let lanes: Vec<&str> = available
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["lane"].as_str().unwrap())
        .collect();
    assert_eq!(lanes, vec![poc.as_str()]);
    let out = t.zb_ok(&["watch", "lane", "--timeout", "5s"]);
    assert!(out.contains(&poc), "{}", out);
    assert!(!out.contains(&parent), "{}", out);
}

#[test]
fn lane_part_ids_are_validated() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video", "--parts", "2"]);
    for bad in [
        format!("{}/video#0/2", hunt),
        format!("{}/video#3/2", hunt),
        format!("{}/video#1/0", hunt),
        format!("{}/video#1", hunt),
        format!("{}/video#1/2/3", hunt),
        format!("{}/video#x/2", hunt),
    ] {
        let (code, _, err) = t.run(&["lane", "show", &bad]);
        assert_eq!(code, 1, "{} must be refused", bad);
        assert!(err.contains("invalid lane"), "{}: {}", bad, err);
    }
    let (code, _, err) = t.run(&["lane", "open", "lane1", "--kind", "video", "--parts", "0"]);
    assert_eq!(code, 1);
    assert!(err.contains("positive integer"), "{}", err);
    let (code, _, _) = t.run(&["lane", "open", "lane1", "--kind", "video", "--parts", "abc"]);
    assert_eq!(code, 2);
    let (code, _, err) = t.run(&[
        "lane", "open", "lane1", "--kind", "video", "--parts", "1001",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("too large"), "{}", err);
    // A refused split creates nothing.
    let (code, _, _) = t.run(&["lane", "open", "lane1", "--kind", "poc", "--parts", "2"]);
    assert_eq!(code, 0);
    let (code, _, err) = t.run(&["lane", "open", "lane1", "--kind", "poc", "--parts", "3"]);
    assert_eq!(code, 1);
    assert!(err.contains("lane already exists"), "{}", err);
}

#[test]
fn doctor_names_orphan_parts_and_stuck_parts_under_a_done_parent() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video", "--parts", "2"]);
    std::fs::remove_file(lane_file(&t, &hunt, "video")).unwrap();
    let report: Value = serde_json::from_str(&t.zb_ok(&["doctor", "--json"])).unwrap();
    let warnings = report["warnings"].as_array().unwrap().clone();
    assert!(
        warnings.iter().any(|w| w
            .as_str()
            .unwrap_or_default()
            .contains("parent lane missing")),
        "{:?}",
        warnings
    );

    // A done parent whose parts are still open is the stuck case.
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let parent_path = lane_file(&t, &hunt, "video");
    let mut parent = t.read_json(&parent_path);
    parent["state"] = json!("done");
    t.write_json(&parent_path, &parent);
    let report: Value = serde_json::from_str(&t.zb_ok(&["doctor", "--json"])).unwrap();
    assert!(
        report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w
                .as_str()
                .unwrap_or_default()
                .contains("parent lane is done"))
            .count()
            >= 2,
        "{}",
        report["warnings"]
    );
}

#[test]
fn lane_materialize_then_submit_roundtrips_edited_outputs_with_recorded_hashes() {
    let t = T::new();
    let hunt = setup_finding(&t);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--input",
        &format!("{}/FORM.md", FINDING_DIR),
        "--input",
        &format!("{}/POC.mp4", FINDING_DIR),
        "--output",
        &format!("{}/FORM.md", FINDING_DIR),
        "--output",
        &format!("{}/.scratch/video/final.mp4", FINDING_DIR),
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    let work = t.tmp.join("work");
    t.zb_ok(&[
        "lane",
        "materialize",
        &lane,
        "--nonce",
        &nonce,
        "--to",
        work.to_str().unwrap(),
    ]);
    assert_eq!(
        std::fs::read_to_string(work.join(FINDING_DIR).join("FORM.md")).unwrap(),
        "form v1\n"
    );
    assert_eq!(
        std::fs::read(work.join(FINDING_DIR).join("POC.mp4")).unwrap(),
        b"poc bytes v1"
    );

    t.write_text(&work.join(FINDING_DIR).join("FORM.md"), "form v2\n");
    t.write_text(
        &work.join(FINDING_DIR).join(".scratch/video/final.mp4"),
        "video bytes",
    );
    let out = t.zb_ok(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert!(out.contains("submitted 2 output(s)"), "{}", out);
    assert_eq!(
        std::fs::read_to_string(t.root.join(FINDING_DIR).join("FORM.md")).unwrap(),
        "form v2\n"
    );
    assert_eq!(
        std::fs::read(t.root.join(FINDING_DIR).join(".scratch/video/final.mp4")).unwrap(),
        b"video bytes"
    );
    let record = record(&t, &hunt, "video");
    let outputs = record["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 2);
    assert_eq!(outputs[0]["sha256"], json!(sha256_hex(b"form v2\n")));
    assert_eq!(outputs[0]["bytes"], json!(8));
    assert_eq!(outputs[1]["sha256"], json!(sha256_hex(b"video bytes")));
    let submits = events(&t)
        .iter()
        .filter(|e| e["action"] == json!("submit"))
        .count();
    assert_eq!(submits, 1);
}

#[test]
fn lane_materialize_refuses_a_store_hash_mismatch_and_writes_nothing() {
    let t = T::new();
    let hunt = setup_finding(&t);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--input",
        &format!("{}/FORM.md", FINDING_DIR),
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    // The manifest hash was taken at open; changing the store file makes it stale.
    t.write_text(&t.root.join(FINDING_DIR).join("FORM.md"), "tampered\n");
    let work = t.tmp.join("work");
    let (code, _, err) = t.run(&[
        "lane",
        "materialize",
        &lane,
        "--nonce",
        &nonce,
        "--to",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("hash mismatch"), "{}", err);
    assert!(
        !work.join(FINDING_DIR).join("FORM.md").exists(),
        "nothing is copied"
    );
}

#[test]
fn lane_transfer_requires_the_current_nonce() {
    let t = T::new();
    let hunt = setup_finding(&t);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--input",
        &format!("{}/FORM.md", FINDING_DIR),
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    let work = t.tmp.join("work");
    let (code, _, err) = t.run(&[
        "lane",
        "materialize",
        &lane,
        "--nonce",
        "deadbeef",
        "--to",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("claim lost (fenced)"), "{}", err);
    t.zb_ok(&["lane", "release", &lane, "--nonce", &nonce]);
    let (code, _, err) = t.run(&[
        "lane",
        "materialize",
        &lane,
        "--nonce",
        &nonce,
        "--to",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("claim lost (fenced)"), "{}", err);
    assert!(!work.exists(), "nothing is copied");
}

#[test]
fn lane_transfer_refuses_paths_outside_the_store() {
    let t = T::new();
    let hunt = setup_finding(&t);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--input",
        &format!("{}/FORM.md", FINDING_DIR),
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    let record_path = lane_file(&t, &hunt, "video");
    let mut value = t.read_json(&record_path);
    value["inputs"][0]["path"] = json!("../outside.txt");
    t.write_json(&record_path, &value);
    let work = t.tmp.join("work");
    let (code, _, err) = t.run(&[
        "lane",
        "materialize",
        &lane,
        "--nonce",
        &nonce,
        "--to",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("store-relative"), "{}", err);
    assert!(!work.exists(), "nothing is copied");

    // An output that would write outside the store is refused too.
    let mut value = t.read_json(&record_path);
    value["inputs"] = json!([]);
    value["outputs"] = json!([{"path": "../outside.txt", "sha256": null}]);
    t.write_json(&record_path, &value);
    let from = t.tmp.join("work");
    t.write_text(&from.join("outside.txt"), "outside");
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        from.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("store-relative"), "{}", err);
    assert!(!t.root.join("..").join("outside.txt").exists());
}

#[test]
fn lane_submit_refuses_a_changed_output_after_a_recorded_hash() {
    let t = T::new();
    let hunt = setup_finding(&t);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--output",
        &format!("{}/FORM.md", FINDING_DIR),
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    let work = t.tmp.join("work");
    t.write_text(&work.join(FINDING_DIR).join("FORM.md"), "first submit\n");
    t.zb_ok(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(
        std::fs::read_to_string(t.root.join(FINDING_DIR).join("FORM.md")).unwrap(),
        "first submit\n"
    );
    t.write_text(&work.join(FINDING_DIR).join("FORM.md"), "second submit\n");
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("hash mismatch"), "{}", err);
    assert_eq!(
        std::fs::read_to_string(t.root.join(FINDING_DIR).join("FORM.md")).unwrap(),
        "first submit\n",
        "a refused submit writes nothing"
    );
}

#[test]
fn lane_submit_refuses_missing_and_symlinked_outputs() {
    let t = T::new();
    let hunt = setup_finding(&t);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--output",
        &format!("{}/.scratch/video/final.mp4", FINDING_DIR),
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    let work = t.tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("expected output missing"), "{}", err);

    let outside = t.tmp.join("outside.mp4");
    t.write_text(&outside, "outside");
    let link = work.join(FINDING_DIR).join(".scratch/video/final.mp4");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("symlink"), "{}", err);
    assert!(!t
        .root
        .join(FINDING_DIR)
        .join(".scratch/video/final.mp4")
        .exists());
}

#[test]
fn lane_submit_scopes_outputs_to_the_source_finding() {
    let t = T::new();
    let hunt = setup_finding(&t);
    let source = format!(
        "{{\"event\":\"poc_video_pass\",\"finding\":\"{}\"}}",
        FINDING
    );

    // A manifest naming another store area is refused before any write.
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--source-event",
        &source,
        "--output",
        "lanes/events.jsonl",
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    let work = t.tmp.join("work");
    t.write_text(&work.join("lanes/events.jsonl"), "tampered\n");
    let before = std::fs::read(t.root.join("lanes/events.jsonl")).unwrap();
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("source_event.finding"), "{}", err);
    assert_eq!(
        std::fs::read(t.root.join("lanes/events.jsonl")).unwrap(),
        before,
        "non-finding store state is untouched"
    );

    // An output inside the finding directory is accepted.
    let out_rel = format!("{}/.scratch/review/out.md", FINDING_DIR);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "review",
        "--source-event",
        &source,
        "--output",
        &out_rel,
    ]);
    let review = format!("{}/review", hunt);
    let nonce = claim_lane(&t, &review);
    t.write_text(&work.join(&out_rel), "reviewed\n");
    t.zb_ok(&[
        "lane",
        "submit",
        &review,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(
        std::fs::read_to_string(t.root.join(&out_rel)).unwrap(),
        "reviewed\n"
    );

    // Strict: an unresolvable finding refuses instead of widening the scope.
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "draft",
        "--source-event",
        "{\"event\":\"poc_video_pass\",\"finding\":\"hackerone/acme/missing\"}",
        "--output",
        &out_rel,
    ]);
    let draft = format!("{}/draft", hunt);
    let nonce = claim_lane(&t, &draft);
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &draft,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("cannot scope outputs"), "{}", err);
}

#[test]
fn lane_submit_refuses_a_finding_that_resolves_outside_the_store() {
    let t = T::new();
    let hunt = setup_finding(&t);
    // A finding directory can be a symlink: the finding scope must intersect
    // the store scope, not replace it.
    let outside = t.tmp.join("outside-finding");
    std::fs::rename(t.root.join(FINDING_DIR), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, t.root.join(FINDING_DIR)).unwrap();
    let rel = format!("{}/out.txt", FINDING_DIR);
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--source-event",
        &format!(
            "{{\"event\":\"poc_video_pass\",\"finding\":\"{}\"}}",
            FINDING
        ),
        "--output",
        &rel,
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    let work = t.tmp.join("work");
    t.write_text(&work.join(&rel), "payload");
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("outside the store"), "{}", err);
    assert!(
        !outside.join("out.txt").exists(),
        "nothing lands outside the store"
    );
}

#[test]
fn lane_transfer_checks_symlinked_ancestors_before_creating() {
    let t = T::new();
    let hunt = setup_finding(&t);
    let outside = t.tmp.join("outside");
    std::fs::create_dir_all(&outside).unwrap();

    // submit: a symlinked ancestor inside the store reaches outside it.
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--output",
        "escape/deep/file.txt",
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    std::os::unix::fs::symlink(&outside, t.root.join("escape")).unwrap();
    let work = t.tmp.join("work");
    t.write_text(&work.join("escape/deep/file.txt"), "payload");
    let (code, _, err) = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("escapes"), "{}", err);
    assert!(
        !outside.join("deep").exists(),
        "submit creates nothing outside the store before refusing"
    );

    // materialize: a symlinked ancestor inside --to reaches outside it.
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "poc",
        "--input",
        &format!("{}/FORM.md", FINDING_DIR),
    ]);
    let poc = format!("{}/poc", hunt);
    let nonce = claim_lane(&t, &poc);
    let dest = t.tmp.join("materialize");
    std::fs::create_dir_all(&dest).unwrap();
    std::os::unix::fs::symlink(&outside, dest.join("findings")).unwrap();
    let (code, _, err) = t.run(&[
        "lane",
        "materialize",
        &poc,
        "--nonce",
        &nonce,
        "--to",
        dest.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("escapes"), "{}", err);
    assert!(
        !outside.join("hackerone").exists(),
        "materialize creates nothing outside --to before refusing"
    );
}

fn write_events(t: &T, events: &[Value]) {
    let text: String = events
        .iter()
        .map(|e| format!("{}\n", e))
        .collect::<Vec<_>>()
        .join("");
    t.write_text(&t.root.join("lanes/events.jsonl"), &text);
}

fn event(
    ts: &str,
    lane: &str,
    kind: &str,
    action: &str,
    agent: &str,
    machine: &str,
    nonce: &str,
    attempt: i64,
    data: Value,
) -> Value {
    json!({
        "ts": ts, "lane": lane, "hunt": "h1", "kind": kind, "action": action,
        "agent": agent, "machine": machine, "nonce": nonce, "attempt": attempt, "data": data
    })
}

#[test]
fn lane_stats_match_a_hand_built_event_log() {
    let t = T::new();
    t.init();
    write_events(
        &t,
        &[
            event(
                "2026-12-01T10:00:00Z",
                "h1/video",
                "video",
                "claim",
                "a/video",
                "m-a",
                "n1",
                1,
                json!({}),
            ),
            event(
                "2026-12-01T10:30:00Z",
                "h1/video",
                "video",
                "release",
                "a/video",
                "m-a",
                "n1",
                1,
                json!({"outcome": "done"}),
            ),
            event(
                "2026-12-02T09:00:00Z",
                "h1/poc",
                "poc",
                "claim",
                "b/poc",
                "m-b",
                "n2",
                1,
                json!({}),
            ),
            event(
                "2026-12-02T09:10:00Z",
                "h1/poc",
                "poc",
                "expire",
                "b/poc",
                "m-b",
                "n2",
                1,
                json!({}),
            ),
            event(
                "2026-12-02T09:15:00Z",
                "h1/poc",
                "poc",
                "claim",
                "c/poc",
                "m-c",
                "n3",
                2,
                json!({}),
            ),
            event(
                "2026-12-02T09:45:00Z",
                "h1/poc",
                "poc",
                "release",
                "c/poc",
                "m-c",
                "n3",
                2,
                json!({"outcome": "blocked"}),
            ),
        ],
    );
    let total: Value = serde_json::from_str(&t.zb_ok(&["lane", "stats", "--json"])).unwrap();
    assert_eq!(
        total,
        json!([{
            "group": null, "claims": 3, "completions": 1, "blocked": 1,
            "expired": 1, "working_seconds": 3600
        }])
    );
    let by_agent: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "stats", "--group-by", "agent", "--json"]))
            .unwrap();
    assert_eq!(
        by_agent,
        json!([
            {"group": "a/video", "claims": 1, "completions": 1, "blocked": 0, "expired": 0, "working_seconds": 1800},
            {"group": "b/poc", "claims": 1, "completions": 0, "blocked": 0, "expired": 1, "working_seconds": 0},
            {"group": "c/poc", "claims": 1, "completions": 0, "blocked": 1, "expired": 0, "working_seconds": 1800}
        ])
    );
    let by_day: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "stats", "--group-by", "day", "--json"])).unwrap();
    assert_eq!(by_day.as_array().unwrap().len(), 2);
    assert_eq!(by_day[0]["group"], json!("2026-12-01"));
    assert_eq!(by_day[0]["claims"], json!(1));
    assert_eq!(by_day[1]["group"], json!("2026-12-02"));
    assert_eq!(by_day[1]["claims"], json!(2));
    assert_eq!(by_day[1]["working_seconds"], json!(1800));
    let by_kind: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "stats", "--group-by", "kind", "--json"])).unwrap();
    assert_eq!(by_kind[0]["group"], json!("poc"));
    assert_eq!(by_kind[1]["group"], json!("video"));
    let text = t.zb_ok(&["lane", "stats"]);
    assert!(text.contains("all\t3\t1\t1\t1\t1h0m"), "{}", text);
    let (code, _, err) = t.run(&["lane", "stats", "--group-by", "vendor"]);
    assert_eq!(code, 1);
    assert!(err.contains("invalid lane stats --group-by"), "{}", err);
}

#[test]
fn lane_stats_since_window_keeps_only_recent_events() {
    let t = T::new();
    t.init();
    let now = chrono::Utc::now();
    let at = |minutes: i64| {
        (now - chrono::Duration::minutes(minutes))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    write_events(
        &t,
        &[
            event(
                &at(60),
                "h1/video",
                "video",
                "claim",
                "a/video",
                "m-a",
                "n1",
                1,
                json!({}),
            ),
            event(
                &at(5),
                "h1/video",
                "video",
                "release",
                "a/video",
                "m-a",
                "n1",
                1,
                json!({"outcome": "done"}),
            ),
        ],
    );
    let all: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "stats", "--since", "1d", "--json"])).unwrap();
    assert_eq!(all[0]["claims"], json!(1));
    assert_eq!(all[0]["completions"], json!(1));
    assert_eq!(all[0]["working_seconds"], json!(3300));
    // The claim is outside the window, so the release has nothing to pair with.
    let recent: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "stats", "--since", "10m", "--json"])).unwrap();
    assert_eq!(recent[0]["claims"], json!(0));
    assert_eq!(recent[0]["completions"], json!(1));
    assert_eq!(recent[0]["working_seconds"], json!(0));
}

#[test]
fn lane_lifecycle_events_mirror_to_the_program_and_dispatch_hooks() {
    let t = T::new();
    let hunt = setup_finding(&t);
    let hook_out = t.tmp.join("hook-events.txt");
    let config_path = t.root.join("config.json");
    let mut config = if config_path.is_file() {
        t.read_json(&config_path)
    } else {
        json!({})
    };
    config["hooks"] = json!([{
        "events": ["lane_claimed", "lane_done", "lane_blocked"],
        "type": "command",
        "command": ["sh", "-c", &format!("printf '%s\\n' \"$ZB_EVENT\" >> {}", hook_out.display())]
    }]);
    t.write_json(&config_path, &config);

    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--source-event",
        &format!(
            "{{\"event\":\"poc_video_pass\",\"finding\":\"{}\"}}",
            FINDING
        ),
    ]);
    let lane = format!("{}/video", hunt);
    let nonce = claim_lane(&t, &lane);
    t.zb_ok(&[
        "lane",
        "release",
        &lane,
        "--nonce",
        &nonce,
        "--outcome",
        "done",
        "--note",
        "recorded",
    ]);

    let program_events: Vec<Value> =
        std::fs::read_to_string(t.root.join("programs/hackerone/acme/events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let names: Vec<&str> = program_events
        .iter()
        .filter_map(|e| e["event"].as_str())
        .collect();
    assert_eq!(names, vec!["lane_claimed", "lane_done"]);
    assert_eq!(program_events[0]["data"]["lane"], json!(lane));
    assert_eq!(program_events[0]["data"]["agent"], json!("a/video"));
    assert_eq!(program_events[0]["finding"], json!("cache-poison"));
    assert_eq!(program_events[0]["data"]["finding"], json!(FINDING));
    assert_eq!(program_events[1]["data"]["note"], json!("recorded"));
    assert!(
        program_events[0]["data"].get("nonce").is_none(),
        "the nonce never leaves the lane log"
    );

    let dispatched = std::fs::read_to_string(&hook_out).unwrap_or_default();
    assert_eq!(dispatched, "lane_claimed\nlane_done\n");
}
