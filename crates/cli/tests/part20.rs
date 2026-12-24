//! zb video record retention rule (issue #68, ported to zb in issue #30): raw.mp4 is deleted only after
//! the trim encode exits 0 and the final verify (ffprobe) passes.
//! Per test-guidelines, "A test must be falsifiable": the success case
//! fails while zb video record keeps raw unconditionally, and the verify case
//! fails while no probe runs. Stubs sit at the true external boundary
//! (ffmpeg/ffprobe/X tools on PATH); assertions check filesystem state.

mod common;
use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Case {
    t: T,
    out: PathBuf,
    bin: PathBuf,
    plan: PathBuf,
}

fn write_exe(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn setup_case() -> Case {
    let t = T::new();
    let out = t.tmp.join("video");
    let bin = t.tmp.join("bin");
    fs::create_dir_all(&out).unwrap();
    fs::create_dir_all(&bin).unwrap();

    write_exe(
        &bin.join("ffmpeg"),
        r##"#!/usr/bin/env bash
out=""
for a in "$@"; do
  case "$a" in
    *raw.mp4) out="$a" ;;
    *final.mp4) out="$a" ;;
    *still-*.png) out="$a" ;;
  esac
done
args=" $* "
if [[ "$args" == *" -f x11grab "* && "$args" == *" -frames:v "* ]]; then
  printf 'png-bytes\n' > "$out"
  exit 0
fi
if [[ "$args" == *" -f x11grab "* ]]; then
  printf 'raw-bytes\n' > "$out"
  exec sleep 2 >/dev/null 2>&1 </dev/null
fi
if [[ "$args" == *" -i "*raw.mp4* ]]; then
  if [[ "${STUB_ENCODE:-ok}" == "fail" ]]; then
    printf 'partial\n' > "$out"
    echo "stub encode failure" >&2
    exit 3
  fi
  if [[ "${STUB_ENCODE:-ok}" == "empty" ]]; then
    : > "$out"
    exit 0
  fi
  printf 'final-bytes\n' > "$out"
  exit 0
fi
echo "stub ffmpeg: unhandled arguments: $*" >&2
exit 9
"##,
    );
    write_exe(
        &bin.join("ffprobe"),
        r##"#!/usr/bin/env bash
if [[ "${STUB_PROBE:-ok}" == "fail" ]]; then
  echo "stub probe failure" >&2
  exit 1
fi
printf '1.23\n'
exit 0
"##,
    );
    write_exe(
        &bin.join("xdotool"),
        r##"#!/usr/bin/env bash
case "${1:-}" in
  search)
    echo 4242
    ;;
  getwindowgeometry)
    printf 'WINDOW=4242\nX=0\nY=0\nWIDTH=1920\nHEIGHT=1080\n'
    ;;
  type)
    status=0
    case "${!#}" in *denied*) status=1 ;; esac
    for f in "$ZB_TEST_STATE"/.zb-*-attacker.prompt; do
      [[ -e "$f" ]] || continue
      printf '%s %s-typed-%s\n' "$status" "$(date +%s.%N)" "$$" > "$f"
    done
    ;;
esac
exit 0
"##,
    );
    write_exe(
        &bin.join("xterm"),
        r##"#!/usr/bin/env bash
rc=""
for a in "$@"; do
  case "$a" in
    *".rc"*)
      rc=$(printf '%s' "$a" | tr ' ' '\n' | grep '\.rc$' | head -1 | tr -d "'\"")
      ;;
  esac
done
if [[ -n "$rc" ]]; then
  sentinel="${rc%.rc}.prompt"
  mkdir -p "$(dirname "$sentinel")"
  printf '0 %s-start\n' "$(date +%s.%N)" > "$sentinel"
