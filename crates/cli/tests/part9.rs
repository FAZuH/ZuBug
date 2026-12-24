mod common;
use common::*;
use serde_json::Value;
use std::fs;

fn cvss(t: &T, vector: &str) -> Value {
    let out = t.zb_ok(&["cvss", "score", "--vector", vector]);
    serde_json::from_str(&out).expect("cvss output is JSON")
}

fn score_of(v: &Value) -> f64 {
    v["score"].as_f64().expect("numeric score")
}

#[test]
fn cvss31_roundup_trap_rounds_up_not_nearest() {
    let t = T::new();
    let payload = cvss(&t, "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H");
    assert_eq!(score_of(&payload), 8.8);
    assert_eq!(payload["severity"], "high");
    assert_eq!(payload["version"], "3.1");
}

#[test]
fn cvss30_roundup_trap_rounds_up_not_nearest() {
    let t = T::new();
    let payload = cvss(&t, "CVSS:3.0/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H");
    assert_eq!(score_of(&payload), 8.8);
}

#[test]
fn cvss31_canonical_vector_orders_metrics() {
    let t = T::new();
    let payload = cvss(&t, "CVSS:3.1/C:H/S:U/A:H/UI:N/I:H/PR:N/AC:L/AV:N");
    assert_eq!(score_of(&payload), 9.8);
    assert_eq!(payload["severity"], "critical");
    assert_eq!(
        payload["vector"],
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"
    );
}

#[test]
fn cvss31_temporal_score() {
    let t = T::new();
    let payload = cvss(&t, "CVSS:3.1/AV:N/AC:L/PR:H/UI:N/S:U/C:L/I:L/A:N/E:F");
    assert_eq!(score_of(&payload), 3.7);
}

#[test]
fn cvss31_environmental_requirements_lower_score() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H/CR:L/IR:L/AR:L",
    );
    assert_eq!(score_of(&payload), 8.0);
}

#[test]
fn cvss30_environmental_scope_changed() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H/CR:L/IR:L/AR:L",
    );
    assert_eq!(score_of(&payload), 9.1);
}

#[test]
fn cvss20_base_temporal_environmental() {
    let t = T::new();
    let base = cvss(&t, "AV:N/AC:L/Au:N/C:N/I:N/A:C");
    assert_eq!(score_of(&base), 7.8);
    assert_eq!(base["severity"], "high");
    assert_eq!(base["version"], "2.0");
    let temporal = cvss(&t, "AV:N/AC:L/Au:N/C:N/I:N/A:C/E:F/RL:OF/RC:C");
    assert_eq!(score_of(&temporal), 6.4);
    let environmental = cvss(
        &t,
        "AV:N/AC:L/Au:N/C:N/I:N/A:C/E:F/RL:OF/RC:C/CDP:H/TD:H/CR:M/IR:M/AR:H",
    );
    assert_eq!(score_of(&environmental), 9.2);
}

#[test]
fn cvss20_environmental_score_never_negative() {
    let t = T::new();
    let payload = cvss(
        &t,
        "AV:L/AC:H/Au:M/C:P/I:N/A:N/E:F/CDP:N/TD:H/CR:L/IR:M/AR:M",
    );
    assert_eq!(score_of(&payload), 0.0);
}

#[test]
fn cvss20_maximum_vector() {
    let t = T::new();
    let payload = cvss(&t, "AV:N/AC:L/Au:N/C:C/I:C/A:C");
    assert_eq!(score_of(&payload), 10.0);
}

#[test]
fn cvss40_maximum_vector_scores_10() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H",
    );
    assert_eq!(score_of(&payload), 10.0);
    assert_eq!(payload["severity"], "critical");
}

#[test]
fn cvss40_first_example_base() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:4.0/AV:L/AC:L/AT:P/PR:L/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
    );
    assert_eq!(score_of(&payload), 7.3);
}

