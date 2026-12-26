use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::util::*;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const STREAM_READ_TIMEOUT: Duration = Duration::from_millis(1000);
const MAX_RESPONSE_HEAD: usize = 64 * 1024;
const MAX_RESPONSE_HEADERS: usize = 100;
/// How long a file transfer may stall.
const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const RECONNECT_BASE: Duration = Duration::from_millis(500);
const RECONNECT_MAX: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl HttpUrl {
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// The per-server credential key: scheme, host and port, no path.
    pub fn key(&self) -> String {
        format!("{}://{}", self.scheme, self.authority())
    }

    fn is_https(&self) -> bool {
        self.scheme == "https"
    }
}

/// An http or https server origin accepted by zb auth and server.origin:
/// scheme, host, optional explicit port, optional path prefix. The credential
/// key always carries scheme://host:port (default ports 80/443); the
/// normalized URL keeps the input's port presence and drops a trailing slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerOrigin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub explicit_port: bool,
    pub path: String,
}

impl ServerOrigin {
    fn host_authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }

    pub fn authority(&self) -> String {
        let host = self.host_authority();
        if self.explicit_port {
            format!("{}:{}", host, self.port)
        } else {
            host
        }
    }

    /// The per-server credential key: scheme, host and port, no path.
    pub fn key(&self) -> String {
        format!("{}://{}:{}", self.scheme, self.host_authority(), self.port)
    }

    pub fn normalized(&self) -> String {
        format!("{}://{}{}", self.scheme, self.authority(), self.path)
    }
}

pub fn parse_origin(input: &str) -> Res<ServerOrigin> {
    let text = input.trim();
    if text.is_empty() {
        return zb_err("origin is empty");
    }
    let lower = text.to_ascii_lowercase();
    let (scheme, default_port, rest) = if lower.starts_with("http://") {
        ("http", 80u16, &text["http://".len()..])
    } else if lower.starts_with("https://") {
        ("https", 443u16, &text["https://".len()..])
    } else {
        return zb_err("origin must start with http:// or https://");
    };
    if rest.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return zb_err("origin is malformed: contains whitespace or control characters");
    }
    let (authority, raw_path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return zb_err("origin has no host");
    }
    if authority.contains('@') {
        return zb_err(
            "origin must not contain credentials; zb auth login stores the token separately",
        );
    }
    let (host, port, explicit_port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some(end) = after_bracket.find(']') else {
            return zb_err("origin has an unclosed IPv6 host bracket");
        };
        let host = &after_bracket[..end];
        let tail = &after_bracket[end + 1..];
        let port = if tail.is_empty() {
            (default_port, false)
        } else {
            let Some(port_text) = tail.strip_prefix(':') else {
                return zb_err("origin has trailing text after the IPv6 host");
            };
            (parse_port(port_text)?, true)
        };
        if host.is_empty() {
            return zb_err("origin has no host");
        }
        (host.to_string(), port.0, port.1)
    } else if let Some((host, port_text)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return zb_err("origin IPv6 hosts must be bracketed");
        }
        if host.is_empty() {
            return zb_err("origin has no host");
        }
        (host.to_string(), parse_port(port_text)?, true)
    } else {
        (authority.to_string(), default_port, false)
    };
    if host.contains(|c: char| {
        c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@')
    }) {
        return zb_err("origin host is malformed");
    }
    if raw_path.contains(['?', '#']) {
        return zb_err("origin must not contain a query or fragment");
    }
    if raw_path
        .chars()
        .any(|c| c.is_control() || c.is_whitespace())
    {
        return zb_err("origin path is malformed");
    }
    if raw_path.split('/').any(|seg| seg == "..") {
        return zb_err("origin path must not contain '..'");
    }
    let path = raw_path.trim_end_matches('/').to_string();
    Ok(ServerOrigin {
        scheme: scheme.to_string(),
        host: host.to_ascii_lowercase(),
        port,
        explicit_port,
        path,
    })
}

pub fn parse_origin_key(input: &str) -> Res<String> {
    Ok(parse_origin(input)?.key())
}

fn parse_port(text: &str) -> Res<u16> {
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return zb_err(format!("url has an invalid port: {}", mask_value_str(text)));
    }
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => zb_err(format!("url has an invalid port: {}", mask_value_str(text))),
    }
}

pub fn parse_url(input: &str) -> Res<HttpUrl> {
    let text = input.trim();
    if text.is_empty() {
        return zb_err("url is empty");
    }
    let lower = text.to_ascii_lowercase();
    let (scheme, default_port, rest) = if lower.starts_with("https://") {
        ("https", 443u16, &text["https://".len()..])
    } else if lower.starts_with("http://") {
        ("http", 80u16, &text["http://".len()..])
    } else {
        return zb_err("url must start with http:// or https://");
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return zb_err("url has no host");
    }
    if authority.contains('@') {
        return zb_err(
            "url must not contain credentials; zb auth login stores the token separately",
        );
    }
    if authority.contains(|c: char| c.is_control() || c.is_whitespace()) {
        return zb_err("url authority is malformed");
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some(end) = after_bracket.find(']') else {
            return zb_err("url has an unclosed IPv6 host bracket");
        };
        let host = &after_bracket[..end];
        let tail = &after_bracket[end + 1..];
        let port = if tail.is_empty() {
            default_port
        } else {
            let Some(port_text) = tail.strip_prefix(':') else {
                return zb_err("url has trailing text after the IPv6 host");
            };
            parse_port(port_text)?
        };
        if host.is_empty() {
            return zb_err("url has no host");
        }
        (host.to_string(), port)
    } else if let Some((host, port_text)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return zb_err("url IPv6 hosts must be bracketed");
        }
        if host.is_empty() {
            return zb_err("url has no host");
        }
        (host.to_string(), parse_port(port_text)?)
    } else {
        (authority.to_string(), default_port)
    };
    if host.contains(|c: char| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return zb_err("url host is malformed");
    }
    let path = if path.is_empty() || path == "/" {
        "/mcp".to_string()
    } else {
        path.to_string()
    };
    if path.contains(|c: char| c.is_control() || c == ' ') {
        return zb_err("url path is malformed");
    }
    Ok(HttpUrl {
        scheme: scheme.to_string(),
        host: host.to_ascii_lowercase(),
        port,
        path,
    })
}

/// Reads one line without letting a hostile server grow it past the limit.
fn read_line_limited(reader: &mut impl BufRead, limit: usize) -> Res<String> {
    let mut line: Vec<u8> = Vec::new();
    loop {
        let available = reader.fill_buf().map_err(|e| os_error_text(&e))?;
        if available.is_empty() {
            break;
        }
        let (take, done) = match available.iter().position(|&b| b == b'\n') {
            Some(index) => (index + 1, true),
            None => (available.len(), false),
        };
        if line.len() + take > limit {
            return zb_err("HTTP response header line is too long");
        }
        line.extend_from_slice(&available[..take]);
        reader.consume(take);
        if done {
            break;
        }
    }
    String::from_utf8(line).map_err(|_| "HTTP response header is not valid text".to_string())
}

