mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

#[test]
fn test_install_sh_first_install_creates_release_links_and_pointer() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let out = t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    let config = t.read_json(&t.root.join("config.json"));
    let release_id = config["installed"]["release"].as_str().unwrap().to_string();
    assert!(regex_match_release(&release_id), "{}", release_id);
    assert_eq!(config["installed"]["dirty"], false);
    assert!(out.contains(&release_id), "{}", out);
    let current = t.root.join("configs/current");
    let release = t.root.join(format!("configs/releases/{}", release_id));
    assert!(current
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    assert_eq!(t.resolve(&current), t.resolve(&release));
    assert_eq!(
        config["workspace"],
        t.resolve(&workspace).display().to_string()
    );
    let releases: Vec<String> = config["releases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["release"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(releases, vec![release_id.clone()]);
    let rendered = fs::read_to_string(current.join("AGENTS.md")).unwrap();
    assert!(
        rendered.contains(&t.resolve(&t.root).display().to_string()),
        "{}",
        rendered
    );
    assert!(
        rendered.contains(
            &t.resolve(&t.home.join(".cache/zubug"))
                .display()
                .to_string()
        ),
        "{}",
        rendered
    );
    assert!(
        rendered.contains(&t.resolve(&workspace).display().to_string()),
        "{}",
        rendered
    );
    let bin = current.join("bin/zb");
    assert!(bin.is_file());
    assert_ne!(fs::metadata(&bin).unwrap().permissions().mode() & 0o111, 0);
    assert_eq!(
        fs::read(&bin).unwrap(),
        fs::read(zb_bin()).unwrap(),
        "release bin/zb must equal the placed binary"
    );
    for (link_name, target) in [
        ("AGENTS.md", "AGENTS.md"),
        (".opencode/agents", "agents"),
        (".opencode/commands", "commands"),
        (".opencode/plugins", "plugins"),
        (".agents/skills", "skills"),
    ] {
        let path = workspace.join(link_name);
        assert!(
            path.symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false),
            "{}",
            link_name
        );
        assert_eq!(
            t.resolve(&path),
            t.resolve(&current.join(target)),
            "{}",
            link_name
        );
    }
    let marker: Value =
        serde_json::from_str(&fs::read_to_string(workspace.join(".zubug")).unwrap()).unwrap();
    assert_eq!(
        marker,
        json!({"role": "workspace", "store": t.resolve(&t.root).display().to_string()})
    );
    assert!(t
        .home
        .join(".local/bin/zb")
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    let mut all = vec![release.clone()];
    fn rec(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                out.push(e.path());
                if e.file_type().map(|x| x.is_dir()).unwrap_or(false) {
                    rec(&e.path(), out);
                }
            }
        }
    }
    rec(&release, &mut all);
    for entry in &all {
        assert_eq!(
            fs::symlink_metadata(entry).unwrap().permissions().mode() & 0o222,
            0,
            "{}",
            entry.display()
        );
    }
}

fn regex_match_release(s: &str) -> bool {
    // ^\d{8}T\d{6}-[0-9a-f]+$
    let Some(tpos) = s.find('T') else {
        return false;
    };
    if tpos != 8 {
        return false;
    }
    let (stamp, rest) = s.split_at(9); // 8 digits + T
    if !stamp[..8].chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let Some(dash) = rest.find('-') else {
        return false;
    };
    let (time, short) = rest.split_at(dash);
    if time.len() != 6 || !time.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let short = &short[1..];
    !short.is_empty() && short.chars().all(|c| c.is_ascii_hexdigit())
}

