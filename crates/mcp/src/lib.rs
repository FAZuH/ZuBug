use serde_json::json;
use serde_json::Value;

mod ops;
mod shape;
mod tools;

pub use tools::is_write_tool;
pub use tools::Scope;
pub use tools::Toolset;

pub const CLI_LEAVES: &[&[&str]] = &[
    &["init"],
    &["path"],
    &["platform", "add"],
    &["platform", "show"],
    &["platform", "list"],
    &["vendor", "add"],
    &["vendor", "show"],
    &["vendor", "set"],
    &["vendor", "list"],
    &["program", "add"],
    &["program", "show"],
    &["program", "set"],
    &["program", "list"],
    &["program", "repo-check"],
    &["hunt", "add"],
    &["hunt", "show"],
    &["hunt", "set"],
    &["hunt", "link"],
    &["hunt", "list"],
    &["finding", "new"],
    &["finding", "show"],
    &["finding", "artifact", "list"],
    &["finding", "artifact", "show"],
    &["finding", "git-init"],
    &["finding", "commit"],
    &["finding", "remote"],
    &["finding", "set"],
    &["finding", "attach"],
    &["finding", "video-check"],
    &["finding", "notify-check"],
    &["finding", "notify-record"],
    &["video", "set"],
    &["video", "record"],
    &["video", "frames"],
    &["video", "scan"],
    &["video", "fillcheck"],
    &["finding", "list"],
    &["finding", "review"],
    &["finding", "stats"],
    &["finding", "search"],
    &["finding", "migrate"],
    &["finding", "price"],
    &["ledger", "add"],
    &["ledger", "search"],
    &["policy", "show"],
    &["policy", "fetch"],
    &["snapshot", "save"],
    &["snapshot", "gaps"],
    &["snapshot", "fetch"],
    &["snapshot", "list"],
    &["snapshot", "show"],
    &["gate", "check"],
    &["evidence", "package"],
    &["evidence", "check"],
    &["check", "finding"],
    &["compliance", "set"],
    &["report", "set"],
    &["poc", "set"],
    &["poc", "section"],
    &["poc", "checklist"],
    &["poc", "verdict"],
    &["receipt", "set"],
    &["stages", "generate"],
    &["import", "policies"],
    &["import", "records"],
    &["doctor"],
    &["schema"],
    &["config", "show"],
    &["config", "set"],
    &["status"],
    &["workspace", "show"],
    &["workspace", "check"],
    &["workspace", "move"],
    &["cvss", "score"],
    &["wiki", "status"],
    &["wiki", "init"],
    &["wiki", "pull"],
    &["wiki", "list"],
    &["wiki", "show"],
    &["wiki", "search"],
    &["wiki", "note", "add"],
    &["wiki", "note", "list"],
    &["wiki", "note", "show"],
    &["wiki", "note", "remove"],
    &["mcp", "connect"],
    &["mcp", "proxy"],
    &["serve"],
    &["auth", "login"],
    &["auth", "status"],
    &["auth", "logout"],
    &["auth", "git-credential"],
    &["account", "reset-password"],
    &["gc", "plan"],
    &["gc", "dedup"],
    &["gc", "sweep"],
    &["gc", "register"],
    &["gc", "registry", "list"],
    &["agent", "status"],
    &["agent", "events"],
    &["fleet", "list-machines"],
    &["fleet", "update-machine"],
    &["fleet", "get-budgets"],
    &["fleet", "set-budgets"],
    &["fleet", "list-campaigns"],
    &["fleet", "get-campaign"],
    &["fleet", "create-campaign"],
    &["fleet", "start-campaign"],
    &["fleet", "stop-campaign"],
    &["fleet", "resume-campaign"],
    &["fleet", "list-requests"],
    &["fleet", "decide-request"],
    &["file", "pull"],
    &["file", "push"],
    &["file", "status"],
];

const MCP_PROTOCOL_VERSION: &str = "2025-11-25";
const UI_RESOURCE_URI: &str = "ui://zubug/finding-review.html";
const UI_RESOURCE_MIME: &str = "text/html;profile=mcp-app";
const UI_TEMPLATE: &str = include_str!("../ui/finding-review.html");
const UI_BRIDGE: &str = include_str!("../ui/bridge.js");

