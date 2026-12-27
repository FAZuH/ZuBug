mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

fn req_line(id: Value, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

/// A server offering every tool.
fn run_mcp(t: &T, lines: &[String]) -> (i32, Vec<Value>, String) {
    run_mcp_args(t, &["--toolsets", "all"], lines)
}

fn run_mcp_args(t: &T, args: &[&str], lines: &[String]) -> (i32, Vec<Value>, String) {
    let mut cmd = Command::new(zb_bin());
    cmd.args(["--root", &t.root.display().to_string(), "mcp"]);
    cmd.args(args);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp");
    // A conforming client initializes before dispatch; prepend one when
    // the case does not send its own and drop its response below.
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
        assert_eq!(
            parsed["jsonrpc"],
            json!("2.0"),
            "response envelope: {}",
            line
        );
        responses.push(parsed);
    }
    if init_line.is_some() {
        if let Some(pos) = responses.iter().position(|r| r["id"] == json!("init-prepend")) {
            responses.remove(pos);
        }
    }
    (code, responses, stderr)
}

fn tool_by_name<'a>(tools: &'a [Value], name: &str) -> &'a Value {
    tools
        .iter()
        .find(|tool| tool["name"] == json!(name))
        .unwrap_or_else(|| panic!("tool {} missing from tools/list", name))
}

#[test]
fn mcp_transcript_initialize_list_ping_and_read_call() {
    let t = T::new();
    t.init();
    let lines = vec![
        req_line(
            json!(1),
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}, "clientInfo": {"name": "test", "version": "0"}}),
        ),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        req_line(json!("list-2"), "tools/list", json!({})),
        req_line(json!(3), "ping", json!({})),
        req_line(
            json!(4),
            "tools/call",
            json!({"name": "get_path", "arguments": {}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp_args(&t, &[], &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses.len(),
        4,
        "initialized notification must not respond: {:?}",
        responses
    );
    assert_eq!(responses[0]["id"], json!(1));
    assert_eq!(responses[1]["id"], json!("list-2"));
    assert_eq!(responses[2]["id"], json!(3));
    assert_eq!(responses[3]["id"], json!(4));
    let init = &responses[0]["result"];
    assert_eq!(init["protocolVersion"], json!("2025-11-25"));
    assert!(
        init["capabilities"]["tools"].is_object(),
        "capabilities: {}",
        init
    );
    assert!(
        init["capabilities"]["resources"].is_object(),
        "resources capability: {}",
        init
    );
    assert_eq!(init["serverInfo"]["name"], json!("zb"));
    assert_eq!(
        init["serverInfo"]["version"],
        json!(env!("CARGO_PKG_VERSION"))
    );
    let tools = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 21, "default tool set");
    let instructions = init["instructions"].as_str().expect("instructions");
    assert!(instructions.contains("search_records"), "{}", instructions);
    assert_eq!(responses[2]["result"], json!({}), "ping result");
    let call = &responses[3]["result"];
    assert_eq!(call["isError"], json!(false));
    let text = call["content"][0]["text"].as_str().expect("call text");
    assert!(
        text.contains(&t.root.display().to_string()),
        "path text: {}",
        text
    );
}

/// The sequence a generic MCP client (no `zb_api`) sends over stdio: a
/// `server/discover` probe, then `initialize`, then tool traffic.
#[test]
fn mcp_stdio_serves_a_generic_client_after_its_discover_probe() {
    let t = T::new();
    t.init();
    let lines = vec![
        req_line(
            json!("server-discover-probe-1"),
            "server/discover",
            json!({}),
        ),
        req_line(
            json!(0),
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {"elicitation": {"form": {}, "url": {}}, "roots": {}}, "clientInfo": {"name": "generic", "version": "2.0.0"}}),
        ),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        req_line(json!(1), "tools/list", json!({})),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "get_path", "arguments": {}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp_args(&t, &[], &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(responses.len(), 4, "{:?}", responses);
    assert_eq!(
        responses[0]["error"]["code"],
        json!(-32602),
        "{}",
        responses[0]
    );
    assert_eq!(
        responses[1]["result"]["serverInfo"]["name"],
        json!("zb"),
        "{}",
        responses[1]
    );
    assert_eq!(
        responses[2]["result"]["tools"].as_array().map(Vec::len),
        Some(21),
        "{}",
        responses[2]
    );
    assert_eq!(
        responses[3]["result"]["isError"],
        json!(false),
        "{}",
        responses[3]
    );
}

#[test]
fn mcp_tools_list_schemas_and_annotations() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(json!(1), "tools/list", json!({}))];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    let tools = responses[0]["result"]["tools"]
        .as_array()
        .expect("tools array")
        .clone();
    for tool in &tools {
        let name = tool["name"].as_str().expect("tool name");
        assert!(
            tool["description"]
                .as_str()
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            "{} description",
            name
        );
        assert_eq!(
            tool["inputSchema"]["type"],
            json!("object"),
            "{} schema type",
            name
        );
        assert_eq!(
            tool["inputSchema"]["additionalProperties"],
            json!(false),
            "{} additionalProperties",
            name
        );
        assert!(tool["annotations"].is_object(), "{} annotations", name);
        let allowed = ["name", "description", "inputSchema", "annotations", "_meta"];
        for key in tool.as_object().expect("tool object").keys() {
            assert!(
                allowed.contains(&key.as_str()),
                "{} carries unexpected tool key {}",
                name,
                key
            );
        }
        assert!(tool.get("title").is_none(), "{} must omit title", name);
        assert!(
            tool.get("outputSchema").is_none(),
            "{} must omit outputSchema",
            name
        );
    }
    let review = tool_by_name(&tools, "review_findings");
    assert_eq!(
        review["_meta"]["ui"]["resourceUri"],
        json!("ui://zubug/finding-review.html"),
        "_meta.ui.resourceUri is allowed on the review tool"
    );
    let mut names: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    let total = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), total, "tool names unique");
    let gate = tool_by_name(&tools, "run_gate");
    assert_eq!(
        gate["annotations"]["readOnlyHint"],
        json!(false),
        "run_gate mutates"
    );
    assert_eq!(
        gate["inputSchema"]["properties"]["maxAgeDays"]["type"],
        json!("integer")
    );
    let fetch = tool_by_name(&tools, "fetch_policy");
    assert_eq!(fetch["annotations"]["openWorldHint"], json!(true));
    assert_eq!(fetch["annotations"]["readOnlyHint"], json!(false));
    let destructive: Vec<&str> = tools
        .iter()
        .filter(|tool| tool["annotations"]["destructiveHint"] == json!(true))
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        destructive,
        ["fetch_policy", "delete_wiki_note"],
        "only what overwrites or deletes is destructive"
    );
    let config = tool_by_name(&tools, "get_config");
    assert_eq!(config["annotations"]["readOnlyHint"], json!(true));
    for name in ["update_program", "update_hunt", "update_finding"] {
        let tool = tool_by_name(&tools, name);
        assert_eq!(tool["annotations"]["readOnlyHint"], json!(false), "{}", name);
        assert!(
            tool["annotations"].get("idempotentHint").is_none(),
            "{} appends timestamped events, so it is not idempotent",
            name
        );
    }
    for name in ["update_vendor", "set_config"] {
        assert_eq!(
            tool_by_name(&tools, name)["annotations"]["idempotentHint"],
            json!(true),
            "{}",
            name
        );
    }
    let list = tool_by_name(&tools, "list_records");
    assert_eq!(list["annotations"]["readOnlyHint"], json!(true));
    assert_eq!(list["annotations"]["destructiveHint"], json!(false));
    let path = tool_by_name(&tools, "get_path");
    assert_eq!(
        path["inputSchema"]["properties"]["ledger"]["type"],
        json!("boolean")
    );
    let vendor_add = tool_by_name(&tools, "add_vendor");
    assert_eq!(
        vendor_add["inputSchema"]["properties"]["domain"]["type"],
        json!("array")
    );
    assert_eq!(vendor_add["inputSchema"]["required"], json!(["id", "name"]));
    for tool in &tools {
        assert!(
            tool["inputSchema"]["properties"].get("json").is_none(),
            "{} picks the output format itself",
            tool["name"]
        );
    }
    let search = tool_by_name(&tools, "search_records");
    assert_eq!(search["inputSchema"]["required"], json!(["query"]));
}

