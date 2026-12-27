//! The client of a `zb serve` server: the saved credential, the MCP session
//! and the stdio proxy. Connections, TLS and deadlines are in `zb-http`.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zb_http::{read_head, Deadline, DeadlineStream, Head, HttpClient, HttpUrl, Transfer};

use crate::store::Store;
use crate::util::*;

const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const STREAM_READ_TIMEOUT: Duration = Duration::from_millis(1000);
const RECONNECT_BASE: Duration = Duration::from_millis(500);
const RECONNECT_MAX: Duration = Duration::from_secs(5);

/// [`zb_http::parse_url`] for the MCP endpoint: a URL without a path means
/// `/mcp`.
pub fn parse_mcp_url(input: &str) -> Res<HttpUrl> {
    let mut url = zb_http::parse_url(input)?;
    if url.path == "/" {
        url.path = "/mcp".to_string();
    }
    Ok(url)
}

#[derive(Clone)]
pub struct ServerClient {
    http: HttpClient,
    token: String,
    session: Arc<Mutex<Option<String>>>,
}

/// A saved token is interpolated into a header line: refuse anything that
/// could terminate it (CR/LF) or smuggle extra bytes.
fn header_safe_token(token: &str) -> Res<&str> {
    if token.is_empty() || token.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return zb_err(
            "saved credential is malformed (empty, whitespace or control characters); run: zb auth login",
        );
    }
    Ok(token)
}

impl ServerClient {
    pub fn new(url: HttpUrl, token: String) -> Self {
        ServerClient {
            http: HttpClient::new(url),
            token,
            session: Arc::new(Mutex::new(None)),
        }
    }

    fn capture_session(&self, reply: &zb_http::HttpReply) {
        if reply.status != 200 {
            return;
        }
        let Some(sid) = reply.header("mcp-session-id") else {
            return;
        };
        let sid = sid.trim();
        if sid.is_empty() || sid.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return;
        }
        if let Ok(mut guard) = self.session.lock() {
            *guard = Some(sid.to_string());
        }
    }

    fn session_header(&self) -> Option<(&'static str, String)> {
        let guard = self.session.lock().ok()?;
        guard.clone().map(|sid| ("Mcp-Session-Id", sid))
    }

    /// POST one JSON-RPC message to /mcp. Ok(None) is a 202 (notification only).
    pub fn post_jsonrpc(&self, payload: &[u8]) -> Res<Option<Vec<u8>>> {
        self.post_jsonrpc_with_deadline(payload, Deadline::new(CALL_TIMEOUT))
    }

    fn post_jsonrpc_with_deadline(
        &self,
        payload: &[u8],
        deadline: Deadline,
    ) -> Res<Option<Vec<u8>>> {
        let stream = self.http.connect(deadline)?;
        let token = header_safe_token(&self.token)?;
        let mut headers: Vec<(&str, String)> = self.session_header().into_iter().collect();
        headers.push(("Content-Type", "application/json".to_string()));
        let request = Head {
            method: "POST",
            target: &self.http.url().path,
            bearer: Some(token),
            accept: Some("application/json, text/event-stream"),
            headers: &headers,
        };
        let reply = self.http.exchange(stream, &request, Some(payload))?;
        self.capture_session(&reply);
        match reply.status {
            200 => {
                let is_sse = reply
                    .header("content-type")
                    .map(|v| v.to_ascii_lowercase().contains("text/event-stream"))
                    .unwrap_or(false);
                if is_sse {
                    let text = String::from_utf8_lossy(&reply.body);
                    let data = text
                        .lines()
                        .find_map(|line| line.strip_prefix("data:"))
                        .map(|data| data.trim_start().to_string());
                    match data {
                        Some(data) => Ok(Some(data.into_bytes())),
                        None => zb_err("server sent an empty event stream response"),
                    }
                } else {
                    Ok(Some(reply.body))
                }
            }
            202 => Ok(None),
            401 => zb_err(format!(
                "unauthorized: server rejected the saved credential (401); run: zb auth login --url {}",
                self.http.url().key()
            )),
            other => zb_err(format!(
                "server {} returned HTTP {}",
                self.http.url().key(),
                other
            )),
        }
    }

    fn open_event_stream(
        &self,
        last_event_id: Option<&str>,
    ) -> Res<BufReader<DeadlineStream>> {
        let deadline = Deadline::new(CALL_TIMEOUT);
        let mut stream = self.http.connect(deadline)?;
        let token = header_safe_token(&self.token)?;
        let headers: Vec<(&str, String)> = last_event_id_header(last_event_id)
            .into_iter()
            .chain(self.session_header())
            .collect();
        let request = Head {
            method: "GET",
            target: &self.http.url().path,
            bearer: Some(token),
            accept: Some("text/event-stream"),
            headers: &headers,
        };
        self.http.send(&mut stream, &request, None)?;
        let mut reader = BufReader::new(stream);
        let (status, headers) = read_head(&mut reader)?;
        if status == 401 {
            return zb_err("unauthorized: server rejected the saved credential (401)");
        }
        if status != 200 {
            return zb_err(format!("event stream returned HTTP {}", status));
        }
        let is_sse = headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.to_ascii_lowercase().contains("text/event-stream"))
            .unwrap_or(false);
        if !is_sse {
            return zb_err("event stream response is not text/event-stream");
        }
        reader
            .get_mut()
            .set_streaming_read_timeout(STREAM_READ_TIMEOUT)?;
        Ok(reader)
    }

    /// [`HttpClient::start_transfer`] with the saved credential. `headers`
    /// must be free of control characters.
    pub fn start_transfer(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, String)],
    ) -> Res<Transfer> {
        let token = header_safe_token(&self.token)?;
        self.http.start_transfer(&Head {
            method,
            target,
            bearer: Some(token),
            accept: None,
            headers,
        })
    }
}

