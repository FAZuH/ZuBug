//! Saving a finding's file from the web review page, and the "changed since"
//! warnings of its review, against the real binary on loopback.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use common::*;
use serde_json::json;
use serde_json::Value;

const FILES: &str = "/api/files/finding/hackerone/acme/leak";
const REVIEW: &str = "/api/findings/hackerone/acme/leak/review";
const BRIEF: &str = ".scratch/video/feedback/01.md";

struct Web {
    serve: Serve,
    cookie: String,
    origin: String,
    t: T,
    finding: PathBuf,
}

impl Web {
    fn start() -> Web {
        Web::start_with(|_| {})
    }

    /// `setup` changes the store, which holds the finding, before it is served.
    fn start_with(setup: impl FnOnce(&T)) -> Web {
        let t = T::new();
        t.init();
        t.program("hackerone/acme", &[]);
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
        setup(&t);
        let serve = Serve::start(&t);
        let body = json!({"password": "correct horse battery staple"}).to_string();
        let setup = http_request(
            serve.port,
            "POST",
            "/api/auth/setup",
            &[("Content-Type", "application/json")],
            Some(body.as_bytes()),
        );
        let cookie = setup.header("set-cookie").expect("set-cookie");
        let cookie = cookie.split(';').next().unwrap().to_string();
        let origin = format!("http://127.0.0.1:{}", serve.port);
        Web {
            serve,
            cookie,
            origin,
            t,
            finding,
        }
    }

    fn put_with(&self, path: &str, body: &[u8], headers: &[(&str, &str)]) -> HttpResponse {
        http_request(
            self.serve.port,
            "PUT",
            &format!("{FILES}?path={path}"),
            headers,
            Some(body),
        )
    }

    /// The request the page sends, naming the version it saw.
    fn put(&self, path: &str, body: &[u8], seen: &[u8]) -> HttpResponse {
        let tag = format!("\"{}\"", sha256_hex(seen));
        self.put_with(
            path,
            body,
            &[
                ("Cookie", &self.cookie),
                ("Origin", &self.origin),
                ("If-Match", &tag),
            ],
        )
    }

    /// The request the page sends for a file that is not there yet.
    fn create(&self, path: &str, body: &[u8]) -> HttpResponse {
        self.put_with(
            path,
            body,
            &[
                ("Cookie", &self.cookie),
                ("Origin", &self.origin),
                ("If-None-Match", "*"),
            ],
        )
    }

    fn review(&self) -> Value {
        let response = http_request(
            self.serve.port,
            "GET",
            REVIEW,
            &[("Cookie", &self.cookie)],
            None,
        );
        assert_eq!(response.status, 200, "{}", response.text());
        response.json()
    }

    /// The messages of the checks with this code.
    fn checks(&self, code: &str) -> Vec<String> {
        self.review()["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["code"] == code)
            .map(|c| c["message"].as_str().unwrap().to_string())
            .collect()
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let at = self.finding.join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, content).unwrap();
    }

    fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.finding.join(path)).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.finding, args)
    }

    fn commit_all(&self) {
        self.git(&["add", "-A"]);
        self.git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "before",
        ]);
    }

    fn commits(&self) -> usize {
        self.git(&["log", "--format=%h"]).lines().count()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    quiet_git(&mut cmd);
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

#[test]
fn a_save_writes_the_exact_bytes_and_commits_only_that_file() {
    let web = Web::start();
    web.write("FORM.md", "old\n");
    web.write("NOTES.md", "old\n");
    web.commit_all();
    web.write("NOTES.md", "half done\n");
    web.git(&["add", "NOTES.md"]);
    // A byte-order mark, CRLF line endings and no final newline.
    let new = "\u{feff}---\r\ntitle: caf\u{e9}\r\n---\r\nbody".as_bytes();

    let response = web.put("FORM.md", new, b"old\n");

    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({"sha256": sha256_hex(new), "committed": true})
    );
    assert_eq!(
        response.header("etag"),
        Some(format!("\"{}\"", sha256_hex(new)).as_str())
    );
    assert_eq!(web.read("FORM.md"), new);
    assert_eq!(web.git(&["show", "--name-only", "--format="]), "FORM.md");
    assert_eq!(web.git(&["status", "--porcelain"]), "M  NOTES.md");
    let message = web.git(&["log", "-1", "--format=%an%n%B"]);
    assert_eq!(
        message,
        format!(
            "zubug\nform: update FORM.md\n\nkind: form\nfinding: hackerone/acme/leak\n\
             by: admin\nform-pin: sha256:{}\nfiles: FORM.md\nvia: web\n",
            sha256_hex(new)
        )
        .trim_end()
    );
}

#[test]
fn saving_the_same_content_again_adds_no_commit() {
    let web = Web::start();
    web.write("NOTES.md", "same\n");
    web.commit_all();
    let before = web.commits();

    let response = web.put("NOTES.md", b"same\n", b"same\n");

    assert_eq!(response.json()["committed"], true, "{}", response.text());
    assert_eq!(web.commits(), before);
}

#[test]
fn a_finding_without_a_repository_gets_one_on_its_first_save() {
    let web = Web::start();
    fs::remove_dir_all(web.finding.join(".git")).unwrap();
    web.write("NOTES.md", "old\n");
    web.write("run.sh", "id\n");

    let response = web.put("NOTES.md", b"new\n", b"old\n");

    assert_eq!(response.json()["committed"], true, "{}", response.text());
    assert_eq!(web.git(&["show", "--name-only", "--format="]), "NOTES.md");
}

