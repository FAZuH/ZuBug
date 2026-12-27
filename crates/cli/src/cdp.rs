//! Login-browser snapshot capture over CDP.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::client::client_with_config;
use tungstenite::http::Request;
use tungstenite::{Message, WebSocket};

use crate::net::{decode_entities, redirected_to_login_wall};
use crate::store::Store;
use crate::util::*;

const CDP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const NAVIGATION_TIMEOUT: Duration = Duration::from_secs(30);
const EVALUATE_TIMEOUT: Duration = Duration::from_secs(5);
const HARD_CAP: Duration = Duration::from_secs(45);
const SETTLE_WINDOW: Duration = Duration::from_secs(2);
const SETTLE_POLL: Duration = Duration::from_millis(250);
const LOCK_WAIT_MS: u64 = 30_000;
const LOCK_STALE_SECS: u64 = 120;

const VISIBLE_TEXT_JS: &str = "(() => { const b = document.body; if (b) return b.innerText; const d = document.documentElement; return d ? d.innerText : ''; })()";
const HTML_JS: &str = "document.documentElement ? document.documentElement.outerHTML : ''";
const LOGIN_WALL_JS: &str = r#"(() => {
  const visible = (el) => {
    const view = el.ownerDocument && el.ownerDocument.defaultView ? el.ownerDocument.defaultView : window;
    const style = view.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse') return false;
    if (typeof el.checkVisibility === 'function' && !el.checkVisibility({checkOpacity: true, checkVisibilityCSS: true})) return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };
  const identifier = (el) => {
    const autocomplete = (el.getAttribute('autocomplete') || '').toLowerCase().split(/\s+/);
    if (autocomplete.includes('username')) return true;
    const names = new Set(['username','user_name','user-name','userid','user_id','user-id','user','login','loginname','login_name','identifier','account','account_name','accountname']);
    const name = (el.getAttribute('name') || '').toLowerCase();
    const id = (el.getAttribute('id') || '').toLowerCase();
    return names.has(name) || names.has(id);
  };
  const scan = (root, seen) => {
    if (!root || seen.has(root)) return '';
    seen.add(root);
    const elements = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const el of elements) {
      const tag = (el.tagName || '').toLowerCase();
      if (tag === 'input') {
        const type = (el.getAttribute('type') || 'text').toLowerCase();
        if (type === 'password') {
          if (visible(el)) return 'password';
        } else if (['text','email','tel','search','url'].includes(type) && visible(el) && identifier(el)) {
          return 'username';
        }
      }
      if (el.shadowRoot) {
        const found = scan(el.shadowRoot, seen);
        if (found) return found;
      }
      if (tag === 'iframe' || tag === 'frame') {
        let doc = null;
        try { doc = el.contentDocument; } catch (e) { doc = null; }
        if (doc) {
          const found = scan(doc, seen);
          if (found) return found;
        }
      }
    }
    return '';
  };
  return scan(document, new Set());
})()"#;

pub struct LoginCapture {
    pub html: String,
    pub text: String,
}

struct LoginConfig {
    cdp_host: String,
    cdp_port: u16,
    hosts: Vec<String>,
}

fn duration_env(name: &str, default: Duration) -> Duration {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(default)
}

fn normalize_host_entry(entry: &str) -> String {
    let entry = entry.trim().trim_end_matches('.').to_ascii_lowercase();
    if let Some(rest) = entry.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return rest[..end].to_string();
        }
    }
    if let Some((host, port)) = entry.rsplit_once(':') {
        if !host.contains(':') && !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            return host.to_string();
        }
    }
    entry
}

fn parse_hosts(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(normalize_host_entry)
        .filter(|entry| !entry.is_empty())
        .collect()
}

fn host_allowed(hosts: &[String], host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    hosts.iter().any(|entry| {
        if let Some(suffix) = entry.strip_prefix('.') {
            host.len() > suffix.len()
                && host.ends_with(suffix)
                && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
        } else {
            host == *entry
        }
    })
}

