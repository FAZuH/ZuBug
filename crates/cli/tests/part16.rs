mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const REF: &str = "hackerone/acme/x";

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

fn git_status(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("run git")
}

fn local_finding(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", REF, "--title", "Sync bug"]);
    let dir = t.root.join("findings/hackerone/acme/x");
    t.write_text(&dir.join("FORM.md"), "local form\n");
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    dir
}

fn zb_at(t: &T, root: &Path, args: &[&str]) -> (i32, String, String) {
    let mut full: Vec<String> = vec!["--root".to_string(), root.display().to_string()];
    full.extend(args.iter().map(|s| s.to_string()));
    let refs: Vec<&str> = full.iter().map(|s| s.as_str()).collect();
    t.run_no_root(&refs)
}

fn zb_at_ok(t: &T, root: &Path, args: &[&str]) -> String {
    let (code, out, err) = zb_at(t, root, args);
    assert_eq!(code, 0, "zb_at {:?} failed: {}", args, err);
    out
}

fn server_finding(t: &T) -> (PathBuf, PathBuf) {
    let server_root = t.tmp.join("server-store");
    zb_at_ok(t, &server_root, &["init"]);
    zb_at_ok(t, &server_root, &["program", "add", "hackerone/acme"]);
    zb_at_ok(
        t,
        &server_root,
        &["finding", "new", REF, "--title", "Sync bug"],
    );
    let dir = server_root.join("findings/hackerone/acme/x");
    t.write_text(&dir.join("FORM.md"), "server form\n");
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    zb_at_ok(
        t,
        &server_root,
        &["finding", "commit", REF, "--kind", "form"],
    );
    (server_root, dir)
}

#[test]
fn test_finding_git_init_tracks_user_facing_files_and_updateinstead() {
    let t = T::new();
    let dir = local_finding(&t);
    t.zb_ok(&["finding", "git-init", REF]);
    assert_eq!(
        git_out(&dir, &["config", "--get", "receive.denyCurrentBranch"]),
        "updateInstead"
    );
    let ignored = git_status(&dir, &["check-ignore", "FORM.md"]);
    assert!(!ignored.status.success(), "FORM.md must not be ignored");
    let status = git_out(&dir, &["status", "--porcelain"]);
    assert!(status.contains("FORM.md"), "status: {}", status);
    assert!(!status.contains("finding.json"), "status: {}", status);
}

#[test]
fn test_doctor_warns_on_leftover_finding_json() {
    let t = T::new();
    let dir = local_finding(&t);
    t.zb_ok(&["finding", "git-init", REF]);
    // A leftover pre-SQLite record file is never read (the row in store.db is
    // the record); doctor surfaces it as an unexpected entry, not an error.
    t.write_text(&dir.join("finding.json"), "{}\n");
    let (code, out, err) = t.run(&["doctor", "--json"]);
    let payload: Value = serde_json::from_str(&out)
        .unwrap_or_else(|_| panic!("doctor json: out={} err={}", out, err));
    let errors_empty = payload["errors"]
        .as_array()
        .map(|a| a.is_empty())
        .unwrap_or(false);
    assert_eq!(
        code == 0,
        errors_empty,
        "doctor exit matches errors: {}",
        out
    );
    let warnings: Vec<String> = payload["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|e| e.as_str().map(|s| s.to_string()))
        .collect();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("finding.json") && w.contains("unexpected entry")),
        "leftover finding.json warned as unexpected entry: {:?}",
        warnings
    );
}

#[test]
fn test_finding_git_init_migrates_old_gitignore() {
    let t = T::new();
    let dir = local_finding(&t);
    t.write_text(
        &dir.join(".gitignore"),
        "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/finding.json\n!/POC.mp4\n",
    );
    let ignored_before = git_status(&dir, &["check-ignore", "finding.json"]);
    assert!(
        !ignored_before.status.success(),
        "old whitelist tracks finding.json (not ignored)"
    );
    let out = t.zb_ok(&["finding", "git-init", REF]);
    assert!(out.contains("updated .gitignore"), "{}", out);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n"
    );
    let ignored_after = git_status(&dir, &["check-ignore", "finding.json"]);
    assert!(
        ignored_after.status.success(),
        "finding.json ignored after migration"
    );
    let status = git_out(&dir, &["status", "--porcelain"]);
    assert!(status.contains("FORM.md"), "{}", status);
}

#[test]
fn test_updateinstead_push_semantics() {
    let t = T::new();
    let (_server_root, server_dir) = server_finding(&t);
    let clone = t.tmp.join("clone");
    git_out(
        &t.tmp,
        &[
            "clone",
            &server_dir.display().to_string(),
            &clone.display().to_string(),
        ],
    );
    let commit_form = |dir: &Path, text: &str| {
        t.write_text(&dir.join("FORM.md"), text);
        run_git(dir, &["add", "FORM.md"]);
        run_git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "form edit",
            ],
        );
    };
    commit_form(&clone, "pushed form\n");
    let push = git_status(&clone, &["push", "origin", "main"]);
    assert!(
        push.status.success(),
        "clean fast-forward push succeeds: {}",
        String::from_utf8_lossy(&push.stderr)
    );
    assert_eq!(
        fs::read_to_string(server_dir.join("FORM.md")).unwrap(),
        "pushed form\n",
        "server worktree updated in place"
    );
    t.write_text(&server_dir.join("FORM.md"), "dirty server edit\n");
    commit_form(&clone, "second push\n");
    let push2 = git_status(&clone, &["push", "origin", "main"]);
    assert!(
        !push2.status.success(),
        "dirty server worktree must refuse the push"
    );
    assert_eq!(
        fs::read_to_string(server_dir.join("FORM.md")).unwrap(),
        "dirty server edit\n",
        "server worktree untouched by refused push"
    );
}
