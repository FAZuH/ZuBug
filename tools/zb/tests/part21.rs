mod common;
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn registry_finding_with_program(t: &T) -> PathBuf {
    t.init();
    t.program("hackerone/acme", &[]);
    t.zb_ok(&["finding", "new", "hackerone/acme/x", "--title", "Gc bug"]);
    let dir = t.root.join("findings/hackerone/acme/x");
    t.write_text(&dir.join("FORM.md"), "form\n");
    dir
}

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn cache_env(cache: &Path) -> [(&str, &str); 1] {
    [("ZUBUG_CACHE", cache.to_str().unwrap())]
}

fn register(t: &T, cache: &Path, args: &[&str]) -> String {
    let mut full: Vec<&str> = vec!["gc", "register"];
    full.extend(args.iter().copied());
    full.push("--json");
    t.zb_ok_env(&full, &cache_env(cache))
}

#[test]
fn gc_register_roundtrip_upsert_preserves_pin_and_updates_head() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let expected_hash = sha256_hex(b"https://example.com/Owner/Repo")[..16].to_string();
    let out = register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/x.git",
            "--kind",
            "mirror",
            "--remote",
            "https://Example.COM/Owner/Repo.git/",
            "--head",
            HEAD_A,
        ],
    );
    let entry: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(entry["path"], json!("clones/mirrors/x.git"));
    assert_eq!(entry["kind"], json!("mirror"));
    assert_eq!(entry["remote_hash"], json!(expected_hash));
    assert_eq!(entry["head"], json!(HEAD_A));
    assert_eq!(entry["owner_hunt"], Value::Null);
    assert_eq!(entry["owner_program"], Value::Null);
    assert_eq!(entry["pinned"], json!(false));
    assert_eq!(entry["pin_reason"], Value::Null);
    let last_use = entry["last_use"].as_str().unwrap();
    assert_eq!(last_use.len(), 10, "last_use is a date: {last_use}");

    let file: Value =
        serde_json::from_str(&fs::read_to_string(cache.join("registry.json")).unwrap()).unwrap();
    assert_eq!(file["version"], json!(1));
    assert_eq!(file["entries"].as_array().unwrap().len(), 1);

    // Re-register (fetch/use): head and last_use update; an omitted --pin
    // preserves the existing pin instead of silently clearing it.
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/x",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/Owner/Repo",
            "--owner-hunt",
            "lane1",
            "--head",
            HEAD_A,
            "--pin",
            "--pin-reason",
            "keep for review",
        ],
    );
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/x",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/Owner/Repo.git",
            "--head",
            HEAD_B,
        ],
    );
    let list_out = t.zb_ok_env(&["gc", "registry", "list", "--json"], &cache_env(&cache));
    let list: Value = serde_json::from_str(&list_out).unwrap();
    let entries = list["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "upsert by path, no duplicate: {list}");
    let wt = entries
        .iter()
        .find(|e| e["path"] == json!("clones/worktrees/lane1/x"))
        .unwrap();
    assert_eq!(wt["head"], json!(HEAD_B));
    assert_eq!(wt["pinned"], json!(true), "omitted --pin preserves pin");
    assert_eq!(wt["pin_reason"], json!("keep for review"));
    assert_eq!(wt["owner_hunt"], json!("lane1"));
    assert_eq!(wt["remote_hash"], json!(expected_hash));

    // Explicit --unpin clears the pin and its reason.
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/x",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/Owner/Repo",
            "--head",
            HEAD_A,
            "--unpin",
        ],
    );
    let list_out = t.zb_ok_env(&["gc", "registry", "list", "--json"], &cache_env(&cache));
    let list: Value = serde_json::from_str(&list_out).unwrap();
    let wt = list["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == json!("clones/worktrees/lane1/x"))
        .unwrap()
        .clone();
    assert_eq!(wt["pinned"], json!(false));
    assert_eq!(wt["pin_reason"], Value::Null);
}

