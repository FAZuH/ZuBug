mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN: &str = "part24-test-token-0123456789";

fn write_token(dir: &Path, mode: u32) -> PathBuf {
    let path = dir.join("server-token");
    fs::write(&path, format!("{}\n", TOKEN)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

struct Serve {
    child: Child,
    port: u16,
    log: Arc<Mutex<String>>,
}

impl Serve {
    fn start(t: &T) -> Self {
        let token = write_token(&t.tmp, 0o600);
        let mut cmd = Command::new(zb_bin());
        cmd.args([
            "--root",
            &t.root.display().to_string(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
            "--token-file",
            &token.display().to_string(),
        ]);
        isolate_zb_env(&mut cmd, &t.home);
        let mut child = cmd
            .current_dir(&t.tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn zb serve");
        let stderr = child.stderr.take().expect("serve stderr");
        let mut reader = BufReader::new(stderr);
        let mut seen = String::new();
        let mut port = None;
        for _ in 0..20 {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            seen.push_str(&line);
            if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                port = digits.parse::<u16>().ok();
                if port.is_some() {
                    break;
                }
            }
        }
        let port = port.unwrap_or_else(|| {
            panic!(
                "zb serve did not print a listening address; stderr so far: {}",
                seen
            )
        });
        let log = Arc::new(Mutex::new(seen));
        let drain_log = log.clone();
        std::thread::spawn(move || {
            let mut rest = String::new();
            let _ = reader.read_to_string(&mut rest);
            drain_log.lock().unwrap().push_str(&rest);
        });
        Serve { child, port, log }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn shutdown(mut self) -> i32 {
        let status = kill_and_wait(&mut self.child, "TERM");
        let code = status.expect("serve exits after SIGTERM");
        self.child.wait().ok();
        code
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn kill_and_wait(child: &mut Child, signal: &str) -> Option<i32> {
    let status = Command::new("kill")
        .args([&format!("-{}", signal), &child.id().to_string()])
        .status()
        .expect("run kill");
    assert!(status.success(), "kill -{} failed", signal);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("response is not JSON ({}): {:?}", e, self.text()))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn http_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to serve");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n",
        method, path, port
    );
    for (name, value) in headers {
        head.push_str(&format!("{}: {}\r\n", name, value));
    }
    if let Some(body) = body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    if let Some(body) = body {
        stream.write_all(body).unwrap();
    }
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line).unwrap();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("bad status line: {:?}", status_line));
    let mut response_headers = vec![];
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').expect("response header");
        response_headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let length = response_headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut response_body = vec![0u8; length];
    reader.read_exact(&mut response_body).unwrap();
    HttpResponse {
        status,
        headers: response_headers,
        body: response_body,
    }
}

fn rpc_body(id: Value, method: &str, params: Value) -> Vec<u8> {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        .to_string()
        .into_bytes()
}

fn mcp_session_cache() -> &'static Mutex<std::collections::HashMap<(u16, String), String>> {
    static CACHE: std::sync::OnceLock<
        Mutex<std::collections::HashMap<(u16, String), String>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn mcp_request(port: u16, token: Option<&str>, body: &[u8]) -> HttpResponse {
    let token_key = token.unwrap_or("").to_string();
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    let method = parsed
        .as_ref()
        .and_then(|v| v.get("method"))
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let is_request = parsed.as_ref().map(|v| v.get("id").is_some()).unwrap_or(false);
    let cached = mcp_session_cache()
        .lock()
        .unwrap()
        .get(&(port, token_key.clone()))
        .cloned();
    if method != "initialize" && is_request && cached.is_none() && token.is_some() {
        let init_body = rpc_body(
            json!(1),
            "initialize",
            json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}),
        );
        let init = mcp_request(port, token, &init_body);
        if let Some(sid) = init.header("mcp-session-id") {
            mcp_session_cache()
                .lock()
                .unwrap()
                .insert((port, token_key.clone()), sid.to_string());
        }
    }
    let cached = mcp_session_cache()
        .lock()
        .unwrap()
        .get(&(port, token_key.clone()))
        .cloned();
    let mut headers = vec![("Content-Type", "application/json")];
    let auth = format!("Bearer {}", token.unwrap_or(""));
    if token.is_some() {
        headers.push(("Authorization", auth.as_str()));
    }
    if let Some(sid) = cached.as_deref() {
        headers.push(("Mcp-Session-Id", sid));
    }
    let resp = http_request(port, "POST", "/mcp", &headers, Some(body));
    if let Some(sid) = resp.header("mcp-session-id") {
        mcp_session_cache()
            .lock()
            .unwrap()
            .insert((port, token_key), sid.to_string());
    }
    resp
}

/// One request on `/mcp?<query>`, reusing the session `mcp_request` opened.
fn scoped_request(port: u16, query: &str, body: &[u8]) -> HttpResponse {
    let session = mcp_session_cache()
        .lock()
        .unwrap()
        .get(&(port, TOKEN.to_string()))
        .cloned()
        .expect("an initialized session");
    let auth = format!("Bearer {}", TOKEN);
    http_request(
        port,
        "POST",
        &format!("/mcp?{}", query),
        &[
            ("Content-Type", "application/json"),
            ("Authorization", auth.as_str()),
            ("Mcp-Session-Id", session.as_str()),
        ],
        Some(body),
    )
}

fn open_event_stream(port: u16, token: &str, last_event_id: Option<u64>) -> BufReader<TcpStream> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect sse");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = format!(
        "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAccept: text/event-stream\r\nAuthorization: Bearer {}\r\nConnection: close\r\n",
        port, token
    );
    if let Some(id) = last_event_id {
        request.push_str(&format!("Last-Event-ID: {}\r\n", id));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(
        line.starts_with("HTTP/1.1 200"),
        "event stream refused: {:?}",
        line
    );
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        if header == "\r\n" || header.is_empty() {
            break;
        }
    }
    reader
}

fn read_sse_event(
    reader: &mut BufReader<TcpStream>,
    timeout: Duration,
) -> Option<(Option<u64>, String)> {
    let deadline = Instant::now() + timeout;
    let mut id: Option<u64> = None;
    let mut data: Vec<String> = vec![];
    while Instant::now() < deadline {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return None,
            Ok(_) => {}
            Err(_) => continue,
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if !data.is_empty() {
                return Some((id, data.join("\n")));
            }
            id = None;
            continue;
        }
        if let Some(value) = line.strip_prefix("id:") {
            id = value.trim().parse().ok();
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push(value.trim_start().to_string());
        }
    }
    None
}

