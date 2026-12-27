mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const VECTOR: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H";
const ASSET: &str = "api.acme.com";
const FORM_CMD: &str = "curl -s https://api.acme.com/token";

fn clean_form() -> String {
    "---\nplatform: hackerone\ntarget: api.acme.com\nasset: api.acme.com\nweakness: Information Disclosure\ncwe: CWE-200 (Exposure of Sensitive Information)\nseverity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)\ntitle: Acme API leaks session tokens to unauthenticated callers\n---\n\n## Summary\n\nAn unauthenticated attacker can read session tokens from the public Acme token endpoint. The token service serializes the session for every caller, so anyone who reaches the endpoint receives a valid token.\n\nAffected version: acme-api 1.2.3\n\n## Description\n\nThe token handler builds the response from the session record without checking that the caller owns that session.\n\n## Steps to reproduce\n\n1. Request the token endpoint without credentials.\n\n```bash\ncurl -s https://api.acme.com/token\n# expected: 401 with no token in the body\n# actual: 200 with a session token in the body\n```\n\n2. Negative control: the same request for a public identifier that has no session.\n\n```bash\ncurl -s https://api.acme.com/public\n# expected: 401 with no token in the body\n# actual: 401 with no token in the body\n```\n\n## Suggested fix\n\nReject unauthenticated requests in the token handler before serializing the session.\n\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n".to_string()
}

fn plant(t: &T, slug: &str) -> PathBuf {
    t.init();
    if !t.record_exists(&t.root.join("programs/hackerone/acme/program.json")) {
        t.program("hackerone/acme", &[]);
    }
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"max_severity\":\"critical\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        &format!("hackerone/acme/{}", slug),
        "--title",
        "Acme API leaks session tokens",
        "--asset",
        ASSET,
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        slug,
        "severity_type=cvss-3.1",
        &format!("cvss_vector={}", VECTOR),
    ]);
    let dir = t.root.join("findings/hackerone/acme").join(slug);
    t.write_text(&dir.join("FORM.md"), &clean_form());
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    dir
}

fn finding_record(t: &T, slug: &str) -> Value {
    t.read_json(&t.root.join(format!("findings/hackerone/acme/{}", slug)))
}

fn check(t: &T, slug: &str) -> (i32, String, String) {
    t.run(&["check", "finding", slug])
}

fn check_clean(t: &T, slug: &str) {
    let (code, out, err) = check(t, slug);
    assert_eq!(code, 0, "check finding must pass: out={} err={}", out, err);
    assert!(out.is_empty(), "clean check passes silently, got: {}", out);
}

fn valid_video_block() -> Value {
    json!({
        "form_pin": {"kind": "sha256", "value": "a".repeat(64)},
        "panes": [
            {"name": "attacker", "role": "attacker", "account": "attacker", "position": "left", "shows": "attacker shell", "command": "bash --noprofile --rcfile {rc} -i"},
            {"name": "victim", "role": "victim", "account": "victim", "position": "right", "shows": "victim shell", "command": "bash --noprofile --rcfile {rc} -i"}
        ],
        "cases": [
            {"name": "case 1", "capability": "read a session token", "on_camera_events": [format!("run attacker {}", FORM_CMD), "pause 3"], "readback": "token visible for 3 s"}
        ],
        "off_camera_setup": [{"pane": "victim", "command": "cd /srv/lab"}],
        "boundary_step": format!("run attacker {}", FORM_CMD),
        "props": [],
        "scripted_exceptions": [],
        "disclosures": ["Scripted input (zb video record)."],
        "duration_s": null,
        "frame_count": null
    })
}

fn write_video_file(t: &T, block: &Value) -> String {
    let mut b = block.clone();
    if let Some(obj) = b.as_object_mut() {
        obj.remove("form_pin");
        obj.remove("view_sha256");
    }
    let path = t.tmp.join("video-block.json");
    t.write_text(&path, &b.to_string());
    path.display().to_string()
}

fn video_set_from_file(t: &T, block: &Value) -> String {
    let file = write_video_file(t, block);
    t.zb_ok(&["video", "set", "x", "--from-file", &file])
}

fn set_block_fails(t: &T, block: Value, case: &str, needle: &str) {
    let (code, _out, err) = t.run(&["finding", "set", "x", &format!("video={}", block)]);
    assert_ne!(code, 0, "case {} must be rejected on set", case);
    assert!(
        err.contains(needle),
        "case {} error must mention '{}', got: {}",
        case,
        needle,
        err
    );
}

#[test]
fn video_validator_matrix_rejects_bad_blocks() {
    let t = T::new();
    plant(&t, "x");
    let mut empty_panes = valid_video_block();
    empty_panes["panes"] = json!([]);
    set_block_fails(&t, empty_panes, "empty panes", "panes");
    let mut dup_panes = valid_video_block();
    dup_panes["panes"][1]["name"] = json!("attacker");
    set_block_fails(&t, dup_panes, "duplicate pane names", "name");
    let mut no_reason = valid_video_block();
    no_reason["scripted_exceptions"] = json!([{"command": "./poc.sh", "reason": ""}]);
    set_block_fails(&t, no_reason, "exception without reason", "reason");
    assert!(finding_record(&t, "x").get("video").is_none());
}

