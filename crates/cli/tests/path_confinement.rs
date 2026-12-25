//! Lane manifests and evidence packaging stay inside the folder they name,
//! whatever links the store holds.

mod common;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use common::*;
use serde_json::json;
use serde_json::Value;

const FINDING: &str = "hackerone/acme/cache-poison";
const FINDING_DIR: &str = "findings/hackerone/acme/cache-poison";
const TOKEN: &str = "fake-serve-token-0123456789";

/// A store with a hunt, a finding and a fake serve token in its root.
fn fixture() -> (T, String) {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    let hunt = PathBuf::from(t.zb_ok(&["path", "--hunt", "lane1"]).trim())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    t.zb_ok(&[
        "finding",
        "new",
        FINDING,
        "--title",
        "Cache poisoning",
        "--hunt",
        "lane1",
    ]);
    t.write_text(&t.root.join("serve-token"), TOKEN);
    (t, hunt)
}

fn finding_dir(t: &T) -> PathBuf {
    t.root.join(FINDING_DIR)
}

fn in_finding(rel: &str) -> String {
    format!("{FINDING_DIR}/{rel}")
}

fn lane_file(t: &T, hunt: &str) -> PathBuf {
    t.root.join("lanes").join(hunt).join("video.json")
}

fn claim(t: &T, lane: &str) -> String {
    let claim: Value =
        serde_json::from_str(&t.zb_ok(&["lane", "claim", lane, "--agent", "a/video", "--json"]))
            .unwrap();
    claim["nonce"].as_str().unwrap().to_string()
}

/// A claimed lane whose stored manifest is replaced, as a record written
/// before the manifest was checked would be.
fn claimed_lane_with(t: &T, hunt: &str, key: &str, entries: Value) -> (String, String) {
    t.zb_ok(&["lane", "open", "lane1", "--kind", "video"]);
    let lane = format!("{hunt}/video");
    let nonce = claim(t, &lane);
    let path = lane_file(t, hunt);
    let mut record = t.read_json(&path);
    record[key] = entries;
    t.write_json(&path, &record);
    (lane, nonce)
}

/// Refused by `zb`, for the reason named: not by some earlier failure.
fn assert_refused(run: (i32, String, String), reason: &str) {
    let (code, out, err) = run;
    assert_eq!(code, 1, "accepted: {out}{err}");
    assert!(err.contains(reason), "expected {reason:?}: {err}");
}

fn open_with(t: &T, flag: &str, rel: &str) -> (i32, String, String) {
    t.run(&["lane", "open", "lane1", "--kind", "video", flag, rel])
}

#[test]
fn lane_open_refuses_store_secrets_and_state_files() {
    let (t, hunt) = fixture();
    for name in ["auth.db", "web-snapshot.db", "other.key"] {
        t.write_text(&t.root.join(name), "secret");
    }
    t.write_text(&t.root.join("config.json"), "{}");
    for rel in [
        "serve-token",
        "store.db",
        "auth.db",
        "config.json",
        "web-snapshot.db",
        "other.key",
        ".zubug",
        "lanes/events.jsonl",
    ] {
        assert_refused(open_with(&t, "--input", rel), "not a file of a finding");
        assert_refused(open_with(&t, "--output", rel), "not a file of a finding");
    }
    assert!(!lane_file(&t, &hunt).exists(), "no lane was created");
}

#[test]
fn lane_materialize_refuses_a_stored_manifest_naming_the_token() {
    let (t, hunt) = fixture();
    let (lane, nonce) = claimed_lane_with(
        &t,
        &hunt,
        "inputs",
        json!([{"path": "serve-token", "sha256": sha256_hex(TOKEN.as_bytes())}]),
    );
    let work = t.tmp.join("work");
    let run = t.run(&[
        "lane",
        "materialize",
        &lane,
        "--nonce",
        &nonce,
        "--to",
        work.to_str().unwrap(),
    ]);
    assert_refused(run, "not a file of a finding");
    assert!(!work.join("serve-token").exists(), "the token was copied");
}

#[test]
fn lane_submit_refuses_a_stored_manifest_naming_the_token() {
    let (t, hunt) = fixture();
    let (lane, nonce) = claimed_lane_with(
        &t,
        &hunt,
        "outputs",
        json!([{"path": "serve-token", "sha256": null}]),
    );
    let work = t.tmp.join("work");
    t.write_text(&work.join("serve-token"), "replaced");
    let run = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_refused(run, "not a file of a finding");
    assert_eq!(
        fs::read_to_string(t.root.join("serve-token")).unwrap(),
        TOKEN
    );
}

