//! Accounts, roles and the reviewer gate of `zb serve`, against the real binary
//! on loopback with throwaway stores.

mod common;

use std::io::Write;
use std::process::Command;
use std::process::Stdio;

use common::*;
use serde_json::json;
use serde_json::Value;
use zb_server::webauth::AuthDb;

const PASSWORD: &str = "correct horse battery staple";
const REVIEWER_PASSWORD: &str = "reviewer password";
const REVIEWER: &str = "dana";
const FINDING: &str = "hackerone/acme/leak";
const ADMIN_ONLY_ROUTES: &[(&str, &str, Option<&[u8]>)] = &[
    ("GET", "/api/stats", None),
    ("GET", "/api/programs", None),
    ("GET", "/api/programs/hackerone/acme", None),
    ("GET", "/api/findings/by-id/1", None),
    ("GET", "/api/findings/leak", None),
    (
        "POST",
        "/api/findings/hackerone/acme/leak/evidence-zip",
        Some(b"{}"),
    ),
    ("GET", "/api/hunts", None),
    ("GET", "/api/agents", None),
    ("POST", "/api/agents/agent-a/control", Some(b"{}")),
    ("GET", "/api/overview", None),
    ("GET", "/api/events", None),
    ("GET", "/api/values?field=programs", None),
    ("GET", "/api/settings/mcp-token", None),
    ("POST", "/api/settings/mcp-token", Some(b"{}")),
    ("GET", "/api/auth/check", None),
    ("POST", "/api/auth/check", Some(b"{}")),
    ("GET", "/api/auth/logout", None),
    (
        "POST",
        "/api/files/finding/hackerone/acme/leak",
        Some(b"{}"),
    ),
    ("GET", "/api/files/hunt/hunt1", None),
    ("GET", "/api/files/finding/leak", None),
    ("DELETE", "/api/stats", None),
    ("GET", "/api/new-route", None),
    ("POST", "/api/new-route", Some(b"{}")),
    ("PUT", "/api/auth/me", Some(b"x")),
    ("DELETE", "/api/auth/me", None),
];

struct Web {
    serve: Serve,
    t: T,
    admin_cookie: String,
    reviewer_cookie: String,
}

fn seed_store() -> T {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "hunt1",
        "--program",
        "hackerone/acme",
        "--asset",
        "api.acme.com",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        FINDING,
        "--title",
        "Token leak",
        "--asset",
        "api.acme.com",
    ]);
    t
}

fn setup_admin(t: &T) {
    let db = AuthDb::open(&t.root).unwrap();
    db.setup_admin(PASSWORD).unwrap();
}

fn create_reviewer(t: &T, name: &str, password: &str) {
    let db = AuthDb::open(&t.root).unwrap();
    db.create_reviewer(name, password).unwrap();
}

