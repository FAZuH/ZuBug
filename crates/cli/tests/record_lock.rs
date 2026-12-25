//! One writer at a time per record folder, across processes: the lock this test
//! process holds makes an upload to `zb serve` and writing commands wait.

mod common;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use zb_core::record_files::lock_record;
use zb_core::store::Store;

/// Long enough for a command that does not wait to be done.
const SETTLE: Duration = Duration::from_millis(500);

fn finding(t: &T) -> PathBuf {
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
    t.root.join("findings/hackerone/acme/leak")
}

/// Run `work` while the record is locked here; it must finish only afterwards.
fn waits_for_the_lock<R: Send>(t: &T, dir: &Path, work: impl FnOnce() -> R + Send) -> R {
    let lock = lock_record(&Store::new(t.root.clone()), dir).unwrap();
    std::thread::scope(|scope| {
        let running = scope.spawn(work);
        std::thread::sleep(SETTLE);
        assert!(!running.is_finished(), "did not wait for the record lock");
        drop(lock);
        running.join().unwrap()
    })
}

/// A `zb` command against the test store, run by whoever calls the result.
fn command(t: &T, args: &[&str]) -> impl FnOnce() -> (bool, String) + Send {
    let mut cmd = Command::new(zb_bin());
    cmd.arg("--root")
        .arg(&t.root)
        .args(args)
        .current_dir(&t.tmp);
    isolate_zb_env(&mut cmd, &t.home);
    move || {
        let out = cmd.output().expect("spawn zb");
        let error = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.success(), error)
    }
}

#[test]
fn an_upload_waits_for_another_process() {
    let t = T::new();
    let dir = finding(&t);
    write_token(&t.root, 0o600);
    let serve = Serve::start(&t);
    let target = "/files/finding/leak?path=.scratch/new.txt";
    let status = waits_for_the_lock(&t, &dir, || {
        let headers = [
            ("Authorization", format!("Bearer {SERVE_TOKEN}")),
            ("X-Content-SHA256", sha256_hex(b"x")),
            ("If-None-Match", "*".to_string()),
        ];
        let headers: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
        http_request(serve.port, "PUT", target, &headers, Some(b"x")).status
    });
    assert_eq!(status, 201);
    assert_eq!(fs::read(dir.join(".scratch/new.txt")).unwrap(), b"x");
}

#[test]
fn evidence_packaging_waits_for_another_process() {
    let t = T::new();
    let dir = finding(&t);
    fs::create_dir_all(dir.join(".scratch/evidence")).unwrap();
    fs::write(dir.join(".scratch/evidence/run.txt"), "proof").unwrap();
    let package = command(&t, &["evidence", "package", "leak"]);
    let (ok, err) = waits_for_the_lock(&t, &dir, package);
    assert!(ok, "{err}");
}

#[test]
fn a_lane_submit_into_a_record_waits_for_another_process() {
    let t = T::new();
    let dir = finding(&t);
    let notes = "findings/hackerone/acme/leak/NOTES.md";
    t.zb_ok(&[
        "lane", "open", "hunt1", "--kind", "probe", "--output", notes,
    ]);
    let claim = t.zb_ok(&["lane", "claim", "hunt1/probe", "--agent", "a"]);
    let nonce = claim
        .split_whitespace()
        .find_map(|word| word.strip_prefix("nonce="))
        .expect("a claim nonce");
    let from = t.tmp.join("out");
    fs::create_dir_all(from.join("findings/hackerone/acme/leak")).unwrap();
    fs::write(from.join(notes), "from the lane\n").unwrap();
    let submit = command(
        &t,
        &[
            "lane",
            "submit",
            "hunt1/probe",
            "--nonce",
            nonce,
            "--from",
            from.to_str().unwrap(),
        ],
    );
    let (ok, err) = waits_for_the_lock(&t, &dir, submit);
    assert!(ok, "{err}");
    assert_eq!(
        fs::read_to_string(dir.join("NOTES.md")).unwrap(),
        "from the lane\n"
    );
}
