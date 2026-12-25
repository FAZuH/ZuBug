mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const VECTOR: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H";
const ASSET: &str = "api.acme.com";

fn clean_form() -> String {
    "---\nplatform: hackerone\ntarget: api.acme.com\nasset: api.acme.com\nweakness: Information Disclosure\ncwe: CWE-200 (Exposure of Sensitive Information)\nseverity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)\ntitle: Acme API leaks session tokens to unauthenticated callers\n---\n\n## Summary\n\nAn unauthenticated attacker can read session tokens from the public Acme token endpoint. The token service serializes the session for every caller, so anyone who reaches the endpoint receives a valid token.\n\nAffected version: acme-api 1.2.3\n\n## Description\n\nThe token handler builds the response from the session record without checking that the caller owns that session. The payload is carried in a `List<Entry>` field. Input reaches the serializer, and the missing ownership check is the defect.\n\n## Steps to reproduce\n\n1. Request the token endpoint without credentials.\n\n```bash\ncurl -s https://api.acme.com/token\n# expected: 401 with no token in the body\n# actual: 200 with a session token in the body\n```\n\n2. Negative control: the same request for a public identifier that has no session.\n\n```bash\ncurl -s https://api.acme.com/public\n# expected: 401 with no token in the body\n# actual: 401 with no token in the body\n```\n\n## Suggested fix\n\nReject unauthenticated requests in the token handler before serializing the session.\n\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n".to_string()
}

fn plant(t: &T, slug: &str) -> PathBuf {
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
        &format!("hackerone/acme/{}", slug),
        "--title",
        "Acme API leaks session tokens",
        "--asset",
        ASSET,
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        slug,
        "severity_type=cvss-3.1",
        &format!("cvss_vector={}", VECTOR),
    ]);
    let dir = t.root.join("findings/hackerone/acme").join(slug);
    t.write_text(&dir.join("FORM.md"), &clean_form());
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    dir
}

fn finding_record(t: &T, slug: &str) -> Value {
    t.read_json(&t.root.join(format!("findings/hackerone/acme/{}", slug)))
}

fn stage_view(dir: &Path, name: &str) -> PathBuf {
    dir.join(".scratch/stages").join(name)
}

fn check(t: &T, slug: &str) -> (i32, String, String) {
    t.run(&["check", "finding", slug])
}

fn check_clean(t: &T, slug: &str) {
    let (code, out, err) = check(t, slug);
    assert_eq!(code, 0, "check finding must pass: out={} err={}", out, err);
    assert!(out.is_empty(), "clean check passes silently, got: {}", out);
}

fn lines_with<'a>(out: &'a str, code: &str) -> Vec<&'a str> {
    out.lines().filter(|l| l.starts_with(code)).collect()
}

fn compliance_block() -> Value {
    let rows: Vec<Value> = (1..=27)
        .map(|n| json!({"n": n, "status": "NA", "evidence": "", "checked_at": "2026-01-01"}))
        .collect();
    json!({"version": 1, "rows": rows, "verdict": "No rule violation found"})
}

fn poc_sections() -> Value {
    json!({
        "scope": "Scope text for api.acme.com.",
        "rules_sources_hashes": "Rules table text.",
        "steps": "Step commands text.",
        "observed_output": "Observed output text.",
        "negative_control": "Negative control text.",
        "fresh_rerun": "Fresh rerun text.",
        "hashes": "Hashes text.",
        "residual_risk": "Residual risk text.",
        "compliance_statement": "Compliance statement text."
    })
}

fn poc_checklist(status: &str) -> Value {
    Value::Array(
        (1..=7)
            .map(|n| json!({"n": n, "status": status, "evidence": "evidence text"}))
            .collect(),
    )
}

fn poc_block() -> Value {
    json!({
        "tier": "A",
        "verdict": "PASS",
        "asset": ASSET,
        "version_digest": "acme-api 1.2.3 sha256:abc",
        "checklist": poc_checklist("pass"),
        "sections": poc_sections(),
        "evidence": [],
        "deviations": []
    })
}

fn set_block_fails(t: &T, slug: &str, arg: String, case: &str, needle: &str) {
    let (code, _out, err) = t.run(&["finding", "set", slug, &arg]);
    assert_ne!(code, 0, "case {} must be rejected on set", case);
    assert!(
        err.contains(needle),
        "case {} error must mention '{}', got: {}",
        case,
        needle,
        err
    );
}

fn write_poc_files(t: &T) {
    t.write_text(&t.tmp.join("sections.json"), &poc_sections().to_string());
    t.write_text(
        &t.tmp.join("checklist.json"),
        &poc_checklist("pass").to_string(),
    );
}

fn poc_set_args(t: &T) -> Vec<String> {
    vec![
        "poc".to_string(),
        "set".to_string(),
        "x".to_string(),
        "--tier".to_string(),
        "A".to_string(),
        "--verdict".to_string(),
        "PASS".to_string(),
        "--version-digest".to_string(),
        "acme-api 1.2.3".to_string(),
        "--sections-file".to_string(),
        t.tmp.join("sections.json").display().to_string(),
        "--checklist-file".to_string(),
        t.tmp.join("checklist.json").display().to_string(),
    ]
}

fn set_report(t: &T) {
    t.zb_ok(&[
        "report",
        "set",
        "x",
        "--target",
        "api.acme.com",
        "--component",
        "token service",
        "--entry-point",
        "GET /token",
        "--sink",
        "session serializer",
        "--root-cause",
        "missing ownership check",
        "--cwe",
        "CWE-200",
        "--impact",
        "session tokens exposed",
        "--prerequisites",
        "network access",
        "--affected-version",
        "acme-api 1.2.3",
        "--classification",
        "information disclosure",
        "--duplicate-search",
        "ledger search: none",
        "--remediation",
        "reject unauthenticated requests",
        "--negative-controls",
        "public identifier request returns no token",
    ]);
}