#[test]
fn mcp_garbage_line_returns_parse_error_with_null_id() {
    let t = T::new();
    t.init();
    let (code, responses, _stderr) = run_mcp(&t, &["{not json".to_string()]);
    assert_eq!(code, 0);
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["id"], Value::Null);
    assert_eq!(responses[0]["error"]["code"], json!(-32700));
}

#[test]
fn mcp_unknown_method_returns_method_not_found() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(json!(9), "server/discover", json!({}))];
    let (code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0);
    assert_eq!(responses[0]["id"], json!(9));
    assert_eq!(responses[0]["error"]["code"], json!(-32601));
}

#[test]
fn mcp_unknown_tool_returns_invalid_params() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(5),
        "tools/call",
        json!({"name": "nope", "arguments": {}}),
    )];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(responses[0]["id"], json!(5));
    assert_eq!(responses[0]["error"]["code"], json!(-32602));
    assert_eq!(
        responses[0]["error"]["message"],
        json!("Unknown tool: nope")
    );
}

#[test]
fn mcp_malformed_tools_call_returns_invalid_params() {
    let t = T::new();
    t.init();
    let lines = vec![
        req_line(json!(1), "tools/call", json!({"arguments": {}})),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "path", "arguments": "x"}),
        ),
        req_line(json!(3), "tools/call", json!({"name": 7, "arguments": {}})),
    ];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(responses.len(), 3);
    for response in &responses {
        assert_eq!(
            response["error"]["code"],
            json!(-32602),
            "response: {}",
            response
        );
    }
}

#[test]
fn mcp_invalid_envelope_returns_invalid_request() {
    let t = T::new();
    t.init();
    let lines = vec![
        json!({"jsonrpc": "1.0", "id": 7, "method": "ping"}).to_string(),
        json!({"jsonrpc": "2.0", "id": 8}).to_string(),
        json!({"jsonrpc": "2.0", "id": 9, "method": 3}).to_string(),
        "[1,2]".to_string(),
    ];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[0]["id"], json!(7));
    assert_eq!(responses[0]["error"]["code"], json!(-32600));
    assert_eq!(responses[1]["id"], json!(8));
    assert_eq!(responses[1]["error"]["code"], json!(-32600));
    assert_eq!(responses[2]["id"], json!(9));
    assert_eq!(responses[2]["error"]["code"], json!(-32600));
    assert_eq!(responses[3]["id"], Value::Null);
    assert_eq!(responses[3]["error"]["code"], json!(-32600));
}

#[test]
fn mcp_bad_ref_call_is_tool_error_not_rpc_error() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "get_record", "arguments": {"kind": "program", "ref": "nope/missing"}}),
    )];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert!(
        responses[0].get("error").is_none(),
        "must be tool result, not RPC error: {}",
        responses[0]
    );
    assert_eq!(responses[0]["result"]["isError"], json!(true));
    let text = responses[0]["result"]["content"][0]["text"]
        .as_str()
        .expect("error text");
    assert!(!text.is_empty(), "tool error text");
    assert_eq!(responses[0]["result"]["content"][0]["type"], json!("text"));
}

#[test]
fn mcp_gate_ruled_out_is_not_tool_error() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "state=ineligible",
        "--reason",
        "team rejects all reports",
    ]);
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "run_gate", "arguments": {"program": "acme"}}),
    )];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert!(responses[0].get("error").is_none(), "{}", responses[0]);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "gate verdicts are not tool errors: {}",
        responses[0]
    );
    let text = responses[0]["result"]["content"][0]["text"]
        .as_str()
        .expect("gate text");
    assert!(text.contains("RULED_OUT"), "gate text: {}", text);
}

#[test]
fn mcp_evidence_package_then_check_roundtrip() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let evidence = t
        .root
        .join("findings/hackerone/org-alpha/x/.scratch/evidence");
    std::fs::create_dir_all(&evidence).unwrap();
    t.write_text(&evidence.join("a.txt"), "hello");
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "package_evidence", "arguments": {"ref": "hackerone/org-alpha/x"}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "check_finding", "arguments": {"ref": "hackerone/org-alpha/x", "check": "evidence"}}),
        ),
    ];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let text = responses[0]["result"]["content"][0]["text"]
        .as_str()
        .expect("package text");
    assert!(text.contains("bytes: "), "{}", text);
    assert_eq!(
        responses[1]["result"]["isError"],
        json!(false),
        "{}",
        responses[1]
    );
    let text = responses[1]["result"]["content"][0]["text"]
        .as_str()
        .expect("check text");
    assert!(text.contains("OK"), "{}", text);
}