#[test]
fn test_reexec_init_from_old_release_binary() {
    let t = T::new();
    t.init();
    let new_zb = t.root.join("configs/releases/r-new/bin/zb");
    let old_zb = t.root.join("configs/releases/r-old/bin/zb");
    fs::create_dir_all(new_zb.parent().unwrap()).unwrap();
    fs::create_dir_all(old_zb.parent().unwrap()).unwrap();
    fs::copy(zb_bin(), &old_zb).unwrap();
    fs::set_permissions(&old_zb, fs::Permissions::from_mode(0o755)).unwrap();
    let marker = t.tmp.join("reexec-marker.txt");
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\nprintf 'REEXEC=%s\\n' \"$ZUBUG_INSTALL_REEXEC\" >> {}\n", marker.display(), marker.display());
    t.write_text(&new_zb, &script);
    fs::set_permissions(&new_zb, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(
        t.root.join("configs/releases/r-new"),
        t.root.join("configs/current"),
    )
    .unwrap();
    let workspace = t.tmp.join("ws");
    let run_old = |envs: &[(&str, &str)]| {
        let mut cmd = Command::new(&old_zb);
        cmd.args([
            "--root",
            t.root.to_str().unwrap(),
            "init",
            workspace.to_str().unwrap(),
        ]);
        isolate_zb_env(&mut cmd, &t.home);
        cmd.current_dir(&t.tmp);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    };
    let out = run_old(&[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let recorded = fs::read_to_string(&marker).unwrap();
    assert!(recorded.contains("init"), "{}", recorded);
    assert!(
        recorded.contains(&workspace.display().to_string()),
        "{}",
        recorded
    );
    assert!(recorded.contains("REEXEC=1"), "{}", recorded);
    assert!(workspace
        .join("AGENTS.md")
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    // Env guard: with ZUBUG_INSTALL_REEXEC set the new binary is not invoked.
    fs::remove_file(&marker).unwrap();
    let out = run_old(&[("ZUBUG_INSTALL_REEXEC", "1")]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!marker.exists(), "guarded run must not re-exec");
}

#[test]
fn test_install_sh_without_skip_registers_workspace_project_config_only() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let fake_bin = t.tmp.join("fake-bin");
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_opencode = fake_bin.join("opencode");
    t.write_text(&fake_opencode, "#!/bin/sh\nexit 0\n");
    let mut perms = fs::metadata(&fake_opencode).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_opencode, perms).unwrap();
    let path_var = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let sentinel_xdg = t.tmp.join("sentinel-xdg");
    let sentinel_oc = t.tmp.join("sentinel-opencode");
    let (code, out, err) = t.install_sh_env(
        &repo,
        &[workspace.to_str().unwrap()],
        &[
            ("ZB_SKIP_MCP_CONNECT", ""),
            ("ZB_SKIP_DISCORD_SECRETS", "1"),
            ("PATH", &path_var),
            ("XDG_CONFIG_HOME", &sentinel_xdg.display().to_string()),
            ("OPENCODE_CONFIG_DIR", &sentinel_oc.display().to_string()),
        ],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(
        out.contains("zb MCP server registered"),
        "step 6 must actually run mcp connect: {}",
        out
    );
    let project = workspace.join(".opencode/opencode.json");
    let config = t.read_json(&project);
    let servers = config["mcp"]["servers"]
        .as_object()
        .expect("servers object");
    assert_eq!(servers.len(), 1, "exactly one entry: {}", config);
    let (name, entry) = servers.iter().next().unwrap();
    assert!(name.starts_with("zb-"), "suffixed name: {}", name);
    let suffix = &name[3..];
    assert_eq!(suffix.len(), 8, "eight-char suffix: {}", name);
    assert!(
        suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "lowercase hex suffix: {}",
        name
    );
    assert_eq!(entry["type"], "local");
    let command = entry["command"].as_array().expect("command array");
    assert_eq!(command.len(), 2, "{}", entry);
    assert_eq!(
        command[0].as_str().unwrap(),
        t.root.join("configs/current/bin/zb").display().to_string(),
        "{}",
        entry
    );
    assert_eq!(command[1], "mcp");
    assert_eq!(
        fs::canonicalize(entry["environment"]["ZUBUG_DATA"].as_str().unwrap()).unwrap(),
        t.resolve(&t.root)
    );
    assert!(!sentinel_xdg.exists(), "XDG sentinel must never be created");
    assert!(
        !sentinel_oc.exists(),
        "OPENCODE_CONFIG_DIR sentinel must never be created"
    );
}

#[test]
fn test_install_sh_scaffolds_discord_secrets_readme_once() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    let dir = t.home.join(".config/zubug/secrets/discord");
    let readme = dir.join("README.md");
    assert!(
        readme.is_file(),
        "README scaffolded at {}",
        readme.display()
    );
    let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "secrets dir must be 0700");
    let text = fs::read_to_string(&readme).unwrap();
    assert!(text.contains("notify.key"), "{}", text);
    assert!(text.contains("DISCORD_NOTIFY_SECRETS_FILE"), "{}", text);
    // A reinstall never overwrites the user's edits.
    t.write_text(&readme, "mine\n");
    t.commit_config_change(&repo);
    t.install_ok(&repo, &[]);
    assert_eq!(fs::read_to_string(&readme).unwrap(), "mine\n");
}