fn set_all_stages(t: &T) {
    t.zb_ok(&[
        "compliance",
        "set",
        "x",
        "--n",
        "1",
        "--status",
        "PASS",
        "--evidence",
        "scope row api.acme.com",
        "--checked-at",
        "2026-01-01",
        "--verdict",
        "No rule violation found",
    ]);
    set_report(t);
    write_poc_files(t);
    let owned = poc_set_args(t);
    let args: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
    t.zb_ok(&args);
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn compliance_registry_texts_match_checklist_and_render_in_order() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.zb_ok(&[
        "compliance",
        "set",
        "x",
        "--n",
        "1",
        "--status",
        "PASS",
        "--evidence",
        "scope row",
        "--checked-at",
        "2026-01-01",
        "--verdict",
        "No rule violation found",
    ]);
    let rec = finding_record(&t, "x");
    let comp = &rec["compliance"];
    assert_eq!(comp["version"], json!(1));
    assert_eq!(comp["rows"].as_array().expect("rows").len(), 27);
    let stored = serde_json::to_string(&rec).unwrap();
    assert!(
        !stored.contains("AI accountability"),
        "rule texts must not be stored per finding: {}",
        stored
    );
    let view =
        fs::read_to_string(stage_view(&dir, "10_HUNTER_COMPLIANCE.md")).expect("compliance view");
    assert!(
        view.lines()
            .next()
            .unwrap_or("")
            .contains("generated by zb"),
        "generated header: {}",
        view.lines().next().unwrap_or("")
    );
    assert_eq!(
        comp["view_sha256"].as_str(),
        Some(sha256_hex(view.as_bytes()).as_str())
    );
    let checklist = fs::read_to_string(
        repo_root().join("configs/skills/submit-report/reference/compliance-checklist.md"),
    )
    .expect("checklist template");
    let mut rules: Vec<(u64, String)> = Vec::new();
    for line in checklist.lines() {
        let Some((num, rest)) = line.trim().split_once(". ") else {
            continue;
        };
        if let Ok(n) = num.parse::<u64>() {
            if (1..=27).contains(&n) {
                rules.push((n, rest.trim().to_string()));
            }
        }
    }
    assert_eq!(rules.len(), 27, "checklist must carry 27 rules");
    let mut at = 0usize;
    for (n, text) in &rules {
        let pos = view[at..].find(text.as_str()).unwrap_or_else(|| {
            panic!(
                "rule {} text missing or out of order in rendered view: {}",
                n, text
            )
        });
        at += pos + text.len();
    }
}

#[test]
fn compliance_validator_rejects_unknown_version() {
    let t = T::new();
    plant(&t, "x");
    let mut block = compliance_block();
    block["version"] = json!(99);
    set_block_fails(
        &t,
        "x",
        format!("compliance={}", block),
        "unknown version",
        "version",
    );
    assert!(
        finding_record(&t, "x").get("compliance").is_none(),
        "rejected set must not save"
    );
}

#[test]
fn compliance_validator_matrix_rejects_bad_rows() {
    let t = T::new();
    plant(&t, "x");
    let mut cases: Vec<(String, Value, &str)> = Vec::new();
    let mut missing = compliance_block();
    missing["rows"].as_array_mut().unwrap().pop();
    cases.push(("missing rule".to_string(), missing, "rows"));
    let mut bad_status = compliance_block();
    bad_status["rows"][0]["status"] = json!("MAYBE");
    cases.push(("bad status".to_string(), bad_status, "status"));
    let mut no_evidence = compliance_block();
    no_evidence["rows"][0]["status"] = json!("PASS");
    cases.push(("missing evidence".to_string(), no_evidence, "evidence"));
    let mut bad_date = compliance_block();
    bad_date["rows"][0]["checked_at"] = json!("2026-13-40");
    cases.push(("bad date".to_string(), bad_date, "checked_at"));
    for (name, block, needle) in cases {
        set_block_fails(&t, "x", format!("compliance={}", block), &name, needle);
    }
    assert!(finding_record(&t, "x").get("compliance").is_none());
}

#[test]
fn derived_view_sha256_rejected_on_finding_set_then_generate_fixes() {
    let t = T::new();
    let dir = plant(&t, "x");
    let mut block = compliance_block();
    block["view_sha256"] = json!("0".repeat(64));
    set_block_fails(
        &t,
        "x",
        format!("compliance={}", block),
        "derived hash",
        "view_sha256",
    );
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        &format!("compliance={}", compliance_block()),
    ]);
    t.zb_ok(&["stages", "generate", "x"]);
    let rec = finding_record(&t, "x");
    let view = fs::read_to_string(stage_view(&dir, "10_HUNTER_COMPLIANCE.md")).unwrap();
    assert_eq!(
        rec["compliance"]["view_sha256"].as_str(),
        Some(sha256_hex(view.as_bytes()).as_str())
    );
    let (code, _o, e) = t.run(&["doctor"]);
    assert_eq!(code, 0, "doctor must pass after generate: {}", e);
}

#[test]
fn poc_verdict_pass_forbidden_with_fail_item_or_needs_validation() {
    let t = T::new();
    plant(&t, "x");
    let mut fail_block = poc_block();
    fail_block["checklist"][0]["status"] = json!("fail");
    set_block_fails(
        &t,
        "x",
        format!("poc={}", fail_block_to_pass(&fail_block)),
        "fail item with PASS",
        "PASS",
    );
    let mut needs = poc_block();
    needs["tier"] = json!("needs_validation");
    set_block_fails(
        &t,
        "x",
        format!("poc={}", needs),
        "needs_validation with PASS",
        "PASS",
    );
    write_poc_files(&t);
    t.write_text(
        &t.tmp.join("checklist.json"),
        &fail_block["checklist"].to_string(),
    );
    let mut args = poc_set_args(&t);
    args[6] = "BLOCKED".to_string();
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    t.zb_ok(&refs);
    let (code, _o, err) = t.run(&["poc", "verdict", "x", "--verdict", "PASS"]);
    assert_ne!(
        code, 0,
        "poc verdict PASS with a fail item must be rejected"
    );
    assert!(
        err.contains("PASS"),
        "error names the forbidden verdict: {}",
        err
    );
}

fn fail_block_to_pass(block: &Value) -> Value {
    let mut b = block.clone();
    b["verdict"] = json!("PASS");
    b
}

