mod common;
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

const CAMPAIGN_TABLES: &[&str] = &[
    "campaign_budget_settings",
    "campaigns",
    "campaign_machine_joins",
    "campaign_machines",
    "campaign_sessions",
    "campaign_reported_findings",
    "campaign_stops",
    "campaign_slots",
    "campaign_requests",
    "campaign_grants",
];
const TOKEN: &str = "campaigns-test-token-0123456789";
const PASSWORD: &str = "correct horse battery staple";
const REVIEWER: &str = "dana";
const REVIEWER_PASSWORD: &str = "reviewer password phrase";

fn write_token(dir: &Path) -> PathBuf {
    let path = dir.join("server-token");
    std::fs::write(&path, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    path
}

struct Serve {
    child: Child,
    port: u16,
    #[allow(dead_code)]
    log: Arc<Mutex<String>>,
}

impl Serve {
    fn start(t: &T) -> Self {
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
        Serve { child, port, log }
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = Command::new("kill")
                .args(["-TERM", &self.child.id().to_string()])
                .status();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if self.child.try_wait().ok().flatten().is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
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
    fn cookie(&self) -> String {
        self.header("set-cookie")
            .expect("set-cookie header")
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string()
    }
}

fn http_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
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
    let mut headers_out = vec![];
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').expect("response header");
        headers_out.push((name.trim().to_string(), value.trim().to_string()));
    }
    let length = headers_out
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut out = vec![0u8; length];
    reader.read_exact(&mut out).unwrap();
    HttpResponse {
        status,
        headers: headers_out,
        body: out,
    }
}

struct Web {
    serve: Serve,
    admin: String,
    reviewer: String,
}

impl Web {
    fn start(t: &T) -> Web {
        Web::start_with(t, |_| {})
    }

    fn start_with(t: &T, setup: impl FnOnce(&T)) -> Web {
        t.init();
        setup(t);
        let serve = Serve::start(t);
        let port = serve.port;
        let origin = format!("http://127.0.0.1:{port}");
        let setup_body = json!({"password": PASSWORD}).to_string();
        let setup = http_request(
            port,
            "POST",
            "/api/auth/setup",
            &[
                ("Content-Type", "application/json"),
                ("Origin", origin.as_str()),
            ],
            Some(setup_body.as_bytes()),
        );
        assert_eq!(setup.status, 200, "setup: {}", setup.text());
        let admin = setup.cookie();
        let account_body = json!({"name": REVIEWER, "password": REVIEWER_PASSWORD}).to_string();
        let created = http_request(
            port,
            "POST",
            "/api/accounts",
            &[
                ("Content-Type", "application/json"),
                ("Origin", origin.as_str()),
                ("Cookie", admin.as_str()),
            ],
            Some(account_body.as_bytes()),
        );
        assert_eq!(created.status, 201, "create reviewer: {}", created.text());
        let login_body = json!({"name": REVIEWER, "password": REVIEWER_PASSWORD}).to_string();
        let login = http_request(
            port,
            "POST",
            "/api/auth/login",
            &[
                ("Content-Type", "application/json"),
                ("Origin", origin.as_str()),
            ],
            Some(login_body.as_bytes()),
        );
        assert_eq!(login.status, 200, "reviewer login: {}", login.text());
        let reviewer = login.cookie();
        Web {
            serve,
            admin,
            reviewer,
        }
    }

    fn admin(&self, method: &str, path: &str, body: Option<&Value>) -> HttpResponse {
        self.request(method, path, Some(&self.admin), body, &[])
    }

    fn reviewer(&self, method: &str, path: &str, body: Option<&Value>) -> HttpResponse {
        self.request(method, path, Some(&self.reviewer), body, &[])
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> HttpResponse {
        let origin = format!("http://127.0.0.1:{}", self.serve.port);
        let mut headers: Vec<(&str, &str)> = vec![];
        if let Some(cookie) = cookie {
            headers.push(("Cookie", cookie));
        }
        if method != "GET"
            && !extra
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("origin"))
        {
            headers.push(("Origin", &origin));
        }
        if body.is_some() {
            headers.push(("Content-Type", "application/json"));
        }
        headers.extend_from_slice(extra);
        let text = body.map(Value::to_string);
        http_request(
            self.serve.port,
            method,
            path,
            &headers,
            text.as_deref().map(str::as_bytes),
        )
    }
    fn plugin(&self, method: &str, path: &str, body: Option<&Value>) -> HttpResponse {
        let auth = format!("Bearer {TOKEN}");
        let text = body.map(Value::to_string);
        let mut headers = vec![("Authorization", auth.as_str())];
        if body.is_some() {
            headers.push(("Content-Type", "application/json"));
        }
        http_request(
            self.serve.port,
            method,
            path,
            &headers,
            text.as_deref().map(str::as_bytes),
        )
    }
}

fn checkin_for(machine: &str, campaign: Option<&str>) -> Value {
    json!({
        "api": 1,
        "machine": machine,
        "boot_id": "b-1",
        "zb_version": zb_core::API_VERSION,
        "ready": {"workspace": true, "model": true, "context_watch": true},
        "campaign": campaign,
        "sessions": [],
        "slots": [],
        "findings": [],
        "quota_wait_until": null,
        "warnings": [],
        "applied": [],
    })
}

fn checkin_body(campaign: Option<&str>) -> Value {
    checkin_for("hunt-box-1", campaign)
}

#[test]
fn init_migrates_a_v4_store_with_existing_data_to_the_campaign_schema() {
    let t = T::new();
    t.init();
    t.program("example-platform/example-program", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "example-platform/example-program/idor-export",
        "--title",
        "Example export finding",
    ]);

    // Put the store back to the shipped v4 schema while keeping its rows.
    let conn = t.db();
    let drop_statements: String = CAMPAIGN_TABLES
        .iter()
        .map(|table| format!("DROP TABLE IF EXISTS {table};"))
        .collect::<Vec<_>>()
        .join("\n");
    conn.execute_batch(&format!(
        "{drop_statements}\nUPDATE schema_version SET version = 4;"
    ))
    .unwrap();
    drop(conn);

    t.zb_ok(&["init"]);

    let conn = t.db();
    let version: i64 = conn
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, zb_core::store::SCHEMA_VERSION);

    for table in CAMPAIGN_TABLES {
        let present: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(present, 1, "migration created {table}");
    }
    let programs: i64 = conn
        .query_row("SELECT COUNT(*) FROM programs", [], |row| row.get(0))
        .unwrap();
    let findings: i64 = conn
        .query_row("SELECT COUNT(*) FROM findings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(programs, 1, "existing program data survives migration");
    assert_eq!(findings, 1, "existing finding data survives migration");

    // The migrated tables accept campaign rows.
    conn.execute(
        "INSERT INTO campaign_budget_settings (id, data) VALUES (1, '{}')",
        [],
    )
    .unwrap();
}

#[test]
fn init_migrates_a_v5_store_to_requests_and_grants_preserving_campaigns() {
    let t = T::new();
    t.init();
    let conn = t.db();
    conn.execute(
        "INSERT INTO campaigns (id, status, data) VALUES ('c-1', 'running', '{\"id\":\"c-1\",\"status\":\"running\"}')",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "DROP TABLE IF EXISTS campaign_requests;
         DROP TABLE IF EXISTS campaign_grants;
         UPDATE schema_version SET version = 5;",
    )
    .unwrap();
    drop(conn);
    t.zb_ok(&["init"]);
    let conn = t.db();
    let version: i64 = conn
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, zb_core::store::SCHEMA_VERSION);
    for table in ["campaign_requests", "campaign_grants"] {
        let present: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(present, 1, "migration created {table}");
    }
    let campaigns: i64 = conn
        .query_row("SELECT COUNT(*) FROM campaigns", [], |row| row.get(0))
        .unwrap();
    assert_eq!(campaigns, 1, "existing campaign survives migration");
}