#[test]
fn boundary_step_must_equal_first_case_event() {
    let t = T::new();
    plant(&t, "x");
    let mut block = valid_video_block();
    block["boundary_step"] = json!("pause 3");
    set_block_fails(&t, block, "boundary not first event", "boundary_step");
    let mut pause_first = valid_video_block();
    pause_first["cases"][0]["on_camera_events"] =
        json!(["pause 3", format!("run attacker {}", FORM_CMD)]);
    pause_first["boundary_step"] = json!("pause 3");
    set_block_fails(
        &t,
        pause_first,
        "boundary is not a run/send event",
        "boundary",
    );
}

#[test]
fn form_command_validation_at_video_set() {
    let t = T::new();
    plant(&t, "x");
    // Run command verbatim in FORM steps: passes.
    video_set_from_file(&t, &valid_video_block());
    // Command not in FORM and no exception: fails naming the command.
    let mut off_form = valid_video_block();
    off_form["cases"][0]["on_camera_events"][0] =
        json!("run attacker curl -s https://example.com/nope");
    off_form["boundary_step"] = json!("run attacker curl -s https://example.com/nope");
    let file = write_video_file(&t, &off_form);
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", &file]);
    assert_ne!(code, 0, "non-FORM run command without exception must fail");
    assert!(
        err.contains("example.com/nope"),
        "error names the command: {}",
        err
    );
    // Script invocation without exception: fails naming the command.
    let mut scripted = valid_video_block();
    scripted["cases"][0]["on_camera_events"][0] = json!("run attacker ./poc.sh");
    scripted["boundary_step"] = json!("run attacker ./poc.sh");
    let file = write_video_file(&t, &scripted);
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", &file]);
    assert_ne!(code, 0, "script invocation without exception must fail");
    assert!(
        err.contains("./poc.sh"),
        "error names the script command: {}",
        err
    );
    // Same script invocation with a scripted exception: passes.
    scripted["scripted_exceptions"] =
        json!([{"command": "./poc.sh", "reason": "vendor entrypoint disclosed in CAPTURE-NOTES"}]);
    video_set_from_file(&t, &scripted);
}

#[test]
fn run_fail_event_is_validated_like_run_and_rendered_into_the_plan() {
    let t = T::new();
    let dir = plant(&t, "x");
    let mut block = valid_video_block();
    let event = format!("run-fail attacker {}", FORM_CMD);
    block["cases"][0]["on_camera_events"][0] = json!(event);
    block["boundary_step"] = json!(event);
    video_set_from_file(&t, &block);
    let commands = fs::read_to_string(dir.join(".scratch/video/video-commands.txt")).unwrap();
    assert!(commands.contains(&event), "{}", commands);

    block["cases"][0]["on_camera_events"][0] = json!("run-fail attacker cat /nope");
    block["boundary_step"] = json!("run-fail attacker cat /nope");
    let file = write_video_file(&t, &block);
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", &file]);
    assert_ne!(code, 0, "a run-fail command outside FORM must fail");
    assert!(err.contains("cat /nope"), "{}", err);
}

#[test]
fn video_renderers_script_commands_and_receipt() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    let stages = dir.join(".scratch/stages");
    let script = fs::read_to_string(stages.join("40_VIDEO_SCRIPT.md")).unwrap();
    assert!(
        script
            .lines()
            .next()
            .unwrap_or("")
            .contains("generated by zb"),
        "script header"
    );
    let headings = [
        "## Panes",
        "## Cases",
        "## Off-camera setup",
        "## On-camera role boundary",
        "## Props",
        "## Disclosures",
        "## Scripted exceptions",
        "## Acceptance",
    ];
    let mut at = 0usize;
    for heading in headings {
        let pos = script[at..]
            .find(heading)
            .unwrap_or_else(|| panic!("heading {} missing or out of order", heading));
        at += pos + heading.len();
    }
    assert!(
        script.contains("| attacker | attacker | attacker | left |"),
        "pane table row: {}",
        script
    );
    let commands = fs::read_to_string(dir.join(".scratch/video/video-commands.txt")).unwrap();
    assert!(
        commands.contains("pane attacker left bash --noprofile --rcfile {rc} -i"),
        "pane directive: {}",
        commands
    );
    assert!(
        commands.contains("pane victim right"),
        "victim pane directive: {}",
        commands
    );
    assert!(
        commands.contains("setup victim cd /srv/lab"),
        "setup directive: {}",
        commands
    );
    assert!(
        commands.contains(&format!("run attacker {}", FORM_CMD)),
        "run directive: {}",
        commands
    );
    assert!(
        commands.contains("pause 3"),
        "pause directive: {}",
        commands
    );
    let receipt_path = stages.join("40_VIDEO_RECEIPT.md");
    let receipt = fs::read_to_string(&receipt_path).unwrap();
    assert!(
        receipt.contains("not recorded"),
        "receipt duration before recording: {}",
        receipt
    );
    t.zb_ok(&[
        "video",
        "set",
        "x",
        "--duration-s",
        "20",
        "--frame-count",
        "300",
    ]);
    let receipt = fs::read_to_string(&receipt_path).unwrap();
    assert!(
        receipt.contains("20"),
        "receipt duration after set: {}",
        receipt
    );
    assert!(
        receipt.contains("300"),
        "receipt frame count after set: {}",
        receipt
    );
    assert_eq!(finding_record(&t, "x")["video"]["duration_s"], json!(20));
    assert_eq!(finding_record(&t, "x")["video"]["frame_count"], json!(300));
}

