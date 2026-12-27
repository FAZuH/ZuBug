mod common;

use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn ready_repo(t: &T) -> PathBuf {
    let repo = t.make_repo();
    let helper = repo.join("configs/systemd/zubug-campaign-location.py");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    fs::copy(repo_root().join("configs/systemd/zubug-campaign-location.py"), &helper).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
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
            "boot helper",
        ],
    );
    repo
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct Fakes {
    bin: PathBuf,
    systemctl_log: PathBuf,
    opencode_log: PathBuf,
    loginctl_log: PathBuf,
    units: PathBuf,
}

fn fakes(t: &T, opencode: bool, uname: Option<&str>) -> Fakes {
    let bin = t.tmp.join("fakebin");
    fs::create_dir_all(&bin).unwrap();
    let systemctl_log = t.tmp.join("systemctl.log");
    let opencode_log = t.tmp.join("opencode.log");
    let loginctl_log = t.tmp.join("loginctl.log");
    let units = t.tmp.join("units.txt");
    script(
        &bin.join("systemctl"),
        r#"#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_SYSTEMCTL_LOG"
if [ "${FAKE_SYSTEMCTL_FAIL:-}" = "1" ]; then exit 1; fi
if [ "${FAKE_SYSTEMCTL_RESTART_FAIL:-}" = "1" ]; then
  case "$*" in
    *restart*) exit 1 ;;
  esac
fi
case "$*" in
  *is-active*)
    [ "${FAKE_SYSTEMCTL_ACTIVE:-}" = "1" ] && exit 0 || exit 3
    ;;
  *list-units*)
    [ -f "${FAKE_SYSTEMCTL_UNITS_FILE:-}" ] && cat "$FAKE_SYSTEMCTL_UNITS_FILE"
    exit 0
    ;;
esac
exit 0
"#,
    );
    script(
        &bin.join("loginctl"),
        r#"#!/usr/bin/env bash
printf '%s
' "$*" >> "$FAKE_LOGINCTL_LOG"
[ "${FAKE_LOGINCTL_FAIL:-}" = "1" ] && exit 1
exit 0
"#,
    );
    if opencode {
        script(
            &bin.join("opencode"),
            "#!/usr/bin/env bash\nprintf 'opencode %s\\n' \"$*\" >> \"$FAKE_OPENCODE_LOG\"\nexit 0\n",
        );
    }
    if let Some(os) = uname {
        script(
            &bin.join("uname"),
            &format!("#!/usr/bin/env bash\nif [ \"${{1:-}}\" = \"-s\" ]; then printf '{os}\\n'; else printf 'x86_64\\n'; fi\n"),
        );
    }
    Fakes { bin, systemctl_log, opencode_log, loginctl_log, units }
}

fn envs<'a>(
    f: &'a Fakes,
    path: &'a str,
    extra: &'a [(&'static str, &'static str)],
) -> Vec<(&'a str, &'a str)> {
    let mut all = vec![
        ("ZB_SKIP_BOOT_SERVICE", "0"),
        ("PATH", path),
        ("FAKE_SYSTEMCTL_LOG", f.systemctl_log.to_str().unwrap()),
        ("FAKE_OPENCODE_LOG", f.opencode_log.to_str().unwrap()),
        ("FAKE_LOGINCTL_LOG", f.loginctl_log.to_str().unwrap()),
        ("FAKE_LOGINCTL_FAIL", "0"),
        ("FAKE_SYSTEMCTL_UNITS_FILE", f.units.to_str().unwrap()),
        ("FAKE_SYSTEMCTL_ACTIVE", "0"),
    ];
    all.extend_from_slice(extra);
    all
}

fn path_for(f: &Fakes) -> String {
    format!("{}:/usr/bin:/bin", f.bin.display())
}

#[test]
fn install_sets_up_and_enables_the_boot_service_by_default_without_enrolling_campaigns() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);

    let (code, out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");

    let unit = t.home.join(".config/systemd/user/zubug-campaign.service");
    let unit_text = fs::read_to_string(&unit).unwrap();
    assert!(unit_text.contains(&f.bin.join("opencode").display().to_string()), "{unit_text}");
    assert!(unit_text.contains("serve --service"), "{unit_text}");
    assert!(unit_text.contains("ExecStartPost="), "{unit_text}");
    assert!(unit_text.contains("ZUBUG_DATA="), "{unit_text}");
    assert!(unit_text.contains(&workspace.display().to_string()), "{unit_text}");
    let config = t.read_json(&t.home.join(".config/opencode/opencode.json"));
    assert_eq!(config["experimental"]["location_idle_timeout"], json!(false));
    let log = fs::read_to_string(&f.systemctl_log).unwrap_or_default();
    assert!(log.contains("--user daemon-reload"), "{log}");
    assert!(log.contains("--user enable --now zubug-campaign.service"), "{log}");
    assert!(out.contains("enabled and started zubug-campaign.service"), "{out}");
    assert!(!workspace.join(".opencode/zubug/plugin.json").exists(), "campaigns must stay off");
    let loginctl = fs::read_to_string(&f.loginctl_log).unwrap_or_default();
    assert!(loginctl.contains("enable-linger tester"), "{loginctl}");
    let _ = err;
}

