mod common;
use common::*;
use serde_json::{json, Value};
use std::path::PathBuf;

const V31_CRITICAL: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";
const V31_MEDIUM: &str = "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:U/C:L/I:L/A:N";

fn program(t: &T, scope: Value, payout: Value) {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "offers_bounties=true",
        "paid_90d=12000",
        &format!("scope={}", scope),
        &format!("payout={}", payout),
    ]);
}

fn finding(t: &T, slug: &str, asset: &str) {
    t.zb_ok(&[
        "finding",
        "new",
        &format!("hackerone/acme/{}", slug),
        "--title",
        slug,
        "--asset",
        asset,
    ]);
}

fn set_vector(t: &T, slug: &str, vector: &str) {
    t.zb_ok(&[
        "finding",
        "set",
        slug,
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", vector),
    ]);
}

fn price(t: &T, slug: &str) -> Value {
    serde_json::from_str(&t.zb_ok(&["finding", "price", slug, "--json"])).expect("price JSON")
}

fn warnings(price: &Value) -> Vec<String> {
    price["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .map(|w| w.as_str().unwrap_or("").to_string())
        .collect()
}

fn has_warning(price: &Value, needle: &str) -> bool {
    warnings(price).iter().any(|w| w.contains(needle))
}

fn core_table(medium: Value) -> Value {
    json!({"rows": [{"name": "Core", "use_range": false, "low": 50, "medium": medium, "high": 2000, "critical": 5000}]})
}

#[test]
fn precedence_is_exact_then_wildcard_then_org() {
    let t = T::new();
    program(
        &t,
        json!([
            {"asset": "*", "bounty": true, "submission": true, "payout_row": "Org"},
            {"asset": "*.acme.com", "bounty": true, "submission": true, "payout_row": "Wild"},
            {"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Exact"}
        ]),
        core_table(json!(500)),
    );
    finding(&t, "exact", "api.acme.com");
    finding(&t, "wild", "web.acme.com");
    finding(&t, "org", "elsewhere.example.org");

    let exact = price(&t, "exact");
    assert_eq!(exact["asset_match"], json!("exact"));
    assert_eq!(exact["tier"], json!("Exact"));

    let wild = price(&t, "wild");
    assert_eq!(wild["asset_match"], json!("wildcard"));
    assert_eq!(wild["tier"], json!("Wild"));

    let org = price(&t, "org");
    assert_eq!(org["asset_match"], json!("org"));
    assert_eq!(org["tier"], json!("Org"));
}

#[test]
fn wildcard_is_anchored_and_never_fuzzy() {
    let t = T::new();
    program(
        &t,
        json!([
            {"asset": "*.acme.com", "bounty": true, "submission": true, "payout_row": "Wild"},
            {"asset": "*", "bounty": true, "submission": true, "payout_row": "Org"}
        ]),
        core_table(json!(500)),
    );
    finding(&t, "apex", "acme.com");
    finding(&t, "suffix", "acme.com.evil.org");
    finding(&t, "deep", "deep.sub.acme.com");

    assert_eq!(price(&t, "apex")["asset_match"], json!("org"));
    assert_eq!(price(&t, "suffix")["asset_match"], json!("org"));
    assert_eq!(price(&t, "deep")["asset_match"], json!("wildcard"));
}

#[test]
fn bounty_or_submission_false_is_not_eligible() {
    let t = T::new();
    program(
        &t,
        json!([
            {"asset": "no-bounty.acme.com", "bounty": false, "submission": true, "payout_row": "Core"},
            {"asset": "no-submit.acme.com", "bounty": true, "submission": false, "payout_row": "Core"}
        ]),
        core_table(json!(500)),
    );
    finding(&t, "nb", "no-bounty.acme.com");
    set_vector(&t, "nb", V31_CRITICAL);
    finding(&t, "ns", "no-submit.acme.com");
    set_vector(&t, "ns", V31_CRITICAL);

    for slug in ["nb", "ns"] {
        let p = price(&t, slug);
        assert_eq!(p["in_scope"], json!(true));
        assert_eq!(p["bounty_eligible"], json!(false));
        assert_eq!(p["status"], json!("not-eligible"));
        assert_eq!(p["band"]["low"], json!(0));
        assert_eq!(p["band"]["high"], json!(0));
        assert!(has_warning(&p, "not eligible"), "{:?}", warnings(&p));
    }
}

#[test]
fn null_bounty_and_submission_are_eligible_with_a_warning() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": null, "submission": null, "payout_row": "Core"}]),
        core_table(json!(500)),
    );
    finding(&t, "null-row", "api.acme.com");
    set_vector(&t, "null-row", V31_MEDIUM);

    let p = price(&t, "null-row");
    assert_eq!(p["bounty_eligible"], json!(true));
    assert_eq!(p["status"], json!("resolved"));
    assert!(has_warning(&p, "does not state bounty/submission"));
}

