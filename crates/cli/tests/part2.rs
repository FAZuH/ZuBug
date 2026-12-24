mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

#[test]
fn test_import_shape_and_idempotency() {
    let t = T::new();
    t.init();
    let fixture = t.tmp.join("policies");
    write_policy_fixture(&t, &fixture);
    let out = t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    assert!(out.contains("acme.json: created"), "{}", out);
    assert!(out.contains("bravo.json: created"), "{}", out);
    let acme = t.root.join("programs/hackerone/acme");
    let record = t.read_json(&acme.join("program.json"));
    assert_eq!(record["state"], "open");
    assert_eq!(record["paid_90d"], 1500);
    assert_eq!(record["scope"].as_array().unwrap().len(), 2);
    assert_eq!(record["policy"]["source"], "import:acme.json");
    assert!(acme.join("policy.md").is_file());
    let bravo = t.root.join("programs/hackerone/bravo");
    assert!(t.read_json(&bravo.join("program.json"))["policy"].is_null());
    assert!(!bravo.join("policy.md").exists());
    let before = tree_snapshot(&t.root);
    let out = t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    assert!(out.contains("acme.json: unchanged"), "{}", out);
    assert!(out.contains("bravo.json: unchanged"), "{}", out);
    assert_eq!(tree_snapshot(&t.root), before);
}

#[test]
fn test_import_change_appends_event() {
    let t = T::new();
    t.init();
    let fixture = t.tmp.join("policies");
    write_policy_fixture(&t, &fixture);
    t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    let count = t.events_text("hackerone/acme").lines().count();
    let mut payload: Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("acme.json")).unwrap()).unwrap();
    payload["data"]["team"]["offers_bounties"] = json!(false);
    payload["data"]["team"]["formatted_bounties_paid_last_90_days"] = json!(2000);
    t.write_text(&fixture.join("acme.json"), &payload.to_string());
    let out = t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    assert!(out.contains("acme.json: updated"), "{}", out);
    assert_eq!(t.events_text("hackerone/acme").lines().count(), count + 1);
    let record = t.read_json(&t.root.join("programs/hackerone/acme/program.json"));
    assert_eq!(record["paid_90d"], 2000);
    // Scope rows carry a bounty:true row, so offers_bounties is derived
    // from the scope and the team flag's false does not stick.
    assert_eq!(record["offers_bounties"], true);
}

#[test]
fn test_import_rejects_null_team() {
    let t = T::new();
    t.init();
    let fixture = t.tmp.join("bad");
    fs::create_dir_all(&fixture).unwrap();
    t.write_text(
        &fixture.join("null.json"),
        &json!({"data": {"team": null}}).to_string(),
    );
    let (code, out, _err) = t.run(&["import", "policies", fixture.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(out.contains("no team object"), "{}", out);
}

#[test]
fn test_import_expands_home() {
    let t = T::new();
    t.init();
    let fixture = t.home.join("policies");
    fs::create_dir_all(&fixture).unwrap();
    let payload = json!({"team": {"handle": "acme", "submission_state": "open"}});
    t.write_text(&fixture.join("acme.json"), &payload.to_string());
    let out = t.zb_ok(&["import", "policies", "~/policies"]);
    assert!(out.contains("acme.json: created"), "{}", out);
}

#[test]
fn test_policy_token_is_not_a_doctor_error() {
    let t = T::new();
    t.init();
    let fixture = t.tmp.join("policies");
    fs::create_dir_all(&fixture).unwrap();
    let payload = json!({"team": {"handle": "acme", "submission_state": "open", "policy": format!("Example token: ghp_{}", "a".repeat(36))}});
    t.write_text(&fixture.join("acme.json"), &payload.to_string());
    t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    let (code, out, _err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    assert!(
        fs::read_to_string(t.root.join("programs/hackerone/acme/policy.md"))
            .unwrap()
            .contains("ghp_")
    );
}

fn setup_finding(t: &T) {
    t.init();
    t.program("hackerone/acme", &[]);
}

#[test]
fn test_finding_new_show_set_and_hunt_link() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    let out = t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/cache-poison",
        "--title",
        "Cache poisoning",
        "--hunt",
        "lane1",
    ]);
    let directory = t.root.join("findings/hackerone/acme/cache-poison");
    assert_eq!(Path::new(out.trim()), directory.as_path());
    let record = t.read_json(&directory);
    assert_eq!(record["state"], "provisional");
    let hunt_dir = first_hunt_dir(&t);
    assert_eq!(
        record["hunt"],
        hunt_dir.file_name().unwrap().to_string_lossy().to_string()
    );
    let hunt = t.read_json(&hunt_dir.join("hunt.json"));
    assert_eq!(hunt["findings"], json!(["hackerone/acme/cache-poison"]));
    assert!(!directory.join("FORM.md").exists());
    assert_eq!(
        fs::read_to_string(directory.join("NOTES.md")).unwrap(),
        "# Cache poisoning\n"
    );
    assert!(directory.join(".scratch").is_dir());
    assert!(t
        .zb_ok(&["finding", "show", "cache-poison"])
        .contains("Cache poisoning"));
    t.zb_ok(&["finding", "set", "cache-poison", "state=poc"]);
    let events_text = t.events_text("hackerone/acme");
    let events: Vec<Value> = events_text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(events.last().unwrap()["event"], "finding_set");
    assert_eq!(events.last().unwrap()["finding"], "cache-poison");
    assert_eq!(events.last().unwrap()["data"]["state_to"], "poc");
    let listed: Value =
        serde_json::from_str(&t.zb_ok(&["finding", "list", "--program", "acme", "--json"]))
            .unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
}

