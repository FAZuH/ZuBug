mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::sync::{Arc, Mutex};

#[test]
fn test_doctor_clean_on_fresh_import() {
    let t = T::new();
    t.init();
    let fixture = t.tmp.join("policies");
    write_policy_fixture(&t, &fixture);
    t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(out.contains("doctor: 0 errors"), "{}", out);
}

#[test]
fn test_doctor_policy_scan_exemption_is_only_program_snapshots() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let directory = t.root.join("programs/hackerone/acme");
    t.write_text(
        &directory.join("policy.md"),
        &format!("token: ghp_{}\n", "a".repeat(36)),
    );
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    let scratch = t.root.join("findings/hackerone/acme/x/.scratch");
    fs::create_dir_all(&scratch).unwrap();
    t.write_text(
        &scratch.join("policy.md"),
        &format!("token: ghp_{}\n", "b".repeat(36)),
    );
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains(".scratch/policy.md"), "{}", out);
    assert!(out.contains("secret-looking value"), "{}", out);
}

#[test]
fn test_doctor_catches_planted_problems() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.write_json(
        &t.root.join("platforms/evil.json"),
        &json!({"id": "evil", "name": "Evil", "password": "hunter2"}),
    );
    t.write_text(
        &t.root.join("programs/hackerone/acme/NOTES.md"),
        &format!("token: ghp_{}\n", "a".repeat(36)),
    );
    t.zb_ok(&["program", "set", "acme", "vendor=missing"]);
    t.append_event_text("hackerone/acme", "this is not json");
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("secret-looking key"), "{}", out);
    assert!(out.contains("secret-looking value"), "{}", out);
    assert!(out.contains("dangling ref: program.vendor"), "{}", out);
    assert!(out.contains("invalid JSONL"), "{}", out);
    let (code, out, _e) = t.run(&["doctor", "--json"]);
    assert_eq!(code, 1);
    let payload: Value = serde_json::from_str(&out).unwrap();
    let errs: Vec<String> = payload["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect();
    assert!(errs.iter().any(|e| e.contains("secret-looking key")));
    assert!(errs.iter().any(|e| e.contains("invalid JSONL")));
}

#[test]
fn test_doctor_broken_symlink_and_finding_extra_entries() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    symlink(
        directory.join(".scratch/missing.mp4"),
        directory.join("POC.mp4"),
    )
    .unwrap();
    t.write_text(&directory.join("junk.txt"), "junk");
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("broken symlink"), "{}", out);
    assert!(out.contains("unexpected entry"), "{}", out);
}

#[test]
fn test_doctor_policy_frontmatter_sha_mismatch_is_error() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let directory = t.root.join("programs/hackerone/acme");
    t.write_text(
        &directory.join("policy.md"),
        &format!(
            "---\nsource: test\nsha256: {}\n---\n\n# Policy\nBe nice.\n",
            "0".repeat(64)
        ),
    );
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("frontmatter sha256 does not match"), "{}", out);
}

#[test]
fn test_doctor_missing_store_is_an_error() {
    let t = T::new();
    let (code, out, _e) = t.run_no_root(&["doctor"]);
    // cwd is tmp/home-parent? run_no_root cwd defaults to tmp; marker walk finds none within tmp ancestors up to repo (no .zubug) so default home store missing.
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("does not exist"), "{}", out);
}

#[test]
fn test_doctor_workspace_marker_is_not_a_store() {
    let t = T::new();
    let workspace = t.tmp.join("ws");
    fs::create_dir_all(&workspace).unwrap();
    t.write_text(
        &workspace.join(".zubug"),
        &json!({"role": "workspace", "store": t.root.display().to_string()}).to_string(),
    );
    let ws_s = workspace.display().to_string();
    let (code, out, _e) = t.run_no_root(&["doctor", "--root", &ws_s]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("workspace marker"), "{}", out);
}

#[test]
fn test_doctor_empty_workspace_store_field_is_an_error() {
    let t = T::new();
    t.init();
    let workspace = t.tmp.join("ws");
    fs::create_dir_all(&workspace).unwrap();
    t.write_text(
        &workspace.join(".zubug"),
        &json!({"role": "workspace", "store": ""}).to_string(),
    );
    let config = json!({"workspace": workspace.display().to_string(), "payout_gate": null, "installed": null, "releases": []});
    t.write_text(&t.root.join("config.json"), &config.to_string());
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("store is empty"), "{}", out);
}

#[test]
fn test_secret_set_refuses_secret_keys_and_values() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let path = t.root.join("programs/hackerone/acme/program.json");
    let before = t.read_record(&path);
    let (code, _o, err) = t.run(&["program", "set", "acme", "api_token=abc"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("secret"), "{}", err);
    assert_eq!(t.read_record(&path), before);
    assert!(t.events_text("hackerone/acme").is_empty());
    let (code, _o, _e) = t.run(&[
        "program",
        "set",
        "acme",
        &format!("notes=ghp_{}", "b".repeat(36)),
    ]);
    assert_eq!(code, 1);
    assert_eq!(t.read_record(&path), before);
}

#[test]
fn test_secret_key_prefixes_inside_words_are_not_secrets() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for text in [
        "helpdesk-web-widget-scheme-check",
        "A risk-assessment of the helpdesk-integration flow.",
        "desk_test_environment",
        "walkthroughs_overview",
        "mygithub_pat_rotation",
        "SLOVAKIAREGIONALOFFICES01",
        "foxoxb-testing",
    ] {
        t.zb_ok(&["program", "set", "acme", &format!("notes={}", text)]);
    }
    t.write_text(
        &t.root.join("programs/hackerone/acme/NOTES.md"),
        "See helpdesk-web-widget-scheme-check.\n",
    );
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
}