#[test]
fn max_severity_caps_the_effective_severity_and_band() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core", "max_severity": "medium"}]),
        core_table(json!(500)),
    );
    finding(&t, "capped", "api.acme.com");
    set_vector(&t, "capped", V31_CRITICAL);

    let p = price(&t, "capped");
    assert_eq!(p["severity"]["level"], json!("critical"));
    assert_eq!(p["cap"], json!("medium"));
    assert_eq!(p["effective_severity"], json!("medium"));
    assert_eq!(p["band"]["low"], json!(500));
    assert_eq!(p["band"]["high"], json!(500));
    assert_eq!(p["status"], json!("resolved"));
    assert!(has_warning(&p, "severity capped from critical to medium"));
}

#[test]
fn payout_table_resolves_a_number_and_a_range() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core"}]),
        json!({"rows": [{"name": "Core", "use_range": true, "low": [10, 20], "medium": [100, 500], "high": 2000, "critical": 5000}]}),
    );
    finding(&t, "single", "api.acme.com");
    set_vector(&t, "single", V31_CRITICAL);
    finding(&t, "range", "api.acme.com");
    set_vector(&t, "range", V31_MEDIUM);

    let single = price(&t, "single");
    assert_eq!(single["band"]["low"], json!(5000));
    assert_eq!(single["band"]["high"], json!(5000));
    assert_eq!(single["source"], json!("program-table"));
    assert_eq!(single["confidence"], json!("high"));

    let range = price(&t, "range");
    assert_eq!(range["band"]["low"], json!(100));
    assert_eq!(range["band"]["high"], json!(500));
    assert_eq!(range["band"]["currency"], json!("USD"));
}

#[test]
fn missing_table_is_unresolved_with_cap_and_signals() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core", "max_severity": "high"}]),
        json!({"rows": []}),
    );
    finding(&t, "no-table", "api.acme.com");
    set_vector(&t, "no-table", V31_CRITICAL);

    let p = price(&t, "no-table");
    assert_eq!(p["status"], json!("unresolved"));
    assert_eq!(p["cap"], json!("high"));
    assert_eq!(p["effective_severity"], json!("high"));
    assert_eq!(p["tier"], json!("Core"));
    assert_eq!(p["band"]["low"], Value::Null);
    assert_eq!(p["band"]["high"], Value::Null);
    assert_eq!(p["signals"]["offers_bounties"], json!(true));
    assert_eq!(p["signals"]["paid_90d"], json!(12000));
    assert!(has_warning(&p, "not in the program payout table"));
}

#[test]
fn missing_tier_or_band_is_unresolved_with_a_reason() {
    let t = T::new();
    program(
        &t,
        json!([
            {"asset": "no-tier.acme.com", "bounty": true, "submission": true},
            {"asset": "bad-tier.acme.com", "bounty": true, "submission": true, "payout_row": "Nope"},
            {"asset": "no-band.acme.com", "bounty": true, "submission": true, "payout_row": "Core"}
        ]),
        json!({"rows": [{"name": "Core", "low": 50}]}),
    );
    for (slug, asset) in [
        ("no-tier", "no-tier.acme.com"),
        ("bad-tier", "bad-tier.acme.com"),
        ("no-band", "no-band.acme.com"),
    ] {
        finding(&t, slug, asset);
        set_vector(&t, slug, V31_MEDIUM);
    }

    let no_tier = price(&t, "no-tier");
    assert_eq!(no_tier["tier"], Value::Null);
    assert_eq!(no_tier["status"], json!("unresolved"));
    assert!(has_warning(&no_tier, "payout row is missing"));

    let bad_tier = price(&t, "bad-tier");
    assert_eq!(bad_tier["tier"], json!("Nope"));
    assert!(has_warning(&bad_tier, "not in the program payout table"));

    let no_band = price(&t, "no-band");
    assert_eq!(no_band["effective_severity"], json!("medium"));
    assert!(has_warning(&no_band, "has no 'medium' band"));
}

