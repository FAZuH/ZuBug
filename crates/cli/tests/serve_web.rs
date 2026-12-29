mod common;
use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use common::*;
use serde_json::json;
use serde_json::Value;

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
        Self::start_with_env(t, &[])
    }

    fn start_with_env(t: &T, extra: &[(&str, &str)]) -> Self {
        let token = write_token(&t.tmp);
        let admin_token = write_admin_token(&t.tmp, 0o600);
        let mut cmd = Command::new(zb_bin());
        cmd.args([
            "--root",
            &t.root.display().to_string(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
            "--token-file",
            &token.display().to_string(),
            "--admin-token-file",
            &admin_token.display().to_string(),
        ]);
        isolate_zb_env(&mut cmd, &t.home);
        cmd.current_dir(&t.tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().expect("spawn zb serve");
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
            assert!(
                Instant::now() < deadline,
                "serve did not exit after SIGTERM"
            );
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

fn mcp_session_cache() -> &'static Mutex<std::collections::HashMap<(u16, String), String>> {
    static CACHE: std::sync::OnceLock<Mutex<std::collections::HashMap<(u16, String), String>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn mcp_cached_session(port: u16, token: &str) -> Option<String> {
    mcp_session_cache()
        .lock()
        .unwrap()
        .get(&(port, token.to_string()))
        .cloned()
}

fn mcp_store_session(port: u16, token: &str, resp: &HttpResponse) {
    if let Some(sid) = resp.header("mcp-session-id") {
        mcp_session_cache()
            .lock()
            .unwrap()
            .insert((port, token.to_string()), sid.to_string());
    }
}

fn mcp_raw(port: u16, token: &str, method: &str, session: Option<&str>) -> HttpResponse {
    let auth = format!("Bearer {token}");
    let params = if method == "initialize" {
        json!({"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}})
    } else {
        json!({})
    };
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        .to_string()
        .into_bytes();
    let mut headers = vec![
        ("Content-Type", "application/json"),
        ("Authorization", auth.as_str()),
    ];
    if let Some(sid) = session {
        headers.push(("Mcp-Session-Id", sid));
    }
    http_request(port, "POST", "/mcp", &headers, Some(&body))
}

fn mcp(port: u16, token: &str, method: &str) -> HttpResponse {
    if method != "initialize" && mcp_cached_session(port, token).is_none() {
        let init = mcp_raw(port, token, "initialize", None);
        mcp_store_session(port, token, &init);
    }
    let session = mcp_cached_session(port, token);
    let resp = mcp_raw(port, token, method, session.as_deref());
    if method == "initialize" {
        mcp_store_session(port, token, &resp);
    }
    resp
}

fn setup_session(port: u16) -> String {
    let resp = post_json(
        port,
        "/api/auth/setup",
        None,
        &json!({"password": PASSWORD}),
    );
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
        "/api/agents",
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

    let short = post_json(
        server.port,
        "/api/auth/setup",
        None,
        &json!({"password": "short"}),
    );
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
    assert!(
        cookie_header.contains("Max-Age=604800"),
        "{}",
        cookie_header
    );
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
    let removed = get(server.port, "/api/lanes", Some(&cookie));
    assert_eq!(removed.status, 404, "{}", removed.text());

    let logout = post_json(server.port, "/api/auth/logout", Some(&cookie), &json!({}));
    assert_eq!(logout.status, 200, "{}", logout.text());
    let clear = logout
        .header("set-cookie")
        .expect("clear cookie")
        .to_string();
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

    let reset = post_json(
        server.port,
        "/api/settings/mcp-token",
        Some(&cookie),
        &json!({}),
    );
    assert_eq!(reset.status, 200, "{}", reset.text());
    let cache = reset.header("cache-control").unwrap_or("").to_string();
    assert!(cache.contains("no-store"), "{}", cache);
    let new_token = reset.json()["token"]
        .as_str()
        .expect("token field")
        .to_string();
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
    let tools = list_body["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 21, "tool count unchanged");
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

#[test]
fn concurrent_token_resets_settle_to_the_token_file() {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;
    use std::sync::Barrier;
    use std::sync::Mutex;

    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let collected = Arc::new(Mutex::new(Vec::<String>::new()));
    let done = Arc::new(AtomicBool::new(false));
    let gate = Arc::new(Barrier::new(3));

    let mut validators = Vec::new();
    for _ in 0..2 {
        let collected = Arc::clone(&collected);
        let done = Arc::clone(&done);
        let port = server.port;
        validators.push(std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let token = collected
                    .lock()
                    .unwrap()
                    .last()
                    .cloned()
                    .unwrap_or_else(|| TOKEN.to_string());
                let _ = mcp(port, &token, "initialize");
                std::thread::sleep(Duration::from_millis(1));
            }
        }));
    }

    let mut resetters = Vec::new();
    for _ in 0..3 {
        let collected = Arc::clone(&collected);
        let gate = Arc::clone(&gate);
        let port = server.port;
        let cookie = cookie.clone();
        resetters.push(std::thread::spawn(move || {
            gate.wait();
            for _ in 0..10 {
                let resp = post_json(port, "/api/settings/mcp-token", Some(&cookie), &json!({}));
                assert_eq!(resp.status, 200, "reset: {}", resp.text());
                let token = resp.json()["token"].as_str().unwrap().to_string();
                collected.lock().unwrap().push(token);
            }
        }));
    }
    for h in resetters {
        h.join().expect("resetter thread");
    }
    done.store(true, Ordering::SeqCst);
    for h in validators {
        h.join().expect("validator thread");
    }

    // Post-join invariant: memory and file agree on exactly one token.
    let tokens = collected.lock().unwrap().clone();
    assert_eq!(tokens.len(), 30, "all resets returned a token");
    let file_token = fs::read_to_string(&server.token_path).unwrap();
    let file_token = file_token.trim();
    assert!(
        tokens.iter().any(|tok| tok == file_token),
        "token file holds a token some reset returned"
    );
    let final_resp = mcp(server.port, file_token, "initialize");
    assert_eq!(
        final_resp.status,
        200,
        "token in file validates after resets settle: {}",
        final_resp.text()
    );
    for tok in tokens.iter().filter(|tok| tok.as_str() != file_token) {
        let resp = mcp(server.port, tok, "initialize");
        assert_eq!(resp.status, 401, "superseded token must be rejected");
    }
    let initial = mcp(server.port, TOKEN, "initialize");
    assert_eq!(initial.status, 401, "pre-reset token must be rejected");
}

#[test]
fn session_logged_out_concurrently_never_validates_after() {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;

    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let done = Arc::new(AtomicBool::new(false));
    let mut validators = Vec::new();
    for _ in 0..3 {
        let done = Arc::clone(&done);
        let port = server.port;
        let cookie = cookie.clone();
        validators.push(std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let _ = get(port, "/api/stats", Some(&cookie));
                std::thread::sleep(Duration::from_millis(1));
            }
        }));
    }
    std::thread::sleep(Duration::from_millis(20));
    let logout = post_json(server.port, "/api/auth/logout", Some(&cookie), &json!({}));
    assert_eq!(logout.status, 200, "logout: {}", logout.text());
    done.store(true, Ordering::SeqCst);
    for h in validators {
        h.join().expect("validator thread");
    }

    // Post-join invariant: the logged-out session never validates again.
    let after = get(server.port, "/api/stats", Some(&cookie));
    assert_eq!(after.status, 401, "logged-out session must not validate");

    // A fresh login mints a different, valid session; the old stays dead.
    let login = post_json(
        server.port,
        "/api/auth/login",
        None,
        &json!({"password": PASSWORD}),
    );
    assert_eq!(login.status, 200, "login: {}", login.text());
    let cookie2 = login.session_cookie();
    assert_ne!(cookie2, cookie);
    let ok = get(server.port, "/api/stats", Some(&cookie2));
    assert_eq!(ok.status, 200, "fresh login session validates");
    let still_dead = get(server.port, "/api/stats", Some(&cookie));
    assert_eq!(still_dead.status, 401, "old session stays revoked");
}

#[test]
fn reset_stress_rounds_settle_to_the_token_file() {
    use std::sync::Barrier;
    use std::sync::Mutex;

    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let mut previous_file_token: Option<String> = None;

    for round in 0..30 {
        let gate = Arc::new(Barrier::new(3));
        let collected = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut workers = Vec::new();
        for _ in 0..3 {
            let gate = Arc::clone(&gate);
            let collected = Arc::clone(&collected);
            let port = server.port;
            let cookie = cookie.clone();
            workers.push(std::thread::spawn(move || {
                gate.wait();
                for _ in 0..4 {
                    let resp =
                        post_json(port, "/api/settings/mcp-token", Some(&cookie), &json!({}));
                    assert_eq!(resp.status, 200, "reset: {}", resp.text());
                    collected
                        .lock()
                        .unwrap()
                        .push(resp.json()["token"].as_str().unwrap().to_string());
                }
            }));
        }
        for h in workers {
            h.join().expect("resetter thread");
        }
        let file_token = fs::read_to_string(&server.token_path).unwrap();
        let file_token = file_token.trim().to_string();
        let resp = mcp(server.port, &file_token, "initialize");
        assert_eq!(
            resp.status, 200,
            "round {round}: token in file must validate after resets settle"
        );
        if let Some(prev) = &previous_file_token {
            if prev != &file_token {
                let old = mcp(server.port, prev, "initialize");
                assert_eq!(
                    old.status, 401,
                    "round {round}: previous round token must reject"
                );
            }
        }
        previous_file_token = Some(file_token);
    }
}

#[test]
fn resets_racing_mcp_traffic_never_5xx_and_settle() {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;
    use std::sync::Barrier;
    use std::sync::Mutex;

    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let done = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::<u16>::new()));
    let mut validators = Vec::new();
    for _ in 0..2 {
        let done = Arc::clone(&done);
        let seen = Arc::clone(&seen);
        let port = server.port;
        validators.push(std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let resp = mcp(port, TOKEN, "initialize");
                seen.lock().unwrap().push(resp.status);
                std::thread::sleep(Duration::from_millis(1));
            }
        }));
    }

    let gate = Arc::new(Barrier::new(3));
    let collected = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut resetters = Vec::new();
    for _ in 0..3 {
        let gate = Arc::clone(&gate);
        let collected = Arc::clone(&collected);
        let port = server.port;
        let cookie = cookie.clone();
        resetters.push(std::thread::spawn(move || {
            gate.wait();
            for _ in 0..8 {
                let resp = post_json(port, "/api/settings/mcp-token", Some(&cookie), &json!({}));
                assert_eq!(resp.status, 200, "reset: {}", resp.text());
                collected
                    .lock()
                    .unwrap()
                    .push(resp.json()["token"].as_str().unwrap().to_string());
            }
        }));
    }
    for h in resetters {
        h.join().expect("resetter thread");
    }
    done.store(true, Ordering::SeqCst);
    for h in validators {
        h.join().expect("validator thread");
    }

    let seen = seen.lock().unwrap();
    assert!(
        seen.iter().all(|s| *s < 500),
        "no 5xx observed during reset race, saw: {:?}",
        seen.iter().filter(|s| **s >= 500).collect::<Vec<_>>()
    );
    let file_token = fs::read_to_string(&server.token_path).unwrap();
    let file_token = file_token.trim().to_string();
    assert_eq!(
        mcp(server.port, &file_token, "initialize").status,
        200,
        "final token in file validates"
    );
    assert_eq!(
        mcp(server.port, TOKEN, "initialize").status,
        401,
        "pre-reset token rejected after settle"
    );
    for tok in collected.lock().unwrap().iter() {
        if tok != &file_token {
            assert_eq!(
                mcp(server.port, tok, "initialize").status,
                401,
                "superseded token rejected after settle"
            );
        }
    }
}

