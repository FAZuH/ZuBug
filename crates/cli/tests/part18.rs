mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const REF: &str = "hackerone/acme/x";
const REF_B: &str = "hackerone/acme/y";

fn setup_finding(t: &T, slug_ref: &str) -> PathBuf {
    let dir = t.root.join(format!("findings/{}", slug_ref));
    t.write_text(&dir.join("FORM.md"), "form\n");
    dir
}

fn finding_with_program(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", REF, "--title", "Gc bug"]);
    let dir = setup_finding(t, REF);
    // Dedup counts files in `.git` too, and these tests count their own bytes.
    fs::remove_dir_all(dir.join(".git")).unwrap();
    dir
}

fn terminate_finding(t: &T, reference: &str) {
    t.zb_ok(&["finding", "set", reference, "state=submitted"]);
}

fn plant_build(dir: &Path) -> PathBuf {
    let nm = dir.join(".scratch/node_modules/pkg/index.js");
    t_write(dir, &nm);
    nm
}

fn t_write(_dir: &Path, path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, b"build-output-bytes").unwrap();
}

fn inode_of(path: &Path) -> (u64, u64) {
    let m = fs::metadata(path).unwrap();
    (m.dev(), m.ino())
}

#[test]
fn gc_plan_never_writes_and_reports_four_sections() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    plant_build(&dir);
    let raw = dir.join(".scratch/video/raw.mp4");
    if let Some(p) = raw.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(&raw, b"raw-bytes").unwrap();
    let dup_a = dir.join(".scratch/payload/a.bin");
    let dup_b = dir.join(".scratch/captures/b.bin");
    for p in [&dup_a, &dup_b] {
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, b"duplicate-content-1234567890").unwrap();
    }
    let before = tree_snapshot(&t.root);
    let out = t.zb_ok(&["gc", "plan", "--min-bytes", "1", "--json"]);
    let after = tree_snapshot(&t.root);
    assert_eq!(before, after, "gc plan must leave the store byte-identical");
    let plan: Value = serde_json::from_str(&out).unwrap();
    let dups = plan["duplicates"].as_array().expect("duplicates array");
    let group = dups
        .iter()
        .find(|g| g["size"] == json!(28))
        .expect("dup group of 28 bytes");
    assert_eq!(group["path_count"], json!(2));
    assert_eq!(group["reclaimable_bytes"], json!(28));
    assert!(group["sha256"].as_str().unwrap().len() == 64);
    let cands = plan["sweep_candidates"].as_array().expect("candidates");
    let build = cands
        .iter()
        .find(|c| c["category"] == "build")
        .expect("build candidate");
    assert_eq!(build["state"], json!("submitted"));
    assert_eq!(build["terminal_date_source"], json!("closed"));
    assert!(build["terminal_date"].as_str().unwrap().len() == 10);
    assert!(build["retention_eligible_after"].as_str().unwrap().len() == 10);
    assert!(build["bytes"].as_u64().unwrap() > 0);
    assert!(cands.iter().any(|c| c["category"] == "raw-video"));
    assert!(plan["clone_groups"].is_array());
    assert!(plan["regenerable_registered"].is_array());
    assert!(plan["regenerable_legacy"].is_array());

    let text = t.zb_ok(&["gc", "plan", "--min-bytes", "1"]);
    for header in [
        "Exact-duplicate groups",
        "Terminal sweep candidates by category",
        "Clone groups by remote",
        "Regenerable cache directories",
    ] {
        assert!(
            text.contains(header),
            "text plan missing section {header}: {text}"
        );
    }
    assert_eq!(
        tree_snapshot(&t.root),
        before,
        "text plan also writes nothing"
    );
}

