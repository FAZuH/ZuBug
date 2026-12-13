#![allow(dead_code)]
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn policy_text_sha256(text: &str) -> String {
    sha256_hex(text.replace("\r\n", "\n").replace('\r', "\n").as_bytes())
}

pub fn utc_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn force_rmtree(path: &Path) {
    if !path.exists() && fs::symlink_metadata(path).is_err() {
        return;
    }
    fn walk(dir: &Path) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let _ = fs::set_permissions(
                &p,
                fs::Permissions::from_mode(if is_dir { 0o700 } else { 0o600 }),
            );
            if is_dir {
                walk(&p);
            }
        }
    }
    if path.is_dir() {
        walk(path);
    }
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    let _ = fs::remove_dir_all(path);
}

pub fn run_git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

pub fn tree_snapshot(root: &Path) -> BTreeMap<String, (i64, String)> {
    let mut map = BTreeMap::new();
    fn rec(dir: &Path, root: &Path, map: &mut BTreeMap<String, (i64, String)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let ft = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if ft {
                rec(&p, root, map);
            } else if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                let meta = fs::metadata(&p).expect("meta");
                let rel = p.strip_prefix(root).unwrap().display().to_string();
                map.insert(
                    rel,
                    (meta.mtime_nsec() as i64, sha256_hex(&fs::read(&p).unwrap())),
                );
            }
        }
    }
    if root.exists() {
        rec(root, root, &mut map);
    }
    map
}

fn walk_collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        out.push(p.clone());
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            walk_collect(&p, out);
        }
    }
}

pub struct T {
    pub tmp: PathBuf,
    pub root: PathBuf,
    pub home: PathBuf,
    pub agent_home: Option<PathBuf>,
    cleanups: std::cell::RefCell<Vec<PathBuf>>,
}

impl Drop for T {
    fn drop(&mut self) {
        force_rmtree(&self.tmp);
        let list = self.cleanups.borrow();
        for p in list.iter() {
            force_rmtree(p);
        }
    }
}

static CTR: AtomicU64 = AtomicU64::new(0);

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

pub fn zb_bin() -> &'static str {
    env!("CARGO_BIN_EXE_zb")
}

impl T {
    pub fn new() -> Self {
        let n = CTR.fetch_add(1, Ordering::SeqCst);
        let base = repo_root()
            .join("target")
            .join("zb-tests")
            .join("unit")
            .join(format!("{}-{}", std::process::id(), n));
        fs::create_dir_all(&base).unwrap();
        let tmp = base.join("case");
        fs::create_dir_all(&tmp).unwrap();
        let home = tmp.join("home");
        fs::create_dir_all(&home).unwrap();
        let root = tmp.join("store");
        T {
            tmp: tmp.clone(),
            root,
            home,
            agent_home: None,
            cleanups: std::cell::RefCell::new(vec![base]),
        }
    }

    pub fn set_up(&mut self) {
        let old_base = self.tmp.parent().unwrap().to_path_buf();
        self.cleanups.borrow_mut().push(old_base);
        let n = CTR.fetch_add(1, Ordering::SeqCst);
        let base = repo_root()
            .join("target")
            .join("zb-tests")
            .join("unit")
            .join(format!("{}-{}-reset", std::process::id(), n));
        fs::create_dir_all(&base).unwrap();
        self.cleanups.borrow_mut().push(base.clone());
        self.tmp = base.join("case");
        fs::create_dir_all(&self.tmp).unwrap();
        self.home = self.tmp.join("home");
        fs::create_dir_all(&self.home).unwrap();
        self.root = self.tmp.join("store");
        self.agent_home = None;
    }

