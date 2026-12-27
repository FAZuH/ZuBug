//! Program and platform page snapshots: storage, versioning, limits, paging,
//! the pre-hunt gate and the isolated `zb serve` HTTP MCP surface.

mod common;
use std::io::Read;
use std::io::Write;
use std::net::TcpListener;
use std::net::TcpStream;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use serde_json::json;
use serde_json::Value;

const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("array")
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect()
}

/// A program with a policy snapshot and a matching scope, absent page snapshots.
fn open_program(t: &T) {
    t.init();
    t.zb_ok(&["platform", "add", "hackerone", "--name", "HackerOne"]);
    t.program("hackerone/acme", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "offers_bounties=true",
        &format!(
            "scope={}",
            json!([{"asset": "api.acme.com", "bounty": true}])
        ),
    ]);
    let directory = t.root.join("programs/hackerone/acme");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let policy = json!({
        "fetched_at": utc_now(),
        "source": "test",
        "sha256": policy_text_sha256("# Policy"),
    });
    t.zb_ok(&["program", "set", "acme", &format!("policy={}", policy)]);
}

fn snapshot_save(
    t: &T,
    subject: &[&str],
    kind: &str,
    name: &str,
    source: &str,
    text_body: &str,
    html_body: &str,
) -> Value {
    let mut args: Vec<String> = vec!["snapshot".to_string(), "save".to_string()];
    args.extend(subject.iter().map(|s| s.to_string()));
    args.extend([
        "--kind".to_string(),
        kind.to_string(),
        "--name".to_string(),
        name.to_string(),
        "--source".to_string(),
        source.to_string(),
        "--text".to_string(),
        text_body.to_string(),
        "--html".to_string(),
        html_body.to_string(),
    ]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out, err) = t.run(&refs);
    assert_eq!(code, 0, "snapshot save {:?} failed: {}", args, err);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{} {}: {}", out, err, e))
}

fn snapshot_save_not_stated(t: &T, subject: &[&str], kind: &str, name: &str) -> Value {
    let mut args: Vec<String> = vec!["snapshot".to_string(), "save".to_string()];
    args.extend(subject.iter().map(|s| s.to_string()));
    args.extend([
        "--kind".to_string(),
        kind.to_string(),
        "--name".to_string(),
        name.to_string(),
        "--source".to_string(),
        "https://hackerone.test/page".to_string(),
        "--not-stated".to_string(),
    ]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out, err) = t.run(&refs);
    assert_eq!(code, 0, "snapshot save {:?} failed: {}", args, err);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{} {}: {}", out, err, e))
}

fn snapshot_mark_wall(t: &T, subject: &[&str], kind: &str, name: &str) -> Value {
    let mut args: Vec<String> = vec!["snapshot".to_string(), "save".to_string()];
    args.extend(subject.iter().map(|s| s.to_string()));
    args.extend([
        "--kind".to_string(),
        kind.to_string(),
        "--name".to_string(),
        name.to_string(),
        "--source".to_string(),
        "https://hackerone.test/page".to_string(),
        "--login-wall".to_string(),
    ]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out, err) = t.run(&refs);
    assert_eq!(code, 0, "snapshot save --login-wall {:?} failed: {}", args, err);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{} {}: {}", out, err, e))
}

fn payload_b64(text: &str, html: &str) -> String {
    let raw = json!({"text": text, "html": html}).to_string();
    zb_core::snapshots::base64_encode(raw.as_bytes())
}

fn doctor_warnings(t: &T) -> Vec<String> {
    let (_, out, err) = t.run(&["doctor", "--json"]);
    let doctor: Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("doctor JSON: {} {}", e, err));
    texts(&doctor["warnings"])
}

fn snapshot_gaps(t: &T) -> Value {
    serde_json::from_str(&t.zb_ok(&["snapshot", "gaps", "--json"])).unwrap()
}

fn run_with_stdin(t: &T, args: &[&str], input: &str) -> (i32, String, String) {
    let mut cmd = Command::new(zb_bin());
    cmd.arg("--root").arg(&t.root).args(args);
    isolate_zb_env(&mut cmd, &t.home);
    internal_marker(&mut cmd);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait zb");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn html_stub(body: &'static str) -> String {
    html_stub_path("/page", body)
}

fn html_stub_path(path: &str, body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}{}", listener.local_addr().unwrap(), path);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    url
}

fn redirect_stub(location: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/page", listener.local_addr().unwrap());
    let location = location.to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                location
            );
        }
    });
    url
}

#[derive(Clone)]
struct FakeCdpConfig {
    final_url: String,
    status: u16,
    omit_status: bool,
    redirect_hops: Vec<String>,
    text_polls: Vec<String>,
    html: String,
    password_visible: bool,
    username_visible: bool,
    send_ping: bool,
    pending_xhr_polls: Option<usize>,
    never_finish_xhr: bool,
    never_settle: bool,
    navigate_error: Option<String>,
    settle_navigation: Option<(String, u16)>,
    settle_failed: Option<(String, String)>,
}

impl FakeCdpConfig {
    fn new() -> Self {
        Self {
            final_url: String::new(),
            status: 200,
            omit_status: false,
            redirect_hops: vec![],
            text_polls: vec!["Visible page text".to_string()],
            html: "<html><body><p>Visible page text</p></body></html>".to_string(),
            password_visible: false,
            username_visible: false,
            send_ping: false,
            pending_xhr_polls: None,
            never_finish_xhr: false,
            never_settle: false,
            navigate_error: None,
            settle_navigation: None,
            settle_failed: None,
        }
    }
}

struct FakeCdpHandle {
    port: u16,
    host_headers: Arc<Mutex<Vec<String>>>,
    target_closed: Arc<AtomicBool>,
    pong_received: Arc<AtomicBool>,
}

impl FakeCdpHandle {
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

#[derive(Default)]
struct FakeCdpState {
    text_polls: usize,
    xhr_finished: bool,
}

fn spawn_fake_cdp(config: FakeCdpConfig) -> FakeCdpHandle {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let host_headers = Arc::new(Mutex::new(Vec::new()));
    let target_closed = Arc::new(AtomicBool::new(false));
    let pong_received = Arc::new(AtomicBool::new(false));
    let text_polls = Arc::new(AtomicUsize::new(0));
    let host_headers2 = host_headers.clone();
    let target_closed2 = target_closed.clone();
    let pong_received2 = pong_received.clone();
    let text_polls2 = text_polls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let Some(request) = read_http_request(&mut stream) else {
                continue;
            };
            let first_line = request.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("");
            let host = request
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    if key.eq_ignore_ascii_case("host") {
                        Some(value.trim().to_string())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            host_headers2.lock().unwrap().push(host);
            if path == "/json/version" {
                let body = json!({
                    "webSocketDebuggerUrl": "ws://localhost:1/devtools/browser/fake"
                })
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                continue;
            }
            if path == "/devtools/browser/fake" {
                let key = request
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        if key.eq_ignore_ascii_case("sec-websocket-key") {
                            Some(value.trim().to_string())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default();
                let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
                let response = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                    accept
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                let mut state = FakeCdpState::default();
                loop {
                    match read_ws_frame(&mut stream) {
                        Ok(Some((opcode, payload))) => match opcode {
                            1 => {
                                if let Ok(message) = serde_json::from_slice::<Value>(&payload) {
                                    if handle_fake_cdp_command(
                                        &mut stream,
                                        &config,
                                        &mut state,
                                        &message,
                                        &target_closed2,
                                        &pong_received2,
                                        &text_polls2,
                                    )
                                    .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                            8 => {
                                let _ = write_ws_frame(&mut stream, 8, &[]);
                                break;
                            }
                            9 => {
                                let _ = write_ws_frame(&mut stream, 10, &payload);
                            }
                            _ => {}
                        },
                        _ => break,
                    }
                }
                continue;
            }
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    FakeCdpHandle {
        port,
        host_headers,
        target_closed,
        pong_received,
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(&buf).to_string())
    }
}

fn read_ws_frame(stream: &mut TcpStream) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; 2];
    match stream.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let opcode = header[0] & 0x0f;
    let masked = header[1] & 0x80 != 0;
    let mut len = (header[1] & 0x7f) as u64;
    if len == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext)?;
        len = u16::from_be_bytes(ext) as u64;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext)?;
        len = u64::from_be_bytes(ext);
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; len as usize];
    stream.read_exact(&mut payload)?;
    if masked {
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index % 4];
        }
    }
    Ok(Some((opcode, payload)))
}

fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | (opcode & 0x0f));
    if payload.len() < 126 {
        frame.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame)?;
    stream.flush()
}

fn send_cdp_result(stream: &mut TcpStream, id: u64, result: Value) -> std::io::Result<()> {
    let message = json!({"id": id, "result": result});
    write_ws_frame(stream, 1, message.to_string().as_bytes())
}

fn send_cdp_event(stream: &mut TcpStream, event: &Value) -> std::io::Result<()> {
    write_ws_frame(stream, 1, event.to_string().as_bytes())
}

