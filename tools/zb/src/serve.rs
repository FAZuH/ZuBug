use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::auth;
use crate::httpd;
use crate::util::*;

const MAX_CONNECTIONS: usize = 64;
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Total budget for reading one request head and body, so a slow-drip client
/// cannot pin a connection by staying under the per-read timeout forever.
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);
const SSE_KEEPALIVE: Duration = Duration::from_secs(15);
const SSE_TICK: Duration = Duration::from_millis(250);
const EVENT_POLL: Duration = Duration::from_millis(250);
const EVENT_RING: usize = 64;

static SIGNAL_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    SIGNAL_STOP.store(true, Ordering::SeqCst);
}

const HANDLER: extern "C" fn(i32) = on_signal;

fn install_signal_handlers() {
    unsafe {
        libc::signal(libc::SIGINT, HANDLER as usize);
        libc::signal(libc::SIGTERM, HANDLER as usize);
    }
}

fn authority(addr: &SocketAddr) -> String {
    match addr {
        SocketAddr::V4(v4) => format!("{}:{}", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => format!("[{}]:{}", v6.ip(), v6.port()),
    }
}

pub fn cmd_serve(
    store: &crate::store::Store,
    bind: Option<String>,
    port: Option<i64>,
    token_file: Option<String>,
) -> Res<i32> {
    let config = crate::misc::load_config(store)?;
    let server = config.get("server");
    let bind_text = match bind {
        Some(bind) => bind,
        None => server
            .and_then(|s| s.get("bind"))
            .and_then(|v| v.as_str())
            .unwrap_or("127.0.0.1")
            .to_string(),
    };
    let bind_addr: IpAddr = bind_text.parse().map_err(|_| {
        format!(
            "invalid bind address: {} (expected an IP address such as 127.0.0.1)",
            name_text_str(&bind_text)
        )
    })?;
    let port_value = match port {
        Some(port) => port,
        None => server
            .and_then(|s| s.get("port"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
    };
    if !(0..=65535).contains(&port_value) {
        return zb_err("port must be between 0 and 65535");
    }
    let token_path = match token_file {
        Some(path) => path,
        None => server
            .and_then(|s| s.get("token_file"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| {
                "zb serve requires a token file: pass --token-file or set server.token_file"
                    .to_string()
            })?,
    };
    let token_path = expanduser_str(&token_path);
    let token = auth::load_server_token(&token_path)?;
    run(store, bind_addr, port_value as u16, token, token_path)
}

#[derive(Default)]
struct EventBus {
    next_id: u64,
    next_subscriber: u64,
    ring: VecDeque<(u64, String)>,
    subscribers: Vec<(u64, mpsc::Sender<(u64, String)>)>,
}

impl EventBus {
    fn push(&mut self, data: String) {
        self.next_id += 1;
        let id = self.next_id;
        self.ring.push_back((id, data.clone()));
        while self.ring.len() > EVENT_RING {
            self.ring.pop_front();
        }
        self.subscribers
            .retain(|(_, sender)| sender.send((id, data.clone())).is_ok());
    }

    fn subscribe(
        &mut self,
        last_event_id: Option<u64>,
    ) -> (u64, mpsc::Receiver<(u64, String)>, Vec<(u64, String)>) {
        self.next_subscriber += 1;
        let subscriber = self.next_subscriber;
        let (sender, receiver) = mpsc::channel();
        self.subscribers.push((subscriber, sender));
        let replay: Vec<(u64, String)> = match last_event_id {
            Some(last) => self
                .ring
                .iter()
                .filter(|(id, _)| *id > last)
                .cloned()
                .collect(),
            None => vec![],
        };
        (subscriber, receiver, replay)
    }

    fn unsubscribe(&mut self, subscriber: u64) {
        self.subscribers.retain(|(id, _)| *id != subscriber);
    }
}

struct ServerState {
    token_hash: Arc<RwLock<[u8; 32]>>,
    /// Serializes token resets so the token-file write and the in-memory
    /// hash swap are atomic with respect to other resets (validators only
    /// ever read the RwLock; they never take this lock).
    token_reset_lock: Mutex<()>,
    token_path: PathBuf,
    root: Option<String>,
    stop: Arc<AtomicBool>,
    conns: Arc<AtomicUsize>,
    events: Arc<Mutex<EventBus>>,
    web: Arc<crate::web::WebState>,
    auth: crate::webauth::AuthDb,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GitService {
    UploadPack,
    ReceivePack,
}

impl GitService {
    fn command(self) -> &'static str {
        match self {
            GitService::UploadPack => "upload-pack",
            GitService::ReceivePack => "receive-pack",
        }
    }

    fn name(self) -> &'static str {
        match self {
            GitService::UploadPack => "git-upload-pack",
            GitService::ReceivePack => "git-receive-pack",
        }
    }

    fn advertisement_type(self) -> &'static str {
        match self {
            GitService::UploadPack => "application/x-git-upload-pack-advertisement",
            GitService::ReceivePack => "application/x-git-receive-pack-advertisement",
        }
    }

    fn result_type(self) -> &'static str {
        match self {
            GitService::UploadPack => "application/x-git-upload-pack-result",
            GitService::ReceivePack => "application/x-git-receive-pack-result",
        }
    }
}

#[derive(Clone, Copy)]
enum GitAction {
    InfoRefs(GitService),
    Rpc(GitService),
}

struct GitRoute {
    reference: String,
    action: GitAction,
}

fn query_param(target: &str, name: &str) -> Option<String> {
    let query = target.split_once('?')?.1;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(value.to_string());
        }
    }
    None
}

