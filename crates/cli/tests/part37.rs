//! Overlapping wildcard scope rows: the narrowest decides on every surface.

mod common;
use common::*;
use serde_json::json;
use serde_json::Value;

const HOST: &str = "x.corp.example.com";

fn broad(bounty: bool) -> Value {
    json!({"asset": "*.example.com", "bounty": bounty})
}

fn narrow(bounty: bool) -> Value {
    json!({"asset": "*.corp.example.com", "bounty": bounty})
}

/// A program that passes every gate check but the scope one.
fn ready_program(scope: Value) -> T {
    let t = T::new();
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
    t
}

fn gate(scope: Value) -> i32 {
    let t = ready_program(scope);
    t.run(&["gate", "check", "org-alpha", "--asset", HOST]).0
}

#[test]
fn gate_blocks_a_host_under_a_narrower_row_without_bounty() {
    let codes = [
        json!([broad(true), narrow(false)]),
        json!([narrow(false), broad(true)]),
    ]
    .map(gate);

    assert_eq!(codes, [2, 2]);
}

#[test]
fn gate_passes_a_host_under_a_narrower_paying_row() {
    let codes = [
        json!([broad(false), narrow(true)]),
        json!([narrow(true), broad(false)]),
    ]
    .map(gate);

    assert_eq!(codes, [0, 0]);
}

#[test]
fn finding_price_does_not_price_what_the_narrower_row_refuses() {
    let t = ready_program(json!([broad(true), narrow(false)]));
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/leak",
        "--title",
        "Leak",
        "--asset",
        HOST,
    ]);

    let price: Value =
        serde_json::from_str(&t.zb_ok(&["finding", "price", "leak", "--json"])).unwrap();

    assert_eq!(price["status"], "not-eligible", "{}", price);
}

fn repo_check(scope: Value) -> i32 {
    let t = ready_program(scope);
    t.run(&[
        "program",
        "repo-check",
        "org-alpha/lab-one",
        "--program",
        "hackerone/org-alpha",
        "--offline",
    ])
    .0
}

#[test]
fn repo_check_follows_the_narrower_row_in_either_order() {
    let open = json!({"asset": "github.com/org-alpha/*", "bounty": true});
    let closed =
        json!({"asset": "github.com/org-alpha/lab-*", "bounty": true, "submission": false});
    let unpaid = json!({"asset": "github.com/org-alpha/*", "bounty": false});
    let paying = json!({"asset": "github.com/org-alpha/lab-*", "bounty": true});

    let codes = [
        json!([open, closed]),
        json!([closed, open]),
        json!([unpaid, paying]),
        json!([paying, unpaid]),
    ]
    .map(repo_check);

    assert_eq!(codes, [1, 1, 0, 0]);
}

#[test]
fn finding_new_refuses_a_host_a_narrower_row_rules_out_of_the_hunt_asset() {
    let t = ready_program(json!([broad(true), narrow(false)]));
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "*.example.com",
    ]);

    let (code, _, err) = t.run(&[
        "finding",
        "new",
        "hackerone/org-alpha/leak",
        "--title",
        "Leak",
        "--hunt",
        "lane1",
        "--asset",
        HOST,
    ]);

    assert_ne!(code, 0);
    assert!(err.contains("conflicts with hunt asset"), "{}", err);
}

/// A wildcard row and a catch-all row that excludes `HOST`, in both orders.
fn excluded_by_the_catch_all() -> [Value; 2] {
    let catch_all = json!({"asset": "*", "bounty": true, "excluded_assets": [HOST]});
    [
        json!([broad(true), catch_all.clone()]),
        json!([catch_all, broad(true)]),
    ]
}

#[test]
fn gate_blocks_a_host_the_catch_all_excludes() {
    let codes = excluded_by_the_catch_all().map(gate);

    assert_eq!(codes, [2, 2]);
}

#[test]
fn finding_price_does_not_price_an_excluded_host() {
    let prices = excluded_by_the_catch_all().map(|scope| {
        let t = ready_program(scope);
        t.zb_ok(&[
            "finding",
            "new",
            "hackerone/org-alpha/leak",
            "--title",
            "Leak",
            "--asset",
            HOST,
        ]);
        serde_json::from_str::<Value>(&t.zb_ok(&["finding", "price", "leak", "--json"])).unwrap()
    });

    for price in prices {
        assert_eq!(price["status"], "not-eligible", "{}", price);
        assert!(
            price["warnings"].to_string().contains("excluded_assets"),
            "{}",
            price
        );
    }
}

#[test]
fn check_finding_warns_about_an_excluded_asset() {
    let [scope, _] = excluded_by_the_catch_all();
    let t = ready_program(scope);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/leak",
        "--title",
        "Leak",
        "--asset",
        HOST,
    ]);

    let form = t
        .root
        .join("findings/hackerone/org-alpha/leak")
        .join("FORM.md");
    t.write_text(&form, "---\ntarget: x.corp.example.com\n---\n");

    let (_, out, err) = t.run(&["check", "finding", "leak"]);

    assert!(
        out.lines()
            .any(|l| l.starts_with("B9 ") && l.contains("excluded_assets")),
        "{} {}",
        out,
        err
    );
}

#[test]
fn gate_blocks_a_row_closed_to_submission_without_live() {
    let code = gate(json!([{"asset": HOST, "bounty": true, "submission": false}]));

    assert_eq!(code, 2);
}

#[test]
fn gate_without_an_asset_does_not_count_a_row_closed_to_submission() {
    let t = ready_program(json!([{"asset": HOST, "bounty": true, "submission": false}]));

    let (code, out, err) = t.run(&["gate", "check", "org-alpha", "--json"]);

    let payload: Value = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(
        payload["reasons"],
        json!(["no scope row with bounty true that takes submissions"])
    );
}

#[test]
fn repo_check_reads_a_www_repository_argument() {
    let t = ready_program(json!([{"asset": "github.com/org-alpha/*", "bounty": true}]));

    let (code, out, err) = t.run(&[
        "program",
        "repo-check",
        "www.github.com:443/org-alpha/sample",
        "--program",
        "hackerone/org-alpha",
        "--offline",
    ]);

    assert_eq!(code, 0, "{} {}", out, err);
    assert!(out.starts_with("github.com/org-alpha/sample\n"), "{}", out);
}
