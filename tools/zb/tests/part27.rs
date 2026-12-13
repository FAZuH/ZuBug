mod common;
use common::*;
use serde_json::{json, Value};
use std::path::PathBuf;

const V31: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";

fn plant(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.root.join("findings/hackerone/acme/x/finding.json")
}

fn show(t: &T) -> Value {
    serde_json::from_str(&t.zb_ok(&["finding", "show", "x"])).expect("show JSON")
}

fn doctor_errors(t: &T) -> Vec<String> {
    let (code, out, err) = t.run(&["doctor", "--json"]);
    assert_ne!(code, 0, "doctor must fail: {}", err);
    let report: Value = serde_json::from_str(&out).expect("doctor JSON");
    report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn typed_cvss_derives_score_range_and_level() {
    let t = T::new();
    let record_path = plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", V31),
    ]);
    let record = t.read_json(&record_path);
    let severity = record["severity"].as_object().expect("typed severity");
    assert_eq!(severity["type"], json!("cvss"));
    assert!(!severity.contains_key("score"), "no score is ever stored");
    assert!(!severity.contains_key("level"), "no level is ever stored");
    assert_eq!(record["severity_type"], json!("text"));
    assert_eq!(record["cvss_vector"], Value::Null);

    let shown = show(&t);
    assert_eq!(shown["severity_derived"]["score"], json!(9.8));
    assert_eq!(shown["severity_derived"]["level"], json!("critical"));
    assert_eq!(shown["severity_derived"]["min_score"], json!(9.8));
    assert_eq!(shown["severity_derived"]["max_score"], json!(9.8));
    assert_eq!(shown["severity_score"], json!(9.8));
    assert_eq!(shown["severity_band"], json!("critical"));
}

#[test]
fn typed_cvss_uncertain_bounds_only_differ_on_uncertain_metrics() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", V31),
        "severity.uncertain={\"PR\":[\"N\",\"L\"]}",
    ]);
    let shown = show(&t);
    let derived = &shown["severity_derived"];
    assert_eq!(derived["score"], json!(9.8));
    assert_eq!(derived["min_score"], json!(8.8));
    assert_eq!(derived["max_score"], json!(9.8));
    assert!(derived["min_vector"].as_str().unwrap().contains("PR:L"));
    assert!(derived["max_vector"].as_str().unwrap().contains("PR:N"));
    for bound in ["min_vector", "max_vector"] {
        let text = derived[bound].as_str().unwrap();
        assert!(
            text.split('/').all(|segment| !segment.starts_with("PR:")
                || segment == "PR:L"
                || segment == "PR:N"),
            "{}",
            text
        );
    }
}

#[test]
fn typed_cvss_stored_score_is_refused() {
    let t = T::new();
    let record_path = plant(&t);
    let (code, _out, err) = t.run(&["finding", "set", "x", "severity.score=5.0"]);
    assert_ne!(code, 0);
    assert!(err.contains("derived"), "{}", err);
    let (code, _out, err) = t.run(&[
        "finding",
        "set",
        "x",
        &format!(
            "severity={{\"type\":\"cvss\",\"version\":\"3.1\",\"vector\":\"{}\",\"score\":5.0}}",
            V31
        ),
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("score"), "{}", err);
    let record = t.read_json(&record_path);
    assert_eq!(record["severity"], Value::Null);
}

#[test]
fn typed_cvss_vector_version_mismatch_is_refused() {
    let t = T::new();
    plant(&t);
    let (code, _out, err) = t.run(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        "severity.vector=CVSS:3.0/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("does not match"), "{}", err);
}

#[test]
fn typed_cvss40_derives_score_range_and_level() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"4.0\"",
        "severity.vector=CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H",
    ]);
    let shown = show(&t);
    assert_eq!(shown["severity_derived"]["score"], json!(10.0));
    assert_eq!(shown["severity_derived"]["level"], json!("critical"));
    assert_eq!(shown["severity_derived"]["min_score"], json!(10.0));
    assert_eq!(shown["severity_derived"]["max_score"], json!(10.0));
    assert_eq!(shown["severity_score"], json!(10.0));
    assert_eq!(shown["severity_band"], json!("critical"));
}

#[test]
fn typed_cvss40_spec_examples() {
    let t = T::new();
    plant(&t);
    let cases = [
        (
            "CVSS:4.0/AV:L/AC:L/AT:P/PR:L/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
            7.3,
            "high",
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:N/VC:H/VI:L/VA:L/SC:N/SI:N/SA:N",
            8.3,
            "high",
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:P/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/E:U",
            5.2,
            "medium",
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:N/VI:N/VA:N/SC:N/SI:N/SA:N",
            0.0,
            "none",
        ),
    ];
    for (vector, score, level) in cases {
        t.zb_ok(&[
            "finding",
            "set",
            "x",
            "severity.type=cvss",
            "severity.version=\"4.0\"",
            &format!("severity.vector={}", vector),
        ]);
        let shown = show(&t);
        assert_eq!(
            shown["severity_derived"]["score"],
            json!(score),
            "{}",
            vector
        );
        assert_eq!(
            shown["severity_derived"]["level"],
            json!(level),
            "{}",
            vector
        );
    }
}

