mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn is_symlink(p: &Path) -> bool {
    p.symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn make_repo(t: &T) -> PathBuf {
    let repo = t.tmp.join("repo");
    for agent in [
        "critic.md",
        "video-review.md",
        "poc-video.md",
        "review-desk.md",
        "hunter.md",
        "poc.md",
        "drafter.md",
    ] {
        t.write_text(&repo.join(format!("configs/agents/{}", agent)), "agent\n");
    }
    for command in [
        "best-finding.md",
        "check-scope.md",
        "invalidate-finding.md",
        "report-stats.md",
    ] {
        t.write_text(
            &repo.join(format!("configs/commands/{}", command)),
            "command\n",
        );
    }
    t.write_text(
        &repo.join("configs/AGENTS.md"),
        "data={{ZUBUG_DATA}} cache={{ZUBUG_CACHE}} ws={{ZUBUG_WORKSPACE}}\n",
    );
    t.write_text(&repo.join("configs/plugins/discord-notify.ts"), "plugin\n");
    t.write_text(&repo.join("configs/skills/zubug-data/SKILL.md"), "data\n");
    t.write_text(
        &repo.join("configs/skills/poc-video-production/SKILL.md"),
        "video\n",
    );
    t.write_text(
        &repo.join("configs/skills/poc-video-production/scripts/check.sh"),
        "#!/bin/sh\n",
    );
    t.write_text(
        &repo.join("configs/skills/poc-video-production/references/checklist.md"),
        "checklist\n",
    );
    t.write_text(
        &repo.join("configs/skills/zubug-environment/SKILL.md"),
        "env\n",
    );
    t.write_text(&repo.join("configs/skills/hunter-wiki/SKILL.md"), "wiki\n");
    fs::create_dir_all(repo.join("tools")).unwrap();
    fs::copy(repo_root().join("install.sh"), repo.join("install.sh")).unwrap();
    run_git(&repo, &["init", "-q"]);
    run_git(&repo, &["add", "-A"]);
    run_git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "one",
        ],
    );
    repo
}

fn marker(t: &T, ws: &Path) -> Value {
    t.read_json(&ws.join(".zubug"))
}

#[test]
fn test_full_install_links_every_entry_and_show_is_three_lines() {
    let mut t = T::new();
    let repo = make_repo(&t);
    let ws = t.tmp.join("ws");
    let ws_s = ws.to_str().unwrap().to_string();
    t.install_ok(&repo, &[&ws_s]);

    for relative in [
        "AGENTS.md",
        ".opencode/agents",
        ".opencode/commands",
        ".opencode/plugins",
        ".agents/skills",
    ] {
        assert!(
            is_symlink(&ws.join(relative)),
            "{} is a managed symlink",
            relative
        );
    }
    assert!(ws.join(".opencode/agents/hunter.md").exists());
    assert!(ws.join(".opencode/agents/critic.md").exists());
    assert!(ws.join(".agents/skills/zubug-data/SKILL.md").exists());

    let m = marker(&t, &ws);
    assert_eq!(m["role"], "workspace");
    assert!(m["store"].as_str().map(|s| !s.is_empty()).unwrap_or(false));
    assert_eq!(
        m.as_object().unwrap().len(),
        2,
        "the marker keeps only role and store: {}",
        m
    );
    assert!(m.get("profile").is_none());

    let show = t.zb_ok(&["workspace", "show"]);
    assert_eq!(show.lines().count(), 3, "{}", show);
    assert!(
        !show.lines().any(|line| line.starts_with("profile:")),
        "{}",
        show
    );

    let repo_s = repo.display().to_string();
    let check = t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
    assert!(check.contains("0 errors"), "{}", check);

    t.program("hackerone/acme", &[("name", "Acme")]);
    let (code, _out, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "doctor failed: {}", err);
}

#[test]
fn test_install_sh_profile_option_is_unknown() {
    let mut t = T::new();
    let repo = make_repo(&t);
    let ws = t.tmp.join("ws");
    let ws_s = ws.to_str().unwrap().to_string();
    let (code, _out, err) = t.install_sh(&repo, &["--profile", "reviewer", &ws_s]);
    assert_ne!(code, 0);
    assert!(err.contains("unknown option: --profile"), "{}", err);
    assert!(
        fs::symlink_metadata(t.root.join("configs/current")).is_err(),
        "an unknown option must fail before any release is rendered"
    );

    let (code, _out, err) = t.install_sh(&repo, &["--profile=reviewer", &ws_s]);
    assert_ne!(code, 0);
    assert!(
        err.contains("unknown option: --profile=reviewer"),
        "{}",
        err
    );
}