#[test]
fn web_campaign_routes_follow_the_contract_and_are_admin_only() {
    let t = T::new();
    let web = Web::start(&t);
    let check_in = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(check_in.status, 200, "{}", check_in.text());

    let budgets = web.admin("GET", "/api/budgets", None);
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    assert_eq!(budgets.json()["warn_grace"]["percent"], json!(120));

    let settings = json!({
        "fleet": {
            "tokens": {"limit": 5000000, "mode": "warn"}
        },
        "machines": {
            "hunt-box-1": {
                "tokens": {"limit": 2000000, "mode": "warn"},
                "subagents": {"limit": 4}
            }
        },
        "warn_grace": {"percent": 120, "seconds": 300}
    });
    let saved = web.admin("POST", "/api/budgets", Some(&settings));
    assert_eq!(saved.status, 200, "{}", saved.text());
    assert_eq!(saved.json(), settings);
    assert!(saved.json()["fleet"].get("subagents").is_none());
    let bad = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({"fleet": {"tokens": {"limit": 1, "mode": "nope"}}})),
    );
    assert_eq!(bad.status, 400, "{}", bad.text());
    let fleet_subagents = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({"fleet": {"subagents": {"limit": 2}}, "machines": {}})),
    );
    assert_eq!(fleet_subagents.status, 400, "{}", fleet_subagents.text());
    let budgets = web.admin("GET", "/api/budgets", None);
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    assert!(budgets.json()["fleet"].get("subagents").is_none());
    let foreign_origin = web.request(
        "POST",
        "/api/budgets",
        Some(&web.admin),
        Some(&settings),
        &[("Origin", "http://elsewhere.example")],
    );
    assert_eq!(foreign_origin.status, 403);

    let unknown_coordinator = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Look at the export features.",
            "coordinator_machine": "ghost"
        })),
    );
    assert_eq!(
        unknown_coordinator.status,
        400,
        "{}",
        unknown_coordinator.text()
    );

    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Look at the export features.",
            "targets": ["app.example.com"],
            "coordinator_machine": "hunt-box-1",
            "permission_timeout_minutes": 30
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let campaign = created.json();
    assert_eq!(campaign["status"], json!("prepared"));
    assert_eq!(campaign["id"], json!("c-1"));
    assert_eq!(campaign["started_at"], Value::Null);
    assert_eq!(campaign["ended_at"], Value::Null);
    let id = campaign["id"].as_str().unwrap().to_string();

    let duplicate = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Another"
        })),
    );
    assert_eq!(duplicate.status, 409, "{}", duplicate.text());

    let updated = web.admin(
        "POST",
        &format!("/api/campaigns/{id}"),
        Some(&json!({
            "instruction": "Updated instruction",
            "targets": ["new.example.com"],
            "permission_timeout_minutes": 20,
            "programs": ["example-platform/other"],
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(updated.status, 200, "{}", updated.text());
    assert_eq!(updated.json()["instruction"], json!("Updated instruction"));
    assert_eq!(
        updated.json()["programs"],
        json!(["example-platform/other"])
    );

    let detail = web.admin("GET", &format!("/api/campaigns/{id}"), None);
    assert_eq!(detail.status, 200, "{}", detail.text());
    let detail = detail.json();
    assert_eq!(detail["campaign"]["id"], json!(id));
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(0));
    assert_eq!(detail["stops"], json!([]));
    assert!(detail.get("waiting").is_none());
    assert_eq!(detail["findings"], json!([]));
    assert_eq!(detail["grants"], json!([]));
    assert_eq!(detail["limits"][0]["scope"], json!("fleet"));

    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());
    assert_eq!(started.json()["status"], json!("running"));
    assert!(started.json()["started_at"].is_string());

    let second = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Next campaign",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(second.status, 201, "{}", second.text());
    let second_id = second.json()["id"].as_str().unwrap().to_string();
    let list = web.admin("GET", "/api/campaigns?limit=1&offset=0", None);
    assert_eq!(list.status, 200, "{}", list.text());
    let list = list.json();
    assert_eq!(list["count"], json!(1));
    assert_eq!(list["total"], json!(2));
    assert_eq!(list["campaigns"][0]["id"], json!(second_id));

    let conflicting_start = web.admin("POST", &format!("/api/campaigns/{second_id}/start"), None);
    assert_eq!(
        conflicting_start.status,
        409,
        "{}",
        conflicting_start.text()
    );

    let stopped = web.admin(
        "POST",
        &format!("/api/campaigns/{id}/stop"),
        Some(&json!({"mode": "force"})),
    );
    assert_eq!(stopped.status, 200, "{}", stopped.text());
    assert_eq!(stopped.json()["status"], json!("stopped"));
    let detail = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    let stop = &detail["stops"][0];
    assert_eq!(stop["scope"], json!("fleet"));
    assert_eq!(stop["cause"], json!("admin"));
    assert_eq!(stop["mode"], json!("force"));
    assert_eq!(stop["interrupt"], json!(true));
    assert!(stop.get("budget").is_none());

    let resumed = web.admin("POST", &format!("/api/campaigns/{id}/resume"), None);
    assert_eq!(resumed.status, 200, "{}", resumed.text());
    assert_eq!(resumed.json()["status"], json!("running"));
    let detail = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    assert_eq!(detail["stops"], json!([]));

    let stopped_again = web.admin(
        "POST",
        &format!("/api/campaigns/{id}/stop"),
        Some(&json!({})),
    );
    assert_eq!(stopped_again.status, 200, "{}", stopped_again.text());
    let ended = web.admin("POST", &format!("/api/campaigns/{second_id}/start"), None);
    assert_eq!(ended.status, 200, "{}", ended.text());
    let old = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    assert_eq!(old["campaign"]["status"], json!("ended"));
    assert!(old["campaign"]["ended_at"].is_string());

    let discarded = web.admin("DELETE", &format!("/api/campaigns/{id}"), None);
    assert_eq!(discarded.status, 409, "{}", discarded.text());

    let bad_limit = web.admin("GET", "/api/campaigns?limit=nope", None);
    assert_eq!(bad_limit.status, 400, "{}", bad_limit.text());
    let bad_offset = web.admin("GET", "/api/machines?offset=1.5", None);
    assert_eq!(bad_offset.status, 400, "{}", bad_offset.text());
    let wrong_method = web.admin("GET", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(wrong_method.status, 405, "{}", wrong_method.text());
    assert_eq!(wrong_method.header("allow"), Some("POST"));
    let wrong_budget_method = web.admin("PUT", "/api/budgets", None);
    assert_eq!(
        wrong_budget_method.status,
        405,
        "{}",
        wrong_budget_method.text()
    );
    assert_eq!(wrong_budget_method.header("allow"), Some("GET, POST"));
    let wrong_machine_method = web.admin("GET", "/api/machines/hunt-box-1", None);
    assert_eq!(wrong_machine_method.status, 405);
    assert_eq!(wrong_machine_method.header("allow"), Some("POST"));

    let prepared = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Discard me",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(prepared.status, 201, "{}", prepared.text());
    let prepared_id = prepared.json()["id"].as_str().unwrap().to_string();
    let foreign_delete = web.request(
        "DELETE",
        &format!("/api/campaigns/{prepared_id}"),
        Some(&web.admin),
        None,
        &[("Origin", "http://elsewhere.example")],
    );
    assert_eq!(foreign_delete.status, 403, "{}", foreign_delete.text());
    let deleted = web.admin("DELETE", &format!("/api/campaigns/{prepared_id}"), None);
    assert_eq!(deleted.status, 204, "{}", deleted.text());
    let gone = web.admin("GET", &format!("/api/campaigns/{prepared_id}"), None);
    assert_eq!(gone.status, 404, "{}", gone.text());

    let machines = web.admin("GET", "/api/machines", None);
    assert_eq!(machines.status, 200, "{}", machines.text());
    assert_eq!(machines.json()["count"], json!(1));
    let machine = web.admin(
        "POST",
        "/api/machines/hunt-box-2",
        Some(&json!({"auto_accept": true})),
    );
    assert_eq!(machine.status, 200, "{}", machine.text());
    let machine = machine.json();
    assert_eq!(machine["name"], json!("hunt-box-2"));
    assert_eq!(machine["auto_accept"], json!(true));
    assert_eq!(machine["healthy"], json!(false));
    assert_eq!(machine["problems"], json!(["no_check_in"]));
    assert_eq!(machine["subagent_cap"], Value::Null);
    assert_eq!(machine["work_blocked"], json!("unhealthy"));
    let machines = web.admin("GET", "/api/machines", None).json();
    assert_eq!(machines["total"], json!(2));
    let bad_toggle = web.admin(
        "POST",
        "/api/machines/hunt-box-2",
        Some(&json!({"auto_accept": "yes"})),
    );
    assert_eq!(bad_toggle.status, 400);

    // Every new web route is admin only: no session is 401, reviewer is 403.
    let routes: Vec<(&str, String)> = vec![
        ("GET", "/api/budgets".to_string()),
        ("POST", "/api/budgets".to_string()),
        ("GET", "/api/campaigns".to_string()),
        ("POST", "/api/campaigns".to_string()),
        ("GET", format!("/api/campaigns/{id}")),
        ("POST", format!("/api/campaigns/{id}")),
        ("DELETE", format!("/api/campaigns/{id}")),
        ("POST", format!("/api/campaigns/{id}/start")),
        ("POST", format!("/api/campaigns/{id}/stop")),
        ("POST", format!("/api/campaigns/{id}/resume")),
        ("GET", "/api/machines".to_string()),
        ("POST", "/api/machines/hunt-box-1".to_string()),
    ];
    for (method, path) in &routes {
        let unauth = web.request(method, path, None, None, &[]);
        assert_eq!(unauth.status, 401, "{method} {path}: {}", unauth.text());
        let denied = web.reviewer(method, path, None);
        assert_eq!(denied.status, 403, "{method} {path}: {}", denied.text());
    }

    let wrong = web.request(
        "GET",
        "/api/campaigns",
        None,
        None,
        &[("Authorization", "Bearer wrong-token")],
    );
    assert_eq!(wrong.status, 401);
}

#[test]
fn plugin_routes_require_bearer_refuse_origin_and_update_machines() {
    let t = T::new();
    let web = Web::start(&t);
    let body = checkin_body(None);

    let missing = http_request(
        web.serve.port,
        "POST",
        "/plugin/check-in",
        &[("Content-Type", "application/json")],
        Some(body.to_string().as_bytes()),
    );
    assert_eq!(missing.status, 401);
    let wrong_cookie = web.request(
        "POST",
        "/plugin/check-in",
        Some(&web.admin),
        Some(&body),
        &[],
    );
    assert_eq!(wrong_cookie.status, 401, "web session is not plugin auth");
    let origin = http_request(
        web.serve.port,
        "POST",
        "/plugin/check-in",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", "Bearer campaign-wrong"),
            ("Origin", "http://elsewhere.example"),
        ],
        Some(body.to_string().as_bytes()),
    );
    assert_eq!(origin.status, 401);
    let origin_ok = http_request(
        web.serve.port,
        "POST",
        "/plugin/check-in",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {TOKEN}")),
            ("Origin", "http://elsewhere.example"),
        ],
        Some(body.to_string().as_bytes()),
    );
    assert_eq!(origin_ok.status, 403, "{}", origin_ok.text());

    let response = web.plugin("POST", "/plugin/check-in", Some(&body));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"], Value::Null);
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(response["limits"], json!([]));
    assert_eq!(response["open_requests"], json!([]));
    assert_eq!(response["decisions"], json!([]));
    assert_eq!(response["gone_slots"], json!([]));

    let machines = web.admin("GET", "/api/machines", None).json();
    assert_eq!(machines["count"], json!(1));
    assert_eq!(machines["machines"][0]["healthy"], json!(true));

    let mut bad_api = body.clone();
    bad_api["api"] = json!(99);
    let response = web.plugin("POST", "/plugin/check-in", Some(&bad_api));
    assert_eq!(response.status, 409, "{}", response.text());
    let machines = web.admin("GET", "/api/machines", None).json();
    let machine = &machines["machines"][0];
    assert_eq!(machine["healthy"], json!(false));
    assert_eq!(machine["problems"], json!(["version"]));

    let mut missing_counts = body.clone();
    missing_counts["sessions"] = json!([{
        "session": "ses_a1",
        "parent": null,
        "role": "hunter",
        "state": "running",
        "tokens": {"input": 1, "output": 0, "reasoning": 0, "cache_read": 0, "cache_write": 0}
    }]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&missing_counts));
    assert_eq!(response.status, 400, "{}", response.text());
}