fn handle_fake_cdp_command(
    stream: &mut TcpStream,
    config: &FakeCdpConfig,
    state: &mut FakeCdpState,
    message: &Value,
    target_closed: &AtomicBool,
    pong_received: &AtomicBool,
    text_polls_counter: &AtomicUsize,
) -> std::io::Result<()> {
    let id = message.get("id").and_then(Value::as_u64).unwrap_or(0);
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    match method {
        "Target.createTarget" => send_cdp_result(stream, id, json!({"targetId": "T1"}))?,
        "Target.attachToTarget" => send_cdp_result(stream, id, json!({"sessionId": "S1"}))?,
        "Target.closeTarget" => {
            target_closed.store(true, Ordering::SeqCst);
            send_cdp_result(stream, id, json!({"success": true}))?;
        }
        "Page.enable" => {
            if config.send_ping {
                write_ws_frame(stream, 9, b"ping")?;
                if let Ok(Some((opcode, payload))) = read_ws_frame(stream) {
                    if opcode == 10 && payload == b"ping" {
                        pong_received.store(true, Ordering::SeqCst);
                    }
                }
            }
            send_cdp_result(stream, id, json!({}))?;
        }
        "Network.enable" => send_cdp_result(stream, id, json!({}))?,
        "Page.navigate" => {
            let requested_url = message
                .get("params")
                .and_then(|params| params.get("url"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(error) = &config.navigate_error {
                send_cdp_result(stream, id, json!({"frameId": "F1", "errorText": error}))?;
                return Ok(());
            }
            send_cdp_result(stream, id, json!({"frameId": "F1"}))?;
            let final_url = if !config.final_url.is_empty() {
                config.final_url.clone()
            } else {
                config
                    .redirect_hops
                    .last()
                    .cloned()
                    .unwrap_or_else(|| requested_url.clone())
            };
            send_cdp_event(
                stream,
                &json!({
                    "method": "Network.requestWillBeSent",
                    "params": {
                        "requestId": "D1",
                        "type": "Document",
                        "request": {"url": requested_url},
                    }
                }),
            )?;
            for hop in &config.redirect_hops {
                send_cdp_event(
                    stream,
                    &json!({
                        "method": "Network.requestWillBeSent",
                        "params": {
                            "requestId": "D1",
                            "type": "Document",
                            "request": {"url": hop},
                            "redirectResponse": {"url": requested_url, "status": 302},
                        }
                    }),
                )?;
            }
            let mut response = json!({"url": final_url.clone()});
            if !config.omit_status {
                response["status"] = json!(config.status);
            }
            send_cdp_event(
                stream,
                &json!({
                    "method": "Network.responseReceived",
                    "params": {
                        "requestId": "D1",
                        "type": "Document",
                        "response": response,
                    }
                }),
            )?;
            send_cdp_event(
                stream,
                &json!({
                    "method": "Network.loadingFinished",
                    "params": {"requestId": "D1"},
                }),
            )?;
            send_cdp_event(
                stream,
                &json!({
                    "method": "Page.frameNavigated",
                    "params": {"frame": {"id": "F1", "url": final_url}},
                }),
            )?;
            if config.pending_xhr_polls.is_some() || config.never_finish_xhr {
                send_cdp_event(
                    stream,
                    &json!({
                        "method": "Network.requestWillBeSent",
                        "params": {
                            "requestId": "X1",
                            "type": "XHR",
                            "request": {"url": format!("{}/api", final_url)},
                        }
                    }),
                )?;
            }
            send_cdp_event(
                stream,
                &json!({
                    "method": "Page.loadEventFired",
                    "params": {"timestamp": 1.0},
                }),
            )?;
        }
        "Runtime.evaluate" => {
            let expression = message
                .get("params")
                .and_then(|params| params.get("expression"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if expression.contains("password") && expression.contains("username") {
                let reason = if config.password_visible {
                    "password"
                } else if config.username_visible {
                    "username"
                } else {
                    ""
                };
                send_cdp_result(
                    stream,
                    id,
                    json!({"result": {"type": "string", "value": reason}}),
                )?;
            } else if expression.contains("password") {
                send_cdp_result(
                    stream,
                    id,
                    json!({"result": {"type": "boolean", "value": config.password_visible}}),
                )?;
            } else if expression.contains("outerHTML") {
                send_cdp_result(
                    stream,
                    id,
                    json!({"result": {"type": "string", "value": config.html}}),
                )?;
            } else {
                let poll = state.text_polls;
                state.text_polls += 1;
                text_polls_counter.store(state.text_polls, Ordering::SeqCst);
                let text = if config.never_settle {
                    format!("changing text {}", poll)
                } else if config.text_polls.is_empty() {
                    "Visible page text".to_string()
                } else {
                    config.text_polls[poll.min(config.text_polls.len() - 1)].clone()
                };
                send_cdp_result(
                    stream,
                    id,
                    json!({"result": {"type": "string", "value": text}}),
                )?;
                if let Some(needed) = config.pending_xhr_polls {
                    if state.text_polls >= needed && !state.xhr_finished {
                        state.xhr_finished = true;
                        send_cdp_event(
                            stream,
                            &json!({
                                "method": "Network.loadingFinished",
                                "params": {"requestId": "X1"},
                            }),
                        )?;
                    }
                }
                if let Some((url, status)) = &config.settle_navigation {
                    if state.text_polls == 1 {
                        send_cdp_event(
                            stream,
                            &json!({
                                "method": "Network.requestWillBeSent",
                                "params": {
                                    "requestId": "D2",
                                    "type": "Document",
                                    "frameId": "F1",
                                    "request": {"url": url},
                                }
                            }),
                        )?;
                        send_cdp_event(
                            stream,
                            &json!({
                                "method": "Network.responseReceived",
                                "params": {
                                    "requestId": "D2",
                                    "type": "Document",
                                    "response": {"url": url, "status": status},
                                }
                            }),
                        )?;
                        send_cdp_event(
                            stream,
                            &json!({
                                "method": "Network.loadingFinished",
                                "params": {"requestId": "D2"},
                            }),
                        )?;
                        send_cdp_event(
                            stream,
                            &json!({
                                "method": "Page.frameNavigated",
                                "params": {"frame": {"id": "F1", "url": url}},
                            }),
                        )?;
                    }
                }
                if let Some((url, error)) = &config.settle_failed {
                    if state.text_polls == 1 {
                        send_cdp_event(
                            stream,
                            &json!({
                                "method": "Network.requestWillBeSent",
                                "params": {
                                    "requestId": "D2",
                                    "type": "Document",
                                    "frameId": "F1",
                                    "request": {"url": url},
                                }
                            }),
                        )?;
                        send_cdp_event(
                            stream,
                            &json!({
                                "method": "Network.loadingFailed",
                                "params": {
                                    "requestId": "D2",
                                    "type": "Document",
                                    "errorText": error,
                                }
                            }),
                        )?;
                    }
                }
            }
        }
        _ => send_cdp_result(stream, id, json!({}))?,
    }
    Ok(())
}

fn login_env<'a>(cdp_url: &'a str, hosts: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("ZB_LOGIN_BROWSER_CDP_URL", cdp_url),
        ("ZB_LOGIN_BROWSER_HOSTS", hosts),
        ("ZB_LOGIN_BROWSER_CAP_MS", "1000"),
        ("ZB_LOGIN_BROWSER_SETTLE_MS", "100"),
        ("ZB_LOGIN_BROWSER_LOCK_WAIT_MS", "100"),
    ]
}

fn login_fetch(t: &T, env: &[(&str, &str)], name: &str, url: &str) -> (i32, String, String) {
    t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            name,
            "--url",
            url,
            "--login",
        ],
        env,
    )
}

fn gate(t: &T, program: &str, asset: &str) -> (i32, Value) {
    let (code, out, err) = t.run(&["gate", "check", program, "--asset", asset, "--json"]);
    let payload = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{} {}", out, err));
    (code, payload)
}

#[test]
fn snapshots_version_prune_validate_and_enforce_limits() {
    let t = T::new();
    open_program(&t);

    t.zb_ok(&["config", "set", "snapshots.versions=2"]);

    let first = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\r\nline",
        "<p>Scope</p>",
    );
    assert_eq!(first["subject_kind"], json!("program"));
    assert_eq!(first["subject"], json!("hackerone/acme"));
    assert_eq!(first["version"], json!(1));
    assert_eq!(first["changed"], json!(true));
    assert_eq!(first["kept_versions"], json!(1));
    assert_eq!(first["sha256"].as_str().unwrap().len(), 64);

    // A BOM and line-ending differences are the same page.
    let same = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope?fresh",
        "\u{FEFF}Scope\nline",
        "<p>Scope</p>",
    );
    assert_eq!(same["version"], json!(1));
    assert_eq!(same["changed"], json!(false));
    assert_eq!(same["sha256"], first["sha256"]);

    let second = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\nline v2",
        "<p>Scope v2</p>",
    );
    assert_eq!(second["version"], json!(2));
    assert_eq!(second["changed"], json!(true));
    assert_eq!(second["kept_versions"], json!(2));

    let third = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\nline v3",
        "<p>Scope v3</p>",
    );
    assert_eq!(third["version"], json!(3));
    assert_eq!(third["kept_versions"], json!(2));

    let fourth = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope\nline v4",
        "<p>Scope v4</p>",
    );
    assert_eq!(fourth["version"], json!(4));
    assert_eq!(fourth["kept_versions"], json!(2));

    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let entries = listed.as_array().expect("snapshot list array");
    assert_eq!(entries.len(), 1, "{}", listed);
    let entry = &entries[0];
    assert_eq!(entry["kind"], json!("scope"));
    assert_eq!(entry["name"], json!("page"));
    assert_eq!(entry["version"], json!(4));
    assert_eq!(entry["versions"], json!([3, 4]));
    assert_eq!(entry["source"], json!("https://hackerone.test/scope"));
    assert_eq!(entry["text_bytes"], json!("Scope\nline v4".len() as i64));

    let latest_text = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
    ]);
    assert_eq!(latest_text, "Scope\nline v4");
    let v3_text = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--version",
        "3",
    ]);
    assert_eq!(v3_text, "Scope\nline v3");
    let latest_html = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--form",
        "html",
    ]);
    assert_eq!(latest_html, "<p>Scope v4</p>");

    let (code, _out, err) = t.run(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--version",
        "1",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("snapshot not found"), "{}", err);
    assert!(err.contains("version 1"), "{}", err);

    // Platform snapshots take platform kinds and their own subject.
    let platform = snapshot_save(
        &t,
        &["--platform", "hackerone"],
        "disclosure",
        "code",
        "https://hackerone.test/disclosure",
        "Disclosure text",
        "<p>Disclosure text</p>",
    );
    assert_eq!(platform["subject_kind"], json!("platform"));
    assert_eq!(platform["subject"], json!("hackerone"));
    assert_eq!(platform["version"], json!(1));
    let listed_platform: Value =
        serde_json::from_str(&t.zb_ok(&["snapshot", "list", "--platform", "hackerone", "--json"]))
            .unwrap();
    assert_eq!(listed_platform[0]["kind"], json!("disclosure"));

    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--kind",
        "code_of_conduct",
        "--name",
        "wrong",
        "--source",
        "https://hackerone.test",
        "--text",
        "x",
        "--html",
        "y",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("invalid snapshot kind for program"), "{}", err);

    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--platform",
        "hackerone",
        "--kind",
        "scope",
        "--name",
        "wrong",
        "--source",
        "https://hackerone.test",
        "--text",
        "x",
        "--html",
        "y",
    ]);
    assert_eq!(code, 1);
    assert!(
        err.contains("invalid snapshot kind for platform"),
        "{}",
        err
    );

    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--platform",
        "hackerone",
        "--kind",
        "scope",
        "--name",
        "wrong",
        "--source",
        "https://hackerone.test",
        "--text",
        "x",
        "--html",
        "y",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("not both"), "{}", err);

    let url = html_stub("<h1>Policy</h1><p>Only tested assets.</p>");
    let fetched: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "fetched",
        "--url",
        &url,
    ]))
    .unwrap();
    assert_eq!(fetched["version"], json!(1));
    assert_eq!(fetched["changed"], json!(true));
    let fetched_text = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "fetched",
    ]);
    assert!(
        fetched_text.contains("Only tested assets."),
        "{}",
        fetched_text
    );
    let fetched_html = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "fetched",
        "--form",
        "html",
    ]);
    assert!(fetched_html.contains("<h1>Policy</h1>"), "{}", fetched_html);

    // A checked page that does not state one kind is saved with no body.
    let not_stated = snapshot_save_not_stated(
        &t,
        &["--program", "hackerone/acme"],
        "attachments",
        "absent",
    );
    assert_eq!(not_stated["version"], json!(1));
    assert_eq!(not_stated["changed"], json!(true));
    let absent_list: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let absent_entry = absent_list
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("attachments") && e["name"] == json!("absent"))
        .expect("not stated snapshot listed");
    assert_eq!(absent_entry["not_stated"], json!(true));
    assert_eq!(absent_entry["text_bytes"], json!(0));
    assert_eq!(absent_entry["html_bytes"], json!(0));
    let absent_body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "attachments",
        "--name",
        "absent",
    ]);
    assert_eq!(absent_body, "");
    let absent_html = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "attachments",
        "--name",
        "absent",
        "--form",
        "html",
    ]);
    assert_eq!(absent_html, "");
    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--kind",
        "attachments",
        "--name",
        "absent",
        "--source",
        "https://hackerone.test/page",
        "--not-stated",
        "--text",
        "x",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("takes no --text or --html"), "{}", err);

    // The 8 MiB limit is per field, checked before anything is stored.
    let max_text = "a".repeat(MAX_SNAPSHOT_BYTES);
    let max_html = "b".repeat(MAX_SNAPSHOT_BYTES);
    let payload = json!({"text": max_text, "html": max_html}).to_string();
    let (code, out, err) = run_with_stdin(
        &t,
        &[
            "snapshot",
            "save",
            "--program",
            "hackerone/acme",
            "--kind",
            "attachments",
            "--name",
            "max",
            "--source",
            "https://hackerone.test/max",
            "--payload-stdin",
        ],
        &payload,
    );
    assert_eq!(code, 0, "{} {}", out, err);
    let outcome: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(outcome["version"], json!(1));
    let max_list: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let max_entry = max_list
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("attachments") && e["name"] == json!("max"))
        .expect("max snapshot listed");
    assert_eq!(max_entry["text_bytes"], json!(MAX_SNAPSHOT_BYTES as i64));
    assert_eq!(max_entry["html_bytes"], json!(MAX_SNAPSHOT_BYTES as i64));

    for payload in [
        json!({"text": "a".repeat(MAX_SNAPSHOT_BYTES + 1), "html": "h"}).to_string(),
        json!({"text": "t", "html": "b".repeat(MAX_SNAPSHOT_BYTES + 1)}).to_string(),
        json!({"text": "", "html": ""}).to_string(),
        json!({"text": " \n\t", "html": " \t"}).to_string(),
    ] {
        let (code, _out, err) = run_with_stdin(
            &t,
            &[
                "snapshot",
                "save",
                "--program",
                "hackerone/acme",
                "--kind",
                "attachments",
                "--name",
                "over",
                "--source",
                "https://hackerone.test/over",
                "--payload-stdin",
            ],
            &payload,
        );
        assert_eq!(code, 1, "{}", err);
        assert!(
            err.contains("exceeds the 8388608 byte limit")
                || err.contains("page yielded no visible text"),
            "{}",
            err
        );
    }
    let after: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert!(
        !after
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == json!("attachments") && e["name"] == json!("over")),
        "refused snapshots must not be stored: {}",
        after
    );
}