fn ui_resource_text() -> String {
    UI_TEMPLATE.replace("{{BRIDGE}}", UI_BRIDGE)
}

pub fn zb_api_capabilities() -> Value {
    json!({
        "protocol": zb_core::PROTOCOL_VERSION,
        "api": zb_core::API_VERSION,
        "min_protocol": zb_core::MIN_SUPPORTED_PROTOCOL,
        "max_protocol": zb_core::MAX_SUPPORTED_PROTOCOL,
    })
}

/// The transport a message arrived on, which decides whether a client may
/// leave `zb_api` out of `initialize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// The client spawned this server, so a generic MCP client that declares
    /// no `zb_api` is served.
    Stdio,
    /// The client reached a running server and must declare `zb_api`.
    Http,
}

fn declared_zb_api(params: Option<&Value>) -> Option<&Value> {
    params
        .and_then(|p| p.get("capabilities"))
        .and_then(|c| c.get("zb_api"))
}

fn client_zb_api(params: Option<&Value>) -> (u32, String) {
    let api = declared_zb_api(params);
    let protocol = api
        .and_then(|a| a.get("protocol"))
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    let api_version = api
        .and_then(|a| a.get("api"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    (protocol, api_version)
}

fn check_client_zb_api(params: Option<&Value>, transport: Transport) -> Result<(), String> {
    if transport == Transport::Stdio && declared_zb_api(params).is_none() {
        return Ok(());
    }
    let (protocol, api) = client_zb_api(params);
    if (zb_core::MIN_SUPPORTED_PROTOCOL..=zb_core::MAX_SUPPORTED_PROTOCOL).contains(&protocol) {
        return Ok(());
    }
    Err(format!(
        "zb api version mismatch: client protocol {}, api {}; server protocol {}, api {}; required protocol range [{}, {}]; upgrade the client (pre-versioning builds report protocol 0)",
        protocol,
        if api.is_empty() { "<absent>" } else { &api },
        zb_core::PROTOCOL_VERSION,
        zb_core::API_VERSION,
        zb_core::MIN_SUPPORTED_PROTOCOL,
        zb_core::MAX_SUPPORTED_PROTOCOL
    ))
}

/// Outcome of one executor run: exit code plus captured streams.
pub struct ToolOutcome {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs one tool argv as a child process. Implemented by the cli binary
/// (spawn current_exe); zb-mcp owns argv building and the gate-verdict
/// exit mapping (0/2/3) around it.
pub trait ToolExecutor: Send + Sync {
    fn run(&self, tool_name: &str, argv: &[String]) -> Result<ToolOutcome, String>;

    /// Run with a stdin payload. Executors that cannot pass stdin run without.
    fn run_with_input(
        &self,
        tool_name: &str,
        argv: &[String],
        input: Option<&[u8]>,
    ) -> Result<ToolOutcome, String> {
        let _ = input;
        self.run(tool_name, argv)
    }
}

fn resources_list_result(scope: &Scope) -> Value {
    if !scope.has("review_findings") {
        return json!({"resources": []});
    }
    json!({
        "resources": [{
            "uri": UI_RESOURCE_URI,
            "name": "ZuBug findings review",
            "description": "Interactive findings candidate list with Choose & review and Look for more actions backed by the review_findings tool.",
            "mimeType": UI_RESOURCE_MIME,
        }]
    })
}

fn handle_resources_read(params: Option<&Value>, scope: &Scope) -> Result<Value, (i64, String)> {
    let raw_uri = params
        .and_then(|p| p.as_object())
        .and_then(|p| p.get("uri"));
    let uri = match raw_uri {
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
        None => "undefined".to_string(),
    };
    if uri != UI_RESOURCE_URI || !scope.has("review_findings") {
        return Err((-32002, format!("Resource not found: {}", uri)));
    }
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": UI_RESOURCE_MIME,
            "text": ui_resource_text(),
        }]
    }))
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn result_response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn json_text_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn review_band_text(item: &Value) -> String {
    let tier = item
        .get("priceTier")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|t| format!(" ({})", t))
        .unwrap_or_default();
    let low = item.get("priceLow").filter(|v| v.is_number());
    let high = item.get("priceHigh").filter(|v| v.is_number());
    let (Some(lo), Some(hi)) = (low.or(high), high.or(low)) else {
        return format!("unknown{}", tier);
    };
    let currency = item
        .get("priceCurrency")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|c| format!("{} ", c))
        .unwrap_or_default();
    let band = if lo.as_f64() == hi.as_f64() {
        format!("{}{}", currency, lo)
    } else {
        format!("{}{}–{}", currency, lo, hi)
    };
    format!("{}{}", band, tier)
}