#[test]
fn poc_validator_matrix_rejects_asset_mismatch_and_incomplete_sections() {
    let t = T::new();
    plant(&t, "x");
    let mut wrong_asset = poc_block();
    wrong_asset["asset"] = json!("other.example.com");
    set_block_fails(
        &t,
        "x",
        format!("poc={}", wrong_asset),
        "asset mismatch",
        "asset",
    );
    let mut empty_section = poc_block();
    empty_section["sections"]["scope"] = json!("");
    set_block_fails(
        &t,
        "x",
        format!("poc={}", empty_section),
        "empty section",
        "sections",
    );
    let mut short_checklist = poc_block();
    short_checklist["checklist"].as_array_mut().unwrap().pop();
    set_block_fails(
        &t,
        "x",
        format!("poc={}", short_checklist),
        "short checklist",
        "checklist",
    );
}

#[test]
fn report_validator_rejects_incomplete_fingerprint() {
    let t = T::new();
    plant(&t, "x");
    let (code, _o, err) = t.run(&["report", "set", "x", "--target", "api.acme.com"]);
    assert_ne!(
        code, 0,
        "first report write without a complete fingerprint must fail"
    );
    assert!(
        err.contains("fingerprint"),
        "error names fingerprint: {}",
        err
    );
    let mut block = json!({
        "fingerprint": {"target": "t", "component": "c", "entry_point": "e", "sink": "s", "root_cause": "r", "impact": "i", "prerequisites": "p"},
        "affected_version": "v", "classification": "c", "duplicate_search": "d", "remediation": "r", "negative_controls": "n"
    });
    set_block_fails(
        &t,
        "x",
        format!("report={}", block),
        "missing cwe",
        "fingerprint",
    );
    block["fingerprint"]["cwe"] = json!("");
    set_block_fails(
        &t,
        "x",
        format!("report={}", block),
        "empty cwe",
        "fingerprint",
    );
}

#[test]
fn dedicated_writes_render_views_and_update_hashes() {
    let t = T::new();
    let dir = plant(&t, "x");
    set_all_stages(&t);
    let rec = finding_record(&t, "x");
    for (view_name, hash) in [
        (
            "10_HUNTER_COMPLIANCE.md",
            rec["compliance"]["view_sha256"].as_str().expect("hash"),
        ),
        (
            "10_HUNTER_REPORT.md",
            rec["report"]["view_sha256"].as_str().expect("hash"),
        ),
        (
            "30_POC.md",
            rec["poc"]["view_sha256"].as_str().expect("hash"),
        ),
        (
            "60_DRAFTER_RECEIPT.md",
            rec["draft_receipt"]["view_sha256"].as_str().expect("hash"),
        ),
    ] {
        let view = fs::read_to_string(stage_view(&dir, view_name))
            .unwrap_or_else(|e| panic!("{}: {}", view_name, e));
        assert!(
            view.lines()
                .next()
                .unwrap_or("")
                .contains("generated by zb"),
            "{} header",
            view_name
        );
        assert_eq!(
            hash,
            sha256_hex(view.as_bytes()),
            "{} stored hash matches file",
            view_name
        );
    }
    let receipt_view = fs::read_to_string(stage_view(&dir, "30_POC_RECEIPT.md")).unwrap();
    assert!(
        receipt_view.contains("PASS"),
        "poc receipt view carries verdict"
    );
    assert_eq!(
        rec["report"]["fingerprint"]["target"],
        json!("api.acme.com")
    );
    assert_eq!(rec["draft_receipt"]["pin"]["kind"], json!("sha256"));
    let before = rec["poc"]["view_sha256"].as_str().unwrap().to_string();
    t.zb_ok(&[
        "poc",
        "section",
        "x",
        "--section",
        "scope",
        "--text",
        "Updated scope text.",
    ]);
    let rec2 = finding_record(&t, "x");
    assert_ne!(rec2["poc"]["view_sha256"].as_str().unwrap(), before);
    let view = fs::read_to_string(stage_view(&dir, "30_POC.md")).unwrap();
    assert!(view.contains("Updated scope text."));
    assert_eq!(
        rec2["poc"]["view_sha256"].as_str(),
        Some(sha256_hex(view.as_bytes()).as_str())
    );
    t.zb_ok(&[
        "poc",
        "checklist",
        "x",
        "--n",
        "1",
        "--status",
        "NA",
        "--evidence",
        "",
    ]);
    t.zb_ok(&["poc", "verdict", "x", "--verdict", "BLOCKED"]);
    check_clean(&t, "x");
}

#[test]
fn check_finding_detects_hand_edited_generated_views() {
    let t = T::new();
    let dir = plant(&t, "x");
    set_all_stages(&t);
    check_clean(&t, "x");
    for (view_name, code_tag) in [
        ("10_HUNTER_COMPLIANCE.md", "B13"),
        ("10_HUNTER_REPORT.md", "B14"),
        ("30_POC.md", "B12"),
        ("30_POC_RECEIPT.md", "B12"),
        ("60_DRAFTER_RECEIPT.md", "B18"),
    ] {
        let path = stage_view(&dir, view_name);
        let original = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{}tampered line\n", original)).unwrap();
        let (code, out, err) = check(&t, "x");
        assert_ne!(code, 0, "{} hand edit must fail check: {}", view_name, out);
        let hits = lines_with(&out, code_tag);
        assert!(
            !hits.is_empty(),
            "{} must warn {} unjustified: out={} err={}",
            view_name,
            code_tag,
            out,
            err
        );
        assert!(
            hits.iter().any(|l| l.contains("unjustified")),
            "{} unjustified: {}",
            view_name,
            out
        );
        assert!(
            hits.iter().any(|l| l.contains("zb stages generate")),
            "{} remedy names generate: {}",
            view_name,
            out
        );
        t.zb_ok(&["stages", "generate", "x"]);
        check_clean(&t, "x");
    }
}