#[test]
fn unknown_severity_is_unresolved_never_a_guess() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core"}]),
        core_table(json!(500)),
    );
    finding(&t, "plain", "api.acme.com");

    let p = price(&t, "plain");
    assert_eq!(p["severity"]["level"], json!("unknown"));
    assert_eq!(p["effective_severity"], Value::Null);
    assert_eq!(p["status"], json!("unresolved"));
    assert_eq!(p["band"]["low"], Value::Null);
    assert!(has_warning(&p, "severity is unknown"));
}

#[test]
fn no_scope_row_is_out_of_scope_with_no_price() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core"}]),
        core_table(json!(500)),
    );
    finding(&t, "miss", "nowhere.example.org");

    let p = price(&t, "miss");
    assert_eq!(p["asset_match"], json!("none"));
    assert_eq!(p["in_scope"], json!(false));
    assert_eq!(p["bounty_eligible"], json!(false));
    assert_eq!(p["status"], json!("not-eligible"));
    assert_eq!(p["source"], json!("out-of-scope"));
    assert_eq!(p["band"]["low"], json!(0));
    assert!(has_warning(&p, "no scope row matches"));
}

#[test]
fn missing_program_record_is_reported() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    finding(&t, "orphan", "api.acme.com");
    std::fs::remove_file(t.root.join("programs/hackerone/acme/program.json")).unwrap();

    let p = price(&t, "orphan");
    assert_eq!(p["in_scope"], json!(false));
    assert_eq!(p["source"], json!("no-program"));
    assert_eq!(p["signals"]["offers_bounties"], Value::Null);
    assert!(has_warning(&p, "no program record"));
}

#[test]
fn list_with_price_and_price_use_the_same_resolver() {
    let t = T::new();
    program(
        &t,
        json!([
            {"asset": "*.acme.com", "bounty": true, "submission": true, "payout_row": "Core", "max_severity": "medium"},
            {"asset": "*", "bounty": false, "submission": true, "payout_row": "Org"}
        ]),
        core_table(json!(500)),
    );
    finding(&t, "wild", "web.acme.com");
    set_vector(&t, "wild", V31_CRITICAL);
    finding(&t, "org", "other.example.org");
    finding(&t, "none", "api.acme.com");

    let records: Vec<Value> =
        serde_json::from_str(&t.zb_ok(&["finding", "list", "--json", "--with-price"]))
            .expect("list JSON");
    assert_eq!(records.len(), 3);
    for record in &records {
        let slug = record["id"].as_str().unwrap();
        assert_eq!(
            record["price"],
            price(&t, slug),
            "list --with-price and finding price disagree for {}",
            slug
        );
    }
    let wild = records.iter().find(|r| r["id"] == json!("wild")).unwrap();
    assert_eq!(wild["price"]["band"]["low"], json!(500));
    assert_eq!(wild["price"]["confidence"], json!("medium"));
    let api = records.iter().find(|r| r["id"] == json!("none")).unwrap();
    assert_eq!(api["price"]["asset_match"], json!("wildcard"));
}

#[test]
fn price_json_for_several_refs_carries_each_ref() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core"}]),
        core_table(json!(500)),
    );
    finding(&t, "a", "api.acme.com");
    set_vector(&t, "a", V31_MEDIUM);
    finding(&t, "b", "api.acme.com");

    let out: Value = serde_json::from_str(&t.zb_ok(&["finding", "price", "a", "b", "--json"]))
        .expect("array JSON");
    let items = out.as_array().expect("array");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["ref"], json!("a"));
    assert_eq!(items[0]["band"]["low"], json!(500));
    assert_eq!(items[1]["ref"], json!("b"));
    assert_eq!(items[1]["status"], json!("unresolved"));

    let schema: Value =
        serde_json::from_str(&t.zb_ok(&["schema", "price-resolution"])).expect("schema JSON");
    for item in items {
        validate_json_schema(&schema, item, "price")
            .unwrap_or_else(|e| panic!("multi-ref price item does not validate: {}", e));
    }

    let text = t.zb_ok(&["finding", "price", "a", "b"]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("a\t500"), "{}", text);
    assert!(lines[1].starts_with("b\tunresolved"), "{}", text);
}

