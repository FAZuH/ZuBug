//! `zb file` against a real `zb serve` on loopback: two hunting machines, each
//! with its own workspace and cache, sharing one server store.

mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const LEAK: [&str; 2] = ["--finding", "hackerone/acme/leak"];

struct Lab {
    serve: Serve,
    t: T,
    /// The finding folder on the server.
    finding: PathBuf,
}

/// A hunting machine: a workspace connected to a server, and its cache.
struct Machine {
    ws: PathBuf,
    cache: PathBuf,
    work: PathBuf,
}

fn server_entry(url: &str) -> Value {
    json!({"type": "local", "command": ["zb", "mcp", "proxy", "--url", format!("{url}/mcp?toolsets=default")]})
}

/// A workspace whose zb entry is `entry`, and whose own store is an empty one.
fn machine(t: &T, name: &str, entry: Option<Value>) -> Machine {
    let ws = t.tmp.join(name);
    fs::create_dir_all(ws.join(".opencode")).unwrap();
    let store = t.tmp.join(format!("{name}-store"));
    let marker = json!({"role": "workspace", "store": store.display().to_string()});
    fs::write(ws.join(".zubug"), marker.to_string()).unwrap();
    if let Some(entry) = entry {
        let config = json!({"mcp": {"servers": {"zb-0123abcd": entry}}});
        fs::write(ws.join(".opencode/opencode.json"), config.to_string()).unwrap();
    }
    let cache = t.tmp.join(format!("{name}-cache"));
    let work = cache.join("work");
    Machine { ws, cache, work }
}

impl Machine {
    fn run(&self, t: &T, args: &[&str]) -> (i32, String, String) {
        let cache = self.cache.display().to_string();
        t.run_opts(args, false, Some(&self.ws), &[("ZUBUG_CACHE", &cache)])
    }

    fn ok(&self, t: &T, args: &[&str]) -> String {
        let (code, out, err) = self.run(t, args);
        assert_eq!(code, 0, "zb {args:?}: {out}{err}");
        out
    }

    fn fails(&self, t: &T, args: &[&str]) -> String {
        let (code, out, err) = self.run(t, args);
        assert_eq!(code, 1, "zb {args:?}: {out}{err}");
        out + &err
    }

    fn pull(&self, t: &T) -> String {
        self.ok(t, &["file", "pull", LEAK[0], LEAK[1]])
    }

    fn push(&self, t: &T) -> String {
        self.ok(t, &["file", "push", LEAK[0], LEAK[1]])
    }

    fn leak(&self) -> PathBuf {
        self.work.join("findings/hackerone/acme/leak")
    }

    fn set_aside(&self, path: &str) -> PathBuf {
        self.work
            .join(".conflicts/findings/hackerone/acme/leak")
            .join(path)
    }
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn login(t: &T, url: &str, token: &Path) {
    let token = token.display().to_string();
    t.zb_ok(&["auth", "login", "--url", url, "--token-file", &token]);
}

impl Lab {
    fn start() -> Lab {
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
        let finding = t.root.join("findings/hackerone/acme/leak");
        write(&finding.join("NOTES.md"), "notes v1\n");
        let serve = Serve::start(&t);
        login(&t, &serve.url(), &t.tmp.join("server-token"));
        Lab { serve, t, finding }
    }

