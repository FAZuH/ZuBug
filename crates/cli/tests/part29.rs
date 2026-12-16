mod common;
use common::*;
use serde_json::{json, Value};
use std::path::Path;

const V31_CRITICAL: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";
const V31_MEDIUM: &str = "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:U/C:L/I:L/A:N";
const V31_LOW: &str = "CVSS:3.1/AV:N/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N";

fn new_finding(t: &T, program: &str, slug: &str, title: &str) {
    t.zb_ok(&[
        "finding",
        "new",
        &format!("{}/{}", program, slug),
        "--title",
        title,
    ]);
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

fn list_json(t: &T, flags: &[&str]) -> Vec<Value> {
    let mut args = vec!["finding", "list", "--json"];
    args.extend_from_slice(flags);
    serde_json::from_str(&t.zb_ok(&args)).expect("list JSON")
}

fn ids(records: &[Value]) -> Vec<String> {
    records
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn list_severity_filters_on_the_derived_level() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(&t, "hackerone/acme", "crit", "Critical");
    new_finding(&t, "hackerone/acme", "low", "Low");
    new_finding(&t, "hackerone/acme", "plain", "Plain");
    set_cvss(&t, "crit", V31_CRITICAL);
    set_cvss(&t, "low", V31_LOW);

    assert_eq!(ids(&list_json(&t, &["--severity", "critical"])), ["crit"]);
    assert_eq!(ids(&list_json(&t, &["--severity", "low"])), ["low"]);
    assert_eq!(ids(&list_json(&t, &["--severity", "unknown"])), ["plain"]);
    assert!(list_json(&t, &["--severity", "high"]).is_empty());
}

#[test]
fn list_severity_rejects_a_level_outside_the_enum() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["finding", "list", "--severity", "urgent"]);
    assert_ne!(code, 0);
    assert!(err.contains("--severity"), "{}", err);
    assert!(
        err.contains("critical"),
        "allowed values are named: {}",
        err
    );
}

#[test]
fn list_asset_filter_is_a_case_insensitive_substring() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/api",
        "--title",
        "API",
        "--asset",
        "api.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/web",
        "--title",
        "Web",
        "--asset",
        "web.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/other",
        "--title",
        "Other",
        "--asset",
        "other.example.org",
    ]);

    assert_eq!(ids(&list_json(&t, &["--asset", "ACME"])), ["api", "web"]);
    assert_eq!(ids(&list_json(&t, &["--asset", "api."])), ["api"]);
    assert!(list_json(&t, &["--asset", "nowhere"]).is_empty());
}

#[test]
fn list_sort_severity_is_highest_first_with_ref_ties() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(&t, "hackerone/acme", "a-low", "Low");
    new_finding(&t, "hackerone/acme", "b-critical", "Critical");
    new_finding(&t, "hackerone/acme", "c-medium", "Medium");
    new_finding(&t, "hackerone/acme", "d-critical", "Critical again");
    set_cvss(&t, "a-low", V31_LOW);
    set_cvss(&t, "b-critical", V31_CRITICAL);
    set_cvss(&t, "c-medium", V31_MEDIUM);
    set_cvss(&t, "d-critical", V31_CRITICAL);

    assert_eq!(
        ids(&list_json(&t, &["--sort", "severity"])),
        ["b-critical", "d-critical", "c-medium", "a-low"]
    );
    assert_eq!(
        ids(&list_json(&t, &["--sort", "ref"])),
        ["a-low", "b-critical", "c-medium", "d-critical"]
    );
}

#[test]
fn list_sort_state_and_program_order_then_ref() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.program("hackerone/zeta", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/b",
        "--title",
        "B",
        "--state",
        "verified",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/a",
        "--title",
        "A",
        "--state",
        "draft",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/zeta/c",
        "--title",
        "C",
        "--state",
        "draft",
    ]);

    assert_eq!(
        ids(&list_json(&t, &["--sort", "state"])),
        ["a", "c", "b"],
        "draft < verified, ties by ref"
    );
    assert_eq!(
        ids(&list_json(&t, &["--sort", "program"])),
        ["a", "b", "c"],
        "acme before zeta"
    );
}

