//! `gate check --live`: the submission-day check against the live scope.

mod common;
use std::fs;
use std::path::PathBuf;

use common::*;
use serde_json::json;
use serde_json::Value;

const H1: &str = "https://hackerone.com/graphql";
const BUGCROWD_PAGE: &str = "https://bugcrowd.com/engagements/org-alpha";
const BUGCROWD_BRIEF: &str = "https://bugcrowd.com/engagements/org-alpha/changelog/v1.json";
const REPO: &str = "github.com/org-alpha/sample";

/// Stands in for `curl`: a URL with a canned file gets that answer, any other
/// is unreachable. Every requested URL is logged.
const FAKE_CURL: &str = r#"#!/bin/sh
for url; do :; done
cat >/dev/null
printf '%s\n' "$url" >>"$FAKE_CURL_DIR/calls"
name=$(printf '%s' "$url" | sed 's/[^A-Za-z0-9]/_/g')
[ -f "$FAKE_CURL_DIR/$name" ] || exit 7
[ -f "$FAKE_CURL_DIR/$name.meanwhile" ] && sh "$FAKE_CURL_DIR/$name.meanwhile" >/dev/null 2>&1
cat "$FAKE_CURL_DIR/$name"
printf '\n__ZB_HTTP_CODE__:%s' "$(cat "$FAKE_CURL_DIR/$name.code")"
"#;

/// The file the stand-in looks up for a URL.
fn file_name(url: &str) -> String {
    url.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

struct Live {
    t: T,
    web: PathBuf,
    program: &'static str,
}

impl Live {
    /// A program whose saved record passes the offline gate with `scope`.
    fn new(program: &'static str, scope: Value) -> Self {
        let t = T::new();
        t.init();
        t.program(program, &[("state", "open")]);
        t.zb_ok(&[
            "program",
            "set",
            program,
            "offers_bounties=true",
            &format!("scope={}", scope),
        ]);
        let directory = t.root.join("programs").join(program);
        t.write_text(&directory.join("policy.md"), "# Policy\n");
        let policy = json!({"fetched_at": utc_now(), "source": "test", "sha256": policy_text_sha256("# Policy")});
        t.zb_ok(&["program", "set", program, &format!("policy={}", policy)]);
        t.seed_snapshots(program);
        let web = t.tmp.join("web");
        fs::create_dir_all(web.join("bin")).unwrap();
        t.write_text(&web.join("curl.sh"), FAKE_CURL);
        install_executable(&web.join("curl.sh"), &web.join("bin/curl"));
        Live { t, web, program }
    }

    fn answer(&self, url: &str, status: u16, body: &str) {
        let name = file_name(url);
        fs::write(self.web.join(&name), body).unwrap();
        fs::write(self.web.join(format!("{name}.code")), status.to_string()).unwrap();
    }

    /// Change the program with `zb program set` while the request for `url`
    /// is still unanswered.
    fn change_during(&self, url: &str, changes: &[&str]) {
        let quoted: Vec<String> = changes.iter().map(|c| format!("'{c}'")).collect();
        let script = format!(
            "{}='1' '{}' --root '{}' program set {} {}\n",
            INTERNAL_ENV,
            zb_bin(),
            self.t.root.display(),
            self.program,
            quoted.join(" ")
        );
        let file = format!("{}.meanwhile", file_name(url));
        fs::write(self.web.join(file), script).unwrap();
    }

    fn zb(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        let path = format!("{}:/usr/bin:/bin", self.web.join("bin").display());
        let web = self.web.display().to_string();
        let mut all = vec![("PATH", path.as_str()), ("FAKE_CURL_DIR", web.as_str())];
        all.extend_from_slice(env);
        self.t.run_env(args, &all)
    }

    fn gate_env(&self, asset: &str, env: &[(&str, &str)]) -> (i32, Value) {
        let args = [
            "gate",
            "check",
            self.program,
            "--asset",
            asset,
            "--live",
            "--json",
        ];
        let (code, out, err) = self.zb(&args, env);
        let payload = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
        (code, payload)
    }

    fn gate(&self, asset: &str) -> (i32, Value) {
        self.gate_env(asset, &[])
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.web.join("calls")).unwrap_or_default()
    }

    fn directory(&self) -> PathBuf {
        self.t.root.join("programs").join(self.program)
    }
}

