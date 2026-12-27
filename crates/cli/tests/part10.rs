mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const VECTOR: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H";

fn clean_form() -> String {
    r##"---
platform: hackerone
target: api.acme.com
asset: api.acme.com
weakness: Information Disclosure
cwe: CWE-200 (Exposure of Sensitive Information)
severity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)
title: Acme API leaks session tokens to unauthenticated callers
---

## Summary

An unauthenticated attacker can read session tokens from the public Acme token endpoint. The token service serializes the session for every caller, so anyone who reaches the endpoint receives a valid token.

Affected version: acme-api 1.2.3

## Description

The token handler builds the response from the session record without checking that the caller owns that session. The payload is carried in a `List<Entry>` field; the placeholder <host> stands for the public host. Input reaches the serializer, and the missing ownership check is the defect.

## Steps to reproduce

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

## Suggested fix

Reject unauthenticated requests in the token handler before serializing the session.

## Impact

- Session tokens are exposed to unauthenticated callers.
"##
    .to_string()
}

#[derive(Clone)]
struct Plant {
    slug: String,
    form: Option<String>,
    notes: String,
    cvss: bool,
    bounty: bool,
    scope_asset: String,
}

impl Default for Plant {
    fn default() -> Self {
        Plant {
            slug: "x".to_string(),
            form: Some(clean_form()),
            notes: "# Notes\n".to_string(),
            cvss: true,
            bounty: true,
            scope_asset: "api.acme.com".to_string(),
        }
    }
}

fn plant(t: &T, p: Plant) -> PathBuf {
    t.init();
    if !t.record_exists(&t.root.join("programs/hackerone/acme/program.json")) {
        t.program("hackerone/acme", &[]);
    }
    let scope = format!(
        "scope=[{{\"asset\":\"{}\",\"bounty\":{},\"max_severity\":\"critical\"}}]",
        p.scope_asset, p.bounty
    );
    t.zb_ok(&["program", "set", "acme", &scope]);
    let path = format!("hackerone/acme/{}", p.slug);
    t.zb_ok(&[
        "finding",
        "new",
        &path,
        "--title",
        "Acme API leaks session tokens",
        "--asset",
        "api.acme.com",
    ]);
    if p.cvss {
        t.zb_ok(&[
            "finding",
            "set",
            &p.slug,
            "severity_type=cvss-3.1",
            &format!("cvss_vector={}", VECTOR),
        ]);
    }
    let dir = t.root.join("findings/hackerone/acme").join(&p.slug);
    if let Some(form) = &p.form {
        t.write_text(&dir.join("FORM.md"), form);
    }
    t.write_text(&dir.join("NOTES.md"), &p.notes);
    dir
}

fn check(t: &T, slug: &str) -> (i32, String, String) {
    t.run(&["check", "finding", slug])
}

fn check_clean(t: &T) -> String {
    let (code, out, err) = check(t, "x");
    assert_eq!(code, 0, "clean FORM must pass: out={} err={}", out, err);
    assert!(out.is_empty(), "clean FORM passes silently, got: {}", out);
    out
}

fn lines_with<'a>(out: &'a str, code: &str) -> Vec<&'a str> {
    out.lines().filter(|l| l.starts_with(code)).collect()
}

fn impact_block() -> &'static str {
    "\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n"
}

fn legacy_impact_third(form: &str) -> String {
    let without = form.replace(impact_block(), "\n");
    without.replacen(
        "\n## Steps to reproduce",
        "\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n\n## Steps to reproduce",
        1,
    )
}

#[test]
fn check_finding_clean_form_passes_silently() {
    let t = T::new();
    plant(&t, Plant::default());
    check_clean(&t);
}

#[test]
fn check_finding_b1_severity_mismatch_shows_form_derived_and_scope_max() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace("High; 8.8", "Medium; 5.3"));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "unjustified B1 must fail: {}", out);
    let b1 = lines_with(&out, "B1");
    assert_eq!(b1.len(), 1, "one B1 line expected: {}", out);
    assert!(b1[0].contains("unjustified"), "{}", b1[0]);
    assert!(b1[0].contains("5.3"), "FORM value shown: {}", b1[0]);
    assert!(b1[0].contains("8.8"), "derived score shown: {}", b1[0]);
    assert!(b1[0].contains("high"), "derived band shown: {}", b1[0]);
    assert!(b1[0].contains("critical"), "scope max shown: {}", b1[0]);
}