#[test]
fn a_file_the_history_leaves_out_is_saved_and_says_so() {
    let web = Web::start();
    web.write("NOTES.md", "n\n");
    web.commit_all();
    web.write("run.sh", "#!/bin/sh\nid\n");
    fs::set_permissions(
        web.finding.join("run.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let before = web.commits();

    let response = web.put("run.sh", b"#!/bin/sh\nwhoami\n", b"#!/bin/sh\nid\n");

    assert_eq!(
        response.json(),
        json!({
            "sha256": sha256_hex(b"#!/bin/sh\nwhoami\n"),
            "committed": false,
            "commit_error": "not in the finding's history: its .gitignore leaves this file out",
        })
    );
    assert_eq!(web.read("run.sh"), b"#!/bin/sh\nwhoami\n");
    let mode = fs::metadata(web.finding.join("run.sh"))
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o755);
    assert_eq!(web.commits(), before);
}

#[test]
fn a_failed_commit_keeps_the_file_and_reports_why_without_server_paths() {
    let web = Web::start();
    web.write("NOTES.md", "old\n");
    web.commit_all();
    web.write(".git/index.lock", "");

    let response = web.put("NOTES.md", b"new\n", b"old\n");

    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["committed"], false);
    let why = response.json()["commit_error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(why.contains("index.lock"), "{why}");
    assert!(!why.contains(web.t.root.to_str().unwrap()), "{why}");
    assert_eq!(web.read("NOTES.md"), b"new\n");
}

#[test]
fn a_file_that_changed_or_is_gone_answers_412_and_is_not_written() {
    let web = Web::start();
    web.write("NOTES.md", "theirs\n");
    web.commit_all();

    let changed = web.put("NOTES.md", b"mine\n", b"what I saw\n");
    let gone = web.put("new.md", b"mine\n", b"what I saw\n");

    let refused = "the server copy differs; nothing was written";
    assert_eq!(changed.status, 412);
    assert_eq!(
        changed.json(),
        json!({"error": refused, "sha256": sha256_hex(b"theirs\n")})
    );
    assert_eq!(
        changed.header("etag"),
        Some(format!("\"{}\"", sha256_hex(b"theirs\n")).as_str())
    );
    assert_eq!(gone.status, 412);
    assert_eq!(gone.json(), json!({"error": refused, "sha256": null}));
    assert_eq!(web.read("NOTES.md"), b"theirs\n");
    assert!(!web.finding.join("new.md").exists());
}

#[test]
fn a_save_needs_the_session_the_own_origin_and_the_seen_version() {
    let web = Web::start();
    web.write("NOTES.md", "old\n");
    let tag = format!("\"{}\"", sha256_hex(b"old\n"));
    let session = ("Cookie", web.cookie.as_str());
    let origin = ("Origin", web.origin.as_str());
    let seen = ("If-Match", tag.as_str());
    for (headers, status) in [
        (vec![origin, seen], 401),
        (vec![session, seen], 403),
        (vec![session, ("Origin", "https://evil.example"), seen], 403),
        (vec![session, ("Origin", "null"), seen], 403),
        (vec![session, origin], 428),
        (vec![session, origin, ("If-None-Match", "*")], 403),
        (vec![session, origin, ("If-Match", "abc")], 400),
    ] {
        let response = web.put_with("NOTES.md", b"new\n", &headers);
        assert_eq!(response.status, status, "{headers:?}: {}", response.text());
    }
    assert_eq!(web.read("NOTES.md"), b"old\n");
}

#[test]
fn only_top_level_text_files_can_be_saved() {
    let web = Web::start();
    write_token(&web.t.root, 0o600);
    let kept = [
        ".env",
        ".scratch/run.txt",
        ".scratch/video/review/01/REVIEW.md",
        ".scratch/critic/01/CRITIQUE.md",
        ".scratch/stages/30_POC.md",
        "repo/a.py",
        "out.log",
        "evidence.zip",
        "evidence.sha256",
        "shot.png",
        "30_POC.md",
    ];
    for path in kept {
        web.write(path, "old\n");
    }
    web.write("blob.bin", "old\0");
    web.write("big.txt", vec![b'a'; 1024 * 1024 + 1]);
    fs::create_dir_all(web.finding.join("attachments")).unwrap();
    symlink("../attached.py", web.finding.join("attachments/script")).unwrap();
    symlink(".scratch/run.txt", web.finding.join("link.txt")).unwrap();
    symlink("../../../../server-token", web.finding.join("token.txt")).unwrap();

    let old: &[u8] = b"old\n";
    let big = vec![b'a'; 1024 * 1024 + 1];
    let token = format!("{SERVE_TOKEN}\n");
    let others: [(&str, &[u8]); 6] = [
        ("blob.bin", b"old\0"),
        ("big.txt", &big),
        ("attachments/script", old),
        ("link.txt", old),
        ("token.txt", token.as_bytes()),
        ("..%2Fleak%2FNOTES.md", old),
    ];
    for (path, seen) in kept.iter().map(|path| (*path, old)).chain(others) {
        let response = web.put(path, b"new\n", seen);
        assert!(
            matches!(response.status, 400 | 403),
            "{path}: {} {}",
            response.status,
            response.text()
        );
    }
    for path in kept {
        assert_eq!(web.read(path), old, "{path}");
    }
    assert_eq!(web.read("blob.bin"), b"old\0");
    assert_eq!(web.read("big.txt"), big);
    assert!(web.finding.join("link.txt").is_symlink());
    assert_eq!(
        fs::read(web.t.root.join("server-token")).unwrap(),
        token.as_bytes()
    );
}

#[test]
fn only_text_of_at_most_one_mebibyte_is_taken() {
    let web = Web::start();
    web.write("NOTES.md", "old\n");
    let limit = vec![b'a'; 1024 * 1024];
    let over = vec![b'a'; 1024 * 1024 + 1];
    for (body, status) in [
        (&b"a\0b"[..], 422),
        (&b"\xff\xfe"[..], 422),
        (&over[..], 413),
    ] {
        let response = web.put("NOTES.md", body, b"old\n");
        assert_eq!(response.status, status, "{}", response.text());
    }
    assert_eq!(web.read("NOTES.md"), b"old\n");
    let response = web.put("NOTES.md", &limit, b"old\n");
    assert_eq!(response.status, 200, "{}", response.text());
}

#[test]
fn a_saved_form_warns_that_the_draft_receipt_is_older() {
    let web = Web::start();
    web.write("FORM.md", "old\n");
    web.commit_all();
    web.t
        .zb_ok(&["receipt", "set", "leak", "--guideline-score", "18/18"]);
    let stale = |web: &Web| {
        web.checks("B18")
            .iter()
            .filter(|m| m.starts_with("stale draft receipt pin"))
            .count()
    };
    assert_eq!(stale(&web), 0);

    web.put("FORM.md", b"new\n", b"old\n");

    assert_eq!(stale(&web), 1, "{}", web.review());
}

#[test]
fn a_file_changed_after_the_critic_read_it_is_a_warning() {
    let web = Web::start();
    web.write("FORM.md", "form\n");
    web.write("NOTES.md", "notes\n");
    let critique = format!(
        "VERDICT: READY\n\nReviewed: FORM.md sha256:{}\nReviewed: NOTES.md sha256:{}\n\n\
         Reviewed: FORM.md missing\n",
        sha256_hex(b"form\n"),
        sha256_hex(b"notes\n"),
    );
    web.write(".scratch/critic/01/CRITIQUE.md", critique);
    assert_eq!(web.checks("CRITIC"), Vec::<String>::new());

    web.put("FORM.md", b"changed\n", b"form\n");

    assert_eq!(
        web.review()["checks"].as_array().unwrap().last().unwrap(),
        &json!({
            "code": "CRITIC",
            "level": "warning",
            "message": "FORM.md changed after the critic read it (round 01)",
        })
    );
    assert_eq!(web.checks("CRITIC").len(), 1);
}

#[test]
fn the_critic_warning_names_what_the_round_did_not_record() {
    let web = Web::start();
    web.write("NOTES.md", "notes\n");
    web.write(
        ".scratch/critic/01/CRITIQUE.md",
        "VERDICT: REWORK drafter\n\nFingerprint: x\nReviewed: FORM.md missing\n",
    );
    assert_eq!(
        web.checks("CRITIC"),
        ["critic did not record what it read (round 01)"]
    );

    web.write(
        ".scratch/critic/02/CRITIQUE.md",
        "VERDICT: READY\nReviewed: NOTES.md missing\n",
    );
    web.write("FORM.md", "form\n");
    assert_eq!(
        web.checks("CRITIC"),
        [
            "critic did not record reading FORM.md (round 02)",
            "NOTES.md changed after the critic read it (round 02)",
        ]
    );
}

#[test]
fn a_finding_folder_linked_out_of_the_store_takes_no_save() {
    let web = Web::start();
    let elsewhere = web.t.tmp.join("outside-finding");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("FORM.md"), "old\n").unwrap();
    fs::rename(&web.finding, web.t.tmp.join("moved-finding")).unwrap();
    symlink(&elsewhere, &web.finding).unwrap();

    let response = web.put("FORM.md", b"new\n", b"old\n");

    assert_eq!(response.status, 500, "{}", response.text());
    assert_eq!(fs::read(elsewhere.join("FORM.md")).unwrap(), b"old\n");
    assert!(!elsewhere.join(".git").exists());
    assert!(!elsewhere.join(".gitignore").exists());
}