#[test]
fn test_secret_key_shaped_values_are_refused_at_token_boundaries() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let path = t.root.join("programs/hackerone/acme/program.json");
    let before = t.read_record(&path);
    let body = "a1B2c3D4".repeat(5);
    let cases = vec![
        format!("sk-{}", body),
        format!("sk-proj-{}", body),
        format!("sk_live_{}", body),
        format!("sk_test_{}", body),
        format!("key=sk-{}", body),
        format!("STRIPE_KEY_sk_live_{}", body),
        format!("url?k%3Dsk-{}", body),
        format!("line one\\nsk-{}", body),
        format!("\\u003dsk-{}", body),
        format!("ghp_{}", body),
        format!("github_pat_{}", body),
        format!("AKIA{}", "ABCD2345".repeat(2)),
        format!("xoxb-{}", body),
    ];
    for text in cases {
        let (code, _o, err) = t.run(&["program", "set", "acme", &format!("notes={}", text)]);
        assert_eq!(code, 1, "{}: {}", &text[..text.len().min(14)], err);
        assert!(err.contains("secret-looking value"), "{}", err);
        assert_eq!(t.read_record(&path), before);
    }
}

struct ExemptFixture {
    t: T,
    directory: std::path::PathBuf,
    evidence: std::path::PathBuf,
}

fn exempt_setup() -> ExemptFixture {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let evidence = directory.join(".scratch/evidence");
    fs::create_dir_all(&evidence).unwrap();
    ExemptFixture {
        t,
        directory,
        evidence,
    }
}

const EXEMPT_BODY: &str = "{\"sessionId\": \"lab-run-1\", \"password\": \"NOT-A-REAL-PASSWORD\"}";

fn exemption(name: &str, text: &str) -> Value {
    json!({"path": format!(".scratch/evidence/{}", name), "sha256": sha256_hex(text.as_bytes()), "reason": "synthetic lab values"})
}

fn exempt(f: &ExemptFixture, entries: &[Value]) {
    let arg = format!("scan_exempt={}", Value::Array(entries.to_vec()));
    f.t.zb_ok(&["finding", "set", "x", &arg]);
}

#[test]
fn test_scan_exempt_matching_hash_silences_key_name_hits() {
    let f = exempt_setup();
    f.t.write_text(&f.evidence.join("run.json"), EXEMPT_BODY);
    f.t.write_text(&f.evidence.join("run.jsonl"), &format!("{}\n", EXEMPT_BODY));
    exempt(
        &f,
        &[
            exemption("run.json", EXEMPT_BODY),
            exemption("run.jsonl", &format!("{}\n", EXEMPT_BODY)),
        ],
    );
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    assert!(!out.contains("secret-looking"), "{}", out);
}

#[test]
fn test_scan_exempt_covers_only_the_named_file() {
    let f = exempt_setup();
    f.t.write_text(&f.evidence.join("run.json"), EXEMPT_BODY);
    f.t.write_text(&f.evidence.join("other.json"), EXEMPT_BODY);
    exempt(&f, &[exemption("run.json", EXEMPT_BODY)]);
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("other.json: secret-looking key"), "{}", out);
    assert!(!out.contains("run.json: secret-looking key"), "{}", out);
}

#[test]
fn test_scan_exempt_value_patterns_still_apply_to_an_exempt_file() {
    let jwt = [
        format!("eyJ{}", "a1B2c3D4".repeat(2)),
        format!("eyJ{}", "a1B2c3D4".repeat(2)),
        "a1B2c3D4".repeat(2),
    ]
    .join(".");
    for value in [
        format!("ghp_{}", "a1B2c3D4".repeat(5)),
        "-----BEGIN RSA PRIVATE KEY-----".to_string(),
        jwt,
    ] {
        let f = exempt_setup();
        let text = json!({"password": value}).to_string();
        f.t.write_text(&f.evidence.join("run.json"), &text);
        exempt(&f, &[exemption("run.json", &text)]);
        let (code, out, _e) = f.t.run(&["doctor"]);
        assert_eq!(code, 1, "{}", out);
        assert!(out.contains("secret-looking value at password"), "{}", out);
        assert!(!out.contains("secret-looking key"), "{}", out);
    }
}

#[test]
fn test_scan_exempt_changed_file_is_flagged_again_as_stale() {
    let f = exempt_setup();
    f.t.write_text(&f.evidence.join("run.json"), EXEMPT_BODY);
    exempt(&f, &[exemption("run.json", EXEMPT_BODY)]);
    f.t.write_text(&f.evidence.join("run.json"), &format!("{}\n", EXEMPT_BODY));
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("run.json: secret-looking key"), "{}", out);
    assert!(out.contains("run.json: stale scan_exempt"), "{}", out);
}

#[test]
fn test_scan_exempt_malformed_exemptions_are_refused() {
    let f = exempt_setup();
    let good = exemption("run.json", EXEMPT_BODY);
    let path = f.directory;
    let before = f.t.read_record(&path);
    let mut no_reason = good.as_object().unwrap().clone();
    no_reason.remove("reason");
    let mut blank_reason = good.clone();
    blank_reason["reason"] = json!("  ");
    let mut outside = good.clone();
    outside["path"] = json!("NOTES.md");
    let mut traversal = good.clone();
    traversal["path"] = json!(".scratch/../finding.json");
    let mut absolute = good.clone();
    absolute["path"] = json!("/.scratch/run.json");
    let mut bad_hash = good.clone();
    bad_hash["sha256"] = json!("abc");
    let mut unknown = good.clone();
    unknown["glob"] = json!("*");
    let cases: Vec<Value> = vec![
        good.clone(),
        Value::Array(vec![Value::Object(no_reason)]),
        Value::Array(vec![blank_reason]),
        Value::Array(vec![outside]),
        Value::Array(vec![traversal]),
        Value::Array(vec![absolute]),
        Value::Array(vec![bad_hash]),
        Value::Array(vec![unknown]),
        Value::Array(vec![good.clone(), good.clone()]),
    ];
    for value in cases {
        let (code, _o, err) =
            f.t.run(&["finding", "set", "x", &format!("scan_exempt={}", value)]);
        assert_eq!(code, 1, "{}", err);
        assert!(err.contains("scan_exempt"), "{}", err);
        assert_eq!(f.t.read_record(&path), before);
    }
}