#[test]
fn gc_plan_default_retention_14_and_cli_override() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    plant_build(&dir);
    let out = t.zb_ok(&["gc", "plan", "--json"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(plan["retention_days"], json!(14));
    let build = plan["sweep_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["category"] == "build")
        .expect("build");
    assert_eq!(build["eligible"], json!(false));
    assert_eq!(build["retention_elapsed"], json!(false));

    let out0 = t.zb_ok(&["gc", "plan", "--json", "--retention-days", "0"]);
    let plan0: Value = serde_json::from_str(&out0).unwrap();
    assert_eq!(plan0["retention_days"], json!(0));
    let build0 = plan0["sweep_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["category"] == "build")
        .expect("build0");
    assert_eq!(build0["eligible"], json!(true));
    assert_eq!(build0["retention_elapsed"], json!(true));
}

#[test]
fn gc_dedup_hardlinks_preserves_bytes_and_is_idempotent() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let a = dir.join(".scratch/payload/a.bin");
    let b = dir.join(".scratch/other/b.bin");
    for p in [&a, &b] {
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, b"same-bytes-for-dedup").unwrap();
    }
    assert_ne!(inode_of(&a), inode_of(&b));
    let out = t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["reclaimed_bytes"], json!(20));
    assert_eq!(fs::read(&a).unwrap(), b"same-bytes-for-dedup".to_vec());
    assert_eq!(fs::read(&b).unwrap(), b"same-bytes-for-dedup".to_vec());
    assert_eq!(
        inode_of(&a),
        inode_of(&b),
        "dedup must leave one inode per group"
    );
    let sha = sha256_hex(b"same-bytes-for-dedup");
    let cas = t.root.join(format!("objects/sha256/{}/{}", &sha[..2], sha));
    assert!(cas.is_file(), "CAS object missing at {}", cas.display());
    assert_eq!(inode_of(&cas), inode_of(&a));

    let out2 = t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let report2: Value = serde_json::from_str(&out2).unwrap();
    assert_eq!(
        report2["reclaimed_bytes"],
        json!(0),
        "second dedup run reclaims 0 (idempotent)"
    );
    assert_eq!(fs::read(&a).unwrap(), b"same-bytes-for-dedup".to_vec());
}

fn dup_group_of_size(plan: &Value, size: usize) -> Value {
    plan["duplicates"]
        .as_array()
        .expect("duplicates array")
        .iter()
        .find(|g| g["size"] == json!(size))
        .unwrap_or_else(|| panic!("no duplicate group of {size} bytes: {plan}"))
        .clone()
}

#[test]
fn gc_plan_reports_zero_for_already_hardlinked_duplicates() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let a = dir.join(".scratch/payload/a.bin");
    let b = dir.join(".scratch/captures/b.bin");
    fs::create_dir_all(a.parent().unwrap()).unwrap();
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    let content = b"already-hardlinked-duplicate";
    fs::write(&a, content).unwrap();
    fs::hard_link(&a, &b).unwrap();
    assert_eq!(inode_of(&a), inode_of(&b), "fixture must share one inode");

    let out = t.zb_ok(&["gc", "plan", "--min-bytes", "1", "--json"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    let group = dup_group_of_size(&plan, content.len());
    assert_eq!(group["path_count"], json!(2));
    assert_eq!(group["reclaimable_bytes"], json!(0));
    assert_eq!(group["distinct_inodes"], json!(1));
    assert_eq!(group["cross_device_paths"], json!(0));

    let out = t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["reclaimed_bytes"],
        json!(0),
        "plan must not promise bytes dedup cannot reclaim"
    );
}

#[test]
fn gc_plan_counts_a_fresh_duplicate_pair() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let a = dir.join(".scratch/payload/a.bin");
    let b = dir.join(".scratch/captures/b.bin");
    fs::create_dir_all(a.parent().unwrap()).unwrap();
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    let content = b"fresh-duplicate-pair";
    fs::write(&a, content).unwrap();
    fs::write(&b, content).unwrap();
    assert_ne!(
        inode_of(&a),
        inode_of(&b),
        "fixture must not share an inode"
    );

    let out = t.zb_ok(&["gc", "plan", "--min-bytes", "1", "--json"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    let group = dup_group_of_size(&plan, content.len());
    assert_eq!(group["path_count"], json!(2));
    assert_eq!(group["reclaimable_bytes"], json!(content.len() as u64));
    assert_eq!(group["distinct_inodes"], json!(2));
    assert_eq!(group["cross_device_paths"], json!(0));
}

#[test]
fn gc_plan_counts_nothing_cross_device() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let shm = Path::new("/dev/shm");
    if !shm.is_dir() {
        eprintln!("skip gc_plan_counts_nothing_cross_device: /dev/shm is not a directory");
        return;
    }
    let cache = shm.join(format!(
        "zb-gc-cross-device-{}",
        t.tmp
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
    ));
    let _ = fs::remove_dir_all(&cache);
    if let Err(e) = fs::create_dir_all(&cache) {
        eprintln!(
            "skip gc_plan_counts_nothing_cross_device: cannot write {}: {e}",
            cache.display()
        );
        return;
    }
    t.own_cleanup(cache.clone());
    let content = b"cross-device-duplicate";
    let a = dir.join(".scratch/payload/a.bin");
    fs::create_dir_all(a.parent().unwrap()).unwrap();
    fs::write(&a, content).unwrap();
    let b = cache.join("b.bin");
    fs::write(&b, content).unwrap();
    if inode_of(&a).0 == inode_of(&b).0 {
        eprintln!("skip gc_plan_counts_nothing_cross_device: /dev/shm is not a separate device");
        return;
    }
    let cache_env = cache.to_str().unwrap();
    let out = t.zb_ok_env(
        &["gc", "plan", "--min-bytes", "1", "--json"],
        &[("ZUBUG_CACHE", cache_env)],
    );
    let plan: Value = serde_json::from_str(&out).unwrap();
    let group = dup_group_of_size(&plan, content.len());
    assert_eq!(group["path_count"], json!(2));
    assert_eq!(group["reclaimable_bytes"], json!(0));
    assert_eq!(group["distinct_inodes"], json!(2));
    assert_eq!(group["cross_device_paths"], json!(1));

    let out = t.zb_ok_env(
        &["gc", "dedup", "--min-bytes", "1", "--json"],
        &[("ZUBUG_CACHE", cache_env)],
    );
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["reclaimed_bytes"],
        json!(0),
        "plan must match what dedup can reclaim across devices"
    );
}

