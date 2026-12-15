
mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN: &str = "serve-web-test-token-0123456789";
const PASSWORD: &str = "correct horse battery staple";

fn write_token(dir: &Path) -> PathBuf {
    let path = dir.join("server-token");
    fs::write(&path, format!("{TOKEN}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    path
}

struct Serve {
    child: Child,
    port: u16,
    token_path: PathBuf,
    #[allow(dead_code)]
    log: Arc<Mutex<String>>,
}

impl Serve {
    fn start(t: &T) -> Self {
        let token = write_token(&t.tmp);
        let mut child = Command::new(zb_bin())
            .args([
                "--root",
                &t.root.display().to_string(),
                "serve",
                "--bind",
                "127.0.0.1",
                "--port",
                "0",
                "--token-file",
                &token.display().to_string(),
            ])
            .env("HOME", &t.home)
            .env("ZUBUG_DATA", "")
            .env("ZUBUG_CACHE", "")
            .env("USER", "tester")
            .current_dir(&t.tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn zb serve");
        let stderr = child.stderr.take().expect("serve stderr");
        let mut reader = BufReader::new(stderr);
        let mut seen = String::new();
        let mut port = None;
        for _ in 0..20 {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            seen.push_str(&line);
            if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                port = digits.parse::<u16>().ok();
                if port.is_some() {
                    break;
                }
            }
        }
        let port = port.unwrap_or_else(|| {
            panic!(
                "zb serve did not print a listening address; stderr so far: {}",
                seen
            )
        });
        let log = Arc::new(Mutex::new(seen));
        let drain_log = log.clone();
        std::thread::spawn(move || {
            let mut rest = String::new();
            let _ = reader.read_to_string(&mut rest);
            drain_log.lock().unwrap().push_str(&rest);
        });
        Serve {
            child,
            port,
            token_path: token,
            log,
        }
    }

    fn shutdown(mut self) {
        let status = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .expect("run kill");
        assert!(status.success(), "kill -TERM failed");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            assert!(Instant::now() < deadline, "serve did not exit after SIGTERM");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("response is not JSON ({}): {:?}", e, self.text()))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn session_cookie(&self) -> String {
        let header = self.header("set-cookie").expect("set-cookie header");
        header.split(';').next().unwrap().trim().to_string()
    }
}

fn http_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to serve");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n",
        method, path, port
    );
    for (name, value) in headers {
        head.push_str(&format!("{}: {}\r\n", name, value));
    }
    if let Some(body) = body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    if let Some(body) = body {
        stream.write_all(body).unwrap();
    }
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line).unwrap();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("bad status line: {:?}", status_line));
    let mut response_headers = vec![];
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').expect("response header");
        response_headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let length = response_headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut response_body = vec![0u8; length];
    reader.read_exact(&mut response_body).unwrap();
    HttpResponse {
        status,
        headers: response_headers,
        body: response_body,
    }
}

fn get(port: u16, path: &str, cookie: Option<&str>) -> HttpResponse {
    let mut headers = vec![];
    let cookie_header;
    if let Some(cookie) = cookie {
        cookie_header = format!("Cookie: {cookie}");
        headers.push(("Cookie", cookie_header.strip_prefix("Cookie: ").unwrap()));
    }
    http_request(port, "GET", path, &headers, None)
}

fn post_json(port: u16, path: &str, cookie: Option<&str>, value: &Value) -> HttpResponse {
    let mut headers = vec![("Content-Type", "application/json")];
    let cookie_value;
    if let Some(cookie) = cookie {
        cookie_value = cookie.to_string();
        headers.push(("Cookie", &cookie_value));
    }
    let body = value.to_string().into_bytes();
    http_request(port, "POST", path, &headers, Some(&body))
}

fn mcp(port: u16, token: &str, method: &str) -> HttpResponse {
    let auth = format!("Bearer {token}");
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {}})
        .to_string()
        .into_bytes();
    http_request(
        port,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json"), ("Authorization", &auth)],
        Some(&body),
    )
}

fn setup_session(port: u16) -> String {
    let resp = post_json(port, "/api/auth/setup", None, &json!({"password": PASSWORD}));
    assert_eq!(resp.status, 200, "setup: {}", resp.text());
    resp.session_cookie()
}