fn import_with_exemption(t: &T, entry: Value) -> (i32, String, String) {
    let source = t.tmp.join("run.json");
    t.write_text(&source, EXEMPT_BODY);
    let line = json!({
        "kind": "finding",
        "record": {"id": "y", "program": "hackerone/acme", "title": "Y", "state": "provisional", "scan_exempt": [entry]},
        "files": {".scratch/evidence/run.json": source.display().to_string()},
    });
    let records = t.tmp.join("records.jsonl");
    t.write_text(&records, &format!("{}\n", line));
    t.run(&["import", "records", records.to_str().unwrap()])
}

#[test]
fn test_scan_exempt_import_keeps_the_exemption_for_the_files_it_copies() {
    let f = exempt_setup();
    let (code, _o, err) = import_with_exemption(&f.t, exemption("run.json", EXEMPT_BODY));
    assert_eq!(code, 0, "{}", err);
    assert!(!err.contains("stale"), "{}", err);
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
}

#[test]
fn test_scan_exempt_import_warns_when_the_exemption_hash_is_stale() {
    let f = exempt_setup();
    let mut entry = exemption("run.json", EXEMPT_BODY);
    entry["sha256"] = json!("0".repeat(64));
    let (code, _o, err) = import_with_exemption(&f.t, entry);
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("WARN line 1: stale scan_exempt"), "{}", err);
}

struct UnparsedFixture {
    t: T,
    scratch: std::path::PathBuf,
}

fn unparsed_setup() -> UnparsedFixture {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let scratch = t.root.join("findings/hackerone/acme/x/.scratch");
    UnparsedFixture { t, scratch }
}

#[test]
fn test_unparsed_evidence_is_a_warning() {
    let f = unparsed_setup();
    f.t.write_text(&f.scratch.join("run.json"), "{}\nALL ASSERTIONS PASSED\n");
    f.t.write_text(&f.scratch.join("run.jsonl"), "{}\ndone\n");
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    assert!(
        out.contains("WARN findings/hackerone/acme/x/.scratch/run.json: not valid JSON"),
        "{}",
        out
    );
    assert!(
        out.contains("WARN findings/hackerone/acme/x/.scratch/run.jsonl: invalid JSONL line(s) 2;"),
        "{}",
        out
    );
}

#[test]
fn test_unparsed_evidence_is_still_scanned_for_values() {
    let f = unparsed_setup();
    for name in ["run.json", "run.jsonl"] {
        f.t.write_text(
            &f.scratch.join(name),
            &format!("log ghp_{}\n", "a1B2c3D4".repeat(5)),
        );
    }
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(
        out.contains("ERROR findings/hackerone/acme/x/.scratch/run.json: secret-looking value"),
        "{}",
        out
    );
    assert!(
        out.contains("ERROR findings/hackerone/acme/x/.scratch/run.jsonl:1: secret-looking value"),
        "{}",
        out
    );
}

#[test]
fn test_unparsed_parsing_lines_of_a_broken_jsonl_keep_key_checks() {
    let f = unparsed_setup();
    f.t.write_text(
        &f.scratch.join("run.jsonl"),
        "starting\n{\"password\": \"NOT-A-REAL-PASSWORD\"}\ndone\n",
    );
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(
        out.contains("run.jsonl:2: secret-looking key: password"),
        "{}",
        out
    );
    assert_eq!(
        out.matches("run.jsonl: invalid JSONL line(s) 1, 3; scanned as text")
            .count(),
        1,
        "{}",
        out
    );
}

#[test]
fn test_unparsed_json_outside_scratch_stays_an_error() {
    let f = unparsed_setup();
    f.t.write_text(
        &f.t.root.join("programs/hackerone/acme/extra.json"),
        "{}\nx\n",
    );
    let (code, out, _e) = f.t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("extra.json: invalid JSON"), "{}", out);
}

#[test]
fn test_unparsed_import_warns_about_unparsed_evidence_and_copies_it() {
    let f = unparsed_setup();
    let source = f.t.tmp.join("run.json");
    f.t.write_text(&source, "{}\nALL ASSERTIONS PASSED\n");
    let line = json!({
        "kind": "finding",
        "record": {"id": "y", "program": "hackerone/acme", "title": "Y", "state": "provisional"},
        "files": {".scratch/run.json": source.display().to_string()},
    });
    let records = f.t.tmp.join("records.jsonl");
    f.t.write_text(&records, &format!("{}\n", line));
    let (code, _o, err) = f.t.run(&["import", "records", records.to_str().unwrap()]);
    assert_eq!(code, 0, "{}", err);
    assert!(
        err.contains("WARN line 1: .scratch/run.json: not valid JSON"),
        "{}",
        err
    );
    assert!(f
        .t
        .root
        .join("findings/hackerone/acme/y/.scratch/run.json")
        .is_file());
}

