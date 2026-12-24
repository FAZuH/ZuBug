mod common;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const VECTOR: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H";
const ASSET: &str = "api.acme.com";
const REF: &str = "hackerone/acme/x";

fn clean_form() -> String {
    "---\nplatform: hackerone\ntarget: api.acme.com\nasset: api.acme.com\nweakness: Information Disclosure\ncwe: CWE-200 (Exposure of Sensitive Information)\nseverity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)\ntitle: Acme API leaks session tokens to unauthenticated callers\n---\n\n## Summary\n\nAn unauthenticated attacker can read session tokens from the public Acme token endpoint. The token service serializes the session for every caller, so anyone who reaches the endpoint receives a valid token.\n\nAffected version: acme-api 1.2.3\n\n## Description\n\nThe token handler builds the response from the session record without checking that the caller owns that session. The payload is carried in a `List<Entry>` field. Input reaches the serializer, and the missing ownership check is the defect.\n\n## Steps to reproduce\n\n1. Request the token endpoint without credentials.\n\n```bash\ncurl -s https://api.acme.com/token\n# expected: 401 with no token in the body\n# actual: 200 with a session token in the body\n```\n\n2. Negative control: the same request for a public identifier that has no session.\n\n```bash\ncurl -s https://api.acme.com/public\n# expected: 401 with no token in the body\n# actual: 401 with no token in the body\n```\n\n## Suggested fix\n\nReject unauthenticated requests in the token handler before serializing the session.\n\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n".to_string()
}

fn plant(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"max_severity\":\"critical\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        REF,
        "--title",
        "Acme API leaks session tokens",
        "--asset",
        ASSET,
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        &format!("cvss_vector={}", VECTOR),
    ]);
    let dir = t.root.join("findings/hackerone/acme/x");
    t.write_text(&dir.join("FORM.md"), &clean_form());
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    dir
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(t: &T, args: &[&str]) -> (i32, String, String) {
    let mut full: Vec<&str> = vec!["finding", "commit", REF];
    full.extend(args.iter().copied());
    t.run(&full)
}

fn commit_ok(t: &T, args: &[&str]) -> String {
    let (code, out, err) = commit(t, args);
    assert_eq!(code, 0, "commit {:?} failed: {}", args, err);
    out
}

fn baseline(t: &T) {
    commit_ok(t, &["--kind", "form"]);
}

fn tip_subject(dir: &Path) -> String {
    git_out(dir, &["log", "-1", "--format=%s"])
}

fn tip_body_lines(dir: &Path) -> Vec<String> {
    let raw = git_out(dir, &["log", "-1", "--format=%B"]);
    let lines: Vec<String> = raw.lines().map(|s| s.to_string()).collect();
    assert_eq!(
        lines.get(1).map(|s| s.as_str()),
        Some(""),
        "subject/body separator: {:?}",
        lines
    );
    lines[2..].to_vec()
}

fn short_head(dir: &Path) -> String {
    git_out(dir, &["rev-parse", "--short", "HEAD"])
}

#[test]
fn test_finding_commit_form_default_title_body_and_sha256_pin() {
    let t = T::new();
    let dir = plant(&t);
    let out = commit_ok(&t, &["--kind", "form"]);
    assert_eq!(out.trim(), short_head(&dir), "prints resulting short sha");
    assert_eq!(tip_subject(&dir), "form: update FORM.md");
    let expected_pin = format!("form-pin: sha256:{}", sha256_hex(clean_form().as_bytes()));
    assert_eq!(
        tip_body_lines(&dir),
        vec![
            "kind: form".to_string(),
            format!("finding: {}", REF),
            expected_pin,
            "files: .gitignore, FORM.md, NOTES.md".to_string(),
        ]
    );
}

#[test]
fn test_finding_commit_notes_override_and_commit_pin() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let prior = short_head(&dir);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\ntypo fix\n");
    commit_ok(&t, &["--kind", "notes", "--title", "fix typo in notes"]);
    assert_eq!(tip_subject(&dir), "notes: fix typo in notes");
    assert_eq!(
        tip_body_lines(&dir),
        vec![
            "kind: notes".to_string(),
            format!("finding: {}", REF),
            format!("form-pin: commit:{}", prior),
            "files: NOTES.md".to_string(),
        ]
    );
    // Title already carrying the own-kind prefix is stripped, not doubled.
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nsecond fix\n");
    commit_ok(
        &t,
        &["--kind", "notes", "--title", "notes: already prefixed"],
    );
    assert_eq!(tip_subject(&dir), "notes: already prefixed");
}

#[test]
fn test_finding_commit_wrong_prefix_title_rejected() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let before = short_head(&dir);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nchange\n");
    let (code, _out, err) = commit(&t, &["--kind", "form", "--title", "notes: wrong kind"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("notes"), "supplied prefix named: {}", err);
    assert!(err.contains("form"), "kind named: {}", err);
    assert_eq!(short_head(&dir), before, "no commit created");
}

