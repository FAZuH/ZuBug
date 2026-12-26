//! Program and platform page snapshots: storage, versioning, limits, paging,
//! the pre-hunt gate and the isolated `zb serve` HTTP MCP surface.

mod common;
use std::io::Read;
use std::io::Write;
use std::net::TcpListener;
use std::process::Command;
use std::process::Stdio;

use common::*;
use serde_json::json;
use serde_json::Value;

const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("array")
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect()
}

/// A program with a policy snapshot and a matching scope, absent page snapshots.
fn open_program(t: &T) {
    t.init();
    t.zb_ok(&["platform", "add", "hackerone", "--name", "HackerOne"]);
    t.program("hackerone/acme", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "offers_bounties=true",
        &format!(
            "scope={}",
            json!([{"asset": "api.acme.com", "bounty": true}])
        ),
    ]);
    let directory = t.root.join("programs/hackerone/acme");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let policy = json!({
        "fetched_at": utc_now(),
        "source": "test",
        "sha256": policy_text_sha256("# Policy"),
    });
    t.zb_ok(&["program", "set", "acme", &format!("policy={}", policy)]);
}

fn snapshot_save(
    t: &T,
    subject: &[&str],
    kind: &str,
    name: &str,
    source: &str,
    text_body: &str,
    html_body: &str,
) -> Value {
    let mut args: Vec<String> = vec!["snapshot".to_string(), "save".to_string()];
    args.extend(subject.iter().map(|s| s.to_string()));
    args.extend([
        "--kind".to_string(),
        kind.to_string(),
        "--name".to_string(),
        name.to_string(),
        "--source".to_string(),
        source.to_string(),
        "--text".to_string(),
        text_body.to_string(),
        "--html".to_string(),
        html_body.to_string(),
    ]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out, err) = t.run(&refs);
    assert_eq!(code, 0, "snapshot save {:?} failed: {}", args, err);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{} {}: {}", out, err, e))
}

fn run_with_stdin(t: &T, args: &[&str], input: &str) -> (i32, String, String) {
    let mut cmd = Command::new(zb_bin());
    cmd.arg("--root").arg(&t.root).args(args);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait zb");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn html_stub(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/page", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    url
}

fn gate(t: &T, program: &str, asset: &str) -> (i32, Value) {
    let (code, out, err) = t.run(&["gate", "check", program, "--asset", asset, "--json"]);
    let payload = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
    (code, payload)
}