struct MaskingFixture {
    t: T,
}

fn masking_setup() -> MaskingFixture {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    MaskingFixture { t }
}

fn assert_masked(output: &str, key: &str, body: &str) {
    assert!(output.contains("ghp_... (44 chars)"), "{}", output);
    assert!(!output.contains(&key[..5]), "{}", output);
    assert!(!output.contains(&body[..5]), "{}", output);
}

#[test]
fn test_secret_masking_write_refusals_never_show_the_key() {
    let f = masking_setup();
    let body = "a1B2c3D4".repeat(5);
    let key = format!("ghp_{}", body);
    for args in [
        vec!["program", "set", "acme", &format!("notes={}", key)],
        vec!["finding", "set", "x", &format!("state={}", key)],
    ] {
        let (code, out, err) = f.t.run(&args);
        assert_eq!(code, 1, "{}", err);
        assert_masked(&format!("{}{}", out, err), &key, &body);
    }
}

#[test]
fn test_secret_masking_import_refusals_never_show_the_key() {
    let f = masking_setup();
    let body = "a1B2c3D4".repeat(5);
    let key = format!("ghp_{}", body);
    let source = f.t.tmp.join("notes.md");
    f.t.write_text(&source, &format!("{}\n", key));
    let line = json!({
        "kind": "program",
        "record": {"platform": "hackerone", "handle": "bravo", "state": key.as_str()},
        "files": {"notes.md": source.display().to_string()},
    });
    let records = f.t.tmp.join("records.jsonl");
    f.t.write_text(&records, &format!("{}\n", line));
    for flags in [&[][..], &["--json"][..]] {
        let mut args: Vec<&str> = vec!["import", "records", records.to_str().unwrap()];
        args.extend(flags);
        let (code, out, err) = f.t.run(&args);
        assert_eq!(code, 1, "{}", err);
        assert_masked(&format!("{}{}", out, err), &key, &body);
    }
}

#[test]
fn test_secret_masking_doctor_never_shows_the_key() {
    let f = masking_setup();
    let body = "a1B2c3D4".repeat(5);
    let key = format!("ghp_{}", body);
    let directory = f.t.root.join("findings/hackerone/acme/x");
    f.t.write_text(&directory.join("NOTES.md"), &format!("{}\n", key));
    f.t.write_text(
        &directory.join(".scratch/run.json"),
        &json!({key.as_str(): json!({"v": key.as_str()})}).to_string(),
    );
    for flags in [&[][..], &["--json"][..]] {
        let mut args: Vec<&str> = vec!["doctor"];
        args.extend(flags);
        let (code, out, err) = f.t.run(&args);
        assert_eq!(code, 1, "{}", out);
        assert_masked(&format!("{}{}", out, err), &key, &body);
    }
}

const ECHO_LINE: &str = "MIIEvQIBADANBgkqMIIEvQIBADANBgkqMIIEvQIBADANBgkqMIIEvQIBADANBgkq";

fn echo_pem() -> String {
    format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
        ECHO_LINE
    )
}

fn assert_body_hidden(output: &str) {
    assert!(!output.contains(&ECHO_LINE[..5]), "body leaked: {}", output);
}

#[test]
fn test_echoed_command_errors_never_show_the_pasted_body() {
    let f = masking_setup();
    let pem = echo_pem();
    let body = format!("{}\n{}", ECHO_LINE, ECHO_LINE);
    for value in [pem.clone(), body.clone()] {
        let cases: Vec<Vec<String>> = vec![
            vec![
                "finding".into(),
                "set".into(),
                "x".into(),
                format!("state={}", value),
            ],
            vec![
                "program".into(),
                "set".into(),
                "acme".into(),
                format!("state={}", value),
            ],
            vec![
                "program".into(),
                "set".into(),
                "acme".into(),
                format!("scope={}", value),
            ],
            vec!["program".into(), "set".into(), "acme".into(), value.clone()],
            vec!["finding".into(), "show".into(), value.clone()],
            vec!["program".into(), "show".into(), value.clone()],
            vec![
                "program".into(),
                "show".into(),
                format!("hackerone/{}", value),
            ],
            vec![
                "hunt".into(),
                "add".into(),
                "lane".into(),
                "--date".into(),
                value.clone(),
            ],
            vec!["hunt".into(), "add".into(), value.clone()],
            vec!["status".into(), "--since".into(), value.clone()],
            vec!["config".into(), "set".into(), format!("{}=1", value)],
            vec![
                "ledger".into(),
                "add".into(),
                "--target".into(),
                "acme/api".into(),
                "--verdict".into(),
                value.clone(),
            ],
            vec![
                "gate".into(),
                "check".into(),
                "acme".into(),
                "--max-age-days".into(),
                value.clone(),
            ],
            vec![
                "program".into(),
                "list".into(),
                "--state".into(),
                "open".into(),
                value.clone(),
            ],
            vec![value.clone()],
            vec![
                "policy".into(),
                "fetch".into(),
                "acme".into(),
                "--url".into(),
                value.clone(),
            ],
        ];
        for args in cases {
            let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (code, out, err) = f.t.run(&refs);
            assert_ne!(code, 0, "{:?}", &args[..args.len().min(2)]);
            assert_body_hidden(&format!("{}{}", out, err));
        }
    }
}

