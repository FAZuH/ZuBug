//! The git history of a store with `history.track=documents`, against the real
//! binary: what `zb init`, `zb serve` and `zb gc sweep` commit, and what never
//! enters it. With the default key everything is as before. And the commit made
//! with a new finding, with either key.

mod common;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use std::time::Instant;

use common::*;
use serde_json::json;
use serde_json::Value;

/// The ignore file of a finding repository with the default key.
const WHITELIST: &str = "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n";

/// What no history may hold, as planted by [`Old::new`].
const NEVER: &[&str] = &[
    "server-token",
    "serve-token",
    "auth.db",
    "store.db",
    "config.json",
    ".config",
    ".cache",
    ".locks",
    "node_modules",
    "target/debug",
    "clone",
    "raw.mp4",
    ".tmp",
    ".zb-tmp-",
    "evidence.zip",
];

fn git(dir: &Path, args: &[&str]) -> String {
    assert!(dir.join(".git").is_dir(), "no repository at {dir:?}");
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("run git");
    // A repository with no commit yet has an empty log.
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Every path of every commit.
fn history(dir: &Path) -> BTreeSet<String> {
    let args = ["-c", "core.quotePath=false", "log", "--all", "--name-only"];
    git(dir, &[&args[..], &["--pretty=format:"]].concat())
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn commits(dir: &Path) -> usize {
    git(dir, &["log", "--all", "--format=%H"]).lines().count()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| p.to_string()).collect()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A repository somebody cloned into a record folder.
fn nested_clone(dir: &Path) {
    write(&dir.join("src/main.rs"), "fn main() {}\n");
    run_git(dir, &["init", "-q"]);
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A store made with the default key: two findings, one without a repository,
/// with hunt, program, archive and wiki files, and everything that must stay
/// out of a history.
struct Old {
    t: T,
    leak: PathBuf,
    bare: PathBuf,
    hunt: PathBuf,
}

impl Old {
    fn new() -> Old {
        let t = T::new();
        t.init();
        t.program("hackerone/acme", &[]);
        // A record folder may have the name of a build folder.
        t.program("hackerone/build", &[]);
        t.zb_ok(&[
            "hunt",
            "add",
            "hunt1",
            "--program",
            "hackerone/acme",
            "--asset",
            "api.acme.com",
        ]);
        for slug in ["leak", "bare"] {
            let reference = format!("hackerone/acme/{slug}");
            t.zb_ok(&[
                "finding",
                "new",
                &reference,
                "--title",
                "Token leak",
                "--asset",
                "api.acme.com",
            ]);
        }
        let leak = t.root.join("findings/hackerone/acme/leak");
        let bare = t.root.join("findings/hackerone/acme/bare");
        let hunt = first_hunt_dir(&t);
        write(&leak.join("NOTES.md"), "# Token leak\n\nstarted\n");
        t.zb_ok(&["finding", "commit", "leak", "--kind", "notes"]);
        fs::remove_dir_all(bare.join(".git")).unwrap();
        fs::remove_file(bare.join(".gitignore")).unwrap();
        write(&bare.join(".scratch/progress.md"), "started\n");

        let scratch = leak.join(".scratch");
        for (path, text) in [
            ("handoff.md", "next step\n"),
            ("evidence/request.txt", "GET /\n"),
            ("evidence/target/response.txt", "200\n"),
            ("video/final.mp4", "final"),
            ("stages/report.md", "report\n"),
            ("leak-evidence.zip", "zip"),
            ("leak-evidence.zip.sha256", "hash"),
            ("video/raw.mp4", "raw"),
            ("notes.tmp", "tmp"),
            (".zb-tmp-00112233", "half an upload"),
            ("evidence/:(glob) é *.txt", "odd name"),
            ("node_modules/dep/index.js", "dep"),
            ("target/debug/binary", "built"),
        ] {
            write(&scratch.join(path), text);
        }
        nested_clone(&scratch.join("clone"));
        symlink("../.scratch/video/final.mp4", leak.join("POC.mp4")).unwrap();
        fs::create_dir_all(leak.join("attachments")).unwrap();
        symlink(
            "../.scratch/evidence/request.txt",
            leak.join("attachments/request.txt"),
        )
        .unwrap();

        write(&hunt.join("notes.md"), "hunt notes\n");
        write(&hunt.join("approvals/scan.md"), "approved\n");
        write(&hunt.join("node_modules/dep.js"), "dep");
        write(&hunt.join("scan.tmp"), "tmp");
        nested_clone(&hunt.join("clone"));
        write(&t.root.join("programs/hackerone/acme/notes.md"), "acme\n");
        write(&t.root.join("programs/hackerone/build/notes.md"), "build\n");
        write(&t.root.join("archive/old.md"), "old\n");
        write(&t.root.join("wiki-notes/idor.md"), "idor\n");

        // Where the server image keeps them: inside the store root.
        for path in [
            "server-token",
            "serve-token",
            ".config/zubug/auth.json",
            ".cache/zubug/wiki/page.md",
            "lanes/note.md",
        ] {
            write(&t.root.join(path), "secret\n");
        }
        // The server opens it: an empty file is an empty database.
        write(&t.root.join("auth.db"), "");
        Old {
            t,
            leak,
            bare,
            hunt,
        }
    }

    fn documents(self) -> Old {
        self.t.zb_ok(&["config", "set", "history.track=documents"]);
        self.t.zb_ok(&["init"]);
        self
    }

    fn hunt_name(&self) -> String {
        self.hunt.file_name().unwrap().to_str().unwrap().to_string()
    }

    fn put(&self, serve: &Serve, target: &str, body: &[u8]) -> u16 {
        let auth = format!("Bearer {SERVE_TOKEN}");
        http_request(
            serve.port,
            "PUT",
            target,
            &[
                ("Authorization", &auth),
                ("X-Content-SHA256", &sha256_hex(body)),
                ("If-None-Match", "*"),
            ],
            Some(body),
        )
        .status
    }
}

fn never_in(paths: &BTreeSet<String>) {
    for path in paths {
        for part in NEVER {
            assert!(!path.contains(part), "{path} is in a history");
        }
    }
}

#[test]
fn init_sets_up_the_histories_once_and_moves_nothing() {
    let old = Old::new();
    let before = tree_snapshot(&old.t.root.join("findings"));
    let old = old.documents();
    let store = &old.t.root;

    let hunt = old.hunt_name();
    let mut expected = set(&[
        ".gitignore",
        "archive/old.md",
        "programs/hackerone/acme/notes.md",
        "programs/hackerone/build/notes.md",
        "wiki-notes/idor.md",
    ]);
    expected.insert(format!("hunts/{hunt}/notes.md"));
    expected.insert(format!("hunts/{hunt}/approvals/scan.md"));
    assert_eq!(history(store), expected);

    // FORM.md, NOTES.md and POC.mp4 are left to `commit_finding`.
    assert_eq!(
        history(&old.leak),
        set(&[
            ".gitignore",
            "NOTES.md",
            ".scratch/handoff.md",
            ".scratch/evidence/request.txt",
            ".scratch/evidence/target/response.txt",
            ".scratch/evidence/:(glob) é *.txt",
            ".scratch/video/final.mp4",
            ".scratch/stages/report.md",
            "attachments/request.txt",
        ])
    );
    assert_eq!(
        history(&old.bare),
        set(&[".gitignore", ".scratch/progress.md"])
    );
    never_in(&history(store));
    never_in(&history(&old.leak));

    let counts = [commits(store), commits(&old.leak), commits(&old.bare)];
    old.t.zb_ok(&["init"]);
    assert_eq!(
        [commits(store), commits(&old.leak), commits(&old.bare)],
        counts
    );
    // No file of the findings was changed but their ignore files and `.git`.
    let after = tree_snapshot(&old.t.root.join("findings"));
    let kept = |name: &String| !name.contains("/.git");
    for (name, value) in before.iter().filter(|(name, _)| kept(name)) {
        assert_eq!(after.get(name), Some(value), "{name}");
    }
}

#[test]
fn an_upload_and_a_tool_write_are_committed_and_commit_finding_still_works() {
    let old = Old::new().documents();
    let serve = Serve::start(&old.t);
    let finding = "/files/finding/hackerone/acme/leak";

    let status = old.put(
        &serve,
        &format!("{finding}?path=.scratch/evidence/shot.txt"),
        b"shot",
    );
    assert_eq!(status, 201);
    wait_until("the upload is committed", || {
        history(&old.leak).contains(".scratch/evidence/shot.txt")
    });
    let hunt = old.hunt_name();
    let status = old.put(&serve, "/files/hunt/hunt1?path=leads.md", b"leads");
    assert_eq!(status, 201);
    wait_until("the hunt upload is committed", || {
        history(&old.t.root).contains(&format!("hunts/{hunt}/leads.md"))
    });

    // A tool write: it renders a view into the finding.
    let mcp = Mcp::start(serve.port);
    let sections: Value = [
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
    .collect::<serde_json::Map<_, _>>()
    .into();
    let checklist: Vec<Value> = (1..=7)
        .map(|n| json!({"n": n, "status": "pass", "evidence": "seen"}))
        .collect();
    mcp.ok(
        "set_poc",
        json!({"ref": "leak", "part": "record", "tier": "A", "verdict": "PASS",
               "versionDigest": "acme 1.0", "sections": sections.to_string(),
               "checklist": Value::from(checklist).to_string()}),
    );
    wait_until("the tool write is committed", || {
        history(&old.leak)
            .iter()
            .any(|path| path.starts_with(".scratch/stages/") && path != ".scratch/stages/report.md")
    });

    write(&old.leak.join("FORM.md"), "# Form\n");
    write(&old.leak.join(".scratch/draft.md"), "draft\n");
    mcp.ok("commit_finding", json!({"ref": "leak", "kind": "video"}));
    let last_video = git(
        &old.leak,
        &[
            "log",
            "--grep=^video: v1$",
            "--name-only",
            "--pretty=format:",
        ],
    );
    assert_eq!(
        last_video.split_whitespace().collect::<Vec<_>>(),
        ["FORM.md", "POC.mp4"]
    );
    never_in(&history(&old.leak));
    assert_eq!(serve.shutdown(), 0);
}

#[test]
fn the_server_commits_what_is_on_disk_when_it_starts() {
    let old = Old::new().documents();
    write(&old.leak.join(".scratch/CRITIQUE.md"), "left behind\n");
    let serve = Serve::start(&old.t);
    wait_until("the leftover is committed", || {
        history(&old.leak).contains(".scratch/CRITIQUE.md")
    });
    assert_eq!(serve.shutdown(), 0);
}

#[test]
fn the_default_key_keeps_the_history_as_it_was() {
    let old = Old::new();
    old.t.zb_ok(&["init"]);
    let serve = Serve::start(&old.t);
    let status = old.put(
        &serve,
        "/files/finding/hackerone/acme/leak?path=.scratch/evidence/shot.txt",
        b"shot",
    );
    assert_eq!(status, 201);
    write(&old.leak.join("FORM.md"), "# Form\n");
    Mcp::start(serve.port).ok("commit_finding", json!({"ref": "leak", "kind": "video"}));
    // A stopping server finishes what it was about to commit.
    assert_eq!(serve.shutdown(), 0);

    assert!(!old.t.root.join(".git").exists());
    assert!(!old.t.root.join(".gitignore").exists());
    assert!(!old.bare.join(".git").exists());
    assert_eq!(
        fs::read_to_string(old.leak.join(".gitignore")).unwrap(),
        WHITELIST
    );
    assert_eq!(
        history(&old.leak),
        set(&[".gitignore", "NOTES.md", "FORM.md", "POC.mp4"])
    );
    // Creation, the notes of the fixture, and the video.
    assert_eq!(commits(&old.leak), 3);
}

#[test]
fn commit_finding_leaves_the_documents_out() {
    let old = Old::new().documents();
    write(&old.leak.join(".scratch/draft.md"), "draft\n");
    write(&old.leak.join("NOTES.md"), "# changed\n");
    old.t
        .zb_ok(&["finding", "commit", "leak", "--kind", "notes"]);
    let files = git(
        &old.leak,
        &["show", "--name-only", "--pretty=format:", "HEAD"],
    );
    assert_eq!(
        files.split_whitespace().collect::<Vec<_>>(),
        ["NOTES.md", "POC.mp4"]
    );
    // Only the documents are left to commit: nothing for `commit_finding`.
    let (code, _, err) = old.t.run(&["finding", "commit", "leak", "--kind", "notes"]);
    assert_eq!(code, 1);
    assert!(err.contains("nothing staged"), "{err}");
}

/// The server's own commits must not make a finding look committed.
#[test]
fn a_finding_without_a_labelled_commit_is_not_reported_dirty() {
    let old = Old::new().documents();
    write(&old.bare.join("FORM.md"), "# Form\n");
    write(&old.bare.join(".scratch/later.md"), "later\n");
    // Fails unless the check ran to its report.
    let report = || {
        let (_, out, err) = old.t.run(&["check", "finding", "bare"]);
        assert!(!err.contains("zb: "), "{err}");
        assert!(out.contains("unjustified"), "no report: {out}");
        out
    };
    let out = report();
    assert!(!out.contains("dirty"), "{out}");
    old.t
        .zb_ok(&["finding", "commit", "bare", "--kind", "notes"]);
    write(&old.bare.join(".scratch/more.md"), "more\n");
    let out = report();
    assert!(!out.contains("dirty"), "{out}");
    write(&old.bare.join("NOTES.md"), "# changed\n");
    let out = report();
    assert!(out.contains("dirty (1 uncommitted"), "{out}");
}

#[test]
fn what_gc_sweeps_is_committed() {
    let old = Old::new();
    write(&old.leak.join(".scratch/capture.log"), "log\n");
    let old = old.documents();
    assert!(history(&old.leak).contains(".scratch/capture.log"));
    old.t.zb_ok(&["finding", "set", "leak", "state=duplicate"]);
    let before = commits(&old.leak);
    old.t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "scratch-temp",
        "--retention-days",
        "0",
    ]);
    assert!(!old.leak.join(".scratch/capture.log").exists());
    assert_eq!(commits(&old.leak), before + 1);
    let gone = git(
        &old.leak,
        &["show", "--name-status", "--pretty=format:", "HEAD"],
    );
    assert_eq!(gone.trim(), "D\t.scratch/capture.log");
}

#[test]
fn a_commit_that_fails_does_not_fail_the_write() {
    let old = Old::new().documents();
    let lock = old.leak.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    let serve = Serve::start(&old.t);
    let status = old.put(
        &serve,
        "/files/finding/hackerone/acme/leak?path=.scratch/evidence/shot.txt",
        b"shot",
    );
    assert_eq!(status, 201);
    let log = serve.log.clone();
    wait_until("the failure is logged", || {
        let log = log.lock().unwrap();
        log.contains("warning: history:") && log.contains("index.lock")
    });
    // The next write brings the history up to date.
    fs::remove_file(&lock).unwrap();
    let status = old.put(&serve, "/files/hunt/hunt1?path=leads.md", b"leads");
    assert_eq!(status, 201);
    wait_until("the earlier upload is committed", || {
        history(&old.leak).contains(".scratch/evidence/shot.txt")
    });
    assert_eq!(serve.shutdown(), 0);
}

#[test]
fn a_slow_commit_does_not_hold_the_write_and_a_stopping_server_finishes_it() {
    let old = Old::new().documents();
    // A git that takes a while to add.
    let bin = old.t.tmp.join("slow-bin");
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .expect("git on PATH");
    let script = old.t.tmp.join("git.sh");
    write(
        &script,
        &format!(
            "#!/bin/sh\ncase \" $* \" in *' add '*) sleep 3 ;; esac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    );
    fs::create_dir_all(&bin).unwrap();
    install_executable(&script, &bin.join("git"));
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let serve = Serve::start_env(&old.t, &[("PATH", &path)]);

    let started = Instant::now();
    let status = old.put(
        &serve,
        "/files/finding/hackerone/acme/leak?path=.scratch/evidence/shot.txt",
        b"shot",
    );
    assert_eq!(status, 201);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(serve.shutdown(), 0);
    assert!(history(&old.leak).contains(".scratch/evidence/shot.txt"));
}

#[test]
fn no_git_is_run_through_a_linked_store_repository() {
    let old = Old::new();
    let other = old.t.tmp.join("other");
    fs::create_dir_all(&other).unwrap();
    run_git(&other, &["init", "-q"]);
    symlink(other.join(".git"), old.t.root.join(".git")).unwrap();
    old.t.zb_ok(&["config", "set", "history.track=documents"]);
    let (code, _, err) = old.t.run(&["init"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains(".git is a symlink"), "{err}");
    assert_eq!(commits(&other), 0);
    assert!(!old.t.root.join(".gitignore").exists());
    // The findings are still recorded.
    assert!(history(&old.leak).contains(".scratch/handoff.md"));
}

#[test]
fn history_track_takes_only_its_two_values() {
    let t = T::new();
    t.init();
    let (code, _, err) = t.run(&["config", "set", "history.track=all"]);
    assert_eq!(code, 1);
    assert!(err.contains("finding or documents"), "{err}");
    t.zb_ok(&["config", "set", "history.track=documents"]);
    let shown: Value = serde_json::from_str(&t.zb_ok(&["config", "show"])).unwrap();
    assert_eq!(shown["history"]["track"], "documents");
}

/// A store with one new finding, `leak`, and its folder.
fn new_finding() -> (T, PathBuf) {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/leak", "--title", "Token leak"]);
    let dir = t.root.join("findings/hackerone/acme/leak");
    (t, dir)
}

/// The B16 dirty warning of `check finding`, from a check that ran to its report.
fn dirty_warning(t: &T) -> Option<String> {
    let (_, out, err) = t.run(&["check", "finding", "leak"]);
    assert!(!err.contains("zb: "), "{err}");
    assert!(out.contains("unjustified"), "no report: {out}");
    out.lines()
        .find(|line| line.contains("dirty"))
        .map(str::to_string)
}

#[test]
fn a_new_finding_has_one_commit_of_its_starting_files() {
    let (_t, dir) = new_finding();

    assert_eq!(commits(&dir), 1);
    assert_eq!(history(&dir), set(&[".gitignore", "NOTES.md"]));
    assert_eq!(
        git(&dir, &["log", "-1", "--format=%an%n%B"]).trim(),
        "zubug\ncreate: new finding\n\nkind: create\nfinding: hackerone/acme/leak"
    );
    assert_eq!(git(&dir, &["status", "--porcelain"]), "");
}

#[test]
fn the_creation_commit_does_not_turn_the_dirty_warning_on() {
    let (t, dir) = new_finding();
    write(&dir.join("FORM.md"), "# Form\n");
    write(&dir.join("NOTES.md"), "# Token leak\n\nstarted\n");
    assert_eq!(dirty_warning(&t), None);

    t.zb_ok(&["finding", "commit", "leak", "--kind", "form"]);
    write(&dir.join("NOTES.md"), "# Token leak\n\nmore\n");

    let warning = dirty_warning(&t).expect("a changed file after a commit");
    assert!(warning.contains("dirty (1 uncommitted"), "{warning}");
}

#[test]
fn with_documents_server_commits_after_creation_leave_the_dirty_warning_off() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["config", "set", "history.track=documents"]);
    let dir = t.root.join("findings/hackerone/acme/leak");
    let serve = Serve::start(&t);
    let mcp = Mcp::start(serve.port);
    mcp.ok(
        "create_finding",
        json!({"path": "hackerone/acme/leak", "title": "Token leak"}),
    );
    write(&dir.join(".scratch/progress.md"), "started\n");
    mcp.ok("update_finding", json!({"ref": "leak", "set": ["cwe=CWE-200"]}));
    // A stopping server finishes what it was about to commit.
    assert_eq!(serve.shutdown(), 0);
    assert_eq!(
        history(&dir),
        set(&[".gitignore", "NOTES.md", ".scratch/progress.md"])
    );
    write(&dir.join("FORM.md"), "# Form\n");
    write(&dir.join("NOTES.md"), "# Token leak\n\nstarted\n");
    assert_eq!(dirty_warning(&t), None);

    t.zb_ok(&["finding", "commit", "leak", "--kind", "form"]);
    write(&dir.join("NOTES.md"), "# Token leak\n\nmore\n");

    let warning = dirty_warning(&t).expect("a changed file after a commit");
    assert!(warning.contains("dirty (1 uncommitted"), "{warning}");
}

#[test]
fn commit_finding_on_an_untouched_finding_has_nothing_to_commit() {
    let (t, dir) = new_finding();

    let (code, _, err) = t.run(&["finding", "commit", "leak", "--kind", "notes"]);

    assert_eq!(code, 1);
    assert!(err.contains("nothing staged"), "{err}");
    assert_eq!(commits(&dir), 1);
    write(&dir.join("NOTES.md"), "# Token leak\n\nstarted\n");
    t.zb_ok(&["finding", "commit", "leak", "--kind", "notes"]);
    assert_eq!(commits(&dir), 2);
}

#[test]
fn a_finding_whose_first_commit_fails_is_still_created() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    // A folder left behind, with a repository that git cannot write.
    let dir = t.root.join("findings/hackerone/acme/leak");
    fs::create_dir_all(&dir).unwrap();
    run_git(&dir, &["init", "-q"]);
    fs::write(dir.join(".git/index.lock"), "").unwrap();

    let (code, _, err) = t.run(&["finding", "new", "hackerone/acme/leak", "--title", "Leak"]);

    assert_eq!(code, 0, "{err}");
    assert!(err.contains("no first commit"), "{err}");
    assert_eq!(commits(&dir), 0);
    t.zb_ok(&["finding", "show", "leak"]);
}

#[test]
fn a_history_that_is_already_there_gets_no_creation_commit() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    // As a clone made before the finding was recorded here.
    let dir = t.root.join("findings/hackerone/acme/leak");
    write(&dir.join("NOTES.md"), "# Written elsewhere\n");
    run_git(&dir, &["init", "-q"]);
    run_git(&dir, &["add", "NOTES.md"]);
    let name = ["-c", "user.name=t", "-c", "user.email=t@localhost"];
    run_git(&dir, &[&name[..], &["commit", "-qm", "notes"]].concat());

    t.zb_ok(&["finding", "new", "hackerone/acme/leak", "--title", "Leak"]);

    assert_eq!(commits(&dir), 1);
}