#[test]
fn mcp_gate_asset_from_finding_passes() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "offers_bounties=true",
        "scope=[{\"asset\": \"api.acme.com\", \"bounty\": true}]",
    ]);
    let directory = t.root.join("programs/hackerone/acme");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let policy = json!({"fetched_at": utc_now(), "source": "test", "sha256": policy_text_sha256("# Policy")});
    t.zb_ok(&["program", "set", "acme", &format!("policy={}", policy)]);
    t.seed_snapshots("hackerone/acme");
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "X",
        "--asset",
        "api.acme.com",
    ]);
    let lines = vec![
        req_line(json!(1), "tools/list", json!({})),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "run_gate", "arguments": {"program": "acme", "assetFrom": "finding:hackerone/acme/x"}}),
        ),
    ];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    let tools = responses[0]["result"]["tools"]
        .as_array()
        .expect("tools array");
    let gate = tool_by_name(tools, "run_gate");
    assert_eq!(
        gate["inputSchema"]["properties"]["assetFrom"]["type"],
        json!("string")
    );
    assert!(
        gate["inputSchema"]["properties"]["assetFrom"]["description"]
            .as_str()
            .unwrap()
            .contains("finding:<ref>"),
        "the assetFrom form is documented"
    );
    assert!(responses[1].get("error").is_none(), "{}", responses[1]);
    assert_eq!(responses[1]["result"]["isError"], json!(false));
    let text = responses[1]["result"]["content"][0]["text"]
        .as_str()
        .expect("gate text");
    let payload: Value = serde_json::from_str(text).expect("gate JSON");
    assert_eq!(payload["result"], "PASS");
    assert_eq!(payload["asset"], "api.acme.com");
}

#[test]
fn mcp_policy_show_returns_policy_body() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    let directory = t.root.join("programs/hackerone/acme");
    let body = "# Acme policy\n\nOnly test api.acme.com.\n";
    let fetched_at = utc_now();
    let sha = policy_text_sha256("# Acme policy\n\nOnly test api.acme.com.");
    t.write_text(
        &directory.join("policy.md"),
        &format!(
            "---\nsource: test\nfetched_at: {}\nsha256: {}\n---\n\n{}",
            fetched_at, sha, body
        ),
    );
    let policy = json!({"fetched_at": fetched_at, "source": "test", "sha256": sha});
    t.zb_ok(&["program", "set", "acme", &format!("policy={}", policy)]);
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "get_record", "arguments": {"kind": "policy", "ref": "acme"}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let text = responses[0]["result"]["content"][0]["text"]
        .as_str()
        .expect("policy text");
    let expected = format!(
        "path: {}\nsource: test\nfetched_at: {}\nsha256: {}\n\n{}\n",
        directory.join("policy.md").display(),
        fetched_at,
        sha,
        "# Acme policy\n\nOnly test api.acme.com."
    );
    assert_eq!(text, expected, "metadata followed by the exact policy body");
    assert!(
        !text.contains("---"),
        "front matter is not echoed: {}",
        text
    );
}

#[test]
fn mcp_write_tool_then_cli_read_roundtrip() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "add_platform", "arguments": {"id": "hackerone", "name": "HackerOne", "url": "https://hackerone.com"}}),
    )];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let shown = t.zb_ok(&["platform", "show", "hackerone"]);
    assert!(
        shown.contains("HackerOne"),
        "CLI show after MCP write: {}",
        shown
    );
}

#[test]
fn mcp_unknown_notification_gets_no_response() {
    let t = T::new();
    t.init();
    let lines = vec![
        json!({"jsonrpc": "2.0", "method": "notifications/unknown-thing", "params": {}})
            .to_string(),
        req_line(json!(2), "ping", json!({})),
    ];
    let (code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0);
    assert_eq!(responses.len(), 1, "only ping responds: {:?}", responses);
    assert_eq!(responses[0]["id"], json!(2));
}
#[test]
fn mcp_invalid_ids_rejected_without_executing_tools() {
    let t = T::new();
    t.init();
    let evil_call = |id: Value| {
        req_line(
            id,
            "tools/call",
            json!({"name": "add_platform", "arguments": {"id": "evilplat", "name": "Evil"}}),
        )
    };
    let lines = vec![
        json!({"jsonrpc": "2.0", "method": "ping", "params": {}}).to_string(),
        evil_call(json!(true)),
        evil_call(json!(1.5)),
        evil_call(Value::Null),
        evil_call(json!({"x": 1})),
        evil_call(json!([1])),
    ];
    let (code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0);
    assert_eq!(responses.len(), 6, "responses: {:?}", responses);
    for response in &responses {
        assert_eq!(response["id"], Value::Null, "response: {}", response);
        assert_eq!(
            response["error"]["code"],
            json!(-32600),
            "response: {}",
            response
        );
    }
    assert!(
        !t.root.join("platforms/evilplat.json").exists(),
        "invalid-id write must not execute"
    );
}

#[test]
fn mcp_ledger_search_findings_returns_finding_hit() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "needle title bug",
    ]);
    let lines = vec![
        req_line(json!(1), "tools/list", json!({})),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "search_records", "arguments": {"query": "needle"}}),
        ),
    ];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    let tools = responses[0]["result"]["tools"]
        .as_array()
        .expect("tools array");
    let search = tool_by_name(tools, "search_records");
    assert_eq!(
        search["inputSchema"]["properties"]["scope"]["enum"],
        json!(["prior", "ledger", "findings", "reports"])
    );
    assert!(responses[1].get("error").is_none(), "{}", responses[1]);
    assert_eq!(responses[1]["result"]["isError"], json!(false));
    let text = responses[1]["result"]["content"][0]["text"]
        .as_str()
        .expect("search text");
    let payload: Value = serde_json::from_str(text).expect("search JSON");
    assert_eq!(payload["total"], json!(1), "{}", payload);
    let hits = payload["items"].as_array().expect("hits array");
    assert_eq!(hits.len(), 1, "{:?}", payload);
    assert_eq!(hits[0]["kind"], "finding");
    assert_eq!(hits[0]["ref"], "hackerone/org-alpha/x");
    assert_eq!(hits[0]["fields"], json!(["title"]));
}