#[test]
fn resets_do_not_disturb_sessions() {
    use std::sync::Barrier;
    use std::sync::Mutex;

    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let gate = Arc::new(Barrier::new(3));
    let minted = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut workers = Vec::new();
    for _ in 0..2 {
        let gate = Arc::clone(&gate);
        let port = server.port;
        let cookie = cookie.clone();
        workers.push(std::thread::spawn(move || {
            gate.wait();
            for _ in 0..6 {
                let resp = post_json(port, "/api/settings/mcp-token", Some(&cookie), &json!({}));
                assert_eq!(resp.status, 200, "reset: {}", resp.text());
            }
        }));
    }
    {
        let gate = Arc::clone(&gate);
        let minted = Arc::clone(&minted);
        let port = server.port;
        workers.push(std::thread::spawn(move || {
            gate.wait();
            for _ in 0..10 {
                let login = post_json(
                    port,
                    "/api/auth/login",
                    None,
                    &json!({"password": PASSWORD}),
                );
                assert_eq!(login.status, 200, "login: {}", login.text());
                minted.lock().unwrap().push(login.session_cookie());
            }
        }));
    }
    for h in workers {
        h.join().expect("worker thread");
    }

    assert_eq!(
        get(server.port, "/api/stats", Some(&cookie)).status,
        200,
        "pre-race session still validates after resets"
    );
    for minted_cookie in minted.lock().unwrap().iter() {
        assert_eq!(
            get(server.port, "/api/stats", Some(minted_cookie)).status,
            200,
            "session minted during resets still validates"
        );
    }
    let file_token = fs::read_to_string(&server.token_path).unwrap();
    let file_token = file_token.trim().to_string();
    assert_eq!(
        mcp(server.port, &file_token, "initialize").status,
        200,
        "final token in file validates"
    );
    assert_eq!(
        mcp(server.port, TOKEN, "initialize").status,
        401,
        "pre-reset token rejected after settle"
    );
    let logout = post_json(server.port, "/api/auth/logout", Some(&cookie), &json!({}));
    assert_eq!(logout.status, 200, "logout: {}", logout.text());
    assert_eq!(
        get(server.port, "/api/stats", Some(&cookie)).status,
        401,
        "logged-out session stays dead after resets"
    );
}

#[test]
fn resets_with_token_file_deleter_stay_consistent() {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;
    use std::sync::Barrier;
    use std::sync::Mutex;

    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let done = Arc::new(AtomicBool::new(false));
    let deleter = {
        let done = Arc::clone(&done);
        let token_path = server.token_path.clone();
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let _ = fs::remove_file(&token_path);
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };

    let gate = Arc::new(Barrier::new(3));
    let collected = Arc::new(Mutex::new(Vec::<String>::new()));
    let statuses = Arc::new(Mutex::new(Vec::<u16>::new()));
    let mut resetters = Vec::new();
    for _ in 0..3 {
        let gate = Arc::clone(&gate);
        let collected = Arc::clone(&collected);
        let statuses = Arc::clone(&statuses);
        let port = server.port;
        let cookie = cookie.clone();
        resetters.push(std::thread::spawn(move || {
            gate.wait();
            for _ in 0..10 {
                let resp = post_json(port, "/api/settings/mcp-token", Some(&cookie), &json!({}));
                statuses.lock().unwrap().push(resp.status);
                if resp.status == 200 {
                    collected
                        .lock()
                        .unwrap()
                        .push(resp.json()["token"].as_str().unwrap().to_string());
                }
            }
        }));
    }
    for h in resetters {
        h.join().expect("resetter thread");
    }
    done.store(true, Ordering::SeqCst);
    deleter.join().expect("deleter thread");

    // Forbidden state: a token file that exists but does not match the
    // validating token. Both remaining classes are consistent outcomes;
    // report which one occurred.
    if server.token_path.exists() {
        let file_token = fs::read_to_string(&server.token_path).unwrap();
        let file_token = file_token.trim().to_string();
        let validating = mcp(server.port, &file_token, "initialize").status == 200;
        eprintln!(
            "deleter outcome class: file exists, file_token_validates={validating}, reset_statuses={:?}",
            statuses.lock().unwrap()
        );
        assert!(
            validating,
            "existing token file must be the validating token"
        );
        for tok in collected.lock().unwrap().iter() {
            if tok != &file_token {
                assert_eq!(
                    mcp(server.port, tok, "initialize").status,
                    401,
                    "superseded token rejected (file present)"
                );
            }
        }
    } else {
        let mut still_validating = Vec::new();
        for tok in collected.lock().unwrap().iter() {
            if mcp(server.port, tok, "initialize").status == 200 {
                still_validating.push(tok.clone());
            }
        }
        eprintln!(
            "deleter outcome class: file absent at post-join, still_validating_count={}, reset_statuses={:?}",
            still_validating.len(),
            statuses.lock().unwrap()
        );
        assert!(
            still_validating.len() <= 1,
            "at most the memory-current token may validate when the file is absent"
        );
    }
}