#[test]
fn list_ready_requires_a_strong_state_and_no_report_id() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for (slug, state) in [
        ("reportable", "reportable"),
        ("verified", "verified"),
        ("poc-verified", "poc_verified"),
        ("draft", "draft"),
        ("submitted", "submitted"),
    ] {
        t.zb_ok(&[
            "finding",
            "new",
            &format!("hackerone/acme/{}", slug),
            "--title",
            slug,
            "--state",
            state,
        ]);
    }
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/has-id",
        "--title",
        "Has id",
        "--state",
        "reportable",
    ]);
    set(&t, "has-id", &["report_id=R-12345"]);

    assert_eq!(
        ids(&list_json(&t, &["--ready"])),
        ["poc-verified", "reportable", "verified"]
    );
}

#[test]
fn list_with_price_matches_exact_then_wildcard_rows() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"submission\":true,\"payout_row\":\"Core\",\"max_severity\":\"high\"},{\"asset\":\"*.acme.com\",\"bounty\":true,\"submission\":false}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/exact",
        "--title",
        "Exact",
        "--asset",
        "api.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/wild",
        "--title",
        "Wildcard",
        "--asset",
        "web.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/none",
        "--title",
        "No row",
        "--asset",
        "elsewhere.example.org",
    ]);

    let records = list_json(&t, &["--with-price"]);
    let by_id = |id: &str| -> Value {
        records
            .iter()
            .find(|r| r["id"] == json!(id))
            .unwrap_or_else(|| panic!("no {}", id))
            .clone()
    };
    let exact = by_id("exact");
    assert_eq!(exact["price"]["asset_match"], json!("exact"));
    assert_eq!(exact["price"]["in_scope"], json!(true));
    assert_eq!(exact["price"]["bounty_eligible"], json!(true));
    assert_eq!(exact["price"]["tier"], json!("Core"));
    assert_eq!(exact["price"]["cap"], json!("high"));
    assert_eq!(exact["price"]["status"], json!("unresolved"));
    assert_eq!(exact["price"]["band"]["low"], Value::Null);

    let wild = by_id("wild");
    assert_eq!(wild["price"]["asset_match"], json!("wildcard"));
    assert_eq!(wild["price"]["bounty_eligible"], json!(false));
    assert_eq!(wild["price"]["status"], json!("not-eligible"));
    assert_eq!(wild["price"]["band"]["low"], json!(0));

    let none = by_id("none");
    assert_eq!(none["price"]["asset_match"], json!("none"));
    assert_eq!(none["price"]["in_scope"], json!(false));

    let text = t.zb_ok(&["finding", "list", "--with-price"]);
    assert!(text.contains("\tunresolved"), "{}", text);
    assert!(text.contains("\t0"), "{}", text);
}

#[test]
fn list_with_price_matches_the_org_level_row_last() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"*\",\"bounty\":true,\"submission\":true,\"payout_row\":\"Org\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/any",
        "--title",
        "Any",
        "--asset",
        "deep.sub.example.org",
    ]);

    let records = list_json(&t, &["--with-price"]);
    assert_eq!(records[0]["price"]["asset_match"], json!("org"));
    assert_eq!(records[0]["price"]["tier"], json!("Org"));
    assert_eq!(records[0]["price"]["status"], json!("unresolved"));
}

#[test]
fn list_json_adds_derived_and_price_without_touching_the_stored_record() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(&t, "hackerone/acme", "x", "X");
    set_cvss(&t, "x", V31_CRITICAL);
    let record_path = t.root.join("findings/hackerone/acme/x/finding.json");
    let stored = t.read_json(&record_path);

    let records = list_json(&t, &[]);
    assert_eq!(records[0]["severity_score"], json!(9.8));
    assert_eq!(records[0]["severity_band"], json!("critical"));
    assert_eq!(records[0]["severity_derived"]["level"], json!("critical"));
    assert!(
        records[0].get("price").is_none(),
        "no price without the flag"
    );

    let priced = list_json(&t, &["--with-price"]);
    assert!(priced[0]["price"].is_object());

    assert_eq!(t.read_json(&record_path), stored, "list never writes");
}

