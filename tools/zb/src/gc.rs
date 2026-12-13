use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::git::git_line;
use crate::misc::load_config;
use crate::store::*;
use crate::util::*;

pub const GC_CATEGORIES: &[&str] = &[
    "build",
    "payload-work",
    "raw-video",
    "review-media",
    "scratch-temp",
    "clone-worktree",
    "cache-build",
];
pub const GC_DEFAULT_RETENTION_DAYS: i64 = 14;
pub const GC_DEFAULT_MIN_BYTES: u64 = 5_000_000;

const BUILD_DIR_NAMES: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "virtualenv",
    "__pycache__",
];
const PAYLOAD_DIR_NAMES: &[&str] = &["payload", "payloads", "rigs", "generators", "work"];
const TEMP_DIR_NAMES: &[&str] = &[
    "captures",
    "capture",
    "logs",
    "log",
    "tmp",
    "temp",
    "downloads",
    "download",
];
const KEEP_FILE_NAMES: &[&str] = &[
    "REPORT.md",
    "POC.md",
    "NOTES.md",
    "FORM.md",
    "finding.json",
    "hunt.json",
    "CRITIQUE.md",
    "REVIEW.md",
    "takes.log",
    "final.mp4",
    "POC.mp4",
];

#[derive(Clone, Debug)]
pub struct GcSettings {
    pub retention_days: i64,
    pub sweep_categories: Vec<String>,
}

pub fn gc_settings(config: &Value) -> Res<GcSettings> {
    let mut settings = GcSettings {
        retention_days: GC_DEFAULT_RETENTION_DAYS,
        sweep_categories: vec![],
    };
    let Some(gc) = config.get("gc") else {
        return Ok(settings);
    };
    if gc.is_null() {
        return Ok(settings);
    }
    if !gc.is_object() {
        return zb_err("config gc must be an object");
    }
    if let Some(retention) = gc.get("retention_days") {
        if let Some(n) = retention.as_i64().filter(|n| *n >= 0) {
            settings.retention_days = n;
        } else if let Some(n) = retention.as_u64() {
            settings.retention_days =
                i64::try_from(n).map_err(|_| "gc.retention_days is too large".to_string())?;
        } else {
            return zb_err("gc.retention_days must be a non-negative integer");
        }
    }
    if let Some(cats) = gc.get("sweep_categories") {
        let Some(arr) = cats.as_array() else {
            return zb_err("gc.sweep_categories must be a list of category names");
        };
        let mut names = vec![];
        for entry in arr {
            let Some(s) = entry.as_str() else {
                return zb_err("gc.sweep_categories must be a list of category names");
            };
            names.push(s.to_string());
        }
        settings.sweep_categories = require_known_categories(names)?;
    }
    Ok(settings)
}

pub fn load_gc_settings(store: &Store) -> Res<GcSettings> {
    gc_settings(&load_config(store)?)
}

pub fn require_known_categories(names: Vec<String>) -> Res<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for name in names {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return zb_err(format!(
                "unknown gc category: '' (known: {})",
                GC_CATEGORIES.join(", ")
            ));
        }
        if !GC_CATEGORIES.contains(&trimmed.as_str()) {
            return zb_err(format!(
                "unknown gc category: {} (known: {})",
                name_text_str(&trimmed),
                GC_CATEGORIES.join(", ")
            ));
        }
        if !out.contains(&trimmed) {
            out.push(trimmed);
        }
    }
    Ok(out)
}

pub fn resolve_cache_root() -> PathBuf {
    if let Ok(env_root) = std::env::var("ZUBUG_CACHE") {
        if !env_root.is_empty() {
            return resolve_path(Path::new(&env_root));
        }
    }
    resolve_path(&home_dir().join(".cache/zubug"))
}

fn gc_today() -> chrono::NaiveDate {
    parse_date_strict(&utc_today()).unwrap_or_else(|_| chrono::Utc::now().date_naive())
}

fn is_keep_path(path: &Path) -> bool {
    let mut components: Vec<String> = vec![];
    for c in path.components() {
        components.push(c.as_os_str().to_string_lossy().to_string());
    }
    if components.iter().any(|c| c == "evidence") {
        return true;
    }
    let Some(name) = components.last() else {
        return false;
    };
    if KEEP_FILE_NAMES.contains(&name.as_str()) {
        return true;
    }
    name.ends_with("-evidence.zip") || name.ends_with("-evidence.zip.sha256")
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
        Err(_) => vec![],
    };
    out.sort();
    out
}

fn bytes_under(path: &Path, skip_git: bool, exclude_keep: bool) -> u64 {
    let Ok(md) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    let ft = md.file_type();
    if ft.is_symlink() {
        return 0;
    }
    if ft.is_file() {
        if exclude_keep && is_keep_path(path) {
            return 0;
        }
        return md.len();
    }
    if ft.is_dir() {
        let mut total = 0u64;
        for child in sorted_entries(path) {
            let name = child
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if skip_git && name == ".git" {
                continue;
            }
            total = total.saturating_add(bytes_under(&child, skip_git, exclude_keep));
        }
        return total;
    }
    0
}