#[test]
fn snapshots_version_prune_validate_and_enforce_limits() {
    let t = T::new();
    open_program(&t);

    t.zb_ok(&["config", "set", "snapshots.versions=2"]);

    let first = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\r\nline",
        "<p>Scope</p>",
    );
    assert_eq!(first["subject_kind"], json!("program"));
    assert_eq!(first["subject"], json!("hackerone/acme"));
    assert_eq!(first["version"], json!(1));
    assert_eq!(first["changed"], json!(true));
    assert_eq!(first["kept_versions"], json!(1));
    assert_eq!(first["sha256"].as_str().unwrap().len(), 64);

    // A BOM and line-ending differences are the same page.
    let same = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope?fresh",
        "\u{FEFF}Scope\nline",
        "<p>Scope</p>",
    );
    assert_eq!(same["version"], json!(1));
    assert_eq!(same["changed"], json!(false));
    assert_eq!(same["sha256"], first["sha256"]);

    let second = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\nline v2",
        "<p>Scope v2</p>",
    );
    assert_eq!(second["version"], json!(2));
    assert_eq!(second["changed"], json!(true));
    assert_eq!(second["kept_versions"], json!(2));

    let third = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\nline v3",
        "<p>Scope v3</p>",
    );
    assert_eq!(third["version"], json!(3));
    assert_eq!(third["kept_versions"], json!(2));

    let fourth = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\nline v4",
        "<p>Scope v4</p>",
    );
    assert_eq!(fourth["version"], json!(4));
    assert_eq!(fourth["kept_versions"], json!(2));

    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let entries = listed.as_array().expect("snapshot list array");
    assert_eq!(entries.len(), 1, "{}", listed);
    let entry = &entries[0];
    assert_eq!(entry["kind"], json!("scope"));
    assert_eq!(entry["name"], json!("page"));
    assert_eq!(entry["version"], json!(4));
    assert_eq!(entry["versions"], json!([3, 4]));
    assert_eq!(entry["source"], json!("https://hackerone.test/scope"));
    assert_eq!(entry["text_bytes"], json!("Scope\nline v4".len() as i64));

    let latest_text = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
    ]);
    assert_eq!(latest_text, "Scope\nline v4");
    let v3_text = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--version",
        "3",
    ]);
    assert_eq!(v3_text, "Scope\nline v3");
    let latest_html = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--form",
        "html",
    ]);
    assert_eq!(latest_html, "<p>Scope v4</p>");

    let (code, _out, err) = t.run(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--version",
        "1",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("snapshot not found"), "{}", err);
    assert!(err.contains("version 1"), "{}", err);

    // Platform snapshots take platform kinds and their own subject.
    let platform = snapshot_save(
        &t,
        &["--platform", "hackerone"],
        "disclosure",
        "code",
        "https://hackerone.test/disclosure",
        "Disclosure text",
        "<p>Disclosure text</p>",
    );
    assert_eq!(platform["subject_kind"], json!("platform"));
    assert_eq!(platform["subject"], json!("hackerone"));
    assert_eq!(platform["version"], json!(1));
    let listed_platform: Value =
        serde_json::from_str(&t.zb_ok(&["snapshot", "list", "--platform", "hackerone", "--json"]))
            .unwrap();
    assert_eq!(listed_platform[0]["kind"], json!("disclosure"));

    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--kind",
        "code_of_conduct",
        "--name",
        "wrong",
        "--source",
        "https://hackerone.test",
        "--text",
        "x",
        "--html",
        "y",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("invalid snapshot kind for program"), "{}", err);

    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--platform",
        "hackerone",
        "--kind",
        "scope",
        "--name",
        "wrong",
        "--source",
        "https://hackerone.test",
        "--text",
        "x",
        "--html",
        "y",
    ]);
    assert_eq!(code, 1);
    assert!(
        err.contains("invalid snapshot kind for platform"),
        "{}",
        err
    );

    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--platform",
        "hackerone",
        "--kind",
        "scope",
        "--name",
        "wrong",
        "--source",
        "https://hackerone.test",
        "--text",
        "x",
        "--html",
        "y",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("not both"), "{}", err);

    let url = html_stub("<h1>Policy</h1><p>Only tested assets.</p>");
    let fetched: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "fetched",
        "--url",
        &url,
    ]))
    .unwrap();
    assert_eq!(fetched["version"], json!(1));
    assert_eq!(fetched["changed"], json!(true));
    let fetched_text = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "fetched",
    ]);
    assert!(
        fetched_text.contains("Only tested assets."),
        "{}",
        fetched_text
    );
    let fetched_html = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "fetched",
        "--form",
        "html",
    ]);
    assert!(fetched_html.contains("<h1>Policy</h1>"), "{}", fetched_html);

    // The 1 MiB limit is per field, checked before anything is stored.
    let max_text = "a".repeat(MAX_SNAPSHOT_BYTES);
    let max_html = "b".repeat(MAX_SNAPSHOT_BYTES);
    let payload = json!({"text": max_text, "html": max_html}).to_string();
    let (code, out, err) = run_with_stdin(
        &t,
        &[
            "snapshot",
            "save",
            "--program",
            "hackerone/acme",
            "--kind",
            "attachments",
            "--name",
            "max",
            "--source",
            "https://hackerone.test/max",
            "--payload-stdin",
        ],
        &payload,
    );
    assert_eq!(code, 0, "{} {}", out, err);
    let outcome: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(outcome["version"], json!(1));
    let max_list: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let max_entry = max_list
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("attachments") && e["name"] == json!("max"))
        .expect("max snapshot listed");
    assert_eq!(max_entry["text_bytes"], json!(MAX_SNAPSHOT_BYTES as i64));
    assert_eq!(max_entry["html_bytes"], json!(MAX_SNAPSHOT_BYTES as i64));

    for payload in [
        json!({"text": "a".repeat(MAX_SNAPSHOT_BYTES + 1), "html": "h"}).to_string(),
        json!({"text": "t", "html": "b".repeat(MAX_SNAPSHOT_BYTES + 1)}).to_string(),
        json!({"text": "", "html": ""}).to_string(),
    ] {
        let (code, _out, err) = run_with_stdin(
            &t,
            &[
                "snapshot",
                "save",
                "--program",
                "hackerone/acme",
                "--kind",
                "attachments",
                "--name",
                "over",
                "--source",
                "https://hackerone.test/over",
                "--payload-stdin",
            ],
            &payload,
        );
        assert_eq!(code, 1, "{}", err);
        assert!(
            err.contains("exceeds the 1048576 byte limit")
                || err.contains("text and html are both empty"),
            "{}",
            err
        );
    }
    let after: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert!(
        !after
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == json!("attachments") && e["name"] == json!("over")),
        "refused snapshots must not be stored: {}",
        after
    );
}

