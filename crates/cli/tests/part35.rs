//! `gate check` and archived GitHub repositories.

mod common;
use std::io::Read;
use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;

use common::*;
use serde_json::json;
use serde_json::Value;

/// A GitHub API stand-in that answers every request with one response.
fn github_stub(status: &'static str, body: &'static str) -> String {
    github_stub_doing(status, body, || {})
}

/// The same, running `meanwhile` while the request is still unanswered.
fn github_stub_doing(
    status: &'static str,
    body: &'static str,
    meanwhile: impl Fn() + Send + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut request: Vec<u8> = vec![];
            let mut chunk = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&chunk[..n]),
                }
            }
            meanwhile();
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

fn archived_repo() -> String {
    github_stub(
        "200 OK",
        r#"{"full_name":"org-alpha/sample","archived":true}"#,
    )
}

fn live_repo() -> String {
    github_stub(
        "200 OK",
        r#"{"full_name":"org-alpha/sample","archived":false}"#,
    )
}

/// Nothing listens here, as when offline.
const UNREACHABLE: &str = "http://127.0.0.1:9";
const REPO: &str = "github.com/org-alpha/sample";

fn ready_program(t: &T, scope: Value) -> PathBuf {
    t.init();
    t.program("hackerone/org-alpha", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "offers_bounties=true",
        &format!("scope={}", scope),
    ]);
    let directory = t.root.join("programs/hackerone/org-alpha");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let policy = json!({"fetched_at": utc_now(), "source": "test", "sha256": policy_text_sha256("# Policy")});
    t.zb_ok(&["program", "set", "org-alpha", &format!("policy={}", policy)]);
    t.seed_snapshots("hackerone/org-alpha");
    directory
}

fn wildcard(exclude_archived: bool) -> Value {
    json!([{"asset": "github.com/org-alpha/*", "bounty": true, "exclude_archived": exclude_archived}])
}

fn gate(t: &T, api: &str, asset: &str) -> (i32, Value) {
    let (code, out, err) = t.run_env(
        &["gate", "check", "org-alpha", "--asset", asset, "--json"],
        &[("ZB_GITHUB_API_BASE", api)],
    );
    let payload = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
    (code, payload)
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn gate_warns_and_passes_an_archived_repo_when_the_row_allows_it() {
    let t = T::new();
    let directory = ready_program(&t, wildcard(false));

    let (code, payload) = gate(&t, &archived_repo(), REPO);

    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["result"], "PASS");
    assert_eq!(
        texts(&payload["warnings"]),
        ["repository github.com/org-alpha/sample is archived on GitHub"]
    );
    let events = t.read_record(&directory.join("events.jsonl"));
    let events = events.as_array().unwrap();
    assert_eq!(
        events.last().unwrap()["data"]["warnings"],
        payload["warnings"]
    );
}

#[test]
fn gate_blocks_an_archived_repo_when_the_covering_row_excludes_archived() {
    let t = T::new();
    ready_program(&t, wildcard(true));

    let (code, payload) = gate(&t, &archived_repo(), REPO);

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(
        texts(&payload["reasons"]),
        ["scope row 'github.com/org-alpha/*' excludes archived repositories (exclude_archived) and 'github.com/org-alpha/sample' is archived on GitHub"]
    );
    assert_eq!(texts(&payload["warnings"]).len(), 1, "{}", payload);
}

#[test]
fn gate_applies_exclude_archived_of_an_overridden_catch_all_row() {
    let t = T::new();
    ready_program(
        &t,
        json!([
            {"asset": "*", "bounty": true, "exclude_archived": true},
            {"asset": REPO, "bounty": true}
        ]),
    );

    let (code, payload) = gate(&t, &archived_repo(), REPO);

    assert_eq!(code, 2, "{}", payload);
}

#[test]
fn gate_passes_a_live_repo_without_a_warning() {
    let t = T::new();
    ready_program(&t, wildcard(true));

    let (code, payload) = gate(&t, &live_repo(), REPO);

    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["warnings"], json!([]));
}