#[test]
fn snapshot_save_refuses_empty_visible_text_even_with_html() {
    let t = T::new();
    open_program(&t);
    snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Visible scope text",
        "<p>Visible scope text</p>",
    );
    let before_list = t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]);
    let before_body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
    ]);

    let (code, out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--source",
        "https://hackerone.test/scope",
        "--text",
        " \n\t ",
        "--html",
        "<script>boot()</script>",
    ]);
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("page yielded no visible text"), "{}", err);
    assert!(err.contains("fetch_snapshot and login: true"), "{}", err);
    assert_eq!(
        t.zb_ok(&[
            "snapshot",
            "list",
            "--program",
            "hackerone/acme",
            "--json"
        ]),
        before_list
    );
    assert_eq!(
        t.zb_ok(&[
            "snapshot",
            "show",
            "--program",
            "hackerone/acme",
            "--kind",
            "scope",
            "--name",
            "page"
        ]),
        before_body
    );

    let payload = json!({"text": "", "html": "<p>Only HTML, no visible text</p>"}).to_string();
    let (code, out, err) = run_with_stdin(
        &t,
        &[
            "snapshot",
            "save",
            "--program",
            "hackerone/acme",
            "--kind",
            "scope",
            "--name",
            "page",
            "--source",
            "https://hackerone.test/scope",
            "--payload-stdin",
        ],
        &payload,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("page yielded no visible text"), "{}", err);
    assert!(err.contains("fetch_snapshot and login: true"), "{}", err);
    assert_eq!(
        t.zb_ok(&[
            "snapshot",
            "list",
            "--program",
            "hackerone/acme",
            "--json"
        ]),
        before_list
    );
    assert_eq!(
        t.zb_ok(&[
            "snapshot",
            "show",
            "--program",
            "hackerone/acme",
            "--kind",
            "scope",
            "--name",
            "page"
        ]),
        before_body
    );

    for (label, invisible) in [
        ("zero-width", "\u{200b}\u{feff}\u{2060}\u{200d}\u{200c}"),
        ("invisible-format", " \u{00ad}\u{034f}\u{180e}\u{fe0f} "),
    ] {
        let (code, out, err) = t.run(&[
            "snapshot",
            "save",
            "--program",
            "hackerone/acme",
            "--kind",
            "scope",
            "--name",
            "page",
            "--source",
            "https://hackerone.test/scope",
            "--text",
            invisible,
            "--html",
            "<p>Only HTML</p>",
        ]);
        assert_eq!(code, 1, "{} out={} err={}", label, out, err);
        assert!(err.contains("page yielded no visible text"), "{}: {}", label, err);
        assert_eq!(
            t.zb_ok(&[
                "snapshot",
                "list",
                "--program",
                "hackerone/acme",
                "--json"
            ]),
            before_list
        );
        assert_eq!(
            t.zb_ok(&[
                "snapshot",
                "show",
                "--program",
                "hackerone/acme",
                "--kind",
                "scope",
                "--name",
                "page"
            ]),
            before_body
        );
    }

    let payload = json!({"text": "", "html": "<p>Only HTML, no visible text</p>"}).to_string();
    let (code, out, err) = run_with_stdin(
        &t,
        &[
            "snapshot",
            "save",
            "--program",
            "hackerone/acme",
            "--kind",
            "scope",
            "--name",
            "page",
            "--source",
            "https://hackerone.test/scope",
            "--payload-stdin",
        ],
        &payload,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("page yielded no visible text"), "{}", err);
    assert!(err.contains("fetch_snapshot and login: true"), "{}", err);
    assert_eq!(
        t.zb_ok(&[
            "snapshot",
            "list",
            "--program",
            "hackerone/acme",
            "--json"
        ]),
        before_list
    );
    assert_eq!(
        t.zb_ok(&[
            "snapshot",
            "show",
            "--program",
            "hackerone/acme",
            "--kind",
            "scope",
            "--name",
            "page"
        ]),
        before_body
    );

    let invisible_payload = json!({"text": "\u{200b}\u{2060}", "html": "<script>boot()</script>"})
        .to_string();
    let (code, out, err) = run_with_stdin(
        &t,
        &[
            "snapshot",
            "save",
            "--program",
            "hackerone/acme",
            "--kind",
            "scope",
            "--name",
            "page",
            "--source",
            "https://hackerone.test/scope",
            "--payload-stdin",
        ],
        &invisible_payload,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("page yielded no visible text"), "{}", err);
    assert_eq!(
        t.zb_ok(&[
            "snapshot",
            "list",
            "--program",
            "hackerone/acme",
            "--json"
        ]),
        before_list
    );
}

#[test]
fn snapshot_help_states_the_visible_text_rule() {
    let t = T::new();
    let (code, out, err) = t.run(&["snapshot", "save", "--help"]);
    assert_eq!(code, 0, "out={} err={}", out, err);
    assert!(out.contains("visible text"), "{}", out);
    assert!(out.contains("HTML alone"), "{}", out);
    let (code, out, err) = t.run(&["snapshot", "fetch", "--help"]);
    assert_eq!(code, 0, "out={} err={}", out, err);
    assert!(out.contains("visible text"), "{}", out);
    assert!(out.contains("login walls"), "{}", out);
    assert!(out.contains("username-first"), "{}", out);
    assert!(out.contains("redirect"), "{}", out);
}

#[test]
fn snapshot_fetch_refuses_a_page_without_visible_text_and_preserves_existing() {
    let t = T::new();
    open_program(&t);
    snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "announcements",
        "page",
        "https://hackerone.test/announcements",
        "Visible announcement text",
        "<p>Visible announcement text</p>",
    );
    let before_list = t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]);
    let before_body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "page",
    ]);

    for (label, body) in [
        (
            "script-only",
            "<html><body><script>boot()</script></body></html>",
        ),
        (
            "title-only",
            "<html><head><title>Just a moment...</title></head><body><div id=\"root\"></div><script>boot()</script></body></html>",
        ),
        (
            "noscript-only",
            "<html><body><noscript>Enable JavaScript and cookies to continue</noscript><div id=\"root\"></div></body></html>",
        ),
    ] {
        let url = html_stub(body);
        for name in ["page", "new"] {
            let (code, out, err) = t.run(&[
                "snapshot",
                "fetch",
                "--program",
                "hackerone/acme",
                "--kind",
                "announcements",
                "--name",
                name,
                "--url",
                &url,
            ]);
            assert_eq!(code, 1, "{} {} out={} err={}", label, name, out, err);
            assert!(
                err.contains("page yielded no visible text"),
                "{} {}: {}",
                label,
                name,
                err
            );
            assert!(
                err.contains("fetch_snapshot and login: true"),
                "{} {}: {}",
                label,
                name,
                err
            );
            assert_eq!(
                t.zb_ok(&[
                    "snapshot",
                    "list",
                    "--program",
                    "hackerone/acme",
                    "--json"
                ]),
                before_list,
                "{} {}",
                label,
                name
            );
            if name == "page" {
                assert_eq!(
                    t.zb_ok(&[
                        "snapshot",
                        "show",
                        "--program",
                        "hackerone/acme",
                        "--kind",
                        "announcements",
                        "--name",
                        "page"
                    ]),
                    before_body,
                    "{} {}",
                    label,
                    name
                );
            }
        }
    }
}

#[test]
fn checked_not_stated_snapshot_satisfies_its_kind() {
    let t = T::new();
    open_program(&t);
    for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
        if *kind == "testing" {
            let outcome = snapshot_save_not_stated(
                &t,
                &["--program", "hackerone/acme"],
                kind,
                "page",
            );
            assert_eq!(outcome["version"], json!(1));
            continue;
        }
        let text = format!("{} text", kind);
        let html = format!("<p>{} text</p>", kind);
        snapshot_save(
            &t,
            &["--program", "hackerone/acme"],
            kind,
            "page",
            "https://hackerone.test/page",
            &text,
            &html,
        );
    }
    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        let text = format!("{} rules", kind);
        let html = format!("<p>{} rules</p>", kind);
        snapshot_save(
            &t,
            &["--platform", "hackerone"],
            kind,
            "page",
            "https://hackerone.test/platform",
            &text,
            &html,
        );
    }
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let entry = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("testing") && e["name"] == json!("page"))
        .expect("checked not-stated snapshot listed");
    assert_eq!(entry["not_stated"], json!(true));
    assert_eq!(entry["text_bytes"], json!(0));
    assert_eq!(entry["html_bytes"], json!(0));
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["result"], json!("PASS"), "{}", payload);
    assert_eq!(payload["reasons"], json!([]), "{}", payload);
    assert_eq!(snapshot_gaps(&t), json!([]));
}

