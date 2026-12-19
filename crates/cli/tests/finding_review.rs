mod common;
use common::*;
use serde_json::{json, Value};

const V31_CRITICAL: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";
const V31_MEDIUM: &str = "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:U/C:L/I:L/A:N";
const V31_LOW: &str = "CVSS:3.1/AV:N/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N";

fn new_finding(t: &T, slug: &str, title: &str, state: &str, extra: &[&str]) {
    let reference = format!("hackerone/acme/{}", slug);
    let mut args = vec![
        "finding".to_string(),
        "new".to_string(),
        reference,
        "--title".to_string(),
        title.to_string(),
        "--state".to_string(),
        state.to_string(),
    ];
    for item in extra {
        args.push(item.to_string());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    t.zb_ok(&refs);
}

fn set(t: &T, slug: &str, assignments: &[&str]) {
    let mut args = vec!["finding", "set", slug];
    args.extend_from_slice(assignments);
    t.zb_ok(&args);
}

fn set_cvss(t: &T, slug: &str, vector: &str) {
    set(
        t,
        slug,
        &[
            "severity.type=cvss",
            "severity.version=\"3.1\"",
            &format!("severity.vector={}", vector),
        ],
    );
}

fn review_json(t: &T, flags: &[&str]) -> Value {
    let mut args = vec!["finding", "review", "--json"];
    args.extend_from_slice(flags);
    serde_json::from_str(&t.zb_ok(&args)).expect("finding review JSON")
}

fn refs(payload: &Value) -> Vec<String> {
    payload["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item["ref"].as_str().expect("ref").to_string())
        .collect()
}

#[test]
fn finding_review_excludes_non_candidates_and_filters_query_without_cwe_or_asset() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(
        &t,
        "ready-ok",
        "Ready API bug",
        "reportable",
        &["--asset", "api.acme.com"],
    );
    set_cvss(&t, "ready-ok", V31_CRITICAL);
    set(&t, "ready-ok", &["cwe=CWE-79"]);
    new_finding(
        &t,
        "extra-ready",
        "Other web thing",
        "poc_verified",
        &["--asset", "web.acme.com"],
    );
    set_cvss(&t, "extra-ready", V31_MEDIUM);
    set(&t, "extra-ready", &["cwe=CWE-89"]);

    new_finding(&t, "submitted-state", "Submitted state", "submitted", &[]);
    new_finding(&t, "duplicate-state", "Duplicate state", "duplicate", &[]);
    new_finding(&t, "draft-state", "Draft state", "draft", &[]);
    new_finding(&t, "report-id", "Has report id", "reportable", &[]);
    set(&t, "report-id", &["report_id=R-1"]);
    new_finding(&t, "submitted-date", "Has submitted date", "verified", &[]);
    set(&t, "submitted-date", &["submitted=2026-01-01"]);
    new_finding(&t, "closed-date", "Has closed date", "verified", &[]);
    set(&t, "closed-date", &["closed=2026-01-02"]);
    new_finding(&t, "duplicate-of", "Has duplicate_of", "verified", &[]);
    set(&t, "duplicate-of", &["duplicate_of=other"]);
    new_finding(&t, "legacy-block", "Has legacy block", "verified", &[]);
    set(
        &t,
        "legacy-block",
        &["legacy={\"path\":\"old/x\",\"date_source\":\"mtime\"}"],
    );
    new_finding(&t, "flagged", "Has duplicate flag", "verified", &[]);
    set(&t, "flagged", &["flags=[\"duplicate-likely\"]"]);

    let payload = review_json(&t, &["--limit", "20"]);
    let top_keys: Vec<&str> = payload
        .as_object()
        .expect("payload object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(top_keys, vec!["query", "total", "shown", "items"]);
    assert_eq!(payload["query"], json!(""));
    assert_eq!(payload["total"], json!(2), "{}", payload);
    assert_eq!(payload["shown"], json!(2));
    assert_eq!(refs(&payload), vec!["ready-ok", "extra-ready"]);

    let items = payload["items"].as_array().expect("items");
    for item in items {
        let mut keys: Vec<&str> = item
            .as_object()
            .expect("item object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "priceCurrency",
                "priceHigh",
                "priceLow",
                "priceTier",
                "program",
                "ref",
                "severityLabel",
                "severityScore",
                "state",
                "title",
            ],
            "unexpected item keys: {}",
            item
        );
        assert!(item.get("cwe").is_none(), "{}", item);
        assert!(item.get("asset").is_none(), "{}", item);
    }
    let body = payload.to_string();
    assert!(!body.contains("CWE-79"), "{}", body);
    assert!(!body.contains("CWE-89"), "{}", body);
    assert_eq!(items[0]["ref"], json!("ready-ok"));
    assert_eq!(items[0]["title"], json!("Ready API bug"));
    assert_eq!(items[0]["program"], json!("hackerone/acme"));
    assert_eq!(items[0]["state"], json!("reportable"));
    assert_eq!(items[0]["severityLabel"], json!("critical"));
    assert_eq!(items[0]["severityScore"], json!(9.8));
    let price_keys = ["priceCurrency", "priceLow", "priceHigh", "priceTier"];
    for key in price_keys {
        assert!(items[0].get(key).is_some(), "{} missing", key);
    }

    assert_eq!(refs(&review_json(&t, &["--query", "ready api"])), vec!["ready-ok"]);
    assert_eq!(refs(&review_json(&t, &["--query", "critical"])), vec!["ready-ok"]);
    assert_eq!(
        refs(&review_json(&t, &["--query", "poc_verified"])),
        vec!["extra-ready"]
    );
    assert_eq!(
        refs(&review_json(&t, &["--query", "hackerone/acme"])),
        vec!["ready-ok", "extra-ready"]
    );
    assert!(
        refs(&review_json(&t, &["--query", "CWE-79"])).is_empty(),
        "query must not match cwe"
    );
    assert!(
        refs(&review_json(&t, &["--query", "api.acme.com"])).is_empty(),
        "query must not match asset"
    );
    let empty = review_json(&t, &["--query", "no-such-token"]);
    assert_eq!(empty["total"], json!(0));
    assert_eq!(empty["shown"], json!(0));
    assert!(empty["items"].as_array().expect("items").is_empty());
}

#[test]
fn finding_review_ranks_severity_then_price_then_ref_and_has_text_summary() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "payout.rows=[{\"name\":\"Core\",\"use_range\":false,\"low\":100,\"medium\":500,\"high\":2000,\"critical\":5000},{\"name\":\"LowTier\",\"use_range\":false,\"low\":10,\"medium\":50,\"high\":200,\"critical\":500}]",
        "payout.source=https://hackerone.com/acme",
        "payout.fetched_at=2026-12-01T00:00:00Z",
        "scope=[{\"asset\":\"a.acme.com\",\"bounty\":true,\"submission\":true,\"payout_row\":\"Core\"},{\"asset\":\"b.acme.com\",\"bounty\":true,\"submission\":true,\"payout_row\":\"LowTier\"}]",
    ]);
    for (slug, title, state, asset) in [
        ("aa", "Tie A", "reportable", "a.acme.com"),
        ("zz", "Tie Z", "verified", "a.acme.com"),
        ("price", "Lower price", "reportable", "b.acme.com"),
        ("sev", "Lower severity", "reportable", "a.acme.com"),
        ("low", "Low finding", "poc_verified", "b.acme.com"),
    ] {
        new_finding(&t, slug, title, state, &["--asset", asset]);
    }
    set_cvss(&t, "aa", V31_CRITICAL);
    set_cvss(&t, "zz", V31_CRITICAL);
    set_cvss(&t, "price", V31_CRITICAL);
    set_cvss(&t, "sev", V31_MEDIUM);
    set_cvss(&t, "low", V31_LOW);

    let payload = review_json(&t, &[]);
    assert_eq!(payload["total"], json!(5));
    assert_eq!(payload["shown"], json!(5));
    assert_eq!(refs(&payload), vec!["aa", "zz", "price", "sev", "low"]);
    let items = payload["items"].as_array().expect("items");
    assert_eq!(items[0]["severityScore"], json!(9.8));
    assert_eq!(items[0]["severityLabel"], json!("critical"));
    assert_eq!(items[0]["priceCurrency"], json!("USD"));
    assert_eq!(items[0]["priceLow"], json!(5000));
    assert_eq!(items[0]["priceHigh"], json!(5000));
    assert_eq!(items[0]["priceTier"], json!("Core"));
    assert_eq!(items[2]["priceHigh"], json!(500));

    let text = t.zb_ok(&["finding", "review", "--query", "critical"]);
    assert!(text.contains("showing 3 of 3."), "{}", text);
    assert!(text.contains("[aa] Tie A"), "{}", text);
    assert!(text.contains("payout USD 5000 (Core)"), "{}", text);
    assert!(!text.contains("[sev]"), "{}", text);

    let limited = t.zb_ok(&["finding", "review", "--limit", "2"]);
    assert!(limited.contains("showing 2 of 5."), "{}", limited);
    assert!(limited.contains("[aa]"), "{}", limited);
    assert!(limited.contains("[zz]"), "{}", limited);
    assert!(!limited.contains("[price]"), "{}", limited);

    let clamps_low = review_json(&t, &["--limit", "0"]);
    assert_eq!(clamps_low["shown"], json!(1));
    assert_eq!(refs(&clamps_low), vec!["aa"]);
    let clamps_negative = review_json(&t, &["--limit", "-4"]);
    assert_eq!(clamps_negative["shown"], json!(1));
}

#[test]
fn finding_review_default_limit_and_upper_clamp() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for index in 0..22 {
        let slug = format!("f{:02}", index);
        new_finding(&t, &slug, &format!("Finding {}", index), "reportable", &[]);
    }
    let default = review_json(&t, &[]);
    assert_eq!(default["total"], json!(22));
    assert_eq!(default["shown"], json!(6));
    let default_refs = refs(&default);
    assert_eq!(default_refs.len(), 6);
    assert_eq!(default_refs[0], "f00");
    assert_eq!(default_refs[5], "f05");

    let small = review_json(&t, &["--limit", "2"]);
    assert_eq!(small["total"], json!(22));
    assert_eq!(small["shown"], json!(2));
    assert_eq!(refs(&small), vec!["f00", "f01"]);

    let large = review_json(&t, &["--limit", "100"]);
    assert_eq!(large["total"], json!(22));
    assert_eq!(large["shown"], json!(20));
    let large_refs = refs(&large);
    assert_eq!(large_refs.len(), 20);
    assert_eq!(large_refs[19], "f19");
}