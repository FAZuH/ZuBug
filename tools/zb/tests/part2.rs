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
    let events = t.root.join("programs/hackerone/acme/events.jsonl");
    let count = fs::read_to_string(&events).unwrap().lines().count();
    let mut payload: Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("acme.json")).unwrap()).unwrap();
    payload["data"]["team"]["offers_bounties"] = json!(false);
    t.write_text(&fixture.join("acme.json"), &payload.to_string());
    let out = t.zb_ok(&["import", "policies", fixture.to_str().unwrap()]);
    assert!(out.contains("acme.json: updated"), "{}", out);
    assert_eq!(
        fs::read_to_string(&events).unwrap().lines().count(),
        count + 1
    );
    let record = t.read_json(&t.root.join("programs/hackerone/acme/program.json"));
    assert_eq!(record["offers_bounties"], false);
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
    let record = t.read_json(&directory.join("finding.json"));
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
    let events_text =
        fs::read_to_string(t.root.join("programs/hackerone/acme/events.jsonl")).unwrap();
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
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
    assert_eq!(record["asset"], "org-alpha/sub-repo");
}

#[test]
fn test_finding_new_without_hunt_asset_records_null() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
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
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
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

#[test]
fn test_finding_legacy_finding_without_asset_still_validates() {
    let t = T::new();
    t.init();
    t.program("hackerone/org-alpha", &[]);
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let path = t.root.join("findings/hackerone/org-alpha/x/finding.json");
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
    let x = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
    let y = t.read_json(&t.root.join("findings/hackerone/org-alpha/y/finding.json"));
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
    let record = t.read_json(&t.root.join("findings/hackerone/org-beta/y/finding.json"));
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
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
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
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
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
        let path = t.root.join(format!(
            "findings/hackerone/org-alpha/{}/finding.json",
            slug
        ));
        let mut record = t.read_json(&path);
        record["hunt"] = json!(hunt_name);
        t.write_json(&path, &record);
    }
    t.zb_ok(&["hunt", "link", "lane1", "x"]);
    t.zb_ok(&["hunt", "link", "lane1", "y"]);
    let x = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
    let y = t.read_json(&t.root.join("findings/hackerone/org-alpha/y/finding.json"));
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
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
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
    let record = t.read_json(&t.root.join("findings/hackerone/org-alpha/x/finding.json"));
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
    let finding = t.read_json(&t.root.join("findings/hackerone/acme/x/finding.json"));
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
    let finding = t.read_json(&t.root.join("findings/hackerone/acme/x/finding.json"));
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
fn test_finding_git_init_keeps_a_custom_gitignore() {
    let t = T::new();
    setup_finding(&t);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "X"]);
    let ignore = t.root.join("findings/hackerone/acme/x/.gitignore");
    t.write_text(&ignore, "*.mp4\n");
    let (code, _o, err) = t.run(&["finding", "git-init", "x"]);
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("differs from the zb whitelist"), "{}", err);
    assert_eq!(fs::read_to_string(&ignore).unwrap(), "*.mp4\n");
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
    assert!(directory.join("finding.json").is_file());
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
    let lines = fs::read_to_string(t.root.join("ledger.jsonl")).unwrap();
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
fn test_ledger_bad_verdict_is_rejected() {
    let t = T::new();
    t.init();
    let (code, _o, err) = t.run(&["ledger", "add", "--target", "x", "--verdict", "nope"]);
    assert_eq!(code, 1);
    assert!(err.contains("bad enum"), "{}", err);
}