#[test]
fn plugin_slots_follow_the_contract_and_are_bearer_only() {
    let t = T::new();
    let web = Web::start(&t);
    let check_in = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(check_in.status, 200, "{}", check_in.text());
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {"hunt-box-1": {"subagents": {"limit": 1}}}
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    let campaign = web
        .admin(
            "POST",
            "/api/campaigns",
            Some(&json!({
                "programs": ["example-platform/example-program"],
                "instruction": "Look at the export features.",
                "targets": [],
                "coordinator_machine": "hunt-box-1"
            })),
        )
        .json();
    let id = campaign["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());

    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    let unauth = http_request(
        web.serve.port,
        "PUT",
        "/plugin/slots/s-1",
        &[("Content-Type", "application/json")],
        Some(slot_body.to_string().as_bytes()),
    );
    assert_eq!(unauth.status, 401);
    let denied = web.request(
        "PUT",
        "/plugin/slots/s-1",
        Some(&web.admin),
        Some(&slot_body),
        &[],
    );
    assert_eq!(denied.status, 401);

    let granted = web.plugin("PUT", "/plugin/slots/s-1", Some(&slot_body));
    assert_eq!(granted.status, 200, "{}", granted.text());
    let granted = granted.json();
    assert_eq!(granted["granted"], json!(true));
    assert!(granted["expires_at"].is_string());
    let repeated = web
        .plugin("PUT", "/plugin/slots/s-1", Some(&slot_body))
        .json();
    assert_eq!(repeated, granted);
    let capped = web.plugin(
        "PUT",
        "/plugin/slots/s-2",
        Some(&json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"})),
    );
    assert_eq!(
        capped.json(),
        json!({"granted": false, "reason": "machine_cap"})
    );

    let check_in = web.plugin(
        "POST",
        "/plugin/check-in",
        Some(&{
            let mut body = checkin_body(Some(&id));
            body["slots"] = json!(["s-1"]);
            body
        }),
    );
    assert_eq!(check_in.status, 200, "{}", check_in.text());
    assert_eq!(check_in.json()["gone_slots"], json!([]));

    let delete = web.plugin("DELETE", "/plugin/slots/s-1", None);
    assert_eq!(delete.status, 204, "{}", delete.text());
    let regrant = web.plugin(
        "PUT",
        "/plugin/slots/s-2",
        Some(&json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"})),
    );
    assert_eq!(regrant.json()["granted"], json!(true));
}

#[test]
fn campaign_coordinator_must_exist_and_be_healthy() {
    let t = T::new();
    let web = Web::start(&t);
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {"ghost": {"subagents": {"limit": 5}}}
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    let unknown = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Coordinator must exist",
            "coordinator_machine": "ghost"
        })),
    );
    assert_eq!(unknown.status, 400, "{}", unknown.text());
    let registered = web.admin(
        "POST",
        "/api/machines/ghost",
        Some(&json!({"auto_accept": true})),
    );
    assert_eq!(registered.status, 200, "{}", registered.text());
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Coordinator must be healthy",
            "coordinator_machine": "ghost"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let unhealthy_start = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(unhealthy_start.status, 409, "{}", unhealthy_start.text());
    let check_in = web.plugin(
        "POST",
        "/plugin/check-in",
        Some(&checkin_for("ghost", None)),
    );
    assert_eq!(check_in.status, 200, "{}", check_in.text());
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());
    assert_eq!(started.json()["coordinator_machine"], json!("ghost"));
}