#[test]
fn gc_register_url_variants_share_one_remote_hash() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let expected_hash = sha256_hex(b"https://example.com/Owner/Repo")[..16].to_string();
    let variants = [
        "https://Example.COM/Owner/Repo.git/",
        "HTTPS://example.com/Owner/Repo.git",
        "https://example.com/Owner/Repo/",
        "https://example.com/Owner/Repo///",
        "https://example.com/Owner/Repo",
    ];
    for (i, remote) in variants.iter().enumerate() {
        let path = format!("clones/mirrors/v{i}.git");
        let out = register(
            &t,
            &cache,
            &[
                "--path", &path, "--kind", "mirror", "--remote", remote, "--head", HEAD_A,
            ],
        );
        let entry: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            entry["remote_hash"],
            json!(expected_hash),
            "variant {remote} must hash like the canonical spelling"
        );
    }
    let other = register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/other.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/Owner/Other",
            "--head",
            HEAD_A,
        ],
    );
    let other_entry: Value = serde_json::from_str(&other).unwrap();
    assert_ne!(other_entry["remote_hash"], json!(expected_hash));

    let scp_a = register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/scp1.git",
            "--kind",
            "mirror",
            "--remote",
            "git@GitHub.COM:Owner/Repo.git/",
            "--head",
            HEAD_A,
        ],
    );
    let scp_b = register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/scp2.git",
            "--kind",
            "mirror",
            "--remote",
            "git@github.com:Owner/Repo",
            "--head",
            HEAD_A,
        ],
    );
    let scp_a: Value = serde_json::from_str(&scp_a).unwrap();
    let scp_b: Value = serde_json::from_str(&scp_b).unwrap();
    assert_eq!(scp_a["remote_hash"], scp_b["remote_hash"]);
    assert_eq!(
        scp_a["remote_hash"],
        json!(sha256_hex(b"git@github.com:Owner/Repo")[..16].to_string())
    );
}

#[test]
fn gc_register_rejects_traversal_bad_kind_and_writes_nothing() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    for args in [
        vec![
            "--path",
            "../evil",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
        vec![
            "--path",
            "/abs/path",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
        vec![
            "--path",
            "clones/mirrors/x.git",
            "--kind",
            "bogus",
            "--remote",
            "https://example.com/O/R",
        ],
        vec![
            "--path",
            "clones/mirrors/x.git",
            "--kind",
            "mirror",
            "--remote",
            "  ",
        ],
        vec![
            "--path",
            "",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
    ] {
        let mut full: Vec<&str> = vec!["gc", "register"];
        full.extend(args.iter().copied());
        let (code, _out, err) = t.run_env(&full, &cache_env(&cache));
        assert_ne!(code, 0, "register must refuse {args:?}");
        assert!(!err.is_empty(), "refusal explains itself: {args:?}");
    }
    assert!(
        !cache.join("registry.json").exists(),
        "a refused registration writes no registry file"
    );
}

#[test]
fn gc_invalid_registry_fails_closed_in_plan_register_and_doctor() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    fs::create_dir_all(&cache).unwrap();
    fs::write(
        cache.join("registry.json"),
        b"not json
",
    )
    .unwrap();
    let before = fs::read(cache.join("registry.json")).unwrap();

    let (code, _out, err) = t.run_env(&["gc", "plan", "--json"], &cache_env(&cache));
    assert_ne!(
        code, 0,
        "plan refuses an invalid registry instead of treating it as empty"
    );
    assert!(
        err.contains("registry"),
        "plan error names the registry: {err}"
    );

    let (code, _out, err) = t.run_env(
        &[
            "gc",
            "register",
            "--path",
            "clones/mirrors/x.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
        &cache_env(&cache),
    );
    assert_ne!(code, 0, "register refuses an invalid registry");
    assert!(
        err.contains("registry"),
        "register error names the registry: {err}"
    );
    assert_eq!(
        fs::read(cache.join("registry.json")).unwrap(),
        before,
        "invalid registry bytes are never silently overwritten"
    );

    let (code, out, _err) = t.run_env(&["doctor", "--json"], &cache_env(&cache));
    assert_ne!(code, 0, "doctor reports the invalid registry as an error");
    let report: Value = serde_json::from_str(&out).unwrap();
    let errors: Vec<String> = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        errors.iter().any(|e| e.contains("registry")),
        "doctor error names the registry: {errors:?}"
    );

    // An unsupported schema version fails closed the same way.
    t.write_json(
        &cache.join("registry.json"),
        &json!({"version": 99, "entries": []}),
    );
    let (code, _out, err) = t.run_env(&["gc", "plan", "--json"], &cache_env(&cache));
    assert_ne!(code, 0, "unsupported registry version refuses");
    assert!(err.contains("registry"), "{err}");
}

#[test]
fn gc_registry_list_empty_when_absent() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let out = t.zb_ok_env(&["gc", "registry", "list", "--json"], &cache_env(&cache));
    let list: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(list["entries"].as_array().unwrap().len(), 0);
    let text = t.zb_ok_env(&["gc", "registry", "list"], &cache_env(&cache));
    assert!(
        text.contains("registry"),
        "text list names the registry: {text}"
    );
    assert!(
        !cache.join("registry.json").exists(),
        "listing an absent registry creates nothing"
    );
}

