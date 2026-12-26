use super::*;
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::ServerConnection;
use rustls::{ServerConfig, StreamOwned};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use zb_core::util::Res;

const INITIALIZE: &[u8] = br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#;
const OK_REPLY: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;

fn client_for(url: &str) -> HttpClient {
    HttpClient::new(parse_url(url).unwrap())
}

/// A POST with a bearer token, all of it within `deadline`.
fn post(client: &HttpClient, deadline: Deadline) -> Res<HttpReply> {
    let stream = client.connect(deadline)?;
    let headers = [("Content-Type", "application/json".to_string())];
    let head = Head {
        method: "POST",
        target: &client.url().path,
        bearer: Some("test-token"),
        accept: None,
        headers: &headers,
    };
    client.exchange(stream, &head, Some(INITIALIZE))
}

fn get<'a>(target: &'a str) -> Head<'a> {
    Head {
        method: "GET",
        target,
        bearer: Some("test-token"),
        accept: None,
        headers: &[],
    }
}

/// A response left open: its head read, its body read line by line.
fn open_stream(client: &HttpClient) -> BufReader<DeadlineStream> {
    let mut stream = client
        .connect(Deadline::new(Duration::from_secs(120)))
        .unwrap();
    client.send(&mut stream, &get("/events"), None).unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(read_head(&mut reader).unwrap().0, 200);
    reader
        .get_mut()
        .set_streaming_read_timeout(Duration::from_millis(1000))
        .unwrap();
    reader
}

const PATIENT: Duration = Duration::from_secs(120);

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
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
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
        .join("http")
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

fn write_tls_slowly(stream: &mut TlsServerStream, response: &str, chunk: usize, gap: Duration) {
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
fn https_post_sends_host_bearer_and_body() {
    let pki = TestTls::new();
    let config = pki.server_config(&["127.0.0.1"]);
    let (port, seen, handle) = spawn_tls_server(config, 1, move |_, stream| {
        write_tls_response(stream, &json_ok(OK_REPLY));
    });
    let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-basic");
    let reply = post(
        &client_for(&format!("https://127.0.0.1:{port}/hook")),
        Deadline::new(PATIENT),
    )
    .unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("content-type"), Some("application/json"));
    assert_eq!(reply.body, OK_REPLY.as_bytes());
    handle.join().unwrap();
    let seen = seen.lock().unwrap();
    let length = INITIALIZE.len();
    assert_eq!(
        seen[0].request,
        format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer test-token\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n{}",
            String::from_utf8_lossy(INITIALIZE)
        )
    );
    assert_eq!(seen[0].sni, None, "IP addresses do not send SNI");
    drop(guard);
}

#[test]
fn a_post_without_a_bearer_keeps_its_path_out_of_errors() {
    let pki = TestTls::new();
    let other_pki = TestTls::new();
    let config = pki.server_config(&["127.0.0.1"]);
    let (port, seen, handle) = spawn_tls_server(config, 2, move |_, stream| {
        write_tls_response(
            stream,
            "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n",
        );
    });
    let client = client_for(&format!("https://127.0.0.1:{port}/hooks/secret-path"));
    let head = Head {
        method: "POST",
        target: &client.url().path,
        bearer: None,
        accept: None,
        headers: &[],
    };
    let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-no-bearer");
    let stream = client.connect(Deadline::new(PATIENT)).unwrap();
    let reply = client.exchange(stream, &head, Some(b"{}")).unwrap();
    assert_eq!(reply.status, 204);
    drop(guard);

    let guard = SslCertGuard::with_ca(&other_pki.ca_pem, "https-no-bearer-untrusted");
    let fresh = HttpClient::new(client.url().clone());
    let err = fresh.connect(Deadline::new(PATIENT)).unwrap_err();
    assert!(!err.contains("secret-path"), "{err}");
    drop(guard);
    handle.join().unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0]
        .request
        .starts_with("POST /hooks/secret-path HTTP/1.1\r\n"));
    assert!(!seen[0].request.contains("Authorization"));
}

#[test]
fn https_dns_name_sends_sni_and_host() {
    let pki = TestTls::new();
    let config = pki.server_config(&["localhost"]);
    let (port, seen, handle) = spawn_tls_server(config, 1, move |_, stream| {
        write_tls_response(stream, &json_ok(OK_REPLY));
    });
    let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-dns");
    let reply = post(
        &client_for(&format!("https://localhost:{port}")),
        Deadline::new(PATIENT),
    )
    .unwrap();
    assert_eq!(reply.body, OK_REPLY.as_bytes());
    handle.join().unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].sni.as_deref(), Some("localhost"));
    assert!(seen[0].request.contains(&format!("Host: localhost:{port}")));
    drop(guard);
}