struct HttpReply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
struct Deadline {
    started: Instant,
    total: Duration,
}

impl Deadline {
    fn new(total: Duration) -> Self {
        Deadline {
            started: Instant::now(),
            total,
        }
    }

    fn remaining(&self) -> Res<Duration> {
        self.total
            .checked_sub(self.started.elapsed())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| timeout_error(self.total))
    }
}

fn timeout_error(total: Duration) -> String {
    format!("request timed out after {}s", total.as_secs_f64())
}

fn connect_phase_timeout(
    authority: &str,
    deadline: Deadline,
    capped: bool,
    budget: Duration,
    handshake: bool,
) -> String {
    if !capped || deadline.remaining().is_err() {
        timeout_error(deadline.total)
    } else if handshake {
        format!(
            "TLS handshake with {} timed out after {}s",
            authority,
            budget.as_secs_f64()
        )
    } else {
        format!(
            "connect to {} timed out after {}s",
            authority,
            budget.as_secs_f64()
        )
    }
}

#[derive(Debug)]
struct SocketIo {
    tcp: TcpStream,
    deadline: Option<Deadline>,
    streaming_read: Option<Duration>,
    streaming_write: Option<Duration>,
    active: Option<Deadline>,
}

impl SocketIo {
    fn new(tcp: TcpStream, deadline: Deadline) -> Self {
        SocketIo {
            tcp,
            deadline: Some(deadline),
            streaming_read: None,
            streaming_write: None,
            active: None,
        }
    }

    fn set_streaming_timeouts(&mut self, timeout: Duration) {
        self.deadline = None;
        self.streaming_read = Some(timeout);
        self.streaming_write = Some(timeout);
        self.active = None;
    }

    fn set_streaming_read_timeout(&mut self, timeout: Duration) {
        self.deadline = None;
        self.streaming_read = Some(timeout);
        self.active = None;
    }

    fn begin_read(&mut self) {
        self.active = self.deadline.or_else(|| self.streaming_read.map(Deadline::new));
    }

    fn begin_write(&mut self) {
        self.active = self.deadline.or_else(|| self.streaming_write.map(Deadline::new));
    }

    fn effective_deadline(&self) -> Option<Deadline> {
        self.active.or(self.deadline)
    }

    fn arm_timeout(&self, write: bool) -> io::Result<()> {
        let Some(deadline) = self.effective_deadline() else {
            return Ok(());
        };
        let remaining = deadline
            .remaining()
            .map_err(|message| io::Error::new(io::ErrorKind::TimedOut, message))?;
        if write {
            self.tcp.set_write_timeout(Some(remaining))
        } else {
            self.tcp.set_read_timeout(Some(remaining))
        }
    }

    fn map_timeout(&self, e: io::Error) -> io::Error {
        if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock {
            if let Some(deadline) = self.effective_deadline() {
                return io::Error::new(io::ErrorKind::TimedOut, timeout_error(deadline.total));
            }
        }
        e
    }

    fn check_deadline(&self) -> io::Result<()> {
        let Some(deadline) = self.effective_deadline() else {
            return Ok(());
        };
        deadline
            .remaining()
            .map(|_| ())
            .map_err(|message| io::Error::new(io::ErrorKind::TimedOut, message))
    }

    fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.arm_timeout(false)?;
        let read = match self.tcp.read(buf) {
            Ok(read) => read,
            Err(e) => return Err(self.map_timeout(e)),
        };
        self.check_deadline()?;
        Ok(read)
    }

    fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.arm_timeout(true)?;
        let written = match self.tcp.write(buf) {
            Ok(written) => written,
            Err(e) => return Err(self.map_timeout(e)),
        };
        self.check_deadline()?;
        Ok(written)
    }

    fn flush_raw(&mut self) -> io::Result<()> {
        self.arm_timeout(true)?;
        match self.tcp.flush() {
            Ok(()) => self.check_deadline(),
            Err(e) => Err(self.map_timeout(e)),
        }
    }
}

impl Read for SocketIo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_raw(buf)
    }
}

impl Write for SocketIo {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_raw(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_raw()
    }
}

#[derive(Debug)]
enum Transport {
    Plain(SocketIo),
    Tls(Box<StreamOwned<ClientConnection, SocketIo>>),
}

#[derive(Debug)]
struct DeadlineStream {
    transport: Transport,
}

impl DeadlineStream {
    fn new(stream: TcpStream, deadline: Deadline) -> Self {
        DeadlineStream {
            transport: Transport::Plain(SocketIo::new(stream, deadline)),
        }
    }

    fn new_tls(stream: StreamOwned<ClientConnection, SocketIo>) -> Self {
        DeadlineStream {
            transport: Transport::Tls(Box::new(stream)),
        }
    }

    fn socket_mut(&mut self) -> &mut SocketIo {
        match &mut self.transport {
            Transport::Plain(socket) => socket,
            Transport::Tls(stream) => &mut stream.sock,
        }
    }

    fn set_streaming_timeouts(&mut self, timeout: Duration) -> Res<()> {
        self.socket_mut().set_streaming_timeouts(timeout);
        Ok(())
    }

