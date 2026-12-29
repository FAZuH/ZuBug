use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use zb_core::util::{os_error_text, zb_err, Res};

use crate::stream::{
    connect_phase_timeout, resolve_addrs, timeout_error, Deadline, DeadlineStream, SocketIo,
};
use crate::url::HttpUrl;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_HEAD: usize = 64 * 1024;
const MAX_RESPONSE_HEADERS: usize = 100;
/// Most informational responses a server may send before the final one.
const MAX_INTERIM_RESPONSES: usize = 10;
/// How long a file transfer may stall.
const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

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

/// A response whose body has been read whole.
pub struct HttpReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpReply {
    /// The first header of that name, whatever its case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The head of a request. `Host` and `Connection: close` are added to it, and
/// `Content-Length` when [`HttpClient::send`] is given a body. No value is
/// checked here: all of them must be free of control characters.
pub struct Head<'a> {
    pub method: &'a str,
    /// The path and query on the request line.
    pub target: &'a str,
    pub bearer: Option<&'a str>,
    pub accept: Option<&'a str>,
    /// Sent after the ones above, in this order.
    pub headers: &'a [(&'a str, String)],
}

/// A client for one http or https server. It opens one connection per request,
/// verifies the server certificate against the system trust store and follows
/// no redirect.
#[derive(Clone)]
pub struct HttpClient {
    url: HttpUrl,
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

impl HttpClient {
    pub fn new(url: HttpUrl) -> Self {
        HttpClient {
            url,
            tls: Arc::new(OnceLock::new()),
        }
    }

    pub fn url(&self) -> &HttpUrl {
        &self.url
    }

    fn tls_config(&self) -> Res<Arc<ClientConfig>> {
        self.tls.get_or_init(build_tls_config).clone()
    }

    /// Connect, and for https finish the handshake, within `deadline`, which
    /// stays on the stream.
    pub fn connect(&self, deadline: Deadline) -> Res<DeadlineStream> {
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

    fn write_head(&self, stream: &mut impl Write, head: &Head, length: Option<usize>) -> Res<()> {
        let mut text = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\n",
            head.method,
            head.target,
            self.url.authority()
        );
        if let Some(token) = head.bearer {
            text.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        if let Some(accept) = head.accept {
            text.push_str(&format!("Accept: {accept}\r\n"));
        }
        text.push_str("Connection: close\r\n");
        for (name, value) in head.headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        if let Some(length) = length {
            text.push_str(&format!("Content-Length: {length}\r\n"));
        }
        text.push_str("\r\n");
        stream
            .write_all(text.as_bytes())
            .map_err(|e| os_error_text(&e))
    }

    /// Send a whole request.
    pub fn send(&self, stream: &mut DeadlineStream, head: &Head, body: Option<&[u8]>) -> Res<()> {
        self.write_head(stream, head, body.map(<[u8]>::len))?;
        if let Some(body) = body {
            stream.write_all(body).map_err(|e| os_error_text(&e))?;
        }
        stream.flush().map_err(|e| os_error_text(&e))
    }

    /// [`Self::send`], then read the whole response. A plain POST is
    /// `exchange(client.connect(deadline)?, &head, Some(body))`.
    pub fn exchange(
        &self,
        mut stream: DeadlineStream,
        head: &Head,
        body: Option<&[u8]>,
    ) -> Res<HttpReply> {
        self.send(&mut stream, head, body)?;
        let mut reader = BufReader::new(stream);
        let (status, headers) = read_head(&mut reader)?;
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

    /// Send a request head and leave the body, either way, to the caller.
    pub fn start_transfer(&self, head: &Head) -> Res<Transfer> {
        let mut stream = self.connect(Deadline::new(CONNECT_TIMEOUT))?;
        stream.set_streaming_timeouts(TRANSFER_IDLE_TIMEOUT)?;
        self.write_head(&mut stream, head, None)?;
        Ok(Transfer {
            reader: BufReader::new(stream),
        })
    }
}

/// The status and headers of a response, skipping interim 1xx responses other
/// than 101, within fixed size limits.
pub fn read_head(reader: &mut impl BufRead) -> Res<(u16, Vec<(String, String)>)> {
    read_head_skipping(reader, false)
}

/// [`read_head`], but a `100 Continue` is returned at once so the caller can
/// send the body it waits for; other 1xx responses are skipped.
fn read_head_until_continue(reader: &mut impl BufRead) -> Res<(u16, Vec<(String, String)>)> {
    read_head_skipping(reader, true)
}

fn read_head_skipping(
    reader: &mut impl BufRead,
    stop_at_continue: bool,
) -> Res<(u16, Vec<(String, String)>)> {
    let mut skipped = 0usize;
    loop {
        let (status, headers) = read_single_head(reader)?;
        let interim = (100..200).contains(&status) && status != 101;
        if !interim || (stop_at_continue && status == 100) {
            return Ok((status, headers));
        }
        skipped += 1;
        if skipped > MAX_INTERIM_RESPONSES {
            return zb_err("too many informational HTTP responses");
        }
    }
}

fn read_single_head(reader: &mut impl BufRead) -> Res<(u16, Vec<(String, String)>)> {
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

/// One request whose body, either way, is streamed: no deadline on the whole
/// of it, only on the time it may stall.
pub struct Transfer {
    reader: BufReader<DeadlineStream>,
}

impl Transfer {
    /// The next response head, which the server may take up to `wait` to
    /// start: it can be hashing files.
    pub fn head(&mut self, wait: Duration) -> Res<(u16, Vec<(String, String)>)> {
        self.read_head_with_wait(wait, read_head)
    }

    /// [`Self::head`], but a `100 Continue` is returned at once so the caller
    /// can send the body it waits for; other 1xx responses are skipped.
    pub fn head_until_continue(&mut self, wait: Duration) -> Res<(u16, Vec<(String, String)>)> {
        self.read_head_with_wait(wait, read_head_until_continue)
    }

    fn read_head_with_wait(
        &mut self,
        wait: Duration,
        read: impl FnOnce(&mut BufReader<DeadlineStream>) -> Res<(u16, Vec<(String, String)>)>,
    ) -> Res<(u16, Vec<(String, String)>)> {
        self.reader.get_mut().set_streaming_timeouts(wait)?;
        let head = read(&mut self.reader).and_then(|head| {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn read_head_skips_informational_responses() {
        let mut reader = std::io::Cursor::new(
            b"HTTP/1.1 100 Continue\r\n\r\n\
              HTTP/1.1 103 Early Hints\r\nLink: </style.css>\r\n\r\n\
              HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
        );
        let (status, headers) = read_head(&mut reader).unwrap();
        assert_eq!(status, 200);
        assert_eq!(
            headers,
            vec![("Content-Length".to_string(), "0".to_string())]
        );
    }

    #[test]
    fn read_head_keeps_switching_protocols() {
        let mut reader = std::io::Cursor::new(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n".to_vec(),
        );
        let (status, headers) = read_head(&mut reader).unwrap();
        assert_eq!(status, 101);
        assert_eq!(headers[0], ("Upgrade".to_string(), "websocket".to_string()));
    }

    #[test]
    fn read_head_stops_after_too_many_informational_responses() {
        let mut text = String::new();
        for _ in 0..20 {
            text.push_str("HTTP/1.1 100 Continue\r\n\r\n");
        }
        text.push_str("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let mut reader = std::io::Cursor::new(text.into_bytes());
        assert!(read_head(&mut reader).is_err());
    }
}
