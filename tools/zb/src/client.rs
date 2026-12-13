use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::util::*;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const STREAM_READ_TIMEOUT: Duration = Duration::from_millis(1000);
const MAX_RESPONSE_HEAD: usize = 64 * 1024;
const MAX_RESPONSE_HEADERS: usize = 100;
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
        HttpClient { url, token }
    }

    fn connect(&self) -> Res<TcpStream> {
        let addrs: Vec<std::net::SocketAddr> = (self.url.host.as_str(), self.url.port)
            .to_socket_addrs()
            .map_err(|e| format!("cannot resolve {}: {}", self.url.authority(), e))?
            .collect();
        if addrs.is_empty() {
            return zb_err(format!("cannot resolve {}", self.url.authority()));
        }
        let mut last: Option<std::io::Error> = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                Ok(stream) => {
                    stream
                        .set_read_timeout(Some(CALL_TIMEOUT))
                        .map_err(|e| os_error_text(&e))?;
                    stream
                        .set_write_timeout(Some(CALL_TIMEOUT))
                        .map_err(|e| os_error_text(&e))?;
                    return Ok(stream);
                }
                Err(e) => last = Some(e),
            }
        }
        zb_err(format!(
            "cannot connect to {}: {}",
            self.url.authority(),
            last.map(|e| os_error_text(&e))
                .unwrap_or_else(|| "no address".to_string())
        ))
    }

    fn write_request(
        &self,
        stream: &mut TcpStream,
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

    fn read_head(reader: &mut BufReader<TcpStream>) -> Res<(u16, Vec<(String, String)>)> {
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

    fn request(&self, method: &str, accept: &str, body: Option<&[u8]>) -> Res<HttpReply> {
        let mut stream = self.connect()?;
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
        let reply = self.request("POST", "application/json, text/event-stream", Some(payload))?;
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

    pub fn open_event_stream(&self, last_event_id: Option<&str>) -> Res<BufReader<TcpStream>> {
        let mut stream = self.connect()?;
        stream
            .set_read_timeout(Some(STREAM_READ_TIMEOUT))
            .map_err(|e| os_error_text(&e))?;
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
        Ok(reader)
    }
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

pub fn cmd_mcp_proxy(url: Option<&str>) -> Res<i32> {
    let url_text = url.ok_or("mcp proxy requires --url <http://host:port>")?;
    let parsed = parse_url(url_text)?;
    let key = parsed.key();
    let token = crate::auth::saved_token(&key)?.ok_or_else(|| {
        format!(
            "no saved credential for {}; run: zb auth login --url {}",
            key, key
        )
    })?;
    let client = HttpClient::new(parsed, token);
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
        match client.post_jsonrpc(trimmed.as_bytes()) {
            Ok(Some(body)) => {
                if let Ok(mut lock) = out.lock() {
                    let _ = lock.write_all(&body);
                    let _ = lock.write_all(b"\n");
                    let _ = lock.flush();
                }
            }
            Ok(None) => {}
            Err(e) => {
                if e.starts_with("unauthorized:") {
                    eprintln!("zb mcp proxy: {}", e);
                    code = 1;
                    break;
                }
                if let Ok(mut lock) = out.lock() {
                    let _ = writeln!(
                        lock,
                        "{}",
                        json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": e}})
                    );
                    let _ = lock.flush();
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
}