#[test]
fn unhealthy_machine_gets_no_campaign_and_slots_refuse_unhealthy() {
    let t = T::new();
    let web = Web::start(&t);
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {"hunt-box-1": {"subagents": {"limit": 5}}}
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    let check_in = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(check_in.status, 200, "{}", check_in.text());
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Health gate",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    let granted = web.plugin("PUT", "/plugin/slots/s-1", Some(&slot_body));
    assert_eq!(granted.status, 200, "{}", granted.text());
    assert_eq!(granted.json()["granted"], json!(true));

    let mut unhealthy = checkin_body(Some(&id));
    unhealthy["ready"]["workspace"] = json!(false);
    unhealthy["slots"] = json!(["s-1"]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&unhealthy));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("running"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(
        response["limits"],
        json!([{"scope": "machine", "machine": "hunt-box-1", "budget": "subagents", "limit": 5, "used": 0}])
    );
    assert_eq!(response["gone_slots"], json!(["s-1"]));

    let refused = web.plugin("PUT", "/plugin/slots/s-2", Some(&slot_body));
    assert_eq!(refused.status, 200, "{}", refused.text());
    assert_eq!(
        refused.json(),
        json!({"granted": false, "reason": "unhealthy"})
    );
    let machines = web.admin("GET", "/api/machines", None).json();
    assert!(machines["machines"][0]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "workspace"));

    let healthy = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(Some(&id))));
    assert_eq!(healthy.status, 200, "{}", healthy.text());
    assert_eq!(healthy.json()["campaign"]["id"], json!(id));
    assert_eq!(
        healthy.json()["campaign"]["assignment"],
        json!({"coordinator": true, "orchestrator": true})
    );
    let granted = web.plugin("PUT", "/plugin/slots/s-2", Some(&slot_body));
    assert_eq!(granted.json()["granted"], json!(true));
}

#[test]
fn unhealthy_joined_machine_receives_operator_stop_and_never_joined_stays_null() {
    let t = T::new();
    let web = Web::start(&t);
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {
                "hunt-box-1": {"subagents": {"limit": 5}},
                "ghost": {"subagents": {"limit": 5}}
            }
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    let check_in = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(check_in.status, 200, "{}", check_in.text());
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Stop reaches unhealthy joined machine",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());
    let stopped = web.admin(
        "POST",
        &format!("/api/campaigns/{id}/stop"),
        Some(&json!({"mode": "force"})),
    );
    assert_eq!(stopped.status, 200, "{}", stopped.text());

    let mut unhealthy = checkin_body(Some(&id));
    unhealthy["ready"]["workspace"] = json!(false);
    let response = web.plugin("POST", "/plugin/check-in", Some(&unhealthy));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("stopped"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"]["scope"], json!("fleet"));
    assert_eq!(response["stop"]["cause"], json!("admin"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));
    assert_eq!(
        response["limits"],
        json!([{"scope": "machine", "machine": "hunt-box-1", "budget": "subagents", "limit": 5, "used": 0}])
    );

    let mut never_joined = checkin_for("ghost", Some(&id));
    never_joined["ready"]["model"] = json!(false);
    let response = web.plugin("POST", "/plugin/check-in", Some(&never_joined));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"], Value::Null);
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(response["limits"], json!([]));
    let machines = web.admin("GET", "/api/machines", None).json();
    let ghost = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("ghost"))
        .expect("ghost registered");
    assert_eq!(
        ghost["assignment"],
        json!({"coordinator": false, "orchestrator": false})
    );

    let healthy = web.plugin(
        "POST",
        "/plugin/check-in",
        Some(&checkin_for("ghost", Some(&id))),
    );
    assert_eq!(healthy.status, 200, "{}", healthy.text());
    assert_eq!(healthy.json()["campaign"]["id"], json!(id));
    assert_eq!(
        healthy.json()["campaign"]["assignment"],
        json!({"coordinator": false, "orchestrator": true})
    );
}

#[test]
fn finding_created_by_cli_during_campaign_moves_the_count() {
    let t = T::new();
    let web = Web::start(&t);
    t.program("example-platform/example-program", &[]);
    let check_in = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(check_in.status, 200, "{}", check_in.text());
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {"findings": {
                "limit": 2,
                "mode": "soft",
                "counts_from": "provisional"
            }},
            "machines": {"hunt-box-1": {"subagents": {"limit": 5}}}
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Creation counts",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());

    t.zb_ok(&[
        "finding",
        "new",
        "example-platform/example-program/id-created",
        "--title",
        "Created at poc verified",
        "--state",
        "poc_verified",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "example-platform/example-program/id-default",
        "--title",
        "Created at provisional",
    ]);
    let ref_created = "example-platform/example-program/id-created";
    let ref_default = "example-platform/example-program/id-default";
    let mut body = checkin_body(Some(&id));
    body["findings"] = json!([ref_created, ref_default]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&body));
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["stop"]["budget"], json!("findings"));
    let detail = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    assert_eq!(detail["findings"], json!([ref_created, ref_default]));
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(2));
    assert_eq!(detail["campaign"]["status"], json!("stopped"));

    let default_budget = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {"findings": {"limit": 2, "mode": "soft"}},
            "machines": {"hunt-box-1": {"subagents": {"limit": 5}}}
        })),
    );
    assert_eq!(default_budget.status, 200, "{}", default_budget.text());
    let detail = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    assert_eq!(detail["findings"], json!([ref_created]));
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"], json!([]));

    let limited = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {"findings": {"limit": 1, "mode": "soft"}},
            "machines": {"hunt-box-1": {"subagents": {"limit": 5}}}
        })),
    );
    assert_eq!(limited.status, 200, "{}", limited.text());
    let detail = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));
    assert_eq!(detail["stops"][0]["budget"], json!("findings"));
}

fn permission_request(
    campaign: &str,
    session: &str,
    tool: &str,
    target: &str,
    detail: &str,
) -> Value {
    json!({
        "campaign": campaign,
        "machine": "hunt-box-1",
        "boot_id": "b-1",
        "session": session,
        "kind": "permission",
        "tool": tool,
        "target": target,
        "detail": detail,
    })
}