fn run_with_stdin(
    t: &T,
    args: &[&str],
    env: &[(&str, &str)],
    input: &str,
) -> (i32, String, String) {
    let mut cmd = Command::new(zb_bin());
    cmd.args(args);
    isolate_zb_env(&mut cmd, &t.home);
    cmd.envs(env.iter().copied());
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("wait zb");
    (
        out.status.code().unwrap_or(1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn serve_requires_a_private_token_file() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["serve"]);
    assert_eq!(code, 1);
    assert!(err.contains("token file"), "{}", err);

    let loose = write_token(&t.tmp, 0o644);
    let (code, _out, err) = t.run(&[
        "serve",
        "--token-file",
        &loose.display().to_string(),
        "--port",
        "0",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("0600"), "{}", err);
    assert!(
        !err.contains(TOKEN),
        "the token must never be printed: {}",
        err
    );

    let (code, _out, err) = t.run(&["serve", "--port", "70000"]);
    assert_eq!(code, 1);
    assert!(err.contains("port"), "{}", err);
}

#[test]
fn serve_token_file_env_precedes_config_and_cli_precedes_env() {
    let t = T::new();
    t.init();
    let config_token = t.tmp.join("config-server-token");
    let env_token = t.tmp.join("env-server-token");
    let cli_token = t.tmp.join("cli-server-token");
    for path in [&config_token, &env_token, &cli_token] {
        fs::write(path, "").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config_s = config_token.display().to_string();
    let env_s = env_token.display().to_string();
    let cli_s = cli_token.display().to_string();
    t.zb_ok(&["config", "set", &format!("server.token_file={}", config_s)]);

    let (code, _out, err) = t.run(&["serve", "--port", "0"]);
    assert_eq!(code, 1);
    assert!(err.contains(&config_s), "{}", err);
    assert!(!err.contains(&env_s), "{}", err);

    let (code, _out, err) = t.run_env(
        &["serve", "--port", "0"],
        &[("ZUBUG_SERVE_TOKEN_FILE", &env_s)],
    );
    assert_eq!(code, 1);
    assert!(err.contains(&env_s), "{}", err);
    assert!(!err.contains(&config_s), "{}", err);

    let (code, _out, err) = t.run_env(
        &["serve", "--port", "0", "--token-file", &cli_s],
        &[("ZUBUG_SERVE_TOKEN_FILE", &env_s)],
    );
    assert_eq!(code, 1);
    assert!(err.contains(&cli_s), "{}", err);
    assert!(!err.contains(&env_s), "{}", err);
}

#[test]
fn serve_token_file_env_empty_or_whitespace_falls_back_to_config() {
    let t = T::new();
    t.init();
    let config_token = t.tmp.join("config-server-token");
    fs::write(&config_token, "").unwrap();
    fs::set_permissions(&config_token, fs::Permissions::from_mode(0o600)).unwrap();
    let config_s = config_token.display().to_string();
    t.zb_ok(&["config", "set", &format!("server.token_file={}", config_s)]);

    for value in ["", " ", "   ", " \t "] {
        let (code, _out, err) = t.run_env(
            &["serve", "--port", "0"],
            &[("ZUBUG_SERVE_TOKEN_FILE", value)],
        );
        assert_eq!(code, 1, "value {:?} should fail on the config token file", value);
        assert!(
            err.contains(&config_s),
            "value {:?} must fall back to the config token file: {}",
            value,
            err
        );
    }
}

#[test]
fn serve_http_mcp_initialize_list_and_call() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let port = server.port;

    let init = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(json!(1), "initialize", json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}})),
    );
    assert_eq!(init.status, 200);
    assert_eq!(
        init.json()["result"]["protocolVersion"],
        json!("2025-11-25")
    );
    assert!(
        init.json()["result"]["capabilities"]["resources"].is_object(),
        "{}",
        init.json()
    );
    let list = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(json!(2), "tools/list", json!({})),
    );
    let tools = list.json()["result"]["tools"]
        .as_array()
        .expect("tools array")
        .clone();
    assert_eq!(tools.len(), 24, "default tool set over HTTP");
    assert!(!tools
        .iter()
        .any(|tool| tool["name"] == json!("get_auth_status")));

    // The query picks the tools of one request.
    let listing = |query: &str| {
        scoped_request(port, query, &rpc_body(json!(30), "tools/list", json!({}))).json()["result"]
            ["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools for {}", query))
            .clone()
    };
    assert_eq!(listing("toolsets=all").len(), 53);
    let read_only = listing("toolsets=all&read_only=true");
    assert!(!read_only.is_empty());
    assert!(read_only
        .iter()
        .all(|tool| tool["annotations"]["readOnlyHint"] == json!(true)));
    for bad in ["toolsets=nope", "readonly=true"] {
        let refused = scoped_request(port, bad, &rpc_body(json!(31), "tools/list", json!({})));
        assert_eq!(refused.status, 400, "{}", bad);
        assert_eq!(refused.json()["error"]["code"], json!(-32602), "{}", bad);
    }
    // A tool the query leaves out cannot be called either.
    let hidden = scoped_request(
        port,
        "toolsets=all&read_only=true",
        &rpc_body(
            json!(32),
            "tools/call",
            json!({"name": "add_platform", "arguments": {"id": "nope", "name": "Nope"}}),
        ),
    );
    assert_eq!(hidden.json()["error"]["code"], json!(-32602));
    assert!(!t.record_exists(&t.root.join("platforms/nope.json")));

    let call = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(
            json!(3),
            "tools/call",
            json!({"name": "get_path", "arguments": {}}),
        ),
    );
    let call = call.json();
    assert_eq!(call["result"]["isError"], json!(false), "{}", call);
    let text = call["result"]["content"][0]["text"]
        .as_str()
        .expect("call text");
    assert!(text.contains(&t.root.display().to_string()), "{}", text);
    assert!(
        !text.ends_with('\n'),
        "path text carries a newline: {:?}",
        text
    );

    // Write over HTTP, then read the written record back over HTTP.
    let write = scoped_request(
        port,
        "toolsets=admin",
        &rpc_body(
            json!(5),
            "tools/call",
            json!({"name": "add_platform", "arguments": {"id": "hackerone", "name": "HackerOne"}}),
        ),
    );
    let write = write.json();
    assert_eq!(write["result"]["isError"], json!(false), "{}", write);
    assert!(t.record_exists(&t.root.join("platforms/hackerone.json")));
    let readback = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(
            json!(6),
            "tools/call",
            json!({"name": "get_path", "arguments": {"platform": "hackerone"}}),
        ),
    );
    let readback = readback.json();
    let readback_text = readback["result"]["content"][0]["text"]
        .as_str()
        .expect("readback text");
    assert!(
        readback_text.contains("store.db"),
        "platform records live in the store database: {}",
        readback_text
    );

    // The review view belongs to the `ops` set.
    let default_list = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(json!(19), "resources/list", json!({})),
    );
    assert_eq!(default_list.json()["result"]["resources"], json!([]));
    let res_list = scoped_request(
        port,
        "toolsets=default,ops",
        &rpc_body(json!(20), "resources/list", json!({})),
    );
    let resources = res_list.json()["result"]["resources"]
        .as_array()
        .expect("resources array")
        .clone();
    assert_eq!(resources.len(), 1, "{:?}", resources);
    assert_eq!(
        resources[0]["uri"],
        json!("ui://zubug/finding-review.html")
    );
    assert_eq!(
        resources[0]["mimeType"],
        json!("text/html;profile=mcp-app")
    );
    let templates = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(json!(21), "resources/templates/list", json!({})),
    );
    assert_eq!(
        templates.json()["result"],
        json!({"resourceTemplates": []})
    );
    let read = scoped_request(
        port,
        "toolsets=default,ops",
        &rpc_body(
            json!(22),
            "resources/read",
            json!({"uri": "ui://zubug/finding-review.html"}),
        ),
    );
    let contents = read.json()["result"]["contents"]
        .as_array()
        .expect("contents array")
        .clone();
    assert_eq!(contents[0]["uri"], json!("ui://zubug/finding-review.html"));
    assert_eq!(
        contents[0]["mimeType"],
        json!("text/html;profile=mcp-app")
    );
    let view = contents[0]["text"].as_str().expect("view text");
    assert!(view.contains("ui/initialize"), "bridge inlined");
    assert!(view.contains("zubug-finding-review-view"));
    let missing = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(
            json!(23),
            "resources/read",
            json!({"uri": "ui://zubug/missing.html"}),
        ),
    );
    assert_eq!(missing.json()["error"]["code"], json!(-32002));
    let malformed = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(json!(24), "resources/read", json!({})),
    );
    assert_eq!(
        malformed.json()["error"]["code"],
        json!(-32002),
        "malformed resources/read maps to Resource not found"
    );
    assert!(malformed.json()["error"]["message"]
        .as_str()
        .unwrap_or("")
        .starts_with("Resource not found"));

    // Seed a candidate and call finding_review over HTTP.
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "Cache poison",
        "--state",
        "reportable",
    ]);
    let review = scoped_request(
        port,
        "toolsets=default,ops",
        &rpc_body(
            json!(25),
            "tools/call",
            json!({"name": "review_findings", "arguments": {"query": "cache"}}),
        ),
    );
    let review = review.json();
    assert_eq!(
        review["result"]["isError"],
        json!(false),
        "{}",
        review
    );
    let structured = &review["result"]["structuredContent"];
    assert_eq!(structured["query"], json!("cache"));
    assert_eq!(structured["total"], json!(1));
    assert_eq!(structured["shown"], json!(1));
    assert_eq!(structured["items"][0]["ref"], json!("x"));
    let review_text = review["result"]["content"][0]["text"]
        .as_str()
        .expect("review text");
    assert!(review_text.contains("[x]"), "{}", review_text);
    let bad = mcp_request(
        port,
        Some(TOKEN),
        &rpc_body(
            json!(4),
            "tools/call",
            json!({"name": "no_such_tool", "arguments": {}}),
        ),
    );
    assert_eq!(bad.json()["error"]["code"], json!(-32602));

    let garbage = mcp_request(port, Some(TOKEN), b"{not json");
    assert_eq!(garbage.status, 200);
    assert_eq!(garbage.json()["error"]["code"], json!(-32700));

    let notification = mcp_request(
        port,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
            .to_string()
            .as_bytes(),
    );
    assert_eq!(notification.status, 202);
    assert!(notification.body.is_empty());

    assert_eq!(server.shutdown(), 0, "clean SIGTERM exit");
}

