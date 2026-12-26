mod common;
use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

use common::*;
use serde_json::json;
use serde_json::Value;

fn make_src(t: &T) -> PathBuf {
    let src = t.tmp.join("src");
    t.write_text(&src.join("acme/policy.md"), "# Acme policy\n");
    t.write_text(&src.join("acme/FORM.md"), "form text\n");
    t.write_text(&src.join("acme/NOTES.md"), "# Notes\n");
    t.write_text(&src.join("acme/poc.txt"), "poc output\n");
    t.write_text(&src.join("acme/old-report.md"), "old report\n");
    src
}

fn legacy(path: &str, state: Option<&str>) -> Value {
    json!({"path": path, "state": state, "date_source": "written", "batch": null, "notes": null})
}

fn entries() -> Vec<Value> {
    vec![
        json!({"kind": "platform", "record": {"id": "hackerone", "name": "HackerOne"}}),
        json!({"kind": "vendor", "record": {"id": "acme", "name": "Acme", "domains": ["acme.com"], "programs": ["hackerone/acme"]}}),
        json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "name": "Acme", "vendor": "acme", "state": "open", "legacy": legacy("h1/acme", Some("open"))}, "events": [{"ts": "2025-01-01T00:00:00Z", "event": "import"}], "files": {"policy.md": "acme/policy.md"}}),
        json!({"kind": "hunt", "record": {"id": "lane1", "date": "2025-01-02", "program": "hackerone/acme", "state": "closed-positive", "started": "2025-01-02", "closed": "2025-01-03T10:00:00Z", "legacy": legacy("h1/acme/hunts/lane1", Some("closed-positive"))}}),
        json!({"kind": "finding", "record": {"id": "cache-poison", "program": "hackerone/acme", "title": "Cache poisoning", "state": "verified", "hunt": "lane1", "legacy": legacy("h1/acme/findings/cache-poison", Some("verified"))}, "files": {"FORM.md": "acme/FORM.md", "NOTES.md": "acme/NOTES.md", ".scratch/poc.txt": "acme/poc.txt"}}),
        json!({"kind": "ledger", "record": {"ts": "2025-01-04T00:00:00Z", "target": "acme/api", "verdict": "finding", "fingerprint": "TGT|COMP", "ref": "hackerone/acme/cache-poison"}}),
        json!({"kind": "archive", "files": {"old/report.md": "acme/old-report.md"}}),
    ]
}

fn write_lines(t: &T, entries: &[Value]) -> PathBuf {
    let path = t.tmp.join("records.jsonl");
    let text = entries
        .iter()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    t.write_text(&path, &text);
    path
}

fn import_records(t: &T, entries: &[Value], extra: &[&str]) -> (i32, String, String) {
    let path = write_lines(t, entries);
    let mut args: Vec<&str> = vec!["import", "records", path.to_str().unwrap()];
    args.extend(extra);
    t.run(&args)
}

#[test]
fn test_import_records_cross_program_hunt_drops_stamped_asset() {
    let t = T::new();
    t.init();
    let entries = vec![
        json!({"kind": "platform", "record": {"id": "hackerone", "name": "HackerOne"}}),
        json!({"kind": "program", "record": {"platform": "hackerone", "handle": "org-alpha", "state": "open"}}),
        json!({"kind": "program", "record": {"platform": "hackerone", "handle": "org-beta", "state": "open"}}),
        json!({"kind": "hunt", "record": {"id": "lane1", "date": "2025-01-02", "program": "hackerone/org-beta", "asset": "org-beta/sub-repo", "state": "open"}}),
        json!({"kind": "finding", "record": {"id": "x", "program": "hackerone/org-alpha", "title": "X", "state": "provisional", "hunt": "lane1", "asset": "org-beta/sub-repo"}}),
    ];
    let (code, out, err) = import_records(&t, &entries, &["--json"]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    let warnings: Vec<String> = payload["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap().to_string())
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains("asset dropped")),
        "{:?}",
        payload
    );
    let finding = t.read_json(&t.root.join("findings/hackerone/org-alpha/x"));
    assert!(finding["asset"].is_null());
}