#[test]
fn api_version_is_public_and_matches_core_constants() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);

    let resp = get(server.port, "/api/version", None);
    assert_eq!(resp.status, 200, "{}", resp.text());
    let body = resp.json();
    assert_eq!(body["api_version"], json!(zb_core::API_VERSION), "{}", body);
    assert_eq!(body["protocol_version"], json!(1), "{}", body);
    assert_eq!(body["min_protocol"], json!(1), "{}", body);
    assert_eq!(body["max_protocol"], json!(1), "{}", body);
}

#[test]
fn api_health_gains_version_fields_additively() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);

    let resp = get(server.port, "/api/health", None);
    assert_eq!(resp.status, 200, "{}", resp.text());
    let body = resp.json();
    // Old fields intact.
    assert_eq!(body["ok"], json!(true), "{}", body);
    assert!(
        body.get("store_mode").is_some_and(|v| v.is_string()),
        "{}",
        body
    );
    // New additive fields.
    assert_eq!(body["api_version"], json!(zb_core::API_VERSION), "{}", body);
    assert_eq!(body["protocol_version"], json!(1), "{}", body);
    assert_eq!(body["min_protocol"], json!(1), "{}", body);
    assert_eq!(body["max_protocol"], json!(1), "{}", body);
    // Public endpoint must never leak store paths.
    let obj = body.as_object().expect("health object");
    assert!(!obj.contains_key("store_path"), "{}", body);
    assert!(!obj.contains_key("db_path"), "{}", body);
}

#[test]
fn http_mcp_legacy_initialize_without_zb_api_is_rejected() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);

    let auth = format!("Bearer {TOKEN}");
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        .to_string()
        .into_bytes();
    let resp = http_request(
        server.port,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth),
        ],
        Some(&body),
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    let value = resp.json();
    let msg = value["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("expected JSON-RPC error, got {}", value));
    assert!(msg.contains("client protocol 0"), "{}", msg);
    assert!(msg.contains("server protocol 1"), "{}", msg);
    assert!(
        msg.contains(&format!("api {}", zb_core::API_VERSION)),
        "{}",
        msg
    );
    assert!(msg.contains("[1, 1]"), "{}", msg);
    // A rejected initialize issues no session.
    assert!(
        resp.header("mcp-session-id").is_none(),
        "rejected initialize must not issue a session"
    );

    // Nothing dispatches after the rejection: a follow-up tools/list
    // without a session is refused at the gate, not served.
    let list_body = json!({"jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {}})
        .to_string()
        .into_bytes();
    let gated = http_request(
        server.port,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth),
        ],
        Some(&list_body),
    );
    assert_eq!(gated.status, 200, "{}", gated.text());
    let gated_value = gated.json();
    assert_eq!(
        gated_value["error"]["code"],
        json!(-32602),
        "{}",
        gated_value
    );
    let gated_msg = gated_value["error"]["message"]
        .as_str()
        .expect("gate message");
    assert!(gated_msg.contains("negotiation required"), "{}", gated_msg);
    assert!(gated_msg.contains("Mcp-Session-Id"), "{}", gated_msg);
    assert!(
        gated_value.get("result").is_none(),
        "nothing dispatched: {}",
        gated_value
    );

    // Matching initialize still succeeds and advertises zb_api.
    let ok = mcp(server.port, TOKEN, "initialize");
    assert_eq!(ok.status, 200, "{}", ok.text());
    let value = ok.json();
    assert!(value.get("error").is_none(), "{}", value);
    assert_eq!(
        value["result"]["capabilities"]["zb_api"]["protocol"],
        json!(1),
        "{}",
        value
    );
    assert_eq!(
        value["result"]["capabilities"]["zb_api"]["api"],
        json!(zb_core::API_VERSION),
        "{}",
        value
    );
    assert_eq!(
        value["result"]["serverInfo"]["version"],
        json!(zb_core::API_VERSION),
        "{}",
        value
    );
    assert!(
        ok.header("mcp-session-id").is_some(),
        "accepted initialize issues a session"
    );
}

#[test]
fn api_agents_lists_presence_and_flips_stale_to_offline() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    // A hunter reports presence through the CLI the agent_status tool runs.
    t.zb_ok(&[
        "agent",
        "status",
        "--agent",
        "hunter-a",
        "--machine",
        "machine-a",
        "--session",
        "session-a",
        "--project",
        "project-a",
        "--state",
        "busy",
        "--json",
    ]);

    let resp = get(server.port, "/api/agents", Some(&cookie));
    assert_eq!(resp.status, 200, "{}", resp.text());
    let body = resp.json();
    let agents = body["agents"].as_array().expect("agents array").clone();
    assert_eq!(body["count"], json!(agents.len()));
    let hunter = agents
        .iter()
        .find(|a| a["agent"] == json!("hunter-a"))
        .unwrap_or_else(|| panic!("hunter-a missing from /api/agents: {}", body));
    assert_eq!(hunter["state"], json!("busy"));
    assert_eq!(hunter["machine"], json!("machine-a"));
    assert_eq!(hunter["project"], json!("project-a"));

    // An old report is stale: the read projects offline, the stored row
    // is untouched (a later report from the agent revives it).
    let stored: String = t
        .db()
        .query_row(
            "SELECT data FROM agent_presence WHERE agent = 'hunter-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let mut record: Value = serde_json::from_str(&stored).unwrap();
    record["last_seen"] = json!("2000-01-01T00:00:00Z");
    t.db()
        .execute(
            "UPDATE agent_presence SET data = ?1 WHERE agent = 'hunter-a'",
            [record.to_string()],
        )
        .unwrap();
    let resp = get(server.port, "/api/agents", Some(&cookie));
    assert_eq!(resp.status, 200, "{}", resp.text());
    let body = resp.json();
    let hunter = body["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == json!("hunter-a"))
        .cloned()
        .unwrap();
    assert_eq!(hunter["state"], json!("offline"), "{}", hunter);
    let stored_after: String = t
        .db()
        .query_row(
            "SELECT data FROM agent_presence WHERE agent = 'hunter-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        stored_after,
        record.to_string(),
        "the read never rewrites the row"
    );
}

#[test]
fn api_agents_tolerates_a_corrupt_presence_row() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&[
        "agent",
        "status",
        "--agent",
        "hunter-a",
        "--machine",
        "machine-a",
        "--state",
        "busy",
    ]);
    t.db()
        .execute(
            "INSERT INTO agent_presence (agent, data) VALUES ('broken', 'not-json')",
            [],
        )
        .unwrap();

    let resp = get(server.port, "/api/agents", Some(&cookie));
    assert_eq!(resp.status, 200, "{}", resp.text());
    let body = resp.json();
    let agents = body["agents"].as_array().expect("agents array");
    assert_eq!(body["count"], json!(agents.len()));
    assert!(
        agents.iter().any(|a| a["agent"] == json!("hunter-a")),
        "a corrupt row must not hide the good ones: {}",
        body
    );
    let broken = agents
        .iter()
        .find(|a| a["_raw"] == json!("not-json"))
        .unwrap_or_else(|| panic!("the bad row is reported, not fatal: {}", body));
    assert_eq!(broken["state"], json!("offline"), "{}", broken);
    assert_eq!(
        broken["agent"],
        json!("broken"),
        "the primary key names a corrupt row: {}",
        broken
    );
}

