mod common;
use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use common::*;
use serde_json::json;
use serde_json::Value;

const REF: &str = "hackerone/acme/x";

fn plant(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        REF,
        "--title",
        "Cache poisoning on the edge",
    ]);
    t.root.join("findings/hackerone/acme/x")
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn write_bytes(path: &Path, content: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn list_json(t: &T, reference: &str, extra: &[&str]) -> Vec<Value> {
    let mut args = vec!["finding", "artifact", "list", reference, "--json"];
    args.extend_from_slice(extra);
    serde_json::from_str(&t.zb_ok(&args)).expect("artifact list JSON array")
}

fn expect_reject(t: &T, args: &[&str], needle: &str) {
    let (code, out, err) = t.run(args);
    assert_ne!(code, 0, "zb {:?} must fail: {}{}", args, out, err);
    assert!(
        err.contains(needle),
        "zb {:?} error must mention {:?}: {}",
        args,
        needle,
        err
    );
}

#[test]
fn artifact_list_orders_kinds_rounds_and_filters() {
    let t = T::new();
    let dir = plant(&t);
    write_file(&dir.join("FORM.md"), "# Form\n");
    write_file(&dir.join("NOTES.md"), "notes\n");
    let review1 = "Verdict: REWORK\nround one\n";
    let review2 = "Verdict: PASS\nround two\n";
    let review10 = "Verdict: PASS\nround ten\n";
    write_file(&dir.join(".scratch/video/review/01/REVIEW.md"), review1);
    write_file(&dir.join(".scratch/video/review/02/REVIEW.md"), review2);
    write_file(&dir.join(".scratch/video/review/10/REVIEW.md"), review10);
    fs::create_dir_all(dir.join(".scratch/video/review/04")).unwrap();
    write_file(
        &dir.join(".scratch/video/review/draft/REVIEW.md"),
        "ignored\n",
    );
    write_file(&dir.join(".scratch/video/review/3"), "not a directory\n");
    let critique1 = "VERDICT: READY\n";
    let critique2 = "VERDICT: REWORK\n";
    write_file(&dir.join(".scratch/critic/01/CRITIQUE.md"), critique1);
    write_file(&dir.join(".scratch/critic/2/CRITIQUE.md"), critique2);

    let expected = vec![
        json!({"kind": "form", "round": null, "path": "FORM.md", "bytes": 7}),
        json!({"kind": "notes", "round": null, "path": "NOTES.md", "bytes": 6}),
        json!({"kind": "video-review", "round": 1, "path": ".scratch/video/review/01/REVIEW.md", "bytes": review1.len()}),
        json!({"kind": "video-review", "round": 2, "path": ".scratch/video/review/02/REVIEW.md", "bytes": review2.len()}),
        json!({"kind": "video-review", "round": 10, "path": ".scratch/video/review/10/REVIEW.md", "bytes": review10.len()}),
        json!({"kind": "critic", "round": 1, "path": ".scratch/critic/01/CRITIQUE.md", "bytes": critique1.len()}),
        json!({"kind": "critic", "round": 2, "path": ".scratch/critic/2/CRITIQUE.md", "bytes": critique2.len()}),
    ];
    let listed = list_json(&t, "x", &[]);
    assert_eq!(listed, expected, "default list is all kinds in order");
    assert_eq!(list_json(&t, "x", &["--kind", "all"]), expected);
    assert_eq!(list_json(&t, REF, &[]), expected, "full ref resolves");
    assert_eq!(
        list_json(&t, "x", &["--kind", "form"]),
        vec![expected[0].clone()]
    );
    assert_eq!(
        list_json(&t, "x", &["--kind", "notes"]),
        vec![expected[1].clone()]
    );
    assert_eq!(
        list_json(&t, "x", &["--kind", "video-review"]),
        expected[2..5].to_vec()
    );
    assert_eq!(
        list_json(&t, "x", &["--kind", "critic"]),
        expected[5..].to_vec()
    );

    let human = t.zb_ok(&["finding", "artifact", "list", "x"]);
    assert_eq!(human.lines().count(), 7, "human output: {}", human);
    assert!(
        human.starts_with("form\t-\tFORM.md\t7\n"),
        "human form row: {}",
        human
    );
    assert!(
        human.contains("video-review\t2\t.scratch/video/review/02/REVIEW.md\t"),
        "human review row: {}",
        human
    );

    expect_reject(
        &t,
        &["finding", "artifact", "list", "x", "--kind", "bogus"],
        "invalid artifact kind",
    );
}

#[test]
fn artifact_list_omits_missing_and_non_regular_files() {
    let t = T::new();
    let dir = plant(&t);
    let initial = list_json(&t, "x", &[]);
    assert_eq!(
        initial.len(),
        1,
        "new finding has NOTES.md only: {}",
        json!(initial)
    );
    assert_eq!(initial[0]["kind"], json!("notes"), "{}", json!(initial));

    fs::remove_file(dir.join("NOTES.md")).unwrap();
    let outside = t.tmp.join("outside-review.md");
    write_file(&outside, "Verdict: PASS\n");
    write_file(&dir.join(".scratch/video/review/01"), "not a directory\n");
    fs::create_dir_all(dir.join(".scratch/video/review/02")).unwrap();
    symlink(&outside, dir.join(".scratch/video/review/02/REVIEW.md")).unwrap();
    fs::create_dir_all(dir.join(".scratch/critic/01/CRITIQUE.md")).unwrap();

    let listed = list_json(&t, "x", &[]);
    assert!(
        listed.is_empty(),
        "missing, symlinked and non-regular artifacts are omitted: {}",
        json!(listed)
    );
}

#[test]
fn artifact_list_rejects_symlinked_round_dir() {
    let t = T::new();
    let dir = plant(&t);
    let outside = t.tmp.join("outside-round");
    write_file(&outside.join("REVIEW.md"), "Verdict: PASS\n");
    fs::create_dir_all(dir.join(".scratch/video/review")).unwrap();
    symlink(&outside, dir.join(".scratch/video/review/02")).unwrap();
    let (code, _out, err) = t.run(&["finding", "artifact", "list", "x", "--json"]);
    assert_ne!(code, 0, "symlinked round dir must fail");
    assert!(
        err.contains("symlink") && err.contains("'02'"),
        "error must name symlink and 02: {}",
        err
    );
}

#[test]
fn artifact_list_rejects_symlink_directory_escape() {
    let t = T::new();
    let dir = plant(&t);
    let outside = t.tmp.join("outside-tree");
    write_file(
        &outside.join("video/review/01/REVIEW.md"),
        "Verdict: PASS\n",
    );
    fs::remove_dir_all(dir.join(".scratch")).unwrap();
    symlink(&outside, dir.join(".scratch")).unwrap();
    expect_reject(
        &t,
        &["finding", "artifact", "list", "x", "--json"],
        "resolves outside the finding directory",
    );
}

#[test]
fn artifact_show_prints_verbatim() {
    let t = T::new();
    let dir = plant(&t);
    let notes = "# Notes\n\n  keep trailing spaces  \nno final newline";
    write_file(&dir.join("NOTES.md"), notes);
    let review = "Verdict: PASS\n\nquoted line\r\n";
    write_file(&dir.join(".scratch/video/review/02/REVIEW.md"), review);
    let critique = "VERDICT: READY\n";
    write_file(&dir.join(".scratch/critic/01/CRITIQUE.md"), critique);
    let draft = "draft body\n";
    write_file(&dir.join(".scratch/DRAFT.md"), draft);
    let nested = "nested notes\n";
    write_file(&dir.join(".scratch/stages/10_HUNTER_REPORT.md"), nested);

    for (path, expected) in [
        ("NOTES.md", notes),
        (".scratch/video/review/02/REVIEW.md", review),
        (".scratch/critic/01/CRITIQUE.md", critique),
        (".scratch/DRAFT.md", draft),
        (".scratch/stages/10_HUNTER_REPORT.md", nested),
    ] {
        let (code, out, err) = t.run(&["finding", "artifact", "show", "x", path]);
        assert_eq!(code, 0, "show {} failed: {}", path, err);
        assert_eq!(out, expected, "show {} must be verbatim", path);
    }
    let (code, out, err) = t.run(&["finding", "artifact", "show", REF, "NOTES.md"]);
    assert_eq!(code, 0, "show full ref failed: {}", err);
    assert_eq!(out, notes);

    let empty = "";
    write_file(&dir.join(".scratch/empty.md"), empty);
    let (code, out, err) = t.run(&["finding", "artifact", "show", "x", ".scratch/empty.md"]);
    assert_eq!(code, 0, "empty file failed: {}", err);
    assert_eq!(out, empty);
}

#[test]
fn artifact_show_missing_and_unreadable_errors() {
    let t = T::new();
    let dir = plant(&t);
    expect_reject(
        &t,
        &["finding", "artifact", "show", "x", ".scratch/missing.md"],
        "not found",
    );
    let unreadable = dir.join(".scratch/unreadable.md");
    write_file(&unreadable, "secret\n");
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    let (code, out, err) = t.run(&["finding", "artifact", "show", "x", ".scratch/unreadable.md"]);
    assert_ne!(code, 0, "unreadable file must fail: {}", out);
    assert!(
        err.contains("cannot read finding artifact"),
        "unreadable error: {}",
        err
    );
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn artifact_show_rejects_invalid_paths_and_allowlist() {
    let t = T::new();
    let dir = plant(&t);
    write_file(&dir.join("POC.mp4"), "not really video");
    write_file(&dir.join(".gitignore"), "/FORM.md\n");
    write_file(&dir.join("arbitrary.md"), "arbitrary\n");
    write_file(&dir.join("attachments/note.md"), "attachment\n");
    write_file(&dir.join(".git/config.md"), "git config\n");
    write_file(&dir.join(".scratch/.git/config.md"), "nested git config\n");
    write_file(&dir.join(".scratch/allowed.txt"), "text\n");

    let cases: &[(&str, &str)] = &[
        ("/etc/passwd", "absolute"),
        ("", "must not be empty"),
        ("../NOTES.md", "'.' and '..'"),
        (".scratch/../NOTES.md", "'.' and '..'"),
        (".scratch/./note.md", "'.' and '..'"),
        (".scratch//note.md", "empty path segments"),
        (".scratch/note.md/", "empty path segments"),
        (".scratch\\note.md", "backslash"),
        (".scratch/a/../b.md", "'.' and '..'"),
        ("FORM.md/../NOTES.md", "'.' and '..'"),
        (".git/config", "not allowed"),
        (".gitignore", "not allowed"),
        ("POC.mp4", "not allowed"),
        ("arbitrary.md", "not allowed"),
        ("attachments/note.md", "not allowed"),
        ("finding.json", "not allowed"),
        (".scratch/allowed.txt", "not allowed"),
        ("Form.md", "not allowed"),
        (".git/config.md", "not allowed"),
        (".scratch/.git/config.md", "not allowed"),
    ];
    for (path, needle) in cases {
        expect_reject(&t, &["finding", "artifact", "show", "x", path], needle);
    }
}

#[test]
fn artifact_show_rejects_symlinks_and_escapes() {
    let t = T::new();
    let dir = plant(&t);
    write_file(&dir.join("NOTES.md"), "real notes\n");

    symlink("NOTES.md", dir.join(".scratch/internal-link.md")).unwrap();
    expect_reject(
        &t,
        &[
            "finding",
            "artifact",
            "show",
            "x",
            ".scratch/internal-link.md",
        ],
        "symlink",
    );

    let outside_file = t.tmp.join("secret.md");
    write_file(&outside_file, "outside secret\n");
    symlink(&outside_file, dir.join(".scratch/external-link.md")).unwrap();
    let (code, out, err) = t.run(&[
        "finding",
        "artifact",
        "show",
        "x",
        ".scratch/external-link.md",
    ]);
    assert_ne!(code, 0, "external symlink must fail: {}", out);
    assert!(err.contains("symlink"), "{}", err);
    assert!(!out.contains("secret"), "never leak: {}", out);

    let outside_dir = t.tmp.join("outside-container");
    write_file(&outside_dir.join("escaped.md"), "escaped secret\n");
    symlink(&outside_dir, dir.join(".scratch/escape")).unwrap();
    let (code, out, err) = t.run(&[
        "finding",
        "artifact",
        "show",
        "x",
        ".scratch/escape/escaped.md",
    ]);
    assert_ne!(code, 0, "intermediate symlink escape must fail: {}", out);
    assert!(
        err.contains("resolves outside the finding directory"),
        "{}",
        err
    );
    assert!(!out.contains("escaped secret"), "never leak: {}", out);

    fs::create_dir_all(dir.join(".scratch/dir.md")).unwrap();
    expect_reject(
        &t,
        &["finding", "artifact", "show", "x", ".scratch/dir.md"],
        "not a regular file",
    );

    let t2 = T::new();
    let dir2 = plant(&t2);
    let outside2 = t2.tmp.join("outside-scratch");
    write_file(&outside2.join("note.md"), "outside scratch\n");
    fs::remove_dir_all(dir2.join(".scratch")).unwrap();
    symlink(&outside2, dir2.join(".scratch")).unwrap();
    let (code, out, err) = t2.run(&["finding", "artifact", "show", "x", ".scratch/note.md"]);
    assert_ne!(code, 0, "escaped .scratch must fail: {}", out);
    assert!(
        err.contains("resolves outside the finding directory"),
        "{}",
        err
    );
    assert!(!out.contains("outside scratch"), "never leak: {}", out);
}

#[test]
fn artifact_show_size_cap_and_utf8() {
    let t = T::new();
    let dir = plant(&t);
    let cap = 2 * 1024 * 1024usize;
    let big = "a".repeat(cap + 1);
    write_file(&dir.join(".scratch/big.md"), &big);
    let (code, out, err) = t.run(&["finding", "artifact", "show", "x", ".scratch/big.md"]);
    assert_ne!(code, 0, "over-cap file must fail: {} bytes out", out.len());
    assert!(err.contains("2 MiB"), "cap error must name 2 MiB: {}", err);
    assert!(
        err.contains("2097152"),
        "cap error must name the byte limit: {}",
        err
    );

    let edge = "b".repeat(cap);
    write_file(&dir.join(".scratch/edge.md"), &edge);
    let (code, out, err) = t.run(&["finding", "artifact", "show", "x", ".scratch/edge.md"]);
    assert_eq!(code, 0, "exactly 2 MiB is allowed: {}", err);
    assert_eq!(out.len(), cap);

    write_bytes(&dir.join(".scratch/bad.md"), &[0xff, 0xfe, 0x00, 0x80]);
    let (code, out, err) = t.run(&["finding", "artifact", "show", "x", ".scratch/bad.md"]);
    assert_ne!(code, 0, "invalid UTF-8 must fail: {}", out);
    assert!(
        err.contains("not valid UTF-8"),
        "UTF-8 error must be clear: {}",
        err
    );
}

#[test]
fn artifact_ref_resolution_matches_finding_show() {
    let t = T::new();
    let dir = plant(&t);
    write_file(&dir.join("NOTES.md"), "notes\n");
    t.program("hackerone/beta", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/beta/x",
        "--title",
        "Another finding with the same slug",
    ]);
    expect_reject(
        &t,
        &["finding", "artifact", "list", "x", "--json"],
        "ambiguous finding ref",
    );
    expect_reject(
        &t,
        &["finding", "artifact", "show", "x", "NOTES.md"],
        "ambiguous finding ref",
    );
    expect_reject(
        &t,
        &["finding", "artifact", "list", "missing", "--json"],
        "finding not found",
    );
    assert_eq!(list_json(&t, REF, &[]).len(), 1, "full ref is unambiguous");
}

#[test]
fn artifact_help_lists_nested_subcommands() {
    let t = T::new();
    let (code, out, _err) = t.run(&["finding", "-h"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("subcommands: new, show, artifact,"),
        "help: {}",
        out
    );
    assert!(!out.contains("artifact, artifact"), "help dedup: {}", out);
    let (code, out, _err) = t.run(&["finding", "artifact", "-h"]);
    assert_eq!(code, 0);
    assert!(out.contains("list") && out.contains("show"), "{}", out);
    let (code, out, _err) = t.run(&["finding", "artifact", "list", "-h"]);
    assert_eq!(code, 0);
    assert!(out.contains("--kind"), "{}", out);
    let (code, out, _err) = t.run(&["finding", "artifact", "show", "-h"]);
    assert_eq!(code, 0);
    assert!(out.contains("verbatim"), "{}", out);
}

fn req_line(id: Value, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

fn run_mcp(t: &T, lines: &[String]) -> (i32, Vec<Value>, String) {
    let mut cmd = Command::new(zb_bin());
    cmd.args(["--root", &t.root.display().to_string(), "mcp"]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp");
    let has_initialize = lines.iter().any(|l| {
        serde_json::from_str::<Value>(l)
            .ok()
            .and_then(|v| v.get("method").cloned())
            == Some(json!("initialize"))
    });
    let init_line = if has_initialize {
        None
    } else {
        Some(req_line(
            json!("init-prepend"),
            "initialize",
            json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}),
        ))
    };
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        if let Some(line) = &init_line {
            writeln!(stdin, "{}", line).expect("write initialize line");
        }
        for line in lines {
            writeln!(stdin, "{}", line).expect("write mcp line");
        }
    }
    let out = child.wait_with_output().expect("wait zb mcp");
    let code = out.status.code().unwrap_or(1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let mut responses = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parsed: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("stdout line is not JSON-RPC: {} ({})", line, e));
        responses.push(parsed);
    }
    if init_line.is_some() {
        if let Some(pos) = responses
            .iter()
            .position(|r| r["id"] == json!("init-prepend"))
        {
            responses.remove(pos);
        }
    }
    (code, responses, stderr)
}