#[test]
fn doctor_warns_legacy_only_and_gate_refuses_then_passes() {
    let t = T::new();
    open_program(&t);

    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["result"], json!("PASS"), "{}", payload);

    let (_, doctor_out, _) = t.run(&["doctor", "--json"]);
    let doctor: Value = serde_json::from_str(&doctor_out).unwrap();
    let warnings = texts(&doctor["warnings"]);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("legacy policy snapshot only; save page snapshots")),
        "{:?}",
        warnings
    );

    let url = html_stub("<h1>Policy</h1><p>Only tested assets.</p>");
    t.zb_ok(&["policy", "fetch", "hackerone/acme", "--url", &url]);
    let (_, doctor_out, _) = t.run(&["doctor", "--json"]);
    let doctor: Value = serde_json::from_str(&doctor_out).unwrap();
    let warnings = texts(&doctor["warnings"]);
    assert!(
        !warnings
            .iter()
            .any(|w| w.contains("legacy policy snapshot only")),
        "{:?}",
        warnings
    );

    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], json!("BLOCKED"), "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert!(
        reasons.contains(
            &"missing program snapshots: scope, program, rewards, excluded, safe_harbor, testing"
                .to_string()
        ),
        "{:?}",
        reasons
    );
    assert!(
        reasons.contains(&"missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded".to_string()),
        "{:?}",
        reasons
    );

    for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
        snapshot_save(
            &t,
            &["--program", "hackerone/acme"],
            kind,
            "page",
            "https://hackerone.test/page",
            &format!("{} text", kind),
            &format!("<p>{} text</p>", kind),
        );
    }
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert_eq!(
        reasons,
        ["missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded"],
        "{}",
        payload
    );

    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        snapshot_save(
            &t,
            &["--platform", "hackerone"],
            kind,
            "page",
            "https://hackerone.test/platform",
            &format!("{} rules", kind),
            &format!("<p>{} rules</p>", kind),
        );
    }
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["result"], json!("PASS"), "{}", payload);
    assert_eq!(payload["reasons"], json!([]), "{}", payload);

    // A program whose platform record is missing cannot pass.
    t.program("missingplat/other", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "other",
        "offers_bounties=true",
        &format!(
            "scope={}",
            json!([{"asset": "api.acme.com", "bounty": true}])
        ),
    ]);
    let directory = t.root.join("programs/missingplat/other");
    t.write_text(&directory.join("policy.md"), "# Other\n");
    let policy = json!({
        "fetched_at": utc_now(),
        "source": "test",
        "sha256": policy_text_sha256("# Other"),
    });
    t.zb_ok(&["program", "set", "other", &format!("policy={}", policy)]);
    snapshot_save(
        &t,
        &["--program", "missingplat/other"],
        "scope",
        "page",
        "https://missingplat.test/scope",
        "Scope",
        "<p>Scope</p>",
    );
    let (code, payload) = gate(&t, "missingplat/other", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert!(
        reasons.contains(
            &"platform rules missing for missingplat: platform record not found".to_string()
        ),
        "{:?}",
        reasons
    );
}

struct HttpMcp {
    port: u16,
    session: String,
}