#[test]
fn stored_textless_snapshots_do_not_satisfy_required_kinds() {
    let t = T::new();
    open_program(&t);
    t.seed_snapshots("hackerone/acme");
    let script_html = "<html><body><script>boot()</script></body></html>";
    let html_only = "<p>Only HTML</p>";
    let whitespace = " \n\t ";
    {
        let conn = t.db();
        conn.execute(
            "UPDATE snapshots SET text = ?1, html = ?2, text_bytes = ?3, html_bytes = ?4 WHERE subject_kind = 'program' AND subject = 'hackerone/acme' AND kind = 'testing' AND name = 'page'",
            rusqlite::params!["", script_html, 0i64, script_html.len() as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE snapshots SET text = ?1, html = ?2, text_bytes = ?3, html_bytes = ?4 WHERE subject_kind = 'program' AND subject = 'hackerone/acme' AND kind = 'scope' AND name = 'page'",
            rusqlite::params![
                whitespace,
                html_only,
                whitespace.len() as i64,
                html_only.len() as i64
            ],
        )
        .unwrap();
        conn.execute(
            "UPDATE snapshots SET text = '', html = '', text_bytes = 0, html_bytes = 0 WHERE subject_kind = 'program' AND subject = 'hackerone/acme' AND kind = 'rules' AND name = 'page'",
            rusqlite::params![],
        )
        .unwrap();
    }

    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], json!("BLOCKED"), "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert!(
        reasons.contains(&"missing program snapshots: scope, testing".to_string()),
        "{:?}",
        reasons
    );
    let gaps = snapshot_gaps(&t);
    let entry = gaps
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["program"] == json!("hackerone/acme"))
        .expect("gap entry for the program");
    assert_eq!(
        entry["missing_program_snapshots"],
        json!(["scope", "testing"])
    );
    let warnings = doctor_warnings(&t);
    assert!(
        warnings.iter().any(|w| {
            w.contains("programs/hackerone/acme: missing program snapshots: scope, testing")
        }),
        "{:?}",
        warnings
    );
}

#[test]
fn gate_counts_only_the_latest_version_per_kind_and_name() {
    let t = T::new();
    open_program(&t);
    t.seed_snapshots("hackerone/acme");
    let invisible = "\u{200b}\u{200c}\u{2060}\u{feff}";
    let html_only = "<p>Only HTML</p>";
    {
        let conn = t.db();
        // Newer textless version covers an older version with visible text.
        conn.execute(
            "INSERT INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES ('program', 'hackerone/acme', 'scope', 'page', 2, 'https://example.invalid/page', ?1, 'scope-v2', '', ?2, 0, ?3)",
            rusqlite::params![utc_now(), html_only, html_only.len() as i64],
        )
        .unwrap();
        // Newer visible version covers an older textless version.
        conn.execute(
            "UPDATE snapshots SET text = '', html = '<p>old</p>', text_bytes = 0, html_bytes = 9 WHERE subject_kind = 'program' AND subject = 'hackerone/acme' AND kind = 'testing' AND name = 'page' AND version = 1",
            rusqlite::params![],
        )
        .unwrap();
        let testing = "Visible testing text";
        let testing_html = "<p>Visible testing text</p>";
        conn.execute(
            "INSERT INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES ('program', 'hackerone/acme', 'testing', 'page', 2, 'https://example.invalid/page', ?1, 'testing-v2', ?2, ?3, ?4, ?5)",
            rusqlite::params![
                utc_now(),
                testing,
                testing_html,
                testing.len() as i64,
                testing_html.len() as i64
            ],
        )
        .unwrap();
        // An invisible-only alt name never hides a visible page of the same kind.
        conn.execute(
            "INSERT INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES ('program', 'hackerone/acme', 'rewards', 'alt', 1, 'https://example.invalid/alt', ?1, 'rewards-alt', ?2, '', ?3, 0)",
            rusqlite::params![utc_now(), invisible, invisible.len() as i64],
        )
        .unwrap();
        // A newer invisible-only version turns a visible kind back to missing.
        conn.execute(
            "INSERT INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES ('program', 'hackerone/acme', 'excluded', 'page', 2, 'https://example.invalid/page', ?1, 'excluded-v2', ?2, ?3, ?4, ?5)",
            rusqlite::params![
                utc_now(),
                invisible,
                html_only,
                invisible.len() as i64,
                html_only.len() as i64
            ],
        )
        .unwrap();
    }

    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], json!("BLOCKED"), "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert!(
        reasons.contains(&"missing program snapshots: scope, excluded".to_string()),
        "{:?}",
        reasons
    );
}

#[test]
fn gate_and_doctor_report_missing_snapshots_then_pass() {
    let t = T::new();
    open_program(&t);

    // Every program is blocked immediately: no grace path for a policy only.
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], json!("BLOCKED"), "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert!(
        reasons.contains(
            &"missing program snapshots: scope, program, rules, rewards, excluded, safe_harbor, testing"
                .to_string()
        ),
        "{:?}",
        reasons
    );
    assert!(
        reasons.contains(&"missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded".to_string()),
        "{:?}",
        reasons
    );
    let warnings = doctor_warnings(&t);
    assert!(
        warnings.iter().any(|w| {
            w.contains("programs/hackerone/acme: missing program snapshots: scope, program, rules, rewards, excluded, safe_harbor, testing")
        }),
        "{:?}",
        warnings
    );
    assert!(
        warnings.iter().any(|w| {
            w.contains("programs/hackerone/acme: missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded")
        }),
        "{:?}",
        warnings
    );
    assert!(
        !warnings.iter().any(|w| w.contains("legacy policy snapshot only")),
        "{:?}",
        warnings
    );

    // The cheap gap list names the program and exactly what it still lacks.
    let gaps = snapshot_gaps(&t);
    let entry = gaps
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["program"] == json!("hackerone/acme"))
        .expect("gap entry for the program");
    assert_eq!(
        entry["missing_program_snapshots"],
        json!(["scope", "program", "rules", "rewards", "excluded", "safe_harbor", "testing"])
    );
    assert_eq!(entry["platform"], json!("hackerone"));
    assert_eq!(entry["platform_found"], json!(true));
    assert_eq!(
        entry["missing_platform_rules"],
        json!(["code_of_conduct", "disclosure", "severity", "excluded"])
    );
    assert_eq!(entry["platform_problem"], json!(null));
    let text_gaps = t.zb_ok(&["snapshot", "gaps"]);
    assert!(
        text_gaps.contains("hackerone/acme: missing program snapshots: scope, program, rules, rewards, excluded, safe_harbor, testing"),
        "{}",
        text_gaps
    );
    assert!(
        text_gaps.contains("hackerone/acme: missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded"),
        "{}",
        text_gaps
    );

    // Fetching the policy snapshot records the rules kind, nothing more.
    let url = html_stub("<h1>Policy</h1><p>Only tested assets.</p>");
    t.zb_ok(&["policy", "fetch", "hackerone/acme", "--url", &url]);
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert!(
        reasons.contains(
            &"missing program snapshots: scope, program, rewards, excluded, safe_harbor, testing"
                .to_string()
        ),
        "{:?}",
        reasons
    );

    for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
        if *kind == "rules" {
            continue;
        }
        if *kind == "testing" {
            let outcome = snapshot_save_not_stated(
                &t,
                &["--program", "hackerone/acme"],
                kind,
                "page",
            );
            assert_eq!(outcome["version"], json!(1));
            continue;
        }
        snapshot_save(
            &t,
            &["--program", "hackerone/acme"],
            kind,
            "page",
            "https://hackerone.test/page",
            &format!("{} text", kind),
            &format!("<p>{} text</p>", kind),
        );
    }
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert_eq!(
        reasons,
        ["missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded"],
        "{}",
        payload
    );
    let warnings = doctor_warnings(&t);
    assert!(
        !warnings.iter().any(|w| w.contains("missing program snapshots")),
        "{:?}",
        warnings
    );
    assert!(
        warnings.iter().any(|w| w.contains("missing platform rules for hackerone")),
        "{:?}",
        warnings
    );

    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        snapshot_save(
            &t,
            &["--platform", "hackerone"],
            kind,
            "page",
            "https://hackerone.test/platform",
            &format!("{} rules", kind),
            &format!("<p>{} rules</p>", kind),
        );
    }
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["result"], json!("PASS"), "{}", payload);
    assert_eq!(payload["reasons"], json!([]), "{}", payload);
    let warnings = doctor_warnings(&t);
    assert!(
        !warnings
            .iter()
            .any(|w| w.contains("missing program snapshots") || w.contains("missing platform rules")),
        "{:?}",
        warnings
    );
    let gaps = snapshot_gaps(&t);
    assert_eq!(gaps, json!([]));

    // A program whose platform record is missing cannot pass.
    t.program("missingplat/other", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "other",
        "offers_bounties=true",
        &format!(
            "scope={}",
            json!([{"asset": "api.acme.com", "bounty": true}])
        ),
    ]);
    let directory = t.root.join("programs/missingplat/other");
    t.write_text(&directory.join("policy.md"), "# Other\n");
    let policy = json!({
        "fetched_at": utc_now(),
        "source": "test",
        "sha256": policy_text_sha256("# Other"),
    });
    t.zb_ok(&["program", "set", "other", &format!("policy={}", policy)]);
    for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
        snapshot_save(
            &t,
            &["--program", "missingplat/other"],
            kind,
            "page",
            "https://missingplat.test/page",
            &format!("{} text", kind),
            &format!("<p>{} text</p>", kind),
        );
    }
    let (code, payload) = gate(&t, "missingplat/other", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    let reasons = texts(&payload["reasons"]);
    assert!(
        reasons.contains(
            &"platform rules missing for missingplat: platform record not found".to_string()
        ),
        "{:?}",
        reasons
    );
    let gaps = snapshot_gaps(&t);
    let entry = gaps
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["program"] == json!("missingplat/other"))
        .expect("missing platform gap entry");
    assert_eq!(entry["platform_found"], json!(false));
    assert_eq!(entry["platform_problem"], json!("platform record not found"));
    assert_eq!(entry["missing_program_snapshots"], json!([]));

    // An empty program platform reports that differently.
    t.program("nosuchplat/other", &[("state", "open")]);
    let gaps = snapshot_gaps(&t);
    let entry = gaps
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["program"] == json!("nosuchplat/other"))
        .expect("no platform gap entry");
    assert_eq!(entry["platform"], json!("nosuchplat"));
}

struct HttpMcp {
    port: u16,
    session: String,
}

impl HttpMcp {
    fn post(port: u16, session: Option<&str>, body: &Value) -> HttpResponse {
        let auth = format!("Bearer {}", SERVE_TOKEN);
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
        ];
        if let Some(session) = session {
            headers.push(("Mcp-Session-Id", session));
        }
        http_request(
            port,
            "POST",
            "/mcp?toolsets=default,programs",
            &headers,
            Some(body.to_string().as_bytes()),
        )
    }

    fn start(port: u16) -> HttpMcp {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"capabilities": {"zb_api": {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}},
        });
        let response = Self::post(port, None, &body);
        assert_eq!(response.status, 200, "{}", response.text());
        let session = response
            .header("mcp-session-id")
            .expect("a session")
            .to_string();
        HttpMcp { port, session }
    }

    fn request(&self, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
        let response = Self::post(self.port, Some(&self.session), &body);
        assert_eq!(response.status, 200, "{}", response.text());
        response.json()
    }

    fn tools(&self) -> Vec<String> {
        self.request("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|t| t["name"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn call(&self, name: &str, arguments: Value) -> (Value, bool) {
        let response = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        let result = response["result"].clone();
        assert!(result.is_object(), "{}: {}", name, response);
        let failed = result["isError"].as_bool().unwrap_or(true);
        (result, failed)
    }

    fn ok(&self, name: &str, arguments: Value) -> String {
        let (result, failed) = self.call(name, arguments.clone());
        assert!(!failed, "{} {}: {}", name, arguments, result);
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn ok_json(&self, name: &str, arguments: Value) -> Value {
        let raw = self.ok(name, arguments.clone());
        serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("{} {}: not JSON ({}): {}", name, arguments, e, raw))
    }
}