fn token_for_key(credentials: &Value, key: &str) -> Option<String> {
    credentials
        .get("servers")
        .and_then(|s| s.get(key))
        .and_then(|e| e.get("token"))
        .and_then(|t| t.as_str())
        .map(|t| t.to_string())
}

fn saved_client_with(url: HttpUrl, credentials: &Value) -> Res<ServerClient> {
    let key = url.key();
    let token = token_for_key(credentials, &key).ok_or_else(|| {
        format!(
            "no saved credential for {}; run: zb auth login --url {}",
            key, key
        )
    })?;
    Ok(ServerClient::new(url, token))
}

/// A client for `url` with the credential `zb auth login` saved for it.
pub fn saved_client(url: HttpUrl) -> Res<ServerClient> {
    let credentials = crate::auth::load_credentials()?;
    saved_client_with(url, &credentials)
}

fn valid_event_id(id: &str) -> Option<&str> {
    let id = id.trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_graphic()) {
        return None;
    }
    Some(id)
}

fn last_event_id_header(last_event_id: Option<&str>) -> Option<(&'static str, String)> {
    last_event_id
        .and_then(valid_event_id)
        .map(|id| ("Last-Event-ID", id.to_string()))
}

fn forward_events(client: &ServerClient, stop: &AtomicBool, out: &Mutex<std::io::Stdout>) {
    let mut last_event_id: Option<String> = None;
    let mut backoff = RECONNECT_BASE;
    while !stop.load(Ordering::SeqCst) {
        let mut reader = match client.open_event_stream(last_event_id.as_deref()) {
            Ok(reader) => {
                backoff = RECONNECT_BASE;
                reader
            }
            Err(e) => {
                if e.starts_with("unauthorized:") {
                    // A rejected credential never heals by retrying.
                    eprintln!("zb mcp proxy: {}", e);
                    return;
                }
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(RECONNECT_MAX);
                continue;
            }
        };
        let mut line = String::new();
        loop {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let text = line.trim_end_matches(['\r', '\n']);
                    if let Some(data) = text.strip_prefix("data:") {
                        let data = data.trim_start();
                        if let Ok(mut lock) = out.lock() {
                            let _ = writeln!(lock, "{}", data);
                            let _ = lock.flush();
                        }
                    }
                    if let Some(id) = text.strip_prefix("id:") {
                        if let Some(id) = valid_event_id(id) {
                            last_event_id = Some(id.to_string());
                        }
                    }
                    line.clear();
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => break,
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

enum InitVerdict {
    Accept,
    Reject(String),
    ErrorResponse,
}

/// Adds this client's zb_api capabilities to an initialize request;
/// returns the wire line and whether it was an initialize request.
fn prepare_proxy_line(line: &str) -> (String, bool) {
    let Ok(mut value) = serde_json::from_str::<Value>(line) else {
        return (line.to_string(), false);
    };
    if value.get("method").and_then(|m| m.as_str()) != Some("initialize") {
        return (line.to_string(), false);
    }
    let Some(obj) = value.as_object_mut() else {
        return (line.to_string(), true);
    };
    let params = obj
        .entry("params".to_string())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if !params.is_object() {
        *params = Value::Object(serde_json::Map::new());
    }
    let capabilities = params
        .as_object_mut()
        .expect("params object")
        .entry("capabilities".to_string())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if !capabilities.is_object() {
        *capabilities = Value::Object(serde_json::Map::new());
    }
    capabilities
        .as_object_mut()
        .expect("capabilities object")
        .insert("zb_api".to_string(), zb_mcp::zb_api_capabilities());
    (value.to_string(), true)
}

/// Read a `save_snapshot` capture file on the client machine and carry its
/// contents in the private `payloadB64` field, so the server never reads a
/// client path. Other lines pass through unchanged.
fn prepare_capture_line(line: &str, roots: &[std::path::PathBuf]) -> Result<String, String> {
    let mut value: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => return Ok(line.to_string()),
    };
    if value.get("method").and_then(|m| m.as_str()) != Some("tools/call") {
        return Ok(line.to_string());
    }
    let Some(params) = value.get_mut("params").and_then(Value::as_object_mut) else {
        return Ok(line.to_string());
    };
    if params.get("name").and_then(Value::as_str) != Some("save_snapshot") {
        return Ok(line.to_string());
    }
    let Some(args) = params.get_mut("arguments").and_then(Value::as_object_mut) else {
        return Ok(line.to_string());
    };
    let Some(file_value) = args.get("file").cloned() else {
        return Ok(line.to_string());
    };
    if args.get("notStated").and_then(Value::as_bool) == Some(true) {
        return Err("save_snapshot: pass `file` or `notStated`, not both".to_string());
    }
    if args.contains_key("payloadB64") {
        return Err("save_snapshot: `payloadB64` is internal; pass `file`".to_string());
    }
    let file = file_value
        .as_str()
        .ok_or_else(|| "save_snapshot: `file` must be a string".to_string())?;
    let payload = crate::snapshots::read_snapshot_payload_file(file, roots)
        .map_err(|e| format!("save_snapshot: {}", e))?;
    let raw = serde_json::to_string(&json!({"text": payload.text, "html": payload.html}))
        .map_err(|e| format!("save_snapshot payload: {}", e))?;
    args.remove("file");
    args.insert(
        "payloadB64".to_string(),
        Value::String(crate::snapshots::base64_encode(raw.as_bytes())),
    );
    Ok(value.to_string())
}

fn server_init_verdict(body: &str) -> Option<InitVerdict> {
    let value: Value = serde_json::from_str(body).ok()?;
    if value.get("error").is_some() {
        return Some(InitVerdict::ErrorResponse);
    }
    let result = value.get("result")?;
    let api = result
        .get("capabilities")
        .and_then(|c| c.get("zb_api"));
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
    if (zb_core::MIN_SUPPORTED_PROTOCOL..=zb_core::MAX_SUPPORTED_PROTOCOL).contains(&protocol) {
        return Some(InitVerdict::Accept);
    }
    Some(InitVerdict::Reject(format!(
        "zb mcp proxy: server api version mismatch: server protocol {}, api {}; own protocol {}, api {}; required protocol range [{}, {}]; upgrade the server (pre-versioning servers report protocol 0)",
        protocol,
        if api_version.is_empty() {
            "<absent>"
        } else {
            &api_version
        },
        zb_core::PROTOCOL_VERSION,
        zb_core::API_VERSION,
        zb_core::MIN_SUPPORTED_PROTOCOL,
        zb_core::MAX_SUPPORTED_PROTOCOL
    )))
}

/// True for the server's session gate refusal, sent for a session it does not
/// know (it keeps them in memory, so a restart drops them all). The gate answers
/// before dispatch: a request refused this way never ran and is safe to resend.
fn session_refused(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    value["error"]["code"] == -32602
        && value["error"]["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("zb api version negotiation required"))
}

/// Why the proxy must not use the session a replayed initialize opened.
fn reinit_refusal(body: &[u8]) -> Option<String> {
    const LOST: &str =
        "zb mcp proxy: server refused to open a new session after the old one was lost";
    match server_init_verdict(&String::from_utf8_lossy(body)) {
        Some(InitVerdict::Accept) => None,
        Some(InitVerdict::Reject(message)) => Some(message),
        Some(InitVerdict::ErrorResponse) => {
            let reply: Value = serde_json::from_slice(body).unwrap_or_default();
            let reason = reply["error"]["message"].as_str().unwrap_or("no message");
            Some(format!("{LOST}: {reason}"))
        }
        None => Some(LOST.to_string()),
    }
}

/// An error response echoing the request's JSON-RPC id (string or number);
/// notifications and lines without a usable id get no response.
fn proxy_error_line(request: &str, message: &str) -> Option<String> {
    let value: Value = serde_json::from_str(request).ok()?;
    let id = value.get("id")?;
    if !matches!(id, Value::String(_) | Value::Number(_)) {
        return None;
    }
    Some(
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32000, "message": message},
        })
        .to_string(),
    )
}