#[test]
fn api_data_requires_session_and_health_is_public() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);

    let health = get(server.port, "/api/health", None);
    assert_eq!(health.status, 200, "{}", health.text());
    assert_eq!(health.json()["ok"], json!(true));
    // Public liveness probe: no filesystem path disclosure.
    assert!(
        health.json().get("store_path").is_none(),
        "health must not leak store_path: {}",
        health.text()
    );
    assert!(
        !health.text().contains(&t.root.display().to_string()),
        "health must not leak the store root path: {}",
        health.text()
    );

    let me = get(server.port, "/api/auth/me", None);
    assert_eq!(me.status, 200);
    assert_eq!(me.json()["authenticated"], json!(false));
    assert_eq!(me.json()["credential_exists"], json!(false));
    assert_eq!(me.json()["needs_setup"], json!(true));

    for path in [
        "/api/stats",
        "/api/programs",
        "/api/findings",
        "/api/hunts",
        "/api/lanes",
        "/api/overview",
        "/api/events",
    ] {
        let resp = get(server.port, path, None);
        assert_eq!(resp.status, 401, "{} -> {}", path, resp.text());
        assert_eq!(resp.json()["error"], json!("unauthorized"));
    }

    // Static shell is public; guarded on a built frontend embed.
    let embed_index = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("web-dist")
        .join("index.html")
        .exists();
    let root = get(server.port, "/", None);
    if embed_index {
        assert_eq!(root.status, 200, "embedded SPA at /");
        let ctype = root.header("content-type").unwrap_or("");
        assert!(ctype.contains("text/html"), "{}", ctype);
        let spa = get(server.port, "/programs", None);
        assert_eq!(spa.status, 200, "SPA fallback for client routes");
        let asset = get(server.port, "/assets/missing.js", None);
        assert_eq!(asset.status, 404, "missing fingerprinted asset");
    } else {
        assert_eq!(root.status, 404, "empty embed 404s static routes");
    }

    // Reserved API/MCP/git prefixes never fall through to the SPA shell.
    for path in ["/mcp/", "/git", "/git/x/info/refs"] {
        let resp = get(server.port, path, None);
        assert_eq!(resp.status, 404, "{} -> {}", path, resp.text());
    }
}

#[test]
fn setup_login_data_logout_flow() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);

    let short = post_json(server.port, "/api/auth/setup", None, &json!({"password": "short"}));
    assert_eq!(short.status, 400, "{}", short.text());

    let setup = post_json(
        server.port,
        "/api/auth/setup",
        None,
        &json!({"password": PASSWORD}),
    );
    assert_eq!(setup.status, 200, "{}", setup.text());
    let cookie_header = setup.header("set-cookie").expect("set-cookie").to_string();
    assert!(cookie_header.contains("zb_session="), "{}", cookie_header);
    assert!(cookie_header.contains("HttpOnly"), "{}", cookie_header);
    assert!(cookie_header.contains("SameSite=Lax"), "{}", cookie_header);
    assert!(cookie_header.contains("Path=/"), "{}", cookie_header);
    assert!(cookie_header.contains("Max-Age=604800"), "{}", cookie_header);
    let cookie = setup.session_cookie();

    // Setup runs exactly once, with or without a session.
    let repeat = post_json(
        server.port,
        "/api/auth/setup",
        Some(&cookie),
        &json!({"password": PASSWORD}),
    );
    assert_eq!(repeat.status, 409, "{}", repeat.text());
    let repeat_anon = post_json(
        server.port,
        "/api/auth/setup",
        None,
        &json!({"password": PASSWORD}),
    );
    assert_eq!(repeat_anon.status, 409);

    let me = get(server.port, "/api/auth/me", Some(&cookie));
    assert_eq!(me.json()["authenticated"], json!(true));
    assert_eq!(me.json()["needs_setup"], json!(false));

    let stats = get(server.port, "/api/stats", Some(&cookie));
    assert_eq!(stats.status, 200, "{}", stats.text());
    assert!(stats.json().get("findings").is_some(), "{}", stats.text());

    for path in [
        "/api/programs",
        "/api/findings",
        "/api/hunts",
        "/api/overview",
        "/api/events",
    ] {
        let resp = get(server.port, path, Some(&cookie));
        assert_eq!(resp.status, 200, "{} -> {}", path, resp.text());
    }
    let lanes = get(server.port, "/api/lanes", Some(&cookie));
    assert_eq!(lanes.status, 200, "{}", lanes.text());
    assert!(lanes.json()["lanes"].is_array(), "{}", lanes.text());

    let logout = post_json(server.port, "/api/auth/logout", Some(&cookie), &json!({}));
    assert_eq!(logout.status, 200, "{}", logout.text());
    let clear = logout.header("set-cookie").expect("clear cookie").to_string();
    assert!(clear.contains("Max-Age=0"), "{}", clear);
    let revoked = get(server.port, "/api/stats", Some(&cookie));
    assert_eq!(revoked.status, 401, "logout revokes the session");

    let wrong = post_json(
        server.port,
        "/api/auth/login",
        None,
        &json!({"password": "definitely wrong"}),
    );
    assert_eq!(wrong.status, 401, "{}", wrong.text());
    assert_eq!(wrong.json()["error"], json!("invalid credentials"));

    let login = post_json(
        server.port,
        "/api/auth/login",
        None,
        &json!({"password": PASSWORD}),
    );
    assert_eq!(login.status, 200, "{}", login.text());
    let cookie2 = login.session_cookie();
    assert_ne!(cookie2, cookie);
    let stats2 = get(server.port, "/api/stats", Some(&cookie2));
    assert_eq!(stats2.status, 200);
}

