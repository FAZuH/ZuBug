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
        &repo.join("configs/skills/poc-video-production/references/style.md"),
        "style\n",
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
    let ws = t.tmp.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let empty = empty_path_dir(&t);
    let (code, out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--workspace",
            &ws.display().to_string(),
            "--remote",
            "reviewer@hunt-host",
            "--remote-store",
            "/srv/zubug-store",
            "--json",
        ],
        &[
            ("PATH", &empty),
            ("OPENCODE_CONFIG_DIR", &config_dir.display().to_string()),
        ],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(
        !config_dir.join("opencode.json").exists(),
        "connect must never write the global config dir"
    );
    let config = t.read_json(&ws.join(".opencode/opencode.json"));
    let servers = config["mcp"]["servers"]
        .as_object()
        .expect("servers object");
    assert_eq!(servers.len(), 1, "exactly one zb entry: {}", config);
    let (name, entry) = servers.iter().next().unwrap();
    assert!(name.starts_with("zb-"), "suffixed server name: {}", name);
    assert_eq!(entry["type"], "local");
    assert_eq!(
        entry["command"],
        json!([
            "ssh",
            "reviewer@hunt-host",
            "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"
        ])
    );
    assert!(
        entry.get("environment").is_none(),
        "the store is exported remotely, not in the local environment: {}",
        entry
    );
    assert_eq!(
        entry["timeout"],
        json!({"execution": 180000}),
        "remote entry carries a bounded MCP execution timeout: {}",
        entry
    );
    let report: Value = serde_json::from_str(&out).expect("json report");
    assert_eq!(report["registration"], "direct-merge");
    assert_eq!(report["server"], name.as_str());
    assert_eq!(report["remote"], "reviewer@hunt-host");
    assert_eq!(report["store"], "/srv/zubug-store");
    assert_eq!(
        report["command"],
        json!([
            "ssh",
            "reviewer@hunt-host",
            "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"
        ])
    );
}

#[test]
fn test_mcp_connect_remote_writes_project_entry_without_delegating_to_opencode() {
    let t = T::new();
    t.init();
    let config_dir = isolated_config_dir(&t);
    let ws = t.tmp.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let bin_dir = t.tmp.join("fake-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let log = t.tmp.join("opencode-argv.log");
    let fake = bin_dir.join("opencode");
    t.write_text(
        &fake,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = mcp ] && [ \"$2\" = add ]; then\n  printf '%s\\n' \"$@\" > '{}'\n  printf delegated > '{}/opencode.json'\nfi\n",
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
            "--workspace",
            &ws.display().to_string(),
            "--remote",
            "reviewer@hunt-host",
            "--remote-store",
            "/srv/zubug-store",
            "--json",
        ],
        &[
            ("PATH", &bin_dir.display().to_string()),
            ("OPENCODE_CONFIG_DIR", &config_dir.display().to_string()),
        ],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(
        !log.exists(),
        "registration must not delegate to opencode mcp add"
    );
    assert!(
        !config_dir.join("opencode.json").exists(),
        "global config dir must stay untouched"
    );
    let config = t.read_json(&ws.join(".opencode/opencode.json"));
    let servers = config["mcp"]["servers"]
        .as_object()
        .expect("servers object");
    assert_eq!(servers.len(), 1, "exactly one zb entry: {}", config);
    let (name, entry) = servers.iter().next().unwrap();
    assert!(name.starts_with("zb-"), "suffixed server name: {}", name);
    assert_eq!(
        entry["command"],
        json!([
            "ssh",
            "reviewer@hunt-host",
            "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"
        ])
    );
    let report: Value = serde_json::from_str(&out).expect("json report");
    assert_eq!(report["registration"], "direct-merge");
    assert_eq!(report["server"], name.as_str());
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

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).expect("read sentinel dir") {
            let entry = entry.expect("sentinel entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path.strip_prefix(dir).unwrap().to_path_buf());
            }
        }
    }
    found.sort();
    found
}