#[test]
fn test_install_sh_first_install_dir_must_be_empty() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    fs::create_dir_all(&workspace).unwrap();
    t.write_text(&workspace.join("keep.txt"), "x");
    let (code, _o, err) = t.install_sh(&repo, &[workspace.to_str().unwrap()]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be empty"), "{}", err);
    assert!(workspace.join("keep.txt").is_file());
}

#[test]
fn test_install_sh_refuses_to_replace_real_workspace_files() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    let link = workspace.join("AGENTS.md");
    fs::remove_file(&link).unwrap();
    t.write_text(&link, "mine\n");
    let (code, _o, err) = t.install_sh(&repo, &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("refusing to replace"), "{}", err);
    assert_eq!(fs::read_to_string(&link).unwrap(), "mine\n");
}

#[test]
fn test_install_sh_refuses_workspace_that_overlaps_the_store() {
    let mut t = T::new();
    let repo = t.make_repo();
    let root_s = t.root.display().to_string();
    let (code, _o, err) = t.install_sh(&repo, &[&root_s]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("overlaps the store"), "{}", err);
    assert!(!t.root.join(".zubug").exists());
}

#[test]
fn test_install_sh_pointer_to_unrelated_directory_is_refused() {
    let mut t = T::new();
    let repo = t.make_repo();
    t.install_ok(&repo, &[t.tmp.join("ws").to_str().unwrap()]);
    let busy = t.tmp.join("busy");
    fs::create_dir_all(&busy).unwrap();
    t.write_text(&busy.join("notes.txt"), "x");
    let mut config = t.read_json(&t.root.join("config.json"));
    config["workspace"] = json!(busy.display().to_string());
    t.write_text(&t.root.join("config.json"), &config.to_string());
    // Release ids carry a 1-second UTC stamp; wait out the second so the
    // second install does not collide with the first release id.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (code, _o, err) = t.install_sh(&repo, &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("no workspace marker"), "{}", err);
    assert!(!busy.join(".zubug").exists());
    assert!(!busy.join("AGENTS.md").exists());
}

#[test]
fn test_install_sh_repairs_broken_zb_link() {
    let mut t = T::new();
    let repo = t.make_repo();
    let link = t.home.join(".local/bin/zb");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(t.tmp.join("missing"), &link).unwrap();
    t.install_ok(&repo, &[t.tmp.join("ws").to_str().unwrap()]);
    assert!(link.exists());
    assert_eq!(
        t.resolve(&link),
        t.resolve(&t.root.join("configs/current/bin/zb"))
    );
}

#[test]
fn test_install_sh_leaves_foreign_zb_link() {
    let mut t = T::new();
    let repo = t.make_repo();
    let foreign = t.tmp.join("other-zb");
    t.write_text(&foreign, "#!/bin/sh\n");
    let link = t.home.join(".local/bin/zb");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(&foreign, &link).unwrap();
    t.install_ok(&repo, &[t.tmp.join("ws").to_str().unwrap()]);
    assert_eq!(t.resolve(&link), t.resolve(&foreign));
}

#[test]
fn test_doctor_catches_writable_release() {
    let mut t = T::new();
    let repo = t.make_repo();
    t.install_ok(&repo, &[t.tmp.join("ws").to_str().unwrap()]);
    let release = t.read_json(&t.root.join("config.json"))["installed"]["release"]
        .as_str()
        .unwrap()
        .to_string();
    fs::set_permissions(
        t.root
            .join(format!("configs/releases/{}/AGENTS.md", release)),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("release is writable"), "{}", out);
}