#[test]
fn mcp_root_token_values_rejected_and_pinned_store_wins() {
    let t = T::new();
    t.init();
    let evil = t.tmp.join("evil-store");
    let evil_root = format!("--root={}", evil.display());
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "add_platform", "arguments": {"id": evil_root, "name": "Evil"}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "search_records", "arguments": {"query": evil_root}}),
        ),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "set_config", "arguments": {"set": [evil_root]}}),
        ),
        req_line(
            json!(4),
            "tools/call",
            json!({"name": "add_platform", "arguments": {"id": "goodplat", "name": "Good"}}),
        ),
    ];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(responses.len(), 4, "responses: {:?}", responses);
    for response in &responses[..3] {
        assert_eq!(
            response["error"]["code"],
            json!(-32602),
            "response: {}",
            response
        );
    }
    assert_eq!(
        responses[3]["result"]["isError"],
        json!(false),
        "{}",
        responses[3]
    );
    assert!(
        t.record_exists(&t.root.join("platforms/goodplat.json")),
        "benign call writes to the pinned store"
    );
    assert!(
        !evil.join("store.db").exists(),
        "injected --root store must not be created"
    );
}

#[test]
fn mcp_leading_dash_positional_rejected_option_value_allowed() {
    let t = T::new();
    t.init();
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "search_records", "arguments": {"query": "--help"}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "get_record", "arguments": {"kind": "platform", "ref": "-h"}}),
        ),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "add_program", "arguments": {"ref": "hackerone/dashx", "name": "-h"}}),
        ),
    ];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert_eq!(
        responses[0]["error"]["code"],
        json!(-32602),
        "{}",
        responses[0]
    );
    assert_eq!(
        responses[1]["error"]["code"],
        json!(-32602),
        "{}",
        responses[1]
    );
    assert_eq!(
        responses[2]["result"]["isError"],
        json!(false),
        "{}",
        responses[2]
    );
    let shown = t.zb_ok(&["program", "show", "dashx"]);
    assert!(
        shown.contains("\"-h\""),
        "option value kept verbatim: {}",
        shown
    );
}

#[test]
fn mcp_success_stderr_warning_surfaces_in_result_text() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    // A regular file where .git belongs makes the auto git-init inside
    // finding new fail softly: finding is created, warning goes to stderr.
    let dir = t.root.join("findings/hackerone/acme/warnx");
    std::fs::create_dir_all(&dir).expect("pre-create finding dir");
    std::fs::write(dir.join(".git"), "").expect("plant fake .git file");
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "create_finding", "arguments": {"path": "hackerone/acme/warnx", "title": "Warn"}}),
    )];
    let (_code, responses, _stderr) = run_mcp(&t, &lines);
    assert!(responses[0].get("error").is_none(), "{}", responses[0]);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "warning path exits 0: {}",
        responses[0]
    );
    let blocks = responses[0]["result"]["content"]
        .as_array()
        .expect("content blocks");
    let text = blocks
        .last()
        .and_then(|block| block["text"].as_str())
        .expect("warning text");
    assert!(
        text.starts_with("[stderr]") && text.contains("warning:") && text.contains("commit_finding"),
        "stderr warning must reach the result under a [stderr] heading: {}",
        text
    );
}

#[test]
fn mcp_live_session_flushes_before_eof() {
    use std::io::BufRead;
    let t = T::new();
    t.init();
    let mut cmd = Command::new(zb_bin());
    cmd.args(["--root", &t.root.display().to_string(), "mcp"]);
    cmd.args(["--toolsets", "all"]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn live zb mcp");
    let stdout = child.stdout.take().expect("child stdout");
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.send(line.clone()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let mut stdin = child.stdin.take().expect("child stdin");
    let read_response = |label: &str| -> Value {
        let line = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("timed out waiting for live response: {}", label));
        serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("live line is not JSON: {} ({})", line, e))
    };
    writeln!(stdin, "{}", req_line(json!(1), "initialize", json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}))).expect("write initialize");
    stdin.flush().expect("flush initialize");
    let init = read_response("initialize");
    assert_eq!(init["id"], json!(1));
    assert_eq!(init["result"]["protocolVersion"], json!("2025-11-25"));
    stdin
        .write_all(&[0xff, 0xfe, b'\n'])
        .expect("write bad utf8");
    stdin.flush().expect("flush bad utf8");
    let bad = read_response("invalid utf8");
    assert_eq!(bad["id"], Value::Null);
    assert_eq!(bad["error"]["code"], json!(-32700), "{}", bad);
    writeln!(stdin, "{}", req_line(json!(2), "tools/list", json!({}))).expect("write tools/list");
    stdin.flush().expect("flush tools/list");
    let list = read_response("tools/list");
    assert_eq!(list["id"], json!(2));
    assert_eq!(list["result"]["tools"].as_array().expect("tools").len(), 51);
    writeln!(
        stdin,
        "{}",
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "add_platform", "arguments": {"id": "liveone", "name": "LiveOne"}})
        )
    )
    .expect("write platform_add");
    stdin.flush().expect("flush platform_add");
    let added = read_response("platform_add");
    assert_eq!(added["id"], json!(3));
    assert_eq!(added["result"]["isError"], json!(false), "{}", added);
    writeln!(stdin, "{}", req_line(json!(4), "ping", json!({}))).expect("write ping");
    stdin.flush().expect("flush ping");
    let ping = read_response("ping");
    assert_eq!(ping["id"], json!(4));
    assert_eq!(ping["result"], json!({}));
    drop(stdin);
    let status = child.wait().expect("wait live zb mcp");
    assert!(status.success(), "live server exit {:?}", status.code());
    assert!(t.record_exists(&t.root.join("platforms/liveone.json")));
}

fn call_text(response: &Value) -> String {
    response["result"]["content"][0]["text"]
        .as_str()
        .expect("call text")
        .to_string()
}

#[test]
fn mcp_path_selector_returns_store_relative_identity_without_newline() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    // The row survives without its artifact directory on this host.
    std::fs::remove_dir_all(t.root.join("findings/hackerone/acme/x")).unwrap();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "get_path", "arguments": {"finding": "hackerone/acme/x"}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(responses.len(), 1, "{}", stderr);
    assert_eq!(responses[0]["result"]["isError"], json!(false));
    assert_eq!(call_text(&responses[0]), "findings/hackerone/acme/x");
}

#[test]
fn mcp_cvss_score_call() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "score_cvss", "arguments": {"vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H"}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let payload: Value = serde_json::from_str(&call_text(&responses[0])).expect("cvss JSON");
    assert_eq!(payload["score"], json!(8.8));
    assert_eq!(payload["severity"], json!("high"));
    assert_eq!(payload["version"], json!("3.1"));
}