#[test]
fn test_mcp_connect_refuses_jsonc_only_workspace_without_creating_json() {
    let t = T::new();
    t.init();
    let ws = t.tmp.join("ws");
    let jsonc = ws.join(".opencode/opencode.jsonc");
    let sentinel = "{\"theme\": \"dark\"}\n";
    t.write_text(&jsonc, sentinel);
    let empty = empty_path_dir(&t);
    let (code, _out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--workspace",
            &ws.display().to_string(),
            "--json",
        ],
        &[("PATH", &empty)],
    );
    assert_ne!(code, 0, "jsonc-only workspace must be refused");
    assert!(err.contains("opencode.jsonc"), "{}", err);
    assert!(
        !ws.join(".opencode/opencode.json").exists(),
        "no json may be created beside a jsonc"
    );
    assert_eq!(fs::read_to_string(&jsonc).unwrap(), sentinel);
}

#[test]
fn test_mcp_connect_refuses_jsonc_when_json_also_exists_and_leaves_both_untouched() {
    let t = T::new();
    t.init();
    let ws = t.tmp.join("ws");
    let project = ws.join(".opencode/opencode.json");
    let jsonc = ws.join(".opencode/opencode.jsonc");
    let json_sentinel = "{\"theme\": \"dark\"}\n";
    let jsonc_sentinel = "{ // comment\n\"theme\": \"light\"\n}";
    t.write_text(&project, json_sentinel);
    t.write_text(&jsonc, jsonc_sentinel);
    let empty = empty_path_dir(&t);
    let (code, _out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--workspace",
            &ws.display().to_string(),
            "--json",
        ],
        &[("PATH", &empty)],
    );
    assert_ne!(
        code, 0,
        "jsonc sibling must be refused even when json exists"
    );
    assert!(err.contains("opencode.jsonc"), "{}", err);
    assert_eq!(fs::read_to_string(&project).unwrap(), json_sentinel);
    assert_eq!(fs::read_to_string(&jsonc).unwrap(), jsonc_sentinel);
}

#[test]
fn test_mcp_connect_refuses_opencode_symlink_escaping_the_workspace() {
    let t = T::new();
    t.init();
    let ws = t.tmp.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let outside = t.tmp.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, ws.join(".opencode")).unwrap();
    let empty = empty_path_dir(&t);
    let (code, _out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--workspace",
            &ws.display().to_string(),
            "--json",
        ],
        &[("PATH", &empty)],
    );
    assert_ne!(code, 0, "escaping .opencode symlink must be refused");
    assert!(err.contains(".opencode"), "{}", err);
    assert!(
        !outside.join("opencode.json").exists(),
        "the escape target must stay untouched"
    );
}