fn review_summary_text(payload: &Value) -> String {
    let query = payload.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let total = payload.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
    let shown = payload.get("shown").and_then(|v| v.as_u64()).unwrap_or(0);
    let items = payload
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut lines: Vec<String> = vec![];
    if items.is_empty() {
        lines.push(if query.is_empty() {
            format!("No ZuBug findings candidates ({} ready).", total)
        } else {
            format!(
                "No ZuBug findings candidates match \"{}\" ({} ready).",
                query, total
            )
        });
        return lines.join("\n");
    }
    lines.push(format!(
        "ZuBug findings candidates{}: showing {} of {}.",
        if query.is_empty() {
            String::new()
        } else {
            format!(" for \"{}\"", query)
        },
        shown,
        total
    ));
    for (index, item) in items.iter().enumerate() {
        let severity = match item.get("severityScore").filter(|v| v.is_number()) {
            Some(score) => format!("{} {}", json_text_field(item, "severityLabel"), score),
            None => json_text_field(item, "severityLabel").to_string(),
        };
        lines.push(format!(
            "{}. [{}] {} — {} · {} · severity {} · payout {}",
            index + 1,
            json_text_field(item, "ref"),
            json_text_field(item, "title"),
            json_text_field(item, "program"),
            json_text_field(item, "state"),
            severity,
            review_band_text(item)
        ));
    }
    lines.join("\n")
}

fn valid_request_id(value: Option<&Value>) -> Option<Value> {
    match value {
        Some(v @ Value::String(_)) => Some(v.clone()),
        Some(v @ Value::Number(_)) if v.is_i64() || v.is_u64() => Some(v.clone()),
        _ => None,
    }
}