/// Smart HTTP routes: /git/<ref>/info/refs?service=..., /git/<ref>/git-upload-pack
/// and /git/<ref>/git-receive-pack. <ref> is a finding ref (slug or
/// platform/handle/slug) resolved against the served store.
fn parse_git_route(request: &httpd::Request) -> Option<GitRoute> {
    let rest = request.path().strip_prefix("/git/")?;
    let (reference, action) = if let Some(reference) = rest.strip_suffix("/info/refs") {
        let service = match query_param(&request.target, "service")?.as_str() {
            "git-upload-pack" => GitService::UploadPack,
            "git-receive-pack" => GitService::ReceivePack,
            _ => return None,
        };
        (reference, GitAction::InfoRefs(service))
    } else if let Some(reference) = rest.strip_suffix("/git-upload-pack") {
        (reference, GitAction::Rpc(GitService::UploadPack))
    } else if let Some(reference) = rest.strip_suffix("/git-receive-pack") {
        (reference, GitAction::Rpc(GitService::ReceivePack))
    } else {
        return None;
    };
    if reference.is_empty() {
        return None;
    }
    Some(GitRoute {
        reference: reference.to_string(),
        action,
    })
}

struct DeadlineReader {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for DeadlineReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "request deadline exceeded",
            ));
        }
        self.stream
            .set_read_timeout(Some((self.deadline - now).min(READ_TIMEOUT)))?;
        self.stream.read(buf)
    }
}

struct ConnectionSlot {
    conns: Arc<AtomicUsize>,
}