fn hash_file(path: &Path) -> Res<String> {
    let mut f = std::fs::File::open(path).map_err(|e| os_error_text(&e))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).map_err(|e| os_error_text(&e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{:02x}", b)).collect())
}

fn inode_key(path: &Path) -> Option<(u64, u64)> {
    let md = std::fs::metadata(path).ok()?;
    Some((md.dev(), md.ino()))
}

fn display_path(path: &Path) -> String {
    path.display().to_string()
}

#[derive(Clone)]
struct Elig {
    terminal_date: Option<chrono::NaiveDate>,
    source: Option<String>,
    eligible_after: Option<chrono::NaiveDate>,
    elapsed: bool,
    eligible: bool,
    basis: String,
}

fn record_eligibility(
    kind: &str,
    record: &Value,
    retention_days: i64,
    today: chrono::NaiveDate,
) -> Elig {
    let state = get_str(record, "state").unwrap_or_default();
    if !is_terminal_state(kind, &state) {
        return Elig {
            terminal_date: None,
            source: None,
            eligible_after: None,
            elapsed: false,
            eligible: false,
            basis: format!("plan-only: non-terminal state {}", state),
        };
    }
    let Some(date) = terminal_date(record, kind) else {
        return Elig {
            terminal_date: None,
            source: Some("closed".to_string()),
            eligible_after: None,
            elapsed: false,
            eligible: false,
            basis: "plan-only: no measurable terminal date".to_string(),
        };
    };
    let after = retention_eligible_after(date, retention_days);
    let elapsed = retention_elapsed(today, date, retention_days);
    Elig {
        terminal_date: Some(date),
        source: Some("closed".to_string()),
        eligible_after: after,
        elapsed,
        eligible: elapsed,
        basis: if elapsed {
            "terminal + retention elapsed".to_string()
        } else {
            format!(
                "plan-only: retention until {}",
                after.map(|a| a.to_string()).unwrap_or_default()
            )
        },
    }
}

#[derive(Clone)]
struct Candidate {
    record_kind: String,
    record: String,
    record_path: String,
    state: Option<String>,
    category: String,
    path: PathBuf,
    bytes: u64,
    elig: Elig,
    pinned: bool,
    registered: bool,
    owner_hunt: Option<String>,
}

impl Candidate {
    fn to_json(&self) -> Value {
        make_obj(vec![
            ("record_kind", Value::String(self.record_kind.clone())),
            ("record", Value::String(self.record.clone())),
            ("record_path", Value::String(self.record_path.clone())),
            (
                "state",
                self.state.clone().map(Value::String).unwrap_or(Value::Null),
            ),
            ("category", Value::String(self.category.clone())),
            ("path", Value::String(display_path(&self.path))),
            ("bytes", Value::from(self.bytes)),
            (
                "terminal_date",
                self.elig
                    .terminal_date
                    .map(|d| Value::String(d.to_string()))
                    .unwrap_or(Value::Null),
            ),
            (
                "terminal_date_source",
                self.elig
                    .source
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            ),
            (
                "retention_eligible_after",
                self.elig
                    .eligible_after
                    .map(|d| Value::String(d.to_string()))
                    .unwrap_or(Value::Null),
            ),
            ("retention_elapsed", Value::Bool(self.elig.elapsed)),
            ("eligible", Value::Bool(self.elig.eligible)),
            ("pinned", Value::Bool(self.pinned)),
            ("registered", Value::Bool(self.registered)),
            ("basis", Value::String(self.elig.basis.clone())),
        ])
    }
}

struct RecordInfo {
    kind: String,
    record_ref: String,
    dir: PathBuf,
    record: Value,
    state: String,
}

fn load_one_record(
    store: &Store,
    path: &Path,
    kind: &str,
    record_ref: String,
) -> Option<RecordInfo> {
    let record = store.read_record(path).ok()?;
    if !record.is_object() {
        return None;
    }
    let dir = path.parent()?.to_path_buf();
    Some(RecordInfo {
        kind: kind.to_string(),
        record_ref,
        dir,
        state: get_str(&record, "state").unwrap_or_default(),
        record,
    })
}

fn load_records(
    store: &Store,
    finding_filter: &Option<String>,
    hunt_filter: &Option<String>,
) -> Res<(Vec<RecordInfo>, usize)> {
    let mut out = vec![];
    let mut skipped = 0usize;
    let finding_paths: Vec<PathBuf> = match finding_filter {
        Some(reference) => vec![store.resolve_finding(reference)?],
        None => store.record_paths("finding")?,
    };
    for path in finding_paths {
        let record_ref = {
            let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let parts: Vec<String> = dir
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            if parts.len() >= 3 {
                parts[parts.len() - 3..].join("/")
            } else {
                dir.display().to_string()
            }
        };
        match load_one_record(store, &path, "finding", record_ref) {
            Some(info) => out.push(info),
            None => skipped += 1,
        }
    }
    let hunt_paths: Vec<PathBuf> = match hunt_filter {
        Some(reference) => vec![store.resolve_hunt(reference)?],
        None => store.record_paths("hunt")?,
    };
    for path in hunt_paths {
        let record_ref = path
            .parent()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match load_one_record(store, &path, "hunt", record_ref) {
            Some(info) => out.push(info),
            None => skipped += 1,
        }
    }
    Ok((out, skipped))
}

fn push_candidate(
    out: &mut Vec<Candidate>,
    info: &RecordInfo,
    elig: &Elig,
    category: &str,
    path: PathBuf,
) {
    let bytes = bytes_under(&path, true, true);
    out.push(Candidate {
        record_kind: info.kind.clone(),
        record: info.record_ref.clone(),
        record_path: display_path(&info.dir),
        state: Some(info.state.clone()),
        category: category.to_string(),
        path,
        bytes,
        elig: elig.clone(),
        pinned: false,
        registered: true,
        owner_hunt: None,
    });
}

fn walk_record_dir(
    info: &RecordInfo,
    elig: &Elig,
    dir: &Path,
    rel: &[String],
    out: &mut Vec<Candidate>,
) {
    for path in sorted_entries(dir) {
        let Ok(md) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = md.file_type();
        if ft.is_symlink() {
            continue;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == ".git" {
            continue;
        }
        if is_keep_path(&path) {
            continue;
        }
        let mut rel2: Vec<String> = rel.to_vec();
        rel2.push(name.clone());
        let in_scratch = rel2.first().map(|s| s == ".scratch").unwrap_or(false);
        let in_review =
            rel2.len() >= 3 && rel2[0] == ".scratch" && rel2[1] == "video" && rel2[2] == "review";
        if ft.is_dir() {
            if rel2.len() == 3 && rel2[0] == ".scratch" && rel2[1] == "video" && rel2[2] == "review"
            {
                walk_record_dir(info, elig, &path, &rel2, out);
            } else if in_review && rel2.len() > 3 {
                push_candidate(out, info, elig, "review-media", path);
            } else if in_scratch && BUILD_DIR_NAMES.contains(&name.as_str()) {
                push_candidate(out, info, elig, "build", path);
            } else if in_scratch && rel2.len() == 2 && PAYLOAD_DIR_NAMES.contains(&name.as_str()) {
                push_candidate(out, info, elig, "payload-work", path);
            } else if in_scratch && TEMP_DIR_NAMES.contains(&name.as_str()) {
                push_candidate(out, info, elig, "scratch-temp", path);
            } else {
                walk_record_dir(info, elig, &path, &rel2, out);
            }
        } else if ft.is_file() {
            if name == "raw.mp4" {
                push_candidate(out, info, elig, "raw-video", path);
            } else if in_review {
                push_candidate(out, info, elig, "review-media", path);
            } else if in_scratch && (name.ends_with(".log") || name.ends_with(".tmp")) {
                push_candidate(out, info, elig, "scratch-temp", path);
            }
        }
    }
}

fn scan_record_candidates(
    info: &RecordInfo,
    retention_days: i64,
    today: chrono::NaiveDate,
) -> Vec<Candidate> {
    let elig = record_eligibility(&info.kind, &info.record, retention_days, today);
    let mut out = vec![];
    if info.dir.is_dir() {
        walk_record_dir(info, &elig, &info.dir, &[], &mut out);
    }
    out
}

#[derive(Clone, Default)]
pub struct RegEntry {
    pub path: String,
    pub kind: String,
    pub remote: Option<String>,
    pub remote_hash: Option<String>,
    pub head: Option<String>,
    pub pinned: bool,
    pub pin_reason: Option<String>,
    pub owner_hunt: Option<String>,
    pub owner_program: Option<String>,
    pub last_use: Option<String>,
}

impl RegEntry {
    fn to_json(&self) -> Value {
        let opt =
            |v: &Option<String>| -> Value { v.clone().map(Value::String).unwrap_or(Value::Null) };
        make_obj(vec![
            ("path", Value::String(self.path.clone())),
            ("kind", Value::String(self.kind.clone())),
            ("remote", opt(&self.remote)),
            ("remote_hash", opt(&self.remote_hash)),
            ("head", opt(&self.head)),
            ("owner_hunt", opt(&self.owner_hunt)),
            ("owner_program", opt(&self.owner_program)),
            ("last_use", opt(&self.last_use)),
            ("pinned", Value::Bool(self.pinned)),
            ("pin_reason", opt(&self.pin_reason)),
        ])
    }
}

pub const REGISTRY_VERSION: u64 = 1;

pub fn registry_file_path(cache: &Path) -> PathBuf {
    cache.join("registry.json")
}

/// Canonical spelling of a remote for hashing: scheme and host lowercased
/// (userinfo case preserved), trailing slashes and one trailing .git
/// suffix removed. Path case is preserved.
pub fn normalize_remote_url(raw: &str) -> String {
    let mut t = raw.trim().to_string();
    loop {
        let prev_len = t.len();
        while t.ends_with('/') {
            t.pop();
        }
        if t.len() > 4 && t.to_lowercase().ends_with(".git") {
            t.truncate(t.len() - 4);
        }
        if t.len() == prev_len {
            break;
        }
    }
    if let Some(pos) = t.find("://") {
        let scheme = t[..pos].to_lowercase();
        let rest = &t[pos + 3..];
        let (auth, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let auth_norm = match auth.rfind('@') {
            Some(at) => format!("{}@{}", &auth[..at], auth[at + 1..].to_lowercase()),
            None => auth.to_lowercase(),
        };
        return format!("{scheme}://{auth_norm}{path}");
    }
    if let Some(at) = t.find('@') {
        if let Some(rel) = t[at..].find(':') {
            let colon = at + rel;
            if !t[at..colon].contains('/') {
                return format!(
                    "{}@{}:{}",
                    &t[..at],
                    t[at + 1..colon].to_lowercase(),
                    &t[colon + 1..]
                );
            }
        }
    }
    t
}

/// First 16 hex chars of the SHA-256 of the normalized remote URL.
pub fn remote_hash(remote: &str) -> String {
    let normalized = normalize_remote_url(remote);
    let digest = Sha256::digest(normalized.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[allow(dead_code)]
pub fn mirror_rel_path(remote: &str) -> String {
    format!("clones/mirrors/{}.git", remote_hash(remote))
}

/// One path component naming a hunt/program owner under the canonical
/// layout. Separators and dot segments are refused; other characters
/// outside [A-Za-z0-9._-] become '-'.
#[allow(dead_code)]
pub fn owner_key(owner: &str) -> Res<String> {
    let trimmed = owner.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return zb_err(format!(
            "gc register: owner key must be one path component, got {}",
            name_text_str(trimmed)
        ));
    }
    let mapped: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if mapped.is_empty() || mapped == "." || mapped == ".." {
        return zb_err(format!(
            "gc register: owner key must be one path component, got {}",
            name_text_str(trimmed)
        ));
    }
    Ok(mapped)
}

#[allow(dead_code)]
pub fn worktree_rel_path(owner: &str, remote: &str) -> Res<String> {
    Ok(format!(
        "clones/worktrees/{}/{}",
        owner_key(owner)?,
        remote_hash(remote)
    ))
}

fn registry_path_ok(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\\') {
        return false;
    }
    // Textual segment check first: Path::components silently drops '.'
    // segments and duplicate separators, so they must be refused here.
    if rel
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return false;
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return false;
    }
    path.components().all(|c| matches!(c, Component::Normal(_)))
}
pub struct RegistryFile {
    pub present: bool,
    pub entries: Vec<RegEntry>,
    pub skipped: usize,
}

/// Strict registry read: an existing but unreadable, malformed, or
/// unsupported-version registry is an error (fail closed), never an
/// empty registry. Entry-level defects (bad path, non-bool pin) skip
/// the entry and count in the skipped tally, matching the T1 seam. A
/// bare top-level array and an object without version are legacy v1.
pub fn load_registry_file(cache: &Path) -> Res<RegistryFile> {
    let path = registry_file_path(cache);
    if !path.exists() {
        return Ok(RegistryFile {
            present: false,
            entries: vec![],
            skipped: 0,
        });
    }
    let data = read_json(&path).map_err(|e| format!("gc registry {}: {}", path.display(), e))?;
    let arr: Vec<Value> = if let Some(a) = data.as_array() {
        a.clone()
    } else if let Some(obj) = data.as_object() {
        if let Some(version) = obj.get("version") {
            if version.as_u64() != Some(REGISTRY_VERSION) {
                return zb_err(format!(
                    "gc registry {}: unsupported version {} (expected {})",
                    path.display(),
                    version,
                    REGISTRY_VERSION
                ));
            }
        }
        let Some(a) = obj.get("entries").and_then(|v| v.as_array()) else {
            return zb_err(format!(
                "gc registry {}: entries must be a list",
                path.display()
            ));
        };
        a.clone()
    } else {
        return zb_err(format!(
            "gc registry {}: must be an object with version and entries, or a legacy list",
            path.display()
        ));
    };
    let mut out = vec![];
    let mut skipped = 0usize;
    for entry in arr {
        if !entry.is_object() {
            skipped += 1;
            continue;
        }
        let entry_path = get_str(&entry, "path").unwrap_or_default();
        if !registry_path_ok(&entry_path) {
            skipped += 1;
            continue;
        }
        if entry
            .get("pinned")
            .is_some_and(|v| !v.is_null() && v.as_bool().is_none())
        {
            skipped += 1;
            continue;
        }
        let remote = get_str(&entry, "remote");
        let entry_hash =
            get_str(&entry, "remote_hash").or_else(|| remote.as_ref().map(|r| remote_hash(r)));
        out.push(RegEntry {
            path: entry_path,
            kind: get_str(&entry, "kind").unwrap_or_default(),
            remote,
            remote_hash: entry_hash,
            head: get_str(&entry, "head"),
            pinned: entry
                .get("pinned")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            pin_reason: get_str(&entry, "pin_reason"),
            owner_hunt: get_str(&entry, "owner_hunt"),
            owner_program: get_str(&entry, "owner_program"),
            last_use: get_str(&entry, "last_use"),
        });
    }
    Ok(RegistryFile {
        present: true,
        entries: out,
        skipped,
    })
}

/// Doctor view of the registry: (error, warning). An invalid file is an
/// error; skipped entries are a warning.
pub fn gc_registry_problems(cache: &Path) -> (Option<String>, Option<String>) {
    match load_registry_file(cache) {
        Err(e) => (Some(e), None),
        Ok(file) => {
            if file.skipped > 0 {
                (
                    None,
                    Some(format!(
                        "gc registry {}: {} invalid entries skipped",
                        registry_file_path(cache).display(),
                        file.skipped
                    )),
                )
            } else {
                (None, None)
            }
        }
    }
}

fn write_registry_file(cache: &Path, entries: &[RegEntry]) -> Res<()> {
    let mut sorted: Vec<&RegEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let doc = make_obj(vec![
        ("version", Value::from(REGISTRY_VERSION)),
        (
            "entries",
            Value::Array(sorted.iter().map(|e| e.to_json()).collect()),
        ),
    ]);
    atomic_write(&registry_file_path(cache), &json_dumps(&doc))
}

fn normalize_register_path(raw: &str) -> Res<String> {
    let trimmed = raw.trim();
    if trimmed.contains('\\') || !registry_path_ok(trimmed) {
        return zb_err(format!(
            "gc register --path must be a cache-relative path with no empty, '.' or '..' segments: {}",
            name_text_str(trimmed)
        ));
    }
    let parts: Vec<String> = Path::new(trimmed)
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    Ok(parts.join("/"))
}

fn validate_register_path(path: &str, kind: &str) -> Res<()> {
    let segs: Vec<&str> = path.split('/').collect();
    match kind {
        "mirror" => {
            if segs.len() != 3
                || segs[0] != "clones"
                || segs[1] != "mirrors"
                || !segs[2].ends_with(".git")
                || segs[2].len() <= 4
            {
                return zb_err(format!(
                    "gc register: a mirror path must be clones/mirrors/<name>.git, got {}",
                    name_text_str(path)
                ));
            }
        }
        "worktree" => {
            if segs.len() != 4 || segs[0] != "clones" || segs[1] != "worktrees" {
                return zb_err(format!(
                    "gc register: a worktree path must be clones/worktrees/<owner-key>/<name>, got {}",
                    name_text_str(path)
                ));
            }
        }
        _ => {
            return zb_err(format!(
                "gc register --kind must be mirror or worktree, got {}",
                name_text_str(kind)
            ))
        }
    }
    Ok(())
}

fn path_is_ancestor(ancestor: &str, other: &str) -> bool {
    !ancestor.is_empty() && other.starts_with(&format!("{}/", ancestor))
}

fn validate_no_overlap(path: &str, entries: &[RegEntry]) -> Res<()> {
    for entry in entries {
        if entry.path == path {
            continue;
        }
        if path_is_ancestor(path, &entry.path) || path_is_ancestor(&entry.path, path) {
            return zb_err(format!(
                "gc register: path {} overlaps registered path {}; registered paths must not nest",
                name_text_str(path),
                name_text_str(&entry.path)
            ));
        }
    }
    Ok(())
}

fn is_full_hex_sha(value: &str) -> bool {
    value.len() == 40 && value.chars().all(|c| c.is_ascii_hexdigit())
}

/// HEAD of the git repo rooted exactly at dir (bare mirror or worktree, a
/// linked worktree included). None when dir is not the repo's own root.
fn repo_head(dir: &Path) -> Option<String> {
    let dir_r = resolve_path(dir);
    match git_line(dir, &["rev-parse", "--show-toplevel"]) {
        Ok(top) => {
            if resolve_path(Path::new(top.trim())) != dir_r {
                return None;
            }
        }
        Err(_) => {
            if git_line(dir, &["rev-parse", "--is-bare-repository"])
                .ok()
                .as_deref()
                != Some("true")
            {
                return None;
            }
        }
    }
    git_line(dir, &["rev-parse", "HEAD"])
        .ok()
        .filter(|h| !h.is_empty())
}

/// Exclusive lock: create_new lockfile under the cache root, bounded retry
/// with backoff, stale lock (older than 60s) broken only under a flock.
fn acquire_registry_lock(cache: &Path) -> Res<FileLock> {
    acquire_file_lock(
        &cache.join(".registry.lock"),
        "gc registry lock",
        FILE_LOCK_STALE_SECS,
    )
}

pub struct RegisterOpts {
    pub path: String,
    pub kind: String,
    pub remote: String,
    pub head: Option<String>,
    pub owner_hunt: Option<String>,
    pub owner_program: Option<String>,
    pub pin: bool,
    pub unpin: bool,
    pub pin_reason: Option<String>,
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value.and_then(|v| {
        let t = v.trim().to_string();
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    })
}

pub fn cmd_gc_register(opts: RegisterOpts, as_json: bool) -> Res<i32> {
    let path = normalize_register_path(&opts.path)?;
    if !matches!(opts.kind.as_str(), "mirror" | "worktree") {
        return zb_err(format!(
            "gc register --kind must be mirror or worktree, got {}",
            name_text_str(&opts.kind)
        ));
    }
    let remote = opts.remote.trim().to_string();
    if remote.is_empty() {
        return zb_err("gc register --remote must not be empty");
    }
    if opts.pin && opts.unpin {
        return zb_err("gc register: --pin and --unpin cannot be combined");
    }
    if opts.unpin && opts.pin_reason.is_some() {
        return zb_err("gc register: --unpin cannot be combined with --pin-reason");
    }
    validate_register_path(&path, &opts.kind)?;
    let cache = resolve_cache_root();
    let _lock = acquire_registry_lock(&cache)?;
    let mut file = load_registry_file(&cache)?;
    validate_no_overlap(&path, &file.entries)?;
    let existing = file.entries.iter().find(|e| e.path == path).cloned();
    let pinned = if opts.unpin {
        false
    } else if opts.pin {
        true
    } else {
        existing.as_ref().map(|e| e.pinned).unwrap_or(false)
    };
    let pin_reason = if opts.unpin {
        None
    } else {
        clean_opt(opts.pin_reason.clone()).or_else(|| {
            if pinned {
                existing.as_ref().and_then(|e| e.pin_reason.clone())
            } else {
                None
            }
        })
    };
    if pin_reason.is_some() && !pinned {
        return zb_err("gc register --pin-reason requires --pin");
    }
    let head = match clean_opt(opts.head.clone()) {
        Some(h) => {
            if !is_full_hex_sha(&h) {
                return zb_err(format!(
                    "gc register --head must be a full 40-hex commit SHA, got {}",
                    name_text_str(&h)
                ));
            }
            Some(h)
        }
        None => {
            let dir = cache.join(&path);
            if dir.exists() {
                match repo_head(&dir) {
                    Some(h) => Some(h),
                    None => {
                        return zb_err(format!(
                            "gc register: {} exists but is not a git repository with a HEAD commit; pass --head",
                            dir.display()
                        ))
                    }
                }
            } else {
                return zb_err(format!(
                    "gc register: {} does not exist; pass --head",
                    cache.join(&path).display()
                ));
            }
        }
    };
    let entry = RegEntry {
        path: path.clone(),
        kind: opts.kind.clone(),
        remote: Some(remote.clone()),
        remote_hash: Some(remote_hash(&remote)),
        head,
        pinned,
        pin_reason,
        owner_hunt: clean_opt(opts.owner_hunt.clone())
            .or_else(|| existing.as_ref().and_then(|e| e.owner_hunt.clone())),
        owner_program: clean_opt(opts.owner_program.clone())
            .or_else(|| existing.as_ref().and_then(|e| e.owner_program.clone())),
        last_use: Some(utc_today()),
    };
    file.entries.retain(|e| e.path != path);
    file.entries.push(entry.clone());
    write_registry_file(&cache, &file.entries)?;
    if as_json {
        print_json(&entry.to_json());
    } else {
        println!(
            "registered {} kind={} remote_hash={} head={} pinned={}",
            entry.path,
            entry.kind,
            entry.remote_hash.clone().unwrap_or_default(),
            entry.head.clone().unwrap_or_default(),
            entry.pinned
        );
    }
    Ok(0)
}

pub fn cmd_gc_registry_list(as_json: bool) -> Res<i32> {
    let cache = resolve_cache_root();
    let file = load_registry_file(&cache)?;
    let mut entries = file.entries.clone();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    if as_json {
        print_json(&make_obj(vec![
            ("version", Value::from(REGISTRY_VERSION)),
            ("registry_present", Value::Bool(file.present)),
            (
                "entries",
                Value::Array(entries.iter().map(|e| e.to_json()).collect()),
            ),
        ]));
    } else {
        println!("Cache registry ({} entries):", entries.len());
        if entries.is_empty() {
            println!("  (none)");
        }
        for e in &entries {
            println!(
                "  {} kind={} remote_hash={} head={} owner_hunt={} owner_program={} last_use={} pinned={}",
                e.path,
                e.kind,
                e.remote_hash.clone().unwrap_or_default(),
                e.head.clone().unwrap_or_default(),
                e.owner_hunt.clone().unwrap_or_default(),
                e.owner_program.clone().unwrap_or_default(),
                e.last_use.clone().unwrap_or_default(),
                e.pinned
            );
        }
    }
    Ok(0)
}

fn registry_match<'a>(entries: &'a [RegEntry], rel: &str) -> Option<&'a RegEntry> {
    let mut best: Option<&RegEntry> = None;
    for entry in entries {
        if entry.path.is_empty() {
            continue;
        }
        if rel == entry.path || rel.starts_with(&format!("{}/", entry.path)) {
            if best
                .map(|b| b.path.len() <= entry.path.len())
                .unwrap_or(true)
            {
                best = Some(entry);
            }
        }
    }
    best
}