#[test]
fn test_import_records_happy_path_every_kind_with_files() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    let src_s = src.display().to_string();
    let (code, out, err) = import_records(&t, &entries(), &["--src-root", &src_s]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("program: 1 created"), "{}", out);
    assert!(out.contains("files: 5 copied"), "{}", out);
    assert!(out.contains("events: 2 appended"), "{}", out);
    assert!(t.record_exists(&t.root.join("platforms/hackerone.json")));
    assert!(t.record_exists(&t.root.join("vendors/acme.json")));
    let program_dir = t.root.join("programs/hackerone/acme");
    assert!(program_dir.join("policy.md").is_file());
    let events_text = t.events_text("hackerone/acme");
    let names: Vec<String> = events_text
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["event"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(
        names,
        vec!["import".to_string(), "finding_set".to_string()],
        "import creates a finding_set creation event for the imported finding"
    );
    let creation: Value = serde_json::from_str(
        events_text
            .lines()
            .find(|line| line.contains("\"finding_set\""))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(creation["finding"], json!("cache-poison"));
    assert_eq!(creation["data"]["state_from"], Value::Null);
    assert_eq!(creation["data"]["state_to"], json!("verified"));
    let hunt = t.read_json(&t.root.join("hunts/2025-01-02-lane1/hunt.json"));
    assert_eq!(hunt["findings"], json!(["hackerone/acme/cache-poison"]));
    let finding_dir = t.root.join("findings/hackerone/acme/cache-poison");
    let finding = t.read_json(&finding_dir);
    assert_eq!(finding["hunt"], "2025-01-02-lane1");
    assert_eq!(
        fs::read_to_string(finding_dir.join("FORM.md")).unwrap(),
        "form text\n"
    );
    assert_eq!(
        fs::read_to_string(finding_dir.join(".scratch/poc.txt")).unwrap(),
        "poc output\n"
    );
    assert_eq!(
        fs::metadata(finding_dir.join("FORM.md"))
            .unwrap()
            .mtime_nsec(),
        fs::metadata(src.join("acme/FORM.md")).unwrap().mtime_nsec()
    );
    assert_eq!(
        fs::read_to_string(t.root.join("archive/old/report.md")).unwrap(),
        "old report\n"
    );
    assert_eq!(t.ledger_text().lines().count(), 1);
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.contains("doctor: 0 errors"), "{}", out);
}

#[test]
fn test_import_records_rerun_is_unchanged() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    let src_s = src.display().to_string();
    import_records(&t, &entries(), &["--src-root", &src_s]);
    let before = tree_snapshot(&t.root);
    let (code, out, err) = import_records(&t, &entries(), &["--src-root", &src_s]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("0 created"), "{}", out);
    assert!(out.contains("files: 0 copied"), "{}", out);
    assert!(out.contains("events: 0 appended, 1 unchanged"), "{}", out);
    assert_eq!(tree_snapshot(&t.root), before);
}

#[test]
fn test_import_records_dry_run_writes_nothing() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    let src_s = src.display().to_string();
    let before = tree_snapshot(&t.root);
    let (code, out, err) = import_records(&t, &entries(), &["--src-root", &src_s, "--dry-run"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("program: 1 created"), "{}", out);
    assert!(out.contains("dry run: nothing written"), "{}", out);
    assert_eq!(tree_snapshot(&t.root), before);
}

#[test]
fn test_import_records_invalid_lines_abort_with_all_errors_and_no_writes() {
    let t = T::new();
    t.init();
    let before = tree_snapshot(&t.root);
    let entries = vec![
        json!({"kind": "platform", "record": {"id": "hackerone", "name": "HackerOne"}}),
        json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme"}}),
        json!({"kind": "hunt", "record": {"id": "lane1", "date": "2025-01-02", "state": "bogus"}}),
        json!({"kind": "nope", "record": {}}),
    ];
    let (code, _o, err) = import_records(&t, &entries, &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(
        err.contains("line 2: program: missing required key 'state'"),
        "{}",
        err
    );
    assert!(err.contains("line 3: hunt: bad enum for state"), "{}", err);
    assert!(err.contains("line 4: invalid kind"), "{}", err);
    assert!(err.contains("nothing written"), "{}", err);
    assert_eq!(tree_snapshot(&t.root), before);
}

#[test]
fn test_import_records_conflict_then_update() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    let src_s = src.display().to_string();
    import_records(&t, &entries(), &["--src-root", &src_s]);
    t.zb_ok(&["program", "set", "acme", "name=Changed"]);
    let (code, out, err) = import_records(&t, &entries(), &["--src-root", &src_s]);
    assert_eq!(code, 1, "{}", err);
    assert!(out.contains("1 conflict"), "{}", out);
    assert!(err.contains("differs from the store"), "{}", err);
    assert!(err.contains("use --update"), "{}", err);
    let program = t.root.join("programs/hackerone/acme/program.json");
    assert_eq!(t.read_json(&program)["name"], "Changed");
    // --update alone refuses to clobber the newer local program_set event.
    let (code, _out, err) = import_records(&t, &entries(), &["--src-root", &src_s, "--update"]);
    assert_eq!(code, 1, "{}", err);
    assert!(
        err.contains("local writes to hackerone/acme are newer"),
        "{}",
        err
    );
    assert!(err.contains("use --force"), "{}", err);
    assert_eq!(t.read_json(&program)["name"], "Changed");
    // --force is the explicit overwrite.
    let (code, out, err) = import_records(
        &t,
        &entries(),
        &["--src-root", &src_s, "--update", "--force"],
    );
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("program: 0 created, 1 updated"), "{}", out);
    assert_eq!(t.read_json(&program)["name"], "Acme");
}