#[test]
fn cvss40_first_example_environmental() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:N/VC:H/VI:L/VA:L/SC:N/SI:N/SA:N/CR:H/IR:L/AR:L/MAV:N/MAC:H/MVC:H/MVI:L/MVA:L",
    );
    assert_eq!(score_of(&payload), 8.1);
}

#[test]
fn cvss40_first_example_threat_and_environmental() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:4.0/AV:N/AC:H/AT:P/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/E:P/MAC:L/MAT:N/MVC:N/MVI:N/MVA:L",
    );
    assert_eq!(score_of(&payload), 5.5);
}

#[test]
fn cvss40_no_impact_scores_zero() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:N/VI:N/VA:N/SC:N/SI:N/SA:N",
    );
    assert_eq!(score_of(&payload), 0.0);
    assert_eq!(payload["severity"], "none");
}

#[test]
fn cvss40_supplemental_metrics_do_not_change_score() {
    let t = T::new();
    let payload = cvss(
        &t,
        "CVSS:4.0/AV:P/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:H/SA:N/S:P/V:D",
    );
    assert_eq!(score_of(&payload), 8.3);
    assert!(payload["vector"].as_str().unwrap().contains("/S:P/V:D"));
}

#[test]
fn cvss_version_flag_must_match_prefix() {
    let t = T::new();
    let (code, _out, err) = t.run(&[
        "cvss",
        "score",
        "--vector",
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
        "--version",
        "3.0",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("3.1"), "{}", err);
    assert!(err.contains("3.0"), "{}", err);
}

#[test]
fn cvss_unknown_metric_exits_nonzero_naming_metric() {
    let t = T::new();
    let (code, _out, err) = t.run(&[
        "cvss",
        "score",
        "--vector",
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H/XX:N",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("XX"), "{}", err);
}

#[test]
fn cvss_bad_value_exits_nonzero_naming_metric() {
    let t = T::new();
    let (code, _out, err) = t.run(&[
        "cvss",
        "score",
        "--vector",
        "CVSS:3.1/AV:Z/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("AV"), "{}", err);
}

#[test]
fn cvss_missing_base_metric_exits_nonzero_naming_metric() {
    let t = T::new();
    let (code, _out, err) = t.run(&[
        "cvss",
        "score",
        "--vector",
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/C:H/I:H/A:H",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains('S'), "{}", err);
}

#[test]
fn cvss_duplicate_metric_exits_nonzero_naming_metric() {
    let t = T::new();
    let (code, _out, err) = t.run(&[
        "cvss",
        "score",
        "--vector",
        "CVSS:3.1/AV:N/AV:A/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("AV"), "{}", err);
}

fn plant_findings(t: &T) {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/with-id",
        "--title",
        "With",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/no-id",
        "--title",
        "Without",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/empty-id",
        "--title",
        "Empty",
    ]);
    t.zb_ok(&["finding", "set", "with-id", "report_id=example-report-1"]);
    t.zb_ok(&["finding", "set", "empty-id", "report_id=\"\""]);
}

fn finding_ids(out: &str) -> Vec<String> {
    let records: Value = serde_json::from_str(out).expect("JSON array");
    records
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn list_filter_by_report_id_presence() {
    let t = T::new();
    plant_findings(&t);
    let with_ids = finding_ids(&t.zb_ok(&["finding", "list", "--with-report-id", "--json"]));
    assert_eq!(with_ids, vec!["with-id".to_string()]);
    let mut without_ids =
        finding_ids(&t.zb_ok(&["finding", "list", "--without-report-id", "--json"]));
    without_ids.sort();
    assert_eq!(
        without_ids,
        vec!["empty-id".to_string(), "no-id".to_string()]
    );
    let all_ids = finding_ids(&t.zb_ok(&["finding", "list", "--json"]));
    assert_eq!(with_ids.len() + without_ids.len(), all_ids.len());
}

#[test]
fn list_report_id_filters_compose_with_state() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/submitted-no-id",
        "--title",
        "No Id",
        "--state",
        "submitted",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/submitted-with-id",
        "--title",
        "With Id",
        "--state",
        "submitted",
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "submitted-with-id",
        "report_id=example-report-2",
    ]);
    let listed = finding_ids(&t.zb_ok(&[
        "finding",
        "list",
        "--state",
        "submitted",
        "--without-report-id",
        "--json",
    ]));
    assert_eq!(listed, vec!["submitted-no-id".to_string()]);
    let listed = finding_ids(&t.zb_ok(&[
        "finding",
        "list",
        "--state",
        "submitted",
        "--with-report-id",
        "--json",
    ]));
    assert_eq!(listed, vec!["submitted-with-id".to_string()]);
}

#[test]
fn list_report_id_both_flags_is_an_error() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let (code, _out, err) = t.run(&["finding", "list", "--with-report-id", "--without-report-id"]);
    assert_ne!(code, 0);
    assert!(err.contains("--with-report-id"), "{}", err);
    assert!(err.contains("--without-report-id"), "{}", err);
}

fn git_status_entries(directory: &std::path::Path) -> Vec<String> {
    let out = std::process::Command::new("git")
        .args([
            "-C",
            &directory.display().to_string(),
            "status",
            "--porcelain",
            "--untracked-files=all",
        ])
        .output()
        .expect("git status");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut entries: Vec<String> = text.lines().map(|l| l[3..].to_string()).collect();
    entries.sort();
    entries
}

#[test]
fn attach_creates_relative_symlinks_and_is_idempotent() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let source = directory.join(".scratch/evidence/run.txt");
    t.write_text(&source, "run output\n");
    let source_arg = source.display().to_string();
    t.zb_ok(&["finding", "attach", "x", &source_arg]);
    let link = directory.join("attachments/run.txt");
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(
        fs::read_link(&link).unwrap(),
        std::path::PathBuf::from("../.scratch/evidence/run.txt")
    );
    assert_eq!(fs::read_to_string(&link).unwrap(), "run output\n");
    let before = fs::read_link(&link).unwrap();
    t.zb_ok(&["finding", "attach", "x", &source_arg]);
    assert_eq!(fs::read_link(&link).unwrap(), before);
    assert_eq!(
        git_status_entries(&directory),
        vec![".gitignore".to_string(), "NOTES.md".to_string()]
    );
}

#[test]
fn attach_of_a_symlink_keeps_the_given_name() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    t.write_text(&directory.join(".scratch/video/final.mp4"), "video\n");
    let poc = directory.join("POC.mp4");
    std::os::unix::fs::symlink(".scratch/video/final.mp4", &poc).unwrap();

    t.zb_ok(&["finding", "attach", "x", &poc.display().to_string()]);

    assert_eq!(
        fs::read_link(directory.join("attachments/POC.mp4")).unwrap(),
        std::path::PathBuf::from("../.scratch/video/final.mp4")
    );
}

fn attach_setup(t: &T) -> std::path::PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.root.join("findings/hackerone/acme/x")
}

#[test]
fn attach_own_files_links_a_video_inside_the_finding() {
    let t = T::new();
    let directory = attach_setup(&t);
    t.write_text(&directory.join(".scratch/video/final.mp4"), "take\n");
    let poc = directory.join("POC.mp4");
    std::os::unix::fs::symlink(".scratch/video/final.mp4", &poc).unwrap();
    t.zb_ok(&[
        "finding",
        "attach",
        "x",
        &poc.display().to_string(),
        "--own-files",
    ]);
    assert_eq!(
        fs::read_link(directory.join("attachments/POC.mp4")).unwrap(),
        std::path::PathBuf::from("../.scratch/video/final.mp4")
    );
}

#[test]
fn attach_own_files_refuses_a_file_outside_the_finding() {
    let t = T::new();
    let directory = attach_setup(&t);
    let outside = t.tmp.join("elsewhere.txt");
    t.write_text(&outside, "not this finding's\n");
    let (code, _out, err) = t.run(&[
        "finding",
        "attach",
        "x",
        &outside.display().to_string(),
        "--own-files",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("outside the finding directory"), "{}", err);
    assert!(!directory.join("attachments").exists());
}

#[test]
fn attach_own_files_refuses_an_inside_link_that_leaves_the_finding() {
    let t = T::new();
    let directory = attach_setup(&t);
    let outside = t.tmp.join("elsewhere.txt");
    t.write_text(&outside, "not this finding's\n");
    let link = directory.join(".scratch/sneaky.txt");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let (code, _out, err) = t.run(&[
        "finding",
        "attach",
        "x",
        &link.display().to_string(),
        "--own-files",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("outside the finding directory"), "{}", err);
    assert!(!directory.join("attachments").exists());
}

#[test]
fn attach_conflicting_basename_errors_and_keeps_original() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let first = t.tmp.join("first/run.txt");
    t.write_text(&first, "first\n");
    let second = t.tmp.join("second/run.txt");
    t.write_text(&second, "second\n");
    t.zb_ok(&["finding", "attach", "x", &first.display().to_string()]);
    let (code, _out, err) = t.run(&["finding", "attach", "x", &second.display().to_string()]);
    assert_ne!(code, 0);
    assert!(err.contains("run.txt"), "{}", err);
    let link = directory.join("attachments/run.txt");
    assert_eq!(fs::read_to_string(&link).unwrap(), "first\n");
}

#[test]
fn attach_missing_source_creates_nothing() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let good = t.tmp.join("good.txt");
    t.write_text(&good, "good\n");
    let missing = t.tmp.join("missing.txt");
    let (code, _out, err) = t.run(&[
        "finding",
        "attach",
        "x",
        &good.display().to_string(),
        &missing.display().to_string(),
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("missing.txt"), "{}", err);
    assert!(!directory.join("attachments").exists());
}

#[test]
fn attach_rejects_planted_symlink_attachments_dir() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let external = t.tmp.join("external");
    fs::create_dir_all(&external).unwrap();
    std::os::unix::fs::symlink(&external, directory.join("attachments")).unwrap();
    let source = t.tmp.join("run.txt");
    t.write_text(&source, "run\n");
    let (code, _out, err) = t.run(&["finding", "attach", "x", &source.display().to_string()]);
    assert_ne!(code, 0);
    assert!(err.contains("symlink"), "{}", err);
    assert!(
        !external.join("run.txt").exists(),
        "nothing may be created outside the finding"
    );
}

#[test]
fn attach_rejects_broken_attachments_symlink() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    std::os::unix::fs::symlink("missing-target", directory.join("attachments")).unwrap();
    let source = t.tmp.join("run.txt");
    t.write_text(&source, "run\n");
    let (code, _out, err) = t.run(&["finding", "attach", "x", &source.display().to_string()]);
    assert_ne!(code, 0);
    assert!(err.contains("is a symlink"), "{}", err);
}