impl HttpMcp {
    fn post(port: u16, session: Option<&str>, body: &Value) -> HttpResponse {
        let auth = format!("Bearer {}", SERVE_TOKEN);
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
        ];
        if let Some(session) = session {
            headers.push(("Mcp-Session-Id", session));
        }
        http_request(
            port,
            "POST",
            "/mcp?toolsets=default,programs",
            &headers,
            Some(body.to_string().as_bytes()),
        )
    }

    fn start(port: u16) -> HttpMcp {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}},
        });
        let response = Self::post(port, None, &body);
        assert_eq!(response.status, 200, "{}", response.text());
        let session = response
            .header("mcp-session-id")
            .expect("a session")
            .to_string();
        HttpMcp { port, session }
    }

    fn request(&self, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
        let response = Self::post(self.port, Some(&self.session), &body);
        assert_eq!(response.status, 200, "{}", response.text());
        response.json()
    }

    fn tools(&self) -> Vec<String> {
        self.request("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|t| t["name"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn call(&self, name: &str, arguments: Value) -> (Value, bool) {
        let response = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        let result = response["result"].clone();
        assert!(result.is_object(), "{}: {}", name, response);
        let failed = result["isError"].as_bool().unwrap_or(true);
        (result, failed)
    }

    fn ok(&self, name: &str, arguments: Value) -> String {
        let (result, failed) = self.call(name, arguments.clone());
        assert!(!failed, "{} {}: {}", name, arguments, result);
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn ok_json(&self, name: &str, arguments: Value) -> Value {
        let raw = self.ok(name, arguments.clone());
        serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("{} {}: not JSON ({}): {}", name, arguments, e, raw))
    }
}