#[test]
fn gc_plan_targets_the_existing_cas_inode() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let a = dir.join(".scratch/payload/a.bin");
    let b = dir.join(".scratch/captures/b.bin");
    fs::create_dir_all(a.parent().unwrap()).unwrap();
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    let content = b"cas-target-multiplicity";
    let size = content.len() as u64;
    fs::write(&a, content).unwrap();
    fs::write(&b, content).unwrap();
    let out = t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["reclaimed_bytes"], json!(size));
    assert_eq!(inode_of(&a), inode_of(&b), "dedup must leave one inode");
    fs::remove_file(&a).unwrap();

    // Two copies sharing a second inode, sorted before the CAS path: the
    // existing CAS inode is the target, so the shared inode is reclaimable.
    // It counts once, not once per path: relinking both paths frees it once.
    let c = dir.join(".scratch/aaa/c.bin");
    let d = dir.join(".scratch/aaa/d.bin");
    fs::create_dir_all(c.parent().unwrap()).unwrap();
    fs::write(&c, content).unwrap();
    fs::hard_link(&c, &d).unwrap();
    assert_ne!(inode_of(&c), inode_of(&b), "fixture needs a second inode");

    let out = t.zb_ok(&["gc", "plan", "--min-bytes", "1", "--json"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    let group = dup_group_of_size(&plan, content.len());
    assert_eq!(group["path_count"], json!(3));
    assert_eq!(group["distinct_inodes"], json!(2));
    assert_eq!(group["reclaimable_bytes"], json!(size));

    let out = t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["reclaimed_bytes"],
        json!(size),
        "plan must match what dedup reclaims from the shared non-target inode"
    );
}

#[test]
fn gc_plan_counts_a_shared_non_target_inode_once() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let content = b"shared-non-target-inode";
    let size = content.len() as u64;
    let sha = sha256_hex(content);
    let cas = t.root.join(format!("objects/sha256/{}/{}", &sha[..2], sha));
    fs::create_dir_all(cas.parent().unwrap()).unwrap();
    fs::write(&cas, content).unwrap();

    let a = dir.join(".scratch/aaa/a.bin");
    let b = dir.join(".scratch/aaa/b.bin");
    fs::create_dir_all(a.parent().unwrap()).unwrap();
    fs::write(&a, content).unwrap();
    fs::hard_link(&a, &b).unwrap();
    assert_eq!(
        fs::metadata(&b).unwrap().nlink(),
        2,
        "fixture: X has 2 links"
    );
    assert_ne!(inode_of(&a), inode_of(&cas), "fixture needs X != target");

    // [target=CAS, X, X]: X is freed once, so the literal savings is size.
    let out = t.zb_ok(&["gc", "plan", "--min-bytes", "1", "--json"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    let group = dup_group_of_size(&plan, content.len());
    assert_eq!(group["path_count"], json!(2));
    assert_eq!(group["distinct_inodes"], json!(1));
    assert_eq!(group["reclaimable_bytes"], json!(size));

    let out = t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["reclaimed_bytes"],
        json!(size),
        "dedup must count the shared inode once, agreeing with the plan"
    );
    assert_eq!(inode_of(&a), inode_of(&cas));
    assert_eq!(inode_of(&b), inode_of(&cas));
}