#[test]
fn mcp_finding_artifact_tools_roundtrip_and_annotations() {
    let t = T::new();
    let dir = plant(&t);
    let notes = "# Notes\n\nquote verbatim\n";
    write_file(&dir.join("NOTES.md"), notes);
    let review = "Verdict: PASS\n";
    write_file(&dir.join(".scratch/video/review/02/REVIEW.md"), review);

    let lines = vec![
        req_line(json!("list"), "tools/list", json!({})),
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "finding_artifact_list", "arguments": {"ref": "x", "kind": "video-review"}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "finding_artifact_list", "arguments": {"ref": "x"}}),
        ),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "finding_artifact_show", "arguments": {"ref": "x", "path": "NOTES.md"}}),
        ),
        req_line(
            json!(4),
            "tools/call",
            json!({"name": "finding_artifact_show", "arguments": {"ref": "x", "path": "../NOTES.md"}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(responses.len(), 5, "{:?}", responses);

    let tools = responses[0]["result"]["tools"]
        .as_array()
        .expect("tools array");
    for name in ["finding_artifact_list", "finding_artifact_show"] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == json!(name))
            .unwrap_or_else(|| panic!("{} missing from tools/list", name));
        assert_eq!(tool["annotations"]["readOnlyHint"], json!(true), "{}", name);
        assert_eq!(
            tool["annotations"]["destructiveHint"],
            json!(false),
            "{}",
            name
        );
        assert_eq!(
            tool["annotations"]["openWorldHint"],
            json!(false),
            "{}",
            name
        );
        let desc = tool["description"].as_str().expect("description");
        assert!(
            desc.contains("allowlist")
                || desc.contains("allow")
                || desc.contains("read-only")
                || desc.contains("scoped"),
            "{} description: {}",
            name,
            desc
        );
    }
    let show = tools
        .iter()
        .find(|tool| tool["name"] == json!("finding_artifact_show"))
        .unwrap();
    assert!(
        show["description"].as_str().unwrap().contains("2 MiB"),
        "{}",
        show
    );

    let listed = &responses[1]["result"];
    assert_eq!(listed["isError"], json!(false), "{:?}", listed);
    let text = listed["content"][0]["text"].as_str().expect("list text");
    let entries: Vec<Value> = serde_json::from_str(text).expect("MCP list is JSON");
    assert_eq!(
        entries,
        vec![json!({
            "kind": "video-review",
            "round": 2,
            "path": ".scratch/video/review/02/REVIEW.md",
            "bytes": review.len()
        })]
    );

    let all = &responses[2]["result"];
    assert_eq!(all["isError"], json!(false), "{:?}", all);
    let all_text = all["content"][0]["text"].as_str().expect("all list text");
    let all_entries: Vec<Value> = serde_json::from_str(all_text).expect("MCP all list is JSON");
    let kinds: Vec<&str> = all_entries
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, vec!["notes", "video-review"]);

    let shown = &responses[3]["result"];
    assert_eq!(shown["isError"], json!(false), "{:?}", shown);
    assert_eq!(
        shown["content"][0]["text"].as_str().expect("show text"),
        notes,
        "MCP show is verbatim"
    );

    let rejected = &responses[4]["result"];
    assert_eq!(rejected["isError"], json!(true), "{:?}", rejected);
    let err_text = rejected["content"][0]["text"].as_str().expect("error text");
    assert!(
        err_text.contains("'.' and '..'") || err_text.contains("not allowed"),
        "traversal error must be clear: {}",
        err_text
    );
}