#[test]
fn check_finding_video_drift_b21_and_generate_clears() {
    let t = T::new();
    let dir = plant(&t, "x");
    check_clean(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    check_clean(&t, "x");
    let commands_path = dir.join(".scratch/video/video-commands.txt");
    let original = fs::read_to_string(&commands_path).unwrap();
    fs::write(&commands_path, format!("{}tampered line\n", original)).unwrap();
    let (code, out, _err) = check(&t, "x");
    assert_ne!(
        code, 0,
        "hand-edited video-commands.txt must fail check: {}",
        out
    );
    assert!(
        out.lines()
            .any(|l| l.starts_with("B21") && l.contains("unjustified")),
        "B21 unjustified: {}",
        out
    );
    assert!(
        out.contains("zb stages generate"),
        "remedy names generate: {}",
        out
    );
    t.zb_ok(&["stages", "generate", "x"]);
    check_clean(&t, "x");
    let script_path = dir.join(".scratch/stages/40_VIDEO_SCRIPT.md");
    fs::write(
        &script_path,
        format!("{}tampered\n", fs::read_to_string(&script_path).unwrap()),
    )
    .unwrap();
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "hand-edited video script must fail check: {}", out);
    assert!(
        out.lines().any(|l| l.starts_with("B21")),
        "B21 for script drift: {}",
        out
    );
    t.zb_ok(&["stages", "generate", "x"]);
    check_clean(&t, "x");
}

#[test]
fn video_check_poc_symlink_target_enforced() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    let video_dir = dir.join(".scratch/video");
    t.write_text(&video_dir.join("final.mp4"), "not a real mp4");
    std::os::unix::fs::symlink("elsewhere.mp4", dir.join("POC.mp4")).unwrap();
    let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
    assert_ne!(
        code, 0,
        "wrong POC.mp4 symlink target must fail video-check"
    );
    assert!(
        err.contains("POC.mp4 symlink target"),
        "error names the link check: {}",
        err
    );
}

fn tool_present(tool: &str) -> bool {
    Command::new(tool)
        .arg("-version")
        .output()
        .map(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty())
        .unwrap_or(false)
}

#[test]
fn video_check_integration_ffprobe_clip_pass_and_tamper_fails() {
    if !tool_present("ffprobe") || !tool_present("ffmpeg") {
        eprintln!("skipping video-check integration: ffprobe/ffmpeg not present");
        return;
    }
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    let video_dir = dir.join(".scratch/video");
    let final_path = video_dir.join("final.mp4");
    let gen = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1920x1080:rate=15:duration=20",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "23",
            "-pix_fmt",
            "yuv420p",
            "-r",
            "15",
        ])
        .arg(&final_path)
        .output()
        .expect("spawn ffmpeg generate");
    assert!(
        gen.status.success(),
        "generate clip: {}",
        String::from_utf8_lossy(&gen.stderr)
    );
    std::os::unix::fs::symlink(".scratch/video/final.mp4", dir.join("POC.mp4")).unwrap();
    t.write_text(
        &video_dir.join("capture.log"),
        "1710000000.000000000 trim 0 20.00 take 1\n",
    );
    let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
    assert_eq!(code, 0, "compliant clip must pass video-check: {}", err);
    t.zb_ok(&[
        "video",
        "set",
        "x",
        "--duration-s",
        "20",
        "--frame-count",
        "300",
    ]);
    let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
    assert_eq!(
        code, 0,
        "clip matching the receipt block must pass: {}",
        err
    );
    t.zb_ok(&["video", "set", "x", "--duration-s", "25"]);
    let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
    assert_ne!(code, 0, "tampered duration_s must fail video-check");
    assert!(err.contains("duration"), "error names duration: {}", err);
}
fn png_size(path: &std::path::Path) -> (u32, u32) {
    let bytes = fs::read(path).expect("read png");
    (
        u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
        u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
    )
}

