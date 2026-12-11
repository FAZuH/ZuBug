mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;

#[test]
fn test_finding_flags_roundtrip_and_caps() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let path = t.root.join("findings/hackerone/org-alpha/x/finding.json");
    let record = t.read_json(&path);
    assert_eq!(record["flags"], json!([]));
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "flags=[\"severity above scope max: medium\"]",
    ]);
    let record = t.read_json(&path);
    assert_eq!(record["flags"], json!(["severity above scope max: medium"]));
    let long_flag = format!("flags=[\"{}\"]", "y".repeat(161));
    let (code, _o, err) = t.run(&["finding", "set", "x", &long_flag]);
    assert_ne!(code, 0);
    assert!(err.contains("exceeds 160 characters"), "{}", err);
}

#[test]
fn test_finding_flags_total_cap_and_entry_types() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let many: Vec<Value> = (0..13).map(|_| json!("y".repeat(160))).collect();
    let total_arg = format!("flags={}", Value::Array(many));
    let (code, _o, err) = t.run(&["finding", "set", "x", &total_arg]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("exceed 2000 characters in total"), "{}", err);
    let (code, _o, err) = t.run(&["finding", "set", "x", "flags=[1]"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("flags[0] must be a string"), "{}", err);
}

#[test]
fn test_doctor_reports_non_utf8_json_instead_of_crashing() {
    let t = T::new();
    t.init();
    let bad = t.root.join("findings/bad.json");
    fs::create_dir_all(bad.parent().unwrap()).unwrap();
    fs::write(&bad, b"\xfa\xfb not json").unwrap();
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}{}", out, err);
    assert!(out.contains("bad.json: not valid UTF-8"), "{}", out);
    assert!(!err.contains("Traceback"), "{}", err);
    assert!(!err.contains("panicked"), "{}", err);
}

#[test]
fn test_doctor_warns_when_open_bounty_program_has_no_payout() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "state=open",
        "offers_bounties=true",
    ]);
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.contains("payout band not recorded"), "{}", out);
}

#[test]
fn test_doctor_no_payout_warning_once_band_recorded() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "state=open",
        "offers_bounties=true",
        "payout.rows=[{\"name\": \"Core\", \"critical\": 2000}]",
    ]);
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    assert!(!out.contains("payout band not recorded"), "{}", out);
}

#[test]
fn test_read_json_deeply_nested_reports_clean_error() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let deep = format!(
        "{{\"platform\": \"hackerone\", \"handle\": \"acme\", \"state\": \"open\", \"deep\": {} }}",
        "[".repeat(150) + &"]".repeat(150)
    );
    t.write_text(&t.root.join("programs/hackerone/acme/program.json"), &deep);
    let (code, _o, err) = t.run(&["program", "show", "acme"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("JSON too deeply nested"), "{}", err);
    assert!(!err.contains("panicked"), "{}", err);
}

#[test]
fn test_program_scope_caps_validation() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let (code, _o, err) = t.run(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\": \"x\", \"max_severity\": \"bogus\"}]",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("max_severity must be one of"), "{}", err);
    let (code, _o, err) = t.run(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\": \"x\", \"submission\": \"yes\"}]",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(
        err.contains("submission must be a boolean or null"),
        "{}",
        err
    );
    let (code, _o, err) = t.run(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\": \"x\", \"payout_row\": 5}]",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(
        err.contains("payout_row must be a string or null"),
        "{}",
        err
    );
    t.zb_ok(&["program", "set", "acme", "scope=[{\"asset\": \"x\", \"submission\": true, \"max_severity\": \"high\", \"payout_row\": \"Core\"}]"]);
    let record = t.read_json(&t.root.join("programs/hackerone/acme/program.json"));
    assert_eq!(record["scope"][0]["max_severity"], "high");
}

#[test]
fn test_import_policy_maps_scope_caps_and_skips_archived() {
    let t = T::new();
    t.init();
    let fixture = t.tmp.join("policies2");
    fs::create_dir_all(&fixture).unwrap();
    let payload = json!({"team": {"handle": "acme", "submission_state": "open", "structured_scopes": {"edges": [
        {"node": {"asset_identifier": "api.acme.com", "asset_type": "URL", "eligible_for_bounty": true, "eligible_for_submission": false, "max_severity": "HIGH", "instruction": "test"}},
        {"node": {"asset_identifier": "old.acme.com", "archived_at": "2026-01-01T00:00:00Z", "instruction": "retired"}}
    ]}}});
    t.write_text(&fixture.join("acme.json"), &payload.to_string());
    let out = t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    assert!(out.contains("acme.json: created"), "{}", out);
    let record = t.read_json(&t.root.join("programs/hackerone/acme/program.json"));
    let scope = record["scope"].as_array().unwrap();
    assert_eq!(scope.len(), 1);
    assert_eq!(scope[0]["submission"], false);
    assert_eq!(scope[0]["max_severity"], "high");
    assert!(scope[0]["payout_row"].is_null());
}