#[test]
fn stats_severity_buckets_cover_every_record() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(&t, "hackerone/acme", "crit", "Critical");
    new_finding(&t, "hackerone/acme", "med", "Medium");
    new_finding(&t, "hackerone/acme", "u1", "Unknown one");
    new_finding(&t, "hackerone/acme", "u2", "Unknown two");
    set_cvss(&t, "crit", V31_CRITICAL);
    set_cvss(&t, "med", V31_MEDIUM);

    let stats: Value =
        serde_json::from_str(&t.zb_ok(&["finding", "stats", "--json"])).expect("stats JSON");
    assert_eq!(stats["group_by"], json!("severity"));
    assert_eq!(stats["total"], json!(4));
    let buckets = stats["buckets"].as_array().expect("buckets");
    let sum: u64 = buckets.iter().map(|b| b["count"].as_u64().unwrap()).sum();
    assert_eq!(sum, 4, "no record is dropped: {}", stats);
    assert_eq!(buckets[0]["severity"], json!("critical"));
    assert_eq!(buckets[1]["severity"], json!("medium"));
    assert_eq!(buckets[2]["severity"], json!("unknown"));
    assert_eq!(buckets[2]["count"], json!(2));
}

#[test]
fn stats_program_severity_buckets_name_both_fields() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.program("hackerone/other", &[]);
    new_finding(&t, "hackerone/acme", "a", "A");
    new_finding(&t, "hackerone/other", "b", "B");
    set_cvss(&t, "a", V31_CRITICAL);

    let stats: Value = serde_json::from_str(&t.zb_ok(&[
        "finding",
        "stats",
        "--group-by",
        "program,severity",
        "--json",
    ]))
    .expect("stats JSON");
    assert_eq!(stats["group_by"], json!("program,severity"));
    let buckets = stats["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 2);
    assert_eq!(buckets[0]["program"], json!("hackerone/acme"));
    assert_eq!(buckets[0]["severity"], json!("critical"));
    assert_eq!(buckets[1]["program"], json!("hackerone/other"));
    assert_eq!(buckets[1]["severity"], json!("unknown"));

    let text = t.zb_ok(&["finding", "stats", "--group-by", "program,severity"]);
    assert!(text.starts_with("program\tseverity\tcount\n"), "{}", text);
    assert!(text.ends_with("total\t2\n"), "{}", text);
}

#[test]
fn stats_rejects_an_unknown_grouping() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["finding", "stats", "--group-by", "asset"]);
    assert_ne!(code, 0);
    assert!(err.contains("--group-by"), "{}", err);
}

#[test]
fn search_metadata_by_default_and_reports_on_request() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(&t, "hackerone/acme", "x", "Cache poison");
    let dir = t.root.join("findings/hackerone/acme/x");
    t.write_text(
        &dir.join("NOTES.md"),
        "# Cache poison\n\nsession fixation details\n",
    );

    let meta = t.zb_ok(&["finding", "search", "cache"]);
    assert!(meta.contains("hackerone/acme/x"), "{}", meta);
    assert!(meta.contains("Cache poison"), "{}", meta);

    assert_eq!(t.zb_ok(&["finding", "search", "fixation"]), "");
    let reports = t.zb_ok(&["finding", "search", "fixation", "--in", "reports"]);
    assert!(reports.contains("hackerone/acme/x"), "{}", reports);
    let reports_json: Value = serde_json::from_str(
        &t.zb_ok(&["finding", "search", "fixation", "--in", "reports", "--json"]),
    )
    .expect("search JSON");
    assert!(
        reports_json[0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field == "NOTES.md"),
        "{}",
        reports_json
    );
}

#[test]
fn search_reports_scans_the_generated_report_view() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(&t, "hackerone/acme", "x", "X");
    let dir = t.root.join("findings/hackerone/acme/x");
    t.write_text(
        &dir.join(".scratch/stages/10_HUNTER_REPORT.md"),
        "## Summary\n\nthe secretneedle lives here\n",
    );

    assert_eq!(t.zb_ok(&["finding", "search", "secretneedle"]), "");
    let hit = t.zb_ok(&["finding", "search", "secretneedle", "--in", "reports"]);
    assert!(hit.contains("hackerone/acme/x"), "{}", hit);
    let hit_json: Value = serde_json::from_str(&t.zb_ok(&[
        "finding",
        "search",
        "secretneedle",
        "--in",
        "reports",
        "--json",
    ]))
    .expect("search JSON");
    assert!(
        hit_json[0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field == "10_HUNTER_REPORT.md"),
        "{}",
        hit_json
    );
}