fn row(asset: &str) -> Value {
    json!({"asset_identifier": asset, "eligible_for_bounty": true, "eligible_for_submission": true, "instruction": "Core repositories"})
}

fn team(state: &str, offers: bool, rows: &[Value]) -> String {
    let edges: Vec<Value> = rows.iter().map(|node| json!({"node": node})).collect();
    json!({"data": {"team": {
        "handle": "org-alpha",
        "submission_state": state,
        "offers_bounties": offers,
        "structured_scopes": {"pageInfo": {"hasNextPage": false}, "edges": edges}
    }}})
    .to_string()
}

fn saved_wildcard() -> Value {
    json!([{"asset": "github.com/org-alpha/*", "bounty": true}])
}

fn h1(saved: Value, live: &[Value]) -> Live {
    let gate = Live::new("hackerone/org-alpha", saved);
    gate.answer(H1, 200, &team("open", true, live));
    gate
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
fn live_gate_passes_on_a_covering_wildcard_row_and_records_the_evidence() {
    let live = h1(saved_wildcard(), &[row("github.com/org-alpha/*")]);

    let (code, payload) = live.gate(REPO);

    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["result"], "PASS");
    let evidence = &payload["live"];
    assert_eq!(evidence["status"], "checked");
    assert_eq!(evidence["source"], "https://hackerone.com/org-alpha");
    assert_eq!(evidence["tested_asset"], REPO);
    assert_eq!(evidence["match"], "wildcard");
    assert_eq!(evidence["covering_row"]["asset"], "github.com/org-alpha/*");
    assert_eq!(evidence["covering_row"]["bounty"], true);
    assert_eq!(evidence["covering_row"]["instruction"], "Core repositories");
    assert_eq!(evidence["fetched_at"].as_str().unwrap().len(), 20);
    let events = live.t.read_record(&live.directory().join("events.jsonl"));
    assert_eq!(
        events.as_array().unwrap().last().unwrap()["data"]["live"],
        *evidence
    );
}

#[test]
fn live_gate_leaves_the_saved_scope_and_policy_untouched() {
    let saved = json!([{"asset": "github.com/org-alpha/*", "bounty": true, "exclude_archived": true,
        "excluded_assets": ["github.com/org-alpha/secret"]}]);
    let live = h1(saved.clone(), &[row("github.com/org-alpha/sample")]);
    let policy = fs::read(live.directory().join("policy.md")).unwrap();

    live.gate(REPO);

    let record = live.t.read_json(&live.directory().join("program.json"));
    assert_eq!(record["scope"], saved);
    assert_eq!(
        fs::read(live.directory().join("policy.md")).unwrap(),
        policy
    );
}

#[test]
fn live_gate_applies_saved_exclusions_to_the_live_row() {
    let live = h1(
        json!([
            {"asset": "github.com/org-alpha/*", "bounty": true, "excluded_assets": [REPO]},
            {"asset": REPO, "bounty": true}
        ]),
        &[row("github.com/org-alpha/*")],
    );

    let (code, payload) = live.gate(REPO);

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BLOCKED");
    assert_eq!(
        texts(&payload["reasons"]),
        ["live scope: scope row 'github.com/org-alpha/*' excludes tested asset 'github.com/org-alpha/sample' via excluded_assets entry 'github.com/org-alpha/sample'"]
    );
}

#[test]
fn live_gate_carries_saved_exclusions_from_a_glob_row_to_a_bare_owner_row() {
    let live = h1(
        json!([
            {"asset": "github.com/org-alpha/*", "bounty": true, "excluded_assets": [REPO]},
            {"asset": REPO, "bounty": true}
        ]),
        &[row("https://github.com/org-alpha")],
    );

    let (code, payload) = live.gate(REPO);

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BLOCKED");
}

#[test]
fn live_gate_applies_saved_exclude_archived_to_a_live_archived_row() {
    let mut archived = row(REPO);
    archived["archived_at"] = json!("2026-01-01T00:00:00Z");
    let live = h1(
        json!([{"asset": "github.com/org-alpha/*", "bounty": true, "exclude_archived": true}]),
        &[row("github.com/org-alpha/*"), archived],
    );

    let (code, payload) = live.gate(REPO);

    assert_eq!(code, 2, "{}", payload);
    assert!(
        texts(&payload["reasons"])[0].contains("via exclude_archived"),
        "{}",
        payload
    );
}

