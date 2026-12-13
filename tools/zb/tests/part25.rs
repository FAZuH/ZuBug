mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn setup(t: &T) -> String {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    hunt_component(t, "lane1")
}

fn hunt_component(t: &T, reference: &str) -> String {
    let dir = t.zb_ok(&["path", "--hunt", reference]).trim().to_string();
    std::path::Path::new(&dir)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string()
}

fn zb_command(t: &T, args: &[&str], env: &[(&str, &str)]) -> Command {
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
        .env_remove("ZB_PROFILE")
        .env_remove("ZUBUG_INSTALL_REEXEC")
        .current_dir(&t.tmp);
    for (key, value) in env {
        cmd.env(key, value);
    }
    cmd
}

fn spawn_watch(t: &T, args: &[&str], env: &[(&str, &str)]) -> Child {
    zb_command(t, args, env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch")
}

/// Wait for the child, killing it if it outlives the limit so a hung watch
/// fails the test instead of the suite.
fn wait_output(mut child: Child, limit: Duration) -> (i32, String, String) {
    let start = Instant::now();
    while child.try_wait().expect("try_wait").is_none() {
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            panic!("watch did not finish within {:?}", limit);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut out = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut out)
        .expect("read stdout");
    let mut err = String::new();
    child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut err)
        .expect("read stderr");
    (child.wait().expect("wait").code().unwrap_or(-1), out, err)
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

#[test]
fn watch_lane_wakes_on_newly_opened_lane() {
    let t = T::new();
    let hunt = setup(&t);
    let child = spawn_watch(&t, &["watch", "lane", "--json", "--timeout", "30s"], &[]);
    std::thread::sleep(Duration::from_millis(300));
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let (code, out, err) = wait_output(child, Duration::from_secs(25));
    assert_eq!(code, 0, "{}", err);
    let value: Value = serde_json::from_str(&out).expect("watch prints the record as JSON");
    assert_eq!(value["lane"], json!(format!("{}/video", hunt)));
    assert_eq!(value["state"], json!("open"));
    assert_eq!(value["claim"], Value::Null);
}

#[test]
fn watch_lane_kind_and_hunt_filters_select_the_candidate() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let child = spawn_watch(
        &t,
        &[
            "watch",
            "lane",
            "--kind",
            "poc",
            "--hunt",
            "lane1",
            "--json",
            "--timeout",
            "30s",
        ],
        &[],
    );
    std::thread::sleep(Duration::from_millis(300));
    t.zb_ok(&["lane", "open", "lane1", "--kind", "review"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    let (code, out, err) = wait_output(child, Duration::from_secs(25));
    assert_eq!(code, 0, "{}", err);
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["lane"], json!(format!("{}/poc", hunt)));
}

#[test]
fn parallel_watch_claims_have_exactly_one_winner() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let args = |agent: &'static str| {
        vec![
            "watch",
            "lane",
            "--claim",
            "--agent",
            agent,
            "--timeout",
            "3s",
            "--json",
        ]
    };
    let a = spawn_watch(&t, &args("a/video"), &[]);
    let b = spawn_watch(&t, &args("b/video"), &[]);
    let (code_a, out_a, err_a) = wait_output(a, Duration::from_secs(25));
    let (code_b, out_b, err_b) = wait_output(b, Duration::from_secs(25));
    let codes = [code_a, code_b];
    assert_eq!(
        codes.iter().filter(|code| **code == 0).count(),
        1,
        "exactly one watcher wins: {:?} {:?} {:?} {:?}",
        codes,
        out_a,
        out_b,
        [err_a, err_b]
    );
    assert_eq!(
        codes.iter().filter(|code| **code == 8).count(),
        1,
        "the loser keeps watching and times out: {:?}",
        codes
    );
    let claim = record(&t, &hunt, "video")["claim"].clone();
    assert!(claim.is_object(), "the winner left a claim: {}", claim);
    let winner = claim["agent"].as_str().unwrap();
    assert!(winner == "a/video" || winner == "b/video", "{}", winner);
    let winner_out = if code_a == 0 { &out_a } else { &out_b };
    let value: Value = serde_json::from_str(winner_out).unwrap();
    assert_eq!(value["claim"]["agent"], json!(winner));
}