#[test]
fn a_finding_whose_git_is_not_its_own_directory_takes_no_save() {
    for symlinked in [true, false] {
        let web = Web::start();
        web.write("FORM.md", "old\n");
        web.commit_all();
        let elsewhere = web.t.tmp.join("elsewhere.git");
        fs::rename(web.finding.join(".git"), &elsewhere).unwrap();
        if symlinked {
            symlink(&elsewhere, web.finding.join(".git")).unwrap();
        } else {
            let pointer = format!("gitdir: {}\n", elsewhere.display());
            fs::write(web.finding.join(".git"), pointer).unwrap();
        }
        let before = tree_snapshot(&elsewhere);

        let response = web.put("FORM.md", b"new\n", b"old\n");

        assert_eq!(response.status, 409, "{}", response.text());
        assert!(response.text().contains(".git is a symlink or a file"));
        let brief = web.create(BRIEF, b"zoom in\n");
        assert_eq!(brief.status, 409, "{}", brief.text());
        assert!(!web.finding.join(BRIEF).exists());
        assert_eq!(web.read("FORM.md"), b"old\n");
        assert_eq!(tree_snapshot(&elsewhere), before);
    }
}

#[test]
fn the_page_does_not_quote_an_attachment_outside_the_finding() {
    let web = Web::start();
    web.write("FORM.md", "form\n");
    let outside = web.t.tmp.join("mail.txt");
    fs::write(&outside, "jane@example.com\n").unwrap();
    fs::create_dir_all(web.finding.join("attachments")).unwrap();
    symlink(&outside, web.finding.join("attachments/mail.txt")).unwrap();

    let warnings = web.checks("B8").join("\n");

    assert!(
        warnings.contains("attachments/mail.txt was not scanned"),
        "{warnings}"
    );
    assert!(!warnings.contains("jane@example.com"), "{warnings}");
}

#[test]
fn a_video_comment_is_saved_as_a_new_brief_and_touches_nothing_of_the_video() {
    let web = Web::start();
    web.write(".scratch/video/final.mp4", "take one");
    web.write(".scratch/video/takes.log", "1\n");
    let commits = web.commits();
    let brief = b"- 0:12 the token is off screen\n";

    let response = web.create(BRIEF, brief);

    assert_eq!(response.status, 201, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({
            "sha256": sha256_hex(brief),
            "committed": false,
            "commit_error": "not in the finding's history: its .gitignore leaves this file out",
        })
    );
    assert_eq!(
        response.header("etag"),
        Some(format!("\"{}\"", sha256_hex(brief)).as_str())
    );
    assert_eq!(web.read(BRIEF), brief);
    assert_eq!(web.read(".scratch/video/final.mp4"), b"take one");
    assert_eq!(web.read(".scratch/video/takes.log"), b"1\n");
    assert!(!web.finding.join("POC.mp4").exists());
    assert_eq!(web.commits(), commits);
}