#[test]
fn web_and_plugin_request_routes_follow_the_contract_and_admin_gates() {
    let t = T::new();
    let web = Web::start(&t);
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {"hunt-box-1": {"subagents": {"limit": 5}}}
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    let idle = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(idle.status, 200, "{}", idle.text());
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Look at the export features.",
            "targets": ["app.example.com"],
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());

    let mut with_session = checkin_body(Some(&id));
    with_session["sessions"] = json!([{
        "session": "ses_a1",
        "parent": null,
        "role": "hunter",
        "state": "running",
        "counts": true,
        "tokens": {"input": 1, "output": 0, "reasoning": 0, "cache_read": 0, "cache_write": 0}
    }]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&with_session));
    assert_eq!(response.status, 200, "{}", response.text());

    let target = "curl https://app.example.com/export";
    let request = web.plugin(
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_1",
        Some(&permission_request(
            &id,
            "ses_a1",
            "shell",
            target,
            "Fetch the export file.",
        )),
    );
    assert_eq!(request.status, 200, "{}", request.text());
    let request = request.json();
    assert_eq!(request["id"], json!("r-hunt-box-1-per_1"));
    assert_eq!(request["status"], json!("pending"));
    assert_eq!(request["role"], json!("hunter"));
    assert!(request["deadline"].is_string());
    assert_eq!(request["target"], json!(target));
    assert_eq!(request["target_truncated"], json!(false));
    assert_eq!(request["target_redacted"], json!(false));
    assert_eq!(request["detail"], json!("Fetch the export file."));
    assert_eq!(request["questions"], json!([]));
    assert_eq!(request["task"], Value::Null);

    let repeated = web.plugin(
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_1",
        Some(&permission_request(
            &id,
            "ses_a1",
            "shell",
            target,
            "Fetch the export file.",
        )),
    );
    assert_eq!(repeated.status, 200, "{}", repeated.text());
    assert_eq!(repeated.json()["status"], json!("pending"));

    let listing = web.admin("GET", "/api/requests?status=pending", None);
    assert_eq!(listing.status, 200, "{}", listing.text());
    let listing = listing.json();
    assert_eq!(listing["count"], json!(1));
    assert_eq!(listing["total"], json!(1));
    let listed = &listing["requests"][0];
    assert_eq!(listed["id"], json!("r-hunt-box-1-per_1"));
    assert_eq!(listed["campaign"], json!(id));
    assert_eq!(listed["machine"], json!("hunt-box-1"));
    assert_eq!(listed["session"], json!("ses_a1"));
    assert_eq!(listed["kind"], json!("permission"));
    assert_eq!(listed["tool"], json!("shell"));
    assert_eq!(listed["status"], json!("pending"));
    assert_eq!(listed["outcome"], Value::Null);
    let limited = web.admin("GET", "/api/requests?status=pending&limit=nope", None);
    assert_eq!(limited.status, 400, "{}", limited.text());
    let bad_status = web.admin("GET", "/api/requests?status=nope", None);
    assert_eq!(bad_status.status, 400, "{}", bad_status.text());

    // Admin gate for the new web routes and bearer-only for the plugin routes.
    for (method, path) in [
        ("GET", "/api/requests?status=pending".to_string()),
        (
            "POST",
            "/api/requests/r-hunt-box-1-per_1/decision".to_string(),
        ),
        ("POST", format!("/api/campaigns/{id}/grants/g-1/revoke")),
    ] {
        let unauth = web.request(method, &path, None, None, &[]);
        assert_eq!(unauth.status, 401, "{method} {path}: {}", unauth.text());
        let denied = web.reviewer(method, &path, None);
        assert_eq!(denied.status, 403, "{method} {path}: {}", denied.text());
    }
    let no_token = http_request(
        web.serve.port,
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_1",
        &[("Content-Type", "application/json")],
        Some(
            permission_request(&id, "ses_a1", "shell", target, "")
                .to_string()
                .as_bytes(),
        ),
    );
    assert_eq!(no_token.status, 401);
    let cookie = web.request(
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_1",
        Some(&web.admin),
        Some(&permission_request(&id, "ses_a1", "shell", target, "")),
        &[],
    );
    assert_eq!(cookie.status, 401);
    let origin = http_request(
        web.serve.port,
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_1",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {TOKEN}")),
            ("Origin", "http://elsewhere.example"),
        ],
        Some(
            permission_request(&id, "ses_a1", "shell", target, "")
                .to_string()
                .as_bytes(),
        ),
    );
    assert_eq!(origin.status, 403, "{}", origin.text());

    let decided = web.admin(
        "POST",
        "/api/requests/r-hunt-box-1-per_1/decision",
        Some(&json!({"decision": "approve_campaign"})),
    );
    assert_eq!(decided.status, 200, "{}", decided.text());
    let decided = decided.json();
    assert_eq!(decided["status"], json!("decided"));
    assert_eq!(decided["outcome"], json!("approved_campaign"));
    let duplicate = web.admin(
        "POST",
        "/api/requests/r-hunt-box-1-per_1/decision",
        Some(&json!({"decision": "approve_campaign"})),
    );
    assert_eq!(duplicate.status, 200, "{}", duplicate.text());
    assert_eq!(duplicate.json()["deduplicated"], json!(true));
    let different = web.admin(
        "POST",
        "/api/requests/r-hunt-box-1-per_1/decision",
        Some(&json!({"decision": "refuse"})),
    );
    assert_eq!(different.status, 409, "{}", different.text());
    let bad_decision = web.admin(
        "POST",
        "/api/requests/r-hunt-box-1-per_1/decision",
        Some(&json!({"decision": "answer", "answers": [["x"]]})),
    );
    assert_eq!(bad_decision.status, 409, "{}", bad_decision.text());

    let detail = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    assert_eq!(detail["grants"][0]["id"], json!("g-1"));
    assert_eq!(detail["grants"][0]["tool"], json!("shell"));
    assert_eq!(detail["grants"][0]["target"], json!(target));
    let revoked = web.admin(
        "POST",
        &format!("/api/campaigns/{id}/grants/g-1/revoke"),
        None,
    );
    assert_eq!(revoked.status, 204, "{}", revoked.text());
    let gone = web.admin(
        "POST",
        &format!("/api/campaigns/{id}/grants/g-1/revoke"),
        None,
    );
    assert_eq!(gone.status, 404, "{}", gone.text());

    let response = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(Some(&id))));
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json()["decisions"],
        json!([{"id": "r-hunt-box-1-per_1", "outcome": "approved_campaign"}])
    );
    let mut applied = checkin_body(Some(&id));
    applied["applied"] = json!(["r-hunt-box-1-per_1"]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&applied));
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["decisions"], json!([]));

    let needs = web.plugin(
        "PUT",
        "/plugin/requests/r-hunt-box-1-neu_1",
        Some(&json!({
            "campaign": id,
            "machine": "hunt-box-1",
            "boot_id": "b-1",
            "session": "ses_a1",
            "kind": "needs_you",
            "detail": "Needs a second account to continue.",
            "task": "41"
        })),
    );
    assert_eq!(needs.status, 200, "{}", needs.text());
    assert_eq!(needs.json()["deadline"], Value::Null);
    let response = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(Some(&id))));
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json()["open_requests"],
        json!([{"id": "r-hunt-box-1-neu_1", "kind": "needs_you", "task": "41"}])
    );
    let done = web.admin(
        "POST",
        "/api/requests/r-hunt-box-1-neu_1/decision",
        Some(&json!({"decision": "done", "message": "Account created: deadbolt://example-vault/example-item/password"})),
    );
    assert_eq!(done.status, 200, "{}", done.text());
    assert_eq!(done.json()["outcome"], json!("done"));
    let response = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(Some(&id))));
    assert_eq!(response.status, 200, "{}", response.text());
    let decisions = response.json()["decisions"].clone();
    let needs = decisions
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == json!("r-hunt-box-1-neu_1"))
        .unwrap();
    assert_eq!(needs["outcome"], json!("done"));
    assert_eq!(needs["task"], json!("41"));
    assert_eq!(
        needs["message"],
        json!("Account created: deadbolt://example-vault/example-item/password")
    );

    let pending = web.plugin(
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_2",
        Some(&permission_request(&id, "ses_a1", "shell", target, "")),
    );
    assert_eq!(pending.status, 200, "{}", pending.text());
    assert_eq!(pending.json()["status"], json!("pending"));
    let withdrawn = web.plugin("DELETE", "/plugin/requests/r-hunt-box-1-per_2", None);
    assert_eq!(withdrawn.status, 204, "{}", withdrawn.text());
    let withdrawn = web.plugin("DELETE", "/plugin/requests/r-hunt-box-1-per_2", None);
    assert_eq!(withdrawn.status, 204, "{}", withdrawn.text());
    let gone_list = web
        .admin("GET", "/api/requests?status=withdrawn", None)
        .json();
    assert_eq!(gone_list["total"], json!(1));
}

