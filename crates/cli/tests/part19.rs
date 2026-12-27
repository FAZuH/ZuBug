mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const REF: &str = "hackerone/acme/cache-poison";

fn write_executable(t: &T, rel: &str, body: &str) -> PathBuf {
    let path = t.tmp.join(rel);
    t.write_text(&path, body);
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

fn write_hooks_config(t: &T, hooks: Value) {
    t.write_json(&t.root.join("config.json"), &json!({"hooks": hooks}));
}

fn program_events(t: &T) -> Vec<Value> {
    let text = t.events_text("hackerone/acme");
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn events_text(t: &T) -> String {
    t.events_text("hackerone/acme")
}

fn setup_finding(t: &T) {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        REF,
        "--title",
        "Cache poisoning lets attackers fixate sessions",
    ]);
    let dir = t.root.join("findings/hackerone/acme/cache-poison");
    t.write_text(
        &dir.join("FORM.md"),
        "# Cache poisoning lets attackers fixate sessions\n\n## Summary\n\nSessions can be fixated by a poisoned cache entry.\n\n## Description\n\nDetails.\n",
    );
}

fn setup_paid_program(t: &T) {
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "offers_bounties=true",
        "state=open",
        "payout={\"rows\":[{\"name\":\"Core\",\"use_range\":false,\"low\":100,\"medium\":500,\"high\":2000,\"critical\":5000}],\"source\":\"https://hackerone.com/acme\",\"fetched_at\":\"2026-01-01T00:00:00Z\"}",
        "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"submission\":true,\"payout_row\":\"Core\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "cache-poison",
        "asset=api.acme.com",
        "severity_type=cvss-3.1",
        "cvss_vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    ]);
}

fn field_value(payload: &Value, name: &str) -> Option<String> {
    payload["embeds"][0]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == name)
        .and_then(|f| f["value"].as_str())
        .map(|s| s.to_string())
}

#[test]
fn test_hooks_doctor_reports_bad_config_without_echoing_values() {
    let t = T::new();
    t.init();
    write_hooks_config(
        &t,
        json!([
            {"event": "finding_set", "type": "discord", "preset": "discord", "url_env": "ZB_DISCORD_WEBHOOK_URL", "url": "https://example.invalid/SECRETVALUE123"},
            {"event": "finding_set", "type": "command", "command": "/bin/true"}
        ]),
    );
    let (code, out, err) = t.run(&["doctor", "--json"]);
    let payload: Value = serde_json::from_str(&out)
        .unwrap_or_else(|_| panic!("doctor json: out={} err={}", out, err));
    let errors: Vec<String> = payload["errors"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|e| e.as_str().unwrap_or_default().to_string())
        .collect();
    let joined = errors.join("\n");
    assert_ne!(code, 0, "doctor should fail on bad hooks: {}", joined);
    assert!(joined.contains("hooks[0]"), "{}", joined);
    assert!(joined.contains("unknown key"), "{}", joined);
    assert!(joined.contains("hooks[1]"), "{}", joined);
    assert!(!joined.contains("SECRETVALUE123"), "{}", joined);

    write_hooks_config(
        &t,
        json!([
            {"event": "finding_set:verified", "type": "command", "command": ["/bin/true"]},
            {"events": ["finding_set"], "type": "discord", "preset": "discord", "url_env": "ZB_DISCORD_WEBHOOK_URL"}
        ]),
    );
    let (code, out, err) = t.run(&["doctor", "--json"]);
    let payload: Value = serde_json::from_str(&out)
        .unwrap_or_else(|_| panic!("doctor json: out={} err={}", out, err));
    let errors: Vec<String> = payload["errors"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|e| e.as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        !errors.iter().any(|e| e.contains("hooks")),
        "valid hooks flagged: {:?} (code {} err {})",
        errors,
        code,
        err
    );
}