#[test]
fn serve_requires_auth_on_mcp_and_git_routes() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let port = server.port;
    let body = rpc_body(json!(1), "initialize", json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}));

    for token in [None, Some("wrong-token")] {
        let response = mcp_request(port, token, &body);
        assert_eq!(response.status, 401);
        assert!(response.body.is_empty(), "401 must carry no detail");
        assert!(response.header("www-authenticate").is_none());
    }
    // Non-MCP/git paths are not bearer-gated: /nope is a public static
    // route (SPA fallback when the frontend is embedded, else 404).
    let unknown = http_request(port, "GET", "/nope", &[], None);
    assert!(
        unknown.status == 200 || unknown.status == 404,
        "static routes are public, got {}",
        unknown.status
    );
    let unknown = http_request(
        port,
        "GET",
        "/nope",
        &[("Authorization", &format!("Bearer {}", TOKEN))],
        None,
    );
    assert!(unknown.status == 200 || unknown.status == 404);

    let origin = http_request(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {}", TOKEN)),
            ("Content-Type", "application/json"),
            ("Origin", "http://evil.example"),
        ],
        Some(&body),
    );
    assert_eq!(origin.status, 403, "browser origins are refused");

    let wrong_method = http_request(
        port,
        "PUT",
        "/mcp",
        &[("Authorization", &format!("Bearer {}", TOKEN))],
        None,
    );
    assert_eq!(wrong_method.status, 404);

    let delete = http_request(
        port,
        "DELETE",
        "/mcp",
        &[("Authorization", &format!("Bearer {}", TOKEN))],
        None,
    );
    assert_eq!(delete.status, 405);

    let not_accepting = http_request(
        port,
        "GET",
        "/mcp",
        &[("Authorization", &format!("Bearer {}", TOKEN))],
        None,
    );
    assert_eq!(not_accepting.status, 406);

    let not_json = http_request(
        port,
        "POST",
        "/mcp",
        &[("Authorization", &format!("Bearer {}", TOKEN))],
        Some(&body),
    );
    assert_eq!(not_json.status, 415);

    let oversized = {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            port,
            TOKEN,
            1024 * 1024 + 10
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut reader = BufReader::new(stream);
        let mut status = String::new();
        reader.read_line(&mut status).unwrap();
        status
    };
    assert!(oversized.contains("413"), "{}", oversized);

    assert_eq!(server.shutdown(), 0);
}