#[test]
fn test_echoed_import_errors_never_show_the_pasted_body() {
    let f = masking_setup();
    let pem = echo_pem();
    let finding =
        json!({"id": "y", "program": "hackerone/acme", "title": "Y", "state": "provisional"});
    let mut entries: Vec<Value> = vec![];
    entries.push(json!({"kind": pem.as_str(), "record": finding.clone()}));
    let mut line_key = json!({"kind": "finding", "record": finding.clone()});
    line_key
        .as_object_mut()
        .unwrap()
        .insert(pem.clone(), json!(1));
    entries.push(line_key);
    let mut enum_finding = finding.clone();
    enum_finding["state"] = json!(pem.as_str());
    entries.push(json!({"kind": "finding", "record": enum_finding}));
    let mut legacy_finding = finding.clone();
    legacy_finding["legacy"] = json!({"path": "old/y", "date_source": pem.as_str()});
    entries.push(json!({"kind": "finding", "record": legacy_finding}));
    let mut prog_finding = finding.clone();
    prog_finding["program"] = json!(pem.as_str());
    entries.push(json!({"kind": "finding", "record": prog_finding}));
    let mut hunt_finding = finding.clone();
    hunt_finding["hunt"] = json!(pem.as_str());
    entries.push(json!({"kind": "finding", "record": hunt_finding}));
    let mut id_finding = finding.clone();
    id_finding["id"] = json!(pem.as_str());
    entries.push(json!({"kind": "finding", "record": id_finding}));
    entries
        .push(json!({"kind": "finding", "record": finding.clone(), "files": {pem.as_str(): "a"}}));
    entries.push(
        json!({"kind": "finding", "record": finding.clone(), "files": {"NOTES.md": pem.as_str()}}),
    );
    for entry in entries {
        let records = f.t.tmp.join("records.jsonl");
        f.t.write_text(&records, &format!("{}\n", entry));
        for flags in [&[][..], &["--json"][..]] {
            let mut args: Vec<&str> = vec!["import", "records", records.to_str().unwrap()];
            args.extend(flags);
            let (code, out, err) = f.t.run(&args);
            assert_eq!(code, 1, "{}", err);
            assert_body_hidden(&format!("{}{}", out, err));
        }
    }
}

#[test]
fn test_echoed_import_conflicts_never_show_the_pasted_body() {
    let f = masking_setup();
    let target = format!("{}\n{}", ECHO_LINE, ECHO_LINE);
    let row = json!({"ts": "2025-01-01T00:00:00Z", "target": target.as_str(), "verdict": "rejected", "ref": "r1"});
    let records = f.t.tmp.join("records.jsonl");
    f.t.write_text(
        &records,
        &format!("{}\n", json!({"kind": "ledger", "record": row})),
    );
    f.t.run(&["import", "records", records.to_str().unwrap()]);
    let mut changed = row.clone();
    changed["reason"] = json!("changed");
    f.t.write_text(
        &records,
        &format!("{}\n", json!({"kind": "ledger", "record": changed})),
    );
    let (code, out, err) = f.t.run(&["import", "records", records.to_str().unwrap()]);
    assert_eq!(code, 1, "{}", err);
    let combined = format!("{}{}", out, err);
    assert!(combined.contains("differs"), "{}", combined);
    assert_body_hidden(&combined);
}

#[test]
fn test_echoed_doctor_never_shows_a_pasted_body_from_a_file() {
    let f = masking_setup();
    let pem = echo_pem();
    let finding_path = f.t.root.join("findings/hackerone/acme/x");
    let mut record = f.t.read_json(&finding_path);
    record["state"] = json!(pem.as_str());
    record["hunt"] = json!(pem.as_str());
    f.t.write_json(&finding_path, &record);
    f.t.write_json(
        &f.t.root.join("vendors/acme.json"),
        &json!({"id": "acme", "name": "Acme", "programs": [pem.as_str()]}),
    );
    let program_path = f.t.root.join("programs/hackerone/acme/program.json");
    let mut program = f.t.read_json(&program_path);
    program["vendor"] = json!(pem.as_str());
    program["policy"] = json!({"fetched_at": pem.as_str()});
    f.t.write_json(&program_path, &program);
    f.t.write_text(
        &f.t.root.join("ledger.jsonl"),
        &format!(
            "{}\n",
            json!({"ts": "t", "target": "a", "verdict": pem.as_str()})
        ),
    );
    f.t.write_text(
        &f.t.root.join(".zubug"),
        &json!({"role": pem.as_str()}).to_string(),
    );
    let (code, out, err) = f.t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    let combined = format!("{}{}", out, err);
    assert!(combined.contains("bad enum"), "{}", combined);
    assert_body_hidden(&combined);
}