/// The one reason of a live gate that blocks although the saved record passes.
fn live_blocker(state: &str, offers: bool, rows: &[Value]) -> String {
    let live = Live::new("hackerone/org-alpha", saved_wildcard());
    live.answer(H1, 200, &team(state, offers, rows));
    let (code, payload) = live.gate(REPO);
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BLOCKED", "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert_eq!(reasons.len(), 1, "{}", payload);
    reasons[0].clone()
}

#[test]
fn live_gate_blocks_an_asset_the_live_scope_no_longer_covers() {
    let reason = live_blocker("open", true, &[row("github.com/other/*")]);

    assert_eq!(
        reason,
        "live scope: no scope row with asset 'github.com/org-alpha/sample'"
    );
}

#[test]
fn live_gate_blocks_a_live_row_without_bounty() {
    let mut unpaid = row(REPO);
    unpaid["eligible_for_bounty"] = json!(false);

    let reason = live_blocker("open", true, &[unpaid]);

    assert!(reason.contains("does not have bounty true"), "{}", reason);
}

#[test]
fn live_gate_blocks_a_live_row_closed_to_submission() {
    let mut closed = row(REPO);
    closed["eligible_for_submission"] = json!(false);

    let reason = live_blocker("open", true, &[closed]);

    assert_eq!(
        reason,
        "live scope: row 'github.com/org-alpha/sample' is not eligible for submission"
    );
}

#[test]
fn live_gate_blocks_a_program_that_is_not_open_live() {
    let reason = live_blocker("paused", true, &[row(REPO)]);

    assert_eq!(reason, "live scope: program state is 'paused', not 'open'");
}

#[test]
fn live_gate_blocks_a_program_that_no_longer_pays_live() {
    let reason = live_blocker("open", false, &[row(REPO)]);

    assert_eq!(reason, "live scope: offers_bounties is false");
}

/// The reason of a live gate that could not verify HackerOne's scope.
fn unreadable(answer: Option<(u16, String)>) -> String {
    let live = Live::new("hackerone/org-alpha", saved_wildcard());
    if let Some((status, body)) = answer {
        live.answer(H1, status, &body);
    }
    let (code, payload) = live.gate(REPO);
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BY_HAND", "{}", payload);
    assert_eq!(payload["live"]["status"], "by_hand", "{}", payload);
    assert!(
        payload["live"]["check_by_hand"]
            .as_str()
            .unwrap()
            .contains("https://hackerone.com/org-alpha/policy_scopes"),
        "{}",
        payload
    );
    let record = live.t.read_json(&live.directory().join("program.json"));
    assert_eq!(record["gate"]["state"], "by_hand");
    let reasons = texts(&payload["reasons"]);
    assert_eq!(reasons.len(), 1, "{}", payload);
    reasons[0].clone()
}

#[test]
fn live_gate_does_not_pass_when_hackerone_cannot_be_reached() {
    let reason = unreadable(None);

    assert!(
        reason.starts_with("live scope not verified: cannot reach"),
        "{}",
        reason
    );
}

#[test]
fn live_gate_does_not_pass_on_a_rate_limit() {
    let reason = unreadable(Some((429, String::new())));

    assert!(reason.contains("HTTP 429"), "{}", reason);
}

#[test]
fn live_gate_does_not_pass_on_a_login_page() {
    let page = "<html><input type=\"password\"></html>".to_string();

    let reason = unreadable(Some((200, page)));

    assert!(reason.contains("invalid JSON"), "{}", reason);
}

#[test]
fn live_gate_does_not_pass_on_a_graphql_error() {
    let body = json!({"errors": [{"message": "not allowed"}]}).to_string();

    let reason = unreadable(Some((200, body)));

    assert!(reason.contains("not allowed"), "{}", reason);
}

#[test]
fn live_gate_does_not_pass_on_an_empty_scope() {
    let reason = unreadable(Some((200, team("open", true, &[]))));

    assert_eq!(reason, "live scope not verified: the live scope is empty");
}