#[test]
fn test_finding_new_stamps_asset_from_hunt() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--hunt",
        "lane1",
    ]);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert_eq!(record["asset"], "org-alpha/sub-repo");
}

#[test]
fn test_finding_new_without_hunt_asset_records_null() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert!(record["asset"].is_null());
}

#[test]
fn test_finding_new_asset_flag_stamps_without_hunt() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert_eq!(record["asset"], "org-alpha/sub-repo");
}

#[test]
fn test_finding_new_asset_flag_conflicts_with_hunt_asset() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    let (code, _o, err) = t.run(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--hunt",
        "lane1",
        "--asset",
        "org-alpha/other",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("conflicts with hunt asset"), "{}", err);
}

fn wildcard_hunt(t: &T) {
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "scope=[{\"asset\":\"https://github.com/Org-Alpha/*\",\"bounty\":true,\"excluded_assets\":[\"https://github.com/org-alpha/excluded\"]},{\"asset\":\"https://github.com/Org-Alpha/unpaid\",\"bounty\":false}]",
    ]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "https://github.com/Org-Alpha/*",
    ]);
}

fn finding_new_on_wildcard_hunt(t: &T, asset: &str) -> (i32, String, String) {
    t.run(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--hunt",
        "lane1",
        "--asset",
        asset,
    ])
}

#[test]
fn test_finding_new_accepts_repo_covered_by_wildcard_hunt_asset() {
    let t = T::new();
    wildcard_hunt(&t);
    let (code, _out, err) = finding_new_on_wildcard_hunt(&t, "https://github.com/org-alpha/sample");
    assert_eq!(code, 0, "{}", err);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert_eq!(record["asset"], "https://github.com/org-alpha/sample");
}

#[test]
fn test_finding_new_refuses_repo_outside_wildcard_hunt_asset() {
    let t = T::new();
    wildcard_hunt(&t);
    let (code, _out, err) = finding_new_on_wildcard_hunt(&t, "https://github.com/other/sample");
    assert_ne!(code, 0);
    assert!(err.contains("conflicts with hunt asset"), "{}", err);
}

#[test]
fn test_finding_new_refuses_excluded_repo_under_wildcard_hunt_asset() {
    let t = T::new();
    wildcard_hunt(&t);
    let (code, _out, err) =
        finding_new_on_wildcard_hunt(&t, "https://github.com/org-alpha/excluded");
    assert_ne!(code, 0);
    assert!(err.contains("conflicts with hunt asset"), "{}", err);
}

#[test]
fn test_finding_new_refuses_repo_with_its_own_row_under_wildcard_hunt_asset() {
    let t = T::new();
    wildcard_hunt(&t);
    let (code, _out, err) = finding_new_on_wildcard_hunt(&t, "https://github.com/org-alpha/unpaid");
    assert_ne!(code, 0);
    assert!(err.contains("conflicts with hunt asset"), "{}", err);
}

#[test]
fn test_finding_legacy_finding_without_asset_still_validates() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let path = t.root.join("findings/hackerone/org-alpha/x");
    let mut record = t.read_json(&path);
    record.as_object_mut().unwrap().remove("asset");
    t.write_json(&path, &record);
    let (code, out, err) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(out.contains("doctor: 0 errors"), "{}", out);
}