#[test]
fn serve_streams_lane_events_over_sse() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[("name", "Acme")]);
    let server = Serve::start(&t);
    let mut stream = open_event_stream(server.port, TOKEN, None);

    t.zb_ok(&["program", "set", "acme", "name=Acme Renamed"]);
    let (id, data) = read_sse_event(&mut stream, Duration::from_secs(5)).expect("one lane event");
    let payload: Value = serde_json::from_str(&data).expect("event JSON");
    assert_eq!(payload["method"], json!("notifications/zb_event"));
    assert_eq!(payload["params"]["program"], json!("hackerone/acme"));
    assert_eq!(payload["params"]["event"]["event"], json!("program_set"));
    let id = id.expect("event id");

    let mut replay = open_event_stream(server.port, TOKEN, Some(0));
    let (replayed_id, replayed) =
        read_sse_event(&mut replay, Duration::from_secs(5)).expect("replayed event");
    assert_eq!(replayed_id, Some(id));
    assert_eq!(replayed, data);

    assert_eq!(server.shutdown(), 0);
}

#[test]
fn auth_login_status_logout_roundtrip() {
    let t = T::new();
    let url = "http://127.0.0.1:8765";
    let (code, out, err) = run_with_stdin(
        &t,
        &["auth", "login", "--url", url],
        &[],
        "login-secret-token\n",
    );
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(!out.contains("login-secret-token"), "{}", out);
    let path = t.home.join(".config/zubug/credentials.json");
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains("login-secret-token"));
    let xdg = t.home.join(".config");
    let xdg_text = xdg.display().to_string();

    let (code, out, _err) = t.run_env(
        &["auth", "status", "--json"],
        &[("XDG_CONFIG_HOME", &xdg_text)],
    );
    assert_eq!(code, 0);
    assert!(out.contains(url), "{}", out);
    assert!(!out.contains("login-secret-token"), "{}", out);
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["servers"][0]["url"], json!(url));

    let (code, out, _err) = t.run_env(
        &["auth", "logout", "--url", url],
        &[("XDG_CONFIG_HOME", &xdg_text)],
    );
    assert_eq!(code, 0);
    assert!(out.contains("removed"), "{}", out);
    let (code, out, _err) = t.run_env(
        &["auth", "status", "--json"],
        &[("XDG_CONFIG_HOME", &xdg_text)],
    );
    assert_eq!(code, 0);
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["servers"], json!([]));
}

#[test]
fn auth_https_origins_and_git_credential_helper() {
    let t = T::new();
    let (code, out, err) = run_with_stdin(
        &t,
        &["auth", "login", "--url", "https://zb.example.com/prefix/"],
        &[],
        "https-token-one\n",
    );
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(out.contains("https://zb.example.com:443"), "{}", out);
    assert!(!out.contains("https-token-one") && !err.contains("https-token-one"));
    let path = t.home.join(".config/zubug/credentials.json");
    let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["servers"]["https://zb.example.com:443"]["token"],
        json!("https-token-one")
    );

    let (code, out, err) = run_with_stdin(
        &t,
        &[
            "auth",
            "login",
            "--url",
            "https://zb.example.com:8443/prefix",
        ],
        &[],
        "https-token-two\n",
    );
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(out.contains("https://zb.example.com:8443"), "{}", out);
    let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["servers"]["https://zb.example.com:8443"]["token"],
        json!("https-token-two")
    );

    let (code, out, _err) = t.run(&[
        "auth",
        "status",
        "--json",
        "--url",
        "https://zb.example.com/prefix",
    ]);
    assert_eq!(code, 0);
    assert!(!out.contains("https-token-one") && !out.contains("https-token-two"));
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        status["servers"][0]["url"],
        json!("https://zb.example.com:443")
    );

    let (code, out, err) = run_with_stdin(
        &t,
        &["auth", "git-credential", "get"],
        &[],
        "protocol=https\nhost=zb.example.com\n\n",
    );
    assert_eq!(code, 0, "{}", err);
    assert_eq!(out, "username=zb\npassword=https-token-one\n");
    assert!(err.is_empty(), "no token or noise on stderr: {}", err);

    let (code, out, err) = run_with_stdin(
        &t,
        &["auth", "git-credential", "get"],
        &[],
        "protocol=https\nhost=zb.example.com:8443\n\n",
    );
    assert_eq!(code, 0, "{}", err);
    assert_eq!(out, "username=zb\npassword=https-token-two\n");
    assert!(err.is_empty(), "{}", err);

    let (code, out, err) = run_with_stdin(
        &t,
        &["auth", "git-credential", "get"],
        &[],
        "protocol=https\nhost=missing.example\n\n",
    );
    assert_eq!(code, 0, "{}", err);
    assert_eq!(out, "");
    assert!(err.is_empty(), "{}", err);

    for action in ["store", "erase"] {
        let (code, out, err) = run_with_stdin(
            &t,
            &["auth", "git-credential", action],
            &[],
            "protocol=https\nhost=zb.example.com\nusername=zb\npassword=do-not-save\n\n",
        );
        assert_eq!(code, 0, "{} {} {}", action, out, err);
        assert_eq!(out, "");
        assert!(err.is_empty(), "{}", err);
    }
    let after = fs::read_to_string(&path).unwrap();
    assert!(!after.contains("do-not-save"));
    assert!(after.contains("https-token-one"));
    assert!(after.contains("https-token-two"));

    let (code, out, _err) = t.run(&["auth", "logout", "--url", "https://zb.example.com"]);
    assert_eq!(code, 0);
    assert!(out.contains("removed"), "{}", out);
    assert!(out.contains("https://zb.example.com:443"), "{}", out);
    let (code, out, _err) = t.run(&["auth", "status", "--json"]);
    assert_eq!(code, 0);
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["servers"].as_array().unwrap().len(), 1);
    assert_eq!(
        status["servers"][0]["url"],
        json!("https://zb.example.com:8443")
    );
}

#[test]
fn mcp_proxy_bridges_stdio_to_the_http_endpoint() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let url = server.url();
    let (code, _out, err) = run_with_stdin(
        &t,
        &["auth", "login", "--url", &url],
        &[],
        &format!("{}\n", TOKEN),
    );
    assert_eq!(code, 0, "{}", err);

    let mut cmd = Command::new(zb_bin());
    cmd.args(["mcp", "proxy", "--url", &url]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn proxy");
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}}})
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        )
        .unwrap();
    }
    let out = child.wait_with_output().expect("proxy exits on stdin EOF");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("proxy line JSON"))
        .collect();
    assert_eq!(lines.len(), 2, "{:?}", lines);
    assert_eq!(lines[0]["result"]["protocolVersion"], json!("2025-11-25"));
    assert_eq!(
        lines[1]["result"]["tools"].as_array().expect("tools").len(),
        24
    );
    assert_eq!(server.shutdown(), 0);
}