#[test]
fn test_import_records_update_refuses_file_newer_than_source() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    let src_s = src.display().to_string();
    import_records(&t, &entries(), &["--src-root", &src_s]);
    let form = t.root.join("findings/hackerone/acme/cache-poison/FORM.md");
    t.write_text(&form, "edited\n");
    // Age the import file so the edited destination is provably newer.
    let path = write_lines(&t, &entries());
    let past = SystemTime::now() - Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(past)
        .unwrap();
    let path_s = path.to_str().unwrap().to_string();
    let (code, _o, err) = t.run(&[
        "import",
        "records",
        &path_s,
        "--src-root",
        &src_s,
        "--update",
    ]);
    assert_eq!(code, 1, "{}", err);
    assert!(
        err.contains("modified after the import file was written"),
        "{}",
        err
    );
    assert!(err.contains("use --force"), "{}", err);
    assert_eq!(fs::read_to_string(&form).unwrap(), "edited\n");
    let (code, _o, err) = t.run(&[
        "import",
        "records",
        &path_s,
        "--src-root",
        &src_s,
        "--update",
        "--force",
    ]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(fs::read_to_string(&form).unwrap(), "form text\n");
}

#[test]
fn test_import_records_file_conflict_then_update() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    let src_s = src.display().to_string();
    import_records(&t, &entries(), &["--src-root", &src_s]);
    let form = t.root.join("findings/hackerone/acme/cache-poison/FORM.md");
    t.write_text(&form, "edited\n");
    let (code, _o, err) = import_records(&t, &entries(), &["--src-root", &src_s]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("file"), "{}", err);
    assert_eq!(fs::read_to_string(&form).unwrap(), "edited\n");
    let (code, out, err) = import_records(&t, &entries(), &["--src-root", &src_s, "--update"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("files: 1 copied"), "{}", out);
    assert_eq!(fs::read_to_string(&form).unwrap(), "form text\n");
}

#[test]
fn test_import_records_forward_ref_within_file() {
    let t = T::new();
    t.init();
    let program = json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "state": "open"}});
    let hunt = json!({"kind": "hunt", "record": {"id": "lane1", "date": "2025-01-02", "program": "acme", "state": "open"}});
    let (code, _o, err) = import_records(&t, &[hunt.clone(), program.clone()], &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("line 1: hunt.program not found"), "{}", err);
    let (code, _o, err) = import_records(&t, &[program, hunt], &[]);
    assert_eq!(code, 0, "{}", err);
    assert!(t.record_exists(&t.root.join("hunts/2025-01-02-lane1/hunt.json")));
}

#[test]
fn test_import_records_path_escape_absolute_dest_and_bad_dest_are_refused() {
    let mut t = T::new();
    let src = make_src(&t);
    let src_clone = src.clone();
    let base = json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "state": "open"}});
    for dest in ["../escape.md", "/etc/passwd", "FORM.md"] {
        t.set_up();
        t.init();
        let mut entry = base.clone();
        entry["files"] = json!({dest: "acme/policy.md"});
        let src_s = src_clone.display().to_string();
        let (code, _o, err) = import_records(&t, &[entry], &["--src-root", &src_s]);
        assert_eq!(code, 1, "{}: {}", dest, err);
        assert!(err.contains("line 1"), "{}", err);
    }
    let mut entry = base.clone();
    entry["files"] = json!({"policy.md": "../../outside.md"});
    let src_s = src_clone.display().to_string();
    let (code, _o, err) = import_records(&t, &[entry], &["--src-root", &src_s]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("source"), "{}", err);
    let _ = src;
}