#[test]
fn test_finding_commit_note_line_only() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nchange\n");
    commit_ok(&t, &["--kind", "notes", "--note", "agent intent here"]);
    let body = tip_body_lines(&dir);
    assert_eq!(
        body.last().map(|s| s.as_str()),
        Some("note: agent intent here")
    );
    let raw = git_out(&dir, &["log", "-1", "--format=%B"]);
    assert_eq!(raw.matches("agent intent here").count(), 1, "{}", raw);
    assert_eq!(raw.matches("note:").count(), 1, "{}", raw);
}

#[test]
fn test_finding_commit_video_round_derived_and_explicit() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    for expected in ["v1", "v2"] {
        let notes = format!("# Notes\n\nvideo change {}\n", expected);
        t.write_text(&dir.join("NOTES.md"), &notes);
        commit_ok(&t, &["--kind", "video"]);
        assert_eq!(tip_subject(&dir), format!("video: {}", expected));
        assert!(tip_body_lines(&dir)
            .iter()
            .any(|l| l == &format!("round: {}", expected)));
    }
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nexplicit round\n");
    commit_ok(&t, &["--kind", "video", "--round", "7"]);
    assert_eq!(tip_subject(&dir), "video: v7");
    assert!(tip_body_lines(&dir).iter().any(|l| l == "round: v7"));
}

#[test]
fn test_finding_commit_empty_refuses() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let before = short_head(&dir);
    let (code, _out, err) = commit(&t, &["--kind", "form"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("nothing staged"), "{}", err);
    assert_eq!(short_head(&dir), before, "no new commit");
}

#[test]
fn test_finding_commit_refuses_form_vn_file() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let before = short_head(&dir);
    t.write_text(&dir.join("FORM.v2.md"), "backup\n");
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nchange\n");
    let (code, _out, err) = commit(&t, &["--kind", "notes"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("FORM.v2.md"), "{}", err);
    assert_eq!(short_head(&dir), before, "no new commit");
}

#[test]
fn test_finding_commit_non_repo_refuses() {
    let t = T::new();
    let dir = plant(&t);
    fs::remove_dir_all(dir.join(".git")).unwrap();
    let (code, _out, err) = commit(&t, &["--kind", "form"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("git-init"), "{}", err);
}

#[test]
fn test_check_finding_b16_dirty_warns_and_justification_clears() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let (code, out, err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 0, "clean tree silent: out={} err={}", out, err);
    assert!(out.is_empty(), "{}", out);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\ndirty edit\n");
    let (code, out, _err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 1, "dirty unjustified must fail: {}", out);
    assert!(out.contains("B16 unjustified"), "{}", out);
    assert!(out.contains("dirty"), "{}", out);
    t.write_text(
        &dir.join("NOTES.md"),
        "# Notes\n\ndirty edit\n\n## Lint justifications\n- B16: notes edit in progress\n",
    );
    let (code, out, _err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 0, "justified dirty passes: {}", out);
    assert!(out.contains("B16 justified"), "{}", out);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    let (code, out, _err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 0, "restored clean: {}", out);
    assert!(out.is_empty(), "{}", out);
}

#[test]
fn test_check_finding_b16_form_backup_warns() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    t.write_text(&dir.join("FORM.v2.md"), "backup\n");
    let (code, out, _err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("B16 unjustified"), "{}", out);
    assert!(out.contains("FORM.v2.md"), "{}", out);
    fs::remove_file(dir.join("FORM.v2.md")).unwrap();
    let (code, out, _err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.is_empty(), "{}", out);
}

#[test]
fn test_check_finding_b16_absent_repo_silent() {
    let t = T::new();
    let dir = plant(&t);
    fs::remove_dir_all(dir.join(".git")).unwrap();
    let (code, out, err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 0, "no repo, no B16: out={} err={}", out, err);
    assert!(out.is_empty(), "{}", out);
}

#[test]
fn test_finding_commit_video_round_derives_max_numeric_plus_one() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    for subject in ["video: vX", "video: v2 extra", "video: v7"] {
        t.write_text(
            &dir.join("NOTES.md"),
            &format!("# Notes\n\nhand commit {}\n", subject),
        );
        run_git(&dir, &["add", "-A"]);
        run_git(
            &dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                subject,
            ],
        );
    }
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nauto round\n");
    commit_ok(&t, &["--kind", "video"]);
    assert_eq!(tip_subject(&dir), "video: v8");
    assert!(tip_body_lines(&dir).iter().any(|l| l == "round: v8"));
}

#[test]
fn test_finding_commit_title_prefix_case_insensitive() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nown upper\n");
    commit_ok(&t, &["--kind", "form", "--title", "FORM: upper own"]);
    assert_eq!(tip_subject(&dir), "form: upper own");
    let before = short_head(&dir);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\nother upper\n");
    let (code, _out, err) = commit(&t, &["--kind", "form", "--title", "Notes: wrong case"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("Notes"), "supplied prefix named: {}", err);
    assert!(err.contains("form"), "kind named: {}", err);
    assert_eq!(short_head(&dir), before, "no commit created");
}