#[test]
fn check_finding_b1_skipped_without_stored_cvss_vector() {
    let t = T::new();
    let mut p = Plant::default();
    p.cvss = false;
    p.form = Some(clean_form().replace("High; 8.8", "Medium; 5.3"));
    plant(&t, p);
    check_clean(&t);
}

#[test]
fn check_finding_b2_limits_boilerplate_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "the missing ownership check is the defect.",
        "the missing ownership check is the defect. The reproduction is local.",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let b2 = lines_with(&out, "B2");
    assert_eq!(b2.len(), 1, "{}", out);
    assert!(b2[0].contains("unjustified"), "{}", b2[0]);
    assert!(b2[0].contains("boilerplate"), "{}", b2[0]);
}

#[test]
fn check_finding_b2_steps_mock_not_named_in_description_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "curl -s https://api.acme.com/token",
        "python3 mock_server.py",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let b2 = lines_with(&out, "B2");
    assert_eq!(b2.len(), 1, "{}", out);
    assert!(b2[0].contains("mock"), "{}", b2[0]);
}

#[test]
fn check_finding_b2_steps_mock_named_in_description_passes() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(
        clean_form()
            .replace("curl -s https://api.acme.com/token", "python3 mock_server.py")
            .replace(
                "the missing ownership check is the defect.",
                "the missing ownership check is the defect. Requests ran against an in-process mock token service.",
            ),
    );
    plant(&t, p);
    check_clean(&t);
}

#[test]
fn check_finding_b5_missing_front_matter_key_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace("cwe: CWE-200 (Exposure of Sensitive Information)\n", ""));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let b5 = lines_with(&out, "B5");
    assert!(b5.iter().any(|l| l.contains("cwe")), "{}", out);
}

#[test]
fn check_finding_b5_leftover_template_placeholder_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replacen(
        "target: api.acme.com",
        "target: <program scope row, exact>",
        1,
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let b5 = lines_with(&out, "B5");
    assert!(
        b5.iter().any(|l| l.contains("<program scope row, exact>")),
        "exact template token must be named: {}",
        out
    );
}

#[test]
fn check_finding_b5_template_verbatim_warns_placeholders() {
    let t = T::new();
    let template =
        fs::read_to_string(repo_root().join("configs/skills/submit-report/templates/FORM.min.md"))
            .expect("read FORM.min.md template");
    let mut p = Plant::default();
    p.form = Some(template);
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(out.contains("<hackerone | bugcrowd>"), "{}", out);
}