/// Read-side layout validation: a clone-worktree candidate must be exactly
/// clones/worktrees/<owner-key>/<name>, so a legacy entry such as
/// clones/worktrees/lane1 never makes the whole owner dir a candidate.
fn is_canonical_worktree_rel(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    segs.len() == 4
        && segs[0] == "clones"
        && segs[1] == "worktrees"
        && !segs[2].is_empty()
        && !segs[3].is_empty()
}

fn entry_shadowed(path: &str, registry: &[RegEntry]) -> bool {
    registry.iter().any(|o| {
        o.path != path && (path_is_ancestor(path, &o.path) || path_is_ancestor(&o.path, path))
    })
}

fn registry_eligibility(
    store: &Store,
    entry: &RegEntry,
    retention_days: i64,
    today: chrono::NaiveDate,
) -> (Elig, Option<String>) {
    let pinned_basis = |mut elig: Elig| {
        elig.eligible = false;
        elig.elapsed = false;
        elig.basis = "plan-only: pinned".to_string();
        elig
    };
    if let Some(owner) = &entry.owner_hunt {
        match store.load_hunt(owner) {
            Ok((path, record)) => {
                let mut elig = record_eligibility("hunt", &record, retention_days, today);
                let state = get_str(&record, "state");
                if entry.pinned {
                    elig = pinned_basis(elig);
                }
                let _ = path;
                return (elig, state);
            }
            Err(_) => {
                let elig = Elig {
                    terminal_date: None,
                    source: None,
                    eligible_after: None,
                    elapsed: false,
                    eligible: false,
                    basis: "plan-only: unknown owner hunt".to_string(),
                };
                return (elig, None);
            }
        }
    }
    if let Some(program) = &entry.owner_program {
        match store.load_program(program) {
            Ok((_p, record)) => {
                let state = get_str(&record, "state");
                let terminal = matches!(state.as_deref(), Some("closed") | Some("ineligible"));
                let elig = Elig {
                    terminal_date: None,
                    source: None,
                    eligible_after: None,
                    elapsed: false,
                    eligible: false,
                    basis: if terminal {
                        "plan-only: no measurable terminal date for program owner".to_string()
                    } else {
                        "plan-only: program owner not terminal".to_string()
                    },
                };
                return (elig, state);
            }
            Err(_) => {
                return (
                    Elig {
                        terminal_date: None,
                        source: None,
                        eligible_after: None,
                        elapsed: false,
                        eligible: false,
                        basis: "plan-only: unknown owner program".to_string(),
                    },
                    None,
                );
            }
        }
    }
    // No live owner recorded: eligibility rides on last_use, if measurable.
    let date = entry.last_use.as_ref().and_then(|s| {
        let first10: String = s.chars().take(10).collect();
        parse_date_strict(&first10).ok()
    });
    match date {
        Some(d) => {
            let after = retention_eligible_after(d, retention_days);
            let elapsed = after.map(|a| today >= a).unwrap_or(false);
            let mut elig = Elig {
                terminal_date: Some(d),
                source: Some("registry.last_use".to_string()),
                eligible_after: after,
                elapsed,
                eligible: elapsed && !entry.pinned,
                basis: if entry.pinned {
                    "plan-only: pinned".to_string()
                } else if elapsed {
                    "no live owner + retention elapsed".to_string()
                } else {
                    format!(
                        "plan-only: retention until {}",
                        after.map(|a| a.to_string()).unwrap_or_default()
                    )
                },
            };
            if entry.pinned {
                elig.elapsed = false;
            }
            (elig, None)
        }
        None => (
            Elig {
                terminal_date: None,
                source: None,
                eligible_after: None,
                elapsed: false,
                eligible: false,
                basis: if entry.pinned {
                    "plan-only: pinned".to_string()
                } else {
                    "plan-only: no live owner and no measurable last_use date".to_string()
                },
            },
            None,
        ),
    }
}

