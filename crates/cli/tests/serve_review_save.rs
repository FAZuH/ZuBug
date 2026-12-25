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
             form-pin: sha256:{}\nfiles: FORM.md\nvia: web\n",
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
        "attached.py",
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
    web.commit_all();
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
             files: {BRIEF}\nvia: web"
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