#[test]
fn submission_records_a_price_snapshot() {
    let t = T::new();
    program(
        &t,
        json!([{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core", "max_severity": "high"}]),
        core_table(json!(500)),
    );
    finding(&t, "snap", "api.acme.com");
    set_vector(&t, "snap", V31_CRITICAL);
    let path = t.root.join("findings/hackerone/acme/snap/finding.json");
    assert!(t.read_json(&path).get("price_resolution").is_none());

    t.zb_ok(&["finding", "set", "snap", "submitted=2026-12-13"]);
    let record = t.read_json(&path);
    let snapshot = record["price_resolution"].clone();
    assert_eq!(snapshot["status"], json!("resolved"));
    assert_eq!(snapshot["effective_severity"], json!("high"));
    assert_eq!(snapshot["band"]["low"], json!(2000));
    assert!(snapshot["resolved_at"].is_string(), "{}", snapshot);

    t.zb_ok(&["finding", "set", "snap", "cwe=CWE-79"]);
    assert_eq!(t.read_json(&path)["price_resolution"], snapshot);
}

#[test]
fn gate_check_shares_the_scope_precedence() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "offers_bounties=true",
        "scope=[{\"asset\":\"*.acme.com\",\"bounty\":true},{\"asset\":\"api.acme.com\",\"bounty\":true},{\"asset\":\"*\",\"bounty\":false}]",
    ]);
    let reasons = |asset: &str| -> Vec<String> {
        let (_, out, _) = t.run(&["gate", "check", "acme", "--asset", asset, "--json"]);
        let payload: Value = serde_json::from_str(&out).expect("gate JSON");
        payload["reasons"]
            .as_array()
            .expect("reasons")
            .iter()
            .map(|r| r.as_str().unwrap_or("").to_string())
            .collect()
    };

    // Exact, wildcard and the org row, all case-insensitive.
    for asset in ["api.acme.com", "web.acme.com", "API.ACME.COM"] {
        let reasons = reasons(asset);
        assert!(
            !reasons.iter().any(|r| r.contains("no scope row")),
            "{}: {:?}",
            asset,
            reasons
        );
    }
    let org = reasons("elsewhere.example.org");
    assert!(
        org.iter().any(|r| r.contains("does not have bounty true")),
        "{:?}",
        org
    );
}

fn clean_form() -> String {
    "---\nplatform: hackerone\ntarget: api.acme.com\nasset: api.acme.com\nweakness: Information Disclosure\ncwe: CWE-200 (Exposure of Sensitive Information)\nseverity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)\ntitle: Acme API leaks session tokens to unauthenticated callers\n---\n\n## Summary\n\nAn unauthenticated attacker can read session tokens from the public Acme token endpoint. The token service serializes the session for every caller, so anyone who reaches the endpoint receives a valid token.\n\nAffected version: acme-api 1.2.3\n\n## Description\n\nThe token handler builds the response from the session record without checking that the caller owns that session. The payload is carried in a `List<Entry>` field. Input reaches the serializer, and the missing ownership check is the defect.\n\n## Steps to reproduce\n\n1. Request the token endpoint without credentials.\n\n```bash\ncurl -s https://api.acme.com/token\n# expected: 401 with no token in the body\n# actual: 200 with a session token in the body\n```\n\n2. Negative control: the same request for a public identifier that has no session.\n\n```bash\ncurl -s https://api.acme.com/public\n# expected: 401 with no token in the body\n# actual: 401 with no token in the body\n```\n\n## Suggested fix\n\nReject unauthenticated requests in the token handler before serializing the session.\n\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n".to_string()
}

#[test]
fn check_finding_accepts_a_wildcard_scope_row() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"*.acme.com\",\"bounty\":true,\"max_severity\":\"critical\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/form",
        "--title",
        "Acme API leaks session tokens",
        "--asset",
        "api.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "form",
        "severity_type=cvss-3.1",
        &format!(
            "cvss_vector={}",
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H"
        ),
    ]);
    let dir: PathBuf = t.root.join("findings/hackerone/acme/form");
    t.write_text(&dir.join("FORM.md"), &clean_form());
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");

    let (code, out, err) = t.run(&["check", "finding", "form"]);
    assert_eq!(code, 0, "out={} err={}", out, err);
    assert!(!out.contains("no scope row"), "{}", out);
}