#[test]
fn check_finding_b5_title_with_version_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "title: Acme API leaks session tokens to unauthenticated callers",
        "title: Acme API 1.2.3 leaks session tokens to unauthenticated callers",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B5").iter().any(|l| l.contains("version")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b5_title_over_150_chars_warns() {
    let t = T::new();
    let mut p = Plant::default();
    let long_title = format!("Acme API leaks {}", "session tokens to callers ".repeat(8));
    p.form = Some(clean_form().replace(
        "Acme API leaks session tokens to unauthenticated callers",
        &long_title,
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B5").iter().any(|l| l.contains("150")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b5_title_without_artifact_and_effect_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "title: Acme API leaks session tokens to unauthenticated callers",
        "title: Exposure",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B5")
            .iter()
            .any(|l| l.contains("artifact")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b6_legacy_impact_third_warns_not_hard_fails() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(legacy_impact_third(&clean_form()));
    p.notes =
        "# Notes\n\n## Lint justifications\n\n- B6: platform still uses the legacy field order.\n"
            .to_string();
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_eq!(code, 0, "justified legacy order must pass: {}", out);
    let b6 = lines_with(&out, "B6");
    assert!(!b6.is_empty(), "legacy Impact-third still warns: {}", out);
    assert!(b6[0].contains("justified:"), "{}", b6[0]);
    assert!(!b6[0].contains("unjustified"), "{}", b6[0]);
    assert!(out.contains("order"), "{}", out);
}

#[test]
fn check_finding_b6_banned_section_warns() {
    let t = T::new();
    let mut p = Plant::default();
    let mut form = clean_form();
    form.push_str("\n## How it works\n\nThe handler loads the session.\n");
    p.form = Some(form);
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("banned") && l.contains("How it works")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b6_extra_section_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "\n## Impact",
        "\n## Background\n\nThe vendor shipped this endpoint in 2024.\n\n## Impact",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("extra section") && l.contains("Background")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b6_mermaid_outside_summary_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "\n## Steps to reproduce",
        "\n```mermaid\nflowchart LR\n    A --> B\n```\n\n## Steps to reproduce",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("mermaid") && l.contains("Summary")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b6_second_mermaid_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "\nAffected version:",
        "\n```mermaid\nflowchart LR\n    A --> B\n```\n\n```mermaid\nflowchart LR\n    C --> D\n```\n\nAffected version:",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("mermaid") && l.contains("at most one")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b6_impact_over_four_bullets_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "- Session tokens are exposed to unauthenticated callers.\n",
        "- One.\n- Two.\n- Three.\n- Four.\n- Five.\n",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("Impact") && l.contains("4")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b7_indented_step_fence_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replacen("```bash", "   ```bash", 1));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        !lines_with(&out, "B7").is_empty(),
        "indented step fence no longer counts as a step block (column-0 fences only): {}",
        out
    );
}

#[test]
fn check_finding_b7_missing_actual_marker_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replacen("# actual: 200 with a session token in the body\n", "", 1));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B7")
            .iter()
            .any(|l| l.contains("# actual:")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b7_no_negative_control_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace("Negative control:", "Second request:"));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B7")
            .iter()
            .any(|l| l.contains("negative control")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b8_private_identifiers_in_prose_warn() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(
        clean_form()
            .replace(
                "the missing ownership check is the defect.",
                "the missing ownership check is the defect. Debug notes sat at /home/tester/secret.txt, referenced .scratch/notes.md, ses_abcdef123456, reached from 192.168.1.20, owner jane@example.com. The public resolver 8.8.8.8 and version 10.2 are not private.",
            )
            .replace(
                "curl -s https://api.acme.com/token",
                "/home/tester/tool --target https://api.acme.com/token",
            ),
    );
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let b8 = lines_with(&out, "B8");
    assert!(!b8.is_empty(), "{}", out);
    assert!(b8.iter().any(|l| l.contains("/home/tester")), "{}", out);
    assert!(b8.iter().any(|l| l.contains("ses_abcdef123456")), "{}", out);
    assert!(b8.iter().any(|l| l.contains("192.168.1.20")), "{}", out);
    assert!(b8.iter().any(|l| l.contains("jane@example.com")), "{}", out);
    assert!(b8.iter().any(|l| l.contains(".scratch/")), "{}", out);
    assert_eq!(
        out.matches("/home/tester").count(),
        1,
        "fenced step content is excluded from prose scan: {}",
        out
    );
    assert!(
        !b8.iter().any(|l| l.contains("8.8.8.8")),
        "public IP must not fire: {}",
        out
    );
    assert!(
        !b8.iter().any(|l| l.contains("10.2")),
        "bare version 10.2 must not fire as a private IP: {}",
        out
    );
}

#[test]
fn check_finding_b8_attachment_text_files_scanned() {
    let t = T::new();
    let dir = plant(&t, Plant::default());
    let attachments = dir.join("attachments");
    fs::create_dir_all(&attachments).unwrap();
    t.write_text(
        &attachments.join("notes.txt"),
        "contact jane@example.com from 10.0.0.5\n",
    );
    fs::write(
        attachments.join("blob.bin"),
        b"\xff\x00binary jane@example.com\n",
    )
    .unwrap();
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let b8 = lines_with(&out, "B8");
    assert!(
        b8.iter()
            .any(|l| l.contains("notes.txt") && l.contains("jane@example.com")),
        "{}",
        out
    );
    assert!(
        b8.iter().any(|l| l.contains("10.0.0.5")),
        "private 10/8 quad fires: {}",
        out
    );
    assert_eq!(
        out.matches("jane@example.com").count(),
        1,
        "binary attachment is skipped: {}",
        out
    );
}