#[test]
fn test_mcp_connect_writes_suffixed_entry_to_project_config_and_dedupes_on_rerun() {
    let t = T::new();
    t.init();
    let ws = t.tmp.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let ws_s = ws.display().to_string();
    let empty = empty_path_dir(&t);
    let sentinel_xdg = t.tmp.join("sentinel-xdg");
    let sentinel_oc = t.tmp.join("sentinel-opencode");
    let sentinel_xdg_s = sentinel_xdg.display().to_string();
    let sentinel_oc_s = sentinel_oc.display().to_string();
    let env = [
        ("PATH", empty.as_str()),
        ("XDG_CONFIG_HOME", sentinel_xdg_s.as_str()),
        ("OPENCODE_CONFIG_DIR", sentinel_oc_s.as_str()),
    ];
    let args = ["mcp", "connect", "--workspace", &ws_s, "--json"];
    let (code, out, err) = t.run_env(&args, &env);
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(
        !sentinel_xdg.exists(),
        "XDG sentinel dir must never be created"
    );
    assert!(
        !sentinel_oc.exists(),
        "OPENCODE_CONFIG_DIR sentinel must never be created"
    );
    let project = fs::canonicalize(&ws)
        .unwrap()
        .join(".opencode/opencode.json");
    let config = t.read_json(&project);
    let mcp = config["mcp"].as_object().expect("mcp object");
    assert_eq!(mcp.len(), 1, "only servers, no direct zb keys: {}", config);
    assert!(mcp.contains_key("servers"));
    let servers = config["mcp"]["servers"]
        .as_object()
        .expect("servers object");
    assert_eq!(servers.len(), 1, "exactly one server entry: {}", config);
    let name = servers.keys().next().unwrap().clone();
    assert!(name.starts_with("zb-"), "suffixed server name: {}", name);
    let suffix = &name[3..];
    assert_eq!(suffix.len(), 8, "eight-char suffix: {}", name);
    assert!(
        suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "lowercase hex suffix: {}",
        name
    );
    let entry = &config["mcp"]["servers"][&name];
    assert_eq!(entry["type"], "local");
    assert_eq!(entry["command"], json!([zb_bin(), "mcp"]));
    assert_eq!(
        entry["environment"]["ZUBUG_DATA"],
        t.root.display().to_string()
    );
    assert_eq!(
        entry["timeout"],
        json!({"execution": 180000}),
        "entry carries a bounded MCP execution timeout: {}",
        entry
    );
    let entry_before = entry.clone();
    let report: Value = serde_json::from_str(&out).expect("json report");
    assert_eq!(report["config"], project.display().to_string());
    assert_eq!(report["server"], name);
    assert_eq!(report["registration"], "direct-merge");

    let (code, out, err) = t.run_env(&args, &env);
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(
        !sentinel_xdg.exists(),
        "XDG sentinel dir must never be created"
    );
    assert!(
        !sentinel_oc.exists(),
        "OPENCODE_CONFIG_DIR sentinel must never be created"
    );
    let config = t.read_json(&project);
    let servers = config["mcp"]["servers"]
        .as_object()
        .expect("servers object");
    assert_eq!(
        servers.len(),
        1,
        "rerun keeps exactly one entry: {}",
        config
    );
    assert_eq!(
        servers.keys().next().unwrap().clone(),
        name,
        "rerun reuses the same suffixed key"
    );
    assert_eq!(
        servers[&name], entry_before,
        "rerun rewrites the same entry"
    );
}

