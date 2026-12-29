//! YesWeHack public API fetcher: program mapping, VDP disclosure and live gate.

mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

fn program_json(public: bool) -> Value {
    json!({
        "slug": "acme",
        "title": "Acme Bounty",
        "type": "bug-bounty",
        "status": "published",
        "bounty": true,
        "vdp": false,
        "public": public,
        "disabled": false,
        "archived": false,
        "rules": "Only test assets you own. Do not pivot.",
        "rules_html": "<p>Only test assets you own. Do not pivot.</p>",
        "scopes": [
            {"scope": "api.acme.example", "scope_type": "web-application", "asset_value": "HIGH"},
            {"scope": "www.acme.example", "scope_type": "web-application", "asset_value": "LOW"}
        ],
        "out_of_scope": ["Client sites", "Third-party services"],
        "reward_grid_low": {
            "bounty_low": null,
            "bounty_medium": null,
            "bounty_high": null,
            "bounty_critical": null
        },
        "reward_grid_high": {
            "bounty_low": 100,
            "bounty_medium": 300,
            "bounty_high": 1000,
            "bounty_critical": 5000
        },
        "reward_grid_default": {
            "bounty_low": 50,
            "bounty_medium": 150,
            "bounty_high": 400,
            "bounty_critical": 2000
        },
        "qualifying_vulnerability": ["SQL Injection (SQLi)"],
        "non_qualifying_vulnerability": ["Self-XSS"],
        "user_agent": "acme-researcher",
        "vpn_active": true,
        "business_unit": {"name": "Acme", "description": "Acme vendor"}
    })
}

fn vdp_json() -> Value {
    json!({
        "languages": [
            {"code": "en", "default": true},
            {"code": "fr-fr"}
        ],
        "pageOrder": ["p1"],
        "pages": {"p1": {"blockOrder": ["b1", "b2"]}},
        "blocks": {
            "b1": {
                "typename": "TEXT",
                "content": {
                    "en": "<h1>Disclosure Policy</h1>",
                    "fr-fr": "<h1>Politique de divulgation</h1>"
                }
            },
            "b2": {
                "typename": "TEXT",
                "content": {
                    "en": "<p>Use test accounts only.</p>",
                    "fr-fr": "<p>Utilisez des comptes de test.</p>"
                }
            }
        }
    })
}

fn spawn_yeswehack_stub() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let paths2 = paths.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut buf: Vec<u8> = vec![];
            let mut chunk = [0u8; 4096];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let text = String::from_utf8_lossy(&buf).to_string();
            let mut path = String::new();
            for line in text.lines() {
                if line.starts_with("GET ") {
                    path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                }
            }
            paths2.lock().unwrap().push(path.clone());
            let (status, content_type, body): (&str, &str, Vec<u8>) = match path.as_str() {
                "/programs/acme" => (
                    "200 OK",
                    "application/json",
                    program_json(true).to_string().into_bytes(),
                ),
                "/programs/private" => (
                    "200 OK",
                    "application/json",
                    program_json(false).to_string().into_bytes(),
                ),
                "/programs/bad" => ("200 OK", "application/json", b"{}".to_vec()),
                "/vdp/content.json" => (
                    "200 OK",
                    "application/json",
                    vdp_json().to_string().into_bytes(),
                ),
                "/generic" => (
                    "200 OK",
                    "text/html; charset=utf-8",
                    b"<html><body><h1>Generic Page</h1><p>Generic body text.</p></body></html>"
                        .to_vec(),
                ),
                _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
            };
            let head = format!(
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                status,
                content_type,
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
    (format!("http://127.0.0.1:{}", port), paths)
}

fn snapshot_list(t: &T, subject: &[&str]) -> Vec<Value> {
    let mut args: Vec<&str> = vec!["snapshot", "list"];
    args.extend_from_slice(subject);
    args.push("--json");
    serde_json::from_str(&t.zb_ok(&args)).unwrap()
}

