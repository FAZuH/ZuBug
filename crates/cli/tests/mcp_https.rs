use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::ServerConnection;
use rustls::{ServerConfig, StreamOwned};
use serde_json::{json, Value};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = base
            .join("zb-tests")
            .join("mcp-https-cli")
            .join(format!("{}-{}-{}", label, std::process::id(), n));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct TestPki {
    ca_pem: String,
    issuer: Issuer<'static, KeyPair>,
}

impl TestPki {
    fn new() -> Self {
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages.push(KeyUsagePurpose::KeyCertSign);
        params.key_usages.push(KeyUsagePurpose::DigitalSignature);
        let key = KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        TestPki {
            ca_pem: cert.pem(),
            issuer: Issuer::new(params, key),
        }
    }

    fn server_config(&self, names: &[&str]) -> Arc<ServerConfig> {
        let mut params =
            CertificateParams::new(names.iter().map(|name| name.to_string()).collect::<Vec<_>>())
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

struct TlsServer {
    port: u16,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    accept: Option<JoinHandle<()>>,
    handlers: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl TlsServer {
    fn start(config: Arc<ServerConfig>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handlers = Arc::new(Mutex::new(Vec::new()));
        let stop_accept = stop.clone();
        let requests_accept = requests.clone();
        let handlers_accept = handlers.clone();
        let accept = std::thread::spawn(move || {
            while !stop_accept.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((tcp, _)) => {
                        let config = config.clone();
                        let requests = requests_accept.clone();
                        let stop = stop_accept.clone();
                        let handle = std::thread::spawn(move || {
                            handle_connection(config, tcp, requests, stop);
                        });
                        handlers_accept.lock().unwrap().push(handle);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        TlsServer {
            port,
            stop,
            requests,
            accept: Some(accept),
            handlers,
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
        let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.handlers.lock().unwrap());
        for handle in handles {
            let _ = handle.join();
        }
    }
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_http_request(stream: &mut impl Read) -> String {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        let read = match reader.read_line(&mut line) {
            Ok(read) => read,
            Err(_) => break,
        };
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
        let _ = reader.read_exact(&mut body);
    }
    format!("{head}\r\n{}", String::from_utf8_lossy(&body))
}

fn handle_connection(
    config: Arc<ServerConfig>,
    tcp: TcpStream,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
) {
    let _ = tcp.set_nonblocking(false);
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(connection) = ServerConnection::new(config) else {
        return;
    };
    let mut stream = StreamOwned::new(connection, tcp);
    while stream.conn.is_handshaking() {
        if stream.conn.complete_io(&mut stream.sock).is_err() {
            return;
        }
    }
    let request = read_http_request(&mut stream);
    requests.lock().unwrap().push(request.clone());
    let head = request.split("\r\n\r\n").next().unwrap_or("");
    let first = head.lines().next().unwrap_or("");
    if first.starts_with("GET ") && head.to_ascii_lowercase().contains("text/event-stream") {
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
        );
        let _ = stream.flush();
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(20));
        }
        stream.conn.send_close_notify();
        let _ = stream.flush();
        return;
    }
    let body = request.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("");
    let payload: Value = serde_json::from_str(body).unwrap_or_default();
    let method = payload["method"].as_str().unwrap_or("");
    let id = payload.get("id").cloned().unwrap_or(json!(1));
    let response = if method == "initialize" {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2025-11-25",
                "capabilities": {
                    "zb_api": {
                        "protocol": 1,
                        "api": zb_core::API_VERSION,
                        "min_protocol": 1,
                        "max_protocol": 1
                    }
                }
            }
        })
    } else if method == "tools/list" {
        json!({"jsonrpc": "2.0", "id": id, "result": {"tools": []}})
    } else {
        json!({"jsonrpc": "2.0", "id": id, "result": {}})
    };
    let body = response.to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
    stream.conn.send_close_notify();
    let _ = stream.flush();
}