#[test]
fn test_command_hook_receives_event_on_stdin_and_env() {
    let t = T::new();
    setup_finding(&t);
    let script = write_executable(
        &t,
        "hook-capture.sh",
        "#!/bin/sh\ncat > \"$HOOK_CAPTURE_STDIN\"\nenv > \"$HOOK_CAPTURE_ENV\"\nexit 0\n",
    );
    let stdin_path = t.tmp.join("hook-stdin.json");
    let env_path = t.tmp.join("hook-env.txt");
    write_hooks_config(
        &t,
        json!([{"event": "finding_set:verified", "type": "command", "command": [script.display().to_string()]}]),
    );
    let env = [
        ("HOOK_CAPTURE_STDIN", stdin_path.display().to_string()),
        ("HOOK_CAPTURE_ENV", env_path.display().to_string()),
    ];
    let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();

    // Non-matching transition must not fire the hook.
    let (code, _out, err) = t.run_env(&["finding", "set", "cache-poison", "state=poc"], &env_refs);
    assert_eq!(code, 0, "{}", err);
    assert!(!stdin_path.exists(), "hook fired on non-matching state");

    let (code, _out, err) = t.run_env(
        &["finding", "set", "cache-poison", "state=verified"],
        &env_refs,
    );
    assert_eq!(code, 0, "{}", err);
    let stdin_text = fs::read_to_string(&stdin_path).expect("hook stdin capture");
    let payload: Value = serde_json::from_str(&stdin_text).unwrap();
    assert_eq!(payload["event"], "finding_set");
    assert_eq!(payload["finding"], "cache-poison");
    assert_eq!(payload["data"]["state_to"], "verified");
    assert!(payload["ts"].as_str().unwrap().ends_with('Z'));

    let env_text = fs::read_to_string(&env_path).unwrap();
    let event_line = env_text
        .lines()
        .find(|l| l.starts_with("ZB_EVENT_JSON="))
        .expect("ZB_EVENT_JSON env present");
    let env_payload: Value =
        serde_json::from_str(event_line.strip_prefix("ZB_EVENT_JSON=").unwrap()).unwrap();
    assert_eq!(env_payload, payload);
    assert!(env_text.lines().any(|l| l == "ZB_EVENT=finding_set"));

    assert!(
        !program_events(&t)
            .iter()
            .any(|e| e["event"] == "hook_failed"),
        "unexpected hook_failed"
    );
}

#[test]
fn test_command_hook_failure_never_fails_triggering_command() {
    let t = T::new();
    setup_finding(&t);
    let script = write_executable(&t, "hook-fail.sh", "#!/bin/sh\ncat > /dev/null\nexit 3\n");
    write_hooks_config(
        &t,
        json!([{"event": "finding_set", "type": "command", "command": [script.display().to_string()]}]),
    );
    let (code, _out, err) = t.run(&["finding", "set", "cache-poison", "state=poc"]);
    assert_eq!(code, 0, "triggering command must succeed: {}", err);
    let events = program_events(&t);
    let failed: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"] == "hook_failed")
        .collect();
    assert_eq!(failed.len(), 1, "events: {:?}", events);
    assert_eq!(failed[0]["data"]["hook_index"], 0);
    assert_eq!(failed[0]["data"]["for_event"], "finding_set");
    assert!(
        failed[0]["data"]["error"]
            .as_str()
            .unwrap()
            .contains("code 3"),
        "{}",
        failed[0]["data"]["error"]
    );
    assert!(events.iter().any(|e| e["event"] == "finding_set"));
}

fn fake_curl(t: &T, http_code: &str) -> PathBuf {
    let bin = t.tmp.join("fakebin");
    fs::create_dir_all(&bin).unwrap();
    let body = format!(
        "#!/bin/sh\necho x >> \"$ZB_TEST_CURL_COUNT\"\nprintf '%s\\n' \"$@\" > \"$ZB_TEST_CURL_ARGS\"\ncat > \"$ZB_TEST_CURL_STDIN\"\nprintf '\\n__ZB_HTTP_CODE__:{}\\n'\n",
        http_code
    );
    let path = bin.join("curl");
    t.write_text(&path, &body);
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    bin
}