    fn set_streaming_read_timeout(&mut self, timeout: Duration) -> Res<()> {
        self.socket_mut().set_streaming_read_timeout(timeout);
        Ok(())
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.transport {
            Transport::Plain(socket) => {
                socket.begin_read();
                socket.read_raw(buf)
            }
            Transport::Tls(stream) => {
                stream.sock.begin_read();
                let read = stream.read(buf);
                match read {
                    Ok(read) => {
                        stream.sock.check_deadline()?;
                        Ok(read)
                    }
                    Err(e) => Err(e),
                }
            }
        }
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.transport {
            Transport::Plain(socket) => {
                socket.begin_write();
                socket.write_raw(buf)
            }
            Transport::Tls(stream) => {
                stream.sock.begin_write();
                let written = stream.write(buf);
                match written {
                    Ok(written) => {
                        stream.sock.check_deadline()?;
                        Ok(written)
                    }
                    Err(e) => Err(e),
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.transport {
            Transport::Plain(socket) => {
                socket.begin_write();
                socket.flush_raw()
            }
            Transport::Tls(stream) => {
                stream.sock.begin_write();
                let flushed = stream.flush();
                match flushed {
                    Ok(()) => stream.sock.check_deadline(),
                    Err(e) => Err(e),
                }
            }
        }
    }
}

fn resolve_addrs(
    host: &str,
    port: u16,
    authority: &str,
    deadline: Deadline,
) -> Res<Vec<SocketAddr>> {
    deadline.remaining()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let target = host.to_string();
    let _resolve = std::thread::Builder::new()
        .name("zb-resolve".to_string())
        .spawn(move || {
            let result = (target.as_str(), port)
                .to_socket_addrs()
                .map(|addrs| addrs.collect::<Vec<SocketAddr>>());
            let _ = sender.send(result);
        })
        .map_err(|e| format!("cannot resolve {}: {}", authority, os_error_text(&e)))?;
    let remaining = deadline.remaining()?;
    match receiver.recv_timeout(remaining) {
        Ok(Ok(addrs)) if !addrs.is_empty() => Ok(addrs),
        Ok(Ok(_)) => zb_err(format!("cannot resolve {}", authority)),
        Ok(Err(e)) => zb_err(format!("cannot resolve {}: {}", authority, os_error_text(&e))),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => zb_err(timeout_error(deadline.total)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            zb_err(format!("cannot resolve {}", authority))
        }
    }
}

impl HttpReply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Clone)]
pub struct HttpClient {
    url: HttpUrl,
    token: String,
    session: Arc<Mutex<Option<String>>>,
    tls: Arc<OnceLock<Res<Arc<ClientConfig>>>>,
}

#[allow(deprecated)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn build_tls_config() -> Res<Arc<ClientConfig>> {
    let loaded = rustls_native_certs::load_native_certs();
    let mut roots = RootCertStore::empty();
    let mut added = 0usize;
    for cert in loaded.certs {
        if roots.add(cert).is_ok() {
            added += 1;
        }
    }
    if added == 0 {
        let detail = match loaded.errors.first() {
            Some(error) => format!(": {error}"),
            None => String::new(),
        };
        return zb_err(format!(
            "cannot load the system trust store for https (no trusted certificates found){detail}"
        ));
    }
    let provider = Arc::new(ring_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("cannot configure TLS: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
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

impl HttpClient {
    pub fn new(url: HttpUrl, token: String) -> Self {
        HttpClient {
            url,
            token,
            session: Arc::new(Mutex::new(None)),
            tls: Arc::new(OnceLock::new()),
        }
    }

    fn tls_config(&self) -> Res<Arc<ClientConfig>> {
        self.tls.get_or_init(build_tls_config).clone()
    }

    fn capture_session(&self, reply: &HttpReply) {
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

    fn connect(&self, deadline: Deadline) -> Res<DeadlineStream> {
        let authority = self.url.authority();
        let tls_config = if self.url.is_https() {
            Some(self.tls_config()?)
        } else {
            None
        };
        let addrs = resolve_addrs(&self.url.host, self.url.port, &authority, deadline)?;
        let connect_budget = deadline.remaining()?.min(CONNECT_TIMEOUT);
        let capped = connect_budget >= CONNECT_TIMEOUT;
        let phase = Deadline::new(connect_budget);
        let mut last_error: Option<String> = None;
        for addr in addrs {
            let remaining = match phase.remaining() {
                Ok(remaining) => remaining,
                Err(_) => {
                    return zb_err(connect_phase_timeout(
                        &authority,
                        deadline,
                        capped,
                        connect_budget,
                        false,
                    ));
                }
            };
            let tcp = match TcpStream::connect_timeout(&addr, remaining) {
                Ok(stream) => stream,
                Err(e) => {
                    if phase.remaining().is_err() {
                        return zb_err(connect_phase_timeout(
                            &authority,
                            deadline,
                            capped,
                            connect_budget,
                            false,
                        ));
                    }
                    last_error = Some(format!(
                        "cannot connect to {}: {}",
                        authority,
                        os_error_text(&e)
                    ));
                    continue;
                }
            };
            if let Some(config) = &tls_config {
                match self.wrap_tls(tcp, config.clone(), deadline, phase) {
                    Ok(stream) => return Ok(stream),
                    Err(error) => {
                        if phase.remaining().is_err() {
                            return zb_err(connect_phase_timeout(
                                &authority,
                                deadline,
                                capped,
                                connect_budget,
                                true,
                            ));
                        }
                        last_error = Some(error);
                        continue;
                    }
                }
            }
            return Ok(DeadlineStream::new(tcp, deadline));
        }
        if phase.remaining().is_err() {
            return zb_err(connect_phase_timeout(
                &authority,
                deadline,
                capped,
                connect_budget,
                false,
            ));
        }
        if deadline.remaining().is_err() {
            return zb_err(timeout_error(deadline.total));
        }
        match last_error {
            Some(error) => zb_err(error),
            None => zb_err(format!("cannot connect to {}: no address", authority)),
        }
    }

    fn wrap_tls(
        &self,
        tcp: TcpStream,
        config: Arc<ClientConfig>,
        deadline: Deadline,
        phase: Deadline,
    ) -> Res<DeadlineStream> {
        let authority = self.url.authority();
        let server_name = ServerName::try_from(self.url.host.clone())
            .map_err(|_| format!("invalid TLS server name: {}", self.url.host))?;
        let mut connection = ClientConnection::new(config, server_name)
            .map_err(|e| format!("cannot start TLS for {}: {}", authority, e))?;
        let mut socket = SocketIo::new(tcp, phase);
        while connection.is_handshaking() {
            match connection.complete_io(&mut socket) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    return zb_err(format!("TLS handshake with {} failed: {}", authority, e));
                }
            }
        }
        socket.deadline = Some(deadline);
        socket.active = None;
        Ok(DeadlineStream::new_tls(StreamOwned::new(
            connection, socket,
        )))
    }

    fn write_request(
        &self,
        stream: &mut impl Write,
        method: &str,
        accept: &str,
        body: Option<&[u8]>,
        last_event_id: Option<&str>,
    ) -> Res<()> {
        let token = header_safe_token(&self.token)?;
        write!(
            stream,
            "{} {} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nAccept: {}\r\nConnection: close\r\n{}",
            method,
            self.url.path,
            self.url.authority(),
            token,
            accept,
            last_event_id_header(last_event_id)
        )
        .map_err(|e| os_error_text(&e))?;
        if let Ok(guard) = self.session.lock() {
            if let Some(sid) = guard.as_deref() {
                write!(stream, "Mcp-Session-Id: {}\r\n", sid).map_err(|e| os_error_text(&e))?;
            }
        }
        if let Some(body) = body {
            write!(
                stream,
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            )
            .map_err(|e| os_error_text(&e))?;
        }
        write!(stream, "\r\n").map_err(|e| os_error_text(&e))?;
        if let Some(body) = body {
            stream.write_all(body).map_err(|e| os_error_text(&e))?;
        }
        stream.flush().map_err(|e| os_error_text(&e))
    }

    fn read_head(reader: &mut impl BufRead) -> Res<(u16, Vec<(String, String)>)> {
        let mut total = 0usize;
        let status_line = read_line_limited(reader, MAX_RESPONSE_HEAD)?;
        total += status_line.len();
        let mut parts = status_line.split_whitespace();
        let version = parts.next().unwrap_or("");
        if !version.starts_with("HTTP/") {
            return zb_err("malformed HTTP response status line");
        }
        let status: u16 = parts
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| "malformed HTTP response status".to_string())?;
        let mut headers: Vec<(String, String)> = vec![];
        loop {
            let line = read_line_limited(reader, MAX_RESPONSE_HEAD)?;
            total += line.len();
            if total > MAX_RESPONSE_HEAD {
                return zb_err("HTTP response headers are too large");
            }
            if line == "\r\n" || line == "\n" || line.is_empty() {
                break;
            }
            let Some(colon) = line.find(':') else {
                return zb_err("malformed HTTP response header");
            };
            headers.push((
                line[..colon].trim().to_string(),
                line[colon + 1..].trim().to_string(),
            ));
            if headers.len() > MAX_RESPONSE_HEADERS {
                return zb_err("HTTP response has too many headers");
            }
        }
        Ok((status, headers))
    }

    fn request_with_deadline(
        &self,
        method: &str,
        accept: &str,
        body: Option<&[u8]>,
        deadline: Deadline,
    ) -> Res<HttpReply> {
        let mut stream = self.connect(deadline)?;
        self.write_request(&mut stream, method, accept, body, None)?;
        let mut reader = BufReader::new(stream);
        let (status, headers) = Self::read_head(&mut reader)?;
        let length = headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
            .map(|(_, value)| value.parse::<usize>())
            .transpose()
            .map_err(|_| "malformed HTTP response content-length".to_string())?;
        if headers.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("transfer-encoding") && !value.eq_ignore_ascii_case("identity")
        }) {
            return zb_err("unexpected chunked HTTP response");
        }
        let body = match length {
            Some(length) => {
                let mut body = vec![0u8; length];
                reader
                    .read_exact(&mut body)
                    .map_err(|e| os_error_text(&e))?;
                body
            }
            None => {
                let mut body = vec![];
                reader
                    .read_to_end(&mut body)
                    .map_err(|e| os_error_text(&e))?;
                body
            }
        };
        Ok(HttpReply {
            status,
            headers,
            body,
        })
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
        let reply = self.request_with_deadline(
            "POST",
            "application/json, text/event-stream",
            Some(payload),
            deadline,
        )?;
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
                self.url.key()
            )),
            other => zb_err(format!(
                "server {} returned HTTP {}",
                self.url.key(),
                other
            )),
        }
    }

    fn open_event_stream(
        &self,
        last_event_id: Option<&str>,
    ) -> Res<BufReader<DeadlineStream>> {
        let deadline = Deadline::new(CALL_TIMEOUT);
        let mut stream = self.connect(deadline)?;
        self.write_request(&mut stream, "GET", "text/event-stream", None, last_event_id)?;
        let mut reader = BufReader::new(stream);
        let (status, headers) = Self::read_head(&mut reader)?;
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
}