// ---- agent control (#225) ----

fn control_post(port: u16, agent: &str, cookie: Option<&str>, body: &Value) -> HttpResponse {
    post_json(
        port,
        &format!("/api/agents/{}/control", agent),
        cookie,
        body,
    )
}

fn count_rows(t: &T, sql: &str) -> i64 {
    t.db().query_row(sql, [], |row| row.get(0)).unwrap()
}

fn agent_row(port: u16, cookie: &str, agent: &str) -> Value {
    let resp = get(port, "/api/agents", Some(cookie));
    assert_eq!(resp.status, 200, "{}", resp.text());
    let body = resp.json();
    body["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == json!(agent))
        .cloned()
        .unwrap_or_else(|| panic!("agent {} missing from /api/agents: {}", agent, body))
}

fn control_event(t: &T, seq: i64) -> (String, Value) {
    let (kind, payload): (String, String) = t
        .db()
        .query_row(
            "SELECT kind, payload FROM agent_events WHERE seq = ?1",
            [seq],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    (kind, serde_json::from_str(&payload).unwrap())
}

#[test]
fn api_agent_control_requires_session_and_validates_input() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&[
        "agent",
        "status",
        "--agent",
        "hunter-a",
        "--machine",
        "machine-a",
        "--state",
        "busy",
    ]);

    let anon = control_post(
        server.port,
        "hunter-a",
        None,
        &json!({"action": "pause", "command_id": "cmd-anon"}),
    );
    assert_eq!(anon.status, 401, "{}", anon.text());

    let unknown_agent = control_post(
        server.port,
        "nobody",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-1"}),
    );
    assert_eq!(unknown_agent.status, 404, "{}", unknown_agent.text());
    assert_eq!(unknown_agent.json()["error"], json!("agent not found"));

    let unknown_action = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "explode", "command_id": "cmd-2"}),
    );
    assert_eq!(unknown_action.status, 400, "{}", unknown_action.text());
    assert_eq!(unknown_action.json()["error"], json!("invalid action"));

    let no_command = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause"}),
    );
    assert_eq!(no_command.status, 400, "{}", no_command.text());
    assert_eq!(no_command.json()["error"], json!("command_id is required"));

    let empty_message = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "message", "command_id": "cmd-3"}),
    );
    assert_eq!(empty_message.status, 400, "{}", empty_message.text());

    let removed_action = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "focus_lane", "command_id": "cmd-4", "lane": "hunt1/video"}),
    );
    assert_eq!(removed_action.status, 400, "{}", removed_action.text());

    let bad_json = http_request(
        server.port,
        "POST",
        "/api/agents/hunter-a/control",
        &[("Content-Type", "application/json"), ("Cookie", &cookie)],
        Some(b"not json"),
    );
    assert_eq!(bad_json.status, 400, "{}", bad_json.text());

    // The control route is POST-only.
    let wrong_method = get(server.port, "/api/agents/hunter-a/control", Some(&cookie));
    assert_eq!(wrong_method.status, 405, "{}", wrong_method.text());
    assert_eq!(wrong_method.header("allow"), Some("POST"));

    // A present Origin must match the Host for a state-changing post.
    let cross_origin = http_request(
        server.port,
        "POST",
        "/api/agents/hunter-a/control",
        &[
            ("Content-Type", "application/json"),
            ("Cookie", &cookie),
            ("Origin", "http://evil.example"),
        ],
        Some(br#"{"action":"pause","command_id":"cmd-5"}"#),
    );
    assert_eq!(cross_origin.status, 403, "{}", cross_origin.text());

    // No rejected call queued an event or wrote an audit row.
    assert_eq!(count_rows(&t, "SELECT COUNT(*) FROM agent_events"), 0);
    assert_eq!(
        count_rows(&t, "SELECT COUNT(*) FROM agent_control_audit"),
        0
    );
}

#[test]
fn api_agent_control_queues_events_audits_and_marks_presence() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&[
        "agent",
        "status",
        "--agent",
        "hunter-a",
        "--machine",
        "machine-a",
        "--state",
        "busy",
    ]);
    let seen_before = agent_row(server.port, &cookie, "hunter-a")["last_seen"].clone();

    // pause: presence paused, notice queued, audited.
    let pause = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-pause"}),
    );
    assert_eq!(pause.status, 200, "{}", pause.text());
    let pause_body = pause.json();
    assert_eq!(pause_body["ok"], json!(true));
    assert_eq!(pause_body["deduplicated"], json!(false));
    assert_eq!(pause_body["action"], json!("pause"));
    let pause_seq = pause_body["event_seq"].as_i64().expect("pause event_seq");

    let hunter = agent_row(server.port, &cookie, "hunter-a");
    assert_eq!(hunter["state"], json!("paused"), "{}", hunter);

    let (kind, payload) = control_event(&t, pause_seq);
    assert_eq!(kind, "control");
    assert_eq!(payload["action"], json!("pause"));
    assert_eq!(payload["command_id"], json!("cmd-pause"));

    // The command really is on the addressed poll channel, not just in a row.
    let polled = t.zb_ok(&["agent", "events", "--agent", "hunter-a", "--json"]);
    let page: Value = serde_json::from_str(&polled).unwrap();
    let polled_event = page["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["seq"] == json!(pause_seq))
        .unwrap_or_else(|| panic!("control event {} not polled: {}", pause_seq, page));
    assert_eq!(polled_event["kind"], json!("control"));
    assert_eq!(polled_event["payload"]["action"], json!("pause"));

    // A control command never refreshes last_seen: an offline agent stays so.
    assert_eq!(
        agent_row(server.port, &cookie, "hunter-a")["last_seen"],
        seen_before,
        "control must not stamp last_seen"
    );

    let audit: (String, String, i64) = t
        .db()
        .query_row(
            "SELECT agent, action, event_seq FROM agent_control_audit WHERE command_id = 'cmd-pause'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        audit,
        ("hunter-a".to_string(), "pause".to_string(), pause_seq)
    );

    // resume: back to the state reported before the pause.
    let resume = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "resume", "command_id": "cmd-resume"}),
    );
    assert_eq!(resume.status, 200, "{}", resume.text());
    assert_eq!(
        agent_row(server.port, &cookie, "hunter-a")["state"],
        json!("busy")
    );

    // stop: notice queued and the presence marked stopped (paused + stamp).
    let stop = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "stop", "command_id": "cmd-stop"}),
    );
    assert_eq!(stop.status, 200, "{}", stop.text());
    let stop_seq = stop.json()["event_seq"].as_i64().expect("stop event_seq");
    let (_, stop_payload) = control_event(&t, stop_seq);
    assert_eq!(stop_payload["action"], json!("stop"));
    let stopped = agent_row(server.port, &cookie, "hunter-a");
    assert_eq!(stopped["state"], json!("paused"), "{}", stopped);
    assert_eq!(stopped["last_control"]["action"], json!("stop"));
    assert!(stopped["stopped_at"].is_string(), "{}", stopped);
}