#[test]
fn form_pin_commit_clean_and_sha256_when_dirty() {
    let t = T::new();
    let dir = plant(&t, "x");
    run_git(&dir, &["add", "FORM.md"]);
    run_git(
        &dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "form",
        ],
    );
    let short = git_out(&dir, &["rev-parse", "--short", "HEAD"]);
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    let rec = finding_record(&t, "x");
    assert_eq!(
        rec["draft_receipt"]["pin"],
        json!({"kind": "commit", "value": short})
    );
    let form_path = dir.join("FORM.md");
    let mutated = format!(
        "{}\nMore detail.\n",
        fs::read_to_string(&form_path).unwrap()
    );
    t.write_text(&form_path, &mutated);
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    let rec = finding_record(&t, "x");
    assert_eq!(
        rec["draft_receipt"]["pin"],
        json!({"kind": "sha256", "value": sha256_hex(mutated.as_bytes())})
    );
    let dir2 = plant(&t, "y");
    t.zb_ok(&["receipt", "set", "y", "--guideline-score", "17/18"]);
    let rec2 = finding_record(&t, "y");
    let form2 = fs::read(dir2.join("FORM.md")).unwrap();
    assert_eq!(
        rec2["draft_receipt"]["pin"],
        json!({"kind": "sha256", "value": sha256_hex(&form2)})
    );
}

#[test]
fn stale_draft_receipt_pin_warns_b18_and_receipt_set_clears() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    check_clean(&t, "x");
    let form_path = dir.join("FORM.md");
    t.write_text(
        &form_path,
        &format!(
            "{}\nMore detail.\n",
            fs::read_to_string(&form_path).unwrap()
        ),
    );
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "stale receipt must fail check: {}", out);
    let hits = lines_with(&out, "B18");
    assert!(
        hits.iter().any(|l| l.contains("pin")),
        "B18 pin warning: {}",
        out
    );
    t.zb_ok(&["stages", "generate", "x"]);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(
        code, 0,
        "generate alone must not clear a stale pin: {}",
        out
    );
    assert!(lines_with(&out, "B18").iter().any(|l| l.contains("pin")));
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    check_clean(&t, "x");
}

fn commit_all(dir: &Path) {
    run_git(dir, &["add", "-A"]);
    run_git(
        dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "snapshot",
        ],
    );
}

fn append_line(t: &T, path: &Path, line: &str) {
    t.write_text(
        path,
        &format!("{}\n{}\n", fs::read_to_string(path).unwrap(), line),
    );
}

fn pin_warnings(t: &T) -> Vec<String> {
    let (_code, out, _err) = check(t, "x");
    lines_with(&out, "B18")
        .into_iter()
        .filter(|l| l.contains("pin"))
        .map(|l| l.to_string())
        .collect()
}

#[test]
fn committing_the_unchanged_form_keeps_the_draft_receipt_pin_current() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);

    commit_all(&dir);

    check_clean(&t, "x");
}

#[test]
fn draft_receipt_pin_on_a_commit_warns_after_an_uncommitted_edit() {
    let t = T::new();
    let dir = plant(&t, "x");
    commit_all(&dir);
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);

    append_line(&t, &dir.join("FORM.md"), "More detail.");

    assert_eq!(pin_warnings(&t).len(), 1);
}

#[test]
fn draft_receipt_pin_on_a_commit_warns_after_a_committed_edit() {
    let t = T::new();
    let dir = plant(&t, "x");
    commit_all(&dir);
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);

    append_line(&t, &dir.join("FORM.md"), "More detail.");
    commit_all(&dir);

    assert_eq!(pin_warnings(&t).len(), 1);
}

#[test]
fn draft_receipt_pin_is_current_again_when_a_later_commit_restores_the_form() {
    let t = T::new();
    let dir = plant(&t, "x");
    commit_all(&dir);
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    let original = fs::read_to_string(dir.join("FORM.md")).unwrap();
    append_line(&t, &dir.join("FORM.md"), "More detail.");
    commit_all(&dir);

    t.write_text(&dir.join("FORM.md"), &original);
    commit_all(&dir);

    check_clean(&t, "x");
}

#[test]
fn legacy_record_without_stage_blocks_passes_check_and_doctor() {
    let t = T::new();
    plant(&t, "x");
    check_clean(&t, "x");
    let (code, _o, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "legacy doctor: {}", err);
    t.zb_ok(&["stages", "generate", "x"]);
    check_clean(&t, "x");
}

#[test]
fn doctor_rejects_invalid_stage_block_written_directly() {
    let t = T::new();
    let dir = plant(&t, "x");
    let path = dir;
    let mut rec = t.read_json(&path);
    let mut block = poc_block();
    block["checklist"][0]["status"] = json!("fail");
    rec["poc"] = block;
    t.write_json(&path, &rec);
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "doctor must reject fail+PASS poc block");
    assert!(
        format!("{}{}", out, err).contains("poc"),
        "doctor names poc: {} {}",
        out,
        err
    );
}
#[test]
fn stages_symlink_dir_refused_and_outside_untouched() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.zb_ok(&[
        "compliance",
        "set",
        "x",
        "--n",
        "1",
        "--status",
        "PASS",
        "--evidence",
        "scope row",
        "--checked-at",
        "2026-01-01",
    ]);
    let stages = dir.join(".scratch/stages");
    fs::remove_dir_all(&stages).unwrap();
    let outside = t.tmp.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &stages).unwrap();
    let (code, out, err) = t.run(&["stages", "generate", "x"]);
    assert_ne!(
        code, 0,
        "generate through a symlinked stages dir must be refused"
    );
    assert!(
        format!("{}{}", out, err).contains("symlink"),
        "named error: {} {}",
        out,
        err
    );
    assert_eq!(
        fs::read_dir(&outside).unwrap().count(),
        0,
        "outside dir must remain empty"
    );
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "check through a symlinked stages dir must fail");
    assert!(
        out.contains("symlink"),
        "B13 drift names the symlink: {}",
        out
    );
    fs::remove_file(&stages).unwrap();
}

#[test]
fn receipt_view_sha256_rejected_on_finding_set() {
    let t = T::new();
    plant(&t, "x");
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    let before = finding_record(&t, "x")["draft_receipt"]["view_sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, _o, err) = t.run(&[
        "finding",
        "set",
        "x",
        &format!("draft_receipt.view_sha256={}", "0".repeat(64)),
    ]);
    assert_ne!(code, 0, "forged receipt hash must be rejected on set");
    assert!(err.contains("view_sha256"), "{}", err);
    assert_eq!(
        finding_record(&t, "x")["draft_receipt"]["view_sha256"]
            .as_str()
            .unwrap(),
        before
    );
}

