mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn fixture_cache(t: &T) -> PathBuf {
    let cache = t.home.join("cache");
    let clone = cache.join("wiki").join("all-about-bug-bounty");
    t.write_text(
        &clone.join("Insecure Direct Object References.md"),
        "# Insecure Direct Object References\n\nfixture needle-idor body\n",
    );
    t.write_text(&clone.join("README.md"), "# Fixture wiki\n");
    t.write_text(
        &clone.join("Misc/JWT Vulnerabilities.md"),
        "# JWT fixture\nsigned tokens\n",
    );
    run_git(&clone, &["init", "-q"]);
    cache
}

fn cache_env(cache: &PathBuf) -> Vec<(&str, String)> {
    vec![("ZUBUG_CACHE", cache.display().to_string())]
}

fn run_wiki(t: &T, cache: &PathBuf, args: &[&str]) -> (i32, String, String) {
    let env: Vec<(&str, &str)> = vec![("ZUBUG_CACHE", cache.to_str().unwrap())];
    t.run_env(args, &env)
}

#[test]
fn wiki_status_absent_clone_exits_zero_present_false() {
    let t = T::new();
    let cache = t.home.join("empty-cache");
    std::fs::create_dir_all(&cache).unwrap();
    let (code, out, err) = run_wiki(&t, &cache, &["wiki", "status"]);
    assert_eq!(code, 0, "stderr: {}", err);
    let value: Value = serde_json::from_str(&out).expect("status JSON");
    assert_eq!(value["present"], json!(false));
    assert!(value["path"]
        .as_str()
        .unwrap()
        .contains("all-about-bug-bounty"));
}

#[test]
fn wiki_list_absent_clone_empty_array_exit_zero_with_hint() {
    let t = T::new();
    let cache = t.home.join("empty-cache");
    std::fs::create_dir_all(&cache).unwrap();
    let (code, out, err) = run_wiki(&t, &cache, &["wiki", "list"]);
    assert_eq!(code, 0, "stderr: {}", err);
    let value: Value = serde_json::from_str(&out).expect("list JSON");
    assert_eq!(value, json!([]));
    assert!(err.contains("zb wiki init"), "hint on stderr: {}", err);
}

#[test]
fn wiki_list_and_show_by_slug_and_relpath() {
    let t = T::new();
    let cache = fixture_cache(&t);
    let (code, out, err) = run_wiki(&t, &cache, &["wiki", "list"]);
    assert_eq!(code, 0, "stderr: {}", err);
    let list: Value = serde_json::from_str(&out).expect("list JSON");
    let arr = list.as_array().expect("list array");
    assert_eq!(arr.len(), 3, "{}", list);
    let idor = arr
        .iter()
        .find(|e| e["slug"] == json!("insecure-direct-object-references"))
        .expect("idor slug");
    assert_eq!(idor["path"], json!("Insecure Direct Object References.md"));
    assert_eq!(idor["category"], json!("class"));
    let jwt = arr
        .iter()
        .find(|e| e["slug"] == json!("jwt-vulnerabilities"))
        .expect("jwt slug");
    assert_eq!(jwt["category"], json!("Misc"));

    let (code, out, err) = run_wiki(
        &t,
        &cache,
        &["wiki", "show", "insecure-direct-object-references"],
    );
    assert_eq!(code, 0, "stderr: {}", err);
    assert!(
        out.starts_with("# Insecure Direct Object References"),
        "{}",
        out
    );

    let (code, out, err) = run_wiki(&t, &cache, &["wiki", "show", "Misc/JWT Vulnerabilities.md"]);
    assert_eq!(code, 0, "stderr: {}", err);
    assert!(out.contains("signed tokens"), "{}", out);
}