fn spawn_policy_stub() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let agents: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let agents2 = agents.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut buf: Vec<u8> = vec![];
            let mut chunk = [0u8; 4096];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let text = String::from_utf8_lossy(&buf).to_string();
            let mut ua = String::new();
            let mut path = String::new();
            for line in text.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("user-agent") {
                        ua = v.trim().to_string();
                    }
                }
                if line.starts_with("GET ") {
                    path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                }
            }
            agents2.lock().unwrap().push(ua);
            let (status, body): (&str, Vec<u8>) = if path == "/policy" {
                ("200 OK", b"<html><head><style>p{color:red}</style></head><body><h1>Acme Policy</h1><p>Only test accounts.</p><script>alert(1)</script></body></html>".to_vec())
            } else if path == "/empty" {
                ("200 OK", b"<html><body><script>load()</script></body></html>".to_vec())
            } else if path == "/title-only" {
                ("200 OK", b"<html><head><title>Just a moment...</title></head><body><div id=\"root\"></div><script>boot()</script></body></html>".to_vec())
            } else if path == "/noscript-only" {
                ("200 OK", b"<html><body><noscript>Enable JavaScript and cookies to continue</noscript><div id=\"root\"></div></body></html>".to_vec())
            } else if path == "/blank" {
                ("200 OK", b" \n\t ".to_vec())
            } else if path == "/login" {
                let filler = "Sign in to continue to your account. ".repeat(10);
                ("200 OK", format!("<html><body><p>{}</p><input type=\"password\" name=\"pw\"></body></html>", filler).into_bytes())
            } else if path == "/long" {
                let filler = "Test only your own accounts. ".repeat(20);
                ("200 OK", format!("<html><body><p>{}</p></body></html>", filler).into_bytes())
            } else if path == "/v1/engagements" {
                ("200 OK", br#"{"data":[{"id":"1","code":"acme"},{"id":"2","code":"empty"}]}"#.to_vec())
            } else if path == "/v1/engagements/1/scope" {
                ("200 OK", br#"{"in_scope":[{"value":"api.example.com","target_group_name":"Core"}],"out_of_scope":[]}"#.to_vec())
            } else if path == "/v1/engagements/2/scope" {
                ("200 OK", br#"{"in_scope":[],"out_of_scope":[]}"#.to_vec())
            } else if path == "/v1/engagements/2/brief" {
                ("200 OK", br#"{}"#.to_vec())
            } else if path == "/v1/engagements/1/brief" {
                let filler = "Only test accounts you own. ".repeat(20);
                ("200 OK", format!("{{\"description\":\"{}\"}}", filler).into_bytes())
            } else {
                ("404 Not Found", b"not found".to_vec())
            };
            let head = format!("HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", status, body.len());
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
    (format!("http://127.0.0.1:{}", port), agents)
}

#[test]
fn test_policy_fetch_with_url_then_failure_keeps_snapshot() {
    let t = T::new();
    let (url, agents) = spawn_policy_stub();
    t.init();
    t.program("bugcrowd/acme", &[]);
    let proxy_env: &[(&str, &str)] = &[("no_proxy", "127.0.0.1"), ("NO_PROXY", "127.0.0.1")];
    t.zb_ok_env(
        &[
            "policy",
            "fetch",
            "acme",
            "--url",
            &format!("{}/policy", url),
        ],
        proxy_env,
    );
    let directory = t.root.join("programs/bugcrowd/acme");
    let text = fs::read_to_string(directory.join("policy.md")).unwrap();
    assert!(
        text.contains(&format!("source: {}/policy", url)),
        "{}",
        text
    );
    assert!(text.contains("Acme Policy"), "{}", text);
    assert!(text.contains("Only test accounts."), "{}", text);
    assert!(!text.contains("<h1>"), "{}", text);
    assert!(!text.contains("alert(1)"), "{}", text);
    assert!(!text.contains("color:red"), "{}", text);
    assert_eq!(agents.lock().unwrap().clone(), vec!["zb/1".to_string()]);
    let record = t.read_json(&directory.join("program.json"));
    assert_eq!(record["policy"]["source"], format!("{}/policy", url));
    let body = text
        .splitn(2, "---\n\n")
        .nth(1)
        .unwrap()
        .trim_end_matches('\n');
    assert_eq!(record["policy"]["sha256"], sha256_hex(body.as_bytes()));
    let events_text = t.events_text("bugcrowd/acme");
    let events: Vec<Value> = events_text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(events.last().unwrap()["event"], "policy_fetch");
    let before = fs::read(directory.join("policy.md")).unwrap();
    let (code, _o, _e) = t.run_env(
        &[
            "policy",
            "fetch",
            "acme",
            "--url",
            &format!("{}/missing", url),
        ],
        proxy_env,
    );
    assert_eq!(code, 1);
    assert_eq!(fs::read(directory.join("policy.md")).unwrap(), before);
    let events_text = t.events_text("bugcrowd/acme");
    let events: Vec<Value> = events_text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(events.last().unwrap()["event"], "policy_fetch_failed");
}

fn policy_fetch_stderr(path: &str) -> String {
    let t = T::new();
    let (url, _agents) = spawn_policy_stub();
    t.init();
    t.program("bugcrowd/acme", &[]);
    let (code, _out, err) = t.run_env(
        &[
            "policy",
            "fetch",
            "acme",
            "--url",
            &format!("{}{}", url, path),
        ],
        &[("no_proxy", "127.0.0.1"), ("NO_PROXY", "127.0.0.1")],
    );
    assert_eq!(code, 0, "{}", err);
    err
}

#[test]
fn test_policy_fetch_refuses_a_script_only_page_without_visible_text() {
    let t = T::new();
    let (url, _agents) = spawn_policy_stub();
    t.init();
    t.program("bugcrowd/acme", &[]);
    let directory = t.root.join("programs/bugcrowd/acme");
    let (code, out, err) = t.run_env(
        &[
            "policy",
            "fetch",
            "acme",
            "--url",
            &format!("{}/empty", url),
        ],
        &[("no_proxy", "127.0.0.1"), ("NO_PROXY", "127.0.0.1")],
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(!out.contains("policy fetched"), "{}", out);
    assert!(err.contains("page yielded no visible text"), "{}", err);
    assert!(err.contains("fetch_snapshot and login: true"), "{}", err);
    assert!(!directory.join("policy.md").exists());
    assert!(policy_snapshots(&t, "bugcrowd/acme").is_empty());
}

#[test]
fn test_policy_fetch_refuses_title_and_noscript_only_pages_without_visible_text() {
    for path in ["/title-only", "/noscript-only"] {
        let t = T::new();
        let (url, _agents) = spawn_policy_stub();
        t.init();
        t.program("bugcrowd/acme", &[]);
        let directory = t.root.join("programs/bugcrowd/acme");
        let (code, out, err) = t.run_env(
            &[
                "policy",
                "fetch",
                "acme",
                "--url",
                &format!("{}{}", url, path),
            ],
            &[("no_proxy", "127.0.0.1"), ("NO_PROXY", "127.0.0.1")],
        );
        assert_eq!(code, 1, "{} out={} err={}", path, out, err);
        assert!(!out.contains("policy fetched"), "{}", out);
        assert!(err.contains("page yielded no visible text"), "{}", err);
        assert!(err.contains("fetch_snapshot and login: true"), "{}", err);
        assert!(!directory.join("policy.md").exists(), "{}", path);
        assert!(policy_snapshots(&t, "bugcrowd/acme").is_empty(), "{}", path);
    }
}

#[test]
fn test_policy_fetch_warns_when_the_page_is_a_login_form() {
    let err = policy_fetch_stderr("/login");
    assert!(err.contains("password field"), "{}", err);
}

#[test]
fn test_policy_fetch_is_quiet_for_a_readable_page() {
    assert_eq!(policy_fetch_stderr("/long"), "");
}

fn policy_snapshots(t: &T, program: &str) -> Vec<Value> {
    serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        program,
        "--json",
    ]))
    .unwrap()
}

fn policy_gate(t: &T, program: &str, asset: &str) -> (i32, Value) {
    let (code, out, err) = t.run(&["gate", "check", program, "--asset", asset, "--json"]);
    let payload = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
    (code, payload)
}

#[test]
fn test_policy_fetch_empty_and_whitespace_fail_closed_without_overwriting_good_policy() {
    let t = T::new();
    let (url, _agents) = spawn_policy_stub();
    t.init();
    t.program("bugcrowd/empty", &[]);
    let directory = t.root.join("programs/bugcrowd/empty");
    let (code, _out, err) = t.run(&[
        "policy",
        "fetch",
        "empty",
        "--url",
        &format!("{}/policy", url),
    ]);
    assert_eq!(code, 0, "{}", err);
    let before_policy = fs::read(directory.join("policy.md")).unwrap();
    let before_record = t.read_json(&directory.join("program.json"));
    let before_meta = before_record["policy"].clone();
    let before_snapshots = policy_snapshots(&t, "bugcrowd/empty");
    let before_entry = before_snapshots
        .iter()
        .find(|e| e["kind"] == json!("rules") && e["name"] == json!("policy"))
        .expect("good policy snapshot listed");
    assert_eq!(before_entry["not_stated"], json!(false));
    assert!(before_entry["text_bytes"].as_i64().unwrap() > 0);

    let empty_env: &[(&str, &str)] = &[
        ("ZB_BUGCROWD_API_TOKEN", "stub-token"),
        ("ZB_BUGCROWD_API_BASE", &url),
    ];
    let blank_url = format!("{}/blank", url);
    let script_url = format!("{}/empty", url);
    for (args, env) in [
        (
            vec!["policy", "fetch", "empty"],
            Some(empty_env),
        ),
        (
            vec!["policy", "fetch", "empty", "--url", blank_url.as_str()],
            None,
        ),
        (
            vec!["policy", "fetch", "empty", "--url", script_url.as_str()],
            None,
        ),
    ] {
        let (code, out, err) = match env {
            Some(env) => t.run_env(&args, env),
            None => t.run(&args),
        };
        assert_eq!(code, 1, "out={} err={}", out, err);
        assert!(!out.contains("policy fetched"), "{}", out);
        assert!(err.contains("page yielded no visible text"), "{}", err);
        assert!(err.contains("fetch_snapshot and login: true"), "{}", err);
        assert!(err.contains("check the page"), "{}", err);
        assert!(err.contains("save it as not stated"), "{}", err);
        assert!(err.contains("if it truly states nothing"), "{}", err);
        assert_eq!(fs::read(directory.join("policy.md")).unwrap(), before_policy);
        assert_eq!(
            t.read_json(&directory.join("program.json"))["policy"],
            before_meta
        );
        assert_eq!(policy_snapshots(&t, "bugcrowd/empty"), before_snapshots);
        let events: Vec<Value> = t
            .events_text("bugcrowd/empty")
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            events.last().unwrap()["event"],
            "policy_fetch_failed",
            "{:?}",
            events.last()
        );
    }
}

