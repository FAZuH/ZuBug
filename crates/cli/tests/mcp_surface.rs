//! The whole MCP surface against the real binary. `tools/list` is pulled at run
//! time, so a tool, mode or toolset that nothing here exercises fails the test.

mod common;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::ChildStdin;
use std::process::ChildStdout;
use std::process::Command;
use std::process::Stdio;

use common::*;
use serde_json::json;
use serde_json::Value;

const SETS: [&str; 7] = [
    "default", "stages", "wiki", "ops", "admin", "programs", "presence",
];
/// What `zb mcp connect` registers, so what an agent can be allowed to call.
const REGISTERED: &str = "default,stages,wiki,ops,programs";

/// One `zb mcp` child, spoken to a request at a time.
struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn start(t: &T, args: &[&str], env: &[(&str, &str)]) -> Mcp {
        let mut cmd = Command::new(zb_bin());
        cmd.args(["--root", &t.root.display().to_string(), "mcp"]);
        cmd.args(args);
        isolate_zb_env(&mut cmd, &t.home);
        cmd.env_remove("ZB_MCP_TOOLSETS")
            .env_remove("ZB_MCP_READ_ONLY")
            .env("no_proxy", "127.0.0.1")
            .env("NO_PROXY", "127.0.0.1");
        for (key, value) in env {
            cmd.env(key, value);
        }
        let mut child = cmd
            .current_dir(&t.tmp)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn zb mcp");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().expect("mcp stdout"));
        let mut mcp = Mcp {
            child,
            stdin,
            stdout,
            next_id: 0,
        };
        let init = mcp.request(
            "initialize",
            json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}),
        );
        assert!(init["result"].is_object(), "initialize: {}", init);
        mcp
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
        writeln!(self.stdin.as_mut().expect("stdin"), "{}", line).expect("write request");
        let mut reply = String::new();
        self.stdout.read_line(&mut reply).expect("read reply");
        serde_json::from_str(&reply).unwrap_or_else(|e| panic!("bad reply to {}: {}", line, e))
    }

    fn tools(&mut self) -> BTreeMap<String, Value> {
        let reply = self.request("tools/list", json!({}));
        reply["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .map(|t| (t["name"].as_str().unwrap().to_string(), t.clone()))
            .collect()
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": arguments}))
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

/// Store file contents, without SQLite's transient side files.
fn contents(t: &T) -> BTreeMap<String, String> {
    tree_snapshot(&t.root)
        .into_iter()
        .filter(|(path, _)| !path.ends_with("-wal") && !path.ends_with("-shm"))
        .map(|(path, (_, hash))| (path, hash))
        .collect()
}

struct Surface<'a> {
    t: &'a T,
    mcp: Mcp,
    tools: BTreeMap<String, Value>,
    called: Vec<(String, Value)>,
}

impl Surface<'_> {
    /// Call a tool, first proving that the same call with a key it does not
    /// declare is refused before anything runs.
    fn send(&mut self, name: &str, arguments: Value) -> Value {
        assert!(self.tools.contains_key(name), "{} is not listed", name);
        let mut bogus = arguments.clone();
        bogus["not_a_parameter"] = json!(null);
        let before = contents(self.t);
        let refused = self.mcp.call(name, bogus);
        assert_eq!(
            refused["error"]["code"],
            json!(-32602),
            "{}: {}",
            name,
            refused
        );
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("unknown argument `not_a_parameter`"),
            "{}: {}",
            name,
            refused
        );
        assert_eq!(contents(self.t), before, "{}: a refused call ran", name);

        let reply = self.mcp.call(name, arguments.clone());
        assert!(
            reply["result"].is_object(),
            "{} {}: {}",
            name,
            arguments,
            reply
        );
        if self.tools[name]["annotations"]["readOnlyHint"] == json!(true) {
            assert_eq!(
                contents(self.t),
                before,
                "{} {} is marked read-only but changed the store",
                name,
                arguments
            );
        }
        self.called.push((name.to_string(), arguments));
        reply["result"].clone()
    }

    /// A call that must succeed; returns its first text block.
    fn ok(&mut self, name: &str, arguments: Value) -> String {
        let result = self.send(name, arguments.clone());
        assert_eq!(
            result["isError"],
            json!(false),
            "{} {}: {}",
            name,
            arguments,
            result
        );
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn ok_json(&mut self, name: &str, arguments: Value) -> Value {
        let text = self.ok(name, arguments.clone());
        serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{} {}: not JSON ({}): {}", name, arguments, e, text))
    }

    /// A call the store must refuse for the reason given, which shows that the
    /// arguments reached the command and were understood there.
    fn refused(&mut self, name: &str, arguments: Value, reason: &str) {
        let result = self.send(name, arguments.clone());
        assert_eq!(
            result["isError"],
            json!(true),
            "{} {}: {}",
            name,
            arguments,
            result
        );
        let text = result["content"].to_string();
        assert!(text.contains(reason), "{} {}: {}", name, arguments, text);
    }

    fn assert_complete(&self) {
        let called: BTreeSet<&str> = self.called.iter().map(|(n, _)| n.as_str()).collect();
        let missing: Vec<&String> = self
            .tools
            .keys()
            .filter(|name| !called.contains(name.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "tools with no end-to-end call: {:?}",
            missing
        );
        let mut modes = vec![];
        for (name, tool) in &self.tools {
            let Some(properties) = tool["inputSchema"]["properties"].as_object() else {
                continue;
            };
            for (key, property) in properties {
                for value in property["enum"].as_array().into_iter().flatten() {
                    let used = self
                        .called
                        .iter()
                        .any(|(n, args)| n == name && args[key.as_str()] == *value);
                    if !used {
                        modes.push(format!("{}.{}={}", name, key, value));
                    }
                }
            }
        }
        assert!(
            modes.is_empty(),
            "modes with no end-to-end call: {:?}",
            modes
        );
    }
}

fn policy_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/policy", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let body = "<h1>Acme Policy</h1><p>Only test accounts.</p>";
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

/// A wiki clone in the test HOME with a local upstream, so nothing leaves the
/// machine.
fn plant_wiki(t: &T) {
    let upstream = t.tmp.join("wiki-upstream");
    std::fs::create_dir_all(&upstream).unwrap();
    t.write_text(&upstream.join("xss.md"), "# XSS\n\nReflected input.\n");
    run_git(&upstream, &["init", "-q", "-b", "main"]);
    run_git(&upstream, &["add", "."]);
    run_git(
        &upstream,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "seed",
        ],
    );
    let clone = t.home.join(".cache/zubug/wiki/all-about-bug-bounty");
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    run_git(
        &t.tmp,
        &[
            "clone",
            "-q",
            upstream.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
}

const FORM: &str = "---\nplatform: hackerone\ntarget: api.acme.com\nasset: api.acme.com\nweakness: Information Disclosure\ncwe: CWE-200 (Exposure of Sensitive Information)\nseverity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)\ntitle: Acme API leaks session tokens to unauthenticated callers\n---\n\n## Summary\n\nAn unauthenticated attacker can read session tokens from the public Acme token endpoint.\n\nAffected version: acme-api 1.2.3\n\n## Steps to reproduce\n\n1. Request the token endpoint.\n\n```bash\ncurl -s https://api.acme.com/token\n# expected: 401\n# actual: 200 with a token\n```\n\n## Impact\n\n- Session tokens are exposed.\n";

const VECTOR: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H";

#[test]
fn every_tool_and_mode_works_end_to_end() {
    let t = T::new();
    t.init();
    plant_wiki(&t);
    let work = t.home.join(".cache/zubug/work");
    std::fs::create_dir_all(&work).unwrap();
    let policy_url = policy_stub();
    let mut mcp = Mcp::start(&t, &["--toolsets", "all"], &[]);
    let tools = mcp.tools();
    let mut s = Surface {
        t: &t,
        mcp,
        tools,
        called: vec![],
    };

    // Records.
    s.ok(
        "add_platform",
        json!({"id": "testplat", "name": "Test Platform"}),
    );
    s.ok(
        "add_platform",
        json!({"id": "hackerone", "name": "HackerOne"}),
    );
    s.ok(
        "add_vendor",
        json!({"id": "acme", "name": "Acme", "domain": ["acme.com"]}),
    );
    s.ok(
        "add_program",
        json!({"ref": "hackerone/acme", "name": "Acme", "vendor": "acme", "state": "open"}),
    );
    s.ok(
        "update_vendor",
        json!({"ref": "acme", "set": ["name=Acme Inc"]}),
    );
    s.ok("update_program", json!({"ref": "hackerone/acme", "set": ["offers_bounties=true", "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"max_severity\":\"critical\"}]"]}));
    s.ok("set_config", json!({"set": ["server.port=8765"]}));
    // Every program and platform page kind, saved through a capture file,
    // fetched, then read back in both forms.
    let capture = |name: &str, text: &str, html: &str| {
        let path = work.join(format!("{name}.json"));
        t.write_text(&path, &json!({"text": text, "html": html}).to_string());
        path.display().to_string()
    };
    for kind in zb_core::snapshots::PROGRAM_SNAPSHOT_KINDS {
        let file = capture(
            &format!("program-{kind}"),
            &format!("Acme {} page text", kind),
            &format!("<p>Acme {} page text</p>", kind),
        );
        s.ok(
            "save_snapshot",
            json!({"program": "hackerone/acme", "kind": kind, "name": "page", "source": "https://hackerone.test/acme", "file": file}),
        );
        s.ok(
            "fetch_snapshot",
            json!({"program": "hackerone/acme", "kind": kind, "name": "fetched", "url": policy_url}),
        );
        s.ok(
            "read_snapshot",
            json!({"program": "hackerone/acme", "kind": kind, "name": "page", "form": "text"}),
        );
        s.ok(
            "read_snapshot",
            json!({"program": "hackerone/acme", "kind": kind, "name": "page", "form": "html"}),
        );
    }
    for kind in zb_core::snapshots::PLATFORM_SNAPSHOT_KINDS {
        let file = capture(
            &format!("platform-testplat-{kind}"),
            &format!("Test Platform {} text", kind),
            &format!("<p>Test Platform {} text</p>", kind),
        );
        s.ok(
            "save_snapshot",
            json!({"platform": "testplat", "kind": kind, "name": "page", "source": "https://testplat.test/rules", "file": file}),
        );
        s.ok(
            "fetch_snapshot",
            json!({"platform": "testplat", "kind": kind, "name": "fetched", "url": policy_url}),
        );
        s.ok(
            "read_snapshot",
            json!({"platform": "testplat", "kind": kind, "name": "page", "form": "text"}),
        );
        s.ok(
            "read_snapshot",
            json!({"platform": "testplat", "kind": kind, "name": "page", "form": "html"}),
        );
    }
    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        let file = capture(
            &format!("platform-hackerone-{kind}"),
            &format!("HackerOne {} text", kind),
            &format!("<p>HackerOne {} text</p>", kind),
        );
        s.ok(
            "save_snapshot",
            json!({"platform": "hackerone", "kind": kind, "name": "page", "source": "https://hackerone.test/rules", "file": file}),
        );
    }
    let program_pages = s.ok_json("list_snapshots", json!({"program": "hackerone/acme"}));
    assert!(
        program_pages["total"].as_u64() >= Some(10),
        "{}",
        program_pages
    );
    let platform_pages = s.ok_json("list_snapshots", json!({"platform": "testplat"}));
    assert!(
        platform_pages["total"].as_u64() >= Some(4),
        "{}",
        platform_pages
    );
    s.ok(
        "fetch_policy",
        json!({"program": "hackerone/acme", "url": policy_url}),
    );
    s.ok(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    s.ok(
        "add_hunt",
        json!({"slug": "hunt1", "program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    s.ok(
        "update_hunt",
        json!({"ref": "hunt1", "set": ["summary=token endpoint"]}),
    );
    s.ok("create_finding", json!({"path": "hackerone/acme/leak", "title": "Acme API leaks session tokens", "asset": "api.acme.com"}));
    s.ok("update_hunt", json!({"ref": "hunt1", "finding": "leak"}));
    s.ok("update_finding", json!({"ref": "leak", "set": ["severity_type=cvss-3.1", format!("cvss_vector={}", VECTOR)]}));

    let dir = t.root.join("findings/hackerone/acme/leak");
    t.write_text(&dir.join("FORM.md"), FORM);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n\ntoken leak notes\n");
    let proof = t.tmp.join("proof.txt");
    t.write_text(&proof, "proof\n");
    s.ok(
        "update_finding",
        json!({"ref": "leak", "attach": [proof.to_str().unwrap()]}),
    );
    let own = dir.join(".scratch/evidence/own.txt");
    t.write_text(&own, "own\n");
    s.ok(
        "attach_file",
        json!({"ref": "leak", "files": [own.to_str().unwrap()]}),
    );
    for verdict in [
        "finding",
        "rejected",
        "duplicate",
        "provisional",
        "partial",
        "escalated",
        "not_escalated",
    ] {
        s.ok("add_ledger_entry", json!({"target": format!("acme/{}", verdict), "verdict": verdict, "reason": "token review", "program": "hackerone/acme"}));
    }

    // Finding history: each commit needs a change to record.
    for kind in ["form", "notes", "video"] {
        match kind {
            "form" => t.write_text(&dir.join("FORM.md"), FORM),
            "video" => {
                std::fs::create_dir_all(dir.join(".scratch/video")).unwrap();
                t.write_text(&dir.join(".scratch/video/final.mp4"), "not a video");
                std::os::unix::fs::symlink(".scratch/video/final.mp4", dir.join("POC.mp4"))
                    .unwrap();
            }
            _ => t.write_text(
                &dir.join("NOTES.md"),
                &format!("# Notes\n\ntoken leak, {} revision\n", kind),
            ),
        }
        s.ok("commit_finding", json!({"ref": "leak", "kind": kind}));
    }

    // Stage records.
    s.ok("set_report", json!({"ref": "leak", "target": "api.acme.com", "component": "token service", "entryPoint": "GET /token", "sink": "serializer", "rootCause": "missing ownership check", "cwe": "CWE-200", "impact": "tokens exposed", "prerequisites": "network access"}));
    for (n, status) in ["PASS", "PASS_NOTE", "FLAG", "NA"].iter().enumerate() {
        s.ok("set_compliance", json!({"ref": "leak", "n": n + 1, "status": status, "evidence": "scope row", "checkedAt": "2026-01-01", "version": 1}));
    }
    let sections = t.tmp.join("sections.json");
    let checklist = t.tmp.join("checklist.json");
    let names = [
        "scope",
        "rules_sources_hashes",
        "steps",
        "observed_output",
        "negative_control",
        "fresh_rerun",
        "hashes",
        "residual_risk",
        "compliance_statement",
    ];
    let section_map: serde_json::Map<String, Value> = names
        .iter()
        .map(|n| (n.to_string(), json!("text")))
        .collect();
    t.write_text(&sections, &Value::Object(section_map).to_string());
    let rows: Vec<Value> = (1..=7)
        .map(|n| json!({"n": n, "status": "pass", "evidence": "seen"}))
        .collect();
    t.write_text(&checklist, &Value::Array(rows).to_string());
    s.ok("set_poc", json!({"ref": "leak", "part": "record", "tier": "A", "verdict": "PASS", "versionDigest": "acme-api 1.2.3", "sectionsFile": sections.to_str().unwrap(), "checklistFile": checklist.to_str().unwrap()}));
    s.ok(
        "set_poc",
        json!({"ref": "leak", "part": "section", "section": "steps", "text": "rerun"}),
    );
    for section in [
        "scope",
        "rules_sources_hashes",
        "observed_output",
        "negative_control",
        "fresh_rerun",
        "hashes",
        "residual_risk",
        "compliance_statement",
    ] {
        s.ok(
            "set_poc",
            json!({"ref": "leak", "part": "section", "section": section, "text": "rerun"}),
        );
    }
    for (verdict, tier) in [
        ("BLOCKED", "B"),
        ("NEEDS_APPROVAL", "needs_validation"),
        ("NEGATIVE", "B"),
    ] {
        s.ok(
            "set_poc",
            json!({"ref": "leak", "part": "verdict", "verdict": verdict, "tier": tier}),
        );
    }
    // A failed item is only accepted while the verdict is not PASS.
    for status in ["fail", "NA", "pass"] {
        s.ok("set_poc", json!({"ref": "leak", "part": "checklist", "item": 1, "status": status, "itemEvidence": "seen"}));
    }
    s.ok(
        "set_poc",
        json!({"ref": "leak", "part": "verdict", "verdict": "PASS", "tier": "A"}),
    );
    s.ok(
        "set_receipt",
        json!({"ref": "leak", "guidelineScore": "18/18"}),
    );
    let video = t.tmp.join("video.json");
    let command = "curl -s https://api.acme.com/token";
    t.write_text(
        &video,
        &json!({
            "panes": [{"name": "attacker", "role": "attacker", "account": "attacker", "position": "left", "shows": "shell", "command": "bash --noprofile --rcfile {rc} -i"}],
            "cases": [{"name": "case 1", "capability": "read a token", "on_camera_events": [format!("run attacker {}", command), "pause 3"], "readback": "token visible"}],
            "off_camera_setup": [],
            "boundary_step": format!("run attacker {}", command),
            "props": [],
            "scripted_exceptions": [],
            "disclosures": ["Scripted input."],
            "duration_s": null,
            "frame_count": null
        })
        .to_string(),
    );
    s.ok(
        "set_video",
        json!({"ref": "leak", "fromFile": video.to_str().unwrap()}),
    );
    // The same record and script, given as text.
    s.ok("set_poc", json!({"ref": "leak", "part": "record", "sections": std::fs::read_to_string(&sections).unwrap(), "checklist": std::fs::read_to_string(&checklist).unwrap()}));
    s.ok(
        "set_video",
        json!({"ref": "leak", "script": std::fs::read_to_string(&video).unwrap()}),
    );
    // The longest value one argument can carry still reaches the command.
    let longest = "x".repeat(128 * 1024 - 1);
    s.ok(
        "set_poc",
        json!({"ref": "leak", "part": "section", "section": "steps", "text": longest}),
    );
    s.refused(
        "set_poc",
        json!({"ref": "leak", "part": "section", "section": "steps", "text": format!("{longest}x")}),
        "pass its path in `file`",
    );
    s.ok(
        "set_poc",
        json!({"ref": "leak", "part": "section", "section": "steps", "text": "rerun"}),
    );
    s.ok(
        "set_video",
        json!({"ref": "leak", "durationS": 25, "frameCount": 375}),
    );
    s.ok("render_stages", json!({"ref": "leak"}));
    std::fs::create_dir_all(dir.join(".scratch/evidence")).unwrap();
    t.write_text(&dir.join(".scratch/evidence/response.txt"), "token\n");
    s.ok("package_evidence", json!({"ref": "leak"}));

    // Cache registry and wiki.
    s.ok("register_gc", json!({"path": "clones/mirrors/api.git", "kind": "mirror", "remote": "https://github.com/acme/api", "head": "a".repeat(40)}));
    s.ok("pull_wiki", json!({}));
    s.ok(
        "add_wiki_note",
        json!({"slug": "xss", "text": "my own note"}),
    );
    assert!(s.ok("read_wiki", json!({})).contains("xss"));
    assert!(s
        .ok("read_wiki", json!({"page": "xss"}))
        .contains("Reflected input"));
    s.ok("read_wiki", json!({"query": "Reflected"}));
    assert!(s
        .ok("read_wiki", json!({"note": "xss"}))
        .contains("my own note"));
    s.ok("delete_wiki_note", json!({"slug": "xss"}));

    // Reads.
    for (kind, reference) in [
        ("program", "hackerone/acme"),
        ("policy", "hackerone/acme"),
        ("hunt", "hunt1"),
        ("finding", "leak"),
        ("price", "leak"),
        ("vendor", "acme"),
        ("platform", "testplat"),
        ("schema", "finding"),
    ] {
        s.ok("get_record", json!({"kind": kind, "ref": reference}));
    }
    for kind in ["program", "hunt", "platform", "vendor", "gc"] {
        let page = s.ok_json("list_records", json!({"kind": kind}));
        assert!(page["total"].as_u64() >= Some(1), "{}: {}", kind, page);
    }
    let gaps = s.ok_json("list_records", json!({"kind": "snapshot_gaps"}));
    assert_eq!(gaps["total"], json!(0), "{}", gaps);
    assert_eq!(
        s.ok_json("list_findings", json!({"program": "hackerone/acme"}))["total"],
        json!(1)
    );
    for scope in ["prior", "ledger", "findings", "reports"] {
        let page = s.ok_json("search_records", json!({"query": "token", "scope": scope}));
        assert!(page["total"].as_u64() >= Some(1), "{}: {}", scope, page);
    }
    for kind in ["all", "form", "notes", "video-review", "critic"] {
        s.ok("read_artifact", json!({"ref": "leak", "kind": kind}));
    }
    assert!(s
        .ok("read_artifact", json!({"ref": "leak", "path": "NOTES.md"}))
        .contains("token leak"));
    // Lint findings are a result, not a tool error.
    assert!(s
        .ok("check_finding", json!({"ref": "leak", "check": "form"}))
        .contains("unjustified"));
    s.ok("check_finding", json!({"ref": "leak", "check": "evidence"}));
    let checks = s.tools["check_finding"]["inputSchema"]["properties"]["check"]["enum"].clone();
    if checks.as_array().unwrap().contains(&json!("video")) {
        s.refused(
            "check_finding",
            json!({"ref": "leak", "check": "video"}),
            "video-check failed",
        );
    }
    s.refused(
        "check_finding",
        json!({"ref": "leak", "check": "notify", "round": 1}),
        "notify-check blocked",
    );
    assert!(s
        .ok("get_path", json!({"finding": "leak"}))
        .contains("findings/hackerone/acme/leak"));
    s.ok("get_status", json!({}));
    s.ok("score_cvss", json!({"vector": VECTOR}));
    s.ok(
        "check_repo",
        json!({"repo": "acme/api", "program": "hackerone/acme", "offline": true}),
    );
    s.ok("review_findings", json!({}));
    for group in ["severity", "state", "program", "program,severity"] {
        s.ok("get_finding_stats", json!({"groupBy": group}));
    }
    s.ok(
        "record_notify",
        json!({"ref": "leak", "round": 1, "sent": true}),
    );
    s.ok("plan_gc", json!({}));
    s.ok("get_config", json!({}));
    s.ok("run_doctor", json!({}));
    s.ok("get_workspace", json!({"view": "show"}));
    s.ok("get_workspace", json!({"view": "check"}));
    s.ok("get_auth_status", json!({}));

    // Plugin-facing reads come last so there is something to poll.
    s.ok(
        "report_presence",
        json!({"agent": "tester", "machine": "box", "state": "busy"}),
    );
    s.ok("poll_events", json!({"agent": "tester"}));

    for state in [
        "open",
        "blocked",
        "closed-positive",
        "closed-negative",
        "closed-duplicate",
    ] {
        s.ok(
            "add_hunt",
            json!({"slug": state, "program": "hackerone/acme", "state": state}),
        );
    }

    s.assert_complete();
}

#[test]
fn toolsets_and_read_only_narrow_what_is_listed_and_callable() {
    let t = T::new();
    t.init();
    let all = Mcp::start(&t, &["--toolsets", "all"], &[]).tools();
    let read_only: BTreeSet<&String> = all
        .iter()
        .filter(|(_, tool)| tool["annotations"]["readOnlyHint"] == json!(true))
        .map(|(name, _)| name)
        .collect();

    let mut union = BTreeSet::new();
    for set in SETS {
        let mut mcp = Mcp::start(&t, &["--toolsets", set], &[]);
        let listed = mcp.tools();
        assert!(!listed.is_empty(), "{}", set);
        for name in listed.keys() {
            let shared = matches!(name.as_str(), "add_program" | "update_program")
                && (set == "admin" || set == "programs");
            let fresh = union.insert(name.clone());
            assert!(fresh || shared, "{} is in two toolsets", name);
        }
        let env = Mcp::start(&t, &[], &[("ZB_MCP_TOOLSETS", set)]).tools();
        assert_eq!(env, listed, "ZB_MCP_TOOLSETS={}", set);
        let before = contents(&t);
        // A listed tool is reachable: it gets as far as checking its arguments.
        for name in listed.keys() {
            let reply = mcp.call(name, json!({"not_a_parameter": null}));
            let message = reply["error"]["message"].as_str().unwrap_or_default();
            assert!(message.contains("unknown argument"), "{}: {}", set, reply);
        }
        for name in all.keys().filter(|n| !listed.contains_key(*n)) {
            let reply = mcp.call(name, json!({}));
            assert_eq!(
                reply["error"]["message"],
                json!(format!("Unknown tool: {}", name)),
                "{}: {}",
                set,
                reply
            );
        }
        assert_eq!(contents(&t), before, "{}: a hidden tool ran", set);
    }
    assert_eq!(
        union,
        all.keys().cloned().collect(),
        "a tool is in no toolset"
    );

    let default = Mcp::start(&t, &[], &[]).tools();
    assert_eq!(
        default,
        Mcp::start(&t, &["--toolsets", "default"], &[]).tools()
    );

    for (args, env) in [
        (vec!["--toolsets", "all", "--read-only"], vec![]),
        (
            vec!["--toolsets", "all"],
            vec![("ZB_MCP_READ_ONLY", "true")],
        ),
    ] {
        let mut mcp = Mcp::start(&t, &args, &env);
        let listed = mcp.tools();
        assert_eq!(listed.keys().collect::<BTreeSet<_>>(), read_only);
        let before = contents(&t);
        for name in all.keys().filter(|n| !listed.contains_key(*n)) {
            let reply = mcp.call(name, json!({}));
            assert_eq!(reply["error"]["code"], json!(-32602), "{}: {}", name, reply);
        }
        assert_eq!(
            contents(&t),
            before,
            "a write ran on a read-only connection"
        );
    }
}

#[test]
fn a_long_result_is_read_to_the_end_with_offset() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    let mut mcp = Mcp::start(&t, &["--toolsets", "all"], &[]);
    let rows: Vec<Value> = (0..900)
        .map(|n| json!({"asset": format!("host-{}.example.invalid", n), "bounty": true, "max_severity": "critical"}))
        .collect();
    let set = format!("scope={}", Value::Array(rows));
    let written = mcp.call(
        "update_program",
        json!({"ref": "hackerone/acme", "set": [set]}),
    );
    assert_eq!(written["result"]["isError"], json!(false), "{}", written);

    let mut whole = String::new();
    let mut offset = 0;
    let mut parts = 0;
    loop {
        let reply = mcp.call(
            "get_record",
            json!({"kind": "program", "ref": "hackerone/acme", "offset": offset}),
        );
        let content = &reply["result"]["content"];
        whole.push_str(content[0]["text"].as_str().expect("text"));
        parts += 1;
        let next = content[1]["text"]
            .as_str()
            .and_then(|note| note.split_once("pass offset="))
            .and_then(|(_, rest)| rest.split(' ').next());
        let Some(next) = next else { break };
        offset = next.parse().expect("offset");
    }
    assert!(parts > 1, "the record fits in one result");
    let record: Value = serde_json::from_str(&whole).expect("the parts join into the record");
    assert_eq!(record["scope"].as_array().map(Vec::len), Some(900));
}

#[test]
fn prior_work_search_matches_every_finding_field_beside_the_ledger() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    let mut mcp = Mcp::start(&t, &[], &[]);
    let created = mcp.call(
        "create_finding",
        json!({"path": "hackerone/acme/quiet", "title": "Stored script in zetaservice", "asset": "zetaservice.example.invalid"}),
    );
    assert_eq!(created["result"]["isError"], json!(false), "{}", created);
    for n in 0..25 {
        let added = mcp.call(
            "add_ledger_entry",
            json!({"target": format!("zetaservice/{}", n), "verdict": "rejected"}),
        );
        assert_eq!(added["result"]["isError"], json!(false), "{}", added);
    }

    let mut search = |arguments: Value| -> Value {
        let reply = mcp.call("search_records", arguments);
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{}", reply));
        serde_json::from_str(text).expect("page")
    };
    let first = search(json!({"query": "zetaservice"}));
    // Both searches find the finding by its title; it is listed once.
    assert_eq!(first["total"], json!(26), "{}", first);
    assert_eq!(first["next_offset"], json!(20), "{}", first);
    // Kinds take turns, so many ledger entries do not push the finding back.
    assert_eq!(first["items"][0]["kind"], json!("finding"), "{}", first);
    let by_field = search(json!({"query": "zetaservice", "field": "asset"}));
    assert_eq!(by_field["total"], json!(1), "{}", by_field);
}

fn markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !["plugins", "node_modules"]
                .iter()
                .any(|n| path.ends_with(n))
            {
                markdown_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push(path);
        }
    }
}