#[test]
fn serve_mcp_save_and_fetch_refuse_a_page_without_visible_text() {
    let t = T::new();
    open_program(&t);
    let server = Serve::start(&t);
    let mcp = HttpMcp::start(server.port);

    for (label, text, html) in [
        ("whitespace", " \n\t ", "<script>boot()</script>"),
        (
            "zero-width",
            "\u{200b}\u{feff}\u{2060}\u{200d}",
            "<script>boot()</script>",
        ),
    ] {
        let (saved, failed) = mcp.call(
            "save_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": "scope",
                "name": "page",
                "source": "https://hackerone.test/scope",
                "payloadB64": payload_b64(text, html),
            }),
        );
        assert!(failed, "{} {}", label, saved);
        let message = saved["content"][0]["text"].as_str().unwrap_or_default();
        assert!(
            message.contains("page yielded no visible text"),
            "{}: {}",
            label,
            saved
        );
        assert!(
            message.contains("fetch_snapshot and login: true"),
            "{}: {}",
            label,
            saved
        );
    }

    for (label, body) in [
        (
            "script-only",
            "<html><body><script>boot()</script></body></html>",
        ),
        (
            "title-only",
            "<html><head><title>Just a moment...</title></head><body><div id=\"root\"></div><script>boot()</script></body></html>",
        ),
        (
            "noscript-only",
            "<html><body><noscript>Enable JavaScript and cookies to continue</noscript><div id=\"root\"></div></body></html>",
        ),
    ] {
        let stub = html_stub(body);
        let (fetched, failed) = mcp.call(
            "fetch_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": "scope",
                "name": "fetched",
                "url": stub,
            }),
        );
        assert!(failed, "{} {}", label, fetched);
        let message = fetched["content"][0]["text"].as_str().unwrap_or_default();
        assert!(
            message.contains("page yielded no visible text"),
            "{}: {}",
            label,
            fetched
        );
        assert!(
            message.contains("fetch_snapshot and login: true"),
            "{}: {}",
            label,
            fetched
        );
    }

    let listed = mcp.ok_json("list_snapshots", json!({"program": "hackerone/acme"}));
    assert_eq!(listed["total"], json!(0), "{}", listed);
    assert_eq!(server.shutdown(), 0);
}

#[test]
fn serve_saves_and_reads_snapshots_and_the_gate_flips() {
    let t = T::new();
    open_program(&t);
    let server = Serve::start(&t);
    let mcp = HttpMcp::start(server.port);

    let tools = mcp.tools();
    for expected in [
        "save_snapshot",
        "fetch_snapshot",
        "list_snapshots",
        "read_snapshot",
        "list_records",
    ] {
        assert!(tools.contains(&expected.to_string()), "{:?}", tools);
    }

    // A direct HTTP client cannot make the server read a path on its machine.
    let (refused, failed) = mcp.call(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "scope",
            "name": "page",
            "source": "https://hackerone.test/scope",
            "file": "/etc/passwd",
        }),
    );
    assert!(failed, "{}", refused);
    let refusal = refused["content"][0]["text"].as_str().unwrap_or_default();
    assert!(refusal.contains("zb mcp proxy"), "{}", refusal);
    let empty = mcp.ok_json("list_snapshots", json!({"program": "hackerone/acme"}));
    assert_eq!(empty["total"], json!(0), "{}", empty);

    let saved = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "scope",
            "name": "page",
            "source": "https://hackerone.test/scope",
            "payloadB64": payload_b64("Scope text", "<p>Scope text</p>"),
        }),
    );
    assert_eq!(saved["version"], json!(1));
    assert_eq!(saved["changed"], json!(true));

    let long_text = "a".repeat(45_000);
    let long_html = "h".repeat(45_000);
    let saved_long = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "long",
            "source": "https://hackerone.test/announcements",
            "payloadB64": payload_b64(&long_text, &long_html),
        }),
    );
    assert_eq!(saved_long["version"], json!(1));

    // Same content from a new source only refreshes the current version.
    let refreshed = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "long",
            "source": "https://hackerone.test/announcements?again",
            "payloadB64": payload_b64(&long_text, &long_html),
        }),
    );
    assert_eq!(refreshed["version"], json!(1));
    assert_eq!(refreshed["changed"], json!(false));
    assert_eq!(refreshed["kept_versions"], json!(1));

    // A checked page that does not state a kind stores no invented text.
    let absent = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "absent",
            "source": "https://hackerone.test/announcements",
            "notStated": true,
        }),
    );
    assert_eq!(absent["version"], json!(1));
    let listed_absent = mcp.ok_json(
        "list_snapshots",
        json!({"program": "hackerone/acme", "limit": 50}),
    );
    let absent_entry = listed_absent["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("announcements") && e["name"] == json!("absent"))
        .expect("not stated entry listed");
    assert_eq!(absent_entry["not_stated"], json!(true));
    assert_eq!(absent_entry["text_bytes"], json!(0));
    assert_eq!(absent_entry["html_bytes"], json!(0));
    let absent_text = mcp.ok(
        "read_snapshot",
        json!({"program": "hackerone/acme", "kind": "announcements", "name": "absent"}),
    );
    assert_eq!(absent_text, "");

    let (blocked, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", blocked);
    let gate_payload: Value =
        serde_json::from_str(blocked["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("BLOCKED"), "{}", gate_payload);
    let reasons = texts(&gate_payload["reasons"]);
    assert!(
        reasons.contains(
            &"missing program snapshots: program, rules, rewards, excluded, safe_harbor, testing"
                .to_string()
        ),
        "{:?}",
        reasons
    );
    assert!(
        reasons.contains(&"missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded".to_string()),
        "{:?}",
        reasons
    );

    let gap_page = mcp.ok_json("list_records", json!({"kind": "snapshot_gaps"}));
    let gap_items = gap_page["items"].as_array().unwrap();
    assert_eq!(gap_items.len(), 1, "{}", gap_page);
    assert_eq!(gap_items[0]["program"], json!("hackerone/acme"));
    assert_eq!(
        gap_items[0]["missing_program_snapshots"],
        json!(["program", "rules", "rewards", "excluded", "safe_harbor", "testing"])
    );

    for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
        mcp.ok_json(
            "save_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": kind,
                "name": "page",
                "source": "https://hackerone.test/page",
                "payloadB64": payload_b64(
                    &format!("{} text", kind),
                    &format!("<p>{} text</p>", kind)
                ),
            }),
        );
    }
    let (blocked, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", blocked);
    let gate_payload: Value =
        serde_json::from_str(blocked["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("BLOCKED"), "{}", gate_payload);
    assert_eq!(
        texts(&gate_payload["reasons"]),
        ["missing platform rules for hackerone: code_of_conduct, disclosure, severity, excluded"],
        "{}",
        gate_payload
    );

    for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
        mcp.ok_json(
            "save_snapshot",
            json!({
                "platform": "hackerone",
                "kind": kind,
                "name": "page",
                "source": "https://hackerone.test/platform",
                "payloadB64": payload_b64(
                    &format!("{} rules", kind),
                    &format!("<p>{} rules</p>", kind)
                ),
            }),
        );
    }
    let (passed, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", passed);
    let gate_payload: Value =
        serde_json::from_str(passed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("PASS"), "{}", gate_payload);
    assert_eq!(gate_payload["reasons"], json!([]), "{}", gate_payload);

    let gap_page = mcp.ok_json("list_records", json!({"kind": "snapshot_gaps"}));
    assert_eq!(gap_page["total"], json!(0), "{}", gap_page);

    let stub = html_stub("<h1>Rules Page</h1><p>api.acme.com is in scope</p>");
    let fetched = mcp.ok_json(
        "fetch_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "rules",
            "name": "fetched",
            "url": stub,
        }),
    );
    assert_eq!(fetched["version"], json!(1));
    assert_eq!(fetched["changed"], json!(true));
    let fetched_text = mcp.ok(
        "read_snapshot",
        json!({"program": "hackerone/acme", "kind": "rules", "name": "fetched"}),
    );
    assert!(
        fetched_text.contains("api.acme.com is in scope"),
        "{}",
        fetched_text
    );
    let fetched_html = mcp.ok(
        "read_snapshot",
        json!({"program": "hackerone/acme", "kind": "rules", "name": "fetched", "form": "html"}),
    );
    assert!(
        fetched_html.contains("<h1>Rules Page</h1>"),
        "{}",
        fetched_html
    );

    let platform_fetched = mcp.ok_json(
        "fetch_snapshot",
        json!({
            "platform": "hackerone",
            "kind": "disclosure",
            "name": "fetched",
            "url": stub,
        }),
    );
    assert_eq!(platform_fetched["version"], json!(1));
    let platform_text = mcp.ok(
        "read_snapshot",
        json!({"platform": "hackerone", "kind": "disclosure", "name": "fetched"}),
    );
    assert!(
        platform_text.contains("api.acme.com is in scope"),
        "{}",
        platform_text
    );

    let first = mcp.ok_json(
        "list_snapshots",
        json!({"program": "hackerone/acme", "limit": 2, "offset": 0}),
    );
    let total = first["total"].as_u64().expect("total");
    assert!(total >= 10, "{}", first);
    assert_eq!(first["items"].as_array().unwrap().len(), 2, "{}", first);
    assert_eq!(first["next_offset"], json!(2));
    let second = mcp.ok_json(
        "list_snapshots",
        json!({"program": "hackerone/acme", "limit": 2, "offset": 2}),
    );
    assert_eq!(second["total"], json!(total));
    assert_eq!(second["items"].as_array().unwrap().len(), 2, "{}", second);

    let platform_page = mcp.ok_json(
        "list_snapshots",
        json!({"platform": "hackerone", "limit": 2, "offset": 0}),
    );
    assert!(
        platform_page["total"].as_u64() >= Some(5),
        "{}",
        platform_page
    );
    assert_eq!(
        platform_page["items"].as_array().unwrap().len(),
        2,
        "{}",
        platform_page
    );

    let mut whole = String::new();
    let mut offset = 0;
    let mut parts = 0;
    loop {
        let (reply, failed) = mcp.call(
            "read_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": "announcements",
                "name": "long",
                "offset": offset,
            }),
        );
        assert!(!failed, "{}", reply);
        let content = &reply["content"];
        whole.push_str(content[0]["text"].as_str().unwrap_or_default());
        parts += 1;
        let next = content
            .get(1)
            .and_then(|b| b["text"].as_str())
            .and_then(|note| note.split_once("pass offset="))
            .and_then(|(_, rest)| rest.split(' ').next());
        let Some(next) = next else { break };
        offset = next.parse().expect("offset");
    }
    assert!(parts > 1, "the body fits in one result");
    assert_eq!(whole, long_text);

    let mut whole_html = String::new();
    let mut offset = 0;
    loop {
        let (reply, failed) = mcp.call(
            "read_snapshot",
            json!({
                "program": "hackerone/acme",
                "kind": "announcements",
                "name": "long",
                "form": "html",
                "offset": offset,
            }),
        );
        assert!(!failed, "{}", reply);
        let content = &reply["content"];
        whole_html.push_str(content[0]["text"].as_str().unwrap_or_default());
        let next = content
            .get(1)
            .and_then(|b| b["text"].as_str())
            .and_then(|note| note.split_once("pass offset="))
            .and_then(|(_, rest)| rest.split(' ').next());
        let Some(next) = next else { break };
        offset = next.parse().expect("offset");
    }
    assert_eq!(whole_html, long_html);

    assert_eq!(server.shutdown(), 0);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed[0]["kind"], json!("scope"), "{}", listed);
    assert_eq!(listed[0]["versions"], json!([1, 2]), "{}", listed);
}