#[test]
fn mcp_finding_attach_call_idempotent() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let source = directory.join(".scratch/evidence/run.txt");
    t.write_text(&source, "run output\n");
    let source_arg = source.display().to_string();
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "update_finding", "arguments": {"ref": "x", "attach": [source_arg.clone()]}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "update_finding", "arguments": {"ref": "x", "attach": [source_arg]}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    assert_eq!(
        responses[1]["result"]["isError"],
        json!(false),
        "{}",
        responses[1]
    );
    let link = directory.join("attachments/run.txt");
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        std::path::PathBuf::from("../.scratch/evidence/run.txt")
    );
}

#[test]
fn mcp_attach_file_links_only_the_findings_own_files() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let own = directory.join(".scratch/video/final.mp4");
    t.write_text(&own, "take\n");
    let outside = t.tmp.join("elsewhere.txt");
    t.write_text(&outside, "not this finding's\n");
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "attach_file", "arguments": {"ref": "x", "files": [own.display().to_string()]}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "attach_file", "arguments": {"ref": "x", "files": [outside.display().to_string()]}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    assert_eq!(
        responses[1]["result"]["isError"],
        json!(true),
        "{}",
        responses[1]
    );
    assert!(directory
        .join("attachments/final.mp4")
        .symlink_metadata()
        .is_ok());
    assert!(directory
        .join("attachments/elsewhere.txt")
        .symlink_metadata()
        .is_err());
}

#[test]
fn mcp_finding_list_report_id_flags() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/with-id",
        "--title",
        "With",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/no-id",
        "--title",
        "Without",
    ]);
    t.zb_ok(&["finding", "set", "with-id", "report_id=example-report-1"]);
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "list_findings", "arguments": {"withReportId": true}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "list_findings", "arguments": {"withoutReportId": true}}),
        ),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "list_findings", "arguments": {"withReportId": true, "withoutReportId": true}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let with_ids: Value = serde_json::from_str(&call_text(&responses[0])).expect("with list JSON");
    assert_eq!(with_ids["total"], json!(1));
    assert_eq!(with_ids["items"][0]["id"], json!("with-id"));
    assert_eq!(
        responses[1]["result"]["isError"],
        json!(false),
        "{}",
        responses[1]
    );
    let without_ids: Value =
        serde_json::from_str(&call_text(&responses[1])).expect("without list JSON");
    assert_eq!(without_ids["total"], json!(1));
    assert_eq!(without_ids["items"][0]["id"], json!("no-id"));
    assert_eq!(
        responses[2]["result"]["isError"],
        json!(true),
        "{}",
        responses[2]
    );
    assert!(
        call_text(&responses[2]).contains("--with-report-id"),
        "{}",
        responses[2]
    );
}

#[test]
fn mcp_finding_cvss_set_and_show_derived() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "update_finding", "arguments": {"ref": "x", "set": ["severity_type=cvss-3.1", "cvss_vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H"]}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "get_record", "arguments": {"kind": "finding", "ref": "x"}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    assert_eq!(
        responses[1]["result"]["isError"],
        json!(false),
        "{}",
        responses[1]
    );
    let shown: Value = serde_json::from_str(&call_text(&responses[1])).expect("show JSON");
    assert_eq!(shown["severity_type"], json!("cvss-3.1"));
    assert_eq!(shown["severity_score"], json!(8.8));
    assert_eq!(shown["severity_band"], json!("high"));
}

#[test]
fn mcp_finding_show_includes_report_body() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.zb_ok(&[
        "report",
        "set",
        "x",
        "--target",
        "api.acme.com",
        "--component",
        "token service",
        "--entry-point",
        "GET /token",
        "--sink",
        "session serializer",
        "--root-cause",
        "missing ownership check",
        "--cwe",
        "CWE-200",
        "--impact",
        "session tokens exposed",
        "--prerequisites",
        "network access",
    ]);
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "get_record", "arguments": {"kind": "finding", "ref": "x"}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let shown: Value = serde_json::from_str(&call_text(&responses[0])).expect("show JSON");
    assert!(
        shown["report_body"]
            .as_str()
            .unwrap_or("")
            .contains("missing ownership check"),
        "report_body through MCP: {}",
        shown
    );
}
#[test]
fn mcp_stage_tools_drive_writes_and_check_clean() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"max_severity\":\"critical\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "Acme API leaks session tokens",
        "--asset",
        "api.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        "cvss_vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    ]);
    let dir = t.root.join("findings/hackerone/acme/x");
    let form = "---\nplatform: hackerone\ntarget: api.acme.com\nasset: api.acme.com\nweakness: Information Disclosure\ncwe: CWE-200 (Exposure of Sensitive Information)\nseverity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)\ntitle: Acme API leaks session tokens to unauthenticated callers\n---\n\n## Summary\n\nAn unauthenticated attacker can read session tokens from the public Acme token endpoint.\n\n## Description\n\nThe token handler builds the response from the session record without checking that the caller owns that session.\n\n## Steps to reproduce\n\n1. Request the token endpoint without credentials.\n\n```bash\ncurl -s https://api.acme.com/token\n# expected: 401 with no token in the body\n# actual: 200 with a session token in the body\n```\n\n2. Negative control: the same request for a public identifier that has no session.\n\n```bash\ncurl -s https://api.acme.com/public\n# expected: 401 with no token in the body\n# actual: 401 with no token in the body\n```\n\n## Suggested fix\n\nReject unauthenticated requests in the token handler before serializing the session.\n\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n";
    t.write_text(&dir.join("FORM.md"), form);
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    let sections = json!({
        "scope": "Scope text.", "rules_sources_hashes": "Rules text.", "steps": "Steps text.",
        "observed_output": "Observed text.", "negative_control": "Negative text.",
        "fresh_rerun": "Rerun text.", "hashes": "Hashes text.", "residual_risk": "Risk text.",
        "compliance_statement": "Statement text."
    });
    let checklist: Vec<Value> = (1..=7)
        .map(|n| json!({"n": n, "status": "pass", "evidence": "evidence text"}))
        .collect();
    t.write_text(&t.tmp.join("sections.json"), &sections.to_string());
    t.write_text(
        &t.tmp.join("checklist.json"),
        &Value::Array(checklist).to_string(),
    );
    let call = |id: i64, name: &str, arguments: Value| {
        req_line(
            json!(id),
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
    };
    let lines = vec![
        call(1, "commit_finding", json!({"ref": "x", "kind": "form"})),
        call(
            2,
            "set_compliance",
            json!({"ref": "x", "n": 1, "status": "PASS", "evidence": "scope row", "checkedAt": "2026-01-01", "verdict": "No rule violation found"}),
        ),
        call(
            3,
            "set_poc",
            json!({"ref": "x", "part": "record", "tier": "A", "verdict": "PASS", "versionDigest": "acme-api 1.2.3", "sectionsFile": t.tmp.join("sections.json").display().to_string(), "checklistFile": t.tmp.join("checklist.json").display().to_string()}),
        ),
        call(4, "render_stages", json!({"ref": "x"})),
        call(5, "check_finding", json!({"ref": "x"})),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(responses.len(), 5);
    for (i, response) in responses.iter().enumerate() {
        assert_eq!(
            response["result"]["isError"],
            json!(false),
            "call {} must succeed: {}",
            i + 1,
            serde_json::to_string(response).unwrap()
        );
    }
    for view in ["10_HUNTER_COMPLIANCE.md", "30_POC.md", "30_POC_RECEIPT.md"] {
        assert!(
            dir.join(".scratch/stages").join(view).is_file(),
            "generated view {} exists",
            view
        );
    }
}

#[test]
fn mcp_gc_plan_is_read_only_twin() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "plan_gc", "arguments": {"minBytes": 1, "retentionDays": 0}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    let call = &responses[0]["result"];
    assert_eq!(call["isError"], json!(false), "{}", call);
    let text = call["content"][0]["text"].as_str().expect("call text");
    let plan: Value = serde_json::from_str(text).expect("gc plan JSON text");
    assert_eq!(plan["retention_days"], json!(0));
    assert!(plan["duplicates"].is_array());
    assert!(plan["sweep_candidates"].is_array());
    assert!(plan["clone_groups"].is_array());
}