    fn machine(&self, name: &str) -> Machine {
        machine(&self.t, name, Some(server_entry(&self.serve.url())))
    }
}

#[test]
fn a_change_reaches_the_server_and_the_other_machine() {
    let lab = Lab::start();
    let (one, two) = (lab.machine("one"), lab.machine("two"));
    let out = one.pull(&lab.t);
    assert!(
        out.starts_with(&format!("working copy: {}\n", one.leak().display())),
        "{out}"
    );
    two.pull(&lab.t);
    assert_eq!(read(&one.leak().join("NOTES.md")), "notes v1\n");

    write(&one.leak().join("NOTES.md"), "notes v2\n");
    write(&one.leak().join(".scratch/evidence/run 1.txt"), "proof\n");
    let out = one.push(&lab.t);
    assert!(out.ends_with("2 sent, 0 not sent\n"), "{out}");
    assert_eq!(read(&lab.finding.join("NOTES.md")), "notes v2\n");
    assert_eq!(
        read(&lab.finding.join(".scratch/evidence/run 1.txt")),
        "proof\n"
    );
    // Only what changed goes up.
    assert_eq!(one.push(&lab.t), "0 sent, 0 not sent\n");

    two.pull(&lab.t);
    assert_eq!(read(&two.leak().join("NOTES.md")), "notes v2\n");
    assert_eq!(
        read(&two.leak().join(".scratch/evidence/run 1.txt")),
        "proof\n"
    );
}

/// A bare reference and the full one name the same working copy.
#[test]
fn a_working_copy_is_named_after_the_record_not_the_reference_typed() {
    let lab = Lab::start();
    let one = lab.machine("one");
    one.ok(&lab.t, &["file", "pull", "--finding", "leak"]);
    assert!(one.leak().join("NOTES.md").is_file());
    one.ok(&lab.t, &["file", "pull", "--hunt", "hunt1"]);
    one.ok(&lab.t, &["file", "pull", "--program", "acme"]);
    assert!(one.work.join("programs/hackerone/acme").is_dir());
    assert_eq!(fs::read_dir(one.work.join("hunts")).unwrap().count(), 1);
}

#[test]
fn a_push_never_overwrites_a_change_it_has_not_seen() {
    let lab = Lab::start();
    let (one, two) = (lab.machine("one"), lab.machine("two"));
    one.pull(&lab.t);
    two.pull(&lab.t);
    write(&one.leak().join("NOTES.md"), "from one\n");
    one.push(&lab.t);
    write(&two.leak().join("NOTES.md"), "from two\n");

    let out = two.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);

    assert!(out.contains("conflict: NOTES.md"), "{out}");
    assert_eq!(read(&lab.finding.join("NOTES.md")), "from one\n");
    assert_eq!(read(&two.leak().join("NOTES.md")), "from two\n");
    assert_eq!(read(&two.set_aside("NOTES.md")), "from one\n");
    let status = two.ok(&lab.t, &["file", "status"]);
    assert!(status.contains("  NOTES.md (conflict)\n"), "{status}");
    // Running it again changes nothing.
    two.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);
    assert_eq!(read(&lab.finding.join("NOTES.md")), "from one\n");
    // Nor does a pull.
    let out = two.fails(&lab.t, &["file", "pull", LEAK[0], LEAK[1]]);
    assert!(out.contains("conflict: NOTES.md"), "{out}");
    assert_eq!(read(&two.leak().join("NOTES.md")), "from two\n");

    write(&two.leak().join("NOTES.md"), "merged\n");
    two.ok(
        &lab.t,
        &["file", "push", LEAK[0], LEAK[1], "--overwrite", "NOTES.md"],
    );

    assert_eq!(read(&lab.finding.join("NOTES.md")), "merged\n");
    assert!(!two.set_aside("NOTES.md").exists());
    let status = two.ok(&lab.t, &["file", "status"]);
    assert!(!status.contains("unpushed"), "{status}");
}

#[test]
fn overwrite_replaces_only_the_server_copy_that_was_shown() {
    let lab = Lab::start();
    let one = lab.machine("one");
    one.pull(&lab.t);
    write(&lab.finding.join("NOTES.md"), "server v2\n");
    write(&one.leak().join("NOTES.md"), "mine\n");
    one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);
    write(&lab.finding.join("NOTES.md"), "server v3\n");
    let overwrite = ["file", "push", LEAK[0], LEAK[1], "--overwrite", "NOTES.md"];

    let out = one.fails(&lab.t, &overwrite);

    assert!(out.contains("conflict: NOTES.md"), "{out}");
    assert_eq!(read(&lab.finding.join("NOTES.md")), "server v3\n");
    assert_eq!(read(&one.set_aside("NOTES.md")), "server v3\n");
    one.ok(&lab.t, &overwrite);
    assert_eq!(read(&lab.finding.join("NOTES.md")), "mine\n");
}

#[test]
fn copying_the_server_file_over_yours_settles_a_conflict() {
    let lab = Lab::start();
    let one = lab.machine("one");
    one.pull(&lab.t);
    write(&lab.finding.join("NOTES.md"), "theirs\n");
    write(&one.leak().join("NOTES.md"), "mine\n");
    one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);

    fs::copy(one.set_aside("NOTES.md"), one.leak().join("NOTES.md")).unwrap();

    assert_eq!(one.push(&lab.t), "0 sent, 0 not sent\n");
    assert!(!one.set_aside("NOTES.md").exists());
}