#[test]
fn test_install_sh_dirty_repo_is_refused_unless_allowed() {
    let mut t = T::new();
    let repo = t.make_repo();
    t.write_text(&repo.join("configs/AGENTS.md"), "dirty\n");
    let ws = t.tmp.join("ws");
    let (code, _o, err) = t.install_sh(&repo, &[ws.to_str().unwrap()]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("uncommitted"), "{}", err);
    assert!(!t.root.join("configs").exists());
    let out = t.install_ok(&repo, &[ws.to_str().unwrap(), "--allow-dirty"]);
    let config = t.read_json(&t.root.join("config.json"));
    assert_eq!(config["installed"]["dirty"], true);
    assert!(config["installed"]["release"]
        .as_str()
        .unwrap()
        .ends_with("-dirty"));
    assert!(out.contains("-dirty"), "{}", out);
}

#[test]
fn test_install_sh_reinstall_reuses_pointer_and_swaps_current() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let out = t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    assert!(!out.contains("restart OpenCode"), "{}", out);
    let first = t.read_json(&t.root.join("config.json"))["installed"]["release"]
        .as_str()
        .unwrap()
        .to_string();
    t.commit_config_change(&repo);
    let out = t.install_ok(&repo, &[]);
    assert!(out.contains("restart OpenCode"), "{}", out);
    let config = t.read_json(&t.root.join("config.json"));
    let second = config["installed"]["release"].as_str().unwrap().to_string();
    assert_ne!(first, second);
    assert_eq!(
        config["workspace"],
        t.resolve(&workspace).display().to_string()
    );
    let releases: Vec<String> = config["releases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["release"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(releases, vec![first.clone(), second.clone()]);
    let current = t.root.join("configs/current");
    assert_eq!(
        t.resolve(&current),
        t.resolve(&t.root.join(format!("configs/releases/{}", second)))
    );
    assert_eq!(
        t.resolve(&workspace.join("AGENTS.md")),
        t.resolve(&current.join("AGENTS.md"))
    );
}

#[test]
fn test_install_sh_with_different_dir_is_refused() {
    let mut t = T::new();
    let repo = t.make_repo();
    let one = t.tmp.join("one");
    t.install_ok(&repo, &[one.to_str().unwrap()]);
    let other = t.tmp.join("two");
    fs::create_dir_all(&other).unwrap();
    let (code, _o, err) = t.install_sh(&repo, &[other.to_str().unwrap()]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("workspace move"), "{}", err);
}

#[test]
fn test_install_sh_first_install_requires_directory() {
    let mut t = T::new();
    let repo = t.make_repo();
    let (code, _o, err) = t.install_sh(&repo, &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("needs a workspace"), "{}", err);
}

