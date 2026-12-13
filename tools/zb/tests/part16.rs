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
fn test_doctor_clean_with_finding_json_present() {
    let t = T::new();
    local_finding(&t);
    t.zb_ok(&["finding", "git-init", REF]);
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
    for key in ["errors", "warnings"] {
        for entry in payload[key].as_array().cloned().unwrap_or_default() {
            let text = entry.as_str().unwrap_or_default();
            assert!(!text.contains("finding.json"), "{}: {}", key, text);
        }
    }
}

#[test]
fn test_sync_setup_adds_remote_fetches_and_prints_ahead_behind() {
    let t = T::new();
    let (_server_root, server_dir) = server_finding(&t);
    let dir = local_finding(&t);
    t.zb_ok(&["finding", "commit", REF, "--kind", "form"]);
    let (code, out, err) = t.run(&[
        "finding",
        "sync-setup",
        REF,
        "--remote-url",
        &server_dir.display().to_string(),
    ]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("ahead/behind"), "{}", out);
    assert!(out.contains("1/1"), "diverged 1/1: {}", out);
    assert_eq!(
        git_out(&dir, &["remote", "get-url", "host"]),
        server_dir.display().to_string()
    );
    let remote_head = git_out(&dir, &["rev-parse", "refs/remotes/host/main"]);
    assert!(!remote_head.is_empty());
}

#[test]
fn test_sync_setup_different_existing_remote_refuses() {
    let t = T::new();
    let (_server_root, server_dir) = server_finding(&t);
    let dir = local_finding(&t);
    run_git(&dir, &["remote", "add", "host", "/nonexistent/old-path"]);
    let (code, _out, err) = t.run(&[
        "finding",
        "sync-setup",
        REF,
        "--remote-url",
        &server_dir.display().to_string(),
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("/nonexistent/old-path"), "{}", err);
    assert!(err.contains(&server_dir.display().to_string()), "{}", err);
    assert_eq!(
        git_out(&dir, &["remote", "get-url", "host"]),
        "/nonexistent/old-path",
        "remote not overwritten"
    );
}

#[test]
fn test_sync_setup_legacy_non_repo_dir_refuses() {
    let t = T::new();
    let (_server_root, server_dir) = server_finding(&t);
    let dir = local_finding(&t);
    fs::remove_dir_all(dir.join(".git")).unwrap();
    let (code, _out, err) = t.run(&[
        "finding",
        "sync-setup",
        REF,
        "--remote-url",
        &server_dir.display().to_string(),
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("not a git repository"), "{}", err);
    assert!(err.contains("move"), "remedy named: {}", err);
    assert_eq!(
        fs::read_to_string(dir.join("FORM.md")).unwrap(),
        "local form\n",
        "legacy files untouched"
    );
}

#[test]
fn test_sync_setup_clones_when_local_missing() {
    let t = T::new();
    let (_server_root, server_dir) = server_finding(&t);
    t.init();
    t.program("hackerone/acme", &[]);
    let (code, out, err) = t.run(&[
        "finding",
        "sync-setup",
        REF,
        "--remote-url",
        &server_dir.display().to_string(),
    ]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("cloned"), "{}", out);
    let dir = t.root.join("findings/hackerone/acme/x");
    assert_eq!(
        fs::read_to_string(dir.join("FORM.md")).unwrap(),
        "server form\n"
    );
    assert_eq!(
        git_out(&dir, &["remote", "get-url", "host"]),
        server_dir.display().to_string()
    );
}

#[test]
fn test_fetch_blobs_copies_untracked_only() {
    let t = T::new();
    let dir = local_finding(&t);
    std::os::unix::fs::symlink(".scratch/video/final.mp4", dir.join("POC.mp4")).unwrap();
    let server_dir = t.tmp.join("server-finding");
    let sev = server_dir.join(".scratch/evidence");
    fs::create_dir_all(server_dir.join(".scratch/video")).unwrap();
    fs::create_dir_all(&sev).unwrap();
    t.write_text(&server_dir.join(".scratch/video/final.mp4"), "VIDEO");
    t.write_text(&sev.join("a.txt"), "EV");
    t.write_text(&server_dir.join(".scratch/x-evidence.zip"), "ZIP");
    t.write_text(&server_dir.join(".scratch/x-evidence.zip.sha256"), "SUM");
    t.write_text(&server_dir.join("FORM.md"), "SERVER FORM\n");
    if Command::new("rsync").arg("--version").output().is_err() {
        eprintln!("skipping fetch-blobs integration: rsync unavailable");
        return;
    }
    let (code, out, err) = t.run(&[
        "finding",
        "fetch-blobs",
        REF,
        "--remote-url",
        &server_dir.display().to_string(),
    ]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("final.mp4"), "{}", out);
    assert_eq!(
        fs::read_to_string(dir.join(".scratch/video/final.mp4")).unwrap(),
        "VIDEO"
    );
    assert_eq!(
        fs::read_to_string(dir.join(".scratch/evidence/a.txt")).unwrap(),
        "EV"
    );
    assert_eq!(
        fs::read_to_string(dir.join(".scratch/x-evidence.zip")).unwrap(),
        "ZIP"
    );
    assert_eq!(
        fs::read_to_string(dir.join("FORM.md")).unwrap(),
        "local form\n",
        "tracked files never fetched as blobs"
    );
}
fn fake_ssh_shim(t: &T, server_dir: &Path) -> (PathBuf, PathBuf) {
    let shimdir = t.tmp.join("shimbin");
    fs::create_dir_all(&shimdir).unwrap();
    let log = t.tmp.join("fake-ssh.log");
    let script = format!(
        r#"#!/usr/bin/env bash
printf '%s\0' "$@" >> "{log}"
printf '\n---CALL---\n' >> "{log}"
while [ $# -gt 0 ]; do
  case "$1" in
    -o|-l|-p|-i) shift 2 ;;
    -*) shift ;;
    *) break ;;
  esac
done
shift
rest="$*"
case "$rest" in
  *"zb path --finding"*) echo "{server}" ;;
  "git-upload-pack "*) p=$(printf '%s' "$rest" | cut -d' ' -f2- | tr -d "'"); exec git-upload-pack "$p" ;;
  "git-receive-pack "*) p=$(printf '%s' "$rest" | cut -d' ' -f2- | tr -d "'"); exec git-receive-pack "$p" ;;
  "git -C "*) exec bash -c "$rest" ;;
  *) echo "fake-ssh: unsupported: $rest" >&2; exit 255 ;;