#[test]
fn a_pull_keeps_a_change_that_is_not_pushed_and_takes_new_views() {
    let lab = Lab::start();
    let one = lab.machine("one");
    write(&lab.finding.join(".scratch/stages/10_HUNTER.md"), "v1\n");
    one.pull(&lab.t);
    write(&one.leak().join("NOTES.md"), "mine\n");
    write(&one.leak().join(".scratch/stages/10_HUNTER.md"), "edited\n");
    write(&lab.finding.join(".scratch/stages/10_HUNTER.md"), "v2\n");

    let out = one.pull(&lab.t);

    assert!(out.contains("kept: NOTES.md has changes to push"), "{out}");
    assert_eq!(read(&one.leak().join("NOTES.md")), "mine\n");
    assert_eq!(
        read(&one.leak().join(".scratch/stages/10_HUNTER.md")),
        "v2\n"
    );
}

#[test]
fn links_and_cache_stay_on_the_machine() {
    let lab = Lab::start();
    let one = lab.machine("one");
    one.pull(&lab.t);
    let leak = one.leak();
    for left in [
        ".scratch/video/raw.mp4",
        ".scratch/half.tmp",
        ".scratch/rig/node_modules/pkg/index.js",
        ".scratch/clone/.git/HEAD",
        ".scratch/clone/main.rs",
    ] {
        write(&leak.join(left), "cache");
    }
    symlink("/etc/hostname", leak.join(".scratch/link.txt")).unwrap();
    // Evidence is kept whatever its folders are called.
    write(&leak.join(".scratch/evidence/target/proof.txt"), "proof");

    let out = one.push(&lab.t);

    assert!(out.ends_with("1 sent, 0 not sent\n"), "{out}");
    for left in [
        ".scratch/clone",
        ".scratch/half.tmp",
        ".scratch/link.txt",
        ".scratch/rig/node_modules",
        ".scratch/video/raw.mp4",
    ] {
        assert!(
            out.contains(&format!("not sent (cache or link): {left}\n")),
            "{out}"
        );
        assert!(!lab.finding.join(left).exists(), "{left}");
    }
    assert!(lab
        .finding
        .join(".scratch/evidence/target/proof.txt")
        .is_file());
}

/// The listing hashes what it names, so a build tree is left out of it.
#[test]
fn a_pull_leaves_the_servers_cache_behind() {
    let lab = Lab::start();
    let one = lab.machine("one");
    write(&lab.finding.join(".scratch/rig/target/debug/bin"), "built");
    write(&lab.finding.join(".scratch/video/raw.mp4"), "raw");
    write(&lab.finding.join(".scratch/rig/run.sh"), "run");

    one.pull(&lab.t);

    assert!(one.leak().join(".scratch/rig/run.sh").is_file());
    assert!(!one.leak().join(".scratch/rig/target").exists());
    assert!(!one.leak().join(".scratch/video/raw.mp4").exists());
}

#[test]
fn a_pull_or_push_can_be_limited_to_paths() {
    let lab = Lab::start();
    let one = lab.machine("one");
    one.ok(&lab.t, &["file", "pull", LEAK[0], LEAK[1], "NOTES.md"]);
    assert!(!one.leak().join("FORM.md").exists());
    write(&one.leak().join("NOTES.md"), "mine\n");
    write(&one.leak().join(".scratch/a/one.txt"), "1");
    write(&one.leak().join(".scratch/ab.txt"), "2");

    let out = one.ok(&lab.t, &["file", "push", LEAK[0], LEAK[1], ".scratch/a/"]);

    assert_eq!(out, "sent: .scratch/a/one.txt\n1 sent, 0 not sent\n");
    assert_eq!(read(&lab.finding.join("NOTES.md")), "notes v1\n");
    let out = one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1], "nope.md"]);
    assert!(out.contains("nope.md: no such file"), "{out}");
}

#[test]
fn a_push_without_a_pull_is_refused() {
    let lab = Lab::start();
    let one = lab.machine("one");

    let out = one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);

    assert!(out.contains("run zb file pull --finding"), "{out}");
}

#[test]
fn status_names_the_mode_and_what_is_not_pushed() {
    let lab = Lab::start();
    let one = lab.machine("one");
    let server = format!("server: {}/mcp\n", lab.serve.url());
    assert_eq!(one.ok(&lab.t, &["file", "status"]), server);
    one.pull(&lab.t);
    one.ok(&lab.t, &["file", "pull", "--hunt", "hunt1"]);
    assert_eq!(one.ok(&lab.t, &["file", "status"]), server);

    write(&one.leak().join("NOTES.md"), "mine\n");
    write(&one.leak().join(".scratch/new.txt"), "new");

    let expected = format!(
        "{server}unpushed: {}\n  .scratch/new.txt\n  NOTES.md\n",
        one.leak().display()
    );
    assert_eq!(one.ok(&lab.t, &["file", "status"]), expected);
}