#[test]
fn gc_plan_consumes_registered_synthetic_git_mirror_and_worktrees() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    t.zb_ok(&["hunt", "add", "lane1", "--program", "acme"]);
    t.zb_ok(&["hunt", "set", "lane1", "state=closed-positive"]);
    let cache = t.tmp.join("cache");

    // Synthetic local remote (file:// only; no real URL anywhere).
    let remote_src = t.tmp.join("remote-src");
    fs::create_dir_all(&remote_src).unwrap();
    run_git(&remote_src, &["init", "-q"]);
    fs::write(
        remote_src.join("code.txt"),
        b"code
",
    )
    .unwrap();
    run_git(&remote_src, &["add", "-A"]);
    run_git(
        &remote_src,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "one",
        ],
    );
    let remote_url = format!("file://{}", remote_src.display());
    let expected_hash = sha256_hex(remote_url.as_bytes())[..16].to_string();
    let mirror_rel = format!("clones/mirrors/{expected_hash}.git");
    let mirror_abs = cache.join(&mirror_rel);
    if let Some(parent) = mirror_abs.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let clone_out = Command::new("git")
        .args([
            "clone",
            "--mirror",
            "-q",
            &remote_url,
            &mirror_abs.display().to_string(),
        ])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("git clone --mirror");
    assert!(
        clone_out.status.success(),
        "mirror clone: {}",
        String::from_utf8_lossy(&clone_out.stderr)
    );
    let pinned_rel = format!("clones/worktrees/lane1/{expected_hash}");
    let pinned_abs = cache.join(&pinned_rel);
    let unpinned_rel = format!("clones/worktrees/lane1/{expected_hash}-extra");
    let unpinned_abs = cache.join(&unpinned_rel);
    for target in [&pinned_abs, &unpinned_abs] {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let clone_out = Command::new("git")
            .args(["clone", "-q", &remote_url, &target.display().to_string()])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .expect("git clone worktree");
        assert!(
            clone_out.status.success(),
            "worktree clone: {}",
            String::from_utf8_lossy(&clone_out.stderr)
        );
    }
    // Two different origin spellings of the one remote: without registry
    // grouping these land in two raw-URL groups, with it in one hash group.
    let spelling_a = format!("{remote_url}/");
    let spelling_b = format!("{remote_url}.git");
    for (target, spelling) in [(&pinned_abs, &spelling_a), (&unpinned_abs, &spelling_b)] {
        run_git(target, &["remote", "set-url", "origin", spelling]);
    }

    register(
        &t,
        &cache,
        &[
            "--path",
            &mirror_rel,
            "--kind",
            "mirror",
            "--remote",
            &remote_url,
        ],
    );
    register(
        &t,
        &cache,
        &[
            "--path",
            &pinned_rel,
            "--kind",
            "worktree",
            "--remote",
            &spelling_a,
            "--owner-hunt",
            "lane1",
            "--pin",
            "--pin-reason",
            "hold for review",
        ],
    );
    register(
        &t,
        &cache,
        &[
            "--path",
            &unpinned_rel,
            "--kind",
            "worktree",
            "--remote",
            &spelling_b,
            "--owner-hunt",
            "lane1",
        ],
    );

    let out = t.zb_ok_env(
        &["gc", "plan", "--json", "--retention-days", "0"],
        &cache_env(&cache),
    );
    let plan: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(plan["registry_present"], json!(true));
    let cands = plan["sweep_candidates"].as_array().unwrap();
    let pinned = cands
        .iter()
        .find(|c| c["category"] == "clone-worktree" && c["record"] == json!(pinned_rel))
        .expect("pinned worktree candidate row");
    assert_eq!(
        pinned["eligible"],
        json!(false),
        "pinned never eligible: {pinned}"
    );
    assert_eq!(pinned["pinned"], json!(true));
    let open = cands
        .iter()
        .find(|c| c["category"] == "clone-worktree" && c["record"] == json!(unpinned_rel))
        .expect("unpinned worktree candidate row");
    assert_eq!(open["eligible"], json!(true));
    assert!(
        cands
            .iter()
            .all(|c| c["path"] != json!(mirror_abs.display().to_string())),
        "a bare mirror is never a sweep candidate: {cands:?}"
    );
    let groups = plan["clone_groups"].as_array().unwrap();
    let merged: Vec<&Value> = groups
        .iter()
        .filter(|g| g["remote_hash"] == json!(expected_hash))
        .collect();
    assert_eq!(
        merged.len(),
        1,
        "URL spelling variants group under one registry hash, not one group per raw URL: {groups:?}"
    );
    assert_eq!(
        merged[0]["copy_count"],
        json!(3),
        "mirror plus both worktrees in the one hash group: {groups:?}"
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
        &cache_env(&cache),
    );
    assert!(pinned_abs.exists(), "pinned worktree never swept");
    assert!(
        !unpinned_abs.exists(),
        "unpinned terminal-owner worktree swept"
    );
    assert!(mirror_abs.exists(), "bare mirror survives worktree sweep");
}

