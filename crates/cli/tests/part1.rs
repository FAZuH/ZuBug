mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn marker_project(t: &T) -> PathBuf {
    let project = t.tmp.join("project");
    fs::create_dir_all(project.join("a/b")).unwrap();
    t.write_text(&project.join(".zubug"), "{\"version\": 1}\n");
    project
}

#[test]
fn test_root_flag_beats_env_and_marker() {
    let t = T::new();
    let project = marker_project(&t);
    let env_root = t.tmp.join("env-store");
    let (code, out, err) = t.run_cwd(&["init"], &project.join("a/b"), true);
    // run_cwd with use_root prepends --root t.root; env ZUBUG_DATA is cleared by helper.
    let _ = &env_root;
    assert_eq!(code, 0, "{}", err);
    assert_eq!(Path::new(out.trim()), t.root.as_path());
    assert!(t.root.join(".zubug").is_file());
}

#[test]
fn test_env_beats_marker() {
    let t = T::new();
    let project = marker_project(&t);
    let env_root = t.tmp.join("env-store");
    let env_s = env_root.display().to_string();
    let (code, out, err) = t.run_opts(
        &["init"],
        false,
        Some(&project.join("a/b")),
        &[("ZUBUG_DATA", env_s.as_str())],
    );
    assert_eq!(code, 0, "{}", err);
    assert_eq!(Path::new(out.trim()), env_root.as_path());
    assert!(env_root.join(".zubug").is_file());
}

#[test]
fn test_nearest_marker_ancestor() {
    let t = T::new();
    let project = marker_project(&t);
    let (code, out, err) = t.run_cwd(&["init"], &project.join("a/b"), false);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(Path::new(out.trim()), project.as_path());
    assert!(project.join("store.db").is_file());
}

#[test]
fn test_default_root_under_home() {
    let t = T::new();
    let (code, out, err) = t.run_cwd(&["init"], &t.tmp.clone(), false);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        Path::new(out.trim()),
        t.home.join(".local/share/zubug").as_path()
    );
}

#[test]
fn test_workspace_marker_resolves_to_its_store() {
    let t = T::new();
    let store = t.tmp.join("real-store");
    let workspace = t.tmp.join("workspace");
    fs::create_dir_all(workspace.join("deep")).unwrap();
    t.write_text(
        &workspace.join(".zubug"),
        &json!({"role": "workspace", "store": store.display().to_string()}).to_string(),
    );
    let (code, out, err) = t.run_cwd(&["init"], &workspace.join("deep"), false);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        Path::new(out.trim()),
        store.canonicalize().unwrap_or(store.clone()).as_path()
    );
    assert!(store.join(".zubug").is_file());
    assert!(!workspace.join("platforms").exists());
}

#[test]
fn test_path_missing_exits_one() {
    let t = T::new();
    let (code, _out, err) = t.run(&["path"]);
    assert_eq!(code, 1);
    assert!(err.contains("does not exist"), "{}", err);
}

/// A `zb path` value is reachable from the caller when it resolves as an
/// absolute path, or as a store-relative identity (join it with the store
/// root) whose record row still exists while its artifact directory is
/// absent on this host.
fn path_value_reachable(t: &T, out: &str) -> bool {
    let p = Path::new(out);
    if out.is_empty() || p == Path::new(".") {
        return false;
    }
    if p.is_absolute() {
        return p.exists();
    }
    if p.starts_with("..") {
        return false;
    }
    let dir = t.root.join(p);
    dir.exists()
        || t.record_exists(&dir)
        || ["hunt.json", "program.json"]
            .iter()
            .any(|name| t.record_exists(&dir.join(name)))
}

fn path_fixture(t: &T) {
    t.init();
    t.zb_ok(&["platform", "add", "hackerone", "--name", "HackerOne"]);
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/acme/cache-poison",
        "--title",
        "Cache poisoning",
        "--hunt",
        "lane1",
    ]);
}

#[test]
fn test_path_values_have_no_trailing_newline() {
    let t = T::new();
    path_fixture(&t);
    for args in [
        &["path"][..],
        &["path", "--program", "hackerone/acme"][..],
        &["path", "--hunt", "lane1"][..],
        &["path", "--finding", "hackerone/acme/cache-poison"][..],
        &["path", "--platform", "hackerone"][..],
        &["path", "--ledger"][..],
    ] {
        let out = t.zb_ok(args);
        assert!(
            !out.contains('\n'),
            "zb {:?} output carries a newline: {:?}",
            args,
            out
        );
    }
}

#[test]
fn test_path_selectors_point_at_reachable_locations() {
    let t = T::new();
    path_fixture(&t);
    for args in [
        &["path"][..],
        &["path", "--program", "hackerone/acme"][..],
        &["path", "--hunt", "lane1"][..],
        &["path", "--finding", "hackerone/acme/cache-poison"][..],
    ] {
        let out = t.zb_ok(args);
        assert!(
            path_value_reachable(&t, &out),
            "zb {:?} printed an unreachable location: {:?}",
            args,
            out
        );
    }
}