fn url_scheme(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let end = trimmed.find(|c: char| matches!(c, ':' | '/' | '?' | '#'))?;
    if trimmed.as_bytes().get(end) != Some(&b':') {
        return None;
    }
    let scheme = &trimmed[..end];
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

fn check_url(hosts: &[String], url: &str) -> Res<()> {
    let scheme = url_scheme(url).unwrap_or_default();
    if scheme != "http" && scheme != "https" {
        return zb_err(format!(
            "snapshot fetch refused: scheme '{}' is not allowed; only http and https",
            if scheme.is_empty() {
                "unknown"
            } else {
                &scheme
            }
        ));
    }
    let parsed = zb_http::parse_url(url)?;
    if !host_allowed(hosts, &parsed.host) {
        return zb_err(format!(
            "snapshot fetch refused: {} is not in ZB_LOGIN_BROWSER_HOSTS",
            url_text(url)
        ));
    }
    Ok(())
}

fn parse_cdp_endpoint(raw: &str) -> Res<(String, u16)> {
    let lower = raw.to_ascii_lowercase();
    let normalized = if lower.starts_with("ws://") {
        format!("http://{}", &raw["ws://".len()..])
    } else if lower.starts_with("wss://") {
        return zb_err("login browser CDP URL must be ws:// or http://, not wss:// (no TLS)");
    } else {
        raw.to_string()
    };
    let parsed = zb_http::parse_url(&normalized)
        .map_err(|e| format!("login browser CDP URL is invalid: {}", e))?;
    if parsed.scheme != "http" {
        return zb_err("login browser CDP URL must be http:// or ws://");
    }
    Ok((parsed.host, parsed.port))
}

fn load_config() -> Res<LoginConfig> {
    let url = std::env::var("ZB_LOGIN_BROWSER_CDP_URL").unwrap_or_default();
    let hosts_raw = std::env::var("ZB_LOGIN_BROWSER_HOSTS").unwrap_or_default();
    let hosts = parse_hosts(&hosts_raw);
    if url.trim().is_empty() || hosts.is_empty() {
        return zb_err(
            "login browser not configured: set ZB_LOGIN_BROWSER_CDP_URL and ZB_LOGIN_BROWSER_HOSTS on the zb server",
        );
    }
    let (cdp_host, cdp_port) = parse_cdp_endpoint(url.trim())?;
    Ok(LoginConfig {
        cdp_host,
        cdp_port,
        hosts,
    })
}

fn acquire_login_lock(store: &Store) -> Res<FileLock> {
    let path = store.root.join(".locks/login-browser.lock");
    let wait_ms = std::env::var("ZB_LOGIN_BROWSER_LOCK_WAIT_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(LOCK_WAIT_MS);
    let retries = (wait_ms / FILE_LOCK_SLEEP_MS).max(1) as u32;
    acquire_file_lock_retrying(&path, "login browser busy", LOCK_STALE_SECS, retries)
}

fn ws_key() -> String {
    let mut bytes = [0u8; 16];
    let mut filled = false;
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        filled = file.read_exact(&mut bytes).is_ok();
    }
    if !filled {
        let seed = format!(
            "{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            std::thread::current().name().unwrap_or("")
        );
        let hash = sha256_hex(seed.as_bytes());
        bytes.copy_from_slice(&hash.as_bytes()[..16]);
    }
    zb_core::snapshots::base64_encode(&bytes)
}

fn resolve_addrs(host: &str, port: u16, deadline: Instant) -> Res<Vec<SocketAddr>> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return zb_err("login browser capture timed out (hard cap reached)");
    }
    let (tx, rx) = mpsc::channel();
    let host_owned = host.to_string();
    std::thread::spawn(move || {
        let result = (host_owned.as_str(), port)
            .to_socket_addrs()
            .map(|addrs| addrs.collect::<Vec<_>>());
        let _ = tx.send(result);
    });
    match rx.recv_timeout(remaining) {
        Ok(Ok(addrs)) => Ok(addrs),
        Ok(Err(e)) => zb_err(format!(
            "login browser CDP address {}:{}: {}",
            host, port, e
        )),
        Err(_) => zb_err("login browser capture timed out (hard cap reached)"),
    }
}

fn tcp_connect(host: &str, port: u16, deadline: Instant) -> Res<TcpStream> {
    let addrs = resolve_addrs(host, port, deadline)?;
    if addrs.is_empty() {
        return zb_err(format!(
            "login browser CDP address {}:{} resolved to no addresses",
            host, port
        ));
    }
    let mut last_err = None;
    for addr in addrs {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = CDP_CONNECT_TIMEOUT.min(remaining);
        if timeout.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(e) => last_err = Some(e),
        }
    }
    zb_err(format!(
        "cannot connect to login browser CDP at {}:{}: {}",
        host,
        port,
        last_err
            .map(|e| os_error_text(&e))
            .unwrap_or_else(|| "timed out".to_string())
    ))
}

fn find_header_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

fn parse_content_length(head: &[u8]) -> Option<usize> {
    let head = String::from_utf8_lossy(head);
    for line in head.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("content-length") {
            return value.trim().parse().ok();
        }
    }
    None
}

fn ws_path_from_url(url: &str) -> Res<String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("wss://") {
        return zb_err("login browser CDP websocket URL uses wss://; TLS is not supported");
    }
    let rest = if lower.starts_with("ws://") {
        &trimmed["ws://".len()..]
    } else if lower.starts_with("http://") {
        &trimmed["http://".len()..]
    } else {
        return zb_err("login browser CDP websocket URL must start with ws://");
    };
    match rest.find('/') {
        Some(index) => Ok(rest[index..].to_string()),
        None => Ok("/".to_string()),
    }
}

fn fetch_ws_path(config: &LoginConfig, deadline: Instant) -> Res<String> {
    let mut stream = tcp_connect(&config.cdp_host, config.cdp_port, deadline)?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let timeout = CDP_CONNECT_TIMEOUT.min(remaining);
    if timeout.is_zero() {
        return zb_err("login browser capture timed out (hard cap reached)");
    }
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| os_error_text(&e))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|e| os_error_text(&e))?;
    let request = "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("login browser CDP HTTP request failed: {}", e))?;
    let _ = stream.flush();
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let max = 1024 * 1024;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if raw.len() > max {
                    return zb_err("login browser CDP /json/version response is too large");
                }
                if let Some(head_end) = find_header_end(&raw) {
                    if let Some(length) = parse_content_length(&raw[..head_end]) {
                        if raw.len() >= head_end + length {
                            break;
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return zb_err(format!(
                    "login browser CDP /json/version read failed: {}",
                    e
                ))
            }
        }
    }
    let head_end = find_header_end(&raw)
        .ok_or_else(|| "login browser CDP /json/version returned no HTTP headers".to_string())?;
    let head = String::from_utf8_lossy(&raw[..head_end]);
    let status: u16 = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    if status != 200 {
        return zb_err(format!(
            "login browser CDP /json/version returned HTTP {}",
            status
        ));
    }
    let body = &raw[head_end..];
    let body = match parse_content_length(&raw[..head_end]) {
        Some(length) => &body[..body.len().min(length)],
        None => body,
    };
    let value: Value = serde_json::from_slice(body).map_err(|e| {
        format!(
            "login browser CDP /json/version returned invalid JSON: {}",
            e
        )
    })?;
    let ws_url = value
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| "login browser CDP /json/version has no webSocketDebuggerUrl".to_string())?;
    ws_path_from_url(ws_url)
}

