//! The `/files/` routes of `zb serve` and the file arguments of MCP over HTTP,
//! against the real binary on loopback.

mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FINDING: &str = "/files/finding/hackerone/acme/leak";
const HUNT: &str = "/files/hunt/hunt1";
const PROGRAM: &str = "/files/program/hackerone/acme";

struct Files {
    serve: Serve,
    t: T,
    finding: PathBuf,
    hunt: PathBuf,
    program: PathBuf,
}

impl Files {
    fn start() -> Files {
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
            "hackerone/acme/leak",
            "--title",
            "Token leak",
            "--asset",
            "api.acme.com",
        ]);
        // Where the server image keeps it: inside the store root.
        write_token(&t.root, 0o600);
        let finding = t.root.join("findings/hackerone/acme/leak");
        let program = t.root.join("programs/hackerone/acme");
        // `finding new` writes starter files; the tests begin without them.
        for name in ["FORM.md", "NOTES.md"] {
            let _ = fs::remove_file(finding.join(name));
        }
        let hunt = fs::read_dir(t.root.join("hunts"))
            .unwrap()
            .next()
            .expect("a hunt folder")
            .unwrap()
            .path();
        let serve = Serve::start(&t);
        Files {
            serve,
            t,
            finding,
            hunt,
            program,
        }
    }

    fn get(&self, target: &str) -> HttpResponse {
        http_request(self.serve.port, "GET", target, &[auth()], None)
    }

    fn put(&self, target: &str, body: &[u8], condition: (&str, &str)) -> HttpResponse {
        let hash = sha256_hex(body);
        http_request(
            self.serve.port,
            "PUT",
            target,
            &[auth(), ("X-Content-SHA256", &hash), condition],
            Some(body),
        )
    }

    fn create(&self, target: &str, body: &[u8]) -> HttpResponse {
        self.put(target, body, ("If-None-Match", "*"))
    }

    /// Send a request head only: the answer must not wait for a body.
    fn head_only(&self, head: &str) -> u16 {
        let mut stream = connect(self.serve.port);
        stream.write_all(head.as_bytes()).unwrap();
        read_status(&mut stream)
    }

    fn token_intact(&self) -> bool {
        fs::read_to_string(self.t.root.join("server-token"))
            .unwrap()
            .trim()
            == SERVE_TOKEN
    }
}

fn auth() -> (&'static str, &'static str) {
    static HEADER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    (
        "Authorization",
        HEADER.get_or_init(|| format!("Bearer {SERVE_TOKEN}")),
    )
}

fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
}

fn read_status(stream: &mut TcpStream) -> u16 {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(stream.read(&mut byte).expect("response head"), 1);
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head)
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

/// Every name under `dir`, without following links.
fn names(dir: &Path) -> Vec<String> {
    let mut out = vec![];
    for entry in fs::read_dir(dir).unwrap().flatten() {
        if entry.file_type().unwrap().is_dir() {
            out.extend(names(&entry.path()));
        }
        out.push(entry.file_name().to_string_lossy().into_owned());
    }
    out
}