#[test]
fn api_agent_control_message_carries_its_text() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&["agent", "status", "--agent", "hunter-a", "--state", "idle"]);

    let message = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "message", "command_id": "cmd-msg", "text": "  tighten the PoC  "}),
    );
    assert_eq!(message.status, 200, "{}", message.text());
    let msg_seq = message.json()["event_seq"]
        .as_i64()
        .expect("message event_seq");
    let (kind, payload) = control_event(&t, msg_seq);
    assert_eq!(kind, "control");
    assert_eq!(payload["action"], json!("message"));
    assert_eq!(payload["text"], json!("tighten the PoC"));
    assert_eq!(
        agent_row(server.port, &cookie, "hunter-a")["state"],
        json!("idle"),
        "a message never changes the reported state"
    );

    assert_eq!(
        count_rows(&t, "SELECT COUNT(*) FROM agent_control_audit"),
        1,
        "every accepted command is audited"
    );
}

#[test]
fn api_agent_control_applies_each_command_id_once() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&["agent", "status", "--agent", "hunter-a", "--state", "busy"]);

    let first = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-once"}),
    );
    assert_eq!(first.status, 200, "{}", first.text());
    let first_seq = first.json()["event_seq"].as_i64().expect("first event_seq");

    let second = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-once"}),
    );
    assert_eq!(second.status, 200, "{}", second.text());
    let second_body = second.json();
    assert_eq!(second_body["deduplicated"], json!(true));
    assert_eq!(second_body["event_seq"], json!(first_seq));

    assert_eq!(count_rows(&t, "SELECT COUNT(*) FROM agent_events"), 1);
    assert_eq!(
        count_rows(&t, "SELECT COUNT(*) FROM agent_control_audit"),
        1
    );

    // A replayed command id is the original command, even with another action.
    let replay = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "resume", "command_id": "cmd-once"}),
    );
    assert_eq!(replay.status, 200, "{}", replay.text());
    assert_eq!(replay.json()["deduplicated"], json!(true));
    assert_eq!(
        agent_row(server.port, &cookie, "hunter-a")["state"],
        json!("paused"),
        "a replayed command must not apply the new action"
    );
    assert_eq!(count_rows(&t, "SELECT COUNT(*) FROM agent_events"), 1);
}
#[test]
fn api_agent_control_resume_respects_a_newer_heartbeat_and_clears_stop() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&["agent", "status", "--agent", "hunter-a", "--state", "idle"]);

    // pause remembers idle
    let pause = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-pause"}),
    );
    assert_eq!(pause.status, 200, "{}", pause.text());
    assert_eq!(
        agent_row(server.port, &cookie, "hunter-a")["paused_from"],
        json!("idle")
    );

    // A heartbeat reports busy while still paused: resume keeps the
    // heartbeat state and drops the stale pre-pause restore.
    t.zb_ok(&["agent", "status", "--agent", "hunter-a", "--state", "busy"]);
    let resume = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "resume", "command_id": "cmd-resume-1"}),
    );
    assert_eq!(resume.status, 200, "{}", resume.text());
    let row = agent_row(server.port, &cookie, "hunter-a");
    assert_eq!(row["state"], json!("busy"), "{}", row);
    assert!(row.get("paused_from").is_none(), "{}", row);
    assert_eq!(row["last_control"]["action"], json!("resume"), "{}", row);

    // stop stamps stopped_at; resume clears it and restores the pre-stop state.
    let stop = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "stop", "command_id": "cmd-stop"}),
    );
    assert_eq!(stop.status, 200, "{}", stop.text());
    assert!(agent_row(server.port, &cookie, "hunter-a")["stopped_at"].is_string());
    let resume = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "resume", "command_id": "cmd-resume-2"}),
    );
    assert_eq!(resume.status, 200, "{}", resume.text());
    let row = agent_row(server.port, &cookie, "hunter-a");
    assert_eq!(row["state"], json!("busy"), "{}", row);
    assert!(
        row.get("stopped_at").is_none(),
        "resume clears the stop stamp: {}",
        row
    );
    assert!(row.get("paused_from").is_none(), "{}", row);
}

#[test]
fn api_agent_control_rebuilds_a_duplicate_from_an_existing_event() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&["agent", "status", "--agent", "hunter-a", "--state", "busy"]);

    let first = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-dup"}),
    );
    assert_eq!(first.status, 200, "{}", first.text());
    let event_seq = first.json()["event_seq"].as_i64().unwrap();

    // Simulate an event queued without its audit row: the next attempt must
    // replay it, not fail or queue a second event.
    t.db()
        .execute("DELETE FROM agent_control_audit", [])
        .unwrap();
    let replay = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-dup"}),
    );
    assert_eq!(replay.status, 200, "{}", replay.text());
    let body = replay.json();
    assert_eq!(body["deduplicated"], json!(true));
    assert_eq!(body["event_seq"], json!(event_seq));
    assert_eq!(count_rows(&t, "SELECT COUNT(*) FROM agent_events"), 1);
}

#[test]
fn api_agent_control_refuses_a_corrupt_presence_row() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&["agent", "status", "--agent", "hunter-a", "--state", "busy"]);
    t.db()
        .execute(
            "UPDATE agent_presence SET data = 'not-json' WHERE agent = 'hunter-a'",
            [],
        )
        .unwrap();

    let resp = control_post(
        server.port,
        "hunter-a",
        Some(&cookie),
        &json!({"action": "pause", "command_id": "cmd-corrupt"}),
    );
    assert_eq!(resp.status, 409, "{}", resp.text());
    assert!(
        resp.json()["error"].as_str().unwrap().contains("corrupt"),
        "{}",
        resp.text()
    );
    // Refused, not overwritten, and the whole transaction rolled back.
    let stored: String = t
        .db()
        .query_row(
            "SELECT data FROM agent_presence WHERE agent = 'hunter-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, "not-json");
    assert_eq!(count_rows(&t, "SELECT COUNT(*) FROM agent_events"), 0);
    assert_eq!(
        count_rows(&t, "SELECT COUNT(*) FROM agent_control_audit"),
        0
    );
}

#[test]
fn api_agent_control_concurrent_identical_posts_apply_once() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    t.zb_ok(&["agent", "status", "--agent", "hunter-a", "--state", "busy"]);
    let port = server.port;
    let body = json!({"action": "pause", "command_id": "cmd-race"});
    let (first, second) = std::thread::scope(|scope| {
        let a = scope.spawn(|| control_post(port, "hunter-a", Some(&cookie), &body));
        let b = scope.spawn(|| control_post(port, "hunter-a", Some(&cookie), &body));
        (a.join().unwrap(), b.join().unwrap())
    });
    for resp in [&first, &second] {
        assert_eq!(resp.status, 200, "{}", resp.text());
        assert_eq!(resp.json()["command_id"], json!("cmd-race"));
    }
    assert_eq!(
        first.json()["event_seq"],
        second.json()["event_seq"],
        "both attempts report the one queued event"
    );
    assert_eq!(count_rows(&t, "SELECT COUNT(*) FROM agent_events"), 1);
    assert_eq!(
        count_rows(&t, "SELECT COUNT(*) FROM agent_control_audit"),
        1
    );
}

#[test]
fn mcp_tool_child_inherits_config_dir_env_override() {
    let t = T::new();
    t.init();
    let config_dir = t.tmp.join("relocated-config/zubug");
    let config_dir_s = config_dir.display().to_string();
    let server = Serve::start_with_env(&t, &[("ZUBUG_CONFIG_DIR", &config_dir_s)]);
    let init = mcp(server.port, TOKEN, "initialize");
    assert_eq!(init.status, 200, "{}", init.text());
    let sid = init.header("mcp-session-id").expect("session").to_string();
    let auth = format!("Bearer {TOKEN}");
    let body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "get_auth_status", "arguments": {}}
    })
    .to_string()
    .into_bytes();
    let resp = http_request(
        server.port,
        "POST",
        "/mcp?toolsets=admin",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", auth.as_str()),
            ("Mcp-Session-Id", sid.as_str()),
        ],
        Some(&body),
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    let payload = resp.json();
    let text = payload["result"]["content"][0]["text"]
        .as_str()
        .expect("tool text");
    let tool_result: Value =
        serde_json::from_str(text).unwrap_or_else(|e| panic!("tool text not JSON ({e}): {text}"));
    let expected = config_dir.join("credentials.json").display().to_string();
    assert_eq!(tool_result["credentials_file"], json!(expected));
}