fn walk_cache_builds(dir: &Path, cache: &Path, out: &mut Vec<PathBuf>) {
    for path in sorted_entries(dir) {
        let Ok(md) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = md.file_type();
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == ".git" {
            continue;
        }
        if BUILD_DIR_NAMES.contains(&name.as_str()) && path != cache {
            out.push(path);
        } else {
            walk_cache_builds(&path, cache, out);
        }
    }
}

fn scan_cache(
    store: &Store,
    cache: &Path,
    retention_days: i64,
    today: chrono::NaiveDate,
    registry: &[RegEntry],
) -> (Vec<Candidate>, Vec<Value>, Vec<Value>) {
    let mut candidates = vec![];
    let mut registered_rows = vec![];
    let mut legacy_rows = vec![];
    if !cache.is_dir() {
        return (candidates, registered_rows, legacy_rows);
    }
    let cache_canon = std::fs::canonicalize(cache).unwrap_or_else(|_| cache.to_path_buf());
    for entry in registry {
        if entry.kind != "worktree" {
            continue;
        }
        // Defense in depth: a worktree entry outside the canonical worktree
        // root, or nested with another entry, never becomes a candidate.
        if !is_canonical_worktree_rel(&entry.path) || entry_shadowed(&entry.path, registry) {
            continue;
        }
        let abs = cache.join(&entry.path);
        if !abs.exists() {
            continue;
        }
        let Ok(abs_canon) = std::fs::canonicalize(&abs) else {
            continue;
        };
        if abs_canon == cache_canon || !abs_canon.starts_with(&cache_canon) {
            continue;
        }
        let (elig, state) = registry_eligibility(store, entry, retention_days, today);
        let entry_bytes = bytes_under(&abs, true, true);
        candidates.push(Candidate {
            record_kind: "cache".to_string(),
            record: entry.path.clone(),
            record_path: display_path(&abs),
            state,
            category: "clone-worktree".to_string(),
            path: abs,
            bytes: entry_bytes,
            elig,
            pinned: entry.pinned,
            registered: true,
            owner_hunt: entry.owner_hunt.clone(),
        });
    }
    let mut builds = vec![];
    walk_cache_builds(cache, cache, &mut builds);
    builds.sort();
    for build in builds {
        let rel = build
            .strip_prefix(cache)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| display_path(&build));
        let bytes = bytes_under(&build, true, true);
        match registry_match(registry, &rel) {
            Some(entry) => {
                registered_rows.push(make_obj(vec![
                    ("path", Value::String(display_path(&build))),
                    ("bytes", Value::from(bytes)),
                    ("registered", Value::Bool(true)),
                    ("entry", Value::String(entry.path.clone())),
                ]));
                if entry.kind == "worktree"
                    && is_canonical_worktree_rel(&entry.path)
                    && !rel.starts_with("clones/mirrors/")
                    && !entry_shadowed(&entry.path, registry)
                {
                    let (elig, state) = registry_eligibility(store, entry, retention_days, today);
                    candidates.push(Candidate {
                        record_kind: "cache".to_string(),
                        record: entry.path.clone(),
                        record_path: display_path(&cache.join(&entry.path)),
                        state,
                        category: "cache-build".to_string(),
                        path: build,
                        bytes,
                        elig,
                        pinned: entry.pinned,
                        registered: true,
                        owner_hunt: entry.owner_hunt.clone(),
                    });
                }
            }
            None => {
                legacy_rows.push(make_obj(vec![
                    ("path", Value::String(display_path(&build))),
                    ("bytes", Value::from(bytes)),
                    ("registered", Value::Bool(false)),
                ]));
            }
        }
    }
    registered_rows.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    legacy_rows.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    (candidates, registered_rows, legacy_rows)
}