#[test]
fn test_policy_fetch_empty_and_whitespace_keep_gate_blocked() {
    let t = T::new();
    let (url, _agents) = spawn_policy_stub();
    t.init();
    t.zb_ok(&["platform", "add", "bugcrowd", "--name", "Bugcrowd"]);
    t.program("bugcrowd/empty", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "bugcrowd/empty",
        "offers_bounties=true",
        &format!("scope={}", json!([{"asset": "api.example.com", "bounty": true}])),
    ]);
    let directory = t.root.join("programs/bugcrowd/empty");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let policy = json!({
        "fetched_at": utc_now(),
        "source": "test",
        "sha256": policy_text_sha256("# Policy"),
    });
    t.zb_ok(&[
        "program",
        "set",
        "bugcrowd/empty",
        &format!("policy={}", policy),
    ]);
    for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
        if *kind == "rules" {
            continue;
        }
        let text = format!("{} text", kind);
        let html = format!("<p>{} text</p>", kind);
        t.zb_ok(&[
            "snapshot",
            "save",
            "--program",
            "bugcrowd/empty",
            "--kind",
            kind,
            "--name",
            "page",
            "--source",
            "https://example.test/page",
            "--text",
            &text,
            "--html",
            &html,
        ]);
    }
    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        let text = format!("{} rules", kind);
        let html = format!("<p>{} rules</p>", kind);
        t.zb_ok(&[
            "snapshot",
            "save",
            "--platform",
            "bugcrowd",
            "--kind",
            kind,
            "--name",
            "page",
            "--source",
            "https://example.test/platform",
            "--text",
            &text,
            "--html",
            &html,
        ]);
    }
    let blocked = json!(["missing program snapshots: rules"]);
    let (code, payload) = policy_gate(&t, "bugcrowd/empty", "api.example.com");
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], json!("BLOCKED"), "{}", payload);
    assert_eq!(payload["reasons"], blocked, "{}", payload);

    let empty_env: &[(&str, &str)] = &[
        ("ZB_BUGCROWD_API_TOKEN", "stub-token"),
        ("ZB_BUGCROWD_API_BASE", &url),
    ];
    let blank_url = format!("{}/blank", url);
    let script_url = format!("{}/empty", url);
    for (args, env) in [
        (
            vec!["policy", "fetch", "empty"],
            Some(empty_env),
        ),
        (
            vec!["policy", "fetch", "empty", "--url", blank_url.as_str()],
            None,
        ),
        (
            vec!["policy", "fetch", "empty", "--url", script_url.as_str()],
            None,
        ),
    ] {
        let (code, out, err) = match env {
            Some(env) => t.run_env(&args, env),
            None => t.run(&args),
        };
        assert_eq!(code, 1, "out={} err={}", out, err);
        assert!(err.contains("page yielded no visible text"), "{}", err);
        assert!(err.contains("fetch_snapshot and login: true"), "{}", err);
        assert!(err.contains("check the page"), "{}", err);
        assert!(
            !policy_snapshots(&t, "bugcrowd/empty")
                .iter()
                .any(|e| e["kind"] == json!("rules")),
            "failed fetch must not record a rules snapshot"
        );
        let (code, payload) = policy_gate(&t, "bugcrowd/empty", "api.example.com");
        assert_eq!(code, 2, "{}", payload);
        assert_eq!(payload["result"], json!("BLOCKED"), "{}", payload);
        assert_eq!(payload["reasons"], blocked, "{}", payload);
    }
    assert_eq!(
        fs::read_to_string(directory.join("policy.md")).unwrap(),
        "# Policy\n"
    );
}