fn git_line_text(repo: &Path) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "HEAD"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("git rev-parse");
    assert!(
        out.status.success(),
        "git rev-parse HEAD: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn register_err(t: &T, cache: &Path, args: &[&str]) -> String {
    let mut full: Vec<&str> = vec!["gc", "register"];
    full.extend(args.iter().copied());
    let (code, _out, err) = t.run_env(&full, &cache_env(cache));
    assert_ne!(code, 0, "register must refuse {args:?}");
    err
}

#[test]
fn gc_register_kind_constrains_path_layout() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let cases: Vec<Vec<&str>> = vec![
        vec![
            "--path",
            "clones",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R",
        ],
        vec![
            "--path",
            "clones/mirrors/x.git",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R",
        ],
        vec![
            "--path",
            "clones/worktrees/lane1/x",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
        vec![
            "--path",
            "clones/mirrors/x",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
        vec![
            "--path",
            "clones/worktrees/lane1",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R",
        ],
    ];
    for args in cases {
        register_err(&t, &cache, &args);
    }
    assert!(
        !cache.join("registry.json").exists(),
        "refused registrations write nothing"
    );
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/ok.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/ok",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
}

#[test]
fn gc_register_refuses_ancestor_overlap() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    // Strict layout prevents nesting among new entries, so overlap is a
    // legacy-registry migration case: a pre-existing entry that is an
    // ancestor of (or nested under) the path being registered.
    t.write_json(
        &cache.join("registry.json"),
        &json!({"version": 1, "entries": [
            {"path": "clones/worktrees/lane1", "kind": "worktree", "remote": "https://example.com/O/R", "pinned": false}
        ]}),
    );
    let err = register_err(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/a",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
    assert!(err.contains("overlaps"), "{err}");
    t.write_json(
        &cache.join("registry.json"),
        &json!({"version": 1, "entries": [
            {"path": "clones/worktrees/lane1/a/deep", "kind": "worktree", "remote": "https://example.com/O/R", "pinned": false}
        ]}),
    );
    let err = register_err(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/a",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
    assert!(err.contains("overlaps"), "{err}");
    // Same-path upsert stays allowed once the nested legacy entry is gone.
    t.write_json(
        &cache.join("registry.json"),
        &json!({"version": 1, "entries": [
            {"path": "clones/worktrees/lane1/a", "kind": "worktree", "remote": "https://example.com/O/R", "pinned": false}
        ]}),
    );
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/a",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R/",
            "--head",
            HEAD_B,
        ],
    );
}