fn remote_of_copy(copy: &Path) -> Option<String> {
    let mut config_path: Option<PathBuf> = None;
    let git_entry = copy.join(".git");
    if git_entry.is_dir() {
        config_path = Some(git_entry.join("config"));
    } else if git_entry.is_file() {
        if let Ok(text) = std::fs::read_to_string(&git_entry) {
            if let Some(rest) = text.trim().strip_prefix("gitdir:") {
                let target = rest.trim();
                let tp = Path::new(target);
                let resolved = if tp.is_absolute() {
                    tp.to_path_buf()
                } else {
                    copy.join(tp)
                };
                // A linked worktree's gitdir has a commondir file naming the
                // main repo; its remote config lives there, not in gitdir.
                let base = std::fs::read_to_string(resolved.join("commondir"))
                    .ok()
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty())
                    .map(|c| {
                        let cp = Path::new(&c);
                        if cp.is_absolute() {
                            cp.to_path_buf()
                        } else {
                            resolved.join(cp)
                        }
                    })
                    .unwrap_or_else(|| resolved.clone());
                config_path = Some(base.join("config"));
            }
        }
    }
    if config_path.is_none()
        && copy
            .file_name()
            .map(|n| n.to_string_lossy().ends_with(".git"))
            .unwrap_or(false)
    {
        config_path = Some(copy.join("config"));
    }
    let text = std::fs::read_to_string(config_path?).ok()?;
    let mut in_origin = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_origin = t == "[remote \"origin\"]";
            continue;
        }
        if in_origin && t.starts_with("url") {
            if let Some(eq) = t.find('=') {
                let url = t[eq + 1..].trim().to_string();
                if !url.is_empty() {
                    return Some(url);
                }
            }
        }
    }
    None
}