impl ConnectionSlot {
    fn acquire(conns: Arc<AtomicUsize>) -> Option<Self> {
        if conns.fetch_add(1, Ordering::SeqCst) + 1 > MAX_CONNECTIONS {
            conns.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(ConnectionSlot { conns })
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.conns.fetch_sub(1, Ordering::SeqCst);
    }
}

fn run(
    store: &crate::store::Store,
    bind: IpAddr,
    port: u16,
    token: String,
    token_path: PathBuf,
) -> Res<i32> {
    install_signal_handlers();
    let auth_db = crate::webauth::AuthDb::open(&store.root).map_err(|e| {
        format!(
            "cannot open web auth database {}: {}",
            store.root.join("auth.db").display(),
            e
        )
    })?;
    let web = Arc::new(crate::web::WebState::new(store.root.clone()));
    let listener = TcpListener::bind(SocketAddr::new(bind, port))
        .map_err(|e| format!("cannot bind {}:{}: {}", bind, port, os_error_text(&e)))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| os_error_text(&e))?;
    let local = listener.local_addr().map_err(|e| os_error_text(&e))?;
    eprintln!("zb serve: listening on http://{}", authority(&local));
    eprintln!(
        "zb serve: MCP endpoint http://{}/mcp (bearer token required)",
        authority(&local)
    );
    eprintln!(
        "zb serve: web UI http://{}/ (login required)",
        authority(&local)
    );
    if !bind.is_loopback() {
        eprintln!(
            "zb serve: note: plain HTTP on a non-loopback address; the bearer token is not encrypted, so use a trusted network (tailnet) or a TLS terminator in front"
        );
    }
    let state = Arc::new(ServerState {
        token_hash: Arc::new(RwLock::new(auth::hash_token(&token))),
        token_reset_lock: Mutex::new(()),
        token_path,
        root: Some(store.root.display().to_string()),
        web: web.clone(),
        auth: auth_db,
        stop: Arc::new(AtomicBool::new(false)),
        conns: Arc::new(AtomicUsize::new(0)),
        events: Arc::new(Mutex::new(EventBus::default())),
    });
    let watcher = {
        let root = store.root.clone();
        let bus = state.events.clone();
        let stop = state.stop.clone();
        std::thread::spawn(move || watch_events(&root, bus, stop))
    };
    while !state.stop.load(Ordering::SeqCst) && !SIGNAL_STOP.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                let Some(slot) = ConnectionSlot::acquire(state.conns.clone()) else {
                    let mut stream = stream;
                    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
                    let _ = httpd::write_response(&mut stream, &httpd::Response::empty(503));
                    continue;
                };
                let state = state.clone();
                std::thread::spawn(move || {
                    let _slot = slot;
                    handle_connection(stream, state);
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
    eprintln!("zb serve: shutting down");
    state.stop.store(true, Ordering::SeqCst);
    drop(listener);
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.conns.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = watcher.join();
    Ok(0)
}

fn handle_connection(stream: TcpStream, state: Arc<ServerState>) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let mut writer = stream;
    let Ok(read_side) = writer.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(DeadlineReader {
        stream: read_side,
        deadline: Instant::now() + REQUEST_DEADLINE,
    });
    let request =
        match httpd::read_request(&mut reader, httpd::MAX_HEADER_BYTES, httpd::MAX_BODY_BYTES) {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(httpd::ReadError::HeadersTooLarge) => {
                let _ = httpd::write_response(&mut writer, &httpd::Response::empty(431));
                return;
            }
            Err(httpd::ReadError::BodyTooLarge) => {
                let _ = httpd::write_response(&mut writer, &httpd::Response::empty(413));
                return;
            }
            Err(httpd::ReadError::Timeout) => {
                let _ = httpd::write_response(&mut writer, &httpd::Response::empty(408));
                return;
            }
            Err(_) => {
                let _ = httpd::write_response(&mut writer, &httpd::Response::empty(400));
                return;
            }
        };
    let git_route = parse_git_route(&request);
    let path = request.path();
    let realm = route_realm(path, git_route.is_some());
    if matches!(realm, RouteRealm::GatedMcp | RouteRealm::GatedGit) {
        let presented: Option<String> = match request.bearer_token() {
            Some(token) => Some(token.to_string()),
            // Git clients speak Basic auth; the password is the same token.
            None if git_route.is_some() => request.basic_password(),
            None => None,
        };
        let token_hash = *state.token_hash.read().unwrap_or_else(|p| p.into_inner());
        if !auth::token_matches(&token_hash, presented.as_deref()) {
            let response = if git_route.is_some() {
                httpd::Response::empty(401).with_header("WWW-Authenticate", "Basic realm=\"zb\"")
            } else {
                httpd::Response::empty(401)
            };
            let _ = httpd::write_response(&mut writer, &response);
            return;
        }
        if request.has_origin() {
            let _ = httpd::write_response(&mut writer, &httpd::Response::empty(403));
            return;
        }
        match (request.method.as_str(), request.path()) {
            ("POST", "/mcp") => handle_post(&mut writer, &request, &state),
            ("GET", "/mcp") => handle_sse(&mut writer, &request, &state),
            ("DELETE", "/mcp") => {
                let response = httpd::Response::empty(405).with_header("Allow", "GET, POST");
                let _ = httpd::write_response(&mut writer, &response);
            }
            _ => match git_route {
                Some(route) => handle_git(&mut writer, &request, &state, route),
                None => {
                    let _ = httpd::write_response(&mut writer, &httpd::Response::empty(404));
                }
            },
        }
        return;
    }
    if realm == RouteRealm::Api {
        handle_api(&mut writer, &request, &state);
        return;
    }
    // Unmatched MCP/git paths are 404s, never the public SPA shell.
    if realm == RouteRealm::Reserved {
        let _ = httpd::write_response(&mut writer, &httpd::Response::empty(404));
        return;
    }
    if request.method == "GET" {
        let response = crate::web::static_response(path);
        let _ = httpd::write_response(&mut writer, &response);
        return;
    }
    let _ = httpd::write_response(&mut writer, &httpd::Response::empty(404));
}

/// Which realm a request path belongs to, decided before any auth check.
/// A parsed git route is gated whatever the path; reserved MCP/git/API
/// prefixes never fall through to the public SPA (Static).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteRealm {
    GatedMcp,
    GatedGit,
    Api,
    Reserved,
    Static,
}

fn route_realm(path: &str, has_git_route: bool) -> RouteRealm {
    if has_git_route {
        return RouteRealm::GatedGit;
    }
    if path == "/mcp" {
        return RouteRealm::GatedMcp;
    }
    if path == "/api" || path.starts_with("/api/") {
        return RouteRealm::Api;
    }
    if path.starts_with("/mcp/") || path == "/git" || path.starts_with("/git/") {
        return RouteRealm::Reserved;
    }
    RouteRealm::Static
}