#[test]
fn install_campaigns_flag_enrols_and_re_runs_leave_the_setting_alone() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let plugin = workspace.join(".opencode/zubug/plugin.json");
    let f = fakes(&t, true, None);
    let path = path_for(&f);

    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    assert!(!plugin.exists());
    run_git(&workspace, &["init", "-q"]);
    fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    fs::write(&plugin, "{\"url\":\"http://x\",\"token\":\"t\",\"campaigns\":false}\n").unwrap();
    fs::set_permissions(&plugin, fs::Permissions::from_mode(0o640)).unwrap();

    let no_boot = envs(&f, &path, &[("ZB_SKIP_BOOT_SERVICE", "1")]);
    std::thread::sleep(Duration::from_millis(1100));
    t.install_ok(&repo, &[]);
    let data = fs::read_to_string(&plugin).unwrap();
    let json: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(json["campaigns"], json!(false));
    assert_eq!(json["url"], json!("http://x"));
    assert_eq!(fs::metadata(&plugin).unwrap().permissions().mode() & 0o777, 0o640);

    std::thread::sleep(Duration::from_millis(1100));
    let (code, _out, err) = t.install_sh_env(&repo, &["--campaigns"], &no_boot);
    assert_eq!(code, 0, "{err}");
    let json: Value = serde_json::from_str(&fs::read_to_string(&plugin).unwrap()).unwrap();
    assert_eq!(json["campaigns"], json!(true));
    assert_eq!(json["url"], json!("http://x"));
    assert_eq!(fs::metadata(&plugin).unwrap().permissions().mode() & 0o777, 0o640);

    std::thread::sleep(Duration::from_millis(1100));
    t.install_ok(&repo, &[]);
    let json: Value = serde_json::from_str(&fs::read_to_string(&plugin).unwrap()).unwrap();
    assert_eq!(json["campaigns"], json!(true), "a plain re-run keeps the setting");
}

#[test]
fn an_already_running_campaign_service_is_left_running_and_not_doubled() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[("FAKE_SYSTEMCTL_ACTIVE", "1")]);

    let (code, out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    let log = fs::read_to_string(&f.systemctl_log).unwrap_or_default();
    assert!(log.contains("--user enable zubug-campaign.service"), "{log}");
    assert!(!log.contains("enable --now"), "must not start a second service: {log}");
    assert!(out.contains("already running"), "{out}");
}

#[test]
fn a_foreign_running_opencode_service_is_not_conflicted_or_broken() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);
    let service_json = t.home.join(".local/state/opencode/service.json");
    fs::create_dir_all(service_json.parent().unwrap()).unwrap();
    let original = format!("{{\"pid\":{},\"url\":\"http://127.0.0.1:4096\"}}\n", std::process::id());
    fs::write(&service_json, &original).unwrap();

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("already running") && err.contains("left untouched"), "{err}");
    assert!(!t.home.join(".config/systemd/user/zubug-campaign.service").exists());
    let log = fs::read_to_string(&f.systemctl_log).unwrap_or_default();
    assert!(!log.contains("enable"), "{log}");
    assert_eq!(fs::read_to_string(&service_json).unwrap(), original);
}

#[test]
fn a_foreign_running_systemd_opencode_unit_is_skipped() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);
    fs::write(&f.units, "opencode.service loaded active running OpenCode\n").unwrap();

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("opencode.service") && err.contains("left untouched"), "{err}");
    assert!(!t.home.join(".config/systemd/user/zubug-campaign.service").exists());
}

#[test]
fn no_boot_service_flag_skips_the_boot_service_and_leaves_campaigns_off() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);

    let (code, _out, err) = t.install_sh_env(
        &repo,
        &[workspace.to_str().unwrap(), "--no-boot-service"],
        &extra,
    );
    assert_eq!(code, 0, "{err}");
    assert!(!t.home.join(".config/systemd/user/zubug-campaign.service").exists());
    assert!(!t.home.join(".config/opencode/opencode.json").exists());
    assert!(!f.systemctl_log.exists());
    assert!(!workspace.join(".opencode/zubug/plugin.json").exists());
}

#[test]
fn systemd_that_fails_warns_and_the_install_still_succeeds() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[("FAKE_SYSTEMCTL_FAIL", "1")]);

    let (code, out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("daemon-reload failed"), "{err}");
    assert!(
        t.home.join(".config/systemd/user/zubug-campaign.service").exists(),
        "the unit is still written for a later systemd"
    );
    assert!(out.contains("zubug-campaign.service"), "{out}");
    assert!(!workspace.join(".opencode/zubug/plugin.json").exists());
}

#[test]
fn linger_failure_warns_with_the_command_and_the_install_still_succeeds() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[("FAKE_LOGINCTL_FAIL", "1")]);

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("loginctl enable-linger tester"), "{err}");
    let loginctl = fs::read_to_string(&f.loginctl_log).unwrap_or_default();
    assert!(loginctl.contains("enable-linger tester"), "{loginctl}");
}