#[test]
fn receipt_view_sha256_rejected_on_doctor() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    let path = dir;
    let mut rec = t.read_json(&path);
    rec["draft_receipt"]["view_sha256"] = json!("0".repeat(64));
    t.write_json(&path, &rec);
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "doctor must reject a forged receipt hash");
    assert!(
        format!("{}{}", out, err).contains("view_sha256"),
        "{} {}",
        out,
        err
    );
}

#[test]
fn receipt_view_sha256_rejected_on_import_records() {
    let t = T::new();
    plant(&t, "x");
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    let mut rec = finding_record(&t, "x");
    rec["draft_receipt"]["view_sha256"] = json!("0".repeat(64));
    rec["id"] = json!("y");
    let line = json!({"kind": "finding", "record": rec});
    let records = t.tmp.join("records.jsonl");
    t.write_text(&records, &format!("{}\n", line));
    let (code, _out, err) = t.run(&["import", "records", records.to_str().unwrap()]);
    assert_ne!(code, 0, "import must reject a forged receipt hash");
    assert!(err.contains("view_sha256"), "{}", err);
    assert!(!t.record_exists(&t.root.join("findings/hackerone/acme/y")));
}

#[test]
fn receipt_snapshot_captures_attachments_and_scan_outcome() {
    let t = T::new();
    let dir = plant(&t, "x");
    let form_path = dir.join("FORM.md");
    let dirty = clean_form().replace(
        "that the caller owns that session.",
        "whose caller owns that session. Contact 10.11.12.13 for details.",
    );
    assert_ne!(dirty, clean_form());
    t.write_text(&form_path, &dirty);
    t.write_text(&dir.join("attachments/evidence.txt"), "payload");
    t.zb_ok(&["receipt", "set", "x", "--guideline-score", "18/18"]);
    let rec = finding_record(&t, "x");
    let receipt = &rec["draft_receipt"];
    assert_eq!(receipt["attachment_count"], json!(1));
    assert_eq!(
        receipt["attachments"],
        json!([{"name": "evidence.txt", "sha256": sha256_hex(b"payload")}])
    );
    assert_eq!(receipt["scan_outcome"], json!("hits:1"));
    assert_eq!(receipt["gate_state"], json!("provisional"));
    assert!(receipt["form_title_chars"].as_i64().unwrap() > 0);
    assert!(receipt["form_body_chars"].as_i64().unwrap() > 0);
    let view = fs::read_to_string(stage_view(&dir, "60_DRAFTER_RECEIPT.md")).unwrap();
    assert!(
        view.contains("hits:1"),
        "snapshot scan outcome rendered: {}",
        view
    );
    assert!(
        view.contains(&sha256_hex(b"payload")),
        "attachment hash rendered: {}",
        view
    );
    let dir2 = plant(&t, "y");
    let _ = dir2;
    t.zb_ok(&["receipt", "set", "y", "--guideline-score", "18/18"]);
    assert_eq!(
        finding_record(&t, "y")["draft_receipt"]["scan_outcome"],
        json!("clean")
    );
}

fn report_block_with_hash(hash: &str) -> Value {
    json!({
        "fingerprint": {"target": "t", "component": "c", "entry_point": "e", "sink": "s", "root_cause": "r", "cwe": "CWE-200", "impact": "i", "prerequisites": "p"},
        "affected_version": "v", "classification": "c", "duplicate_search": "d", "remediation": "r", "negative_controls": "n", "limitations": "",
        "view_sha256": hash
    })
}

#[test]
fn report_view_renders_template_sections_with_form() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.write_text(&dir.join(".scratch/evidence/note.txt"), "ev");
    t.zb_ok(&[
        "report",
        "set",
        "x",
        "--target",
        "api.acme.com",
        "--component",
        "token service",
        "--entry-point",
        "GET /token",
        "--sink",
        "session serializer",
        "--root-cause",
        "missing ownership check",
        "--cwe",
        "CWE-200",
        "--impact",
        "session tokens exposed",
        "--prerequisites",
        "network access",
        "--affected-version",
        "acme-api 1.2.3",
        "--classification",
        "information disclosure",
        "--duplicate-search",
        "ledger search: none",
        "--remediation",
        "reject unauthenticated requests",
        "--negative-controls",
        "public identifier request returns no token",
        "--limitations",
        "Lab only.",
    ]);
    let view = fs::read_to_string(stage_view(&dir, "10_HUNTER_REPORT.md")).unwrap();
    let headings = [
        "## Title",
        "## Program and asset",
        "## Affected version",
        "## Root cause",
        "## Fingerprint",
        "## Reproduction",
        "## Actual vs expected",
        "## Negative controls",
        "## Impact and limitations",
        "## Classification",
        "## Duplicate search",
        "## Remediation",
        "## Evidence package",
        "## Submission status",
    ];
    let mut at = 0usize;
    for heading in headings {
        let pos = view[at..]
            .find(heading)
            .unwrap_or_else(|| panic!("heading {} missing or out of order", heading));
        at += pos + heading.len();
    }
    assert!(
        view.contains("curl -s https://api.acme.com/token"),
        "reproduction from FORM steps: {}",
        view
    );
    assert!(
        view.contains("401 with no token"),
        "expected/actual markers summarized: {}",
        view
    );
    assert!(view.contains("Lab only."), "limitations rendered: {}", view);
    assert!(
        view.contains(&sha256_hex(b"ev")),
        "evidence file sha256 rendered: {}",
        view
    );
    assert!(view.contains("note.txt"), "evidence file named: {}", view);
}

#[test]
fn finding_show_includes_the_rendered_report_body() {
    let t = T::new();
    let dir = plant(&t, "x");
    set_report(&t);
    let stale_view = fs::read_to_string(stage_view(&dir, "10_HUNTER_REPORT.md")).unwrap();
    let form = clean_form().replace(
        "curl -s https://api.acme.com/token",
        "curl -s 'https://api.acme.com/token?edited=after-view'",
    );
    t.write_text(&dir.join("FORM.md"), &form);
    let shown: Value = serde_json::from_str(&t.zb_ok(&["finding", "show", "x"])).unwrap();
    let body = shown["report_body"]
        .as_str()
        .unwrap_or_else(|| panic!("report_body missing: {}", shown));
    assert!(
        body.contains("edited=after-view"),
        "report_body reflects the current FORM.md: {}",
        body
    );
    assert!(
        !stale_view.contains("edited=after-view"),
        "the generated view is stale: {}",
        stale_view
    );
    assert_ne!(body, stale_view, "report_body is not the cached view");
    assert!(body.contains("missing ownership check"), "{}", body);
    assert_eq!(shown["id"], json!("x"), "metadata shape intact");
    assert!(shown["report"].is_object(), "record report block kept");
    assert!(
        finding_record(&t, "x").get("report_body").is_none(),
        "report_body is a read view, never stored"
    );
}

