mod common;
use common::*;
use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

fn current_target(t: &T) -> String {
    fs::read_link(t.root.join("configs/current"))
        .unwrap()
        .display()
        .to_string()
}

fn releases_list(t: &T) -> Vec<String> {
    let dir = t.root.join("configs/releases");
    let mut names: Vec<String> = match fs::read_dir(&dir) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect(),
        Err(_) => vec![],
    };
    names.sort();
    names
}

fn config_bytes(t: &T) -> Vec<u8> {
    fs::read(t.root.join("config.json")).unwrap()
}

fn fake_failing_binary(t: &T) -> PathBuf {
    let fake = t.tmp.join("fake-zb-fail");
    t.write_text(&fake, "#!/bin/sh\nexit 3\n");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    fake
}

#[test]
fn test_install_sh_busy_pointer_aborts_before_any_mutation() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    let busy = t.tmp.join("busy");
    fs::create_dir_all(&busy).unwrap();
    t.write_text(&busy.join("notes.txt"), "x");
    let mut config = t.read_json(&t.root.join("config.json"));
    config["workspace"] = json!(busy.display().to_string());
    t.write_text(&t.root.join("config.json"), &config.to_string());
    let before_target = current_target(&t);
    let before_releases = releases_list(&t);
    let before_config = config_bytes(&t);
    let (code, _o, err) = t.install_sh(&repo, &[]);
    assert_ne!(code, 0, "{}", err);
    assert!(err.contains("no workspace marker"), "{}", err);
    assert_eq!(current_target(&t), before_target);
    assert_eq!(releases_list(&t), before_releases);
    assert_eq!(config_bytes(&t), before_config);
}

#[test]
fn test_install_sh_nonobject_config_aborts_untouched() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    t.write_text(&t.root.join("config.json"), "[]\n");
    let before_target = current_target(&t);
    let before_releases = releases_list(&t);
    let before_config = config_bytes(&t);
    let (code, _o, err) = t.install_sh(&repo, &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("must be a JSON object"), "{}", err);
    assert_eq!(current_target(&t), before_target);
    assert_eq!(releases_list(&t), before_releases);
    assert_eq!(config_bytes(&t), before_config);
}

#[test]
fn test_install_sh_invalid_config_aborts_untouched() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    t.write_text(&t.root.join("config.json"), "{not json\n");
    let before_target = current_target(&t);
    let before_releases = releases_list(&t);
    let before_config = config_bytes(&t);
    let (code, _o, err) = t.install_sh(&repo, &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("invalid JSON"), "{}", err);
    assert_eq!(current_target(&t), before_target);
    assert_eq!(releases_list(&t), before_releases);
    assert_eq!(config_bytes(&t), before_config);
}

#[test]
fn test_install_sh_late_init_failure_restores_first_install() {
    let mut t = T::new();
    let repo = t.make_repo();
    let fake = fake_failing_binary(&t);
    let fake_s = fake.display().to_string();
    let workspace = t.tmp.join("ws");
    let (code, _o, _e) = t.install_sh_env(
        &repo,
        &[workspace.to_str().unwrap()],
        &[("ZB_BINARY_PATH", fake_s.as_str())],
    );
    assert_ne!(code, 0);
    assert!(fs::symlink_metadata(t.root.join("configs/current")).is_err());
    assert!(!t.root.join("config.json").exists());
    assert_eq!(releases_list(&t), Vec::<String>::new());
}

#[test]
fn test_install_sh_late_init_failure_restores_previous_release() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    let before_target = current_target(&t);
    let before_releases = releases_list(&t);
    let before_config = config_bytes(&t);
    // Dirty the repo so the second release id differs from the first.
    t.write_text(&repo.join("configs/AGENTS.md"), "dirty v2\n");
    let fake = fake_failing_binary(&t);
    let fake_s = fake.display().to_string();
    let (code, _o, _e) = t.install_sh_env(
        &repo,
        &["--allow-dirty"],
        &[("ZB_BINARY_PATH", fake_s.as_str())],
    );
    assert_ne!(code, 0);
    assert_eq!(current_target(&t), before_target);
    assert_eq!(releases_list(&t), before_releases);
    assert_eq!(config_bytes(&t), before_config);
}

#[test]
fn test_install_sh_expands_tilde_in_store_env() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let (code, _o, err) = t.install_sh_env(
        &repo,
        &[workspace.to_str().unwrap()],
        &[("ZUBUG_DATA", "~/tilde-store")],
    );
    assert_eq!(code, 0, "{}", err);
    assert!(t.home.join("tilde-store/config.json").is_file());
    assert!(!t.tmp.join("~").exists());
}
