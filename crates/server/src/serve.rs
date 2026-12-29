use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::net::IpAddr;
use std::net::SocketAddr;
use std::net::TcpListener;
use std::net::TcpStream;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::RwLock;
use std::time::Duration;
use std::time::Instant;

use serde_json::json;
use serde_json::Value;
use zb_core::git::Repo;
use zb_core::record_files::require_own_git_dir;
use zb_core::record_files::GIT_DIR_NOT_OWN;

use crate::access;
use crate::auth;
use crate::committer::Written;
use crate::committer::{self};
use crate::httpd;
use crate::util::*;

const MAX_CONNECTIONS: usize = 64;
/// Long-lived SSE streams have their own budget, so open streams can never
/// take the connection slots short requests need (web app, API, MCP posts).
const MAX_STREAMS: usize = 128;
/// File transfers last as long as their bytes take, so they have their own
/// budget too.
const MAX_TRANSFERS: usize = 64;
/// The web page's downloads, apart from `zb file`'s: a paused video keeps its
/// place until the write times out. A browser on HTTP/1.1 opens six at a time.
const MAX_WEB_DOWNLOADS: usize = 32;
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

pub struct ServeConfig {
    pub bind_addr: IpAddr,
    pub port: u16,
    pub token_path: PathBuf,
    /// 0600 file holding the admin bearer token for `/admin/mcp`.
    pub admin_token_path: PathBuf,
    /// Optional 0600 file holding the Discord webhook URL.
    pub webhook_file: Option<PathBuf>,
    /// Optional public origin (`server.origin`) for the request link.
    pub public_url: Option<String>,
}

pub fn cmd_serve(
    store: &crate::store::Store,
    config: ServeConfig,
    executor: Arc<dyn crate::mcp::ToolExecutor>,
) -> Res<i32> {
    let token = auth::load_server_token(&config.token_path)?;
    let admin_token = auth::load_server_token(&config.admin_token_path)?;
    if token == admin_token {
        return zb_err(
            "zb serve: the admin token must differ from the serve token; use a separate admin token file",
        );
    }
    let discord =
        crate::discord::load_notifier(config.webhook_file.as_deref(), config.public_url.as_deref());
    run(
        store,
        config.bind_addr,
        config.port,
        token,
        admin_token,
        config.token_path,
        executor,
        discord,
    )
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
    written: Written,
    executor: Arc<dyn crate::mcp::ToolExecutor>,
    token_hash: Arc<RwLock<[u8; 32]>>,
    admin_token_hash: [u8; 32],
    /// Serializes token resets so the token-file write and the in-memory
    /// hash swap are atomic with respect to other resets (validators only
    /// ever read the RwLock; they never take this lock).
    token_reset_lock: Mutex<()>,
    token_path: PathBuf,
    root: Option<String>,
    stop: Arc<AtomicBool>,
    conns: Arc<AtomicUsize>,
    streams: Arc<AtomicUsize>,
    transfers: Arc<AtomicUsize>,
    web_downloads: Arc<AtomicUsize>,
    events: Arc<Mutex<EventBus>>,
    /// Version-accepted MCP session ids issued at initialize; in-memory only.
    mcp_sessions: Arc<Mutex<HashSet<String>>>,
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

/// Reads with a limit on each wait and, while `deadline` is set, on the whole.
pub(crate) struct DeadlineReader {
    stream: TcpStream,
    deadline: Option<Instant>,
    idle: Duration,
}

impl DeadlineReader {
    fn new(stream: TcpStream) -> Self {
        DeadlineReader {
            stream,
            deadline: Some(Instant::now() + REQUEST_DEADLINE),
            idle: READ_TIMEOUT,
        }
    }

    /// From here only a silent client times out: a large file may take longer
    /// than any total budget.
    fn idle_only(&mut self) {
        self.deadline = None;
    }

    pub(crate) fn stop_within(&mut self, budget: Duration) {
        self.deadline = Some(Instant::now() + budget);
    }
}

impl Read for DeadlineReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut wait = self.idle;
        if let Some(deadline) = self.deadline {
            let now = Instant::now();
            if now >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "request deadline exceeded",
                ));
            }
            wait = wait.min(deadline - now);
        }
        self.stream.set_read_timeout(Some(wait))?;
        self.stream.read(buf)
    }
}

/// One unit of a bounded budget: short requests, open event streams and file
/// transfers each have one, so none can starve another.
struct Slot {
    used: Arc<AtomicUsize>,
}

impl Slot {
    fn acquire(used: Arc<AtomicUsize>, max: usize) -> Option<Self> {
        if used.fetch_add(1, Ordering::SeqCst) + 1 > max {
            used.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot { used })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.used.fetch_sub(1, Ordering::SeqCst);
    }
}

fn run(
    store: &crate::store::Store,
    bind: IpAddr,
    port: u16,
    token: String,
    admin_token: String,
    token_path: PathBuf,
    executor: Arc<dyn crate::mcp::ToolExecutor>,
    discord: Option<Arc<crate::discord::DiscordNotifier>>,
) -> Res<i32> {
    install_signal_handlers();
    let (web_data_dir, web_data_override) = zb_core::dirs::web_data_dir(&store.root);
    if web_data_override && !web_data_dir.exists() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&web_data_dir)
            .map_err(|e| format!("create web data dir {}: {}", web_data_dir.display(), e))?;
    }
    let auth_db_path = web_data_dir.join("auth.db");
    let auth_db = crate::webauth::AuthDb::open(&web_data_dir).map_err(|e| {
        format!(
            "cannot open web auth database {}: {}",
            auth_db_path.display(),
            e
        )
    })?;
    let mut web_state = crate::web::WebState::new(store.root.clone(), executor.clone());
    web_state.discord = discord;
    let web = Arc::new(web_state);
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
        "zb serve: admin MCP endpoint http://{}/admin/mcp (admin bearer token required)",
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
    let (written, writes) = Written::channel();
    let state = Arc::new(ServerState {
        written: written.clone(),
        executor,
        token_hash: Arc::new(RwLock::new(auth::hash_token(&token))),
        admin_token_hash: auth::hash_token(&admin_token),
        token_reset_lock: Mutex::new(()),
        token_path,
        root: Some(store.root.display().to_string()),
        web: web.clone(),
        auth: auth_db,
        stop: Arc::new(AtomicBool::new(false)),
        conns: Arc::new(AtomicUsize::new(0)),
        streams: Arc::new(AtomicUsize::new(0)),
        transfers: Arc::new(AtomicUsize::new(0)),
        web_downloads: Arc::new(AtomicUsize::new(0)),
        events: Arc::new(Mutex::new(EventBus::default())),
        mcp_sessions: Arc::new(Mutex::new(HashSet::new())),
    });
    let watcher = {
        let root = store.root.clone();
        let bus = state.events.clone();
        let stop = state.stop.clone();
        std::thread::spawn(move || watch_events(&root, bus, stop))
    };
    let committer = committer::start(store.root.clone(), state.stop.clone(), writes);
    // What an earlier server, or a `zb` command on the server, left uncommitted.
    written.signal();
    serve_loop(listener, state.clone());
    eprintln!("zb serve: shutting down");
    state.stop.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(2);
    let open = |used: &AtomicUsize| used.load(Ordering::SeqCst) > 0;
    while (open(&state.conns)
        || open(&state.streams)
        || open(&state.transfers)
        || open(&state.web_downloads))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = watcher.join();
    let _ = committer.join();
    Ok(0)
}