    pub fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_opts(args, true, None, &[])
    }
    pub fn run_no_root(&self, args: &[&str]) -> (i32, String, String) {
        self.run_opts(args, false, None, &[])
    }
    pub fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        self.run_opts(args, true, None, env)
    }
    pub fn run_cwd(&self, args: &[&str], cwd: &Path, use_root: bool) -> (i32, String, String) {
        self.run_opts(args, use_root, Some(cwd), &[])
    }

    pub fn run_opts(
        &self,
        args: &[&str],
        use_root: bool,
        cwd: Option<&Path>,
        extra_env: &[(&str, &str)],
    ) -> (i32, String, String) {
        let mut argv: Vec<String> = vec![];
        let has_root = args
            .iter()
            .any(|a| *a == "--root" || a.starts_with("--root="));
        if use_root && !has_root {
            argv.push("--root".to_string());
            argv.push(self.root.display().to_string());
        }
        argv.extend(args.iter().map(|s| s.to_string()));
        let mut cmd = Command::new(zb_bin());
        cmd.args(&argv)
            .env("HOME", &self.home)
            .env("ZUBUG_DATA", "")
            .env("ZUBUG_CACHE", "")
            .env("USER", "tester")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env_remove("ZB_PROFILE")
            .env_remove("ZUBUG_INSTALL_REEXEC")
            .current_dir(cwd.unwrap_or(&self.tmp));
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("spawn zb");
        (
            out.status.code().unwrap_or(1),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    pub fn zb_ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, 0, "zb {:?} failed: {}", args, err);
        out
    }
    pub fn zb_ok_env(&self, args: &[&str], env: &[(&str, &str)]) -> String {
        let (code, out, err) = self.run_env(args, env);
        assert_eq!(code, 0, "zb {:?} failed: {}", args, err);
        out
    }

    pub fn init(&self) {
        self.zb_ok(&["init"]);
    }

    pub fn program(&self, reference: &str, extra: &[(&str, &str)]) {
        let mut args: Vec<String> = vec![
            "program".to_string(),
            "add".to_string(),
            reference.to_string(),
        ];
        for (k, v) in extra {
            args.push(format!("--{}", k));
            args.push(v.to_string());
        }
        let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        self.zb_ok(&refs);
    }

    pub fn write_json(&self, path: &Path, data: &Value) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, serde_json::to_string(data).unwrap()).unwrap();
    }
    pub fn read_json(&self, path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }
    pub fn write_text(&self, path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    pub fn make_repo(&self) -> PathBuf {
        self.make_repo_named("repo")
    }

    pub fn make_repo_named(&self, name: &str) -> PathBuf {
        let repo = self.tmp.join(name);
        fs::create_dir_all(repo.join("configs/agents")).unwrap();
        fs::create_dir_all(repo.join("configs/skills/demo")).unwrap();
        fs::create_dir_all(repo.join("configs/commands")).unwrap();
        fs::create_dir_all(repo.join("configs/plugins")).unwrap();
        fs::create_dir_all(repo.join("tools")).unwrap();
        self.write_text(
            &repo.join("configs/AGENTS.md"),
            "data={{ZUBUG_DATA}} cache={{ZUBUG_CACHE}} ws={{ZUBUG_WORKSPACE}}\n",
        );
        self.write_text(&repo.join("configs/agents/hunter.md"), "hunter\n");
        self.write_text(&repo.join("configs/skills/demo/SKILL.md"), "demo\n");
        self.write_text(&repo.join("configs/commands/check.md"), "command\n");
        self.write_text(&repo.join("configs/plugins/discord-notify.ts"), "plugin\n");
        fs::copy(repo_root().join("install.sh"), repo.join("install.sh")).unwrap();
        run_git(&repo, &["init", "-q"]);
        run_git(&repo, &["add", "-A"]);
        run_git(
            &repo,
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
        repo
    }

    pub fn commit_config_change(&self, repo: &Path) {
        self.commit_config_change_text(repo, "changed\n");
    }
    pub fn commit_config_change_text(&self, repo: &Path, text: &str) {
        self.write_text(&repo.join("configs/AGENTS.md"), text);
        run_git(repo, &["add", "-A"]);
        run_git(
            repo,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "two",
            ],
        );
    }

    pub fn fake_agent_home(&mut self) -> PathBuf {
        if let Some(p) = &self.agent_home {
            return p.clone();
        }
        let p = self.tmp.join("agent-home");
        self.write_text(
            &p.join("config/instructions/global-instruction.md"),
            "agent\n",
        );
        self.agent_home = Some(p.clone());
        p
    }

    pub fn install_sh(&mut self, repo: &Path, args: &[&str]) -> (i32, String, String) {
        self.install_sh_env(repo, args, &[])
    }

    pub fn install_sh_env(
        &mut self,
        repo: &Path,
        args: &[&str],
        extra: &[(&str, &str)],
    ) -> (i32, String, String) {
        let agent = self.fake_agent_home();
        let mut cmd = Command::new("bash");
        cmd.arg(repo.join("install.sh"))
            .args(args)
            .env("HOME", &self.home)
            .env("ZUBUG_DATA", self.root.display().to_string())
            .env("ZUBUG_CACHE", "")
            .env("USER", "tester")
            .env("ZB_BINARY_PATH", zb_bin())
            .env("ZB_SKIP_WIKI_INIT", "1")
            .env("FAZUH_AGENT_HOME", &agent)
            .env_remove("ZB_PROFILE")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .current_dir(&self.tmp);
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("spawn install.sh");
        (
            out.status.code().unwrap_or(1),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    pub fn install_ok(&mut self, repo: &Path, args: &[&str]) -> String {
        let (code, out, err) = self.install_sh(repo, args);
        assert_eq!(code, 0, "install.sh {:?} failed: {}", args, err);
        out
    }

    pub fn resolve(&self, p: &Path) -> PathBuf {
        fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
    }
}

pub fn write_policy_fixture(t: &T, directory: &Path) {
    let with_policy = serde_json::json!({
        "data": { "team": {
            "handle": "acme", "name": "Acme", "submission_state": "open",
            "offers_bounties": true, "i_must_verify_identity_to_submit": false,
            "formatted_bounties_paid_last_90_days": 1500,
            "policy": "# Acme policy\nBe nice.",
            "structured_scopes": { "edges": [
                {"node": {"asset_identifier": "api.acme.com", "asset_type": "URL", "eligible_for_bounty": true, "instruction": "test only"}},
                {"node": {"asset_identifier": "www.acme.com", "asset_type": "URL", "eligible_for_bounty": false, "instruction": ""}}
            ]}
        }}
    });
    let no_policy = serde_json::json!({"team": {"handle": "bravo", "submission_state": "paused", "offers_bounties": false}});
    t.write_text(&directory.join("acme.json"), &with_policy.to_string());
    t.write_text(&directory.join("bravo.json"), &no_policy.to_string());
}

pub fn first_hunt_dir(t: &T) -> PathBuf {
    let hunts = t.root.join("hunts");
    let mut entries: Vec<PathBuf> = fs::read_dir(&hunts)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    entries.into_iter().next().unwrap()
}

pub fn hunt_dir_glob(t: &T, suffix: &str) -> PathBuf {
    let hunts = t.root.join("hunts");
    let mut all: Vec<PathBuf> = vec![];
    walk_collect(&hunts, &mut all);
    all.into_iter()
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .map(|n| n.to_string_lossy().ends_with(suffix))
                    .unwrap_or(false)
        })
        .min()
        .unwrap()
}
fn json_type_matches(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => true,
    }
}