#[test]
fn test_init_rollback_repoints_current() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    let first = t.read_json(&t.root.join("config.json"))["installed"]["release"]
        .as_str()
        .unwrap()
        .to_string();
    t.commit_config_change(&repo);
    t.install_ok(&repo, &[]);
    let out = t.zb_ok(&["init", "--rollback"]);
    assert!(out.contains(&first), "{}", out);
    let config = t.read_json(&t.root.join("config.json"));
    assert_eq!(config["installed"]["release"], first);
    let current = t.root.join("configs/current");
    assert_eq!(
        t.resolve(&current),
        t.resolve(&t.root.join(format!("configs/releases/{}", first)))
    );
    let plugins_link = workspace.join(".opencode/plugins");
    assert!(plugins_link
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    assert!(plugins_link.exists());
    assert_eq!(
        t.resolve(&plugins_link),
        t.resolve(&current.join("plugins"))
    );
    let (code, _o, err) = t.run(&["init", "--rollback"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("no release before"), "{}", err);
}

#[test]
fn test_init_rollback_across_plugins_boundary_removes_link() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let plugins_dir = repo.join("configs/plugins");
    fs::remove_file(plugins_dir.join("discord-notify.ts")).unwrap();
    fs::remove_dir(&plugins_dir).unwrap();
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
            "drop plugins",
        ],
    );
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    fs::create_dir_all(&plugins_dir).unwrap();
    t.write_text(&plugins_dir.join("discord-notify.ts"), "plugin\n");
    t.install_ok(&repo, &["--allow-dirty"]);
    let plugins_link = workspace.join(".opencode/plugins");
    assert!(plugins_link
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    assert!(plugins_link.exists());
    t.zb_ok(&["init", "--rollback"]);
    assert!(!plugins_link
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    assert!(fs::symlink_metadata(&plugins_link).is_err());
    let repo_s = repo.display().to_string();
    let out = t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
    assert!(out.contains("0 errors"), "{}", out);
}

struct WsFixture {
    t: T,
    repo: PathBuf,
    workspace: PathBuf,
}

fn ws_setup() -> WsFixture {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let ws_s = workspace.to_str().unwrap().to_string();
    t.install_ok(&repo, &[&ws_s]);
    WsFixture { t, repo, workspace }
}

#[test]
fn test_workspace_show_and_check() {
    let f = ws_setup();
    let repo_s = f.repo.display().to_string();
    let out = f.t.zb_ok(&["workspace", "show"]);
    assert!(
        out.contains(&f.t.resolve(&f.workspace).display().to_string()),
        "{}",
        out
    );
    let out = f.t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
    assert!(out.contains("0 errors"), "{}", out);
}

#[test]
fn test_workspace_check_catches_broken_link() {
    let f = ws_setup();
    let agents = f.workspace.join(".opencode/agents");
    fs::remove_file(&agents).unwrap();
    symlink(f.t.tmp.join("missing"), &agents).unwrap();
    let repo_s = f.repo.display().to_string();
    let (code, out, _e) = f.t.run(&["workspace", "check", "--repo", &repo_s]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("broken symlink"), "{}", out);
}

#[test]
fn test_workspace_check_catches_missing_plugins_link_and_reinstall_restores_it() {
    let mut f = ws_setup();
    let plugins = f.workspace.join(".opencode/plugins");
    fs::remove_file(&plugins).unwrap();
    let repo_s = f.repo.display().to_string();
    let (code, out, _e) = f.t.run(&["workspace", "check", "--repo", &repo_s]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("plugins: missing or not a symlink"), "{}", out);
    f.t.write_text(
        &f.repo.join("configs/plugins/discord-notify.ts"),
        "plugin v2\n",
    );
    f.t.install_ok(&f.repo, &["--allow-dirty"]);
    assert!(plugins
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    let current = f.t.root.join("configs/current");
    assert_eq!(f.t.resolve(&plugins), f.t.resolve(&current.join("plugins")));
    f.t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
}

#[test]
fn test_workspace_move_relinks_and_updates_pointer() {
    let f = ws_setup();
    let old = f.workspace.clone();
    let target = f.t.tmp.join("moved");
    let out = f.t.zb_ok(&["workspace", "move", target.to_str().unwrap()]);
    assert!(
        out.contains(&f.t.resolve(&old).display().to_string()),
        "{}",
        out
    );
    let config = f.t.read_json(&f.t.root.join("config.json"));
    assert_eq!(
        config["workspace"],
        f.t.resolve(&target).display().to_string()
    );
    assert!(target
        .join("AGENTS.md")
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    assert!(old
        .join("AGENTS.md")
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false));
    let repo_s = f.repo.display().to_string();
    f.t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
}

#[test]
fn test_workspace_move_rerenders_workspace_placeholder() {
    let f = ws_setup();
    let old = f.t.resolve(&f.workspace);
    let target = f.t.tmp.join("moved");
    f.t.zb_ok(&["workspace", "move", target.to_str().unwrap()]);
    let rendered = fs::read_to_string(f.t.root.join("configs/current/AGENTS.md")).unwrap();
    assert!(
        rendered.contains(&f.t.resolve(&target).display().to_string()),
        "{}",
        rendered
    );
    assert!(
        !rendered.contains(&old.display().to_string()),
        "{}",
        rendered
    );
}

#[test]
fn test_init_rollback_after_move_keeps_workspace_check_green() {
    let mut f = ws_setup();
    f.t.write_text(
        &f.repo.join("configs/AGENTS.md"),
        "data={{ZUBUG_DATA}} cache={{ZUBUG_CACHE}} ws={{ZUBUG_WORKSPACE}}\nsecond\n",
    );
    f.t.install_ok(&f.repo, &["--allow-dirty"]);
    let moved = f.t.tmp.join("ws2");
    f.t.zb_ok(&["workspace", "move", moved.to_str().unwrap()]);
    f.t.zb_ok(&["init", "--rollback"]);
    let repo_s = f.repo.display().to_string();
    let out = f.t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
    assert!(out.contains("0 errors"), "{}", out);
}

#[test]
fn test_workspace_check_rejects_missing_repo() {
    let f = ws_setup();
    let nope = f.t.tmp.join("nope").display().to_string();
    let (code, _o, err) = f.t.run(&["workspace", "check", "--repo", &nope]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("no repo"), "{}", err);
}

#[test]
fn test_workspace_move_refuses_non_empty_dir() {
    let f = ws_setup();
    let target = f.t.tmp.join("busy");
    fs::create_dir_all(&target).unwrap();
    f.t.write_text(&target.join("file.txt"), "x");
    let (code, _o, err) = f.t.run(&["workspace", "move", target.to_str().unwrap()]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be empty"), "{}", err);
}

#[test]
fn test_status_lists_hunts_findings_and_attention() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "acme",
        "--batch",
        "batch-a",
    ]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane2",
        "--program",
        "acme",
        "--state",
        "blocked",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "X",
        "--state",
        "submitted",
    ]);
    t.zb_ok(&["finding", "set", "x", "submitted=2026-01-02T00:00:00Z"]);
    let out = t.zb_ok(&["status", "--since", "2026-01-01"]);
    assert!(out.contains("hunts: 1 open, 1 blocked"), "{}", out);
    assert!(out.contains("submitted: 1"), "{}", out);
    assert!(out.contains("hackerone/acme: no gate check"), "{}", out);
    let payload: Value =
        serde_json::from_str(&t.zb_ok(&["status", "--since", "2026-01-01", "--json"])).unwrap();
    let open_ids: Vec<String> = payload["hunts"]["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(open_ids, vec!["lane1".to_string()]);
    assert_eq!(payload["findings"]["by_state"], json!({"submitted": 1}));
    assert_eq!(payload["submitted"].as_array().unwrap().len(), 1);
    assert_eq!(
        payload["programs_needing_attention"][0]["program"],
        "hackerone/acme"
    );
    t.zb_ok(&["config", "set", "payout_gate=1000"]);
    let payload2: Value = serde_json::from_str(&t.zb_ok(&["status", "--json"])).unwrap();
    assert_eq!(payload2["payout_gate"], "1000");
    let listed: Value =
        serde_json::from_str(&t.zb_ok(&["hunt", "list", "--batch", "batch-a", "--json"])).unwrap();
    let ids: Vec<String> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec!["lane1".to_string()]);
}