#[test]
fn test_finding_hunt_set_asset_backfills_linked_findings() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "org-alpha"]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--hunt",
        "lane1",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/y",
        "--title",
        "Y",
        "--hunt",
        "lane1",
    ]);
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "scope=[{\"asset\": \"org-alpha/other\", \"bounty\": true}]",
    ]);
    t.zb_ok(&["finding", "set", "y", "asset=org-alpha/other"]);
    t.zb_ok(&["hunt", "set", "lane1", "asset=org-alpha/sub-repo"]);
    let x = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    let y = t.read_json(&t.root.join("findings/hackerone/org-alpha/y"));
    assert_eq!(x["asset"], "org-alpha/sub-repo");
    assert_eq!(y["asset"], "org-alpha/other");
}

#[test]
fn test_finding_hunt_link_cross_program_refused() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.program("hackerone/org-beta", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    t.zb_ok(&["finding", "new", "hackerone/org-beta/y", "--title", "Y"]);
    let (code, _o, err) = t.run(&["hunt", "link", "lane1", "y"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("belongs to program"), "{}", err);
    let record = t.read_json(&t.root.join("findings/hackerone/org-beta/y"));
    assert!(record["asset"].is_null());
    assert!(record["hunt"].is_null());
    let hunt = t.read_json(&first_hunt_dir(&t).join("hunt.json"));
    assert_eq!(hunt["findings"], json!([]));
}

#[test]
fn test_finding_hunt_set_reports_dangling_finding_ref() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "org-alpha"]);
    let hunt_dir = first_hunt_dir(&t);
    let mut hunt = t.read_json(&hunt_dir.join("hunt.json"));
    hunt["findings"] = json!(["hackerone/org-alpha/ghost"]);
    t.write_json(&hunt_dir.join("hunt.json"), &hunt);
    let (code, _o, err) = t.run(&["hunt", "set", "lane1", "asset=org-alpha/sub-repo"]);
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("dangling"), "{}", err);
}

#[test]
fn test_finding_set_rejects_cross_program_hunt() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.program("hackerone/org-beta", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "org-beta"]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let (code, _o, err) = t.run(&["finding", "set", "x", "hunt=lane1"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("belongs to program"), "{}", err);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert!(record["hunt"].is_null());
}

#[test]
fn test_finding_set_asset_requires_scope_row() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let (code, _o, err) = t.run(&["finding", "set", "x", "asset=org-alpha/sub-repo"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("not in scope"), "{}", err);
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "scope=[{\"asset\": \"org-alpha/sub-repo\", \"bounty\": false}]",
    ]);
    t.zb_ok(&["finding", "set", "x", "asset=org-alpha/sub-repo"]);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert_eq!(record["asset"], "org-alpha/sub-repo");
}

#[test]
fn test_finding_hunt_link_stamps_already_linked_finding() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "scope=[{\"asset\": \"org-alpha/other\", \"bounty\": true}]",
    ]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    let hunt_name = first_hunt_dir(&t)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/y", "--title", "Y"]);
    t.zb_ok(&["finding", "set", "y", "asset=org-alpha/other"]);
    for slug in ["x", "y"] {
        let path = t
            .root
            .join(format!("findings/hackerone/org-alpha/{}", slug));
        let mut record = t.read_json(&path);
        record["hunt"] = json!(hunt_name);
        t.write_json(&path, &record);
    }
    t.zb_ok(&["hunt", "link", "lane1", "x"]);
    t.zb_ok(&["hunt", "link", "lane1", "y"]);
    let x = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    let y = t.read_json(&t.root.join("findings/hackerone/org-alpha/y"));
    assert_eq!(x["asset"], "org-alpha/sub-repo");
    assert_eq!(y["asset"], "org-alpha/other");
}

#[test]
fn test_finding_hunt_link_same_program_stamps() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    t.zb_ok(&["hunt", "link", "lane1", "x"]);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert_eq!(record["asset"], "org-alpha/sub-repo");
}