#[test]
fn finding_show_passes_a_stored_report_body_through() {
    let t = T::new();
    plant(&t, "x");
    t.zb_ok(&["finding", "set", "x", "report_body=stored legacy body"]);
    let shown: Value = serde_json::from_str(&t.zb_ok(&["finding", "show", "x"])).unwrap();
    assert!(shown.get("report").is_none(), "{}", shown);
    assert_eq!(
        shown["report_body"],
        json!("stored legacy body"),
        "a stored report_body is not overwritten without a report block: {}",
        shown
    );
}

#[test]
fn finding_show_without_a_report_is_unchanged() {
    let t = T::new();
    plant(&t, "x");
    let shown: Value = serde_json::from_str(&t.zb_ok(&["finding", "show", "x"])).unwrap();
    assert!(shown.get("report_body").is_none(), "{}", shown);
    assert_eq!(shown["id"], json!("x"));
    assert_eq!(shown["title"], json!("Acme API leaks session tokens"));
}

#[test]
fn finding_search_and_list_stay_compact_with_a_report() {
    let t = T::new();
    plant(&t, "x");
    set_report(&t);
    let hits: Value = serde_json::from_str(&t.zb_ok(&[
        "finding",
        "search",
        "missing ownership check",
        "--in",
        "reports",
        "--json",
    ]))
    .unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1, "{}", hits);
    assert!(hits[0].get("report_body").is_none(), "{}", hits);
    assert!(hits[0]["record"].get("report_body").is_none(), "{}", hits);
    let text = t.zb_ok(&[
        "finding",
        "search",
        "missing ownership check",
        "--in",
        "reports",
    ]);
    assert_eq!(text.lines().count(), 1, "one compact row: {}", text);
    assert!(text.starts_with("hackerone/acme/x\t"), "{}", text);
    let listed: Value = serde_json::from_str(&t.zb_ok(&["finding", "list", "--json"])).unwrap();
    assert!(listed[0].get("report_body").is_none(), "{}", listed);
}

/// The report view of `set_report` as zb wrote it up to 0.6.
const REPORT_VIEW_0_6: &str = r##"<!-- generated by zb: do not edit; regenerate with: zb stages generate hackerone/acme/x -->
# Hunter report record

## Title

Acme API leaks session tokens

## Program and asset

- Program: hackerone/acme
- Hunt: 
- Asset: api.acme.com

## Affected version

acme-api 1.2.3

## Root cause

missing ownership check

## Fingerprint

- TARGET: api.acme.com
- COMPONENT: token service
- ENTRY_POINT: GET /token
- SINK: session serializer
- ROOT_CAUSE: missing ownership check
- CWE: CWE-200
- IMPACT: session tokens exposed
- PREREQUISITES: network access

## Reproduction

1. Request the token endpoint without credentials.

```bash
curl -s https://api.acme.com/token
# expected: 401 with no token in the body
# actual: 200 with a session token in the body
```

2. Negative control: the same request for a public identifier that has no session.

```bash
curl -s https://api.acme.com/public
# expected: 401 with no token in the body
# actual: 401 with no token in the body
```

## Actual vs expected

# expected: 401 with no token in the body
# actual: 200 with a session token in the body
# expected: 401 with no token in the body
# actual: 401 with no token in the body

## Negative controls

public identifier request returns no token

## Impact and limitations

session tokens exposed

## Classification

information disclosure
- CWE (record): 
- Severity type (record): cvss-3.1
- CVSS vector (record): CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H

## Duplicate search

ledger search: none

## Remediation

reject unauthenticated requests

## Evidence package

No evidence directory.

## Submission status

- State: provisional
- Submitted: 
- Report ID: 
- Duplicate of: 
- Closed: 
"##;

/// Leave the finding as 0.6 saved it: the view file and its hash.
fn save_report_view(t: &T, dir: &Path, view: &str) {
    let mut record = finding_record(t, "x");
    record["report"]["view_sha256"] = json!(sha256_hex(view.as_bytes()));
    t.write_json(dir, &record);
    t.write_text(&stage_view(dir, "10_HUNTER_REPORT.md"), view);
}

fn assert_report_view_stale(t: &T) {
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "doctor must flag the report view: {} {}", out, err);
    assert!(
        format!("{}{}", out, err).contains("report.view_sha256"),
        "{} {}",
        out,
        err
    );
    let (code, out, err) = check(t, "x");
    assert_ne!(code, 0, "check finding must fail: {} {}", out, err);
    assert!(!lines_with(&out, "B14").is_empty(), "{} {}", out, err);
}

#[test]
fn report_view_saved_by_0_6_stays_valid() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.write_text(&dir.join(".scratch/evidence/run.txt"), "ev");
    set_report(&t);
    save_report_view(&t, &dir, REPORT_VIEW_0_6);
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "doctor must accept the 0.6 view: {} {}", out, err);
    check_clean(&t, "x");
}

#[test]
fn report_view_saved_by_0_6_with_its_evidence_folder_stays_valid() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.write_text(&dir.join("evidence/note.txt"), "ev");
    set_report(&t);
    let listed = format!("- note.txt {}\n", sha256_hex(b"ev"));
    let view = REPORT_VIEW_0_6.replace("No evidence directory.\n", &listed);
    save_report_view(&t, &dir, &view);
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "doctor must accept the 0.6 view: {} {}", out, err);
    check_clean(&t, "x");
}

#[test]
fn report_view_saved_by_0_6_is_flagged_after_the_record_changes() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.write_text(&dir.join(".scratch/evidence/run.txt"), "ev");
    set_report(&t);
    save_report_view(&t, &dir, REPORT_VIEW_0_6);
    let mut record = finding_record(&t, "x");
    record["report"]["remediation"] = json!("check the session owner");
    t.write_json(&dir, &record);
    assert_report_view_stale(&t);
}