/// Answer one JSON-RPC message for a connection limited to `scope`.
pub fn handle_value(
    value: Value,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
    scope: &Scope,
    transport: Transport,
) -> Option<Value> {
    let Some(obj) = value.as_object() else {
        return Some(error_response(Value::Null, -32600, "Invalid Request"));
    };
    let method = obj.get("method").and_then(|m| m.as_str());
    if obj.get("jsonrpc") != Some(&json!("2.0")) || method.is_none() {
        let id = valid_request_id(obj.get("id")).unwrap_or(Value::Null);
        return Some(error_response(id, -32600, "Invalid Request"));
    }
    let method = method.unwrap();
    if method.starts_with("notifications/") {
        return None;
    }
    // Only notification methods may omit id. A request method without a
    // string/integer id is invalid and must not execute.
    let Some(id) = valid_request_id(obj.get("id")) else {
        return Some(error_response(Value::Null, -32600, "Invalid Request"));
    };
    match method {
        "initialize" => match check_client_zb_api(obj.get("params"), transport) {
            Ok(()) => Some(result_response(
                id,
                json!({"protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {"tools": {}, "resources": {}, "zb_api": zb_api_capabilities()}, "serverInfo": {"name": "zb", "version": zb_core::API_VERSION}, "instructions": tools::instructions(scope)}),
            )),
            Err(message) => Some(error_response(id, -32602, &message)),
        },
        "ping" => Some(result_response(id, json!({}))),
        "tools/list" => Some(result_response(
            id,
            json!({"tools": tools::tools_json(scope)}),
        )),
        "tools/call" => {
            match tools::handle_call(obj.get("params"), root, executor, scope, transport) {
                Ok(result) => Some(result_response(id, result)),
                Err((code, message)) => Some(error_response(id, code, &message)),
            }
        }
        "resources/list" => Some(result_response(id, resources_list_result(scope))),
        "resources/templates/list" => Some(result_response(id, json!({"resourceTemplates": []}))),
        "resources/read" => match handle_resources_read(obj.get("params"), scope) {
            Ok(result) => Some(result_response(id, result)),
            Err((code, message)) => Some(error_response(id, code, &message)),
        },
        _ => Some(error_response(id, -32601, "Method not found")),
    }
}

fn handle_line(
    line: &str,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
    scope: &Scope,
) -> Option<Value> {
    match serde_json::from_str::<Value>(line) {
        Err(_) => Some(error_response(Value::Null, -32700, "Parse error")),
        Ok(value) => handle_value(value, root, executor, scope, Transport::Stdio),
    }
}

pub fn run_server(root: Option<&str>, executor: &dyn ToolExecutor, scope: &Scope) -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    run_server_io(stdin.lock(), stdout.lock(), root, executor, scope)
}

fn run_server_io<R: std::io::BufRead, W: std::io::Write>(
    mut input: R,
    mut output: W,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
    scope: &Scope,
) -> i32 {
    let mut version_rejected = false;
    let mut initialized = false;
    loop {
        let mut buf: Vec<u8> = vec![];
        match input.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let line = match String::from_utf8(buf) {
            Ok(s) => s,
            Err(_) => {
                let response = error_response(Value::Null, -32700, "Parse error");
                let text = serde_json::to_string(&response).unwrap_or_default();
                if writeln!(output, "{}", text).is_err() || output.flush().is_err() {
                    break;
                }
                continue;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let trimmed = line.trim_end_matches(['\n', '\r']);
        let parsed: Option<Value> = serde_json::from_str(trimmed).ok();
        let method = parsed
            .as_ref()
            .and_then(|v| v.get("method"))
            .and_then(|m| m.as_str())
            .map(|s| s.to_string());
        if version_rejected {
            match method.as_deref() {
                Some("initialize") | None => {}
                Some(m) if m.starts_with("notifications/") => continue,
                Some(_) => {
                    let rid = parsed
                        .as_ref()
                        .and_then(|v| valid_request_id(v.get("id")))
                        .unwrap_or(Value::Null);
                    let response = error_response(
                        rid,
                        -32602,
                        "zb api version negotiation failed; upgrade required",
                    );
                    let text = serde_json::to_string(&response).unwrap_or_default();
                    if writeln!(output, "{}", text).is_err() || output.flush().is_err() {
                        break;
                    }
                    continue;
                }
            }
        } else if !initialized
            && parsed.as_ref().and_then(|v| v.get("jsonrpc")) == Some(&json!("2.0"))
            && parsed
                .as_ref()
                .and_then(|v| valid_request_id(v.get("id")))
                .map(|_| true)
                .unwrap_or(false)
        {
            match method.as_deref() {
                Some("initialize") | None => {}
                Some(m) if m.starts_with("notifications/") => continue,
                Some(m) => {
                    let rid = parsed
                        .as_ref()
                        .and_then(|v| valid_request_id(v.get("id")))
                        .unwrap_or(Value::Null);
                    let response = error_response(
                        rid,
                        -32602,
                        &format!(
                            "zb api version negotiation required: send a version-accepted initialize request before {}; required protocol range [{}, {}], server protocol {}, api {}",
                            m,
                            zb_core::MIN_SUPPORTED_PROTOCOL,
                            zb_core::MAX_SUPPORTED_PROTOCOL,
                            zb_core::PROTOCOL_VERSION,
                            zb_core::API_VERSION
                        ),
                    );
                    let text = serde_json::to_string(&response).unwrap_or_default();
                    if writeln!(output, "{}", text).is_err() || output.flush().is_err() {
                        break;
                    }
                    continue;
                }
            }
        }
        let Some(response) = handle_line(trimmed, root, executor, scope) else {
            continue;
        };
        if method.as_deref() == Some("initialize") {
            version_rejected = response.get("error").is_some();
            initialized = !version_rejected;
        }
        let text = serde_json::to_string(&response).unwrap_or_default();
        if writeln!(output, "{}", text).is_err() {
            break;
        }
        if output.flush().is_err() {
            break;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubExecutor;

    impl ToolExecutor for StubExecutor {
        fn run(&self, _tool_name: &str, _argv: &[String]) -> Result<ToolOutcome, String> {
            Ok(ToolOutcome {
                code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    fn scope() -> Scope {
        Scope::new(Some("all"), false).unwrap()
    }

    fn init_over(transport: Transport, params: Value) -> Value {
        handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params}),
            None,
            &StubExecutor,
            &scope(),
            transport,
        )
        .expect("initialize response")
    }

    #[test]
    fn initialize_matching_zb_api_succeeds() {
        let resp = init_over(
            Transport::Http,
            json!({"capabilities": {"zb_api": zb_api_capabilities()}}),
        );
        assert!(resp.get("error").is_none(), "{}", resp);
        assert_eq!(
            resp["result"]["serverInfo"]["version"],
            json!(zb_core::API_VERSION)
        );
        assert_eq!(
            resp["result"]["capabilities"]["zb_api"]["protocol"],
            json!(1)
        );
        assert_eq!(
            resp["result"]["capabilities"]["zb_api"]["api"],
            json!(zb_core::API_VERSION)
        );
        assert_eq!(
            resp["result"]["capabilities"]["zb_api"]["min_protocol"],
            json!(1)
        );
        assert_eq!(
            resp["result"]["capabilities"]["zb_api"]["max_protocol"],
            json!(1)
        );
        assert_eq!(
            resp["result"]["capabilities"]["resources"],
            json!({}),
            "resources capability is additive and always advertised"
        );
        assert_eq!(resp["result"]["protocolVersion"], json!("2025-11-25"));
    }

    #[test]
    fn http_initialize_absent_zb_api_is_rejected_as_protocol_zero() {
        let resp = init_over(Transport::Http, json!({}));
        let msg = resp["error"]["message"].as_str().expect("error message");
        assert!(msg.contains("client protocol 0"), "{}", msg);
        assert!(msg.contains("server protocol 1"), "{}", msg);
        assert!(
            msg.contains(&format!("api {}", zb_core::API_VERSION)),
            "{}",
            msg
        );
        assert!(msg.contains("[1, 1]"), "{}", msg);
    }

    #[test]
    fn stdio_initialize_absent_zb_api_succeeds() {
        let resp = init_over(Transport::Stdio, json!({"capabilities": {"roots": {}}}));
        assert_eq!(
            resp["result"]["serverInfo"]["name"],
            json!("zb"),
            "{}",
            resp
        );
    }

    #[test]
    fn stdio_initialize_malformed_zb_api_is_rejected() {
        let malformed = [json!(null), json!({}), json!("1"), json!({"protocol": "1"})];
        for zb_api in malformed {
            let resp = init_over(
                Transport::Stdio,
                json!({"capabilities": {"zb_api": zb_api}}),
            );
            assert_eq!(resp["error"]["code"], json!(-32602), "{zb_api}: {resp}");
        }
    }

    #[test]
    fn initialize_protocol_zero_is_rejected() {
        let resp = init_over(
            Transport::Stdio,
            json!({"capabilities": {"zb_api": {"protocol": 0, "api": "0.1.0"}}}),
        );
        let msg = resp["error"]["message"].as_str().expect("error message");
        assert!(msg.contains("client protocol 0"), "{}", msg);
        assert!(msg.contains("api 0.1.0"), "{}", msg);
        assert!(msg.contains("[1, 1]"), "{}", msg);
    }

    #[test]
    fn initialize_protocol_99_is_rejected() {
        let resp = init_over(
            Transport::Stdio,
            json!({"capabilities": {"zb_api": {"protocol": 99, "api": "9.9.9"}}}),
        );
        let msg = resp["error"]["message"].as_str().expect("error message");
        assert!(msg.contains("client protocol 99"), "{}", msg);
        assert!(msg.contains("api 9.9.9"), "{}", msg);
        assert!(msg.contains("server protocol 1"), "{}", msg);
        assert!(msg.contains("[1, 1]"), "{}", msg);
    }

    fn run_stdio(lines: &[String]) -> Vec<Value> {
        let input = std::io::Cursor::new(lines.join("\n") + "\n");
        let mut out: Vec<u8> = Vec::new();
        run_server_io(input, &mut out, None, &StubExecutor, &scope());
        String::from_utf8(out)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("response line is JSON"))
            .collect()
    }

    fn matching_init_line(id: u32) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {"capabilities": {"zb_api": zb_api_capabilities()}}}).to_string()
    }

    #[test]
    fn stdio_first_line_tools_list_before_initialize_is_rejected() {
        let responses = run_stdio(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}).to_string(),
            matching_init_line(2),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}}).to_string(),
        ]);
        assert_eq!(responses.len(), 3, "{responses:?}");
        assert_eq!(
            responses[0]["error"]["code"],
            json!(-32602),
            "{}",
            responses[0]
        );
        let msg = responses[0]["error"]["message"]
            .as_str()
            .expect("error message");
        assert!(msg.contains("negotiation required"), "{}", msg);
        assert!(msg.contains("[1, 1]"), "{}", msg);
        assert!(responses[1].get("error").is_none(), "{}", responses[1]);
        assert!(
            responses[2]["result"]["tools"].is_array(),
            "{}",
            responses[2]
        );
    }

    #[test]
    fn stdio_notifications_before_initialize_are_dropped() {
        let responses = run_stdio(&[
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            matching_init_line(1),
            json!({"jsonrpc": "2.0", "id": 2, "method": "ping", "params": {}}).to_string(),
        ]);
        assert_eq!(responses.len(), 2, "{responses:?}");
        assert!(responses[0].get("error").is_none(), "{}", responses[0]);
        assert!(responses[1].get("error").is_none(), "{}", responses[1]);
    }

    #[test]
    fn stdio_rejected_initialize_poisons_until_successful_retry() {
        let responses = run_stdio(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {"zb_api": {"protocol": 99}}}}).to_string(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}).to_string(),
            matching_init_line(3),
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {}}).to_string(),
        ]);
        assert_eq!(responses.len(), 4, "{responses:?}");
        let rejected = responses[0]["error"]["message"]
            .as_str()
            .expect("mismatch message");
        assert!(rejected.contains("client protocol 99"), "{}", rejected);
        assert_eq!(
            responses[1]["error"]["code"],
            json!(-32602),
            "{}",
            responses[1]
        );
        let poisoned = responses[1]["error"]["message"]
            .as_str()
            .expect("poison message");
        assert!(poisoned.contains("negotiation failed"), "{}", poisoned);
        assert!(responses[2].get("error").is_none(), "{}", responses[2]);
        assert!(
            responses[3]["result"]["tools"].is_array(),
            "{}",
            responses[3]
        );
    }
    struct JsonExecutor {
        code: i32,
        stdout: &'static str,
        stderr: &'static str,
    }

    impl ToolExecutor for JsonExecutor {
        fn run(&self, _tool_name: &str, _argv: &[String]) -> Result<ToolOutcome, String> {
            Ok(ToolOutcome {
                code: self.code,
                stdout: self.stdout.to_string(),
                stderr: self.stderr.to_string(),
            })
        }
    }

    fn tool_call_with(executor: &dyn ToolExecutor, name: &str, arguments: Value) -> Value {
        let response = handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
            None,
            executor,
            &scope(),
            Transport::Stdio,
        )
        .expect("tool response");
        response["result"].clone()
    }

    #[test]
    fn resources_dispatch_lists_and_reads_the_view() {
        let list = handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list", "params": {}}),
            None,
            &StubExecutor,
            &scope(),
            Transport::Stdio,
        )
        .expect("resources/list response");
        assert!(list.get("error").is_none(), "{}", list);
        let resources = list["result"]["resources"].as_array().expect("resources");
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0]["uri"], json!(UI_RESOURCE_URI));
        assert_eq!(resources[0]["mimeType"], json!(UI_RESOURCE_MIME));
        assert!(!resources[0]["name"].as_str().unwrap_or("").is_empty());
        assert!(!resources[0]["description"]
            .as_str()
            .unwrap_or("")
            .is_empty());

        let templates = handle_value(
            json!({"jsonrpc": "2.0", "id": 2, "method": "resources/templates/list", "params": {}}),
            None,
            &StubExecutor,
            &scope(),
            Transport::Stdio,
        )
        .expect("resources/templates/list response");
        assert_eq!(
            templates["result"],
            json!({"resourceTemplates": []}),
            "{}",
            templates
        );

        let read = handle_value(
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/read", "params": {"uri": UI_RESOURCE_URI}}),
            None,
            &StubExecutor,
            &scope(),
            Transport::Stdio,
        )
        .expect("resources/read response");
        assert!(read.get("error").is_none(), "{}", read);
        let contents = read["result"]["contents"].as_array().expect("contents");
        assert_eq!(contents.len(), 1);
        assert_eq!(contents[0]["uri"], json!(UI_RESOURCE_URI));
        assert_eq!(contents[0]["mimeType"], json!(UI_RESOURCE_MIME));
        let text = contents[0]["text"].as_str().expect("view text");
        assert!(text.contains("ui/initialize"), "bridge must be inlined");
        assert!(!text.contains("{{BRIDGE}}"));
    }

    #[test]
    fn resources_dispatch_reports_unknown_malformed_and_unknown_method() {
        let unknown = handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": {"uri": "ui://zubug/other.html"}}),
            None,
            &StubExecutor,
            &scope(),
            Transport::Stdio,
        )
        .expect("unknown resource response");
        assert_eq!(unknown["error"]["code"], json!(-32002), "{}", unknown);

        for params in [json!({}), json!({"uri": 5}), json!(null), json!([])] {
            let malformed = handle_value(
                json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": params}),
                None,
                &StubExecutor,
                &scope(),
                Transport::Stdio,
            )
            .expect("malformed params response");
            assert_eq!(
                malformed["error"]["code"],
                json!(-32002),
                "params {}: {}",
                params,
                malformed
            );
            assert!(
                malformed["error"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .starts_with("Resource not found"),
                "params {}: {}",
                params,
                malformed
            );
        }

        let method = handle_value(
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/subscribe", "params": {}}),
            None,
            &StubExecutor,
            &scope(),
            Transport::Stdio,
        )
        .expect("unknown method response");
        assert_eq!(method["error"]["code"], json!(-32601), "{}", method);
    }

    #[test]
    fn finding_review_returns_structured_content_and_readable_text() {
        let executor = JsonExecutor {
            code: 0,
            stdout: r#"{"query":"x","total":2,"shown":1,"items":[{"ref":"r1","title":"Title","program":"p/q","state":"reportable","severityLabel":"high","severityScore":7.5,"priceCurrency":"USD","priceLow":100,"priceHigh":200,"priceTier":"Core"}]}"#,
            stderr: "",
        };
        let result = tool_call_with(
            &executor,
            "review_findings",
            json!({"query": "x", "limit": 1}),
        );
        assert_eq!(result["isError"], json!(false), "{}", result);
        let structured = &result["structuredContent"];
        assert_eq!(structured["query"], json!("x"));
        assert_eq!(structured["total"], json!(2));
        assert_eq!(structured["shown"], json!(1));
        let items = structured["items"].as_array().expect("items");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["ref"], json!("r1"));
        let text = result["content"][0]["text"].as_str().expect("text content");
        assert!(text.contains("[r1]"), "{}", text);
        assert!(text.contains("Title"), "{}", text);
        assert!(text.contains("showing 1 of 2"), "{}", text);
        assert!(text.contains("USD 100–200 (Core)"), "{}", text);
    }

    #[test]
    fn finding_review_cli_error_and_invalid_json_omit_structured_content() {
        let failing = JsonExecutor {
            code: 1,
            stdout: "",
            stderr: "boom",
        };
        let result = tool_call_with(&failing, "review_findings", json!({}));
        assert_eq!(result["isError"], json!(true), "{}", result);
        assert!(result.get("structuredContent").is_none(), "{}", result);
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("boom"));

        for stdout in ["not json", "[]", "null"] {
            let invalid = JsonExecutor {
                code: 0,
                stdout,
                stderr: "",
            };
            let result = tool_call_with(&invalid, "review_findings", json!({}));
            assert_eq!(
                result["isError"],
                json!(true),
                "stdout {}: {}",
                stdout,
                result
            );
            assert!(
                result.get("structuredContent").is_none(),
                "stdout {}: {}",
                stdout,
                result
            );
        }
    }

    #[test]
    fn finding_review_assets_are_self_contained_and_app_tool_free() {
        let html = ui_resource_text();
        let combined = format!("{}\n{}", UI_BRIDGE, html).to_lowercase();
        assert!(html.contains("ui/initialize"));
        assert!(html.contains("2026-01-26"));
        assert!(html.contains("zubug-finding-review-view"));
        assert!(html.contains("prefers-color-scheme"));
        for banned in [
            "http://", "https://", "://", "<img", "src=", "@import", "url(",
        ] {
            assert!(!combined.contains(banned), "asset contains {}", banned);
        }
        for banned in [
            "select_finding",
            "request_more",
            "tools/call",
            "innerhtml",
            "cwe",
            "asset",
        ] {
            assert!(!combined.contains(banned), "asset contains {}", banned);
        }
        assert!(combined.contains("textcontent"));
    }
}