#[test]
fn gc_register_head_must_be_full_sha_and_repo_derived() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    for bad in [
        "aaaa",
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        let err = register_err(
            &t,
            &cache,
            &[
                "--path",
                "clones/mirrors/h.git",
                "--kind",
                "mirror",
                "--remote",
                "https://example.com/O/R",
                "--head",
                bad,
            ],
        );
        assert!(err.contains("40-hex"), "{err}");
    }
    let plain = cache.join("clones/mirrors/plain.git");
    fs::create_dir_all(&plain).unwrap();
    let err = register_err(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/plain.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
    );
    assert!(
        err.contains("--head"),
        "non-repo dir needs an explicit head: {err}"
    );
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/plain.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
    // A real repo derives HEAD when --head is omitted.
    let real = cache.join("clones/mirrors/real.git");
    fs::create_dir_all(&real).unwrap();
    run_git(&real, &["init", "-q"]);
    fs::write(real.join("f.txt"), b"f\n").unwrap();
    run_git(&real, &["add", "-A"]);
    run_git(
        &real,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "one",
        ],
    );
    let out = register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/real.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
    );
    let entry: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(entry["head"], json!(git_line_text(&real)));
}

#[test]
fn gc_register_unpin_with_pin_reason_refused() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let err = register_err(
        &t,
        &cache,
        &[
            "--path",
            "clones/worktrees/lane1/u",
            "--kind",
            "worktree",
            "--remote",
            "https://example.com/O/R",
            "--unpin",
            "--pin-reason",
            "x",
        ],
    );
    assert!(err.contains("--pin-reason"), "{err}");
}

#[test]
fn gc_register_lock_refuses_live_lock_and_recovers() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    fs::create_dir_all(&cache).unwrap();
    let lock = cache.join(".registry.lock");
    fs::write(&lock, b"held\n").unwrap();
    let err = register_err(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/l.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
    assert!(err.contains("lock"), "{err}");
    assert!(
        !cache.join("registry.json").exists(),
        "locked-out write writes nothing"
    );
    fs::remove_file(&lock).unwrap();
    register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/l.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
    assert!(!lock.exists(), "lock released after write");
}

#[test]
fn gc_register_lock_serializes_concurrent_writers() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    fs::create_dir_all(&cache).unwrap();
    let mut children = vec![];
    for i in 0..4 {
        let path = format!("clones/mirrors/c{i}.git");
        children.push(
            Command::new(zb_bin())
                .arg("--root")
                .arg(&t.root)
                .args([
                    "gc",
                    "register",
                    "--path",
                    &path,
                    "--kind",
                    "mirror",
                    "--remote",
                    "https://example.com/Owner/Repo",
                    "--head",
                    HEAD_A,
                    "--json",
                ])
                .env("HOME", &t.home)
                .env("ZUBUG_DATA", "")
                .env("ZUBUG_CACHE", &cache)
                .env("USER", "tester")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let list_out = t.zb_ok_env(&["gc", "registry", "list", "--json"], &cache_env(&cache));
    let list: Value = serde_json::from_str(&list_out).unwrap();
    assert_eq!(
        list["entries"].as_array().unwrap().len(),
        4,
        "no lost updates: {list}"
    );
    assert!(!cache.join(".registry.lock").exists(), "lock released");
}

#[test]
fn gc_register_nonexistent_path_requires_head() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let err = register_err(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/absent.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
        ],
    );
    assert!(err.contains("--head"), "{err}");
    assert!(!cache.join("registry.json").exists());
    let out = register(
        &t,
        &cache,
        &[
            "--path",
            "clones/mirrors/absent.git",
            "--kind",
            "mirror",
            "--remote",
            "https://example.com/O/R",
            "--head",
            HEAD_A,
        ],
    );
    let entry: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(entry["head"], json!(HEAD_A));
}

