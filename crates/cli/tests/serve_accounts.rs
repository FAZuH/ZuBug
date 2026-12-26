//! Accounts, roles and the reviewer gate of `zb serve`, against the real binary
//! on loopback with throwaway stores.

mod common;

use std::fs;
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
    ("GET", "/api/accounts", None),
    ("POST", "/api/accounts", Some(b"{}")),
    ("POST", "/api/accounts/dana", Some(b"{}")),
    ("POST", "/api/accounts/dana/password", Some(b"{}")),
    (
        "GET",
        "/api/findings/hackerone/acme/leak/assignments",
        None,
    ),
    (
        "POST",
        "/api/findings/hackerone/acme/leak/assignments",
        Some(b"{}"),
    ),
    (
        "POST",
        "/api/findings/hackerone/acme/leak/assignments/dana/remove",
        Some(b"{}"),
    ),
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
    // password, and logout.
    let cases: &[(&str, &str, Option<&[u8]>, u16)] = &[
        ("GET", "/api/auth/me", None, 200),
        ("POST", "/api/auth/password", Some(b"{}"), 400),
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

fn seed_finding_files(t: &T) {
    let finding = t.root.join("findings/hackerone/acme/leak");
    fs::create_dir_all(&finding).unwrap();
    fs::write(finding.join("FORM.md"), "old form\n").unwrap();
    fs::write(finding.join("NOTES.md"), "old notes\n").unwrap();
    fs::write(finding.join("run.sh"), "#!/bin/sh\necho old\n").unwrap();
    if !finding.join(".git").is_dir() {
        run_git(&finding, &["init", "-q"]);
    }
    run_git(&finding, &["add", "-A"]);
    run_git(
        &finding,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "seed",
        ],
    );
}

fn git_out(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn post_json(port: u16, path: &str, cookie: &str, body: &Value) -> HttpResponse {
    let raw = body.to_string();
    request(port, "POST", path, Some(cookie), Some(raw.as_bytes()))
}

fn auth_header(cookie: &str, origin: &str, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Cookie".to_string(), cookie.to_string()),
        ("Origin".to_string(), origin.to_string()),
        ("Content-Type".to_string(), "application/json".to_string()),
    ];
    for (k, v) in extra {
        headers.push((k.to_string(), v.to_string()));
    }
    headers
}

fn put_file(
    port: u16,
    cookie: &str,
    path: &str,
    body: &[u8],
    extra: &[(&str, &str)],
) -> HttpResponse {
    let origin = format!("http://127.0.0.1:{port}");
    let headers = auth_header(cookie, &origin, extra);
    let refs: Vec<(&str, &str)> = headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    http_request(
        port,
        "PUT",
        &format!("/api/files/finding/hackerone/acme/leak?path={path}"),
        &refs,
        Some(body),
    )
}