#[test]
fn new_pending_request_notifies_discord_in_the_background_without_leaking_the_webhook() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let fake_port = listener.local_addr().unwrap().port();
    let (sender, receiver) = std::sync::mpsc::channel::<(String, Vec<u8>)>();
    let fake = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 1024];
        let head_end = loop {
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0, "connection closed before request head");
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break position;
            }
        };
        let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
        let length: usize = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while buffer.len() < head_end + 4 + length {
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0, "connection closed before request body");
            buffer.extend_from_slice(&chunk[..read]);
        }
        let body = buffer[head_end + 4..head_end + 4 + length].to_vec();
        let _ = sender.send((head, body));
        // Chunked response: exchange() refuses this shape, read_head() accepts it.
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
            )
            .unwrap();
        stream.flush().unwrap();
    });

    let t = T::new();
    let secret_url = format!("http://127.0.0.1:{fake_port}/api/webhooks/1/secret-webhook-token");
    let webhook_file = t.tmp.join("discord-webhook");
    let web = Web::start_with(&t, |t| {
        std::fs::write(&webhook_file, format!("{secret_url}\n")).unwrap();
        std::fs::set_permissions(&webhook_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        t.write_json(
            &t.root.join("config.json"),
            &json!({
                "server": {
                    "origin": "http://public.example/zb",
                    "webhook_file": webhook_file.display().to_string(),
                }
            }),
        );
    });
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {"hunt-box-1": {"subagents": {"limit": 5}}}
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    let idle = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(idle.status, 200, "{}", idle.text());
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Notify once.",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());

    let response = web.plugin(
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_1",
        Some(&permission_request(
            &id,
            "ses_a1",
            "shell",
            "echo request-target-marker",
            "request-detail-marker",
        )),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    let (head, body) = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("discord webhook was not called");
    assert!(
        head.starts_with("POST /api/webhooks/1/secret-webhook-token HTTP/1.1"),
        "{head}"
    );
    let payload: Value = serde_json::from_slice(&body).unwrap();
    let content = payload["content"].as_str().unwrap();
    assert!(content.contains("A request is waiting"), "{content}");
    assert!(
        content.contains("http://public.example/zb/permissions"),
        "{content}"
    );
    assert!(!content.contains("request-target-marker"), "{content}");
    assert!(!content.contains("request-detail-marker"), "{content}");
    fake.join().unwrap();

    let log = web.serve.log.lock().unwrap().clone();
    assert!(
        !log.contains("secret-webhook-token"),
        "webhook leaked: {log}"
    );
    assert!(!log.contains(&secret_url), "webhook leaked: {log}");
}

#[test]
fn excluded_machine_web_and_plugin_routes_follow_the_contract() {
    let t = T::new();
    let web = Web::start(&t);
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {
                "hunt-box-1": {"subagents": {"limit": 5}},
                "hunt-box-2": {"subagents": {"limit": 5}}
            }
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    assert_eq!(
        web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)))
            .status,
        200
    );
    assert_eq!(
        web.plugin(
            "POST",
            "/plugin/check-in",
            Some(&checkin_for("hunt-box-2", None)),
        )
        .status,
        200
    );
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Exclude a machine.",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    assert_eq!(
        web.admin("POST", &format!("/api/campaigns/{id}/start"), None)
            .status,
        200
    );
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    let slot = web.plugin("PUT", "/plugin/slots/s-1", Some(&slot_body));
    assert_eq!(slot.json()["granted"], json!(true));

    let no_auth = web.request(
        "POST",
        "/api/machines/hunt-box-1",
        None,
        Some(&json!({"excluded": true})),
        &[],
    );
    assert_eq!(no_auth.status, 401);
    let reviewer = web.reviewer(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"excluded": true})),
    );
    assert_eq!(reviewer.status, 403);
    let excluded = web.admin(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"excluded": true})),
    );
    assert_eq!(excluded.status, 200, "{}", excluded.text());
    assert_eq!(excluded.json()["excluded"], json!(true));
    let machines = web.admin("GET", "/api/machines", None).json();
    let machine = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-1"))
        .unwrap();
    assert_eq!(machine["excluded"], json!(true));

    let mut joined = checkin_body(Some(&id));
    joined["slots"] = json!(["s-1"]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&joined));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("running"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(response["gone_slots"], json!([]));
    assert!(response["limits"].is_array());
    let slots: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(slots, 1, "an excluded machine keeps its held slot");

    let fresh = web.plugin(
        "PUT",
        "/plugin/slots/s-2",
        Some(&json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"})),
    );
    assert_eq!(fresh.status, 200, "{}", fresh.text());
    assert_eq!(
        fresh.json(),
        json!({"granted": false, "reason": "excluded"})
    );

    // Excluded wins over unhealthy for held slots and for the new-slot reason.
    let mut excluded_unhealthy = checkin_body(Some(&id));
    excluded_unhealthy["ready"]["workspace"] = json!(false);
    excluded_unhealthy["slots"] = json!(["s-1"]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&excluded_unhealthy));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["gone_slots"], json!([]));
    let held: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(held, 1, "excluded keeps a held slot even when unhealthy");
    let repeated = web.plugin("PUT", "/plugin/slots/s-1", Some(&slot_body));
    assert_eq!(repeated.status, 200, "{}", repeated.text());
    assert_eq!(repeated.json()["granted"], json!(true));
    let excluded_new = web.plugin(
        "PUT",
        "/plugin/slots/s-excluded-new",
        Some(&json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a5"})),
    );
    assert_eq!(excluded_new.status, 200, "{}", excluded_new.text());
    assert_eq!(
        excluded_new.json(),
        json!({"granted": false, "reason": "excluded"}),
        "excluded wins over unhealthy for a new slot"
    );

    let stopped = web.admin(
        "POST",
        &format!("/api/campaigns/{id}/stop"),
        Some(&json!({"mode": "force"})),
    );
    assert_eq!(stopped.status, 200, "{}", stopped.text());
    let response = web.plugin("POST", "/plugin/check-in", Some(&joined));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"]["status"], json!("stopped"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"]["cause"], json!("admin"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));
    assert_eq!(response["gone_slots"], json!([]));
    let after_stop = web.plugin(
        "PUT",
        "/plugin/slots/s-3",
        Some(&json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a3"})),
    );
    assert_eq!(
        after_stop.json(),
        json!({"granted": false, "reason": "stopped"}),
        "stopped wins over excluded"
    );

    let next = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Another campaign.",
            "coordinator_machine": null
        })),
    );
    assert_eq!(next.status, 201, "{}", next.text());
    let next_id = next.json()["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{next_id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());
    assert_eq!(
        started.json()["coordinator_machine"],
        json!("hunt-box-2"),
        "an excluded machine is never picked"
    );
    let response = web.plugin(
        "POST",
        "/plugin/check-in",
        Some(&checkin_body(Some(&next_id))),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["campaign"], Value::Null);
    let still_excluded = web.admin("GET", "/api/machines", None).json();
    let machine = still_excluded["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-1"))
        .unwrap();
    assert_eq!(
        machine["excluded"],
        json!(true),
        "setting survives campaigns"
    );
    let fresh_next = web.plugin(
        "PUT",
        "/plugin/slots/s-4",
        Some(&json!({"campaign": next_id, "machine": "hunt-box-1", "session": "ses_a4"})),
    );
    assert_eq!(
        fresh_next.json(),
        json!({"granted": false, "reason": "excluded"})
    );

    let stopped_next = web.admin(
        "POST",
        &format!("/api/campaigns/{next_id}/stop"),
        Some(&json!({"mode": "force"})),
    );
    assert_eq!(stopped_next.status, 200, "{}", stopped_next.text());
    let named = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Named excluded coordinator.",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(named.status, 201, "{}", named.text());
    let named_id = named.json()["id"].as_str().unwrap().to_string();
    let refused = web.admin("POST", &format!("/api/campaigns/{named_id}/start"), None);
    assert_eq!(refused.status, 409, "{}", refused.text());
    assert!(refused.text().contains("excluded"), "{}", refused.text());
}