#[test]
fn live_gate_stays_blocked_when_the_saved_record_blocks_and_live_is_unreadable() {
    let live = Live::new("hackerone/org-alpha", saved_wildcard());
    live.t
        .zb_ok(&["program", "set", "org-alpha", "offers_bounties=false"]);

    let (code, payload) = live.gate(REPO);

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BLOCKED");
    assert_eq!(texts(&payload["reasons"]).len(), 2, "{}", payload);
}

/// A team answer whose one row would pass, with `scopes` patched over it.
fn team_with_scopes(patch: impl FnOnce(&mut Value)) -> String {
    let mut answer: Value = serde_json::from_str(&team("open", true, &[row(REPO)])).unwrap();
    patch(&mut answer["data"]["team"]["structured_scopes"]);
    answer.to_string()
}

fn filler_rows(count: usize) -> Vec<Value> {
    (0..count)
        .map(|n| row(&format!("host{n}.example.com")))
        .collect()
}

#[test]
fn live_gate_does_not_pass_when_hackerone_has_more_pages() {
    let answer = team_with_scopes(|scopes| scopes["pageInfo"]["hasNextPage"] = json!(true));

    let reason = unreadable(Some((200, answer)));

    assert_eq!(
        reason,
        "live scope not verified: the live scope may be truncated: HackerOne has more pages"
    );
}

#[test]
fn live_gate_does_not_pass_when_the_row_cap_is_hit() {
    let mut rows = filler_rows(499);
    rows.push(row(REPO));

    let reason = unreadable(Some((200, team("open", true, &rows))));

    assert_eq!(
        reason,
        "live scope not verified: the live scope may be truncated: 500 rows, the most one request returns"
    );
}

#[test]
fn live_gate_passes_just_under_the_row_cap() {
    let mut rows = filler_rows(498);
    rows.push(row(REPO));
    let live = h1(saved_wildcard(), &rows);

    let (code, payload) = live.gate(REPO);

    assert_eq!(code, 0, "{}", payload);
}

#[test]
fn live_gate_does_not_pass_when_the_answer_does_not_say_it_is_complete() {
    let answer = team_with_scopes(|scopes| {
        scopes.as_object_mut().unwrap().remove("pageInfo");
    });

    let reason = unreadable(Some((200, answer)));

    assert!(reason.contains("may be truncated"), "{}", reason);
}

#[test]
fn live_gate_does_not_pass_when_a_live_row_cannot_be_read() {
    let answer = team_with_scopes(|scopes| {
        scopes["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"node": {}}))
    });

    let reason = unreadable(Some((200, answer)));

    assert_eq!(
        reason,
        "live scope not verified: the live scope may be truncated: 1 row(s) could not be read"
    );
}

fn brief(live: &Live, targets: Value) {
    live.answer(
        BUGCROWD_PAGE,
        200,
        r#"<div data-api-endpoints="{&quot;engagementBriefApi&quot;:{&quot;getBriefVersionDocument&quot;:&quot;/engagements/org-alpha/changelog/v1&quot;}}"></div>"#,
    );
    let body = json!({"data": {"scope": [{
        "name": "Core", "inScope": true, "targets": targets,
        "rewardRangeData": {"1": {"min": 500, "max": 1000}}
    }]}});
    live.answer(BUGCROWD_BRIEF, 200, &body.to_string());
}

#[test]
fn live_gate_reads_the_public_bugcrowd_brief() {
    let live = Live::new(
        "bugcrowd/org-alpha",
        json!([{"asset": "api.example.com", "bounty": true}]),
    );
    brief(&live, json!([{"uri": "api.example.com"}]));

    let (code, payload) = live.gate("api.example.com");

    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["live"]["source"], BUGCROWD_BRIEF);
}

#[test]
fn live_gate_asks_for_a_hand_check_when_the_brief_has_no_matching_target() {
    let live = Live::new(
        "bugcrowd/org-alpha",
        json!([{"asset": "api.example.com", "bounty": true}]),
    );
    brief(&live, json!([{"name": "Core services"}]));

    let (code, payload) = live.gate("api.example.com");

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BY_HAND", "{}", payload);
    assert!(
        texts(&payload["reasons"])[0].contains("group-level"),
        "{}",
        payload
    );
}