/// Where `text` writes a call to `tool`: the byte offset just past each
/// `tool(`, not counting longer names that merely end in `tool`.
fn calls(text: &str, tool: &str) -> Vec<usize> {
    let needle = format!("{}(", tool);
    text.match_indices(&needle)
        .filter(|(at, _)| {
            let previous = text[..*at].chars().next_back();
            !previous.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        })
        .map(|(at, _)| at + needle.len())
        .collect()
}

/// The argument names of every `tool(name: value, ...)` written in `text`.
fn call_arguments(text: &str, tool: &str) -> Vec<String> {
    let mut names = vec![];
    for start in calls(text, tool) {
        let (mut depth, mut quote, mut part) = (0, None, String::new());
        let mut parts = vec![];
        for c in text[start..].chars() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '(' | '[' | '{') => depth += 1,
                (None, ')') if depth == 0 => break,
                (None, ')' | ']' | '}') => depth -= 1,
                (None, ',') if depth == 0 => {
                    parts.push(std::mem::take(&mut part));
                    continue;
                }
                _ => {}
            }
            part.push(c);
        }
        parts.push(part);
        for part in parts {
            if let Some((name, _)) = part.split_once(':') {
                names.push(name.trim().to_string());
            }
        }
    }
    names
}

const BOARD_TOOLS: [&str; 5] = [
    "zboard_task",
    "zboard_tasks",
    "zboard_post",
    "zboard_read",
    "zboard_inbox",
];