#[test]
fn test_finding_hunt_set_wrong_hunt_linkage_does_not_stamp() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["hunt", "add", "h1", "--program", "org-alpha"]);
    t.zb_ok(&["hunt", "add", "h2", "--program", "org-alpha"]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--hunt",
        "h1",
    ]);
    let h2_dir = hunt_dir_glob(&t, "-h2");
    let mut h2 = t.read_json(&h2_dir.join("hunt.json"));
    h2["findings"] = json!(["hackerone/org-alpha/x"]);
    t.write_json(&h2_dir.join("hunt.json"), &h2);
    let (code, _o, err) = t.run(&["hunt", "set", "h2", "asset=org-alpha/sub-repo"]);
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("warning"), "{}", err);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert!(record["asset"].is_null());
}

#[test]
fn test_finding_new_cross_program_hunt_refused() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.program("hackerone/org-beta", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-beta",
        "--asset",
        "org-beta/sub-repo",
    ]);
    let (code, _o, err) = t.run(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--hunt",
        "lane1",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("belongs to program"), "{}", err);
    assert!(!t.root.join("findings/hackerone/org-alpha/x").exists());
}

#[test]
fn test_finding_hunt_set_rejects_clearing_asset() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    for value in ["asset=null", "asset="] {
        let (code, _o, err) = t.run(&["hunt", "set", "lane1", value]);
        assert_eq!(code, 1, "{}", err);
        assert!(err.contains("cannot clear"), "{}", err);
    }
    let hunt = t.read_json(&first_hunt_dir(&t).join("hunt.json"));
    assert_eq!(hunt["asset"], "org-alpha/sub-repo");
}

#[test]
fn test_finding_new_refuses_unknown_program() {
    let t = T::new();
    t.init();
    let (code, _o, err) = t.run(&["finding", "new", "ghost/prog/x", "--title", "X"]);
    assert_eq!(code, 1);
    assert!(err.contains("program not found"), "{}", err);
}

#[test]
fn test_finding_set_refuses_program_change() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let (code, _o, err) = t.run(&["finding", "set", "x", "program=hackerone/other"]);
    assert_eq!(code, 1);
    assert!(err.contains("cannot change finding 'program'"), "{}", err);
}

#[test]
fn test_finding_link_moves_finding_between_hunts() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["hunt", "add", "h1", "--program", "acme"]);
    t.zb_ok(&["hunt", "add", "h2", "--program", "acme"]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.zb_ok(&["hunt", "link", "h1", "x"]);
    t.zb_ok(&["hunt", "link", "h2", "x"]);
    let h1_dir = hunt_dir_glob(&t, "-h1");
    let h2_dir = hunt_dir_glob(&t, "-h2");
    assert_eq!(
        t.read_json(&h1_dir.join("hunt.json"))["findings"],
        json!([])
    );
    assert_eq!(
        t.read_json(&h2_dir.join("hunt.json"))["findings"],
        json!(["hackerone/acme/x"])
    );
    let finding = t.read_json(&t.root.join("findings/hackerone/acme/x"));
    assert_eq!(
        finding["hunt"],
        h2_dir.file_name().unwrap().to_string_lossy().to_string()
    );
}

#[test]
fn test_finding_hunt_link_updates_both_sides() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    t.zb_ok(&["hunt", "link", "lane1", "x"]);
    let hunt_dir = first_hunt_dir(&t);
    let hunt = t.read_json(&hunt_dir.join("hunt.json"));
    assert_eq!(hunt["findings"], json!(["hackerone/acme/x"]));
    let finding = t.read_json(&t.root.join("findings/hackerone/acme/x"));
    assert_eq!(
        finding["hunt"],
        hunt_dir.file_name().unwrap().to_string_lossy().to_string()
    );
}

fn git_status(directory: &Path) -> Vec<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines: Vec<String> = text.lines().map(|l| l[3..].to_string()).collect();
    lines.sort();
    lines
}

#[test]
fn test_finding_git_new_tracks_only_user_facing_files() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    assert!(directory.join(".git").is_dir());
    assert_eq!(
        fs::read_to_string(directory.join(".gitignore")).unwrap(),
        "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n"
    );
    t.write_text(
        &directory.join("FORM.md"),
        "---\ntitle: X\n---\n## Summary\n",
    );
    fs::create_dir_all(directory.join(".scratch/video-v1")).unwrap();
    fs::write(directory.join(".scratch/video-v1/final.mp4"), b"video").unwrap();
    t.write_text(&directory.join(".scratch/REPORT.md"), "report\n");
    symlink(".scratch/video-v1/final.mp4", directory.join("POC.mp4")).unwrap();
    assert_eq!(
        git_status(&directory),
        vec![
            ".gitignore".to_string(),
            "FORM.md".to_string(),
            "NOTES.md".to_string(),
            "POC.mp4".to_string()
        ]
    );
}

