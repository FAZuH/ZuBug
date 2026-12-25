//! zb runs git on a finding only when its `.git` is a directory of its own.

mod common;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use common::*;
use serde_json::json;
use serde_json::Value;

const FINDING: &str = "hackerone/acme/x";
const REFUSED: &str = ".git is a symlink or a file, not a directory";

#[derive(Clone, Copy)]
enum GitAt {
    /// `.git` is a symlink to the repository.
    Symlink,
    /// `.git` is a `gitdir:` file naming the repository.
    File,
}

struct Moved {
    t: T,
    finding: PathBuf,
    /// The finding's repository, now outside the store.
    elsewhere: PathBuf,
}

impl Moved {
    fn new(how: GitAt) -> Moved {
        let t = T::new();
        t.init();
        t.program("hackerone/acme", &[]);
        t.zb_ok(&["finding", "new", FINDING, "--title", "Token leak"]);
        let finding = t.root.join("findings/hackerone/acme/x");
        t.write_text(&finding.join("FORM.md"), "form v1\n");
        t.zb_ok(&["finding", "commit", FINDING, "--kind", "form"]);
        let elsewhere = t.tmp.join("elsewhere.git");
        fs::rename(finding.join(".git"), &elsewhere).unwrap();
        match how {
            GitAt::Symlink => symlink(&elsewhere, finding.join(".git")).unwrap(),
            GitAt::File => fs::write(
                finding.join(".git"),
                format!("gitdir: {}\n", elsewhere.display()),
            )
            .unwrap(),
        }
        t.write_text(&finding.join("FORM.md"), "form v2\n");
        Moved {
            t,
            finding,
            elsewhere,
        }
    }

    fn outside(&self) -> BTreeMap<String, (i64, String)> {
        tree_snapshot(&self.elsewhere)
    }
}

fn assert_refused(result: (i32, String, String)) {
    let (code, out, err) = result;
    assert_ne!(code, 0, "accepted: {out}{err}");
    assert!(format!("{out}{err}").contains(REFUSED), "{out}{err}");
}

#[test]
fn commit_leaves_a_symlinked_repository_alone() {
    let m = Moved::new(GitAt::Symlink);
    let before = m.outside();
    assert_refused(m.t.run(&["finding", "commit", FINDING, "--kind", "form"]));
    assert_eq!(m.outside(), before);
}

#[test]
fn commit_does_not_follow_a_gitdir_file() {
    let m = Moved::new(GitAt::File);
    let before = m.outside();
    assert_refused(m.t.run(&["finding", "commit", FINDING, "--kind", "form"]));
    assert_eq!(m.outside(), before);
}

#[test]
fn git_init_writes_nothing() {
    for how in [GitAt::Symlink, GitAt::File] {
        let m = Moved::new(how);
        fs::remove_file(m.finding.join(".gitignore")).unwrap();
        let before = m.outside();
        assert_refused(m.t.run(&["finding", "git-init", FINDING]));
        assert_eq!(m.outside(), before);
        assert!(!m.finding.join(".gitignore").exists());
    }
}

#[test]
fn git_init_does_not_make_a_repository_through_a_dangling_symlink() {
    let m = Moved::new(GitAt::Symlink);
    fs::remove_dir_all(&m.elsewhere).unwrap();
    assert_refused(m.t.run(&["finding", "git-init", FINDING]));
    assert!(!m.elsewhere.exists());
}

#[test]
fn sync_setup_changes_no_config() {
    let m = Moved::new(GitAt::Symlink);
    let before = m.outside();
    assert_refused(m.t.run(&[
        "finding",
        "sync-setup",
        FINDING,
        "--url",
        "http://127.0.0.1:9",
    ]));
    assert_eq!(m.outside(), before);
}

#[test]
fn check_reports_it_and_runs_no_git() {
    let m = Moved::new(GitAt::Symlink);
    let before = m.outside();
    let (_, out, err) = m.t.run(&["check", "finding", FINDING]);
    assert!(out.contains(REFUSED), "{out}{err}");
    assert_eq!(m.outside(), before);
}

#[test]
fn a_form_pin_is_not_taken_from_the_other_repository() {
    let m = Moved::new(GitAt::Symlink);
    // The committed text, so git would call this clean.
    m.t.write_text(&m.finding.join("FORM.md"), "form v1\n");
    let pin = zb_core::stages::form_pin(&m.finding).unwrap();
    assert_eq!(pin["kind"], "sha256", "{pin}");
}

#[test]
fn mcp_commit_leaves_the_repository_alone() {
    for how in [GitAt::Symlink, GitAt::File] {
        let m = Moved::new(how);
        let before = m.outside();
        let response = commit_over_mcp(&m.t);
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert!(response.to_string().contains(REFUSED), "{response}");
        assert_eq!(m.outside(), before);
    }
}

fn commit_over_mcp(t: &T) -> Value {
    let request = |id: i64, method: &str, params: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
    };
    let mut cmd = Command::new(zb_bin());
    cmd.args(["--root", &t.root.display().to_string(), "mcp"]);
    isolate_zb_env(&mut cmd, &t.home);
    let mut child = cmd
        .current_dir(&t.tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zb mcp");
    let hello = json!({"capabilities": {"zb_api":
        {"protocol": 1, "api": zb_core::API_VERSION, "min_protocol": 1, "max_protocol": 1}}});
    let call = json!({"name": "commit_finding", "arguments": {"ref": FINDING, "kind": "form"}});
    {
        let stdin = child.stdin.as_mut().expect("mcp stdin");
        writeln!(stdin, "{}", request(1, "initialize", hello)).unwrap();
        writeln!(stdin, "{}", request(2, "tools/call", call)).unwrap();
    }
    let output = child.wait_with_output().expect("zb mcp");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|response| response["id"] == 2)
        .expect("a response to the call")
}

#[test]
fn the_git_routes_refuse_the_finding() {
    for how in [GitAt::Symlink, GitAt::File] {
        let m = Moved::new(how);
        let server = Serve::start(&m.t);
        let before = m.outside();
        let auth = format!("Bearer {SERVE_TOKEN}");
        let base = "/git/hackerone/acme/x";
        for (method, path) in [
            ("GET", "info/refs?service=git-upload-pack"),
            ("GET", "info/refs?service=git-receive-pack"),
            ("POST", "git-upload-pack"),
            ("POST", "git-receive-pack"),
        ] {
            let kind = format!("application/x-{}-request", path.rsplit('=').next().unwrap());
            let response = http_request(
                server.port,
                method,
                &format!("{base}/{path}"),
                &[("Authorization", &auth), ("Content-Type", &kind)],
                (method == "POST").then_some(b"0000".as_slice()),
            );
            assert_eq!(response.status, 403, "{method} {path}: {}", response.text());
            assert!(response.text().contains(REFUSED), "{}", response.text());
            // No server paths in what a client reads.
            let root = m.t.root.display().to_string();
            assert!(!response.text().contains(&root), "{}", response.text());
        }
        // A git client shows the reason.
        let clone = Command::new("git")
            .arg("-c")
            .arg(format!("http.extraHeader=Authorization: {auth}"))
            .args(["clone", &format!("{}{base}", server.url())])
            .arg(m.t.tmp.join("clone"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("run git");
        let said = String::from_utf8_lossy(&clone.stderr);
        assert!(said.contains(REFUSED), "{said}");
        assert_eq!(m.outside(), before);
    }
}