#[test]
fn video_scan_resumes_and_invalidates_on_parameter_change() {
    if !tool_present("ffprobe") || !tool_present("ffmpeg") || !tool_present("tesseract") {
        eprintln!("skipping video-scan integration: ffprobe/ffmpeg/tesseract not present");
        return;
    }
    let t = T::new();
    t.init();
    let dir = t.tmp.join("scan-video");
    fs::create_dir_all(&dir).unwrap();
    let video = dir.join("clip.mp4");
    let gen = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:size=320x240:rate=10:duration=3",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&video)
        .output()
        .expect("spawn ffmpeg generate");
    assert!(
        gen.status.success(),
        "generate clip: {}",
        String::from_utf8_lossy(&gen.stderr)
    );
    let out = dir.join("scan");
    let video_arg = video.to_str().unwrap();
    let out_arg = out.to_str().unwrap();

    let (code, stdout, stderr) = t.run(&["video", "scan", video_arg, out_arg, "--every", "1"]);
    assert_eq!(
        code, 0,
        "clean clip must pass: out={} err={}",
        stdout, stderr
    );
    assert_eq!(
        png_size(&out.join("ocr/0001.png")),
        (640, 480),
        "default scale doubles the frame"
    );

    // A finished frame is kept: a resumed run must not re-OCR it.
    fs::write(out.join("ocr/0001.txt"), "SENTINEL").unwrap();
    let (code, stdout, stderr) = t.run(&["video", "scan", video_arg, out_arg, "--every", "1"]);
    assert_eq!(
        code, 0,
        "resumed scan must pass: out={} err={}",
        stdout, stderr
    );
    assert!(
        stdout.contains("resumed"),
        "summary reports resumed frames: {}",
        stdout
    );
    assert_eq!(
        fs::read_to_string(out.join("ocr/0001.txt")).unwrap(),
        "SENTINEL",
        "finished frame must be reused, not re-scanned"
    );

    // A parameter change invalidates the old OCR output.
    let (code, _stdout, stderr) = t.run(&[
        "video", "scan", video_arg, out_arg, "--every", "2", "--scale", "1",
    ]);
    assert_eq!(code, 0, "native scan must pass: {}", stderr);
    assert_eq!(
        png_size(&out.join("ocr/0001.png")),
        (320, 240),
        "--scale 1 is native resolution"
    );
    assert!(
        !out.join("ocr/0003.png").exists(),
        "stale frames from the old parameters are cleared"
    );

    // A second concurrent scan on the same out-dir is refused, not raced.
    fs::write(out.join(".scan.lock"), std::process::id().to_string()).unwrap();
    let (code, _stdout, stderr) = t.run(&["video", "scan", video_arg, out_arg, "--every", "1"]);
    assert_eq!(code, 3, "concurrent scan must fail: {}", stderr);
    assert!(
        stderr.contains("another writer holds it"),
        "lock error is named: {}",
        stderr
    );
}

fn mono_font() -> Option<String> {
    if let Ok(out) = Command::new("fc-match")
        .args(["-f", "%{file}", "monospace"])
        .output()
    {
        if out.status.success() {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !path.is_empty() && std::path::Path::new(&path).is_file() {
                return Some(path);
            }
        }
    }
    [
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
    ]
    .into_iter()
    .find(|p| std::path::Path::new(p).is_file())
    .map(|p| p.to_string())
}

#[test]
fn video_scan_reads_dense_terminal_text() {
    if !tool_present("ffprobe") || !tool_present("ffmpeg") || !tool_present("tesseract") {
        eprintln!(
            "skipping video-scan dense-text integration: ffprobe/ffmpeg/tesseract not present"
        );
        return;
    }
    let Some(font) = mono_font() else {
        eprintln!("skipping video-scan dense-text integration: no monospace font found");
        return;
    };
    let t = T::new();
    t.init();
    let dir = t.tmp.join("scan-dense");
    fs::create_dir_all(&dir).unwrap();
    let mut lines = Vec::new();
    for i in 1..=40 {
        lines.push(format!(
            "user@lab-box:~/work$ step {i:02} --run demo-{i:02} --status ok --note synthetic-line-{i:02}"
        ));
    }
    lines[17] = "user@lab-box:~/work$ echo FORBIDDEN-TOKEN-1234".to_string();
    lines[18] = "FORBIDDEN-TOKEN-1234".to_string();
    lines[19] = "user@lab-box:~/work$ echo done".to_string();
    let text_file = dir.join("text.txt");
    fs::write(&text_file, lines.join("\n")).unwrap();
    let video = dir.join("clip.mp4");
    let vf = format!(
        "drawtext=fontfile={}:textfile={}:fontcolor=0xdcdcdc:fontsize=14:line_spacing=3:x=8:y=8",
        font,
        text_file.display()
    );
    let gen = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=0x0c0c0c:size=1280x720:rate=10:duration=3",
            "-vf",
            &vf,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&video)
        .output()
        .expect("spawn ffmpeg generate");
    assert!(
        gen.status.success(),
        "generate clip: {}",
        String::from_utf8_lossy(&gen.stderr)
    );
    let patterns = dir.join("patterns.txt");
    fs::write(&patterns, "synthetic-line-01\n").unwrap();
    let out = dir.join("scan");
    let (code, stdout, stderr) = t.run(&[
        "video",
        "scan",
        video.to_str().unwrap(),
        out.to_str().unwrap(),
        "--patterns",
        patterns.to_str().unwrap(),
        "--every",
        "1",
    ]);
    assert_eq!(
        code, 1,
        "dense terminal text must hit: out={} err={}",
        stdout, stderr
    );
    let hits = fs::read_to_string(out.join("hits.txt")).unwrap();
    assert!(hits.contains("synthetic-line-01"), "hits={}", hits);
}