#[test]
fn search_hits_are_deterministic_and_capped() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for slug in ["c", "a", "b"] {
        new_finding(&t, "hackerone/acme", slug, &format!("{} needle", slug));
    }
    let first: Value = serde_json::from_str(&t.zb_ok(&[
        "finding",
        "search",
        "needle",
        "--max-hits",
        "2",
        "--json",
    ]))
    .expect("search JSON");
    let second: Value = serde_json::from_str(&t.zb_ok(&[
        "finding",
        "search",
        "needle",
        "--max-hits",
        "2",
        "--json",
    ]))
    .expect("search JSON");
    assert_eq!(first, second);
    let refs: Vec<&str> = first
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["ref"].as_str().unwrap())
        .collect();
    assert_eq!(refs, ["hackerone/acme/a", "hackerone/acme/b"]);

    let (code, _out, err) = t.run(&["finding", "search", "needle", "--max-hits", "2", "--json"]);
    assert_eq!(code, 0);
    assert!(err.contains("showing 2 of 3"), "{}", err);
}

#[test]
fn search_text_prints_compact_rows_and_a_stats_line() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for i in 0..11 {
        let slug = format!("f{:02}", i);
        new_finding(&t, "hackerone/acme", &slug, &format!("needle {}", i));
        t.zb_ok(&["finding", "set", &slug, "fingerprint=BODY-MARKER"]);
    }
    let out = t.zb_ok(&["finding", "search", "needle"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 11, "10 rows plus the stats line:\n{}", out);
    for line in &lines[..10] {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 3, "ref, state, summary only: {:?}", line);
        assert!(cols[0].starts_with("hackerone/acme/f"), "{}", line);
        assert_eq!(cols[1], "provisional", "{}", line);
        assert!(cols[2].starts_with("needle "), "{}", line);
    }
    assert_eq!(lines[10], "showing 10 of 11");
    assert!(
        !out.contains("BODY-MARKER"),
        "record fields stay out of text rows:\n{}",
        out
    );
}

#[test]
fn search_text_cap_boundaries_count_the_stats_line() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for i in 0..10 {
        new_finding(
            &t,
            "hackerone/acme",
            &format!("common{:02}", i),
            &format!("common needle {}", i),
        );
    }
    new_finding(&t, "hackerone/acme", "extra", "needle extra");

    // 0 hits: no rows and no stats line.
    assert_eq!(t.zb_ok(&["finding", "search", "absent"]), "");
    // exactly 10 hits: every row, no stats line.
    let ten = t.zb_ok(&["finding", "search", "common"]);
    assert_eq!(ten.lines().count(), 10, "{}", ten);
    assert!(!ten.contains("showing"), "{}", ten);
    // 11 hits: 10 rows and the stats line.
    let capped = t.zb_ok(&["finding", "search", "needle"]);
    assert_eq!(capped.lines().count(), 11, "{}", capped);
    assert!(capped.ends_with("showing 10 of 11\n"), "{}", capped);
    // --max-hits 1: one row and the stats line.
    let one = t.zb_ok(&["finding", "search", "needle", "--max-hits", "1"]);
    assert_eq!(one.lines().count(), 2, "{}", one);
    assert!(one.ends_with("showing 1 of 11\n"), "{}", one);
    // --max-hits 11: everything, no stats line.
    let all = t.zb_ok(&["finding", "search", "needle", "--max-hits", "11"]);
    assert_eq!(all.lines().count(), 11, "{}", all);
    assert!(!all.contains("showing"), "{}", all);
}

#[test]
fn search_text_narrow_search_shows_every_hit_with_its_ref() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for slug in ["c", "a", "b"] {
        new_finding(&t, "hackerone/acme", slug, &format!("{} narrow", slug));
    }
    let out = t.zb_ok(&["finding", "search", "narrow"]);
    let refs: Vec<&str> = out
        .lines()
        .map(|line| line.split('\t').next().unwrap())
        .collect();
    assert_eq!(
        refs,
        ["hackerone/acme/a", "hackerone/acme/b", "hackerone/acme/c"],
        "{}",
        out
    );
}

#[test]
fn search_json_keeps_the_full_hit_shape() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(&t, "hackerone/acme", "x", "needle x");
    t.zb_ok(&["finding", "set", "x", "fingerprint=BODY-MARKER"]);
    let hits: Value = serde_json::from_str(&t.zb_ok(&["finding", "search", "needle", "--json"]))
        .expect("search JSON");
    let hit = &hits.as_array().expect("array")[0];
    for key in ["kind", "ref", "path", "fields", "record"] {
        assert!(hit.get(key).is_some(), "missing {} in {}", key, hit);
    }
    assert_eq!(hit["kind"], json!("finding"));
    assert_eq!(hit["ref"], json!("hackerone/acme/x"));
    assert_eq!(hit["record"]["title"], json!("needle x"));
    assert_eq!(hit["record"]["fingerprint"], json!("BODY-MARKER"));
}