#[test]
fn test_init_rejects_profile_flag() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["init", "--profile", "reviewer"]);
    assert_ne!(code, 0);
    assert!(err.contains("unrecognized arguments: --profile"), "{}", err);
}

#[test]
fn test_marker_with_leftover_profile_field_is_ignored() {
    let mut t = T::new();
    let repo = make_repo(&t);
    let ws = t.tmp.join("ws");
    let ws_s = ws.to_str().unwrap().to_string();
    t.install_ok(&repo, &[&ws_s]);

    let mut m = marker(&t, &ws);
    m["profile"] = json!("reviewer");
    t.write_text(&ws.join(".zubug"), &serde_json::to_string(&m).unwrap());

    let show = t.zb_ok(&["workspace", "show"]);
    assert_eq!(show.lines().count(), 3, "{}", show);
    assert!(
        !show.lines().any(|line| line.starts_with("profile:")),
        "{}",
        show
    );

    let repo_s = repo.display().to_string();
    let check = t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
    assert!(check.contains("0 errors"), "{}", check);

    t.zb_ok(&["init"]);
    assert!(
        marker(&t, &ws).get("profile").is_none(),
        "init rewrites the marker without the removed field"
    );
}

#[test]
fn test_reinstall_is_idempotent() {
    let mut t = T::new();
    let repo = make_repo(&t);
    let ws = t.tmp.join("ws");
    let ws_s = ws.to_str().unwrap().to_string();
    t.install_ok(&repo, &[&ws_s]);
    t.write_text(&ws.join("notes.txt"), "mine\n");

    // A new commit gives the next release a distinct id (ids have second granularity).
    t.commit_config_change_text(&repo, "reinstall\n");
    t.install_ok(&repo, &[]);
    assert!(is_symlink(&ws.join(".opencode/agents")));
    assert!(ws.join(".opencode/agents/hunter.md").exists());
    assert_eq!(fs::read_to_string(ws.join("notes.txt")).unwrap(), "mine\n");
    let repo_s = repo.display().to_string();
    let check = t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
    assert!(check.contains("0 errors"), "{}", check);

    t.zb_ok(&["init"]);
    t.zb_ok(&["init"]);
    assert!(is_symlink(&ws.join(".opencode/agents")));
    assert_eq!(fs::read_to_string(ws.join("notes.txt")).unwrap(), "mine\n");
}