fn wait_with_timeout(
    mut child: Child,
    timeout: Duration,
) -> (std::process::ExitStatus, String, String) {
    let started = Instant::now();
    loop {
        match child.try_wait().unwrap() {
            Some(status) => {
                let mut out = String::new();
                let mut err = String::new();
                if let Some(mut stdout) = child.stdout.take() {
                    stdout.read_to_string(&mut out).unwrap();
                }
                if let Some(mut stderr) = child.stderr.take() {
                    stderr.read_to_string(&mut err).unwrap();
                }
                return (status, out, err);
            }
            None => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("child did not exit within {:?}", timeout);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn write_private(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn https_cli_proxy_and_connect_use_verified_tls() {
    let tmp = TempDir::new("cli");
    let pki = TestPki::new();
    let ca_path = tmp.path.join("ca.pem");
    fs::write(&ca_path, &pki.ca_pem).unwrap();
    let mut server = TlsServer::start(pki.server_config(&["127.0.0.1"]));
    let origin = format!("https://127.0.0.1:{}", server.port);

    let config_dir = tmp.path.join("config");
    fs::create_dir_all(&config_dir).unwrap();
    fs::set_permissions(&config_dir, fs::Permissions::from_mode(0o700)).unwrap();
    write_private(
        &config_dir.join("credentials.json"),
        &json!({
            "version": 1,
            "servers": {
                (origin.clone()): {
                    "token": "cli-test-token",
                    "saved_at": "2026-12-26T00:00:00Z"
                }
            }
        })
        .to_string(),
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_zb"))
        .args(["mcp", "proxy", "--url", &format!("{origin}/mcp")])
        .env("ZUBUG_CONFIG_DIR", &config_dir)
        .env("SSL_CERT_FILE", &ca_path)
        .env_remove("SSL_CERT_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}
                }
            })
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        )
        .unwrap();
    }
    drop(child.stdin.take());
    let (status, stdout, stderr) =
        wait_with_timeout(child, Duration::from_secs(15));
    assert!(status.success(), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stdout.contains("cli-test-token"), "{stdout}");
    assert!(!stderr.contains("cli-test-token"), "{stderr}");
    let lines: Vec<Value> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("proxy output line JSON"))
        .collect();
    assert_eq!(lines.len(), 2, "stdout: {stdout} stderr: {stderr}");
    assert_eq!(lines[0]["id"], json!(1));
    assert_eq!(lines[0]["result"]["capabilities"]["zb_api"]["protocol"], json!(1));
    assert_eq!(lines[1]["id"], json!(2));
    assert_eq!(lines[1]["result"]["tools"], json!([]));

    let requests = server.requests.lock().unwrap().clone();
    assert!(
        requests.iter().any(|request| request
            .to_ascii_lowercase()
            .contains("authorization: bearer cli-test-token")),
        "requests: {requests:?}"
    );
    assert!(
        requests.iter().any(|request| request
            .contains(&format!("Host: 127.0.0.1:{}", server.port))),
        "requests: {requests:?}"
    );
    assert!(
        requests.iter().any(|request| request.contains("\"method\":\"initialize\"")),
        "requests: {requests:?}"
    );
    assert!(
        requests.iter().any(|request| request.contains("\"method\":\"tools/list\"")),
        "requests: {requests:?}"
    );

    let ws = tmp.path.join("ws");
    let store = tmp.path.join("store");
    let empty_path = tmp.path.join("empty-path");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&store).unwrap();
    fs::create_dir_all(&empty_path).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_zb"))
        .args([
            "mcp",
            "connect",
            "--workspace",
            &ws.display().to_string(),
            "--http",
            &origin,
            "--json",
        ])
        .env("PATH", &empty_path)
        .env("ZUBUG_DATA", &store)
        .env("ZUBUG_CONFIG_DIR", &config_dir)
        .env("SSL_CERT_FILE", &ca_path)
        .env_remove("SSL_CERT_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (status, stdout, stderr) = wait_with_timeout(child, Duration::from_secs(10));
    assert!(status.success(), "stdout: {stdout}\nstderr: {stderr}");
    let project = ws.join(".opencode/opencode.json");
    let config: Value = serde_json::from_str(&fs::read_to_string(&project).unwrap()).unwrap();
    let servers = config["mcp"]["servers"].as_object().unwrap();
    assert_eq!(servers.len(), 1);
    let (_, entry) = servers.iter().next().unwrap();
    let expected_url = format!("{origin}/mcp?toolsets=default,stages,wiki,ops,programs");
    assert_eq!(
        entry["command"],
        json!([
            env!("CARGO_BIN_EXE_zb"),
            "mcp",
            "proxy",
            "--url",
            expected_url
        ])
    );
    let text = fs::read_to_string(&project).unwrap();
    assert!(!text.contains("token"), "{text}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["url"], json!(expected_url));
    assert_eq!(report["registration"], json!("direct-merge"));

    server.stop();
}