#[test]
fn test_hunt_refs_resolve_by_slug_and_reject_ambiguity() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane",
        "--program",
        "acme",
        "--date",
        "2026-01-01",
    ]);
    let shown: Value = serde_json::from_str(&t.zb_ok(&["hunt", "show", "lane"])).unwrap();
    assert_eq!(shown["id"], "lane");
    let shown: Value =
        serde_json::from_str(&t.zb_ok(&["hunt", "show", "2026-01-01-lane"])).unwrap();
    assert_eq!(shown["id"], "lane");
    t.zb_ok(&[
        "hunt",
        "add",
        "lane",
        "--program",
        "acme",
        "--date",
        "2026-02-01",
    ]);
    let (code, _o, err) = t.run(&["hunt", "show", "lane"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("ambiguous"), "{}", err);
}

#[test]
fn test_hunt_add_strips_existing_date_prefix_from_slug() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for slug in ["2026-12-13-foo", "bar", "2026-12", "2026-12-13"] {
        t.zb_ok(&[
            "hunt",
            "add",
            slug,
            "--program",
            "acme",
            "--date",
            "2026-12-14",
        ]);
    }
    for slug in ["2026-12-13-.x", "2026-12-13--foo"] {
        let (code, _o, err) = t.run(&[
            "hunt",
            "add",
            slug,
            "--program",
            "acme",
            "--date",
            "2026-12-14",
        ]);
        assert_eq!(code, 1, "{}", err);
        assert!(err.contains(slug), "error names the input slug: {}", err);
    }
    let mut names: Vec<String> = std::fs::read_dir(t.root.join("hunts"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "2026-12-14-2026-12".to_string(),
            "2026-12-14-2026-12-13".to_string(),
            "2026-12-14-bar".to_string(),
            "2026-12-14-foo".to_string(),
        ]
    );
    let hunt: Value = serde_json::from_str(&t.zb_ok(&["hunt", "show", "foo"])).unwrap();
    assert_eq!(hunt["id"], "foo");
    assert_eq!(hunt["date"], "2026-12-14");
}