#[test]
fn mcp_connect_http_registers_a_secret_free_proxy_entry() {
    let t = T::new();
    t.init();
    let config_dir = t.tmp.join("opencode-config");
    fs::create_dir_all(&config_dir).unwrap();
    let ws = t.tmp.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let empty_path = t.tmp.join("empty-path");
    fs::create_dir_all(&empty_path).unwrap();
    let (code, out, err) = t.run_env(
        &[
            "mcp",
            "connect",
            "--workspace",
            &ws.display().to_string(),
            "--http",
            "http://127.0.0.1:8765",
            "--json",
        ],
        &[
            ("PATH", &empty_path.display().to_string()),
            ("OPENCODE_CONFIG_DIR", &config_dir.display().to_string()),
        ],
    );
    assert_eq!(code, 0, "{} {}", out, err);
    assert!(
        !config_dir.join("opencode.json").exists(),
        "global config dir must stay untouched"
    );
    let project = ws.join(".opencode/opencode.json");
    let config = t.read_json(&project);
    let servers = config["mcp"]["servers"]
        .as_object()
        .expect("servers object");
    assert_eq!(servers.len(), 1, "exactly one zb entry: {}", config);
    let (name, entry) = servers.iter().next().unwrap();
    assert!(name.starts_with("zb-"), "suffixed server name: {}", name);
    assert_eq!(entry["type"], json!("local"));
    assert_eq!(
        entry["command"],
        json!([
            zb_bin(),
            "mcp",
            "proxy",
            "--url",
            "http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops"
        ])
    );
    assert!(entry.get("environment").is_none());
    assert_eq!(
        entry["timeout"],
        json!({"execution": 180000}),
        "proxy entry carries a bounded MCP execution timeout: {}",
        entry
    );
    let text = fs::read_to_string(&project).unwrap();
    assert!(!text.contains("token"), "{}", text);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["url"],
        json!("http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops")
    );
    assert_eq!(report["registration"], json!("direct-merge"));
    assert_eq!(report["server"].as_str(), Some(name.as_str()));

    let (code, _out, err) = t.run_env(
        &["mcp", "connect", "--http", "https://127.0.0.1:8765"],
        &[("OPENCODE_CONFIG_DIR", &config_dir.display().to_string())],
    );
    assert_eq!(code, 1);
    assert!(err.contains("http"), "{}", err);
}

#[test]
fn config_server_keys_set_and_validate() {
    let t = T::new();
    t.init();
    t.zb_ok(&[
        "config",
        "set",
        "server.bind=127.0.0.1",
        "server.port=8765",
        "server.token_file=~/.config/zubug/server-token",
    ]);
    let config = t.read_json(&t.root.join("config.json"));
    assert_eq!(config["server"]["bind"], json!("127.0.0.1"));
    assert_eq!(config["server"]["port"], json!(8765));
    assert_eq!(
        config["server"]["token_file"],
        json!("~/.config/zubug/server-token")
    );
    for bad in ["server.port=70000", "server.bind=nope", "server.port=abc"] {
        let (code, _out, err) = t.run(&["config", "set", bad]);
        assert_eq!(code, 1, "{}: {}", bad, err);
    }
    t.write_json(
        &t.root.join("config.json"),
        &json!({"workspace": null, "server": {"bind": "nope", "port": -1, "token_file": ""}}),
    );
    let (code, out, _err) = t.run(&["doctor", "--json"]);
    assert_eq!(code, 1);
    let report: Value = serde_json::from_str(&out).unwrap();
    let errors = report["errors"].to_string();
    assert!(errors.contains("server.bind"), "{}", errors);
    assert!(errors.contains("server.port"), "{}", errors);
    assert!(errors.contains("server.token_file"), "{}", errors);
}

#[test]
fn config_server_origin_validates_and_normalizes() {
    let t = T::new();
    t.init();
    t.zb_ok(&[
        "config",
        "set",
        "server.origin=https://zb.example.com:8443/prefix/",
    ]);
    let config = t.read_json(&t.root.join("config.json"));
    assert_eq!(
        config["server"]["origin"],
        json!("https://zb.example.com:8443/prefix")
    );
    for (kv, needle) in [
        ("server.origin=ssh://host/path", "origin"),
        ("server.origin=/tmp/local", "origin"),
        ("server.origin=file:///tmp/store", "origin"),
        (
            "server.origin=http://user:super-secret@host:1",
            "credentials",
        ),
        ("server.origin=http://host:1/path?x=1", "query or fragment"),
        ("server.origin=http://host:1/path#frag", "query or fragment"),
        ("server.origin=http://host:1/a b", "origin"),
        ("server.origin=http://host:notaport", "origin"),
        ("server.origin=not-a-url", "origin"),
    ] {
        let (code, _out, err) = t.run(&["config", "set", kv]);
        assert_eq!(code, 1, "{} must fail", kv);
        assert!(err.contains(needle), "{}: {}", kv, err);
        assert!(!err.contains("super-secret"), "{}", err);
    }
    let config = t.read_json(&t.root.join("config.json"));
    assert_eq!(
        config["server"]["origin"],
        json!("https://zb.example.com:8443/prefix"),
        "failed sets must not overwrite"
    );
    t.write_json(
        &t.root.join("config.json"),
        &json!({"workspace": null, "server": {"origin": "ssh://host/path"}}),
    );
    let (code, out, _err) = t.run(&["doctor", "--json"]);
    assert_eq!(code, 1);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert!(
        report["errors"].to_string().contains("server.origin"),
        "{}",
        report
    );
}

fn git_at(t: &T, cwd: &Path, args: &[&str], token: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new("git");
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("HOME", &t.home)
        .env("XDG_CONFIG_HOME", t.home.join(".config"))
        .current_dir(cwd);
    if let Some(token) = token {
        cmd.arg("-c")
            .arg(format!("http.extraHeader=Authorization: Bearer {}", token));
    }
    cmd.args(args);
    cmd.output().expect("run git")
}

fn assert_git_ok(output: std::process::Output, what: &str) {
    assert!(
        output.status.success(),
        "{} failed: {}",
        what,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn finding_repo(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/x",
        "--title",
        "Git endpoint",
    ]);
    let dir = t.root.join("findings/hackerone/acme/x");
    t.write_text(&dir.join("FORM.md"), "form v1\n");
    t.write_text(&dir.join("NOTES.md"), "# Notes\n");
    t.zb_ok(&["finding", "commit", "hackerone/acme/x", "--kind", "form"]);
    dir
}

