mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

const ASSET: &str = "api.acme.com";

fn plant(t: &T) -> PathBuf {
    t.init();
    if !t.record_exists(&t.root.join("programs/hackerone/acme/program.json")) {
        t.program("hackerone/acme", &[]);
    }
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"max_severity\":\"critical\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "Acme API leaks session tokens",
        "--asset",
        ASSET,
    ]);
    t.root.join("findings/hackerone/acme/x")
}

fn poc_block(verdict: &str) -> Value {
    json!({
        "tier": "A",
        "verdict": verdict,
        "asset": ASSET,
        "version_digest": "acme-api 1.2.3",
        "checklist": (1..=7).map(|n| json!({"n": n, "status": "pass", "evidence": "evidence text"})).collect::<Vec<_>>(),
        "sections": {
            "scope": "scope text", "rules_sources_hashes": "rules text", "steps": "steps text",
            "observed_output": "observed text", "negative_control": "negative text", "fresh_rerun": "rerun text",
            "hashes": "hashes text", "residual_risk": "risk text", "compliance_statement": "statement text"
        },
        "evidence": [],
        "deviations": []
    })
}

fn write_review(dir: &std::path::Path, round_raw: &str, body: &str) {
    let round_dir = dir.join(".scratch/video/review").join(round_raw);
    fs::create_dir_all(&round_dir).unwrap();
    fs::write(round_dir.join("REVIEW.md"), body).unwrap();
}

fn setup_passing(t: &T) -> PathBuf {
    let dir = plant(t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "state=verified",
        &format!("poc={}", poc_block("PASS")),
    ]);
    write_review(&dir, "01", "Verdict: PASS\nFORM pin checked: abc123\n");
    dir
}

fn notify_lines(t: &T) -> Vec<String> {
    t.events_text("hackerone/acme")
        .lines()
        .filter(|l| l.contains("\"notify\""))
        .map(|l| l.to_string())
        .collect()
}

fn check(t: &T, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec!["finding", "notify-check", "x"];
    args.extend(extra);
    t.run(&args)
}

#[test]
fn notify_happy_pass_record_then_duplicate_blocks() {
    let t = T::new();
    setup_passing(&t);
    let (code, out, err) = check(&t, &[]);
    assert_eq!(code, 0, "eligible finding must pass: {} {}", out, err);
    assert!(out.contains("PASS round=1"), "prints PASS + round: {}", out);
    let (code, out, err) = check(&t, &["--round", "1"]);
    assert_eq!(code, 0, "explicit correct --round passes: {} {}", out, err);
    let (code, out, err) = t.run(&["finding", "notify-record", "x"]);
    assert_eq!(code, 0, "record must succeed: {} {}", out, err);
    assert!(out.contains("recorded"), "{}", out);
    assert_eq!(
        notify_lines(&t).len(),
        1,
        "exactly one notify event appended"
    );
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0, "recheck must block as duplicate");
    assert!(
        err.contains(
            "duplicate: a prior notify event already exists for this finding+round (round 1)"
        ),
        "{}",
        err
    );
    let (code, _o, err) = t.run(&["finding", "notify-record", "x"]);
    assert_ne!(code, 0, "second record must refuse");
    assert!(err.contains("duplicate: a prior notify event"), "{}", err);
    assert_eq!(notify_lines(&t).len(), 1, "no second event appended");
}

#[test]
fn notify_blockers_are_named() {
    // State not verified.
    let t = T::new();
    let dir = plant(&t);
    t.zb_ok(&["finding", "set", "x", &format!("poc={}", poc_block("PASS"))]);
    write_review(&dir, "01", "Verdict: PASS\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0);
    assert!(err.contains("verified"), "state blocker: {}", err);
    // PoC block absent.
    let t = T::new();
    let dir = plant(&t);
    t.zb_ok(&["finding", "set", "x", "state=verified"]);
    write_review(&dir, "01", "Verdict: PASS\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0);
    assert!(err.contains("poc"), "poc-absent blocker: {}", err);
    // PoC verdict BLOCKED.
    let t = T::new();
    let dir = plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "state=verified",
        &format!("poc={}", poc_block("BLOCKED")),
    ]);
    write_review(&dir, "01", "Verdict: PASS\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0);
    assert!(
        err.contains("poc") && err.contains("BLOCKED"),
        "poc verdict blocker: {}",
        err
    );
    // No review directory at all.
    let t = T::new();
    plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "state=verified",
        &format!("poc={}", poc_block("PASS")),
    ]);
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0);
    assert!(err.contains("video-review"), "no-review blocker: {}", err);
    // Latest round REWORK after an earlier PASS round.
    let t = T::new();
    let dir = setup_passing(&t);
    write_review(&dir, "02", "Verdict: REWORK\n1. 00:10 missing readback\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0, "latest REWORK must block");
    assert!(
        err.contains("video-review round 2 verdict is REWORK"),
        "latest-round blocker: {}",
        err
    );
    // Malformed REVIEW.md (no Verdict line).
    let t = T::new();
    let dir = plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "state=verified",
        &format!("poc={}", poc_block("PASS")),
    ]);
    write_review(&dir, "01", "Looks fine to me.\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0);
    assert!(
        err.contains("Verdict"),
        "malformed verdict blocker: {}",
        err
    );
    // --round mismatch names both values.
    let t = T::new();
    setup_passing(&t);
    let (code, _o, err) = check(&t, &["--round", "9"]);
    assert_ne!(code, 0);
    assert!(
        err.contains("--round 9") && err.contains("latest video-review round 1"),
        "round mismatch names both: {}",
        err
    );
}