fn listed(response: &HttpResponse) -> Vec<String> {
    assert_eq!(response.status, 200, "{}", response.text());
    response
        .json()
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn uploaded_file_is_stored_listed_and_downloaded() {
    let s = Files::start();
    let body = b"# Notes\n";
    let put = s.create(
        &format!("{FINDING}?path=.scratch%2Fevidence%2Frun%201.txt"),
        body,
    );
    assert_eq!(put.status, 201, "{}", put.text());
    assert_eq!(
        put.json(),
        json!({"path": ".scratch/evidence/run 1.txt", "size": 8, "sha256": sha256_hex(body)})
    );
    assert_eq!(
        fs::read(s.finding.join(".scratch/evidence/run 1.txt")).unwrap(),
        body
    );

    let got = s.get(&format!("{FINDING}?path=.scratch/evidence/run%201.txt"));
    assert_eq!(got.status, 200);
    assert_eq!(got.body, body);
    assert_eq!(got.header("content-type"), Some("application/octet-stream"));

    let list = s.get(FINDING);
    assert!(
        list.json().as_array().unwrap().contains(&put.json()),
        "{}",
        list.text()
    );
}

#[test]
fn file_larger_than_the_request_body_limit_is_streamed_both_ways() {
    let s = Files::start();
    let body: Vec<u8> = (0..5 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let target = format!("{FINDING}?path=.scratch/video/final.mp4");
    let put = s.create(&target, &body);
    assert_eq!(put.status, 201, "{}", put.text());
    assert!(s.get(&target).body == body);
    // Every other route keeps the 1 MiB limit.
    let big = vec![b' '; 2 * 1024 * 1024];
    let head = format!(
        "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {SERVE_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        big.len()
    );
    assert_eq!(s.head_only(&head), 413);
}

#[test]
fn token_and_origin_are_checked_before_the_body() {
    let s = Files::start();
    let put =
        format!("PUT {FINDING}?path=NOTES.md HTTP/1.1\r\nHost: x\r\nContent-Length: 1000000\r\n");
    for credential in [
        "",
        "Authorization: Bearer wrong\r\n",
        &format!("Authorization: Basic {SERVE_TOKEN}\r\n"),
    ] {
        assert_eq!(
            s.head_only(&format!("{put}{credential}\r\n")),
            401,
            "{credential}"
        );
    }
    let origin =
        format!("{put}Authorization: Bearer {SERVE_TOKEN}\r\nOrigin: http://evil.example\r\n\r\n");
    assert_eq!(s.head_only(&origin), 403);
    // Without a token nothing says whether a record exists.
    for target in [
        FINDING,
        "/files/finding/hackerone/acme/none",
        "/files",
        "/files/x",
    ] {
        let got = http_request(s.serve.port, "GET", target, &[], None);
        assert_eq!(got.status, 401, "{target}");
    }
    assert!(!s.finding.join("NOTES.md").exists());
}

#[test]
fn upload_needs_a_content_length_within_the_limit() {
    let s = Files::start();
    let head = |extra: &str| {
        format!(
            "PUT {FINDING}?path=NOTES.md HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {SERVE_TOKEN}\r\n{extra}\r\n"
        )
    };
    assert_eq!(s.head_only(&head("")), 411);
    assert_eq!(s.head_only(&head("Transfer-Encoding: chunked\r\n")), 411);
    assert_eq!(s.head_only(&head("Content-Length: 268435457\r\n")), 413);
    assert_eq!(s.head_only(&head("Content-Length: -1\r\n")), 400);
    assert!(!s.finding.join("NOTES.md").exists());
}

#[test]
fn upload_needs_its_hash_and_one_precondition() {
    let s = Files::start();
    let target = format!("{FINDING}?path=NOTES.md");
    let send = |headers: &[(&str, &str)]| {
        let mut all = vec![auth()];
        all.extend_from_slice(headers);
        http_request(s.serve.port, "PUT", &target, &all, Some(b"new")).status
    };
    let hash = sha256_hex(b"new");
    let other = sha256_hex(b"other");
    assert_eq!(send(&[("If-None-Match", "*")]), 400);
    assert_eq!(
        send(&[("X-Content-SHA256", "abc"), ("If-None-Match", "*")]),
        400
    );
    assert_eq!(send(&[("X-Content-SHA256", &hash)]), 428);
    assert_eq!(
        send(&[
            ("X-Content-SHA256", &hash),
            ("If-None-Match", "*"),
            ("If-Match", &other)
        ]),
        400
    );
    assert_eq!(send(&[("X-Content-SHA256", &hash), ("If-Match", "*")]), 400);
    assert_eq!(
        send(&[("X-Content-SHA256", &other), ("If-None-Match", "*")]),
        422
    );
    assert!(!s.finding.join("NOTES.md").exists());
    assert!(!names(&s.finding).iter().any(|n| n.starts_with(".zb-tmp-")));
}

#[test]
fn a_changed_server_copy_is_never_overwritten() {
    let s = Files::start();
    let target = format!("{FINDING}?path=NOTES.md");
    let notes = s.finding.join("NOTES.md");
    assert_eq!(s.create(&target, b"one").status, 201);
    assert_eq!(s.create(&target, b"two").status, 412);
    assert_eq!(fs::read(&notes).unwrap(), b"one");

    fs::write(&notes, "changed on the server").unwrap();
    let stale = format!("\"{}\"", sha256_hex(b"one"));
    assert_eq!(s.put(&target, b"two", ("If-Match", &stale)).status, 412);
    assert_eq!(fs::read(&notes).unwrap(), b"changed on the server");

    let current = sha256_hex(b"changed on the server");
    let put = s.put(&target, b"two", ("If-Match", &current));
    assert_eq!(put.status, 200, "{}", put.text());
    assert_eq!(fs::read(&notes).unwrap(), b"two");

    let gone = s.put(
        &format!("{FINDING}?path=FORM.md"),
        b"x",
        ("If-Match", &current),
    );
    assert_eq!(gone.status, 412);
}

#[test]
fn interrupted_upload_leaves_nothing_behind() {
    let s = Files::start();
    let mut stream = connect(s.serve.port);
    write!(
        stream,
        "PUT {FINDING}?path=NOTES.md HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {SERVE_TOKEN}\r\nIf-None-Match: *\r\nX-Content-SHA256: {}\r\nContent-Length: 100\r\n\r\nshort",
        sha256_hex(b"short")
    )
    .unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    assert_eq!(read_status(&mut stream), 400);
    assert!(!s.finding.join("NOTES.md").exists());
    assert!(!names(&s.finding).iter().any(|n| n.starts_with(".zb-tmp-")));
}

#[test]
fn expect_continue_is_answered_only_when_the_upload_is_wanted() {
    let s = Files::start();
    let head = |condition: &str| {
        format!(
            "PUT {FINDING}?path=NOTES.md HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {SERVE_TOKEN}\r\n{condition}\r\nX-Content-SHA256: {}\r\nContent-Length: 3\r\nExpect: 100-continue\r\n\r\n",
            sha256_hex(b"one")
        )
    };
    let mut stream = connect(s.serve.port);
    stream
        .write_all(head("If-None-Match: *").as_bytes())
        .unwrap();
    assert_eq!(read_status(&mut stream), 100);
    stream.write_all(b"one").unwrap();
    assert_eq!(read_status(&mut stream), 201);
    assert_eq!(s.head_only(&head("If-None-Match: *")), 412);
}

#[test]
fn paths_that_leave_the_record_folder_are_refused() {
    let s = Files::start();
    for path in [
        "",
        "..",
        "../server-token",
        "%2e%2e/server-token",
        "%2E%2E%2Fserver-token",
        ".scratch/../../../../../server-token",
        ".scratch/%2e%2e/%2e%2e/x",
        "./FORM.md",
        "/etc/passwd",
        "%2Fetc%2Fpasswd",
        ".scratch//x",
        ".scratch/x/",
        ".scratch%5C..%5Cx",
        ".scratch/.git/config",
        ".scratch/.GIT/config",
        ".scratch/.gitignore",
        ".gitignore",
        ".git/config",
        ".scratch/a%00b",
        ".scratch/a%0ab",
        ".scratch/a%zzb",
        ".scratch/%ff",
        &format!(".scratch/{}", "a".repeat(256)),
    ] {
        let target = format!("{FINDING}?path={path}");
        let got = s.get(&target);
        assert!(
            matches!(got.status, 400 | 403),
            "GET {path}: {}",
            got.status
        );
        let put = s.create(&target, b"x");
        assert!(
            matches!(put.status, 400 | 403),
            "PUT {path}: {}",
            put.status
        );
    }
    for reference in [
        "/files/finding/../../..",
        "/files/finding/%2e%2e%2f%2e%2e",
        "/files/finding/hackerone/acme/..",
        "/files/finding/hackerone/acme/leak/..",
        "/files/finding/",
        "/files/hunt/..",
        "/files/hunt/hunt1/..",
        "/files/program/..",
        "/files/program/hackerone/acme/../../..",
        "/files/ledger/x",
        "/files/finding",
        "/files",
    ] {
        let got = s.get(&format!("{reference}?path=server-token"));
        assert!(
            matches!(got.status, 400 | 404),
            "{reference}: {}",
            got.status
        );
    }
    // Encoded once only: this is an ordinary file name.
    let literal = s.create(&format!("{FINDING}?path=.scratch/%252e%252e"), b"x");
    assert_eq!(literal.status, 201, "{}", literal.text());
    assert!(s.finding.join(".scratch/%2e%2e").is_file());
    assert!(s.token_intact());
}

#[test]
fn symlinks_are_neither_followed_nor_listed() {
    let s = Files::start();
    let scratch = s.finding.join(".scratch");
    fs::create_dir_all(&scratch).unwrap();
    symlink(&s.t.root, scratch.join("root")).unwrap();
    symlink(s.t.root.join("server-token"), scratch.join("token.md")).unwrap();
    symlink(s.t.root.join("server-token"), s.finding.join("FORM.md")).unwrap();
    symlink(s.t.root.join("nowhere"), s.finding.join("NOTES.md")).unwrap();
    for path in [
        ".scratch/root/server-token",
        ".scratch/root/store.db",
        ".scratch/token.md",
        "FORM.md",
        "NOTES.md",
    ] {
        let target = format!("{FINDING}?path={path}");
        let got = s.get(&target);
        assert_eq!(got.status, 403, "GET {path}: {}", got.text());
        let put = s.create(&target, b"overwritten");
        assert_eq!(put.status, 403, "PUT {path}: {}", put.text());
    }
    let new = s.create(&format!("{FINDING}?path=.scratch/root/planted"), b"x");
    assert_eq!(new.status, 403, "{}", new.text());
    assert!(!s.t.root.join("planted").exists());
    assert!(!s.t.root.join("nowhere").exists());
    assert!(s.token_intact());
    let list = listed(&s.get(FINDING));
    assert!(
        !list
            .iter()
            .any(|p| p.contains("root") || p.contains("token") || p.ends_with(".md")),
        "{list:?}"
    );
}

#[test]
fn attachments_are_served_only_when_they_stay_in_the_finding() {
    let s = Files::start();
    let evidence = s.finding.join(".scratch/evidence/run.txt");
    fs::create_dir_all(evidence.parent().unwrap()).unwrap();
    fs::write(&evidence, "proof").unwrap();
    s.t.zb_ok(&["finding", "attach", "leak", evidence.to_str().unwrap()]);
    let attachments = s.finding.join("attachments");
    symlink("../../../../../server-token", attachments.join("token")).unwrap();
    symlink(s.t.root.join("store.db"), attachments.join("db")).unwrap();
    fs::create_dir_all(s.finding.join(".git")).unwrap();
    fs::write(s.finding.join(".git/config"), "secret").unwrap();
    symlink("../.git/config", attachments.join("config")).unwrap();
    fs::write(attachments.join("plain"), "not a link").unwrap();

    let got = s.get(&format!("{FINDING}?path=attachments/run.txt"));
    assert_eq!(
        (got.status, got.body.as_slice()),
        (200, b"proof".as_slice())
    );
    for name in ["token", "db", "config", "plain"] {
        let got = s.get(&format!("{FINDING}?path=attachments/{name}"));
        assert_eq!(got.status, 403, "{name}: {}", got.text());
    }
    let up = s.create(&format!("{FINDING}?path=attachments/new"), b"x");
    assert_eq!(up.status, 403);
    let list = listed(&s.get(FINDING));
    assert_eq!(list, [".scratch/evidence/run.txt", "attachments/run.txt"]);

    // A symlinked attachments folder is not walked into.
    fs::rename(&attachments, s.finding.join(".scratch/moved")).unwrap();
    symlink(&s.t.root, &attachments).unwrap();
    let got = s.get(&format!("{FINDING}?path=attachments/server-token"));
    assert_eq!(got.status, 403, "{}", got.text());
}

#[test]
fn each_record_kind_has_its_own_writable_files() {
    let s = Files::start();
    for (target, status) in [
        (format!("{FINDING}?path=FORM.md"), 201),
        (format!("{FINDING}?path=.scratch/handoff.md"), 201),
        (format!("{FINDING}?path=other.txt"), 403),
        (format!("{FINDING}?path=POC.mp4"), 403),
        (format!("{FINDING}?path=.scratch"), 403),
        (format!("{FINDING}?path=.scratch/stages/30_POC.md"), 403),
        (
            format!("{FINDING}?path=.scratch/video/video-commands.txt"),
            403,
        ),
        (format!("{HUNT}?path=notes/scan.md"), 201),
        (format!("{HUNT}?path=.hidden"), 403),
        (format!("{HUNT}?path=notes/.env"), 403),
        (format!("{PROGRAM}?path=notes.md"), 201),
        (format!("{PROGRAM}?path=policy.md"), 403),
        (format!("{PROGRAM}?path=program.json"), 403),
        (format!("{PROGRAM}?path=sub/notes.md"), 403),
        ("/files/finding/leak?path=NOTES.md".to_string(), 201),
        (
            "/files/finding/hackerone/acme/none?path=NOTES.md".to_string(),
            404,
        ),
        ("/files/hunt/none?path=a".to_string(), 404),
        (
            "/files/program/hackerone/none?path=notes.md".to_string(),
            404,
        ),
    ] {
        let put = s.create(&target, b"x");
        assert_eq!(put.status, status, "{target}: {}", put.text());
    }
    assert!(s.hunt.join("notes/scan.md").is_file());

    // Downloads add what zb writes itself.
    fs::create_dir_all(s.finding.join(".scratch/stages")).unwrap();
    fs::write(s.finding.join(".scratch/stages/30_POC.md"), "view").unwrap();
    fs::write(s.program.join("policy.md"), "policy").unwrap();
    assert_eq!(
        s.get(&format!("{FINDING}?path=.scratch/stages/30_POC.md"))
            .body,
        b"view"
    );
    assert_eq!(s.get(&format!("{PROGRAM}?path=policy.md")).body, b"policy");
    assert_eq!(listed(&s.get(PROGRAM)), ["notes.md", "policy.md"]);
    assert_eq!(listed(&s.get(HUNT)), ["notes/scan.md"]);
    assert_eq!(s.get(&format!("{PROGRAM}?path=absent.md")).status, 403);
    assert_eq!(s.get(&format!("{HUNT}?path=absent")).status, 404);
}

#[test]
fn only_get_and_put_are_served() {
    let s = Files::start();
    let target = format!("{FINDING}?path=NOTES.md");
    for method in ["POST", "DELETE", "HEAD"] {
        let got = http_request(s.serve.port, method, &target, &[auth()], None);
        assert_eq!(got.status, 405, "{method}");
    }
}

#[test]
fn uploading_the_final_video_links_poc_mp4() {
    let s = Files::start();
    let target = format!("{FINDING}?path=.scratch/video/final.mp4");
    assert_eq!(s.create(&target, b"video").status, 201);
    let link = s.finding.join("POC.mp4");
    assert_eq!(
        fs::read_link(&link).unwrap(),
        Path::new(".scratch/video/final.mp4")
    );
    let again = s.put(&target, b"take two", ("If-Match", &sha256_hex(b"video")));
    assert_eq!(again.status, 200);
    assert_eq!(fs::read(&link).unwrap(), b"take two");

    // Something else under that name is left alone.
    fs::remove_file(&link).unwrap();
    fs::write(&link, "a real file").unwrap();
    let third = s.put(&target, b"three", ("If-Match", &sha256_hex(b"take two")));
    assert_eq!(third.status, 200);
    assert_eq!(fs::read(&link).unwrap(), b"a real file");
}

fn etag(body: &[u8]) -> String {
    format!("\"{}\"", sha256_hex(body))
}

#[test]
fn a_file_answers_with_its_hash_as_etag() {
    let s = Files::start();
    let target = format!("{FINDING}?path=NOTES.md");
    let created = s.create(&target, b"one");
    assert_eq!(created.header("etag"), Some(etag(b"one").as_str()));
    let got = s.get(&target);
    assert_eq!(got.header("etag"), Some(etag(b"one").as_str()));
    let replaced = s.put(&target, b"two", ("If-Match", &etag(b"one")));
    assert_eq!(replaced.status, 200, "{}", replaced.text());
    assert_eq!(replaced.header("etag"), Some(etag(b"two").as_str()));
}

#[test]
fn a_failed_precondition_names_the_current_hash() {
    let s = Files::start();
    let target = format!("{FINDING}?path=NOTES.md");
    assert_eq!(s.create(&target, b"current").status, 201);
    for condition in [("If-Match", etag(b"stale")), ("If-None-Match", "*".into())] {
        let put = s.put(&target, b"new", (condition.0, &condition.1));
        assert_eq!(put.status, 412, "{}", put.text());
        assert_eq!(put.json()["sha256"], json!(sha256_hex(b"current")));
        assert_eq!(put.header("etag"), Some(etag(b"current").as_str()));
    }
    let gone = s.put(
        &format!("{FINDING}?path=FORM.md"),
        b"new",
        ("If-Match", &etag(b"stale")),
    );
    assert_eq!((gone.status, &gone.json()["sha256"]), (412, &Value::Null));
    assert_eq!(gone.header("etag"), None);
}

/// Open an upload and leave its body unsent, once the server wants it.
fn stalled_upload(s: &Files, number: usize) -> (TcpStream, u16) {
    let mut stream = connect(s.serve.port);
    write!(
        stream,
        "PUT {FINDING}?path=.scratch/stalled-{number} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {SERVE_TOKEN}\r\nIf-None-Match: *\r\nX-Content-SHA256: {}\r\nContent-Length: 1\r\nExpect: 100-continue\r\n\r\n",
        sha256_hex(b"x")
    )
    .unwrap();
    let status = read_status(&mut stream);
    (stream, status)
}

#[test]
fn open_transfers_do_not_take_request_slots() {
    let s = Files::start();
    // As many as there are request slots, so one held slot would show.
    let held: Vec<TcpStream> = (0..64)
        .map(|n| {
            let (stream, status) = stalled_upload(&s, n);
            assert_eq!(status, 100, "upload {n}");
            stream
        })
        .collect();
    let health = http_request(s.serve.port, "GET", "/api/health", &[], None);
    assert_eq!(health.status, 200);
    // The transfer budget is bounded too.
    assert_eq!(stalled_upload(&s, 64).1, 503);
    drop(held);
}

/// One MCP session over HTTP.
struct Mcp<'a> {
    files: &'a Files,
    session: String,
}

impl<'a> Mcp<'a> {
    fn start(files: &'a Files) -> Mcp<'a> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {"zb_api": {"protocol": 1}}}});
        let response = Self::post(files, None, &body);
        let session = response
            .header("mcp-session-id")
            .expect("a session")
            .to_string();
        Mcp { files, session }
    }

    fn post(files: &Files, session: Option<&str>, body: &Value) -> HttpResponse {
        let mut headers = vec![auth(), ("Content-Type", "application/json")];
        if let Some(session) = session {
            headers.push(("Mcp-Session-Id", session));
        }
        http_request(
            files.serve.port,
            "POST",
            "/mcp?toolsets=default,stages",
            &headers,
            Some(body.to_string().as_bytes()),
        )
    }

    /// The text of a tool call, and whether it failed.
    fn call(&self, name: &str, arguments: Value) -> (String, bool) {
        let body = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        let response = Self::post(self.files, Some(&self.session), &body).json();
        assert!(response["result"].is_object(), "{name}: {response}");
        (
            response["result"]["content"].to_string(),
            response["result"]["isError"].as_bool().unwrap(),
        )
    }

    fn ok(&self, name: &str, arguments: Value) -> String {
        let (text, failed) = self.call(name, arguments.clone());
        assert!(!failed, "{name} {arguments}: {text}");
        text
    }

    fn refused(&self, name: &str, arguments: Value, reason: &str) {
        let (text, failed) = self.call(name, arguments.clone());
        assert!(failed, "{name} {arguments} was accepted: {text}");
        assert!(text.contains(reason), "{name} {arguments}: {text}");
    }
}