#[test]
fn typed_cvss40_uncertain_bounds_only_differ_on_uncertain_metrics() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"4.0\"",
        "severity.vector=CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
        "severity.uncertain={\"PR\":[\"N\",\"L\"]}",
    ]);
    let shown = show(&t);
    let derived = &shown["severity_derived"];
    assert_eq!(derived["score"], json!(9.3));
    assert_eq!(derived["min_score"], json!(8.7));
    assert_eq!(derived["max_score"], json!(9.3));
    assert!(derived["min_vector"].as_str().unwrap().contains("PR:L"));
    assert!(derived["max_vector"].as_str().unwrap().contains("PR:N"));
}

#[test]
fn typed_cvss_unscored_version_is_unknown_with_a_warning() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.0\"",
        "severity.vector=CVSS:3.0/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    ]);
    let shown = show(&t);
    assert_eq!(shown["severity_derived"]["level"], json!("unknown"));
    assert_eq!(shown["severity_derived"]["score"], Value::Null);
    assert!(!shown["severity_derived"]["warnings"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn typed_vendor_and_text_levels() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=vendor",
        "severity.vendor=acme",
        "severity.label=Moderate",
    ]);
    assert_eq!(show(&t)["severity_derived"]["level"], json!("medium"));
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=text",
        "severity.value=\"5.9\"",
    ]);
    let shown = show(&t);
    assert_eq!(shown["severity_derived"]["level"], json!("unknown"));
    assert_eq!(shown["severity_derived"]["score"], Value::Null);
}

#[test]
fn typed_uncertain_validation_names_the_problem() {
    let t = T::new();
    plant(&t);
    for (uncertain, needle) in [
        ("{\"ZZ\":[\"N\"]}", "ZZ"),
        ("{\"PR\":[\"Z\"]}", "not one of"),
        ("{\"PR\":[\"L\",\"L\"]}", "twice"),
    ] {
        let (code, _out, err) = t.run(&[
            "finding",
            "set",
            "x",
            "severity.type=cvss",
            "severity.version=\"3.1\"",
            &format!("severity.vector={}", V31),
            &format!("severity.uncertain={}", uncertain),
        ]);
        assert_ne!(code, 0, "{}", uncertain);
        assert!(err.contains(needle), "{}: {}", uncertain, err);
    }
}

#[test]
fn typed_uncertain_missing_center_warns_but_saves() {
    let t = T::new();
    plant(&t);
    let (code, _out, err) = t.run(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", V31),
        "severity.uncertain={\"PR\":[\"L\"]}",
    ]);
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("does not include"), "{}", err);
}

#[test]
fn typed_uncertain_enumeration_caps_and_keeps_bounds() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", V31),
        "severity.uncertain={\"AV\":[\"A\",\"L\",\"P\"],\"AC\":[\"H\"],\"PR\":[\"L\",\"H\"],\"UI\":[\"R\"]}",
    ]);
    let shown = show(&t);
    let derived = &shown["severity_derived"];
    let warnings = derived["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("capped at 32")),
        "{:?}",
        warnings
    );
    let score = derived["score"].as_f64().unwrap();
    assert!(derived["min_score"].as_f64().unwrap() <= score);
    assert!(score <= derived["max_score"].as_f64().unwrap());
}

#[test]
fn typed_severity_keeps_the_legacy_string_as_raw() {
    let t = T::new();
    let record_path = plant(&t);
    t.zb_ok(&["finding", "set", "x", "severity=medium"]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=text",
        "severity.value=medium",
    ]);
    let record = t.read_json(&record_path);
    assert_eq!(record["severity_raw"], json!("medium"));
    assert_eq!(record["severity"]["type"], json!("text"));
    assert_eq!(record["severity"]["value"], json!("medium"));
}

#[test]
fn typed_severity_replaces_the_legacy_cvss_pair() {
    let t = T::new();
    let record_path = plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        &format!("cvss_vector={}", V31),
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", V31),
    ]);
    let record = t.read_json(&record_path);
    assert_eq!(record["severity_type"], json!("text"));
    assert_eq!(record["cvss_vector"], Value::Null);
    assert_eq!(record["severity"]["type"], json!("cvss"));
}

#[test]
fn typed_severity_type_switch_prunes_old_fields() {
    let t = T::new();
    let record_path = plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", V31),
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=text",
        "severity.value=legacy",
    ]);
    let severity = t.read_json(&record_path)["severity"].clone();
    let keys: Vec<&String> = severity.as_object().unwrap().keys().collect();
    assert_eq!(keys, vec!["type", "value"]);
}

#[test]
fn typed_cvss_list_text_shows_the_computed_score() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        &format!("severity.vector={}", V31),
    ]);
    let out = t.zb_ok(&["finding", "list"]);
    let line = out.lines().next().expect("one list line");
    assert!(line.contains("9.8\tcritical"), "{}", out);
}

#[test]
fn doctor_flags_unparseable_severity_raw() {
    let t = T::new();
    let record_path = plant(&t);
    let mut record = t.read_json(&record_path);
    record["severity_raw"] =
        Value::String("High; CVSS:3.1/AV:Z/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H".to_string());
    t.write_json(&record_path, &record);
    let errors = doctor_errors(&t);
    assert!(
        errors.iter().any(|e| e.contains("severity_raw")),
        "{:?}",
        errors
    );
    record["severity_raw"] = Value::String(format!("High; {}", V31));
    t.write_json(&record_path, &record);
    let (code, out, _err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
}