#[test]
fn check_finding_b9_target_asset_mismatch_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replacen("target: api.acme.com", "target: other.acme.com", 1));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let b9 = lines_with(&out, "B9");
    assert_eq!(b9.len(), 1, "{}", out);
    assert!(b9[0].contains("other.acme.com"), "{}", b9[0]);
    assert!(b9[0].contains("api.acme.com"), "{}", b9[0]);
}

/// The B9 lines for a finding on `asset` whose FORM names `target`.
fn b9_lines(scope: Value, asset: &str, target: &str) -> Vec<String> {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replacen("target: api.acme.com", &format!("target: {target}"), 1));
    plant(&t, p);
    // `finding set` only takes a literal scope asset, so list it first.
    let listed = json!([{"asset": asset, "bounty": true}]);
    t.zb_ok(&["program", "set", "acme", &format!("scope={listed}")]);
    t.zb_ok(&["finding", "set", "x", &format!("asset={asset}")]);
    t.zb_ok(&["program", "set", "acme", &format!("scope={scope}")]);
    let (_code, out, _err) = check(&t, "x");
    lines_with(&out, "B9")
        .iter()
        .map(|l| l.to_string())
        .collect()
}

#[test]
fn check_finding_b9_accepts_a_target_row_that_covers_the_asset() {
    for (row, asset) in [
        ("github.com/org-alpha/*", "github.com/org-alpha/sample"),
        (
            "https://github.com/org-alpha",
            "github.com/org-alpha/sample",
        ),
        ("*.acme.com", "api.acme.com"),
        ("*", "api.acme.com"),
    ] {
        let scope = json!([{"asset": row, "bounty": true}]);
        assert_eq!(b9_lines(scope, asset, row), Vec::<String>::new(), "{row}");
    }
}

#[test]
fn check_finding_b9_accepts_the_same_repository_in_another_url_form() {
    let scope = json!([{"asset": "github.com/org-alpha/sample", "bounty": true}]);
    assert_eq!(
        b9_lines(
            scope,
            "github.com/org-alpha/sample",
            "https://github.com/org-alpha/sample.git"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn check_finding_b9_refuses_a_target_row_that_does_not_cover_the_asset() {
    let asset = "github.com/org-alpha/sample";
    let glob = "github.com/org-alpha/*";
    for (scope, target) in [
        // excluded, without bounty, or overridden by the asset's own row
        (
            json!([{"asset": glob, "bounty": true, "excluded_assets": [asset]}]),
            glob,
        ),
        (json!([{"asset": glob, "bounty": false}]), glob),
        (
            json!([{"asset": glob, "bounty": true}, {"asset": asset, "bounty": true}]),
            glob,
        ),
        // covers nothing here, or is no scope row at all
        (
            json!([{"asset": glob, "bounty": true}, {"asset": "github.com/other/*", "bounty": true}]),
            "github.com/other/*",
        ),
        (
            json!([{"asset": glob, "bounty": true}]),
            "github.com/org-alpha/sam*",
        ),
        (
            json!([{"asset": glob, "bounty": true}]),
            "github.com/org-alpha/tool",
        ),
    ] {
        let lines = b9_lines(scope.clone(), asset, target);
        assert!(
            lines.iter().any(|l| l.contains("FORM target")),
            "{scope} {target} {lines:?}"
        );
    }
}

#[test]
fn check_finding_b9_bounty_false_alone_passes() {
    let t = T::new();
    let mut p = Plant::default();
    p.bounty = false;
    plant(&t, p);
    check_clean(&t);
}

#[test]
fn check_finding_b9_no_scope_row_for_asset_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.scope_asset = "other.acme.com".to_string();
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B9")
            .iter()
            .any(|l| l.contains("scope row") && l.contains("api.acme.com")),
        "{}",
        out
    );
}

#[test]
fn check_finding_justification_flips_only_its_own_code() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace("High; 8.8", "Medium; 5.3").replace(
        "\n## Impact",
        "\n## Background\n\nThe vendor shipped this endpoint in 2024.\n\n## Impact",
    ));
    p.notes =
        "# Notes\n\n## Lint justifications\n\n- B6: the platform has a Background field.\n- B1: \n"
            .to_string();
    let dir = plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "B1 stays unjustified (empty reason): {}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("B6 justified:")),
        "{}",
        out
    );
    assert!(
        lines_with(&out, "B1")
            .iter()
            .any(|l| l.contains("B1 unjustified:")),
        "{}",
        out
    );
    t.write_text(
        &dir.join("NOTES.md"),
        "# Notes\n\n## Lint justifications\n\n- B6: the platform has a Background field.\n- B1: lowered to the payout cap shown in the warning.\n",
    );
    let (code, out, _err) = check(&t, "x");
    assert_eq!(code, 0, "all warnings justified: {}", out);
    assert!(out.contains("B1 justified:"), "{}", out);
    assert!(out.contains("B6 justified:"), "{}", out);
}

