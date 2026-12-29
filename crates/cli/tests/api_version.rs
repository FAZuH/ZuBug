mod common;
use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::sync::mpsc::channel;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use std::time::Instant;

use common::*;
use serde_json::json;

const STUB_PY: &str = r##"
import json, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port_file, count_file, mode = sys.argv[1], sys.argv[2], sys.argv[3]

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a):
        pass
    def _send(self, code, body, ctype="application/json", extra=None):
        b = body.encode() if isinstance(body, str) else body
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)
    def do_GET(self):
        self._send(404, b"")
    def _initialize(self, rid, protocol, sid):
        zb_api = {"protocol": protocol, "api": "__ZB_API_VERSION__", "min_protocol": protocol, "max_protocol": protocol}
        self._send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"capabilities": {"zb_api": zb_api}}}), extra={"Mcp-Session-Id": sid})
    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n) if n else b""
        try:
            req = json.loads(raw.decode())
        except Exception:
            req = {}
        method = req.get("method", "")
        with open(count_file, "a") as f:
            f.write(method + "\n")
        rid = req.get("id", 1)
        if mode == "http500":
            self._send(500, "server error", "text/plain")
        elif mode == "unauthorized":
            self._send(401, "unauthorized", "text/plain")
        elif method == "initialize" and mode.startswith("lost_"):
            with open(count_file) as f:
                nth = f.read().split().count("initialize")
            protocol = 99 if mode == "lost_upgraded" and nth > 1 else 1
            if mode == "lost_refused" and nth > 1:
                self._send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "error": {"code": -32602, "message": "stub: upgrade the client"}}))
            else:
                self._initialize(rid, protocol, "session-%d" % nth)
        elif mode.startswith("lost_"):
            message = "Invalid params" if mode == "lost_other_error" else "zb api version negotiation required: stub"
            self._send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "error": {"code": -32602, "message": message}}))
        elif method == "initialize" and mode == "garbage":
            self._send(200, "not json", "text/plain")
        elif method == "initialize":
            if mode == "absent":
                zb_api = None
            elif mode == "p99":
                zb_api = {"protocol": 99, "api": "9.9.9", "min_protocol": 99, "max_protocol": 99}
            else:
                zb_api = {"protocol": 1, "api": "__ZB_API_VERSION__", "min_protocol": 1, "max_protocol": 1}
            caps = {"tools": {}}
            if zb_api is not None:
                caps["zb_api"] = zb_api
            result = {"protocolVersion": "2025-11-25", "capabilities": caps, "serverInfo": {"name": "zb", "version": "__ZB_API_VERSION__"}}
            extra = {"Mcp-Session-Id": "test-session-1"} if mode == "match" else None
            self._send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "result": result}), extra=extra)
        elif method == "tools/list":
            if mode == "match" and self.headers.get("Mcp-Session-Id") != "test-session-1":
                self._send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "error": {"code": -32602, "message": "negotiation required"}}))
            else:
                self._send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"tools": []}}))
        else:
            self._send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}))

srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(port_file, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
"##;

struct Stub {
    child: Child,
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn run_proxy_mode(mode: &str) -> (bool, String, String, Vec<String>) {
    let t = T::new();
    t.init();
    let stub_path = t.tmp.join("stub.py");
    fs::write(
        &stub_path,
        STUB_PY.replace("__ZB_API_VERSION__", zb_core::API_VERSION),
    )
    .unwrap();
    let port_file = t.tmp.join("port.txt");
    let count_file = t.tmp.join("count.txt");
    let _stub = Stub {
        child: Command::new("python3")
            .args([
                stub_path.to_str().unwrap(),
                port_file.to_str().unwrap(),
                count_file.to_str().unwrap(),
                mode,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir(&t.tmp)
            .spawn()
            .expect("spawn python3 stub (python3 required for this test)"),
    };
    let mut port: u16 = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(&port_file) {
            if let Ok(p) = text.trim().parse::<u16>() {
                if p > 0 {
                    port = p;
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(port > 0, "stub did not publish a port");
    let url = format!("http://127.0.0.1:{port}");
    let tok = t.tmp.join("tok");
    fs::write(&tok, "proxy-stub-token\n").unwrap();
    fs::set_permissions(&tok, fs::Permissions::from_mode(0o600)).unwrap();
    t.zb_ok(&[
        "auth",
        "login",
        "--url",
        &url,
        "--token-file",
        tok.to_str().unwrap(),
    ]);

    let mut cmd = Command::new(zb_bin());
    cmd.args(["mcp", "proxy", "--url", &url]);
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
        writeln!(stdin, "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"api-version-test\",\"version\":\"0\"}}}}}}").unwrap();
        writeln!(
            stdin,
            "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{{}}}}"
        )
        .unwrap();
    }
    drop(proxy.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        match proxy.try_wait().expect("proxy try_wait") {
            Some(s) => break s,
            None => {
                if Instant::now() >= deadline {
                    let _ = proxy.kill();
                    panic!("proxy did not exit within 20s (mode {mode})");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let out = proxy.wait_with_output().expect("proxy output");
    let counts: Vec<String> = fs::read_to_string(&count_file)
        .unwrap_or_default()
        .lines()
        .map(|l| l.to_string())
        .collect();
    (
        status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        counts,
    )
}

#[test]
fn proxy_rejects_server_with_absent_zb_api_and_never_lists_tools() {
    let (success, _stdout, stderr, counts) = run_proxy_mode("absent");
    assert!(
        !success,
        "absent zb_api must exit nonzero; stderr: {stderr}"
    );
    assert!(
        stderr.contains("server api version mismatch"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("server protocol 0"), "stderr: {stderr}");
    assert!(
        stderr.contains("required protocol range [1, 1]"),
        "stderr: {stderr}"
    );
    assert_eq!(
        counts,
        vec!["initialize".to_string()],
        "zero tools/list after rejection"
    );
}

#[test]
fn proxy_rejects_server_with_protocol_99_and_never_lists_tools() {
    let (success, _stdout, stderr, counts) = run_proxy_mode("p99");
    assert!(!success, "protocol 99 must exit nonzero; stderr: {stderr}");
    assert!(
        stderr.contains("server api version mismatch"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("server protocol 99"), "stderr: {stderr}");
    assert!(stderr.contains("api 9.9.9"), "stderr: {stderr}");
    assert!(
        stderr.contains("required protocol range [1, 1]"),
        "stderr: {stderr}"
    );
    assert_eq!(
        counts,
        vec!["initialize".to_string()],
        "zero tools/list after rejection"
    );
}

#[test]
fn proxy_rejects_malformed_initialize_response_and_never_lists_tools() {
    let (success, stdout, stderr, counts) = run_proxy_mode("garbage");
    assert!(
        !success,
        "malformed initialize must exit nonzero; stderr: {stderr}"
    );
    assert!(
        stderr.contains("malformed initialize response"),
        "stderr: {stderr}"
    );
    assert!(
        !stdout.contains("not json"),
        "malformed body must not be forwarded: {stdout}"
    );
    assert_eq!(
        counts,
        vec!["initialize".to_string()],
        "zero tools/list after rejection"
    );
}

#[test]
fn version_flag_reports_api_and_protocol() {
    let t = T::new();
    let (code, out, _err) = t.run_no_root(&["--version"]);
    assert_eq!(code, 0);
    assert!(out.contains(zb_core::API_VERSION), "stdout: {out}");
    assert!(out.contains("protocol 1"), "stdout: {out}");
}

#[test]
fn proxy_accepts_matching_server_and_forwards_tools_list() {
    let (success, stdout, stderr, counts) = run_proxy_mode("match");
    assert!(success, "matching server must exit 0; stderr: {stderr}");
    assert!(stdout.contains("\"tools\""), "stdout: {stdout}");
    assert_eq!(
        counts,
        vec!["initialize".to_string(), "tools/list".to_string()]
    );
}

fn proxy_stdout_lines(stdout: &str) -> Vec<serde_json::Value> {
    stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("proxy line JSON"))
        .collect()
}

#[test]
fn proxy_unauthorized_replies_with_request_id_and_exits_nonzero() {
    let (success, stdout, stderr, _counts) = run_proxy_mode("unauthorized");
    assert!(!success, "unauthorized must exit nonzero; stderr: {stderr}");
    let lines = proxy_stdout_lines(&stdout);
    assert_eq!(
        lines.len(),
        1,
        "the first request is answered before exit: {stdout}"
    );
    assert_eq!(lines[0]["id"], json!(1));
    assert_eq!(lines[0]["error"]["code"], json!(-32000));
    assert!(
        lines[0]["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("unauthorized"),
        "{}",
        lines[0]
    );
    assert!(stderr.contains("unauthorized"), "stderr: {stderr}");
}

#[test]
fn proxy_http_error_echoes_numeric_request_ids() {
    let (success, stdout, stderr, _counts) = run_proxy_mode("http500");
    assert!(success, "proxy exits 0 after stdin EOF; stderr: {stderr}");
    let lines = proxy_stdout_lines(&stdout);
    assert_eq!(lines.len(), 2, "stdout: {stdout}");
    assert_eq!(lines[0]["jsonrpc"], json!("2.0"));
    assert_eq!(lines[0]["id"], json!(1));
    assert_eq!(lines[1]["id"], json!(2));
    for line in &lines {
        assert!(line["id"].is_number(), "id must stay a number: {}", line);
        assert_eq!(line["error"]["code"], json!(-32000), "{}", line);
        assert!(
            line["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("HTTP 500"),
            "{}",
            line
        );
    }
}

#[test]
fn proxy_connect_failure_echoes_request_ids_and_skips_notifications() {
    let t = T::new();
    t.init();
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind free port");
        listener.local_addr().unwrap().port()
    };
    let url = format!("http://127.0.0.1:{port}");
    let tok = t.tmp.join("tok");
    fs::write(&tok, "proxy-stub-token\n").unwrap();
    fs::set_permissions(&tok, fs::Permissions::from_mode(0o600)).unwrap();
    t.zb_ok(&[
        "auth",
        "login",
        "--url",
        &url,
        "--token-file",
        tok.to_str().unwrap(),
    ]);

    let mut cmd = Command::new(zb_bin());
    cmd.args(["mcp", "proxy", "--url", &url]);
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
            "{{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"api-version-test\",\"version\":\"0\"}}}}}}"
        )
        .unwrap();
        writeln!(
            stdin,
            "{{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}}"
        )
        .unwrap();
        writeln!(
            stdin,
            "{{\"jsonrpc\":\"2.0\",\"id\":\"req-abc\",\"method\":\"tools/list\",\"params\":{{}}}}"
        )
        .unwrap();
    }
    drop(proxy.stdin.take());
    let out = proxy.wait_with_output().expect("proxy output");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let lines = proxy_stdout_lines(&stdout);
    assert_eq!(
        lines.len(),
        2,
        "one error per request and none for the notification: {stdout}"
    );
    assert_eq!(lines[0]["jsonrpc"], json!("2.0"));
    assert_eq!(
        lines[0]["id"],
        json!(7),
        "numeric id preserved: {}",
        lines[0]
    );
    assert_eq!(
        lines[1]["id"],
        json!("req-abc"),
        "string id preserved: {}",
        lines[1]
    );
    for line in &lines {
        assert_ne!(line["id"], serde_json::Value::Null, "{}", line);
        assert_eq!(line["error"]["code"], json!(-32000), "{}", line);
        assert!(
            line["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("cannot connect"),
            "{}",
            line
        );
    }
}
#[test]
fn proxy_replays_a_rejected_request_only_once() {
    let (success, stdout, stderr, counts) = run_proxy_mode("lost_always");
    assert!(success, "stderr: {stderr}");
    assert_eq!(
        counts,
        ["initialize", "tools/list", "initialize", "tools/list"]
    );
    let lines = proxy_stdout_lines(&stdout);
    assert_eq!(
        lines.len(),
        2,
        "the replayed initialize stays internal: {stdout}"
    );
    assert_eq!(lines[1]["id"], json!(2));
    assert_eq!(lines[1]["error"]["code"], json!(-32602));
}

#[test]
fn proxy_fails_closed_when_the_restarted_server_is_incompatible() {
    let (success, stdout, stderr, counts) = run_proxy_mode("lost_upgraded");
    assert!(!success, "stderr: {stderr}");
    assert!(stderr.contains("server protocol 99"), "stderr: {stderr}");
    assert_eq!(counts, ["initialize", "tools/list", "initialize"]);
    let lines = proxy_stdout_lines(&stdout);
    assert_eq!(lines[1]["id"], json!(2), "stdout: {stdout}");
    assert!(
        lines[1]["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("server api version mismatch"),
        "stdout: {stdout}"
    );
}

#[test]
fn proxy_passes_on_why_the_restarted_server_refused_it() {
    let (success, stdout, stderr, counts) = run_proxy_mode("lost_refused");
    assert!(!success, "stderr: {stderr}");
    assert!(
        stderr.contains("stub: upgrade the client"),
        "stderr: {stderr}"
    );
    assert_eq!(counts, ["initialize", "tools/list", "initialize"]);
    let lines = proxy_stdout_lines(&stdout);
    assert_eq!(lines[1]["id"], json!(2), "stdout: {stdout}");
    assert!(
        lines[1]["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("stub: upgrade the client"),
        "stdout: {stdout}"
    );
}

#[test]
fn proxy_does_not_replay_after_an_unrelated_error() {
    let (success, _stdout, stderr, counts) = run_proxy_mode("lost_other_error");
    assert!(success, "stderr: {stderr}");
    assert_eq!(counts, ["initialize", "tools/list"]);
}

/// Reads `source` on its own thread, so a silent child fails the test at
/// `recv_timeout` instead of hanging it, and its pipe stays drained.
fn lines_of(source: impl Read + Send + 'static) -> Receiver<String> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(source).lines().map_while(Result::ok) {
            let _ = sender.send(line);
        }
    });
    receiver
}

/// Starts `zb serve` and returns the port it listens on; 0 lets it pick one.
fn spawn_serve(t: &T, port: u16, token_file: &str) -> (Stub, u16) {
    let admin_token_file = write_admin_token(&t.tmp, 0o600);
    let mut cmd = Command::new(zb_bin());
    cmd.args(["--root", t.root.to_str().unwrap(), "serve"]);
    cmd.args([
        "--port",
        &port.to_string(),
        "--token-file",
        token_file,
        "--admin-token-file",
        admin_token_file.to_str().unwrap(),
    ]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut server = Stub {
        child: cmd
            .current_dir(&t.tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn zb serve"),
    };
    let log = lines_of(server.child.stderr.take().expect("serve stderr"));
    loop {
        let line = log
            .recv_timeout(Duration::from_secs(10))
            .expect("zb serve did not print its address");
        if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            return (server, digits.parse().expect("port"));
        }
    }
}

#[test]
fn proxy_runs_a_write_call_once_after_a_server_restart() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let tok = t.tmp.join("tok");
    fs::write(&tok, "proxy-restart-token\n").unwrap();
    fs::set_permissions(&tok, fs::Permissions::from_mode(0o600)).unwrap();
    let tok = tok.to_str().unwrap();
    let (server, port) = spawn_serve(&t, 0, tok);
    let url = format!("http://127.0.0.1:{port}");
    t.zb_ok(&["auth", "login", "--url", &url, "--token-file", tok]);

    let mut cmd = Command::new(zb_bin());
    cmd.args(["mcp", "proxy", "--url", &url]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut proxy = Stub {
        child: cmd
            .current_dir(&t.tmp)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn zb mcp proxy"),
    };
    let mut stdin = proxy.child.stdin.take().expect("proxy stdin");
    let replies = lines_of(proxy.child.stdout.take().expect("proxy stdout"));
    let mut call = |request: serde_json::Value| -> serde_json::Value {
        writeln!(stdin, "{request}").unwrap();
        let line = replies
            .recv_timeout(Duration::from_secs(20))
            .expect("proxy did not answer");
        serde_json::from_str(&line).expect("proxy line JSON")
    };
    call(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "restart-test", "version": "0"}}}),
    );

    drop(server);
    let _server = spawn_serve(&t, port, tok);
    let reply = call(
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "add_ledger_entry", "arguments": {"target": "acme/api", "verdict": "rejected", "reason": "token review", "program": "hackerone/acme"}}}),
    );

    assert_eq!(reply["id"], json!(2), "{reply}");
    assert_eq!(reply["result"]["isError"], json!(false), "{reply}");
    assert_eq!(t.ledger_len(), 1);
}