#[test]
fn test_finding_git_init_backfills_and_is_idempotent() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    force_rmtree(&directory.join(".git"));
    fs::remove_file(directory.join(".gitignore")).unwrap();
    let out = t.zb_ok(&["finding", "git-init", "x"]);
    assert!(out.contains("initialized git repo"), "{}", out);
    assert!(out.contains("wrote .gitignore"), "{}", out);
    assert!(directory.join(".git").is_dir());
    let out = t.zb_ok(&["finding", "git-init", "hackerone/acme/x"]);
    assert_eq!(out.trim(), "already initialized");
}

#[test]
fn test_finding_git_init_migrates_a_custom_gitignore() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let ignore = t.root.join("findings/hackerone/acme/x/.gitignore");
    t.write_text(&ignore, "*.mp4\n");
    let (code, out, err) = t.run(&["finding", "git-init", "x"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("updated .gitignore"), "{}", out);
    assert_eq!(
        fs::read_to_string(&ignore).unwrap(),
        "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n"
    );
}

#[test]
fn test_finding_new_without_git_still_creates_the_finding() {
    let t = T::new();
    setup_finding(&t);
    let empty = t.tmp.join("no-bin");
    fs::create_dir_all(&empty).unwrap();
    let empty_s = empty.display().to_string();
    let (code, out, err) = t.run_env(
        &["finding", "new", "hackerone/acme/x", "--title", "X"],
        &[("PATH", empty_s.as_str())],
    );
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("git is not installed"), "{}", err);
    assert!(
        err.contains("zb finding git-init hackerone/acme/x"),
        "{}",
        err
    );
    let directory = PathBuf::from(out.trim());
    assert!(t.record_exists(&directory));
    assert!(!directory.join(".git").exists());
}

#[test]
fn test_finding_git_init_without_git_fails_with_a_message() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let directory = t.root.join("findings/hackerone/acme/x");
    force_rmtree(&directory.join(".git"));
    let empty = t.tmp.join("no-bin-init");
    fs::create_dir_all(&empty).unwrap();
    let empty_s = empty.display().to_string();
    let (code, _o, err) = t.run_env(&["finding", "git-init", "x"], &[("PATH", empty_s.as_str())]);
    assert_ne!(code, 0);
    assert!(err.contains("git"), "{}", err);
    assert!(!err.contains("Traceback"));
    assert!(!directory.join(".git").exists());
}

#[test]
fn test_finding_doctor_accepts_git_entries() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let (_code, out, _err) = t.run(&["doctor"]);
    assert!(!out.contains("unexpected entry"), "{}", out);
}

#[test]
fn test_ledger_add_and_search() {
    let t = T::new();
    t.init();
    t.zb_ok(&[
        "ledger",
        "add",
        "--target",
        "acme/api",
        "--verdict",
        "rejected",
        "--component",
        "cache",
        "--reason",
        "Duplicate of known report",
    ]);
    t.zb_ok(&[
        "ledger",
        "add",
        "--target",
        "bravo/web",
        "--verdict",
        "finding",
        "--json",
        "{\"cwe\": \"CWE-79\", \"impact\": \"XSS\"}",
    ]);
    let lines = t.ledger_text();
    assert_eq!(lines.lines().count(), 2);
    let first: Value = serde_json::from_str(lines.lines().next().unwrap()).unwrap();
    assert_eq!(first["verdict"], "rejected");
    let matches = t.zb_ok(&["ledger", "search", "DUPLICATE"]);
    assert!(matches.contains("acme/api"), "{}", matches);
    assert!(!matches.contains("bravo/web"), "{}", matches);
    assert!(t
        .zb_ok(&["ledger", "search", "79", "--field", "cwe"])
        .contains("bravo/web"));
    assert_eq!(
        t.zb_ok(&["ledger", "search", "79", "--field", "target"])
            .trim(),
        ""
    );
    let payload: Value =
        serde_json::from_str(&t.zb_ok(&["ledger", "search", "xss", "--json"])).unwrap();
    assert_eq!(payload.as_array().unwrap().len(), 1);
    assert_eq!(payload[0]["cwe"], "CWE-79");
}