#[test]
fn check_finding_missing_form_is_an_error() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = None;
    plant(&t, p);
    let (code, out, err) = check(&t, "x");
    assert_ne!(code, 0, "out={} err={}", out, err);
    assert!(err.contains("FORM.md"), "{}", err);
}

fn run_mcp(t: &T, lines: &[String]) -> Vec<Value> {
    let mut cmd = Command::new(zb_bin());
    cmd.args(["--root", &t.root.display().to_string(), "mcp"]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp");
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        for line in lines {
            writeln!(stdin, "{}", line).expect("write mcp line");
        }
    }
    let out = child.wait_with_output().expect("wait zb mcp");
    assert_eq!(out.status.code(), Some(0), "mcp server must exit 0");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| {
            serde_json::from_str(l).unwrap_or_else(|e| panic!("bad JSON-RPC line {}: {}", l, e))
        })
        .collect()
}

fn req(id: i32, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

#[test]
fn mcp_zb_check_finding_lists_and_calls_clean_and_dirty() {
    let t = T::new();
    plant(&t, Plant::default());
    let mut bad = Plant::default();
    bad.slug = "y".to_string();
    bad.form = Some(clean_form().replace("High; 8.8", "Medium; 5.3"));
    plant(&t, bad);
    let responses = run_mcp(
        &t,
        &[
            req(
                0,
                "initialize",
                json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}),
            ),
            req(1, "tools/list", json!({})),
            req(
                2,
                "tools/call",
                json!({"name": "check_finding", "arguments": {"ref": "x"}}),
            ),
            req(
                3,
                "tools/call",
                json!({"name": "check_finding", "arguments": {"ref": "y"}}),
            ),
        ],
    );
    let tools = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert!(
        tools
            .iter()
            .any(|tool| tool["name"] == json!("check_finding")),
        "check_finding in tools/list"
    );
    assert_eq!(responses[2]["result"]["isError"], json!(false));
    let clean_text = responses[2]["result"]["content"][0]["text"]
        .as_str()
        .expect("clean text");
    assert!(
        clean_text.is_empty(),
        "clean check is silent: {}",
        clean_text
    );
    assert_eq!(
        responses[3]["result"]["isError"],
        json!(false),
        "lint warnings are a result, not a failed call"
    );
    let dirty_text = responses[3]["result"]["content"][0]["text"]
        .as_str()
        .expect("dirty text");
    assert!(dirty_text.contains("B1 unjustified:"), "{}", dirty_text);
}