#[test]
fn test_ineligible_set_requires_reason_and_records_ruled_out() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    let path = t.root.join("programs/hackerone/acme/program.json");
    let (code, _o, err) = t.run(&["program", "set", "acme", "state=ineligible"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("requires --reason"), "{}", err);
    assert_eq!(t.read_json(&path)["state"], "open");
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "state=ineligible",
        "--reason",
        "team rejects all",
    ]);
    assert_eq!(t.read_json(&path)["state"], "ineligible");
    let events_text = t.events_text("hackerone/acme");
    let events: Vec<Value> = events_text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(events.last().unwrap()["event"], "ruled_out");
    assert_eq!(events.last().unwrap()["data"]["reason"], "team rejects all");
    let listed: Value =
        serde_json::from_str(&t.zb_ok(&["program", "list", "--state", "ineligible", "--json"]))
            .unwrap();
    let handles: Vec<String> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["handle"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(handles, vec!["acme".to_string()]);
}

#[test]
fn test_reason_with_non_ineligible_state_is_recorded() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    let path = t.root.join("programs/hackerone/acme/program.json");
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "state=paused",
        "name=Acme",
        "--reason",
        "  scope narrowed by vendor  ",
    ]);
    let record = t.read_json(&path);
    assert_eq!(record["state"], "paused");
    assert_eq!(record["name"], "Acme");
    let events: Vec<Value> = t
        .events_text("hackerone/acme")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let last = events.last().unwrap();
    assert_eq!(last["event"], "program_set");
    assert_eq!(last["data"]["reason"], "scope narrowed by vendor");
    assert_eq!(last["data"]["state_from"], "open");
    assert_eq!(last["data"]["state_to"], "paused");
}

#[test]
fn test_reason_must_not_be_empty() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    let path = t.root.join("programs/hackerone/acme/program.json");
    let (code, _o, err) = t.run(&["program", "set", "acme", "state=paused", "--reason", "  "]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("--reason must not be empty"), "{}", err);
    assert_eq!(t.read_json(&path)["state"], "open");
}

#[test]
fn test_secret_reason_is_refused_before_the_record_is_written() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    let path = t.root.join("programs/hackerone/acme/program.json");
    let (code, _o, err) = t.run(&[
        "program",
        "set",
        "acme",
        "state=paused",
        "--reason",
        "sk-abcdefgh12345678",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("secret-looking"), "{}", err);
    assert_eq!(t.read_json(&path)["state"], "open");
    assert_eq!(t.events_text("hackerone/acme"), "");
}

#[test]
fn test_ineligible_gate_returns_ruled_out_with_reason() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "state=ineligible",
        "--reason",
        "no public program",
    ]);
    let (code, out, err) = t.run(&["gate", "check", "acme", "--json"]);
    assert_eq!(code, 3, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "RULED_OUT");
    assert_eq!(payload["reason"], "no public program");
    assert_eq!(
        t.read_json(&t.root.join("programs/hackerone/acme/program.json"))["gate"]["state"],
        "ruled_out"
    );
    let (code, out, _e) = t.run(&["gate", "check", "acme"]);
    assert_eq!(code, 3);
    assert!(out.contains("RULED_OUT"), "{}", out);
    assert!(out.contains("no public program"), "{}", out);
}