#[test]
fn test_discord_hook_posts_payload_via_curl_without_logging_url() {
    let t = T::new();
    setup_finding(&t);
    setup_paid_program(&t);
    let fakebin = fake_curl(&t, "204");
    let args_path = t.tmp.join("curl-args.txt");
    let stdin_path = t.tmp.join("curl-stdin.json");
    let count_path = t.tmp.join("curl-count.txt");
    write_hooks_config(
        &t,
        json!([{"event": "finding_set:verified", "type": "discord", "preset": "discord", "url_env": "ZB_TEST_DISCORD_WEBHOOK_URL"}]),
    );
    let webhook = "https://discord.example.invalid/webhook/SECRETTOKEN123";
    let path_env = format!(
        "{}:{}",
        fakebin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let (code, out, err) = t.run_env(
        &["finding", "set", "cache-poison", "state=verified"],
        &[
            ("PATH", path_env.as_str()),
            ("ZB_TEST_DISCORD_WEBHOOK_URL", webhook),
            (
                "ZB_TEST_CURL_ARGS",
                args_path.display().to_string().as_str(),
            ),
            (
                "ZB_TEST_CURL_STDIN",
                stdin_path.display().to_string().as_str(),
            ),
            (
                "ZB_TEST_CURL_COUNT",
                count_path.display().to_string().as_str(),
            ),
        ],
    );
    assert_eq!(code, 0, "out={} err={}", out, err);

    let count = fs::read_to_string(&count_path).unwrap();
    assert_eq!(count.lines().count(), 1, "curl invocations");

    let curl_args = fs::read_to_string(&args_path).unwrap();
    assert!(curl_args.contains("POST"), "{}", curl_args);
    assert!(curl_args.contains("--data-binary"), "{}", curl_args);
    assert!(
        !curl_args.contains("SECRETTOKEN123"),
        "webhook secret in curl argv: {}",
        curl_args
    );
    assert!(
        !curl_args.contains("discord.example.invalid"),
        "{}",
        curl_args
    );
    let arg_lines: Vec<&str> = curl_args.lines().collect();
    let k_pos = arg_lines
        .iter()
        .position(|l| *l == "-K")
        .expect("curl invoked with -K config file");
    let config_path = arg_lines[k_pos + 1];
    assert!(
        !std::path::Path::new(config_path).exists(),
        "curl config file removed after run: {}",
        config_path
    );

    let body_text = fs::read_to_string(&stdin_path).unwrap();
    let payload: Value = serde_json::from_str(&body_text).unwrap();
    assert_eq!(payload["content"], "$2,000");
    assert_eq!(
        payload["embeds"][0]["title"],
        "Cache poisoning lets attackers fixate sessions"
    );
    assert_eq!(payload["embeds"][0]["color"], 0xFF4500);
    let severity = field_value(&payload, "Severity").unwrap();
    assert!(
        severity.starts_with("8.8 High (CVSS 3.1)\n"),
        "{}",
        severity
    );
    assert_eq!(field_value(&payload, "Band").unwrap(), "High; $2,000");
    assert!(
        field_value(&payload, "Finding")
            .unwrap()
            .contains("Sessions can be fixated"),
        "{}",
        body_text
    );
    assert_eq!(
        field_value(&payload, "Program").unwrap(),
        "[hackerone/acme](https://hackerone.com/acme) (open)"
    );
    assert_eq!(
        field_value(&payload, "Evidence").unwrap(),
        "hackerone/acme/cache-poison"
    );
    assert!(field_value(&payload, "Next").is_none(), "{}", body_text);
    assert!(payload["embeds"][0]["footer"]["text"]
        .as_str()
        .unwrap()
        .starts_with("OpenCode Agent"));

    assert!(!out.contains("SECRETTOKEN123"), "{}", out);
    assert!(!err.contains("SECRETTOKEN123"), "{}", err);
    assert!(!events_text(&t).contains("SECRETTOKEN123"));
    assert!(!events_text(&t).contains("discord.example.invalid"));
    assert!(
        !program_events(&t)
            .iter()
            .any(|e| e["event"] == "hook_failed"),
        "unexpected hook_failed: {:?}",
        program_events(&t)
    );
}

#[test]
fn test_discord_hook_missing_env_is_hook_failed() {
    let t = T::new();
    setup_finding(&t);
    write_hooks_config(
        &t,
        json!([{"event": "finding_set", "type": "discord", "preset": "discord", "url_env": "ZB_HOOK_TEST_UNSET_9X7"}]),
    );
    let (code, _out, err) = t.run(&["finding", "set", "cache-poison", "state=poc"]);
    assert_eq!(code, 0, "{}", err);
    let events = program_events(&t);
    let failed: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"] == "hook_failed")
        .collect();
    assert_eq!(failed.len(), 1, "events: {:?}", events);
    assert!(
        failed[0]["data"]["error"]
            .as_str()
            .unwrap()
            .contains("ZB_HOOK_TEST_UNSET_9X7"),
        "{}",
        failed[0]["data"]["error"]
    );
}

#[test]
fn test_discord_hook_non_2xx_single_attempt_hook_failed() {
    let t = T::new();
    setup_finding(&t);
    let fakebin = fake_curl(&t, "500");
    let args_path = t.tmp.join("curl-args.txt");
    let stdin_path = t.tmp.join("curl-stdin.json");
    let count_path = t.tmp.join("curl-count.txt");
    write_hooks_config(
        &t,
        json!([{"event": "finding_set", "type": "discord", "preset": "discord", "url_env": "ZB_TEST_DISCORD_WEBHOOK_URL"}]),
    );
    let webhook = "https://discord.example.invalid/webhook/SECRETTOKEN123";
    let path_env = format!(
        "{}:{}",
        fakebin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let args_s = args_path.display().to_string();
    let stdin_s = stdin_path.display().to_string();
    let count_s = count_path.display().to_string();
    let (code, out, err) = t.run_env(
        &["finding", "set", "cache-poison", "state=poc"],
        &[
            ("PATH", path_env.as_str()),
            ("ZB_TEST_DISCORD_WEBHOOK_URL", webhook),
            ("ZB_TEST_CURL_ARGS", args_s.as_str()),
            ("ZB_TEST_CURL_STDIN", stdin_s.as_str()),
            ("ZB_TEST_CURL_COUNT", count_s.as_str()),
        ],
    );
    assert_eq!(code, 0, "out={} err={}", out, err);
    let count = fs::read_to_string(&count_path).unwrap();
    assert_eq!(count.lines().count(), 1, "exactly one attempt");
    let events = program_events(&t);
    let failed: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"] == "hook_failed")
        .collect();
    assert_eq!(failed.len(), 1, "events: {:?}", events);
    assert!(
        failed[0]["data"]["error"]
            .as_str()
            .unwrap()
            .contains("HTTP 500"),
        "{}",
        failed[0]["data"]["error"]
    );
    assert!(!events_text(&t).contains("SECRETTOKEN123"));
    assert!(!out.contains("SECRETTOKEN123"));
    assert!(!err.contains("SECRETTOKEN123"));
    let curl_args = fs::read_to_string(&args_path).unwrap_or_default();
    assert!(!curl_args.contains("SECRETTOKEN123"), "{}", curl_args);
}

fn setup_rejecting_discord(t: &T) -> (PathBuf, PathBuf) {
    setup_finding(t);
    let fakebin = fake_curl(t, "204");
    write_hooks_config(
        t,
        json!([{"event": "finding_set", "type": "discord", "preset": "discord", "url_env": "ZB_TEST_DISCORD_WEBHOOK_URL"}]),
    );
    (fakebin, t.tmp.join("curl-count.txt"))
}

fn run_with_webhook(t: &T, fakebin: &PathBuf, webhook: &str) -> (i32, String, String) {
    let count_s = t.tmp.join("curl-count.txt").display().to_string();
    let args_s = t.tmp.join("curl-args.txt").display().to_string();
    let stdin_s = t.tmp.join("curl-stdin.json").display().to_string();
    let path_env = format!(
        "{}:{}",
        fakebin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    t.run_env(
        &["finding", "set", "cache-poison", "state=poc"],
        &[
            ("PATH", path_env.as_str()),
            ("ZB_TEST_DISCORD_WEBHOOK_URL", webhook),
            ("ZB_TEST_CURL_ARGS", args_s.as_str()),
            ("ZB_TEST_CURL_STDIN", stdin_s.as_str()),
            ("ZB_TEST_CURL_COUNT", count_s.as_str()),
        ],
    )
}

fn assert_webhook_rejected(t: &T, code: i32, out: &str, err: &str, count_path: &PathBuf) {
    assert_eq!(code, 0, "out={} err={}", out, err);
    assert!(
        !count_path.exists(),
        "curl must not run for invalid webhook URL"
    );
    let events = program_events(t);
    let failed: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"] == "hook_failed")
        .collect();
    assert_eq!(failed.len(), 1, "events: {:?}", events);
    let error = failed[0]["data"]["error"].as_str().unwrap();
    assert!(error.contains("invalid"), "error: {}", error);
    assert!(!error.contains("SECRET"), "error echoes URL: {}", error);
    assert!(!events_text(t).contains("SECRETTOKEN123"));
}

#[test]
fn test_discord_hook_rejects_non_https_webhook_url() {
    let t = T::new();
    let (fakebin, count_path) = setup_rejecting_discord(&t);
    let (code, out, err) = run_with_webhook(
        &t,
        &fakebin,
        "http://discord.example.invalid/webhook/SECRETTOKEN123",
    );
    assert_webhook_rejected(&t, code, &out, &err, &count_path);
}

#[test]
fn test_discord_hook_rejects_webhook_url_with_newline_injection() {
    let t = T::new();
    let (fakebin, count_path) = setup_rejecting_discord(&t);
    let (code, out, err) = run_with_webhook(
        &t,
        &fakebin,
        "https://discord.example.invalid/webhook/SECRETTOKEN123\nurl = \"https://evil.example/\"",
    );
    assert_webhook_rejected(&t, code, &out, &err, &count_path);
}

#[test]
fn test_discord_hook_next_flags_video_review_rework() {
    let t = T::new();
    setup_finding(&t);
    let dir = t.root.join("findings/hackerone/acme/cache-poison");
    t.write_text(
        &dir.join(".scratch/video/review/1/REVIEW.md"),
        "Verdict: REWORK\nBody line that must not reach the payload.\n",
    );
    let fakebin = fake_curl(&t, "204");
    let args_path = t.tmp.join("curl-args.txt");
    let stdin_path = t.tmp.join("curl-stdin.json");
    let count_path = t.tmp.join("curl-count.txt");
    write_hooks_config(
        &t,
        json!([{"event": "finding_set:verified", "type": "discord", "preset": "discord", "url_env": "ZB_TEST_DISCORD_WEBHOOK_URL"}]),
    );
    let path_env = format!(
        "{}:{}",
        fakebin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let args_s = args_path.display().to_string();
    let stdin_s = stdin_path.display().to_string();
    let count_s = count_path.display().to_string();
    let (code, _out, err) = t.run_env(
        &["finding", "set", "cache-poison", "state=verified"],
        &[
            ("PATH", path_env.as_str()),
            (
                "ZB_TEST_DISCORD_WEBHOOK_URL",
                "https://discord.example.invalid/webhook/SECRETTOKEN123",
            ),
            ("ZB_TEST_CURL_ARGS", args_s.as_str()),
            ("ZB_TEST_CURL_STDIN", stdin_s.as_str()),
            ("ZB_TEST_CURL_COUNT", count_s.as_str()),
        ],
    );
    assert_eq!(code, 0, "{}", err);
    let body_text = fs::read_to_string(&stdin_path).unwrap();
    let payload: Value = serde_json::from_str(&body_text).unwrap();
    assert_eq!(
        field_value(&payload, "Next").unwrap(),
        "Video review round 1 REWORK"
    );
    assert!(
        !body_text.contains("must not reach the payload"),
        "{}",
        body_text
    );
}

#[test]
fn the_internal_marker_does_not_reach_a_hook_child() {
    let t = T::new();
    setup_finding(&t);
    let script = write_executable(
        &t,
        "hook-env.sh",
        "#!/bin/sh\ncat > /dev/null\nenv > \"$HOOK_CAPTURE_ENV\"\nexit 0\n",
    );
    let env_path = t.tmp.join("hook-env.txt");
    write_hooks_config(
        &t,
        json!([{"event": "finding_set", "type": "command", "command": [script.display().to_string()]}]),
    );
    let env = [("HOOK_CAPTURE_ENV", env_path.display().to_string())];
    let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (code, _out, err) = t.run_env(&["finding", "set", "cache-poison", "state=poc"], &env_refs);
    assert_eq!(code, 0, "{}", err);
    let env_text = fs::read_to_string(&env_path).expect("hook env capture");
    assert!(
        !env_text.lines().any(|l| l.starts_with("ZB_MCP_INTERNAL=")),
        "marker leaked to hook child: {}",
        env_text
    );
}