#[test]
fn gc_plan_reports_nothing_when_the_cas_object_is_corrupt() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let a = dir.join(".scratch/payload/a.bin");
    let b = dir.join(".scratch/captures/b.bin");
    fs::create_dir_all(a.parent().unwrap()).unwrap();
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    let content = b"corrupt-cas-content";
    fs::write(&a, content).unwrap();
    fs::write(&b, content).unwrap();
    t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let sha = sha256_hex(content);
    let cas = t.root.join(format!("objects/sha256/{}/{}", &sha[..2], sha));
    let corrupt = cas.with_file_name("corrupt.tmp");
    fs::write(&corrupt, b"not the group content").unwrap();
    fs::rename(&corrupt, &cas).unwrap();

    let c = dir.join(".scratch/other/c.bin");
    fs::create_dir_all(c.parent().unwrap()).unwrap();
    fs::write(&c, content).unwrap();

    let out = t.zb_ok(&["gc", "plan", "--min-bytes", "1", "--json"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    let group = dup_group_of_size(&plan, content.len());
    assert_eq!(
        group["reclaimable_bytes"],
        json!(0),
        "a corrupt CAS object makes dedup refuse the group"
    );

    let out = t.zb_ok(&["gc", "dedup", "--min-bytes", "1", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["reclaimed_bytes"], json!(0));
    let skipped = report["skipped"].as_array().expect("skipped array");
    assert!(
        skipped
            .iter()
            .any(|s| s["reason"] == json!("cas hash mismatch")),
        "dedup must refuse the group: {report}"
    );
}

#[test]
fn gc_sweep_refuses_without_category() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let built = plant_build(&dir);
    let (code, _out, err) = t.run(&["gc", "sweep", "--retention-days", "0"]);
    assert_ne!(code, 0, "sweep without a category must refuse");
    for cat in [
        "build",
        "payload-work",
        "raw-video",
        "review-media",
        "scratch-temp",
        "clone-worktree",
        "cache-build",
    ] {
        assert!(err.contains(cat), "refusal must list category {cat}: {err}");
    }
    assert!(built.exists(), "refused sweep deletes nothing");
}

#[test]
fn gc_sweep_dry_run_and_real_run_respect_keep_list() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let built = plant_build(&dir);
    let sentinel = dir.join(".scratch/node_modules/REPORT.md");
    fs::write(&sentinel, b"keep me\n").unwrap();
    let report = dir.join("REPORT.md");
    fs::write(&report, b"# report\n").unwrap();
    let evidence_file = dir.join(".scratch/evidence/payload.txt");
    if let Some(p) = evidence_file.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(&evidence_file, b"evidence\n").unwrap();
    let final_mp4 = dir.join(".scratch/video/final.mp4");
    if let Some(p) = final_mp4.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(&final_mp4, b"final\n").unwrap();

    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--dry-run",
        "--retention-days",
        "0",
    ]);
    assert!(built.exists(), "dry-run deletes nothing");
    assert!(sentinel.exists());

    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--retention-days",
        "0",
    ]);
    assert!(!built.exists(), "sweep deletes the build file");
    assert!(
        sentinel.exists(),
        "keep-list sentinel inside a swept dir must survive"
    );
    assert!(report.exists(), "REPORT.md is keep-list");
    assert!(evidence_file.exists(), "evidence payloads are keep-list");
    assert!(final_mp4.exists(), "final.mp4 is keep-list");
}

#[test]
fn gc_sweep_gates_non_terminal_and_unelapsed_retention() {
    let t = T::new();
    let dir = finding_with_program(&t);
    let built = plant_build(&dir);
    // Non-terminal (provisional): retention 0 must not make it eligible.
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--retention-days",
        "0",
    ]);
    assert!(built.exists(), "non-terminal record is never swept");
    // Terminal today: default retention (14) still blocks.
    terminate_finding(&t, REF);
    t.zb_ok(&["gc", "sweep", "--category", "build"]);
    assert!(built.exists(), "inside retention stays untouched");
    // Override to 0 releases the same record.
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--retention-days",
        "0",
    ]);
    assert!(!built.exists(), "retention override 0 makes it eligible");
}

#[test]
fn gc_sweep_approved_only_reads_config_categories() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let built = plant_build(&dir);
    let raw = dir.join(".scratch/video/raw.mp4");
    if let Some(p) = raw.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(&raw, b"raw\n").unwrap();
    let payload = dir.join(".scratch/payload/work.bin");
    if let Some(p) = payload.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(&payload, b"work\n").unwrap();

    // Empty approved list (default) deletes nothing.
    t.zb_ok(&["gc", "sweep", "--approved-only", "--retention-days", "0"]);
    assert!(built.exists() && raw.exists() && payload.exists());

    t.zb_ok(&["config", "set", "gc.sweep_categories=build,raw-video"]);
    t.zb_ok(&["gc", "sweep", "--approved-only", "--retention-days", "0"]);
    assert!(!built.exists(), "approved build swept");
    assert!(!raw.exists(), "approved raw-video swept");
    assert!(payload.exists(), "unapproved category untouched");
}