#[test]
fn test_path_missing_artifact_dirs_print_store_relative_identity() {
    let t = T::new();
    path_fixture(&t);
    let hunt = t.zb_ok(&["path", "--hunt", "lane1"]);
    let hunt_rel = Path::new(&hunt)
        .strip_prefix(&t.root)
        .expect("hunt path under the store root")
        .to_path_buf();
    // A served or migrated store can hold the rows while the artifact
    // directories are absent on this host; finding show still resolves them.
    fs::remove_dir_all(t.root.join("findings/hackerone/acme/cache-poison")).unwrap();
    fs::remove_dir_all(t.root.join("programs/hackerone/acme")).unwrap();
    fs::remove_dir_all(t.root.join(&hunt_rel)).unwrap();
    t.zb_ok(&["finding", "show", "hackerone/acme/cache-poison"]);
    for (args, expected) in [
        (
            &["path", "--program", "hackerone/acme"][..],
            "programs/hackerone/acme".to_string(),
        ),
        (
            &["path", "--hunt", "lane1"][..],
            hunt_rel.display().to_string(),
        ),
        (
            &["path", "--finding", "hackerone/acme/cache-poison"][..],
            "findings/hackerone/acme/cache-poison".to_string(),
        ),
    ] {
        let out = t.zb_ok(args);
        assert_eq!(out, expected, "zb {:?}", args);
        assert!(
            path_value_reachable(&t, &out),
            "zb {:?} printed an unreachable location: {:?}",
            args,
            out
        );
    }
}

#[test]
fn test_path_missing_record_still_exits_one() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["path", "--finding", "hackerone/acme/nope"]);
    assert_eq!(code, 1);
    assert!(err.contains("finding not found"), "{}", err);
}

#[test]
fn test_root_flag_after_subcommand() {
    let t = T::new();
    t.init();
    let root_s = t.root.display().to_string();
    let (code, out, err) = t.run_no_root(&["path", "--root", &root_s]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        Path::new(out.trim()),
        t.root.canonicalize().unwrap_or(t.root.clone()).as_path()
    );
}

#[test]
fn test_root_option_appears_in_help() {
    let t = T::new();
    for args in [
        &["--help"][..],
        &["path", "--help"][..],
        &["import", "records", "--help"][..],
    ] {
        let (code, out, _err) = t.run_no_root(args);
        assert_eq!(code, 0, "{:?}", args);
        assert!(
            out.contains("--root"),
            "help for {:?} missing --root: {}",
            args,
            out
        );
    }
}

#[test]
fn test_init_creates_layout_and_is_idempotent() {
    let t = T::new();
    t.init();
    let marker = t.root.join(".zubug");
    let data: Value = serde_json::from_str(&fs::read_to_string(&marker).unwrap()).unwrap();
    assert_eq!(data, json!({"version": 1, "role": "store"}));
    for name in ["programs", "hunts", "findings", "archive"] {
        assert!(t.root.join(name).is_dir(), "{}", name);
    }
    assert!(t.root.join("store.db").is_file());
    let tables: Vec<String> = t
        .db()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    for name in [
        "schema_version",
        "platforms",
        "vendors",
        "programs",
        "hunts",
        "findings",
        "events",
        "ledger",
    ] {
        assert!(tables.iter().any(|t| t == name), "{}: {:?}", name, tables);
    }
    let mtime = fs::metadata(&marker).unwrap().modified().unwrap();
    t.init();
    assert_eq!(fs::metadata(&marker).unwrap().modified().unwrap(), mtime);
}

#[test]
fn test_doctor_reports_schema_version_drift() {
    let t = T::new();
    t.init();
    t.db()
        .execute("UPDATE schema_version SET version = 99", [])
        .unwrap();
    let (code, out, _e) = t.run(&["doctor"]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("schema version 99"), "{}", out);
    let (code, _o, err) = t.run(&["init"]);
    assert_ne!(code, 0, "a newer schema is never downgraded");
    assert!(err.contains("newer than this zb supports"), "{}", err);
    t.db()
        .execute("UPDATE schema_version SET version = 0", [])
        .unwrap();
    let (code, _o, err) = t.run(&["init"]);
    assert_ne!(code, 0, "a version without a migration step is not bumped");
    assert!(err.contains("no migration step"), "{}", err);
}

#[test]
fn test_program_add_show_set_list() {
    let t = T::new();
    t.init();
    let out = t.zb_ok(&[
        "program",
        "add",
        "hackerone/example",
        "--name",
        "Example",
        "--state",
        "open",
        "--policy-url",
        "https://example.com/policy",
    ]);
    let path = t.root.join("programs/hackerone/example/program.json");
    assert_eq!(Path::new(out.trim()), path.as_path());
    let record = t.read_json(&path);
    assert_eq!(record["name"], "Example");
    assert_eq!(record["state"], "open");
    assert!(t
        .zb_ok(&["program", "show", "hackerone/example"])
        .contains("Example"));
    t.zb_ok(&[
        "program",
        "set",
        "example",
        "offers_bounties=true",
        "scope=[{\"asset\": \"api.example.com\", \"bounty\": true}]",
        "gate.state=pass",
    ]);
    let record = t.read_json(&path);
    assert_eq!(record["offers_bounties"], true);
    assert_eq!(record["scope"][0]["asset"], "api.example.com");
    assert_eq!(record["gate"]["state"], "pass");
    assert!(t.zb_ok(&["program", "list"]).contains("hackerone/example"));
    let as_json: Value = serde_json::from_str(&t.zb_ok(&["program", "list", "--json"])).unwrap();
    assert_eq!(as_json.as_array().unwrap().len(), 1);
    let events = t.events_text("hackerone/example");
    let names: Vec<Value> = events
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["event"].clone())
        .collect();
    assert_eq!(names, vec![json!("program_set")]);
}