#[test]
fn lane_open_refuses_a_link_that_leads_out_of_the_record_folder() {
    let (t, _) = fixture();
    let attachments = finding_dir(&t).join("attachments");
    fs::create_dir_all(&attachments).unwrap();
    symlink(t.root.join("serve-token"), attachments.join("token.txt")).unwrap();
    symlink(&t.root, finding_dir(&t).join("up")).unwrap();
    assert_refused(
        open_with(&t, "--input", &in_finding("attachments/token.txt")),
        "not a file inside its record folder",
    );
    assert_refused(
        open_with(&t, "--input", &in_finding("up/serve-token")),
        "not a file inside its record folder",
    );
}

#[test]
fn lane_open_refuses_a_record_folder_that_is_a_link_to_the_store() {
    let (t, _) = fixture();
    let programs = t.root.join("programs/hackerone");
    symlink(&t.root, programs.join("linked")).unwrap();
    assert_refused(
        open_with(&t, "--input", "programs/hackerone/linked/serve-token"),
        "resolves outside the store's record folders",
    );
}

#[test]
fn lane_submit_refuses_an_output_through_a_link_out_of_the_record_folder() {
    let (t, hunt) = fixture();
    symlink(&t.root, finding_dir(&t).join("up")).unwrap();
    let rel = in_finding("up/serve-token");
    let (lane, nonce) =
        claimed_lane_with(&t, &hunt, "outputs", json!([{"path": rel, "sha256": null}]));
    let work = t.tmp.join("work");
    t.write_text(&work.join(&rel), "replaced");
    let run = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_refused(run, "escapes");
    assert_eq!(
        fs::read_to_string(t.root.join("serve-token")).unwrap(),
        TOKEN
    );
}

#[test]
fn lane_open_refuses_git_internals() {
    let (t, _) = fixture();
    assert_refused(
        open_with(&t, "--input", &in_finding(".git/config")),
        ".git and .gitignore are not allowed",
    );
    assert_refused(
        open_with(&t, "--output", &in_finding(".git/config")),
        ".git and .gitignore are not allowed",
    );
}

#[test]
fn lane_files_cannot_reach_git_internals_through_a_link() {
    let (t, hunt) = fixture();
    symlink(".git", finding_dir(&t).join("history")).unwrap();
    let rel = in_finding("history/config");
    assert_refused(
        open_with(&t, "--input", &rel),
        "not a file inside its record folder",
    );
    let (lane, nonce) =
        claimed_lane_with(&t, &hunt, "outputs", json!([{"path": rel, "sha256": null}]));
    let work = t.tmp.join("work");
    t.write_text(&work.join(&rel), "replaced");
    let run = t.run(&[
        "lane",
        "submit",
        &lane,
        "--nonce",
        &nonce,
        "--from",
        work.to_str().unwrap(),
    ]);
    assert_refused(run, ".git and .gitignore are not allowed");
}

#[test]
fn lane_materialize_follows_links_that_stay_in_the_finding() {
    let (t, hunt) = fixture();
    let dir = finding_dir(&t);
    t.write_text(&dir.join(".scratch/video/final.mp4"), "video bytes");
    symlink(".scratch/video/final.mp4", dir.join("POC.mp4")).unwrap();
    fs::create_dir_all(dir.join("attachments")).unwrap();
    symlink("../POC.mp4", dir.join("attachments/POC.mp4")).unwrap();
    t.zb_ok(&[
        "lane",
        "open",
        "lane1",
        "--kind",
        "video",
        "--input",
        &in_finding("POC.mp4"),
        "--input",
        &in_finding("attachments/POC.mp4"),
    ]);
    let lane = format!("{hunt}/video");
    let nonce = claim(&t, &lane);
    let work = t.tmp.join("work");
    t.zb_ok(&[
        "lane",
        "materialize",
        &lane,
        "--nonce",
        &nonce,
        "--to",
        work.to_str().unwrap(),
    ]);
    assert_eq!(
        fs::read(work.join(in_finding("attachments/POC.mp4"))).unwrap(),
        b"video bytes"
    );
}

// ---------------------------------------------------------------- record folders

/// Replace the finding folder with a link to `target`.
fn link_finding_to(t: &T, target: &std::path::Path) {
    fs::rename(finding_dir(t), t.tmp.join("moved-finding")).unwrap();
    symlink(target, finding_dir(t)).unwrap();
}

fn show_form(t: &T) -> (i32, String, String) {
    t.run(&["finding", "artifact", "show", FINDING, "FORM.md"])
}

#[test]
fn a_finding_folder_that_is_a_link_out_of_the_store_is_not_read() {
    let (t, _) = fixture();
    let outside = t.tmp.join("outside");
    t.write_text(&outside.join("FORM.md"), "outside-the-store");
    link_finding_to(&t, &outside);
    assert_refused(show_form(&t), "resolves outside the store's record folders");
}