#[test]
fn test_mcp_connect_prunes_stale_zb_keys_and_preserves_unrelated_servers() {
    let t = T::new();
    t.init();
    let ws = t.tmp.join("ws");
    let project = ws.join(".opencode/opencode.json");
    let unrelated = json!({"type": "local", "command": ["/bin/true"], "sentinel": true});
    let backup = json!({"type": "local", "command": ["/bin/backup"], "sentinel": "backup"});
    let backup_direct = json!({"command": "/bin/backup-direct", "sentinel": "backup-direct"});
    t.write_json(
        &project,
        &json!({
            "theme": "dark",
            "mcp": {
                "zb": {"command": "/old/zb", "args": ["mcp"]},
                "zb-1": {"command": "/older/zb", "args": ["mcp"]},
                "zb-1a2b3c4d": {"command": "/direct-suffixed/zb", "args": ["mcp"]},
                "zb-backup": backup_direct.clone(),
                "servers": {
                    "zb": {"type": "local", "command": ["/stale/zb", "mcp"]},
                    "zb-1": {"type": "local", "command": ["/stale/zb", "mcp"]},
                    "zb-2": {"type": "local", "command": ["/stale2/zb", "mcp"]},
                    "zb-deadbeef": {"type": "local", "command": ["/other-ws/zb", "mcp"]},
                    "zb-ABCDEF12": {"type": "local", "command": ["/upper/zb", "mcp"]},
                    "zb-backup": backup.clone(),
                    "other": unrelated.clone(),
                },
            },
        }),
    );
    let empty = empty_path_dir(&t);
    let (code, out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--workspace",
            &ws.display().to_string(),
            "--json",
        ],
        &[("PATH", &empty)],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    let config = t.read_json(&project);
    assert_eq!(config["theme"], "dark");
    assert_eq!(
        config["mcp"]["servers"]["other"], unrelated,
        "unrelated server must survive untouched"
    );
    assert_eq!(
        config["mcp"]["servers"]["zb-backup"], backup,
        "zb-backup is not an owned shape and must survive"
    );
    assert_eq!(
        config["mcp"]["zb-backup"], backup_direct,
        "direct zb-backup must survive too"
    );
    let mcp = config["mcp"].as_object().expect("mcp object");
    let mut mcp_keys: Vec<&String> = mcp.keys().collect();
    mcp_keys.sort();
    assert_eq!(
        mcp_keys,
        vec!["servers", "zb-backup"],
        "every direct zb-family key pruned, survivors kept: {}",
        config
    );
    let servers = config["mcp"]["servers"]
        .as_object()
        .expect("servers object");
    for stale in ["zb", "zb-1", "zb-2", "zb-deadbeef", "zb-ABCDEF12"] {
        assert!(
            !servers.contains_key(stale),
            "stale {} pruned: {}",
            stale,
            config
        );
    }
    assert_eq!(
        servers.len(),
        3,
        "new entry plus other plus zb-backup only: {}",
        config
    );
    let new_keys: Vec<&String> = servers
        .keys()
        .filter(|key| *key != "other" && *key != "zb-backup")
        .collect();
    assert_eq!(new_keys.len(), 1, "exactly one new entry: {}", config);
    let name = new_keys[0].clone();
    assert!(name.starts_with("zb-"), "suffixed server name: {}", name);
    let suffix = &name[3..];
    assert_eq!(suffix.len(), 8, "eight-char suffix: {}", name);
    assert!(
        suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "lowercase hex suffix: {}",
        name
    );
    let entry = &servers[&name];
    assert_eq!(entry["command"], json!([zb_bin(), "mcp"]));
    assert_eq!(
        entry["environment"]["ZUBUG_DATA"],
        t.root.display().to_string()
    );
    let report: Value = serde_json::from_str(&out).expect("json report");
    assert_eq!(report["server"], name);
    assert_eq!(report["registration"], "direct-merge");
}

#[test]
fn test_mcp_connect_defaults_to_cwd_and_writes_nothing_to_global_dirs() {
    let t = T::new();
    t.init();
    let ws = t.tmp.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let sentinel_xdg = t.tmp.join("sentinel-xdg");
    let sentinel_oc = t.tmp.join("sentinel-opencode");
    t.write_text(
        &sentinel_xdg.join("opencode/opencode.json"),
        "{\"sentinel\":true}\n",
    );
    t.write_text(&sentinel_oc.join("opencode.json"), "{\"sentinel\":true}\n");
    let before_xdg = files_under(&sentinel_xdg);
    let before_oc = files_under(&sentinel_oc);
    let empty = empty_path_dir(&t);
    let (code, out, err) = t.run_opts(
        &["mcp", "connect", "--json"],
        true,
        Some(&ws),
        &[
            ("PATH", &empty),
            ("XDG_CONFIG_HOME", &sentinel_xdg.display().to_string()),
            ("OPENCODE_CONFIG_DIR", &sentinel_oc.display().to_string()),
        ],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    let project = fs::canonicalize(&ws)
        .unwrap()
        .join(".opencode/opencode.json");
    assert!(project.is_file(), "cwd workspace gets the project config");
    assert_eq!(
        fs::read_to_string(sentinel_xdg.join("opencode/opencode.json")).unwrap(),
        "{\"sentinel\":true}\n",
        "XDG global config must be untouched"
    );
    assert_eq!(
        fs::read_to_string(sentinel_oc.join("opencode.json")).unwrap(),
        "{\"sentinel\":true}\n",
        "OPENCODE_CONFIG_DIR config must be untouched"
    );
    assert_eq!(files_under(&sentinel_xdg), before_xdg);
    assert_eq!(files_under(&sentinel_oc), before_oc);
}