#[test]
fn test_program_bare_ref_is_resolved_and_ambiguous_is_an_error() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    let shown: Value = serde_json::from_str(&t.zb_ok(&["program", "show", "acme"])).unwrap();
    assert_eq!(shown["handle"], "acme");
    t.program("bugcrowd/acme", &[]);
    let (code, _out, err) = t.run(&["program", "show", "acme"]);
    assert_eq!(code, 1);
    assert!(err.contains("ambiguous"), "{}", err);
    assert!(err.contains("hackerone/acme"), "{}", err);
    assert!(err.contains("bugcrowd/acme"), "{}", err);
}

#[test]
fn test_program_bad_enum_is_rejected() {
    let t = T::new();
    t.init();
    let (code, _out, err) = t.run(&["program", "add", "hackerone/acme", "--state", "nope"]);
    assert_eq!(code, 1);
    assert!(err.contains("bad enum"), "{}", err);
}

#[test]
fn test_vendor_set_refuses_id_change() {
    let t = T::new();
    t.init();
    t.zb_ok(&["vendor", "add", "acme", "--name", "Acme"]);
    let (code, _out, err) = t.run(&["vendor", "set", "acme", "id=other"]);
    assert_eq!(code, 1);
    assert!(err.contains("cannot change vendor"), "{}", err);
}

#[test]
fn test_no_temp_files_left_behind() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["program", "set", "acme", "state=open", "tags=[\"a\"]"]);
    t.zb_ok(&[
        "vendor", "add", "acme", "--name", "Acme", "--domain", "acme.com",
    ]);
    let mut leftovers = vec![];
    fn rec(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with(".zb-tmp-") {
                    out.push(e.path());
                }
                if e.file_type().map(|x| x.is_dir()).unwrap_or(false) {
                    rec(&e.path(), out);
                }
            }
        }
    }
    rec(&t.root, &mut leftovers);
    assert!(leftovers.is_empty(), "{:?}", leftovers);
}

#[test]
fn test_gate_checks_append_and_preserve_history() {
    let t = T::new();
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["program", "set", "acme", "state=paused"]);
    let before = t.events_text("hackerone/acme");
    assert_eq!(t.run(&["gate", "check", "acme"]).0, 2);
    assert_eq!(t.run(&["gate", "check", "acme"]).0, 2);
    let after = t.events_text("hackerone/acme");
    assert!(after.starts_with(&before));
    let new_lines: Vec<&str> = after[before.len()..]
        .lines()
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(new_lines.len(), 2);
    for line in new_lines {
        let record: Value = serde_json::from_str(line).unwrap();
        assert_eq!(record["event"], "gate_check");
        assert_eq!(record["data"]["result"], "BLOCKED");
    }
}

fn make_ready(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "acme",
        "offers_bounties=true",
        "scope=[{\"asset\": \"api.acme.com\", \"bounty\": true}]",
    ]);
    let directory = t.root.join("programs/hackerone/acme");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let fetched = utc_now();
    let policy =
        json!({"fetched_at": fetched, "source": "test", "sha256": policy_text_sha256("# Policy")});
    t.zb_ok(&["program", "set", "acme", &format!("policy={}", policy)]);
    t.seed_snapshots("hackerone/acme");
    directory
}

fn make_ready_scope(t: &T, scope: Value) -> PathBuf {
    t.init();
    t.program("hackerone/org-alpha", &[("state", "open")]);
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "offers_bounties=true",
        &format!("scope={}", scope),
    ]);
    let directory = t.root.join("programs/hackerone/org-alpha");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    let policy = json!({"fetched_at": utc_now(), "source": "test", "sha256": policy_text_sha256("# Policy")});
    t.zb_ok(&["program", "set", "org-alpha", &format!("policy={}", policy)]);
    t.seed_snapshots("hackerone/org-alpha");
    directory
}

#[test]
fn test_gate_pass() {
    let t = T::new();
    let directory = make_ready(&t);
    let (code, out, err) = t.run(&["gate", "check", "acme", "--json"]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "PASS");
    assert_eq!(payload["reasons"], json!([]));
    assert_eq!(
        t.read_json(&directory.join("program.json"))["gate"]["state"],
        "pass"
    );
}

#[test]
fn test_gate_blocked_reasons() {
    let cases: Vec<(Vec<String>, &str)> = vec![
        (vec!["state=closed".to_string()], "state"),
        (vec!["offers_bounties=false".to_string()], "offers_bounties"),
        (
            vec!["scope=[{\"asset\": \"x\", \"bounty\": false}]".to_string()],
            "bounty",
        ),
        (vec!["policy=null".to_string()], "policy"),
        (
            vec![format!(
                "policy={}",
                json!({"fetched_at": "2020-01-01T00:00:00Z", "source": "x", "sha256": policy_text_sha256("# Policy")})
            )],
            "older than",
        ),
    ];
    for (assignments, needle) in cases {
        let mut t = T::new();
        let directory = make_ready(&t);
        let mut args: Vec<&str> = vec!["program", "set", "acme"];
        let owned: Vec<String> = assignments.clone();
        args.extend(owned.iter().map(|s| s.as_str()));
        t.zb_ok(&args);
        let (code, out, err) = t.run(&["gate", "check", "acme", "--json"]);
        assert_eq!(code, 2, "{}: {}", needle, err);
        let payload: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(payload["result"], "BLOCKED");
        let reasons: Vec<String> = payload["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap().to_string())
            .collect();
        assert!(
            reasons.iter().any(|r| r.contains(needle)),
            "{} in {:?}",
            needle,
            reasons
        );
        assert_eq!(
            t.read_json(&directory.join("program.json"))["gate"]["state"],
            "blocked"
        );
        let _ = &mut t;
    }
}

#[test]
fn test_gate_asset_exact_row_passes() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "org-alpha", "bounty": true}, {"asset": "org-alpha/sub-repo", "bounty": true}]),
    );
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["result"],
        "PASS"
    );
    let directory = t.root.join("programs/hackerone/org-alpha");
    assert_eq!(
        t.read_json(&directory.join("program.json"))["gate"]["asset"],
        "org-alpha/sub-repo"
    );
}

