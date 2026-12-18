mod common;
use common::*;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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
        if method == "initialize" and mode == "garbage":
            self._send(200, "not json", "text/plain")
        elif method == "initialize":
            if mode == "absent":
                zb_api = None
            elif mode == "p99":
                zb_api = {"protocol": 99, "api": "9.9.9", "min_protocol": 99, "max_protocol": 99}
            else:
                zb_api = {"protocol": 1, "api": "0.3.0", "min_protocol": 1, "max_protocol": 1}
            caps = {"tools": {}}
            if zb_api is not None:
                caps["zb_api"] = zb_api
            result = {"protocolVersion": "2025-11-25", "capabilities": caps, "serverInfo": {"name": "zb", "version": "0.3.0"}}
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
    fs::write(&stub_path, STUB_PY).unwrap();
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
    t.zb_ok(&["auth", "login", "--url", &url, "--token-file", tok.to_str().unwrap()]);

    let mut proxy = Command::new(zb_bin())
        .args(["mcp", "proxy", "--url", &url])
        .env("HOME", &t.home)
        .env("XDG_CONFIG_HOME", t.home.join(".config"))
        .env("ZUBUG_DATA", "")
        .env("ZUBUG_CACHE", "")
        .env("USER", "tester")
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp proxy");
    {
        let stdin = proxy.stdin.as_mut().expect("proxy stdin");
        writeln!(stdin, "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"api-version-test\",\"version\":\"0\"}}}}}}").unwrap();
        writeln!(stdin, "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{{}}}}").unwrap();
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
    assert!(!success, "absent zb_api must exit nonzero; stderr: {stderr}");
    assert!(stderr.contains("server api version mismatch"), "stderr: {stderr}");
    assert!(stderr.contains("server protocol 0"), "stderr: {stderr}");
    assert!(stderr.contains("required protocol range [1, 1]"), "stderr: {stderr}");
    assert_eq!(counts, vec!["initialize".to_string()], "zero tools/list after rejection");
}

#[test]
fn proxy_rejects_server_with_protocol_99_and_never_lists_tools() {
    let (success, _stdout, stderr, counts) = run_proxy_mode("p99");
    assert!(!success, "protocol 99 must exit nonzero; stderr: {stderr}");
    assert!(stderr.contains("server api version mismatch"), "stderr: {stderr}");
    assert!(stderr.contains("server protocol 99"), "stderr: {stderr}");
    assert!(stderr.contains("api 9.9.9"), "stderr: {stderr}");
    assert!(stderr.contains("required protocol range [1, 1]"), "stderr: {stderr}");
    assert_eq!(counts, vec!["initialize".to_string()], "zero tools/list after rejection");
}

#[test]
fn proxy_rejects_malformed_initialize_response_and_never_lists_tools() {
    let (success, stdout, stderr, counts) = run_proxy_mode("garbage");
    assert!(!success, "malformed initialize must exit nonzero; stderr: {stderr}");
    assert!(stderr.contains("malformed initialize response"), "stderr: {stderr}");
    assert!(!stdout.contains("not json"), "malformed body must not be forwarded: {stdout}");
    assert_eq!(counts, vec!["initialize".to_string()], "zero tools/list after rejection");
}

#[test]
fn version_flag_reports_api_and_protocol() {
    let t = T::new();
    let (code, out, _err) = t.run_no_root(&["--version"]);
    assert_eq!(code, 0);
    assert!(out.contains("0.3.0"), "stdout: {out}");
    assert!(out.contains("protocol 1"), "stdout: {out}");
}

#[test]
fn proxy_accepts_matching_server_and_forwards_tools_list() {
    let (success, stdout, stderr, counts) = run_proxy_mode("match");
    assert!(success, "matching server must exit 0; stderr: {stderr}");
    assert!(stdout.contains("\"tools\""), "stdout: {stdout}");
    assert_eq!(counts, vec!["initialize".to_string(), "tools/list".to_string()]);
}