#[test]
fn attach_case_collision_rejected_before_create() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let upper = t.tmp.join("Run.txt");
    t.write_text(&upper, "upper\n");
    let lower = t.tmp.join("run.txt");
    t.write_text(&lower, "lower\n");
    let (code, _out, err) = t.run(&[
        "finding",
        "attach",
        "x",
        &upper.display().to_string(),
        &lower.display().to_string(),
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("duplicate"), "{}", err);
    assert!(!directory.join("attachments").exists());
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
fn doctor_flags_regular_file_copy_in_attachments() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    t.write_text(&directory.join("attachments/copy.txt"), "copied\n");
    let errors = doctor_errors(&t);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("attachments/copy.txt") && e.contains("not a symlink")),
        "{:?}",
        errors
    );
}

#[test]
fn doctor_flags_attachments_regular_file() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    t.write_text(&directory.join("attachments"), "not a directory\n");
    let errors = doctor_errors(&t);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("attachments") && e.contains("not a directory")),
        "{:?}",
        errors
    );
}

#[test]
fn doctor_flags_symlinked_attachments_dir() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let external = t.tmp.join("external");
    t.write_text(&external.join("real.txt"), "real\n");
    std::os::unix::fs::symlink("real.txt", external.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(&external, directory.join("attachments")).unwrap();
    let errors = doctor_errors(&t);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("attachments") && e.contains("is a symlink")),
        "{:?}",
        errors
    );
}