esac
"#,
        log = log.display(),
        server = server_dir.display()
    );
    let shim = shimdir.join("ssh");
    t.write_text(&shim, &script);
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    (shimdir, log)
}

fn run_with_shim(t: &T, shimdir: &Path, args: &[&str]) -> (i32, String, String) {
    let path_env = format!(
        "{}:{}",
        shimdir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    t.run_env(args, &[("PATH", &path_env)])
}

#[test]
fn test_finding_git_init_migrates_old_gitignore() {
    let t = T::new();
    let dir = local_finding(&t);
    t.write_text(
        &dir.join(".gitignore"),
        "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n",
    );
    let ignored_before = git_status(&dir, &["check-ignore", "finding.json"]);
    assert!(
        ignored_before.status.success(),
        "old whitelist ignores finding.json"
    );
    let out = t.zb_ok(&["finding", "git-init", REF]);
    assert!(out.contains("updated .gitignore"), "{}", out);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/finding.json\n!/POC.mp4\n"
    );
    let ignored_after = git_status(&dir, &["check-ignore", "finding.json"]);
    assert!(
        !ignored_after.status.success(),
        "finding.json trackable after migration"
    );
    let status = git_out(&dir, &["status", "--porcelain"]);
    assert!(status.contains("FORM.md"), "{}", status);
}

#[test]
fn test_sync_setup_discovers_server_dir_via_fake_ssh() {
    let t = T::new();
    let (_server_root, server_dir) = server_finding(&t);
    git_out(
        &server_dir,
        &["config", "--unset", "receive.denyCurrentBranch"],
    );
    let dir = local_finding(&t);
    t.zb_ok(&["finding", "commit", REF, "--kind", "form"]);
    let (shimdir, log) = fake_ssh_shim(&t, &server_dir);
    let (code, out, err) = run_with_shim(
        &t,
        &shimdir,
        &["finding", "sync-setup", REF, "--host", "shimhost"],
    );
    assert_eq!(code, 0, "out={} err={}", out, err);
    let log_text = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        log_text.contains("zb path --finding hackerone/acme/x"),
        "discovery call in log: {:?}",
        log_text
    );
    assert!(
        log_text.contains(&format!(
            "git -C {} config receive.denyCurrentBranch updateInstead",
            server_dir.display()
        )),
        "config call in log: {:?}",
        log_text
    );
    assert_eq!(
        git_out(&dir, &["remote", "get-url", "host"]),
        format!("shimhost:{}", server_dir.display())
    );
    assert_eq!(
        git_out(
            &server_dir,
            &["config", "--get", "receive.denyCurrentBranch"]
        ),
        "updateInstead",
        "server repo config set via ssh shim"
    );
    fs::write(&log, "").unwrap();
    let (code, out, err) = run_with_shim(
        &t,
        &shimdir,
        &[
            "finding",
            "sync-setup",
            REF,
            "--host",
            "shimhost",
            "--server-dir",
            &server_dir.display().to_string(),
        ],
    );
    assert_eq!(code, 0, "out={} err={}", out, err);
    let log2 = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        !log2.contains("zb path --finding"),
        "discovery skipped with --server-dir: {:?}",
        log2
    );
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

#[test]
fn test_fetch_blobs_skips_unsafe_poc_targets() {
    let t = T::new();
    let dir = local_finding(&t);
    let server_dir = t.tmp.join("server-finding");
    let sev = server_dir.join(".scratch/evidence");
    fs::create_dir_all(&sev).unwrap();
    t.write_text(&sev.join("a.txt"), "EV");
    t.write_text(&t.tmp.join("escaped.txt"), "ESCAPE");
    if Command::new("rsync").arg("--version").output().is_err() {
        eprintln!("skipping fetch-blobs escape test: rsync unavailable");
        return;
    }
    std::os::unix::fs::symlink("x/../../escaped.txt", dir.join("POC.mp4")).unwrap();
    let (code, out, err) = t.run(&[
        "finding",
        "fetch-blobs",
        REF,
        "--remote-url",
        &server_dir.display().to_string(),
    ]);
    assert_eq!(code, 0, "out={} err={}", out, err);
    assert!(err.contains("skipping unsafe POC.mp4"), "{}", err);
    assert!(
        !dir.join("../escaped.txt").exists(),
        "dotdot target must not be fetched outside the finding dir"
    );
    assert_eq!(
        fs::read_to_string(dir.join(".scratch/evidence/a.txt")).unwrap(),
        "EV",
        "other blobs still fetched"
    );
    fs::remove_file(dir.join("POC.mp4")).unwrap();
    let abs_target = t.tmp.join("escaped.txt");
    std::os::unix::fs::symlink(&abs_target, dir.join("POC.mp4")).unwrap();
    let (code, _out, err) = t.run(&[
        "finding",
        "fetch-blobs",
        REF,
        "--remote-url",
        &server_dir.display().to_string(),
    ]);
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("skipping unsafe POC.mp4"), "{}", err);
}