#[test]
fn serve_accepts_snapshot_payload_over_one_mebibyte() {
    let t = T::new();
    open_program(&t);
    let server = Serve::start(&t);
    let mcp = HttpMcp::start(server.port);
    let text = "t".repeat(2 * 1024 * 1024);
    let html = format!("<p>{}</p>", "h".repeat(1024 * 1024));
    let saved = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "big",
            "source": "https://hackerone.test/big",
            "payloadB64": payload_b64(&text, &html),
        }),
    );
    assert_eq!(saved["version"], json!(1));
    assert_eq!(saved["changed"], json!(true));
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let entry = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == json!("big"))
        .expect("big snapshot listed");
    assert_eq!(entry["text_bytes"], json!(text.len() as i64));
    assert_eq!(entry["html_bytes"], json!(html.len() as i64));
    let body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "big",
    ]);
    assert_eq!(body.len(), text.len());
    assert_eq!(body, text);
    assert_eq!(server.shutdown(), 0);
}

#[test]
fn mcp_stdio_reports_child_validation_error_for_large_stdin_payload() {
    let t = T::new();
    t.init();
    let work = t.home.join(".cache/zubug/work");
    std::fs::create_dir_all(&work).unwrap();
    let capture = work.join("big.json");
    std::fs::write(
        &capture,
        json!({"text": "a".repeat(70_000), "html": "<p>big</p>"}).to_string(),
    )
    .unwrap();
    let mut cmd = Command::new(zb_bin());
    cmd.args([
        "--root",
        t.root.to_str().unwrap(),
        "mcp",
        "--toolsets=default,programs",
    ]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp");
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "snapshot-test", "version": "0"}}})
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "save_snapshot", "arguments": {
                "program": "hackerone/missing",
                "kind": "scope",
                "name": "big",
                "source": "https://hackerone.test/big",
                "file": capture.to_str().unwrap(),
            }}})
        )
        .unwrap();
    }
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("zb mcp output");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let replies: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect();
    let reply = replies
        .iter()
        .find(|v| v["id"] == json!(2))
        .expect("save reply");
    let message = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        message.contains("program not found: hackerone/missing"),
        "{}",
        reply
    );
    assert!(!message.contains("failed to send stdin"), "{}", reply);
}

#[test]
fn mcp_proxy_reads_the_capture_file_on_the_client_machine() {
    let t = T::new();
    open_program(&t);
    let token = write_token(&t.tmp, 0o600);
    let server = Serve::start(&t);
    let origin = format!("http://127.0.0.1:{}", server.port);
    t.zb_ok(&[
        "auth",
        "login",
        "--url",
        &origin,
        "--token-file",
        token.to_str().unwrap(),
    ]);
    let work = t.home.join(".cache/zubug/work");
    std::fs::create_dir_all(&work).unwrap();
    let capture = work.join("page.json");
    std::fs::write(
        &capture,
        json!({"text": "proxy body", "html": "<p>proxy body</p>"}).to_string(),
    )
    .unwrap();
    let outside = t.root.join("outside.json");
    std::fs::write(
        &outside,
        json!({"text": "secret", "html": "<p>secret</p>"}).to_string(),
    )
    .unwrap();
    let mut cmd = Command::new(zb_bin());
    cmd.args([
        "mcp",
        "proxy",
        "--url",
        &format!("{}/mcp?toolsets=default,programs", origin),
    ]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut proxy = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp proxy");
    {
        let stdin = proxy.stdin.as_mut().expect("proxy stdin");
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "snapshot-test", "version": "0"}}})
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "save_snapshot", "arguments": {
                "program": "hackerone/acme",
                "kind": "scope",
                "name": "proxy",
                "source": "https://hackerone.test/proxy",
                "file": capture.to_str().unwrap(),
            }}})
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "save_snapshot", "arguments": {
                "program": "hackerone/acme",
                "kind": "scope",
                "name": "escaped",
                "source": "https://hackerone.test/escaped",
                "file": outside.to_str().unwrap(),
            }}})
        )
        .unwrap();
    }
    drop(proxy.stdin.take());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let status = loop {
        match proxy.try_wait().expect("proxy try_wait") {
            Some(status) => break status,
            None => {
                if std::time::Instant::now() >= deadline {
                    let _ = proxy.kill();
                    panic!("proxy did not exit within 20s");
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    };
    let out = proxy.wait_with_output().expect("proxy output");
    assert!(status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let replies: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect();
    let saved = replies
        .iter()
        .find(|v| v["id"] == json!(2))
        .expect("save reply");
    assert_eq!(saved["result"]["isError"], json!(false), "{}", saved);
    let escaped = replies
        .iter()
        .find(|v| v["id"] == json!(3))
        .expect("escaped reply");
    assert!(
        escaped["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("outside the allowed"),
        "{}",
        escaped
    );
    let body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "proxy",
    ]);
    assert_eq!(body, "proxy body");
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1, "{}", listed);
    assert_eq!(listed[0]["name"], json!("proxy"));
    assert_eq!(server.shutdown(), 0);
}

#[test]
fn snapshot_fetch_refuses_non_http_and_local_urls_unless_overridden() {
    let t = T::new();
    open_program(&t);

    for url in ["file:///etc/passwd", "ftp://example.invalid/x"] {
        let (code, _out, err) = t.run(&[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "bad",
            "--url",
            url,
        ]);
        assert_eq!(code, 1, "{} should be refused", url);
        assert!(err.contains("http:// or https://"), "{}: {}", url, err);
    }

    let stub = html_stub("<h1>Policy</h1><p>Only tested assets.</p>");
    for allow in ["", "0", "false", "true"] {
        for url in [
            stub.clone(),
            "http://10.0.0.1/".to_string(),
            "http://192.168.1.1/".to_string(),
            "http://169.254.169.254/latest".to_string(),
            "http://[::1]:9/".to_string(),
        ] {
            let (code, _out, err) = t.run_env(
                &[
                    "snapshot",
                    "fetch",
                    "--program",
                    "hackerone/acme",
                    "--kind",
                    "announcements",
                    "--name",
                    "local",
                    "--url",
                    &url,
                ],
                &[("ZB_HTTP_ALLOW_PRIVATE", allow)],
            );
            assert_eq!(code, 1, "{} with allow {:?} should be refused", url, allow);
            assert!(
                err.contains("refusing to fetch")
                    && err.contains("loopback, private, link-local"),
                "{} with allow {:?}: {}",
                url,
                allow,
                err
            );
        }
    }
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));

    // fetch_policy's URL path shared the same hole and refuses local targets too.
    let (code, _out, err) = t.run_env(
        &["policy", "fetch", "hackerone/acme", "--url", &stub],
        &[("ZB_HTTP_ALLOW_PRIVATE", "")],
    );
    assert_eq!(code, 1);
    assert!(
        err.contains("refusing to fetch") && err.contains("loopback, private"),
        "{}",
        err
    );

    // Redirects are followed only when each hop stays http/https and allowed.
    let landing = html_stub("<h1>Second</h1><p>Landing page</p>");
    let redirect = redirect_stub(&landing);
    t.zb_ok(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "redirected",
        "--url",
        &redirect,
    ]);
    let body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "redirected",
    ]);
    assert!(body.contains("Landing page"), "{}", body);

    let evil = redirect_stub("file:///etc/passwd");
    let (code, _out, err) = t.run(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "evil",
        "--url",
        &evil,
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("http:// or https://"), "{}", err);

    let after: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let names: Vec<&str> = after
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(names, vec!["redirected"], "{:?}", after);
}

#[test]
fn snapshot_fetch_refuses_an_oversized_response_before_saving() {
    let t = T::new();
    open_program(&t);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/huge", listener.local_addr().unwrap());
    let body = vec![b'a'; MAX_SNAPSHOT_BYTES + 1];
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    let (code, _out, err) = t.run(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "huge",
        "--url",
        &url,
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(
        err.contains("response from") && err.contains("exceeds the 8388608 byte limit"),
        "{}",
        err
    );
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn login_wall_mark_ignores_latest_and_earlier_good_version_counts() {
    let t = T::new();
    open_program(&t);
    t.seed_snapshots("hackerone/acme");
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);

    // A newer good version, then mark it as a login wall.
    snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope v2 text",
        "<p>Scope v2 text</p>",
    );
    let marked = snapshot_mark_wall(&t, &["--program", "hackerone/acme"], "scope", "page");
    assert_eq!(marked["version"], json!(2));
    assert_eq!(marked["changed"], json!(false));
    assert_eq!(marked["kept_versions"], json!(2));

    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let scope = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("scope") && e["name"] == json!("page"))
        .expect("scope listed");
    assert_eq!(scope["version"], json!(2));
    assert_eq!(scope["versions"], json!([1, 2]));
    assert_eq!(scope["login_wall"], json!(true));
    assert_eq!(scope["not_stated"], json!(false));
    let body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
    ]);
    assert!(body.contains("Scope v2 text"), "{}", body);

    // The earlier good version still counts for the gate.
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);

    // Marking the only version of a kind makes that kind missing.
    snapshot_mark_wall(&t, &["--program", "hackerone/acme"], "testing", "page");
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 2, "{}", payload);
    assert_eq!(payload["result"], json!("BLOCKED"), "{}", payload);
    assert!(
        texts(&payload["reasons"]).contains(&"missing program snapshots: testing".to_string()),
        "{}",
        payload
    );

    // A later normal save of real content restores the kind.
    snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "testing",
        "page",
        "https://hackerone.test/testing",
        "Testing v2 text",
        "<p>Testing v2 text</p>",
    );
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let testing = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("testing") && e["name"] == json!("page"))
        .expect("testing listed");
    assert_eq!(testing["version"], json!(2));
    assert_eq!(testing["login_wall"], json!(false));
}

#[test]
fn login_wall_mark_refuses_missing_version_and_content_flags() {
    let t = T::new();
    open_program(&t);
    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--source",
        "https://hackerone.test/scope",
        "--login-wall",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("no saved version"), "{}", err);

    snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope text",
        "<p>Scope text</p>",
    );
    let (code, _out, err) = t.run(&[
        "snapshot",
        "save",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--source",
        "https://hackerone.test/scope",
        "--text",
        "Scope text",
        "--html",
        "<p>Scope text</p>",
        "--login-wall",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("--login-wall"), "{}", err);
}