#[test]
fn test_ledger_add_returns_created_entry() {
    let t = T::new();
    t.init();
    let out = t.zb_ok(&[
        "ledger",
        "add",
        "--target",
        "acme/api",
        "--verdict",
        "provisional",
        "--json",
        "{\"cwe\": \"CWE-79\"}",
    ]);
    let created: Value = serde_json::from_str(out.trim())
        .unwrap_or_else(|e| panic!("ledger add stdout is not JSON ({e}): {out:?}"));
    let id = created["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("missing integer id: {created}"));
    assert!(id >= 1, "{}", created);
    let ts = created["ts"].as_str().expect("ts string");
    assert!(ts.ends_with('Z'), "{}", created);
    assert_eq!(created["record"]["ts"], created["ts"]);
    assert_eq!(created["record"]["target"], "acme/api");
    assert_eq!(created["record"]["verdict"], "provisional");
    assert_eq!(created["record"]["cwe"], "CWE-79");
    // The id reads the entry back through the store read path.
    let store = zb_core::store::Store::new(t.root.clone());
    let stored = store.read_ledger_entry(id).unwrap();
    assert_eq!(stored, Some(created["record"].clone()));
    assert_eq!(
        store.read_ledger().unwrap(),
        vec![created["record"].clone()]
    );
    // Empty record payload still succeeds and reports the base record.
    let out = t.zb_ok(&[
        "ledger",
        "add",
        "--target",
        "bravo/web",
        "--verdict",
        "rejected",
        "--json",
        "{}",
    ]);
    let second: Value = serde_json::from_str(out.trim()).expect("second add JSON");
    let second_id = second["id"].as_i64().expect("second id");
    assert_eq!(second_id, id + 1);
    assert_eq!(second["record"]["target"], "bravo/web");
    // Each id reads back its own row (an impl returning row 1 for any id fails here).
    assert_eq!(
        store.read_ledger_entry(second_id).unwrap(),
        Some(second["record"].clone())
    );
    assert_eq!(store.read_ledger_entry(9_999).unwrap(), None);
    // Error cases are unchanged: bad verdict and missing required values fail
    // without writing a row.
    let (code, _out, err) = t.run(&[
        "ledger",
        "add",
        "--target",
        "acme/api",
        "--verdict",
        "bogus",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("bad enum for verdict"), "{}", err);
    let (code, _out, _err) = t.run(&["ledger", "add", "--target", "acme/api"]);
    assert_ne!(code, 0);
    assert_eq!(store.read_ledger().unwrap().len(), 2);
}

#[test]
fn test_ledger_id_is_row_id_not_file_ordinal() {
    let t = T::new();
    t.init();
    let first: Value = serde_json::from_str(
        t.zb_ok(&[
            "ledger",
            "add",
            "--target",
            "acme/api",
            "--verdict",
            "rejected",
        ])
        .trim(),
    )
    .expect("first add JSON");
    let second: Value = serde_json::from_str(
        t.zb_ok(&[
            "ledger",
            "add",
            "--target",
            "bravo/web",
            "--verdict",
            "finding",
        ])
        .trim(),
    )
    .expect("second add JSON");
    let first_id = first["id"].as_i64().expect("first id");
    let second_id = second["id"].as_i64().expect("second id");
    assert_eq!(second_id, first_id + 1);
    // A gap appears when rows are removed (import --update duplicates,
    // test resets): the surviving row's file ordinal is 1, its id is 2.
    t.db()
        .execute("DELETE FROM ledger WHERE seq = ?1", [first_id])
        .unwrap();
    let store = zb_core::store::Store::new(t.root.clone());
    assert_eq!(store.read_ledger_entry(first_id).unwrap(), None);
    assert_eq!(
        store.read_ledger_entry(second_id).unwrap(),
        Some(second["record"].clone())
    );
    let hits = findings_hits(&t, &["bravo", "--findings", "--json"]);
    let hit = hits
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["kind"] == "ledger")
        .expect("ledger hit");
    assert_eq!(hit["ref"], "ledger.jsonl:1");
    assert_ne!(hit["ref"], format!("ledger.jsonl:{}", second_id));
}

fn prior_work_store(t: &T) {
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "ledger",
        "add",
        "--target",
        "acme/api",
        "--verdict",
        "rejected",
        "--reason",
        "needle in ledger reason",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "needle title bug",
    ]);
    t.zb_ok(&[
        "finding",
        "set",
        "hackerone/org-alpha/x",
        "fingerprint=needle-fp-1",
    ]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "org-alpha"]);
    t.zb_ok(&["hunt", "set", "lane1", "summary=needle hunt summary"]);
}