fn login(port: u16, name: Option<&str>, password: &str) -> String {
    let body = match name {
        None => json!({"password": password}),
        Some(name) => json!({"name": name, "password": password}),
    }
    .to_string();
    let origin = format!("http://127.0.0.1:{port}");
    let response = http_request(
        port,
        "POST",
        "/api/auth/login",
        &[("Content-Type", "application/json"), ("Origin", &origin)],
        Some(body.as_bytes()),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    let cookie_header = response.header("set-cookie").expect("set-cookie");
    cookie_header.split(';').next().unwrap().trim().to_string()
}

fn request(
    port: u16,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<&[u8]>,
) -> HttpResponse {
    let origin = format!("http://127.0.0.1:{port}");
    let mut headers: Vec<(&str, &str)> = vec![];
    if let Some(cookie) = cookie {
        headers.push(("Cookie", cookie));
    }
    if method != "GET" {
        headers.push(("Origin", &origin));
    }
    if body.is_some() {
        headers.push(("Content-Type", "application/json"));
    }
    http_request(port, method, path, &headers, body)
}

fn get_me(port: u16, cookie: &str) -> Value {
    let response = request(port, "GET", "/api/auth/me", Some(cookie), None);
    assert_eq!(response.status, 200, "{}", response.text());
    response.json()
}

fn start_web() -> Web {
    let t = seed_store();
    setup_admin(&t);
    create_reviewer(&t, REVIEWER, REVIEWER_PASSWORD);
    let serve = Serve::start(&t);
    let admin_cookie = login(serve.port, None, PASSWORD);
    let reviewer_cookie = login(serve.port, Some(REVIEWER), REVIEWER_PASSWORD);
    Web {
        serve,
        t,
        admin_cookie,
        reviewer_cookie,
    }
}

#[test]
fn old_password_still_logs_in_and_old_sessions_are_gone() {
    let t = T::new();
    t.init();
    let db = AuthDb::open(&t.root).unwrap();
    db.setup_admin(PASSWORD).unwrap();
    let stored_hash: String = {
        let conn = rusqlite::Connection::open(t.root.join("auth.db")).unwrap();
        conn.execute("DELETE FROM account_sessions", []).unwrap();
        conn.execute("DELETE FROM accounts", []).unwrap();
        conn.execute(
            "INSERT INTO sessions (token_hash, expires_at, created_at) VALUES ('legacy-session', 9999999999, 1)",
            [],
        )
        .unwrap();
        conn.query_row(
            "SELECT password_hash FROM credential WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let server = Serve::start(&t);

    let fresh = request(server.port, "GET", "/api/auth/me", None, None);
    assert_eq!(fresh.status, 200);
    assert_eq!(fresh.json()["authenticated"], json!(false));
    assert_eq!(fresh.json()["credential_exists"], json!(true));
    assert_eq!(fresh.json()["needs_setup"], json!(false));
    assert!(fresh.json().get("name").is_none());
    assert!(fresh.json().get("role").is_none());

    let logged_in = login(server.port, None, PASSWORD);
    let me = get_me(server.port, &logged_in);
    assert_eq!(me["authenticated"], json!(true));
    assert_eq!(me["name"], json!("admin"));
    assert_eq!(me["role"], json!("admin"));

    let conn = rusqlite::Connection::open(t.root.join("auth.db")).unwrap();
    let legacy: i64 = conn
        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(legacy, 0, "old sessions are deleted by the migration");
    let (admin_hash, rollback_hash): (String, String) = conn
        .query_row(
            "SELECT a.password_hash, c.password_hash FROM accounts a JOIN credential c ON c.id = 1 WHERE a.name = 'admin'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        admin_hash, stored_hash,
        "the old password hash moved unchanged"
    );
    assert_eq!(
        rollback_hash, stored_hash,
        "credential keeps the admin copy"
    );
    server.shutdown();
}

#[test]
fn setup_creates_admin_and_login_defaults_to_admin_or_takes_a_name() {
    let t = T::new();
    t.init();
    let server = Serve::start(&t);
    let before = request(server.port, "GET", "/api/auth/me", None, None);
    assert_eq!(before.json()["needs_setup"], json!(true));

    let body = json!({"password": PASSWORD}).to_string();
    let setup = http_request(
        server.port,
        "POST",
        "/api/auth/setup",
        &[],
        Some(body.as_bytes()),
    );
    assert_eq!(setup.status, 200, "{}", setup.text());
    let cookie = setup
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let me = get_me(server.port, &cookie);
    assert_eq!(me["name"], json!("admin"));
    assert_eq!(me["role"], json!("admin"));

    for name in [None, Some(""), Some("admin")] {
        let logged_in = login(server.port, name, PASSWORD);
        let me = get_me(server.port, &logged_in);
        assert_eq!(me["name"], json!("admin"), "name {name:?}");
        assert_eq!(me["role"], json!("admin"), "name {name:?}");
    }

    create_reviewer(&t, REVIEWER, REVIEWER_PASSWORD);
    let reviewer = login(server.port, Some(REVIEWER), REVIEWER_PASSWORD);
    let me = get_me(server.port, &reviewer);
    assert_eq!(me["authenticated"], json!(true));
    assert_eq!(me["name"], json!(REVIEWER));
    assert_eq!(me["role"], json!("reviewer"));
    server.shutdown();
}

#[test]
fn unknown_wrong_and_disabled_logins_give_the_same_401() {
    let web = start_web();
    let db = AuthDb::open(&web.t.root).unwrap();
    db.set_disabled(REVIEWER, true).unwrap();

    let unknown = http_request(
        web.serve.port,
        "POST",
        "/api/auth/login",
        &[("Content-Type", "application/json")],
        Some(br#"{"name":"nobody","password":"wrong-password"}"#),
    );
    let wrong = http_request(
        web.serve.port,
        "POST",
        "/api/auth/login",
        &[("Content-Type", "application/json")],
        Some(br#"{"name":"admin","password":"wrong-password"}"#),
    );
    let disabled = http_request(
        web.serve.port,
        "POST",
        "/api/auth/login",
        &[("Content-Type", "application/json")],
        Some(br#"{"name":"dana","password":"reviewer password"}"#),
    );
    for response in [&unknown, &wrong, &disabled] {
        assert_eq!(response.status, 401, "{}", response.text());
        assert_eq!(response.json(), json!({"error": "invalid credentials"}));
    }
}

#[test]
fn disabled_reviewer_session_dies_at_once() {
    let web = start_web();
    assert_eq!(
        request(
            web.serve.port,
            "GET",
            "/api/findings",
            Some(&web.reviewer_cookie),
            None
        )
        .status,
        200
    );
    let db = AuthDb::open(&web.t.root).unwrap();
    db.set_disabled(REVIEWER, true).unwrap();

    let me = request(
        web.serve.port,
        "GET",
        "/api/auth/me",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(me.status, 200);
    assert_eq!(me.json()["authenticated"], json!(false));
    let list = request(
        web.serve.port,
        "GET",
        "/api/findings",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(list.status, 401, "{}", list.text());
    assert_eq!(
        login_response_status(web.serve.port, REVIEWER, REVIEWER_PASSWORD),
        401
    );
}

fn login_response_status(port: u16, name: &str, password: &str) -> u16 {
    let body = json!({"name": name, "password": password}).to_string();
    http_request(
        port,
        "POST",
        "/api/auth/login",
        &[("Content-Type", "application/json")],
        Some(body.as_bytes()),
    )
    .status
}

#[test]
fn reviewer_is_refused_every_admin_route_and_allowed_only_the_list() {
    let web = start_web();
    for (method, path, body) in ADMIN_ONLY_ROUTES {
        let reviewer = request(
            web.serve.port,
            method,
            path,
            Some(&web.reviewer_cookie),
            *body,
        );
        assert_eq!(
            reviewer.status,
            403,
            "reviewer {method} {path}: {}",
            reviewer.text()
        );
        assert_eq!(reviewer.json()["error"], json!("forbidden"));
        let admin = request(web.serve.port, method, path, Some(&web.admin_cookie), *body);
        assert!(
            admin.status != 401 && admin.status != 403,
            "admin {method} {path} was refused: {} {}",
            admin.status,
            admin.text()
        );
    }

    // The listed routes: auth/me, findings list (filtered before counting),
    // detail/review/files (assigned only -> 404 with no assignment), own
    // password (route comes with step 2), and logout.
    let cases: &[(&str, &str, Option<&[u8]>, u16)] = &[
        ("GET", "/api/auth/me", None, 200),
        ("POST", "/api/auth/password", Some(b"{}"), 404),
        ("GET", "/api/findings", None, 200),
        ("GET", "/api/findings/hackerone/acme/leak", None, 404),
        ("GET", "/api/findings/hackerone/acme/leak/review", None, 404),
        ("GET", "/api/files/finding/hackerone/acme/leak", None, 404),
        (
            "PUT",
            "/api/files/finding/hackerone/acme/leak?path=FORM.md",
            Some(b"x"),
            404,
        ),
        ("POST", "/api/auth/logout", Some(b"{}"), 200),
    ];
    for (method, path, body, expected) in cases {
        let reviewer = request(
            web.serve.port,
            method,
            path,
            Some(&web.reviewer_cookie),
            *body,
        );
        assert_eq!(
            reviewer.status,
            *expected,
            "reviewer {method} {path}: {}",
            reviewer.text()
        );
    }
    // The admin list still shows the seeded finding.
    let admin_list = request(
        web.serve.port,
        "GET",
        "/api/findings",
        Some(&web.admin_cookie),
        None,
    );
    assert_eq!(admin_list.status, 200);
    assert!(admin_list.json()["total"].as_i64().unwrap() >= 1);
    let admin_me = get_me(web.serve.port, &web.admin_cookie);
    assert_eq!(admin_me["name"], json!("admin"));
    assert_eq!(admin_me["role"], json!("admin"));
    let admin_detail = request(
        web.serve.port,
        "GET",
        "/api/findings/hackerone/acme/leak",
        Some(&web.admin_cookie),
        None,
    );
    assert_eq!(admin_detail.status, 200, "{}", admin_detail.text());
    let admin_logout = request(
        web.serve.port,
        "POST",
        "/api/auth/logout",
        Some(&web.admin_cookie),
        Some(b"{}"),
    );
    assert_eq!(admin_logout.status, 200, "{}", admin_logout.text());
}

#[test]
fn reviewer_list_is_empty_after_filtering_and_auth_check_is_403() {
    let web = start_web();
    let list = request(
        web.serve.port,
        "GET",
        "/api/findings",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(list.status, 200, "{}", list.text());
    assert_eq!(list.json(), json!({"count": 0, "total": 0, "findings": []}));

    // Bare slug and by-id do not reach a finding for a reviewer.
    let bare = request(
        web.serve.port,
        "GET",
        "/api/findings/leak",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(bare.status, 403, "{}", bare.text());
    let by_id = request(
        web.serve.port,
        "GET",
        "/api/findings/by-id/leak",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(by_id.status, 403, "{}", by_id.text());
    let short_file = request(
        web.serve.port,
        "GET",
        "/api/files/finding/leak",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(short_file.status, 403, "{}", short_file.text());

    let check = request(
        web.serve.port,
        "GET",
        "/api/auth/check",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(check.status, 403, "{}", check.text());
    let admin_check = request(
        web.serve.port,
        "GET",
        "/api/auth/check",
        Some(&web.admin_cookie),
        None,
    );
    assert_eq!(admin_check.status, 200);
    assert_eq!(admin_check.header("x-zubug-role"), Some("operator"));
    let bearer = format!("Bearer {SERVE_TOKEN}");
    let agent_check = http_request(
        web.serve.port,
        "GET",
        "/api/auth/check",
        &[("Authorization", &bearer)],
        None,
    );
    assert_eq!(agent_check.status, 200);
    assert_eq!(agent_check.header("x-zubug-role"), Some("agent"));

    // Setup is public-before-session: an existing admin answers 409 to a
    // reviewer cookie exactly as it does to no cookie.
    let setup_body = json!({"password": PASSWORD}).to_string();
    for headers in [
        vec![("Content-Type", "application/json")],
        vec![
            ("Content-Type", "application/json"),
            ("Cookie", web.reviewer_cookie.as_str()),
        ],
    ] {
        let setup = http_request(
            web.serve.port,
            "POST",
            "/api/auth/setup",
            &headers,
            Some(setup_body.as_bytes()),
        );
        assert_eq!(setup.status, 409, "{}", setup.text());
    }

    // Public health and version are unchanged.
    for path in ["/api/health", "/api/version"] {
        let response = request(
            web.serve.port,
            "GET",
            path,
            Some(&web.reviewer_cookie),
            None,
        );
        assert_eq!(response.status, 200, "{path}: {}", response.text());
    }
}

fn run_reset_password(t: &T, name: &str, password: &str) -> (i32, String, String) {
    let mut cmd = Command::new(zb_bin());
    cmd.args([
        "--root",
        &t.root.display().to_string(),
        "account",
        "reset-password",
        name,
    ]);
    isolate_zb_env(&mut cmd, &t.home);
    cmd.current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn zb account reset-password");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(format!("{password}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn reset_password_reads_stdin_ends_sessions_and_updates_the_admin_copy() {
    let web = start_web();
    let new_reviewer_password = "dana new password";
    let (code, out, err) = run_reset_password(&web.t, REVIEWER, new_reviewer_password);
    assert_eq!(code, 0, "{out} {err}");
    assert!(out.contains("password reset for dana"), "{out}");
    assert!(!out.contains(new_reviewer_password) && !err.contains(new_reviewer_password));
    let dead = request(
        web.serve.port,
        "GET",
        "/api/findings",
        Some(&web.reviewer_cookie),
        None,
    );
    assert_eq!(dead.status, 401, "{}", dead.text());
    assert_eq!(
        login_response_status(web.serve.port, REVIEWER, REVIEWER_PASSWORD),
        401
    );
    let fresh = login(web.serve.port, Some(REVIEWER), new_reviewer_password);
    let me = get_me(web.serve.port, &fresh);
    assert_eq!(me["name"], json!(REVIEWER));

    let new_admin_password = "new admin password";
    let (code, out, err) = run_reset_password(&web.t, "admin", new_admin_password);
    assert_eq!(code, 0, "{out} {err}");
    let dead_admin = request(
        web.serve.port,
        "GET",
        "/api/stats",
        Some(&web.admin_cookie),
        None,
    );
    assert_eq!(dead_admin.status, 401, "{}", dead_admin.text());
    assert_eq!(
        login_response_status(web.serve.port, "admin", PASSWORD),
        401
    );
    let admin = login(web.serve.port, None, new_admin_password);
    assert_eq!(get_me(web.serve.port, &admin)["role"], json!("admin"));

    let conn = rusqlite::Connection::open(web.t.root.join("auth.db")).unwrap();
    let (account_hash, rollback_hash): (String, String) = conn
        .query_row(
            "SELECT a.password_hash, c.password_hash FROM accounts a JOIN credential c ON c.id = 1 WHERE a.name = 'admin'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(rollback_hash, account_hash);
}

#[test]
fn reset_password_never_takes_the_password_from_argv() {
    let t = T::new();
    t.init();
    setup_admin(&t);
    let (code, _out, err) = t.run(&["account", "reset-password", "admin", "argv-password"]);
    assert_ne!(code, 0, "extra positionals must be refused");
    assert!(!err.contains("argv-password"), "argv secret echoed: {err}");

    // The old password still works.
    let server = Serve::start(&t);
    login(server.port, None, PASSWORD);
    server.shutdown();
}