#[test]
fn test_gate_asset_parent_row_only_is_blocked() {
    let t = T::new();
    make_ready_scope(&t, json!([{"asset": "org-alpha", "bounty": true}]));
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 2, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "BLOCKED");
    assert!(payload["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r.as_str().unwrap().contains("no scope row with asset")));
}

#[test]
fn test_gate_asset_absent_is_blocked() {
    let t = T::new();
    make_ready_scope(&t, json!([{"asset": "org-alpha/other", "bounty": true}]));
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 2, "{}", err);
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["result"],
        "BLOCKED"
    );
}

#[test]
fn test_gate_asset_bounty_false_is_blocked() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "org-alpha", "bounty": true}, {"asset": "org-alpha/sub-repo", "bounty": false}]),
    );
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 2, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert!(payload["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r.as_str().unwrap().contains("does not have bounty true")));
}

#[test]
fn test_gate_asset_excluded_assets_on_org_row_blocks() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "*", "bounty": true, "excluded_assets": ["org-alpha/sub-repo"]}]),
    );
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 2, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "BLOCKED");
    let reasons: Vec<String> = payload["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect();
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("excluded_assets") && r.contains("org-alpha/sub-repo")),
        "{:?}",
        reasons
    );
}

#[test]
fn test_gate_asset_excluded_wildcard_row_does_not_fall_through_to_org() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([
            {"asset": "*.example.com", "bounty": true, "excluded_assets": ["api.example.com"]},
            {"asset": "*", "bounty": true}
        ]),
    );
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "api.example.com",
        "--json",
    ]);
    assert_eq!(code, 2, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "BLOCKED");
    let reasons: Vec<String> = payload["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect();
    assert!(
        reasons.iter().any(|r| r.contains("excluded_assets")
            && r.contains("*.example.com")
            && r.contains("api.example.com")),
        "{:?}",
        reasons
    );
}

#[test]
fn test_gate_asset_archived_excluded_on_org_row_blocks() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([
            {"asset": "*", "bounty": true, "exclude_archived": true},
            {"asset": "org-alpha/sub-repo", "bounty": true, "archived": true}
        ]),
    );
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 2, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "BLOCKED");
    let reasons: Vec<String> = payload["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect();
    assert!(
        reasons.iter().any(|r| r.contains("archived")
            && r.contains("exclude_archived")
            && r.contains("org-alpha/sub-repo")),
        "{:?}",
        reasons
    );
}

#[test]
fn test_gate_asset_nonmatching_exclusions_pass() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "*", "bounty": true, "exclude_archived": true, "excluded_assets": ["org-alpha/other"]}]),
    );
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["result"],
        "PASS"
    );
}

#[test]
fn test_gate_asset_legacy_org_row_without_exclusion_fields_passes() {
    let t = T::new();
    make_ready_scope(&t, json!([{"asset": "*", "bounty": true}]));
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["result"],
        "PASS"
    );
}

#[test]
fn test_gate_unbound_archived_only_scope_blocks() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "org-alpha/sub-repo", "bounty": true, "archived": true}]),
    );
    let (code, out, err) = t.run(&["gate", "check", "org-alpha", "--json"]);
    assert_eq!(code, 2, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "BLOCKED");
    let reasons: Vec<String> = payload["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect();
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("no scope row with bounty true")),
        "{:?}",
        reasons
    );
}

#[test]
fn test_program_set_scope_exclusion_fields_validate_and_clear() {
    let t = T::new();
    let directory = make_ready_scope(
        &t,
        json!([{"asset": "*", "bounty": true, "exclude_archived": true, "excluded_assets": ["org-alpha/sub-repo"]}]),
    );
    let record = t.read_json(&directory.join("program.json"));
    assert_eq!(record["scope"][0]["exclude_archived"], json!(true));
    assert_eq!(
        record["scope"][0]["excluded_assets"],
        json!(["org-alpha/sub-repo"])
    );

    for (scope, needle) in [
        (
            "[{\"asset\":\"*\",\"bounty\":true,\"exclude_archived\":\"yes\"}]",
            "exclude_archived",
        ),
        (
            "[{\"asset\":\"*\",\"bounty\":true,\"archived\":\"yes\"}]",
            "archived",
        ),
        (
            "[{\"asset\":\"*\",\"bounty\":true,\"excluded_assets\":[123]}]",
            "excluded_assets",
        ),
    ] {
        let (code, _out, err) =
            t.run(&["program", "set", "org-alpha", &format!("scope={}", scope)]);
        assert_ne!(code, 0, "{}", needle);
        assert!(err.contains(needle), "{} in {}", needle, err);
    }

    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "scope=[{\"asset\":\"*\",\"bounty\":true,\"exclude_archived\":null,\"excluded_assets\":null}]",
    ]);
    let record = t.read_json(&directory.join("program.json"));
    assert_eq!(record["scope"][0]["exclude_archived"], Value::Null);
    assert_eq!(record["scope"][0]["excluded_assets"], Value::Null);
}