fn sections() -> String {
    let names = [
        "scope",
        "rules_sources_hashes",
        "steps",
        "observed_output",
        "negative_control",
        "fresh_rerun",
        "hashes",
        "residual_risk",
        "compliance_statement",
    ];
    Value::Object(
        names
            .iter()
            .map(|n| (n.to_string(), json!("text")))
            .collect(),
    )
    .to_string()
}

fn checklist() -> String {
    Value::Array(
        (1..=7)
            .map(|n| json!({"n": n, "status": "pass", "evidence": "seen"}))
            .collect(),
    )
    .to_string()
}

#[test]
fn file_arguments_over_http_stay_in_the_finding_folder() {
    let s = Files::start();
    let mcp = Mcp::start(&s);
    let outside = s.t.tmp.join("outside.json");
    fs::write(&outside, sections()).unwrap();
    let scratch = s.finding.join(".scratch");
    fs::create_dir_all(scratch.join("evidence")).unwrap();
    fs::write(scratch.join("sections.json"), sections()).unwrap();
    fs::write(scratch.join("checklist.json"), checklist()).unwrap();
    fs::write(scratch.join("evidence/run.txt"), "proof").unwrap();
    symlink(&outside, scratch.join("link.json")).unwrap();
    let record = |sections: &str, checklist: &str| {
        json!({"ref": "leak", "part": "record", "tier": "A", "verdict": "PASS",
               "versionDigest": "acme 1.0", "sectionsFile": sections, "checklistFile": checklist})
    };
    let good = record(".scratch/sections.json", ".scratch/checklist.json");

    for bad in [
        outside.to_str().unwrap(),
        "../../../../server-token",
        ".scratch/link.json",
        "~/outside.json",
    ] {
        let reason = "not a file inside the finding folder";
        mcp.refused("set_poc", record(bad, ".scratch/checklist.json"), reason);
        mcp.refused("set_poc", record(".scratch/sections.json", bad), reason);
        let mut args = good.clone();
        args["evidence"] = json!([bad]);
        mcp.refused("set_poc", args, reason);
        mcp.refused(
            "set_poc",
            json!({"ref": "leak", "part": "section", "section": "steps", "file": bad}),
            reason,
        );
        mcp.refused("set_video", json!({"ref": "leak", "fromFile": bad}), reason);
        mcp.refused(
            "update_finding",
            json!({"ref": "leak", "attach": [bad]}),
            reason,
        );
        mcp.refused(
            "attach_file",
            json!({"ref": "leak", "files": [bad]}),
            reason,
        );
    }
    assert!(!s.finding.join("attachments").exists());

    mcp.ok("set_poc", good);
    mcp.ok(
        "set_poc",
        json!({"ref": "leak", "part": "section", "section": "steps", "file": ".scratch/evidence/run.txt"}),
    );
    mcp.ok(
        "update_finding",
        json!({"ref": "leak", "attach": [".scratch/evidence/run.txt"]}),
    );
    assert_eq!(
        fs::read(s.finding.join("attachments/run.txt")).unwrap(),
        b"proof"
    );
    mcp.ok(
        "attach_file",
        json!({"ref": "leak", "files": [scratch.join("sections.json").to_str().unwrap()]}),
    );
}

#[test]
fn inline_records_need_no_file_on_the_server() {
    let s = Files::start();
    let mcp = Mcp::start(&s);
    mcp.ok(
        "set_poc",
        json!({"ref": "leak", "part": "record", "tier": "A", "verdict": "PASS",
               "versionDigest": "acme 1.0", "sections": sections(), "checklist": checklist()}),
    );
    assert!(s.finding.join(".scratch/stages/30_POC.md").is_file());
}