/// One request whose body, either way, is streamed: no deadline on the whole
/// of it, only on the time it may stall.
pub struct Transfer {
    reader: BufReader<DeadlineStream>,
}

impl HttpClient {
    /// Send a request head. `headers` must be free of control characters.
    pub fn start_transfer(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, String)],
    ) -> Res<Transfer> {
        let token = header_safe_token(&self.token)?;
        let mut stream = self.connect(Deadline::new(CONNECT_TIMEOUT))?;
        stream.set_streaming_timeouts(TRANSFER_IDLE_TIMEOUT)?;
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n",
            method,
            target,
            self.url.authority(),
            token
        );
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream
            .write_all(head.as_bytes())
            .map_err(|e| os_error_text(&e))?;
        Ok(Transfer {
            reader: BufReader::new(stream),
        })
    }
}

impl Transfer {
    /// The next response head, which the server may take up to `wait` to
    /// start: it can be hashing files.
    pub fn head(&mut self, wait: Duration) -> Res<(u16, Vec<(String, String)>)> {
        self.reader.get_mut().set_streaming_timeouts(wait)?;
        let head = HttpClient::read_head(&mut self.reader).and_then(|head| {
            self.reader
                .get_mut()
                .set_streaming_timeouts(TRANSFER_IDLE_TIMEOUT)?;
            Ok(head)
        });
        head.map_err(|e| format!("no answer from the server: {e}"))
    }

    /// Send body bytes.
    pub fn send(&mut self, body: &mut impl Read) -> io::Result<u64> {
        io::copy(body, self.reader.get_mut())
    }

