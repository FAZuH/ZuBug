//! zb video engine exit contracts: scan 0/1/2/3, fillcheck 0/1/2, frames 0/1.
//! External tools are stubbed at the boundary (ffmpeg/ffprobe/tesseract on
//! PATH) so the contracts hold on a host without the X or media stack.

mod common;
use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

struct Case {
    t: T,
    out: PathBuf,
    bin: PathBuf,
}

fn write_exe(path: &std::path::Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

const FFPROBE: &str = r##"#!/bin/bash
args=" $* "
case "$args" in
  *"format_tags:stream_tags"*) printf '%s\n' "${STUB_TAGS:-}" ;;
  *"stream=width,height"*) printf '%s\n' "${STUB_SIZE:-4,4}" ;;
  *"format=duration"*) printf '%s\n' "${STUB_DURATION:-10.00}" ;;
  *) printf '0\n' ;;
esac
exit 0
"##;

const FFMPEG: &str = r##"#!/bin/bash
args=" $* "
last="${@: -1}"
if [[ "$args" == *" -f rawvideo "* ]]; then
  n=$(( ${STUB_W:-4} * ${STUB_H:-4} * 3 ))
  if [[ "${STUB_FILL:-ok}" == "bad" ]]; then
    head -c "$n" /dev/zero
  else
    head -c "$n" /dev/zero | tr '\0' '\377'
  fi
  exit 0
fi
if [[ "$last" == *"%04d.png" ]]; then
  dir=$(dirname "$last")
  mkdir -p "$dir"
  : > "$dir/0001.png"
  exit 0
fi
: > "$last"
exit 0
"##;

const TESSERACT: &str = r##"#!/bin/bash
if [[ -n "${STUB_ARGS_FILE:-}" ]]; then
  printf '%s\n' "$@" > "$STUB_ARGS_FILE"
fi
printf '%s\n' "${STUB_OCR:-}" > "$2.txt"
exit 0
"##;

fn case(stubs: &[(&str, &str)]) -> Case {
    let t = T::new();
    let out = t.tmp.join("out");
    let bin = t.tmp.join("bin");
    fs::create_dir_all(&out).unwrap();
    fs::create_dir_all(&bin).unwrap();
    for (name, body) in stubs {
        write_exe(&bin.join(name), body);
    }
    Case { t, out, bin }
}

