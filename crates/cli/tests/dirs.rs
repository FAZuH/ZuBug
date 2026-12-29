mod common;
use common::*;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn run_control_zb(
    control: &Path,
    extra_env: &[(String, String)],
    args: &[&str],
) -> (i32, String, String) {
    let mut cmd = Command::new("bash");
    cmd.arg(control).args(args);
    cmd.env_clear();
    cmd.env("PATH", std::env::var("PATH").unwrap_or_default());
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    let out = cmd.output().expect("spawn control-zb");
    (
        out.status.code().unwrap_or(1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn hostile_env(bin: &str, root: &Path, home: &Path) -> Vec<(String, String)> {
    let path = |sub: &str| root.join(sub).display().to_string();
    let mut env = vec![
        ("HOME".to_string(), home.display().to_string()),
        ("USER".to_string(), "hostile-user".to_string()),
        ("ZB_BINARY_PATH".to_string(), bin.to_string()),
        ("TMPDIR".to_string(), path("tmp")),
        (
            "DISCORD_NOTIFY_SECRETS_FILE".to_string(),
            path("discord-notify.key"),
        ),
        ("ZB_BUGCROWD_TOKEN_FILE".to_string(), path("bugcrowd-token")),
        (
            "ZB_BUGCROWD_API_TOKEN".to_string(),
            "hostile-env-token".to_string(),
        ),
        ("ZB_AGENT_ID".to_string(), "hostile-agent".to_string()),
        ("ZB_SKIP_MCP_CONNECT".to_string(), "1".to_string()),
        ("ZB_SKIP_DISCORD_SECRETS".to_string(), "1".to_string()),
        ("ZB_SKIP_WIKI_INIT".to_string(), "1".to_string()),
        ("FAZUH_AGENT_HOME".to_string(), path("fazuh-agent-home")),
        ("ZUBUG_INSTALL_REEXEC".to_string(), "1".to_string()),
        ("ZUBUG_SERVE_PORT".to_string(), "9999".to_string()),
        ("ZUBUG_SERVE_BIND".to_string(), "10.9.9.9".to_string()),
        ("BOARD_DATA".to_string(), path("board-data")),
        ("BOARD_SOCKET".to_string(), path("board-socket")),
        ("BOARD_CLOCK_FILE".to_string(), path("board-clock")),
        ("BOARD_SNAPSHOT_SECONDS".to_string(), "1".to_string()),
        ("BOARD_BLOCK_CHECK_SECONDS".to_string(), "1".to_string()),
        ("NODE_OPTIONS".to_string(), "--require /hostile".to_string()),
    ];
    for (key, sub) in [
        ("XDG_CONFIG_HOME", "xdg-config"),
        ("XDG_CACHE_HOME", "xdg-cache"),
        ("XDG_DATA_HOME", "xdg-data"),
        ("XDG_BIN_HOME", "xdg-bin"),
        ("ZUBUG_CONFIG_DIR", "zubug-config"),
        ("ZUBUG_CACHE", "zubug-cache"),
        ("ZUBUG_DATA", "zubug-data"),
        ("ZUBUG_BIN_DIR", "zubug-bin"),
        ("ZUBUG_WEB_DATA_DIR", "zubug-web"),
        ("ZUBUG_SNAPSHOT", "zubug-snapshot.db"),
        ("ZUBUG_SERVE_TOKEN_FILE", "zubug-serve-token"),
        ("ZUBUG_PROJECT_CONFIG_DIR", "zubug-project-config"),
    ] {
        env.push((key.to_string(), path(sub)));
    }
    env
}

#[test]
fn verify_zb_harness_scrubs_hostile_env() {
    let t = T::new();
    let control = repo_root().join(".opencode/skills/verify-zb/scripts/control-zb");
    let hostile_root = t.tmp.join("hostile");
    let hostile_home = hostile_root.join("home");
    fs::create_dir_all(&hostile_home).unwrap();
    let env = hostile_env(zb_bin(), &hostile_root, &hostile_home);
    let scrubbed_keys = [
        "TMPDIR",
        "DISCORD_NOTIFY_SECRETS_FILE",
        "ZB_BUGCROWD_TOKEN_FILE",
        "ZB_BUGCROWD_API_TOKEN",
        "ZB_AGENT_ID",
        "ZB_BINARY_PATH",
        "ZB_SKIP_MCP_CONNECT",
        "ZB_SKIP_DISCORD_SECRETS",
        "ZB_SKIP_WIKI_INIT",
        "FAZUH_AGENT_HOME",
        "ZUBUG_INSTALL_REEXEC",
        "ZUBUG_SERVE_PORT",
        "ZUBUG_SERVE_BIND",
        "BOARD_DATA",
        "BOARD_SOCKET",
        "BOARD_CLOCK_FILE",
        "BOARD_SNAPSHOT_SECONDS",
        "BOARD_BLOCK_CHECK_SECONDS",
        "NODE_OPTIONS",
    ];
    for key in scrubbed_keys {
        assert!(
            env.iter().any(|(k, _)| k == key),
            "hostile_env must inject {}",
            key
        );
    }

    let (code, out, err) = run_control_zb(&control, &env, &["new-run"]);
    assert_eq!(code, 0, "new-run failed: {}", err);
    let run = PathBuf::from(out.trim());
    assert!(run.is_dir(), "new-run printed {}: {}", out, err);
    t.own_cleanup(run.clone());

    let run_arg = run.display().to_string();
    let (code, out, err) = run_control_zb(
        &control,
        &env,
        &["zb", &run_arg, "--", "auth", "status", "--json"],
    );
    assert_eq!(code, 0, "auth status failed: {} / {}", out, err);
    let status: Value = serde_json::from_str(out.trim()).expect("auth status JSON");
    assert_eq!(
        status["credentials_file"],
        Value::String(
            run.join("instance/home/.config/zubug/credentials.json")
                .display()
                .to_string()
        ),
        "hostile config env must not redirect the pinned command"
    );

    let (code, out, err) = run_control_zb(
        &control,
        &env,
        &["zb", &run_arg, "--", "wiki", "status", "--json"],
    );
    assert_eq!(code, 0, "wiki status failed: {} / {}", out, err);
    let wiki: Value = serde_json::from_str(out.trim()).expect("wiki status JSON");
    assert_eq!(
        wiki["path"],
        Value::String(
            run.join("instance/home/.cache/zubug/wiki/all-about-bug-bounty")
                .display()
                .to_string()
        ),
        "hostile cache env must not redirect the pinned command"
    );

    let stub = t.tmp.join("env-stub");
    fs::write(&stub, "#!/usr/bin/env bash\nenv\n").unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let stub_env = hostile_env(&stub.display().to_string(), &hostile_root, &hostile_home);
    let (code, out, err) = run_control_zb(&control, &stub_env, &["zb", &run_arg, "--", "probe"]);
    assert_eq!(code, 0, "stub probe failed: {} / {}", out, err);
    let child: BTreeMap<String, String> = out
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(child.get("HOME").map(String::as_str), Some(run.join("instance/home").to_string_lossy().as_ref()));
    assert_eq!(
        child.get("XDG_CONFIG_HOME").map(String::as_str),
        Some(run.join("instance/home/.config").to_string_lossy().as_ref())
    );
    assert_eq!(child.get("ZUBUG_DATA").map(String::as_str), Some(""));
    assert_eq!(child.get("ZUBUG_CACHE").map(String::as_str), Some(""));
    assert_eq!(child.get("OPENCODE_CONFIG_DIR").map(String::as_str), Some(run.join("instance/home/.config/opencode").to_string_lossy().as_ref()));
    assert_eq!(child.get("USER").map(String::as_str), Some("tester"));
    for key in child.keys() {
        if key.starts_with("ZUBUG_") || key.starts_with("XDG_") {
            assert!(
                matches!(key.as_str(), "ZUBUG_DATA" | "ZUBUG_CACHE" | "XDG_CONFIG_HOME"),
                "unexpected override leaked into pinned command: {}={:?}",
                key,
                child.get(key)
            );
        }
    }
    for key in scrubbed_keys {
        assert!(
            !child.contains_key(key),
            "{} leaked into pinned command: {:?}",
            key,
            child.get(key)
        );
    }
}

#[test]
fn verify_zb_ws_env_pins_and_unsets_overrides() {
    let t = T::new();
    let control = repo_root().join(".opencode/skills/verify-zb/scripts/control-zb");
    let hostile_root = t.tmp.join("hostile-ws");
    let hostile_home = hostile_root.join("home");
    fs::create_dir_all(&hostile_home).unwrap();
    let env = hostile_env(zb_bin(), &hostile_root, &hostile_home);
    let name = format!("envtest-{}", std::process::id());
    let (code, out, err) = run_control_zb(&control, &env, &["ws-create", &name]);
    assert_eq!(code, 0, "ws-create failed: {} / {}", out, err);
    let ws = PathBuf::from(out.trim());
    t.own_cleanup(ws.clone());

    let (code, out, err) = run_control_zb(&control, &env, &["ws-env", &name]);
    assert_eq!(code, 0, "ws-env failed: {} / {}", out, err);
    let home = ws.join("instance/home");
    let expected_exports = [
        ("HOME", home.display().to_string()),
        ("XDG_CONFIG_HOME", home.join(".config").display().to_string()),
        (
            "OPENCODE_CONFIG_DIR",
            home.join(".config/opencode").display().to_string(),
        ),
        ("ZUBUG_DATA", ws.join("instance/store").display().to_string()),
        ("ZUBUG_CACHE", ws.join("instance/cache").display().to_string()),
        ("USER", "tester".to_string()),
        ("GIT_CONFIG_GLOBAL", "/dev/null".to_string()),
        ("GIT_CONFIG_SYSTEM", "/dev/null".to_string()),
    ];
    for (key, expected) in expected_exports {
        let line = format!("export {}={}", key, shell_quote(&expected));
        assert!(
            out.lines().any(|l| l == line),
            "ws-env missing {} in:\n{}",
            line,
            out
        );
    }
    let unset = out.lines().find(|line| line.starts_with("unset ")).expect("unset line");
    let mut actual_unset: Vec<&str> = unset.split_whitespace().skip(1).collect();
    actual_unset.sort_unstable();
    let mut expected_unset = vec![
        "DISCORD_NOTIFY_SECRETS_FILE",
        "ZB_BUGCROWD_TOKEN_FILE",
        "ZB_BUGCROWD_API_TOKEN",
        "ZUBUG_INSTALL_REEXEC",
        "ZUBUG_PROJECT_CONFIG_DIR",
        "ZUBUG_CONFIG_DIR",
        "ZUBUG_BIN_DIR",
        "ZUBUG_WEB_DATA_DIR",
        "ZUBUG_SNAPSHOT",
        "ZUBUG_SERVE_TOKEN_FILE",
        "ZUBUG_ADMIN_TOKEN_FILE",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_BIN_HOME",
    ];
    expected_unset.sort_unstable();
    assert_eq!(actual_unset, expected_unset, "ws-env unset line: {}", unset);
}

#[test]
fn verify_zb_campaigns_assertion_guard_rejects_empty_or_bogus() {
    let t = T::new();
    let control = repo_root().join(".opencode/skills/verify-zb/scripts/control-zb");
    let ok = t.tmp.join("ok.txt");
    let empty = t.tmp.join("empty.txt");
    let bogus = t.tmp.join("bogus.txt");
    let failed = t.tmp.join("failed.txt");
    let body = t.tmp.join("body.json");
    let assertions = t.tmp.join("assertions.txt");
    let detail = t.tmp.join("detail.log");
    fs::write(&ok, "one=ok\ntwo=ok\n").unwrap();
    fs::write(&empty, "").unwrap();
    fs::write(&bogus, "one=ok\ntwo=\nthree=bogus\n").unwrap();
    fs::write(&failed, "one=ok\ntwo=fail\n").unwrap();
    fs::write(&body, "{\"value\": 1}\n").unwrap();

    let script = r#"
. "$1"
campaigns_assertions_ok "$2" && echo guard_ok=ok || echo guard_ok=fail
campaigns_assertions_ok "$3" && echo guard_empty=fail || echo guard_empty=ok
campaigns_assertions_ok "$4" && echo guard_bogus=fail || echo guard_bogus=ok
campaigns_assertions_ok "$5" && echo guard_fail=fail || echo guard_fail=ok
CAMPAIGNS_DETAIL="$8"
python3() { :; }
campaigns_expect "$7" stub_empty 200 200 "$6" "isinstance(d, dict)"
python3() { printf 'ok\n'; }
campaigns_expect "$7" stub_okish 200 200 "$6" "isinstance(d, dict)"
python3() { exit 127; }
campaigns_expect "$7" stub_broken 200 200 "$6" "isinstance(d, dict)"
unset -f python3
campaigns_expect "$7" real_ok 200 200 "$6" "isinstance(d, dict)"
campaigns_assert "$7" direct_bogus bogus
cat "$7"
"#;
    let out = Command::new("bash")
        .arg("-c")
        .arg(script)
        .arg("bash")
        .arg(&control)
        .arg(&ok)
        .arg(&empty)
        .arg(&bogus)
        .arg(&failed)
        .arg(&body)
        .arg(&assertions)
        .arg(&detail)
        .output()
        .expect("spawn bash guard test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "guard helper shell failed: {stderr}");
    for line in [
        "guard_ok=ok",
        "guard_empty=ok",
        "guard_bogus=ok",
        "guard_fail=ok",
        "stub_empty=fail",
        "stub_okish=ok",
        "stub_broken=fail",
        "real_ok=ok",
        "direct_bogus=fail",
    ] {
        assert!(
            stdout.lines().any(|l| l == line),
            "missing {line} in:\n{stdout}\nstderr:\n{stderr}"
        );
    }
}

#[test]
fn verify_zb_campaigns_probe_reaps_server_on_sigterm() {
    let t = T::new();
    let control = repo_root().join(".opencode/skills/verify-zb/scripts/control-zb");
    let (code, out, err) = run_control_zb(&control, &[], &["new-run"]);
    assert_eq!(code, 0, "new-run failed: {err}");
    let run = PathBuf::from(out.trim());
    assert!(run.is_dir(), "new-run printed {}: {}", out, err);
    t.own_cleanup(run.clone());

    let fake = t.tmp.join("fake-zb");
    let pidfile = t.tmp.join("fake-zb.pid");
    fs::write(
        &fake,
        "#!/usr/bin/env bash\nif [ \"${1:-}\" = \"--root\" ] && [ \"${3:-}\" = \"doctor\" ]; then\n  printf '{\"errors\":[],\"warnings\":[],\"info\":[\"store.db: schema version 5\"]}\\n'\n  exit 0\nfi\nif [ \"${1:-}\" = \"--root\" ] && [ \"${3:-}\" = \"init\" ]; then\n  touch \"$2/.zubug\"\n  exit 0\nfi\nif [ \"${1:-}\" = \"--root\" ] && [ \"${3:-}\" = \"serve\" ]; then\n  printf '%s\\n' \"$$\" > \"$FAKE_ZB_PIDFILE\"\n  trap 'exit 0' TERM INT\n  while :; do sleep 0.1; done\nfi\nexit 0\n",
    )
    .unwrap();
    set_mode(&fake, 0o755);

    let mut child = Command::new("bash")
        .arg(&control)
        .args(["campaigns-probe", run.to_str().unwrap()])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("ZB_BINARY_PATH", &fake)
        .env("FAKE_ZB_PIDFILE", &pidfile)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn campaigns-probe");
    let mut server_pid = None;
    for _ in 0..300 {
        if let Ok(text) = fs::read_to_string(&pidfile) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                server_pid = Some(pid);
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let pid = server_pid.expect("fake zb serve should have started");
    let proc_path = PathBuf::from(format!("/proc/{pid}"));
    assert!(proc_path.exists(), "fake server {pid} should be alive before SIGTERM");

    let sent = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("send SIGTERM to campaigns-probe");
    assert!(sent.success(), "kill -TERM failed");
    let exit = child.wait().expect("wait campaigns-probe");
    assert!(!exit.success(), "interrupted campaigns-probe should exit nonzero");
    let mut gone = false;
    for _ in 0..300 {
        if !proc_path.exists() {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !gone {
        let _ = Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
    }
    assert!(gone, "fake server pid {pid} survived SIGTERM to campaigns-probe");
}

const FAKE_CAMPAIGNS_ZB: &str = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
if "doctor" in args and "--json" in args:
    raw = open(os.environ["FAKE_ZB_DOCTOR"], encoding="utf-8").read()
    if raw == "UNREADABLE":
        raise SystemExit(1)
    sys.stdout.write(raw)
    raise SystemExit(0)
if "serve" in args:
    if os.environ.get("FAKE_ZB_MODE") == "skip-no-serve":
        raise SystemExit(99)
    from http.server import BaseHTTPRequestHandler, HTTPServer
    class Handler(BaseHTTPRequestHandler):
        def reply(self):
            self.send_response(404)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":"not found"}')
        do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = reply
        def log_message(self, *args):
            pass
    server = HTTPServer(("127.0.0.1", 0), Handler)
    print("zb serve: listening on http://127.0.0.1:%d" % server.server_address[1], file=sys.stderr, flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    raise SystemExit(0)
if "init" in args:
    for index, value in enumerate(args):
        if value == "--root" and index + 1 < len(args):
            with open(os.path.join(args[index + 1], ".zubug"), "w", encoding="utf-8") as handle:
                handle.write("{}\n")
    raise SystemExit(0)
raise SystemExit(0)
"#;

fn run_fake_probe(
    t: &T,
    subcommand: &str,
    mode: &str,
    doctor_json: &str,
) -> (i32, String, String, PathBuf) {
    let control = repo_root().join(".opencode/skills/verify-zb/scripts/control-zb");
    let (code, out, err) = run_control_zb(&control, &[], &["new-run"]);
    assert_eq!(code, 0, "new-run failed: {err}");
    let run = PathBuf::from(out.trim());
    assert!(run.is_dir(), "new-run printed {}: {}", out, err);
    t.own_cleanup(run.clone());
    let fake = t.tmp.join("fake-zb");
    let doctor = t.tmp.join("doctor.json");
    fs::write(&fake, FAKE_CAMPAIGNS_ZB).unwrap();
    set_mode(&fake, 0o755);
    fs::write(&doctor, doctor_json).unwrap();
    let out = Command::new("bash")
        .arg(&control)
        .args([subcommand, run.to_str().unwrap()])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("ZB_BINARY_PATH", &fake)
        .env("FAKE_ZB_MODE", mode)
        .env("FAKE_ZB_DOCTOR", &doctor)
        .output()
        .expect("spawn probe");
    (
        out.status.code().unwrap_or(1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        run,
    )
}

fn run_fake_campaigns_probe(
    t: &T,
    mode: &str,
    doctor_json: &str,
) -> (i32, String, String, PathBuf) {
    run_fake_probe(t, "campaigns-probe", mode, doctor_json)
}

#[test]
fn verify_zb_campaigns_probe_skips_schema_below_5() {
    let t = T::new();
    let (code, out, err, run) = run_fake_campaigns_probe(
        &t,
        "skip-no-serve",
        r#"{"errors":[],"warnings":[],"info":["store.db: schema version 4"]}"#,
    );
    assert_eq!(code, 0, "skip probe failed: {out}\n{err}");
    assert!(
        out.contains("SKIP campaigns: store schema version 4 is below 5"),
        "missing SKIP line:\n{out}\n{err}"
    );
    let assertions =
        fs::read_to_string(run.join("evidence/campaigns-assertions.txt")).unwrap_or_default();
    assert!(
        assertions.trim().is_empty(),
        "skip must write no route assertions:\n{assertions}"
    );
    let log = fs::read_to_string(run.join("evidence/campaigns-probe.log")).unwrap_or_default();
    assert!(
        log.contains("skip: store schema version 4 is below 5"),
        "missing skip reason log: {log}"
    );
    assert!(
        !run.join("evidence/campaigns-serve.log").exists(),
        "skip must not start zb serve"
    );
}

#[test]
fn verify_zb_campaigns_probe_runs_schema_5_and_fails_404() {
    let t = T::new();
    let (code, out, err, run) = run_fake_campaigns_probe(
        &t,
        "run",
        r#"{"errors":[],"warnings":[],"info":["store.db: schema version 5"]}"#,
    );
    assert_ne!(code, 0, "404 route must fail:\n{out}\n{err}");
    assert!(!out.contains("SKIP campaigns"), "schema 5 must not skip:\n{out}");
    let assertions =
        fs::read_to_string(run.join("evidence/campaigns-assertions.txt")).unwrap_or_default();
    assert!(
        assertions.lines().any(|line| line == "server_start=ok"),
        "schema 5 probe should start the server:\n{assertions}\n{err}"
    );
    assert!(
        assertions.lines().any(|line| line == "web_version=fail"),
        "missing 404 route must record fail:\n{assertions}\n{err}"
    );
    let detail = fs::read_to_string(run.join("evidence/campaigns-detail.log")).unwrap_or_default();
    assert!(
        detail.contains("web_version: status=404 want=200"),
        "missing 404 detail:\n{detail}"
    );
}

#[test]
fn verify_zb_campaigns_probe_fails_unreadable_schema_version() {
    let t = T::new();
    let (code, out, err, run) = run_fake_campaigns_probe(
        &t,
        "run",
        r#"{"errors":[],"warnings":[],"info":["store.db: missing schema_version"]}"#,
    );
    assert_ne!(code, 0, "unreadable schema must fail:\n{out}\n{err}");
    assert!(!out.contains("SKIP campaigns"), "unreadable schema must not skip:\n{out}");
    assert!(
        err.contains("FAIL campaigns: cannot read store schema version"),
        "missing unreadable schema error:\n{err}"
    );
    let assertions =
        fs::read_to_string(run.join("evidence/campaigns-assertions.txt")).unwrap_or_default();
    assert!(
        assertions.lines().any(|line| line == "schema_read=fail"),
        "unreadable schema should record fail:\n{assertions}"
    );
    assert!(
        !run.join("evidence/campaigns-serve.log").exists(),
        "unreadable schema must not start zb serve"
    );
}

#[test]
fn verify_zb_campaign_requests_probe_skips_schema_below_6() {
    let t = T::new();
    let (code, out, err, run) = run_fake_probe(
        &t,
        "campaign-requests-probe",
        "skip-no-serve",
        r#"{"errors":[],"warnings":[],"info":["store.db: schema version 5"]}"#,
    );
    assert_eq!(code, 0, "skip probe failed: {out}\n{err}");
    assert!(
        out.contains("SKIP campaign-requests: store schema version 5 is below 6"),
        "missing SKIP line:\n{out}\n{err}"
    );
    let assertions = fs::read_to_string(run.join("evidence/campaign-requests-assertions.txt"))
        .unwrap_or_default();
    assert!(
        assertions.trim().is_empty(),
        "skip must write no route assertions:\n{assertions}"
    );
    let log =
        fs::read_to_string(run.join("evidence/campaign-requests-probe.log")).unwrap_or_default();
    assert!(
        log.contains("skip: store schema version 5 is below 6"),
        "missing skip reason log: {log}"
    );
    assert!(
        !run.join("evidence/campaign-requests-serve.log").exists(),
        "skip must not start zb serve"
    );
    assert!(
        !run.join("evidence/campaign-requests-discord.json").exists(),
        "skip must not start the fake Discord server"
    );
}

#[test]
fn verify_zb_campaign_requests_probe_runs_schema_6_and_fails_404() {
    let t = T::new();
    let (code, out, err, run) = run_fake_probe(
        &t,
        "campaign-requests-probe",
        "run",
        r#"{"errors":[],"warnings":[],"info":["store.db: schema version 6"]}"#,
    );
    assert_ne!(code, 0, "404 route must fail:\n{out}\n{err}");
    assert!(!out.contains("SKIP campaign-requests"), "schema 6 must not skip:\n{out}");
    let assertions = fs::read_to_string(run.join("evidence/campaign-requests-assertions.txt"))
        .unwrap_or_default();
    assert!(
        assertions.lines().any(|line| line == "server_start=ok"),
        "schema 6 probe should start the server:\n{assertions}\n{err}"
    );
    assert!(
        assertions.lines().any(|line| line == "web_version=fail"),
        "missing 404 route must record fail:\n{assertions}\n{err}"
    );
    let detail = fs::read_to_string(run.join("evidence/campaign-requests-detail.log"))
        .unwrap_or_default();
    assert!(
        detail.contains("web_version: status=404 want=200"),
        "missing 404 detail:\n{detail}"
    );
}

#[test]
fn verify_zb_campaign_requests_probe_fails_unreadable_schema_version() {
    let t = T::new();
    let (code, out, err, run) = run_fake_probe(
        &t,
        "campaign-requests-probe",
        "run",
        r#"{"errors":[],"warnings":[],"info":["store.db: missing schema_version"]}"#,
    );
    assert_ne!(code, 0, "unreadable schema must fail:\n{out}\n{err}");
    assert!(!out.contains("SKIP campaign-requests"), "unreadable schema must not skip:\n{out}");
    assert!(
        err.contains("FAIL campaign-requests: cannot read store schema version"),
        "missing unreadable schema error:\n{err}"
    );
    let assertions = fs::read_to_string(run.join("evidence/campaign-requests-assertions.txt"))
        .unwrap_or_default();
    assert!(
        assertions.lines().any(|line| line == "schema_read=fail"),
        "unreadable schema should record fail:\n{assertions}"
    );
    assert!(
        !run.join("evidence/campaign-requests-serve.log").exists(),
        "unreadable schema must not start zb serve"
    );
}

fn pids_with_cmdline_containing(needle: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Ok(pid) = name.parse::<u32>() else {
                continue;
            };
            let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else {
                continue;
            };
            if String::from_utf8_lossy(&cmdline).contains(needle) {
                pids.push(pid);
            }
        }
    }
    pids
}

#[test]
fn verify_zb_campaign_requests_probe_reaps_servers_on_sigterm() {
    let t = T::new();
    let control = repo_root().join(".opencode/skills/verify-zb/scripts/control-zb");
    let (code, out, err) = run_control_zb(&control, &[], &["new-run"]);
    assert_eq!(code, 0, "new-run failed: {err}");
    let run = PathBuf::from(out.trim());
    assert!(run.is_dir(), "new-run printed {}: {}", out, err);
    t.own_cleanup(run.clone());

    let fake = t.tmp.join("fake-zb");
    let pidfile = t.tmp.join("fake-zb.pid");
    fs::write(
        &fake,
        "#!/usr/bin/env bash\nif [ \"${1:-}\" = \"--root\" ] && [ \"${3:-}\" = \"doctor\" ]; then\n  printf '{\"errors\":[],\"warnings\":[],\"info\":[\"store.db: schema version 6\"]}\\n'\n  exit 0\nfi\nif [ \"${1:-}\" = \"--root\" ] && [ \"${3:-}\" = \"init\" ]; then\n  touch \"$2/.zubug\"\n  exit 0\nfi\nif [ \"${1:-}\" = \"--root\" ] && [ \"${3:-}\" = \"serve\" ]; then\n  printf '%s\\n' \"$$\" > \"$FAKE_ZB_PIDFILE\"\n  trap 'exit 0' TERM INT\n  while :; do sleep 0.1; done\nfi\nexit 0\n",
    )
    .unwrap();
    set_mode(&fake, 0o755);

    let mut child = Command::new("bash")
        .arg(&control)
        .args(["campaign-requests-probe", run.to_str().unwrap()])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("ZB_BINARY_PATH", &fake)
        .env("FAKE_ZB_PIDFILE", &pidfile)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn campaign-requests-probe");
    let mut server_pid = None;
    let mut discord_pid = None;
    let discord_script = run.join("instance/fake-discord.py");
    let needle = discord_script.display().to_string();
    for _ in 0..500 {
        if server_pid.is_none() {
            if let Ok(text) = fs::read_to_string(&pidfile) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    server_pid = Some(pid);
                }
            }
        }
        if discord_pid.is_none() {
            if let Some(pid) = pids_with_cmdline_containing(&needle).into_iter().next() {
                discord_pid = Some(pid);
            }
        }
        if server_pid.is_some() && discord_pid.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let server_pid = server_pid.expect("fake zb serve should have started");
    let discord_pid = discord_pid.expect("fake Discord server should have started");
    let sent = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("send SIGTERM to campaign-requests-probe");
    assert!(sent.success(), "kill -TERM failed");
    let exit = child.wait().expect("wait campaign-requests-probe");
    assert!(!exit.success(), "interrupted campaign-requests-probe should exit nonzero");
    let server_proc = PathBuf::from(format!("/proc/{server_pid}"));
    let discord_proc = PathBuf::from(format!("/proc/{discord_pid}"));
    let mut gone = false;
    for _ in 0..300 {
        if !server_proc.exists() && !discord_proc.exists() {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !gone {
        for pid in [server_pid, discord_pid] {
            if PathBuf::from(format!("/proc/{pid}")).exists() {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
            }
        }
    }
    assert!(
        gone,
        "server pid {server_pid} or Discord pid {discord_pid} survived SIGTERM to campaign-requests-probe"
    );
}

fn shell_quote(value: &str) -> String {
    if value.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn force_rmtree_never_changes_modes_behind_a_symlink() {
    let t = T::new();
    let outside = t.tmp.join("outside");
    let outside_file = outside.join("file");
    let fixture = t.tmp.join("fixture");
    let top_link = t.tmp.join("top-link");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&fixture).unwrap();
    fs::write(&outside_file, "keep").unwrap();
    set_mode(&outside, 0o755);
    set_mode(&outside_file, 0o644);
    symlink(&outside, fixture.join("dir-link")).unwrap();
    symlink(&outside_file, fixture.join("file-link")).unwrap();
    symlink(&outside, &top_link).unwrap();

    force_rmtree(&fixture);
    force_rmtree(&top_link);

    assert_eq!((mode_of(&outside), mode_of(&outside_file)), (0o755, 0o644));
    assert!(!fixture.exists() && fs::symlink_metadata(&top_link).is_err());
}

#[test]
fn force_rmtree_removes_locked_directories() {
    let t = T::new();
    let fixture = t.tmp.join("fixture");
    let read_only = fixture.join("read-only");
    let no_search = fixture.join("no-search");
    fs::create_dir_all(&read_only).unwrap();
    fs::create_dir_all(&no_search).unwrap();
    fs::write(read_only.join("file"), "x").unwrap();
    fs::write(no_search.join("file"), "x").unwrap();
    set_mode(&read_only, 0o555);
    set_mode(&no_search, 0o600);

    force_rmtree(&fixture);

    assert!(!fixture.exists());
}