#[test]
fn gate_reads_the_repository_from_any_way_of_writing_it() {
    let t = T::new();
    ready_program(&t, wildcard(true));
    let api = archived_repo();

    let codes = [
        "https://github.com/Org-Alpha/Sample.git/",
        "http://github.com/org-alpha/sample",
        "github.com/org-alpha/sample/tree/main/src",
    ]
    .map(|asset| gate(&t, &api, asset).0);

    assert_eq!(codes, [2, 2, 2]);
}

/// The one warning of a gate check that passes although the row excludes
/// archived repositories, because the archived state is unknown.
fn unknown_state_warning(api: &str, asset: &str) -> String {
    let t = T::new();
    ready_program(
        &t,
        json!([{"asset": asset, "bounty": true, "exclude_archived": true}]),
    );
    let (code, payload) = gate(&t, api, asset);
    assert_eq!(code, 0, "{}", payload);
    let warnings = texts(&payload["warnings"]);
    assert_eq!(warnings.len(), 1, "{}", payload);
    warnings[0].clone()
}

#[test]
fn gate_warns_when_github_cannot_be_reached() {
    let warning = unknown_state_warning(UNREACHABLE, REPO);

    assert!(
        warning.starts_with("archived state not checked: github check failed: cannot reach"),
        "{}",
        warning
    );
}

#[test]
fn gate_warns_when_github_rate_limits() {
    let api = github_stub("403 Forbidden", "{}");

    let warning = unknown_state_warning(&api, REPO);

    assert!(warning.contains("set GITHUB_TOKEN"), "{}", warning);
}

#[test]
fn gate_warns_when_github_does_not_show_the_repository() {
    let api = github_stub("404 Not Found", "{}");

    let warning = unknown_state_warning(&api, REPO);

    assert!(
        warning.contains("repository not found on GitHub"),
        "{}",
        warning
    );
}

#[test]
fn gate_warns_when_the_answer_has_no_archived_flag() {
    let api = github_stub("200 OK", r#"{"full_name":"org-alpha/sample"}"#);

    let warning = unknown_state_warning(&api, REPO);

    assert!(warning.contains("no archived flag"), "{}", warning);
}

#[test]
fn gate_says_nothing_about_an_asset_that_is_not_a_github_repository() {
    let t = T::new();
    ready_program(
        &t,
        json!([{"asset": "*", "bounty": true, "exclude_archived": true}]),
    );
    let assets = [
        "api.example.com",
        "com.example.app",
        "gitlab.example.com/org-alpha/sample",
        "github.com/org-alpha",
        "github.com/org-alpha/*",
    ];

    let answers = assets.map(|asset| {
        let (code, payload) = gate(&t, UNREACHABLE, asset);
        (code, payload["warnings"].clone())
    });

    assert_eq!(answers, assets.map(|_| (0, json!([]))));
}

#[test]
fn gate_warns_for_a_repository_reference_it_cannot_read() {
    let warning = unknown_state_warning(UNREACHABLE, "github.com/org-alpha/sample#readme");

    assert_eq!(
        warning,
        "archived state not checked: cannot read a repository from 'github.com/org-alpha/sample#readme'"
    );
}

#[test]
fn gate_keeps_the_other_checks_when_github_cannot_be_reached() {
    let t = T::new();
    ready_program(&t, wildcard(true));
    t.zb_ok(&["program", "set", "org-alpha", "offers_bounties=false"]);

    let (code, payload) = gate(&t, UNREACHABLE, REPO);

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(texts(&payload["reasons"]), ["offers_bounties is not true"]);
}

#[test]
fn gate_without_an_asset_has_nothing_to_look_up() {
    let t = T::new();
    ready_program(&t, wildcard(true));

    let out = t.zb_ok(&["gate", "check", "org-alpha", "--json"]);

    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["warnings"], json!([]));
}

#[test]
fn gate_text_output_prints_the_warning() {
    let t = T::new();
    ready_program(&t, wildcard(false));

    let out = t.zb_ok_env(
        &["gate", "check", "org-alpha", "--asset", REPO],
        &[("ZB_GITHUB_API_BASE", &archived_repo())],
    );

    assert!(
        out.contains("  warning: repository github.com/org-alpha/sample is archived on GitHub"),
        "{}",
        out
    );
}