#[test]
fn serve_saves_and_reads_snapshots_and_the_gate_flips() {
    let t = T::new();
    open_program(&t);
    let server = Serve::start(&t);
    let mcp = HttpMcp::start(server.port);

    let tools = mcp.tools();
    for expected in [
        "save_snapshot",
        "fetch_snapshot",
        "list_snapshots",
        "read_snapshot",
    ] {
        assert!(tools.contains(&expected.to_string()), "{:?}", tools);
    }

    let saved = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "scope",
            "name": "page",
            "source": "https://hackerone.test/scope",
            "text": "Scope text",
            "html": "<p>Scope text</p>",
        }),
    );
    assert_eq!(saved["version"], json!(1));
    assert_eq!(saved["changed"], json!(true));

    let long_text = "a".repeat(45_000);
    let long_html = "h".repeat(45_000);
    let saved_long = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "long",
            "source": "https://hackerone.test/announcements",
            "text": long_text,
            "html": long_html,
        }),
    );
    assert_eq!(saved_long["version"], json!(1));

    // Same content from a new source only refreshes the current version.
    let refreshed = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "long",
            "source": "https://hackerone.test/announcements?again",
            "text": long_text,
            "html": long_html,
        }),
    );
    assert_eq!(refreshed["version"], json!(1));
    assert_eq!(refreshed["changed"], json!(false));
    assert_eq!(refreshed["kept_versions"], json!(1));

    let (blocked, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", blocked);
    let gate_payload: Value =
        serde_json::from_str(blocked["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("BLOCKED"), "{}", gate_payload);
    let reasons = texts(&gate_payload["reasons"]);
    assert!(
        reasons.contains(
            &"missing program snapshots: program, rules, rewards, excluded, safe_harbor, testing"
                .to_string()
        ),
        "{:?}",
        reasons
    );
    assert!(
        reasons.contains(&"missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded".to_string()),
        "{:?}",
        reasons
    );

    for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
        mcp.ok_json(
            "save_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": kind,
                "name": "page",
                "source": "https://hackerone.test/page",
                "text": format!("{} text", kind),
                "html": format!("<p>{} text</p>", kind),
            }),
        );
    }
    let (blocked, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", blocked);
    let gate_payload: Value =
        serde_json::from_str(blocked["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("BLOCKED"), "{}", gate_payload);
    assert_eq!(
        texts(&gate_payload["reasons"]),
        ["missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded"],
        "{}",
        gate_payload
    );

    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        mcp.ok_json(
            "save_snapshot",
            json!({
                "platform": "hackerone",
                "kind": kind,
                "name": "page",
                "source": "https://hackerone.test/platform",
                "text": format!("{} rules", kind),
                "html": format!("<p>{} rules</p>", kind),
            }),
        );
    }
    let (passed, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", passed);
    let gate_payload: Value =
        serde_json::from_str(passed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("PASS"), "{}", gate_payload);
    assert_eq!(gate_payload["reasons"], json!([]), "{}", gate_payload);

    let stub = html_stub("<h1>Rules Page</h1><p>api.acme.com is in scope</p>");
    let fetched = mcp.ok_json(
        "fetch_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "rules",
            "name": "fetched",
            "url": stub,
        }),
    );
    assert_eq!(fetched["version"], json!(1));
    assert_eq!(fetched["changed"], json!(true));
    let fetched_text = mcp.ok(
        "read_snapshot",
        json!({"program": "hackerone/acme", "kind": "rules", "name": "fetched"}),
    );
    assert!(
        fetched_text.contains("api.acme.com is in scope"),
        "{}",
        fetched_text
    );
    let fetched_html = mcp.ok(
        "read_snapshot",
        json!({"program": "hackerone/acme", "kind": "rules", "name": "fetched", "form": "html"}),
    );
    assert!(
        fetched_html.contains("<h1>Rules Page</h1>"),
        "{}",
        fetched_html
    );

    let platform_fetched = mcp.ok_json(
        "fetch_snapshot",
        json!({
            "platform": "hackerone",
            "kind": "disclosure",
            "name": "fetched",
            "url": stub,
        }),
    );
    assert_eq!(platform_fetched["version"], json!(1));
    let platform_text = mcp.ok(
        "read_snapshot",
        json!({"platform": "hackerone", "kind": "disclosure", "name": "fetched"}),
    );
    assert!(
        platform_text.contains("api.acme.com is in scope"),
        "{}",
        platform_text
    );

    let first = mcp.ok_json(
        "list_snapshots",
        json!({"program": "hackerone/acme", "limit": 2, "offset": 0}),
    );
    let total = first["total"].as_u64().expect("total");
    assert!(total >= 9, "{}", first);
    assert_eq!(first["items"].as_array().unwrap().len(), 2, "{}", first);
    assert_eq!(first["next_offset"], json!(2));
    let second = mcp.ok_json(
        "list_snapshots",
        json!({"program": "hackerone/acme", "limit": 2, "offset": 2}),
    );
    assert_eq!(second["total"], json!(total));
    assert_eq!(second["items"].as_array().unwrap().len(), 2, "{}", second);

    let platform_page = mcp.ok_json(
        "list_snapshots",
        json!({"platform": "hackerone", "limit": 2, "offset": 0}),
    );
    assert!(
        platform_page["total"].as_u64() >= Some(5),
        "{}",
        platform_page
    );
    assert_eq!(
        platform_page["items"].as_array().unwrap().len(),
        2,
        "{}",
        platform_page
    );

    let mut whole = String::new();
    let mut offset = 0;
    let mut parts = 0;
    loop {
        let (reply, failed) = mcp.call(
            "read_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": "announcements",
                "name": "long",
                "offset": offset,
            }),
        );
        assert!(!failed, "{}", reply);
        let content = &reply["content"];
        whole.push_str(content[0]["text"].as_str().unwrap_or_default());
        parts += 1;
        let next = content
            .get(1)
            .and_then(|b| b["text"].as_str())
            .and_then(|note| note.split_once("pass offset="))
            .and_then(|(_, rest)| rest.split(' ').next());
        let Some(next) = next else { break };
        offset = next.parse().expect("offset");
    }
    assert!(parts > 1, "the body fits in one result");
    assert_eq!(whole, long_text);

    let mut whole_html = String::new();
    let mut offset = 0;
    loop {
        let (reply, failed) = mcp.call(
            "read_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": "announcements",
                "name": "long",
                "form": "html",
                "offset": offset,
            }),
        );
        assert!(!failed, "{}", reply);
        let content = &reply["content"];
        whole_html.push_str(content[0]["text"].as_str().unwrap_or_default());
        let next = content
            .get(1)
            .and_then(|b| b["text"].as_str())
            .and_then(|note| note.split_once("pass offset="))
            .and_then(|(_, rest)| rest.split(' ').next());
        let Some(next) = next else { break };
        offset = next.parse().expect("offset");
    }
    assert_eq!(whole_html, long_html);

    assert_eq!(server.shutdown(), 0);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed[0]["kind"], json!("scope"), "{}", listed);
    assert_eq!(listed[0]["versions"], json!([1, 2]), "{}", listed);
}