#[test]
fn no_cap_machine_web_routes_refuse_work_and_report_reason() {
    let t = T::new();
    let web = Web::start(&t);
    let budgets = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {"hunt-box-1": {"subagents": {"limit": 2}}}
        })),
    );
    assert_eq!(budgets.status, 200, "{}", budgets.text());
    assert_eq!(
        web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)))
            .status,
        200
    );
    assert_eq!(
        web.plugin(
            "POST",
            "/plugin/check-in",
            Some(&checkin_for("hunt-box-2", None)),
        )
        .status,
        200
    );

    let machines = web.admin("GET", "/api/machines", None).json();
    let machine = |name: &str| {
        machines["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == json!(name))
            .unwrap()
            .clone()
    };
    assert_eq!(machine("hunt-box-1")["subagent_cap"], json!(2));
    assert_eq!(machine("hunt-box-1")["work_blocked"], Value::Null);
    assert_eq!(machine("hunt-box-2")["subagent_cap"], Value::Null);
    assert_eq!(
        machine("hunt-box-2")["work_blocked"],
        json!("no_subagent_cap")
    );
    assert_eq!(machine("hunt-box-2")["healthy"], json!(true));
    assert_eq!(machine("hunt-box-2")["problems"], json!([]));

    let toggled = web.admin(
        "POST",
        "/api/machines/hunt-box-2",
        Some(&json!({"auto_accept": true})),
    );
    assert_eq!(toggled.status, 200, "{}", toggled.text());
    assert_eq!(toggled.json()["subagent_cap"], Value::Null);
    assert_eq!(toggled.json()["work_blocked"], json!("no_subagent_cap"));

    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "No cap gets no work.",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let started = web.admin("POST", &format!("/api/campaigns/{id}/start"), None);
    assert_eq!(started.status, 200, "{}", started.text());

    let no_cap_checkin = web.plugin(
        "POST",
        "/plugin/check-in",
        Some(&checkin_for("hunt-box-2", Some(&id))),
    );
    assert_eq!(no_cap_checkin.status, 200, "{}", no_cap_checkin.text());
    assert_eq!(no_cap_checkin.json()["campaign"], Value::Null);
    let no_cap_slot = web.plugin(
        "PUT",
        "/plugin/slots/s-no-cap",
        Some(&json!({"campaign": id, "machine": "hunt-box-2", "session": "ses_b1"})),
    );
    assert_eq!(no_cap_slot.status, 200, "{}", no_cap_slot.text());
    assert_eq!(
        no_cap_slot.json(),
        json!({"granted": false, "reason": "no_cap"})
    );

    let coordinator = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(Some(&id))));
    assert_eq!(coordinator.status, 200, "{}", coordinator.text());
    assert_eq!(
        coordinator.json()["campaign"]["assignment"],
        json!({"coordinator": true, "orchestrator": true})
    );
    let slot = web.plugin(
        "PUT",
        "/plugin/slots/s-1",
        Some(&json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"})),
    );
    assert_eq!(slot.json()["granted"], json!(true));

    // Removing the cap mid-campaign keeps the running slot and refuses new ones.
    let removed = web.admin(
        "POST",
        "/api/budgets",
        Some(&json!({
            "fleet": {},
            "machines": {"hunt-box-1": {"tokens": {"limit": 1000, "mode": "warn"}}}
        })),
    );
    assert_eq!(removed.status, 200, "{}", removed.text());
    let mut after = checkin_body(Some(&id));
    after["slots"] = json!(["s-1"]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&after));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["gone_slots"], json!([]));
    let held: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(held, 1);
    let new_slot = web.plugin(
        "PUT",
        "/plugin/slots/s-2",
        Some(&json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"})),
    );
    assert_eq!(
        new_slot.json(),
        json!({"granted": false, "reason": "no_cap"})
    );

    let stopped = web.admin(
        "POST",
        &format!("/api/campaigns/{id}/stop"),
        Some(&json!({"mode": "force"})),
    );
    assert_eq!(stopped.status, 200, "{}", stopped.text());
    let named = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "No cap coordinator.",
            "coordinator_machine": "hunt-box-2"
        })),
    );
    assert_eq!(named.status, 201, "{}", named.text());
    let named_id = named.json()["id"].as_str().unwrap().to_string();
    let refused = web.admin("POST", &format!("/api/campaigns/{named_id}/start"), None);
    assert_eq!(refused.status, 409, "{}", refused.text());
    assert!(
        refused.text().contains("subagent cap"),
        "{}",
        refused.text()
    );
}

#[test]
fn plugin_check_in_rejects_overlong_campaign_and_id_lists() {
    let t = T::new();
    let web = Web::start(&t);
    let id_limit = 1024usize;
    let list_limit = 4096usize;
    let big = "x".repeat(id_limit + 1);

    let mut campaign = checkin_body(None);
    campaign["campaign"] = json!(big);
    let response = web.plugin("POST", "/plugin/check-in", Some(&campaign));
    assert_eq!(response.status, 400, "{}", response.text());

    for key in ["slots", "findings", "applied"] {
        let mut body = checkin_body(None);
        body[key] = json!([big.clone()]);
        let response = web.plugin("POST", "/plugin/check-in", Some(&body));
        assert_eq!(response.status, 400, "{key}: {}", response.text());

        let mut body = checkin_body(None);
        body[key] = json!(vec!["x".to_string(); list_limit + 1]);
        let response = web.plugin("POST", "/plugin/check-in", Some(&body));
        assert_eq!(response.status, 400, "{key} list: {}", response.text());
    }
}