#[test]
fn fresh_web_data_dir_is_created_private_for_auth_and_snapshot() {
    let t = T::new();
    t.init();
    let web_data = t.tmp.join("relocated-web-data");
    assert!(!web_data.exists(), "web state dir must start absent");
    let web_data_s = web_data.display().to_string();
    let server = Serve::start_with_env(
        &t,
        &[
            ("ZUBUG_WEB_DATA_DIR", web_data_s.as_str()),
            ("ZUBUG_FORCE_SNAPSHOT", "1"),
        ],
    );
    let dir_mode = fs::metadata(&web_data).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700, "web state dir must be private");
    let auth_db = web_data.join("auth.db");
    assert!(
        auth_db.is_file(),
        "auth.db missing at {}",
        auth_db.display()
    );
    let auth_mode = fs::metadata(&auth_db).unwrap().permissions().mode() & 0o777;
    assert_eq!(auth_mode, 0o600, "auth.db must be private");
    assert!(
        web_data.join("snapshot.db").is_file(),
        "forced snapshot must live under the web state dir"
    );
    server.shutdown();
}

#[test]
fn fresh_nested_web_data_dir_tree_is_private_at_creation() {
    let t = T::new();
    t.init();
    let parent = t.tmp.join("relocated");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    let web_data = parent.join("nested/web-data");
    assert!(!web_data.exists(), "web state dir must start absent");
    let web_data_s = web_data.display().to_string();
    let server = Serve::start_with_env(&t, &[("ZUBUG_WEB_DATA_DIR", web_data_s.as_str())]);
    let parent_mode = fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        parent_mode, 0o755,
        "existing ancestor mode must be preserved"
    );
    let nested_mode = fs::metadata(parent.join("nested"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        nested_mode, 0o700,
        "fresh intermediate web data dir must be private at creation"
    );
    let dir_mode = fs::metadata(&web_data).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700, "web state dir must be private");
    assert!(
        web_data.join("auth.db").is_file(),
        "auth.db must be created under the fresh web data dir"
    );
    server.shutdown();
}

#[test]
fn existing_web_data_dir_mode_is_preserved() {
    let t = T::new();
    t.init();
    let web_data = t.tmp.join("existing-web-data");
    fs::create_dir(&web_data).unwrap();
    fs::set_permissions(&web_data, fs::Permissions::from_mode(0o755)).unwrap();
    let web_data_s = web_data.display().to_string();
    let server = Serve::start_with_env(&t, &[("ZUBUG_WEB_DATA_DIR", web_data_s.as_str())]);
    let dir_mode = fs::metadata(&web_data).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        dir_mode, 0o755,
        "existing web data dir mode must be preserved"
    );
    assert!(
        web_data.join("auth.db").is_file(),
        "auth.db must be created under the existing override dir"
    );
    server.shutdown();
}

#[test]
fn default_store_root_mode_is_unchanged_by_serve() {
    let t = T::new();
    t.init();
    fs::set_permissions(&t.root, fs::Permissions::from_mode(0o750)).unwrap();
    let server = Serve::start(&t);
    let root_mode = fs::metadata(&t.root).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        root_mode, 0o750,
        "serve without ZUBUG_WEB_DATA_DIR must not chmod the store root"
    );
    assert!(
        t.root.join("auth.db").is_file(),
        "auth.db defaults to the store root"
    );
    server.shutdown();
}

// ---- list filters, server-side sorts and /api/values ----

fn seed_program(t: &T, reference: &str, data: &Value) {
    let path = t.root.join("programs").join(reference).join("program.json");
    t.write_json(&path, data);
}

fn seed_finding(t: &T, reference: &str, data: &Value) {
    let path = t.root.join("findings").join(reference);
    t.write_json(&path, data);
}

fn seed_hunt(t: &T, name: &str, data: &Value) {
    let path = t.root.join("hunts").join(name).join("hunt.json");
    t.write_json(&path, data);
}

fn seed_event(t: &T, program: &str, data: &Value) {
    let path = t.root.join("programs").join(program).join("events.jsonl");
    t.write_json(&path, data);
}