#[test]
fn doctor_flags_broken_and_absolute_symlinks_in_attachments() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let attachments = directory.join("attachments");
    fs::create_dir_all(&attachments).unwrap();
    std::os::unix::fs::symlink("../.scratch/missing.txt", attachments.join("gone.txt")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", attachments.join("abs.txt")).unwrap();
    let errors = doctor_errors(&t);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("attachments/gone.txt") && e.contains("broken symlink")),
        "{:?}",
        errors
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("attachments/abs.txt") && e.contains("absolute symlink")),
        "{:?}",
        errors
    );
}

#[test]
fn list_report_id_whitespace_only_and_padded() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/ws-only", "--title", "Ws"]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/padded",
        "--title",
        "Padded",
    ]);
    t.zb_ok(&["finding", "set", "ws-only", "report_id=\"   \""]);
    t.zb_ok(&["finding", "set", "padded", "report_id=\"  padded-id  \""]);
    let with_ids = finding_ids(&t.zb_ok(&["finding", "list", "--with-report-id", "--json"]));
    assert_eq!(with_ids, vec!["padded".to_string()]);
    let without_ids = finding_ids(&t.zb_ok(&["finding", "list", "--without-report-id", "--json"]));
    assert_eq!(without_ids, vec!["ws-only".to_string()]);
}