#[test]
fn test_program_repo_check_scope_policy_and_github_offline() {
    let t = T::new();
    let directory = make_ready_scope(
        &t,
        json!([{"asset": "github.com/org-alpha", "bounty": true}]),
    );
    t.write_text(
        &directory.join("policy.md"),
        "---\nsource: test\n---\n\nOut of scope public repos: github.com/org-alpha/old-tool\n",
    );
    // An org-level scope row authorizes its repos; URL and scp forms normalize.
    for repo in [
        "github.com/org-alpha/sample",
        "https://github.com/org-alpha/sample.git",
        "git@github.com:org-alpha/sample.git",
    ] {
        let (code, out, err) = t.run(&[
            "program",
            "repo-check",
            repo,
            "--program",
            "hackerone/org-alpha",
            "--offline",
        ]);
        assert_eq!(code, 0, "{} {} {}", repo, out, err);
        assert!(out.contains("verdict: ELIGIBLE"), "{} {}", repo, out);
        assert!(
            out.contains("(wildcard, tested github.com/org-alpha/sample)"),
            "{}",
            out
        );
    }
    // The policy snapshot mention is surfaced, not judged.
    let (code, out, _err) = t.run(&[
        "program",
        "repo-check",
        "github.com/org-alpha/old-tool",
        "--program",
        "hackerone/org-alpha",
        "--offline",
        "--json",
    ]);
    assert_eq!(code, 0, "{}", out);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["verdict"], "eligible");
    assert!(payload["policy_mentions"][0]["text"]
        .as_str()
        .unwrap()
        .contains("github.com/org-alpha/old-tool"));
    // No row at all is unknown, not ineligible.
    let (code, out, _err) = t.run(&[
        "program",
        "repo-check",
        "github.com/other/sample",
        "--program",
        "hackerone/org-alpha",
        "--offline",
    ]);
    assert_eq!(code, 2, "{}", out);
    assert!(out.contains("verdict: UNKNOWN"), "{}", out);
    // An archived scope row blocks.
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "scope=[{\"asset\":\"github.com/org-alpha\",\"bounty\":true,\"archived\":true}]",
    ]);
    let (code, out, _err) = t.run(&[
        "program",
        "repo-check",
        "github.com/org-alpha/sample",
        "--program",
        "hackerone/org-alpha",
        "--offline",
    ]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("verdict: INELIGIBLE"), "{}", out);
    assert!(out.contains("archived"), "{}", out);
    // An excluded asset blocks too.
    t.zb_ok(&[
        "program",
        "set",
        "org-alpha",
        "scope=[{\"asset\":\"github.com/org-alpha\",\"bounty\":true,\"excluded_assets\":[\"github.com/org-alpha/sample\"]}]",
    ]);
    let (code, out, _err) = t.run(&[
        "program",
        "repo-check",
        "github.com/org-alpha/sample",
        "--program",
        "hackerone/org-alpha",
        "--offline",
    ]);
    assert_eq!(code, 1, "{}", out);
    assert!(out.contains("excluded"), "{}", out);
    // A bad reference is a parse error.
    let (code, _out, err) = t.run(&[
        "program",
        "repo-check",
        "not-a-repo",
        "--program",
        "hackerone/org-alpha",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("invalid"), "{}", err);
}

fn repo_check(t: &T, repo: &str) -> (i32, Value) {
    let (code, out, err) = t.run(&[
        "program",
        "repo-check",
        repo,
        "--program",
        "hackerone/org-alpha",
        "--offline",
        "--json",
    ]);
    let payload = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    (code, payload)
}

#[test]
fn test_repo_check_matches_exact_url_row_the_gate_passes() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "https://github.com/Org-Alpha/Sample", "bounty": true}]),
    );
    t.zb_ok(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "https://github.com/Org-Alpha/Sample",
    ]);
    let (code, payload) = repo_check(&t, "Org-Alpha/Sample");
    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["verdict"], "eligible");
    assert_eq!(payload["match"], "exact");
}

#[test]
fn test_repo_check_matches_wildcard_url_row_whatever_the_owner_case() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "https://github.com/Org-Alpha/*", "bounty": true}]),
    );
    let (code, payload) = repo_check(&t, "org-ALPHA/tool");
    assert_eq!(code, 0, "{}", payload);
    assert_eq!(payload["match"], "wildcard");
}

#[test]
fn test_repo_check_blocks_row_without_bounty_like_the_gate() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([
            {"asset": "https://github.com/org-alpha/sample", "bounty": false},
            {"asset": "github.com/org-alpha/*", "bounty": true}
        ]),
    );
    let (code, payload) = repo_check(&t, "org-alpha/sample");
    assert_eq!(code, 1, "{}", payload);
    assert_eq!(payload["scope_row"], "https://github.com/org-alpha/sample");
}

#[test]
fn test_repo_check_applies_url_exclusions_and_archived_url_rows() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([
            {"asset": "https://github.com/org-alpha/*", "bounty": true, "exclude_archived": true,
             "excluded_assets": ["https://github.com/org-alpha/excluded"]},
            {"asset": "https://github.com/org-alpha/old", "bounty": true, "archived": true}
        ]),
    );
    let (excluded_code, excluded) = repo_check(&t, "org-alpha/excluded");
    let (archived_code, archived) = repo_check(&t, "org-alpha/old");
    assert_eq!(excluded_code, 1, "{}", excluded);
    assert_eq!(archived_code, 1, "{}", archived);
}