fn origin_matches_host(request: &httpd::Request) -> bool {
    let Some(origin) = request.header("origin") else {
        return true;
    };
    let Some(host) = request.header("host") else {
        return false;
    };
    let Some((_, rest)) = origin.split_once("://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    !authority.is_empty() && authority.eq_ignore_ascii_case(host.trim())
}

fn log_auth_err(context: &str, e: &crate::webauth::AuthErr) {
    match e {
        crate::webauth::AuthErr::Internal(msg) => {
            eprintln!("zb serve: {context}: {msg}");
        }
        other => eprintln!("zb serve: {context}: {other:?}"),
    }
}

fn session_valid(state: &ServerState, request: &httpd::Request) -> bool {
    match state
        .auth
        .validate_session(request.cookie(crate::webauth::SESSION_COOKIE))
    {
        Ok(valid) => valid,
        Err(e) => {
            log_auth_err("auth database error", &e);
            false
        }
    }
}

fn json_body_password(request: &httpd::Request) -> Option<String> {
    let value: Value = serde_json::from_slice(&request.body).ok()?;
    value.get("password")?.as_str().map(|s| s.to_string())
}

fn password_login_response(
    stream: &mut TcpStream,
    result: Result<String, crate::webauth::AuthErr>,
    context: &str,
) {
    use crate::webauth::AuthErr;
    let response = match result {
        Ok(token) => httpd::Response::json(200, &json!({"ok": true, "authenticated": true}))
            .with_header("Set-Cookie", &crate::webauth::session_cookie_header(&token)),
        Err(AuthErr::AlreadyExists) => crate::web::err_response(409, "credential already exists"),
        Err(AuthErr::TooShort) => crate::web::err_response(
            400,
            format!(
                "password must be at least {} characters",
                crate::webauth::MIN_PASSWORD_LEN
            ),
        ),
        Err(AuthErr::InvalidCredentials) => crate::web::err_response(401, "invalid credentials"),
        Err(e @ AuthErr::Internal(_)) => {
            log_auth_err(context, &e);
            crate::web::err_response(500, "server error")
        }
    };
    let _ = httpd::write_response(stream, &response);
}

fn handle_api(stream: &mut TcpStream, request: &httpd::Request, state: &ServerState) {
    let method = request.method.as_str();
    let path = request.path();
    if method == "GET" && path == "/api/health" {
        let response = crate::web::health(&state.web);
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "GET" && path == "/api/auth/me" {
        let response = match state.auth.has_credential() {
            Ok(exists) => httpd::Response::json(
                200,
                &json!({
                    "authenticated": session_valid(state, request),
                    "credential_exists": exists,
                    "needs_setup": !exists,
                }),
            ),
            Err(e) => {
                log_auth_err("auth database error", &e);
                crate::web::err_response(500, "server error")
            }
        };
        let _ = httpd::write_response(stream, &response);
        return;
    }
    // State-changing API posts: a present Origin must match the Host.
    if method == "POST" && !origin_matches_host(request) {
        let response = crate::web::err_response(403, "forbidden");
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "POST" && path == "/api/auth/setup" {
        let result = match json_body_password(request) {
            Some(password) => state.auth.create_credential(&password),
            None => Err(crate::webauth::AuthErr::TooShort),
        };
        password_login_response(stream, result, "auth setup failed");
        return;
    }
    if method == "POST" && path == "/api/auth/login" {
        let result = match json_body_password(request) {
            Some(password) => state.auth.verify_password(&password),
            None => Err(crate::webauth::AuthErr::InvalidCredentials),
        };
        password_login_response(stream, result, "auth login failed");
        return;
    }
    if !session_valid(state, request) {
        let response = crate::web::err_response(401, "unauthorized");
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "POST" && path == "/api/auth/logout" {
        let result = state
            .auth
            .delete_session(request.cookie(crate::webauth::SESSION_COOKIE));
        let response = match result {
            Ok(()) => httpd::Response::json(200, &json!({"ok": true}))
                .with_header("Set-Cookie", &crate::webauth::clear_cookie_header()),
            Err(e) => {
                log_auth_err("auth logout failed", &e);
                crate::web::err_response(500, "server error")
            }
        };
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "POST" && path == "/api/settings/mcp-token" {
        reset_mcp_token(stream, state);
        return;
    }
    let segments = crate::web::path_segments(path);
    let query = crate::web::parse_query(&request.target);
    let response = crate::web::dispatch_api(&state.web, method, &segments, &query);
    let _ = httpd::write_response(stream, &response);
}


/// Tear pass 3 forced-interleaving seam (cfg(test) only, compiled out of
/// production binaries): when armed, the first reset caller pauses between
/// the token-file write and the in-memory hash swap until released, so a
/// test can force write-A, write-B, swap-B, swap-A ordering deterministically.
#[cfg(test)]
static RESET_PAUSE_ARMED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static RESET_PAUSE_RELEASED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static RESET_PAUSE_ARRIVALS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
fn test_hook_reset_pause() {
    use std::sync::atomic::Ordering::SeqCst;
    if !RESET_PAUSE_ARMED.load(SeqCst) {
        return;
    }
    if RESET_PAUSE_ARRIVALS.fetch_add(1, SeqCst) == 0 {
        while !RESET_PAUSE_RELEASED.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn reset_mcp_token(stream: &mut TcpStream, state: &ServerState) {
    let attempt = (|| -> Result<String, String> {
        // Held across token generation, the file write, and the hash swap
        // so concurrent resets cannot reorder file vs memory (tear pass 3).
        let _reset_guard = state
            .token_reset_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let token = crate::webauth::generate_mcp_token()?;
        auth::write_server_token(&state.token_path, &token)?;
        #[cfg(test)]
        test_hook_reset_pause();
        let hash = auth::hash_token(&token);
        {
            let mut guard = state.token_hash.write().unwrap_or_else(|p| p.into_inner());
            *guard = hash;
        }
        if let Err(e) = state.auth.record_token_reset() {
            eprintln!("zb serve: warning: could not record token reset audit row: {e}");
        }
        Ok(token)
    })();
    let response = match attempt {
        Ok(token) => httpd::Response::json(200, &json!({"token": token}))
            .with_header("Cache-Control", "no-store"),
        Err(e) => {
            eprintln!("zb serve: MCP token reset failed: {e}");
            crate::web::err_response(500, "server error")
        }
    };
    let _ = httpd::write_response(stream, &response);
}

fn handle_post(stream: &mut TcpStream, request: &httpd::Request, state: &ServerState) {
    let is_json = request
        .header("content-type")
        .map(|value| value.to_ascii_lowercase().starts_with("application/json"))
        .unwrap_or(false);
    if !is_json {
        let _ = httpd::write_response(stream, &httpd::Response::empty(415));
        return;
    }
    let value: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(_) => {
            let response = httpd::Response::json(
                200,
                &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}),
            );
            let _ = httpd::write_response(stream, &response);
            return;
        }
    };
    let dispatched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::mcp::handle_value(value, state.root.as_deref())
    }));
    match dispatched {
        Ok(Some(response_value)) => {
            let response = httpd::Response::json(200, &response_value);
            let _ = httpd::write_response(stream, &response);
        }
        Ok(None) => {
            let _ = httpd::write_response(stream, &httpd::Response::empty(202));
        }
        Err(_) => {
            let response = httpd::Response::json(
                200,
                &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32603, "message": "Internal error"}}),
            );
            let _ = httpd::write_response(stream, &response);
        }
    }
}