#[test]
fn live_gate_uses_the_bugcrowd_api_when_a_token_is_set() {
    let live = Live::new(
        "bugcrowd/org-alpha",
        json!([{"asset": "api.example.com", "bounty": true}]),
    );
    let base = "https://bugcrowd-api.invalid";
    let list = json!({"data": [{"id": "7", "code": "org-alpha"}]}).to_string();
    let scope = json!({"in_scope": [{"value": "api.example.com", "reward_range": {"p1_max_cents": 100000}}]}).to_string();
    live.answer(&format!("{base}/v1/engagements"), 200, &list);
    live.answer(&format!("{base}/v1/engagements/7/scope"), 200, &scope);
    live.answer(&format!("{base}/v1/engagements/7/brief"), 200, "{}");

    let (code, payload) = live.gate_env(
        "api.example.com",
        &[
            ("ZB_BUGCROWD_API_TOKEN", "test-token"),
            ("ZB_BUGCROWD_API_BASE", base),
        ],
    );

    assert_eq!(code, 0, "{}", payload);
    assert_eq!(
        payload["live"]["source"],
        format!("{base}/v1/engagements/7/scope")
    );
}

#[test]
fn live_gate_on_another_platform_is_by_hand_and_fetches_nothing() {
    let live = Live::new(
        "intigriti/org-alpha",
        json!([{"asset": "api.example.com", "bounty": true}]),
    );

    let (code, payload) = live.gate("api.example.com");

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BY_HAND");
    assert_eq!(
        texts(&payload["reasons"]),
        ["live scope not verified: zb cannot read live scope on intigriti"]
    );
    assert!(
        payload["live"]["check_by_hand"]
            .as_str()
            .unwrap()
            .contains("'api.example.com'"),
        "{}",
        payload
    );
    assert_eq!(live.calls(), "");
}

#[test]
fn gate_without_live_does_not_fetch_the_scope() {
    let live = h1(saved_wildcard(), &[row("github.com/org-alpha/*")]);

    live.zb(&["gate", "check", "org-alpha", "--asset", REPO], &[]);

    assert!(!live.calls().contains(H1), "{}", live.calls());
}

#[test]
fn live_gate_without_an_asset_is_refused_before_anything_is_recorded() {
    let live = h1(saved_wildcard(), &[row("github.com/org-alpha/*")]);

    let (code, _out, err) = live.zb(&["gate", "check", "org-alpha", "--live"], &[]);

    assert_eq!(code, 1);
    assert!(err.contains("--live needs an asset"), "{}", err);
    let record = live.t.read_json(&live.directory().join("program.json"));
    assert_eq!(record["gate"], json!({}));
}

#[test]
fn live_gate_text_output_shows_the_evidence() {
    let live = h1(saved_wildcard(), &[row("github.com/org-alpha/*")]);

    let (_, out, _) = live.zb(
        &["gate", "check", "org-alpha", "--asset", REPO, "--live"],
        &[],
    );

    assert!(
        out.contains("  live: https://hackerone.com/org-alpha at "),
        "{}",
        out
    );
    assert!(
        out.contains(
            "row 'github.com/org-alpha/*' (wildcard) bounty true, instruction: Core repositories"
        ),
        "{}",
        out
    );
}

/// A saved exact row that shadows the wildcard row, so an exclusion put on the
/// wildcard reaches the verdict through the live row alone.
fn shadowed_saved_rows(excluded: Value) -> Value {
    json!([
        {"asset": "github.com/org-alpha/*", "bounty": true, "excluded_assets": excluded},
        {"asset": REPO, "bounty": true}
    ])
}

#[test]
fn live_gate_keeps_and_applies_an_exclusion_added_during_the_scope_fetch() {
    let live = h1(
        shadowed_saved_rows(json!([])),
        &[row("github.com/org-alpha/*")],
    );
    let changed = shadowed_saved_rows(json!([REPO]));
    live.change_during(H1, &[&format!("scope={changed}")]);

    let (code, payload) = live.gate(REPO);

    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BLOCKED");
    let record = live.t.read_json(&live.directory().join("program.json"));
    assert_eq!(record["scope"], changed);
}