/// Validate a value against the JSON Schema subset zb emits: type, enum,
/// oneOf, anyOf, required, properties, items and additionalProperties.
pub fn validate_json_schema(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    if let Some(expected) = schema.get("type") {
        let ok = match expected {
            Value::String(name) => json_type_matches(name, value),
            Value::Array(names) => names
                .iter()
                .any(|n| json_type_matches(n.as_str().unwrap_or_default(), value)),
            _ => true,
        };
        if !ok {
            return Err(format!("{}: expected {}, got {}", path, expected, value));
        }
    }
    if let Some(values) = schema.get("enum").and_then(|v| v.as_array()) {
        if !values.contains(value) {
            return Err(format!("{}: {} is not in the enum", path, value));
        }
    }
    if let Some(options) = schema.get("oneOf").and_then(|v| v.as_array()) {
        let matched = options
            .iter()
            .filter(|option| validate_json_schema(option, value, path).is_ok())
            .count();
        if matched != 1 {
            return Err(format!("{}: matched {} oneOf branches", path, matched));
        }
    }
    if let Some(options) = schema.get("anyOf").and_then(|v| v.as_array()) {
        if !options
            .iter()
            .any(|option| validate_json_schema(option, value, path).is_ok())
        {
            return Err(format!("{}: matched no anyOf branch", path));
        }
    }
    if let Some(required) = schema.get("required").and_then(|v| v.as_array()) {
        if let Some(obj) = value.as_object() {
            for name in required {
                let name = name.as_str().unwrap_or_default();
                if !obj.contains_key(name) {
                    return Err(format!("{}: missing required '{}'", path, name));
                }
            }
        }
    }
    if let (Some(props), Some(obj)) = (
        schema.get("properties").and_then(|v| v.as_object()),
        value.as_object(),
    ) {
        for (name, child) in props {
            if let Some(child_value) = obj.get(name) {
                validate_json_schema(child, child_value, &format!("{}.{}", path, name))?;
            }
        }
    }
    if let (Some(items), Some(arr)) = (schema.get("items"), value.as_array()) {
        for (index, item) in arr.iter().enumerate() {
            validate_json_schema(items, item, &format!("{}[{}]", path, index))?;
        }
    }
    if let Some(additional) = schema.get("additionalProperties") {
        if let Some(obj) = value.as_object() {
            let known: Vec<&String> = schema
                .get("properties")
                .and_then(|v| v.as_object())
                .map(|m| m.keys().collect())
                .unwrap_or_default();
            for (name, child_value) in obj {
                if known.contains(&name) {
                    continue;
                }
                match additional {
                    Value::Bool(false) => {
                        return Err(format!("{}: unexpected property '{}'", path, name))
                    }
                    Value::Object(_) => validate_json_schema(
                        additional,
                        child_value,
                        &format!("{}.{}", path, name),
                    )?,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