struct Cdp {
    ws: WebSocket<TcpStream>,
    next_id: u64,
    events: VecDeque<Value>,
    deadline: Instant,
}

impl Cdp {
    fn connect(config: &LoginConfig, deadline: Instant) -> Res<Cdp> {
        let ws_path = fetch_ws_path(config, deadline)?;
        let authority = if config.cdp_host.contains(':') {
            format!("[{}]:{}", config.cdp_host, config.cdp_port)
        } else {
            format!("{}:{}", config.cdp_host, config.cdp_port)
        };
        let ws_url = format!("ws://{}{}", authority, ws_path);
        let stream = tcp_connect(&config.cdp_host, config.cdp_port, deadline)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = CDP_CONNECT_TIMEOUT.min(remaining);
        if timeout.is_zero() {
            return zb_err("login browser capture timed out (hard cap reached)");
        }
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| os_error_text(&e))?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| os_error_text(&e))?;
        let uri: tungstenite::http::Uri = ws_url
            .parse()
            .map_err(|e| format!("login browser CDP websocket URL is invalid: {}", e))?;
        let request = Request::builder()
            .method("GET")
            .uri(uri)
            .header("Host", "127.0.0.1")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", ws_key())
            .body(())
            .map_err(|e| format!("login browser CDP request failed: {}", e))?;
        let (ws, _response) = client_with_config(request, stream, None)
            .map_err(|e| format!("login browser CDP websocket handshake failed: {}", e))?;
        Ok(Cdp {
            ws,
            next_id: 1,
            events: VecDeque::new(),
            deadline,
        })
    }

    fn timeout_error(&self) -> String {
        "login browser capture timed out (hard cap reached)".to_string()
    }

    fn remaining(&self) -> Res<Duration> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(self.timeout_error());
        }
        Ok(self.deadline - now)
    }

    fn read_message(&mut self, wait: Duration) -> Res<Option<Value>> {
        let wait = wait.min(self.remaining()?);
        if wait.is_zero() {
            return Err(self.timeout_error());
        }
        self.ws
            .get_mut()
            .set_read_timeout(Some(wait))
            .map_err(|e| os_error_text(&e))?;
        loop {
            match self.ws.read() {
                Ok(Message::Text(text)) => {
                    let value: Value = serde_json::from_str(text.as_str())
                        .map_err(|e| format!("login browser CDP sent invalid JSON: {}", e))?;
                    return Ok(Some(value));
                }
                Ok(Message::Ping(data)) => {
                    self.ws
                        .send(Message::Pong(data))
                        .map_err(|e| format!("login browser CDP pong failed: {}", e))?;
                    continue;
                }
                Ok(Message::Binary(_)) | Ok(Message::Pong(_)) => continue,
                Ok(Message::Close(_)) => return zb_err("login browser CDP connection closed"),
                Ok(Message::Frame(_)) => continue,
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(tungstenite::Error::ConnectionClosed)
                | Err(tungstenite::Error::AlreadyClosed) => {
                    return zb_err("login browser CDP connection closed")
                }
                Err(e) => return zb_err(format!("login browser CDP read failed: {}", e)),
            }
        }
    }

    fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Res<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let text = serde_json::to_string(&message).map_err(|e| e.to_string())?;
        self.ws
            .send(Message::text(text))
            .map_err(|e| format!("login browser CDP send failed: {}", e))?;
        Ok(id)
    }

    fn call(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Res<Value> {
        let id = self.send(method, params, session)?;
        let start = Instant::now();
        loop {
            let wait = timeout.saturating_sub(start.elapsed());
            if wait.is_zero() {
                return zb_err(format!("login browser CDP {} timed out", method));
            }
            let Some(message) = self.read_message(wait)? else {
                return zb_err(format!("login browser CDP {} timed out", method));
            };
            if message.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = message.get("error") {
                    return zb_err(format!("login browser CDP {} failed: {}", method, error));
                }
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
            if message.get("method").is_some() {
                self.events.push_back(message);
            }
        }
    }

    fn next_event(&mut self, wait: Duration) -> Res<Option<Value>> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        let start = Instant::now();
        loop {
            let remaining = wait.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Ok(None);
            }
            let Some(message) = self.read_message(remaining)? else {
                return Ok(None);
            };
            if message.get("method").is_some() {
                return Ok(Some(message));
            }
        }
    }
}

struct NavState {
    main_frame_id: Option<String>,
    document_requests: HashMap<String, bool>,
    final_url: String,
    status: Option<i64>,
    pending: HashSet<String>,
    loaded: bool,
    failed: Option<String>,
}

impl NavState {
    fn new() -> Self {
        Self {
            main_frame_id: None,
            document_requests: HashMap::new(),
            final_url: String::new(),
            status: None,
            pending: HashSet::new(),
            loaded: false,
            failed: None,
        }
    }