/// The effects of the permission rules for one action, in file order.
fn rule_effects<'a>(text: &'a str, action: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut current = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(found) = trimmed.strip_prefix("- action:") {
            current = found.trim() == action;
        } else if current {
            if let Some(effect) = trimmed.strip_prefix("effect:") {
                out.push(effect.trim());
                current = false;
            }
        }
    }
    out
}

#[test]
fn no_shipped_subagent_is_given_an_admin_tool() {
    let t = T::new();
    t.init();
    let admin = Mcp::start(&t, &["--toolsets", "admin"], &[]).tools();
    let mut files = vec![];
    markdown_files(&repo_root().join("configs/agents"), &mut files);
    let subagents: Vec<(String, String)> = files
        .iter()
        .map(|path| {
            (
                path.display().to_string(),
                std::fs::read_to_string(path).unwrap(),
            )
        })
        .filter(|(_, text)| text.contains("\nmode: subagent\n"))
        .collect();
    assert!(subagents.len() > 5, "found {} subagents", subagents.len());

    let exposed: Vec<&str> = subagents
        .iter()
        .filter(|(_, text)| {
            !text.contains("- action: zb*_*\n    resource: \"*\"\n    effect: deny\n")
                || admin
                    .keys()
                    .filter(|tool| {
                        *tool != "add_program" && *tool != "update_program"
                    })
                    .any(|tool| {
                        rule_effects(text, &format!("zb*_{tool}"))
                            .iter()
                            .any(|effect| *effect != "ask")
                    })
        })
        .map(|(path, _)| path.as_str())
        .collect();

    assert_eq!(exposed, Vec::<&str>::new());
}