#[test]
fn a_new_brief_is_committed_alone_when_the_history_keeps_documents() {
    let web = Web::start_with(|t| {
        t.zb_ok(&["config", "set", "history.track=documents"]);
        t.init();
    });

    let response = web.create(BRIEF, b"zoom in\n");

    assert_eq!(
        response.json(),
        json!({"sha256": sha256_hex(b"zoom in\n"), "committed": true}),
        "{}",
        response.text()
    );
    assert_eq!(web.git(&["show", "--name-only", "--format="]), BRIEF);
    assert_eq!(
        web.git(&["log", "-1", "--format=%s%n%b"]),
        format!(
            "notes: update {BRIEF}\nkind: notes\nfinding: hackerone/acme/leak\n\
             by: admin\nfiles: {BRIEF}\nvia: web"
        )
    );
}

#[test]
fn a_taken_round_answers_412_and_the_next_number_is_a_new_brief() {
    let web = Web::start();
    assert_eq!(web.create(BRIEF, b"first\n").status, 201);

    let taken = web.create(BRIEF, b"second\n");
    let next = web.create(".scratch/video/feedback/02.md", b"second\n");

    assert_eq!(taken.status, 412, "{}", taken.text());
    assert_eq!(taken.json()["sha256"], sha256_hex(b"first\n"));
    assert_eq!(next.status, 201, "{}", next.text());
    assert_eq!(web.read(BRIEF), b"first\n");
    assert_eq!(web.read(".scratch/video/feedback/02.md"), b"second\n");
}

#[test]
fn a_brief_that_is_there_is_read_only() {
    let web = Web::start();
    web.write(BRIEF, "old\n");

    let response = web.put(BRIEF, b"new\n", b"old\n");
    let listing = http_request(
        web.serve.port,
        "GET",
        FILES,
        &[("Cookie", &web.cookie)],
        None,
    );

    assert_eq!(response.status, 403, "{}", response.text());
    assert_eq!(web.read(BRIEF), b"old\n");
    let listing = listing.json();
    let entry = listing["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == BRIEF)
        .expect("the brief is listed");
    assert_eq!(entry["write"], false);
}

#[test]
fn nothing_but_a_numbered_brief_can_be_created() {
    let web = Web::start();
    let before = tree_snapshot(&web.finding);
    for path in [
        "new.md",
        "NOTES.md",
        "attachments/01.md",
        ".scratch/01.md",
        ".scratch/feedback/01.md",
        ".scratch/video/01.md",
        ".scratch/video/review/01/REVIEW.md",
        ".scratch/video/feedback/00.md",
        ".scratch/video/feedback/1.md",
        ".scratch/video/feedback/001.md",
        ".scratch/video/feedback/100.md",
        ".scratch/video/feedback/1a.md",
        // Full-width digits.
        ".scratch/video/feedback/%EF%BC%90%EF%BC%91.md",
        ".scratch/video/feedback/01",
        ".scratch/video/feedback/01.txt",
        ".scratch/video/feedback/01.MD",
        ".scratch/video/feedback/01.md.sh",
        ".scratch/video/feedback/01/01.md",
        ".SCRATCH/video/feedback/01.md",
        "x/.scratch/video/feedback/01.md",
        ".scratch/video/feedback/../01.md",
        ".scratch%2Fvideo%2Ffeedback%2F%2E%2E%2F01.md",
        "/.scratch/video/feedback/01.md",
        ".scratch//video/feedback/01.md",
    ] {
        let response = web.create(path, b"new\n");
        assert!(
            matches!(response.status, 400 | 403),
            "{path}: {} {}",
            response.status,
            response.text()
        );
    }
    assert_eq!(tree_snapshot(&web.finding), before);
}

#[test]
fn a_brief_is_not_created_through_a_link() {
    for (link, to) in [
        (".scratch", "outside"),
        (".scratch/video", "outside"),
        (".scratch/video/feedback", "outside"),
        (".scratch/video/feedback", "../.."),
        (BRIEF, "outside/01.md"),
        (BRIEF, "../../../FORM.md"),
    ] {
        let web = Web::start();
        let outside = web.t.tmp.join("outside");
        fs::create_dir_all(&outside).unwrap();
        let at = web.finding.join(link);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        // A new finding already has `.scratch`.
        let _ = fs::remove_dir_all(&at);
        symlink(to.replace("outside", outside.to_str().unwrap()), &at).unwrap();
        let before = tree_snapshot(&web.finding);

        let response = web.create(BRIEF, b"new\n");

        assert_eq!(response.status, 403, "{link} -> {to}: {}", response.text());
        assert_eq!(tree_snapshot(&web.finding), before, "{link} -> {to}");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "{link} -> {to}");
    }
}

#[test]
fn a_new_brief_needs_the_session_the_own_origin_and_one_precondition() {
    let web = Web::start();
    let tag = format!("\"{}\"", sha256_hex(b""));
    let session = ("Cookie", web.cookie.as_str());
    let origin = ("Origin", web.origin.as_str());
    let absent = ("If-None-Match", "*");
    for (headers, status) in [
        (vec![origin, absent], 401),
        (vec![session, absent], 403),
        (
            vec![session, ("Origin", "https://evil.example"), absent],
            403,
        ),
        (vec![session, origin], 428),
        (vec![session, origin, ("If-None-Match", tag.as_str())], 400),
        (
            vec![session, origin, absent, ("If-Match", tag.as_str())],
            400,
        ),
    ] {
        let response = web.put_with(BRIEF, b"new\n", &headers);
        assert_eq!(response.status, status, "{headers:?}: {}", response.text());
    }
    assert!(!web.finding.join(BRIEF).exists());
}

#[test]
fn a_new_brief_is_text_of_at_most_one_mebibyte() {
    let web = Web::start();
    let over = vec![b'a'; 1024 * 1024 + 1];
    for (body, status) in [
        (&b"a\0b"[..], 422),
        (&b"\xff\xfe"[..], 422),
        (&over[..], 413),
    ] {
        let response = web.create(BRIEF, body);
        assert_eq!(response.status, status, "{}", response.text());
    }
    let left = web.finding.join(".scratch/video/feedback");
    assert!(fs::read_dir(left).map_or(true, |mut names| names.next().is_none()));
}