#[test]
fn check_finding_help_lists_subcommand() {
    let t = T::new();
    let (code, out, err) = t.run(&["check", "--help"]);
    assert_eq!(code, 1);
    assert!(out.is_empty(), "{}", out);
    assert!(err.contains("\"check\" is an internal command"), "{}", err);
    let (code, out, _err) = t.run(&["check", "finding", "--help"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.contains("check finding"), "{}", out);
}

fn notes_with_b6_bullets(n: usize) -> String {
    if n == 0 {
        return "# Notes\n".to_string();
    }
    let mut s = String::from("# Notes\n\n## Lint justifications\n\n");
    for i in 0..n {
        s.push_str(&format!("- B6: reason number {}.\n", i + 1));
    }
    s
}

fn steps_before_description(form: &str) -> String {
    let steps_start = form.find("## Steps to reproduce").expect("steps heading");
    let fix_start = form.find("## Suggested fix").expect("fix heading");
    let steps_block = &form[steps_start..fix_start];
    let without = format!("{}{}", &form[..steps_start], &form[fix_start..]);
    without.replacen(
        "## Description",
        &format!("{}## Description", steps_block),
        1,
    )
}

fn extra_section_and_five_impact_bullets(form: &str) -> String {
    form.replace(
        "\n## Impact",
        "\n## Background\n\nThe vendor shipped this endpoint in 2024.\n\n## Impact",
    )
    .replace(
        "- Session tokens are exposed to unauthenticated callers.\n",
        "- One.\n- Two.\n- Three.\n- Four.\n- Five.\n",
    )
}

#[test]
fn check_finding_b6_two_warnings_one_bullet_still_fails_then_two_pass() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(extra_section_and_five_impact_bullets(&clean_form()));
    p.notes = notes_with_b6_bullets(1);
    let dir = plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_eq!(
        code, 1,
        "one bullet covers only the first B6 warning: {}",
        out
    );
    let b6 = lines_with(&out, "B6");
    assert_eq!(b6.len(), 2, "{}", out);
    assert!(
        b6[0].contains("B6 justified:"),
        "first consumes the bullet: {}",
        b6[0]
    );
    assert!(
        b6[1].contains("B6 unjustified:"),
        "second has no bullet: {}",
        b6[1]
    );
    t.write_text(&dir.join("NOTES.md"), &notes_with_b6_bullets(2));
    let (code, out, _err) = check(&t, "x");
    assert_eq!(code, 0, "two bullets cover both warnings: {}", out);
    let b6 = lines_with(&out, "B6");
    assert_eq!(b6.len(), 2, "{}", out);
    assert!(b6.iter().all(|l| l.contains("B6 justified:")), "{}", out);
}

#[test]
fn check_finding_justification_bullet_before_heading_ignored() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "\n## Impact",
        "\n## Background\n\nThe vendor shipped this endpoint in 2024.\n\n## Impact",
    ));
    p.notes =
        "# Notes\n\n- B6: bullet before the heading does not count.\n\n## Lint justifications\n"
            .to_string();
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_eq!(code, 1, "{}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("B6 unjustified:")),
        "{}",
        out
    );
}

#[test]
fn check_finding_justification_bullet_after_following_heading_ignored() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "\n## Impact",
        "\n## Background\n\nThe vendor shipped this endpoint in 2024.\n\n## Impact",
    ));
    p.notes = "# Notes\n\n## Lint justifications\n\n## Other notes\n\n- B6: bullet after the next heading does not count.\n".to_string();
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_eq!(code, 1, "{}", out);
    assert!(
        lines_with(&out, "B6")
            .iter()
            .any(|l| l.contains("B6 unjustified:")),
        "{}",
        out
    );
}