#[test]
fn machine_model_and_stop_routes_follow_the_contract() {
    let t = T::new();
    let web = Web::start(&t);
    let model_a = json!({"providerID": "example-provider", "id": "example-model-a"});
    let model_b = json!({"providerID": "example-provider", "id": "example-model-b"});
    let mut body = checkin_body(None);
    body["models"] = json!([model_a, model_b]);
    body["current_model"] = model_a.clone();
    let response = web.plugin("POST", "/plugin/check-in", Some(&body));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["model"], Value::Null);
    assert_eq!(response["stop"], Value::Null);

    let machines = web.admin("GET", "/api/machines", None).json();
    let machine = &machines["machines"][0];
    assert_eq!(machine["model"], Value::Null);
    assert_eq!(machine["current_model"], model_a);
    assert_eq!(machine["models"], json!([model_a, model_b]));
    assert_eq!(machine["stop"], Value::Null);
    assert!(machine.get("model_error").is_none());

    // Unknown machine is 404 for model/resume.
    let unknown = web.admin(
        "POST",
        "/api/machines/ghost",
        Some(&json!({"model": model_a})),
    );
    assert_eq!(unknown.status, 404, "{}", unknown.text());
    let unknown = web.admin(
        "POST",
        "/api/machines/ghost",
        Some(&json!({"resume": true})),
    );
    assert_eq!(unknown.status, 404, "{}", unknown.text());
    // Unknown model is 400.
    let bad = web.admin(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"model": {"providerID": "example-provider", "id": "nope"}})),
    );
    assert_eq!(bad.status, 400, "{}", bad.text());
    // Set model.
    let chosen = web.admin(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"model": model_b})),
    );
    assert_eq!(chosen.status, 200, "{}", chosen.text());
    assert_eq!(chosen.json()["model"], model_b);

    // model_error sets a machine stop; check-in returns the machine stop and chosen model.
    let mut error = body.clone();
    error["current_model"] = model_b.clone();
    error["model_error"] = json!({"id": "err-1", "reason": "model", "detail": "switch failed"});
    let response = web.plugin("POST", "/plugin/check-in", Some(&error));
    assert_eq!(response.status, 200, "{}", response.text());
    let response = response.json();
    assert_eq!(response["model"], model_b);
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["machine"], json!("hunt-box-1"));
    assert_eq!(response["stop"]["cause"], json!("model"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));
    assert!(response["stop"].get("budget").is_none());
    let machines = web.admin("GET", "/api/machines", None).json();
    let machine = &machines["machines"][0];
    assert_eq!(machine["stop"]["reason"], json!("model"));
    assert_eq!(machine["stop"]["detail"], json!("switch failed"));
    assert_eq!(machine["work_blocked"], json!("model"));

    // Setting the same model keeps the stop; a different one clears it.
    let same = web.admin(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"model": model_b})),
    );
    assert_eq!(same.status, 200, "{}", same.text());
    assert_eq!(same.json()["stop"]["reason"], json!("model"));
    let different = web.admin(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"model": model_a})),
    );
    assert_eq!(different.status, 200, "{}", different.text());
    assert_eq!(different.json()["stop"], Value::Null);

    // A stale error id is ignored after the stop was cleared.
    let response = web.plugin("POST", "/plugin/check-in", Some(&error));
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["stop"], Value::Null);

    // Quota stop and resume.
    let mut quota = body.clone();
    quota["current_model"] = model_a.clone();
    quota["model_error"] =
        json!({"id": "err-2", "reason": "quota", "detail": "provider quota exhausted"});
    let response = web.plugin("POST", "/plugin/check-in", Some(&quota));
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["stop"]["cause"], json!("quota"));
    let resumed = web.admin(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"resume": true})),
    );
    assert_eq!(resumed.status, 200, "{}", resumed.text());
    assert_eq!(resumed.json()["stop"], Value::Null);
    let resumed_again = web.admin(
        "POST",
        "/api/machines/hunt-box-1",
        Some(&json!({"resume": true})),
    );
    assert_eq!(resumed_again.status, 200, "{}", resumed_again.text());

    // Campaign detail has no waiting field.
    let created = web.admin(
        "POST",
        "/api/campaigns",
        Some(&json!({
            "programs": ["example-platform/example-program"],
            "instruction": "Look at the export features.",
            "coordinator_machine": "hunt-box-1"
        })),
    );
    assert_eq!(created.status, 201, "{}", created.text());
    let id = created.json()["id"].as_str().unwrap().to_string();
    let detail = web
        .admin("GET", &format!("/api/campaigns/{id}"), None)
        .json();
    assert!(detail.get("waiting").is_none());

    // Over-limit model fields are 400.
    let big = "x".repeat(1025);
    let mut over = body.clone();
    over["models"] = json!([{"providerID": "example-provider", "id": big}]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&over));
    assert_eq!(response.status, 400, "{}", response.text());
    let mut over = body.clone();
    over["model_error"] = json!({"id": big, "reason": "model", "detail": "x"});
    let response = web.plugin("POST", "/plugin/check-in", Some(&over));
    assert_eq!(response.status, 400, "{}", response.text());
    let mut over = body.clone();
    over["model_error"] =
        json!({"id": "err-3", "reason": "model", "detail": "x".repeat(16 * 1024 + 1)});
    let response = web.plugin("POST", "/plugin/check-in", Some(&over));
    assert_eq!(response.status, 400, "{}", response.text());
}

#[test]
fn fleet_cli_leaves_start_stop_resume_and_decide_requests() {
    let t = T::new();
    let web = Web::start(&t);
    let check_in = web.plugin("POST", "/plugin/check-in", Some(&checkin_body(None)));
    assert_eq!(check_in.status, 200, "{}", check_in.text());
    t.zb_ok(&[
        "fleet",
        "set-budgets",
        "--budgets",
        r#"{"fleet": {}, "machines": {"hunt-box-1": {"subagents": {"limit": 5}}}}"#,
    ]);

    let created: Value = serde_json::from_str(&t.zb_ok(&[
        "fleet",
        "create-campaign",
        "--instruction",
        "Look at the export features.",
        "--coordinator-machine",
        "hunt-box-1",
    ]))
    .unwrap();
    let id = created["id"].as_str().expect("campaign id").to_string();
    let started: Value = serde_json::from_str(&t.zb_ok(&["fleet", "start-campaign", &id])).unwrap();
    assert_eq!(started["status"], json!("running"));
    let stopped: Value =
        serde_json::from_str(&t.zb_ok(&["fleet", "stop-campaign", &id, "--mode", "warn"])).unwrap();
    assert_eq!(stopped["status"], json!("stopped"));
    let resumed: Value =
        serde_json::from_str(&t.zb_ok(&["fleet", "resume-campaign", &id])).unwrap();
    assert_eq!(resumed["status"], json!("running"));

    let mut with_session = checkin_body(Some(&id));
    with_session["sessions"] = json!([{
        "session": "ses_a1",
        "parent": null,
        "role": "hunter",
        "state": "running",
        "counts": true,
        "tokens": {"input": 1, "output": 0, "reasoning": 0, "cache_read": 0, "cache_write": 0}
    }]);
    let response = web.plugin("POST", "/plugin/check-in", Some(&with_session));
    assert_eq!(response.status, 200, "{}", response.text());
    let request = web.plugin(
        "PUT",
        "/plugin/requests/r-hunt-box-1-per_1",
        Some(&permission_request(
            &id,
            "ses_a1",
            "shell",
            "curl https://app.example.com/export",
            "Fetch the export file.",
        )),
    );
    assert_eq!(request.status, 200, "{}", request.text());

    let listing: Value =
        serde_json::from_str(&t.zb_ok(&["fleet", "list-requests", "--status", "pending"])).unwrap();
    assert_eq!(listing["total"], json!(1));
    let decided: Value = serde_json::from_str(&t.zb_ok(&[
        "fleet",
        "decide-request",
        "r-hunt-box-1-per_1",
        "--decision",
        "approve_campaign",
    ]))
    .unwrap();
    assert_eq!(decided["status"], json!("decided"));
    assert_eq!(decided["outcome"], json!("approved_campaign"));
}