#[test]
fn watch_lane_timeout_exits_8_and_claims_nothing() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&[
        "lane",
        "claim",
        "lane1/video",
        "--agent",
        "holder/video",
        "--ttl",
        "1h",
    ]);
    let before = record(&t, &hunt, "video");
    let (code, out, err) = t.run(&["watch", "lane", "--timeout", "1s"]);
    assert_eq!(code, 8, "timeout has a distinct status: {}", err);
    assert_eq!(out, "", "timeout prints no lane");
    assert!(err.contains("timeout"), "{}", err);
    assert_eq!(record(&t, &hunt, "video"), before, "no claim was taken");
}

#[test]
fn watch_lane_skips_invalid_and_unclaimable_lanes() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "claim", "lane1/video", "--agent", "holder/video"]);
    t.write_text(
        &t.root.join(format!("lanes/{}/broken.json", hunt)),
        "{not json",
    );
    t.write_json(
        &t.root.join(format!("lanes/{}/bad.json", hunt)),
        &json!({"version": 1}),
    );
    let child = spawn_watch(&t, &["watch", "lane", "--json", "--timeout", "30s"], &[]);
    std::thread::sleep(Duration::from_millis(300));
    t.zb_ok(&["lane", "open", "lane1", "--kind", "poc"]);
    let (code, out, err) = wait_output(child, Duration::from_secs(25));
    assert_eq!(code, 0, "{}", err);
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["kind"], json!("poc"));
    assert!(err.contains("broken.json"), "{}", err);
    assert!(err.contains("bad.json"), "{}", err);
}

#[test]
fn watch_lane_wakes_with_polling_fallback() {
    let t = T::new();
    let hunt = setup(&t);
    let config_path = t.root.join("config.json");
    t.write_json(&config_path, &json!({"lanes": {"watch_poll_seconds": 1}}));
    let child = spawn_watch(
        &t,
        &["watch", "lane", "--json", "--timeout", "30s"],
        &[("ZB_WATCH_FORCE_POLL", "1")],
    );
    std::thread::sleep(Duration::from_millis(300));
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let (code, out, err) = wait_output(child, Duration::from_secs(25));
    assert_eq!(code, 0, "{}", err);
    assert!(
        err.contains("polling every 1s"),
        "the fallback is observable: {}",
        err
    );
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["lane"], json!(format!("{}/video", hunt)));
}

#[test]
fn watch_events_reads_from_a_byte_cursor_and_stops_at_count() {
    let t = T::new();
    setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "review"]);
    let log = std::fs::read_to_string(t.root.join("lanes/events.jsonl")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{}", log);
    let second_line_offset = lines[0].len() + 1;

    let out = t.zb_ok(&["watch", "events", "--since", "0", "--count", "1"]);
    assert_eq!(out.lines().collect::<Vec<_>>(), vec![lines[0]]);
    let out = t.zb_ok(&[
        "watch",
        "events",
        "--since",
        &second_line_offset.to_string(),
    ]);
    assert_eq!(out.lines().collect::<Vec<_>>(), vec![lines[1]]);
    // The default cursor is the end of the log: nothing old is reprinted.
    assert_eq!(t.zb_ok(&["watch", "events"]), "");
    // --json collects the selected events into one array.
    let value: Value =
        serde_json::from_str(&t.zb_ok(&["watch", "events", "--since", "0", "--json"])).unwrap();
    assert_eq!(value.as_array().unwrap().len(), 2);
    // A cursor inside a line is refused instead of printing garbage.
    let (code, _, err) = t.run(&["watch", "events", "--since", "3"]);
    assert_eq!(code, 1);
    assert!(err.contains("not at a line boundary"), "{}", err);
    let (code, _, err) = t.run(&["watch", "events", "--since", "999999"]);
    assert_eq!(code, 1);
    assert!(err.contains("past the end"), "{}", err);
}