#[test]
fn test_ineligible_ruled_out_gate_record_stores_asset() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "state=ineligible",
        "--reason",
        "no public program",
    ]);
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "acme",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 3, "{}", err);
    let _ = out;
    let record = t.read_json(&t.root.join("programs/hackerone/acme/program.json"));
    assert_eq!(record["gate"]["state"], "ruled_out");
    assert_eq!(record["gate"]["asset"], "org-alpha/sub-repo");
}

#[test]
fn test_ineligible_status_counts_ineligible_without_attention() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "ineligible")]);
    t.program("hackerone/bravo", &[("state", "open")]);
    let out = t.zb_ok(&["status"]);
    assert!(out.contains("ineligible programs: 1"), "{}", out);
    assert!(!out.contains("hackerone/acme:"), "{}", out);
    assert!(out.contains("hackerone/bravo: no gate check"), "{}", out);
    let payload: Value = serde_json::from_str(&t.zb_ok(&["status", "--json"])).unwrap();
    assert_eq!(payload["ineligible_programs"], 1);
    let attention: Vec<String> = payload["programs_needing_attention"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["program"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(attention, vec!["hackerone/bravo".to_string()]);
}

fn legacy_json(overrides: &[(&str, Value)]) -> String {
    let mut v = json!({"path": "old/acme", "state": "open", "date_source": "mtime", "batch": null, "notes": "old notes"});
    for (k, val) in overrides {
        v[k] = val.clone();
    }
    v.to_string()
}

#[test]
fn test_legacy_program_good_and_bad() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        &format!("legacy={}", legacy_json(&[])),
    ]);
    let record = t.read_json(&t.root.join("programs/hackerone/acme/program.json"));
    assert_eq!(record["legacy"]["date_source"], "mtime");
    let cases: Vec<(String, &str)> = vec![
        (legacy_json(&[("bogus", json!(1))]), "unknown legacy key"),
        (
            legacy_json(&[("date_source", json!("guess"))]),
            "bad legacy.date_source",
        ),
        (json!({"state": null}).to_string(), "legacy.path"),
        (json!({"path": "p", "notes": 3}).to_string(), "legacy.notes"),
        (json!([]).to_string(), "must be an object"),
    ];
    for (value, needle) in cases {
        let (code, _o, err) = t.run(&["program", "set", "acme", &format!("legacy={}", value)]);
        assert_eq!(code, 1, "{}: {}", needle, err);
        assert!(err.contains(needle), "{}", err);
    }
}

#[test]
fn test_legacy_hunt_and_finding() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&[
        "hunt",
        "set",
        "lane1",
        &format!(
            "legacy={}",
            legacy_json(&[("state", json!("closed-positive"))])
        ),
    ]);
    let hunt = t.read_json(&first_hunt_dir(&t).join("hunt.json"));
    assert_eq!(hunt["legacy"]["state"], "closed-positive");
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        &format!("legacy={}", legacy_json(&[("path", json!("old/x"))])),
    ]);
    let finding = t.read_json(&t.root.join("findings/hackerone/acme/x"));
    assert_eq!(finding["legacy"]["path"], "old/x");
    let (code, _o, err) = t.run(&[
        "finding",
        "set",
        "x",
        &format!("legacy={}", legacy_json(&[("wave", json!(1))])),
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("unknown legacy key"), "{}", err);
}

#[test]
fn test_legacy_hunt_started_and_closed_accept_date_datetime_and_null() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    for (started, closed) in [
        ("2026-01-02", "2026-01-03"),
        ("2026-01-02T03:04:05Z", "2026-01-03T04:05:06+00:00"),
        ("null", "null"),
    ] {
        t.zb_ok(&[
            "hunt",
            "set",
            "lane1",
            &format!("started={}", started),
            &format!("closed={}", closed),
        ]);
    }
    for bad in ["nope", "2026-13-40", "2026-01-02T25:00:00Z"] {
        let (code, _o, err) = t.run(&["hunt", "set", "lane1", &format!("started={}", bad)]);
        assert_eq!(code, 1, "{}: {}", bad, err);
        assert!(err.contains("ISO date, datetime or null"), "{}", err);
    }
}