fn findings_hits(t: &T, args: &[&str]) -> Value {
    let mut full: Vec<&str> = vec!["ledger", "search"];
    full.extend(args.iter().copied());
    let out = t.zb_ok(&full);
    serde_json::from_str(&out).unwrap()
}

fn hit_by_kind<'a>(payload: &'a [Value], kind: &str) -> &'a Value {
    payload
        .iter()
        .find(|h| h["kind"] == kind)
        .unwrap_or_else(|| panic!("no {} hit in {:?}", kind, payload))
}

#[test]
fn test_ledger_search_findings_hits_all_kinds() {
    let t = T::new();
    prior_work_store(&t);
    let payload = findings_hits(&t, &["needle", "--findings", "--json"]);
    let hits = payload.as_array().unwrap();
    assert_eq!(hits.len(), 3, "{:?}", payload);
    let ledger = hit_by_kind(hits, "ledger");
    assert_eq!(ledger["record"]["target"], "acme/api");
    assert!(ledger["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f == "reason"));
    let finding = hit_by_kind(hits, "finding");
    assert_eq!(finding["ref"], "hackerone/org-alpha/x");
    assert_eq!(finding["fields"], json!(["title", "fingerprint"]));
    assert_eq!(finding["record"]["fingerprint"], "needle-fp-1");
    let hunt = hit_by_kind(hits, "hunt");
    assert!(
        hunt["ref"].as_str().unwrap().ends_with("lane1"),
        "{:?}",
        hunt
    );
    assert_eq!(hunt["fields"], json!(["summary"]));
    assert_eq!(hunt["record"]["summary"], "needle hunt summary");
    // --field restricts findings-mode matching to that field.
    let narrowed = findings_hits(
        &t,
        &["needle", "--findings", "--field", "fingerprint", "--json"],
    );
    let narrowed = narrowed.as_array().unwrap().clone();
    assert_eq!(narrowed.len(), 1, "{:?}", narrowed);
    assert_eq!(narrowed[0]["kind"], "finding");
    assert_eq!(narrowed[0]["fields"], json!(["fingerprint"]));
}

#[test]
fn test_ledger_search_findings_skips_scratch_and_binary() {
    let t = T::new();
    prior_work_store(&t);
    let scratch = t.root.join(".scratch");
    fs::create_dir_all(&scratch).unwrap();
    t.write_text(&scratch.join("noise.txt"), "needle in scratch noise\n");
    let finding_dir = t.root.join("findings/hackerone/org-alpha/x");
    let record = t.read_json(&finding_dir);
    t.write_json(&finding_dir.join(".scratch/finding.json"), &record);
    fs::write(finding_dir.join("blob.bin"), b"\xffneedle\xfe binary").unwrap();
    let (code, out, err) = t.run(&["ledger", "search", "needle", "--findings", "--json"]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    let hits = payload.as_array().unwrap();
    assert_eq!(
        hits.len(),
        3,
        "scratch/binary noise must not hit: {:?}",
        payload
    );
    let text = serde_json::to_string(&payload).unwrap();
    assert!(!text.contains(".scratch"), "{}", text);
    assert!(!text.contains("blob.bin"), "{}", text);
}

#[test]
fn test_ledger_search_findings_empty_store_is_clean() {
    let t = T::new();
    t.init();
    let payload = findings_hits(&t, &["needle", "--findings", "--json"]);
    assert_eq!(payload, json!([]));
    let out = t.zb_ok(&["ledger", "search", "needle", "--findings"]);
    assert_eq!(out.trim(), "");
}

#[test]
fn test_ledger_search_findings_is_case_insensitive() {
    let t = T::new();
    prior_work_store(&t);
    let payload = findings_hits(&t, &["NEEDLE", "--findings", "--json"]);
    assert_eq!(payload.as_array().unwrap().len(), 3, "{:?}", payload);
}

#[test]
fn test_ledger_search_findings_oversize_record_skipped_with_note() {
    let t = T::new();
    prior_work_store(&t);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/big",
        "--title",
        "needle oversize title",
    ]);
    let big_path = t.root.join("findings/hackerone/org-alpha/big");
    let mut record = t.read_json(&big_path);
    record["pad"] = json!("a".repeat(2 * 1024 * 1024));
    t.write_record(&big_path, &record);
    let (code, out, err) = t.run(&["ledger", "search", "needle", "--findings", "--json"]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    let hits = payload.as_array().unwrap();
    assert_eq!(
        hits.len(),
        3,
        "oversize finding must be skipped: {:?}",
        payload
    );
    assert!(!out.contains("needle oversize title"), "{}", out);
    assert!(err.contains("skipped 1 record(s)"), "stderr note: {}", err);
    assert_eq!(err.matches("skipped").count(), 1, "one note line: {}", err);
}

#[test]
fn test_ledger_search_findings_unparseable_record_counted_in_note() {
    let t = T::new();
    prior_work_store(&t);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/broken",
        "--title",
        "needle broken title",
    ]);
    let broken_path = t.root.join("findings/hackerone/org-alpha/broken");
    t.write_record_text(&broken_path, "{not json needle");
    let (code, out, err) = t.run(&["ledger", "search", "needle", "--findings", "--json"]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload.as_array().unwrap().len(), 3, "{:?}", payload);
    assert!(err.contains("skipped 1 record(s)"), "stderr note: {}", err);
}