#[test]
fn gc_config_set_and_validation() {
    let t = T::new();
    t.init();
    t.zb_ok(&["config", "set", "gc.retention_days=30"]);
    let config = t.read_json(&t.root.join("config.json"));
    assert_eq!(config["gc"]["retention_days"], json!(30));
    let shown: Value = serde_json::from_str(&t.zb_ok(&["config", "show"])).unwrap();
    assert_eq!(shown["gc"]["retention_days"], json!(30));
    assert_eq!(shown["gc"]["sweep_categories"], json!([]));

    for bad in [
        "gc.retention_days=-1",
        "gc.retention_days=abc",
        "gc.sweep_categories=bogus",
    ] {
        let (code, _o, err) = t.run(&["config", "set", bad]);
        assert_eq!(code, 1, "bad gc config must fail: {bad}: {err}");
    }

    // Doctor surfaces a hand-corrupted gc block.
    t.write_json(
        &t.root.join("config.json"),
        &json!({
            "workspace": null, "payout_gate": null, "installed": null, "releases": [],
            "gc": {"retention_days": -3, "sweep_categories": ["bogus"]}
        }),
    );
    let (code, dout, _err) = t.run(&["doctor", "--json"]);
    assert_ne!(code, 0);
    let payload: Value = serde_json::from_str(&dout).unwrap();
    let errors = payload["errors"].as_array().unwrap();
    assert!(
        errors
            .iter()
            .any(|e| e.as_str().unwrap_or("").contains("gc")),
        "doctor names gc problems: {dout}"
    );
}

#[test]
fn gc_terminal_stamp_on_set_transition_and_clears_on_reopen() {
    let t = T::new();
    let _dir = finding_with_program(&t);
    let today = utc_now()[..10].to_string();
    let rec = t.read_json(&t.root.join("findings/hackerone/acme/x"));
    assert_eq!(rec["closed"], json!(null));
    terminate_finding(&t, REF);
    let rec = t.read_json(&t.root.join("findings/hackerone/acme/x"));
    assert_eq!(
        rec["closed"],
        json!(today.clone()),
        "set to terminal stamps closed=today"
    );
    t.zb_ok(&["finding", "set", REF, "state=duplicate"]);
    let rec = t.read_json(&t.root.join("findings/hackerone/acme/x"));
    assert_eq!(
        rec["closed"],
        json!(today.clone()),
        "terminal->terminal keeps the first stamp"
    );
    t.zb_ok(&["finding", "set", REF, "state=provisional"]);
    let rec = t.read_json(&t.root.join("findings/hackerone/acme/x"));
    assert_eq!(
        rec["closed"],
        json!(null),
        "reopen clears the terminal stamp"
    );
}

#[test]
fn gc_sweep_finding_filter_limits_scope() {
    let t = T::new();
    let dir = finding_with_program(&t);
    t.zb_ok(&["finding", "new", REF_B, "--title", "Other bug"]);
    let dir_b = setup_finding(&t, REF_B);
    terminate_finding(&t, REF);
    terminate_finding(&t, REF_B);
    let built_a = plant_build(&dir);
    let built_b = plant_build(&dir_b);
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--finding",
        REF,
        "--retention-days",
        "0",
    ]);
    assert!(!built_a.exists());
    assert!(built_b.exists(), "unfiltered finding B untouched");
}

