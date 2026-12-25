use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
        format!("http://{}", self.authority())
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
    if lower.starts_with("https://") {
        return zb_err(
            "zb speaks plain http only (it has no TLS): terminate TLS in front of it, or use a trusted network such as a tailnet, and pass the http:// URL",
        );
    }
    if !lower.starts_with("http://") {
        return zb_err("url must start with http://");
    }
    let rest = &text["http://".len()..];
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
            80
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
        (authority.to_string(), 80)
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

struct DeadlineStream {
    stream: TcpStream,
    deadline: Option<Deadline>,
}

impl DeadlineStream {
    fn new(stream: TcpStream, deadline: Deadline) -> Self {
        DeadlineStream {
            stream,
            deadline: Some(deadline),
        }
    }

    fn set_streaming_timeouts(&mut self, timeout: Duration) -> Res<()> {
        self.set_streaming_read_timeout(timeout)?;
        self.stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| os_error_text(&e))
    }

    fn set_streaming_read_timeout(&mut self, timeout: Duration) -> Res<()> {
        self.deadline = None;
        self.stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| os_error_text(&e))
    }

    fn arm_timeout(&self, write: bool) -> io::Result<()> {
        let Some(deadline) = self.deadline else {
            return Ok(());
        };
        let remaining = deadline
            .remaining()
            .map_err(|message| io::Error::new(io::ErrorKind::TimedOut, message))?;
        if write {
            self.stream.set_write_timeout(Some(remaining))
        } else {
            self.stream.set_read_timeout(Some(remaining))
        }
    }

    fn map_timeout(&self, e: io::Error) -> io::Error {
        if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock {
            if let Some(deadline) = self.deadline {
                return io::Error::new(io::ErrorKind::TimedOut, timeout_error(deadline.total));
            }
        }
        e
    }

    fn check_deadline(&self) -> io::Result<()> {
        let Some(deadline) = self.deadline else {
            return Ok(());
        };
        deadline
            .remaining()
            .map(|_| ())
            .map_err(|message| io::Error::new(io::ErrorKind::TimedOut, message))
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.arm_timeout(false)?;
        let read = match self.stream.read(buf) {
            Ok(read) => read,
            Err(e) => return Err(self.map_timeout(e)),
        };
        self.check_deadline()?;
        Ok(read)
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.arm_timeout(true)?;
        let written = match self.stream.write(buf) {
            Ok(written) => written,
            Err(e) => return Err(self.map_timeout(e)),
        };
        self.check_deadline()?;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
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
        }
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
        let addrs = resolve_addrs(&self.url.host, self.url.port, &authority, deadline)?;
        let mut last: Option<io::Error> = None;
        for addr in addrs {
            let timeout = deadline.remaining()?.min(CONNECT_TIMEOUT);
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(stream) => return Ok(DeadlineStream::new(stream, deadline)),
                Err(e) => last = Some(e),
            }
        }
        if deadline.remaining().is_err() {
            return zb_err(timeout_error(deadline.total));
        }
        zb_err(format!(
            "cannot connect to {}: {}",
            authority,
            last.map(|e| os_error_text(&e))
                .unwrap_or_else(|| "no address".to_string())
        ))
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

/// A client for `url` with the credential `zb auth login` saved for it.
pub fn saved_client(url: HttpUrl) -> Res<HttpClient> {
    let key = url.key();
    let token = crate::auth::saved_token(&key)?.ok_or_else(|| {
        format!(
            "no saved credential for {}; run: zb auth login --url {}",
            key, key
        )
    })?;
    Ok(HttpClient::new(url, token))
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
    let url_text = url.ok_or("mcp proxy requires --url <http://host:port>")?;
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
            "https://127.0.0.1:8765",
            "ftp://127.0.0.1",
            "http://",
            "http://user:pass@127.0.0.1:8765",
            "http://127.0.0.1:0",
            "http://127.0.0.1:notaport",
            "http://127.0.0.1:70000",
            "http://::1:8765",
            "http://host:80/a b",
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
        let err = parse_url("http://secret-token@127.0.0.1:8765").unwrap_err();
        assert!(!err.contains("secret-token"), "{}", err);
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
}