#[test]
fn test_import_records_symlink_source_is_refused() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    symlink(src.join("acme/policy.md"), src.join("acme/link.md")).unwrap();
    let entry = json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "state": "open"}, "files": {"policy.md": "acme/link.md"}});
    let src_s = src.display().to_string();
    let (code, _o, err) = import_records(&t, &[entry], &["--src-root", &src_s]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("symlink source"), "{}", err);
}

#[test]
fn test_import_records_oversize_binary_and_secret_sources_are_refused() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    t.write_text(&src.join("acme/big.md"), &"a".repeat(2 * 1024 * 1024 + 1));
    fs::write(src.join("acme/binary.bin"), b"text\0more").unwrap();
    fs::write(src.join("acme/latin1.bin"), b"\xff\xfe\0").unwrap();
    t.write_text(
        &src.join("acme/secret.md"),
        &format!("token: ghp_{}\n", "a".repeat(36)),
    );
    let base = json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "state": "open"}});
    let src_s = src.display().to_string();
    for (source, needle) in [
        ("acme/big.md", "larger than 2 MB"),
        ("acme/binary.bin", "binary source"),
        ("acme/latin1.bin", "binary source"),
        ("acme/secret.md", "secret-looking value"),
    ] {
        let mut entry = base.clone();
        entry["files"] = json!({"policy.md": source});
        let (code, _o, err) = import_records(&t, &[entry], &["--src-root", &src_s]);
        assert_eq!(code, 1, "{}: {}", source, err);
        assert!(err.contains(needle), "{}", err);
        assert!(!t.root.join("programs/hackerone/acme/policy.md").exists());
    }
}

#[test]
fn test_import_records_ledger_dedup_on_fingerprint_and_ref() {
    let t = T::new();
    t.init();
    let row = json!({"ts": "2025-01-04T00:00:00Z", "target": "acme/api", "verdict": "finding", "fingerprint": "TGT|COMP", "ref": "hackerone/acme/x"});
    import_records(&t, &[json!({"kind": "ledger", "record": row.clone()})], &[]);
    assert_eq!(t.ledger_text().lines().count(), 1);
    let (code, out, err) =
        import_records(&t, &[json!({"kind": "ledger", "record": row.clone()})], &[]);
    assert_eq!(code, 0, "{}", err);
    assert!(
        out.contains("ledger: 0 created, 0 updated, 1 unchanged"),
        "{}",
        out
    );
    let mut changed = row.clone();
    changed["verdict"] = json!("duplicate");
    let (code, _o, err) = import_records(
        &t,
        &[json!({"kind": "ledger", "record": changed.clone()})],
        &[],
    );
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("ledger row"), "{}", err);
    let (code, _o, err) = import_records(
        &t,
        &[json!({"kind": "ledger", "record": changed.clone()})],
        &["--update"],
    );
    assert_eq!(code, 0, "{}", err);
    assert_eq!(t.ledger_text().lines().count(), 2);
    let (code, out, err) = import_records(&t, &[json!({"kind": "ledger", "record": changed})], &[]);
    assert_eq!(code, 0, "{}", err);
    assert!(
        out.contains("ledger: 0 created, 0 updated, 1 unchanged"),
        "{}",
        out
    );
}

#[test]
fn test_import_records_program_events_are_deduped() {
    let t = T::new();
    t.init();
    let entry = json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "state": "open"}, "events": [{"ts": "2025-01-01T00:00:00Z", "event": "import"}]});
    import_records(&t, &[entry.clone()], &[]);
    let (code, out, err) = import_records(&t, &[entry], &[]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("events: 0 appended, 1 unchanged"), "{}", out);
    let events = t.events_text("hackerone/acme");
    assert_eq!(events.lines().count(), 1);
}

#[test]
fn test_import_records_json_summary() {
    let t = T::new();
    t.init();
    let src = make_src(&t);
    let src_s = src.display().to_string();
    let (code, out, err) = import_records(&t, &entries(), &["--src-root", &src_s, "--json"]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["dry_run"], false);
    assert_eq!(payload["kinds"]["program"]["created"], 1);
    assert_eq!(payload["files"]["copied"], 5);
    assert_eq!(payload["conflicts"], json!([]));
}