#[test]
fn generic_set_accepts_the_report_hash_stored_by_0_6() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.write_text(&dir.join(".scratch/evidence/run.txt"), "ev");
    set_report(&t);
    save_report_view(&t, &dir, REPORT_VIEW_0_6);
    let block = finding_record(&t, "x")["report"].to_string();
    t.zb_ok(&["finding", "set", "x", &format!("report={}", block)]);
}

#[test]
fn report_view_is_flagged_when_evidence_appears_after_it_was_saved() {
    let t = T::new();
    let dir = plant(&t, "x");
    set_report(&t);
    t.write_text(&dir.join(".scratch/evidence/run.txt"), "ev");
    assert_report_view_stale(&t);
}

#[test]
fn report_view_is_flagged_when_an_empty_evidence_folder_gets_a_file() {
    let t = T::new();
    let dir = plant(&t, "x");
    fs::create_dir_all(dir.join("evidence")).unwrap();
    fs::create_dir_all(dir.join(".scratch/evidence")).unwrap();
    set_report(&t);
    t.write_text(&dir.join(".scratch/evidence/run.txt"), "ev");
    assert_report_view_stale(&t);
}

#[test]
fn report_view_is_flagged_when_both_folders_held_the_same_file() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.write_text(&dir.join("evidence/run.txt"), "ev");
    t.write_text(&dir.join(".scratch/evidence/run.txt"), "ev");
    set_report(&t);
    t.write_text(&dir.join(".scratch/evidence/second.txt"), "ev");
    assert_report_view_stale(&t);
}

#[test]
fn report_view_is_flagged_when_the_evidence_list_changes() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.write_text(&dir.join(".scratch/evidence/run.txt"), "ev");
    set_report(&t);
    t.write_text(&dir.join(".scratch/evidence/second.txt"), "ev");
    assert_report_view_stale(&t);
}

#[test]
fn doctor_flags_hand_edited_report_view_and_forged_hash() {
    let t = T::new();
    let dir = plant(&t, "x");
    set_report(&t);
    let (code, _o, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "doctor clean before tamper: {}", err);
    let view_path = stage_view(&dir, "10_HUNTER_REPORT.md");
    fs::write(
        &view_path,
        format!("{}tampered\n", fs::read_to_string(&view_path).unwrap()),
    )
    .unwrap();
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "doctor must flag a hand-edited report view");
    assert!(
        format!("{}{}", out, err).contains("report"),
        "{} {}",
        out,
        err
    );
    t.zb_ok(&["stages", "generate", "x"]);
    let (code, _o, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "doctor clean after regenerate: {}", err);
    let path = dir;
    let mut rec = t.read_json(&path);
    rec["report"]["view_sha256"] = json!("0".repeat(64));
    t.write_json(&path, &rec);
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "doctor must flag a forged report hash");
    assert!(
        format!("{}{}", out, err).contains("view_sha256"),
        "{} {}",
        out,
        err
    );
}

#[test]
fn generic_set_rejects_forged_report_hash() {
    let t = T::new();
    plant(&t, "x");
    let block = report_block_with_hash(&"0".repeat(64));
    set_block_fails(
        &t,
        "x",
        format!("report={}", block),
        "forged report hash",
        "view_sha256",
    );
    assert!(finding_record(&t, "x").get("report").is_none());
}

#[test]
fn poc_checklist_short_crafted_block_errors_cleanly() {
    let t = T::new();
    let dir = plant(&t, "x");
    write_poc_files(&t);
    let owned = poc_set_args(&t);
    let args: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
    t.zb_ok(&args);
    let path = dir;
    let mut rec = t.read_json(&path);
    rec["poc"]["checklist"].as_array_mut().unwrap().truncate(3);
    t.write_json(&path, &rec);
    let (code, _out, err) = t.run(&["poc", "checklist", "x", "--n", "7", "--status", "pass"]);
    assert_eq!(
        code, 1,
        "short crafted checklist must exit 1, not panic: {}",
        err
    );
    assert!(err.contains("checklist"), "named error: {}", err);
    assert!(!err.contains("panic"), "no panic: {}", err);
    assert_eq!(
        finding_record(&t, "x")["poc"]["checklist"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn poc_receipt_headings_match_poc_view() {
    let t = T::new();
    let dir = plant(&t, "x");
    write_poc_files(&t);
    let owned = poc_set_args(&t);
    let args: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
    t.zb_ok(&args);
    let headings = |name: &str| -> Vec<String> {
        fs::read_to_string(stage_view(&dir, name))
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("## "))
            .map(|l| l.to_string())
            .collect()
    };
    assert_eq!(headings("30_POC.md"), headings("30_POC_RECEIPT.md"));
    let receipt = fs::read_to_string(stage_view(&dir, "30_POC_RECEIPT.md")).unwrap();
    let first_heading = receipt.find("\n## ").unwrap();
    let header = &receipt[..first_heading];
    assert!(
        header.contains("Verdict:"),
        "receipt header verdict: {}",
        header
    );
    assert!(header.contains("Tier:"), "receipt header tier: {}", header);
    assert!(
        header.contains("Evidence"),
        "receipt header evidence: {}",
        header
    );
}

#[test]
fn poc_evidence_outside_the_finding_is_refused_naming_the_base_and_full_path() {
    let t = T::new();
    plant(&t, "x");
    write_poc_files(&t);
    let outside = t.tmp.join("evidence-outside-the-finding.log");
    t.write_text(&outside, "HTTP/1.1 200 OK\n");
    let mut owned = poc_set_args(&t);
    owned.push("--evidence".to_string());
    owned.push(outside.display().to_string());
    let args: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
    let (code, _out, err) = t.run(&args);
    assert_eq!(code, 1, "{}", err);
    assert!(
        err.contains(&format!(
            "poc.evidence[0].path must be relative to the finding directory, without '..': {}",
            outside.display()
        )),
        "{}",
        err
    );
}

fn section_headings(dir: &Path, view_name: &str) -> Vec<String> {
    fs::read_to_string(stage_view(dir, view_name))
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("##"))
        .map(str::to_string)
        .collect()
}

#[test]
fn poc_views_print_rules_checklist_as_section_3_before_steps() {
    let t = T::new();
    let dir = plant(&t, "x");
    t.zb_ok(&["finding", "set", "x", &format!("poc={}", poc_block())]);
    let expected = vec![
        "## 1. Scope",
        "## 2. Rules sources and hashes",
        "## 3. Rules checklist",
        "## 4. Steps",
        "## 5. Observed output",
        "## 6. Negative control",
        "## 7. Fresh-environment rerun",
        "## 8. Hashes",
        "## 9. Residual risk",
        "## 10. Compliance statement",
    ];
    assert_eq!(section_headings(&dir, "30_POC.md"), expected);
    assert_eq!(section_headings(&dir, "30_POC_RECEIPT.md"), expected);
}

// 30_POC.md as zb rendered it up to 0.6 for poc_block(); stores hold its hash.
const POC_VIEW_0_6: &str = "<!-- generated by zb: do not edit; regenerate with: zb stages generate hackerone/acme/x -->
# PoC record

- Finding: x
- Program: hackerone/acme
- Hunt: 
- Asset: api.acme.com
- State: provisional
- Title: Acme API leaks session tokens

- Tier: A
- Verdict: PASS
- Version / digest: acme-api 1.2.3 sha256:abc

## 1. Scope

Scope text for api.acme.com.

## 2. Rules sources and hashes

Rules table text.

## 4. Steps

### 3. Rules checklist

| # | Status | Evidence |
|---|---|---|
| 1 | pass | evidence text |
| 2 | pass | evidence text |
| 3 | pass | evidence text |
| 4 | pass | evidence text |
| 5 | pass | evidence text |
| 6 | pass | evidence text |
| 7 | pass | evidence text |

Step commands text.

## 5. Observed output

Observed output text.

## 6. Negative control

Negative control text.

## 7. Fresh-environment rerun

Fresh rerun text.

## 8. Hashes

Hashes text.

## 9. Residual risk

Residual risk text.

## 10. Compliance statement

Compliance statement text.

";

#[test]
fn poc_view_hash_stored_by_0_6_stays_valid() {
    let t = T::new();
    plant(&t, "x");
    t.zb_ok(&["finding", "set", "x", &format!("poc={}", poc_block())]);
    let path = t.root.join("findings/hackerone/acme/x");
    let mut record = finding_record(&t, "x");
    record["poc"]["view_sha256"] = json!(sha256_hex(POC_VIEW_0_6.as_bytes()));
    t.write_json(&path, &record);
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "doctor must accept the 0.6 hash: {} {}", out, err);
}