#[test]
fn test_policy_fetch_lists_removed_and_changed_scope_rows() {
    let t = T::new();
    let (url, _agents) = spawn_policy_stub();
    t.init();
    t.program("bugcrowd/acme", &[]);
    let program_path = t.root.join("programs/bugcrowd/acme/program.json");
    let mut program = t.read_json(&program_path);
    program["scope"] = json!([
        {"asset": "api.example.com", "bounty": true, "submission": true, "excluded_assets": ["old.example.com"]},
        {"asset": "gone.example.com", "bounty": true, "submission": true},
    ]);
    t.write_json(&program_path, &program);
    let (code, _out, err) = t.run_env(
        &["policy", "fetch", "acme"],
        &[
            ("no_proxy", "127.0.0.1"),
            ("NO_PROXY", "127.0.0.1"),
            ("ZB_BUGCROWD_API_TOKEN", "stub-token"),
            ("ZB_BUGCROWD_API_BASE", &url),
        ],
    );
    assert_eq!(code, 0, "{}", err);
    assert!(
        err.contains("warning: scope row removed: gone.example.com\n"),
        "{}",
        err
    );
    assert!(
        err.contains("warning: scope row changed: api.example.com ("),
        "{}",
        err
    );
    assert!(err.contains("excluded_assets"), "{}", err);
}

#[test]
fn test_top_help_lists_every_visible_command() {
    let help = T::new().zb_ok(&["--help"]);
    let listed: Vec<&str> = help
        .split_once('{')
        .and_then(|(_, rest)| rest.split_once('}'))
        .map(|(names, _)| names.split(',').collect())
        .unwrap_or_default();
    assert_eq!(
        listed,
        vec![
            "init",
            "finding",
            "video",
            "import",
            "doctor",
            "schema",
            "config",
            "workspace",
            "cvss",
            "wiki",
            "mcp",
            "serve",
            "auth",
            "account",
            "gc",
            "file"
        ]
    );
}

#[test]
fn test_finding_help_hides_record_commands() {
    let help = T::new().zb_ok(&["finding", "--help"]);
    assert!(help.contains("finding subcommands: remote"), "{}", help);
    assert!(!help.contains("stage records"), "{}", help);
    assert!(!help.contains("list"), "{}", help);
}

#[test]
fn test_config_show_defaults_and_set() {
    let t = T::new();
    t.init();
    let config: Value = serde_json::from_str(&t.zb_ok(&["config", "show"])).unwrap();
    assert_eq!(
        config,
        json!({"workspace": null, "payout_gate": null, "installed": null, "releases": [], "gc": {"retention_days": 14, "sweep_categories": []}, "snapshots": {"versions": 5}})
    );
    t.zb_ok(&["config", "set", "payout_gate=1000"]);
    let config = t.read_json(&t.root.join("config.json"));
    assert_eq!(config["payout_gate"], "1000");
    let ws_arg = format!("workspace={}", t.tmp.join("ws").display());
    let (code, _o, err) = t.run(&["config", "set", &ws_arg]);
    assert_eq!(code, 1);
    assert!(err.contains("workspace move"), "{}", err);
    let (code, _o, err) = t.run(&["config", "set", "installed=x"]);
    assert_eq!(code, 1);
    assert!(err.contains("cannot set"), "{}", err);
}

#[test]
fn test_program_show_accepts_json() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    assert_eq!(
        t.zb_ok(&["program", "show", "acme", "--json"]),
        t.zb_ok(&["program", "show", "acme"])
    );
}