/// A GitHub stand-in for a live repository that changes the program, with
/// `update_program`, before it answers.
fn changing_program(t: &T, changes: &[&str]) -> String {
    let (root, home) = (t.root.clone(), t.home.clone());
    let mut args = vec!["program", "set", "org-alpha"];
    args.extend_from_slice(changes);
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    github_stub_doing("200 OK", r#"{"archived":false}"#, move || {
        let mut command = std::process::Command::new(zb_bin());
        command.arg("--root").arg(&root).args(&args);
        isolate_zb_env(&mut command, &home);
        internal_marker(&mut command);
        assert!(command.status().unwrap().success());
    })
}

#[test]
fn gate_keeps_and_applies_an_exclusion_added_during_the_lookup() {
    let t = T::new();
    let directory = ready_program(&t, wildcard(false));
    let scope =
        json!([{"asset": "github.com/org-alpha/*", "bounty": true, "excluded_assets": [REPO]}]);
    let api = changing_program(&t, &[&format!("scope={scope}")]);

    let (code, payload) = gate(&t, &api, REPO);

    assert_eq!(code, 2, "{}", payload);
    let record = t.read_json(&directory.join("program.json"));
    assert_eq!(record["scope"], scope);
}

#[test]
fn gate_keeps_and_applies_a_rule_out_made_during_the_lookup() {
    let t = T::new();
    let directory = ready_program(&t, wildcard(false));
    let api = changing_program(&t, &["state=ineligible", "--reason", "closed to us"]);

    let (code, payload) = gate(&t, &api, REPO);

    assert_eq!(code, 3, "{}", payload);
    assert_eq!(payload["result"], "RULED_OUT");
    let record = t.read_json(&directory.join("program.json"));
    assert_eq!(record["state"], "ineligible");
}

#[test]
fn gate_looks_up_the_www_and_port_spellings() {
    let t = T::new();
    ready_program(
        &t,
        json!([{"asset": "*", "bounty": true, "exclude_archived": true}]),
    );
    let api = archived_repo();

    let codes = [
        "www.github.com/org-alpha/sample",
        "https://www.github.com/org-alpha/sample",
        "github.com:443/org-alpha/sample",
        "https://github.com:443/org-alpha/sample.git",
    ]
    .map(|asset| gate(&t, &api, asset).0);

    assert_eq!(codes, [2, 2, 2, 2]);
}

#[test]
fn a_dot_segment_is_not_an_owner_or_repository() {
    let t = T::new();
    ready_program(&t, json!([{"asset": "*", "bounty": true}]));
    let api = archived_repo();

    let warnings = [
        "github.com/../user",
        "github.com/org-alpha/..",
        "github.com/./user",
        "github.com/org-alpha/...git",
    ]
    .map(|asset| texts(&gate(&t, &api, asset).1["warnings"]));

    assert!(
        warnings
            .iter()
            .all(|w| w[0].starts_with("archived state not checked: cannot read a repository")),
        "{:?}",
        warnings
    );
    let (code, _, err) = t.run(&[
        "program",
        "repo-check",
        "org-alpha/..",
        "--program",
        "hackerone/org-alpha",
        "--offline",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("invalid repository"), "{}", err);
}

#[test]
fn gate_reports_the_archived_exclusion_beside_a_row_closed_to_submission() {
    let t = T::new();
    ready_program(
        &t,
        json!([{"asset": "github.com/org-alpha/*", "bounty": true, "submission": false,
                "exclude_archived": true}]),
    );

    let (code, payload) = gate(&t, &archived_repo(), REPO);

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(
        texts(&payload["reasons"]),
        [
            "row 'github.com/org-alpha/*' is not eligible for submission",
            "scope row 'github.com/org-alpha/*' excludes archived repositories (exclude_archived) and 'github.com/org-alpha/sample' is archived on GitHub"
        ]
    );
}

#[test]
fn gate_gives_the_archived_exclusion_once_when_a_scope_row_records_it() {
    let t = T::new();
    ready_program(
        &t,
        json!([
            {"asset": "github.com/org-alpha/*", "bounty": true, "exclude_archived": true},
            {"asset": REPO, "bounty": true, "archived": true}
        ]),
    );

    let (_, payload) = gate(&t, &archived_repo(), REPO);

    assert_eq!(
        texts(&payload["reasons"]),
        ["scope row 'github.com/org-alpha/*' excludes archived tested asset 'github.com/org-alpha/sample' via exclude_archived"]
    );
}