#[test]
fn accounts_and_assignment_routes_are_admin_only_and_keep_history() {
    let t = seed_store();
    seed_finding_files(&t);
    setup_admin(&t);
    create_reviewer(&t, REVIEWER, REVIEWER_PASSWORD);
    let serve = Serve::start(&t);
    let admin = login(serve.port, None, PASSWORD);
    let dana = login(serve.port, Some(REVIEWER), REVIEWER_PASSWORD);

    // Admin-only through the gate, any method, whatever assignment state.
    let cases: [(&str, &str, Option<&[u8]>); 8] = [
        ("GET", "/api/accounts", None),
        ("POST", "/api/accounts", Some(b"{}")),
        ("POST", "/api/accounts/dana", Some(b"{}")),
        ("GET", "/api/accounts/dana", None),
        ("POST", "/api/accounts/dana/password", Some(b"{}")),
        ("GET", "/api/findings/hackerone/acme/leak/assignments", None),
        ("POST", "/api/findings/hackerone/acme/leak/assignments", Some(b"{}")),
        (
            "POST",
            "/api/findings/hackerone/acme/leak/assignments/dana/remove",
            Some(b"{}"),
        ),
    ];
    for (method, path, body) in cases {
        let response = request(serve.port, method, path, Some(&dana), body);
        assert_eq!(response.status, 403, "reviewer {method} {path}: {}", response.text());
        assert_eq!(response.json()["error"], json!("forbidden"));
    }

    // Every POST keeps the Origin rule: a foreign Origin is refused.
    for (path, body) in [
        ("/api/accounts", r#"{"name":"eve","password":"eve password"}"#),
        (
            "/api/findings/hackerone/acme/leak/assignments",
            r#"{"name":"dana"}"#,
        ),
    ] {
        let foreign = http_request(
            serve.port,
            "POST",
            path,
            &[
                ("Cookie", &admin),
                ("Content-Type", "application/json"),
                ("Origin", "http://elsewhere.invalid"),
            ],
            Some(body.as_bytes()),
        );
        assert_eq!(foreign.status, 403, "{path}: {}", foreign.text());
    }

    // Account list.
    let list = request(serve.port, "GET", "/api/accounts", Some(&admin), None);
    assert_eq!(list.status, 200, "{}", list.text());
    let accounts = list.json();
    let accounts = accounts["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0]["name"], json!("admin"));
    assert_eq!(accounts[0]["role"], json!("admin"));
    assert_eq!(accounts[0]["disabled"], json!(false));
    assert!(accounts[0]["created_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(accounts[1]["name"], json!(REVIEWER));
    assert_eq!(accounts[1]["role"], json!("reviewer"));

    // Create, duplicate, bad name, short password.
    let created = post_json(
        serve.port,
        "/api/accounts",
        &admin,
        &json!({"name": "eve", "password": "eve password"}),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    assert_eq!(created.json()["account"]["name"], json!("eve"));
    assert_eq!(created.json()["account"]["role"], json!("reviewer"));
    assert_eq!(created.json()["account"]["disabled"], json!(false));
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts",
            &admin,
            &json!({"name": "eve", "password": "eve password"})
        )
        .status,
        409
    );
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts",
            &admin,
            &json!({"name": "Alice", "password": "eve password"})
        )
        .status,
        400
    );
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts",
            &admin,
            &json!({"name": "eve2", "password": "short"})
        )
        .status,
        400
    );

    // Disable/re-enable: admin 400, unknown 404, disabling ends sessions.
    let eve_cookie = login(serve.port, Some("eve"), "eve password");
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts/admin",
            &admin,
            &json!({"disabled": true})
        )
        .status,
        400
    );
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts/admin",
            &admin,
            &json!({"disabled": false})
        )
        .status,
        400
    );
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts/nobody",
            &admin,
            &json!({"disabled": true})
        )
        .status,
        404
    );
    let disabled = post_json(
        serve.port,
        "/api/accounts/eve",
        &admin,
        &json!({"disabled": true}),
    );
    assert_eq!(disabled.status, 200, "{}", disabled.text());
    assert_eq!(disabled.json()["account"]["disabled"], json!(true));
    let eve_after = request(serve.port, "GET", "/api/findings", Some(&eve_cookie), None);
    assert_eq!(eve_after.status, 401, "{}", eve_after.text());

    // Admin reset of a reviewer's password ends their sessions; admin is 400.
    let reset = post_json(
        serve.port,
        &format!("/api/accounts/{REVIEWER}/password"),
        &admin,
        &json!({"password": "new reviewer password"}),
    );
    assert_eq!(reset.status, 200, "{}", reset.text());
    assert_eq!(reset.json(), json!({"ok": true}));
    assert_eq!(
        request(serve.port, "GET", "/api/findings", Some(&dana), None).status,
        401
    );
    assert_eq!(
        login_response_status(serve.port, REVIEWER, REVIEWER_PASSWORD),
        401
    );
    let _new_dana = login(serve.port, Some(REVIEWER), "new reviewer password");
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts/admin/password",
            &admin,
            &json!({"password": "admin new password"})
        )
        .status,
        400
    );
    assert_eq!(
        post_json(
            serve.port,
            "/api/accounts/nobody/password",
            &admin,
            &json!({"password": "some password"})
        )
        .status,
        404
    );
    assert_eq!(
        post_json(
            serve.port,
            &format!("/api/accounts/{REVIEWER}/password"),
            &admin,
            &json!({"password": "short"})
        )
        .status,
        400
    );

    // Assignments: active, repeat is fine, unknown/disabled/admin refused,
    // take-back marks the row and is 404 when not active.
    let assignments_path = "/api/findings/hackerone/acme/leak/assignments";
    let empty = request(serve.port, "GET", assignments_path, Some(&admin), None);
    assert_eq!(empty.status, 200, "{}", empty.text());
    assert_eq!(empty.json(), json!({"assignments": []}));

    let assigned = post_json(
        serve.port,
        assignments_path,
        &admin,
        &json!({"name": REVIEWER}),
    );
    assert_eq!(assigned.status, 200, "{}", assigned.text());
    let rows = assigned.json();
    let rows = rows["assignments"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], json!(REVIEWER));
    assert_eq!(rows[0]["assigned_by"], json!("admin"));
    assert!(rows[0]["assigned_at"].as_str().unwrap().ends_with('Z'));
    assert!(rows[0]["removed_by"].is_null());
    assert!(rows[0]["removed_at"].is_null());

    let again = post_json(
        serve.port,
        assignments_path,
        &admin,
        &json!({"name": REVIEWER}),
    );
    assert_eq!(again.status, 200, "{}", again.text());
    assert_eq!(again.json()["assignments"].as_array().unwrap().len(), 1);

    assert_eq!(
        post_json(
            serve.port,
            assignments_path,
            &admin,
            &json!({"name": "nobody"})
        )
        .status,
        404
    );
    assert_eq!(
        post_json(serve.port, assignments_path, &admin, &json!({"name": "admin"})).status,
        400
    );
    assert_eq!(
        post_json(serve.port, assignments_path, &admin, &json!({"name": "eve"})).status,
        409
    );
    let missing_finding = post_json(
        serve.port,
        "/api/findings/hackerone/acme/missing/assignments",
        &admin,
        &json!({"name": REVIEWER}),
    );
    assert_eq!(missing_finding.status, 404, "{}", missing_finding.text());

    let removed = post_json(
        serve.port,
        &format!("{assignments_path}/{REVIEWER}/remove"),
        &admin,
        &json!({}),
    );
    assert_eq!(removed.status, 200, "{}", removed.text());
    let history = removed.json();
    let history = history["assignments"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["removed_by"], json!("admin"));
    assert!(history[0]["removed_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(
        post_json(
            serve.port,
            &format!("{assignments_path}/{REVIEWER}/remove"),
            &admin,
            &json!({})
        )
        .status,
        404
    );
    assert_eq!(
        post_json(
            serve.port,
            &format!("{assignments_path}/nobody/remove"),
            &admin,
            &json!({})
        )
        .status,
        404
    );

    let reassigned = post_json(
        serve.port,
        assignments_path,
        &admin,
        &json!({"name": REVIEWER}),
    );
    assert_eq!(reassigned.status, 200, "{}", reassigned.text());
    let rows = reassigned.json();
    let rows = rows["assignments"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "take-back history is kept");
    assert!(rows[0]["removed_at"].is_string());
    assert!(rows[1]["removed_at"].is_null());

    let conn = rusqlite::Connection::open(t.root.join("auth.db")).unwrap();
    let stored: i64 = conn
        .query_row("SELECT COUNT(*) FROM assignments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, 2, "removed rows are marked, never deleted");

    // Admin still sees the finding and its detail.
    let detail = request(
        serve.port,
        "GET",
        "/api/findings/hackerone/acme/leak",
        Some(&admin),
        None,
    );
    assert_eq!(detail.status, 200, "{}", detail.text());
    serve.shutdown();
}

fn session_cookie(response: &HttpResponse) -> String {
    response
        .header("set-cookie")
        .expect("set-cookie")
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string()
}

#[test]
fn own_password_change_rotates_session_ends_others_and_updates_credential_copy() {
    let web = start_web();
    let port = web.serve.port;
    let admin_other = login(port, None, PASSWORD);

    // Wrong current is 403 and leaves the session signed in; short is 400.
    let wrong = post_json(
        port,
        "/api/auth/password",
        &web.admin_cookie,
        &json!({"current_password": "wrong password", "new_password": "new admin password"}),
    );
    assert_eq!(wrong.status, 403, "{}", wrong.text());
    assert_eq!(get_me(port, &web.admin_cookie)["authenticated"], json!(true));
    let short = post_json(
        port,
        "/api/auth/password",
        &web.admin_cookie,
        &json!({"current_password": PASSWORD, "new_password": "short"}),
    );
    assert_eq!(short.status, 400, "{}", short.text());

    // The Origin rule applies to the own password change too.
    let foreign = http_request(
        port,
        "POST",
        "/api/auth/password",
        &[
            ("Cookie", &web.admin_cookie),
            ("Content-Type", "application/json"),
            ("Origin", "http://elsewhere.invalid"),
        ],
        Some(
            json!({"current_password": PASSWORD, "new_password": "new admin password"})
                .to_string()
                .as_bytes(),
        ),
    );
    assert_eq!(foreign.status, 403, "{}", foreign.text());

    let changed = post_json(
        port,
        "/api/auth/password",
        &web.admin_cookie,
        &json!({"current_password": PASSWORD, "new_password": "new admin password"}),
    );
    assert_eq!(changed.status, 200, "{}", changed.text());
    assert_eq!(changed.json(), json!({"ok": true}));
    let admin_cookie = session_cookie(&changed);
    assert_ne!(admin_cookie, web.admin_cookie, "kept session rotates");
    assert_eq!(
        request(port, "GET", "/api/stats", Some(&web.admin_cookie), None).status,
        401,
        "old current session dies"
    );
    assert_eq!(get_me(port, &admin_cookie)["role"], json!("admin"));
    assert_eq!(
        request(port, "GET", "/api/stats", Some(&admin_other), None).status,
        401,
        "other session ends"
    );
    assert_eq!(login_response_status(port, "admin", PASSWORD), 401);
    let _new_admin = login(port, None, "new admin password");
    let conn = rusqlite::Connection::open(web.t.root.join("auth.db")).unwrap();
    let (account_hash, credential_hash): (String, String) = conn
        .query_row(
            "SELECT a.password_hash, c.password_hash FROM accounts a JOIN credential c ON c.id = 1 WHERE a.name = 'admin'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        credential_hash, account_hash,
        "admin change updates the rollback copy"
    );
    drop(conn);

    // Reviewer own change: wrong current 403, other sessions end, current stays.
    let reviewer_other = login(port, Some(REVIEWER), REVIEWER_PASSWORD);
    let wrong = post_json(
        port,
        "/api/auth/password",
        &web.reviewer_cookie,
        &json!({"current_password": "wrong password", "new_password": "new reviewer password"}),
    );
    assert_eq!(wrong.status, 403, "{}", wrong.text());
    assert_eq!(
        get_me(port, &web.reviewer_cookie)["authenticated"],
        json!(true)
    );
    let changed = post_json(
        port,
        "/api/auth/password",
        &web.reviewer_cookie,
        &json!({"current_password": REVIEWER_PASSWORD, "new_password": "new reviewer password"}),
    );
    assert_eq!(changed.status, 200, "{}", changed.text());
    let reviewer_cookie = session_cookie(&changed);
    assert_ne!(reviewer_cookie, web.reviewer_cookie, "kept session rotates");
    assert_eq!(
        request(port, "GET", "/api/findings", Some(&web.reviewer_cookie), None).status,
        401,
        "old current session dies"
    );
    let me = get_me(port, &reviewer_cookie);
    assert_eq!(me["name"], json!(REVIEWER));
    assert_eq!(me["role"], json!("reviewer"));
    assert_eq!(
        request(port, "GET", "/api/findings", Some(&reviewer_other), None).status,
        401
    );
    assert_eq!(
        login_response_status(port, REVIEWER, REVIEWER_PASSWORD),
        401
    );
    let _new_reviewer = login(port, Some(REVIEWER), "new reviewer password");
    web.serve.shutdown();
}

#[test]
fn reviewer_routes_follow_the_assignment_state_table() {

    let t = seed_store();
    seed_finding_files(&t);
    setup_admin(&t);
    for name in ["dana", "trent", "nina", "frank"] {
        create_reviewer(&t, name, "reviewer password");
    }
    let serve = Serve::start(&t);
    let port = serve.port;
    let admin = login(port, None, PASSWORD);
    let dana = login(port, Some("dana"), "reviewer password");
    let trent = login(port, Some("trent"), "reviewer password");
    let nina = login(port, Some("nina"), "reviewer password");
    let frank = login(port, Some("frank"), "reviewer password");

    let assignments = "/api/findings/hackerone/acme/leak/assignments";
    for name in ["dana", "trent", "frank"] {
        let response = post_json(port, assignments, &admin, &json!({"name": name}));
        assert_eq!(response.status, 200, "{}", response.text());
    }
    assert_eq!(
        post_json(
            port,
            &format!("{assignments}/trent/remove"),
            &admin,
            &json!({})
        )
        .status,
        200
    );
    assert_eq!(
        post_json(port, "/api/accounts/frank", &admin, &json!({"disabled": true})).status,
        200
    );

    // Each actor's status per route: admin, assigned, taken back, never, disabled.
    let actors: [(&str, &str); 5] = [
        ("admin", &admin),
        ("assigned", &dana),
        ("taken_back", &trent),
        ("never", &nina),
        ("disabled", &frank),
    ];
    let finding = t.root.join("findings/hackerone/acme/leak");
    let routes: Vec<(&str, String, [u16; 5])> = vec![
        (
            "GET",
            "/api/auth/me".to_string(),
            [200, 200, 200, 200, 200],
        ),
        (
            "GET",
            "/api/findings".to_string(),
            [200, 200, 200, 200, 401],
        ),
        (
            "GET",
            "/api/findings/hackerone/acme/leak".to_string(),
            [200, 200, 404, 404, 401],
        ),
        (
            "GET",
            "/api/findings/hackerone/acme/leak/review".to_string(),
            [200, 200, 404, 404, 401],
        ),
        (
            "GET",
            "/api/files/finding/hackerone/acme/leak".to_string(),
            [200, 200, 404, 404, 401],
        ),
        (
            "GET",
            "/api/files/finding/hackerone/acme/leak?path=FORM.md".to_string(),
            [200, 200, 404, 404, 401],
        ),
        (
            "PUT",
            "/api/files/finding/hackerone/acme/leak?path=FORM.md".to_string(),
            [200, 200, 404, 404, 401],
        ),
        (
            "PUT",
            "/api/files/finding/hackerone/acme/leak?path=run.sh".to_string(),
            [200, 403, 404, 404, 401],
        ),
    ];
    for (method, path, expected) in &routes {
        for ((label, cookie), want) in actors.iter().zip(expected.iter()) {
            let response = if *method == "PUT" {
                let file = path
                    .split("path=")
                    .nth(1)
                    .expect("PUT path names a file");
                let origin = format!("http://127.0.0.1:{port}");
                let body = format!("{label}-{file}\n");
                if *want != 404 && *want != 401 {
                    let current = fs::read(finding.join(file)).unwrap_or_default();
                    let tag = format!("\"{}\"", sha256_hex(&current));
                    put_file(port, cookie, file, body.as_bytes(), &[("If-Match", &tag)])
                } else {
                    let headers = [
                        ("Cookie", *cookie),
                        ("Origin", origin.as_str()),
                        ("Content-Type", "application/json"),
                    ];
                    http_request(port, "PUT", path, &headers, Some(body.as_bytes()))
                }
            } else {
                request(port, method, path, Some(cookie), None)
            };
            assert_eq!(
                response.status,
                *want,
                "{label} {method} {path}: {}",
                response.text()
            );
            if *want == 404 {
                assert_eq!(
                    response.json()["error"],
                    json!("finding not found"),
                    "{label} {method} {path}"
                );
            }
        }
    }

    let disabled_me = request(port, "GET", "/api/auth/me", Some(&frank), None).json();
    assert_eq!(disabled_me["authenticated"], json!(false));

    // Admin-only routes stay 403 for any live reviewer, whatever the
    // assignment state; a disabled account's dead session is 401.
    for (label, cookie) in [
        ("assigned", &dana),
        ("taken_back", &trent),
        ("never", &nina),
    ] {
        let admin_cases: [(&str, &str, Option<&[u8]>); 4] = [
            ("GET", "/api/accounts", None),
            ("POST", "/api/accounts", Some(b"{}")),
            ("GET", assignments, None),
            ("POST", assignments, Some(b"{}")),
        ];
        for (method, path, body) in admin_cases {
            let response = request(port, method, path, Some(cookie), body);
            assert_eq!(
                response.status, 403,
                "{label} {method} {path}: {}",
                response.text()
            );
        }
    }
    for (method, path) in [("GET", "/api/accounts"), ("GET", assignments)] {
        assert_eq!(
            request(port, method, path, Some(&frank), None).status,
            401,
            "{method} {path} disabled session"
        );
    }

    // Own password is the listed route for every live reviewer; a wrong
    // current password answers 403 without signing out.
    for (label, cookie) in actors[..4].iter() {
        let response = post_json(
            port,
            "/api/auth/password",
            cookie,
            &json!({"current_password": "wrong password", "new_password": "new reviewer password"}),
        );
        assert_eq!(response.status, 403, "{label}: {}", response.text());
        assert_eq!(
            request(port, "GET", "/api/auth/me", Some(cookie), None).status,
            200,
            "{label} stays signed in"
        );
    }
    assert_eq!(
        post_json(
            port,
            "/api/auth/password",
            &frank,
            &json!({"current_password": "wrong password", "new_password": "new reviewer password"})
        )
        .status,
        401
    );

    // The list says what the assignment state means, before and after take-back.
    let assigned_list = request(port, "GET", "/api/findings", Some(&dana), None).json();
    assert_eq!(assigned_list["total"], json!(1));
    assert_eq!(assigned_list["findings"][0]["slug"], json!("leak"));
    for cookie in [&trent, &nina] {
        let empty = request(port, "GET", "/api/findings", Some(cookie), None).json();
        assert_eq!(empty, json!({"count": 0, "total": 0, "findings": []}));
    }
    let admin_list = request(port, "GET", "/api/findings", Some(&admin), None).json();
    assert_eq!(admin_list["total"], json!(1));

    // After take-back, a reviewer that had access answers 404 again.
    let taken_back = request(
        port,
        "GET",
        "/api/findings/hackerone/acme/leak",
        Some(&trent),
        None,
    );
    assert_eq!(taken_back.status, 404, "{}", taken_back.text());
    serve.shutdown();
}

#[test]
fn reviewer_save_is_limited_to_form_and_notes_with_a_by_line() {
    let t = seed_store();
    seed_finding_files(&t);
    setup_admin(&t);
    create_reviewer(&t, "dana", REVIEWER_PASSWORD);
    create_reviewer(&t, "nina", REVIEWER_PASSWORD);
    let serve = Serve::start(&t);
    let port = serve.port;
    let admin = login(port, None, PASSWORD);
    let dana = login(port, Some("dana"), REVIEWER_PASSWORD);
    let nina = login(port, Some("nina"), REVIEWER_PASSWORD);
    let assigned = post_json(
        port,
        "/api/findings/hackerone/acme/leak/assignments",
        &admin,
        &json!({"name": "dana"}),
    );
    assert_eq!(assigned.status, 200, "{}", assigned.text());

    let finding = t.root.join("findings/hackerone/acme/leak");
    let listing = request(
        port,
        "GET",
        "/api/files/finding/hackerone/acme/leak",
        Some(&dana),
        None,
    );
    assert_eq!(listing.status, 200, "{}", listing.text());
    let files = listing.json();
    let files = files["files"].as_array().unwrap();
    let write_flag = |path: &str| {
        files
            .iter()
            .find(|f| f["path"] == json!(path))
            .unwrap()["write"]
            .as_bool()
            .unwrap()
    };
    assert!(write_flag("FORM.md"));
    assert!(write_flag("NOTES.md"));
    assert!(!write_flag("run.sh"), "reviewer may not edit other text files");

    let old_form = fs::read(finding.join("FORM.md")).unwrap();
    let tag = format!("\"{}\"", sha256_hex(&old_form));
    let saved = put_file(port, &dana, "FORM.md", b"dana form\n", &[("If-Match", &tag)]);
    assert_eq!(saved.status, 200, "{}", saved.text());
    assert_eq!(saved.json()["committed"], json!(true));
    assert_eq!(fs::read(finding.join("FORM.md")).unwrap(), b"dana form\n");
    let message = git_out(&finding, &["log", "-1", "--format=%B"]);
    assert!(message.contains("\nby: dana\n"), "{message}");

    let old_notes = fs::read(finding.join("NOTES.md")).unwrap();
    let tag = format!("\"{}\"", sha256_hex(&old_notes));
    let saved = put_file(port, &dana, "NOTES.md", b"dana notes\n", &[("If-Match", &tag)]);
    assert_eq!(saved.status, 200, "{}", saved.text());
    assert!(git_out(&finding, &["log", "-1", "--format=%B"]).contains("\nby: dana\n"));

    let old_script = fs::read(finding.join("run.sh")).unwrap();
    let tag = format!("\"{}\"", sha256_hex(&old_script));
    let refused = put_file(port, &dana, "run.sh", b"changed\n", &[("If-Match", &tag)]);
    assert_eq!(refused.status, 403, "{}", refused.text());
    assert_eq!(fs::read(finding.join("run.sh")).unwrap(), old_script);

    // A reviewer cannot create a new video brief either.
    let brief = put_file(
        port,
        &dana,
        ".scratch/video/feedback/01.md",
        b"brief\n",
        &[("If-None-Match", "*")],
    );
    assert_eq!(brief.status, 403, "{}", brief.text());

    // Unassigned: 404 and nothing written.
    let tag = format!("\"{}\"", sha256_hex(b"dana form\n"));
    let unassigned = put_file(port, &nina, "FORM.md", b"intruder\n", &[("If-Match", &tag)]);
    assert_eq!(unassigned.status, 404, "{}", unassigned.text());
    assert_eq!(fs::read(finding.join("FORM.md")).unwrap(), b"dana form\n");

    // Admin is unchanged: can still save the documents and commits as admin.
    let tag = format!("\"{}\"", sha256_hex(b"dana form\n"));
    let admin_save = put_file(port, &admin, "FORM.md", b"admin form\n", &[("If-Match", &tag)]);
    assert_eq!(admin_save.status, 200, "{}", admin_save.text());
    assert_eq!(admin_save.json()["committed"], json!(true));
    assert_eq!(fs::read(finding.join("FORM.md")).unwrap(), b"admin form\n");
    assert!(git_out(&finding, &["log", "-1", "--format=%B"]).contains("\nby: admin\n"));
    serve.shutdown();
}


#[test]
fn reviewer_list_filters_before_counting_and_paging_across_many_findings() {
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
    let slugs = ["alpha", "beta", "gamma", "delta", "epsilon"];
    for slug in slugs {
        let reference = format!("hackerone/acme/{slug}");
        let title = format!("Title {slug}");
        t.zb_ok(&[
            "finding",
            "new",
            &reference,
            "--title",
            &title,
            "--asset",
            "api.acme.com",
        ]);
    }
    setup_admin(&t);
    create_reviewer(&t, "dana", REVIEWER_PASSWORD);
    create_reviewer(&t, "nina", REVIEWER_PASSWORD);
    let serve = Serve::start(&t);
    let port = serve.port;
    let admin = login(port, None, PASSWORD);
    let dana = login(port, Some("dana"), REVIEWER_PASSWORD);
    let nina = login(port, Some("nina"), REVIEWER_PASSWORD);
    for slug in ["alpha", "gamma"] {
        let response = post_json(
            port,
            &format!("/api/findings/hackerone/acme/{slug}/assignments"),
            &admin,
            &json!({"name": "dana"}),
        );
        assert_eq!(response.status, 200, "{}", response.text());
    }

    let all = request(port, "GET", "/api/findings?sort=slug", Some(&dana), None);
    assert_eq!(all.status, 200, "{}", all.text());
    let all = all.json();
    assert_eq!(all["total"], json!(2));
    assert_eq!(all["count"], json!(2));
    let slugs = all["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["slug"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(slugs, vec!["alpha", "gamma"], "hidden rows are filtered");

    let first = request(
        port,
        "GET",
        "/api/findings?sort=slug&limit=1&offset=0",
        Some(&dana),
        None,
    )
    .json();
    assert_eq!(first["total"], json!(2));
    assert_eq!(first["count"], json!(1));
    assert_eq!(first["findings"][0]["slug"], json!("alpha"));

    let second = request(
        port,
        "GET",
        "/api/findings?sort=slug&limit=1&offset=1",
        Some(&dana),
        None,
    )
    .json();
    assert_eq!(second["total"], json!(2));
    assert_eq!(second["count"], json!(1));
    assert_eq!(second["findings"][0]["slug"], json!("gamma"));

    let past_end = request(
        port,
        "GET",
        "/api/findings?sort=slug&limit=10&offset=5",
        Some(&dana),
        None,
    )
    .json();
    assert_eq!(
        past_end,
        json!({"count": 0, "total": 2, "findings": []}),
        "paging happens after filtering"
    );

    let severity_page = request(
        port,
        "GET",
        "/api/findings?sort=severity&dir=desc&limit=1&offset=0",
        Some(&dana),
        None,
    )
    .json();
    assert_eq!(severity_page["total"], json!(2));
    assert_eq!(severity_page["count"], json!(1));
    let slug = severity_page["findings"][0]["slug"].as_str().unwrap();
    assert!(matches!(slug, "alpha" | "gamma"), "{slug}");

    let admin_list = request(port, "GET", "/api/findings?sort=slug", Some(&admin), None).json();
    assert_eq!(admin_list["total"], json!(5));
    let nina_list = request(port, "GET", "/api/findings", Some(&nina), None).json();
    assert_eq!(nina_list, json!({"count": 0, "total": 0, "findings": []}));
    serve.shutdown();
}

#[test]
fn malformed_refs_answer_403_at_the_reviewer_gate_and_404_on_assignment_routes() {
    let t = seed_store();
    setup_admin(&t);
    create_reviewer(&t, "dana", REVIEWER_PASSWORD);
    let serve = Serve::start(&t);
    let port = serve.port;
    let admin = login(port, None, PASSWORD);
    let dana = login(port, Some("dana"), REVIEWER_PASSWORD);
    let assigned = post_json(
        port,
        "/api/findings/hackerone/acme/leak/assignments",
        &admin,
        &json!({"name": "dana"}),
    );
    assert_eq!(assigned.status, 200, "{}", assigned.text());

    for path in [
        "/api/findings/hackerone%2Facme/leak",
        "/api/files/finding/hackerone%2Facme/leak",
        "/api/findings/hackerone/./leak",
        "/api/files/finding/hackerone/./leak",
        "/api/findings/hackerone/../leak",
        "/api/findings/hackerone/acme/%2E%2E",
        "/api/findings/hackerone/acme/leak%2Fextra",
    ] {
        let response = request(port, "GET", path, Some(&dana), None);
        assert_eq!(
            response.status, 403,
            "reviewer malformed {path}: {}",
            response.text()
        );
        assert_eq!(response.json()["error"], json!("forbidden"));
    }

    let malformed: [(&str, &str, Option<&[u8]>); 7] = [
        (
            "GET",
            "/api/findings/hackerone/./leak/assignments",
            None,
        ),
        (
            "POST",
            "/api/findings/hackerone/../leak/assignments",
            Some(b"{\"name\":\"dana\"}"),
        ),
        (
            "GET",
            "/api/findings/hackerone/acme/%2E%2E/assignments",
            None,
        ),
        (
            "GET",
            "/api/findings/hackerone%2Facme/leak/assignments",
            None,
        ),
        (
            "POST",
            "/api/findings/hackerone%2Facme/leak/assignments",
            Some(b"{\"name\":\"dana\"}"),
        ),
        (
            "POST",
            "/api/findings/hackerone%2Facme/leak/assignments/dana/remove",
            Some(b"{}"),
        ),
        (
            "POST",
            "/api/findings/hackerone/acme/leak/assignments/dana%2Fextra/remove",
            Some(b"{}"),
        ),
    ];
    for (method, path, body) in malformed {
        let response = request(port, method, path, Some(&admin), body);
        assert_eq!(
            response.status, 404,
            "admin malformed {method} {path}: {}",
            response.text()
        );
    }
    serve.shutdown();
}