fn zb_at(t: &T, root: &Path, args: &[&str]) -> (i32, String, String) {
    let root_text = root.display().to_string();
    let mut full: Vec<String> = vec!["--root".to_string(), root_text];
    full.extend(args.iter().map(|s| s.to_string()));
    let refs: Vec<&str> = full.iter().map(|s| s.as_str()).collect();
    t.run_no_root(&refs)
}

fn zb_at_ok(t: &T, root: &Path, args: &[&str]) -> String {
    let (code, out, err) = zb_at(t, root, args);
    assert_eq!(code, 0, "zb_at {:?} failed: {}", args, err);
    out
}

fn login_saved(t: &T, origin: &str, token: &str) {
    let (code, out, err) = run_with_stdin(
        t,
        &["auth", "login", "--url", origin],
        &[],
        &format!("{}\n", token),
    );
    assert_eq!(code, 0, "login failed: {} {}", out, err);
    assert!(!out.contains(token), "{}", out);
    assert!(!err.contains(token), "{}", err);
}

fn client_finding_repo(t: &T) -> (PathBuf, PathBuf) {
    let root = t.tmp.join("client-store");
    zb_at_ok(t, &root, &["init"]);
    zb_at_ok(t, &root, &["program", "add", "hackerone/acme"]);
    zb_at_ok(
        t,
        &root,
        &[
            "finding",
            "new",
            "hackerone/acme/x",
            "--title",
            "Client bug",
        ],
    );
    let dir = root.join("findings/hackerone/acme/x");
    t.write_text(&dir.join("FORM.md"), "client form\n");
    t.write_text(&dir.join("NOTES.md"), "# Client notes\n");
    zb_at_ok(
        t,
        &root,
        &["finding", "commit", "hackerone/acme/x", "--kind", "form"],
    );
    (root, dir)
}

#[test]
fn serve_git_endpoint_clones_fetches_and_pushes_with_the_serve_token() {
    let t = T::new();
    let server_dir = finding_repo(&t);
    let server = Serve::start(&t);
    let url = format!("http://127.0.0.1:{}/git/hackerone/acme/x", server.port);

    // Unauthenticated smart HTTP is refused with a Basic challenge.
    let response = http_request(
        server.port,
        "GET",
        "/git/hackerone/acme/x/info/refs?service=git-upload-pack",
        &[],
        None,
    );
    assert_eq!(response.status, 401);
    assert_eq!(
        response.header("www-authenticate"),
        Some("Basic realm=\"zb\"")
    );
    let response = http_request(
        server.port,
        "GET",
        "/git/hackerone/acme/x/info/refs?service=git-upload-pack",
        &[("Authorization", &format!("Bearer {}", TOKEN))],
        None,
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/x-git-upload-pack-advertisement")
    );
    assert!(response.text().contains("# service=git-upload-pack"));
    let response = http_request(
        server.port,
        "GET",
        "/git/hackerone/acme/x/info/refs?service=git-upload-pack",
        &[("Authorization", &format!("Basic {}", "dTp0b2tlbg=="))],
        None,
    );
    assert_eq!(response.status, 401, "wrong Basic password");
    let response = http_request(
        server.port,
        "GET",
        "/git/hackerone/acme/nope/info/refs?service=git-upload-pack",
        &[("Authorization", &format!("Bearer {}", TOKEN))],
        None,
    );
    assert_eq!(response.status, 404);

    // Clone, edit, push: receive-pack keeps updateInstead, so the working
    // tree of the finding updates.
    let clone = t.tmp.join("review-clone");
    assert_git_ok(
        git_at(
            &t,
            &t.tmp,
            &["clone", &url, &clone.display().to_string()],
            Some(TOKEN),
        ),
        "clone",
    );
    assert_eq!(
        fs::read_to_string(clone.join("FORM.md")).unwrap(),
        "form v1\n"
    );
    t.write_text(&clone.join("FORM.md"), "form v2 from review\n");
    assert_git_ok(git_at(&t, &clone, &["add", "FORM.md"], None), "add");
    assert_git_ok(
        git_at(
            &t,
            &clone,
            &[
                "-c",
                "user.name=Review",
                "-c",
                "user.email=review@example.invalid",
                "commit",
                "-qm",
                "review edit",
            ],
            None,
        ),
        "commit",
    );
    assert_git_ok(
        git_at(&t, &clone, &["push", "origin", "HEAD:main"], Some(TOKEN)),
        "push",
    );
    assert_eq!(
        fs::read_to_string(server_dir.join("FORM.md")).unwrap(),
        "form v2 from review\n",
        "push updates the finding working tree"
    );

    // A later server commit is fetched by the same clone.
    t.write_text(&server_dir.join("FORM.md"), "form v3 on server\n");
    t.zb_ok(&["finding", "commit", "hackerone/acme/x", "--kind", "form"]);
    assert_git_ok(
        git_at(&t, &clone, &["fetch", "origin"], Some(TOKEN)),
        "fetch",
    );
    let shown = git_at(&t, &clone, &["show", "origin/main:FORM.md"], None);
    assert!(shown.status.success());
    assert_eq!(
        String::from_utf8_lossy(&shown.stdout),
        "form v3 on server\n"
    );
}

#[test]
fn serve_git_endpoint_accepts_basic_auth_from_git() {
    let t = T::new();
    finding_repo(&t);
    let server = Serve::start(&t);
    let url = format!(
        "http://x:{}@127.0.0.1:{}/git/hackerone/acme/x",
        TOKEN, server.port
    );
    let clone = t.tmp.join("basic-clone");
    assert_git_ok(
        git_at(
            &t,
            &t.tmp,
            &["clone", &url, &clone.display().to_string()],
            None,
        ),
        "clone with Basic credentials",
    );
    assert_eq!(
        fs::read_to_string(clone.join("FORM.md")).unwrap(),
        "form v1\n"
    );
}