#[test]
fn login_wall_mark_does_not_cause_retention_to_drop_newest_good_version() {
    let t = T::new();
    open_program(&t);
    t.seed_snapshots("hackerone/acme");
    t.zb_ok(&["config", "set", "snapshots.versions=2"]);

    for text in ["Scope v2", "Scope v3"] {
        snapshot_save(
            &t,
            &["--program", "hackerone/acme"],
            "scope",
            "page",
            "https://hackerone.test/scope",
            text,
            &format!("<p>{}</p>", text),
        );
    }
    snapshot_mark_wall(&t, &["--program", "hackerone/acme"], "scope", "page");
    snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope v4",
        "<p>Scope v4</p>",
    );

    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let scope = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("scope") && e["name"] == json!("page"))
        .expect("scope listed");
    assert_eq!(scope["version"], json!(4));
    assert_eq!(scope["versions"], json!([2, 3, 4]));
    assert_eq!(scope["login_wall"], json!(false));
    let v2 = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "scope",
        "--name",
        "page",
        "--version",
        "2",
    ]);
    assert!(v2.contains("Scope v2"), "{}", v2);
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
}

#[test]
fn login_wall_identical_content_save_clears_mark() {
    let t = T::new();
    open_program(&t);
    t.seed_snapshots("hackerone/acme");
    snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope text",
        "<p>Scope text</p>",
    );
    snapshot_mark_wall(&t, &["--program", "hackerone/acme"], "scope", "page");
    let again = snapshot_save(
        &t,
        &["--program", "hackerone/acme"],
        "scope",
        "page",
        "https://hackerone.test/scope",
        "Scope text",
        "<p>Scope text</p>",
    );
    assert_eq!(again["version"], json!(2));
    assert_eq!(again["changed"], json!(false));
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    let scope = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("scope") && e["name"] == json!("page"))
        .expect("scope listed");
    assert_eq!(scope["login_wall"], json!(false));
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
}

#[test]
fn snapshot_fetch_refuses_redirect_to_login_wall() {
    let t = T::new();
    open_program(&t);
    for path in [
        "/login",
        "/signin",
        "/sign-in",
        "/LOGIN",
        "/login?next=/x",
        "/auth",
        "/sso",
        "/oauth/authorize",
        "/session-expired",
        "/account",
    ] {
        let landing = html_stub_path(path, "<h1>Sign in</h1><p>Please sign in</p>");
        let redirect = redirect_stub(&landing);
        let (code, out, err) = t.run(&[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            &redirect,
        ]);
        assert_eq!(code, 1, "{} out={} err={}", path, out, err);
        assert!(err.contains("login wall"), "{}: {}", path, err);
    }
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));

    // A requested URL that is itself a login path is not a redirect refusal.
    let direct = html_stub_path("/login", "<h1>Sign in</h1><p>Visible text</p>");
    t.zb_ok(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "direct",
        "--url",
        &direct,
    ]);
    // A segment that is not exactly a login-ish token is not refused.
    for path in ["/login-help", "/authors", "/authorization-testing-rules"] {
        let other = html_stub_path(path, "<h1>Help</h1><p>Visible text</p>");
        let redirect = redirect_stub(&other);
        t.zb_ok(&[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "other",
            "--url",
            &redirect,
        ]);
    }
    // A login-ish path requested directly is not a redirect refusal.
    let direct_other = html_stub_path(
        "/authorization-testing-rules",
        "<h1>Rules</h1><p>Visible text</p>",
    );
    t.zb_ok(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "direct-other",
        "--url",
        &direct_other,
    ]);
}

#[test]
fn snapshot_fetch_login_fails_closed_when_unconfigured() {
    let t = T::new();
    open_program(&t);
    let (code, out, err) = t.run(&[
        "snapshot",
        "fetch",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "page",
        "--url",
        "http://example.test/page",
        "--login",
    ]);
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(
        err.contains(
            "login browser not configured: set ZB_LOGIN_BROWSER_CDP_URL and ZB_LOGIN_BROWSER_HOSTS on the zb server"
        ),
        "{}",
        err
    );
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_refuses_unlisted_hosts_and_non_http_schemes_before_connecting() {
    let t = T::new();
    open_program(&t);
    let cdp = spawn_fake_cdp(FakeCdpConfig::new());
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    for url in [
        "http://evil.test/page",
        "file:///etc/passwd",
        "chrome://settings",
        "view-source:https://example.test/page",
        "data:text/html,hi",
    ] {
        let (code, out, err) = t.run_env(
            &[
                "snapshot",
                "fetch",
                "--program",
                "hackerone/acme",
                "--kind",
                "announcements",
                "--name",
                "page",
                "--url",
                url,
                "--login",
            ],
            &env,
        );
        assert_eq!(code, 1, "{} out={} err={}", url, out, err);
        assert!(
            err.contains("refused")
                && (err.contains("ZB_LOGIN_BROWSER_HOSTS") || err.contains("scheme")),
            "{}: {}",
            url,
            err
        );
    }
    assert!(
        cdp.host_headers.lock().unwrap().is_empty(),
        "no CDP connection should be made"
    );
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_refuses_redirect_and_final_url_outside_the_allowlist() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.redirect_hops = vec!["http://evil.test/landing".to_string()];
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("ZB_LOGIN_BROWSER_HOSTS"), "{}", err);
    assert!(
        cdp.target_closed.load(Ordering::SeqCst),
        "target should be closed"
    );

    let mut config = FakeCdpConfig::new();
    config.final_url = "http://evil.test/landing".to_string();
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("ZB_LOGIN_BROWSER_HOSTS"), "{}", err);
    assert!(
        cdp.target_closed.load(Ordering::SeqCst),
        "target should be closed"
    );
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_refuses_non_2xx_and_navigation_errors() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.status = 404;
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("HTTP 404"), "{}", err);

    let mut config = FakeCdpConfig::new();
    config.navigate_error = Some("net::ERR_NAME_NOT_RESOLVED".to_string());
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("ERR_NAME_NOT_RESOLVED"), "{}", err);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_refuses_failed_navigation_after_settle_redirect() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.settle_failed = Some((
        "http://example.test/broken".to_string(),
        "ERR_CONNECTION_REFUSED".to_string(),
    ));
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = login_fetch(&t, &env, "settle-failed", "http://example.test/page");
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("ERR_CONNECTION_REFUSED"), "{}", err);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_refuses_error_status_after_settle_redirect() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.settle_navigation = Some(("http://example.test/missing".to_string(), 404));
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = login_fetch(&t, &env, "settle-404", "http://example.test/page");
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("HTTP 404"), "{}", err);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_refuses_oversized_textless_and_password_pages() {
    let t = T::new();
    open_program(&t);

    let mut config = FakeCdpConfig::new();
    config.html = format!(
        "<html><body>{}</body></html>",
        "a".repeat(MAX_SNAPSHOT_BYTES)
    );
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(
        err.contains("snapshot html is") && err.contains("exceeds"),
        "{}",
        err
    );

    let mut config = FakeCdpConfig::new();
    config.text_polls = vec![" \n\t ".to_string()];
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("page yielded no visible text"), "{}", err);

    let mut config = FakeCdpConfig::new();
    config.password_visible = true;
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("visible password input"), "{}", err);

    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_refuses_redirect_to_login_wall() {
    let t = T::new();
    open_program(&t);
    for path in [
        "/login",
        "/signin",
        "/sign-in",
        "/auth",
        "/sso",
        "/oauth/authorize",
        "/session-expired",
        "/account",
    ] {
        let mut config = FakeCdpConfig::new();
        config.final_url = format!("http://example.test{}", path);
        let cdp = spawn_fake_cdp(config);
        let cdp_url = cdp.url();
        let env = login_env(&cdp_url, "example.test");
        let (code, out, err) = login_fetch(&t, &env, "page", "http://example.test/page");
        assert_eq!(code, 1, "{} out={} err={}", path, out, err);
        assert!(err.contains("login wall"), "{}: {}", path, err);
    }
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));

    // A redirect to a path that merely contains a login-ish word is not refused.
    for path in ["/authors", "/authorization-testing-rules", "/login-help"] {
        let mut config = FakeCdpConfig::new();
        config.final_url = format!("http://example.test{}", path);
        let cdp = spawn_fake_cdp(config);
        let cdp_url = cdp.url();
        let env = login_env(&cdp_url, "example.test");
        let (code, out, err) = login_fetch(&t, &env, "other", "http://example.test/page");
        assert_eq!(code, 0, "{} out={} err={}", path, out, err);
    }

    // A login-ish URL requested directly is not a redirect refusal.
    for path in ["/login", "/authorization-testing-rules"] {
        let mut config = FakeCdpConfig::new();
        config.final_url = format!("http://example.test{}", path);
        let cdp = spawn_fake_cdp(config);
        let cdp_url = cdp.url();
        let env = login_env(&cdp_url, "example.test");
        let url = format!("http://example.test{}", path);
        let (code, out, err) = login_fetch(&t, &env, "direct", &url);
        assert_eq!(code, 0, "{} out={} err={}", path, out, err);
    }
}

#[test]
fn snapshot_fetch_login_refuses_username_first_form() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.username_visible = true;
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = login_fetch(&t, &env, "page", "http://example.test/page");
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("login wall"), "{}", err);
    assert!(err.contains("username-first"), "{}", err);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_fails_closed_when_status_is_missing() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.omit_status = true;
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = login_fetch(&t, &env, "page", "http://example.test/page");
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("no HTTP status"), "{}", err);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_strips_scripts_hidden_values_and_csrf_meta() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.html = "<html><head><meta name=\"csrf-token\" content=\"csrfSecret\"><meta name=\"viewport\" content=\"width=device-width\"></head><body><p>Visible page text</p><script>window.secret = 'scriptSecret';</script><input type=\"hidden\" name=\"authenticity_token\" value=\"hiddenSecret\"><input type=\"text\" name=\"q\" value=\"keepMe\"></body></html>".to_string();
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = login_fetch(&t, &env, "sanitized", "http://example.test/page");
    assert_eq!(code, 0, "out={} err={}", out, err);
    let html = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "sanitized",
        "--form",
        "html",
    ]);
    assert!(!html.contains("scriptSecret"), "{}", html);
    assert!(!html.contains("<script"), "{}", html);
    assert!(!html.contains("hiddenSecret"), "{}", html);
    assert!(!html.contains("csrfSecret"), "{}", html);
    assert!(!html.contains("csrf-token"), "{}", html);
    assert!(html.contains("Visible page text"), "{}", html);
    assert!(html.contains("keepMe"), "{}", html);
    let text = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "sanitized",
        "--form",
        "text",
    ]);
    assert!(text.contains("Visible page text"), "{}", text);
}

#[test]
fn snapshot_fetch_login_answers_cdp_ping_with_pong() {
    let t = T::new();
    open_program(&t);
    let mut config = FakeCdpConfig::new();
    config.send_ping = true;
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = login_fetch(&t, &env, "page", "http://example.test/page");
    assert_eq!(code, 0, "out={} err={}", out, err);
    assert!(
        cdp.pong_received.load(Ordering::SeqCst),
        "client should answer Ping with Pong"
    );
}

