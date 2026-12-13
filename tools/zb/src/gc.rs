use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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

fn load_one_record(path: &Path, kind: &str, record_ref: String) -> Option<RecordInfo> {
    let record = read_json(path).ok()?;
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
        None => glob_rel(&store.root, "findings/*/*/*/finding.json")
            .into_iter()
            .filter(|p| p.is_file())
            .collect(),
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
        match load_one_record(&path, "finding", record_ref) {
            Some(info) => out.push(info),
            None => skipped += 1,
        }
    }
    let hunt_paths: Vec<PathBuf> = match hunt_filter {
        Some(reference) => vec![store.resolve_hunt(reference)?],
        None => glob_rel(&store.root, "hunts/*/hunt.json")
            .into_iter()
            .filter(|p| p.is_file())
            .collect(),
    };
    for path in hunt_paths {
        let record_ref = path
            .parent()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match load_one_record(&path, "hunt", record_ref) {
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
struct RegEntry {
    path: String,
    kind: String,
    pinned: bool,
    owner_hunt: Option<String>,
    owner_program: Option<String>,
    last_use: Option<String>,
}

fn registry_path_ok(rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return false;
    }
    path.components().all(|c| matches!(c, Component::Normal(_)))
}
fn load_registry(cache: &Path) -> (Vec<RegEntry>, bool, usize) {
    let path = cache.join("registry.json");
    let Ok(data) = read_json(&path) else {
        return (vec![], false, 0);
    };
    let arr: Vec<Value> = if let Some(a) = data.get("entries").and_then(|v| v.as_array()) {
        a.clone()
    } else if let Some(a) = data.as_array() {
        a.clone()
    } else {
        return (vec![], false, 0);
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
        out.push(RegEntry {
            path: get_str(&entry, "path").unwrap_or_default(),
            kind: get_str(&entry, "kind").unwrap_or_default(),
            pinned: entry
                .get("pinned")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            owner_hunt: get_str(&entry, "owner_hunt"),
            owner_program: get_str(&entry, "owner_program"),
            last_use: get_str(&entry, "last_use"),
        });
    }
    (out, true, skipped)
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
                if entry.kind == "worktree" {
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
                config_path = Some(resolved.join("config"));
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

fn clone_groups(cache: &Path) -> Vec<Value> {
    if !cache.is_dir() {
        return vec![];
    }
    let mut copies = vec![];
    find_copies(cache, &mut copies);
    let mut by_remote: BTreeMap<String, Vec<(String, u64)>> = BTreeMap::new();
    for copy in copies {
        let Some(remote) = remote_of_copy(&copy) else {
            continue;
        };
        let bytes = bytes_under(&copy, true, false);
        by_remote
            .entry(remote)
            .or_default()
            .push((display_path(&copy), bytes));
    }
    let mut out = vec![];
    for (remote, mut rows) in by_remote {
        rows.sort();
        let total: u64 = rows.iter().map(|r| r.1).sum();
        let largest = rows.iter().map(|r| r.1).max().unwrap_or(0);
        out.push(make_obj(vec![
            ("remote", Value::String(remote)),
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

impl DupGroup {
    fn reclaimable(&self) -> u64 {
        if self.paths.len() <= 1 {
            0
        } else {
            self.size.saturating_mul((self.paths.len() - 1) as u64)
        }
    }
    fn to_json(&self) -> Value {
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
            ("reclaimable_bytes", Value::from(self.reclaimable())),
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
    let (registry, registry_present, skipped_registry) = load_registry(&cache);
    let (cache_candidates, registered_rows, legacy_rows) =
        scan_cache(store, &cache, retention_days, today, &registry);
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
    let total_reclaimable: u64 = groups.iter().map(|g| g.reclaimable()).sum();
    let clones = clone_groups(&cache);
    Ok(make_obj(vec![
        ("min_bytes", Value::from(opts.min_bytes)),
        ("retention_days", Value::from(retention_days)),
        (
            "retention_source",
            Value::String(retention_source.to_string()),
        ),
        ("registry_present", Value::Bool(registry_present)),
        ("skipped_records", Value::from(skipped as u64)),
        (
            "skipped_registry_entries",
            Value::from(skipped_registry as u64),
        ),
        (
            "duplicates",
            Value::Array(groups.iter().map(|g| g.to_json()).collect()),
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
            "  sha256={} size={} paths={} reclaimable_bytes={}",
            json_str(g, "sha256"),
            json_u64(g, "size"),
            json_u64(g, "path_count"),
            json_u64(g, "reclaimable_bytes")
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
        lines.push(format!(
            "  remote={} copies={} wasted_bytes={}",
            json_str(g, "remote"),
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
    let cas_dir = store_c.join("objects/sha256").join(&group.sha256[..2]);
    let cas_path = cas_dir.join(&group.sha256);
    let skip_all = |skipped: &mut Vec<Value>, group: &DupGroup, reason: &str| {
        for p in &group.paths {
            skipped.push(make_obj(vec![
                ("path", Value::String(display_path(p))),
                ("reason", Value::String(reason.to_string())),
            ]));
        }
    };
    if cas_path.is_file() {
        match hash_file(&cas_path) {
            Ok(h) if h == group.sha256 => {}
            _ => {
                skip_all(skipped, group, "cas hash mismatch");
                return;
            }
        }
    } else {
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
    }
    let cas_inode = inode_key(&cas_path);
    for path in &group.paths {
        if inode_key(path).is_some() && inode_key(path) == cas_inode {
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
        *reclaimed = reclaimed.saturating_add(group.size);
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