#[test]
fn gc_plan_cache_registry_pin_seam() {
    let t = T::new();
    let _dir = finding_with_program(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&["hunt", "set", "lane1", "state=closed-positive"]);
    let cache = t.tmp.join("cache");
    let w1 = cache.join("clones/worktrees/lane1/w1");
    let w2 = cache.join("clones/worktrees/lane1/w2");
    for w in [&w1, &w2] {
        fs::create_dir_all(w).unwrap();
        fs::write(w.join("file.txt"), b"worktree\n").unwrap();
    }
    let legacy = cache.join("legacyclone/node_modules/pkg/index.js");
    if let Some(p) = legacy.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(&legacy, b"legacy build\n").unwrap();
    t.write_json(&cache.join("registry.json"), &json!({"entries": [
        {"path": "clones/worktrees/lane1/w1", "kind": "worktree", "pinned": true, "owner_hunt": "lane1"},
        {"path": "clones/worktrees/lane1/w2", "kind": "worktree", "pinned": false, "owner_hunt": "lane1"}
    ]}));

    let out = t.zb_ok_env(
        &["gc", "plan", "--json", "--retention-days", "0"],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    let plan: Value = serde_json::from_str(&out).unwrap();
    let cands = plan["sweep_candidates"].as_array().unwrap();
    let pinned = cands
        .iter()
        .find(|c| {
            c["category"] == "clone-worktree" && c["path"].as_str().unwrap_or("").ends_with("w1")
        })
        .expect("pinned candidate row");
    assert_eq!(pinned["eligible"], json!(false));
    let open_wt = cands
        .iter()
        .find(|c| {
            c["category"] == "clone-worktree" && c["path"].as_str().unwrap_or("").ends_with("w2")
        })
        .expect("unpinned candidate row");
    assert_eq!(open_wt["eligible"], json!(true));
    let legacy_rows = plan["regenerable_legacy"].as_array().unwrap();
    assert!(
        legacy_rows
            .iter()
            .any(|r| r["path"].as_str().unwrap_or("").contains("legacyclone")),
        "legacy build is plan-only: {legacy_rows:?}"
    );

    t.zb_ok_env(
        &[
            "gc",
            "sweep",
            "--category",
            "clone-worktree",
            "--retention-days",
            "0",
        ],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    assert!(w1.exists(), "pinned worktree never swept");
    assert!(!w2.exists(), "unpinned terminal-owner worktree swept");
    assert!(
        legacy.exists(),
        "legacy cache build untouched by clone-worktree sweep"
    );
}

#[test]
fn gc_unknown_category_and_help() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let built = plant_build(&dir);
    let (code, _o, err) = t.run(&[
        "gc",
        "sweep",
        "--category",
        "bogus",
        "--retention-days",
        "0",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("bogus"), "{}", err);
    assert!(built.exists());
    let (code, out, _err) = t.run(&["gc", "plan", "--help"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("--retention-days"),
        "plan help names retention-days: {out}"
    );
    assert!(
        out.contains("--min-bytes"),
        "plan help names min-bytes: {out}"
    );
}

#[test]
fn gc_registry_traversal_entries_never_candidates() {
    let t = T::new();
    let _dir = finding_with_program(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&["hunt", "set", "lane1", "state=closed-positive"]);
    let cache = t.tmp.join("cache");
    let w2 = cache.join("clones/worktrees/lane1/w2");
    fs::create_dir_all(&w2).unwrap();
    fs::write(w2.join("file.txt"), b"worktree\n").unwrap();
    fs::write(cache.join("keepme.txt"), b"cache root file\n").unwrap();
    let outside = t.tmp.join("evil-outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("evil.txt"), b"outside\n").unwrap();
    let abs_target = cache.join("abs-evil");
    fs::create_dir_all(&abs_target).unwrap();
    fs::write(abs_target.join("abs.txt"), b"abs\n").unwrap();
    t.write_json(
        &cache.join("registry.json"),
        &json!({"entries": [
            {"path": "", "kind": "worktree", "pinned": false, "owner_hunt": "lane1"},
            {"path": "../evil-outside", "kind": "worktree", "pinned": false, "owner_hunt": "lane1"},
            {"path": abs_target.display().to_string(), "kind": "worktree", "pinned": false, "owner_hunt": "lane1"},
            {"path": "clones/worktrees/lane1/w2", "kind": "worktree", "pinned": false, "owner_hunt": "lane1"}
        ]}),
    );
    let out = t.zb_ok_env(
        &["gc", "plan", "--json", "--retention-days", "0"],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    let plan: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        plan["skipped_registry_entries"],
        json!(3),
        "traversal registry entries are skipped and counted: {plan}"
    );
    let cands = plan["sweep_candidates"].as_array().unwrap();
    let wt_rows: Vec<&Value> = cands
        .iter()
        .filter(|c| c["category"] == "clone-worktree")
        .collect();
    assert_eq!(
        wt_rows.len(),
        1,
        "only the valid worktree is a candidate: {cands:?}"
    );
    assert!(wt_rows[0]["path"].as_str().unwrap().ends_with("w2"));
    assert_eq!(wt_rows[0]["eligible"], json!(true));

    t.zb_ok_env(
        &[
            "gc",
            "sweep",
            "--category",
            "clone-worktree",
            "--retention-days",
            "0",
        ],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    assert!(!w2.exists(), "valid worktree swept");
    assert!(
        outside.join("evil.txt").is_file(),
        "../ entry never deletes outside the cache"
    );
    assert!(
        abs_target.join("abs.txt").is_file(),
        "absolute entry never becomes a candidate"
    );
    assert!(
        cache.join("keepme.txt").is_file(),
        "empty-path entry never targets the cache root"
    );
}

#[test]
fn gc_build_category_requires_scratch_anchor() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let root_target = dir.join("target/root.txt");
    let root_nm = dir.join("node_modules/root.txt");
    plant_build(&dir);
    let deep_target = dir.join(".scratch/sub/target/deep.txt");
    for p in [&root_target, &root_nm, &deep_target] {
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, b"bytes\n").unwrap();
    }
    let out = t.zb_ok(&["gc", "plan", "--json", "--retention-days", "0"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    let builds: Vec<String> = plan["sweep_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["category"] == "build")
        .map(|c| c["path"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(
        builds.iter().any(|p| p.contains(".scratch/node_modules")),
        "scratch node_modules is a build candidate: {builds:?}"
    );
    assert!(
        builds.iter().any(|p| p.contains(".scratch/sub/target")),
        "nested scratch target is a build candidate: {builds:?}"
    );
    assert!(
        builds.iter().all(|p| p.contains("/.scratch/")),
        "no build candidate outside .scratch: {builds:?}"
    );

    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--retention-days",
        "0",
    ]);
    assert!(
        root_target.is_file(),
        "root-level target survives build sweep"
    );
    assert!(
        root_nm.is_file(),
        "root-level node_modules survives build sweep"
    );
    assert!(!dir.join(".scratch/node_modules/pkg/index.js").exists());
    assert!(!deep_target.exists(), "scratch target swept");
}

#[test]
fn gc_sweep_locked_file_failure_counts_and_exits_nonzero() {
    use std::os::unix::fs::PermissionsExt;
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let built = plant_build(&dir);
    let pkg_dir = built.parent().unwrap().to_path_buf();
    fs::set_permissions(&pkg_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let (code, out, err) = t.run_env(
        &[
            "gc",
            "sweep",
            "--category",
            "build",
            "--retention-days",
            "0",
            "--json",
        ],
        &[],
    );
    fs::set_permissions(&pkg_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        code, 1,
        "a failed removal exits nonzero: out={out} err={err}"
    );
    assert!(built.is_file(), "locked file survives");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["swept_bytes"],
        json!(0),
        "unremoved bytes are not counted swept: {report}"
    );
    assert_eq!(report["deleted_count"], json!(0));
    let errors = report["errors"].as_array().expect("errors array");
    assert!(
        errors
            .iter()
            .any(|e| e["path"].as_str().unwrap_or("").ends_with("index.js")),
        "failure names the locked file: {report}"
    );
    assert!(err.contains("failed"), "stderr surfaces the failure: {err}");
}

#[test]
fn gc_sweep_overlap_counts_unique_bytes_once() {
    let t = T::new();
    let _dir = finding_with_program(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&["hunt", "set", "lane1", "state=closed-positive"]);
    let cache = t.tmp.join("cache");
    let w2 = cache.join("clones/worktrees/lane1/w2");
    let index = w2.join("node_modules/pkg/index.js");
    if let Some(p) = index.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(&index, b"build-output-bytes").unwrap();
    fs::write(w2.join("file.txt"), b"worktree\n").unwrap();
    t.write_json(
        &cache.join("registry.json"),
        &json!({"entries": [
            {"path": "clones/worktrees/lane1/w2", "kind": "worktree", "pinned": false, "owner_hunt": "lane1"}
        ]}),
    );
    let out = t.zb_ok_env(
        &[
            "gc",
            "sweep",
            "--category",
            "clone-worktree",
            "--category",
            "cache-build",
            "--retention-days",
            "0",
            "--json",
        ],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["candidate_count"],
        json!(1),
        "contained cache-build row dropped: {report}"
    );
    assert_eq!(
        report["swept_bytes"],
        json!(27),
        "9 + 18 unique bytes counted once: {report}"
    );
    assert_eq!(report["deleted_count"], json!(1));
    assert!(!w2.exists(), "worktree gone after one deletion pass");
}

#[test]
fn gc_sweep_payload_work_category() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let work = dir.join(".scratch/payload/work.bin");
    let sentinel = dir.join(".scratch/payload/REPORT.md");
    let rig = dir.join(".scratch/rigs/rig.py");
    for p in [&work, &sentinel, &rig] {
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, b"payload\n").unwrap();
    }
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--retention-days",
        "0",
    ]);
    assert!(
        work.is_file() && rig.is_file(),
        "unapproved category untouched"
    );
    t.zb_ok(&["config", "set", "gc.sweep_categories=payload-work"]);
    t.zb_ok(&["gc", "sweep", "--approved-only", "--retention-days", "0"]);
    assert!(!work.exists(), "payload-work swept under approved-only");
    assert!(!rig.exists(), "rigs payload swept");
    assert!(
        sentinel.is_file(),
        "keep-list sentinel inside payload dir survives"
    );
}

#[test]
fn gc_sweep_scratch_temp_category() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let cap = dir.join(".scratch/captures/cap.bin");
    let log = dir.join(".scratch/logs/app.log");
    let sentinel = dir.join(".scratch/captures/REPORT.md");
    for p in [&cap, &log, &sentinel] {
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, b"temp\n").unwrap();
    }
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--retention-days",
        "0",
    ]);
    assert!(
        cap.is_file() && log.is_file(),
        "unapproved category untouched"
    );
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "scratch-temp",
        "--retention-days",
        "0",
    ]);
    assert!(!cap.exists(), "captures swept");
    assert!(!log.exists(), "logs swept as scratch-temp");
    assert!(
        sentinel.is_file(),
        "keep-list sentinel inside captures survives"
    );
}