/// The PoC receipt of `poc_block` as zb wrote it up to 0.6.
const POC_RECEIPT_0_6: &str = r##"<!-- generated by zb: do not edit; regenerate with: zb stages generate hackerone/acme/x -->
# PoC receipt: x

- Program / engagement: hackerone/acme
- Verdict: PASS
- Tier: A
- Asset: api.acme.com
- Version / digest: acme-api 1.2.3 sha256:abc
- Evidence paths + sha256:
  - none
- Deviations / flags:
  - none
- **Submit was not clicked; the user performs the final submit.**

## 1. Scope

Scope text for api.acme.com.

## 2. Rules sources and hashes

Rules table text.

## 4. Steps

### 3. Rules checklist

| # | Status | Evidence |
|---|---|---|
| 1 | pass | evidence text |
| 2 | pass | evidence text |
| 3 | pass | evidence text |
| 4 | pass | evidence text |
| 5 | pass | evidence text |
| 6 | pass | evidence text |
| 7 | pass | evidence text |

Step commands text.

## 5. Observed output

Observed output text.

## 6. Negative control

Negative control text.

## 7. Fresh-environment rerun

Fresh rerun text.

## 8. Hashes

Hashes text.

## 9. Residual risk

Residual risk text.

## 10. Compliance statement

Compliance statement text.

"##;

/// Leave the PoC view, its hash and the receipt as 0.6 saved them.
fn plant_poc_0_6(t: &T) -> PathBuf {
    let dir = plant(t, "x");
    t.zb_ok(&["finding", "set", "x", &format!("poc={}", poc_block())]);
    let mut record = finding_record(t, "x");
    record["poc"]["view_sha256"] = json!(sha256_hex(POC_VIEW_0_6.as_bytes()));
    t.write_json(&dir, &record);
    t.write_text(&stage_view(&dir, "30_POC.md"), POC_VIEW_0_6);
    t.write_text(&stage_view(&dir, "30_POC_RECEIPT.md"), POC_RECEIPT_0_6);
    dir
}

/// The view files that `check finding` reports under B12.
fn b12_files(t: &T) -> Vec<String> {
    let (_code, out, _err) = check(t, "x");
    lines_with(&out, "B12")
        .iter()
        .filter_map(|line| line.split(['(', ')']).nth(1))
        .map(str::to_string)
        .collect()
}

#[test]
fn check_finding_accepts_a_poc_view_and_receipt_saved_by_0_6() {
    let t = T::new();
    plant_poc_0_6(&t);
    check_clean(&t, "x");
}

#[test]
fn check_finding_flags_a_0_6_poc_view_and_receipt_after_the_record_changes() {
    let t = T::new();
    let dir = plant_poc_0_6(&t);
    let mut record = finding_record(&t, "x");
    record["poc"]["sections"]["observed_output"] = json!("A different response.");
    t.write_json(&dir, &record);
    assert_eq!(b12_files(&t), ["30_POC.md", "30_POC_RECEIPT.md"]);
}

#[test]
fn check_finding_flags_a_hand_edited_0_6_poc_view() {
    let t = T::new();
    let dir = plant_poc_0_6(&t);
    t.write_text(
        &stage_view(&dir, "30_POC.md"),
        &format!("{}tampered\n", POC_VIEW_0_6),
    );
    assert_eq!(b12_files(&t), ["30_POC.md"]);
}

#[test]
fn check_finding_flags_a_hand_edited_0_6_poc_receipt() {
    let t = T::new();
    let dir = plant_poc_0_6(&t);
    t.write_text(
        &stage_view(&dir, "30_POC_RECEIPT.md"),
        &format!("{}tampered\n", POC_RECEIPT_0_6),
    );
    assert_eq!(b12_files(&t), ["30_POC_RECEIPT.md"]);
}