#[test]
fn check_finding_template_tokens_and_order_bound_to_checker() {
    let template =
        fs::read_to_string(repo_root().join("configs/skills/submit-report/templates/FORM.min.md"))
            .expect("read FORM.min.md template");
    let headings: Vec<String> = template
        .lines()
        .filter_map(|l| l.strip_prefix("## "))
        .map(|h| h.trim().to_string())
        .collect();
    assert_eq!(
        headings,
        vec![
            "Summary".to_string(),
            "Description".to_string(),
            "Steps to reproduce".to_string(),
            "Suggested fix".to_string(),
            "Impact".to_string(),
        ],
        "template H2 order must equal the checker expected order (Impact last)"
    );
    let expected_tokens: Vec<&str> = vec![
        "<hackerone | bugcrowd>",
        "<covering scope row, as written>",
        "<asset>",
        "<weakness picker entry (HackerOne) | VRT node (Bugcrowd)>",
        "CWE-<id>",
        "(<name>)",
        "<rating>",
        "<score>",
        "<version>",
        "<vector>",
        "<one line: artifact, concrete effect; no version>",
        "<One short paragraph: the mechanism",
        "<Optional: one Mermaid diagram of the flow.",
        "<commit, tag or package@version>",
        "<Root cause with file:line and permalinks.",
        "<Optional last paragraph: limits that constrain a claim",
        "<concrete outcome the PoC showed>",
        "<action>",
        "<command>",
        "<what a correct system prints>",
        "<what it printed>",
        "<negative control: the same action without the payload>",
        "<no effect>",
        "<Optional: the minimal correct fix, naming the function and the check.>",
    ];
    for tok in &expected_tokens {
        assert!(
            template.contains(tok),
            "template no longer contains placeholder token '{}'",
            tok
        );
    }
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(template);
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let warned: std::collections::BTreeSet<String> = lines_with(&out, "B5")
        .iter()
        .filter(|l| l.contains("placeholder"))
        .filter_map(|l| l.split('\'').nth(1).map(|s| s.to_string()))
        .collect();
    let expected: std::collections::BTreeSet<String> =
        expected_tokens.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        warned, expected,
        "checker PLACEHOLDER_TOKENS drifted from the template token set"
    );
}

#[test]
fn check_finding_b8_env_username_in_prose_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "the missing ownership check is the defect.",
        "the missing ownership check is the defect. The run was driven by sentineluser9.",
    ));
    plant(&t, p);
    let (code, out, _err) = t.run_env(&["check", "finding", "x"], &[("USER", "sentineluser9")]);
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B8")
            .iter()
            .any(|l| l.contains("sentineluser9")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b8_env_hostname_in_prose_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "the missing ownership check is the defect.",
        "the missing ownership check is the defect. The lab machine sentinelhost42 hosted the run.",
    ));
    plant(&t, p);
    let (code, out, _err) = t.run_env(
        &["check", "finding", "x"],
        &[("HOSTNAME", "sentinelhost42")],
    );
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B8")
            .iter()
            .any(|l| l.contains("sentinelhost42")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b8_env_username_inside_fence_passes() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "curl -s https://api.acme.com/token",
        "/opt/sentineluser9/tool --target https://api.acme.com/token",
    ));
    plant(&t, p);
    let (code, out, err) = t.run_env(&["check", "finding", "x"], &[("USER", "sentineluser9")]);
    assert_eq!(
        code, 0,
        "fenced content is excluded from prose scan: {} {}",
        out, err
    );
    assert!(out.is_empty(), "{}", out);
}

#[test]
fn check_finding_b8_literal_dollar_user_warns() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace(
        "the missing ownership check is the defect.",
        "the missing ownership check is the defect. The script printed $USER in its banner.",
    ));
    plant(&t, p);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B8").iter().any(|l| l.contains("$USER")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b8_attachments_symlink_dir_warns_without_scanning() {
    let t = T::new();
    let dir = plant(&t, Plant::default());
    let real = dir.join("real-attachments");
    fs::create_dir_all(&real).unwrap();
    t.write_text(&real.join("notes.txt"), "jane@example.com\n");
    std::os::unix::fs::symlink(&real, dir.join("attachments")).unwrap();
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B8")
            .iter()
            .any(|l| l.contains("symlink") && l.contains("attachments/")),
        "{}",
        out
    );
    assert!(
        !out.contains(&t.tmp.display().to_string()),
        "warning output must not leak the absolute store path: {}",
        out
    );
    assert!(
        !out.contains("jane@example.com"),
        "symlinked dir must not be scanned: {}",
        out
    );
}

#[test]
fn check_finding_b8_does_not_read_an_attachment_outside_the_finding() {
    let t = T::new();
    let dir = plant(&t, Plant::default());
    let attachments = dir.join("attachments");
    fs::create_dir_all(&attachments).unwrap();
    t.write_text(&t.tmp.join("mail.txt"), "jane@example.com\n");
    std::os::unix::fs::symlink(t.tmp.join("mail.txt"), attachments.join("mail.txt")).unwrap();
    // One that stays in the finding is still read.
    t.write_text(&dir.join(".scratch/run.txt"), "john@example.com\n");
    std::os::unix::fs::symlink("../.scratch/run.txt", attachments.join("run.txt")).unwrap();
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    let lines = lines_with(&out, "B8");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("attachments/mail.txt was not scanned")),
        "{}",
        out
    );
    assert!(!out.contains("jane@example.com"), "{}", out);
    assert!(
        lines.iter().any(|l| l.contains("john@example.com")),
        "{}",
        out
    );
    assert!(!out.contains(&t.tmp.display().to_string()), "{}", out);
}