#[test]
fn status_lists_a_deleted_file_the_server_keeps() {
    let lab = Lab::start();
    let one = lab.machine("one");
    write(&lab.finding.join(".scratch/stages/10_HUNTER.md"), "view");
    one.pull(&lab.t);
    fs::remove_file(one.leak().join("NOTES.md")).unwrap();
    // A view is the server's: losing the local one is no change.
    fs::remove_file(one.leak().join(".scratch/stages/10_HUNTER.md")).unwrap();

    let out = one.ok(&lab.t, &["file", "status"]);

    let expected = format!(
        "unpushed: {}\n  NOTES.md (deleted here; the server keeps it)\n",
        one.leak().display()
    );
    assert!(out.ends_with(&expected), "{out}");
}

#[test]
fn the_overwrite_command_of_a_conflict_can_be_pasted() {
    let lab = Lab::start();
    let one = lab.machine("one");
    let name = ".scratch/my notes.txt";
    write(&lab.finding.join(name), "v1");
    one.pull(&lab.t);
    write(&lab.finding.join(name), "theirs");
    write(&one.leak().join(name), "mine");

    let out = one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);

    assert!(
        out.contains("--overwrite '.scratch/my notes.txt'\n"),
        "{out}"
    );
}

#[test]
fn a_hunt_file_is_pushed_and_pulled() {
    let lab = Lab::start();
    let (one, two) = (lab.machine("one"), lab.machine("two"));
    let pull = ["file", "pull", "--hunt", "hunt1"];
    let out = one.ok(&lab.t, &pull);
    let copy = PathBuf::from(out.lines().next().unwrap().split_once(": ").unwrap().1);
    write(&copy.join("approvals/01-account.md"), "approve\n");
    one.ok(&lab.t, &["file", "push", "--hunt", "hunt1"]);

    let out = two.ok(&lab.t, &pull);

    let copy = PathBuf::from(out.lines().next().unwrap().split_once(": ").unwrap().1);
    assert_eq!(read(&copy.join("approvals/01-account.md")), "approve\n");
}

#[test]
fn a_local_store_has_no_files_to_move() {
    let t = T::new();
    t.init();
    let local = machine(
        &t,
        "local",
        Some(json!({"type": "local", "command": ["zb", "mcp"]})),
    );

    for command in ["pull", "push"] {
        let out = local.fails(&t, &["file", command, LEAK[0], LEAK[1]]);
        assert!(out.contains("uses a local store"), "{out}");
    }
    assert_eq!(local.ok(&t, &["file", "status"]), "local store\n");
}

#[test]
fn an_ssh_workspace_is_told_to_connect_over_http() {
    let t = T::new();
    t.init();
    let entry = json!({"type": "local", "command": ["ssh", "hunter@example", "zb mcp"]});
    let ssh = machine(&t, "ssh", Some(entry));

    let out = ssh.fails(&t, &["file", "pull", LEAK[0], LEAK[1]]);

    assert!(out.contains("zb mcp connect --http"), "{out}");
}

/// A server that answers each request with what `respond` says for its first
/// line.
fn fake_server(respond: impl Fn(&str) -> String + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            stream.write_all(respond(&request).as_bytes()).unwrap();
        }
    });
    url
}

fn answer(headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A fake file server that answers the listing with an empty one and each PUT
/// with `interim` heads before reading the body and sending `final_response`.
fn fake_upload_server(interim: String, final_response: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut length = 0usize;
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() <= 2 {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            if request_line.starts_with("PUT ") {
                stream.write_all(interim.as_bytes()).unwrap();
                let mut body = vec![0u8; length];
                reader.read_exact(&mut body).unwrap();
                stream.write_all(final_response.as_bytes()).unwrap();
            } else {
                let listing = answer("X-Record-Dir: findings/hackerone/acme/leak\r\n", "[]");
                stream.write_all(listing.as_bytes()).unwrap();
            }
            stream.flush().unwrap();
        }
    });
    url
}

fn push_from_fake(interim: &str, final_response: &str) -> (T, Machine, String) {
    let t = T::new();
    t.init();
    let url = fake_upload_server(interim.to_string(), final_response.to_string());
    let token = write_token(&t.tmp, 0o600);
    login(&t, &url, &token);
    let client = machine(&t, "client", Some(server_entry(&url)));
    let old = t.tmp.join("old/findings/hackerone/acme/leak");
    write(&old.join("NOTES.md"), "old notes\n");
    (t, client, old.display().to_string())
}