fn run(case: &Case, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
    let path_env = format!(
        "{}:{}",
        case.bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut env: Vec<(&str, &str)> = vec![("PATH", path_env.as_str())];
    env.extend_from_slice(extra);
    case.t.run_env(args, &env)
}

fn run_isolated(case: &Case, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
    let path_env = case.bin.display().to_string();
    let mut env: Vec<(&str, &str)> = vec![("PATH", path_env.as_str())];
    env.extend_from_slice(extra);
    case.t.run_env(args, &env)
}

fn video(case: &Case) -> String {
    let path = case.out.join("clip.mp4");
    fs::write(&path, "video").unwrap();
    path.display().to_string()
}

fn out(case: &Case) -> String {
    case.out.join("run").display().to_string()
}

#[test]
fn scan_exits_0_when_clean() {
    let case = case(&[
        ("ffprobe", FFPROBE),
        ("ffmpeg", FFMPEG),
        ("tesseract", TESSERACT),
    ]);
    let (code, stdout, stderr) = run(
        &case,
        &["video", "scan", &video(&case), &out(&case)],
        &[("STUB_OCR", "hello world")],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("PASS: no forbidden string"), "{}", stdout);
    assert!(stdout.contains("OCR: 1 frames"), "{}", stdout);
}

#[test]
fn scan_exits_1_on_hits() {
    let case = case(&[
        ("ffprobe", FFPROBE),
        ("ffmpeg", FFMPEG),
        ("tesseract", TESSERACT),
    ]);
    let patterns = case.out.join("patterns.txt");
    fs::write(&patterns, "LANE-9\n").unwrap();
    let (code, stdout, stderr) = run(
        &case,
        &[
            "video",
            "scan",
            &video(&case),
            &out(&case),
            "--patterns",
            &patterns.display().to_string(),
        ],
        &[("STUB_OCR", "found LANE-9 here")],
    );
    assert_eq!(code, 1, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("FAIL: 1 hits (hits.txt)"), "{}", stdout);
    let hits = fs::read_to_string(case.out.join("run/hits.txt")).unwrap();
    assert!(hits.contains("LANE-9"), "{}", hits);
}

#[test]
fn scan_passes_psm_6_to_tesseract() {
    let case = case(&[
        ("ffprobe", FFPROBE),
        ("ffmpeg", FFMPEG),
        ("tesseract", TESSERACT),
    ]);
    let args_file = case.out.join("tesseract.args");
    let (code, stdout, stderr) = run(
        &case,
        &["video", "scan", &video(&case), &out(&case)],
        &[
            ("STUB_OCR", "hello world"),
            ("STUB_ARGS_FILE", args_file.to_str().unwrap()),
        ],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    let args = fs::read_to_string(&args_file).unwrap();
    let lines: Vec<&str> = args.lines().collect();
    assert!(
        lines.windows(2).any(|w| w == ["--psm", "6"]),
        "tesseract must run with --psm 6, got args: {args}"
    );
}

#[test]
fn scan_rescans_ocr_from_an_old_mode() {
    let case = case(&[
        ("ffprobe", FFPROBE),
        ("ffmpeg", FFMPEG),
        ("tesseract", TESSERACT),
    ]);
    let video_path = video(&case);
    let run_dir = case.out.join("run");
    let ocr = run_dir.join("ocr");
    fs::create_dir_all(&ocr).unwrap();
    let md = fs::metadata(&video_path).unwrap();
    let mtime = md
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let old = format!("v1|{}|{}|{}|2|2", video_path, md.len(), mtime);
    fs::write(ocr.join(".params"), old).unwrap();
    fs::write(ocr.join("0001.txt"), "stale garbled read").unwrap();
    let (code, stdout, stderr) = run(
        &case,
        &["video", "scan", &video_path, &run_dir.display().to_string()],
        &[("STUB_OCR", "fresh read")],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("0 resumed"),
        "old-mode OCR must be re-scanned: {}",
        stdout
    );
    assert_eq!(
        fs::read_to_string(ocr.join("0001.txt")).unwrap().trim(),
        "fresh read"
    );
}

#[test]
fn scan_exits_2_when_ocr_is_skipped() {
    let case = case(&[("ffprobe", FFPROBE), ("ffmpeg", FFMPEG)]);
    let (code, stdout, stderr) =
        run_isolated(&case, &["video", "scan", &video(&case), &out(&case)], &[]);
    assert_eq!(code, 2, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("OCR: skipped (tesseract not found)"),
        "{}",
        stdout
    );
    assert!(stdout.contains("INCOMPLETE"), "{}", stdout);
}

#[test]
fn scan_exits_3_on_bad_regex_and_clears_stale_hits() {
    let case = case(&[
        ("ffprobe", FFPROBE),
        ("ffmpeg", FFMPEG),
        ("tesseract", TESSERACT),
    ]);
    let patterns = case.out.join("patterns.txt");
    fs::write(&patterns, "(\n").unwrap();
    let run_dir = case.out.join("run");
    fs::create_dir_all(&run_dir).unwrap();
    fs::write(run_dir.join("hits.txt"), "stale hit from a previous run\n").unwrap();
    let (code, stdout, stderr) = run(
        &case,
        &[
            "video",
            "scan",
            &video(&case),
            &run_dir.display().to_string(),
            "--patterns",
            &patterns.display().to_string(),
        ],
        &[],
    );
    assert_eq!(code, 3, "stdout={stdout} stderr={stderr}");
    assert!(
        stderr.contains("invalid regex in the patterns"),
        "{}",
        stderr
    );
    let hits = fs::read_to_string(run_dir.join("hits.txt")).unwrap();
    assert_eq!(
        hits, "",
        "a failed scan must not leave a previous run's hits"
    );
}

#[test]
fn fillcheck_exits_0_on_a_covered_frame() {
    let case = case(&[("ffprobe", FFPROBE), ("ffmpeg", FFMPEG)]);
    let (code, stdout, stderr) = run(
        &case,
        &[
            "video",
            "fillcheck",
            &video(&case),
            &out(&case),
            "--samples",
            "2",
        ],
        &[("STUB_FILL", "ok")],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("PASS: panes cover the frame"), "{}", stdout);
    assert!(stdout.contains("t=2.50s ok"), "{}", stdout);
}

#[test]
fn fillcheck_exits_1_on_an_uncovered_frame() {
    let case = case(&[("ffprobe", FFPROBE), ("ffmpeg", FFMPEG)]);
    let (code, stdout, stderr) = run(
        &case,
        &[
            "video",
            "fillcheck",
            &video(&case),
            &out(&case),
            "--samples",
            "1",
        ],
        &[("STUB_FILL", "bad")],
    );
    assert_eq!(code, 1, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("FAIL: uncovered area (fillcheck.txt)"),
        "{}",
        stdout
    );
    assert!(stdout.contains("columns 0-3"), "{}", stdout);
}

#[test]
fn fillcheck_exits_2_on_a_tool_failure() {
    let case = case(&[("ffprobe", FFPROBE), ("ffmpeg", FFMPEG)]);
    let (code, _stdout, stderr) = run(
        &case,
        &["video", "fillcheck", &video(&case), &out(&case)],
        &[("STUB_SIZE", "not-a-size")],
    );
    assert_eq!(code, 2, "stderr={stderr}");
    assert!(stderr.contains("cannot read the frame size"), "{}", stderr);
}

#[test]
fn frames_exits_0_and_writes_requested_frames() {
    let case = case(&[("ffprobe", FFPROBE), ("ffmpeg", FFMPEG)]);
    let (code, stdout, stderr) = run(
        &case,
        &[
            "video",
            "frames",
            &video(&case),
            &out(&case),
            "--sheet",
            "0",
            "1",
            "2.5",
        ],
        &[],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("f_1.png"), "{}", stdout);
    assert!(stdout.contains("f_2.5.png"), "{}", stdout);
    assert!(case.out.join("run/f_1.png").exists());
    assert!(case.out.join("run/f_2.5.png").exists());
}

#[test]
fn frames_exits_1_when_a_timestamp_is_past_the_end() {
    let case = case(&[("ffprobe", FFPROBE), ("ffmpeg", FFMPEG)]);
    let (code, stdout, stderr) = run(
        &case,
        &[
            "video",
            "frames",
            &video(&case),
            &out(&case),
            "--sheet",
            "0",
            "99",
        ],
        &[("STUB_DURATION", "10.00")],
    );
    assert_eq!(code, 1, "stdout={stdout} stderr={stderr}");
    assert!(
        stderr.contains("zb video frames: timestamp 99 is past the end"),
        "{}",
        stderr
    );
}