    /// The response body.
    pub fn body(&mut self) -> &mut impl Read {
        &mut self.reader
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

fn saved_client_with(url: HttpUrl, credentials: &Value) -> Res<HttpClient> {
    let key = url.key();
    let token = token_for_key(credentials, &key).ok_or_else(|| {
        format!(
            "no saved credential for {}; run: zb auth login --url {}",
            key, key
        )
    })?;
    Ok(HttpClient::new(url, token))
}

/// A client for `url` with the credential `zb auth login` saved for it.
pub fn saved_client(url: HttpUrl) -> Res<HttpClient> {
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

fn last_event_id_header(last_event_id: Option<&str>) -> String {
    match last_event_id.and_then(valid_event_id) {
        Some(id) => format!("Last-Event-ID: {}\r\n", id),
        None => String::new(),
    }
}

fn forward_events(client: &HttpClient, stop: &AtomicBool, out: &Mutex<std::io::Stdout>) {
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

pub fn cmd_mcp_proxy(url: Option<&str>) -> Res<i32> {
    let url_text = url.ok_or("mcp proxy requires --url <http://host:port or https://host:port>")?;
    let client = saved_client(parse_url(url_text)?)?;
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
    use rcgen::{
        BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
        KeyUsagePurpose,
    };
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use rustls::server::ServerConnection;
    use rustls::ServerConfig;
    use std::ffi::OsString;
    use std::net::{TcpListener, TcpStream, ToSocketAddrs};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::MutexGuard;
    use std::thread::JoinHandle;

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
    fn parse_url_defaults_to_mcp_on_the_given_host() {
        let url = parse_url("http://127.0.0.1:8765").unwrap();
        assert_eq!(url.host, "127.0.0.1");
        assert_eq!(url.port, 8765);
        assert_eq!(url.path, "/mcp");
        assert_eq!(url.key(), "http://127.0.0.1:8765");
        assert_eq!(
            parse_url("http://Example.COM/").unwrap().host,
            "example.com"
        );
        assert_eq!(parse_url("http://example.com").unwrap().port, 80);
        assert_eq!(
            parse_url("http://example.com:81/custom").unwrap().path,
            "/custom"
        );
    }

    #[test]
    fn parse_url_brackets_ipv6() {
        let url = parse_url("http://[::1]:9000").unwrap();
        assert_eq!(url.host, "::1");
        assert_eq!(url.port, 9000);
        assert_eq!(url.authority(), "[::1]:9000");
        assert_eq!(url.key(), "http://[::1]:9000");
    }

    #[test]
    fn parse_url_accepts_https_and_binds_the_key_to_the_scheme() {
        let url = parse_url("HTTPS://Example.COM").unwrap();
        assert_eq!(url.scheme, "https");
        assert_eq!(url.host, "example.com");
        assert_eq!(url.port, 443);
        assert_eq!(url.path, "/mcp");
        assert_eq!(url.authority(), "example.com:443");
        assert_eq!(url.key(), "https://example.com:443");
        assert_ne!(
            parse_url("https://example.com:8765").unwrap().key(),
            parse_url("http://example.com:8765").unwrap().key()
        );
        assert_eq!(
            parse_url("https://example.com:8443/custom").unwrap().port,
            8443
        );
        assert_eq!(
            parse_url("https://example.com:8443/custom").unwrap().path,
            "/custom"
        );
        let six = parse_url("https://[::1]:9443").unwrap();
        assert_eq!(six.host, "::1");
        assert_eq!(six.authority(), "[::1]:9443");
        assert_eq!(six.key(), "https://[::1]:9443");
    }

    #[test]
    fn saved_client_uses_only_the_login_for_the_same_scheme_origin() {
        let http_only = json!({"version": 1, "servers": {
            "http://127.0.0.1:8765": {"token": "http-secret-token"}
        }});
        let https_url = parse_url("https://127.0.0.1:8765").unwrap();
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
            saved_client_with(parse_url("https://127.0.0.1:8765").unwrap(), &https_only).unwrap();
        assert_eq!(client.token, "https-secret-token");
        assert_eq!(client.url.key(), "https://127.0.0.1:8765");
        let err = saved_client_with(parse_url("http://127.0.0.1:8765").unwrap(), &https_only)
            .err()
            .expect("an https login must not be used for http");
        assert!(
            err.contains("no saved credential for http://127.0.0.1:8765"),
            "{err}"
        );
    }

    #[test]
    fn parse_origin_normalizes_http_and_https_with_optional_prefix() {
        let plain = parse_origin("HTTPS://ZB.Example.com/prefix/").unwrap();
        assert_eq!(plain.scheme, "https");
        assert_eq!(plain.host, "zb.example.com");
        assert_eq!(plain.port, 443);
        assert!(!plain.explicit_port);
        assert_eq!(plain.key(), "https://zb.example.com:443");
        assert_eq!(plain.normalized(), "https://zb.example.com/prefix");

        let http = parse_origin("http://127.0.0.1:8765/").unwrap();
        assert_eq!(http.key(), "http://127.0.0.1:8765");
        assert_eq!(http.normalized(), "http://127.0.0.1:8765");

        let default_http = parse_origin("http://host").unwrap();
        assert_eq!(default_http.port, 80);
        assert_eq!(default_http.key(), "http://host:80");
        assert_eq!(default_http.normalized(), "http://host");

        let explicit = parse_origin("https://host:8443/a/b//").unwrap();
        assert_eq!(explicit.port, 8443);
        assert!(explicit.explicit_port);
        assert_eq!(explicit.normalized(), "https://host:8443/a/b");
        assert_eq!(
            parse_origin_key("https://host:8443/a").unwrap(),
            "https://host:8443"
        );
    }

    #[test]
    fn parse_origin_rejects_non_http_credentials_and_malformed_forms() {
        for bad in [
            "",
            "ssh://host/path",
            "ftp://host",
            "host:path",
            "/tmp/local-store",
            "file:///tmp/store",
            "http://",
            "http://user:super-secret@host:1",
            "http://host:1/path?x=1",
            "http://host:1/path#frag",
            "http://host:1/a b",
            "http://host:0",
            "http://host:notaport",
            "https://host:1/../other",
        ] {
            let err = parse_origin(bad).unwrap_err();
            assert!(parse_origin(bad).is_err(), "{:?} must be rejected", bad);
            assert!(!err.contains("super-secret"), "{:?}: {}", bad, err);
        }
    }

    #[test]
    fn parse_url_rejects_unsafe_forms() {
        for bad in [
            "",
            "ftp://127.0.0.1",
            "http://",
            "http://user:pass@127.0.0.1:8765",
            "http://127.0.0.1:0",
            "http://127.0.0.1:notaport",
            "http://127.0.0.1:70000",
            "http://::1:8765",
            "http://host:80/a b",
            "https://user:pass@127.0.0.1:8765",
            "https://127.0.0.1:0",
            "https://127.0.0.1:notaport",
            "https://127.0.0.1:70000",
            "https://::1:8765",
            "https://host:443/a b",
        ] {
            assert!(parse_url(bad).is_err(), "{:?} must be rejected", bad);
        }
    }

    #[test]
    fn last_event_id_resumes_but_never_injects_headers() {
        assert_eq!(last_event_id_header(Some("7")), "Last-Event-ID: 7\r\n");
        assert_eq!(last_event_id_header(None), "");
        assert_eq!(
            last_event_id_header(Some("7\r\nX-Injected: 1")),
            "",
            "control characters must not reach a header"
        );
        assert_eq!(last_event_id_header(Some("")), "");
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
    fn response_header_lines_are_bounded() {
        let mut ok = std::io::Cursor::new(b"HTTP/1.1 200 OK\r\n".to_vec());
        assert_eq!(
            read_line_limited(&mut ok, 64).unwrap(),
            "HTTP/1.1 200 OK\r\n"
        );
        let mut long = std::io::Cursor::new(vec![b'x'; 65]);
        assert!(read_line_limited(&mut long, 64).is_err());
        let mut endless = std::io::Cursor::new(vec![b'x'; 1024]);
        assert!(read_line_limited(&mut endless, 64).is_err());
    }

    #[test]
    fn parse_url_never_keeps_credentials() {
        for bad in [
            "http://secret-token@127.0.0.1:8765",
            "https://secret-token@127.0.0.1:8765",
        ] {
            let err = parse_url(bad).unwrap_err();
            assert!(!err.contains("secret-token"), "{}", err);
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

    fn local_client(port: u16) -> HttpClient {
        HttpClient::new(
            parse_url(&format!("http://127.0.0.1:{port}")).unwrap(),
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

    #[test]
    fn proxied_request_times_out_on_slow_drip_response() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n",
            );
            let _ = stream.flush();
            for _ in 0..20 {
                if stream.write_all(b"x").is_err() {
                    break;
                }
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        let client = local_client(port);
        let deadline = Deadline::new(Duration::from_millis(250));
        let started = Instant::now();
        let err = client
            .post_jsonrpc_with_deadline(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                deadline,
            )
            .expect_err("slow-drip server must time out");
        let elapsed = started.elapsed();
        assert!(err.contains("timed out"), "{}", err);
        assert!(elapsed < Duration::from_millis(800), "took {:?}", elapsed);
        handle.join().unwrap();
    }

    type TlsServerStream = StreamOwned<ServerConnection, TcpStream>;

    struct TestTls {
        ca_pem: String,
        issuer: Issuer<'static, KeyPair>,
    }

    impl TestTls {
        fn new() -> Self {
            let mut params = CertificateParams::new(Vec::new()).unwrap();
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params.key_usages.push(KeyUsagePurpose::KeyCertSign);
            params.key_usages.push(KeyUsagePurpose::DigitalSignature);
            let key = KeyPair::generate().unwrap();
            let cert = params.self_signed(&key).unwrap();
            let ca_pem = cert.pem();
            TestTls {
                ca_pem,
                issuer: Issuer::new(params, key),
            }
        }

        fn server_config(&self, names: &[&str]) -> Arc<ServerConfig> {
            let mut params = CertificateParams::new(
                names
                    .iter()
                    .map(|name| name.to_string())
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            params
                .extended_key_usages
                .push(ExtendedKeyUsagePurpose::ServerAuth);
            params.key_usages.push(KeyUsagePurpose::DigitalSignature);
            params.use_authority_key_identifier_extension = true;
            let key = KeyPair::generate().unwrap();
            let cert = params.signed_by(&key, &self.issuer).unwrap();
            let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
            let config = ServerConfig::builder_with_provider(Arc::new(ring_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.der().clone()], key_der)
                .unwrap();
            Arc::new(config)
        }
    }

    static SSL_ENV_LOCK: Mutex<()> = Mutex::new(());
    static SSL_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct SslCertGuard {
        _lock: MutexGuard<'static, ()>,
        old_file: Option<OsString>,
        old_dir: Option<OsString>,
        dir: PathBuf,
    }

    fn ssl_test_dir(label: &str) -> PathBuf {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        let n = SSL_DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        base.join("zb-tests")
            .join("mcp-https")
            .join(format!("{}-{}-{}", label, std::process::id(), n))
    }

    impl SslCertGuard {
        fn with_ca(pem: &str, label: &str) -> Self {
            let lock = SSL_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = ssl_test_dir(label);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("ca.pem");
            std::fs::write(&path, pem).unwrap();
            Self::activate(lock, dir, &path)
        }

        fn with_missing(label: &str) -> Self {
            let lock = SSL_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = ssl_test_dir(label);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("missing.pem");
            Self::activate(lock, dir, &path)
        }

        fn activate(lock: MutexGuard<'static, ()>, dir: PathBuf, path: &Path) -> Self {
            let old_file = std::env::var_os("SSL_CERT_FILE");
            let old_dir = std::env::var_os("SSL_CERT_DIR");
            std::env::set_var("SSL_CERT_FILE", path);
            std::env::remove_var("SSL_CERT_DIR");
            SslCertGuard {
                _lock: lock,
                old_file,
                old_dir,
                dir,
            }
        }
    }

    impl Drop for SslCertGuard {
        fn drop(&mut self) {
            match &self.old_file {
                Some(value) => std::env::set_var("SSL_CERT_FILE", value),
                None => std::env::remove_var("SSL_CERT_FILE"),
            }
            match &self.old_dir {
                Some(value) => std::env::set_var("SSL_CERT_DIR", value),
                None => std::env::remove_var("SSL_CERT_DIR"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn finish_tls_accept(
        config: &Arc<ServerConfig>,
        tcp: TcpStream,
    ) -> Option<(TlsServerStream, Option<String>)> {
        tcp.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        tcp.set_write_timeout(Some(Duration::from_secs(5))).ok()?;
        let connection = ServerConnection::new(config.clone()).ok()?;
        let mut stream = StreamOwned::new(connection, tcp);
        while stream.conn.is_handshaking() {
            if stream.conn.complete_io(&mut stream.sock).is_err() {
                return None;
            }
        }
        let sni = stream.conn.server_name().map(|name| name.to_string());
        Some((stream, sni))
    }

    fn accept_tls(
        config: &Arc<ServerConfig>,
        listener: &TcpListener,
    ) -> Option<(TlsServerStream, Option<String>)> {
        let (tcp, _) = listener.accept().ok()?;
        finish_tls_accept(config, tcp)
    }

    fn read_http_request(stream: &mut impl Read) -> String {
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            let read = reader.read_line(&mut line).unwrap();
            if read == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            head.push_str(&line);
        }
        let mut body = vec![0u8; length];
        if length > 0 {
            reader.read_exact(&mut body).unwrap();
        }
        format!("{head}\r\n{}", String::from_utf8_lossy(&body))
    }

    fn write_tls_response(stream: &mut TlsServerStream, response: &str) {
        stream.write_all(response.as_bytes()).unwrap();
        stream.conn.send_close_notify();
        stream.flush().unwrap();
    }

    fn write_tls_slowly(
        stream: &mut TlsServerStream,
        response: &str,
        chunk: usize,
        gap: Duration,
    ) {
        stream.conn.writer().write_all(response.as_bytes()).unwrap();
        let mut wire = Vec::new();
        while stream.conn.wants_write() {
            stream.conn.write_tls(&mut wire).unwrap();
        }
        for part in wire.chunks(chunk) {
            if stream.sock.write_all(part).is_err() {
                return;
            }
            let _ = stream.sock.flush();
            std::thread::sleep(gap);
        }
    }

    struct SeenRequest {
        request: String,
        sni: Option<String>,
    }

    fn spawn_tls_server_on<F>(
        listener: TcpListener,
        config: Arc<ServerConfig>,
        connections: usize,
        mut handler: F,
    ) -> (Arc<Mutex<Vec<SeenRequest>>>, JoinHandle<()>)
    where
        F: FnMut(usize, &mut TlsServerStream) + Send + 'static,
    {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let handle = std::thread::spawn(move || {
            for index in 0..connections {
                let Some((mut stream, sni)) = accept_tls(&config, &listener) else {
                    continue;
                };
                let request = read_http_request(&mut stream);
                seen_thread
                    .lock()
                    .unwrap()
                    .push(SeenRequest { request, sni });
                handler(index, &mut stream);
            }
        });
        (seen, handle)
    }

    fn spawn_tls_server<F>(
        config: Arc<ServerConfig>,
        connections: usize,
        handler: F,
    ) -> (u16, Arc<Mutex<Vec<SeenRequest>>>, JoinHandle<()>)
    where
        F: FnMut(usize, &mut TlsServerStream) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen, handle) = spawn_tls_server_on(listener, config, connections, handler);
        (port, seen, handle)
    }

    fn json_ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        )
    }

    #[test]
    fn https_sends_host_and_bearer_and_reuses_the_session() {
        let pki = TestTls::new();
        let config = pki.server_config(&["127.0.0.1"]);
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let (port, seen, handle) = spawn_tls_server(config, 2, move |index, stream| {
            let body = if index == 0 {
                format!(
                    "HTTP/1.1 200 OK\r\nMcp-Session-Id: sid-123\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    reply.len(),
                    reply
                )
            } else {
                json_ok(reply)
            };
            write_tls_response(stream, &body);
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-basic");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let first = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
            .unwrap()
            .expect("json body");
        assert!(String::from_utf8_lossy(&first).contains("\"ok\":true"));
        let second = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .unwrap()
            .expect("json body");
        assert!(String::from_utf8_lossy(&second).contains("\"ok\":true"));
        handle.join().unwrap();
        let seen = seen.lock().unwrap();
        assert!(seen[0].request.contains(&format!("Host: 127.0.0.1:{port}")));
        assert!(seen[0].request.contains("Authorization: Bearer test-token"));
        assert!(!seen[0].request.contains("Mcp-Session-Id"));
        assert!(seen[1].request.contains("Mcp-Session-Id: sid-123"));
        assert_eq!(seen[0].sni, None, "IP addresses do not send SNI");
        drop(guard);
    }

    #[test]
    fn https_dns_name_sends_sni_and_host() {
        let pki = TestTls::new();
        let config = pki.server_config(&["localhost"]);
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let (port, seen, handle) = spawn_tls_server(config, 1, move |_, stream| {
            write_tls_response(stream, &json_ok(reply));
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-dns");
        let client = HttpClient::new(
            parse_url(&format!("https://localhost:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let reply = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
            .unwrap()
            .expect("json body");
        assert!(String::from_utf8_lossy(&reply).contains("\"ok\":true"));
        handle.join().unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].sni.as_deref(), Some("localhost"));
        assert!(seen[0].request.contains(&format!("Host: localhost:{port}")));
        drop(guard);
    }

    #[test]
    fn https_transfer_and_event_stream_keep_streaming_behaviour() {
        let pki = TestTls::new();
        let config = pki.server_config(&["127.0.0.1"]);
        let (port, _seen, handle) = spawn_tls_server(config, 2, |index, stream| {
            if index == 0 {
                write_tls_response(stream, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
            } else {
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"x\":1}\n\n",
                    )
                    .unwrap();
                stream.flush().unwrap();
                std::thread::sleep(Duration::from_millis(1500));
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-streaming");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let mut transfer = client.start_transfer("GET", "/files/test", &[]).unwrap();
        let (status, headers) = transfer.head(Duration::from_secs(5)).unwrap();
        assert_eq!(status, 200);
        assert!(headers
            .iter()
            .any(|(key, value)| key.eq_ignore_ascii_case("content-length") && value == "5"));
        let mut body = String::new();
        transfer.body().read_to_string(&mut body).unwrap();
        assert_eq!(body, "hello");

        let mut reader = client.open_event_stream(None).unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "data: {\"x\":1}\n");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "\n");
        let started = Instant::now();
        let mut next = String::new();
        let err = reader.read_line(&mut next).unwrap_err();
        assert!(
            err.kind() == io::ErrorKind::WouldBlock || err.kind() == io::ErrorKind::TimedOut,
            "{:?}",
            err
        );
        assert!(started.elapsed() >= Duration::from_millis(700));
        assert!(started.elapsed() < Duration::from_secs(3));
        drop(guard);
        handle.join().unwrap();
    }

    #[test]
    fn https_refuses_an_untrusted_certificate() {
        let server_pki = TestTls::new();
        let other_pki = TestTls::new();
        let config = server_pki.server_config(&["127.0.0.1"]);
        let (port, _seen, handle) = spawn_tls_server(config, 1, move |_, stream| {
            write_tls_response(stream, &json_ok("{}"));
        });
        let guard = SslCertGuard::with_ca(&other_pki.ca_pem, "https-untrusted");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let err = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
            .unwrap_err();
        let lower = err.to_ascii_lowercase();
        assert!(lower.contains("tls handshake"), "{err}");
        assert!(lower.contains("certificate"), "{err}");
        assert!(!err.contains("test-token"), "{err}");
        drop(guard);
        handle.join().unwrap();
    }

    #[test]
    fn https_refuses_wrong_host_names_and_ip_addresses() {
        let pki = TestTls::new();
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-wrong-host");

        let dns_config = pki.server_config(&["other.example.test"]);
        let (dns_port, _seen, dns_handle) = spawn_tls_server(dns_config, 1, move |_, stream| {
            write_tls_response(stream, &json_ok("{}"));
        });
        let client = HttpClient::new(
            parse_url(&format!("https://localhost:{dns_port}")).unwrap(),
            "test-token".to_string(),
        );
        let err = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
            .unwrap_err();
        assert!(err.to_ascii_lowercase().contains("tls handshake"), "{err}");
        assert!(err.to_ascii_lowercase().contains("certificate"), "{err}");
        assert!(!err.contains("test-token"), "{err}");
        dns_handle.join().unwrap();

        let ip_config = pki.server_config(&["127.0.0.2"]);
        let (ip_port, _seen, ip_handle) = spawn_tls_server(ip_config, 1, move |_, stream| {
            write_tls_response(stream, &json_ok("{}"));
        });
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{ip_port}")).unwrap(),
            "test-token".to_string(),
        );
        let err = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
            .unwrap_err();
        assert!(err.to_ascii_lowercase().contains("tls handshake"), "{err}");
        assert!(err.to_ascii_lowercase().contains("certificate"), "{err}");
        assert!(!err.contains("test-token"), "{err}");
        ip_handle.join().unwrap();
        drop(guard);
    }

    #[test]
    fn https_refuses_empty_or_missing_trust_store() {
        for missing in [false, true] {
            let guard = if missing {
                SslCertGuard::with_missing("https-missing-trust")
            } else {
                SslCertGuard::with_ca("", "https-empty-trust")
            };
            let client = HttpClient::new(
                parse_url("https://127.0.0.1:9").unwrap(),
                "test-token".to_string(),
            );
            let err = client
                .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
                .unwrap_err();
            assert!(err.contains("system trust store"), "{err}");
            assert!(!err.contains("test-token"), "{err}");
            drop(guard);
        }
    }

    #[test]
    fn https_handshake_times_out_at_the_connect_cap() {
        let pki = TestTls::new();
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-handshake-timeout");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            loop {
                match tcp.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let deadline = Deadline::new(Duration::from_secs(10));
        let started = Instant::now();
        let err = client
            .post_jsonrpc_with_deadline(
                br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
                deadline,
            )
            .expect_err("a server that never answers the handshake must time out");
        let elapsed = started.elapsed();
        assert!(
            err.contains(&format!("TLS handshake with 127.0.0.1:{port}")),
            "{err}"
        );
        assert!(err.contains("timed out after 5s"), "{err}");
        assert!(!err.contains("request timed out"), "{err}");
        assert!(elapsed >= Duration::from_millis(4500), "took {:?}", elapsed);
        assert!(elapsed < Duration::from_secs(7), "took {:?}", elapsed);
        drop(guard);
        handle.join().unwrap();
    }

    #[test]
    fn https_handshake_failure_tries_remaining_resolved_addresses() {
        let pki = TestTls::new();
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-multi-address");
        let v4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = v4.local_addr().unwrap().port();
        let Ok(v6) = TcpListener::bind(("::1", port)) else {
            drop(guard);
            return;
        };
        let addrs: Vec<std::net::SocketAddr> = ("localhost", port)
            .to_socket_addrs()
            .unwrap()
            .collect();
        if !addrs.iter().any(|addr| addr.is_ipv4()) || !addrs.iter().any(|addr| addr.is_ipv6()) {
            drop(guard);
            return;
        }
        let (bad_listener, good_listener) = if addrs[0].is_ipv4() {
            (v4, v6)
        } else {
            (v6, v4)
        };
        let bad_config = pki.server_config(&["other.example.test"]);
        let good_config = pki.server_config(&["localhost"]);
        let bad_contacted = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let bad_flag = bad_contacted.clone();
        let bad_stop = stop.clone();
        bad_listener.set_nonblocking(true).unwrap();
        let bad_handle = std::thread::spawn(move || loop {
            match bad_listener.accept() {
                Ok((tcp, _)) => {
                    bad_flag.store(true, Ordering::SeqCst);
                    let _ = tcp.set_nonblocking(false);
                    if let Some((mut stream, _)) = finish_tls_accept(&bad_config, tcp) {
                        let _ = read_http_request(&mut stream);
                        let _ = stream.write_all(json_ok("{}").as_bytes());
                        let _ = stream.conn.send_close_notify();
                        let _ = stream.flush();
                    }
                    return;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if bad_stop.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return,
            }
        });
        let (_, good_handle) =
            spawn_tls_server_on(good_listener, good_config, 1, move |_, stream| {
                write_tls_response(
                    stream,
                    &json_ok(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#),
                );
            });
        let client = HttpClient::new(
            parse_url(&format!("https://localhost:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let reply = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
            .unwrap()
            .expect("json body");
        assert!(String::from_utf8_lossy(&reply).contains("\"ok\":true"));
        stop.store(true, Ordering::SeqCst);
        assert!(
            bad_contacted.load(Ordering::SeqCst),
            "the first resolved address should have been tried and rejected"
        );
        bad_handle.join().unwrap();
        good_handle.join().unwrap();
        drop(guard);
    }

    #[test]
    fn https_request_times_out_when_server_stalls() {
        let pki = TestTls::new();
        let config = pki.server_config(&["127.0.0.1"]);
        let reached = Arc::new(AtomicBool::new(false));
        let reached_handler = reached.clone();
        let (port, _seen, handle) = spawn_tls_server(config, 1, move |_, _stream| {
            reached_handler.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(900));
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-timeout");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let deadline = Deadline::new(Duration::from_millis(400));
        let started = Instant::now();
        let err = client
            .post_jsonrpc_with_deadline(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                deadline,
            )
            .expect_err("stalled TLS server must time out");
        let elapsed = started.elapsed();
        assert!(err.contains("timed out"), "{err}");
        assert!(
            reached.load(Ordering::SeqCst),
            "the handshake and request must finish before the response stall"
        );
        assert!(elapsed < Duration::from_millis(1200), "took {:?}", elapsed);
        drop(guard);
        handle.join().unwrap();
    }

    #[test]
    fn https_does_not_follow_redirects_or_leak_the_token() {
        let pki = TestTls::new();
        let config = pki.server_config(&["127.0.0.1"]);
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let other_port = other.local_addr().unwrap().port();
        other.set_nonblocking(true).unwrap();
        let (port, seen, handle) = spawn_tls_server(config, 3, move |_, stream| {
            write_tls_response(
                stream,
                &format!(
                    "HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1:{other_port}/mcp\r\nContent-Length: 0\r\n\r\n"
                ),
            );
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-redirect");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let err = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
            .unwrap_err();
        assert!(err.contains("returned HTTP 302"), "{err}");
        assert!(!err.contains("test-token"), "{err}");
        let err = client.open_event_stream(None).unwrap_err();
        assert!(err.contains("HTTP 302"), "{err}");
        assert!(!err.contains("test-token"), "{err}");
        let mut transfer = client.start_transfer("GET", "/files/x", &[]).unwrap();
        let (status, _headers) = transfer.head(Duration::from_secs(5)).unwrap();
        assert_eq!(status, 302);
        handle.join().unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert!(seen.iter().all(|entry| entry
            .request
            .contains("Authorization: Bearer test-token")));
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            matches!(other.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock),
            "a redirect target must never be contacted"
        );
        drop(guard);
    }

    #[test]
    fn https_slow_drip_record_fails_request_deadline() {
        let pki = TestTls::new();
        let config = pki.server_config(&["127.0.0.1"]);
        let response = json_ok(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#);
        let (port, _seen, handle) = spawn_tls_server(config, 1, move |_, stream| {
            write_tls_slowly(stream, &response, 8, Duration::from_millis(40));
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-slow-request");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let deadline = Deadline::new(Duration::from_millis(200));
        let started = Instant::now();
        let err = client
            .post_jsonrpc_with_deadline(
                br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
                deadline,
            )
            .expect_err("a slow-dripped TLS record must hit the request deadline");
        let elapsed = started.elapsed();
        assert!(err.contains("timed out"), "{err}");
        assert!(elapsed < Duration::from_millis(600), "took {:?}", elapsed);
        drop(guard);
        handle.join().unwrap();
    }

    #[test]
    fn https_slow_drip_record_fails_sse_read_timeout() {
        let pki = TestTls::new();
        let config = pki.server_config(&["127.0.0.1"]);
        let (port, _seen, handle) = spawn_tls_server(config, 1, |_, stream| {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .unwrap();
            stream.flush().unwrap();
            write_tls_slowly(stream, "data: {\"x\":1}\n\n", 1, Duration::from_millis(40));
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-slow-sse");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let mut reader = client.open_event_stream(None).unwrap();
        let started = Instant::now();
        let mut line = String::new();
        let err = reader
            .read_line(&mut line)
            .expect_err("a slow-dripped TLS record must fail the SSE read timeout");
        let elapsed = started.elapsed();
        assert!(
            err.kind() == io::ErrorKind::TimedOut || err.kind() == io::ErrorKind::WouldBlock,
            "{:?}",
            err
        );
        assert!(elapsed < Duration::from_millis(1400), "took {:?}", elapsed);
        drop(guard);
        handle.join().unwrap();
    }

    #[test]
    fn https_slow_drip_record_fails_transfer_head_timeout() {
        let pki = TestTls::new();
        let config = pki.server_config(&["127.0.0.1"]);
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let (port, _seen, handle) = spawn_tls_server(config, 1, move |_, stream| {
            write_tls_slowly(stream, response, 4, Duration::from_millis(20));
        });
        let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-slow-transfer");
        let client = HttpClient::new(
            parse_url(&format!("https://127.0.0.1:{port}")).unwrap(),
            "test-token".to_string(),
        );
        let mut transfer = client.start_transfer("GET", "/files/x", &[]).unwrap();
        let started = Instant::now();
        let err = transfer
            .head(Duration::from_millis(200))
            .expect_err("a slow-dripped TLS record must fail the transfer head wait");
        let elapsed = started.elapsed();
        assert!(
            err.contains("timed out") || err.contains("no answer"),
            "{err}"
        );
        assert!(elapsed < Duration::from_millis(500), "took {:?}", elapsed);
        drop(guard);
        handle.join().unwrap();
    }

    #[test]
    fn plain_http_post_still_works() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = read_http_request(&mut stream);
            seen_thread.lock().unwrap().push(request);
            stream.write_all(json_ok(reply).as_bytes()).unwrap();
            stream.flush().unwrap();
        });
        let client = local_client(port);
        let body = client
            .post_jsonrpc(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
            .unwrap()
            .expect("json body");
        assert!(String::from_utf8_lossy(&body).contains("\"ok\":true"));
        handle.join().unwrap();
        let seen = seen.lock().unwrap();
        assert!(seen[0].contains("Authorization: Bearer test-token"));
    }
}