#[test]
fn an_upload_after_two_continue_heads_is_stored() {
    let interim = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 100 Continue\r\n\r\n";
    let stored = "HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (t, client, from) = push_from_fake(interim, stored);

    let out = client.ok(&t, &["file", "push", LEAK[0], LEAK[1], "--from", &from]);

    assert!(out.contains("sent: NOTES.md\n"), "{out}");
    assert!(out.ends_with("1 sent, 0 not sent\n"), "{out}");
}

#[test]
fn a_refusal_after_two_continue_heads_is_shown() {
    let interim = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 100 Continue\r\n\r\n";
    let body = json!({"error": "file not found"}).to_string();
    let refusal = format!(
        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (t, client, from) = push_from_fake(interim, &refusal);

    let out = client.fails(&t, &["file", "push", LEAK[0], LEAK[1], "--from", &from]);

    assert!(
        out.contains("failed: NOTES.md: server: file not found (HTTP 404)\n"),
        "{out}"
    );
    assert!(out.ends_with("0 sent, 1 not sent\n"), "{out}");
}

/// A machine connected to a server that answers everything with `response`.
fn facing(t: &T, response: String) -> Machine {
    facing_by(t, move |_| response.clone())
}

fn facing_by(t: &T, respond: impl Fn(&str) -> String + Send + 'static) -> Machine {
    let url = fake_server(respond);
    let token = write_token(&t.tmp, 0o600);
    login(t, &url, &token);
    machine(t, "client", Some(server_entry(&url)))
}

#[test]
fn a_server_older_than_the_file_routes_is_named_as_such() {
    let t = T::new();
    t.init();
    let page = answer(
        "Content-Type: text/html\r\n",
        "<!doctype html><title>zb</title>",
    );
    let client = facing(&t, page);

    let out = client.fails(&t, &["file", "pull", LEAK[0], LEAK[1]]);

    assert!(out.contains("upgrade the server"), "{out}");
}

#[test]
fn a_server_cannot_make_a_pull_write_outside_the_working_copy() {
    let dir = "X-Record-Dir: findings/hackerone/acme/leak\r\n";
    let entry =
        |path: &str| json!([{"path": path, "size": 1, "sha256": sha256_hex(b"x")}]).to_string();
    for (headers, body, reason) in [
        (dir, entry("../../x"), "will not write"),
        (dir, entry(".git/hooks/x"), "will not write"),
        (dir, entry(".zb-manifest.json"), "will not write"),
        (
            "X-Record-Dir: findings/../../x\r\n",
            entry("NOTES.md"),
            "record folder zb will not use",
        ),
    ] {
        let t = T::new();
        t.init();
        let client = facing(&t, answer(headers, &body));

        let out = client.fails(&t, &["file", "pull", LEAK[0], LEAK[1]]);

        assert!(out.contains(reason), "{headers}{body}: {out}");
        assert!(!client.cache.exists(), "{headers}{body}");
    }
}

#[test]
fn a_refusal_shows_the_reason_the_server_gave() {
    let lab = Lab::start();
    let one = lab.machine("one");

    let out = one.fails(&lab.t, &["file", "pull", "--finding", "nope"]);

    assert_eq!(out, "zb: server: finding not found: nope (HTTP 404)\n");
}

/// The answer of a server that refuses with `reason`.
fn refusing(reason: &str) -> String {
    let body = json!({"error": reason}).to_string();
    answer("Content-Type: application/json\r\n", &body).replacen("200 OK", "404 Not Found", 1)
}

#[test]
fn a_reason_from_a_server_cannot_disguise_the_output() {
    // Controls (C0, DEL, C1), a new line, a text direction override, a line
    // separator, a zero-width space and an invisible tag character.
    let hostile = "a\u{1b}[2J b\r\nc\u{7f}d\u{9b}31m e\u{202e}f\u{2028}g\u{200b}h\u{e0041}i";
    for (reason, shown) in [
        (
            hostile.to_string(),
            "a?[2J b??c?d?31m e?f?g?h?i".to_string(),
        ),
        ("\u{9b}ab ".repeat(100), "?ab ... (400 chars)".to_string()),
    ] {
        let t = T::new();
        t.init();
        let client = facing(&t, refusing(&reason));

        let out = client.fails(&t, &["file", "pull", LEAK[0], LEAK[1]]);

        assert_eq!(out, format!("zb: server: {shown} (HTTP 404)\n"));
    }
}

#[test]
fn one_file_the_server_cannot_give_does_not_end_a_pull() {
    let t = T::new();
    t.init();
    let entry = |path: &str| json!({"path": path, "size": 4, "sha256": sha256_hex(b"good")});
    let listing = json!([
        entry(".scratch/big"),
        entry(".scratch/broken"),
        entry("NOTES.md")
    ]);
    let listing = answer(
        "X-Record-Dir: findings/hackerone/acme/leak\r\n",
        &listing.to_string(),
    );
    let etag = format!("ETag: \"{}\"\r\n", sha256_hex(b"good"));
    let client = facing_by(&t, move |request| {
        if request.contains("big") {
            format!("HTTP/1.1 200 OK\r\n{etag}Content-Length: 300000000\r\n\r\n")
        } else if request.contains("broken") {
            refusing("file not found")
        } else if request.contains("NOTES.md") {
            answer(&etag, "good")
        } else {
            listing.clone()
        }
    });

    let out = client.fails(&t, &["file", "pull", LEAK[0], LEAK[1]]);

    assert!(
        out.contains(
            "failed: .scratch/big: the server sent a file of unknown or too large a size\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("failed: .scratch/broken: server: file not found (HTTP 404)\n"),
        "{out}"
    );
    assert!(
        out.ends_with("1 pulled, 0 already current, 2 not pulled\n"),
        "{out}"
    );
    assert_eq!(read(&client.leak().join("NOTES.md")), "good");
    assert!(!client.leak().join(".scratch/big").exists());
}

#[test]
fn overwriting_a_folder_passes_over_the_files_with_nothing_to_send() {
    let lab = Lab::start();
    let one = lab.machine("one");
    write(&lab.finding.join(".scratch/d/changed"), "v1");
    write(&lab.finding.join(".scratch/d/same"), "v1");
    one.pull(&lab.t);
    write(&lab.finding.join(".scratch/d/changed"), "theirs");
    write(&one.leak().join(".scratch/d/changed"), "mine");
    one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);

    let out = one.ok(
        &lab.t,
        &["file", "push", LEAK[0], LEAK[1], "--overwrite", ".scratch"],
    );

    assert_eq!(out, "sent: .scratch/d/changed\n1 sent, 0 not sent\n");
}

#[test]
fn a_lock_left_by_a_killed_command_does_not_block_the_next() {
    let lab = Lab::start();
    let one = lab.machine("one");
    let name = sha256_hex(b"findings/hackerone/acme/leak");
    // Nobody holds it: the process that made it is gone.
    write(&one.work.join(format!(".locks/{name}.sync.lock")), "1\n");

    one.pull(&lab.t);
}

const OUTSIDE: &str = "outside the store's record folders";

#[test]
fn a_linked_record_folder_on_the_server_gives_and_takes_nothing() {
    let lab = Lab::start();
    let one = lab.machine("one");
    one.pull(&lab.t);
    write(&one.leak().join("NOTES.md"), "mine\n");
    let old = lab.t.tmp.join("old");
    write(&old.join(".scratch/new"), "new");
    let outside = lab.t.tmp.join("outside");
    fs::rename(&lab.finding, &outside).unwrap();
    symlink(&outside, &lab.finding).unwrap();

    let from = old.display().to_string();
    for args in [
        vec!["file", "pull", LEAK[0], LEAK[1]],
        vec!["file", "push", LEAK[0], LEAK[1]],
        vec!["file", "push", LEAK[0], LEAK[1], "--from", &from],
    ] {
        let out = one.fails(&lab.t, &args);
        assert!(out.contains(OUTSIDE), "{args:?}: {out}");
    }
    assert_eq!(read(&outside.join("NOTES.md")), "notes v1\n");
    assert!(!outside.join(".scratch/new").exists());
}

#[test]
fn a_record_tree_that_is_a_link_is_synced() {
    let lab = Lab::start();
    let one = lab.machine("one");
    let server_disk = lab.t.tmp.join("server-disk");
    fs::rename(lab.t.root.join("findings"), &server_disk).unwrap();
    symlink(&server_disk, lab.t.root.join("findings")).unwrap();
    let client_disk = lab.t.tmp.join("client-disk");
    fs::create_dir_all(&client_disk).unwrap();
    fs::create_dir_all(&one.work).unwrap();
    symlink(&client_disk, one.work.join("findings")).unwrap();

    one.pull(&lab.t);
    write(&one.leak().join("NOTES.md"), "mine\n");
    let out = one.ok(&lab.t, &["file", "status"]);
    assert!(out.contains("  NOTES.md\n"), "{out}");
    one.push(&lab.t);

    assert_eq!(read(&lab.finding.join("NOTES.md")), "mine\n");
}

#[test]
fn a_linked_working_copy_takes_nothing() {
    for linked in [
        "findings/hackerone/acme/leak",
        ".conflicts/findings/hackerone/acme/leak",
    ] {
        let lab = Lab::start();
        let one = lab.machine("one");
        let outside = lab.t.tmp.join("outside");
        fs::create_dir_all(&outside).unwrap();
        let link = one.work.join(linked);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&outside, &link).unwrap();

        let out = one.fails(&lab.t, &["file", "pull", LEAK[0], LEAK[1]]);

        assert!(out.contains(OUTSIDE), "{linked}: {out}");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "{linked}");
    }
}