#[test]
fn gc_sweep_review_media_category() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let round = dir.join(".scratch/video/review/1");
    let frame = round.join("frames/f1.jpg");
    let still = round.join("still.jpg");
    let review = round.join("REVIEW.md");
    let critique = round.join("CRITIQUE.md");
    for p in [&frame, &still, &review, &critique] {
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, b"media\n").unwrap();
    }
    let out = t.zb_ok(&["gc", "plan", "--json", "--retention-days", "0"]);
    let plan: Value = serde_json::from_str(&out).unwrap();
    assert!(
        plan["sweep_candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["category"] == "review-media"),
        "review-media candidate planned: {plan}"
    );
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "build",
        "--retention-days",
        "0",
    ]);
    assert!(frame.is_file(), "unapproved category untouched");
    t.zb_ok(&[
        "gc",
        "sweep",
        "--category",
        "review-media",
        "--retention-days",
        "0",
    ]);
    assert!(!frame.exists(), "frames swept");
    assert!(!still.exists(), "stills swept");
    assert!(review.is_file(), "REVIEW.md text round stays");
    assert!(critique.is_file(), "CRITIQUE.md text round stays");
}

#[test]
fn gc_sweep_cache_build_category() {
    let t = T::new();
    let _dir = finding_with_program(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&["hunt", "set", "lane1", "state=closed-positive"]);
    let cache = t.tmp.join("cache");
    let w2 = cache.join("clones/worktrees/lane1/w2");
    let index = w2.join("node_modules/pkg/index.js");
    let sentinel = w2.join("node_modules/REPORT.md");
    let src = w2.join("src.txt");
    for p in [&index, &sentinel, &src] {
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, b"cachebuild\n").unwrap();
    }
    t.write_json(
        &cache.join("registry.json"),
        &json!({"entries": [
            {"path": "clones/worktrees/lane1/w2", "kind": "worktree", "pinned": false, "owner_hunt": "lane1"}
        ]}),
    );
    let hunt_dir_name = fs::read_dir(t.root.join("hunts"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .next()
        .expect("hunt dir");
    let out = t.zb_ok_env(
        &[
            "gc",
            "plan",
            "--json",
            "--retention-days",
            "0",
            "--hunt",
            &hunt_dir_name,
        ],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    let plan: Value = serde_json::from_str(&out).unwrap();
    let cb = plan["sweep_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["category"] == "cache-build")
        .expect("cache-build candidate under full hunt dir-name filter (O7)");
    assert_eq!(cb["eligible"], json!(true));

    t.zb_ok_env(
        &[
            "gc",
            "sweep",
            "--category",
            "build",
            "--retention-days",
            "0",
        ],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    assert!(
        index.is_file(),
        "finding build category never touches cache builds"
    );
    t.zb_ok_env(
        &[
            "gc",
            "sweep",
            "--category",
            "cache-build",
            "--retention-days",
            "0",
            "--hunt",
            &hunt_dir_name,
        ],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    assert!(!index.exists(), "cache-build swept");
    assert!(
        sentinel.is_file(),
        "keep-list sentinel inside cache build survives"
    );
    assert!(
        src.is_file(),
        "non-build worktree files survive cache-build sweep"
    );
    assert!(w2.is_dir(), "worktree itself survives cache-build sweep");
}

#[test]
fn gc_sweep_empty_category_refused() {
    let t = T::new();
    let dir = finding_with_program(&t);
    terminate_finding(&t, REF);
    let built = plant_build(&dir);
    let (code, _out, err) = t.run(&["gc", "sweep", "--category", "", "--retention-days", "0"]);
    assert_ne!(code, 0, "empty --category must refuse");
    assert!(
        err.contains("build"),
        "refusal lists known categories: {err}"
    );
    assert!(built.exists(), "refused sweep deletes nothing");
}

#[test]
fn gc_pinned_basis_says_pinned_when_unelapsed() {
    let t = T::new();
    let _dir = finding_with_program(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&["hunt", "set", "lane1", "state=closed-positive"]);
    let cache = t.tmp.join("cache");
    let w1 = cache.join("clones/worktrees/lane1/w1");
    fs::create_dir_all(&w1).unwrap();
    fs::write(w1.join("file.txt"), b"worktree\n").unwrap();
    t.write_json(
        &cache.join("registry.json"),
        &json!({"entries": [
            {"path": "clones/worktrees/lane1/w1", "kind": "worktree", "pinned": true, "owner_hunt": "lane1"}
        ]}),
    );
    let out = t.zb_ok_env(
        &["gc", "plan", "--json"],
        &[("ZUBUG_CACHE", cache.to_str().unwrap())],
    );
    let plan: Value = serde_json::from_str(&out).unwrap();
    let pinned = plan["sweep_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["category"] == "clone-worktree")
        .expect("pinned candidate row under default retention");
    assert_eq!(pinned["eligible"], json!(false));
    assert_eq!(pinned["basis"], json!("plan-only: pinned"));
}