#[test]
fn only_scout_may_allow_program_writes() {
    let t = T::new();
    t.init();
    let programs = Mcp::start(&t, &["--toolsets", "programs"], &[]).tools();
    let mut names: Vec<&String> = programs.keys().collect();
    names.sort();
    assert_eq!(
        names,
        ["add_program", "fetch_snapshot", "save_snapshot", "update_program"]
    );

    let mut files = vec![];
    markdown_files(&repo_root().join("configs/agents"), &mut files);
    let mut allows = vec![];
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let agent = path.file_name().unwrap().to_string_lossy().to_string();
        for tool in [
            "add_program",
            "update_program",
            "save_snapshot",
            "fetch_snapshot",
        ] {
            let effects = rule_effects(&text, &format!("zb*_{}", tool));
            if effects.iter().any(|effect| *effect == "allow") {
                allows.push(format!("{}:{}", agent, tool));
            }
        }
    }
    assert_eq!(
        allows,
        [
            "scout.md:add_program",
            "scout.md:update_program",
            "scout.md:save_snapshot",
            "scout.md:fetch_snapshot",
        ],
        "only scout may allow program and snapshot writes"
    );
}

#[test]
fn scout_allows_program_writes_without_an_approval_rule() {
    let text = std::fs::read_to_string(repo_root().join("configs/agents/scout.md")).unwrap();
    for tool in [
        "add_program",
        "update_program",
        "save_snapshot",
        "fetch_snapshot",
    ] {
        assert_eq!(
            rule_effects(&text, &format!("zb*_{}", tool)),
            ["allow"],
            "scout must allow {} with no ask rule",
            tool
        );
    }
}