#[test]
fn wiki_show_missing_traversal_and_absent_clone_are_distinct_errors() {
    let t = T::new();
    let cache = fixture_cache(&t);
    let (code, _out, err) = run_wiki(&t, &cache, &["wiki", "show", "no-such-class"]);
    assert_eq!(code, 1);
    assert!(err.contains("not found"), "{}", err);

    let (code, _out, err) = run_wiki(&t, &cache, &["wiki", "show", "../outside.md"]);
    assert_eq!(code, 1);
    assert!(err.contains(".."), "{}", err);

    let (code, _out, err) = run_wiki(&t, &cache, &["wiki", "show", "/etc/passwd"]);
    assert_eq!(code, 1, "absolute path must be refused");

    let empty = t.home.join("empty-cache");
    std::fs::create_dir_all(&empty).unwrap();
    let (code, _out, err) = run_wiki(&t, &empty, &["wiki", "show", "readme"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("not present") && err.contains("wiki init"),
        "{}",
        err
    );
}

#[test]
fn wiki_search_hits_and_absent_clone_error() {
    let t = T::new();
    let cache = fixture_cache(&t);
    let (code, out, err) = run_wiki(&t, &cache, &["wiki", "search", "NEEDLE-IDOR"]);
    assert_eq!(code, 0, "stderr: {}", err);
    assert!(
        out.contains("Insecure Direct Object References.md:3:"),
        "{}",
        out
    );
    assert!(out.contains("fixture needle-idor body"), "{}", out);

    let empty = t.home.join("empty-cache");
    std::fs::create_dir_all(&empty).unwrap();
    let (code, _out, err) = run_wiki(&t, &empty, &["wiki", "search", "x"]);
    assert_eq!(code, 1);
    assert!(err.contains("not present"), "{}", err);
}

#[test]
fn wiki_pull_absent_refused_and_init_existing_is_idempotent() {
    let t = T::new();
    let cache = fixture_cache(&t);
    let clone = cache.join("wiki").join("all-about-bug-bounty");
    let (code, out, err) = run_wiki(&t, &cache, &["wiki", "init"]);
    assert_eq!(code, 0, "stderr: {}", err);
    let value: Value = serde_json::from_str(&out).expect("init JSON");
    assert_eq!(value["present"], json!(true));
    assert_eq!(value["files"], json!(3));
    assert!(clone.join("README.md").is_file());

    let empty = t.home.join("empty-cache");
    std::fs::create_dir_all(&empty).unwrap();
    let (code, _out, err) = run_wiki(&t, &empty, &["wiki", "pull"]);
    assert_eq!(code, 1);
    assert!(err.contains("wiki init"), "{}", err);
}

#[test]
fn wiki_notes_crud_roundtrip_via_cli() {
    let t = T::new();
    t.init();
    let out = t.zb_ok(&[
        "wiki",
        "note",
        "add",
        "idor",
        "--text",
        "first own-words observation",
    ]);
    let added: Value = serde_json::from_str(&out).expect("add JSON");
    assert_eq!(added["slug"], json!("idor"));
    let note_file = t.root.join("wiki-notes").join("idor.md");
    assert!(note_file.is_file(), "note file at {}", note_file.display());

    let listed: Value =
        serde_json::from_str(&t.zb_ok(&["wiki", "note", "list"])).expect("list JSON");
    assert_eq!(listed[0]["slug"], json!("idor"));

    let shown = t.zb_ok(&["wiki", "note", "show", "idor"]);
    assert!(shown.contains("- "), "timestamped bullet: {}", shown);
    assert!(shown.contains("first own-words observation"), "{}", shown);

    let removed: Value =
        serde_json::from_str(&t.zb_ok(&["wiki", "note", "remove", "idor"])).expect("remove JSON");
    assert_eq!(removed["removed"], json!(true));
    assert!(!note_file.exists());

    let (code, _out, _err) = t.run(&["wiki", "note", "show", "idor"]);
    assert_eq!(code, 1, "show after remove must fail");
    let (code, _out, _err) = t.run(&["wiki", "note", "remove", "idor"]);
    assert_eq!(code, 1, "second remove must fail");
    let listed: Value =
        serde_json::from_str(&t.zb_ok(&["wiki", "note", "list"])).expect("list JSON");
    assert_eq!(listed, json!([]));
}

fn req_line(id: Value, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

#[test]
fn wiki_mcp_twins_status_and_note_roundtrip() {
    let t = T::new();
    t.init();
    let cache = fixture_cache(&t);
    let mut child = Command::new(zb_bin())
        .args(["mcp"])
        .env("HOME", &t.home)
        .env("ZUBUG_DATA", &t.root)
        .env("ZUBUG_CACHE", &cache)
        .env("USER", "tester")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp");
    let lines = vec![
        req_line(json!(1), "initialize", json!({"capabilities": {"zb_api": {"protocol": 1, "api": "0.3.0", "min_protocol": 1, "max_protocol": 1}}})),
        req_line(json!(2), "tools/list", json!({})),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "wiki_status", "arguments": {}}),
        ),
        req_line(
            json!(4),
            "tools/call",
            json!({"name": "wiki_note_add", "arguments": {"slug": "idor", "text": "mcp note roundtrip"}}),
        ),
        req_line(
            json!(5),
            "tools/call",
            json!({"name": "wiki_note_show", "arguments": {"slug": "idor"}}),
        ),
        req_line(
            json!(6),
            "tools/call",
            json!({"name": "wiki_search", "arguments": {"query": "needle-idor"}}),
        ),
    ];
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        for line in &lines {
            writeln!(stdin, "{}", line).expect("write mcp line");
        }
    }
    let out = child.wait_with_output().expect("wait zb mcp");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let responses: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("response JSON"))
        .collect();
    assert_eq!(responses.len(), 6, "{}", stdout);
    let tools = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 90, "full parity tool count");
    for name in [
        "wiki_status",
        "wiki_init",
        "wiki_pull",
        "wiki_list",
        "wiki_show",
        "wiki_search",
        "wiki_note_add",
        "wiki_note_list",
        "wiki_note_show",
        "wiki_note_remove",
    ] {
        assert!(
            tools.iter().any(|tool| tool["name"] == json!(name)),
            "missing tool {}",
            name
        );
    }
    let status = &responses[2]["result"];
    assert_eq!(status["isError"], json!(false));
    let status_text = status["content"][0]["text"].as_str().expect("status text");
    assert!(status_text.contains("\"present\": true"), "{}", status_text);
    let add = &responses[3]["result"];
    assert_eq!(add["isError"], json!(false), "{}", add);
    let shown = &responses[4]["result"];
    assert_eq!(shown["isError"], json!(false));
    let shown_text = shown["content"][0]["text"].as_str().expect("note text");
    assert!(shown_text.contains("mcp note roundtrip"), "{}", shown_text);
    let search = &responses[5]["result"];
    assert_eq!(search["isError"], json!(false));
    let search_text = search["content"][0]["text"].as_str().expect("search text");
    assert!(
        search_text.contains("Insecure Direct Object References.md:3:"),
        "{}",
        search_text
    );
}