fn json_items(v: &Value, key: &str, field: &str) -> Vec<String> {
    v[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is not an array: {v}"))
        .iter()
        .map(|item| match &item[field] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .collect()
}

#[test]
fn api_programs_multi_state_sort_and_values() {
    let t = T::new();
    t.init();
    seed_program(
        &t,
        "hackerone/alpha",
        &json!({"name": "Alpha Prime", "state": "open", "tags": ["web", "api"],
                "scope": [{"asset": "a"}, {"asset": "b"}], "offers_bounties": true}),
    );
    seed_program(
        &t,
        "bugcrowd/beta",
        &json!({"name": "Beta", "state": "paused", "tags": ["web"],
                "scope": [], "offers_bounties": false}),
    );
    seed_program(
        &t,
        "hackerone/gamma",
        &json!({"name": "Gamma", "state": "open", "tags": [],
                "scope": [{"asset": "a"}, {"asset": "b"}, {"asset": "c"}, {"asset": "d"}, {"asset": "e"}]}),
    );
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let get_json = |path: &str| get(server.port, path, Some(&cookie));

    let open = get_json("/api/programs?state=open").json();
    assert_eq!(open["total"], json!(2), "{open}");
    let repeated = get_json("/api/programs?state=open&state=paused").json();
    assert_eq!(repeated["total"], json!(3), "{repeated}");
    let comma = get_json("/api/programs?state=open,paused").json();
    assert_eq!(comma["total"], json!(3), "{comma}");
    assert_eq!(
        get_json("/api/programs?state=bogus").status,
        400,
        "invalid state is rejected like invalid severity"
    );
    // Legacy single-value filters keep working.
    assert_eq!(
        get_json("/api/programs?platform=bugcrowd").json()["total"],
        json!(1)
    );
    assert_eq!(get_json("/api/programs?tag=web").json()["total"], json!(2));

    let by_name = get_json("/api/programs?sort=name&dir=desc").json();
    assert_eq!(
        json_items(&by_name, "programs", "name"),
        ["Gamma", "Beta", "Alpha Prime"]
    );
    let by_scope = get_json("/api/programs?sort=scope_count&dir=desc").json();
    assert_eq!(
        json_items(&by_scope, "programs", "handle"),
        ["gamma", "alpha", "beta"]
    );
    assert_eq!(get_json("/api/programs?sort=data").status, 400);
    assert_eq!(get_json("/api/programs?sort=name&dir=sideways").status, 400);

    let platforms = get_json("/api/values?field=platforms").json();
    assert_eq!(platforms["values"], json!(["bugcrowd", "hackerone"]));
    let platforms_q = get_json("/api/values?field=platforms&q=HACK").json();
    assert_eq!(platforms_q["values"], json!(["hackerone"]));
    let tags = get_json("/api/values?field=tags").json();
    assert_eq!(tags["values"], json!(["api", "web"]));
    let tags_q = get_json("/api/values?field=tags&q=w").json();
    assert_eq!(tags_q["values"], json!(["web"]));
    let programs = get_json("/api/values?field=programs").json();
    assert_eq!(
        programs["values"],
        json!(["bugcrowd/beta", "hackerone/alpha", "hackerone/gamma"])
    );
    // programs matches the stored ref and the program name.
    assert_eq!(
        get_json("/api/values?field=programs&q=prime").json()["values"],
        json!(["hackerone/alpha"])
    );
    assert_eq!(
        get_json("/api/values?field=programs&q=BETA").json()["values"],
        json!(["bugcrowd/beta"])
    );
    assert_eq!(
        get_json("/api/values?field=programs&limit=1").json()["count"],
        json!(1)
    );
    assert_eq!(get_json("/api/values?field=bogus").status, 400);
    assert_eq!(get_json("/api/values").status, 400);
    assert_eq!(get(server.port, "/api/values?field=tags", None).status, 401);

    server.shutdown();
}

#[test]
fn api_findings_multi_filters_unknown_and_sorts() {
    let t = T::new();
    t.init();
    seed_finding(
        &t,
        "hackerone/alpha/f1",
        &json!({"id": "f1", "title": "Zeta", "state": "reportable", "program": "hackerone/alpha",
                "severity": "critical", "submitted": "2026-01-02T00:00:00Z", "cwe": "CWE-79"}),
    );
    seed_finding(
        &t,
        "bugcrowd/beta/f2",
        &json!({"id": "f2", "title": "Alpha", "state": "draft", "program": "bugcrowd/beta",
                "severity": "low", "submitted": "2026-01-03T00:00:00Z"}),
    );
    seed_finding(
        &t,
        "hackerone/alpha/f3",
        &json!({"id": "f3", "title": "Mu", "state": "reportable", "program": "hackerone/alpha",
                "severity": null}),
    );
    seed_finding(
        &t,
        "hackerone/alpha/f4",
        &json!({"id": "f4", "title": "Beta", "state": "reportable", "program": "hackerone/alpha",
                "severity": "high", "submitted": "2026-01-01T00:00:00Z"}),
    );
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let get_json = |path: &str| get(server.port, path, Some(&cookie));

    // unknown now includes a pure-null severity row.
    let unknown = get_json("/api/findings?severity=unknown").json();
    assert_eq!(unknown["total"], json!(1), "{unknown}");
    assert_eq!(json_items(&unknown, "findings", "id"), ["f3"]);
    assert_eq!(
        unknown["findings"][0]["severity_normalized"]["bucket"],
        json!("unknown")
    );

    for path in [
        "/api/findings?severity=critical&severity=low",
        "/api/findings?severity=critical,low",
    ] {
        let page = get_json(path).json();
        assert_eq!(page["total"], json!(2), "{path}: {page}");
    }
    assert_eq!(get_json("/api/findings?severity=bogus").status, 400);
    assert_eq!(
        get_json("/api/findings?state=reportable").json()["total"],
        json!(3)
    );
    assert_eq!(
        get_json("/api/findings?state=reportable&state=draft").json()["total"],
        json!(4)
    );

    let sev_desc = get_json("/api/findings?sort=severity&dir=desc").json();
    assert_eq!(
        json_items(&sev_desc, "findings", "id"),
        ["f1", "f4", "f2", "f3"]
    );
    let sev_asc = get_json("/api/findings?sort=severity&dir=asc").json();
    assert_eq!(
        json_items(&sev_asc, "findings", "id"),
        ["f3", "f2", "f4", "f1"]
    );
    let by_title = get_json("/api/findings?sort=title&dir=asc").json();
    assert_eq!(
        json_items(&by_title, "findings", "title"),
        ["Alpha", "Beta", "Mu", "Zeta"]
    );
    let by_submitted = get_json("/api/findings?sort=submitted&dir=desc").json();
    assert_eq!(
        json_items(&by_submitted, "findings", "id"),
        ["f2", "f1", "f4", "f3"],
        "null submitted sorts last descending"
    );
    assert_eq!(
        by_submitted["findings"][0]["submitted"],
        json!("2026-01-03T00:00:00Z"),
        "projection carries submitted"
    );
    let updated_at = by_submitted["findings"][0]["updated_at"]
        .as_str()
        .unwrap_or("");
    assert!(!updated_at.is_empty(), "projection carries updated_at");
    assert!(
        updated_at.ends_with('Z'),
        "updated_at is UTC ISO 8601: {updated_at}"
    );
    assert_eq!(get_json("/api/findings?sort=bogus").status, 400);
    assert_eq!(get_json("/api/findings?sort=title&dir=bogus").status, 400);

    // Filter + sort + paginate compose: total is the filtered total, the
    // page is a slice of the sorted filtered rows.
    let paged = get_json(
        "/api/findings?severity=critical,low,unknown&sort=severity&dir=desc&limit=1&offset=1",
    )
    .json();
    assert_eq!(paged["total"], json!(3), "{paged}");
    assert_eq!(paged["count"], json!(1));
    assert_eq!(json_items(&paged, "findings", "id"), ["f2"]);

    server.shutdown();
}

#[test]
fn api_hunts_and_events_multi_filters_and_sorts() {
    let t = T::new();
    t.init();
    seed_program(
        &t,
        "hackerone/alpha",
        &json!({"name": "Alpha", "state": "open"}),
    );
    seed_program(
        &t,
        "bugcrowd/beta",
        &json!({"name": "Beta", "state": "open"}),
    );
    seed_hunt(
        &t,
        "alpha",
        &json!({"id": "h1", "date": "2026-01-01", "state": "open", "program": "hackerone/alpha", "asset": "a.example"}),
    );
    seed_hunt(
        &t,
        "beta",
        &json!({"id": "h2", "date": "2026-01-03", "state": "blocked", "program": "bugcrowd/beta", "asset": "b.example"}),
    );
    seed_hunt(
        &t,
        "gamma",
        &json!({"id": "h3", "date": "2026-01-02", "program": "hackerone/alpha", "asset": "c.example"}),
    );
    seed_event(
        &t,
        "hackerone/alpha",
        &json!({"ts": "2026-01-01T00:00:00Z", "event": "finding_set", "actor": "alice", "data": {}}),
    );
    seed_event(
        &t,
        "bugcrowd/beta",
        &json!({"ts": "2026-01-02T00:00:00Z", "event": "gate_check", "actor": "bot", "data": {}}),
    );
    seed_event(
        &t,
        "hackerone/alpha",
        &json!({"ts": "2026-01-03T00:00:00Z", "event": "finding_set", "actor": "bot", "data": {}}),
    );

    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let get_json = |path: &str| get(server.port, path, Some(&cookie));

    // Default order stays date desc.
    let all = get_json("/api/hunts").json();
    assert_eq!(json_items(&all, "hunts", "id"), ["h2", "h3", "h1"]);
    let two_states = get_json("/api/hunts?state=open&state=(none)").json();
    assert_eq!(json_items(&two_states, "hunts", "id"), ["h3", "h1"]);
    let comma = get_json("/api/hunts?state=open,blocked").json();
    assert_eq!(comma["total"], json!(2));
    // by_state stays state-unscoped (it follows program/search only).
    let by_state = get_json("/api/hunts?state=open").json();
    assert_eq!(by_state["by_state"]["blocked"], json!(1));
    assert_eq!(by_state["by_state"]["open"], json!(1));
    assert_eq!(by_state["by_state"]["(none)"], json!(1));
    // Program filter is now wired from the frontend and keeps working.
    assert_eq!(
        get_json("/api/hunts?program=hackerone/alpha").json()["total"],
        json!(2)
    );
    let hunts_by_name = get_json("/api/hunts?sort=name&dir=asc").json();
    assert_eq!(
        json_items(&hunts_by_name, "hunts", "id"),
        ["h1", "h2", "h3"]
    );
    let hunts_by_date_asc = get_json("/api/hunts?sort=date&dir=asc").json();
    assert_eq!(
        json_items(&hunts_by_date_asc, "hunts", "id"),
        ["h1", "h3", "h2"]
    );
    assert_eq!(get_json("/api/hunts?sort=asset").status, 400);

    assert_eq!(
        get_json("/api/events?event=finding_set").json()["total"],
        json!(2)
    );
    assert_eq!(
        get_json("/api/events?event=finding_set&event=gate_check").json()["total"],
        json!(3)
    );
    assert_eq!(
        get_json("/api/events?event=finding_set,gate_check").json()["total"],
        json!(3)
    );
    assert_eq!(get_json("/api/events?actor=bot").json()["total"], json!(2));
    assert_eq!(
        get_json("/api/events?actor=bot,alice").json()["total"],
        json!(3)
    );
    assert_eq!(
        get_json("/api/events?program=hackerone/alpha").json()["total"],
        json!(2)
    );
    let seq_asc = get_json("/api/events?sort=seq&dir=asc").json();
    assert_eq!(seq_asc["events"][0]["seq"], json!(1));
    let seq_desc = get_json("/api/events?sort=seq&dir=desc").json();
    assert_eq!(seq_desc["events"][0]["seq"], json!(3));
    assert_eq!(get_json("/api/events?sort=ts").status, 400);

    let event_values = get_json("/api/values?field=events").json();
    assert_eq!(event_values["values"], json!(["finding_set", "gate_check"]));
    let actor_values = get_json("/api/values?field=actors&q=bo").json();
    assert_eq!(actor_values["values"], json!(["bot"]));

    server.shutdown();
}

// ---- auth check for a reverse proxy ----

fn auth_check_at(port: u16, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
    let resp = http_request(port, "GET", path, headers, None);
    assert_eq!(resp.header("cache-control"), Some("no-store"));
    assert_eq!(resp.header("set-cookie"), None);
    resp
}

fn auth_check(port: u16, headers: &[(&str, &str)]) -> HttpResponse {
    auth_check_at(port, "/api/auth/check", headers)
}

#[test]
fn auth_check_names_a_bearer_caller_agent() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let auth = format!("Bearer {TOKEN}");

    let resp = auth_check(server.port, &[("Authorization", &auth)]);

    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.text(), "");
    assert_eq!(resp.header("x-zubug-role"), Some("agent"));
}

