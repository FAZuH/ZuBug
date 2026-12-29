#![allow(dead_code)]
use std::collections::BTreeMap;
use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::net::TcpStream;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use rusqlite::params;
use rusqlite::Connection;
use serde_json::json;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;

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
    // Only real directories are chmod-ed: set_permissions follows symlinks, and
    // unlinking a file needs no permission on the file itself.
    fn walk(dir: &Path) {
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&entry.path());
            }
        }
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        walk(path);
    }
    let _ = fs::remove_dir_all(path);
}

/// Put an executable at `dst` for a test to run. A child process does the
/// writing: had this process held `dst` open, a child forked by a parallel test
/// could inherit the handle and running `dst` would fail with "Text file busy".
pub fn install_executable(src: &Path, dst: &Path) {
    let status = Command::new("cp")
        .arg("--")
        .arg(src)
        .arg(dst)
        .status()
        .expect("run cp");
    assert!(status.success(), "cp {:?} {:?} failed", src, dst);
    fs::set_permissions(dst, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Keep git from detaching `git maintenance run --auto`, which creates and
/// removes `objects/maintenance.lock` in the background while a test snapshots
/// the repository.
pub fn quiet_git(cmd: &mut Command) {
    cmd.env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "maintenance.auto")
        .env("GIT_CONFIG_VALUE_0", "false")
        .env("GIT_CONFIG_KEY_1", "gc.auto")
        .env("GIT_CONFIG_VALUE_1", "0");
}

pub fn run_git(repo: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    quiet_git(&mut cmd);
    let out = cmd.output().expect("run git");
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

/// Store record kinds addressed by their historical JSON paths.
pub enum Rec {
    Platform(String),
    Vendor(String),
    Program(String, String),
    Hunt(String),
    Finding(String, String, String),
    Events(String),
    Ledger,
}

pub struct T {
    pub tmp: PathBuf,
    pub root: PathBuf,
    pub home: PathBuf,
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

const ENV_SCRUB_EXACT: &[&str] = &[
    "TMPDIR",
    "DISCORD_NOTIFY_SECRETS_FILE",
    "ZB_BUGCROWD_TOKEN_FILE",
    "ZB_BUGCROWD_API_TOKEN",
    "ZB_YESWEHACK_API_BASE",
    "ZB_YESWEHACK_VDP_URL",
    "ZB_AGENT_ID",
    "ZB_BINARY_PATH",
    "ZB_SKIP_MCP_CONNECT",
    "ZB_SKIP_DISCORD_SECRETS",
    "ZB_SKIP_WIKI_INIT",
    "ZB_SKIP_BOOT_SERVICE",
    "ZB_LOGIN_BROWSER_CDP_URL",
    "ZB_LOGIN_BROWSER_HOSTS",
    "ZB_LOGIN_BROWSER_CAP_MS",
    "ZB_LOGIN_BROWSER_SETTLE_MS",
    "ZB_LOGIN_BROWSER_LOCK_WAIT_MS",
    "ZB_MCP_INTERNAL",
    "FAZUH_AGENT_HOME",
    "GITHUB_TOKEN",
    "GH_TOKEN",
];

pub fn scrub_path_env(cmd: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        let name = name.as_ref();
        if name.starts_with("ZUBUG_")
            || name.starts_with("XDG_")
            || ENV_SCRUB_EXACT.iter().any(|v| *v == name)
        {
            cmd.env_remove(&key);
        }
    }
    for name in ENV_SCRUB_EXACT {
        cmd.env_remove(name);
    }
}

/// The marker an MCP tool call sets on the child it spawns. Tests that run a
/// record command directly set it too; tests that prove a direct call is
/// refused leave it out.
pub const INTERNAL_ENV: &str = "ZB_MCP_INTERNAL";

pub fn internal_marker(cmd: &mut Command) {
    cmd.env(INTERNAL_ENV, "1");
}

pub fn isolate_zb_env(cmd: &mut Command, home: &Path) {
    scrub_path_env(cmd);
    quiet_git(cmd);
    cmd.env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("OPENCODE_CONFIG_DIR", home.join(".config/opencode"))
        .env("ZUBUG_DATA", "")
        .env("ZUBUG_CACHE", "")
        .env("ZUBUG_SERVE_TOKEN_FILE", "")
        .env("ZUBUG_ADMIN_TOKEN_FILE", "")
        .env("ZUBUG_WEB_SECURE_COOKIE", "")
        .env("USER", "tester")
        // Existing install tests never reach a real user systemd or service.
        .env("ZB_SKIP_BOOT_SERVICE", "1")
        // Nothing listens here: no test reaches the real GitHub API.
        .env("ZB_GITHUB_API_BASE", "http://127.0.0.1:9")
        .env("ZB_HTTP_ALLOW_PRIVATE", "1")
        .env("no_proxy", "127.0.0.1")
        .env("NO_PROXY", "127.0.0.1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
}

pub fn repo_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    fs::canonicalize(&root).unwrap_or(root)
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
    pub fn run_cwd_direct(
        &self,
        args: &[&str],
        cwd: &Path,
        use_root: bool,
    ) -> (i32, String, String) {
        self.run_opts_direct(args, use_root, Some(cwd), &[])
    }

    pub fn run_opts(
        &self,
        args: &[&str],
        use_root: bool,
        cwd: Option<&Path>,
        extra_env: &[(&str, &str)],
    ) -> (i32, String, String) {
        self.run_opts_with_marker(args, use_root, cwd, extra_env, true)
    }

    pub fn run_opts_direct(
        &self,
        args: &[&str],
        use_root: bool,
        cwd: Option<&Path>,
        extra_env: &[(&str, &str)],
    ) -> (i32, String, String) {
        self.run_opts_with_marker(args, use_root, cwd, extra_env, false)
    }

    fn run_opts_with_marker(
        &self,
        args: &[&str],
        use_root: bool,
        cwd: Option<&Path>,
        extra_env: &[(&str, &str)],
        marker: bool,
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
        cmd.args(&argv);
        isolate_zb_env(&mut cmd, &self.home);
        if marker {
            internal_marker(&mut cmd);
        }
        cmd.current_dir(cwd.unwrap_or(&self.tmp));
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

    /// Register a path outside the T-managed tree for removal on drop.
    pub fn own_cleanup(&self, path: PathBuf) {
        self.cleanups.borrow_mut().push(path);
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

    /// Seed the platform record and every required program and platform
    /// snapshot for `program`, so tests about other gate rules pass the
    /// snapshot checks.
    pub fn seed_snapshots(&self, program: &str) {
        let (platform, _) = program
            .split_once('/')
            .unwrap_or_else(|| panic!("program reference needs platform/handle: {}", program));
        let conn = self.db();
        let platform_data = json!({"id": platform, "name": platform}).to_string();
        conn.execute(
            "INSERT OR IGNORE INTO platforms (id, data) VALUES (?1, ?2)",
            params![platform, platform_data],
        )
        .unwrap();
        let fetched_at = utc_now();
        let insert = |subject_kind: &str, subject: &str, kind: &str| {
            let text = format!("{} {} text", subject, kind);
            let html = format!("<p>{} {}</p>", subject, kind);
            let sha = sha256_hex(format!("{}\0{}\0{}", subject_kind, subject, kind).as_bytes());
            conn.execute(
                "INSERT OR IGNORE INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES (?1, ?2, ?3, 'page', 1, 'https://example.invalid/page', ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    subject_kind,
                    subject,
                    kind,
                    fetched_at,
                    sha,
                    text,
                    html,
                    text.len() as i64,
                    html.len() as i64
                ],
            )
            .unwrap();
        };
        for kind in zb_core::snapshots::PROGRAM_REQUIRED_SNAPSHOTS {
            insert("program", program, kind);
        }
        for kind in zb_core::snapshots::PLATFORM_REQUIRED_SNAPSHOTS {
            insert("platform", platform, kind);
        }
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
        if self.has_db() {
            if self.record_target(path).is_some() {
                self.write_record(path, data);
                return;
            }
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, serde_json::to_string(data).unwrap()).unwrap();
    }
    pub fn read_json(&self, path: &Path) -> Value {
        // Records live in the store database; a path outside the active
        // store (a migrate backup, say) resolves against its own store.db.
        if let Some(root) = self.store_root_for(path) {
            if let Some(target) = Self::record_target_at(&root, path) {
                return Self::read_record_at(&root, &target);
            }
        }
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    /// Closest ancestor of the path that holds a store database.
    fn store_root_for(&self, path: &Path) -> Option<PathBuf> {
        if path.starts_with(&self.root) && self.has_db() {
            return Some(self.root.clone());
        }
        let mut current = path.parent();
        while let Some(dir) = current {
            if dir.join("store.db").is_file() && dir.join(".zubug").is_file() {
                return Some(dir.to_path_buf());
            }
            current = dir.parent();
        }
        None
    }

    pub fn has_db(&self) -> bool {
        self.root.join("store.db").is_file()
    }

    pub fn db(&self) -> Connection {
        Self::db_at(&self.root)
    }

    fn db_at(root: &Path) -> Connection {
        let conn = Connection::open(root.join("store.db")).unwrap();
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        conn
    }

    /// Mirror of the CLI's record-path mapping: the JSON files of the old
    /// store are rows in SQLite now, addressed by the same virtual paths.
    fn record_target(&self, path: &Path) -> Option<Rec> {
        Self::record_target_at(&self.root, path)
    }

    fn record_target_at(root: &Path, path: &Path) -> Option<Rec> {
        let rel = path.strip_prefix(root).ok()?;
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect();
        match parts.as_slice() {
            [a, b] if a == "platforms" => Some(Rec::Platform(b.strip_suffix(".json")?.to_string())),
            [a, b] if a == "vendors" => Some(Rec::Vendor(b.strip_suffix(".json")?.to_string())),
            [a, p, h, f] if a == "programs" && f == "program.json" => {
                Some(Rec::Program(p.clone(), h.clone()))
            }
            [a, p, h, f] if a == "programs" && f == "events.jsonl" => {
                Some(Rec::Events(format!("{}/{}", p, h)))
            }
            [a, name, f] if a == "hunts" && f == "hunt.json" => Some(Rec::Hunt(name.clone())),
            [a, p, h, s] if a == "findings" => Some(Rec::Finding(p.clone(), h.clone(), s.clone())),
            [a] if a == "ledger.jsonl" => Some(Rec::Ledger),
            _ => None,
        }
    }

    fn record_query(target: &Rec) -> (String, Vec<String>) {
        match target {
            Rec::Platform(id) => (
                "SELECT data FROM platforms WHERE id = ?1".to_string(),
                vec![id.clone()],
            ),
            Rec::Vendor(id) => (
                "SELECT data FROM vendors WHERE id = ?1".to_string(),
                vec![id.clone()],
            ),
            Rec::Program(p, h) => (
                "SELECT data FROM programs WHERE platform = ?1 AND handle = ?2".to_string(),
                vec![p.clone(), h.clone()],
            ),
            Rec::Hunt(name) => (
                "SELECT data FROM hunts WHERE name = ?1".to_string(),
                vec![name.clone()],
            ),
            Rec::Finding(p, h, s) => (
                "SELECT data FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3"
                    .to_string(),
                vec![p.clone(), h.clone(), s.clone()],
            ),
            Rec::Events(program) => (
                "SELECT data FROM events WHERE program = ?1 ORDER BY seq".to_string(),
                vec![program.clone()],
            ),
            Rec::Ledger => ("SELECT data FROM ledger ORDER BY seq".to_string(), vec![]),
        }
    }

    pub fn read_record(&self, path: &Path) -> Value {
        let target = self.record_target(path).expect("record path");
        Self::read_record_at(&self.root, &target)
    }

    fn read_record_at(root: &Path, target: &Rec) -> Value {
        let (sql, args) = Self::record_query(target);
        let conn = Self::db_at(root);
        match target {
            Rec::Events(_) | Rec::Ledger => {
                let mut stmt = conn.prepare(&sql).unwrap();
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(args.iter()), |row| {
                        row.get::<_, String>(0)
                    })
                    .unwrap();
                let lines: Vec<String> = rows.map(|r| r.unwrap()).collect();
                serde_json::from_str(&format!("[{}]", lines.join(","))).unwrap()
            }
            _ => {
                let text: String = conn
                    .query_row(&sql, rusqlite::params_from_iter(args.iter()), |row| {
                        row.get(0)
                    })
                    .unwrap();
                serde_json::from_str(&text).unwrap()
            }
        }
    }

    pub fn record_exists(&self, path: &Path) -> bool {
        if !self.has_db() {
            return path.is_file();
        }
        let Some(target) = self.record_target(path) else {
            return path.is_file();
        };
        match target {
            Rec::Events(_) | Rec::Ledger => !self.read_record(path).as_array().unwrap().is_empty(),
            _ => {
                let (sql, args) = Self::record_query(&target);
                self.db()
                    .query_row(&sql, rusqlite::params_from_iter(args.iter()), |_| Ok(()))
                    .is_ok()
            }
        }
    }

    pub fn write_record(&self, path: &Path, data: &Value) {
        let text = serde_json::to_string_pretty(data).unwrap() + "\n";
        self.write_record_text(path, &text);
    }

    /// Write raw (possibly invalid) record text, for corruption tests.
    pub fn write_record_text(&self, path: &Path, raw: &str) {
        let target = self.record_target(path).expect("record path");
        let text = raw.to_string();
        let conn = self.db();
        match &target {
            Rec::Platform(id) => {
                conn.execute("INSERT INTO platforms (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data", params![id, text]).unwrap();
            }
            Rec::Vendor(id) => {
                conn.execute("INSERT INTO vendors (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data", params![id, text]).unwrap();
            }
            Rec::Program(p, h) => {
                conn.execute("INSERT INTO programs (platform, handle, data) VALUES (?1, ?2, ?3) ON CONFLICT(platform, handle) DO UPDATE SET data = excluded.data", params![p, h, text]).unwrap();
            }
            Rec::Hunt(name) => {
                conn.execute("INSERT INTO hunts (name, data) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET data = excluded.data", params![name, text]).unwrap();
            }
            Rec::Finding(p, h, s) => {
                conn.execute("INSERT INTO findings (platform, handle, slug, data) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(platform, handle, slug) DO UPDATE SET data = excluded.data", params![p, h, s, text]).unwrap();
            }
            Rec::Events(program) => {
                conn.execute(
                    "INSERT INTO events (program, data) VALUES (?1, ?2)",
                    params![program, text],
                )
                .unwrap();
            }
            Rec::Ledger => {
                conn.execute("INSERT INTO ledger (data) VALUES (?1)", params![text])
                    .unwrap();
            }
        }
    }

    pub fn remove_record(&self, path: &Path) {
        let target = self.record_target(path).expect("record path");
        let conn = self.db();
        match target {
            Rec::Platform(id) => {
                conn.execute("DELETE FROM platforms WHERE id = ?1", params![id])
                    .unwrap();
            }
            Rec::Vendor(id) => {
                conn.execute("DELETE FROM vendors WHERE id = ?1", params![id])
                    .unwrap();
            }
            Rec::Program(p, h) => {
                conn.execute(
                    "DELETE FROM programs WHERE platform = ?1 AND handle = ?2",
                    params![p, h],
                )
                .unwrap();
            }
            Rec::Hunt(name) => {
                conn.execute("DELETE FROM hunts WHERE name = ?1", params![name])
                    .unwrap();
            }
            Rec::Finding(p, h, s) => {
                conn.execute(
                    "DELETE FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3",
                    params![p, h, s],
                )
                .unwrap();
            }
            Rec::Events(program) => {
                conn.execute("DELETE FROM events WHERE program = ?1", params![program])
                    .unwrap();
            }
            Rec::Ledger => {
                conn.execute("DELETE FROM ledger", []).unwrap();
            }
        }
    }

    /// Program event log as JSONL text (what the old events.jsonl held).
    pub fn events_text(&self, program: &str) -> String {
        let path = self
            .root
            .join("programs")
            .join(program.split('/').next().unwrap_or(""))
            .join(program.split('/').nth(1).unwrap_or(""))
            .join("events.jsonl");
        let events = self.read_record(&path);
        let mut out = String::new();
        for event in events.as_array().unwrap() {
            out.push_str(&serde_json::to_string(event).unwrap());
            out.push('\n');
        }
        out
    }

    /// Raw stored text of a single record.
    pub fn record_text(&self, path: &Path) -> String {
        let target = self.record_target(path).expect("record path");
        let (sql, args) = Self::record_query(&target);
        self.db()
            .query_row(&sql, rusqlite::params_from_iter(args.iter()), |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// Append a raw event line (possibly invalid JSON), for corruption tests.
    pub fn append_event_text(&self, program: &str, raw: &str) {
        self.db()
            .execute(
                "INSERT INTO events (program, data) VALUES (?1, ?2)",
                params![program, raw],
            )
            .unwrap();
    }

    /// Ledger rows as JSONL text.
    pub fn ledger_text(&self) -> String {
        let conn = self.db();
        let mut stmt = conn
            .prepare("SELECT data FROM ledger ORDER BY seq")
            .unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
        let mut out = String::new();
        for row in rows {
            let text = row.unwrap();
            let value: Value = serde_json::from_str(&text).unwrap();
            out.push_str(&serde_json::to_string(&value).unwrap());
            out.push('\n');
        }
        out
    }

    pub fn ledger_len(&self) -> usize {
        self.ledger_text().lines().count()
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

    pub fn install_sh(&mut self, repo: &Path, args: &[&str]) -> (i32, String, String) {
        self.install_sh_env(repo, args, &[])
    }

    pub fn install_sh_env(
        &mut self,
        repo: &Path,
        args: &[&str],
        extra: &[(&str, &str)],
    ) -> (i32, String, String) {
        let mut cmd = Command::new("bash");
        cmd.arg(repo.join("install.sh")).args(args);
        isolate_zb_env(&mut cmd, &self.home);
        cmd.env("ZUBUG_DATA", self.root.display().to_string())
            .env("ZB_BINARY_PATH", zb_bin())
            .env("ZB_SKIP_MCP_CONNECT", "1")
            .env("ZB_SKIP_WIKI_INIT", "1")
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

/// The bearer token every `Serve` accepts.
pub const SERVE_TOKEN: &str = "test-serve-token-0123456789";
/// The admin bearer token every `Serve` accepts on `/admin/mcp`.
pub const ADMIN_TOKEN: &str = "test-admin-token-0123456789";

pub fn write_token(dir: &Path, mode: u32) -> PathBuf {
    let path = dir.join("server-token");
    fs::write(&path, format!("{}\n", SERVE_TOKEN)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

pub fn write_admin_token(dir: &Path, mode: u32) -> PathBuf {
    let path = dir.join("admin-token");
    fs::write(&path, format!("{}\n", ADMIN_TOKEN)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

pub struct Serve {
    pub child: Child,
    pub port: u16,
    pub log: Arc<Mutex<String>>,
}

impl Serve {
    pub fn start(t: &T) -> Self {
        Self::start_env(t, &[])
    }

    pub fn start_env(t: &T, env: &[(&str, &str)]) -> Self {
        let token = write_token(&t.tmp, 0o600);
        let admin_token = write_admin_token(&t.tmp, 0o600);
        let mut cmd = Command::new(zb_bin());
        cmd.args([
            "--root",
            &t.root.display().to_string(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
            "--token-file",
            &token.display().to_string(),
            "--admin-token-file",
            &admin_token.display().to_string(),
        ]);
        isolate_zb_env(&mut cmd, &t.home);
        cmd.envs(env.iter().copied());
        let mut child = cmd
            .current_dir(&t.tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn zb serve");
        let stderr = child.stderr.take().expect("serve stderr");
        let mut reader = BufReader::new(stderr);
        let mut seen = String::new();
        let mut port = None;
        for _ in 0..20 {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            seen.push_str(&line);
            if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                port = digits.parse::<u16>().ok();
                if port.is_some() {
                    break;
                }
            }
        }
        let port = port.unwrap_or_else(|| {
            panic!(
                "zb serve did not print a listening address; stderr so far: {}",
                seen
            )
        });
        let log = Arc::new(Mutex::new(seen));
        let drain_log = log.clone();
        // Line by line, so that a test can wait for a message.
        std::thread::spawn(move || {
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
                drain_log.lock().unwrap().push_str(&line);
                line.clear();
            }
        });
        Serve { child, port, log }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn shutdown(mut self) -> i32 {
        let status = kill_and_wait(&mut self.child, "TERM");
        let code = status.expect("serve exits after SIGTERM");
        self.child.wait().ok();
        code
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub fn kill_and_wait(child: &mut Child, signal: &str) -> Option<i32> {
    let status = Command::new("kill")
        .args([&format!("-{}", signal), &child.id().to_string()])
        .status()
        .expect("run kill");
    assert!(status.success(), "kill -{} failed", signal);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("response is not JSON ({}): {:?}", e, self.text()))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

pub fn http_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to serve");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n",
        method, path, port
    );
    for (name, value) in headers {
        head.push_str(&format!("{}: {}\r\n", name, value));
    }
    if let Some(body) = body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    if let Some(body) = body {
        stream.write_all(body).unwrap();
    }
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line).unwrap();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("bad status line: {:?}", status_line));
    let mut response_headers = vec![];
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').expect("response header");
        response_headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let length = response_headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut response_body = vec![0u8; length];
    reader.read_exact(&mut response_body).unwrap();
    HttpResponse {
        status,
        headers: response_headers,
        body: response_body,
    }
}

/// One MCP session over HTTP.
pub struct Mcp {
    port: u16,
    session: String,
}

impl Mcp {
    pub fn start(port: u16) -> Mcp {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {"zb_api": {"protocol": 1}}}});
        let response = Self::post(port, None, &body);
        let session = response
            .header("mcp-session-id")
            .expect("a session")
            .to_string();
        Mcp { port, session }
    }

    fn post(port: u16, session: Option<&str>, body: &Value) -> HttpResponse {
        let auth = format!("Bearer {SERVE_TOKEN}");
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
        ];
        if let Some(session) = session {
            headers.push(("Mcp-Session-Id", session));
        }
        http_request(
            port,
            "POST",
            "/mcp?toolsets=default,stages",
            &headers,
            Some(body.to_string().as_bytes()),
        )
    }

    /// The text of a tool call, and whether it failed.
    pub fn call(&self, name: &str, arguments: Value) -> (String, bool) {
        let body = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        let response = Self::post(self.port, Some(&self.session), &body).json();
        assert!(response["result"].is_object(), "{name}: {response}");
        (
            response["result"]["content"].to_string(),
            response["result"]["isError"].as_bool().unwrap(),
        )
    }

    pub fn ok(&self, name: &str, arguments: Value) -> String {
        let (text, failed) = self.call(name, arguments.clone());
        assert!(!failed, "{name} {arguments}: {text}");
        text
    }

    pub fn refused(&self, name: &str, arguments: Value, reason: &str) {
        let (text, failed) = self.call(name, arguments.clone());
        assert!(failed, "{name} {arguments} was accepted: {text}");
        assert!(text.contains(reason), "{name} {arguments}: {text}");
    }
}