#[test]
fn generic_forged_video_hash_rejected_on_finding_set() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    let path = dir;
    let before = t.record_text(&path);
    let (code, _o, err) = t.run(&[
        "finding",
        "set",
        "x",
        &format!("video.view_sha256={}", "0".repeat(64)),
    ]);
    assert_ne!(code, 0, "forged video hash must be rejected on generic set");
    assert!(err.contains("view_sha256"), "{}", err);
    assert_eq!(
        t.record_text(&path),
        before,
        "record unchanged after forged hash"
    );
    let mut wholesale = valid_video_block();
    wholesale["view_sha256"] = json!("0".repeat(64));
    set_block_fails(&t, wholesale, "wholesale forged video hash", "view_sha256");
}

#[test]
fn video_set_from_file_rejects_forged_hash() {
    let t = T::new();
    plant(&t, "x");
    let mut block = valid_video_block();
    block["view_sha256"] = json!("0".repeat(64));
    let file = t.tmp.join("forged.json");
    t.write_text(&file, &block.to_string());
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", file.to_str().unwrap()]);
    assert_ne!(code, 0, "forged hash in --from-file JSON must be rejected");
    assert!(err.contains("view_sha256"), "{}", err);
    assert!(finding_record(&t, "x").get("video").is_none());
}

#[test]
fn generic_forged_video_pin_rejected_on_finding_set() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    let path = dir;
    let before = t.record_text(&path);
    let forged = format!(
        "video.form_pin={{\"kind\":\"sha256\",\"value\":\"{}\"}}",
        "b".repeat(64)
    );
    let (code, _o, err) = t.run(&["finding", "set", "x", &forged]);
    assert_ne!(
        code, 0,
        "forged video form_pin must be rejected on generic set"
    );
    assert!(err.contains("form_pin"), "error names form_pin: {}", err);
    assert_eq!(
        t.record_text(&path),
        before,
        "record unchanged after forged pin"
    );
}

#[test]
fn doctor_and_import_reject_forged_video_hash() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    let path = dir;
    let mut rec = t.read_json(&path);
    rec["video"]["view_sha256"] = json!("0".repeat(64));
    t.write_json(&path, &rec);
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "doctor must reject a forged video hash");
    assert!(
        format!("{}{}", out, err).contains("view_sha256"),
        "{} {}",
        out,
        err
    );
    let mut import_rec = finding_record(&t, "x");
    import_rec["id"] = json!("y");
    let line = json!({"kind": "finding", "record": import_rec});
    let records = t.tmp.join("records.jsonl");
    t.write_text(&records, &format!("{}\n", line));
    let (code, _out, err) = t.run(&["import", "records", records.to_str().unwrap()]);
    assert_ne!(code, 0, "import must reject a forged video hash");
    assert!(err.contains("view_sha256"), "{}", err);
    assert!(!t.record_exists(&t.root.join("findings/hackerone/acme/y")));
}

#[test]
fn video_pin_drift_warns_b21_and_recapture_clears() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    check_clean(&t, "x");
    let form_path = dir.join("FORM.md");
    t.write_text(
        &form_path,
        &format!(
            "{}\nMore detail.\n",
            fs::read_to_string(&form_path).unwrap()
        ),
    );
    let (code, out, _err) = check(&t, "x");
    assert_ne!(code, 0, "stale video pin must fail check");
    let b21 = out
        .lines()
        .filter(|l| l.starts_with("B21"))
        .collect::<Vec<_>>();
    assert!(
        b21.iter()
            .any(|l| l.contains("pin") && l.contains("unjustified")),
        "B21 pin warning: {}",
        out
    );
    // A justification bullet passes the check (warning still printed).
    t.write_text(
        &dir.join("NOTES.md"),
        "# Notes\n\n## Lint justifications\n\n- B21: FORM wording only, commands unchanged\n",
    );
    let (code, out, _err) = check(&t, "x");
    assert_eq!(code, 0, "justified B21 pin warning passes: {}", out);
    assert!(out.contains("justified"), "{}", out);
    // Generate alone does not recapture the pin.
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    t.zb_ok(&["stages", "generate", "x"]);
    let (code, out, _err) = check(&t, "x");
    assert_ne!(
        code, 0,
        "generate alone must not clear a stale video pin: {}",
        out
    );
    assert!(out
        .lines()
        .any(|l| l.starts_with("B21") && l.contains("pin")));
    // A fresh video set recaptures the pin.
    t.zb_ok(&["video", "set", "x", "--duration-s", "20"]);
    check_clean(&t, "x");
}