#[test]
fn campaigns_on_an_already_running_service_restart_it() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[("FAKE_SYSTEMCTL_ACTIVE", "1")]);
    // The first install creates the workspace; its own git repo keeps the
    // project config inside the test workspace, not the enclosing checkout.
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    run_git(&workspace, &["init", "-q"]);
    std::thread::sleep(Duration::from_millis(1100));

    let (code, out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap(), "--campaigns"], &extra);
    assert_eq!(code, 0, "{err}");
    let log = fs::read_to_string(&f.systemctl_log).unwrap_or_default();
    assert!(log.contains("--user restart zubug-campaign.service"), "{log}");
    assert!(out.contains("restarted zubug-campaign.service"), "{out}");
    let plugin: Value = serde_json::from_str(&fs::read_to_string(workspace.join(".opencode/zubug/plugin.json")).unwrap()).unwrap();
    assert_eq!(plugin["campaigns"], json!(true));
}

#[test]
fn campaigns_warn_with_the_restart_command_when_the_restart_fails() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(
        &f,
        &path,
        &[("FAKE_SYSTEMCTL_ACTIVE", "1"), ("FAKE_SYSTEMCTL_RESTART_FAIL", "1")],
    );
    t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    run_git(&workspace, &["init", "-q"]);
    std::thread::sleep(Duration::from_millis(1100));

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap(), "--campaigns"], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("restart the service yourself: systemctl --user restart zubug-campaign.service"),
        "{err}"
    );
}

#[test]
fn opencode_jsonc_warns_and_skips_the_boot_service() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);
    let config_dir = t.home.join(".config/opencode");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(config_dir.join("opencode.jsonc"), "{ // keep\n}\n").unwrap();

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("boot service skipped") && err.contains("opencode.jsonc"), "{err}");
    assert!(!t.home.join(".config/systemd/user/zubug-campaign.service").exists());
    assert!(!config_dir.join("opencode.json").exists());
}

#[test]
fn invalid_opencode_config_warns_and_skips_the_boot_service() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);
    let config_dir = t.home.join(".config/opencode");
    fs::create_dir_all(&config_dir).unwrap();
    let path_cfg = config_dir.join("opencode.json");
    fs::write(&path_cfg, "{ not json").unwrap();

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("boot service skipped") && err.contains("invalid JSON"), "{err}");
    assert_eq!(fs::read_to_string(&path_cfg).unwrap(), "{ not json");
    assert!(!t.home.join(".config/systemd/user/zubug-campaign.service").exists());
}

#[test]
fn unwritable_opencode_config_warns_and_skips_the_boot_service() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, None);
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);
    let config_dir = t.home.join(".config/opencode");
    fs::create_dir_all(&config_dir).unwrap();
    let path_cfg = config_dir.join("opencode.json");
    fs::write(&path_cfg, "{}\n").unwrap();
    fs::set_permissions(&config_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    fs::set_permissions(&config_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("boot service skipped") && err.contains("could not write"), "{err}");
    assert_eq!(fs::read_to_string(&path_cfg).unwrap(), "{}\n");
    assert!(!t.home.join(".config/systemd/user/zubug-campaign.service").exists());
}

#[test]
fn no_systemd_warns_and_the_install_still_succeeds() {
    let mut t = T::new();
    let repo = ready_repo(&t);
    let workspace = t.tmp.join("ws");
    let f = fakes(&t, true, Some("Darwin"));
    let path = path_for(&f);
    let extra = envs(&f, &path, &[]);

    let (code, _out, err) = t.install_sh_env(&repo, &[workspace.to_str().unwrap()], &extra);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("systemd is not available"), "{err}");
    assert!(!t.home.join(".config/systemd/user/zubug-campaign.service").exists());
    assert!(!f.systemctl_log.exists());
}

#[test]
fn campaign_location_helper_authenticates_encodes_and_retries_after_401() {
    let t = T::new();
    let helper = repo_root().join("configs/systemd/zubug-campaign-location.py");
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured = requests.clone();
    let server = thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let mut text = String::new();
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                text.push_str(&String::from_utf8_lossy(&buf[..n]));
                if text.contains("\r\n\r\n") {
                    break;
                }
            }
            captured.lock().unwrap().push(text);
            let response = if attempt == 0 {
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            };
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    let service = t.tmp.join("service.json");
    fs::write(
        &service,
        format!("{{\"url\":\"http://127.0.0.1:{port}\",\"password\":\"secret\"}}\n"),
    )
    .unwrap();
    let out = Command::new("python3")
        .arg(&helper)
        .arg(&service)
        .arg("/ws/a b")
        .output()
        .expect("run campaign location helper");
    server.join().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("loaded /ws/a b"));
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests.iter() {
        assert!(
            request.starts_with("GET /api/location?location%5Bdirectory%5D=%2Fws%2Fa+b HTTP/1.1\r\n"),
            "{}",
            request
        );
        assert!(
            request.contains("Authorization: Basic b3BlbmNvZGU6c2VjcmV0"),
            "{}",
            request
        );
    }
}