fn handle_sse(stream: &mut TcpStream, request: &httpd::Request, state: &ServerState) {
    let accepts = request
        .header("accept")
        .map(|value| value.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false);
    if !accepts {
        let _ = httpd::write_response(stream, &httpd::Response::empty(406));
        return;
    }
    let last_event_id = request
        .header("last-event-id")
        .and_then(|value| value.trim().parse::<u64>().ok());
    let (subscriber, receiver, replay) = match state.events.lock() {
        Ok(mut bus) => bus.subscribe(last_event_id),
        Err(_) => {
            let _ = httpd::write_response(stream, &httpd::Response::empty(500));
            return;
        }
    };
    stream_sse(stream, receiver, replay, &state.stop);
    if let Ok(mut bus) = state.events.lock() {
        bus.unsubscribe(subscriber);
    }
}

fn stream_sse(
    stream: &mut TcpStream,
    receiver: mpsc::Receiver<(u64, String)>,
    replay: Vec<(u64, String)>,
    stop: &AtomicBool,
) {
    if httpd::write_sse_head(stream).is_err() {
        return;
    }
    for (id, data) in replay {
        if write!(stream, "{}", httpd::sse_data(Some(id), &data)).is_err() {
            return;
        }
    }
    let _ = stream.flush();
    let mut last_write = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        match receiver.recv_timeout(SSE_TICK) {
            Ok((id, data)) => {
                if write!(stream, "{}", httpd::sse_data(Some(id), &data)).is_err() {
                    return;
                }
                if stream.flush().is_err() {
                    return;
                }
                last_write = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_write.elapsed() >= SSE_KEEPALIVE {
                    if write!(stream, "{}", httpd::sse_comment("keepalive")).is_err() {
                        return;
                    }
                    if stream.flush().is_err() {
                        return;
                    }
                    last_write = Instant::now();
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn git_error(stream: &mut TcpStream, status: u16) {
    let _ = httpd::write_response(stream, &httpd::Response::empty(status));
}

fn handle_git(
    stream: &mut TcpStream,
    request: &httpd::Request,
    state: &ServerState,
    route: GitRoute,
) {
    let method_ok = match route.action {
        GitAction::InfoRefs(_) => request.method == "GET",
        GitAction::Rpc(_) => request.method == "POST",
    };
    if !method_ok {
        let allow = match route.action {
            GitAction::InfoRefs(_) => "GET",
            GitAction::Rpc(_) => "POST",
        };
        let response = httpd::Response::empty(405).with_header("Allow", allow);
        let _ = httpd::write_response(stream, &response);
        return;
    }
    let Some(root) = state.root.as_deref() else {
        git_error(stream, 500);
        return;
    };
    let store = crate::store::Store::new(PathBuf::from(root));
    let repo = match store.resolve_finding(&route.reference) {
        Ok(path) => match path.parent() {
            Some(dir) => dir.to_path_buf(),
            None => {
                git_error(stream, 404);
                return;
            }
        },
        Err(_) => {
            git_error(stream, 404);
            return;
        }
    };
    if !repo.join(".git").exists() {
        git_error(stream, 404);
        return;
    }
    match route.action {
        GitAction::InfoRefs(service) => advertise_refs(stream, &repo, service),
        GitAction::Rpc(service) => git_rpc(stream, request, &repo, service),
    }
}

fn advertise_refs(stream: &mut TcpStream, repo: &Path, service: GitService) {
    let output = Command::new("git")
        .arg(service.command())
        .arg("--stateless-rpc")
        .arg("--advertise-refs")
        .arg(repo)
        .stdin(Stdio::null())
        .output();
    let output = match output {
        Ok(output) if output.status.success() => output,
        _ => {
            git_error(stream, 500);
            return;
        }
    };
    let service_line = format!("# service={}\n", service.name());
    let mut body = format!("{:04x}{}", service_line.len() + 4, service_line).into_bytes();
    body.extend_from_slice(b"0000");
    body.extend_from_slice(&output.stdout);
    let response = httpd::Response {
        status: 200,
        content_type: Some(service.advertisement_type()),
        extra_headers: vec![],
        body,
    };
    let _ = httpd::write_response(stream, &response);
}

fn git_rpc(stream: &mut TcpStream, request: &httpd::Request, repo: &Path, service: GitService) {
    if service == GitService::ReceivePack {
        // A finding directory is a checkout, so a push must update the
        // working tree the same way finding git-init configures it.
        let configured = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["config", "receive.denyCurrentBranch", "updateInstead"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(configured, Ok(status) if status.success()) {
            eprintln!(
                "zb serve: warning: could not set receive.denyCurrentBranch=updateInstead in {}; a push may be refused",
                repo.display()
            );
        }
    }
    let mut child = match Command::new("git")
        .arg(service.command())
        .arg("--stateless-rpc")
        .arg(repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => {
            git_error(stream, 500);
            return;
        }
    };
    let body = request.body.clone();
    let mut stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            let _ = child.kill();
            git_error(stream, 500);
            return;
        }
    };
    let feeder = std::thread::spawn(move || {
        let _ = stdin.write_all(&body);
    });
    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = feeder.join();
            git_error(stream, 500);
            return;
        }
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        service.result_type()
    );
    if stream.write_all(head.as_bytes()).is_ok() {
        if std::io::copy(&mut stdout, stream).is_err() {
            let _ = child.kill();
        }
        let _ = stream.flush();
    } else {
        let _ = child.kill();
    }
    drop(stdout);
    let _ = feeder.join();
    let _ = child.wait();
}

/// Move a program's event cursor to the store head and return the seq to
/// read after. Seqs are AUTOINCREMENT and never reused, so a max below the
/// cursor means the store was replaced or pruned: resync to the head instead
/// of replaying the whole log from the start.
fn next_event_offset(offset: &mut i64, max_seq: i64) -> Option<i64> {
    if max_seq < *offset {
        *offset = max_seq;
    }
    if max_seq == *offset {
        return None;
    }
    Some(*offset)
}

fn watch_events(root: &Path, bus: Arc<Mutex<EventBus>>, stop: Arc<AtomicBool>) {
    let store = crate::store::Store::new(root.to_path_buf());
    let mut offsets: HashMap<String, i64> = store
        .event_max_seqs()
        .unwrap_or_default()
        .into_iter()
        .collect();
    while !stop.load(Ordering::SeqCst) {
        for (program, max_seq) in store.event_max_seqs().unwrap_or_default() {
            // Programs seen at startup start at the end of their log (only new
            // events stream); a program that appears later starts at 0.
            let offset = offsets.entry(program.clone()).or_insert(0);
            let Some(from) = next_event_offset(offset, max_seq) else {
                continue;
            };
            let Ok(events) = store.events_after(&program, from) else {
                continue;
            };
            for (seq, event) in events {
                *offset = seq;
                let notification = json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/zb_event",
                    "params": {"program": program, "event": event},
                })
                .to_string();
                if let Ok(mut bus) = bus.lock() {
                    bus.push(notification);
                }
            }
        }
        std::thread::sleep(EVENT_POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_bus_broadcasts_and_replays_from_the_ring() {
        let mut bus = EventBus::default();
        let (first, receiver, replay) = bus.subscribe(None);
        assert!(replay.is_empty());
        bus.push("one".to_string());
        bus.push("two".to_string());
        assert_eq!(receiver.try_recv().unwrap(), (1, "one".to_string()));
        assert_eq!(receiver.try_recv().unwrap(), (2, "two".to_string()));

        let (resumed_id, resumed, replay) = bus.subscribe(Some(1));
        assert_eq!(replay, vec![(2, "two".to_string())]);
        bus.push("three".to_string());
        assert_eq!(resumed.try_recv().unwrap(), (3, "three".to_string()));

        bus.unsubscribe(first);
        assert_eq!(bus.subscribers.len(), 1, "unsubscribe reaps at disconnect");
        assert_eq!(bus.subscribers[0].0, resumed_id);
        drop(receiver);
        bus.push("four".to_string());
        assert_eq!(bus.subscribers.len(), 1, "closed subscribers are dropped");
    }

    #[test]
    fn event_cursor_resyncs_to_the_head_without_replaying() {
        let mut offset = 0;
        assert_eq!(next_event_offset(&mut offset, 5), Some(0));
        assert_eq!(offset, 0, "fresh program reads from the start");

        let mut offset = 5;
        assert_eq!(next_event_offset(&mut offset, 5), None, "caught up");

        // A replaced or pruned store ends below the cursor: move to its head
        // (no replay from the start) and stream only what comes after.
        let mut offset = 9;
        assert_eq!(next_event_offset(&mut offset, 3), None);
        assert_eq!(offset, 3);
        assert_eq!(next_event_offset(&mut offset, 4), Some(3));
    }

    #[test]
    fn git_routes_parse_smart_http_paths() {
        let make = |target: &str| httpd::Request {
            method: "GET".to_string(),
            target: target.to_string(),
            version: "HTTP/1.1".to_string(),
            headers: vec![],
            body: vec![],
        };
        let route = parse_git_route(&make(
            "/git/hackerone/acme/x/info/refs?service=git-upload-pack",
        ))
        .expect("clone advertisement");
        assert_eq!(route.reference, "hackerone/acme/x");
        assert!(matches!(
            route.action,
            GitAction::InfoRefs(GitService::UploadPack)
        ));
        let route = parse_git_route(&make(
            "/git/hackerone/acme/x/info/refs?service=git-receive-pack",
        ))
        .expect("push advertisement");
        assert!(matches!(
            route.action,
            GitAction::InfoRefs(GitService::ReceivePack)
        ));
        let route = parse_git_route(&make("/git/x/git-upload-pack")).expect("fetch rpc");
        assert_eq!(route.reference, "x");
        assert!(matches!(
            route.action,
            GitAction::Rpc(GitService::UploadPack)
        ));
        assert!(matches!(
            parse_git_route(&make("/git/x/git-receive-pack"))
                .unwrap()
                .action,
            GitAction::Rpc(GitService::ReceivePack)
        ));
        for target in [
            "/mcp",
            "/git/x/info/refs",
            "/git/x/info/refs?service=git-dumb",
            "/git//info/refs?service=git-upload-pack",
            "/git/x/other",
        ] {
            assert!(parse_git_route(&make(target)).is_none(), "{}", target);
        }
        assert_eq!(
            query_param("/p?a=1&service=git-upload-pack&b=2", "service").as_deref(),
            Some("git-upload-pack")
        );
    }

    #[test]
    fn event_bus_ring_is_bounded() {
        let mut bus = EventBus::default();
        for index in 0..(EVENT_RING + 10) {
            bus.push(format!("event-{}", index));
        }
        assert_eq!(bus.ring.len(), EVENT_RING);
        assert_eq!(bus.ring.front().unwrap().0, 11);
        assert_eq!(bus.ring.back().unwrap().0, (EVENT_RING + 10) as u64);
    }

    #[test]
    fn slow_drip_request_hits_the_total_deadline() {
        use std::io::Write;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let writer = std::thread::spawn(move || {
            let Ok(mut stream) = TcpStream::connect(addr) else {
                return;
            };
            for byte in b"GET /mcp HTTP/1.1\r\nHost: x\r\n\r\n" {
                if stream.write_all(&[*byte]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(DeadlineReader {
            stream,
            deadline: Instant::now() + Duration::from_millis(300),
        });
        let started = Instant::now();
        let result =
            httpd::read_request(&mut reader, httpd::MAX_HEADER_BYTES, httpd::MAX_BODY_BYTES);
        assert_eq!(result, Err(httpd::ReadError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(10));
        writer.join().unwrap();
    }

    #[tear_pbt::test]
    fn origin_matches_host_for_generated_hosts() {
        use tear_pbt::prelude::*;
        let gen = gens::tuple((gens::alphanumeric().max_len(8), gens::u8_range(0..=2)));
        property(gen, |_cx, (token, mode): (String, u8)| {
            let host = format!("h{token}.test");
            let make = |origin: Option<String>| httpd::Request {
                method: "POST".to_string(),
                target: "/api/auth/login".to_string(),
                version: "HTTP/1.1".to_string(),
                headers: {
                    let mut h = vec![("host".to_string(), host.clone())];
                    if let Some(o) = origin {
                        h.push(("origin".to_string(), o));
                    }
                    h
                },
                body: vec![],
            };
            match mode % 3 {
                0 => prop_assert!(
                    origin_matches_host(&make(None)),
                    "origin-absent-passes"
                ),
                1 => prop_assert!(
                    origin_matches_host(&make(Some(format!("http://{host}/login")))),
                    "origin-same-host-passes"
                ),
                _ => prop_assert!(
                    !origin_matches_host(&make(Some(format!("http://{token}x.test")))),
                    "origin-foreign-host-fails"
                ),
            }
        })
        .example(("abc".to_string(), 0u8))
        .example(("abc".to_string(), 1u8))
        .example(("abc".to_string(), 2u8))
        .check();
    }


    #[tear_pbt::test]
    fn route_realm_reservation_for_generated_paths() {
        use tear_pbt::prelude::*;
        let prefixes = gens::constant_from([
            "/mcp", "/mcp/", "/git", "/git/", "/api", "/api/", "/assets/", "/programs", "/",
        ]);
        let gen = gens::tuple((
            prefixes,
            gens::alphanumeric().max_len(6),
            gens::bool(),
            gens::bool(),
        ));
        property(gen, |_cx, (prefix, segment, trailing_slash, has_git): (
            &str,
            String,
            bool,
            bool,
        )| {
            let mut path = format!("{prefix}{segment}");
            if trailing_slash {
                path.push('/');
            }
            let realm = route_realm(&path, has_git);
            let reserved = path.starts_with("/mcp/")
                || path == "/git"
                || path.starts_with("/git/")
                || path == "/api"
                || path.starts_with("/api/");
            if has_git {
                prop_assert_eq!(
                    realm,
                    RouteRealm::GatedGit,
                    "git-route-always-gated"
                );
            }
            if path == "/mcp" && !has_git {
                prop_assert_eq!(
                    realm,
                    RouteRealm::GatedMcp,
                    "mcp-exact-gated"
                );
            }
            if reserved && !has_git {
                prop_assert!(
                    realm != RouteRealm::Static,
                    "reserved-never-classifies-static"
                );
            }
            if (path == "/api" || path.starts_with("/api/")) && !has_git {
                prop_assert_eq!(realm, RouteRealm::Api, "api-prefix-classifies-api");
            }
            if !reserved && path != "/mcp" && !has_git {
                prop_assert_eq!(
                    realm,
                    RouteRealm::Static,
                    "unknown-path-classifies-static"
                );
            }
            prop_assert!(
                realm != RouteRealm::Api || has_git || path == "/api" || path.starts_with("/api/"),
                "api-realm-only-for-api-paths"
            );
        })
        .example(("/mcp/", "x".to_string(), false, false))
        .example(("/git/", "x".to_string(), false, false))
        .example(("/api/", "stats".to_string(), false, false))
        .example(("/programs", "".to_string(), false, false))
        .example(("/mcp", "".to_string(), false, false))
        .example(("/git", "anything".to_string(), true, true))
        .check();
    }


    #[test]
    fn concurrent_resets_forced_reorder_settles_file_and_memory() {
        use std::io::Read;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        static CTR: AtomicUsize = AtomicUsize::new(0);
        let n = CTR.fetch_add(1, Ordering::SeqCst);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/serve-reset")
            .join(format!("forced-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let token_path = root.join("serve-token");
        std::fs::write(&token_path, "initial-token\n").unwrap();
        let state = Arc::new(ServerState {
            token_hash: Arc::new(RwLock::new(auth::hash_token("initial-token"))),
            token_reset_lock: Mutex::new(()),
            token_path: token_path.clone(),
            root: Some(root.display().to_string()),
            web: Arc::new(crate::web::WebState::new(root.clone())),
            auth: crate::webauth::AuthDb::open(&root).unwrap(),
            stop: Arc::new(AtomicBool::new(false)),
            conns: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            events: Arc::new(Mutex::new(EventBus::default())),
        });

        fn run_reset(state: Arc<ServerState>) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let mut client = TcpStream::connect(addr).unwrap();
            let (mut server_side, _) = listener.accept().unwrap();
            reset_mcp_token(&mut server_side, &state);
            drop(server_side);
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buf = Vec::new();
            client.read_to_end(&mut buf).unwrap();
            let text = String::from_utf8_lossy(&buf);
            let body = text.split("\r\n\r\n").nth(1).unwrap_or("");
            let value: serde_json::Value = serde_json::from_str(body).unwrap();
            value["token"].as_str().unwrap().to_string()
        }

        RESET_PAUSE_ARMED.store(true, Ordering::SeqCst);
        RESET_PAUSE_RELEASED.store(false, Ordering::SeqCst);
        let a = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || run_reset(state))
        };
        // Wait until reset A has written its token file and paused before
        // the in-memory hash swap.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while RESET_PAUSE_ARRIVALS.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "reset A never paused");
            std::thread::sleep(Duration::from_millis(1));
        }
        let b = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || run_reset(state))
        };
        // Give B time to write its file and swap (pre-fix) or block on the
        // serialization lock (post-fix), then release A.
        std::thread::sleep(Duration::from_millis(200));
        RESET_PAUSE_RELEASED.store(true, Ordering::SeqCst);
        let token_b = b.join().expect("reset B thread");
        let token_a = a.join().expect("reset A thread");
        RESET_PAUSE_ARMED.store(false, Ordering::SeqCst);
        RESET_PAUSE_RELEASED.store(false, Ordering::SeqCst);
        RESET_PAUSE_ARRIVALS.store(0, Ordering::SeqCst);

        let file_token = std::fs::read_to_string(&token_path).unwrap();
        let file_token = file_token.trim().to_string();
        let hash = *state.token_hash.read().unwrap();
        assert_eq!(file_token, token_b, "last file writer holds the file");
        assert!(
            auth::token_matches(&hash, Some(&file_token)),
            "token in file must be the validating token after resets settle"
        );
        if token_a != file_token {
            assert!(
                !auth::token_matches(&hash, Some(&token_a)),
                "superseded token A must reject"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

}