#[test]
fn mcp_query_tools_call_stats_search_and_schema() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "Needle cache poison",
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity_type=cvss-3.1",
        "cvss_vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    ]);
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "get_finding_stats", "arguments": {"groupBy": "severity"}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "search_records", "arguments": {"query": "needle", "scope": "findings"}}),
        ),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "get_record", "arguments": {"kind": "schema", "ref": "finding"}}),
        ),
        req_line(
            json!(4),
            "tools/call",
            json!({"name": "get_record", "arguments": {"kind": "schema"}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    for response in &responses {
        assert!(response.get("error").is_none(), "{}", response);
        assert_eq!(response["result"]["isError"], json!(false), "{}", response);
    }
    let stats: Value = serde_json::from_str(&call_text(&responses[0])).expect("stats JSON");
    assert_eq!(stats["group_by"], json!("severity"));
    assert_eq!(stats["total"], json!(1));
    assert_eq!(stats["buckets"][0]["severity"], json!("high"));
    assert_eq!(stats["buckets"][0]["count"], json!(1));
    let found: Value = serde_json::from_str(&call_text(&responses[1])).expect("search JSON");
    assert_eq!(found["items"][0]["ref"], json!("hackerone/acme/x"));
    let finding: Value = serde_json::from_str(&call_text(&responses[2])).expect("schema JSON");
    assert_eq!(finding["$id"], json!("zb:finding"));
    let all: Value = serde_json::from_str(&call_text(&responses[3])).expect("schema JSON");
    let keys: Vec<&String> = all.as_object().expect("schema object").keys().collect();
    assert_eq!(keys, ["finding", "program", "price-resolution"]);
}

#[test]
fn mcp_search_records_pages_trimmed_hits() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    for n in 1..=11 {
        t.zb_ok(&[
            "finding",
            "new",
            &format!("hackerone/acme/f{:02}", n),
            "--title",
            &format!("Needle cache poison {}", n),
        ]);
    }
    let search = |id: i64, arguments: Value| {
        req_line(
            json!(id),
            "tools/call",
            json!({"name": "search_records", "arguments": arguments}),
        )
    };
    let lines = vec![
        search(1, json!({"query": "needle", "scope": "findings", "limit": 10})),
        search(
            2,
            json!({"query": "needle", "scope": "findings", "limit": 2, "offset": 10}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    let pages: Vec<Value> = responses
        .iter()
        .map(|response| {
            assert_eq!(response["result"]["isError"], json!(false), "{}", response);
            serde_json::from_str(&call_text(response)).expect("search JSON")
        })
        .collect();
    assert_eq!(pages[0]["total"], json!(11));
    assert_eq!(pages[0]["items"].as_array().unwrap().len(), 10);
    assert_eq!(pages[0]["next_offset"], json!(10));
    let hit = &pages[0]["items"][0];
    assert_eq!(hit["kind"], json!("finding"));
    assert_eq!(hit["ref"], json!("hackerone/acme/f01"));
    assert_eq!(hit["fields"], json!(["title"]));
    assert_eq!(hit["record"]["title"], json!("Needle cache poison 1"));
    assert_eq!(hit["record"]["state"], json!("provisional"));
    assert!(hit["record"].get("created_at").is_none(), "trimmed: {}", hit);
    assert_eq!(pages[1]["items"].as_array().unwrap().len(), 1);
    assert!(pages[1].get("next_offset").is_none(), "{}", pages[1]);
}

#[test]
fn mcp_agent_status_upserts_presence() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "report_presence", "arguments": {
            "agent": "hunter-a",
            "machine": "machine-a",
            "session": "session-a",
            "project": "project-a",
            "state": "busy"
        }}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    let call = &responses[0]["result"];
    assert_eq!(call["isError"], json!(false), "{}", call);
    let record: Value = serde_json::from_str(&call_text(&responses[0]))
        .expect("report_presence returns the stored record as JSON");
    assert_eq!(record["agent"], json!("hunter-a"));
    assert_eq!(record["machine"], json!("machine-a"));
    assert_eq!(record["state"], json!("busy"));
    let data: String = t
        .db()
        .query_row(
            "SELECT data FROM agent_presence WHERE agent = 'hunter-a'",
            [],
            |row| row.get(0),
        )
        .expect("presence row written through MCP");
    let stored: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(stored, record);
}

#[test]
fn mcp_agent_status_requires_agent() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "report_presence", "arguments": {"state": "busy"}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    let call = &responses[0]["result"];
    assert_eq!(call["isError"], json!(true), "{}", call);
    assert!(call_text(&responses[0]).contains("agent, machine"), "{}", call);
    let rows: i64 = t
        .db()
        .query_row("SELECT COUNT(*) FROM agent_presence", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0, "a rejected report writes nothing");
}

#[test]
fn mcp_agent_status_requires_machine() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "report_presence", "arguments": {"agent": "hunter-a", "state": "busy"}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    let call = &responses[0]["result"];
    assert_eq!(call["isError"], json!(true), "{}", call);
    assert!(call_text(&responses[0]).contains("machine"), "{}", call);
    let rows: i64 = t
        .db()
        .query_row("SELECT COUNT(*) FROM agent_presence", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0, "a rejected report writes nothing");
}