#[test]
fn nothing_is_written_into_git_through_a_link_in_a_record() {
    let lab = Lab::start();
    let one = lab.machine("one");
    write(&lab.finding.join(".scratch/d/config"), "server");
    one.pull(&lab.t);
    // In the working copy the folder to pull into now leads to .git, and on
    // the server the folder to push into does.
    let leak = one.leak();
    write(&leak.join(".git/config"), "kept");
    fs::remove_dir_all(leak.join(".scratch/d")).unwrap();
    symlink("../.git", leak.join(".scratch/d")).unwrap();
    write(&lab.finding.join(".git/config"), "kept");
    symlink("../.git", lab.finding.join(".scratch/e")).unwrap();
    write(&leak.join(".scratch/e/config"), "mine");

    let pulled = one.fails(&lab.t, &["file", "pull", LEAK[0], LEAK[1]]);
    let pushed = one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);

    assert!(pulled.contains("failed: .scratch/d/config: "), "{pulled}");
    assert!(pushed.contains("failed: .scratch/e/config: "), "{pushed}");
    assert_eq!(read(&leak.join(".git/config")), "kept");
    assert_eq!(read(&lab.finding.join(".git/config")), "kept");
}

#[test]
fn no_video_link_is_made_to_a_video_outside_the_working_copy() {
    let lab = Lab::start();
    let one = lab.machine("one");
    let outside = lab.t.tmp.join("outside");
    write(&outside.join("video/final.mp4"), "other");
    fs::create_dir_all(one.leak()).unwrap();
    symlink(&outside, one.leak().join(".scratch")).unwrap();

    one.run(&lab.t, &["file", "pull", LEAK[0], LEAK[1]]);

    assert!(fs::symlink_metadata(one.leak().join("POC.mp4")).is_err());
}