#[test]
fn search_text_summary_is_one_capped_line() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    new_finding(
        &t,
        "hackerone/acme",
        "long",
        &format!("needle {}", "a".repeat(121)),
    );
    new_finding(
        &t,
        "hackerone/acme",
        "multiline",
        "needle first\nsecond\tthird",
    );

    let out = t.zb_ok(&["finding", "search", "needle"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "one row per hit, no embedded newlines:\n{:?}",
        out
    );
    let mut summaries: Vec<&str> = vec![];
    for line in &lines {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 3, "ref, state, summary: {:?}", line);
        assert!(
            cols[2].chars().count() <= 120,
            "summary is capped: {:?} ({} chars)",
            cols[2],
            cols[2].chars().count()
        );
        summaries.push(cols[2]);
    }
    // long: capped with an ellipsis; multiline: whitespace collapsed.
    assert!(summaries[0].starts_with("needle "), "{:?}", summaries[0]);
    assert_eq!(summaries[0].chars().count(), 120, "{:?}", summaries[0]);
    assert!(summaries[0].ends_with("..."), "{:?}", summaries[0]);
    assert_eq!(summaries[1], "needle first second third");
}

#[test]
fn search_rejects_empty_text_and_unknown_scope() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["finding", "search", " "]);
    assert_ne!(code, 0);
    assert!(err.contains("must not be empty"), "{}", err);
    let (code, _out, err) = t.run(&["finding", "search", "x", "--in", "everything"]);
    assert_ne!(code, 0);
    assert!(err.contains("--in"), "{}", err);
}

#[test]
fn list_and_stats_stay_empty_on_an_empty_store() {
    let t = T::new();
    t.init();
    assert_eq!(t.zb_ok(&["finding", "list"]), "");
    assert_eq!(t.zb_ok(&["finding", "list", "--json"]).trim(), "[]");
    let stats: Value =
        serde_json::from_str(&t.zb_ok(&["finding", "stats", "--json"])).expect("stats JSON");
    assert_eq!(stats["total"], json!(0));
    assert_eq!(stats["buckets"], json!([]));
    let text = t.zb_ok(&["finding", "stats"]);
    assert!(text.ends_with("total\t0\n"), "{}", text);
}

#[test]
fn schema_prints_one_record_schema_or_all_three() {
    let t = T::new();
    let finding: Value =
        serde_json::from_str(&t.zb_ok(&["schema", "finding"])).expect("schema JSON");
    assert_eq!(finding["$id"], json!("zb:finding"));
    assert_eq!(finding["type"], json!("object"));
    assert!(finding["required"]
        .as_array()
        .unwrap()
        .contains(&json!("id")));
    let price: Value =
        serde_json::from_str(&t.zb_ok(&["schema", "price-resolution"])).expect("schema JSON");
    assert_eq!(price["$id"], json!("zb:price-resolution"));
    let all: Value = serde_json::from_str(&t.zb_ok(&["schema"])).expect("schema JSON");
    let keys: Vec<&String> = all.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["finding", "program", "price-resolution"]);
    let (code, _out, err) = t.run(&["schema", "payout"]);
    assert_ne!(code, 0);
    assert!(err.contains("price-resolution"), "{}", err);
}

fn matches_type(name: &str, value: &Value) -> Result<bool, String> {
    let matched = match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        other => return Err(format!("unknown schema type name '{}'", other)),
    };
    Ok(matched)
}

fn type_matches(expected: &Value, value: &Value) -> Result<bool, String> {
    match expected {
        Value::String(name) => matches_type(name, value),
        Value::Array(names) => {
            let mut any = false;
            for name in names {
                let name = name
                    .as_str()
                    .ok_or_else(|| format!("schema type name must be a string, got {}", name))?;
                let matched = matches_type(name, value)?;
                any = any || matched;
            }
            Ok(any)
        }
        _ => Ok(true),
    }
}