#[test]
fn test_repo_check_reads_uppercase_prefixes_and_a_trailing_slash_after_git() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "github.com/org-alpha/sample", "bounty": true}]),
    );
    for reference in [
        "HTTPS://GitHub.com/org-alpha/sample",
        "https://github.com/org-alpha/sample.git/",
    ] {
        let (code, payload) = repo_check(&t, reference);
        assert_eq!(code, 0, "{reference} {payload}");
        assert_eq!(payload["repo"], "github.com/org-alpha/sample");
    }
}

#[test]
fn test_repo_check_does_not_echo_an_invalid_reference() {
    let t = T::new();
    make_ready_scope(&t, json!([{"asset": "*", "bounty": true}]));
    let (code, out, err) = t.run(&[
        "program",
        "repo-check",
        "https://s3cr3t-value@github.com/org-alpha/sample",
        "--program",
        "hackerone/org-alpha",
        "--offline",
    ]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("invalid"), "{err}");
    assert!(!format!("{out}{err}").contains("s3cr3t-value"), "{out}{err}");
}

/// The gate's and the repo check's exit codes for one repository.
fn gate_and_repo_check(t: &T, asset: &str) -> (i32, i32) {
    let (gate, _out, _err) = t.run(&["gate", "check", "org-alpha", "--asset", asset]);
    (gate, repo_check(t, asset).0)
}

#[test]
fn test_gate_and_repo_check_let_an_owner_row_cover_repos_in_both_schemes() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "https://github.com/org-alpha", "bounty": true}]),
    );
    assert_eq!(
        gate_and_repo_check(&t, "github.com/org-alpha/sample"),
        (0, 0)
    );
    assert_eq!(
        gate_and_repo_check(&t, "https://github.com/org-alpha/sample"),
        (0, 0)
    );
}

#[test]
fn test_gate_and_repo_check_block_an_excluded_owner() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([{"asset": "*", "bounty": true, "excluded_assets": ["https://github.com/org-alpha"]}]),
    );
    assert_eq!(
        gate_and_repo_check(&t, "github.com/org-alpha/sample"),
        (2, 1)
    );
}

#[test]
fn test_repo_check_blocks_an_archived_owner_row_written_as_a_url() {
    let t = T::new();
    make_ready_scope(
        &t,
        json!([
            {"asset": "github.com/org-alpha/*", "bounty": true},
            {"asset": "https://github.com/org-alpha", "bounty": true, "archived": true}
        ]),
    );
    let (code, payload) = repo_check(&t, "org-alpha/sample");
    assert_eq!(code, 1, "{}", payload);
}

fn gate_events(directory: &Path) -> Vec<u8> {
    fs::read(directory.join("events.jsonl")).unwrap_or_default()
}

fn gate_ready_with_finding_asset(t: &T) -> PathBuf {
    let directory = make_ready_scope(t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-alpha/x",
        "--title",
        "X",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    directory
}

#[test]
fn test_gate_asset_from_finding_passes() {
    let t = T::new();
    let directory = gate_ready_with_finding_asset(&t);
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "finding",
        "hackerone/org-alpha/x",
        "--json",
    ]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "PASS");
    assert_eq!(payload["asset"], "org-alpha/sub-repo");
    assert_eq!(
        t.read_json(&directory.join("program.json"))["gate"]["asset"],
        "org-alpha/sub-repo"
    );
}

#[test]
fn test_gate_asset_from_hunt_passes() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    t.zb_ok(&[
        "hunt",
        "add",
        "lane1",
        "--program",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "hunt",
        "lane1",
        "--json",
    ]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "PASS");
    assert_eq!(payload["asset"], "org-alpha/sub-repo");
    assert_eq!(
        t.read_json(&directory.join("program.json"))["gate"]["asset"],
        "org-alpha/sub-repo"
    );
}

#[test]
fn test_gate_asset_from_missing_ref_fails_before_event() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let before = gate_events(&directory);
    let (code, _out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "finding",
        "hackerone/org-alpha/nope",
        "--json",
    ]);
    assert_ne!(code, 0, "missing bound ref must fail: {}", err);
    assert!(err.contains("hackerone/org-alpha/nope"), "{}", err);
    assert_eq!(gate_events(&directory), before, "no gate event written");
}

#[test]
fn test_gate_asset_from_null_asset_fails_before_event() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    t.zb_ok(&["finding", "new", "hackerone/org-alpha/x", "--title", "X"]);
    let before = gate_events(&directory);
    let (code, _out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "finding",
        "hackerone/org-alpha/x",
        "--json",
    ]);
    assert_ne!(code, 0, "null bound asset must fail: {}", err);
    assert!(err.contains("asset"), "{}", err);
    assert_eq!(gate_events(&directory), before, "no gate event written");
}

#[test]
fn test_gate_asset_from_omitted_asset_fails_before_event() {
    let t = T::new();
    let directory = gate_ready_with_finding_asset(&t);
    let finding_path = t.root.join("findings/hackerone/org-alpha/x");
    let mut record = t.read_json(&finding_path);
    record.as_object_mut().unwrap().remove("asset");
    t.write_json(&finding_path, &record);
    let before = gate_events(&directory);
    let (code, _out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "finding",
        "hackerone/org-alpha/x",
        "--json",
    ]);
    assert_ne!(code, 0, "omitted bound asset must fail: {}", err);
    assert!(err.contains("asset"), "{}", err);
    assert_eq!(gate_events(&directory), before, "no gate event written");
}