#[test]
fn a_finding_folder_that_is_a_link_to_the_store_root_is_not_read() {
    let (t, _) = fixture();
    t.write_text(&t.root.join("FORM.md"), "beside-the-token");
    link_finding_to(&t, &t.root);
    assert_refused(show_form(&t), "resolves outside the store's record folders");
}

#[test]
fn evidence_of_a_finding_folder_linked_out_of_the_store_is_not_packaged() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    fs::create_dir_all(outside.join(".scratch")).unwrap();
    fs::rename(outside.join("evidence"), outside.join(".scratch/evidence")).unwrap();
    link_finding_to(&t, &outside);
    assert_refused(package(&t), "resolves outside the store's record folders");
    assert!(!outside.join(".scratch/cache-poison-evidence.zip").exists());
}

// ---------------------------------------------------------------- evidence

/// A folder outside the finding holding one file that must never be packaged.
fn outside_folder(t: &T) -> PathBuf {
    let outside = t.tmp.join("outside");
    fs::create_dir_all(outside.join("evidence")).unwrap();
    t.write_text(&outside.join("evidence/private.txt"), "outside-the-finding");
    outside
}

fn package(t: &T) -> (i32, String, String) {
    t.run(&["evidence", "package", FINDING])
}

fn zip_text(t: &T) -> String {
    String::from_utf8_lossy(
        &fs::read(finding_dir(t).join(".scratch/cache-poison-evidence.zip")).unwrap(),
    )
    .into_owned()
}

#[test]
fn evidence_package_refuses_a_linked_evidence_folder_outside_the_finding() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    let evidence = finding_dir(&t).join(".scratch/evidence");
    symlink(outside.join("evidence"), &evidence).unwrap();
    assert_refused(package(&t), "escapes");
    assert!(!finding_dir(&t)
        .join(".scratch/cache-poison-evidence.zip")
        .exists());
}

#[test]
fn evidence_package_refuses_a_linked_scratch_folder_outside_the_finding() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    let scratch = finding_dir(&t).join(".scratch");
    fs::remove_dir_all(&scratch).unwrap();
    symlink(&outside, &scratch).unwrap();
    assert_refused(package(&t), "escapes");
    assert!(!outside.join("cache-poison-evidence.zip").exists());
}

#[test]
fn evidence_package_skips_links_inside_the_evidence_folder() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    let evidence = finding_dir(&t).join(".scratch/evidence");
    fs::create_dir_all(evidence.join("sub")).unwrap();
    t.write_text(&evidence.join("sub/kept.txt"), "kept");
    symlink(outside.join("evidence"), evidence.join("sub/dir")).unwrap();
    symlink(
        outside.join("evidence/private.txt"),
        evidence.join("sub/file.txt"),
    )
    .unwrap();
    let (code, out, err) = package(&t);
    assert_eq!(code, 0, "{out}{err}");
    assert!(zip_text(&t).contains("evidence/sub/kept.txt"));
    assert!(!zip_text(&t).contains("outside-the-finding"));
}

#[test]
fn evidence_package_follows_an_evidence_link_that_stays_in_the_finding() {
    let (t, _) = fixture();
    let dir = finding_dir(&t);
    t.write_text(&dir.join("captures/kept.txt"), "kept");
    symlink("../captures", dir.join(".scratch/evidence")).unwrap();
    let (code, out, err) = package(&t);
    assert_eq!(code, 0, "{out}{err}");
    assert!(zip_text(&t).contains("evidence/kept.txt"));
}

#[test]
fn report_view_lists_no_files_from_outside_the_finding() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    let evidence = finding_dir(&t).join(".scratch/evidence");
    fs::create_dir_all(&evidence).unwrap();
    symlink(
        outside.join("evidence/private.txt"),
        evidence.join("linked.txt"),
    )
    .unwrap();
    t.zb_ok(&[
        "report",
        "set",
        FINDING,
        "--target",
        "api.example.test",
        "--component",
        "cache",
        "--entry-point",
        "header",
        "--sink",
        "response",
        "--root-cause",
        "unkeyed input",
        "--cwe",
        "CWE-444",
        "--impact",
        "poisoned page",
        "--prerequisites",
        "none",
    ]);
    let view =
        fs::read_to_string(finding_dir(&t).join(".scratch/stages/10_HUNTER_REPORT.md")).unwrap();
    assert!(!view.contains("linked.txt"), "{view}");

    fs::remove_dir_all(&evidence).unwrap();
    symlink(outside.join("evidence"), &evidence).unwrap();
    t.zb_ok(&["stages", "generate", FINDING]);
    let view =
        fs::read_to_string(finding_dir(&t).join(".scratch/stages/10_HUNTER_REPORT.md")).unwrap();
    assert!(!view.contains("private.txt"), "{view}");
}