    fn is_main_frame(&self, frame_id: Option<&str>) -> bool {
        match (self.main_frame_id.as_deref(), frame_id) {
            (Some(main), Some(frame)) => main == frame,
            _ => true,
        }
    }
}

fn handle_event(state: &mut NavState, hosts: &[String], event: &Value) -> Res<()> {
    let method = event.get("method").and_then(Value::as_str).unwrap_or("");
    let params = event.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "Network.requestWillBeSent" => {
            let request_id = params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let request_type = params.get("type").and_then(Value::as_str).unwrap_or("");
            let url = params
                .get("request")
                .and_then(|request| request.get("url"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let frame_id = params.get("frameId").and_then(Value::as_str);
            let is_main = state.is_main_frame(frame_id);
            let is_redirect = params.get("redirectResponse").is_some();
            if (request_type == "Document" || is_redirect) && !url.is_empty() {
                check_url(hosts, url)?;
                if is_main {
                    state.final_url = url.to_string();
                }
            }
            if request_type == "Document" {
                state.document_requests.insert(request_id.clone(), is_main);
            }
            if matches!(request_type, "Document" | "XHR" | "Fetch") {
                state.pending.insert(request_id);
            }
        }
        "Network.responseReceived" => {
            let request_id = params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let request_type = params.get("type").and_then(Value::as_str).unwrap_or("");
            let response = params.get("response");
            let url = response
                .and_then(|response| response.get("url"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let status = response
                .and_then(|response| response.get("status"))
                .and_then(Value::as_i64);
            if request_type == "Document" {
                let is_main = state
                    .document_requests
                    .get(request_id)
                    .copied()
                    .unwrap_or(true);
                if !url.is_empty() {
                    check_url(hosts, url)?;
                    if is_main {
                        state.final_url = url.to_string();
                    }
                }
                if is_main {
                    if let Some(status) = status {
                        state.status = Some(status);
                    }
                }
            }
        }
        "Network.loadingFinished" => {
            let request_id = params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or("");
            state.pending.remove(request_id);
        }
        "Network.loadingFailed" => {
            let request_id = params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or("");
            state.pending.remove(request_id);
            let request_type = params.get("type").and_then(Value::as_str).unwrap_or("");
            if request_type == "Document" {
                let is_main = state
                    .document_requests
                    .get(request_id)
                    .copied()
                    .unwrap_or(true);
                if is_main {
                    let error = params
                        .get("errorText")
                        .and_then(Value::as_str)
                        .unwrap_or("loading failed");
                    state.failed = Some(error.to_string());
                }
            }
        }
        "Page.frameNavigated" => {
            let frame = params.get("frame");
            let parent_id = frame
                .and_then(|frame| frame.get("parentId"))
                .and_then(Value::as_str);
            if parent_id.is_none() {
                if state.main_frame_id.is_none() {
                    state.main_frame_id = frame
                        .and_then(|frame| frame.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                let url = frame
                    .and_then(|frame| frame.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !url.is_empty() && url != "about:blank" {
                    check_url(hosts, url)?;
                    state.final_url = url.to_string();
                }
            }
        }
        "Page.loadEventFired" => {
            state.loaded = true;
        }
        _ => {}
    }
    Ok(())
}

fn create_target(cdp: &mut Cdp) -> Res<String> {
    let result = cdp.call(
        "Target.createTarget",
        json!({"url": "about:blank"}),
        None,
        CDP_CONNECT_TIMEOUT,
    )?;
    result
        .get("targetId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "login browser CDP Target.createTarget returned no targetId".to_string())
}

fn attach_target(cdp: &mut Cdp, target_id: &str) -> Res<String> {
    let result = cdp.call(
        "Target.attachToTarget",
        json!({"targetId": target_id, "flatten": true}),
        None,
        CDP_CONNECT_TIMEOUT,
    )?;
    result
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "login browser CDP Target.attachToTarget returned no sessionId".to_string())
}

fn close_target(cdp: &mut Cdp, target_id: &str) -> Res<()> {
    cdp.call(
        "Target.closeTarget",
        json!({"targetId": target_id}),
        None,
        CDP_CONNECT_TIMEOUT,
    )?;
    Ok(())
}

fn evaluate_string(cdp: &mut Cdp, session: &str, expression: &str) -> Res<String> {
    let result = cdp.call(
        "Runtime.evaluate",
        json!({"expression": expression, "returnByValue": true}),
        Some(session),
        EVALUATE_TIMEOUT,
    )?;
    if let Some(exception) = result.get("exceptionDetails") {
        return zb_err(format!("login browser page script failed: {}", exception));
    }
    match result.get("result").and_then(|value| value.get("value")) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Null) | None => Ok(String::new()),
        Some(other) => Ok(other.to_string()),
    }
}

fn check_failed(state: &NavState) -> Res<()> {
    if let Some(error) = &state.failed {
        return zb_err(format!("login browser navigation failed: {}", error));
    }
    Ok(())
}

fn wait_for_load(cdp: &mut Cdp, state: &mut NavState, hosts: &[String]) -> Res<()> {
    let nav_deadline = (Instant::now() + NAVIGATION_TIMEOUT).min(cdp.deadline);
    loop {
        if state.loaded {
            return Ok(());
        }
        check_failed(state)?;
        let now = Instant::now();
        if now >= nav_deadline {
            return zb_err("login browser navigation timed out");
        }
        let wait = (nav_deadline - now).min(Duration::from_millis(250));
        if let Some(event) = cdp.next_event(wait)? {
            handle_event(state, hosts, &event)?;
        }
    }
}

fn settle(
    cdp: &mut Cdp,
    state: &mut NavState,
    hosts: &[String],
    session: &str,
    settle_window: Duration,
) -> Res<String> {
    let poll = SETTLE_POLL
        .min(settle_window / 4)
        .max(Duration::from_millis(10));
    let mut last_text: Option<String> = None;
    let mut stable_since: Option<Instant> = None;
    loop {
        while let Some(event) = cdp.events.pop_front() {
            handle_event(state, hosts, &event)?;
        }
        check_failed(state)?;
        let text = evaluate_string(cdp, session, VISIBLE_TEXT_JS)?;
        let now = Instant::now();
        if last_text.as_deref() == Some(text.as_str()) {
            if stable_since.is_none() {
                stable_since = Some(now);
            }
        } else {
            last_text = Some(text.clone());
            stable_since = Some(now);
        }
        let stable = stable_since
            .map(|since| now.duration_since(since) >= settle_window)
            .unwrap_or(false);
        if stable && state.pending.is_empty() {
            return Ok(text);
        }
        if now >= cdp.deadline {
            return Err(cdp.timeout_error());
        }
        let wait = poll.min(cdp.deadline.saturating_duration_since(now));
        let wait_start = Instant::now();
        while wait_start.elapsed() < wait {
            let remaining = wait.saturating_sub(wait_start.elapsed());
            if remaining.is_zero() {
                break;
            }
            match cdp.next_event(remaining)? {
                Some(event) => handle_event(state, hosts, &event)?,
                None => break,
            }
        }
        check_failed(state)?;
    }
}

fn check_status(state: &NavState) -> Res<()> {
    let Some(status) = state.status else {
        return zb_err(format!(
            "snapshot fetch refused: no HTTP status for {}",
            url_text(&state.final_url)
        ));
    };
    if !(200..300).contains(&status) {
        return zb_err(format!(
            "snapshot fetch refused: HTTP {} from {}",
            status,
            url_text(&state.final_url)
        ));
    }
    Ok(())
}

fn capture_session(
    cdp: &mut Cdp,
    config: &LoginConfig,
    session: &str,
    url: &str,
    settle_window: Duration,
) -> Res<LoginCapture> {
    cdp.call("Page.enable", json!({}), Some(session), CDP_CONNECT_TIMEOUT)?;
    cdp.call(
        "Network.enable",
        json!({}),
        Some(session),
        CDP_CONNECT_TIMEOUT,
    )?;
    let nav = cdp.call(
        "Page.navigate",
        json!({"url": url}),
        Some(session),
        NAVIGATION_TIMEOUT,
    )?;
    if let Some(error) = nav.get("errorText").and_then(Value::as_str) {
        if !error.is_empty() {
            return zb_err(format!("login browser navigation failed: {}", error));
        }
    }
    let mut state = NavState::new();
    state.main_frame_id = nav
        .get("frameId")
        .and_then(Value::as_str)
        .map(str::to_string);
    state.final_url = url.to_string();
    wait_for_load(cdp, &mut state, &config.hosts)?;
    check_status(&state)?;
    check_url(&config.hosts, &state.final_url)?;
    let text = settle(cdp, &mut state, &config.hosts, session, settle_window)?;
    check_failed(&state)?;
    check_status(&state)?;
    check_url(&config.hosts, &state.final_url)?;
    if redirected_to_login_wall(url, &state.final_url) {
        return zb_err(format!(
            "snapshot fetch refused: {} redirected to a login wall ({}); file a needs-you request, or mark the saved version with save_snapshot loginWall/--login-wall",
            url_text(url),
            url_text(&state.final_url)
        ));
    }
    let wall = evaluate_string(cdp, session, LOGIN_WALL_JS)?;
    if !wall.is_empty() {
        let detail = match wall.as_str() {
            "password" => "a visible password input",
            "username" => "a visible username-first login form",
            _ => "a login form",
        };
        return zb_err(format!(
            "snapshot fetch refused: {} has {} (login wall); file a needs-you request, or mark the saved version with save_snapshot loginWall/--login-wall",
            url_text(url),
            detail
        ));
    }
    let html = evaluate_string(cdp, session, HTML_JS)?;
    Ok(LoginCapture {
        html: sanitize_login_html(&html),
        text,
    })
}

pub fn capture(store: &Store, url: &str) -> Res<LoginCapture> {
    let config = load_config()?;
    check_url(&config.hosts, url)?;
    let _lock = acquire_login_lock(store)?;
    let hard_cap = duration_env("ZB_LOGIN_BROWSER_CAP_MS", HARD_CAP);
    let settle_window = duration_env("ZB_LOGIN_BROWSER_SETTLE_MS", SETTLE_WINDOW);
    let deadline = Instant::now() + hard_cap;
    let mut cdp = Cdp::connect(&config, deadline)?;
    let target_id = create_target(&mut cdp)?;
    let session = match attach_target(&mut cdp, &target_id) {
        Ok(session) => session,
        Err(error) => {
            let _ = close_target(&mut cdp, &target_id);
            return Err(error);
        }
    };
    let result = capture_session(&mut cdp, &config, &session, url, settle_window);
    let _ = close_target(&mut cdp, &target_id);
    result
}

fn find_tag_end(tail: &str) -> Option<usize> {
    let bytes = tail.as_bytes();
    let mut quote: Option<u8> = None;
    for (index, &byte) in bytes.iter().enumerate().skip(1) {
        match quote {
            Some(open) => {
                if byte == open {
                    quote = None;
                }
            }
            None => {
                if byte == b'"' || byte == b'\'' {
                    quote = Some(byte);
                } else if byte == b'>' {
                    return Some(index);
                }
            }
        }
    }
    None
}

fn parse_attrs(inner: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let mut rest = inner.trim_start();
    let name_len: usize = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '/' && *c != '>')
        .map(char::len_utf8)
        .sum();
    rest = &rest[name_len..];
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            break;
        }
        let key_len: usize = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '=' && *c != '/' && *c != '>')
            .map(char::len_utf8)
            .sum();
        if key_len == 0 {
            break;
        }
        let key = rest[..key_len].to_ascii_lowercase();
        rest = &rest[key_len..];
        rest = rest.trim_start();
        let mut value = String::new();
        if let Some(after_eq) = rest.strip_prefix('=') {
            rest = after_eq.trim_start();
            if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
                rest = &rest[quote.len_utf8()..];
                if let Some(end) = rest.find(quote) {
                    value = rest[..end].to_string();
                    rest = &rest[end + quote.len_utf8()..];
                } else {
                    value = rest.to_string();
                    rest = "";
                }
            } else {
                let val_len: usize = rest
                    .chars()
                    .take_while(|c| !c.is_whitespace() && *c != '>')
                    .map(char::len_utf8)
                    .sum();
                value = rest[..val_len].to_string();
                rest = &rest[val_len..];
            }
        }
        attrs.push((key, value));
    }
    attrs
}