#[test]
fn mcp_apps_resources_and_finding_review_tool() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "payout.rows=[{\"name\":\"Core\",\"use_range\":false,\"low\":100,\"medium\":500,\"high\":2000,\"critical\":5000}]",
        "scope=[{\"asset\":\"api.acme.com\",\"bounty\":true,\"submission\":true,\"payout_row\":\"Core\"}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "Cache poison",
        "--state",
        "reportable",
        "--asset",
        "api.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "x",
        "severity.type=cvss",
        "severity.version=\"3.1\"",
        "severity.vector=CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/y",
        "--title",
        "Other bug",
        "--state",
        "verified",
    ]);
    let lines = vec![
        req_line(
            json!(1),
            "initialize",
            json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}),
        ),
        req_line(json!(2), "tools/list", json!({})),
        req_line(json!(3), "resources/list", json!({})),
        req_line(json!(4), "resources/templates/list", json!({})),
        req_line(
            json!(5),
            "resources/read",
            json!({"uri": "ui://zubug/finding-review.html"}),
        ),
        req_line(
            json!(6),
            "resources/read",
            json!({"uri": "ui://zubug/missing.html"}),
        ),
        req_line(
            json!(7),
            "tools/call",
            json!({"name": "review_findings", "arguments": {"query": "cache", "limit": 1}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(responses.len(), 7, "{}", stderr);

    assert!(
        responses[0]["result"]["capabilities"]["resources"].is_object(),
        "{}",
        responses[0]
    );

    let tools = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    let review = tool_by_name(tools, "review_findings");
    assert_eq!(
        review["_meta"]["ui"]["resourceUri"],
        json!("ui://zubug/finding-review.html")
    );
    assert_eq!(review["annotations"]["readOnlyHint"], json!(true));
    assert!(review.get("title").is_none());
    assert!(review.get("outputSchema").is_none());

    let resources = responses[2]["result"]["resources"]
        .as_array()
        .expect("resources array");
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0]["uri"], json!("ui://zubug/finding-review.html"));
    assert_eq!(
        resources[0]["mimeType"],
        json!("text/html;profile=mcp-app")
    );
    assert!(!resources[0]["name"].as_str().unwrap_or("").is_empty());
    assert!(!resources[0]["description"].as_str().unwrap_or("").is_empty());
    assert_eq!(responses[3]["result"], json!({"resourceTemplates": []}));

    let contents = responses[4]["result"]["contents"]
        .as_array()
        .expect("contents array");
    assert_eq!(contents.len(), 1);
    assert_eq!(contents[0]["uri"], json!("ui://zubug/finding-review.html"));
    assert_eq!(
        contents[0]["mimeType"],
        json!("text/html;profile=mcp-app")
    );
    let view = contents[0]["text"].as_str().expect("view text");
    assert!(view.contains("ui/initialize"), "bridge inlined");
    assert!(view.contains("zubug-finding-review-view"));
    assert!(!view.contains("{{BRIDGE}}"));

    assert_eq!(
        responses[5]["error"]["code"],
        json!(-32002),
        "{}",
        responses[5]
    );

    let review_result = &responses[6]["result"];
    assert_eq!(review_result["isError"], json!(false), "{}", review_result);
    let structured = &review_result["structuredContent"];
    assert_eq!(structured["query"], json!("cache"));
    assert_eq!(structured["total"], json!(1));
    assert_eq!(structured["shown"], json!(1));
    let items = structured["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    let mut keys: Vec<&str> = item
        .as_object()
        .expect("item object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "priceCurrency",
            "priceHigh",
            "priceLow",
            "priceTier",
            "program",
            "ref",
            "severityLabel",
            "severityScore",
            "state",
            "title",
        ],
        "item keys: {}",
        item
    );
    assert_eq!(item["ref"], json!("x"));
    assert_eq!(item["title"], json!("Cache poison"));
    assert_eq!(item["program"], json!("hackerone/acme"));
    assert_eq!(item["state"], json!("reportable"));
    assert_eq!(item["severityLabel"], json!("high"));
    assert_eq!(item["severityScore"], json!(8.8));
    assert_eq!(item["priceCurrency"], json!("USD"));
    assert_eq!(item["priceLow"], json!(2000));
    assert_eq!(item["priceHigh"], json!(2000));
    assert_eq!(item["priceTier"], json!("Core"));
    assert!(item.get("cwe").is_none());
    assert!(item.get("asset").is_none());
    let text = call_text(&responses[6]);
    assert!(text.contains("[x]"), "{}", text);
    assert!(text.contains("Cache poison"), "{}", text);
    assert!(text.contains("showing 1 of 1"), "{}", text);
}

#[test]
fn mcp_finding_review_cli_error_is_is_error_without_structured_content() {
    let t = T::new();
    // No zb init: the child CLI fails opening the store database.
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "review_findings", "arguments": {}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    let result = &responses[0]["result"];
    assert_eq!(result["isError"], json!(true), "{}", result);
    assert!(
        result.get("structuredContent").is_none(),
        "errors carry no structuredContent: {}",
        result
    );
    assert!(!call_text(&responses[0]).is_empty());
}

#[test]
fn mcp_get_record_price_takes_several_refs() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.zb_ok(&["finding", "new", "hackerone/acme/y", "--title", "Y"]);
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "get_record", "arguments": {"kind": "price", "refs": ["x", "y"]}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "get_record", "arguments": {"kind": "price", "ref": "x"}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let many: Value = serde_json::from_str(&call_text(&responses[0])).unwrap();
    let items = many.as_array().expect("array of prices");
    assert_eq!(items.len(), 2, "{}", many);
    assert_eq!(items[0]["ref"], json!("x"));
    assert_eq!(items[1]["ref"], json!("y"));
    assert_eq!(
        responses[1]["result"]["isError"],
        json!(false),
        "{}",
        responses[1]
    );
    let one: Value = serde_json::from_str(&call_text(&responses[1])).unwrap();
    assert!(one.is_object(), "{}", one);
    assert!(
        one.get("ref").is_none(),
        "single ref keeps the old shape: {}",
        one
    );
}