#[test]
fn a_file_name_cannot_disguise_the_output() {
    let lab = Lab::start();
    let one = lab.machine("one");
    let name = ".scratch/a\u{202e}b";
    write(&lab.finding.join(name), "v1");

    let mut all = one.pull(&lab.t);
    assert!(all.contains("pulled: .scratch/a?b\n"), "{all}");
    write(&one.leak().join(name), "mine");
    let status = one.ok(&lab.t, &["file", "status"]);
    assert!(status.contains("  .scratch/a?b\n"), "{status}");
    write(&lab.finding.join(name), "theirs");
    let conflict = one.fails(&lab.t, &["file", "push", LEAK[0], LEAK[1]]);
    assert!(conflict.contains("conflict: .scratch/a?b:"), "{conflict}");
    let sent = one.ok(
        &lab.t,
        &["file", "push", LEAK[0], LEAK[1], "--overwrite", ".scratch"],
    );
    assert!(sent.contains("sent: .scratch/a?b\n"), "{sent}");

    all = all + &status + &conflict + &sent;
    assert!(!all.contains('\u{202e}'), "{all}");
}

#[test]
fn push_from_an_old_store_sends_only_what_the_server_lacks() {
    let lab = Lab::start();
    let one = lab.machine("one");
    let old = lab.t.tmp.join("old/findings/hackerone/acme/leak");
    write(&old.join("NOTES.md"), "old notes\n");
    write(&old.join(".scratch/evidence/run.txt"), "proof\n");
    let from = old.display().to_string();
    let push = ["file", "push", LEAK[0], LEAK[1], "--from", &from];

    let out = one.fails(&lab.t, &push);

    assert!(out.contains("sent: .scratch/evidence/run.txt\n"), "{out}");
    assert!(
        out.contains("differs on the server, not sent: NOTES.md\n"),
        "{out}"
    );
    assert_eq!(read(&lab.finding.join("NOTES.md")), "notes v1\n");
    assert_eq!(read(&old.join("NOTES.md")), "old notes\n");
    assert!(!one.leak().exists());
}