#[test]
fn snapshot_fetch_login_waits_for_late_content_and_pending_xhr() {
    let t = T::new();
    open_program(&t);

    let mut config = FakeCdpConfig::new();
    config.text_polls = vec![
        "Loading...".to_string(),
        "Loading...".to_string(),
        "Final content".to_string(),
    ];
    config.html = "<html><body><p>Final content</p></body></html>".to_string();
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "late",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 0, "out={} err={}", out, err);
    let body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "late",
    ]);
    assert!(body.contains("Final content"), "{}", body);
    assert!(cdp.target_closed.load(Ordering::SeqCst));
    let hosts = cdp.host_headers.lock().unwrap().clone();
    assert!(!hosts.is_empty(), "CDP HTTP request should be made");
    for host in hosts {
        assert!(
            host == "127.0.0.1" || host.parse::<std::net::IpAddr>().is_ok(),
            "Host header must be an IP or 127.0.0.1, got {:?}",
            host
        );
    }

    let mut config = FakeCdpConfig::new();
    config.text_polls = vec!["Final content".to_string()];
    config.pending_xhr_polls = Some(3);
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "xhr",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 0, "out={} err={}", out, err);
    let body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "xhr",
    ]);
    assert!(body.contains("Final content"), "{}", body);
}

#[test]
fn snapshot_fetch_login_fails_when_the_page_never_settles() {
    let t = T::new();
    open_program(&t);

    let mut config = FakeCdpConfig::new();
    config.never_settle = true;
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("timed out"), "{}", err);

    let mut config = FakeCdpConfig::new();
    config.never_finish_xhr = true;
    let cdp = spawn_fake_cdp(config);
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("timed out"), "{}", err);
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn snapshot_fetch_login_fails_when_the_login_browser_is_busy() {
    let t = T::new();
    open_program(&t);
    let lock = t.root.join(".locks/login-browser.lock");
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "held\n").unwrap();
    let cdp = spawn_fake_cdp(FakeCdpConfig::new());
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let (code, out, err) = t.run_env(
        &[
            "snapshot",
            "fetch",
            "--program",
            "hackerone/acme",
            "--kind",
            "announcements",
            "--name",
            "page",
            "--url",
            "http://example.test/page",
            "--login",
        ],
        &env,
    );
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("login browser busy"), "{}", err);
    assert!(
        cdp.host_headers.lock().unwrap().is_empty(),
        "no CDP connection should be made"
    );
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn serve_mcp_fetch_snapshot_login_uses_the_login_browser() {
    let t = T::new();
    open_program(&t);
    let cdp = spawn_fake_cdp(FakeCdpConfig::new());
    let cdp_url = cdp.url();
    let env = login_env(&cdp_url, "example.test");
    let server = Serve::start_env(&t, &env);
    let mcp = HttpMcp::start(server.port);
    let result = mcp.ok_json(
        "fetch_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "login-page",
            "url": "http://example.test/page",
            "login": true,
        }),
    );
    assert_eq!(result["changed"], json!(true));
    let body = mcp.ok(
        "read_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "announcements",
            "name": "login-page",
            "form": "text",
        }),
    );
    assert!(body.contains("Visible page text"), "{}", body);
}

#[test]
#[ignore]
fn chromium_login_capture_renders_a_local_page() {
    let Ok(cdp_url) = std::env::var("ZB_TEST_CHROMIUM_CDP_URL") else {
        eprintln!("skipping: set ZB_TEST_CHROMIUM_CDP_URL to a running Chromium CDP endpoint");
        return;
    };
    let t = T::new();
    open_program(&t);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let n = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..n]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = match path {
                "/page" => "<html><body><p>Initial text</p><div id=\"root\"></div><script>setTimeout(() => { document.getElementById('root').innerText = 'Rendered later'; }, 100);</script></body></html>",
                "/username" => "<html><body><p>Sign in</p><form><input autocomplete=\"username\" name=\"identifier\"><button>Next</button></form></body></html>",
                "/shadow" => "<html><body><p>Sign in</p><div id=\"host\"></div><script>const root = document.getElementById('host').attachShadow({mode:'open'}); root.innerHTML = '<input type=\"password\" name=\"pw\">';</script></body></html>",
                "/iframe" => "<html><body><p>Sign in</p><iframe srcdoc=\"<input type='password' name='pw'>\"></iframe></body></html>",
                "/newsletter" => "<html><body><header><a href=\"/login\">Sign in</a></header><main><p>Public program page</p><form><input type=\"email\" name=\"email\" placeholder=\"Email\"><button>Subscribe</button></form></main></body></html>",
                "/authorization-testing-rules" => "<html><body><h1>Authorization testing rules</h1><p>Public text</p></body></html>",
                "/redirect-login" => "<html><body><p>Redirecting...</p><script>location.href = '/login';</script></body></html>",
                "/login" => "<html><body><h1>Sign in</h1><p>Username only</p><form><input autocomplete=\"username\" name=\"username\"><button>Next</button></form></body></html>",
                _ => "<html><body><p>Not found</p></body></html>",
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    let env = [
        ("ZB_LOGIN_BROWSER_CDP_URL", cdp_url.as_str()),
        ("ZB_LOGIN_BROWSER_HOSTS", "127.0.0.1"),
        ("ZB_LOGIN_BROWSER_SETTLE_MS", "500"),
        ("ZB_LOGIN_BROWSER_CAP_MS", "15000"),
    ];
    let (code, out, err) = login_fetch(&t, &env, "rendered", &format!("{}/page", base));
    assert_eq!(code, 0, "out={} err={}", out, err);
    let body = t.zb_ok(&[
        "snapshot",
        "show",
        "--program",
        "hackerone/acme",
        "--kind",
        "announcements",
        "--name",
        "rendered",
    ]);
    assert!(body.contains("Rendered later"), "{}", body);

    for (name, path, needle) in [
        ("username", "/username", "username-first"),
        ("shadow", "/shadow", "visible password input"),
        ("iframe", "/iframe", "visible password input"),
        ("redirect", "/redirect-login", "login wall"),
    ] {
        let (code, out, err) = login_fetch(&t, &env, name, &format!("{}{}", base, path));
        assert_eq!(code, 1, "{} out={} err={}", path, out, err);
        assert!(err.contains(needle), "{}: {}", path, err);
    }

    for (name, path) in [
        ("newsletter", "/newsletter"),
        ("rules", "/authorization-testing-rules"),
    ] {
        let (code, out, err) = login_fetch(&t, &env, name, &format!("{}{}", base, path));
        assert_eq!(code, 0, "{} out={} err={}", path, out, err);
    }
}

#[test]
fn policy_fetch_refuses_redirect_to_login_wall() {
    let t = T::new();
    open_program(&t);
    let landing = html_stub_path("/login", "<h1>Sign in</h1><p>Please sign in</p>");
    let redirect = redirect_stub(&landing);
    let (code, out, err) = t.run(&[
        "policy",
        "fetch",
        "hackerone/acme",
        "--url",
        &redirect,
    ]);
    assert_eq!(code, 1, "out={} err={}", out, err);
    assert!(err.contains("login wall"), "{}", err);
    assert_eq!(
        std::fs::read_to_string(t.root.join("programs/hackerone/acme/policy.md")).unwrap(),
        "# Policy\n"
    );
    let listed: Value = serde_json::from_str(&t.zb_ok(&[
        "snapshot",
        "list",
        "--program",
        "hackerone/acme",
        "--json",
    ]))
    .unwrap();
    assert_eq!(listed, json!([]));
}

#[test]
fn init_migrates_a_v7_store_keeping_snapshots() {
    let t = T::new();
    open_program(&t);
    t.seed_snapshots("hackerone/acme");
    let conn = t.db();
    conn.execute_batch(
        "CREATE TABLE snapshots_v7 (subject_kind TEXT NOT NULL, subject TEXT NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL, version INTEGER NOT NULL, source TEXT NOT NULL, fetched_at TEXT NOT NULL, sha256 TEXT NOT NULL, text TEXT NOT NULL, html TEXT NOT NULL, text_bytes INTEGER NOT NULL, html_bytes INTEGER NOT NULL, PRIMARY KEY (subject_kind, subject, kind, name, version));
         INSERT INTO snapshots_v7 SELECT subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes FROM snapshots;
         DROP TABLE snapshots;
         ALTER TABLE snapshots_v7 RENAME TO snapshots;
         CREATE INDEX IF NOT EXISTS snapshots_subject ON snapshots (subject_kind, subject, kind, name);
         UPDATE schema_version SET version = 7;",
    )
    .unwrap();
    drop(conn);
    t.zb_ok(&["init"]);
    let conn = t.db();
    let version: i64 = conn
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, zb_core::store::SCHEMA_VERSION);
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM snapshots WHERE login_wall = 0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(rows > 0, "existing snapshots survive migration");
    drop(conn);
    let (code, payload) = gate(&t, "hackerone/acme", "api.acme.com");
    assert_eq!(code, 0, "{}", payload);
}

#[test]
fn serve_mcp_marks_login_wall_and_gate_ignores_it() {
    let t = T::new();
    open_program(&t);
    t.seed_snapshots("hackerone/acme");
    let server = Serve::start(&t);
    let mcp = HttpMcp::start(server.port);

    mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "scope",
            "name": "page",
            "source": "https://hackerone.test/scope",
            "payloadB64": payload_b64("Scope v2 text", "<p>Scope v2 text</p>"),
        }),
    );
    let marked = mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "scope",
            "name": "page",
            "source": "https://hackerone.test/scope",
            "loginWall": true,
        }),
    );
    assert_eq!(marked["version"], json!(2));
    assert_eq!(marked["changed"], json!(false));

    let listed = mcp.ok_json("list_snapshots", json!({"program": "hackerone/acme"}));
    let scope = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == json!("scope") && e["name"] == json!("page"))
        .expect("scope listed");
    assert_eq!(scope["login_wall"], json!(true));

    let (passed, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", passed);
    let gate_payload: Value =
        serde_json::from_str(passed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("PASS"), "{}", gate_payload);

    let refused = mcp.request(
        "tools/call",
        json!({
            "name": "save_snapshot",
            "arguments": {
                "program": "hackerone/acme",
                "kind": "scope",
                "name": "page",
                "source": "https://hackerone.test/scope",
                "loginWall": true,
                "notStated": true,
            },
        }),
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("loginWall"),
        "{}",
        refused
    );

    mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "testing",
            "name": "page",
            "source": "https://hackerone.test/testing",
            "loginWall": true,
        }),
    );
    let (blocked, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", blocked);
    let gate_payload: Value =
        serde_json::from_str(blocked["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("BLOCKED"), "{}", gate_payload);
    assert!(
        texts(&gate_payload["reasons"]).contains(&"missing program snapshots: testing".to_string()),
        "{}",
        gate_payload
    );

    mcp.ok_json(
        "save_snapshot",
        json!({
            "program": "hackerone/acme",
            "kind": "testing",
            "name": "page",
            "source": "https://hackerone.test/testing",
            "payloadB64": payload_b64("Testing v2 text", "<p>Testing v2 text</p>"),
        }),
    );
    let (passed, failed) = mcp.call(
        "run_gate",
        json!({"program": "hackerone/acme", "asset": "api.acme.com"}),
    );
    assert!(!failed, "{}", passed);
    let gate_payload: Value =
        serde_json::from_str(passed["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["result"], json!("PASS"), "{}", gate_payload);
    assert_eq!(server.shutdown(), 0);
}