#[test]
fn https_transfer_and_open_response_keep_streaming_behaviour() {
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
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    let mut transfer = client.start_transfer(&get("/files/test")).unwrap();
    let (status, headers) = transfer.head(Duration::from_secs(5)).unwrap();
    assert_eq!(status, 200);
    assert!(headers
        .iter()
        .any(|(key, value)| key.eq_ignore_ascii_case("content-length") && value == "5"));
    let mut body = String::new();
    transfer.body().read_to_string(&mut body).unwrap();
    assert_eq!(body, "hello");

    let mut reader = open_stream(&client);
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
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    let err = post(&client, Deadline::new(PATIENT))
        .err()
        .expect("the post must fail");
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
    let client = client_for(&format!("https://localhost:{dns_port}"));
    let err = post(&client, Deadline::new(PATIENT))
        .err()
        .expect("the post must fail");
    assert!(err.to_ascii_lowercase().contains("tls handshake"), "{err}");
    assert!(err.to_ascii_lowercase().contains("certificate"), "{err}");
    assert!(!err.contains("test-token"), "{err}");
    dns_handle.join().unwrap();

    let ip_config = pki.server_config(&["127.0.0.2"]);
    let (ip_port, _seen, ip_handle) = spawn_tls_server(ip_config, 1, move |_, stream| {
        write_tls_response(stream, &json_ok("{}"));
    });
    let client = client_for(&format!("https://127.0.0.1:{ip_port}"));
    let err = post(&client, Deadline::new(PATIENT))
        .err()
        .expect("the post must fail");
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
        let client = client_for("https://127.0.0.1:9");
        let err = post(&client, Deadline::new(PATIENT))
            .err()
            .expect("the post must fail");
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
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    let deadline = Deadline::new(Duration::from_secs(10));
    let started = Instant::now();
    let err = post(&client, deadline)
        .err()
        .expect("a server that never answers the handshake must time out");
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
    let addrs: Vec<std::net::SocketAddr> = ("localhost", port).to_socket_addrs().unwrap().collect();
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
                    stream.conn.send_close_notify();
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
    let (_, good_handle) = spawn_tls_server_on(good_listener, good_config, 1, move |_, stream| {
        write_tls_response(stream, &json_ok(OK_REPLY));
    });
    let client = client_for(&format!("https://localhost:{port}"));
    let reply = post(&client, Deadline::new(PATIENT)).unwrap();
    assert_eq!(reply.body, OK_REPLY.as_bytes());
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
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    let deadline = Deadline::new(Duration::from_millis(400));
    let started = Instant::now();
    let err = post(&client, deadline)
        .err()
        .expect("stalled TLS server must time out");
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
fn https_does_not_follow_redirects() {
    let pki = TestTls::new();
    let config = pki.server_config(&["127.0.0.1"]);
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let other_port = other.local_addr().unwrap().port();
    other.set_nonblocking(true).unwrap();
    let (port, seen, handle) = spawn_tls_server(config, 2, move |_, stream| {
        write_tls_response(
            stream,
            &format!(
                "HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1:{other_port}/mcp\r\nContent-Length: 0\r\n\r\n"
            ),
        );
    });
    let guard = SslCertGuard::with_ca(&pki.ca_pem, "https-redirect");
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    assert_eq!(post(&client, Deadline::new(PATIENT)).unwrap().status, 302);
    let mut transfer = client.start_transfer(&get("/files/x")).unwrap();
    let (status, _headers) = transfer.head(Duration::from_secs(5)).unwrap();
    assert_eq!(status, 302);
    handle.join().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 2);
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
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    let deadline = Deadline::new(Duration::from_millis(200));
    let started = Instant::now();
    let err = post(&client, deadline)
        .err()
        .expect("a slow-dripped TLS record must hit the request deadline");
    let elapsed = started.elapsed();
    assert!(err.contains("timed out"), "{err}");
    assert!(elapsed < Duration::from_millis(600), "took {:?}", elapsed);
    drop(guard);
    handle.join().unwrap();
}

#[test]
fn https_slow_drip_record_fails_streaming_read_timeout() {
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
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    let mut reader = open_stream(&client);
    let started = Instant::now();
    let mut line = String::new();
    let err = reader
        .read_line(&mut line)
        .expect_err("a slow-dripped TLS record must fail the streaming read timeout");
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
    let client = client_for(&format!("https://127.0.0.1:{port}"));
    let mut transfer = client.start_transfer(&get("/files/x")).unwrap();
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
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = read_http_request(&mut stream);
        seen_thread.lock().unwrap().push(request);
        stream.write_all(json_ok(OK_REPLY).as_bytes()).unwrap();
        stream.flush().unwrap();
    });
    let client = client_for(&format!("http://127.0.0.1:{port}"));
    let reply = post(&client, Deadline::new(PATIENT)).unwrap();
    assert_eq!(reply.body, OK_REPLY.as_bytes());
    handle.join().unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].contains("Authorization: Bearer test-token"));
}

#[test]
fn plain_request_times_out_when_server_stalls() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (_stream, _) = listener.accept().unwrap();
        std::thread::sleep(Duration::from_millis(800));
    });
    let client = client_for(&format!("http://127.0.0.1:{port}"));
    let deadline = Deadline::new(Duration::from_millis(200));
    let started = Instant::now();
    let err = post(&client, deadline)
        .err()
        .expect("stalled server must time out");
    let elapsed = started.elapsed();
    assert!(err.contains("timed out"), "{}", err);
    assert!(elapsed < Duration::from_millis(700), "took {:?}", elapsed);
    handle.join().unwrap();
}

#[test]
fn plain_request_times_out_on_slow_drip_response() {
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
    let client = client_for(&format!("http://127.0.0.1:{port}"));
    let deadline = Deadline::new(Duration::from_millis(250));
    let started = Instant::now();
    let err = post(&client, deadline)
        .err()
        .expect("slow-drip server must time out");
    let elapsed = started.elapsed();
    assert!(err.contains("timed out"), "{}", err);
    assert!(elapsed < Duration::from_millis(800), "took {:?}", elapsed);
    handle.join().unwrap();
}