#[test]
fn check_finding_b8_says_when_an_attachment_name_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let t = T::new();
    let dir = plant(&t, Plant::default());
    fs::create_dir_all(dir.join("attachments")).unwrap();
    let name = std::ffi::OsStr::from_bytes(b"mail\xff.txt");
    t.write_text(&dir.join("attachments").join(name), "jane@example.com\n");
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B8")
            .iter()
            .any(|l| l.contains("not UTF-8") && l.contains("not scanned")),
        "{}",
        out
    );
}

#[test]
fn check_finding_b8_attachments_unreadable_dir_warns_without_scanning() {
    if std::env::var("USER").map(|v| v == "root").unwrap_or(false) {
        return;
    }
    let t = T::new();
    let dir = plant(&t, Plant::default());
    let att = dir.join("attachments");
    fs::create_dir_all(&att).unwrap();
    t.write_text(&att.join("notes.txt"), "jane@example.com\n");
    fs::set_permissions(&att, fs::Permissions::from_mode(0o000)).unwrap();
    let (code, out, _err) = check(&t, "x");
    fs::set_permissions(&att, fs::Permissions::from_mode(0o700)).unwrap();
    assert_ne!(code, 0, "{}", out);
    assert!(
        lines_with(&out, "B8")
            .iter()
            .any(|l| l.contains("unreadable") && l.contains("attachments/")),
        "{}",
        out
    );
    assert!(
        !out.contains(&t.tmp.display().to_string()),
        "warning output must not leak the absolute store path: {}",
        out
    );
    assert!(
        !out.contains("jane@example.com"),
        "unreadable dir must not be scanned: {}",
        out
    );
}

#[test]
fn check_finding_b5_platform_key_not_required() {
    let t = T::new();
    let mut p = Plant::default();
    p.form = Some(clean_form().replace("platform: hackerone\n", ""));
    plant(&t, p);
    check_clean(&t);
}

#[test]
fn check_finding_b6_permutations_x_justification_counts() {
    let cases: Vec<(&str, String, usize)> = vec![
        ("correct-order", clean_form(), 0),
        ("impact-third", legacy_impact_third(&clean_form()), 1),
        (
            "steps-before-description",
            steps_before_description(&clean_form()),
            1,
        ),
        (
            "missing-impact",
            clean_form().replace(impact_block(), "\n"),
            1,
        ),
    ];
    for (name, form, expected_b6) in cases {
        for bullets in 0..=2usize {
            let t = T::new();
            let mut p = Plant::default();
            p.form = Some(form.clone());
            p.notes = notes_with_b6_bullets(bullets);
            plant(&t, p);
            let (code, out, err) = check(&t, "x");
            let b6 = lines_with(&out, "B6");
            let justified = b6.iter().filter(|l| l.contains("B6 justified:")).count();
            let unjustified = b6.iter().filter(|l| l.contains("B6 unjustified:")).count();
            let exp_justified = bullets.min(expected_b6);
            assert_eq!(
                b6.len(),
                expected_b6,
                "case {} bullets {} err={}: {}",
                name,
                bullets,
                err,
                out
            );
            assert_eq!(
                justified, exp_justified,
                "case {} bullets {}",
                name, bullets
            );
            assert_eq!(
                unjustified,
                expected_b6 - exp_justified,
                "case {} bullets {}",
                name,
                bullets
            );
            assert_eq!(
                code,
                if unjustified > 0 { 1 } else { 0 },
                "case {} bullets {}: {}",
                name,
                bullets,
                out
            );
            assert!(
                out.lines().all(|l| l.starts_with("B6")),
                "only B6 warnings expected in case {}: {}",
                name,
                out
            );
        }
    }
}