#[test]
fn finding_remote_prints_the_stable_url() {
    let t = T::new();
    finding_repo(&t);
    let (code, _out, err) = t.run(&["finding", "remote", "hackerone/acme/x"]);
    assert_eq!(code, 1, "no fixed port yet: {}", err);
    assert!(err.contains("server.port"), "{}", err);
    t.zb_ok(&["config", "set", "server.bind=0.0.0.0", "server.port=8765"]);
    assert_eq!(
        t.zb_ok(&["finding", "remote", "hackerone/acme/x"]).trim(),
        "http://127.0.0.1:8765/git/hackerone/acme/x"
    );
    assert_eq!(
        t.zb_ok(&[
            "finding",
            "remote",
            "x",
            "--url",
            "https://zb.example.com/prefix/"
        ])
        .trim(),
        "https://zb.example.com/prefix/git/hackerone/acme/x"
    );
    t.zb_ok(&[
        "config",
        "set",
        "server.origin=https://public.example.com/prefix/",
    ]);
    assert_eq!(
        t.zb_ok(&["finding", "remote", "hackerone/acme/x"]).trim(),
        "https://public.example.com/prefix/git/hackerone/acme/x"
    );
    assert_eq!(
        t.zb_ok(&[
            "finding",
            "remote",
            "x",
            "--url",
            "http://override.example:1234/"
        ])
        .trim(),
        "http://override.example:1234/git/hackerone/acme/x"
    );
    for bad in [
        "ftp://nope",
        "ssh://host/path",
        "/tmp/local-store",
        "host:path",
        "http://user:super-secret@host:1",
        "https://host:1/path?x=1",
    ] {
        let (code, _out, err) = t.run(&["finding", "remote", "x", "--url", bad]);
        assert_eq!(code, 1, "{}", bad);
        assert!(
            err.contains("http://") || err.contains("https://") || err.contains("origin"),
            "{}: {}",
            bad,
            err
        );
        assert!(!err.contains("super-secret"), "{}: {}", bad, err);
        assert!(!err.contains("ssh"), "{}: {}", bad, err);
    }
    fs::remove_dir_all(t.root.join("findings/hackerone/acme/x/.git")).unwrap();
    let (code, _out, err) = t.run(&["finding", "remote", "x", "--url", "http://h:1"]);
    assert_eq!(code, 1);
    assert!(err.contains("git-init"), "{}", err);
}

#[test]
fn sync_setup_clones_pushes_pulls_and_persists_repo_credential_helper() {
    let t = T::new();
    let server_dir = finding_repo(&t);
    let server = Serve::start(&t);
    let origin = server.url();
    login_saved(&t, &origin, TOKEN);

    let client_root = t.tmp.join("roundtrip-client");
    zb_at_ok(&t, &client_root, &["init"]);
    zb_at_ok(&t, &client_root, &["program", "add", "hackerone/acme"]);
    let (code, out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
        ],
    );
    assert_eq!(code, 0, "sync-setup clone failed: out={} err={}", out, err);
    assert!(out.contains("cloned"), "{}", out);
    assert!(!out.contains(TOKEN) && !err.contains(TOKEN));

    let dir = client_root.join("findings/hackerone/acme/x");
    assert_eq!(
        fs::read_to_string(dir.join("FORM.md")).unwrap(),
        "form v1\n"
    );
    let expected_url = format!("{}/git/hackerone/acme/x", origin);
    let remote = git_at(&t, &dir, &["remote", "get-url", "host"], None);
    assert!(
        remote.status.success(),
        "remote get-url failed: {}",
        String::from_utf8_lossy(&remote.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&remote.stdout).trim(), expected_url);

    let helper_out = git_at(
        &t,
        &dir,
        &["config", "--local", "--get-all", "credential.helper"],
        None,
    );
    assert!(
        helper_out.status.success(),
        "helper query failed: {}",
        String::from_utf8_lossy(&helper_out.stderr)
    );
    let helper_values: Vec<String> = String::from_utf8_lossy(&helper_out.stdout)
        .lines()
        .map(|line| line.to_string())
        .collect();
    assert_eq!(helper_values.len(), 1, "{:?}", helper_values);
    assert!(
        helper_values[0].contains("auth git-credential"),
        "{:?}",
        helper_values
    );
    assert!(!helper_values[0].contains(TOKEN), "{:?}", helper_values);
    let repo_config = fs::read_to_string(dir.join(".git/config")).unwrap();
    assert!(
        !repo_config.contains(TOKEN),
        "token must never enter the repo config"
    );

    t.write_text(&dir.join("FORM.md"), "form v2 from client\n");
    assert_git_ok(git_at(&t, &dir, &["add", "FORM.md"], None), "add");
    assert_git_ok(
        git_at(
            &t,
            &dir,
            &[
                "-c",
                "user.name=Client",
                "-c",
                "user.email=client@example.invalid",
                "commit",
                "-qm",
                "client edit",
            ],
            None,
        ),
        "commit",
    );
    assert_git_ok(
        git_at(&t, &dir, &["push", "host", "HEAD:main"], None),
        "plain git push with repo-local credential helper",
    );
    assert_eq!(
        fs::read_to_string(server_dir.join("FORM.md")).unwrap(),
        "form v2 from client\n"
    );

    t.write_text(&server_dir.join("FORM.md"), "form v3 from server\n");
    t.zb_ok(&["finding", "commit", "hackerone/acme/x", "--kind", "form"]);
    assert_git_ok(
        git_at(&t, &dir, &["pull", "--ff-only", "host", "main"], None),
        "plain git pull with repo-local credential helper",
    );
    assert_eq!(
        fs::read_to_string(dir.join("FORM.md")).unwrap(),
        "form v3 from server\n"
    );

    let (code, out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
        ],
    );
    assert_eq!(code, 0, "rerun sync-setup failed: out={} err={}", out, err);
    assert!(out.contains("remote host ->"), "{}", out);
    assert!(out.contains("ahead/behind"), "{}", out);
    let helper_out = git_at(
        &t,
        &dir,
        &["config", "--local", "--get-all", "credential.helper"],
        None,
    );
    assert!(helper_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&helper_out.stdout).lines().count(),
        1,
        "helper is added idempotently"
    );

    t.write_text(&server_dir.join("FORM.md"), "dirty server worktree\n");
    t.write_text(&dir.join("FORM.md"), "form v4 from client\n");
    assert_git_ok(git_at(&t, &dir, &["add", "FORM.md"], None), "add v4");
    assert_git_ok(
        git_at(
            &t,
            &dir,
            &[
                "-c",
                "user.name=Client",
                "-c",
                "user.email=client@example.invalid",
                "commit",
                "-qm",
                "second client edit",
            ],
            None,
        ),
        "commit v4",
    );
    let refused = git_at(&t, &dir, &["push", "host", "HEAD:main"], None);
    assert!(
        !refused.status.success(),
        "dirty server worktree must refuse the push"
    );
    assert_eq!(
        fs::read_to_string(server_dir.join("FORM.md")).unwrap(),
        "dirty server worktree\n",
        "server worktree stays untouched"
    );
    assert_eq!(server.shutdown(), 0);
}

