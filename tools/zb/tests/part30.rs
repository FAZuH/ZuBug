mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const V31: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";

fn setup(t: &T) {
    t.init();
    t.program("hackerone/acme", &[]);
}

fn new_finding(t: &T, slug: &str) -> PathBuf {
    t.zb_ok(&[
        "finding",
        "new",
        &format!("hackerone/acme/{}", slug),
        "--title",
        slug,
    ]);
    t.root
        .join(format!("findings/hackerone/acme/{}/finding.json", slug))
}

fn set_field(t: &T, path: &Path, key: &str, value: Value) {
    let mut record = t.read_json(path);
    record[key] = value;
    t.write_json(path, &record);
}

fn backup_dir(out: &str) -> PathBuf {
    let line = out
        .lines()
        .find(|line| line.starts_with("backup: "))
        .unwrap_or_else(|| panic!("no backup line in {}", out));
    PathBuf::from(line.trim_start_matches("backup: "))
}

#[test]
fn migrate_defaults_to_dry_run_and_writes_nothing() {
    let t = T::new();
    setup(&t);
    let path = new_finding(&t, "x");
    set_field(&t, &path, "severity", json!(format!("High ({})", V31)));
    let before = tree_snapshot(&t.root);

    let out = t.zb_ok(&["finding", "migrate"]);
    assert!(out.contains("dry run"), "{}", out);
    assert!(out.contains("hackerone/acme/x"), "{}", out);
    assert_eq!(tree_snapshot(&t.root), before, "dry run must write nothing");

    let out = t.zb_ok(&["finding", "migrate", "--dry-run"]);
    assert!(out.contains("dry run"), "{}", out);
    assert_eq!(tree_snapshot(&t.root), before, "--dry-run writes nothing");
}

#[test]
fn migrate_refuses_dry_run_together_with_apply() {
    let t = T::new();
    setup(&t);
    let (code, _out, err) = t.run(&["finding", "migrate", "--dry-run", "--apply"]);
    assert_ne!(code, 0);
    assert!(err.contains("--apply"), "{}", err);
}

#[test]
fn migrate_parses_each_legacy_class_into_the_typed_union() {
    let t = T::new();
    setup(&t);
    let vector = new_finding(&t, "vec");
    set_field(&t, &vector, "severity", json!(V31));
    let label = new_finding(&t, "lbl");
    set_field(&t, &label, "severity", json!(format!("High ({})", V31)));
    let number = new_finding(&t, "num");
    set_field(&t, &number, "severity", json!("7.5"));
    let junk = new_finding(&t, "junk");
    set_field(&t, &junk, "severity", json!("not a severity"));
    let broken = new_finding(&t, "broken");
    set_field(
        &t,
        &broken,
        "severity",
        json!("High; CVSS:3.1/AV:Z/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"),
    );
    let pair = new_finding(&t, "pair");
    {
        let mut record = t.read_json(&pair);
        record["severity_type"] = json!("cvss-3.1");
        record["cvss_vector"] = json!(V31);
        t.write_json(&pair, &record);
    }

    let out = t.zb_ok(&["finding", "migrate", "--apply"]);
    assert!(out.contains("6 findings"), "{}", out);
    assert!(out.contains("6 changed"), "{}", out);
    assert!(out.contains("backup: "), "{}", out);

    let record = t.read_json(&vector);
    assert_eq!(record["severity_raw"], json!(V31));
    assert_eq!(
        record["severity"],
        json!({"type": "cvss", "version": "3.1", "vector": V31})
    );
    assert_eq!(record["severity_type"], json!("text"));
    assert_eq!(record["cvss_vector"], Value::Null);

    let record = t.read_json(&label);
    assert_eq!(record["severity_raw"], json!(format!("High ({})", V31)));
    assert_eq!(record["severity"]["type"], json!("vendor"));
    assert_eq!(record["severity"]["label"], json!("High"));
    assert!(
        record["severity"]["note"].as_str().unwrap().contains(V31),
        "the vector is kept in note: {}",
        record["severity"]
    );

    assert_eq!(
        t.read_json(&number)["severity"],
        json!({"type": "text", "value": "7.5"})
    );
    assert_eq!(
        t.read_json(&junk)["severity"],
        json!({"type": "text", "value": "not a severity"})
    );
    assert_eq!(
        t.read_json(&broken)["severity"]["type"],
        json!("text"),
        "an unparseable embedded vector falls back to text"
    );

    let record = t.read_json(&pair);
    assert_eq!(
        record["severity"],
        json!({"type": "cvss", "version": "3.1", "vector": V31})
    );
    assert_eq!(record["severity_raw"], json!(V31));
    assert_eq!(record["severity_type"], json!("text"));
    assert_eq!(record["cvss_vector"], Value::Null);
}

#[test]
fn migrate_is_idempotent_and_the_second_run_reports_zero_changes() {
    let t = T::new();
    setup(&t);
    let one = new_finding(&t, "one");
    set_field(&t, &one, "severity", json!(V31));
    let two = new_finding(&t, "two");
    set_field(&t, &two, "severity", json!("low"));

    t.zb_ok(&["finding", "migrate", "--apply"]);
    let first = tree_snapshot(&t.root);
    let out = t.zb_ok(&["finding", "migrate", "--apply"]);
    assert!(out.contains("0 changed"), "{}", out);
    assert_eq!(tree_snapshot(&t.root), first, "second run writes nothing");
}

