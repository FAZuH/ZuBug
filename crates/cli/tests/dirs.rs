mod common;
use common::*;
use serde_json::Value;
use std::fs;
use std::path::Path;

#[test]
fn cli_relocated_roots_work_with_zubug_env_overrides() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let data_root = t.tmp.join("custom/data-store");
    let cache_root = t.tmp.join("custom/cache");
    let config_dir = t.tmp.join("custom/config/zubug");
    let bin_dir = t.tmp.join("custom/bin");
    let data_s = data_root.display().to_string();
    let cache_s = cache_root.display().to_string();
    let config_s = config_dir.display().to_string();
    let bin_s = bin_dir.display().to_string();

    let (code, _out, err) = t.install_sh_env(
        &repo,
        &[workspace.to_str().unwrap()],
        &[
            ("ZUBUG_DATA", data_s.as_str()),
            ("ZUBUG_CACHE", cache_s.as_str()),
            ("ZUBUG_CONFIG_DIR", config_s.as_str()),
            ("ZUBUG_BIN_DIR", bin_s.as_str()),
        ],
    );
    assert_eq!(code, 0, "install failed: {}", err);

    assert!(data_root.join("config.json").is_file());
    assert!(data_root.join("configs/current/bin/zb").is_file());
    let rendered = fs::read_to_string(data_root.join("configs/current/AGENTS.md")).unwrap();
    assert!(
        rendered.contains(&t.resolve(&cache_root).display().to_string()),
        "release did not render the overridden cache root: {}",
        rendered
    );
    let linked = bin_dir.join("zb");
    assert!(
        linked.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false),
        "{} should be a symlink",
        linked.display()
    );
    assert_eq!(
        t.resolve(&linked),
        t.resolve(&data_root.join("configs/current/bin/zb"))
    );
    assert!(config_dir.join("secrets/discord/README.md").is_file());
    assert!(
        !t.home.join(".local/bin/zb").exists(),
        "default bin dir must not receive the link"
    );
    assert!(
        !t.home.join(".config/zubug/secrets/discord/README.md").exists(),
        "default config dir must not receive Discord scaffold"
    );

    let (code, out, err) = t.run_opts(
        &["auth", "status", "--json"],
        false,
        None,
        &[("ZUBUG_CONFIG_DIR", config_s.as_str())],
    );
    assert_eq!(code, 0, "auth status failed: {}", err);
    let status: Value = serde_json::from_str(out.trim()).expect("auth status JSON");
    assert_eq!(
        status["credentials_file"],
        Value::String(config_dir.join("credentials.json").display().to_string())
    );
}

#[test]
fn install_sh_honors_xdg_roots_when_zubug_env_is_empty() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let base = t.tmp.join("xdg");
    let data_home = base.join("data");
    let config_home = base.join("config");
    let cache_home = base.join("cache");
    let bin_home = base.join("bin");
    let data_home_s = data_home.display().to_string();
    let config_home_s = config_home.display().to_string();
    let cache_home_s = cache_home.display().to_string();
    let bin_home_s = bin_home.display().to_string();

    let (code, _out, err) = t.install_sh_env(
        &repo,
        &[workspace.to_str().unwrap()],
        &[
            ("ZUBUG_DATA", ""),
            ("ZUBUG_CACHE", ""),
            ("ZUBUG_CONFIG_DIR", ""),
            ("ZUBUG_BIN_DIR", ""),
            ("XDG_DATA_HOME", data_home_s.as_str()),
            ("XDG_CONFIG_HOME", config_home_s.as_str()),
            ("XDG_CACHE_HOME", cache_home_s.as_str()),
            ("XDG_BIN_HOME", bin_home_s.as_str()),
        ],
    );
    assert_eq!(code, 0, "install failed: {}", err);

    let store = data_home.join("zubug");
    let config = config_home.join("zubug");
    let cache = cache_home.join("zubug");
    let bin = bin_home.join("zb");
    assert!(store.join("config.json").is_file());
    assert!(config.join("secrets/discord/README.md").is_file());
    assert!(
        bin.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false),
        "{} should be a symlink",
        bin.display()
    );
    assert_eq!(
        t.resolve(&bin),
        t.resolve(&store.join("configs/current/bin/zb"))
    );
    let rendered = fs::read_to_string(store.join("configs/current/AGENTS.md")).unwrap();
    assert!(
        rendered.contains(&t.resolve(&cache).display().to_string()),
        "release did not render the XDG cache root: {}",
        rendered
    );
    assert!(
        !Path::new(&t.home).join(".local/bin/zb").exists(),
        "default bin dir must not receive the link"
    );
}