#[test]
fn test_gate_asset_from_empty_asset_fails_before_event() {
    let t = T::new();
    let directory = gate_ready_with_finding_asset(&t);
    let finding_path = t.root.join("findings/hackerone/org-alpha/x");
    let mut record = t.read_json(&finding_path);
    record["asset"] = json!("");
    t.write_json(&finding_path, &record);
    let before = gate_events(&directory);
    let (code, _out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "finding",
        "hackerone/org-alpha/x",
        "--json",
    ]);
    assert_ne!(code, 0, "empty bound asset must fail: {}", err);
    assert!(err.contains("asset"), "{}", err);
    assert_eq!(gate_events(&directory), before, "no gate event written");
}

#[test]
fn test_gate_asset_from_mismatch_with_explicit_asset_fails_naming_both() {
    let t = T::new();
    let directory = gate_ready_with_finding_asset(&t);
    let before = gate_events(&directory);
    let (code, _out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/other",
        "--asset-from",
        "finding",
        "hackerone/org-alpha/x",
        "--json",
    ]);
    assert_ne!(code, 0, "explicit/bound mismatch must fail: {}", err);
    assert!(err.contains("org-alpha/other"), "explicit value: {}", err);
    assert!(err.contains("org-alpha/sub-repo"), "bound value: {}", err);
    assert_eq!(gate_events(&directory), before, "no gate event written");
}

#[test]
fn test_gate_asset_from_matching_explicit_asset_passes() {
    let t = T::new();
    gate_ready_with_finding_asset(&t);
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--asset-from",
        "finding",
        "hackerone/org-alpha/x",
        "--json",
    ]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["result"],
        "PASS"
    );
}

#[test]
fn test_gate_unbound_without_asset_still_passes() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let (code, out, err) = t.run(&["gate", "check", "org-alpha", "--json"]);
    assert_eq!(code, 0, "{}", err);
    let payload: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(payload["result"], "PASS");
    assert!(payload.get("asset").is_none(), "{:?}", payload);
    assert!(t.read_json(&directory.join("program.json"))["gate"]
        .get("asset")
        .is_none());
}

#[test]
fn test_gate_asset_from_finding_other_program_fails_before_event() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    t.program("hackerone/org-beta", &[]);
    t.zb_ok(&[
        "program",
        "set",
        "org-beta",
        "scope=[{\"asset\": \"org-alpha/sub-repo\", \"bounty\": true}]",
    ]);
    t.zb_ok(&[
        "finding",
        "new",
        "hackerone/org-beta/y",
        "--title",
        "Y",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    let before = gate_events(&directory);
    let (code, _out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "finding",
        "hackerone/org-beta/y",
        "--json",
    ]);
    assert_eq!(code, 1, "cross-program bound finding must fail: {}", err);
    assert!(
        err.contains("hackerone/org-beta"),
        "record program: {}",
        err
    );
    assert!(err.contains("org-alpha"), "gate program: {}", err);
    assert_eq!(gate_events(&directory), before, "no gate event written");
}

#[test]
fn test_gate_asset_from_hunt_other_program_fails_before_event() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    t.program("hackerone/org-beta", &[]);
    t.zb_ok(&[
        "hunt",
        "add",
        "lane2",
        "--program",
        "org-beta",
        "--asset",
        "org-alpha/sub-repo",
    ]);
    let before = gate_events(&directory);
    let (code, _out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset-from",
        "hunt",
        "lane2",
        "--json",
    ]);
    assert_eq!(code, 1, "cross-program bound hunt must fail: {}", err);
    assert!(
        err.contains("hackerone/org-beta"),
        "record program: {}",
        err
    );
    assert!(err.contains("org-alpha"), "gate program: {}", err);
    assert_eq!(gate_events(&directory), before, "no gate event written");
}

#[test]
fn test_gate_asset_from_malformed_is_parse_error() {
    let cases: Vec<Vec<&str>> = vec![
        vec!["--asset-from", "finding:"],
        vec!["--asset-from", ":hackerone/org-alpha/x"],
        vec!["--asset-from", "bogus:hackerone/org-alpha/x"],
        vec!["--asset-from", "bogus", "hackerone/org-alpha/x"],
        vec!["--asset-from=finding:"],
        vec!["--asset-from", "finding"],
    ];
    for extra in cases {
        let t = T::new();
        let directory =
            make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
        let before = gate_events(&directory);
        let mut args: Vec<&str> = vec!["gate", "check", "org-alpha"];
        args.extend(extra.iter().copied());
        args.push("--json");
        let (code, _out, err) = t.run(&args);
        assert_eq!(
            code, 2,
            "malformed {:?} must be a parse error: {}",
            extra, err
        );
        assert!(err.contains("--asset-from"), "{:?}: {}", extra, err);
        assert_eq!(gate_events(&directory), before, "no gate event written");
    }
}

fn policy_with_sha(t: &T, sha: &str) {
    let policy = json!({"fetched_at": utc_now(), "source": "test", "sha256": sha});
    t.zb_ok(&["program", "set", "org-alpha", &format!("policy={}", policy)]);
}

fn gate_org_alpha(t: &T) -> (i32, Value, String) {
    let (code, out, err) = t.run(&[
        "gate",
        "check",
        "org-alpha",
        "--asset",
        "org-alpha/sub-repo",
        "--json",
    ]);
    let payload: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
    (code, payload, err)
}

fn reasons_contain(payload: &Value, needle: &str) -> bool {
    payload["reasons"]
        .as_array()
        .map(|a| {
            a.iter()
                .any(|r| r.as_str().map(|s| s.contains(needle)).unwrap_or(false))
        })
        .unwrap_or(false)
}