/// The subset of JSON Schema the zb schemas use: type, enum, oneOf, anyOf,
/// required, properties, items and additionalProperties (bool or schema).
fn validate_schema(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    if let Some(expected) = schema.get("type") {
        if !type_matches(expected, value)? {
            return Err(format!("{}: expected {}, got {}", path, expected, value));
        }
    }
    if let Some(values) = schema.get("enum").and_then(|v| v.as_array()) {
        if !values.contains(value) {
            return Err(format!("{}: {} is not in the enum", path, value));
        }
    }
    if let Some(options) = schema.get("oneOf").and_then(|v| v.as_array()) {
        let matched = options
            .iter()
            .filter(|option| validate_schema(option, value, path).is_ok())
            .count();
        if matched != 1 {
            return Err(format!("{}: matched {} oneOf branches", path, matched));
        }
    }
    if let Some(options) = schema.get("anyOf").and_then(|v| v.as_array()) {
        if !options
            .iter()
            .any(|option| validate_schema(option, value, path).is_ok())
        {
            return Err(format!("{}: matched no anyOf branch", path));
        }
    }
    if let Some(required) = schema.get("required").and_then(|v| v.as_array()) {
        if let Some(obj) = value.as_object() {
            for name in required {
                let name = name.as_str().unwrap_or_default();
                if !obj.contains_key(name) {
                    return Err(format!("{}: missing required '{}'", path, name));
                }
            }
        }
    }
    if let (Some(props), Some(obj)) = (
        schema.get("properties").and_then(|v| v.as_object()),
        value.as_object(),
    ) {
        for (name, child) in props {
            if let Some(child_value) = obj.get(name) {
                validate_schema(child, child_value, &format!("{}.{}", path, name))?;
            }
        }
    }
    if let (Some(items), Some(arr)) = (schema.get("items"), value.as_array()) {
        for (index, item) in arr.iter().enumerate() {
            validate_schema(items, item, &format!("{}[{}]", path, index))?;
        }
    }
    if let Some(additional) = schema.get("additionalProperties") {
        if let Some(obj) = value.as_object() {
            let known: Vec<&String> = schema
                .get("properties")
                .and_then(|v| v.as_object())
                .map(|m| m.keys().collect())
                .unwrap_or_default();
            for (name, child_value) in obj {
                if known.contains(&name) {
                    continue;
                }
                match additional {
                    Value::Bool(false) => {
                        return Err(format!("{}: unexpected property '{}'", path, name))
                    }
                    Value::Object(_) => {
                        validate_schema(additional, child_value, &format!("{}.{}", path, name))?
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn documented_examples() -> Vec<(String, Value)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/zb.md");
    let text = std::fs::read_to_string(path).expect("docs/zb.md");
    let mut examples = vec![];
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(name) = line.strip_prefix("```json schema-example:") else {
            continue;
        };
        let mut body = String::new();
        for line in lines.by_ref() {
            if line.trim() == "```" {
                break;
            }
            body.push_str(line);
            body.push('\n');
        }
        let value: Value = serde_json::from_str(&body)
            .unwrap_or_else(|e| panic!("example {} is not JSON: {}", name, e));
        examples.push((name.to_string(), value));
    }
    assert!(!examples.is_empty(), "docs carry marked schema examples");
    examples
}

#[test]
fn schema_validates_every_documented_example() {
    let t = T::new();
    for (name, example) in documented_examples() {
        let schema: Value =
            serde_json::from_str(&t.zb_ok(&["schema", &name])).expect("schema JSON");
        validate_schema(&schema, &example, &name)
            .unwrap_or_else(|e| panic!("docs example '{}' does not validate: {}", name, e));
    }
}

#[test]
fn schema_accepts_the_nullable_legacy_fields_the_store_accepts() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for (slug, assignment) in [
        ("null-type", "severity_type=null"),
        ("null-level", "risk={\"level\":null}"),
        ("empty-risk", "risk={}"),
        ("null-reasons", "risk={\"reasons\":null}"),
    ] {
        new_finding(&t, "hackerone/acme", slug, slug);
        set(&t, slug, &[assignment]);
    }
    let schema: Value =
        serde_json::from_str(&t.zb_ok(&["schema", "finding"])).expect("schema JSON");
    for slug in ["null-type", "null-level", "empty-risk", "null-reasons"] {
        let record = t.read_json(
            &t.root
                .join(format!("findings/hackerone/acme/{}/finding.json", slug)),
        );
        validate_schema(&schema, &record, slug)
            .unwrap_or_else(|e| panic!("stored {} does not validate: {}", slug, e));
    }
}

#[test]
fn schema_validator_rejects_an_unknown_type_name() {
    let err = validate_schema(&json!({"type": "strng"}), &json!("x"), "x").unwrap_err();
    assert!(err.contains("unknown schema type name 'strng'"), "{}", err);
    let err = validate_schema(&json!({"type": ["string", "strng"]}), &json!("x"), "x").unwrap_err();
    assert!(
        err.contains("unknown schema type name 'strng'"),
        "every name is checked, even after a match: {}",
        err
    );
    let err = validate_schema(&json!({"type": ["string", "objekt"]}), &json!(1), "x").unwrap_err();
    assert!(err.contains("unknown schema type name 'objekt'"), "{}", err);
}

#[test]
fn list_asset_empty_string_is_no_filter() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/with",
        "--title",
        "With",
        "--asset",
        "api.acme.com",
    ]);
    new_finding(&t, "hackerone/acme", "without", "Without");

    let mut got = ids(&list_json(&t, &["--asset", ""]));
    got.sort();
    assert_eq!(got, ["with", "without"], "empty TEXT filters nothing");
}