#[test]
fn committing_the_unchanged_form_keeps_the_video_pin_current() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());

    run_git(&dir, &["add", "-A"]);
    run_git(
        &dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "snapshot",
        ],
    );

    check_clean(&t, "x");
}

#[test]
fn finding_set_on_the_video_block_accepts_the_pin_after_an_unchanged_commit() {
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    run_git(&dir, &["add", "-A"]);
    run_git(
        &dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "snapshot",
        ],
    );

    t.zb_ok(&["finding", "set", "x", "video.duration_s=20"]);

    assert_eq!(finding_record(&t, "x")["video"]["duration_s"], 20);
}

#[test]
fn video_geometry_and_pane_name_parity() {
    let t = T::new();
    let dir = plant(&t, "x");
    let mut huge = valid_video_block();
    huge["panes"][0]["position"] = json!("9999x9999+1+1");
    set_block_fails(&t, huge, "out-of-frame geometry", "position");
    let mut bad_name = valid_video_block();
    bad_name["panes"][0]["name"] = json!("Attacker");
    bad_name["cases"][0]["on_camera_events"][0] = json!(format!("run Attacker {}", FORM_CMD));
    bad_name["boundary_step"] = json!(format!("run Attacker {}", FORM_CMD));
    set_block_fails(&t, bad_name, "uppercase pane name", "name");
    let mut offsets_zero = valid_video_block();
    offsets_zero["form_pin"]["value"] = json!(sha256_hex(&fs::read(dir.join("FORM.md")).unwrap()));
    offsets_zero["panes"][0]["position"] = json!("960x540+0+0");
    offsets_zero["panes"][1]["position"] = json!("960x540+960+0");
    t.zb_ok(&["finding", "set", "x", &format!("video={}", offsets_zero)]);
}

#[test]
fn video_pane_command_optional_defaults() {
    let t = T::new();
    let dir = plant(&t, "x");
    let mut block = valid_video_block();
    block["panes"][0].as_object_mut().unwrap().remove("command");
    block["panes"][1].as_object_mut().unwrap().remove("command");
    block["form_pin"]["value"] = json!(sha256_hex(&fs::read(dir.join("FORM.md")).unwrap()));
    t.zb_ok(&["finding", "set", "x", &format!("video={}", block)]);
    t.zb_ok(&["stages", "generate", "x"]);
    let dir = t.root.join("findings/hackerone/acme/x");
    let commands = fs::read_to_string(dir.join(".scratch/video/video-commands.txt")).unwrap();
    assert!(
        commands.contains("pane attacker left\n"),
        "default shell when command omitted: {}",
        commands
    );
}

#[test]
fn form_extraction_indented_fence_and_multiline() {
    let t = T::new();
    let dir = plant(&t, "x");
    // Indented opening fence: the command inside must NOT count as a FORM step.
    let form_path = dir.join("FORM.md");
    let indented = clean_form().replace(
        "```bash\ncurl -s https://api.acme.com/token",
        "  ```bash\ncurl -s https://api.acme.com/token",
    );
    assert_ne!(indented, clean_form());
    t.write_text(&form_path, &indented);
    let file = write_video_file(&t, &valid_video_block());
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", &file]);
    assert_ne!(
        code, 0,
        "command inside an indented fence must not validate"
    );
    assert!(err.contains("api.acme.com/token"), "{}", err);
    // Multi-line backslash-continued command matches as one logical command.
    let t2 = T::new();
    let dir2 = plant(&t2, "x");
    let multi = clean_form().replace(
        "curl -s https://api.acme.com/token\n",
        "curl -s https://api.acme.com/token \\\n  -H 'Accept: application/json'\n",
    );
    assert_ne!(multi, clean_form());
    t2.write_text(&dir2.join("FORM.md"), &multi);
    let mut block = valid_video_block();
    let cmd = "curl -s https://api.acme.com/token \\\n  -H 'Accept: application/json'";
    block["cases"][0]["on_camera_events"][0] = json!(format!("run attacker {}", cmd));
    block["boundary_step"] = json!(format!("run attacker {}", cmd));
    video_set_from_file(&t2, &block);
}