#[test]
fn sync_setup_uses_server_origin_by_default_and_url_overrides() {
    let t = T::new();
    let _server_dir = finding_repo(&t);
    let server = Serve::start(&t);
    let origin = server.url();
    login_saved(&t, &origin, TOKEN);

    let client_root = t.tmp.join("origin-client");
    zb_at_ok(&t, &client_root, &["init"]);
    zb_at_ok(&t, &client_root, &["program", "add", "hackerone/acme"]);
    let origin_setting = format!("server.origin={}/", origin);
    zb_at_ok(
        &t,
        &client_root,
        &["config", "set", origin_setting.as_str(), "server.port=9"],
    );
    let (code, out, err) = zb_at(
        &t,
        &client_root,
        &["finding", "sync-setup", "hackerone/acme/x"],
    );
    assert_eq!(
        code, 0,
        "default server.origin sync failed: out={} err={}",
        out, err
    );
    assert!(out.contains("cloned"), "{}", out);
    let dir = client_root.join("findings/hackerone/acme/x");
    assert_eq!(
        fs::read_to_string(dir.join("FORM.md")).unwrap(),
        "form v1\n"
    );

    zb_at_ok(
        &t,
        &client_root,
        &["config", "set", "server.origin=http://127.0.0.1:1"],
    );
    let (code, _out, err) = zb_at(
        &t,
        &client_root,
        &["finding", "sync-setup", "hackerone/acme/x"],
    );
    assert_eq!(code, 1);
    assert!(
        err.contains("no saved credential for http://127.0.0.1:1")
            && err.contains("zb auth login --url http://127.0.0.1:1"),
        "{}",
        err
    );
    let (code, out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
        ],
    );
    assert_eq!(code, 0, "--url override failed: out={} err={}", out, err);
    assert!(out.contains("ahead/behind"), "{}", out);
    assert_eq!(server.shutdown(), 0);
}

#[test]
fn sync_setup_requires_a_saved_credential_and_rejects_unsupported_urls() {
    let t = T::new();
    let _server_dir = finding_repo(&t);
    let server = Serve::start(&t);
    let origin = server.url();
    let client_root = t.tmp.join("negative-client");
    zb_at_ok(&t, &client_root, &["init"]);
    zb_at_ok(&t, &client_root, &["program", "add", "hackerone/acme"]);
    let (code, _out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
        ],
    );
    assert_eq!(code, 1);
    let expected = format!(
        "sync-setup: no saved credential for {}; run: zb auth login --url {}",
        origin, origin
    );
    assert!(err.contains(&expected), "{}", err);
    assert!(!client_root.join("findings/hackerone/acme/x").exists());

    for bad in [
        "ssh://host/path",
        "/tmp/local-store",
        "file:///tmp/store",
        "host:path",
        "http://user:super-secret@host:1",
        "https://host:1/path?x=1",
        "https://host:1/path#frag",
    ] {
        let (code, _out, err) = zb_at(
            &t,
            &client_root,
            &["finding", "sync-setup", "hackerone/acme/x", "--url", bad],
        );
        assert_eq!(code, 1, "{:?}: {}", bad, err);
        assert!(
            err.contains("http://")
                || err.contains("https://")
                || err.contains("origin")
                || err.contains("credentials"),
            "{:?}: {}",
            bad,
            err
        );
        assert!(!err.contains("super-secret"), "{:?}: {}", bad, err);
        assert!(!err.contains("falling back"), "{:?}: {}", bad, err);
        assert!(!err.contains("ssh"), "{:?}: {}", bad, err);
    }

    login_saved(&t, &origin, "wrong-token");
    let (code, out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
        ],
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("cannot reach git endpoint"), "{}", err);
    assert!(err.contains("credential"), "{}", err);
    assert!(err.contains("zb auth login"), "{}", err);
    assert!(!err.contains("wrong-token") && !out.contains("wrong-token"));
    assert!(!err.contains(TOKEN) && !out.contains(TOKEN));
    assert_eq!(server.shutdown(), 0);
}

#[test]
fn sync_setup_existing_remote_mismatch_legacy_dir_and_attach_with_custom_name() {
    let t = T::new();
    let _server_dir = finding_repo(&t);
    let server = Serve::start(&t);
    let origin = server.url();
    login_saved(&t, &origin, TOKEN);
    let (client_root, dir) = client_finding_repo(&t);
    let expected_url = format!("{}/git/hackerone/acme/x", origin);

    assert_git_ok(
        git_at(
            &t,
            &dir,
            &["remote", "add", "host", "/nonexistent/old-path"],
            None,
        ),
        "add old remote",
    );
    let (code, _out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("/nonexistent/old-path"), "{}", err);
    assert!(err.contains(&expected_url), "{}", err);
    assert!(err.contains("git remote remove host"), "{}", err);
    let old = git_at(&t, &dir, &["remote", "get-url", "host"], None);
    assert_eq!(
        String::from_utf8_lossy(&old.stdout).trim(),
        "/nonexistent/old-path"
    );

    assert_git_ok(
        git_at(&t, &dir, &["remote", "remove", "host"], None),
        "remove old remote",
    );
    let (code, out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
            "--remote-name",
            "up",
        ],
    );
    assert_eq!(
        code, 0,
        "attach with custom remote failed: out={} err={}",
        out, err
    );
    assert!(out.contains("remote up ->"), "{}", out);
    assert!(
        out.contains("1/1"),
        "diverged ahead/behind expected: {}",
        out
    );
    let up = git_at(&t, &dir, &["remote", "get-url", "up"], None);
    assert_eq!(String::from_utf8_lossy(&up.stdout).trim(), expected_url);
    let helpers = git_at(
        &t,
        &dir,
        &["config", "--local", "--get-all", "credential.helper"],
        None,
    );
    assert!(helpers.status.success());
    assert_eq!(
        String::from_utf8_lossy(&helpers.stdout).lines().count(),
        1,
        "repo-local helper written"
    );

    fs::remove_dir_all(dir.join(".git")).unwrap();
    let (code, _out, err) = zb_at(
        &t,
        &client_root,
        &[
            "finding",
            "sync-setup",
            "hackerone/acme/x",
            "--url",
            origin.as_str(),
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("not a git repository"), "{}", err);
    assert!(err.contains("move"), "remedy named: {}", err);
    assert_eq!(
        fs::read_to_string(dir.join("FORM.md")).unwrap(),
        "client form\n",
        "legacy files untouched"
    );
    assert_eq!(server.shutdown(), 0);
}