/// One tool call over MCP, from a machine that has only the server's URL.
fn call(lab: &Lab, session: &str, name: &str, arguments: Value) {
    let body = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
    let response = post(lab, Some(session), &body).json();
    assert_eq!(
        response["result"]["isError"],
        json!(false),
        "{name}: {response}"
    );
}

fn post(lab: &Lab, session: Option<&str>, body: &Value) -> HttpResponse {
    let bearer = format!("Bearer {SERVE_TOKEN}");
    let mut headers = vec![
        ("Authorization", bearer.as_str()),
        ("Content-Type", "application/json"),
    ];
    headers.extend(session.map(|session| ("Mcp-Session-Id", session)));
    http_request(
        lab.serve.port,
        "POST",
        "/mcp?toolsets=default,stages",
        &headers,
        Some(body.to_string().as_bytes()),
    )
}

fn session(lab: &Lab) -> String {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {"zb_api": {"protocol": 1}}}});
    post(lab, None, &body)
        .header("mcp-session-id")
        .expect("a session")
        .to_string()
}

#[test]
fn a_poc_video_script_and_attachment_are_recorded_from_the_client_alone() {
    let lab = Lab::start();
    let one = lab.machine("one");
    one.pull(&lab.t);
    let leak = one.leak();
    let sections: serde_json::Map<String, Value> = [
        "scope",
        "rules_sources_hashes",
        "steps",
        "observed_output",
        "negative_control",
        "fresh_rerun",
        "hashes",
        "residual_risk",
        "compliance_statement",
    ]
    .iter()
    .map(|name| (name.to_string(), json!("text")))
    .collect();
    let checklist: Vec<Value> = (1..=7)
        .map(|n| json!({"n": n, "status": "pass", "evidence": "seen"}))
        .collect();
    let event = "run attacker echo proof";
    let script = json!({
        "panes": [{"name": "attacker", "role": "attacker", "account": "attacker", "position": "full",
                   "shows": "a shell", "command": "bash --noprofile --rcfile {rc} -i"}],
        "cases": [{"name": "case 1", "capability": "read a token",
                   "on_camera_events": [event, "pause 3"], "readback": "token visible"}],
        "off_camera_setup": [],
        "boundary_step": event,
        "props": [],
        "scripted_exceptions": [{"command": "echo proof", "reason": "the demo"}],
        "disclosures": ["Scripted input (zb video record)."],
        "duration_s": null,
        "frame_count": null,
    });
    write(
        &leak.join(".scratch/sections.json"),
        &json!(sections).to_string(),
    );
    write(
        &leak.join(".scratch/checklist.json"),
        &json!(checklist).to_string(),
    );
    write(&leak.join(".scratch/video.json"), &script.to_string());
    write(&leak.join("FORM.md"), "# Token leak\n");
    write(&leak.join(".scratch/evidence/run.txt"), "proof\n");
    write(&leak.join(".scratch/video/final.mp4"), "not really a video");
    one.push(&lab.t);
    assert!(lab.finding.join("POC.mp4").is_symlink());

    let session = session(&lab);
    call(
        &lab,
        &session,
        "set_poc",
        json!({"ref": "leak", "part": "record", "tier": "A", "verdict": "PASS",
               "versionDigest": "acme 1.0", "sectionsFile": ".scratch/sections.json",
               "checklistFile": ".scratch/checklist.json"}),
    );
    call(
        &lab,
        &session,
        "set_video",
        json!({"ref": "leak", "fromFile": ".scratch/video.json"}),
    );
    call(
        &lab,
        &session,
        "attach_file",
        json!({"ref": "leak", "files": ["POC.mp4", ".scratch/evidence/run.txt"]}),
    );
    one.pull(&lab.t);

    assert!(leak.join(".scratch/stages/30_POC.md").is_file());
    assert_eq!(read(&leak.join("attachments/run.txt")), "proof\n");
    assert_eq!(
        read(&leak.join("attachments/POC.mp4")),
        "not really a video"
    );
    assert_eq!(
        fs::read_link(leak.join("POC.mp4")).unwrap(),
        Path::new(".scratch/video/final.mp4")
    );
    let plan = leak.join(".scratch/video/video-commands.txt");
    let out = one.ok(
        &lab.t,
        &["video", "record", "--check", &plan.display().to_string()],
    );
    assert!(out.ends_with("plan ok\n"), "{out}");
    // Nothing zb wrote is taken for a local change.
    let status = one.ok(&lab.t, &["file", "status"]);
    assert!(!status.contains("unpushed"), "{status}");
}