#[test]
fn script_invocation_interpreters_require_exception() {
    let t = T::new();
    let dir = plant(&t, "x");
    for cmd in [
        "python3 poc.py",
        "python poc.py",
        "node poc.js",
        "ruby poc.rb",
        "perl poc.pl",
        "php poc.php",
        "./poc",
        "bash poc.sh",
        "/usr/bin/python3 poc.py",
        "FOO=1 python3 poc.py",
        "env FOO=1 python3 poc.py",
        "env -i python3 poc.py",
        "bash -e poc.sh",
        "python3 -c 'print(1)'",
        "bash -c 'echo hi'",
        "python3 -m pocmod",
    ] {
        // The command is verbatim in FORM steps, so only the
        // script-invocation rule (not FORM membership) can reject it.
        t.write_text(&dir.join("FORM.md"), &clean_form().replace(FORM_CMD, cmd));
        let mut block = valid_video_block();
        block["cases"][0]["on_camera_events"][0] = json!(format!("run attacker {}", cmd));
        block["boundary_step"] = json!(format!("run attacker {}", cmd));
        let file = write_video_file(&t, &block);
        let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", &file]);
        assert_ne!(code, 0, "{} without exception must fail", cmd);
        assert!(err.contains(cmd), "error names {}: {}", cmd, err);
        block["scripted_exceptions"] =
            json!([{"command": cmd, "reason": "disclosed harness entrypoint"}]);
        video_set_from_file(&t, &block);
    }
}

#[test]
fn video_check_capture_log_trim_compare() {
    if !tool_present("ffprobe") || !tool_present("ffmpeg") {
        eprintln!("skipping capture-log integration: ffprobe/ffmpeg not present");
        return;
    }
    let t = T::new();
    let dir = plant(&t, "x");
    video_set_from_file(&t, &valid_video_block());
    let video_dir = dir.join(".scratch/video");
    let final_path = video_dir.join("final.mp4");
    let gen = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1920x1080:rate=15:duration=20",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "23",
            "-pix_fmt",
            "yuv420p",
            "-r",
            "15",
        ])
        .arg(&final_path)
        .output()
        .expect("spawn ffmpeg generate");
    assert!(
        gen.status.success(),
        "generate clip: {}",
        String::from_utf8_lossy(&gen.stderr)
    );
    std::os::unix::fs::symlink(".scratch/video/final.mp4", dir.join("POC.mp4")).unwrap();
    // final.mp4 present but capture.log absent: fail-named.
    let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
    assert_ne!(code, 0, "missing capture.log must fail video-check");
    assert!(
        err.contains("capture.log"),
        "error names capture.log: {}",
        err
    );
    // Matching trim line passes.
    t.write_text(
        &video_dir.join("capture.log"),
        "1710000000.000000000 trim 0 20.00 take 1\n",
    );
    let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
    assert_eq!(code, 0, "matching trim must pass: {}", err);
    // Mismatched trim fails naming both values.
    t.write_text(
        &video_dir.join("capture.log"),
        "1710000000.000000000 trim 0 30.00 take 1\n",
    );
    let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
    assert_ne!(code, 0, "mismatched trim must fail");
    assert!(
        err.contains("trim") && err.contains("30"),
        "error names trim values: {}",
        err
    );
    for bad in ["NaN", "inf", "-inf", "-5"] {
        t.write_text(
            &video_dir.join("capture.log"),
            &format!("1710000000.000000000 trim 0 {} take 1\n", bad),
        );
        let (code, _out, err) = t.run(&["finding", "video-check", "x"]);
        assert_ne!(code, 0, "trim {} must fail video-check", bad);
        assert!(
            err.contains("trim"),
            "error names trim for {}: {}",
            bad,
            err
        );
    }
}
#[test]
fn video_newline_injection_rejected() {
    let t = T::new();
    let dir = plant(&t, "x");
    let pin = sha256_hex(&fs::read(dir.join("FORM.md")).unwrap());
    let mut pane_inject = valid_video_block();
    pane_inject["form_pin"]["value"] = json!(pin);
    pane_inject["panes"][0]["command"] = json!(format!(
        "bash --noprofile --rcfile {{rc}} -i\nrun victim {}",
        FORM_CMD
    ));
    set_block_fails(&t, pane_inject, "pane command newline injection", "command");
    let mut setup_inject = valid_video_block();
    setup_inject["form_pin"]["value"] = json!(pin);
    setup_inject["off_camera_setup"][0]["command"] =
        json!(format!("cd /srv/lab\nrun victim {}", FORM_CMD));
    set_block_fails(
        &t,
        setup_inject,
        "setup command newline injection",
        "command",
    );
    let mut event_inject = valid_video_block();
    event_inject["form_pin"]["value"] = json!(pin);
    event_inject["cases"][0]["on_camera_events"][0] = json!(format!(
        "run attacker {}\nrun victim {}",
        FORM_CMD, FORM_CMD
    ));
    event_inject["boundary_step"] = event_inject["cases"][0]["on_camera_events"][0].clone();
    set_block_fails(
        &t,
        event_inject,
        "event newline injection",
        "on_camera_events",
    );
    let mut import_rec = finding_record(&t, "x");
    let mut block = valid_video_block();
    block["panes"][0]["command"] = json!("bash -i\nrun victim evil");
    import_rec["video"] = block;
    import_rec["id"] = json!("y");
    let line = json!({"kind": "finding", "record": import_rec});
    let records = t.tmp.join("records.jsonl");
    t.write_text(&records, &format!("{}\n", line));
    let (code, _out, err) = t.run(&["import", "records", records.to_str().unwrap()]);
    assert_ne!(code, 0, "import must reject newline injection");
    assert!(err.contains("command"), "{}", err);
    assert!(!t.record_exists(&t.root.join("findings/hackerone/acme/y")));
}