/// A finding served with `history.track=documents`, once the server's first
/// commit is made, so that what a test writes afterwards stays uncommitted.
fn documents() -> Web {
    let web = Web::start_with(|t| {
        t.zb_ok(&["config", "set", "history.track=documents"]);
        t.init();
        let finding = t.root.join("findings/hackerone/acme/leak");
        fs::write(finding.join(".scratch/before-serve"), "").unwrap();
    });
    let waited = std::time::Instant::now();
    while !web
        .git(&["status", "--porcelain", "--untracked-files=all"])
        .is_empty()
        || !web
            .git(&["log", "--all", "--name-only"])
            .contains("before-serve")
    {
        assert!(waited.elapsed().as_secs() < 30, "no first commit");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    web
}

impl Web {
    /// What `finding attach` leaves: a relative link in `attachments/`.
    fn attach(&self, name: &str, target: &str) {
        let attachments = self.finding.join("attachments");
        fs::create_dir_all(&attachments).unwrap();
        symlink(format!("../{target}"), attachments.join(name)).unwrap();
    }

    fn listing(&self) -> Value {
        let response = http_request(
            self.serve.port,
            "GET",
            FILES,
            &[("Cookie", &self.cookie)],
            None,
        );
        assert_eq!(response.status, 200, "{}", response.text());
        response.json()
    }

    /// Whether the listing marks this entry as one a save takes.
    fn writable(&self, path: &str) -> bool {
        let listing = self.listing();
        let entries = listing["files"].as_array().unwrap();
        entries
            .iter()
            .any(|entry| entry["path"] == path && entry["write"] == true)
    }

    fn rebuild(&self, headers: &[(&str, &str)]) -> HttpResponse {
        http_request(self.serve.port, "POST", ZIP, headers, Some(b""))
    }

    /// The request of the page's button.
    fn rebuild_zip(&self) -> HttpResponse {
        self.rebuild(&[("Cookie", &self.cookie), ("Origin", &self.origin)])
    }
}

const ZIP: &str = "/api/findings/hackerone/acme/leak/evidence-zip";
const SCRIPT: &str = ".scratch/evidence/run.sh";

#[test]
fn an_attached_file_is_saved_after_its_original_is_committed() {
    let web = documents();
    web.write(SCRIPT, "#!/bin/sh\nid\n");
    fs::set_permissions(web.finding.join(SCRIPT), fs::Permissions::from_mode(0o755)).unwrap();
    web.attach("run.sh", SCRIPT);
    assert!(web.writable(SCRIPT));
    assert!(!web.writable("attachments/run.sh"));
    let commits = web.commits();

    let response = web.put(SCRIPT, b"#!/bin/sh\nwhoami\n", b"#!/bin/sh\nid\n");

    assert_eq!(
        response.json(),
        json!({"sha256": sha256_hex(b"#!/bin/sh\nwhoami\n"), "committed": true}),
        "{}",
        response.text()
    );
    assert_eq!(web.read(SCRIPT), b"#!/bin/sh\nwhoami\n");
    let mode = fs::metadata(web.finding.join(SCRIPT))
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o755);
    assert_eq!(web.commits(), commits + 2);
    assert_eq!(
        web.git(&["show", &format!("HEAD~1:{SCRIPT}")]),
        "#!/bin/sh\nid"
    );
    assert_eq!(
        web.git(&["log", "-1", "--skip=1", "--format=%s%n%b"]),
        format!(
            "history: keep {SCRIPT} before a web save\nkind: history\n\
             finding: hackerone/acme/leak\nby: admin\nfiles: {SCRIPT}\nvia: web"
        )
    );
    assert_eq!(web.git(&["show", "--name-only", "--format="]), SCRIPT);
    assert_eq!(
        web.git(&["log", "-1", "--format=%s%n%b"]),
        format!(
            "notes: update {SCRIPT}\nkind: notes\nfinding: hackerone/acme/leak\n\
             by: admin\nfiles: {SCRIPT}\nvia: web"
        )
    );
}

#[test]
fn an_original_that_is_already_committed_adds_only_the_save() {
    let web = documents();
    web.write(SCRIPT, "id\n");
    web.attach("run.sh", SCRIPT);
    web.commit_all();
    let commits = web.commits();

    let response = web.put(SCRIPT, b"whoami\n", b"id\n");

    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(web.commits(), commits + 1);
}

#[test]
fn an_attached_file_takes_no_save_unless_the_history_keeps_documents() {
    let web = Web::start();
    web.write(SCRIPT, "id\n");
    web.attach("run.sh", SCRIPT);
    let commits = web.commits();

    for path in [SCRIPT] {
        assert!(!web.writable(path), "{path}");
        let response = web.put(path, b"whoami\n", b"id\n");
        assert_eq!(response.status, 403, "{path}: {}", response.text());
        assert_eq!(web.read(path), b"id\n", "{path}");
    }
    assert_eq!(web.commits(), commits);
}