fn append_event_line(t: &T, line: &str) {
    t.append_event_text("hackerone/acme", line);
}

#[test]
fn notify_roundless_legacy_event_does_not_block() {
    let t = T::new();
    setup_passing(&t);
    append_event_line(&t, "{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{},\"finding\":\"x\"}");
    let (code, out, err) = check(&t, &[]);
    assert_eq!(
        code, 0,
        "roundless legacy notify event must not block (exact-round dedup): {} {}",
        out, err
    );
    assert!(out.contains("PASS round=1"), "{}", out);
}

#[test]
fn notify_dedup_matching_rules() {
    // data.finding present but for another program: slug coincidence ignored.
    let t = T::new();
    setup_passing(&t);
    append_event_line(&t, "{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{\"finding\":\"hackerone/acme/OTHER\",\"round\":1},\"finding\":\"x\"}");
    let (code, _o, err) = check(&t, &[]);
    assert_eq!(code, 0, "other-program full ref must not block: {}", err);
    // Slug-only event (no data.finding) for the same slug+round blocks.
    let t2 = T::new();
    setup_passing(&t2);
    append_event_line(&t2, "{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{\"round\":1},\"finding\":\"x\"}");
    let (code, _o, err) = check(&t2, &[]);
    assert_ne!(code, 0, "slug-only same-round event must block");
    assert!(err.contains("duplicate: a prior notify event"), "{}", err);
    // Prior notify for an older round does not block the new latest round.
    let t3 = T::new();
    let dir3 = setup_passing(&t3);
    write_review(&dir3, "02", "Verdict: PASS\n");
    append_event_line(&t3, "{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{\"finding\":\"hackerone/acme/x\",\"round\":1},\"finding\":\"x\"}");
    let (code, out, err) = check(&t3, &[]);
    assert_eq!(
        code, 0,
        "prior-round notify must not block new round: {} {}",
        out, err
    );
    assert!(out.contains("PASS round=2"), "{}", out);
}

#[test]
fn notify_verdict_line_found_after_a_heading() {
    let t = T::new();
    let dir = plant(&t);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "state=poc_verified",
        &format!("poc={}", poc_block("PASS")),
    ]);
    write_review(
        &dir,
        "01",
        "# Round 01\n\nChecked all sections.\n\nVerdict: PASS\n",
    );
    let (code, out, err) = check(&t, &[]);
    assert_eq!(
        code, 0,
        "workflow-emitted fields must pass: poc_verified state and Verdict after a heading: {} {}",
        out, err
    );
    // Malformed verdict token blocks named.
    let t2 = T::new();
    let dir2 = plant(&t2);
    t2.zb_ok(&[
        "finding",
        "set",
        "x",
        "state=verified",
        &format!("poc={}", poc_block("PASS")),
    ]);
    write_review(&dir2, "01", "Verdict: MAYBE\n");
    let (code, _o, err) = check(&t2, &[]);
    assert_ne!(code, 0);
    assert!(
        err.contains("malformed") && err.contains("MAYBE"),
        "malformed token blocker: {}",
        err
    );
}

#[test]
fn notify_record_sent_recovers_an_already_sent_ping() {
    let t = T::new();
    let dir = plant(&t);
    write_review(&dir, "01", "Verdict: REWORK\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0, "the gate still blocks the normal path: {}", err);
    let (code, out, err) = t.run(&["finding", "notify-record", "x", "--sent"]);
    assert_eq!(
        code, 0,
        "--sent records an already-sent ping: {} {}",
        out, err
    );
    assert_eq!(notify_lines(&t).len(), 1, "one notify event appended");
    let (code, _o, err) = t.run(&["finding", "notify-record", "x", "--sent"]);
    assert_ne!(code, 0, "--sent never records the same round twice");
    assert!(err.contains("duplicate"), "{}", err);
    assert_eq!(notify_lines(&t).len(), 1);
    // An explicit round works with no review directory at all.
    let t2 = T::new();
    plant(&t2);
    let (code, out, err) = t2.run(&["finding", "notify-record", "x", "--sent", "--round", "3"]);
    assert_eq!(
        code, 0,
        "explicit round without a review dir: {} {}",
        out, err
    );
    // ...but --sent with no round and no review dir refuses.
    let t3 = T::new();
    plant(&t3);
    let (code, _o, err) = t3.run(&["finding", "notify-record", "x", "--sent"]);
    assert_ne!(code, 0);
    assert!(err.contains("--round"), "{}", err);
}

#[test]
fn notify_invalid_round_dirs_block() {
    // Overflowing numeric dir must not silently fall back to round 01 PASS.
    let t = T::new();
    let dir = setup_passing(&t);
    write_review(&dir, "99999999999999999999999999", "Verdict: PASS\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0, "overflow round dir must block");
    assert!(
        err.contains("invalid round dir") && err.contains("99999999999999999999999999"),
        "{}",
        err
    );
    // Round 00 is invalid (rounds start at 1).
    let t = T::new();
    let dir = setup_passing(&t);
    write_review(&dir, "00", "Verdict: PASS\n");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0, "round 00 dir must block");
    assert!(
        err.contains("invalid round dir") && err.contains("'00'"),
        "{}",
        err
    );
    // Symlinked round dir blocks named, not skipped.
    let t = T::new();
    let dir = setup_passing(&t);
    let outside = t.tmp.join("outside-round");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("REVIEW.md"), "Verdict: PASS\n").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join(".scratch/video/review/02")).unwrap();
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0, "symlinked round dir must block");
    assert!(err.contains("symlink") && err.contains("'02'"), "{}", err);
}