fi
exec sleep 30 >/dev/null 2>&1 </dev/null
"##,
    );
    write_exe(&bin.join("xsetroot"), "#!/usr/bin/env bash\nexit 0\n");
    write_exe(
        &bin.join("Xvfb"),
        "#!/usr/bin/env bash\nexec sleep 30 >/dev/null 2>&1 </dev/null\n",
    );

    let plan = out.join("video-commands.txt");
    t.write_text(&plan, "pane attacker full\nrun attacker echo hello\n");
    Case { t, out, bin, plan }
}

fn run_record(case: &Case, dry: bool, encode: &str, probe: &str) -> (i32, String, String) {
    let mut cmd = Command::new(zb_bin());
    cmd.args(["video", "record"]);
    if dry {
        cmd.arg("--dry-run");
    }
    cmd.args([
        "--display",
        ":99",
        "--pre",
        "0",
        "--post",
        "0",
        "--tail",
        "0",
        "--timeout",
        "5",
    ])
    .arg(&case.plan)
    .arg(&case.out);
    let path_env = format!(
        "{}:{}",
        case.bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    isolate_zb_env(&mut cmd, &case.t.home);
    cmd.env("PATH", path_env)
        .env("STUB_ENCODE", encode)
        .env("STUB_PROBE", probe)
        .env("ZB_TEST_STATE", case.out.join("state"));
    let output = cmd.output().expect("run zb video record");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

fn takes_text(case: &Case) -> String {
    fs::read_to_string(case.out.join("takes.log")).unwrap_or_default()
}

#[test]
fn record_encode_failure_keeps_raw_and_exits_nonzero() {
    let case = setup_case();
    let (code, stdout, stderr) = run_record(&case, false, "fail", "ok");
    assert_ne!(
        code, 0,
        "encode failure must exit nonzero (stdout={stdout} stderr={stderr})"
    );
    assert!(
        case.out.join("raw.mp4").exists(),
        "encode failure must keep raw.mp4"
    );
    assert!(
        !takes_text(&case).contains("raw.mp4 removed"),
        "encode failure must not log a raw removal"
    );
}

#[test]
fn record_verify_failure_keeps_raw_and_exits_nonzero() {
    let case = setup_case();
    let (code, stdout, stderr) = run_record(&case, false, "ok", "fail");
    assert_ne!(
        code, 0,
        "verify failure must exit nonzero (stdout={stdout} stderr={stderr})"
    );
    assert!(
        case.out.join("raw.mp4").exists(),
        "verify failure must keep raw.mp4"
    );
    assert!(
        !takes_text(&case).contains("raw.mp4 removed"),
        "verify failure must not log a raw removal"
    );
}

#[test]
fn record_empty_final_verify_failure_keeps_raw_and_exits_nonzero() {
    let case = setup_case();
    let (code, stdout, stderr) = run_record(&case, false, "empty", "ok");
    assert_ne!(
        code, 0,
        "empty final must fail verify (stdout={stdout} stderr={stderr})"
    );
    assert!(
        case.out.join("raw.mp4").exists(),
        "empty final must keep raw.mp4"
    );
    assert!(
        !takes_text(&case).contains("raw.mp4 removed"),
        "empty final must not log a raw removal"
    );
}

#[test]
fn record_success_removes_raw_and_logs_removal_in_take_line() {
    let case = setup_case();
    let (code, stdout, stderr) = run_record(&case, false, "ok", "ok");
    assert_eq!(
        code, 0,
        "record success must exit 0 (stdout={stdout} stderr={stderr})"
    );
    let final_mp4 = case.out.join("final.mp4");
    assert!(
        fs::metadata(&final_mp4)
            .map(|m| m.len() > 0)
            .unwrap_or(false),
        "success must leave a non-empty final.mp4"
    );
    assert!(
        !case.out.join("raw.mp4").exists(),
        "success must remove raw.mp4 after encode and verify pass"
    );
    let takes = takes_text(&case);
    assert!(
        takes.contains("take 1"),
        "take line missing in takes.log: {takes}"
    );
    assert!(
        takes.contains("raw.mp4 removed"),
        "take line must state raw.mp4 was removed: {takes}"
    );
}

#[test]
fn record_dry_run_stills_unchanged_by_raw_rule() {
    let case = setup_case();
    let (code, stdout, stderr) = run_record(&case, true, "ok", "ok");
    assert_eq!(
        code, 0,
        "dry run must exit 0 (stdout={stdout} stderr={stderr})"
    );
    assert!(
        case.out.join("still-start.png").exists(),
        "dry run must save still-start.png"
    );
    assert!(
        case.out.join("still-end.png").exists(),
        "dry run must save still-end.png"
    );
    assert!(
        !case.out.join("raw.mp4").exists(),
        "dry run must not create raw.mp4"
    );
    assert!(
        !case.out.join("final.mp4").exists(),
        "dry run must not create final.mp4"
    );
    assert!(
        !takes_text(&case).contains("raw.mp4 removed"),
        "dry run must not log a raw removal"
    );
}

fn record_plan(steps: &str) -> (Case, i32, String) {
    let case = setup_case();
    case.t
        .write_text(&case.plan, &format!("pane attacker full\n{steps}"));
    let (code, _stdout, stderr) = run_record(&case, false, "ok", "ok");
    (case, code, stderr)
}

#[test]
fn record_failed_on_camera_command_stops_the_take() {
    let (case, code, stderr) = record_plan("run attacker cat denied\nrun attacker echo after\n");

    assert_ne!(code, 0, "a failed command must stop the take");
    assert!(
        stderr.contains("`cat denied` exited 1") && stderr.contains("run-fail"),
        "{stderr}"
    );
    assert!(!case.out.join("final.mp4").exists());
    assert_eq!(takes_text(&case), "");
    let log = fs::read_to_string(case.out.join("capture.log")).unwrap();
    // One `clear` setup step and the failing command; the next step is never typed.
    assert_eq!(log.matches(" enter\n").count(), 2, "{log}");
}

#[test]
fn record_expected_failure_keeps_the_take() {
    let (case, code, stderr) = record_plan("run-fail attacker cat denied\n");

    assert_eq!(code, 0, "{stderr}");
    assert!(takes_text(&case).contains("take 1"));
}

#[test]
fn record_expected_failure_that_succeeds_stops_the_take() {
    let (case, code, stderr) = record_plan("run-fail attacker echo hello\n");

    assert_ne!(code, 0);
    assert!(stderr.contains("expected to fail"), "{stderr}");
    assert_eq!(takes_text(&case), "");
}

// `-displayfd` makes Xvfb skip its lock file and start at :0, where it replaces
// the socket of a server that has no lock, so the number is always explicit.
#[test]
fn record_without_display_names_each_number_and_moves_on_when_xvfb_exits() {
    let case = setup_case();
    let calls = case.out.join("xvfb.calls");
    write_exe(
        &case.bin.join("Xvfb"),
        "#!/usr/bin/env bash\nprintf '%s\\n' \"$*\" >> \"$ZB_TEST_XVFB_CALLS\"\nexit 1\n",
    );
    let mut cmd = Command::new(zb_bin());
    cmd.args(["video", "record", "--dry-run"])
        .arg(&case.plan)
        .arg(&case.out);
    let path_env = format!(
        "{}:{}",
        case.bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    isolate_zb_env(&mut cmd, &case.t.home);
    cmd.env("PATH", path_env).env("ZB_TEST_XVFB_CALLS", &calls);

    cmd.output().expect("run zb video record");

    let calls = fs::read_to_string(&calls).unwrap();
    assert!(!calls.contains("-displayfd"), "{calls}");
    let numbers: Vec<u32> = calls
        .lines()
        .map(|line| {
            let first = line.split(' ').next().unwrap();
            first.strip_prefix(':').unwrap().parse().unwrap()
        })
        .collect();
    assert!(numbers.len() > 1, "{calls}");
    assert!(numbers[0] >= 99 && numbers[1] > numbers[0], "{calls}");
}
