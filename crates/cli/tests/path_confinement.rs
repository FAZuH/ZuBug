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
const BAD_FOLDER: &str = "resolves outside the store's record folders";
const BAD_FILE: &str = "leads out of its folder";
const MARKER: &str = "outside-marker-9431";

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
    assert_refused(run, "lane output escapes");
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
    assert_refused(package(&t), "evidence directory escapes");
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
    assert_refused(package(&t), "evidence directory escapes");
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

// ---------------------------------------------- every reader of a record folder

fn form_with_marker() -> String {
    format!("# Title\n\n## Steps to Reproduce\n\n{MARKER}\n")
}

/// The finding folder replaced by a link to a folder outside the store.
fn linked_out_finding(t: &T) -> PathBuf {
    let outside = t.tmp.join("outside-finding");
    t.write_text(&outside.join("FORM.md"), &form_with_marker());
    t.write_text(&outside.join("NOTES.md"), "# Notes\n");
    link_finding_to(t, &outside);
    outside
}

fn assert_no_marker(run: &(i32, String, String)) {
    assert!(!run.1.contains(MARKER), "outside content: {}", run.1);
}

fn write_report(t: &T) {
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
}

#[test]
fn finding_show_and_set_refuse_a_linked_folder() {
    let (t, _) = fixture();
    linked_out_finding(&t);
    let show = t.run(&["finding", "show", FINDING]);
    assert_no_marker(&show);
    assert_refused(show, BAD_FOLDER);
    assert_refused(
        t.run(&["finding", "set", FINDING, "title=Renamed"]),
        BAD_FOLDER,
    );
}

#[test]
fn finding_attach_writes_nothing_through_a_linked_folder() {
    let (t, _) = fixture();
    let outside = linked_out_finding(&t);
    let source = t.tmp.join("source.txt");
    t.write_text(&source, "source");
    assert_refused(
        t.run(&["finding", "attach", FINDING, source.to_str().unwrap()]),
        BAD_FOLDER,
    );
    assert!(!outside.join("attachments").exists());
}

#[test]
fn stages_generate_writes_nothing_through_a_linked_folder() {
    let (t, _) = fixture();
    write_report(&t);
    let outside = linked_out_finding(&t);
    assert_refused(t.run(&["stages", "generate", FINDING]), BAD_FOLDER);
    assert!(!outside.join(".scratch").exists());
}

#[test]
fn check_finding_refuses_a_linked_folder() {
    let (t, _) = fixture();
    linked_out_finding(&t);
    assert_refused(t.run(&["check", "finding", FINDING]), BAD_FOLDER);
}

#[test]
fn git_commands_refuse_a_linked_folder() {
    let (t, _) = fixture();
    let outside = linked_out_finding(&t);
    assert_refused(t.run(&["finding", "git-init", FINDING]), BAD_FOLDER);
    assert!(!outside.join(".git").exists());
    assert_refused(t.run(&["finding", "remote", FINDING]), BAD_FOLDER);
}

#[test]
fn the_git_route_does_not_serve_a_linked_folder() {
    let (t, _) = fixture();
    // The finding's own repository, moved out of the store and linked back.
    link_finding_to(&t, &t.tmp.join("moved-finding"));
    assert!(finding_dir(&t).join(".git").exists());
    let server = Serve::start(&t);
    let response = http_request(
        server.port,
        "GET",
        &format!("/git/{FINDING}/info/refs?service=git-upload-pack"),
        &[("Authorization", &format!("Bearer {SERVE_TOKEN}"))],
        None,
    );
    assert_eq!(response.status, 404);
}

#[test]
fn gc_plan_does_not_walk_a_linked_folder() {
    let (t, _) = fixture();
    let outside = linked_out_finding(&t);
    t.write_text(&outside.join(".scratch/logs/outside.log"), "log");
    let plan = t.zb_ok(&["gc", "plan", "--min-bytes", "0", "--json"]);
    assert!(!plan.contains(".scratch/logs"), "{plan}");
}