#[test]
fn notify_missing_program_record_blocks_both() {
    let t = T::new();
    setup_passing(&t);
    let program_file = t.root.join("programs/hackerone/acme/program.json");
    t.remove_record(&program_file);
    let events_before = t.events_text("hackerone/acme");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0, "check must block when program.json is missing");
    assert!(err.contains("program record not found"), "{}", err);
    let (code, _o, err) = t.run(&["finding", "notify-record", "x"]);
    assert_ne!(code, 0, "record must agree with check");
    assert!(err.contains("program record not found"), "{}", err);
    assert_eq!(
        t.events_text("hackerone/acme"),
        events_before,
        "no event appended"
    );
}
#[test]
fn notify_events_in_other_program_file_do_not_count() {
    let t = T::new();
    setup_passing(&t);
    t.append_event_text("hackerone/other", "{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{\"finding\":\"hackerone/acme/x\",\"round\":1},\"finding\":\"x\"}");
    let (code, out, err) = check(&t, &[]);
    assert_eq!(
        code, 0,
        "notify event in another program file must not block: {} {}",
        out, err
    );
}

#[test]
fn notify_check_is_read_only() {
    let t = T::new();
    setup_passing(&t);
    let before = t.events_text("hackerone/acme");
    let (code, _o, _e) = check(&t, &[]);
    assert_eq!(code, 0);
    assert_eq!(
        t.events_text("hackerone/acme"),
        before,
        "check must not modify the events file"
    );
    assert!(notify_lines(&t).is_empty(), "check appends no notify event");
    // With an existing events file: bytes unchanged after check.
    let t2 = T::new();
    setup_passing(&t2);
    t2.zb_ok(&["finding", "notify-record", "x"]);
    let before = t2.events_text("hackerone/acme");
    let _ = check(&t2, &[]);
    assert_eq!(
        t2.events_text("hackerone/acme"),
        before,
        "check leaves events byte-identical"
    );
}
#[test]
fn notify_round_parse_variants_block() {
    let cases: Vec<(Value, bool)> = vec![
        (json!("1"), true),
        (json!(1.0), true),
        (json!(1.5), true),
        (json!("x"), true),
        (json!(true), true),
        (json!({"r": 1}), true),
        (json!(2), false),
        (json!("2"), false),
    ];
    for (round_value, should_block) in cases {
        let t = T::new();
        setup_passing(&t);
        let line = format!(
            "{{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{{\"finding\":\"hackerone/acme/x\",\"round\":{}}},\"finding\":\"x\"}}",
            round_value
        );
        append_event_line(&t, &line);
        let (code, _out, err) = check(&t, &[]);
        if should_block {
            assert_ne!(code, 0, "round {} must block", round_value);
            assert!(
                err.contains("duplicate:"),
                "round {} blocker: {}",
                round_value,
                err
            );
        } else {
            assert_eq!(
                code, 0,
                "round {} vs latest 1 must pass: {}",
                round_value, err
            );
        }
    }
    // Unparseable rounds are named as such.
    let t = T::new();
    setup_passing(&t);
    append_event_line(&t, "{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{\"finding\":\"hackerone/acme/x\",\"round\":1.5},\"finding\":\"x\"}");
    let (code, _o, err) = check(&t, &[]);
    assert_ne!(code, 0);
    assert!(err.contains("unparseable"), "unparseable named: {}", err);
}

#[test]
fn notify_data_finding_precedence() {
    // data.finding present but non-string: slug clause does not apply.
    let t = T::new();
    setup_passing(&t);
    append_event_line(&t, "{\"ts\":\"2026-01-01T00:00:00Z\",\"event\":\"notify\",\"actor\":\"tester\",\"data\":{\"finding\":123,\"round\":1},\"finding\":\"x\"}");
    let (code, _o, err) = check(&t, &[]);
    assert_eq!(
        code, 0,
        "non-string data.finding ignores slug match: {}",
        err
    );
}