/// The result of a live gate whose program is ruled out during the request for
/// `url`, after checking the record still says so.
fn ruled_out_during(live: &Live, url: &str, asset: &str) -> (i32, Value) {
    live.change_during(url, &["state=ineligible", "--reason", "closed to us"]);
    let (code, payload) = live.gate(asset);
    let record = live.t.read_json(&live.directory().join("program.json"));
    assert_eq!(record["state"], "ineligible", "{}", payload);
    (code, payload["result"].clone())
}

#[test]
fn live_gate_applies_a_rule_out_made_during_the_hackerone_fetch() {
    let live = h1(saved_wildcard(), &[row("github.com/org-alpha/*")]);

    let answer = ruled_out_during(&live, H1, REPO);

    assert_eq!(answer, (3, json!("RULED_OUT")));
}

#[test]
fn live_gate_applies_a_rule_out_made_during_the_bugcrowd_fetch() {
    let live = Live::new(
        "bugcrowd/org-alpha",
        json!([{"asset": "api.example.com", "bounty": true}]),
    );
    brief(&live, json!([{"uri": "api.example.com"}]));

    let answer = ruled_out_during(&live, BUGCROWD_BRIEF, "api.example.com");

    assert_eq!(answer, (3, json!("RULED_OUT")));
}

#[test]
fn live_gate_applies_a_rule_out_made_during_the_github_lookup() {
    let live = h1(saved_wildcard(), &[row("github.com/org-alpha/*")]);
    let github = "http://127.0.0.1:9/repos/org-alpha/sample";
    live.answer(github, 200, r#"{"archived":false}"#);

    let answer = ruled_out_during(&live, github, REPO);

    assert_eq!(answer, (3, json!("RULED_OUT")));
}

const HOST: &str = "x.corp.example.com";

/// Live gates on `HOST` over the two live rows in both orders, with a saved
/// record that passes on its broad row.
fn live_in_both_orders(first: Value, second: Value) -> [(i32, Vec<String>); 2] {
    [[first.clone(), second.clone()], [second, first]].map(|rows| {
        let live = h1(json!([{"asset": "*.example.com", "bounty": true}]), &rows);
        let (code, payload) = live.gate(HOST);
        (code, texts(&payload["reasons"]))
    })
}

#[test]
fn live_gate_blocks_on_a_narrower_live_row_without_bounty() {
    let mut unpaid = row("*.corp.example.com");
    unpaid["eligible_for_bounty"] = json!(false);

    let answers = live_in_both_orders(row("*.example.com"), unpaid);

    let blocked = (
        2,
        vec![
            "live scope: scope row for asset 'x.corp.example.com' does not have bounty true"
                .to_string(),
        ],
    );
    assert_eq!(answers, [blocked.clone(), blocked]);
}

#[test]
fn live_gate_blocks_on_a_narrower_live_row_closed_to_submission() {
    let mut closed = row("*.corp.example.com");
    closed["eligible_for_submission"] = json!(false);

    let answers = live_in_both_orders(row("*.example.com"), closed);

    let blocked = (
        2,
        vec!["live scope: row '*.corp.example.com' is not eligible for submission".to_string()],
    );
    assert_eq!(answers, [blocked.clone(), blocked]);
}

#[test]
fn live_gate_passes_on_a_narrower_live_row_under_a_closed_broad_row() {
    let mut closed = row("*.example.com");
    closed["eligible_for_submission"] = json!(false);
    closed["eligible_for_bounty"] = json!(false);

    let answers = live_in_both_orders(closed, row("*.corp.example.com"));

    assert_eq!(answers, [(0, vec![]), (0, vec![])]);
}

#[test]
fn live_gate_blocks_a_host_the_saved_catch_all_excludes() {
    let wildcard = json!({"asset": "*.example.com", "bounty": true});
    let catch_all = json!({"asset": "*", "bounty": true, "excluded_assets": [HOST]});

    let answers = [json!([wildcard, catch_all]), json!([catch_all, wildcard])].map(|saved| {
        let live = h1(saved, &[row("*.example.com")]);
        let (code, payload) = live.gate(HOST);
        (code, payload["result"].clone())
    });

    let blocked = (2, json!("BLOCKED"));
    assert_eq!(answers, [blocked.clone(), blocked]);
}