#[test]
fn test_import_records_absolute_source_path_and_missing_src_root() {
    let mut t = T::new();
    t.init();
    let src = make_src(&t);
    let abs_policy = src.join("acme/policy.md").display().to_string();
    let program = json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "state": "open"}, "files": {"policy.md": abs_policy}});
    let (code, _o, err) = import_records(&t, &[program], &[]);
    assert_eq!(code, 0, "{}", err);
    assert!(t.root.join("programs/hackerone/acme/policy.md").is_file());
    t.set_up();
    t.init();
    let program2 = json!({"kind": "program", "record": {"platform": "hackerone", "handle": "acme", "state": "open"}, "files": {"policy.md": "acme/policy.md"}});
    let (code, _o, err) = import_records(&t, &[program2], &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("needs --src-root"), "{}", err);
}

#[test]
fn test_import_records_bad_line_shape() {
    let t = T::new();
    t.init();
    let entries = vec![
        json!({"kind": "archive", "record": {"id": "x"}}),
        json!({"kind": "platform", "record": {"id": "hackerone", "name": "H1"}, "bogus": 1}),
        json!({"kind": "platform", "record": {"id": "hackerone", "name": "H1"}, "events": []}),
    ];
    let (code, _o, err) = import_records(&t, &entries, &[]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("archive entries take no record"), "{}", err);
    assert!(err.contains("unknown key(s): bogus"), "{}", err);
    assert!(
        err.contains("events are only allowed on program entries"),
        "{}",
        err
    );
}

#[test]
fn test_install_sh_e2e_doctor_and_links_after_install() {
    let mut t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let out = t.install_ok(&repo, &[workspace.to_str().unwrap()]);
    assert!(out.contains("release:"), "{}", out);
    let (code, dout, derr) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}{}", dout, derr);
    assert!(dout.contains("doctor: 0 errors"), "{}", dout);
    let repo_s = repo.display().to_string();
    let wout = t.zb_ok(&["workspace", "check", "--repo", &repo_s]);
    assert!(wout.contains("0 errors"), "{}", wout);
    for link_name in [
        "AGENTS.md",
        ".opencode/agents",
        ".opencode/commands",
        ".opencode/plugins",
        ".agents/skills",
    ] {
        let p = workspace.join(link_name);
        assert!(
            p.symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false),
            "{}",
            link_name
        );
        assert!(p.exists(), "{} should resolve", link_name);
    }
    // The ~/.local/bin/zb symlink installed by init runs doctor cleanly.
    let linked_zb = t.home.join(".local/bin/zb");
    let mut cmd = std::process::Command::new(&linked_zb);
    cmd.args(["--root", t.root.to_str().unwrap(), "doctor"]);
    isolate_zb_env(&mut cmd, &t.home);
    let out2 = cmd.output().unwrap();
    assert!(
        out2.status.success(),
        "{}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert!(String::from_utf8_lossy(&out2.stdout).contains("doctor: 0 errors"));
}

#[test]
fn test_install_sh_succeeds_without_agent_installed() {
    let t = T::new();
    let repo = t.make_repo();
    let workspace = t.tmp.join("ws");
    let missing_agent = t.tmp.join("no-agent");
    let mut cmd = std::process::Command::new("bash");
    cmd.arg(repo.join("install.sh"))
        .arg(workspace.to_str().unwrap());
    isolate_zb_env(&mut cmd, &t.home);
    cmd.env("ZUBUG_DATA", t.root.display().to_string())
        .env("ZB_BINARY_PATH", zb_bin())
        .env("ZB_SKIP_MCP_CONNECT", "1")
        .env("ZB_SKIP_WIKI_INIT", "1")
        .env("FAZUH_AGENT_HOME", &missing_agent)
        .current_dir(&t.tmp);
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "install.sh must not require FAZuH/agent: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(t.root.join("config.json").is_file());
    assert!(t.root.join("configs/current").exists());
    let (code, dout, derr) = t.run(&["doctor"]);
    assert_eq!(code, 0, "{}{}", dout, derr);
    assert!(dout.contains("doctor: 0 errors"), "{}", dout);
    for link_name in [
        "AGENTS.md",
        ".opencode/agents",
        ".opencode/commands",
        ".opencode/plugins",
        ".agents/skills",
    ] {
        let p = workspace.join(link_name);
        assert!(p.exists(), "{} must resolve", link_name);
    }
}