/// Accepts connections until `state.stop` or a signal stops the process.
/// Each accepted connection runs on its own thread while it holds a
/// connection slot.
fn serve_loop(listener: TcpListener, state: Arc<ServerState>) {
    while !state.stop.load(Ordering::SeqCst) && !SIGNAL_STOP.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                let Some(slot) = Slot::acquire(state.conns.clone(), MAX_CONNECTIONS) else {
                    let mut stream = stream;
                    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
                    let _ = httpd::write_response(&mut stream, &httpd::Response::empty(503));
                    continue;
                };
                let state = state.clone();
                std::thread::spawn(move || handle_connection(stream, state, slot));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

fn handle_connection(stream: TcpStream, state: Arc<ServerState>, slot: Slot) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let mut writer = stream;
    let Ok(read_side) = writer.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(DeadlineReader::new(read_side));
    let mut request = match httpd::read_request_head(&mut reader, httpd::MAX_HEADER_BYTES) {
        Ok(Some(request)) => request,
        Ok(None) => return,
        Err(e) => return read_failed(&mut writer, &e),
    };
    // Transfer routes are gated before the body, which they stream; every
    // other route reads it here, with /mcp allowed a snapshot capture payload.
    let early_realm = route_realm(request.path(), false);
    if early_realm.is_transfer() {
        let refusal = |status, message: &str| crate::web::err_response(status, message);
        let web = early_realm == RouteRealm::SessionFiles;
        let account = if web {
            session_account(&state, &request)
        } else {
            None
        };
        let gate_refusal = account
            .as_ref()
            .and_then(|account| access::gate(account, &request.method, request.path()).err());
        let denied = if web && account.is_none() {
            Some(refusal(401, "unauthorized"))
        } else if let Some(response) = gate_refusal {
            Some(response)
        } else if web && !matches!(request.method.as_str(), "GET" | "PUT") {
            Some(refusal(405, "method not allowed").with_header("Allow", "GET, PUT"))
        } else if web
            && request.method == "PUT"
            && !(request.has_origin() && origin_matches_host(&request))
        {
            Some(refusal(403, "a save must come from this server's own page"))
        } else if !web && !token_ok(&state, request.bearer_token()) {
            Some(refusal(401, "unauthorized"))
        } else if !web && request.has_origin() {
            Some(refusal(403, "requests with an Origin header are refused"))
        } else {
            None
        };
        if let Some(response) = denied {
            return crate::files::refuse(&mut writer, &mut reader, &request, response);
        }
        // A listing or a save from the web page is as short as any request and
        // stays one; a download lasts as long as the reader takes.
        let budget = if !web {
            Some((&state.transfers, MAX_TRANSFERS))
        } else if request.method == "GET" && names_a_file(&request) {
            Some((&state.web_downloads, MAX_WEB_DOWNLOADS))
        } else {
            None
        };
        let _transfer = match budget {
            None => None,
            Some((used, max)) => {
                let Some(transfer) = Slot::acquire(used.clone(), max) else {
                    let response = refusal(503, "too many file transfers");
                    return crate::files::refuse(&mut writer, &mut reader, &request, response);
                };
                // The transfer lives on its own budget from here.
                drop(slot);
                reader.get_mut().idle_only();
                Some(transfer)
            }
        };
        let root = state.root.as_deref();
        if web {
            // A save from the page commits itself.
            crate::review::files(
                &mut writer,
                &mut reader,
                &request,
                &state.web,
                &state.auth,
                account.as_ref().expect("web session was checked"),
            );
        } else {
            crate::files::handle(&mut writer, &mut reader, &request, root);
            if request.method == "PUT" {
                state.written.signal();
            }
        }
        return;
    }
    // Only an authenticated POST /mcp may present a snapshot capture payload;
    // an unauthenticated caller gets the small cap before any byte is copied.
    let body_cap = if request.method == "POST"
        && request.path() == "/mcp"
        && token_ok(&state, request.bearer_token())
    {
        httpd::MCP_MAX_BODY_BYTES
    } else {
        httpd::MAX_BODY_BYTES
    };
    if let Err(e) = httpd::read_body(&mut reader, &mut request, body_cap) {
        return read_failed(&mut writer, &e);
    }
    let git_route = parse_git_route(&request);
    let path = request.path();
    let realm = route_realm(path, git_route.is_some());
    if matches!(
        realm,
        RouteRealm::GatedMcp | RouteRealm::GatedGit | RouteRealm::GatedAdminMcp
    ) {
        let presented: Option<String> = match request.bearer_token() {
            Some(token) => Some(token.to_string()),
            // Git clients speak Basic auth; the password is the same token.
            None if git_route.is_some() => request.basic_password(),
            None => None,
        };
        let authorized = if realm == RouteRealm::GatedAdminMcp {
            admin_token_ok(&state, presented.as_deref())
        } else {
            token_ok(&state, presented.as_deref())
        };
        if !authorized {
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
            ("POST", "/mcp" | "/admin/mcp") => handle_post(&mut writer, &request, &state),
            ("GET", "/mcp" | "/admin/mcp") => {
                match Slot::acquire(state.streams.clone(), MAX_STREAMS) {
                    Some(_stream_slot) => {
                        // The stream lives on the stream budget from here, so
                        // give the request slot back: open streams must not
                        // starve the web app, the API, or MCP posts.
                        drop(slot);
                        handle_sse(&mut writer, &request, &state);
                    }
                    None => {
                        let _ = httpd::write_response(&mut writer, &httpd::Response::empty(503));
                    }
                }
            }
            ("DELETE", "/mcp" | "/admin/mcp") => {
                let terminated = valid_mcp_session(&state, &request).map(|session| {
                    state
                        .mcp_sessions
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&session)
                });
                let response = if terminated == Some(true) {
                    httpd::Response::empty(204)
                } else {
                    httpd::Response::empty(405).with_header("Allow", "GET, POST")
                };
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
    if realm == RouteRealm::GatedPlugin {
        if !token_ok(&state, request.bearer_token()) {
            let response = crate::web::err_response(401, "unauthorized");
            let _ = httpd::write_response(&mut writer, &response);
            return;
        }
        if request.has_origin() {
            let response =
                crate::web::err_response(403, "requests with an Origin header are refused");
            let _ = httpd::write_response(&mut writer, &response);
            return;
        }
        let response = crate::campaigns::plugin_dispatch(
            &state.web,
            &request.method,
            request.path(),
            &request.body,
        );
        let _ = httpd::write_response(&mut writer, &response);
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

/// Whether a web file route asks for one file rather than the list.
fn names_a_file(request: &httpd::Request) -> bool {
    let target = request.target.strip_prefix("/api").unwrap_or_default();
    zb_core::files::FileRoute::parse(target).is_ok_and(|route| route.path.is_some())
}

fn token_ok(state: &ServerState, presented: Option<&str>) -> bool {
    let token_hash = *state.token_hash.read().unwrap_or_else(|p| p.into_inner());
    auth::token_matches(&token_hash, presented)
}

fn admin_token_ok(state: &ServerState, presented: Option<&str>) -> bool {
    auth::token_matches(&state.admin_token_hash, presented)
}

pub(crate) fn read_error_status(e: &httpd::ReadError) -> u16 {
    match e {
        httpd::ReadError::HeadersTooLarge => 431,
        httpd::ReadError::BodyTooLarge => 413,
        httpd::ReadError::LengthRequired => 411,
        httpd::ReadError::Timeout => 408,
        httpd::ReadError::Write(_) => 500,
        httpd::ReadError::BadRequest(_) | httpd::ReadError::Io => 400,
    }
}

fn read_failed(writer: &mut TcpStream, e: &httpd::ReadError) {
    let _ = httpd::write_response(writer, &httpd::Response::empty(read_error_status(e)));
}

/// Which realm a request path belongs to, decided before any auth check.
/// A parsed git route is gated whatever the path; reserved MCP/git/API
/// prefixes never fall through to the public SPA (Static).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteRealm {
    GatedMcp,
    GatedAdminMcp,
    GatedGit,
    GatedFiles,
    GatedPlugin,
    /// The web app's file reads and saves, gated by its session.
    SessionFiles,
    Api,
    Reserved,
    Static,
}

impl RouteRealm {
    /// Whether the route moves file bytes, however it is guarded: it is then
    /// gated before the body, and a transfer takes a slot of its own.
    fn is_transfer(self) -> bool {
        matches!(self, RouteRealm::GatedFiles | RouteRealm::SessionFiles)
    }
}

fn route_realm(path: &str, has_git_route: bool) -> RouteRealm {
    if has_git_route {
        return RouteRealm::GatedGit;
    }
    if path == "/mcp" {
        return RouteRealm::GatedMcp;
    }
    if path == "/admin/mcp" {
        return RouteRealm::GatedAdminMcp;
    }
    if path
        .strip_prefix(zb_core::files::FILES_PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    {
        return RouteRealm::GatedFiles;
    }
    if path.starts_with("/api/files/") {
        return RouteRealm::SessionFiles;
    }
    if path == "/plugin" || path.starts_with("/plugin/") {
        return RouteRealm::GatedPlugin;
    }
    if path == "/api" || path.starts_with("/api/") {
        return RouteRealm::Api;
    }
    if path.starts_with("/mcp/")
        || path.starts_with("/admin/mcp/")
        || path == "/git"
        || path.starts_with("/git/")
    {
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

fn session_account(
    state: &ServerState,
    request: &httpd::Request,
) -> Option<crate::webauth::Account> {
    match state
        .auth
        .validate_session(request.cookie(crate::webauth::SESSION_COOKIE))
    {
        Ok(account) => account,
        Err(e) => {
            log_auth_err("auth database error", &e);
            None
        }
    }
}

/// The answer a reverse proxy asks for before it passes a request on.
/// `write_response` adds `Cache-Control: no-store`.
fn auth_check(state: &ServerState, request: &httpd::Request) -> httpd::Response {
    if !origin_matches_host(request) {
        return crate::web::err_response(403, "forbidden");
    }
    if let Some(token) = request.bearer_token() {
        let token_hash = *state.token_hash.read().unwrap_or_else(|p| p.into_inner());
        return if auth::token_matches(&token_hash, Some(token)) {
            httpd::Response::empty(200).with_header("X-ZuBug-Role", "agent")
        } else {
            crate::web::err_response(401, "unauthorized")
        };
    }
    let Some(account) = session_account(state, request) else {
        return crate::web::err_response(401, "unauthorized");
    };
    if let Err(response) = access::gate(&account, request.method.as_str(), request.path()) {
        return response;
    }
    httpd::Response::empty(200).with_header("X-ZuBug-Role", "operator")
}

fn json_body_password(request: &httpd::Request) -> Option<String> {
    let value: Value = serde_json::from_slice(&request.body).ok()?;
    value.get("password")?.as_str().map(|s| s.to_string())
}

fn json_body_login(request: &httpd::Request) -> Option<(Option<String>, String)> {
    let value: Value = serde_json::from_slice(&request.body).ok()?;
    let password = value.get("password")?.as_str()?.to_string();
    let name = match value.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => return None,
    };
    Some((name, password))
}

fn auth_error_response(
    e: crate::webauth::AuthErr,
    context: &str,
    already_exists: &str,
) -> httpd::Response {
    use crate::webauth::AuthErr;
    match e {
        AuthErr::AlreadyExists => crate::web::err_response(409, already_exists),
        AuthErr::TooShort => crate::web::err_response(
            400,
            format!(
                "password must be at least {} characters",
                crate::webauth::MIN_PASSWORD_LEN
            ),
        ),
        AuthErr::InvalidCredentials => crate::web::err_response(401, "invalid credentials"),
        AuthErr::InvalidName => crate::web::err_response(400, "invalid account name"),
        AuthErr::NotFound => crate::web::err_response(404, "account not found"),
        AuthErr::NotAllowed => crate::web::err_response(400, "not allowed"),
        AuthErr::Disabled => crate::web::err_response(409, "account is disabled"),
        e @ AuthErr::Internal(_) => {
            log_auth_err(context, &e);
            crate::web::err_response(500, "server error")
        }
    }
}

fn password_login_response(
    stream: &mut TcpStream,
    result: Result<String, crate::webauth::AuthErr>,
    context: &str,
) {
    let response = match result {
        Ok(token) => httpd::Response::json(200, &json!({"ok": true, "authenticated": true}))
            .with_header("Set-Cookie", &crate::webauth::session_cookie_header(&token)),
        Err(e) => auth_error_response(e, context, "credential already exists"),
    };
    let _ = httpd::write_response(stream, &response);
}

fn json_body_own_password(request: &httpd::Request) -> Option<(String, String)> {
    let value: Value = serde_json::from_slice(&request.body).ok()?;
    let current = value.get("current_password")?.as_str()?.to_string();
    let new = value.get("new_password")?.as_str()?.to_string();
    Some((current, new))
}

fn account_json(account: &crate::webauth::Account) -> Value {
    json!({
        "name": account.name,
        "role": account.role.as_str(),
        "disabled": account.disabled,
        "created_at": crate::util::fmt_unix_secs(account.created_at),
    })
}

fn assignments_json(list: Vec<crate::webauth::Assignment>) -> Value {
    let items: Vec<Value> = list
        .into_iter()
        .map(|a| {
            json!({
                "name": a.name,
                "assigned_by": a.assigned_by,
                "assigned_at": crate::util::fmt_unix_secs(a.assigned_at),
                "removed_by": a.removed_by,
                "removed_at": a.removed_at.map(crate::util::fmt_unix_secs),
            })
        })
        .collect();
    json!({"assignments": items})
}

fn json_body_name(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    Some(value.get("name")?.as_str()?.to_string())
}

/// Account and assignment routes, admin only through the gate. `None` means
/// the path belongs to another handler.
fn accounts_and_assignments(
    state: &ServerState,
    account: &crate::webauth::Account,
    method: &str,
    seg: &[&str],
    body: &[u8],
) -> Option<httpd::Response> {
    use crate::webauth::Role;
    let accounts = matches!(
        seg,
        ["api", "accounts"] | ["api", "accounts", _] | ["api", "accounts", _, "password"]
    );
    let assignments = matches!(
        seg,
        ["api", "findings", _, _, _, "assignments"]
            | ["api", "findings", _, _, _, "assignments", _, "remove"]
    );
    if !accounts && !assignments {
        // A percent-encoded slash inside a finding ref merges path segments;
        // an intended assignment route that decodes to the wrong shape is a
        // malformed ref (404), not a method error on the finding route.
        let mentions_assignments = seg.iter().any(|part| {
            *part == "assignments" || part.contains("/assignments") || part.contains("assignments/")
        });
        if seg.len() >= 2
            && seg[0] == "api"
            && seg[1] == "findings"
            && mentions_assignments
            && seg[2..].iter().any(|part| part.contains('/'))
        {
            return Some(crate::web::err_response(404, "finding not found"));
        }
        return None;
    }
    let allowed = |allow: &str| {
        crate::web::err_response(405, "method not allowed").with_header("Allow", allow)
    };
    let auth_fail = |e, context| auth_error_response(e, context, "account already exists");
    let response = match (method, seg) {
        ("GET", ["api", "accounts"]) => match state.auth.list_accounts() {
            Ok(list) => httpd::Response::json(
                200,
                &json!({"accounts": list.iter().map(account_json).collect::<Vec<_>>()}),
            ),
            Err(e) => auth_fail(e, "account list failed"),
        },
        ("POST", ["api", "accounts"]) => {
            let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let name = parsed.get("name").and_then(Value::as_str).unwrap_or("");
            let password = parsed.get("password").and_then(Value::as_str).unwrap_or("");
            match state.auth.create_reviewer(name, password) {
                Ok(created) => {
                    httpd::Response::json(201, &json!({"account": account_json(&created)}))
                }
                Err(e) => auth_fail(e, "account create failed"),
            }
        }
        ("POST", ["api", "accounts", name]) => {
            let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let Some(disabled) = parsed.get("disabled").and_then(Value::as_bool) else {
                return Some(crate::web::err_response(
                    400,
                    "disabled must be true or false",
                ));
            };
            match state.auth.set_disabled(name, disabled) {
                Ok(updated) => {
                    httpd::Response::json(200, &json!({"account": account_json(&updated)}))
                }
                Err(e) => auth_fail(e, "account disable failed"),
            }
        }
        ("POST", ["api", "accounts", name, "password"]) => {
            let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let password = parsed.get("password").and_then(Value::as_str).unwrap_or("");
            match state.auth.account_by_name(name) {
                Ok(Some(existing)) if existing.role == Role::Admin => crate::web::err_response(
                    400,
                    "the admin password is changed from the admin's own account",
                ),
                Ok(Some(_)) => match state.auth.reset_password(name, password) {
                    Ok(()) => httpd::Response::json(200, &json!({"ok": true})),
                    Err(e) => auth_fail(e, "account password reset failed"),
                },
                Ok(None) => crate::web::err_response(404, "account not found"),
                Err(e) => auth_fail(e, "account lookup failed"),
            }
        }
        _ if accounts => allowed(if matches!(seg, ["api", "accounts"]) {
            "GET, POST"
        } else {
            "POST"
        }),
        ("GET", ["api", "findings", platform, handle, slug, "assignments"]) => {
            if !access::three_part_ref(&[platform, handle, slug]) {
                return Some(crate::web::err_response(404, "finding not found"));
            }
            let reference = format!("{platform}/{handle}/{slug}");
            match state.auth.assignments(&reference) {
                Ok(list) => httpd::Response::json(200, &assignments_json(list)),
                Err(e) => auth_fail(e, "assignment list failed"),
            }
        }
        ("POST", ["api", "findings", platform, handle, slug, "assignments"]) => {
            if !access::three_part_ref(&[platform, handle, slug]) {
                return Some(crate::web::err_response(404, "finding not found"));
            }
            match crate::web::finding_exists(&state.web, platform, handle, slug) {
                Ok(true) => {}
                Ok(false) => return Some(crate::web::err_response(404, "finding not found")),
                Err(e) => return Some(crate::web::err_response(e.status, e.msg)),
            }
            let Some(name) = json_body_name(body) else {
                return Some(crate::web::err_response(400, "name is required"));
            };
            let reference = format!("{platform}/{handle}/{slug}");
            match state.auth.assign(&reference, &name, &account.name) {
                Ok(list) => httpd::Response::json(200, &assignments_json(list)),
                Err(crate::webauth::AuthErr::NotFound) => {
                    crate::web::err_response(404, "account not found")
                }
                Err(crate::webauth::AuthErr::NotAllowed) => {
                    crate::web::err_response(400, "the admin account cannot be assigned")
                }
                Err(crate::webauth::AuthErr::Disabled) => {
                    crate::web::err_response(409, "account is disabled")
                }
                Err(e) => auth_fail(e, "assignment failed"),
            }
        }
        ("POST", ["api", "findings", platform, handle, slug, "assignments", name, "remove"]) => {
            if !access::three_part_ref(&[platform, handle, slug]) {
                return Some(crate::web::err_response(404, "finding not found"));
            }
            let reference = format!("{platform}/{handle}/{slug}");
            match state
                .auth
                .remove_assignment(&reference, name, &account.name)
            {
                Ok(list) => httpd::Response::json(200, &assignments_json(list)),
                Err(crate::webauth::AuthErr::NotFound) => {
                    crate::web::err_response(404, "not assigned")
                }
                Err(e) => auth_fail(e, "assignment removal failed"),
            }
        }
        _ => allowed(
            if matches!(seg, ["api", "findings", _, _, _, "assignments"]) {
                "GET, POST"
            } else {
                "POST"
            },
        ),
    };
    Some(response)
}

fn handle_api(stream: &mut TcpStream, request: &httpd::Request, state: &ServerState) {
    let method = request.method.as_str();
    let path = request.path();
    if method == "GET" && path == "/api/health" {
        let response = crate::web::health(&state.web);
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "GET" && path == "/api/version" {
        let response = httpd::Response::json(200, &crate::web::version_info());
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "GET" && path == "/api/auth/me" {
        let account = session_account(state, request);
        let response = match state.auth.has_credential() {
            Ok(exists) => {
                let mut body = json!({
                    "authenticated": account.is_some(),
                    "credential_exists": exists,
                    "needs_setup": !exists,
                });
                if let Some(account) = &account {
                    body["name"] = json!(account.name);
                    body["role"] = json!(account.role.as_str());
                }
                httpd::Response::json(200, &body)
            }
            Err(e) => {
                log_auth_err("auth database error", &e);
                crate::web::err_response(500, "server error")
            }
        };
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "GET" && path == "/api/auth/check" {
        let _ = httpd::write_response(stream, &auth_check(state, request));
        return;
    }
    // State-changing API requests: a present Origin must match the Host.
    if matches!(method, "POST" | "PUT" | "DELETE") && !origin_matches_host(request) {
        let response = crate::web::err_response(403, "forbidden");
        let _ = httpd::write_response(stream, &response);
        return;
    }
    // Rebuilding the evidence zip is a page save, so it also needs an Origin
    // header to be present.
    if method == "POST" && crate::web::is_evidence_zip_path(path) && !request.has_origin() {
        let response =
            crate::web::err_response(403, "a save must come from this server's own page");
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "POST" && path == "/api/auth/setup" {
        let result = match json_body_password(request) {
            Some(password) => state.auth.setup_admin(&password),
            None => Err(crate::webauth::AuthErr::TooShort),
        };
        password_login_response(stream, result, "auth setup failed");
        return;
    }
    if method == "POST" && path == "/api/auth/login" {
        let result = match json_body_login(request) {
            Some((name, password)) => state
                .auth
                .login(name.as_deref(), &password)
                .map(|(token, _account)| token),
            None => Err(crate::webauth::AuthErr::InvalidCredentials),
        };
        password_login_response(stream, result, "auth login failed");
        return;
    }
    let Some(account) = session_account(state, request) else {
        let response = crate::web::err_response(401, "unauthorized");
        let _ = httpd::write_response(stream, &response);
        return;
    };
    if let Err(response) = access::gate(&account, method, path) {
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if method == "POST" && path == "/api/auth/password" {
        let response = match json_body_own_password(request) {
            Some((current, new)) => {
                match state.auth.change_own_password(&account, &current, &new) {
                    Ok(token) => httpd::Response::json(200, &json!({"ok": true}))
                        .with_header("Set-Cookie", &crate::webauth::session_cookie_header(&token)),
                    Err(crate::webauth::AuthErr::InvalidCredentials) => {
                        crate::web::err_response(403, "wrong current password")
                    }
                    Err(crate::webauth::AuthErr::TooShort) => crate::web::err_response(
                        400,
                        format!(
                            "password must be at least {} characters",
                            crate::webauth::MIN_PASSWORD_LEN
                        ),
                    ),
                    Err(e) => {
                        auth_error_response(e, "password change failed", "account already exists")
                    }
                }
            }
            None => crate::web::err_response(400, "current_password and new_password are required"),
        };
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
    let seg: Vec<&str> = segments.iter().map(String::as_str).collect();
    if let Some(response) = accounts_and_assignments(state, &account, method, &seg, &request.body) {
        let _ = httpd::write_response(stream, &response);
        return;
    }
    let query = crate::web::parse_query(&request.target);
    let response = crate::web::dispatch_api(
        &state.web,
        &state.auth,
        &account,
        method,
        &segments,
        &query,
        &request.body,
    );
    let _ = httpd::write_response(stream, &response);
}

/// Tear pass 3 forced-interleaving seam (cfg(test) only, compiled out of
/// production binaries): when armed, the first reset caller pauses between
/// the token-file write and the in-memory hash swap until released, so a
/// test can force write-A, write-B, swap-B, swap-A ordering deterministically.
#[cfg(test)]
static RESET_PAUSE_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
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

fn new_mcp_session_id() -> Option<String> {
    let mut buf = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .ok()?;
    Some(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn valid_mcp_session(state: &ServerState, request: &httpd::Request) -> Option<String> {
    let presented = request.header("mcp-session-id")?.trim();
    if presented.is_empty() {
        return None;
    }
    let sessions = state.mcp_sessions.lock().unwrap_or_else(|p| p.into_inner());
    sessions.contains(presented).then(|| presented.to_string())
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
    let method_name = value
        .get("method")
        .and_then(|m| m.as_str())
        .map(str::to_string);
    let is_notification = method_name
        .as_deref()
        .map(|m| m.starts_with("notifications/"))
        .unwrap_or(false);
    if method_name.as_deref() != Some("initialize")
        && method_name.is_some()
        && !is_notification
        && value.get("id").is_some()
        && valid_mcp_session(state, request).is_none()
    {
        let rid = match value.get("id") {
            Some(v @ (Value::String(_) | Value::Number(_))) => v.clone(),
            _ => Value::Null,
        };
        let response = httpd::Response::json(
            200,
            &json!({"jsonrpc": "2.0", "id": rid, "error": {"code": -32602, "message": format!("zb api version negotiation required: send a version-accepted initialize request first and pass its Mcp-Session-Id header; required protocol range [{}, {}], server protocol {}, api {}", zb_core::MIN_SUPPORTED_PROTOCOL, zb_core::MAX_SUPPORTED_PROTOCOL, zb_core::PROTOCOL_VERSION, zb_core::API_VERSION)}}),
        );
        let _ = httpd::write_response(stream, &response);
        return;
    }
    // `/admin/mcp` always serves the fleet toolset and ignores the query.
    // `?toolsets=` and `?read_only=` pick the tools of `/mcp`; a query that
    // cannot be read is refused rather than answered with more tools.
    let scope = if request.path() == "/admin/mcp" {
        crate::mcp::Scope::fleet()
    } else {
        let query = request.target.split_once('?').map(|(_, query)| query);
        match crate::mcp::Scope::from_query(query.unwrap_or("")) {
            Ok(scope) => scope,
            Err(message) => {
                let response = httpd::Response::json(
                    400,
                    &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32602, "message": message}}),
                );
                let _ = httpd::write_response(stream, &response);
                return;
            }
        }
    };
    let writes = method_name.as_deref() == Some("tools/call")
        && value["params"]["name"]
            .as_str()
            .is_some_and(crate::mcp::is_write_tool);
    let dispatched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::mcp::handle_value(
            value,
            state.root.as_deref(),
            &*state.executor,
            &scope,
            crate::mcp::Transport::Http,
        )
    }));
    // A refused or failed call may have written part of what it does.
    if writes {
        state.written.signal();
    }
    match dispatched {
        Ok(Some(response_value)) => {
            let mut response = httpd::Response::json(200, &response_value);
            if method_name.as_deref() == Some("initialize")
                && response_value.get("error").is_none()
                && response_value.get("result").is_some()
            {
                let session = valid_mcp_session(state, request).or_else(|| {
                    new_mcp_session_id().inspect(|fresh| {
                        state
                            .mcp_sessions
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .insert(fresh.clone());
                    })
                });
                match session {
                    Some(session) => {
                        response = response.with_header("Mcp-Session-Id", &session);
                    }
                    None => {
                        let rid = response_value.get("id").cloned().unwrap_or(Value::Null);
                        response = httpd::Response::json(
                            200,
                            &json!({"jsonrpc": "2.0", "id": rid, "error": {"code": -32603, "message": "zb api mcp session issuance failed: secure randomness unavailable"}}),
                        );
                    }
                }
            }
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

/// True when the peer has closed or reset the connection. The check never
/// blocks; SSE clients send nothing after the request, so any readable bytes
/// are drained and the stream is treated as alive.
fn peer_closed(stream: &TcpStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut buf = [0u8; 64];
    let read = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            libc::MSG_DONTWAIT,
        )
    };
    match read {
        0 => true,
        n if n > 0 => false,
        _ => {
            let error = std::io::Error::last_os_error();
            !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::Interrupted
                    | std::io::ErrorKind::TimedOut
            )
        }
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
        // A closed peer is noticed here instead of on the next keepalive
        // write, which can take a keepalive interval plus TCP retries.
        if stop.load(Ordering::SeqCst) || peer_closed(stream) {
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
        Ok(path) => path,
        Err(_) => {
            git_error(stream, 404);
            return;
        }
    };
    if require_own_git_dir(&repo).is_err() {
        // git shows a plain text body to the user.
        let response = httpd::Response {
            status: 403,
            content_type: Some("text/plain; charset=utf-8"),
            extra_headers: vec![],
            body: format!("this finding's {GIT_DIR_NOT_OWN}\n").into_bytes(),
        };
        let _ = httpd::write_response(stream, &response);
        return;
    }
    if !repo.join(".git").exists() {
        git_error(stream, 404);
        return;
    }
    match route.action {
        GitAction::InfoRefs(service) => advertise_refs(stream, &repo, service),
        GitAction::Rpc(service) => git_rpc(stream, request, &store, &repo, service),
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

fn git_rpc(
    stream: &mut TcpStream,
    request: &httpd::Request,
    store: &crate::store::Store,
    repo: &Path,
    service: GitService,
) {
    // Held for a push, so that no commit of zb runs in the middle of it. A
    // repository that stays busy is left to git's own locks.
    let held = (service == GitService::ReceivePack).then(|| Repo::lock(store, repo));
    if let Some(held) = &held {
        // A finding directory is a checkout, so a push must update the
        // working tree the same way finding git-init configures it.
        let configured = held
            .as_ref()
            .map_err(Clone::clone)
            .and_then(Repo::accept_pushes);
        if configured.is_err() {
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

    struct NoopExecutor;

    impl crate::mcp::ToolExecutor for NoopExecutor {
        fn run(
            &self,
            _tool_name: &str,
            _argv: &[String],
        ) -> Result<crate::mcp::ToolOutcome, String> {
            Ok(crate::mcp::ToolOutcome {
                code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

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
            deadline: Some(Instant::now() + Duration::from_millis(300)),
            idle: READ_TIMEOUT,
        });
        let started = Instant::now();
        let result =
            httpd::read_request(&mut reader, httpd::MAX_HEADER_BYTES, httpd::MAX_BODY_BYTES);
        assert_eq!(result, Err(httpd::ReadError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(10));
        writer.join().unwrap();
    }

    /// Without a total deadline a slow but steady sender is read to the end,
    /// and only a silent one times out.
    #[test]
    fn idle_reader_times_out_on_silence_not_on_total_time() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let sender = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            for _ in 0..6 {
                stream.write_all(b"x").unwrap();
                std::thread::sleep(Duration::from_millis(100));
            }
            std::thread::sleep(Duration::from_millis(1500));
        });
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(DeadlineReader {
            stream,
            deadline: Some(Instant::now() + Duration::from_millis(200)),
            idle: Duration::from_millis(500),
        });
        reader.get_mut().idle_only();
        let mut body = Vec::new();
        httpd::copy_body(&mut reader, 6, &mut body).unwrap();
        assert_eq!(body, b"xxxxxx");
        assert_eq!(
            httpd::copy_body(&mut reader, 1, &mut body),
            Err(httpd::ReadError::Timeout)
        );
        sender.join().unwrap();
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
                0 => prop_assert!(origin_matches_host(&make(None)), "origin-absent-passes"),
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
            "/mcp",
            "/mcp/",
            "/admin/mcp",
            "/admin/mcp/",
            "/git",
            "/git/",
            "/api",
            "/api/",
            "/api/files/",
            "/files",
            "/files/",
            "/plugin",
            "/plugin/",
            "/assets/",
            "/programs",
            "/",
        ]);
        let gen = gens::tuple((
            prefixes,
            gens::alphanumeric().max_len(6),
            gens::bool(),
            gens::bool(),
        ));
        property(
            gen,
            |_cx, (prefix, segment, trailing_slash, has_git): (&str, String, bool, bool)| {
                let mut path = format!("{prefix}{segment}");
                if trailing_slash {
                    path.push('/');
                }
                let realm = route_realm(&path, has_git);
                let files = path == "/files" || path.starts_with("/files/");
                if files && !has_git {
                    prop_assert_eq!(realm, RouteRealm::GatedFiles, "files-prefix-gated");
                }
                let plugin = path == "/plugin" || path.starts_with("/plugin/");
                if plugin && !has_git {
                    prop_assert_eq!(realm, RouteRealm::GatedPlugin, "plugin-prefix-gated");
                }
                let reserved = files
                    || plugin
                    || path.starts_with("/mcp/")
                    || path.starts_with("/admin/mcp/")
                    || path == "/git"
                    || path.starts_with("/git/")
                    || path == "/api"
                    || path.starts_with("/api/");
                if has_git {
                    prop_assert_eq!(realm, RouteRealm::GatedGit, "git-route-always-gated");
                }
                if path == "/mcp" && !has_git {
                    prop_assert_eq!(realm, RouteRealm::GatedMcp, "mcp-exact-gated");
                }
                if path == "/admin/mcp" && !has_git {
                    prop_assert_eq!(realm, RouteRealm::GatedAdminMcp, "admin-mcp-exact-gated");
                }
                if reserved && !has_git {
                    prop_assert!(
                        realm != RouteRealm::Static,
                        "reserved-never-classifies-static"
                    );
                }
                let session_files = path.starts_with("/api/files/");
                if session_files && !has_git {
                    prop_assert_eq!(realm, RouteRealm::SessionFiles, "api-files-transfer");
                }
                if (path == "/api" || path.starts_with("/api/")) && !session_files && !has_git {
                    prop_assert_eq!(realm, RouteRealm::Api, "api-prefix-classifies-api");
                }
                if !reserved && path != "/mcp" && path != "/admin/mcp" && !has_git {
                    prop_assert!(realm != RouteRealm::GatedFiles, "files-gate-only-for-files");
                    prop_assert!(
                        realm != RouteRealm::GatedPlugin,
                        "plugin-gate-only-for-plugin"
                    );
                    prop_assert_eq!(realm, RouteRealm::Static, "unknown-path-classifies-static");
                }
                prop_assert!(
                    realm != RouteRealm::Api
                        || has_git
                        || path == "/api"
                        || path.starts_with("/api/"),
                    "api-realm-only-for-api-paths"
                );
            },
        )
        .example(("/mcp/", "x".to_string(), false, false))
        .example(("/git/", "x".to_string(), false, false))
        .example(("/api/", "stats".to_string(), false, false))
        .example(("/programs", "".to_string(), false, false))
        .example(("/api/files/", "finding".to_string(), false, false))
        .example(("/plugin/", "check-in".to_string(), false, false))
        .example(("/plugin", "".to_string(), false, false))
        .example(("/mcp", "".to_string(), false, false))
        .example(("/admin/mcp", "".to_string(), false, false))
        .example(("/admin/mcp/", "x".to_string(), false, false))
        .example(("/git", "anything".to_string(), true, true))
        .check();
    }

    #[test]
    fn concurrent_resets_forced_reorder_settles_file_and_memory() {
        use std::io::Read;
        use std::sync::atomic::AtomicBool;
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;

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
            written: Written::channel().0,
            executor: Arc::new(NoopExecutor),
            token_hash: Arc::new(RwLock::new(auth::hash_token("initial-token"))),
            admin_token_hash: auth::hash_token("initial-admin-token"),
            token_reset_lock: Mutex::new(()),
            token_path: token_path.clone(),
            root: Some(root.display().to_string()),
            web: Arc::new(crate::web::WebState::new(
                root.clone(),
                Arc::new(NoopExecutor),
            )),
            auth: crate::webauth::AuthDb::open(&root).unwrap(),
            stop: Arc::new(AtomicBool::new(false)),
            conns: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            streams: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            transfers: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            web_downloads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            events: Arc::new(Mutex::new(EventBus::default())),
            mcp_sessions: Arc::new(Mutex::new(HashSet::new())),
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

    fn test_dir(name: &str) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/serve-streams")
            .join(format!("{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn stream_test_state(root: &Path) -> Arc<ServerState> {
        crate::store::Store::new(root.to_path_buf()).init().unwrap();
        Arc::new(ServerState {
            written: Written::channel().0,
            executor: Arc::new(NoopExecutor),
            token_hash: Arc::new(RwLock::new(auth::hash_token("stream-token"))),
            admin_token_hash: auth::hash_token("stream-admin-token"),
            token_reset_lock: Mutex::new(()),
            token_path: root.join("serve-token"),
            root: Some(root.display().to_string()),
            web: Arc::new(crate::web::WebState::new(
                root.to_path_buf(),
                Arc::new(NoopExecutor),
            )),
            auth: crate::webauth::AuthDb::open(root).unwrap(),
            stop: Arc::new(AtomicBool::new(false)),
            conns: Arc::new(AtomicUsize::new(0)),
            streams: Arc::new(AtomicUsize::new(0)),
            transfers: Arc::new(AtomicUsize::new(0)),
            web_downloads: Arc::new(AtomicUsize::new(0)),
            events: Arc::new(Mutex::new(EventBus::default())),
            mcp_sessions: Arc::new(Mutex::new(HashSet::new())),
        })
    }

    fn read_response_head(stream: &mut TcpStream) -> String {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(1) => head.push(byte[0]),
                other => panic!("connection closed before a response head: {other:?}"),
            }
        }
        String::from_utf8_lossy(&head).into_owned()
    }

    fn open_stream(addr: SocketAddr, token: &str) -> TcpStream {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "GET /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\n\r\n"
        )
        .unwrap();
        let head = read_response_head(&mut stream);
        assert!(head.starts_with("HTTP/1.1 200"), "stream refused: {head}");
        stream
    }

    fn send_request(addr: SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn post_json(addr: SocketAddr, path: &str, body: &str) -> String {
        send_request(
            addr,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    #[test]
    fn stream_budget_is_separate_from_the_connection_budget() {
        let streams = Arc::new(AtomicUsize::new(0));
        let conns = Arc::new(AtomicUsize::new(0));
        let held_streams: Vec<Slot> = (0..MAX_STREAMS)
            .map(|_| Slot::acquire(streams.clone(), MAX_STREAMS).expect("stream slot"))
            .collect();
        assert!(
            Slot::acquire(streams.clone(), MAX_STREAMS).is_none(),
            "stream budget is bounded"
        );
        // A full stream budget leaves the whole request budget free.
        let held_conns: Vec<Slot> = (0..MAX_CONNECTIONS)
            .map(|_| Slot::acquire(conns.clone(), MAX_CONNECTIONS).expect("connection slot"))
            .collect();
        assert!(
            Slot::acquire(conns.clone(), MAX_CONNECTIONS).is_none(),
            "connection budget is bounded"
        );
        drop(held_streams);
        assert!(
            Slot::acquire(streams, MAX_STREAMS).is_some(),
            "a closed stream returns its slot"
        );
        drop(held_conns);
    }

    #[test]
    fn streams_do_not_starve_short_requests() {
        let root = test_dir("starve");
        let state = stream_test_state(&root);
        let probe = Arc::clone(&state);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || serve_loop(listener, state));

        // More open event streams than the connection budget: each one used
        // to hold a connection slot for as long as it lived.
        let mut streams = Vec::new();
        for _ in 0..(MAX_CONNECTIONS + 1) {
            streams.push(open_stream(addr, "stream-token"));
        }
        assert_eq!(
            probe.conns.load(Ordering::SeqCst),
            0,
            "open streams must not hold request slots"
        );
        assert_eq!(
            probe.streams.load(Ordering::SeqCst),
            MAX_CONNECTIONS + 1,
            "every open stream holds a stream slot"
        );

        let health = send_request(addr, "GET /api/health HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(
            health.starts_with("HTTP/1.1 200"),
            "health starved: {health}"
        );
        let me = send_request(addr, "GET /api/auth/me HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(me.starts_with("HTTP/1.1 200"), "auth check starved: {me}");
        let setup = post_json(
            addr,
            "/api/auth/setup",
            "{\"password\":\"correct-horse-battery\"}",
        );
        assert!(setup.starts_with("HTTP/1.1 200"), "setup starved: {setup}");
        let login = post_json(
            addr,
            "/api/auth/login",
            "{\"password\":\"correct-horse-battery\"}",
        );
        assert!(login.starts_with("HTTP/1.1 200"), "login starved: {login}");
        let initialize = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"capabilities": {"zb_api": crate::mcp::zb_api_capabilities()}},
        })
        .to_string();
        let mcp = send_request(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer stream-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{initialize}",
                initialize.len()
            ),
        );
        assert!(mcp.starts_with("HTTP/1.1 200"), "mcp post starved: {mcp}");

        // A stream that closed must hand its slot back at once, not when the
        // next keepalive write fails (15 s, plus TCP retries).
        drop(streams);
        let deadline = Instant::now() + Duration::from_secs(5);
        while probe.streams.load(Ordering::SeqCst) > 0 {
            assert!(Instant::now() < deadline, "closed streams kept their slots");
            std::thread::sleep(Duration::from_millis(50));
        }
        probe.stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
