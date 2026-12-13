use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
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
    run(store, bind_addr, port_value as u16, token)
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
    token_hash: [u8; 32],
    root: Option<String>,
    stop: Arc<AtomicBool>,
    conns: Arc<AtomicUsize>,
    events: Arc<Mutex<EventBus>>,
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

fn run(store: &crate::store::Store, bind: IpAddr, port: u16, token: String) -> Res<i32> {
    install_signal_handlers();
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
    if !bind.is_loopback() {
        eprintln!(
            "zb serve: note: plain HTTP on a non-loopback address; the bearer token is not encrypted, so use a trusted network (tailnet) or a TLS terminator in front"
        );
    }
    let state = Arc::new(ServerState {
        token_hash: auth::hash_token(&token),
        root: Some(store.root.display().to_string()),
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
    if !auth::token_matches(&state.token_hash, request.bearer_token()) {
        let _ = httpd::write_response(&mut writer, &httpd::Response::empty(401));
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
        _ => {
            let _ = httpd::write_response(&mut writer, &httpd::Response::empty(404));
        }
    }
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

fn event_files(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(platforms) = std::fs::read_dir(root.join("programs")) else {
        return out;
    };
    for platform in platforms.flatten() {
        if !platform.path().is_dir() {
            continue;
        }
        let Ok(handles) = std::fs::read_dir(platform.path()) else {
            continue;
        };
        for handle in handles.flatten() {
            let path = handle.path().join("events.jsonl");
            if path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn program_ref(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if parts.len() >= 4 && parts[0] == "programs" {
        format!("{}/{}", parts[1], parts[2])
    } else {
        rel.display().to_string()
    }
}

fn watch_events(root: &Path, bus: Arc<Mutex<EventBus>>, stop: Arc<AtomicBool>) {
    let mut offsets: HashMap<PathBuf, u64> = HashMap::new();
    for path in event_files(root) {
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        offsets.insert(path, len);
    }
    while !stop.load(Ordering::SeqCst) {
        for path in event_files(root) {
            let offset = offsets.entry(path.clone()).or_insert(0);
            let len = match std::fs::metadata(&path) {
                Ok(meta) => meta.len(),
                Err(_) => continue,
            };
            if len < *offset {
                *offset = 0;
            }
            if len == *offset {
                continue;
            }
            let mut data: Vec<u8> = Vec::new();
            if let Ok(mut file) = std::fs::File::open(&path) {
                if file.seek(SeekFrom::Start(*offset)).is_err() {
                    continue;
                }
                let mut limited = file.take(len - *offset);
                if limited.read_to_end(&mut data).is_err() {
                    continue;
                }
            }
            let consumed = match data.iter().rposition(|&byte| byte == b'\n') {
                Some(index) => index + 1,
                None => 0,
            };
            *offset += consumed as u64;
            if consumed == 0 {
                continue;
            }
            let program = program_ref(root, &path);
            for line in String::from_utf8_lossy(&data[..consumed]).lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let Ok(event) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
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

    #[test]
    fn program_ref_reads_the_store_layout() {
        let root = Path::new("/store");
        assert_eq!(
            program_ref(
                root,
                Path::new("/store/programs/hackerone/acme/events.jsonl")
            ),
            "hackerone/acme"
        );
        assert_eq!(
            program_ref(root, Path::new("/other/events.jsonl")),
            "/other/events.jsonl"
        );
    }
}