#[test]
fn every_other_shipped_agent_denies_program_writes() {
    let mut files = vec![];
    markdown_files(&repo_root().join("configs/agents"), &mut files);
    let mut missing = vec![];
    for path in files {
        let agent = path.file_name().unwrap().to_string_lossy().to_string();
        if agent == "scout.md" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for tool in [
            "add_program",
            "update_program",
            "save_snapshot",
            "fetch_snapshot",
        ] {
            let effects = rule_effects(&text, &format!("zb*_{}", tool));
            if !effects.iter().any(|effect| *effect == "deny") {
                missing.push(format!("{}:{}", agent, tool));
            }
        }
    }
    assert_eq!(
        missing,
        Vec::<String>::new(),
        "every shipped agent except scout must deny program and snapshot writes in its frontmatter"
    );
}

#[test]
fn shipped_agents_skills_and_plugin_match_the_surface() {
    let t = T::new();
    t.init();
    let all = Mcp::start(&t, &["--toolsets", "all"], &[]).tools();
    let registered = Mcp::start(&t, &["--toolsets", REGISTERED], &[]).tools();
    let configs = repo_root().join("configs");
    let mut files = vec![];
    markdown_files(&configs, &mut files);
    assert!(files.len() > 20, "no config files found");

    // Tool names before the rename were CLI leaf paths.
    let old: Vec<String> = zb_mcp::CLI_LEAVES
        .iter()
        .map(|leaf| leaf.join("_").replace('-', "_"))
        .filter(|name| !all.contains_key(name))
        .collect();

    let mut problems = vec![];
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let file = path.strip_prefix(&configs).unwrap().display().to_string();
        for line in text.lines() {
            if let Some(action) = line.trim().strip_prefix("- action: zb") {
                // The ZuBug plugin's board tools, not tools of the zb server.
                if BOARD_TOOLS
                    .iter()
                    .any(|tool| tool.strip_prefix("zb") == Some(action))
                {
                    continue;
                }
                let asks = rule_effects(&text, &format!("zb{action}"))
                    .iter()
                    .all(|effect| *effect == "ask");
                match action.strip_prefix("*_") {
                    Some("*") => {}
                    Some(tool) if registered.contains_key(tool) => {}
                    Some(tool) if all.contains_key(tool) && asks => {}
                    _ => problems.push(format!(
                        "{}: rule zb{} matches no registered tool",
                        file, action
                    )),
                }
            }
        }
        for (name, tool) in &all {
            for argument in call_arguments(&text, name) {
                if tool["inputSchema"]["properties"].get(&argument).is_none() {
                    problems.push(format!(
                        "{}: {}() has no argument `{}`",
                        file, name, argument
                    ));
                }
            }
        }
        for name in &old {
            let called = !calls(&text, name).is_empty();
            // One-word names are ordinary words; only a call gives them away.
            let mentioned = name.contains('_') && text.contains(&format!("`{}`", name));
            if called || mentioned {
                problems.push(format!("{}: still names the old tool {}", file, name));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));

    let plugin = std::fs::read_to_string(configs.join("plugins/zubug/src/server.ts")).unwrap();
    let list = plugin
        .split_once("export const ZB_READ_TOOLS")
        .and_then(|(_, rest)| rest.split_once("])"))
        .expect("ZB_READ_TOOLS in server.ts")
        .0;
    let allowed_while_paused: BTreeSet<&str> = list.split('"').skip(1).step_by(2).collect();
    let read_only: BTreeSet<&str> = all
        .iter()
        .filter(|(_, tool)| tool["annotations"]["readOnlyHint"] == json!(true))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(allowed_while_paused, read_only);
}