#[test]
fn migrate_leaves_a_missing_severity_alone_and_keeps_an_empty_string() {
    let t = T::new();
    setup(&t);
    let missing = new_finding(&t, "missing");
    let empty = new_finding(&t, "empty");
    set_field(&t, &empty, "severity", json!(""));

    t.zb_ok(&["finding", "migrate", "--apply"]);

    let record = t.read_json(&missing);
    assert_eq!(record["severity"], Value::Null);
    assert_eq!(record["severity_raw"], Value::Null);
    let record = t.read_json(&empty);
    assert_eq!(record["severity"], json!({"type": "text", "value": ""}));
    assert_eq!(record["severity_raw"], json!(""));
}

#[test]
fn migrate_backs_up_the_store_root_before_writing() {
    let t = T::new();
    setup(&t);
    let path = new_finding(&t, "x");
    set_field(&t, &path, "severity", json!(V31));
    // An artifact that happens to be named store.db inside a finding dir is
    // not the store database: the backup must keep it.
    let artifact = t.root.join("findings/hackerone/acme/x/store.db");
    t.write_text(&artifact, "not a database\n");

    let out = t.zb_ok(&["finding", "migrate", "--apply"]);
    let backup = backup_dir(&out);
    assert!(backup.is_dir(), "{}", backup.display());
    let saved = backup.join("findings/hackerone/acme/x/finding.json");
    assert_eq!(t.read_json(&saved)["severity"], json!(V31));
    assert_eq!(
        fs::read_to_string(backup.join("findings/hackerone/acme/x/store.db")).unwrap(),
        "not a database\n",
        "only the store root's database is handled by VACUUM INTO"
    );
    assert_eq!(t.read_json(&path)["severity"]["type"], json!("cvss"));
}

#[test]
fn migrate_leaves_doctor_quiet_except_unparseable_raw_vectors() {
    let t = T::new();
    setup(&t);
    let vector = new_finding(&t, "vec");
    set_field(&t, &vector, "severity", json!(V31));
    let label = new_finding(&t, "lbl");
    set_field(&t, &label, "severity", json!(format!("High ({})", V31)));
    let junk = new_finding(&t, "junk");
    set_field(&t, &junk, "severity", json!("n/a"));
    let pair = new_finding(&t, "pair");
    {
        let mut record = t.read_json(&pair);
        record["severity_type"] = json!("cvss-3.1");
        record["cvss_vector"] = json!(V31);
        t.write_json(&pair, &record);
    }

    t.zb_ok(&["finding", "migrate", "--apply"]);
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}{}", out, err);

    // An unparseable embedded vector is preserved verbatim in severity_raw,
    // so the existing doctor check still reports it instead of it vanishing.
    let bad = new_finding(&t, "bad");
    let raw = "High; CVSS:3.1/AV:Z/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";
    set_field(&t, &bad, "severity", json!(raw));
    t.zb_ok(&["finding", "migrate", "--apply"]);
    let record = t.read_json(&bad);
    assert_eq!(record["severity"]["type"], json!("text"));
    assert_eq!(record["severity_raw"], json!(raw));
    let (code, out, _err) = t.run(&["doctor", "--json"]);
    assert_ne!(code, 0, "{}", out);
    let report: Value = serde_json::from_str(&out).expect("doctor JSON");
    let errors: Vec<&str> = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|error| error.as_str())
        .collect();
    assert!(
        errors.iter().any(|error| error.contains("severity_raw")),
        "{:?}",
        errors
    );
}

#[test]
fn migrate_types_a_bare_number_when_a_program_band_names_it() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("vendor", "acme")]);
    let program_path = t.root.join("programs/hackerone/acme/program.json");
    let mut program = t.read_json(&program_path);
    program["payout"] = json!({
        "rows": [{"name": "Core", "use_range": false, "low": 100, "medium": 500, "high": 2000, "critical": 5000}],
        "source": "test",
        "fetched_at": "2026-01-01T00:00:00Z"
    });
    t.write_json(&program_path, &program);
    let path = new_finding(&t, "num");
    set_field(&t, &path, "severity", json!("7.5"));

    t.zb_ok(&["finding", "migrate", "--apply"]);
    let record = t.read_json(&path);
    assert_eq!(record["severity"]["type"], json!("vendor"));
    assert_eq!(record["severity"]["vendor"], json!("acme"));
    assert_eq!(record["severity"]["label"], json!("High"));
    assert!(
        record["severity"]["note"].as_str().unwrap().contains("7.5"),
        "the legacy number is kept in note: {}",
        record["severity"]
    );
}

#[test]
fn migrate_hides_itself_from_group_help_but_still_runs() {
    let t = T::new();
    setup(&t);

    let help = t.zb_ok(&["finding", "--help"]);
    assert!(!help.contains("migrate"), "{}", help);

    let out = t.zb_ok(&["finding", "migrate"]);
    assert!(out.contains("dry run"), "{}", out);
}

#[test]
fn migrate_apply_refuses_while_a_lane_claim_is_active() {
    let t = T::new();
    setup(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    let hunt = t
        .zb_ok(&["path", "--hunt", "lane1"])
        .trim()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{}/video", hunt);
    t.zb_ok(&["lane", "claim", &lane, "--agent", "a/video", "--ttl", "1h"]);

    let (code, _out, err) = t.run(&["finding", "migrate", "--apply"]);
    assert_eq!(code, 1);
    assert!(err.contains("claimed") || err.contains("active"), "{}", err);

    let out = t.zb_ok(&["finding", "migrate"]);
    assert!(out.contains("dry run"), "dry run stays read-only: {}", out);
}
