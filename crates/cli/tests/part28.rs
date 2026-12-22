mod common;
use common::*;
use serde_json::{json, Value};

const REF: &str = "hackerone/acme/x";

fn plant(t: &T) {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        REF,
        "--title",
        "Cache poisoning on the edge",
    ]);
}

fn finding(t: &T) -> Value {
    t.read_json(&t.root.join("findings/hackerone/acme/x"))
}

fn risk_of(t: &T) -> Value {
    finding(t).get("risk").cloned().unwrap_or(Value::Null)
}

fn set_rejected(t: &T, arg: &str, needle: &str) {
    let (code, _out, err) = t.run(&["finding", "set", "x", arg]);
    assert_ne!(code, 0, "{} must be rejected", arg);
    assert!(
        err.contains(needle),
        "{}: error must mention '{}': {}",
        arg,
        needle,
        err
    );
}

#[test]
fn risk_with_default_and_custom_codes_round_trips_unchanged() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "risk.level=medium",
        r#"risk.reasons={"duplicate-likely":"same sink as report 1234","misconfig-precondition":"requires an explicit empty-key configuration","agent-named-factor":"no policy row for this asset"}"#,
        "risk.note=Overall: likely paid at Medium.",
    ]);
    let expected = json!({
        "level": "medium",
        "reasons": {
            "duplicate-likely": "same sink as report 1234",
            "misconfig-precondition": "requires an explicit empty-key configuration",
            "agent-named-factor": "no policy row for this asset"
        },
        "note": "Overall: likely paid at Medium."
    });
    assert_eq!(
        risk_of(&t),
        expected,
        "stored finding record keeps the risk object"
    );

    let shown: Value = serde_json::from_str(&t.zb_ok(&["finding", "show", "x"])).unwrap();
    assert_eq!(
        shown["risk"], expected,
        "finding show prints the risk object"
    );

    let listed: Value = serde_json::from_str(&t.zb_ok(&["finding", "list", "--json"])).unwrap();
    assert_eq!(listed[0]["risk"], expected, "finding list --json prints it");
}

#[test]
fn dotted_risk_updates_merge_and_the_last_code_note_wins() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "risk.level=low",
        r#"risk.reasons={"archived-repo":"last commit 2019"}"#,
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "risk.level=high",
        "risk.reasons.complex-chain=chain spans three services",
        "risk.reasons.archived-repo=repository archived in 2020",
    ]);
    let risk = risk_of(&t);
    assert_eq!(risk["level"], json!("high"));
    assert_eq!(
        risk["reasons"],
        json!({
            "archived-repo": "repository archived in 2020",
            "complex-chain": "chain spans three services"
        })
    );
}

#[test]
fn every_allowed_risk_level_is_accepted() {
    let t = T::new();
    plant(&t);
    for level in ["low", "medium", "high"] {
        t.zb_ok(&["finding", "set", "x", &format!("risk.level={}", level)]);
        assert_eq!(risk_of(&t)["level"], json!(level));
    }
}

#[test]
fn risk_level_outside_the_enum_is_rejected() {
    let t = T::new();
    plant(&t);
    set_rejected(&t, "risk.level=critical", "risk.level");
    assert_eq!(risk_of(&t), Value::Null, "a rejected set writes nothing");
}

#[test]
fn risk_reasons_must_be_an_object_of_non_empty_strings() {
    let t = T::new();
    plant(&t);
    set_rejected(&t, "risk.reasons=[]", "risk.reasons must be an object");
    set_rejected(
        &t,
        r#"risk.reasons={"duplicate-likely":""}"#,
        "non-empty string",
    );
    set_rejected(
        &t,
        r#"risk.reasons={"duplicate-likely":7}"#,
        "non-empty string",
    );
}

#[test]
fn risk_rejects_unknown_keys() {
    let t = T::new();
    plant(&t);
    set_rejected(&t, "risk.mitigation=patch the parser", "unknown key");
}

#[test]
fn risk_null_clears_the_block() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&["finding", "set", "x", "risk.level=low"]);
    t.zb_ok(&["finding", "set", "x", "risk=null"]);
    assert_eq!(risk_of(&t), Value::Null);
}

#[test]
fn doctor_lists_custom_risk_codes_as_info_only() {
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        r#"risk.reasons={"duplicate-likely":"dup of 1234","agent-named-factor":"custom"}"#,
    ]);
    let (code, out, err) = t.run(&["doctor", "--json"]);
    assert_eq!(code, 0, "info never fails doctor: {}", err);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["errors"], json!([]));
    let info: Vec<&str> = report["info"]
        .as_array()
        .expect("info array")
        .iter()
        .filter_map(|entry| entry.as_str())
        .collect();
    assert!(
        info.iter().any(|line| line.contains("agent-named-factor")),
        "custom code is info: {:?}",
        info
    );
    assert!(
        !info.iter().any(|line| line.contains("duplicate-likely")),
        "default code is not info: {:?}",
        info
    );

    let (code, out, _err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "info never fails doctor in text mode either");
    assert!(
        out.lines()
            .any(|line| line.starts_with("INFO ") && line.contains("agent-named-factor")),
        "text mode prints the custom code as INFO: {}",
        out
    );
}