#[test]
fn state_changing_posts_check_origin_against_host() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    setup_session(server.port);

    let body = json!({"password": PASSWORD}).to_string().into_bytes();
    let evil = http_request(
        server.port,
        "POST",
        "/api/auth/login",
        &[
            ("Content-Type", "application/json"),
            ("Origin", "http://evil.example:9999"),
        ],
        Some(&body),
    );
    assert_eq!(evil.status, 403, "{}", evil.text());

    let origin = format!("http://127.0.0.1:{}", server.port);
    let good = http_request(
        server.port,
        "POST",
        "/api/auth/login",
        &[("Content-Type", "application/json"), ("Origin", &origin)],
        Some(&body),
    );
    assert_eq!(good.status, 200, "{}", good.text());
}

#[test]
fn token_reset_rotates_bearer_and_rewrites_token_file() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let anon = post_json(server.port, "/api/settings/mcp-token", None, &json!({}));
    assert_eq!(anon.status, 401);

    let before = mcp(server.port, TOKEN, "initialize");
    assert_eq!(before.status, 200);

    // Reset also recreates a token file deleted at runtime.
    fs::remove_file(&server.token_path).unwrap();
    assert!(!server.token_path.exists());

    let reset = post_json(server.port, "/api/settings/mcp-token", Some(&cookie), &json!({}));
    assert_eq!(reset.status, 200, "{}", reset.text());
    let cache = reset.header("cache-control").unwrap_or("").to_string();
    assert!(cache.contains("no-store"), "{}", cache);
    let new_token = reset.json()["token"].as_str().expect("token field").to_string();
    assert_eq!(new_token.len(), 64, "32 random bytes hex");
    assert!(
        new_token.chars().all(|c| c.is_ascii_hexdigit()),
        "hex token: {}",
        new_token
    );

    let file_text = fs::read_to_string(&server.token_path).unwrap();
    assert_eq!(file_text.trim(), new_token);
    let mode = fs::metadata(&server.token_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "token file stays private");

    let old = mcp(server.port, TOKEN, "initialize");
    assert_eq!(old.status, 401, "old token fails immediately");
    let init = mcp(server.port, &new_token, "initialize");
    assert_eq!(init.status, 200, "{}", init.text());
    let list = mcp(server.port, &new_token, "tools/list");
    assert_eq!(list.status, 200);
    let list_body = list.json();
    let tools = list_body["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 89, "tool count unchanged");
}

#[test]
fn session_survives_restart_within_expiry() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let port = server.port;
    assert_eq!(get(port, "/api/stats", Some(&cookie)).status, 200);
    server.shutdown();

    let restarted = Serve::start(&t);
    let me = get(restarted.port, "/api/auth/me", Some(&cookie));
    assert_eq!(me.json()["authenticated"], json!(true));
    assert_eq!(get(restarted.port, "/api/stats", Some(&cookie)).status, 200);
}