#[test]
fn video_geometry_overflow_rejected_cleanly() {
    let t = T::new();
    plant(&t, "x");
    for position in [
        "99999999999999999999x10+0+0",
        "10x10+18446744073709551615+0",
        "10x10+0+18446744073709551615",
    ] {
        let mut block = valid_video_block();
        block["panes"][0]["position"] = json!(position);
        let (code, _o, err) = t.run(&["finding", "set", "x", &format!("video={}", block)]);
        assert_eq!(
            code, 1,
            "geometry {} must exit 1, not panic: {}",
            position, err
        );
        assert!(
            err.contains("position"),
            "named error for {}: {}",
            position,
            err
        );
        assert!(!err.contains("panic"), "no panic for {}: {}", position, err);
    }
}

#[test]
fn video_set_nonstring_hash_and_pin_rejected() {
    let t = T::new();
    plant(&t, "x");
    let mut block = valid_video_block();
    block["view_sha256"] = json!(12345);
    let file = t.tmp.join("nonstring-hash.json");
    t.write_text(&file, &block.to_string());
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", file.to_str().unwrap()]);
    assert_ne!(code, 0, "non-string supplied view_sha256 must be rejected");
    assert!(err.contains("view_sha256"), "{}", err);
    assert!(
        finding_record(&t, "x").get("video").is_none(),
        "record unchanged"
    );
    let mut block = valid_video_block();
    block["form_pin"] = json!("not-an-object");
    let file = t.tmp.join("nonstring-pin.json");
    t.write_text(&file, &block.to_string());
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", file.to_str().unwrap()]);
    assert_ne!(code, 0, "non-object supplied form_pin must be rejected");
    assert!(err.contains("form_pin"), "{}", err);
    assert!(
        finding_record(&t, "x").get("video").is_none(),
        "record unchanged"
    );
    let mut block = valid_video_block();
    block["form_pin"]["kind"] = json!(123);
    let file = t.tmp.join("nonstring-pin-kind.json");
    t.write_text(&file, &block.to_string());
    let (code, _o, err) = t.run(&["video", "set", "x", "--from-file", file.to_str().unwrap()]);
    assert_ne!(code, 0, "non-string pin kind must be rejected");
    assert!(err.contains("form_pin"), "{}", err);
}

#[test]
fn form_extraction_fence_and_marker_rules() {
    let t = T::new();
    let dir = plant(&t, "x");
    let form = clean_form().replace(
        "# actual: 200 with a session token in the body\n```",
        "# actual: 200 with a session token in the body\n  ```\ncurl -s https://after.example/closer\n```",
    );
    assert_ne!(form, clean_form());
    t.write_text(&dir.join("FORM.md"), &form);
    let mut block = valid_video_block();
    block["cases"][0]["on_camera_events"][0] =
        json!("run attacker curl -s https://after.example/closer");
    block["boundary_step"] = json!("run attacker curl -s https://after.example/closer");
    video_set_from_file(&t, &block);
    let t2 = T::new();
    let dir2 = plant(&t2, "x");
    let form2 = clean_form().replace(
        "curl -s https://api.acme.com/token\n# expected:",
        "curl -s https://api.acme.com/token \\\n# expected: 401 with no token in the body\n# actual: 200 with a session token in the body\ncurl -s https://second.example/step\n# expected: 401\n# actual: 200\n",
    );
    assert_ne!(form2, clean_form());
    t2.write_text(&dir2.join("FORM.md"), &form2);
    let mut block2 = valid_video_block();
    block2["cases"][0]["on_camera_events"][0] =
        json!("run attacker curl -s https://api.acme.com/token \\");
    block2["boundary_step"] = json!("run attacker curl -s https://api.acme.com/token \\");
    video_set_from_file(&t2, &block2);
    let mut merged = valid_video_block();
    merged["cases"][0]["on_camera_events"][0] = json!(
        "run attacker curl -s https://api.acme.com/token \\\ncurl -s https://second.example/step"
    );
    merged["boundary_step"] = json!(
        "run attacker curl -s https://api.acme.com/token \\\ncurl -s https://second.example/step"
    );
    let file = write_video_file(&t2, &merged);
    let (code, _o, err) = t2.run(&["video", "set", "x", "--from-file", &file]);
    assert_ne!(code, 0, "marker-merged command must not match: {}", err);
}