enum AttrChange {
    Keep,
    Drop,
    Set(String),
}

fn escape_attr_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn rewrite_tag(tag: &str, rewrite: &dyn Fn(&str, &str) -> AttrChange) -> String {
    let inner = &tag[1..tag.len() - 1];
    let trimmed = inner.trim_end();
    let self_closing = trimmed.ends_with('/');
    let inner = if self_closing {
        trimmed[..trimmed.len() - 1].trim_end()
    } else {
        inner
    };
    let mut rest = inner.trim_start();
    let name_len: usize = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '/')
        .map(char::len_utf8)
        .sum();
    let name = &rest[..name_len];
    rest = &rest[name_len..];
    let mut out = format!("<{}", name);
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let key_len: usize = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '=' && *c != '/')
            .map(char::len_utf8)
            .sum();
        if key_len == 0 {
            break;
        }
        let key = &rest[..key_len];
        let after_key = &rest[key_len..];
        let trimmed_after = after_key.trim_start();
        let mut consumed = key_len;
        let mut value_part = String::new();
        let mut raw_value = String::new();
        if let Some(after_eq) = trimmed_after.strip_prefix('=') {
            let ws_before_eq = after_key.len() - trimmed_after.len();
            let after_eq_trim = after_eq.trim_start();
            let ws_after_eq = after_eq.len() - after_eq_trim.len();
            let (val, val_len) = if let Some(quote) = after_eq_trim
                .chars()
                .next()
                .filter(|c| *c == '"' || *c == '\'')
            {
                let rest_val = &after_eq_trim[quote.len_utf8()..];
                if let Some(end) = rest_val.find(quote) {
                    (
                        format!("{}{}{}", quote, &rest_val[..end], quote),
                        quote.len_utf8() + end + quote.len_utf8(),
                    )
                } else {
                    (
                        format!("{}{}", quote, rest_val),
                        quote.len_utf8() + rest_val.len(),
                    )
                }
            } else {
                let val_len: usize = after_eq_trim
                    .chars()
                    .take_while(|c| !c.is_whitespace())
                    .map(char::len_utf8)
                    .sum();
                (after_eq_trim[..val_len].to_string(), val_len)
            };
            raw_value = if let Some(quote) = val.chars().next().filter(|c| *c == '"' || *c == '\'')
            {
                let body = &val[quote.len_utf8()..];
                body.strip_suffix(quote).unwrap_or(body).to_string()
            } else {
                val.clone()
            };
            value_part = format!("={}", val);
            consumed = key_len + ws_before_eq + 1 + ws_after_eq + val_len;
        }
        match rewrite(key, &raw_value) {
            AttrChange::Keep => {
                out.push(' ');
                out.push_str(key);
                out.push_str(&value_part);
            }
            AttrChange::Drop => {}
            AttrChange::Set(value) => {
                out.push(' ');
                out.push_str(key);
                out.push_str("=\"");
                out.push_str(&escape_attr_value(&value));
                out.push('"');
            }
        }
        rest = &rest[consumed..];
    }
    if self_closing {
        out.push_str(" />");
    } else {
        out.push('>');
    }
    out
}