#[test]
fn watch_events_follow_streams_new_lines() {
    let t = T::new();
    setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let child = spawn_watch(&t, &["watch", "events", "--follow", "--count", "1"], &[]);
    std::thread::sleep(Duration::from_millis(300));
    t.zb_ok(&["lane", "open", "lane1", "--kind", "review"]);
    let (code, out, err) = wait_output(child, Duration::from_secs(25));
    assert_eq!(code, 0, "{}", err);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 1, "{}", out);
    let event: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(event["action"], json!("open"));
    assert_eq!(event["kind"], json!("review"));
}

fn req_line(id: Value, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

fn call(id: i64, name: &str, arguments: Value) -> String {
    req_line(
        json!(id),
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
}

fn run_mcp(t: &T, lines: &[String]) -> (i32, Vec<Value>, String) {
    use std::io::Write;
    let mut child = zb_command(t, &["mcp"], &[])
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
    let responses = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("response JSON"))
        .collect();
    (
        out.status.code().unwrap_or(-1),
        responses,
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn mcp_watch_twins_are_read_only_and_read_lanes_and_events() {
    let t = T::new();
    let hunt = setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lines = vec![
        req_line(json!(1), "initialize", json!({})),
        req_line(json!(2), "tools/list", json!({})),
        call(3, "zb_watch_events", json!({"since": 0, "count": 1})),
        call(
            4,
            "zb_watch_lane",
            json!({"kind": "video", "timeout": "5s"}),
        ),
        call(5, "zb_watch_events", json!({"follow": true})),
    ];
    let (code, responses, err) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "{}", err);
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 87);
    for (name, read_only) in [("zb_watch_lane", false), ("zb_watch_events", true)] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == json!(name))
            .unwrap_or_else(|| panic!("missing {}", name));
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            json!(read_only),
            "{}",
            name
        );
    }
    let lane_tool = tools
        .iter()
        .find(|tool| tool["name"] == json!("zb_watch_lane"))
        .unwrap();
    assert!(
        lane_tool["description"]
            .as_str()
            .unwrap()
            .contains("annotated as a write"),
        "the optional claim must be documented: {}",
        lane_tool["description"]
    );
    let event_text = responses[2]["result"]["content"][0]["text"]
        .as_str()
        .expect("events text");
    let events: Value = serde_json::from_str(event_text.trim()).expect("event array");
    let events = events.as_array().expect("json mode collects into an array");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["action"], json!("open"));
    let lane_text = responses[3]["result"]["content"][0]["text"]
        .as_str()
        .expect("lane text");
    let record: Value = serde_json::from_str(lane_text).expect("lane record JSON");
    assert_eq!(record["lane"], json!(format!("{}/video", hunt)));
    assert_eq!(record["claim"], Value::Null);
    let unbounded = &responses[4];
    assert_eq!(unbounded["error"]["code"], json!(-32602), "{}", unbounded);
    assert!(
        unbounded["error"]["message"]
            .as_str()
            .unwrap()
            .contains("needs count"),
        "{}",
        unbounded
    );
}

#[test]
fn watch_without_a_watchable_store_falls_back_to_polling() {
    let t = T::new();
    let (code, out, err) = t.run(&["watch", "lane", "--timeout", "1s"]);
    assert_eq!(code, 8, "{}", err);
    assert_eq!(out, "");
    assert!(
        err.contains("polling every 2s"),
        "an unwatchable store degrades to polling: {}",
        err
    );
}

#[test]
fn watch_events_count_zero_prints_nothing() {
    let t = T::new();
    setup(&t);
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let (code, out, err) = t.run(&["watch", "events", "--since", "0", "--count", "0"]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(out, "");
    let (code, out, err) = t.run(&["watch", "events", "--since", "0", "--count", "0", "--json"]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), json!([]));
    let (code, _, err) = t.run(&["watch", "events", "--count", "-1"]);
    assert_eq!(code, 1);
    assert!(err.contains("must not be negative"), "{}", err);
}