#[test]
fn list_with_price_keeps_the_price_in_the_last_column() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"*\",\"bounty\":true,\"submission\":true,\"payout_row\":\"Org\"}]",
    ]);
    new_finding(&t, "hackerone/acme", "plain", "Plain");
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/crit",
        "--title",
        "Crit",
        "--asset",
        "api.acme.com",
    ]);
    set_cvss(&t, "crit", V31_CRITICAL);

    let text = t.zb_ok(&["finding", "list", "--with-price"]);
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), 9, "price is always the 9th field: {}", line);
        assert!(
            fields[8] == "0" || fields[8] == "unresolved",
            "price in the last field: {}",
            line
        );
    }
    let row = |id: &str| -> Vec<String> {
        text.lines()
            .find(|line| line.starts_with(&format!("hackerone/acme/{}\t", id)))
            .unwrap_or_else(|| panic!("no row for {}", id))
            .split('\t')
            .map(str::to_string)
            .collect()
    };
    let plain = row("plain");
    assert_eq!((plain[6].as_str(), plain[7].as_str()), ("", ""));
    assert_eq!(plain[8], "0");
    let crit = row("crit");
    assert_eq!(crit[6], "9.8");
    assert_eq!(crit[7], "critical");
    assert_eq!(crit[8], "unresolved");
}

#[test]
fn list_with_price_covers_row_precedence_null_eligibility_and_missing_program() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"*\",\"bounty\":true,\"submission\":true},{\"asset\":\"*.acme.com\",\"bounty\":true,\"submission\":true},{\"asset\":\"api.acme.com\",\"bounty\":null,\"submission\":null}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/wild",
        "--title",
        "Wild",
        "--asset",
        "web.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/nulls",
        "--title",
        "Nulls",
        "--asset",
        "api.acme.com",
    ]);
    t.program("hackerone/ghost", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/ghost/orphan",
        "--title",
        "Orphan",
        "--asset",
        "api.ghost.com",
    ]);
    t.remove_record(&t.root.join("programs/hackerone/ghost/program.json"));
    std::fs::remove_dir_all(t.root.join("programs/hackerone/ghost")).unwrap();

    let records = list_json(&t, &["--with-price"]);
    let by_id = |id: &str| -> Value {
        records
            .iter()
            .find(|r| r["id"] == json!(id))
            .unwrap_or_else(|| panic!("no {}", id))
            .clone()
    };
    let wild = by_id("wild");
    assert_eq!(
        wild["price"]["asset_match"],
        json!("wildcard"),
        "the wildcard row beats the org row whatever the row order"
    );
    let nulls = by_id("nulls");
    assert_eq!(
        nulls["price"]["asset_match"],
        json!("exact"),
        "the exact row beats the wildcard row"
    );
    assert_eq!(nulls["price"]["bounty_eligible"], json!(true));
    assert!(
        nulls["price"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w
                .as_str()
                .unwrap()
                .contains("does not state bounty/submission")),
        "{}",
        nulls["price"]
    );
    let orphan = by_id("orphan");
    assert_eq!(orphan["price"]["source"], json!("no-program"));
    assert_eq!(orphan["price"]["in_scope"], json!(false));
    assert_eq!(orphan["price"]["signals"]["offers_bounties"], Value::Null);
}