#[test]
fn test_ledger_search_findings_matches_uppercase_values() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/up",
        "--title",
        "UPPERCASE NEEDLE TITLE",
    ]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "org-alpha"]);
    t.zb_ok(&["hunt", "set", "lane1", "summary=NEEDLE HUNT SUMMARY"]);
    let payload = findings_hits(&t, &["needle", "--findings", "--json"]);
    let hits = payload.as_array().unwrap();
    assert_eq!(hits.len(), 2, "{:?}", payload);
    assert_eq!(hit_by_kind(hits, "finding")["fields"], json!(["title"]));
    assert_eq!(hit_by_kind(hits, "hunt")["fields"], json!(["summary"]));
}

#[test]
fn test_ledger_search_default_unchanged_without_findings() {
    let t = T::new();
    prior_work_store(&t);
    let payload = findings_hits(&t, &["needle", "--json"]);
    let rows = payload.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{:?}", payload);
    assert_eq!(rows[0]["target"], "acme/api");
    assert!(rows[0].get("kind").is_none(), "{:?}", rows[0]);
    let text = t.zb_ok(&["ledger", "search", "needle"]);
    assert!(text.contains("acme/api"), "{}", text);
    assert!(!text.contains("needle hunt summary"), "{}", text);
    assert!(!text.contains("needle title bug"), "{}", text);
}

#[test]
fn test_ledger_verdict_enum_accepts_every_documented_verdict() {
    let t = T::new();
    t.init();
    for verdict in [
        "finding",
        "rejected",
        "duplicate",
        "provisional",
        "partial",
        "escalated",
        "not_escalated",
    ] {
        let target = format!("acme/{}", verdict);
        let created: Value = serde_json::from_str(
            t.zb_ok(&["ledger", "add", "--target", &target, "--verdict", verdict])
                .trim(),
        )
        .unwrap_or_else(|e| panic!("{} add is not JSON ({e})", verdict));
        assert_eq!(created["record"]["verdict"], verdict);
        let hits: Value = serde_json::from_str(
            &t.zb_ok(&["ledger", "search", verdict, "--field", "verdict", "--json"]),
        )
        .unwrap();
        let hits = hits.as_array().unwrap();
        assert_eq!(hits.len(), 1, "{}: {}", verdict, Value::Array(hits.clone()));
        assert_eq!(hits[0]["target"], target);
    }
    assert_eq!(t.ledger_len(), 7);
}

#[test]
fn test_ledger_bad_verdict_lists_allowed_set_and_writes_no_row() {
    let t = T::new();
    t.init();
    let store = zb_core::store::Store::new(t.root.clone());
    let (code, _o, err) = t.run(&["ledger", "add", "--target", "x", "--verdict", "nope"]);
    assert_eq!(code, 1);
    assert!(err.contains("bad enum"), "{}", err);
    for allowed in [
        "finding",
        "rejected",
        "duplicate",
        "provisional",
        "partial",
        "escalated",
        "not_escalated",
    ] {
        assert!(err.contains(allowed), "{} missing from {}", allowed, err);
    }
    assert_eq!(store.read_ledger().unwrap().len(), 0);
}
