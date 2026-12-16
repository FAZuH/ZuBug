mod common;
use common::*;
use serde_json::json;
use std::fs;

fn plant_program(t: &T, contents: &str) {
    t.init();
    t.program("hackerone/acme", &[]);
    t.write_record_text(
        &t.root.join("programs/hackerone/acme/program.json"),
        contents,
    );
}

#[test]
fn corrupt_program_array_is_an_error_not_a_panic() {
    let t = T::new();
    plant_program(&t, "[]\n");
    let (code, _o, err) = t.run(&["program", "show", "acme"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be a JSON object"), "{}", err);
    let (code, _o, err) = t.run(&["program", "set", "acme", "state=open"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be a JSON object"), "{}", err);
}

#[test]
fn corrupt_program_string_is_an_error_not_a_panic() {
    let t = T::new();
    plant_program(&t, "\"oops\"\n");
    let (code, _o, err) = t.run(&["program", "show", "acme"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be a JSON object"), "{}", err);
    let (code, _o, err) = t.run(&["gate", "check", "acme"]);
    assert_eq!(code, 1, "{}", err);
}

#[test]
fn corrupt_program_invalid_json_is_an_error_not_a_panic() {
    let t = T::new();
    plant_program(&t, "{not json\n");
    let (code, _o, err) = t.run(&["program", "show", "acme"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("invalid JSON"), "{}", err);
}

#[test]
fn corrupt_hunt_array_is_an_error_not_a_panic() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    let hunt_dir = t.root.join("hunts");
    let dir = fs::read_dir(&hunt_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    t.write_record_text(&dir.join("hunt.json"), "[1, 2]\n");
    let (code, _o, err) = t.run(&["hunt", "show", "lane1"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be a JSON object"), "{}", err);
    let (code, _o, err) = t.run(&["hunt", "set", "lane1", "state=closed-positive"]);
    assert_eq!(code, 1, "{}", err);
}

#[test]
fn corrupt_finding_number_is_an_error_not_a_panic() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.write_record_text(
        &t.root.join("findings/hackerone/acme/x/finding.json"),
        "42\n",
    );
    let (code, _o, err) = t.run(&["finding", "show", "x"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be a JSON object"), "{}", err);
    let (code, _o, err) = t.run(&["finding", "set", "x", "state=poc"]);
    assert_eq!(code, 1, "{}", err);
}

#[test]
fn corrupt_vendor_array_is_an_error_not_a_panic() {
    let t = T::new();
    t.init();
    t.zb_ok(&["vendor", "add", "acme", "--name", "Acme"]);
    t.write_record_text(&t.root.join("vendors/acme.json"), "[]\n");
    let (code, _o, err) = t.run(&["vendor", "set", "acme", "name=Other"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be a JSON object"), "{}", err);
}

#[test]
fn doctor_reports_corrupt_program_instead_of_panicking() {
    let t = T::new();
    plant_program(&t, "[]\n");
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}{}", out, err);
    assert!(out.contains("record must be a JSON object"), "{}", out);
    assert!(!format!("{}{}", out, err).contains("panicked"));
}

#[test]
fn import_policies_over_corrupt_program_is_an_error_not_a_panic() {
    let t = T::new();
    plant_program(&t, "[]\n");
    let fixture = t.tmp.join("policies");
    write_policy_fixture(&t, &fixture);
    let (code, out, _e) = t.run(&["import", "policies", fixture.to_str().unwrap()]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("acme.json: error:"), "{}", out);
    assert!(out.contains("must be a JSON object"), "{}", out);
}

#[test]
fn test_json_number_lexemes_survive_set_round_trip() {
    // Big ints and small floats in extra keys must keep their lexemes
    // through a read-modify-write round trip (Python json parity).
    let t = T::new();
    plant_program(&t, &"{\"platform\": \"hackerone\", \"handle\": \"acme\", \"state\": \"open\", \"big\": 123456789012345678901234567890, \"small\": 1e-05}\n");
    t.zb_ok(&["program", "set", "acme", "name=Renamed"]);
    let text = t.record_text(&t.root.join("programs/hackerone/acme/program.json"));
    assert!(text.contains("123456789012345678901234567890"), "{}", text);
    assert!(text.contains("1e-05"), "{}", text);
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["big"].to_string(), "123456789012345678901234567890");
}