#[test]
fn gc_plan_legacy_owner_dir_is_not_a_worktree_candidate() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let legacy = cache.join("clones/worktrees/lane1");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("file.txt"), b"legacy\n").unwrap();
    t.write_json(
        &cache.join("registry.json"),
        &json!({"version": 1, "entries": [
            {"path": "clones/worktrees/lane1", "kind": "worktree", "remote": "https://example.com/O/R", "pinned": false, "last_use": "2020-01-01"}
        ]}),
    );
    let out = t.zb_ok_env(
        &["gc", "plan", "--json", "--retention-days", "0"],
        &cache_env(&cache),
    );
    let plan: Value = serde_json::from_str(&out).unwrap();
    let wt_rows: Vec<&Value> = plan["sweep_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["category"] == "clone-worktree")
        .collect();
    assert!(
        wt_rows.is_empty(),
        "a non-canonical legacy owner dir is never a candidate: {wt_rows:?}"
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
        &cache_env(&cache),
    );
    assert!(legacy.join("file.txt").is_file(), "legacy dir untouched");
}

#[test]
fn gc_register_linked_worktree_derives_head_and_groups_by_registry_hash() {
    let t = T::new();
    let _dir = registry_finding_with_program(&t);
    let cache = t.tmp.join("cache");
    let remote_src = t.tmp.join("remote-src");
    fs::create_dir_all(&remote_src).unwrap();
    run_git(&remote_src, &["init", "-q"]);
    fs::write(remote_src.join("code.txt"), b"code\n").unwrap();
    run_git(&remote_src, &["add", "-A"]);
    run_git(
        &remote_src,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "one",
        ],
    );
    let remote_url = format!("file://{}", remote_src.display());
    let expected_hash = sha256_hex(remote_url.as_bytes())[..16].to_string();
    let mirror_rel = format!("clones/mirrors/{expected_hash}.git");
    let mirror_abs = cache.join(&mirror_rel);
    fs::create_dir_all(mirror_abs.parent().unwrap()).unwrap();
    run_git(
        &cache,
        &[
            "clone",
            "--mirror",
            "-q",
            &remote_url,
            &mirror_abs.display().to_string(),
        ],
    );
    let wt_rel = format!("clones/worktrees/lane1/{expected_hash}");
    let wt_abs = cache.join(&wt_rel);
    run_git(
        &mirror_abs,
        &[
            "worktree",
            "add",
            "--detach",
            &wt_abs.display().to_string(),
            "HEAD",
        ],
    );
    assert!(
        wt_abs.join(".git").is_file(),
        "linked worktree has a .git file"
    );
    let head = git_line_text(&wt_abs);

    register(
        &t,
        &cache,
        &[
            "--path",
            &mirror_rel,
            "--kind",
            "mirror",
            "--remote",
            &remote_url,
        ],
    );
    let out = register(
        &t,
        &cache,
        &[
            "--path",
            &wt_rel,
            "--kind",
            "worktree",
            "--remote",
            &format!("{remote_url}/"),
            "--owner-hunt",
            "lane1",
        ],
    );
    let entry: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        entry["head"],
        json!(head),
        "HEAD derived through the linked-worktree commondir"
    );

    let plan_out = t.zb_ok_env(
        &["gc", "plan", "--json", "--retention-days", "0"],
        &cache_env(&cache),
    );
    let plan: Value = serde_json::from_str(&plan_out).unwrap();
    let groups = plan["clone_groups"].as_array().unwrap();
    let merged: Vec<&Value> = groups
        .iter()
        .filter(|g| g["remote_hash"] == json!(expected_hash))
        .collect();
    assert_eq!(merged.len(), 1, "one hash group: {groups:?}");
    assert_eq!(
        merged[0]["copy_count"],
        json!(2),
        "mirror plus linked worktree: {groups:?}"
    );
}