fn snapshot_show(t: &T, subject: &[&str], kind: &str, name: &str, form: &str) -> String {
    let mut args: Vec<&str> = vec!["snapshot", "show"];
    args.extend_from_slice(subject);
    args.extend_from_slice(&["--kind", kind, "--name", name, "--form", form]);
    t.zb_ok(&args)
}

fn seed_open_program(t: &T, program: &str, asset: &str) {
    t.init();
    t.program(program, &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        program,
        "offers_bounties=true",
        &format!("scope={}", json!([{"asset": asset, "bounty": true}])),
    ]);
    let directory = t.root.join("programs").join(program);
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let policy = json!({
        "fetched_at": utc_now(),
        "source": "test",
        "sha256": policy_text_sha256("# Policy"),
    });
    t.zb_ok(&["program", "set", program, &format!("policy={}", policy)]);
    t.seed_snapshots(program);
}

#[test]
fn yeswehack_policy_fetch_maps_public_program_and_snapshots() {
    let t = T::new();
    let (base, paths) = spawn_yeswehack_stub();
    t.init();
    t.program("yeswehack/acme", &[("state", "open")]);
    let env = [("ZB_YESWEHACK_API_BASE", base.as_str())];
    t.zb_ok_env(&["policy", "fetch", "acme"], &env);

    assert!(
        paths.lock().unwrap().iter().any(|p| p == "/programs/acme"),
        "{:?}",
        paths.lock().unwrap()
    );
    let directory = t.root.join("programs/yeswehack/acme");
    let record = t.read_json(&directory.join("program.json"));
    assert_eq!(record["platform"], "yeswehack");
    assert_eq!(record["handle"], "acme");
    assert_eq!(record["offers_bounties"], true);
    assert_eq!(
        record["policy"]["source"],
        format!("{}/programs/acme", base)
    );
    let rows = record["payout"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{}", record);
    assert_eq!(rows[0]["name"], "high");
    assert_eq!(rows[0]["low"], 100);
    assert_eq!(rows[0]["critical"], 5000);
    assert_eq!(rows[1]["name"], "default");
    let scopes = record["scope"].as_array().unwrap();
    assert_eq!(scopes.len(), 4, "{}", record);
    assert_eq!(scopes[0]["asset"], "api.acme.example");
    assert_eq!(scopes[0]["bounty"], true);
    assert_eq!(scopes[0]["submission"], true);
    assert_eq!(scopes[0]["payout_row"], "high");
    assert_eq!(scopes[1]["asset"], "www.acme.example");
    assert_eq!(scopes[1]["payout_row"], "default");
    assert_eq!(scopes[2]["asset"], "Client sites");
    assert_eq!(scopes[2]["bounty"], false);
    assert_eq!(scopes[2]["submission"], false);
    let policy_md = fs::read_to_string(directory.join("policy.md")).unwrap();
    assert!(
        policy_md.contains("Only test assets you own. Do not pivot."),
        "{}",
        policy_md
    );
    assert!(
        policy_md.contains(&format!("source: {}/programs/acme", base)),
        "{}",
        policy_md
    );

    let snaps = snapshot_list(&t, &["--program", "yeswehack/acme"]);
    let rules = snaps
        .iter()
        .find(|s| s["kind"] == "rules" && s["name"] == "policy")
        .expect("rules/policy snapshot");
    assert_eq!(rules["source"], format!("{}/programs/acme", base));
    assert!(rules["text_bytes"].as_i64().unwrap() > 0);
    for kind in ["scope", "program", "rewards", "excluded", "testing"] {
        let entry = snaps
            .iter()
            .find(|s| s["kind"] == kind && s["name"] == "yeswehack")
            .unwrap_or_else(|| panic!("missing {} yeswehack snapshot: {:?}", kind, snaps));
        assert_eq!(entry["source"], format!("{}/programs/acme", base));
        assert!(entry["text_bytes"].as_i64().unwrap() > 0, "{}", entry);
    }
    let rules_html = snapshot_show(
        &t,
        &["--program", "yeswehack/acme"],
        "rules",
        "policy",
        "html",
    );
    assert!(
        rules_html.contains("<p>Only test assets you own. Do not pivot.</p>"),
        "{}",
        rules_html
    );
    let scope_text = snapshot_show(
        &t,
        &["--program", "yeswehack/acme"],
        "scope",
        "yeswehack",
        "text",
    );
    assert!(scope_text.contains("api.acme.example"), "{}", scope_text);
    assert!(scope_text.contains("web-application"), "{}", scope_text);
    let rewards_text = snapshot_show(
        &t,
        &["--program", "yeswehack/acme"],
        "rewards",
        "yeswehack",
        "text",
    );
    assert!(rewards_text.contains("- high: low=100"), "{}", rewards_text);
    assert!(
        rewards_text.contains("- SQL Injection (SQLi)"),
        "{}",
        rewards_text
    );
    let excluded_text = snapshot_show(
        &t,
        &["--program", "yeswehack/acme"],
        "excluded",
        "yeswehack",
        "text",
    );
    assert!(
        excluded_text.contains("- Client sites"),
        "{}",
        excluded_text
    );
    assert!(excluded_text.contains("- Self-XSS"), "{}", excluded_text);
    let testing_text = snapshot_show(
        &t,
        &["--program", "yeswehack/acme"],
        "testing",
        "yeswehack",
        "text",
    );
    assert!(
        testing_text.contains("User agent: acme-researcher"),
        "{}",
        testing_text
    );
    assert!(
        testing_text.contains("VPN active: true"),
        "{}",
        testing_text
    );
}

#[test]
fn yeswehack_policy_fetch_rejects_a_response_without_a_slug() {
    let t = T::new();
    let (base, _paths) = spawn_yeswehack_stub();
    t.init();
    t.program("yeswehack/bad", &[("state", "open")]);
    let env = [("ZB_YESWEHACK_API_BASE", base.as_str())];
    let (code, out, err) = t.run_env(&["policy", "fetch", "bad"], &env);
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(
        err.contains("yeswehack program response missing slug"),
        "{}",
        err
    );
    let directory = t.root.join("programs/yeswehack/bad");
    let record = t.read_json(&directory.join("program.json"));
    assert!(record["policy"].is_null(), "{}", record);
    assert!(snapshot_list(&t, &["--program", "yeswehack/bad"]).is_empty());
}

#[test]
fn yeswehack_vdp_snapshot_fetch_uses_public_content_json_without_url() {
    let t = T::new();
    let (base, paths) = spawn_yeswehack_stub();
    t.init();
    t.zb_ok(&["platform", "add", "yeswehack", "--name", "YesWeHack"]);
    let vdp_url = format!("{}/vdp/content.json", base);
    let env = [("ZB_YESWEHACK_VDP_URL", vdp_url.as_str())];
    t.zb_ok_env(
        &[
            "snapshot",
            "fetch",
            "--platform",
            "yeswehack",
            "--kind",
            "disclosure",
            "--name",
            "disclosure",
        ],
        &env,
    );
    assert!(
        paths
            .lock()
            .unwrap()
            .iter()
            .any(|p| p == "/vdp/content.json"),
        "{:?}",
        paths.lock().unwrap()
    );
    let snaps = snapshot_list(&t, &["--platform", "yeswehack"]);
    let entry = snaps
        .iter()
        .find(|s| s["kind"] == "disclosure" && s["name"] == "disclosure")
        .expect("disclosure snapshot");
    assert_eq!(entry["source"], vdp_url);
    let text = snapshot_show(
        &t,
        &["--platform", "yeswehack"],
        "disclosure",
        "disclosure",
        "text",
    );
    assert!(text.contains("Disclosure Policy"), "{}", text);
    assert!(text.contains("Use test accounts only."), "{}", text);
    assert!(!text.contains("Politique"), "{}", text);
    let html = snapshot_show(
        &t,
        &["--platform", "yeswehack"],
        "disclosure",
        "disclosure",
        "html",
    );
    assert!(html.contains("<h1>Disclosure Policy</h1>"), "{}", html);
    assert!(!html.contains("Politique"), "{}", html);
}

#[test]
fn yeswehack_vdp_snapshot_fetch_accepts_explicit_vdp_url_and_keeps_generic_url() {
    let t = T::new();
    let (base, _paths) = spawn_yeswehack_stub();
    t.init();
    t.zb_ok(&["platform", "add", "yeswehack", "--name", "YesWeHack"]);
    let vdp_url = format!("{}/vdp/content.json", base);
    let env = [("ZB_YESWEHACK_VDP_URL", vdp_url.as_str())];
    t.zb_ok_env(
        &[
            "snapshot",
            "fetch",
            "--platform",
            "yeswehack",
            "--kind",
            "disclosure",
            "--name",
            "explicit",
            "--url",
            &vdp_url,
        ],
        &env,
    );
    let text = snapshot_show(
        &t,
        &["--platform", "yeswehack"],
        "disclosure",
        "explicit",
        "text",
    );
    assert!(text.contains("Disclosure Policy"), "{}", text);
    assert!(!text.contains("\"blocks\""), "{}", text);

    let generic_url = format!("{}/generic", base);
    t.zb_ok_env(
        &[
            "snapshot",
            "fetch",
            "--platform",
            "yeswehack",
            "--kind",
            "disclosure",
            "--name",
            "generic",
            "--url",
            &generic_url,
        ],
        &env,
    );
    let generic = snapshot_show(
        &t,
        &["--platform", "yeswehack"],
        "disclosure",
        "generic",
        "text",
    );
    assert!(generic.contains("Generic body text."), "{}", generic);
    let snaps = snapshot_list(&t, &["--platform", "yeswehack"]);
    let entry = snaps
        .iter()
        .find(|s| s["kind"] == "disclosure" && s["name"] == "generic")
        .unwrap();
    assert_eq!(entry["source"], generic_url);
}

#[test]
fn yeswehack_live_gate_reads_public_program_scope() {
    let t = T::new();
    let (base, _paths) = spawn_yeswehack_stub();
    seed_open_program(&t, "yeswehack/acme", "api.acme.example");
    let env = [("ZB_YESWEHACK_API_BASE", base.as_str())];
    let (code, out, err) = t.run_env(
        &[
            "gate",
            "check",
            "yeswehack/acme",
            "--asset",
            "api.acme.example",
            "--live",
            "--json",
        ],
        &env,
    );
    let payload: Value = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["result"], "PASS", "{}", payload);
    assert_eq!(payload["live"]["status"], "checked", "{}", payload);
    assert_eq!(payload["live"]["source"], format!("{}/programs/acme", base));
    assert_eq!(payload["live"]["covering_row"]["asset"], "api.acme.example");
}

#[test]
fn yeswehack_live_gate_blocks_a_private_program() {
    let t = T::new();
    let (base, _paths) = spawn_yeswehack_stub();
    seed_open_program(&t, "yeswehack/private", "api.acme.example");
    let env = [("ZB_YESWEHACK_API_BASE", base.as_str())];
    let (code, out, err) = t.run_env(
        &[
            "gate",
            "check",
            "yeswehack/private",
            "--asset",
            "api.acme.example",
            "--live",
            "--json",
        ],
        &env,
    );
    let payload: Value = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], "BLOCKED", "{}", payload);
    let reasons: Vec<&str> = payload["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        reasons.contains(&"live scope: program is not public"),
        "{:?}",
        reasons
    );
}