fn plant_x(t: &T) -> std::path::PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.root.join("findings/hackerone/acme/x")
}

fn set_cvss31(t: &T) {
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        "cvss_vector=CVSS:3.1/C:H/S:U/A:H/UI:N/I:H/PR:N/AC:L/AV:N",
    ]);
}

#[test]
fn cvss_finding_set_kind_and_vector_stores_canonical() {
    let t = T::new();
    let record_path = plant_x(&t);
    set_cvss31(&t);
    let record = t.read_json(&record_path);
    assert_eq!(record["severity_type"], "cvss-3.1");
    assert_eq!(
        record["cvss_vector"],
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"
    );
    assert_eq!(record["severity"], Value::Null);
    assert!(
        record.get("severity_score").is_none(),
        "no score is ever stored"
    );
    assert!(
        record.get("severity_band").is_none(),
        "no band is ever stored"
    );
}

#[test]
fn cvss_finding_version_mismatch_rejected() {
    let t = T::new();
    plant_x(&t);
    let (code, _out, err) = t.run(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        "cvss_vector=CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("does not match"), "{}", err);
}

#[test]
fn cvss_finding_invalid_metric_rejected_naming_it() {
    let t = T::new();
    plant_x(&t);
    let (code, _out, err) = t.run(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        "cvss_vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H/XX:N",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("XX"), "{}", err);
}

#[test]
fn cvss_finding_severity_text_rejected() {
    let t = T::new();
    let record_path = plant_x(&t);
    set_cvss31(&t);
    let (code, _out, err) = t.run(&["finding", "set", "x", "severity=high"]);
    assert_ne!(code, 0);
    assert!(err.contains("severity"), "{}", err);
    assert_eq!(t.read_json(&record_path)["severity"], Value::Null);
}

#[test]
fn cvss_finding_vector_on_text_rejected() {
    let t = T::new();
    plant_x(&t);
    let (code, _out, err) = t.run(&[
        "finding",
        "set",
        "x",
        "cvss_vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("cvss_vector"), "{}", err);
}

#[test]
fn cvss_finding_kind_without_vector_rejected() {
    let t = T::new();
    plant_x(&t);
    let (code, _out, err) = t.run(&["finding", "set", "x", "severity_type=cvss-4.0"]);
    assert_ne!(code, 0);
    assert!(err.contains("cvss_vector"), "{}", err);
}

#[test]
fn cvss_finding_bad_severity_type_rejected() {
    let t = T::new();
    plant_x(&t);
    let (code, _out, err) = t.run(&["finding", "set", "x", "severity_type=cvss-9.9"]);
    assert_ne!(code, 0);
    assert!(err.contains("severity_type"), "{}", err);
}

#[test]
fn cvss_finding_switch_back_to_text_clears_vector() {
    let t = T::new();
    let record_path = plant_x(&t);
    set_cvss31(&t);
    t.zb_ok(&["finding", "set", "x", "severity_type=text"]);
    let record = t.read_json(&record_path);
    assert_eq!(record["severity_type"], "text");
    assert_eq!(record["cvss_vector"], Value::Null);
    t.zb_ok(&["finding", "set", "x", "severity=medium"]);
    assert_eq!(t.read_json(&record_path)["severity"], "medium");
}

#[test]
fn cvss_finding_show_derives_per_version() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let cases: [(&str, &str, f64, &str); 4] = [
        ("x20", "AV:N/AC:L/Au:N/C:N/I:N/A:C", 7.8, "high"),
        (
            "x30",
            "CVSS:3.0/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
            8.8,
            "high",
        ),
        (
            "x31",
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
            8.8,
            "high",
        ),
        (
            "x40",
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H",
            10.0,
            "critical",
        ),
    ];
    for (slug, vector, score, band) in cases {
        t.zb_ok(&[
            "finding",
            "new",
            &format!("hackerone/acme/{}", slug),
            "--title",
            "X",
        ]);
        let kind = if slug == "x20" {
            "cvss-2.0"
        } else if slug == "x30" {
            "cvss-3.0"
        } else if slug == "x40" {
            "cvss-4.0"
        } else {
            "cvss-3.1"
        };
        t.zb_ok(&[
            "finding",
            "set",
            slug,
            &format!("severity_type={}", kind),
            &format!("cvss_vector={}", vector),
        ]);
        let shown: Value =
            serde_json::from_str(&t.zb_ok(&["finding", "show", slug])).expect("show JSON");
        assert_eq!(shown["severity_score"], score, "{}", slug);
        assert_eq!(shown["severity_band"], band, "{}", slug);
    }
    t.zb_ok(&["finding", "new", "hackerone/acme/plain", "--title", "Plain"]);
    let shown: Value =
        serde_json::from_str(&t.zb_ok(&["finding", "show", "plain"])).expect("show JSON");
    assert_eq!(shown["severity_score"], Value::Null);
    assert_eq!(shown["severity_band"], Value::Null);
}

#[test]
fn cvss_finding_list_text_shows_computed_line() {
    let t = T::new();
    plant_x(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/plain", "--title", "Plain"]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        "cvss_vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    ]);
    let out = t.zb_ok(&["finding", "list"]);
    let line_for = |needle: &str| {
        out.lines()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line for {}", needle))
            .to_string()
    };
    assert!(
        line_for("hackerone/acme/x").contains("8.8\thigh"),
        "{}",
        out
    );
    assert_eq!(line_for("hackerone/acme/plain").split('\t').count(), 6);
}

#[test]
fn legacy_record_without_severity_fields_unchanged() {
    let t = T::new();
    let record_path = plant_x(&t);
    let mut record = t.read_json(&record_path);
    let obj = record.as_object_mut().unwrap();
    obj.remove("severity_type");
    obj.remove("cvss_vector");
    obj.insert("severity".to_string(), Value::String("high".to_string()));
    t.write_json(&record_path, &record);
    let shown: Value =
        serde_json::from_str(&t.zb_ok(&["finding", "show", "x"])).expect("show JSON");
    assert_eq!(shown["severity"], "high");
    assert_eq!(shown["severity_score"], Value::Null);
    assert_eq!(shown["severity_band"], Value::Null);
    let out = t.zb_ok(&["finding", "list"]);
    let line = out.lines().next().expect("one list line");
    assert_eq!(line.split('\t').count(), 6);
    let (code, out, _err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    assert!(!out.contains("severity"), "{}", out);
}

#[test]
fn doctor_flags_stored_bad_cvss_vector() {
    let t = T::new();
    let record_path = plant_x(&t);
    set_cvss31(&t);
    let mut record = t.read_json(&record_path);
    record["cvss_vector"] =
        Value::String("CVSS:3.1/AV:Z/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H".to_string());
    t.write_json(&record_path, &record);
    let errors = doctor_errors(&t);
    assert!(
        errors.iter().any(|e| e.contains("metric AV")),
        "{:?}",
        errors
    );
}

#[test]
fn doctor_flags_stored_cvss_version_mismatch() {
    let t = T::new();
    let record_path = plant_x(&t);
    set_cvss31(&t);
    let mut record = t.read_json(&record_path);
    record["cvss_vector"] =
        Value::String("CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H".to_string());
    t.write_json(&record_path, &record);
    let errors = doctor_errors(&t);
    assert!(
        errors.iter().any(|e| e.contains("does not match")),
        "{:?}",
        errors
    );
}

#[test]
fn cvss_finding_derived_keys_rejected_on_set() {
    let t = T::new();
    let record_path = plant_x(&t);
    set_cvss31(&t);
    let (code, _out, err) = t.run(&[
        "finding",
        "set",
        "x",
        "severity_score=1.1",
        "severity_band=low",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("severity_score"), "{}", err);
    assert!(err.contains("derived"), "{}", err);
    let (code, _out, err) = t.run(&["finding", "set", "x", "severity_band=low"]);
    assert_ne!(code, 0);
    assert!(err.contains("severity_band"), "{}", err);
    let record = t.read_json(&record_path);
    assert!(record.get("severity_score").is_none());
    assert!(record.get("severity_band").is_none());
    assert_eq!(record["severity_type"], "cvss-3.1");
}

#[test]
fn doctor_flags_stored_derived_severity_keys() {
    let t = T::new();
    let record_path = plant_x(&t);
    set_cvss31(&t);
    let mut record = t.read_json(&record_path);
    record["severity_score"] = serde_json::json!(1.1);
    record["severity_band"] = Value::String("low".to_string());
    t.write_json(&record_path, &record);
    let errors = doctor_errors(&t);
    assert!(
        errors.iter().any(|e| e.contains("severity_score")),
        "{:?}",
        errors
    );
}

#[test]
fn import_rejects_record_with_derived_severity_keys() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let line = serde_json::json!({
        "kind": "finding",
        "record": {
            "id": "y",
            "program": "hackerone/acme",
            "title": "Y",
            "state": "provisional",
            "severity_type": "cvss-3.1",
            "cvss_vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
            "severity_score": 1.1
        }
    });
    let records = t.tmp.join("records.jsonl");
    t.write_text(&records, &format!("{}\n", line));
    let (code, _out, err) = t.run(&["import", "records", records.to_str().unwrap()]);
    assert_ne!(code, 0);
    assert!(err.contains("severity_score"), "{}", err);
    assert!(!t.record_exists(&t.root.join("findings/hackerone/acme/y")));
}

#[test]
fn cvss_score_takes_the_vector_as_a_positional_argument() {
    let t = T::new();
    let vector = "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H";
    assert_eq!(
        t.zb_ok(&["cvss", "score", vector]),
        t.zb_ok(&["cvss", "score", "--vector", vector])
    );
}

#[test]
fn cvss_score_refuses_two_vectors() {
    let t = T::new();
    let vector = "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H";
    let (code, _out, err) = t.run(&["cvss", "score", vector, "--vector", vector]);
    assert_eq!(code, 2, "{}", err);
    assert!(
        err.contains("argument VECTOR: not allowed with argument --vector"),
        "{}",
        err
    );
}