#[test]
fn mcp_add_ledger_entry_accepts_raw_json() {
    let t = T::new();
    t.init();
    let lines = vec![req_line(
        json!(1),
        "tools/call",
        json!({"name": "add_ledger_entry", "arguments": {"target": "acme/api", "verdict": "rejected", "extra": "{\"custom_field\":\"kept\",\"score\":7}"}}),
    )];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    assert_eq!(
        responses[0]["result"]["isError"],
        json!(false),
        "{}",
        responses[0]
    );
    let found = t.zb_ok(&["ledger", "search", "kept", "--json"]);
    let records: Value = serde_json::from_str(&found).unwrap();
    let items = records.as_array().expect("ledger records");
    assert_eq!(items.len(), 1, "{}", found);
    assert_eq!(items[0]["custom_field"], json!("kept"));
    assert_eq!(items[0]["score"], json!(7));
}

#[test]
fn mcp_attach_file_and_update_finding_accept_own_files_and_in_finding() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let outside = t.tmp.join("outside.txt");
    t.write_text(&outside, "outside\n");
    let outside2 = t.tmp.join("outside2.txt");
    t.write_text(&outside2, "outside2\n");
    t.write_text(&directory.join("relative.txt"), "relative\n");
    t.write_text(&directory.join("relative2.txt"), "relative2\n");
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "attach_file", "arguments": {"ref": "x", "files": [outside.display().to_string()], "ownFiles": false}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "attach_file", "arguments": {"ref": "x", "files": ["relative.txt"], "inFinding": true}}),
        ),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "update_finding", "arguments": {"ref": "x", "attach": [outside2.display().to_string()], "ownFiles": false}}),
        ),
        req_line(
            json!(4),
            "tools/call",
            json!({"name": "update_finding", "arguments": {"ref": "x", "attach": ["relative2.txt"], "inFinding": true}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    for (i, response) in responses.iter().enumerate() {
        assert_eq!(
            response["result"]["isError"],
            json!(false),
            "call {}: {}",
            i + 1,
            response
        );
    }
    for name in [
        "outside.txt",
        "relative.txt",
        "outside2.txt",
        "relative2.txt",
    ] {
        assert!(
            directory
                .join("attachments")
                .join(name)
                .symlink_metadata()
                .is_ok(),
            "{} linked",
            name
        );
    }
}

#[test]
fn mcp_set_poc_and_set_video_accept_in_finding() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "X",
        "--asset",
        "api.acme.com",
    ]);
    let directory = t.root.join("findings/hackerone/acme/x");
    let sections = json!({
        "scope": "Scope text.", "rules_sources_hashes": "Rules text.", "steps": "Steps text.",
        "observed_output": "Observed text.", "negative_control": "Negative text.",
        "fresh_rerun": "Rerun text.", "hashes": "Hashes text.", "residual_risk": "Risk text.",
        "compliance_statement": "Statement text."
    });
    let checklist: Vec<Value> = (1..=7)
        .map(|n| json!({"n": n, "status": "pass", "evidence": "evidence text"}))
        .collect();
    t.write_text(&directory.join("sections.json"), &sections.to_string());
    t.write_text(
        &directory.join("checklist.json"),
        &Value::Array(checklist).to_string(),
    );
    t.write_text(&directory.join("steps.txt"), "Steps from a file.\n");
    t.write_text(
        &directory.join("FORM.md"),
        "---\nplatform: hackerone\ntarget: api.acme.com\nasset: api.acme.com\nweakness: Information Disclosure\ncwe: CWE-200 (Exposure of Sensitive Information)\nseverity: High; 8.8 (CVSS 3.1 CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H)\ntitle: Acme API leaks session tokens to unauthenticated callers\n---\n\n## Summary\n\nAn unauthenticated attacker can read session tokens from the public Acme token endpoint.\n\n## Description\n\nThe token handler builds the response from the session record without checking that the caller owns that session.\n\n## Steps to reproduce\n\n1. Request the token endpoint without credentials.\n\n```bash\ncurl -s https://api.acme.com/token\n# expected: 401 with no token in the body\n# actual: 200 with a session token in the body\n```\n\n2. Negative control: the same request for a public identifier that has no session.\n\n```bash\ncurl -s https://api.acme.com/public\n# expected: 401 with no token in the body\n# actual: 401 with no token in the body\n```\n\n## Suggested fix\n\nReject unauthenticated requests in the token handler before serializing the session.\n\n## Impact\n\n- Session tokens are exposed to unauthenticated callers.\n",
    );
    let video = json!({
        "panes": [
            {"name": "attacker", "role": "attacker", "account": "attacker", "position": "left", "shows": "attacker shell", "command": "bash --noprofile --rcfile {rc} -i"},
            {"name": "victim", "role": "victim", "account": "victim", "position": "right", "shows": "victim shell", "command": "bash --noprofile --rcfile {rc} -i"}
        ],
        "cases": [
            {"name": "case 1", "capability": "read a session token", "on_camera_events": ["run attacker curl -s https://api.acme.com/token", "pause 3"], "readback": "token visible for 3 s"}
        ],
        "off_camera_setup": [{"pane": "victim", "command": "cd /srv/lab"}],
        "boundary_step": "run attacker curl -s https://api.acme.com/token",
        "props": [],
        "scripted_exceptions": [],
        "disclosures": ["Scripted input (zb video record)."],
        "duration_s": null,
        "frame_count": null
    });
    t.write_text(&directory.join("video.json"), &video.to_string());
    let lines = vec![
        req_line(
            json!(1),
            "tools/call",
            json!({"name": "set_poc", "arguments": {"ref": "x", "part": "record", "tier": "A", "verdict": "PASS", "versionDigest": "acme-api 1.2.3", "sectionsFile": "sections.json", "checklistFile": "checklist.json", "inFinding": true}}),
        ),
        req_line(
            json!(2),
            "tools/call",
            json!({"name": "set_poc", "arguments": {"ref": "x", "part": "section", "section": "steps", "file": "steps.txt", "inFinding": true}}),
        ),
        req_line(
            json!(3),
            "tools/call",
            json!({"name": "set_video", "arguments": {"ref": "x", "fromFile": "video.json", "inFinding": true}}),
        ),
    ];
    let (code, responses, stderr) = run_mcp(&t, &lines);
    assert_eq!(code, 0, "stderr: {}", stderr);
    for (i, response) in responses.iter().enumerate() {
        assert_eq!(
            response["result"]["isError"],
            json!(false),
            "call {}: {}",
            i + 1,
            response
        );
    }
    let shown = t.zb_ok(&["finding", "show", "x"]);
    assert!(shown.contains("Steps from a file."), "{}", shown);
}