#[test]
fn an_attachment_link_does_not_open_more_than_text_of_the_finding() {
    let web = documents();
    let big = vec![b'a'; 1024 * 1024 + 1];
    let outside = web.t.tmp.join("mail.txt");
    fs::write(&outside, "old\n").unwrap();
    let targets = [
        ".scratch/evidence/run.log",
        ".scratch/evidence/run.LOG",
        ".scratch/evidence/all.zip",
        ".scratch/evidence/all.sha256",
        ".scratch/evidence/run.tmp",
        ".scratch/evidence/shot.png",
        ".scratch/evidence/build/out.txt",
        ".scratch/stages/30_POC.md",
        ".scratch/video/video-commands.txt",
        ".scratch/video/feedback/01.md",
        ".scratch/video/review/01/REVIEW.md",
        ".scratch/critic/01/CRITIQUE.md",
        ".scratch/POC.md",
        ".scratch/POC-RECEIPT.md",
        ".scratch/DRAFT-RECEIPT.md",
        "30_POC.md",
        "repo/a.py",
        ".env",
        "attachments/plain.txt",
    ];
    for (number, target) in targets.iter().enumerate() {
        web.write(target, "old\n");
        web.attach(&format!("a{number}"), target);
    }
    fs::create_dir_all(web.finding.join("repo/.git")).unwrap();
    web.write(".scratch/evidence/blob.bin", "old\0");
    web.attach("blob", ".scratch/evidence/blob.bin");
    web.write(".scratch/evidence/big.txt", &big);
    web.attach("big", ".scratch/evidence/big.txt");
    symlink(&outside, web.finding.join("attachments/mail")).unwrap();
    web.write(".scratch/evidence/loose.txt", "old\n");
    // A link through `.git` itself, and one through a link that leaves the finding.
    web.attach("config", ".git/config");
    web.attach("stages", ".scratch/stages/30_POC.md");
    web.attach("review", ".scratch/video/review/01/REVIEW.md");
    web.attach("critic", ".scratch/critic/01/CRITIQUE.md");
    web.attach("brief", ".scratch/video/feedback/01.md");
    web.attach("legacy", ".scratch/POC.md");
    web.attach("nested", "repo/a.py");
    web.attach("ignored", ".scratch/evidence/run.tmp");
    web.attach("out", ".scratch/evidence/escape");
    symlink(&outside, web.finding.join(".scratch/evidence/escape")).unwrap();
    // Symlinked targets and folders are not written through.
    web.write(".scratch/evidence/real.md", "old\n");
    symlink("real.md", web.finding.join(".scratch/evidence/alias.md")).unwrap();
    web.attach("alias", ".scratch/evidence/alias.md");
    fs::create_dir_all(web.finding.join(".scratch/keeper")).unwrap();
    symlink("../evidence", web.finding.join(".scratch/keeper/evidence")).unwrap();
    let gitignore = web.read(".gitignore");
    let git_config = web.read(".git/config");

    let old: &[u8] = b"old\n";
    let others = [
        (".scratch/evidence/blob.bin", b"old\0".as_slice()),
        (".scratch/evidence/big.txt", big.as_slice()),
        (".scratch/evidence/loose.txt", old),
        (".scratch/evidence/alias.md", old),
        (".scratch/evidence/escape", old),
        (".scratch/keeper/evidence/real.md", old),
        (".git/config", git_config.as_slice()),
        (".gitignore", gitignore.as_slice()),
        ("attachments/a0", old),
        ("attachments/out", old),
        ("attachments/mail", old),
        ("..%2F..%2F..%2F..%2Fmail.txt", old),
    ];
    for (path, seen) in targets.iter().map(|path| (*path, old)).chain(others) {
        assert!(!web.writable(path), "{path}");
        let response = web.put(path, b"new\n", seen);
        assert!(
            matches!(response.status, 400 | 403),
            "{path}: {} {}",
            response.status,
            response.text()
        );
    }
    for target in targets {
        assert_eq!(web.read(target), old, "{target}");
    }
    for (path, seen) in others[..others.len() - 1].iter() {
        assert_eq!(web.read(path), *seen, "{path}");
    }
    assert_eq!(web.read(".gitignore"), gitignore);
    assert_eq!(fs::read(&outside).unwrap(), old);
    let over = vec![b'a'; 1024 * 1024 + 1];
    assert_eq!(
        web.put(".scratch/evidence/real.md", &over, b"old\n").status,
        413
    );
}

#[test]
fn a_verdict_stays_view_only_when_its_folder_is_a_link() {
    for folder in [
        ".scratch/critic",
        ".scratch/video/review",
        ".scratch/video/feedback",
        ".scratch/stages",
    ] {
        let web = documents();
        web.write("kept/01.md", "old\n");
        let at = web.finding.join(folder);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let _ = fs::remove_dir_all(&at);
        symlink(web.finding.join("kept"), &at).unwrap();
        web.attach("verdict", &format!("{folder}/01.md"));
        // Also reach the same file directly, with no link on the way.
        web.attach("direct", "kept/01.md");

        assert!(!web.writable("kept/01.md"), "{folder}");
        let response = web.put("kept/01.md", b"new\n", b"old\n");

        assert_eq!(response.status, 403, "{folder}: {}", response.text());
        assert_eq!(web.read("kept/01.md"), b"old\n", "{folder}");
    }
}

#[test]
fn nothing_is_written_when_the_original_cannot_be_committed() {
    let web = documents();
    web.write(SCRIPT, "id\n");
    web.attach("run.sh", SCRIPT);
    web.write(".git/index.lock", "");

    let response = web.put(SCRIPT, b"whoami\n", b"id\n");

    assert_eq!(response.status, 409, "{}", response.text());
    let why = response.text();
    assert!(why.contains("nothing was written"), "{why}");
    assert!(why.contains("index.lock"), "{why}");
    assert!(!why.contains(web.t.root.to_str().unwrap()), "{why}");
    assert_eq!(web.read(SCRIPT), b"id\n");
}

#[test]
fn an_attached_file_takes_no_save_without_a_repository_of_the_finding() {
    let web = documents();
    web.write(SCRIPT, "id\n");
    web.attach("run.sh", SCRIPT);
    fs::remove_dir_all(web.finding.join(".git")).unwrap();

    assert!(!web.writable(SCRIPT));
    let response = web.put(SCRIPT, b"whoami\n", b"id\n");

    assert_eq!(response.status, 403, "{}", response.text());
    assert_eq!(web.read(SCRIPT), b"id\n");
    assert!(!web.finding.join(".git").exists());
}

#[test]
fn a_save_of_an_attached_file_keeps_the_checks_of_any_save() {
    let web = documents();
    web.write(SCRIPT, "id\n");
    web.attach("run.sh", SCRIPT);
    let tag = format!("\"{}\"", sha256_hex(b"id\n"));
    let session = ("Cookie", web.cookie.as_str());
    let origin = ("Origin", web.origin.as_str());
    let seen = ("If-Match", tag.as_str());
    for (headers, status) in [
        (vec![origin, seen], 401),
        (vec![session, seen], 403),
        (vec![session, ("Origin", "https://evil.example"), seen], 403),
        (vec![session, origin], 428),
        (vec![session, origin, ("If-None-Match", "*")], 403),
    ] {
        let response = web.put_with(SCRIPT, b"whoami\n", &headers);
        assert_eq!(response.status, status, "{headers:?}: {}", response.text());
    }
    let stale = web.put(SCRIPT, b"whoami\n", b"other\n");
    assert_eq!(stale.status, 412, "{}", stale.text());
    assert_eq!(web.read(SCRIPT), b"id\n");
}