fn find_close_tag(html: &str, tag: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    let needle = format!("</{}", tag);
    let mut from = 0;
    while let Some(rel) = lower[from..].find(&needle) {
        let pos = from + rel;
        let after = pos + needle.len();
        match lower[after..].chars().next() {
            Some(c) if c == '>' || c == '/' || c.is_ascii_whitespace() => return Some(pos),
            _ => from = after,
        }
    }
    None
}

fn sanitize_srcdoc(value: &str) -> String {
    sanitize_login_html(&decode_entities(value))
}

fn sanitize_login_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        if tail.starts_with("<!--") {
            if let Some(end) = tail.find("-->") {
                out.push_str(&tail[..end + 3]);
                rest = &tail[end + 3..];
            } else {
                out.push_str(tail);
                rest = "";
            }
            continue;
        }
        let next = tail[1..].chars().next();
        if !matches!(next, Some(c) if c.is_ascii_alphabetic() || c == '/' || c == '!' || c == '?') {
            out.push('<');
            rest = &tail[1..];
            continue;
        }
        let Some(gt) = find_tag_end(tail) else {
            out.push_str(tail);
            rest = "";
            break;
        };
        let tag = &tail[..=gt];
        let inner = &tail[1..gt];
        let trimmed = inner.trim_start();
        let (closing, name_part) = if let Some(stripped) = trimmed.strip_prefix('/') {
            (true, stripped)
        } else {
            (false, trimmed)
        };
        let name: String = name_part
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
            .collect::<String>()
            .to_ascii_lowercase();
        if !closing && name == "script" {
            let after_open = &tail[gt + 1..];
            if let Some(pos) = find_close_tag(after_open, "script") {
                let close_tail = &after_open[pos..];
                if let Some(close_gt) = find_tag_end(close_tail) {
                    rest = &close_tail[close_gt + 1..];
                } else {
                    rest = "";
                }
            } else {
                rest = "";
            }
            continue;
        }
        if !closing && name == "meta" {
            let attrs = parse_attrs(inner);
            let key = attrs
                .iter()
                .find(|(k, _)| k == "name" || k == "property" || k == "http-equiv")
                .map(|(_, v)| decode_entities(v).to_ascii_lowercase())
                .unwrap_or_default();
            if key.contains("csrf")
                || key.contains("xsrf")
                || key.contains("token")
                || key.contains("authenticity")
            {
                rest = &tail[gt + 1..];
                continue;
            }
        }
        let drop_value = !closing
            && name == "input"
            && parse_attrs(inner).iter().any(|(k, v)| {
                k == "type" && decode_entities(v).trim().eq_ignore_ascii_case("hidden")
            });
        if closing || name.is_empty() {
            out.push_str(tag);
        } else {
            let rewritten = rewrite_tag(tag, &|key, value| {
                let lower = key.to_ascii_lowercase();
                if lower.starts_with("on") {
                    AttrChange::Drop
                } else if lower == "srcdoc" {
                    AttrChange::Set(sanitize_srcdoc(value))
                } else if drop_value && lower == "value" {
                    AttrChange::Drop
                } else {
                    AttrChange::Keep
                }
            });
            out.push_str(&rewritten);
        }
        if !closing && name == "textarea" {
            let after_open = &tail[gt + 1..];
            if let Some(pos) = find_close_tag(after_open, "textarea") {
                let close_tail = &after_open[pos..];
                if let Some(close_gt) = find_tag_end(close_tail) {
                    out.push_str(&close_tail[..=close_gt]);
                    rest = &close_tail[close_gt + 1..];
                } else {
                    rest = "";
                }
            } else {
                rest = "";
            }
            continue;
        }
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_matches_exact_hosts_and_leading_dot_suffixes() {
        let hosts = parse_hosts("Example.COM, .sub.test, ,");
        assert!(host_allowed(&hosts, "example.com"));
        assert!(host_allowed(&hosts, "EXAMPLE.com."));
        assert!(!host_allowed(&hosts, "www.example.com"));
        assert!(host_allowed(&hosts, "a.sub.test"));
        assert!(host_allowed(&hosts, "a.b.sub.test"));
        assert!(!host_allowed(&hosts, "sub.test"));
        assert!(!host_allowed(&hosts, "badsub.test"));
        assert!(!host_allowed(&hosts, "other.test"));
    }

    #[test]
    fn allowlist_entries_ignore_ports_and_brackets() {
        let hosts = parse_hosts("example.com:8443, [::1]:9222, .sub.test:443");
        assert!(host_allowed(&hosts, "example.com"));
        assert!(host_allowed(&hosts, "::1"));
        assert!(host_allowed(&hosts, "a.sub.test"));
        assert!(!host_allowed(&hosts, "sub.test"));
    }

    #[test]
    fn url_scheme_reads_the_scheme_before_the_first_separator() {
        assert_eq!(
            url_scheme("https://example.com/x").as_deref(),
            Some("https")
        );
        assert_eq!(url_scheme("HTTP://example.com").as_deref(), Some("http"));
        assert_eq!(url_scheme("file:///etc/passwd").as_deref(), Some("file"));
        assert_eq!(url_scheme("data:text/html,x").as_deref(), Some("data"));
        assert_eq!(
            url_scheme("view-source:https://example.com").as_deref(),
            Some("view-source")
        );
        assert_eq!(url_scheme("example.com/x"), None);
    }

    #[test]
    fn check_url_refuses_non_http_schemes_and_unlisted_hosts() {
        let hosts = parse_hosts("example.com,.sub.test");
        assert!(check_url(&hosts, "https://example.com/page").is_ok());
        assert!(check_url(&hosts, "http://a.sub.test/page").is_ok());
        for url in [
            "file:///etc/passwd",
            "chrome://settings",
            "view-source:https://example.com",
            "data:text/html,hi",
        ] {
            let error = check_url(&hosts, url).unwrap_err();
            assert!(error.contains("scheme"), "{}: {}", url, error);
        }
        let error = check_url(&hosts, "https://evil.test/page").unwrap_err();
        assert!(error.contains("ZB_LOGIN_BROWSER_HOSTS"), "{}", error);
    }

    #[test]
    fn ws_path_keeps_the_path_and_query_from_the_debugger_url() {
        assert_eq!(
            ws_path_from_url("ws://127.0.0.1:9222/devtools/browser/abc").unwrap(),
            "/devtools/browser/abc"
        );
        assert_eq!(
            ws_path_from_url("ws://localhost:1/devtools/browser/abc?x=1").unwrap(),
            "/devtools/browser/abc?x=1"
        );
        assert_eq!(ws_path_from_url("ws://localhost:1").unwrap(), "/");
        assert!(ws_path_from_url("wss://localhost:1/x").is_err());
        assert!(ws_path_from_url("http://localhost:1/x").is_ok());
    }

    #[test]
    fn sanitize_login_html_drops_scripts_hidden_values_and_csrf_meta() {
        let html = "<html><head><meta name=\"csrf-token\" content=\"csrfSecret\"><meta name=\"viewport\" content=\"width=device-width\"></head><body><p>Visible</p><script>window.secret = 'scriptSecret';</script><input type=\"hidden\" name=\"authenticity_token\" value=\"hiddenSecret\"><input type=\"text\" name=\"q\" value=\"keepMe\"></body></html>";
        let clean = sanitize_login_html(html);
        assert!(!clean.contains("scriptSecret"), "{}", clean);
        assert!(!clean.contains("<script"), "{}", clean);
        assert!(!clean.contains("hiddenSecret"), "{}", clean);
        assert!(!clean.contains("csrfSecret"), "{}", clean);
        assert!(!clean.contains("csrf-token"), "{}", clean);
        assert!(clean.contains("Visible"), "{}", clean);
        assert!(clean.contains("keepMe"), "{}", clean);
        assert!(clean.contains("viewport"), "{}", clean);
    }

    #[test]
    fn sanitize_login_html_handles_quotes_and_unquoted_attributes() {
        let html = "<input type=hidden value=secret><input type='hidden' value='secret2'><input type=\"hidden\" value=\"a>b\"><script src=\"x\"></script><p>Text</p>";
        let clean = sanitize_login_html(html);
        assert!(!clean.contains("secret"), "{}", clean);
        assert!(!clean.contains("secret2"), "{}", clean);
        assert!(!clean.contains("a>b"), "{}", clean);
        assert!(!clean.contains("<script"), "{}", clean);
        assert!(clean.contains("<p>Text</p>"), "{}", clean);
    }

    #[test]
    fn sanitize_login_html_drops_tokens_in_srcdoc_textarea_and_event_handlers() {
        let html = "<html><body><iframe srcdoc=\"<script>srcdocScript</script><input type='hidden' value='srcdocHidden'><p>Frame text</p>\"></iframe><textarea name=\"csrf\">textareaSecret</textarea><button onclick=\"steal('handlerSecret')\">Go</button><img src=\"x\" onerror=\"handlerSecret2\"><p>Visible</p></body></html>";
        let clean = sanitize_login_html(html);
        assert!(!clean.contains("srcdocScript"), "{}", clean);
        assert!(!clean.contains("srcdocHidden"), "{}", clean);
        assert!(!clean.contains("textareaSecret"), "{}", clean);
        assert!(!clean.contains("handlerSecret"), "{}", clean);
        assert!(!clean.contains("handlerSecret2"), "{}", clean);
        assert!(!clean.contains("onclick"), "{}", clean);
        assert!(!clean.contains("onerror"), "{}", clean);
        assert!(clean.contains("Visible"), "{}", clean);
        assert!(clean.contains("Frame text"), "{}", clean);
    }

    #[test]
    fn sanitize_login_html_does_not_close_script_on_scriptx() {
        let html =
            "<script>var a = '</scriptx>'; var token = 'scriptSecret';</script><p>Visible</p>";
        let clean = sanitize_login_html(html);
        assert!(!clean.contains("scriptSecret"), "{}", clean);
        assert!(clean.contains("Visible"), "{}", clean);
    }

    #[test]
    fn sanitize_login_html_drops_self_closing_script_content() {
        let html = "<script/>scriptSecret</script><p>Visible</p>";
        let clean = sanitize_login_html(html);
        assert!(!clean.contains("scriptSecret"), "{}", clean);
        assert!(clean.contains("Visible"), "{}", clean);
    }

    #[test]
    fn sanitize_login_html_does_not_close_script_or_textarea_on_non_ascii_whitespace() {
        let html = "<script>var a = '</script\u{a0}>'; var token = 'scriptSecret';</script><textarea>textareaSecret</textarea\u{a0}>moreSecret</textarea><p>Visible</p>";
        let clean = sanitize_login_html(html);
        assert!(!clean.contains("scriptSecret"), "{}", clean);
        assert!(!clean.contains("textareaSecret"), "{}", clean);
        assert!(!clean.contains("moreSecret"), "{}", clean);
        assert!(clean.contains("Visible"), "{}", clean);
    }

    #[test]
    fn sanitize_login_html_decodes_entities_in_attribute_values() {
        let html = "<html><head><meta name=\"cs&#114;f-token\" content=\"csrfSecret\"></head><body><input type=\"hid&#100;en\" name=\"authenticity_token\" value=\"hiddenSecret\"><p>Visible</p></body></html>";
        let clean = sanitize_login_html(html);
        assert!(!clean.contains("csrfSecret"), "{}", clean);
        assert!(!clean.contains("csrf-token"), "{}", clean);
        assert!(!clean.contains("hiddenSecret"), "{}", clean);
        assert!(clean.contains("Visible"), "{}", clean);
    }
}