#[test]
fn test_init_refuses_to_clobber_unmanaged_file_in_managed_dir() {
    let mut t = T::new();
    let repo = make_repo(&t);
    let ws = t.tmp.join("ws");
    let ws_s = ws.to_str().unwrap().to_string();
    t.install_ok(&repo, &[&ws_s]);
    let agents = ws.join(".opencode/agents");
    fs::remove_file(&agents).unwrap();
    fs::create_dir_all(&agents).unwrap();
    t.write_text(&agents.join("custom.md"), "user agent\n");

    let (code, _out, err) = t.run(&["init"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("unmanaged file"), "{}", err);
    assert_eq!(
        fs::read_to_string(agents.join("custom.md")).unwrap(),
        "user agent\n"
    );
}

#[test]
fn test_init_refuses_empty_unmanaged_dir_in_managed_dir() {
    let mut t = T::new();
    let repo = make_repo(&t);
    let ws = t.tmp.join("ws");
    let ws_s = ws.to_str().unwrap().to_string();
    t.install_ok(&repo, &[&ws_s]);
    let agents = ws.join(".opencode/agents");
    fs::remove_file(&agents).unwrap();
    let empty = agents.join("empty-user-dir");
    fs::create_dir_all(&empty).unwrap();

    let (code, _out, err) = t.run(&["init"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("empty-user-dir"), "{}", err);
    assert!(empty.is_dir(), "the refused init must not delete it");
}

#[test]
fn test_symlinked_workspace_root_cannot_redirect_links_outside() {
    let mut t = T::new();
    let repo = make_repo(&t);
    let ws = t.tmp.join("ws");
    let ws_s = ws.to_str().unwrap().to_string();
    t.install_ok(&repo, &[&ws_s]);

    let outside = t.tmp.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let opencode = ws.join(".opencode");
    fs::remove_dir_all(&opencode).unwrap();
    std::os::unix::fs::symlink(&outside, &opencode).unwrap();

    let (code, _out, err) = t.run(&["init"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("resolves outside the workspace"), "{}", err);
    assert_eq!(
        fs::read_dir(&outside).unwrap().count(),
        0,
        "no managed link may be written through a symlinked root"
    );
}

fn isolated_config_dir(t: &T) -> PathBuf {
    let dir = t.tmp.join("opencode-config");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn empty_path_dir(t: &T) -> String {
    let dir = t.tmp.join("empty-path");
    fs::create_dir_all(&dir).unwrap();
    dir.display().to_string()
}

#[test]
fn test_mcp_connect_remote_direct_merge_writes_ssh_entry() {
    let t = T::new();
    t.init();
    let config_dir = isolated_config_dir(&t);
    let config_s = config_dir.display().to_string();
    let (code, out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--remote",
            "reviewer@hunt-host",
            "--remote-store",
            "/srv/zubug-store",
            "--json",
        ],
        &[
            ("PATH", &empty_path_dir(&t)),
            ("OPENCODE_CONFIG_DIR", &config_s),
        ],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    let config = t.read_json(&config_dir.join("opencode.json"));
    let entry = &config["mcp"]["servers"]["zb"];
    assert_eq!(entry["type"], "local");
    assert_eq!(
        entry["command"],
        json!([
            "ssh",
            "reviewer@hunt-host",
            "ZUBUG_DATA=/srv/zubug-store zb mcp"
        ])
    );
    assert!(
        entry.get("environment").is_none(),
        "the store is exported remotely, not in the local environment: {}",
        entry
    );
    let report: Value = serde_json::from_str(&out).expect("json report");
    assert_eq!(report["registration"], "direct-merge");
    assert_eq!(report["remote"], "reviewer@hunt-host");
    assert_eq!(report["store"], "/srv/zubug-store");
    assert_eq!(
        report["command"],
        json!([
            "ssh",
            "reviewer@hunt-host",
            "ZUBUG_DATA=/srv/zubug-store zb mcp"
        ])
    );
}

#[test]
fn test_mcp_connect_remote_delegates_ssh_argv_to_opencode() {
    let t = T::new();
    t.init();
    let config_dir = isolated_config_dir(&t);
    let config_s = config_dir.display().to_string();
    let bin_dir = t.tmp.join("fake-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let log = t.tmp.join("opencode-argv.log");
    let fake = bin_dir.join("opencode");
    t.write_text(
        &fake,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n  printf '%s\\n' \"$@\" > '{}'\n  while [ \"$1\" != -- ]; do shift; done\n  shift\n  cmd=\"$1\"; shift\n  dest=\"$1\"; shift\n  remote=\"$1\"\n  printf '{{\"mcp\":{{\"servers\":{{\"zb\":{{\"type\":\"local\",\"command\":[\"%s\",\"%s\",\"%s\"]}}}}}}}}\\n' \"$cmd\" \"$dest\" \"$remote\" > '{}/opencode.json'\nfi\n",
            log.display(),
            config_dir.display()
        ),
    );
    let mut perms = fs::metadata(&fake).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    fs::set_permissions(&fake, perms).unwrap();
    let (code, out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--remote",
            "reviewer@hunt-host",
            "--remote-store",
            "/srv/zubug-store",
            "--json",
        ],
        &[
            ("PATH", &bin_dir.display().to_string()),
            ("OPENCODE_CONFIG_DIR", &config_s),
        ],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    let recorded = fs::read_to_string(&log).unwrap();
    assert_eq!(
        recorded.lines().collect::<Vec<_>>(),
        vec![
            "mcp",
            "add",
            "--global",
            "zb",
            "--",
            "ssh",
            "reviewer@hunt-host",
            "ZUBUG_DATA=/srv/zubug-store zb mcp",
        ],
        "opencode must receive the ssh-wrapped command with no --env flag"
    );
    let config = t.read_json(&config_dir.join("opencode.json"));
    assert_eq!(
        config["mcp"]["servers"]["zb"]["command"],
        json!([
            "ssh",
            "reviewer@hunt-host",
            "ZUBUG_DATA=/srv/zubug-store zb mcp"
        ])
    );
    let report: Value = serde_json::from_str(&out).expect("json report");
    assert_eq!(report["registration"], "opencode-add");
}

#[test]
fn test_mcp_connect_remote_requires_remote_store() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["mcp", "connect", "--remote", "hunt-host"]);
    assert_ne!(code, 0);
    assert!(err.contains("--remote-store"), "{}", err);

    let (code, _out, err) = t.run(&["mcp", "connect", "--remote-store", "/srv/zubug"]);
    assert_ne!(code, 0);
    assert!(err.contains("--remote"), "{}", err);
}