#[test]
fn auth_check_names_a_session_caller_operator() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let resp = auth_check(server.port, &[("Cookie", &cookie)]);

    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.text(), "");
    assert_eq!(resp.header("x-zubug-role"), Some("operator"));
}

#[test]
fn auth_check_refuses_a_wrong_bearer_token_despite_a_valid_cookie() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let gated = get(server.port, "/api/stats", None);

    let resp = auth_check(
        server.port,
        &[
            ("Authorization", "Bearer not-the-token"),
            ("Cookie", &cookie),
        ],
    );

    assert_eq!(resp.status, 401, "{}", resp.text());
    assert_eq!(resp.text(), gated.text());
    assert_eq!(resp.header("x-zubug-role"), None);
}

#[test]
fn auth_check_refuses_callers_without_credentials() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    setup_session(server.port);
    let gated = get(server.port, "/api/stats", None);

    let anonymous = auth_check(server.port, &[]);
    let other_scheme = auth_check(server.port, &[("Authorization", "Basic emI6emI=")]);
    let dead_cookie = auth_check(server.port, &[("Cookie", "zb_session=bogus")]);

    assert_eq!(anonymous.status, 401, "{}", anonymous.text());
    assert_eq!(anonymous.text(), gated.text());
    assert_eq!(other_scheme.status, 401, "{}", other_scheme.text());
    assert_eq!(dead_cookie.status, 401, "{}", dead_cookie.text());
}

#[test]
fn auth_check_falls_back_to_the_cookie_past_another_authorization_scheme() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let resp = auth_check(
        server.port,
        &[("Authorization", "Basic emI6emI="), ("Cookie", &cookie)],
    );

    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.text(), "");
    assert_eq!(resp.header("x-zubug-role"), Some("operator"));
}

#[test]
fn auth_check_refuses_a_foreign_or_null_origin_before_any_credential() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let auth = format!("Bearer {TOKEN}");
    let evil = "http://evil.example:9999";
    let refused_post = http_request(
        server.port,
        "POST",
        "/api/auth/login",
        &[("Origin", evil)],
        None,
    );

    let with_token = auth_check(server.port, &[("Origin", evil), ("Authorization", &auth)]);
    let with_cookie = auth_check(server.port, &[("Origin", evil), ("Cookie", &cookie)]);
    let null = auth_check(server.port, &[("Origin", "null"), ("Cookie", &cookie)]);

    assert_eq!(with_token.status, 403, "{}", with_token.text());
    assert_eq!(with_token.text(), refused_post.text());
    assert_eq!(with_token.header("x-zubug-role"), None);
    assert_eq!(with_cookie.status, 403, "{}", with_cookie.text());
    assert_eq!(null.status, 403, "{}", null.text());
}

#[test]
fn auth_check_accepts_the_own_origin() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let origin = format!("http://127.0.0.1:{}", server.port);

    let resp = auth_check(server.port, &[("Origin", &origin), ("Cookie", &cookie)]);

    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.text(), "");
    assert_eq!(resp.header("x-zubug-role"), Some("operator"));
}

#[test]
fn auth_check_ignores_a_client_sent_role_header() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let auth = format!("Bearer {TOKEN}");

    let agent = auth_check(
        server.port,
        &[("X-ZuBug-Role", "operator"), ("Authorization", &auth)],
    );
    let anonymous = auth_check(server.port, &[("X-ZuBug-Role", "operator")]);

    assert_eq!(agent.header("x-zubug-role"), Some("agent"));
    assert_eq!(anonymous.status, 401, "{}", anonymous.text());
    assert_eq!(anonymous.header("x-zubug-role"), None);
}

#[test]
fn auth_check_ignores_the_query_string() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let auth = format!("Bearer {TOKEN}");

    let resp = auth_check_at(
        server.port,
        "/api/auth/check?role=operator&next=%2Fboard%2F",
        &[("Authorization", &auth)],
    );

    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.text(), "");
    assert_eq!(resp.header("x-zubug-role"), Some("agent"));
}

#[test]
fn auth_check_refuses_a_logged_out_session() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let logout = post_json(server.port, "/api/auth/logout", Some(&cookie), &json!({}));
    assert_eq!(logout.status, 200, "{}", logout.text());

    let resp = auth_check(server.port, &[("Cookie", &cookie)]);

    assert_eq!(resp.status, 401, "{}", resp.text());
}

#[test]
fn auth_check_leaves_sessions_and_events_unchanged() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);
    let auth_db = rusqlite::Connection::open(t.root.join("auth.db")).unwrap();
    let sessions = || -> (i64, i64) {
        auth_db
            .query_row(
                "SELECT COUNT(*), MAX(expires_at) FROM account_sessions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let sessions_before = sessions();
    let events_before = count_rows(&t, "SELECT COUNT(*) FROM events");
    std::thread::sleep(Duration::from_millis(1100));

    let resp = auth_check(server.port, &[("Cookie", &cookie)]);

    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.text(), "");
    assert_eq!(sessions(), sessions_before);
    assert_eq!(count_rows(&t, "SELECT COUNT(*) FROM events"), events_before);
}

#[test]
fn auth_check_is_get_only_like_the_other_read_routes() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let cookie = setup_session(server.port);

    let anonymous = post_json(server.port, "/api/auth/check", None, &json!({}));
    let check = post_json(server.port, "/api/auth/check", Some(&cookie), &json!({}));
    let stats = post_json(server.port, "/api/stats", Some(&cookie), &json!({}));

    assert_eq!(anonymous.status, 401, "{}", anonymous.text());
    assert_eq!(check.status, 405, "{}", check.text());
    assert_eq!(check.status, stats.status);
    assert_eq!(check.header("allow"), Some("GET"));
    assert_eq!(check.header("x-zubug-role"), None);
}