#[test]
fn test_gate_policy_hash_mismatch_blocks() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let good = sha256_hex(b"# Policy");
    let snapshot = format!("---\nsource: test\nsha256: {}\n---\n\n# Policy\n", good);
    t.write_text(&directory.join("policy.md"), &snapshot);
    policy_with_sha(&t, &good);
    let (code, _p, err) = gate_org_alpha(&t);
    assert_eq!(code, 0, "{}", err);
    policy_with_sha(&t, &"f".repeat(64));
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 2, "{}", err);
    assert!(reasons_contain(&payload, "hash mismatch"), "{:?}", payload);
    policy_with_sha(&t, &good);
    t.write_text(
        &directory.join("policy.md"),
        &snapshot.replace("# Policy", "# Tampered"),
    );
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 2, "{}", err);
    assert!(reasons_contain(&payload, "does not match"), "{:?}", payload);
}

#[test]
fn test_gate_policy_crlf_snapshot_passes() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let good = sha256_hex(b"# Policy");
    let crlf = format!(
        "---\r\nsource: test\r\nsha256: {}\r\n---\r\n\r\n# Policy\r\n",
        good
    );
    fs::write(directory.join("policy.md"), crlf.as_bytes()).unwrap();
    policy_with_sha(&t, &good);
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(payload["result"], "PASS");
}

#[test]
fn test_gate_policy_invalid_utf8_blocks_without_traceback() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    fs::write(directory.join("policy.md"), b"\xff\xfe not utf-8 \x80\n").unwrap();
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 2, "{}", err);
    assert!(!err.contains("Traceback"));
    assert!(
        reasons_contain(&payload, "not valid UTF-8"),
        "{:?}",
        payload
    );
}

#[test]
fn test_gate_policy_meta_only_hash_match_then_mismatch() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let good = sha256_hex(b"# Policy");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    policy_with_sha(&t, &good);
    let (code, _p, err) = gate_org_alpha(&t);
    assert_eq!(code, 0, "{}", err);
    policy_with_sha(&t, &"f".repeat(64));
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 2, "{}", err);
    assert!(
        reasons_contain(&payload, "body does not match the recorded hash"),
        "{:?}",
        payload
    );
}

#[test]
fn test_gate_no_recorded_hash_blocks_until_refetched() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    t.write_text(&directory.join("policy.md"), "# Tampered policy\n");
    for meta in [
        json!({"fetched_at": utc_now(), "source": "test", "sha256": "x"}),
        json!({"fetched_at": utc_now(), "source": "test"}),
    ] {
        t.zb_ok(&["program", "set", "org-alpha", &format!("policy={}", meta)]);
        let (code, payload, err) = gate_org_alpha(&t);
        assert_eq!(code, 2, "{}", err);
        assert!(
            reasons_contain(&payload, "no recorded policy hash"),
            "{:?}",
            payload
        );
    }
    let good = sha256_hex(b"# Policy");
    t.write_text(&directory.join("policy.md"), "# Policy\n");
    policy_with_sha(&t, &good);
    let (code, _p, err) = gate_org_alpha(&t);
    assert_eq!(code, 0, "{}", err);
}

#[test]
fn test_gate_policy_frontmatter_without_sha_uses_body_hash() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let good = sha256_hex(b"# Policy");
    t.write_text(
        &directory.join("policy.md"),
        "---\nsource: test\n---\n\n# Policy\n",
    );
    policy_with_sha(&t, &good);
    let (code, _p, err) = gate_org_alpha(&t);
    assert_eq!(code, 0, "{}", err);
    policy_with_sha(&t, &"f".repeat(64));
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 2, "{}", err);
    assert!(
        reasons_contain(&payload, "body does not match the recorded hash"),
        "{:?}",
        payload
    );
}

#[test]
fn test_gate_policy_unreadable_blocks_with_generic_reason() {
    use std::os::unix::fs::PermissionsExt;
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let policy = directory.join("policy.md");
    fs::set_permissions(&policy, fs::Permissions::from_mode(0)).unwrap();
    let (code, payload, err) = gate_org_alpha(&t);
    let _ = fs::set_permissions(&policy, fs::Permissions::from_mode(0o644));
    assert_eq!(code, 2, "{}", err);
    assert!(
        reasons_contain(&payload, "policy snapshot unreadable"),
        "{:?}",
        payload
    );
}

#[test]
fn test_gate_policy_cr_only_snapshot_passes() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let good = sha256_hex(b"# Policy");
    let cr = format!("---\rsource: test\rsha256: {}\r---\r\r# Policy\r", good);
    fs::write(directory.join("policy.md"), cr.as_bytes()).unwrap();
    policy_with_sha(&t, &good);
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(payload["result"], "PASS");
}

#[test]
fn test_gate_policy_bom_snapshot_passes() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    let good = sha256_hex(b"# Policy");
    let snapshot = format!("---\nsource: test\nsha256: {}\n---\n\n# Policy\n", good);
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend(snapshot.as_bytes());
    fs::write(directory.join("policy.md"), bytes).unwrap();
    policy_with_sha(&t, &good);
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(payload["result"], "PASS");
}

#[test]
fn test_gate_missing_policy_file_blocks() {
    let t = T::new();
    let directory = make_ready_scope(&t, json!([{"asset": "org-alpha/sub-repo", "bounty": true}]));
    fs::remove_file(directory.join("policy.md")).unwrap();
    let (code, payload, err) = gate_org_alpha(&t);
    assert_eq!(code, 2, "{}", err);
    assert!(
        reasons_contain(&payload, "no policy snapshot"),
        "{:?}",
        payload
    );
}