pub fn cmd_mcp_proxy(store: &Store, url: Option<&str>) -> Res<i32> {
    let url_text = url.ok_or("mcp proxy requires --url <http://host:port or https://host:port>")?;
    let client = saved_client(parse_mcp_url(url_text)?)?;
    let payload_roots = crate::snapshots::snapshot_payload_roots(Some(&store.root));
    let stop = Arc::new(AtomicBool::new(false));
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let stream = {
        let client = client.clone();
        let stop = stop.clone();
        let out = out.clone();
        std::thread::spawn(move || forward_events(&client, &stop, &out))
    };
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut code = 0;
    let mut init_pending = false;
    let mut accepted_init: Option<String> = None;
    loop {
        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("zb mcp proxy: {}", os_error_text(&e));
                code = 1;
                break;
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (wire, is_init) = prepare_proxy_line(trimmed);
        let wire = match prepare_capture_line(&wire, &payload_roots) {
            Ok(wire) => wire,
            Err(message) => {
                if let Some(response) = proxy_error_line(trimmed, &message) {
                    if let Ok(mut lock) = out.lock() {
                        let _ = writeln!(lock, "{}", response);
                        let _ = lock.flush();
                    }
                }
                continue;
            }
        };
        if is_init {
            init_pending = true;
        }
        let mut reply = client.post_jsonrpc(wire.as_bytes());
        if let (Some(init), Ok(Some(body))) = (&accepted_init, &reply) {
            if !is_init && session_refused(body) {
                reply = match client.post_jsonrpc(init.as_bytes()) {
                    Ok(init_reply) => {
                        if let Some(message) = reinit_refusal(&init_reply.unwrap_or_default()) {
                            if let Some(response) = proxy_error_line(trimmed, &message) {
                                if let Ok(mut lock) = out.lock() {
                                    let _ = writeln!(lock, "{}", response);
                                    let _ = lock.flush();
                                }
                            }
                            eprintln!("{}", message);
                            code = 1;
                            break;
                        }
                        client.post_jsonrpc(wire.as_bytes())
                    }
                    Err(e) => Err(e),
                };
            }
        }
        match reply {
            Ok(Some(body)) => {
                if init_pending {
                    init_pending = false;
                    let body_text = String::from_utf8_lossy(&body).into_owned();
                    match server_init_verdict(&body_text) {
                        Some(InitVerdict::Reject(message)) => {
                            eprintln!("{}", message);
                            code = 1;
                            break;
                        }
                        Some(InitVerdict::ErrorResponse) => {
                            if let Ok(mut lock) = out.lock() {
                                let _ = lock.write_all(&body);
                                let _ = lock.write_all(b"\n");
                                let _ = lock.flush();
                            }
                            code = 1;
                            break;
                        }
                        None => {
                            eprintln!(
                                "zb mcp proxy: server api version mismatch: malformed initialize response (no zb_api verdict); own protocol {}, api {}; required protocol range [{}, {}]; upgrade the server",
                                zb_core::PROTOCOL_VERSION,
                                zb_core::API_VERSION,
                                zb_core::MIN_SUPPORTED_PROTOCOL,
                                zb_core::MAX_SUPPORTED_PROTOCOL
                            );
                            code = 1;
                            break;
                        }
                        Some(InitVerdict::Accept) => accepted_init = Some(wire),
                    }
                }
                if let Ok(mut lock) = out.lock() {
                    let _ = lock.write_all(&body);
                    let _ = lock.write_all(b"\n");
                    let _ = lock.flush();
                }
            }
            Ok(None) => {
                init_pending = false;
            }
            Err(e) => {
                init_pending = false;
                if let Some(response) = proxy_error_line(trimmed, &e) {
                    if let Ok(mut lock) = out.lock() {
                        let _ = writeln!(lock, "{}", response);
                        let _ = lock.flush();
                    }
                }
                if e.starts_with("unauthorized:") {
                    eprintln!("zb mcp proxy: {}", e);
                    code = 1;
                    break;
                }
            }
        }
    }
    stop.store(true, Ordering::SeqCst);
    let _ = stream.join();
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn proxy_line_injects_own_zb_api_into_initialize() {
        let (wire, is_init) = prepare_proxy_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{},"clientInfo":{"name":"x"}}}"#,
        );
        assert!(is_init);
        let v: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(v["params"]["capabilities"]["zb_api"]["protocol"], json!(1));
        assert_eq!(v["params"]["capabilities"]["zb_api"]["api"], json!(zb_core::API_VERSION));
        assert_eq!(v["params"]["clientInfo"]["name"], json!("x"));
        let (wire2, is_init2) = prepare_proxy_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
        assert!(!is_init2);
        assert_eq!(wire2, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    }

    #[test]
    fn server_init_verdict_accepts_matching_and_rejects_absent_and_99() {
        let matching = json!({"jsonrpc": "2.0", "id": 1, "result": {"capabilities": {"zb_api": zb_mcp::zb_api_capabilities()}}})
            .to_string();
        assert!(matches!(
            server_init_verdict(&matching),
            Some(InitVerdict::Accept)
        ));
        let absent = json!({"jsonrpc": "2.0", "id": 1, "result": {"capabilities": {"tools": {}}}}).to_string();
        match server_init_verdict(&absent) {
            Some(InitVerdict::Reject(msg)) => {
                assert!(msg.contains("server protocol 0"), "{}", msg);
                assert!(msg.contains("own protocol 1"), "{}", msg);
                assert!(msg.contains("[1, 1]"), "{}", msg);
            }
            other => panic!("expected reject, got {:?}", matches!(other, Some(InitVerdict::Accept))),
        }
        let p99 = json!({"jsonrpc": "2.0", "id": 1, "result": {"capabilities": {"zb_api": {"protocol": 99, "api": "9.9.9"}}}}).to_string();
        match server_init_verdict(&p99) {
            Some(InitVerdict::Reject(msg)) => {
                assert!(msg.contains("server protocol 99"), "{}", msg);
                assert!(msg.contains("api 9.9.9"), "{}", msg);
                assert!(msg.contains("[1, 1]"), "{}", msg);
            }
            _ => panic!("expected reject for protocol 99"),
        }
        // Malformed or result-less initialize bodies yield no verdict; the
        // proxy loop fails closed on None instead of forwarding.
        assert!(server_init_verdict("not json").is_none());
        assert!(server_init_verdict("{\"jsonrpc\":\"2.0\",\"id\":1}").is_none());
        let err = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32602, "message": "no"}}).to_string();
        assert!(matches!(
            server_init_verdict(&err),
            Some(InitVerdict::ErrorResponse)
        ));
    }

    #[test]
    fn parse_mcp_url_defaults_the_path_to_mcp() {
        assert_eq!(parse_mcp_url("http://127.0.0.1:8765").unwrap().path, "/mcp");
        assert_eq!(parse_mcp_url("https://example.com/").unwrap().path, "/mcp");
        assert_eq!(
            parse_mcp_url("http://example.com:81/custom").unwrap().path,
            "/custom"
        );
    }

    #[test]
    fn saved_client_uses_only_the_login_for_the_same_scheme_origin() {
        let http_only = json!({"version": 1, "servers": {
            "http://127.0.0.1:8765": {"token": "http-secret-token"}
        }});
        let https_url = parse_mcp_url("https://127.0.0.1:8765").unwrap();
        let err = saved_client_with(https_url, &http_only)
            .err()
            .expect("an http login must not be used for https");
        assert!(
            err.contains("no saved credential for https://127.0.0.1:8765"),
            "{err}"
        );
        assert!(!err.contains("http-secret-token"), "{err}");

        let https_only = json!({"version": 1, "servers": {
            "https://127.0.0.1:8765": {"token": "https-secret-token"}
        }});
        let client =
            saved_client_with(parse_mcp_url("https://127.0.0.1:8765").unwrap(), &https_only).unwrap();
        assert_eq!(client.token, "https-secret-token");
        assert_eq!(client.http.url().key(), "https://127.0.0.1:8765");
        let err = saved_client_with(parse_mcp_url("http://127.0.0.1:8765").unwrap(), &https_only)
            .err()
            .expect("an https login must not be used for http");
        assert!(
            err.contains("no saved credential for http://127.0.0.1:8765"),
            "{err}"
        );
    }

    #[test]
    fn last_event_id_resumes_but_never_injects_headers() {
        assert_eq!(
            last_event_id_header(Some("7")),
            Some(("Last-Event-ID", "7".to_string()))
        );
        assert_eq!(last_event_id_header(None), None);
        assert_eq!(
            last_event_id_header(Some("7\r\nX-Injected: 1")),
            None,
            "control characters must not reach a header"
        );
        assert_eq!(last_event_id_header(Some("")), None);
    }

    #[test]
    fn bearer_tokens_with_control_characters_are_refused() {
        assert_eq!(header_safe_token("abc-123_XYZ").unwrap(), "abc-123_XYZ");
        for bad in ["", "abc\r\nX-Injected: 1", "abc def", "abc\tdef"] {
            let err = header_safe_token(bad).unwrap_err();
            assert!(err.contains("credential"), "{:?}: {}", bad, err);
        }
    }

    #[test]
    fn proxy_error_line_echoes_string_or_numeric_id_and_skips_notifications() {
        let number = proxy_error_line(
            r#"{"jsonrpc":"2.0","id":42,"method":"tools/list"}"#,
            "boom",
        )
        .expect("numeric id is echoed");
        let parsed: Value = serde_json::from_str(&number).unwrap();
        assert_eq!(parsed["jsonrpc"], json!("2.0"));
        assert_eq!(parsed["id"], json!(42));
        assert_eq!(parsed["error"]["code"], json!(-32000));
        assert_eq!(parsed["error"]["message"], json!("boom"));

        let string = proxy_error_line(
            r#"{"jsonrpc":"2.0","id":"req-abc","method":"tools/list"}"#,
            "boom",
        )
        .expect("string id is echoed");
        let parsed: Value = serde_json::from_str(&string).unwrap();
        assert_eq!(parsed["id"], json!("req-abc"));

        assert!(
            proxy_error_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, "boom")
                .is_none(),
            "notifications get no response"
        );
        assert!(
            proxy_error_line(r#"{"jsonrpc":"2.0","id":null,"method":"tools/list"}"#, "boom")
                .is_none(),
            "a null id is never emitted"
        );
        assert!(proxy_error_line("not json", "boom").is_none());
    }

    fn local_client(port: u16) -> ServerClient {
        ServerClient::new(
            parse_mcp_url(&format!("http://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        )
    }

    #[test]
    fn proxied_request_times_out_when_server_stalls() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(800));
        });
        let client = local_client(port);
        let deadline = Deadline::new(Duration::from_millis(200));
        let started = Instant::now();
        let err = client
            .post_jsonrpc_with_deadline(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                deadline,
            )
            .expect_err("stalled server must time out");
        let elapsed = started.elapsed();
        assert!(err.contains("timed out"), "{}", err);
        assert!(elapsed < Duration::from_millis(700), "took {:?}", elapsed);
        handle.join().unwrap();
    }

    /// Answers one connection per reply, in order, and returns the requests.
    fn serve(replies: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            replies
                .into_iter()
                .map(|reply| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut request = String::new();
                    let mut length = 0usize;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap() == 0 {
                            break;
                        }
                        request.push_str(&line);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(value) = line.strip_prefix("Content-Length: ") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                    let mut body = vec![0u8; length];
                    std::io::Read::read_exact(&mut reader, &mut body).unwrap();
                    request.push_str(&String::from_utf8(body).unwrap());
                    stream.write_all(reply.as_bytes()).unwrap();
                    request
                })
                .collect()
        });
        (port, handle)
    }

    #[test]
    fn requests_carry_the_bearer_and_reuse_the_session() {
        let ok = "HTTP/1.1 200 OK\r\nMcp-Session-Id: sid-123\r\nContent-Length: 2\r\n\r\n{}";
        let events = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n";
        let (port, handle) = serve(vec![ok.to_string(), ok.to_string(), events.to_string()]);
        let client = local_client(port);
        client.post_jsonrpc(b"{}").unwrap();
        client.post_jsonrpc(b"{}").unwrap();
        client.open_event_stream(Some("7")).unwrap();
        let seen = handle.join().unwrap();
        let start = format!("HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer test-token\r\n");
        let post = format!("POST /mcp {start}Accept: application/json, text/event-stream\r\nConnection: close\r\n");
        let json = "Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(seen[0], format!("{post}{json}"));
        assert_eq!(seen[1], format!("{post}Mcp-Session-Id: sid-123\r\n{json}"));
        assert_eq!(
            seen[2],
            format!("GET /mcp {start}Accept: text/event-stream\r\nConnection: close\r\nLast-Event-ID: 7\r\nMcp-Session-Id: sid-123\r\n\r\n")
        );
    }

    #[test]
    fn a_quiet_event_stream_read_times_out() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n")
                .unwrap();
            std::thread::sleep(Duration::from_millis(2000));
        });
        let mut reader = local_client(port).open_event_stream(None).unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "data: 1\n");
        let err = reader.read_line(&mut String::new()).unwrap_err();
        assert!(
            matches!(
                err.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            "{err:?}"
        );
        handle.join().unwrap();
    }

    #[test]
    fn redirects_are_errors_that_never_name_the_token() {
        let found = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/mcp\r\nContent-Length: 0\r\n\r\n";
        let (port, handle) = serve(vec![found.to_string(), found.to_string()]);
        let client = local_client(port);
        let err = client.post_jsonrpc(b"{}").unwrap_err();
        assert_eq!(err, format!("server http://127.0.0.1:{port} returned HTTP 302"));
        let err = client.open_event_stream(None).unwrap_err();
        assert_eq!(err, "event stream returned HTTP 302");
        handle.join().unwrap();
    }
}