#[test]
fn test_finding_commit_round_rejected_for_non_video() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let before = short_head(&dir);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\npending\n");
    let (code, _out, err) = commit(&t, &["--kind", "notes", "--round", "3"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("--round"), "{}", err);
    assert!(err.contains("video"), "{}", err);
    assert_eq!(short_head(&dir), before, "no commit created");
    assert!(
        git_out(&dir, &["status", "--porcelain"]).contains("NOTES.md"),
        "change left unstaged"
    );
}

#[test]
fn test_finding_commit_empty_note_rejected() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let before = short_head(&dir);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\npending\n");
    let (code, _out, err) = commit(&t, &["--kind", "notes", "--note", ""]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("--note"), "{}", err);
    assert_eq!(short_head(&dir), before, "no commit created");
}

fn write_notes_update(dir: &Path, verdict: &str) {
    // Dirty a whitelisted finding file with a poc-stage update, so the tree
    // is B16-unjustified until it is committed.
    fs::write(
        dir.join("NOTES.md"),
        format!("# Notes\n\npoc verdict: {}\n", verdict),
    )
    .unwrap();
}

#[test]
fn test_finding_commit_notes_kind_commits_notes_and_clears_b16() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let prior = short_head(&dir);
    write_notes_update(&dir, "PASS");
    let (code, out, _err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 1, "dirty NOTES.md must fail: {}", out);
    assert!(out.contains("B16 unjustified"), "{}", out);
    commit_ok(&t, &["--kind", "notes"]);
    assert_eq!(tip_subject(&dir), "notes: update NOTES.md");
    assert_eq!(
        tip_body_lines(&dir),
        vec![
            "kind: notes".to_string(),
            format!("finding: {}", REF),
            format!("form-pin: commit:{}", prior),
            "files: NOTES.md".to_string(),
        ]
    );
    let (code, out, err) = t.run(&["check", "finding", "x"]);
    assert_eq!(code, 0, "B16 cleared after commit: out={} err={}", out, err);
    assert!(out.is_empty(), "{}", out);
}

#[test]
fn test_poc_stage_record_update_leaves_finding_tree_clean_and_no_b16() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    t.zb_ok(&["finding", "set", "x", "state=poc"]);
    assert!(
        git_out(&dir, &["status", "--porcelain"]).is_empty(),
        "the finding record lives in store.db, not in the finding git tree"
    );
    let (code, out, err) = t.run(&["check", "finding", "x"]);
    assert_eq!(
        code, 0,
        "a virtual record update is not B16: out={} err={}",
        out, err
    );
    assert!(out.is_empty(), "{}", out);
}

#[test]
fn test_finding_commit_notes_title_prefix() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    write_notes_update(&dir, "PASS");
    commit_ok(&t, &["--kind", "notes", "--title", "notes: poc verdict"]);
    assert_eq!(tip_subject(&dir), "notes: poc verdict");
    let before = short_head(&dir);
    write_notes_update(&dir, "NEEDS_APPROVAL");
    let (code, _out, err) = commit(&t, &["--kind", "form", "--title", "notes: wrong kind"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("notes:"), "supplied prefix named: {}", err);
    assert!(err.contains("form"), "kind named: {}", err);
    assert_eq!(short_head(&dir), before, "no commit created");
}

#[test]
fn test_finding_commit_unknown_kind_rejected() {
    let t = T::new();
    let dir = plant(&t);
    baseline(&t);
    let before = short_head(&dir);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\npending\n");
    let (code, _out, err) = commit(&t, &["--kind", "bogus"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("form|notes|video"), "{}", err);
    assert!(err.contains("bogus"), "{}", err);
    assert_eq!(short_head(&dir), before, "no commit created");
    assert!(
        git_out(&dir, &["status", "--porcelain"]).contains("NOTES.md"),
        "change left unstaged"
    );
}

#[test]
fn test_finding_commit_notes_without_form_omits_pin() {
    let t = T::new();
    let dir = plant(&t);
    fs::remove_file(dir.join("FORM.md")).unwrap();
    commit_ok(&t, &["--kind", "notes"]);
    assert_eq!(
        tip_body_lines(&dir),
        vec![
            "kind: notes".to_string(),
            format!("finding: {}", REF),
            "files: .gitignore, NOTES.md".to_string(),
        ]
    );
}

#[test]
fn test_finding_commit_form_kind_without_form_refuses() {
    let t = T::new();
    let dir = plant(&t);
    fs::remove_file(dir.join("FORM.md")).unwrap();
    let (code, _out, err) = commit(&t, &["--kind", "form"]);
    assert_ne!(code, 0, "a form commit needs FORM.md");
    assert!(err.contains("FORM.md not found"), "{}", err);
}