#[test]
fn doctor_reports_a_linked_folder() {
    let (t, _) = fixture();
    linked_out_finding(&t);
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "{out}{err}");
    assert!(format!("{out}{err}").contains(BAD_FOLDER), "{out}{err}");
}

#[test]
fn a_record_whose_folder_is_absent_still_loads() {
    let (t, _) = fixture();
    fs::remove_dir_all(finding_dir(&t)).unwrap();
    t.zb_ok(&["finding", "show", FINDING]);
    t.zb_ok(&["finding", "set", FINDING, "title=Renamed"]);
}

#[test]
fn a_new_finding_is_not_created_through_a_linked_parent_folder() {
    let (t, _) = fixture();
    let outside = t.tmp.join("outside-platform");
    fs::create_dir_all(&outside).unwrap();
    t.program("bugcrowd/acme", &[]);
    fs::create_dir_all(t.root.join("findings")).unwrap();
    symlink(&outside, t.root.join("findings/bugcrowd")).unwrap();
    assert_refused(
        t.run(&["finding", "new", "bugcrowd/acme/x", "--title", "New"]),
        BAD_FOLDER,
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn a_linked_hunt_or_program_folder_is_refused() {
    let (t, hunt) = fixture();
    let outside = t.tmp.join("outside-record");
    t.write_text(&outside.join("policy.md"), MARKER);
    let program = t.root.join("programs/hackerone/acme");
    fs::rename(&program, t.tmp.join("moved-program")).unwrap();
    symlink(&outside, &program).unwrap();
    let hunt_dir = t.root.join("hunts").join(&hunt);
    fs::rename(&hunt_dir, t.tmp.join("moved-hunt")).unwrap();
    symlink(&outside, &hunt_dir).unwrap();
    let policy = t.run(&["policy", "show", "acme"]);
    assert_no_marker(&policy);
    assert_refused(policy, BAD_FOLDER);
    assert_refused(t.run(&["hunt", "show", "lane1"]), BAD_FOLDER);
}

#[test]
fn a_findings_tree_moved_elsewhere_behind_a_link_still_works() {
    let (t, _) = fixture();
    let moved = t.tmp.join("disk/findings");
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(t.root.join("findings"), &moved).unwrap();
    symlink(&moved, t.root.join("findings")).unwrap();
    write_report(&t);
    t.zb_ok(&["finding", "show", FINDING]);
    t.zb_ok(&["finding", "artifact", "list", FINDING]);
}

// ---------------------------------------------------------------- record files

/// Replace a finding file with a link to a file outside the store.
fn link_file_out(t: &T, rel: &str, text: &str) -> PathBuf {
    let outside = t.tmp.join("outside-file");
    t.write_text(&outside, text);
    let file = finding_dir(t).join(rel);
    let _ = fs::remove_file(&file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    symlink(&outside, &file).unwrap();
    outside
}

fn report_view(t: &T) -> String {
    fs::read_to_string(finding_dir(t).join(".scratch/stages/10_HUNTER_REPORT.md")).unwrap()
}

#[test]
fn a_linked_form_is_not_copied_into_the_report_view() {
    let (t, _) = fixture();
    write_report(&t);
    link_file_out(&t, "FORM.md", &form_with_marker());
    t.zb_ok(&["stages", "generate", FINDING]);
    assert!(!report_view(&t).contains(MARKER), "{}", report_view(&t));
    assert_no_marker(&t.run(&["finding", "show", FINDING]));
}

#[test]
fn check_finding_refuses_a_linked_form() {
    let (t, _) = fixture();
    link_file_out(&t, "FORM.md", &form_with_marker());
    assert_refused(t.run(&["check", "finding", FINDING]), BAD_FILE);
}

#[test]
fn a_form_link_that_stays_in_the_finding_is_read() {
    let (t, _) = fixture();
    write_report(&t);
    t.write_text(&finding_dir(&t).join(".scratch/form.md"), &form_with_marker());
    let form = finding_dir(&t).join("FORM.md");
    let _ = fs::remove_file(&form);
    symlink(".scratch/form.md", &form).unwrap();
    t.zb_ok(&["stages", "generate", FINDING]);
    assert!(report_view(&t).contains(MARKER), "{}", report_view(&t));
}

#[test]
fn report_search_does_not_read_linked_notes() {
    let (t, _) = fixture();
    link_file_out(&t, "NOTES.md", MARKER);
    let hits = t.zb_ok(&["finding", "search", MARKER, "--in", "reports", "--json"]);
    assert!(!hits.contains("cache-poison"), "{hits}");
}

#[test]
fn policy_show_does_not_print_a_linked_policy() {
    let (t, _) = fixture();
    let outside = t.tmp.join("outside-policy.md");
    t.write_text(&outside, MARKER);
    let policy = t.root.join("programs/hackerone/acme/policy.md");
    let _ = fs::remove_file(&policy);
    symlink(&outside, &policy).unwrap();
    assert_no_marker(&t.run(&["policy", "show", "acme"]));
}

#[test]
fn doctor_reports_a_record_file_that_leads_out_of_its_folder() {
    let (t, _) = fixture();
    link_file_out(&t, "NOTES.md", "# Notes\n");
    let (code, out, err) = t.run(&["doctor"]);
    assert_ne!(code, 0, "{out}{err}");
    assert!(format!("{out}{err}").contains(BAD_FILE), "{out}{err}");
}

#[test]
fn a_linked_video_review_is_not_read() {
    let (t, _) = fixture();
    link_file_out(&t, ".scratch/video/review/1/REVIEW.md", "Verdict: PASS\n");
    let (_, out, err) = t.run(&["finding", "notify-check", FINDING]);
    assert!(
        format!("{out}{err}").contains("REVIEW.md is missing or unreadable"),
        "{out}{err}"
    );
}

#[test]
fn evidence_check_refuses_linked_folders_before_reading_the_zip() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    t.write_text(&outside.join("cache-poison-evidence.zip"), "zip");
    t.write_text(&outside.join("cache-poison-evidence.zip.sha256"), "0  zip\n");
    let scratch = finding_dir(&t).join(".scratch");
    fs::remove_dir_all(&scratch).unwrap();
    symlink(&outside, &scratch).unwrap();
    assert_refused(t.run(&["evidence", "check", FINDING]), "evidence directory escapes");
}

#[test]
fn evidence_check_does_not_read_a_linked_zip() {
    let (t, _) = fixture();
    fs::create_dir_all(finding_dir(&t).join(".scratch/evidence")).unwrap();
    t.zb_ok(&["evidence", "package", FINDING]);
    let zip = finding_dir(&t).join(".scratch/cache-poison-evidence.zip");
    fs::rename(&zip, t.tmp.join("outside.zip")).unwrap();
    symlink(t.tmp.join("outside.zip"), &zip).unwrap();
    assert_refused(t.run(&["evidence", "check", FINDING]), BAD_FILE);
}

#[test]
fn a_receipt_does_not_list_a_linked_attachments_folder() {
    let (t, _) = fixture();
    t.write_text(&finding_dir(&t).join("FORM.md"), &form_with_marker());
    let outside = t.tmp.join("outside-attachments");
    t.write_text(&outside.join("other.txt"), "other");
    let attachments = finding_dir(&t).join("attachments");
    let _ = fs::remove_dir_all(&attachments);
    symlink(&outside, &attachments).unwrap();
    assert_refused(
        t.run(&["receipt", "set", FINDING, "--guideline-score", "18/18"]),
        "attachments folder escapes",
    );
}

#[test]
fn an_attachment_link_to_a_file_elsewhere_still_works() {
    let (t, _) = fixture();
    t.write_text(&finding_dir(&t).join("FORM.md"), &form_with_marker());
    let source = t.tmp.join("elsewhere.txt");
    t.write_text(&source, "elsewhere");
    t.zb_ok(&["finding", "attach", FINDING, source.to_str().unwrap()]);
    t.zb_ok(&["receipt", "set", FINDING, "--guideline-score", "18/18"]);
}

#[test]
fn video_check_does_not_probe_a_linked_final_video() {
    let (t, _) = fixture();
    link_file_out(&t, ".scratch/video/final.mp4", "video");
    let link = finding_dir(&t).join("POC.mp4");
    let _ = fs::remove_file(&link);
    symlink(".scratch/video/final.mp4", &link).unwrap();
    assert_refused(
        t.run(&["finding", "video-check", FINDING]),
        "final video escapes",
    );
}

#[test]
fn doctor_does_not_scan_a_file_that_leads_out_of_its_record_folder() {
    let (t, _) = fixture();
    link_file_out(&t, "extra.json", "{not json");
    let (_, out, err) = t.run(&["doctor"]);
    assert!(
        !format!("{out}{err}").contains("extra.json: invalid"),
        "{out}{err}"
    );
}

// ------------------------------------------------------------- import records

/// `zb import records` of these lines; file sources are read from `<tmp>/src`,
/// which holds `new.md`.
fn import(t: &T, entries: &[Value], extra: &[&str]) -> (i32, String, String) {
    let src = t.tmp.join("src");
    t.write_text(&src.join("new.md"), "imported\n");
    let lines: String = entries.iter().map(|entry| format!("{entry}\n")).collect();
    let path = t.tmp.join("import.jsonl");
    t.write_text(&path, &lines);
    let (path, src) = (path.to_str().unwrap(), src.to_str().unwrap());
    let mut args = vec!["import", "records", path, "--src-root", src, "--force"];
    args.extend(extra);
    t.run(&args)
}

fn finding_entry(id: &str, files: &[&str]) -> Value {
    let files: serde_json::Map<String, Value> = files
        .iter()
        .map(|dest| (dest.to_string(), json!("new.md")))
        .collect();
    json!({
        "kind": "finding",
        "record": {"id": id, "program": "hackerone/acme", "title": "Imported", "state": "provisional"},
        "files": files,
    })
}

#[test]
fn import_writes_nothing_into_a_linked_finding_folder() {
    let (t, _) = fixture();
    let outside = linked_out_finding(&t);
    let before = tree_snapshot(&outside);
    assert_refused(
        import(
            &t,
            &[finding_entry("cache-poison", &["NOTES.md", ".scratch/x.md"])],
            &["--update"],
        ),
        BAD_FOLDER,
    );
    assert_eq!(tree_snapshot(&outside), before);
}

#[test]
fn import_writes_nothing_below_a_scratch_folder_that_leads_out() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    let scratch = finding_dir(&t).join(".scratch");
    fs::remove_dir_all(&scratch).unwrap();
    symlink(&outside, &scratch).unwrap();
    assert_refused(
        import(
            &t,
            &[finding_entry("cache-poison", &[".scratch/a/b/x.md"])],
            &["--update"],
        ),
        "escapes the record directory",
    );
    assert!(!outside.join("a").exists());
}

#[test]
fn import_creates_no_finding_below_a_linked_platform_folder() {
    let (t, _) = fixture();
    let outside = t.tmp.join("outside-platform");
    fs::create_dir_all(&outside).unwrap();
    t.program("bugcrowd/acme", &[]);
    symlink(&outside, t.root.join("findings/bugcrowd")).unwrap();
    let mut entry = finding_entry("x", &["NOTES.md"]);
    entry["record"]["program"] = json!("bugcrowd/acme");
    assert_refused(import(&t, &[entry], &[]), BAD_FOLDER);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn import_writes_nothing_into_a_linked_program_folder() {
    let (t, _) = fixture();
    let program = t.root.join("programs/hackerone/acme");
    let outside = t.tmp.join("outside-program");
    fs::rename(&program, &outside).unwrap();
    symlink(&outside, &program).unwrap();
    let before = tree_snapshot(&outside);
    let entry = json!({
        "kind": "program",
        "record": {"platform": "hackerone", "handle": "acme", "state": "open"},
        "files": {"notes.md": "new.md"},
    });
    assert_refused(import(&t, &[entry], &["--update"]), BAD_FOLDER);
    assert_eq!(tree_snapshot(&outside), before);
}

#[test]
fn import_refuses_a_record_of_a_linked_hunt_folder() {
    let (t, hunt) = fixture();
    let hunt_dir = t.root.join("hunts").join(&hunt);
    fs::rename(&hunt_dir, t.tmp.join("outside-hunt")).unwrap();
    symlink(t.tmp.join("outside-hunt"), &hunt_dir).unwrap();
    let (date, id) = hunt.split_at(10);
    let entry = json!({
        "kind": "hunt",
        "record": {"id": &id[1..], "date": date, "program": "hackerone/acme", "state": "open"},
    });
    assert_refused(import(&t, &[entry], &["--update"]), BAD_FOLDER);
}

#[test]
fn import_writes_nothing_for_a_finding_of_a_linked_hunt_folder() {
    let (t, hunt) = fixture();
    let hunt_dir = t.root.join("hunts").join(&hunt);
    fs::rename(&hunt_dir, t.tmp.join("outside-hunt")).unwrap();
    symlink(t.tmp.join("outside-hunt"), &hunt_dir).unwrap();
    let mut entry = finding_entry("second", &["NOTES.md"]);
    entry["record"]["hunt"] = json!(hunt);
    assert_refused(import(&t, &[entry], &[]), BAD_FOLDER);
    assert!(!t.root.join("findings/hackerone/acme/second").exists());
}

#[test]
fn import_writes_nothing_when_a_destination_parent_is_a_dangling_link() {
    let (t, _) = fixture();
    let scratch = finding_dir(&t).join(".scratch");
    fs::create_dir_all(&scratch).unwrap();
    symlink(t.tmp.join("not-there"), scratch.join("a")).unwrap();
    let notes = fs::read_to_string(finding_dir(&t).join("NOTES.md")).unwrap();
    assert_refused(
        import(
            &t,
            &[finding_entry("cache-poison", &["NOTES.md", ".scratch/a/x.md"])],
            &["--update"],
        ),
        "parent is not a directory",
    );
    assert_eq!(
        fs::read_to_string(finding_dir(&t).join("NOTES.md")).unwrap(),
        notes
    );
}

#[test]
fn import_writes_nothing_below_an_archive_folder_that_leads_out() {
    let (t, _) = fixture();
    let outside = outside_folder(&t);
    fs::create_dir_all(t.root.join("archive")).unwrap();
    symlink(&outside, t.root.join("archive/old")).unwrap();
    let entry = json!({"kind": "archive", "files": {"old/a/b/x.md": "new.md"}});
    assert_refused(
        import(&t, &[entry], &[]),
        "escapes the record directory",
    );
    assert!(!outside.join("a").exists());
}

#[test]
fn import_follows_a_link_that_stays_in_the_record_folder() {
    let (t, _) = fixture();
    let scratch = finding_dir(&t).join(".scratch");
    fs::create_dir_all(scratch.join("runs")).unwrap();
    symlink("runs", scratch.join("latest")).unwrap();
    let (code, out, err) = import(
        &t,
        &[finding_entry("cache-poison", &[".scratch/latest/new/x.md"])],
        &["--update"],
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(scratch.join("runs/new/x.md").is_file());
}

/// `.scratch/g` in the finding is a link to the finding's own `.git`.
fn link_into_git(t: &T) {
    let scratch = finding_dir(t).join(".scratch");
    fs::create_dir_all(&scratch).unwrap();
    symlink("../.git", scratch.join("g")).unwrap();
    assert!(finding_dir(t).join(".git/config").is_file());
}

const NOT_IN_GIT: &str = ".git and .gitignore are not allowed";

#[test]
fn import_writes_nothing_when_a_destination_leads_into_git() {
    let (t, _) = fixture();
    link_into_git(&t);
    let git = tree_snapshot(&finding_dir(&t).join(".git"));
    let notes = fs::read_to_string(finding_dir(&t).join("NOTES.md")).unwrap();
    assert_refused(
        import(
            &t,
            &[
                finding_entry("second", &["NOTES.md"]),
                finding_entry("cache-poison", &["NOTES.md", ".scratch/g/config"]),
            ],
            &["--update"],
        ),
        NOT_IN_GIT,
    );
    assert_eq!(tree_snapshot(&finding_dir(&t).join(".git")), git);
    assert_eq!(
        fs::read_to_string(finding_dir(&t).join("NOTES.md")).unwrap(),
        notes
    );
    assert!(!t.root.join("findings/hackerone/acme/second").exists());
}

#[test]
fn import_makes_no_new_file_below_git_through_a_link() {
    let (t, _) = fixture();
    link_into_git(&t);
    assert_refused(
        import(
            &t,
            &[finding_entry("cache-poison", &[".scratch/g/new/x.md"])],
            &["--update"],
        ),
        NOT_IN_GIT,
    );
    assert!(!finding_dir(&t).join(".git/new").exists());
}

#[test]
fn a_dry_run_refuses_a_destination_that_leads_into_git() {
    let (t, _) = fixture();
    link_into_git(&t);
    assert_refused(
        import(
            &t,
            &[finding_entry("cache-poison", &[".scratch/g/config"])],
            &["--update", "--dry-run"],
        ),
        NOT_IN_GIT,
    );
}

#[test]
fn import_refuses_a_destination_named_below_git() {
    let (t, _) = fixture();
    assert_refused(
        import(
            &t,
            &[finding_entry("cache-poison", &[".scratch/clone/.git/config"])],
            &["--update"],
        ),
        NOT_IN_GIT,
    );
    assert!(!finding_dir(&t).join(".scratch/clone").exists());
}

// ------------------------------------------- other commands that make folders

#[test]
fn new_records_are_not_made_below_a_linked_folder() {
    let (t, _) = fixture();
    let outside = t.tmp.join("outside-platform");
    fs::create_dir_all(&outside).unwrap();
    t.zb_ok(&["platform", "add", "bugcrowd", "--name", "Bugcrowd"]);
    symlink(&outside, t.root.join("programs/bugcrowd")).unwrap();
    assert_refused(t.run(&["program", "add", "bugcrowd/acme"]), BAD_FOLDER);
    let policies = t.tmp.join("policies");
    t.write_text(
        &policies.join("acme.json"),
        r#"{"data":{"team":{"handle":"acme"}}}"#,
    );
    let (code, out, err) = t.run(&[
        "import",
        "policies",
        policies.to_str().unwrap(),
        "--platform",
        "bugcrowd",
    ]);
    assert_ne!(code, 0, "{out}{err}");
    assert!(format!("{out}{err}").contains(BAD_FOLDER), "{out}{err}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn sync_setup_does_not_clone_below_a_linked_folder() {
    let (t, _) = fixture();
    let outside = t.tmp.join("outside-platform");
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, t.root.join("findings/bugcrowd")).unwrap();
    assert_refused(
        t.run(&[
            "finding",
            "sync-setup",
            "bugcrowd/acme/x",
            "--url",
            "http://127.0.0.1:9",
        ]),
        BAD_FOLDER,
    );
}

#[test]
fn hunt_add_does_not_make_a_folder_in_a_linked_tree_entry() {
    let (t, hunt) = fixture();
    let outside = t.tmp.join("outside-hunt");
    fs::create_dir_all(&outside).unwrap();
    let next = format!("{}-lane2", &hunt[..10]);
    symlink(&outside, t.root.join("hunts").join(next)).unwrap();
    assert_refused(
        t.run(&["hunt", "add", "lane2", "--program", "acme"]),
        BAD_FOLDER,
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}