fn find_copies(dir: &Path, out: &mut Vec<PathBuf>) {
    let is_bare = dir
        .file_name()
        .map(|n| n.to_string_lossy().ends_with(".git"))
        .unwrap_or(false)
        && dir.join("config").is_file()
        && dir.join("HEAD").is_file();
    if is_bare || dir.join(".git").exists() {
        out.push(dir.to_path_buf());
        return;
    }
    for path in sorted_entries(dir) {
        let Ok(md) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if md.file_type().is_symlink() || !md.file_type().is_dir() {
            continue;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == ".git" {
            continue;
        }
        find_copies(&path, out);
    }
}

fn clone_groups(cache: &Path, registry: &[RegEntry]) -> Vec<Value> {
    if !cache.is_dir() {
        return vec![];
    }
    let mut copies = vec![];
    find_copies(cache, &mut copies);
    // Group key: the registry remote_hash when the copy is registered (so
    // URL spelling variants of one remote merge), else the raw remote.
    let mut by_key: BTreeMap<String, (String, Option<String>, Vec<(String, u64)>)> =
        BTreeMap::new();
    for copy in copies {
        let bytes = bytes_under(&copy, true, false);
        let rel = copy
            .strip_prefix(cache)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let reg = registry_match(registry, &rel);
        let registered_hash = reg
            .and_then(|e| e.remote_hash.clone())
            .filter(|h| !h.is_empty());
        // A registered copy groups by its registry hash even when its git
        // remote cannot be read (linked worktree), so it is never dropped.
        let remote = remote_of_copy(&copy).or_else(|| reg.and_then(|e| e.remote.clone()));
        let Some(remote) = remote else {
            continue;
        };
        let (key, hash) = match &registered_hash {
            Some(h) => (format!("hash:{h}"), Some(h.clone())),
            None => (format!("remote:{remote}"), None),
        };
        let slot = by_key
            .entry(key)
            .or_insert_with(|| (remote.clone(), hash, vec![]));
        slot.2.push((display_path(&copy), bytes));
    }
    let mut out = vec![];
    for (_key, (remote, hash, mut rows)) in by_key {
        rows.sort();
        let total: u64 = rows.iter().map(|r| r.1).sum();
        let largest = rows.iter().map(|r| r.1).max().unwrap_or(0);
        out.push(make_obj(vec![
            ("remote", Value::String(remote)),
            (
                "remote_hash",
                hash.map(Value::String).unwrap_or(Value::Null),
            ),
            (
                "copies",
                Value::Array(
                    rows.iter()
                        .map(|(p, b)| {
                            make_obj(vec![
                                ("path", Value::String(p.clone())),
                                ("bytes", Value::from(*b)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("copy_count", Value::from(rows.len() as u64)),
            ("wasted_bytes", Value::from(total.saturating_sub(largest))),
        ]));
    }
    out
}

fn canonical_existing(path: &Path) -> PathBuf {
    if path.exists() {
        std::fs::canonicalize(path).unwrap_or_else(|_| resolve_path(path))
    } else {
        resolve_path(path)
    }
}

fn scan_roots(store: &Store, cache: &Path) -> Vec<PathBuf> {
    let store_c = canonical_existing(&store.root);
    let cache_c = canonical_existing(cache);
    if cache_c.starts_with(&store_c) {
        return vec![store_c];
    }
    if store_c.starts_with(&cache_c) {
        return vec![cache_c];
    }
    let mut roots = vec![store_c];
    if cache.exists() {
        roots.push(cache_c);
    }
    roots
}

fn walk_files(dir: &Path, objects_dir: &Path, min_bytes: u64, out: &mut Vec<(u64, PathBuf)>) {
    for path in sorted_entries(dir) {
        let Ok(md) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = md.file_type();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if path == objects_dir {
                continue;
            }
            walk_files(&path, objects_dir, min_bytes, out);
        } else if ft.is_file() && md.len() >= min_bytes {
            out.push((md.len(), path));
        }
    }
}

struct DupGroup {
    sha256: String,
    size: u64,
    paths: Vec<PathBuf>,
}

#[derive(Clone, Copy, Default)]
struct DupAccounting {
    reclaimable: u64,
    distinct_inodes: usize,
    cross_device: usize,
}

fn cas_object_path(store_c: &Path, sha256: &str) -> PathBuf {
    store_c
        .join("objects/sha256")
        .join(&sha256[..2])
        .join(sha256)
}

enum CasObject {
    /// No CAS object yet: dedup creates it from the first linkable source.
    Absent,
    /// A CAS object holding the group content, with its inode when readable.
    Verified(Option<(u64, u64)>),
    /// A CAS object whose content does not match: dedup refuses the group.
    Mismatch,
}

/// Classify the CAS object the way dedup reads it.
fn cas_object(cas: &Path, sha256: &str) -> CasObject {
    if !cas.is_file() {
        return CasObject::Absent;
    }
    match hash_file(cas) {
        Ok(h) if h == sha256 => CasObject::Verified(inode_key(cas)),
        _ => CasObject::Mismatch,
    }
}

enum DedupTarget {
    /// Dedup consolidates the group into this inode.
    Inode((u64, u64)),
    /// Dedup skips the group or cannot link any path: nothing is reclaimed.
    Nothing,
}

/// The inode dedup consolidates a group into, decided with the same CAS
/// check dedup uses: the verified CAS object's inode, else the first path on
/// the store's device (dedup hardlinks it to create the CAS object). A
/// corrupt CAS object makes dedup refuse the whole group.
fn dedup_target(store_c: &Path, store_dev: u64, group: &DupGroup) -> DedupTarget {
    match cas_object(&cas_object_path(store_c, &group.sha256), &group.sha256) {
        CasObject::Mismatch => return DedupTarget::Nothing,
        CasObject::Verified(Some(inode)) => return DedupTarget::Inode(inode),
        CasObject::Verified(None) => return DedupTarget::Nothing,
        CasObject::Absent => {}
    }
    group
        .paths
        .iter()
        .filter_map(|p| inode_key(p))
        .find(|(dev, _)| *dev == store_dev)
        .map(DedupTarget::Inode)
        .unwrap_or(DedupTarget::Nothing)
}

/// What dedup could actually reclaim from a group. The CAS object lives on
/// the store's device, so only paths on that device can be hardlinked, and
/// only when their inode differs from the target inode. Paths on another
/// device can never be linked. A non-target inode counts once however many
/// group paths share it: relinking them frees that inode only once.
/// distinct_inodes counts unique (device, inode) pairs, so a group already
/// sharing one inode reports 1.
fn dup_accounting(store_c: &Path, group: &DupGroup) -> DupAccounting {
    let mut acc = DupAccounting::default();
    let Ok(store_md) = std::fs::metadata(store_c) else {
        acc.cross_device = group.paths.len();
        return acc;
    };
    let store_dev = store_md.dev();
    let target = dedup_target(store_c, store_dev, group);
    let mut inodes: BTreeSet<(u64, u64)> = BTreeSet::new();
    for path in &group.paths {
        let Some(key) = inode_key(path) else {
            continue;
        };
        let first_seen = inodes.insert(key);
        if key.0 != store_dev {
            acc.cross_device += 1;
        } else if let DedupTarget::Inode(target) = target {
            if target != key && first_seen {
                acc.reclaimable = acc.reclaimable.saturating_add(group.size);
            }
        }
    }
    acc.distinct_inodes = inodes.len();
    acc
}

impl DupGroup {
    fn to_json(&self, acc: &DupAccounting) -> Value {
        make_obj(vec![
            ("sha256", Value::String(self.sha256.clone())),
            ("size", Value::from(self.size)),
            (
                "paths",
                Value::Array(
                    self.paths
                        .iter()
                        .map(|p| Value::String(display_path(p)))
                        .collect(),
                ),
            ),
            ("path_count", Value::from(self.paths.len() as u64)),
            ("reclaimable_bytes", Value::from(acc.reclaimable)),
            ("distinct_inodes", Value::from(acc.distinct_inodes as u64)),
            ("cross_device_paths", Value::from(acc.cross_device as u64)),
        ])
    }
}

fn collect_dup_groups(store: &Store, cache: &Path, min_bytes: u64) -> Vec<DupGroup> {
    let store_c = canonical_existing(&store.root);
    let objects_dir = store_c.join("objects");
    let mut files: Vec<(u64, PathBuf)> = vec![];
    for root in scan_roots(store, cache) {
        if root.is_dir() {
            walk_files(&root, &objects_dir, min_bytes, &mut files);
        }
    }
    let mut by_size: BTreeMap<u64, Vec<PathBuf>> = BTreeMap::new();
    for (size, path) in files {
        by_size.entry(size).or_default().push(path);
    }
    let mut by_hash: BTreeMap<(u64, String), Vec<PathBuf>> = BTreeMap::new();
    for (size, paths) in by_size {
        if paths.len() < 2 {
            continue;
        }
        for path in paths {
            let Ok(sha) = hash_file(&path) else { continue };
            by_hash.entry((size, sha)).or_default().push(path);
        }
    }
    let mut groups: Vec<DupGroup> = vec![];
    for ((size, sha), mut paths) in by_hash {
        if paths.len() < 2 {
            continue;
        }
        paths.sort_by_key(|p| display_path(p));
        paths.dedup();
        if paths.len() < 2 {
            continue;
        }
        groups.push(DupGroup {
            sha256: sha,
            size,
            paths,
        });
    }
    groups.sort_by(|a, b| a.sha256.cmp(&b.sha256));
    groups
}

pub struct PlanOpts {
    pub retention_override: Option<i64>,
    pub min_bytes: u64,
    pub finding: Option<String>,
    pub hunt: Option<String>,
}

fn build_plan_value(store: &Store, opts: &PlanOpts) -> Res<Value> {
    let settings = load_gc_settings(store)?;
    let (retention_days, retention_source) = match opts.retention_override {
        Some(days) => {
            if days < 0 {
                return zb_err("--retention-days must be a non-negative integer");
            }
            (days, "cli")
        }
        None => (settings.retention_days, "config"),
    };
    let today = gc_today();
    let cache = resolve_cache_root();
    let (records, skipped) = load_records(store, &opts.finding, &opts.hunt)?;
    let mut candidates: Vec<Candidate> = vec![];
    for info in &records {
        candidates.extend(scan_record_candidates(info, retention_days, today));
    }
    let registry_file = load_registry_file(&cache)?;
    let registry_present = registry_file.present;
    let skipped_registry = registry_file.skipped;
    let registry = &registry_file.entries;
    let (cache_candidates, registered_rows, legacy_rows) =
        scan_cache(store, &cache, retention_days, today, registry);
    let hunt_filter_keys: Vec<String> = match &opts.hunt {
        Some(f) => {
            let mut keys = vec![f.clone()];
            if let Ok(hunt_path) = store.resolve_hunt(f) {
                if let Some(dir_name) = hunt_path
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                {
                    if !keys.contains(&dir_name) {
                        keys.push(dir_name.clone());
                    }
                    if let Some(slug) = hunt_slug_of(&dir_name) {
                        if !keys.contains(&slug) {
                            keys.push(slug);
                        }
                    }
                }
            }
            keys
        }
        None => vec![],
    };
    for cand in cache_candidates {
        if opts.finding.is_some() {
            continue;
        }
        if opts.hunt.is_some() {
            let owner = cand.owner_hunt.clone().unwrap_or_default();
            if !hunt_filter_keys.contains(&owner) && !hunt_filter_keys.contains(&cand.record) {
                continue;
            }
        }
        candidates.push(cand);
    }
    candidates.sort_by(|a, b| {
        a.record
            .cmp(&b.record)
            .then(a.category.cmp(&b.category))
            .then(display_path(&a.path).cmp(&display_path(&b.path)))
    });
    let groups = collect_dup_groups(store, &cache, opts.min_bytes);
    let store_c = canonical_existing(&store.root);
    let accounted: Vec<(DupGroup, DupAccounting)> = groups
        .into_iter()
        .map(|g| {
            let acc = dup_accounting(&store_c, &g);
            (g, acc)
        })
        .collect();
    let total_reclaimable: u64 = accounted.iter().map(|(_, acc)| acc.reclaimable).sum();
    let clones = clone_groups(&cache, registry);
    Ok(make_obj(vec![
        ("min_bytes", Value::from(opts.min_bytes)),
        ("retention_days", Value::from(retention_days)),
        (
            "retention_source",
            Value::String(retention_source.to_string()),
        ),
        ("registry_present", Value::Bool(registry_present)),
        ("registry_entries", Value::from(registry.len() as u64)),
        ("skipped_records", Value::from(skipped as u64)),
        (
            "skipped_registry_entries",
            Value::from(skipped_registry as u64),
        ),
        (
            "duplicates",
            Value::Array(accounted.iter().map(|(g, acc)| g.to_json(acc)).collect()),
        ),
        (
            "duplicates_total_reclaimable_bytes",
            Value::from(total_reclaimable),
        ),
        (
            "sweep_candidates",
            Value::Array(candidates.iter().map(|c| c.to_json()).collect()),
        ),
        ("clone_groups", Value::Array(clones)),
        ("regenerable_registered", Value::Array(registered_rows)),
        ("regenerable_legacy", Value::Array(legacy_rows)),
    ]))
}

fn json_str<'a>(v: &'a Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn json_u64(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(|x| x.as_u64()).unwrap_or(0)
}

fn render_plan_text(plan: &Value) -> String {
    let mut lines: Vec<String> = vec![];
    let dups = plan["duplicates"].as_array().cloned().unwrap_or_default();
    lines.push(format!(
        "Exact-duplicate groups ({} groups, reclaimable_bytes={}):",
        dups.len(),
        json_u64(plan, "duplicates_total_reclaimable_bytes")
    ));
    if dups.is_empty() {
        lines.push("  (none)".to_string());
    }
    for g in &dups {
        lines.push(format!(
            "  sha256={} size={} paths={} reclaimable_bytes={} distinct_inodes={} cross_device_paths={}",
            json_str(g, "sha256"),
            json_u64(g, "size"),
            json_u64(g, "path_count"),
            json_u64(g, "reclaimable_bytes"),
            json_u64(g, "distinct_inodes"),
            json_u64(g, "cross_device_paths")
        ));
        if let Some(paths) = g["paths"].as_array() {
            for p in paths {
                lines.push(format!("    {}", p.as_str().unwrap_or("")));
            }
        }
    }
    let cands = plan["sweep_candidates"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    lines.push(format!(
        "Terminal sweep candidates by category ({}):",
        cands.len()
    ));
    if cands.is_empty() {
        lines.push("  (none)".to_string());
    }
    for c in &cands {
        lines.push(format!(
            "  {} [{}] category={} bytes={} terminal_date={} source={} eligible_after={} eligible={} basis={} path={}",
            json_str(c, "record"),
            json_str(c, "state"),
            json_str(c, "category"),
            json_u64(c, "bytes"),
            json_str(c, "terminal_date"),
            json_str(c, "terminal_date_source"),
            json_str(c, "retention_eligible_after"),
            c["eligible"].as_bool().unwrap_or(false),
            json_str(c, "basis"),
            json_str(c, "path"),
        ));
    }
    let clones = plan["clone_groups"].as_array().cloned().unwrap_or_default();
    lines.push(format!("Clone groups by remote ({}):", clones.len()));
    if clones.is_empty() {
        lines.push("  (none)".to_string());
    }
    for g in &clones {
        let hash = json_str(g, "remote_hash");
        lines.push(format!(
            "  remote={} remote_hash={} copies={} wasted_bytes={}",
            json_str(g, "remote"),
            if hash.is_empty() { "-" } else { &hash },
            json_u64(g, "copy_count"),
            json_u64(g, "wasted_bytes")
        ));
        if let Some(copies) = g["copies"].as_array() {
            for copy in copies {
                lines.push(format!(
                    "    {} ({} bytes)",
                    json_str(copy, "path"),
                    json_u64(copy, "bytes")
                ));
            }
        }
    }
    lines.push("Regenerable cache directories:".to_string());
    lines.push("  Registered:".to_string());
    let registered = plan["regenerable_registered"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if registered.is_empty() {
        lines.push("    (none)".to_string());
    }
    for r in &registered {
        lines.push(format!(
            "    {} ({} bytes)",
            json_str(r, "path"),
            json_u64(r, "bytes")
        ));
    }
    lines.push("  Legacy (plan-only):".to_string());
    let legacy = plan["regenerable_legacy"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if legacy.is_empty() {
        lines.push("    (none)".to_string());
    }
    for r in &legacy {
        lines.push(format!(
            "    {} ({} bytes)",
            json_str(r, "path"),
            json_u64(r, "bytes")
        ));
    }
    lines.join("\n")
}

pub fn cmd_gc_plan(
    store: &Store,
    min_bytes: Option<u64>,
    retention_override: Option<i64>,
    finding: Option<String>,
    hunt: Option<String>,
    as_json: bool,
) -> Res<i32> {
    let opts = PlanOpts {
        retention_override,
        min_bytes: min_bytes.unwrap_or(GC_DEFAULT_MIN_BYTES),
        finding,
        hunt,
    };
    let plan = build_plan_value(store, &opts)?;
    if as_json {
        print_json(&plan);
    } else {
        println!("{}", render_plan_text(&plan));
    }
    Ok(0)
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_tmp_in(dir: &Path) -> PathBuf {
    loop {
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!(".zb-gc-tmp-{}-{}", std::process::id(), n));
        if !candidate.exists() {
            return candidate;
        }
    }
}

fn classify_io(e: &std::io::Error) -> String {
    if e.raw_os_error() == Some(18) {
        "cross-device".to_string()
    } else {
        os_error_text(e)
    }
}

pub fn cmd_gc_dedup(
    store: &Store,
    min_bytes: Option<u64>,
    dry_run: bool,
    as_json: bool,
) -> Res<i32> {
    let min = min_bytes.unwrap_or(GC_DEFAULT_MIN_BYTES);
    let cache = resolve_cache_root();
    let groups = collect_dup_groups(store, &cache, min);
    let store_c = canonical_existing(&store.root);
    let mut total_reclaimed: u64 = 0;
    let mut group_rows = vec![];
    let mut flat_skipped = vec![];
    for group in &groups {
        let mut reclaimed: u64 = 0;
        let mut skipped: Vec<Value> = vec![];
        if !dry_run {
            replicate_group(store_c.as_path(), group, &mut skipped, &mut reclaimed);
        }
        total_reclaimed = total_reclaimed.saturating_add(reclaimed);
        for s in &skipped {
            flat_skipped.push(make_obj(vec![
                ("sha256", Value::String(group.sha256.clone())),
                ("path", s["path"].clone()),
                ("reason", s["reason"].clone()),
            ]));
        }
        group_rows.push(make_obj(vec![
            ("sha256", Value::String(group.sha256.clone())),
            ("size", Value::from(group.size)),
            (
                "paths",
                Value::Array(
                    group
                        .paths
                        .iter()
                        .map(|p| Value::String(display_path(p)))
                        .collect(),
                ),
            ),
            ("path_count", Value::from(group.paths.len() as u64)),
            ("reclaimed_bytes", Value::from(reclaimed)),
            ("skipped", Value::Array(skipped)),
        ]));
    }
    if as_json {
        print_json(&make_obj(vec![
            ("min_bytes", Value::from(min)),
            ("dry_run", Value::Bool(dry_run)),
            ("reclaimed_bytes", Value::from(total_reclaimed)),
            ("groups", Value::Array(group_rows)),
            ("skipped", Value::Array(flat_skipped)),
        ]));
    } else {
        for row in &group_rows {
            let prefix = if dry_run { "[dry-run] " } else { "" };
            println!(
                "{}sha256={} size={} paths={} reclaimed_bytes={}",
                prefix,
                json_str(row, "sha256"),
                json_u64(row, "size"),
                json_u64(row, "path_count"),
                json_u64(row, "reclaimed_bytes")
            );
            if let Some(skips) = row["skipped"].as_array() {
                for s in skips {
                    println!(
                        "  skipped: {} ({})",
                        json_str(s, "path"),
                        json_str(s, "reason")
                    );
                }
            }
        }
        println!("reclaimed_bytes={}", total_reclaimed);
    }
    Ok(0)
}

fn replicate_group(
    store_c: &Path,
    group: &DupGroup,
    skipped: &mut Vec<Value>,
    reclaimed: &mut u64,
) {
    let cas_path = cas_object_path(store_c, &group.sha256);
    let cas_dir = cas_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let skip_all = |skipped: &mut Vec<Value>, group: &DupGroup, reason: &str| {
        for p in &group.paths {
            skipped.push(make_obj(vec![
                ("path", Value::String(display_path(p))),
                ("reason", Value::String(reason.to_string())),
            ]));
        }
    };
    let cas_inode = match cas_object(&cas_path, &group.sha256) {
        CasObject::Mismatch => {
            skip_all(skipped, group, "cas hash mismatch");
            return;
        }
        CasObject::Verified(inode) => inode,
        CasObject::Absent => {
            if let Err(e) = std::fs::create_dir_all(&cas_dir) {
                skip_all(skipped, group, &classify_io(&e));
                return;
            }
            let mut created = false;
            let mut last_reason = "no source verified".to_string();
            for src in &group.paths {
                match hash_file(src) {
                    Ok(h) if h == group.sha256 => {}
                    _ => {
                        last_reason = "source hash mismatch".to_string();
                        continue;
                    }
                }
                let tmp = unique_tmp_in(&cas_dir);
                match std::fs::hard_link(src, &tmp) {
                    Ok(()) => {}
                    Err(e) => {
                        last_reason = classify_io(&e);
                        continue;
                    }
                }
                match std::fs::rename(&tmp, &cas_path) {
                    Ok(()) => {}
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp);
                        last_reason = classify_io(&e);
                        continue;
                    }
                }
                match hash_file(&cas_path) {
                    Ok(h) if h == group.sha256 => {
                        created = true;
                        break;
                    }
                    _ => {
                        let _ = std::fs::remove_file(&cas_path);
                        last_reason = "cas hash mismatch".to_string();
                    }
                }
            }
            if !created {
                skip_all(skipped, group, &last_reason);
                return;
            }
            inode_key(&cas_path)
        }
    };
    let mut reclaimed_inodes: BTreeSet<(u64, u64)> = BTreeSet::new();
    for path in &group.paths {
        let old_inode = inode_key(path);
        if old_inode.is_some() && old_inode == cas_inode {
            continue;
        }
        match hash_file(path) {
            Ok(h) if h == group.sha256 => {}
            _ => {
                skipped.push(make_obj(vec![
                    ("path", Value::String(display_path(path))),
                    ("reason", Value::String("hash mismatch".to_string())),
                ]));
                continue;
            }
        }
        let Some(parent) = path.parent() else {
            continue;
        };
        let tmp = unique_tmp_in(parent);
        if let Err(e) = std::fs::hard_link(&cas_path, &tmp) {
            skipped.push(make_obj(vec![
                ("path", Value::String(display_path(path))),
                ("reason", Value::String(classify_io(&e))),
            ]));
            continue;
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            skipped.push(make_obj(vec![
                ("path", Value::String(display_path(path))),
                ("reason", Value::String(classify_io(&e))),
            ]));
            continue;
        }
        let verified = inode_key(path) == cas_inode
            && cas_inode.is_some()
            && hash_file(path).map(|h| h == group.sha256).unwrap_or(false);
        if !verified {
            skipped.push(make_obj(vec![
                ("path", Value::String(display_path(path))),
                ("reason", Value::String("verification failed".to_string())),
            ]));
            continue;
        }
        if let Some(inode) = old_inode {
            if reclaimed_inodes.insert(inode) {
                *reclaimed = reclaimed.saturating_add(group.size);
            }
        }
    }
}

fn remove_keep_aware(path: &Path, removed_bytes: &mut u64, errors: &mut Vec<Value>) {
    if is_keep_path(path) {
        return;
    }
    let Ok(md) = std::fs::symlink_metadata(path) else {
        return;
    };
    let ft = md.file_type();
    if ft.is_symlink() {
        return;
    }
    if ft.is_dir() {
        for child in sorted_entries(path) {
            remove_keep_aware(&child, removed_bytes, errors);
        }
        match std::fs::remove_dir(path) {
            Ok(()) => {}
            Err(e) => {
                if sorted_entries(path).is_empty() {
                    errors.push(make_obj(vec![
                        ("path", Value::String(display_path(path))),
                        ("error", Value::String(classify_io(&e))),
                    ]));
                }
            }
        }
    } else if ft.is_file() {
        let size = md.len();
        match std::fs::remove_file(path) {
            Ok(()) => *removed_bytes = removed_bytes.saturating_add(size),
            Err(e) => errors.push(make_obj(vec![
                ("path", Value::String(display_path(path))),
                ("error", Value::String(classify_io(&e))),
            ])),
        }
    }
}

pub fn cmd_gc_sweep(
    store: &Store,
    categories: Vec<String>,
    approved_only: bool,
    dry_run: bool,
    retention_override: Option<i64>,
    finding: Option<String>,
    hunt: Option<String>,
    as_json: bool,
) -> Res<i32> {
    let settings = load_gc_settings(store)?;
    let expanded: Vec<String> = categories
        .iter()
        .flat_map(|c| {
            c.split(',')
                .map(|s| s.trim().to_string())
                .collect::<Vec<_>>()
        })
        .collect();
    if approved_only && !expanded.is_empty() {
        return zb_err("cannot combine --category with --approved-only");
    }
    let selected: Vec<String> = if approved_only {
        settings.sweep_categories.clone()
    } else if expanded.is_empty() {
        return zb_err(format!(
            "zb gc sweep needs a category selection (--category NAME or --approved-only); categories: {}",
            GC_CATEGORIES.join(", ")
        ));
    } else {
        require_known_categories(expanded)?
    };
    if approved_only && selected.is_empty() {
        if as_json {
            print_json(&make_obj(vec![
                ("categories", Value::Array(vec![])),
                ("dry_run", Value::Bool(dry_run)),
                ("deleted", Value::Array(vec![])),
                ("deleted_count", Value::from(0u64)),
                ("candidate_count", Value::from(0u64)),
                ("swept_bytes", Value::from(0u64)),
                ("errors", Value::Array(vec![])),
            ]));
        } else {
            println!("no approved gc.sweep_categories configured; nothing swept");
        }
        return Ok(0);
    }
    let opts = PlanOpts {
        retention_override,
        min_bytes: GC_DEFAULT_MIN_BYTES,
        finding,
        hunt,
    };
    let plan = build_plan_value(store, &opts)?;
    let mut rows: Vec<Value> = vec![];
    if let Some(cands) = plan["sweep_candidates"].as_array() {
        for cand in cands {
            if cand["eligible"].as_bool().unwrap_or(false)
                && selected.contains(&json_str(cand, "category"))
            {
                rows.push(cand.clone());
            }
        }
    }
    rows.sort_by(|a, b| json_str(a, "path").cmp(&json_str(b, "path")));
    let mut deduped: Vec<Value> = vec![];
    for row in rows {
        let row_path = PathBuf::from(json_str(&row, "path"));
        let contained = deduped.iter().any(|kept: &Value| {
            let kept_path = PathBuf::from(json_str(kept, "path"));
            row_path == kept_path || row_path.starts_with(&kept_path)
        });
        if !contained {
            deduped.push(row);
        }
    }
    let candidate_count = deduped.len() as u64;
    let mut deleted = vec![];
    let mut errors: Vec<Value> = vec![];
    let mut swept_bytes: u64 = 0;
    for cand in &deduped {
        let planned = json_u64(cand, "bytes");
        let path_text = json_str(cand, "path");
        let row_bytes = if dry_run {
            planned
        } else {
            let mut removed: u64 = 0;
            remove_keep_aware(Path::new(&path_text), &mut removed, &mut errors);
            removed
        };
        swept_bytes = swept_bytes.saturating_add(row_bytes);
        if dry_run || row_bytes > 0 {
            deleted.push(make_obj(vec![
                ("path", cand["path"].clone()),
                ("bytes", Value::from(row_bytes)),
                ("planned_bytes", cand["bytes"].clone()),
                ("category", cand["category"].clone()),
                ("record", cand["record"].clone()),
                ("record_kind", cand["record_kind"].clone()),
            ]));
        }
        if !as_json {
            if dry_run {
                println!(
                    "[dry-run] would delete {} ({} bytes, category {})",
                    path_text,
                    planned,
                    json_str(cand, "category")
                );
            } else if row_bytes > 0 {
                println!(
                    "deleted {} ({} bytes, category {})",
                    path_text,
                    row_bytes,
                    json_str(cand, "category")
                );
            }
        }
    }
    if as_json {
        print_json(&make_obj(vec![
            (
                "categories",
                Value::Array(selected.iter().map(|c| Value::String(c.clone())).collect()),
            ),
            ("dry_run", Value::Bool(dry_run)),
            ("deleted", Value::Array(deleted.clone())),
            ("deleted_count", Value::from(deleted.len() as u64)),
            ("candidate_count", Value::from(candidate_count)),
            ("swept_bytes", Value::from(swept_bytes)),
            ("errors", Value::Array(errors.clone())),
        ]));
    } else {
        for e in &errors {
            println!("failed: {} ({})", json_str(e, "path"), json_str(e, "error"));
        }
        println!("swept_bytes={} deleted={}", swept_bytes, deleted.len());
    }
    if !errors.is_empty() {
        return zb_err(format!(
            "zb gc sweep: {} removal(s) failed: {}: {}",
            errors.len(),
            json_str(&errors[0], "path"),
            json_str(&errors[0], "error")
        ));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_remote_url_variants_converge() {
        // Per the test writing guidelines, a test must be falsifiable: each
        // assertion pins an independently stated canonical spelling.
        for variant in [
            "https://Example.COM/Owner/Repo.git/",
            "HTTPS://example.com/Owner/Repo.git",
            "https://example.com/Owner/Repo/",
            "https://example.com/Owner/Repo///",
            "  https://example.com/Owner/Repo.git  ",
            "https://example.com/Owner/Repo",
        ] {
            assert_eq!(
                normalize_remote_url(variant),
                "https://example.com/Owner/Repo",
                "variant {variant:?}"
            );
        }
        assert_eq!(
            normalize_remote_url("git@GitHub.COM:Owner/Repo.git/"),
            "git@github.com:Owner/Repo"
        );
        assert_eq!(
            normalize_remote_url("ssh://Git@Example.com/Owner/Repo.git"),
            "ssh://Git@example.com/Owner/Repo"
        );
        assert_eq!(
            normalize_remote_url("file:///tmp/Some/Repo.git/"),
            "file:///tmp/Some/Repo"
        );
        assert_ne!(
            normalize_remote_url("https://example.com/Owner/Repo"),
            normalize_remote_url("https://example.com/Owner/Other")
        );
    }

    #[test]
    fn canonical_layout_paths_use_one_hash() {
        let a = mirror_rel_path("https://Example.COM/Owner/Repo.git/");
        let b = mirror_rel_path("https://example.com/Owner/Repo");
        assert_eq!(a, b);
        assert!(
            a.starts_with("clones/mirrors/") && a.ends_with(".git"),
            "{a}"
        );
        let wt = worktree_rel_path("lane 1", "https://example.com/Owner/Repo.git").unwrap();
        assert_eq!(
            wt,
            format!(
                "clones/worktrees/lane-1/{}",
                remote_hash("https://example.com/Owner/Repo")
            )
        );
        assert!(owner_key("lane1").is_ok());
        assert!(owner_key("../evil").is_err());
        assert!(owner_key("").is_err());
        assert!(owner_key("..").is_err());
        assert!(worktree_rel_path("a/b", "https://example.com/O/R").is_err());
    }

    #[test]
    fn register_path_validation_rejects_traversal() {
        for bad in ["", "../evil", "/abs/path", "a/../b", "a/./b", "a\\b"] {
            assert!(normalize_register_path(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            normalize_register_path("clones/mirrors/x.git").unwrap(),
            "clones/mirrors/x.git"
        );
        assert!(normalize_register_path("clones//mirrors/x.git").is_err());
    }
}