#[test]
fn the_listing_says_when_the_evidence_zip_is_older_than_the_evidence() {
    let web = documents();
    let zip = ".scratch/leak-evidence.zip";
    assert_eq!(web.listing()["evidence_zip"], Value::Null);
    web.write(SCRIPT, "id\n");
    web.attach("run.sh", SCRIPT);
    let stale = |stale: bool| json!({"path": zip, "stale": stale});
    assert_eq!(web.listing()["evidence_zip"], stale(true));

    let response = web.rebuild_zip();

    assert_eq!(response.status, 200, "{}", response.text());
    let bytes = web.read(zip);
    assert_eq!(
        response.json(),
        json!({"path": zip, "size": bytes.len(), "sha256": sha256_hex(&bytes)})
    );
    web.t.zb_ok(&["evidence", "check", "leak"]);
    assert_eq!(web.listing()["evidence_zip"], stale(false));

    web.put(SCRIPT, b"whoami\n", b"id\n");

    assert_eq!(web.listing()["evidence_zip"], stale(true));
    assert_eq!(web.read(zip), bytes);
}

#[test]
fn a_rebuild_adds_no_commit() {
    let web = documents();
    web.write(SCRIPT, "id\n");
    web.commit_all();
    let commits = web.commits();

    assert_eq!(web.rebuild_zip().status, 200);

    assert_eq!(web.commits(), commits);
    assert_eq!(web.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_rebuild_needs_the_session_and_the_own_origin() {
    let web = Web::start();
    web.write(SCRIPT, "id\n");
    let session = ("Cookie", web.cookie.as_str());
    let origin = ("Origin", web.origin.as_str());
    for (headers, status) in [
        (vec![origin], 401),
        (vec![session], 403),
        (vec![session, ("Origin", "https://evil.example")], 403),
        (vec![session, ("Origin", "null")], 403),
    ] {
        let response = web.rebuild(&headers);
        assert_eq!(response.status, status, "{headers:?}: {}", response.text());
    }
    // The route is matched by its decoded name, and so is the Origin rule.
    let encoded = http_request(
        web.serve.port,
        "POST",
        &ZIP.replace("evidence-zip", "evidence%2Dzip"),
        &[session],
        Some(b""),
    );
    assert_eq!(encoded.status, 403, "{}", encoded.text());
    let get = http_request(web.serve.port, "GET", ZIP, &[session], None);
    assert_eq!(get.status, 405, "{}", get.text());
    assert!(!web.finding.join(".scratch/leak-evidence.zip").exists());
}

#[test]
fn a_rebuild_without_a_finding_or_evidence_is_not_found() {
    let web = Web::start();
    let headers = [("Cookie", web.cookie.as_str()), ("Origin", &web.origin)];

    let no_evidence = web.rebuild_zip();
    let no_finding = http_request(
        web.serve.port,
        "POST",
        &ZIP.replace("leak", "gone"),
        &headers,
        Some(b""),
    );

    assert_eq!(no_evidence.status, 404, "{}", no_evidence.text());
    assert_eq!(no_finding.status, 404, "{}", no_finding.text());
}

#[test]
fn a_rebuild_does_not_go_through_a_link() {
    for link in [
        ".scratch/leak-evidence.zip",
        ".scratch/leak-evidence.zip.sha256",
        ".scratch/evidence",
        ".scratch",
    ] {
        let web = Web::start();
        let outside = web.t.tmp.join("outside");
        fs::create_dir_all(outside.join("evidence")).unwrap();
        fs::write(outside.join("sentinel"), "old\n").unwrap();
        web.write(SCRIPT, "id\n");
        let at = web.finding.join(link);
        let to = match link {
            ".scratch" => outside.clone(),
            ".scratch/evidence" => outside.join("evidence"),
            _ => outside.join("sentinel"),
        };
        let _ = fs::remove_dir_all(&at);
        symlink(&to, &at).unwrap();
        let before = tree_snapshot(&outside);

        let response = web.rebuild_zip();

        assert_eq!(response.status, 409, "{link}: {}", response.text());
        let root = web.t.root.to_str().unwrap();
        assert!(!response.text().contains(root), "{}", response.text());
        assert_eq!(tree_snapshot(&outside), before, "{link}");
        assert!(at.is_symlink(), "{link}");
    }
}

#[test]
fn a_rebuild_of_too_much_evidence_is_refused() {
    let web = Web::start();
    web.write(SCRIPT, "id\n");
    // Sparse: nothing is written, and nothing may be read either.
    fs::File::create(web.finding.join(".scratch/evidence/dump"))
        .unwrap()
        .set_len(256 * 1024 * 1024)
        .unwrap();

    let response = web.rebuild_zip();

    assert_eq!(response.status, 413, "{}", response.text());
    assert!(!web.finding.join(".scratch/leak-evidence.zip").exists());
    assert_eq!(
        web.listing()["evidence_zip"],
        json!({"path": ".scratch/leak-evidence.zip", "stale": true})
    );
}

#[test]
fn a_top_level_file_stays_editable_when_an_attachment_link_names_it() {
    let web = Web::start();
    web.write("FORM.md", "old form\n");
    web.write("NOTES.md", "old notes\n");
    web.write("run.py", "old\n");
    web.attach("form", "FORM.md");
    web.attach("notes", "NOTES.md");
    web.attach("run", "run.py");

    for path in ["FORM.md", "NOTES.md", "run.py"] {
        assert!(web.writable(path), "{path} must stay editable");
    }
    let form = web.put("FORM.md", b"new form\n", b"old form\n");
    let notes = web.put("NOTES.md", b"new notes\n", b"old notes\n");
    let script = web.put("run.py", b"new\n", b"old\n");

    assert_eq!(form.status, 200, "{}", form.text());
    assert_eq!(notes.status, 200, "{}", notes.text());
    assert_eq!(script.status, 200, "{}", script.text());
    assert_eq!(web.read("FORM.md"), b"new form\n");
    assert_eq!(web.read("NOTES.md"), b"new notes\n");
    assert_eq!(web.read("run.py"), b"new\n");
}

#[test]
fn a_link_through_another_symlink_is_view_only() {
    let web = documents();
    web.write(".scratch/evidence/run.sh", "id\n");
    symlink(".scratch", web.finding.join("dirlink")).unwrap();
    symlink(".scratch/evidence", web.finding.join("evlink")).unwrap();
    web.attach("trick", "dirlink/../.scratch/evidence/run.sh");
    web.attach("chain", "evlink/run.sh");
    let absolute = web.finding.join(".scratch/evidence/run.sh");
    symlink(&absolute, web.finding.join("attachments/abs")).unwrap();

    assert!(!web.writable(".scratch/evidence/run.sh"));
    let response = web.put(".scratch/evidence/run.sh", b"whoami\n", b"id\n");

    assert_eq!(response.status, 403, "{}", response.text());
    assert_eq!(web.read(".scratch/evidence/run.sh"), b"id\n");
}

#[test]
fn a_stage_view_that_is_a_link_keeps_its_target_view_only() {
    let web = documents();
    web.write(".scratch/evidence/target.txt", "old\n");
    fs::create_dir_all(web.finding.join(".scratch/stages")).unwrap();
    symlink(
        "../evidence/target.txt",
        web.finding.join(".scratch/stages/30_POC.md"),
    )
    .unwrap();
    web.attach("target", ".scratch/evidence/target.txt");

    assert!(!web.writable(".scratch/evidence/target.txt"));
    let response = web.put(".scratch/evidence/target.txt", b"new\n", b"old\n");

    assert_eq!(response.status, 403, "{}", response.text());
    assert_eq!(web.read(".scratch/evidence/target.txt"), b"old\n");
}

#[test]
fn protected_folder_paths_are_view_only() {
    for folder in [
        ".scratch/stages",
        ".scratch/video/review",
        ".scratch/critic",
        ".scratch/video/feedback",
    ] {
        let web = documents();
        web.write(folder, "old\n");
        web.attach("folder", folder);

        assert!(!web.writable(folder), "{folder}");
        let response = web.put(folder, b"new\n", b"old\n");
        assert_eq!(response.status, 403, "{folder}: {}", response.text());
        assert_eq!(web.read(folder), b"old\n", "{folder}");
    }
}

#[test]
fn a_target_with_glob_characters_keeps_its_original() {
    let path = ".scratch/evidence/a[1].txt";
    let web = documents();
    web.write(path, "original\n");
    web.attach("odd", path);
    let commits = web.commits();

    let response = web.put(path, b"changed\n", b"original\n");

    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(web.commits(), commits + 2);
    assert_eq!(web.git(&["show", &format!("HEAD~1:{path}")]), "original");
    assert_eq!(web.git(&["show", "--name-only", "--format="]), path);
}

fn read_chars(pid: u32) -> u64 {
    let text = fs::read_to_string(format!("/proc/{pid}/io")).unwrap();
    text.lines()
        .find_map(|line| line.strip_prefix("rchar: "))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn the_second_listing_of_an_unchanged_finding_reads_no_evidence() {
    let web = Web::start();
    web.write(".scratch/evidence/run.txt", "old\n");
    web.write(".scratch/evidence/big.txt", vec![b'a'; 2 * 1024 * 1024]);
    assert_eq!(web.rebuild_zip().status, 200);
    // Let every stat get older than the cache quiet window.
    std::thread::sleep(std::time::Duration::from_millis(2500));
    let pid = web.serve.child.id();

    let before_first = read_chars(pid);
    let first = web.listing();
    let first_read = read_chars(pid) - before_first;

    assert_eq!(first["evidence_zip"]["stale"], false);
    assert!(
        first_read > 2 * 1024 * 1024,
        "the first listing did not compare the zip: {first_read} bytes read"
    );
    let before_second = read_chars(pid);
    let second = web.listing();
    let second_read = read_chars(pid) - before_second;
    assert_eq!(second["evidence_zip"]["stale"], false);
    assert!(
        second_read < 256 * 1024,
        "the second listing read evidence contents: {second_read} bytes read"
    );
}

#[test]
fn the_listing_answers_follow_evidence_and_zip_changes() {
    let web = Web::start();
    let evidence = ".scratch/evidence/run.txt";
    let zip = ".scratch/leak-evidence.zip";
    let sidecar = ".scratch/leak-evidence.zip.sha256";
    web.write(evidence, "old\n");
    let stale = || {
        web.listing()["evidence_zip"]["stale"]
            .as_bool()
            .expect("evidence_zip in listing")
    };

    assert!(stale());
    assert_eq!(web.rebuild_zip().status, 200);
    assert!(!stale(), "rebuild must show at once");

    web.write(evidence, "new\n");
    assert!(stale(), "same-size evidence edit");
    assert_eq!(web.rebuild_zip().status, 200);
    assert!(!stale());

    web.write(".scratch/evidence/extra.txt", "x\n");
    assert!(stale(), "added evidence file");
    fs::remove_file(web.finding.join(".scratch/evidence/extra.txt")).unwrap();
    assert!(!stale(), "removed extra file matches the zip again");

    fs::remove_file(web.finding.join(evidence)).unwrap();
    assert!(stale(), "removed evidence file");
    assert_eq!(web.rebuild_zip().status, 200);
    assert!(!stale());

    web.write(zip, "not the zip");
    assert!(stale(), "replaced zip");
    assert_eq!(web.rebuild_zip().status, 200);
    assert!(!stale());

    web.write(sidecar, "bad sha\n");
    assert!(stale(), "replaced .sha256");
    assert_eq!(web.rebuild_zip().status, 200);
    assert!(!stale());
}
