use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::commands::link_finding;
use crate::files::check_file_path;
use crate::record_files::check_destination;
use crate::record_files::require_record_dir;
use crate::record_files::Misplaced;
use crate::net::*;
use crate::secrets::{redact, scan_secrets, value_looks_secret};
use crate::store::*;
use crate::util::*;

pub const IMPORT_KINDS: &[&str] = &[
    "platform", "vendor", "program", "hunt", "finding", "ledger", "archive",
];
const IMPORT_LINE_KEYS: &[&str] = &["kind", "record", "events", "files"];
const FILE_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
#[allow(dead_code)]
struct FileItem {
    dest: PathBuf,
    dest_rel: String,
    data: Vec<u8>,
    atime_ns: i64,
    mtime_ns: i64,
}

struct PreparedItem {
    line: usize,
    kind: String,
    record: Option<Value>,
    events: Vec<Value>,
    files: Vec<FileItem>,
    warnings: Vec<String>,
    path: Option<PathBuf>,
}

#[allow(dead_code)]
struct Action {
    line: usize,
    kind: String,
    path: Option<PathBuf>,
    record: Option<Value>,
    status: Option<String>,
    /// Program that owns `events`, resolved once during planning.
    program: Option<String>,
    events: Vec<Value>,
    files: Vec<(FileItem, String)>,
    link: Option<String>,
}

struct Plan {
    kinds: BTreeMap<String, BTreeMap<String, i64>>,
    files: BTreeMap<String, i64>,
    events_appended: i64,
    events_unchanged: i64,
    conflicts: Vec<String>,
    warnings: Vec<String>,
    actions: Vec<Action>,
}

fn import_record_path(store: &Store, kind: &str, record: &Value) -> Res<Option<PathBuf>> {
    match kind {
        "platform" => {
            let id = record.get("id").cloned().unwrap_or(Value::Null);
            let id_s = check_component_value("platform", &id)?;
            Ok(Some(store.platform_file(&id_s)?))
        }
        "vendor" => {
            let id = record.get("id").cloned().unwrap_or(Value::Null);
            let id_s = check_component_value("vendor", &id)?;
            Ok(Some(store.vendor_file(&id_s)?))
        }
        "program" => {
            let plat = record.get("platform").cloned().unwrap_or(Value::Null);
            let handle = record.get("handle").cloned().unwrap_or(Value::Null);
            let reference = format!("{}/{}", python_str(&plat), python_str(&handle));
            let (p, h) = split_program_ref(&reference)?;
            Ok(Some(store.program_file(&p, &h)?))
        }
        "hunt" => {
            let id = record.get("id").cloned().unwrap_or(Value::Null);
            let slug = check_component_value("hunt", &id)?;
            let date_v = record.get("date").cloned().unwrap_or(Value::Null);
            let date_s = date_v.as_str().unwrap_or("");
            if !is_valid_date(date_s) {
                return zb_err(format!(
                    "hunt: invalid date: {} (expected YYYY-MM-DD)",
                    mask_value(&date_v)
                ));
            }
            store
                .record_path(&RecordTarget::Hunt(format!("{}-{}", date_s, slug)))
                .map(Some)
        }
        "finding" => {
            let program_v = record.get("program").cloned().unwrap_or(Value::Null);
            let id_v = record.get("id").cloned().unwrap_or(Value::Null);
            let reference = format!("{}/{}", python_str(&program_v), python_str(&id_v));
            let (p, h, s) = split_finding_path(&reference)?;
            Ok(Some(store.finding_dir(&p, &h, &s)?))
        }
        _ => Ok(None),
    }
}

/// Program that owns an imported record's events: the program record names
/// itself by platform/handle, hunts and findings carry a program ref. None
/// when the record names no owner: its events are skipped, never stored
/// under an empty program.
fn record_program_ref(kind: &str, record: &Value) -> Option<String> {
    if kind == "program" {
        let platform = get_str_or_empty(record, "platform");
        let handle = get_str_or_empty(record, "handle");
        if platform.is_empty() || handle.is_empty() {
            return None;
        }
        return Some(format!("{}/{}", platform, handle));
    }
    let program = get_str_or_empty(record, "program");
    if program.is_empty() {
        None
    } else {
        Some(program)
    }
}

fn known_program_refs(store: &Store) -> HashSet<String> {
    let mut set = HashSet::new();
    for record in store.list_records("program").unwrap_or_default() {
        let plat = get_str_or_empty(&record, "platform");
        let handle = get_str_or_empty(&record, "handle");
        if !plat.is_empty() && !handle.is_empty() {
            set.insert(format!("{}/{}", plat, handle));
        }
    }
    set
}

fn known_hunt_refs(store: &Store) -> HashSet<String> {
    let mut set = HashSet::new();
    for path in store.record_paths("hunt").unwrap_or_default() {
        if let Some(name) = path.parent().and_then(|d| d.file_name()) {
            set.insert(name.to_string_lossy().to_string());
        }
    }
    set
}

fn match_program_ref(reference: &str, refs: &HashSet<String>) -> Res<Option<String>> {
    if reference.contains('/') {
        return Ok(if refs.contains(reference) {
            Some(reference.to_string())
        } else {
            None
        });
    }
    let matches: Vec<String> = refs
        .iter()
        .filter(|item| item.rsplit('/').next() == Some(reference))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if matches.len() > 1 {
        return zb_err(format!(
            "ambiguous program ref \'{}\': {}",
            name_text_str(reference),
            matches.join(", ")
        ));
    }
    Ok(matches.into_iter().next())
}

fn match_hunt_ref(reference: &str, refs: &HashSet<String>) -> Res<Option<String>> {
    if refs.contains(reference) {
        return Ok(Some(reference.to_string()));
    }
    let mut matches = vec![];
    let mut sorted: Vec<&String> = refs.iter().collect();
    sorted.sort();
    for item in sorted {
        if let Some(slug) = hunt_slug_of(item) {
            if slug == reference {
                matches.push(item.clone());
            }
        }
    }
    if matches.len() > 1 {
        return zb_err(format!(
            "ambiguous hunt ref \'{}\': {}",
            name_text_str(reference),
            matches.join(", ")
        ));
    }
    Ok(matches.into_iter().next())
}

fn pure_posix_parts(dest: &str) -> Vec<String> {
    dest.split('/').map(|s| s.to_string()).collect()
}

fn import_dest(kind: &str, dest: &Value, base: &Path) -> Res<String> {
    let Some(dest_s) = dest.as_str() else {
        return zb_err("file destination must be a non-empty string");
    };
    if dest_s.is_empty() {
        return zb_err("file destination must be a non-empty string");
    }
    if dest_s.starts_with('/') {
        return zb_err(format!(
            "file destination must be relative: \'{}\'",
            path_text_str(dest_s)
        ));
    }
    let parts = pure_posix_parts(dest_s);
    if parts.iter().any(|p| p.is_empty() || p == "." || p == "..") {
        return zb_err(format!(
            "file destination must be normalized and stay inside: \'{}\'",
            path_text_str(dest_s)
        ));
    }
    let normalized = parts.join("/");
    let allowed = if kind == "finding" {
        normalized == "FORM.md" || normalized == "NOTES.md" || normalized.starts_with(".scratch/")
    } else if kind == "program" {
        normalized == "policy.md" || normalized == "notes.md" || normalized.starts_with("archive/")
    } else if kind == "archive" {
        true
    } else {
        false
    };
    if !allowed {
        return zb_err(format!(
            "file destination not allowed for {}: \'{}\'",
            kind,
            path_text_str(dest_s)
        ));
    }
    let unfit = |reason: &str| {
        format!(
            "file destination not allowed: \'{}\': {}",
            path_text_str(dest_s),
            reason
        )
    };
    // The name as given, then where it leads.
    check_file_path(&normalized).map_err(unfit)?;
    // Below a folder that is not there, there is no link to follow.
    if base.exists() {
        check_destination(&base.join(&normalized), base).map_err(|misplaced| {
            match misplaced {
                Misplaced::Outside => format!(
                    "file destination escapes the record directory: \'{}\'",
                    path_text_str(dest_s)
                ),
                Misplaced::Unfit(reason) => unfit(reason),
            }
        })?;
    }
    Ok(normalized)
}

fn import_source(raw: &Value, src_root: Option<&Path>) -> Res<PathBuf> {
    let Some(raw_s) = raw.as_str() else {
        return zb_err("file source must be a non-empty string");
    };
    if raw_s.is_empty() {
        return zb_err("file source must be a non-empty string");
    }
    let candidate = expanduser_str(raw_s);
    let source = if candidate.is_absolute() {
        candidate
    } else {
        let Some(root) = src_root else {
            return zb_err(format!(
                "relative source \'{}\' needs --src-root",
                path_text_str(raw_s)
            ));
        };
        let joined = root.join(&candidate);
        if !is_relative_to(&resolve_path(&joined), &resolve_path(root)) {
            return zb_err(format!(
                "source escapes --src-root: \'{}\'",
                path_text_str(raw_s)
            ));
        }
        joined
    };
    let is_link = std::fs::symlink_metadata(&source)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if is_link {
        return zb_err(format!(
            "symlink source refused: \'{}\'",
            path_text_str(raw_s)
        ));
    }
    if !source.is_file() {
        return zb_err(format!(
            "source not found or not a file: \'{}\'",
            path_text_str(raw_s)
        ));
    }
    Ok(source)
}

struct SourceInfo {
    data: Vec<u8>,
    atime_ns: i64,
    mtime_ns: i64,
    source: PathBuf,
}

fn read_import_source(source: &Path) -> Res<SourceInfo> {
    let metadata = match std::fs::metadata(source) {
        Ok(m) => m,
        Err(e) => {
            return zb_err(format!(
                "cannot read {}: {}",
                path_text_str(&source.display().to_string()),
                os_error_text(&e)
            ))
        }
    };
    if metadata.len() > FILE_MAX_BYTES {
        return zb_err(format!("source larger than 2 MB: {}", source.display()));
    }
    let data = match std::fs::read(source) {
        Ok(d) => d,
        Err(e) => {
            return zb_err(format!(
                "cannot read {}: {}",
                path_text_str(&source.display().to_string()),
                os_error_text(&e)
            ))
        }
    };
    if data.contains(&0) {
        return zb_err(format!("binary source refused: {}", source.display()));
    }
    let text = match String::from_utf8(data.clone()) {
        Ok(t) => t,
        Err(_) => return zb_err(format!("binary source refused: {}", source.display())),
    };
    if let Some(found) = value_looks_secret(&text) {
        return zb_err(format!(
            "secret-looking value in {}: {}",
            source.display(),
            mask_value_str(&found)
        ));
    }
    use std::os::unix::fs::MetadataExt;
    Ok(SourceInfo {
        data,
        atime_ns: metadata.atime_nsec() as i64,
        mtime_ns: metadata.mtime_nsec() as i64,
        source: source.to_path_buf(),
    })
}

fn import_evidence_warnings(record: Option<&Value>, dest_rel: &str, data: &[u8]) -> Vec<String> {
    if !dest_rel.starts_with(".scratch/") {
        return vec![];
    }
    let mut messages = vec![];
    let suffix = dest_rel.rsplit('.').next().unwrap_or("");
    let suffix_norm = format!(".{}", suffix);
    if suffix_norm == ".json" || suffix_norm == ".jsonl" {
        let text = String::from_utf8_lossy(data).to_string();
        if let Some(detail) = crate::secrets::unparsed_detail(&text, &suffix_norm) {
            messages.push(format!("{}: {}", path_text_str(dest_rel), detail));
        }
    }
    if let Some(record_v) = record {
        if let Some(entries) = record_v.get("scan_exempt").and_then(|v| v.as_array()) {
            for entry in entries {
                let epath = entry.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let esha = entry.get("sha256").and_then(|v| v.as_str()).unwrap_or("");
                if epath == dest_rel && esha != sha256_hex(data) {
                    messages.push(format!(
                        "stale scan_exempt: sha256 does not match {}",
                        dest_rel
                    ));
                }
            }
        }
    }
    messages
}

fn load_import_entries(path: &Path) -> Res<(Vec<(usize, Value)>, Vec<String>)> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(format!("not found: {}", path.display()))
        }
        Err(e) => return zb_err(format!("{}: {}", path.display(), os_error_text(&e))),
    };
    let mut entries = vec![];
    let mut errors = vec![];
    for (idx, line) in text.lines().enumerate() {
        let number = idx + 1;
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(v) => {
                if !v.is_object() {
                    errors.push(format!("line {}: line is not a JSON object", number));
                    continue;
                }
                entries.push((number, v));
            }
            Err(e) => errors.push(format!("line {}: invalid JSON: {}", number, e)),
        }
    }
    Ok((entries, errors))
}

fn prepare_import_entries(
    store: &Store,
    entries: Vec<(usize, Value)>,
    src_root: Option<&Path>,
) -> (Vec<String>, Vec<PreparedItem>) {
    let mut errors: Vec<String> = vec![];
    let mut prepared: Vec<PreparedItem> = vec![];
    let mut programs = known_program_refs(store);
    let mut hunts = known_hunt_refs(store);
    let mut hunt_programs: HashMap<String, String> = HashMap::new();
    let mut seen_paths: HashMap<PathBuf, usize> = HashMap::new();
    let mut seen_dests: HashMap<PathBuf, usize> = HashMap::new();
    for (number, entry) in entries {
        let prefix = format!("line {}: ", number);
        let entry_obj = entry.as_object().cloned().unwrap_or_default();
        let mut unknown: Vec<String> = entry_obj
            .keys()
            .filter(|k| !IMPORT_LINE_KEYS.contains(&k.as_str()))
            .cloned()
            .collect();
        unknown.sort();
        if !unknown.is_empty() {
            let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
            errors.push(format!(
                "{}{}",
                prefix,
                format!("unknown key(s): {}", names.join(", "))
            ));
            continue;
        }
        let kind_v = entry_obj.get("kind").cloned().unwrap_or(Value::Null);
        let Some(kind_s) = kind_v.as_str().map(|s| s.to_string()) else {
            errors.push(format!(
                "{}{}",
                prefix,
                format!(
                    "invalid kind: {} (allowed: {})",
                    mask_value(&kind_v),
                    IMPORT_KINDS.join(", ")
                )
            ));
            continue;
        };
        if !IMPORT_KINDS.contains(&kind_s.as_str()) {
            errors.push(format!(
                "{}{}",
                prefix,
                format!(
                    "invalid kind: {} (allowed: {})",
                    mask_value(&kind_v),
                    IMPORT_KINDS.join(", ")
                )
            ));
            continue;
        }
        let kind = kind_s;
        let mut item = PreparedItem {
            line: number,
            kind: kind.clone(),
            record: None,
            events: vec![],
            files: vec![],
            warnings: vec![],
            path: None,
        };
        let mut record: Option<Value> = entry_obj.get("record").cloned();
        if kind == "archive" {
            if record.is_some() {
                errors.push(format!("{}archive entries take no record", prefix));
            }
            record = None;
        } else {
            match &record {
                Some(Value::Object(_)) => {}
                _ => {
                    errors.push(format!("{}{}: record must be a JSON object", prefix, kind));
                    record = None;
                }
            }
            if let Some(rec) = &record.clone() {
                let validation = if kind == "ledger" {
                    validate_ledger(rec)
                } else {
                    validate_record(&kind, rec)
                };
                if let Err(msg) = validation {
                    errors.push(format!("{}{}", prefix, msg));
                    record = None;
                }
            }
            if let Some(rec) = &record.clone() {
                for hit in scan_secrets(rec) {
                    errors.push(format!("{}{}: {}", prefix, kind, hit));
                }
                match import_record_path(store, &kind, rec) {
                    Ok(p) => {
                        // A finding record's path is its folder.
                        let folder = match kind.as_str() {
                            "finding" => p.as_deref(),
                            "hunt" | "program" => p.as_deref().and_then(Path::parent),
                            _ => None,
                        };
                        if let Some(Err(msg)) = folder.map(|f| require_record_dir(store, f)) {
                            errors.push(format!("{}{}", prefix, msg));
                        }
                        item.path = p;
                    }
                    Err(msg) => {
                        errors.push(format!("{}{}", prefix, msg));
                        record = None;
                    }
                }
            }
        }
        if let Some(rec) = &mut record {
            if kind == "hunt" || kind == "finding" {
                let program_ref = get_str(rec, "program").unwrap_or_default();
                if kind == "hunt" && !program_ref.is_empty() {
                    match match_program_ref(&program_ref, &programs) {
                        Err(msg) => errors.push(format!("{}hunt.program: {}", prefix, msg)),
                        Ok(None) => errors.push(format!(
                            "{}hunt.program not found: \'{}\'",
                            prefix,
                            name_text_str(&program_ref)
                        )),
                        Ok(Some(found)) => {
                            if let Some(p) = &item.path {
                                if let Some(name) = p.parent().and_then(|d| d.file_name()) {
                                    hunt_programs.insert(name.to_string_lossy().to_string(), found);
                                }
                            }
                        }
                    }
                } else if kind == "finding" {
                    let mut found: Option<String> = None;
                    match match_program_ref(&program_ref, &programs) {
                        Err(msg) => errors.push(format!("{}finding.program: {}", prefix, msg)),
                        Ok(None) => errors.push(format!(
                            "{}finding.program not found: \'{}\'",
                            prefix,
                            name_text_str(&program_ref)
                        )),
                        Ok(Some(f)) => found = Some(f),
                    }
                    let hunt_field = get_str(rec, "hunt").unwrap_or_default();
                    if !hunt_field.is_empty() {
                        match match_hunt_ref(&hunt_field, &hunts) {
                            Err(msg) => errors.push(format!("{}finding.hunt: {}", prefix, msg)),
                            Ok(None) => errors.push(format!(
                                "{}finding.hunt not found: \'{}\'",
                                prefix,
                                name_text_str(&hunt_field)
                            )),
                            Ok(Some(hunt_found)) => {
                                // Linking the finding writes to this hunt too.
                                let hunt_dir = store.root.join("hunts").join(&hunt_found);
                                if let Err(msg) = require_record_dir(store, &hunt_dir) {
                                    errors.push(format!("{}{}", prefix, msg));
                                }
                                if let Some(obj) = rec.as_object_mut() {
                                    obj.insert(
                                        "hunt".to_string(),
                                        Value::String(hunt_found.clone()),
                                    );
                                }
                                let mut hunt_program = hunt_programs.get(&hunt_found).cloned();
                                if hunt_program.is_none() {
                                    if let Ok((_, hunt_record)) = store.load_hunt(&hunt_found) {
                                        hunt_program = get_str(&hunt_record, "program");
                                    }
                                }
                                if let (Some(hp), Some(f)) = (hunt_program, found.clone()) {
                                    if hp != f {
                                        item.warnings.push(format!("{}{}", prefix, format!("finding.hunt belongs to program {}, not {}; imported asset dropped", hp, f)));
                                        if value_is_truthy(obj_get(rec, "asset")) {
                                            if let Some(obj) = rec.as_object_mut() {
                                                obj.insert("asset".to_string(), Value::Null);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(p) = &item.path {
            if let Some(first) = seen_paths.get(p) {
                let rel = p
                    .strip_prefix(&store.root)
                    .map(|x| x.display().to_string())
                    .unwrap_or_else(|_| p.display().to_string());
                errors.push(format!(
                    "{}duplicate record for {} (first on line {})",
                    prefix, rel, first
                ));
            } else {
                seen_paths.insert(p.clone(), number);
            }
        }
        if let Some(events_v) = entry_obj.get("events") {
            if kind != "program" {
                errors.push(format!(
                    "{}events are only allowed on program entries",
                    prefix
                ));
            } else if !events_v.is_array() {
                errors.push(format!("{}events must be a list", prefix));
            } else {
                for (index, event) in events_v.as_array().unwrap().iter().enumerate() {
                    if !event.is_object() {
                        errors.push(format!("{}events[{}] must be an object", prefix, index));
                        continue;
                    }
                    for key in ["ts", "event"] {
                        if !value_is_truthy(obj_get(event, key)) {
                            errors.push(format!(
                                "{}events[{}]: missing required key \'{}\'",
                                prefix, index, key
                            ));
                        }
                    }
                    for hit in scan_secrets(event) {
                        errors.push(format!("{}events[{}]: {}", prefix, index, hit));
                    }
                    item.events.push(event.clone());
                }
            }
        }
        if let Some(files_v) = entry_obj.get("files") {
            let base: Option<PathBuf> = if kind == "archive" {
                Some(store.root.join("archive"))
            } else if kind == "finding" {
                // A finding record's path is its directory.
                item.path.clone()
            } else {
                item.path
                    .as_ref()
                    .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            };
            if !files_v.is_object() {
                errors.push(format!("{}files must be an object", prefix));
            } else if base.is_none() {
                errors.push(format!("{}files are not allowed for {}", prefix, kind));
            } else {
                let base_path = base.unwrap();
                for (dest_k, source_v) in files_v.as_object().unwrap().iter() {
                    let dest_val = Value::String(dest_k.clone());
                    let attempt = (|| -> Res<(String, PathBuf, SourceInfo)> {
                        let normalized = import_dest(&kind, &dest_val, &base_path)?;
                        let destination = base_path.join(&normalized);
                        if let Some(first) = seen_dests.get(&destination) {
                            return zb_err(format!(
                                "duplicate file destination \'{}\' (first on line {})",
                                path_text_str(&normalized),
                                first
                            ));
                        }
                        if destination.exists() && !destination.is_file() {
                            return zb_err(format!(
                                "file destination is not a file: {}",
                                destination.display()
                            ));
                        }
                        // Nothing on the way may stand where a folder goes: a
                        // file, or a link to nothing.
                        if destination
                            .ancestors()
                            .skip(1)
                            .take_while(|dir| dir.starts_with(&base_path))
                            .any(|dir| std::fs::symlink_metadata(dir).is_ok() && !dir.is_dir())
                        {
                            return zb_err(format!(
                                "file destination parent is not a directory: {}",
                                destination.display()
                            ));
                        }
                        let source_path = import_source(source_v, src_root)?;
                        let info = read_import_source(&source_path)?;
                        Ok((normalized, destination, info))
                    })();
                    match attempt {
                        Err(msg) => errors.push(format!("{}{}", prefix, msg)),
                        Ok((normalized, destination, info)) => {
                            if kind == "finding" {
                                for message in import_evidence_warnings(
                                    record.as_ref(),
                                    &normalized,
                                    &info.data,
                                ) {
                                    item.warnings.push(format!("line {}: {}", number, message));
                                }
                            }
                            let _ = &info.source;
                            seen_dests.insert(destination.clone(), number);
                            item.files.push(FileItem {
                                dest: destination,
                                dest_rel: normalized,
                                data: info.data,
                                atime_ns: info.atime_ns,
                                mtime_ns: info.mtime_ns,
                            });
                        }
                    }
                }
            }
        }
        if let Some(rec) = &record {
            if kind == "program" {
                let plat = get_str(rec, "platform").unwrap_or_default();
                let handle = get_str(rec, "handle").unwrap_or_default();
                if !plat.is_empty() && !handle.is_empty() {
                    programs.insert(format!("{}/{}", plat, handle));
                }
            } else if kind == "hunt" {
                if let Some(p) = &item.path {
                    if let Some(name) = p.parent().and_then(|d| d.file_name()) {
                        hunts.insert(name.to_string_lossy().to_string());
                    }
                }
            }
        }
        item.record = record;
        prepared.push(item);
    }
    (errors, prepared)
}

fn ledger_identity(record: &Value) -> String {
    let obj = record.as_object();
    let has_fp = obj
        .map(|o| o.contains_key("fingerprint") || o.contains_key("ref"))
        .unwrap_or(false);
    if has_fp {
        let fp = obj
            .and_then(|o| o.get("fingerprint"))
            .cloned()
            .unwrap_or(Value::Null);
        let rf = obj
            .and_then(|o| o.get("ref"))
            .cloned()
            .unwrap_or(Value::Null);
        format!(
            "fingerprint-ref\u{1}{}\u{1}{}",
            canonical_json(&fp),
            canonical_json(&rf)
        )
    } else {
        format!("record\u{1}{}", canonical_json(record))
    }
}

fn plan_events(store: &Store, program: &str, events: &[Value]) -> (Vec<Value>, i64) {
    let mut seen: HashSet<String> = HashSet::new();
    if let Ok(existing) = store.read_events(program) {
        for event in existing {
            seen.insert(canonical_json(&event));
        }
    }
    let mut appended = vec![];
    let mut unchanged: i64 = 0;
    for event in events {
        let key = canonical_json(event);
        if seen.contains(&key) {
            unchanged += 1;
            continue;
        }
        seen.insert(key);
        appended.push(event.clone());
    }
    (appended, unchanged)
}

/// Timestamps that decide whether an --update may overwrite a destination.
struct ImportGuard {
    /// Newest event timestamp in the import file: the export's content
    /// watermark. The file's own mtime is not used for records - an export
    /// regenerated from a stale store is freshly written but knows nothing
    /// newer than its events.
    source_watermark: Option<DateTime<Utc>>,
    /// mtime of the import file, for artifact files (they carry no content
    /// watermark).
    source_mtime: Option<SystemTime>,
    /// --force: overwrite even when the destination looks newer.
    force: bool,
}

fn parse_event_ts(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let text = value?.as_str()?;
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// Newest event timestamp across every line of the import file.
fn import_source_watermark(entries: &[(usize, Value)]) -> Option<DateTime<Utc>> {
    let mut newest: Option<DateTime<Utc>> = None;
    for (_line, entry) in entries {
        let Some(events) = entry.get("events").and_then(|v| v.as_array()) else {
            continue;
        };
        for event in events {
            let ts = parse_event_ts(event.get("ts"));
            if ts.is_some_and(|t| newest.map_or(true, |n| t > n)) {
                newest = ts;
            }
        }
    }
    newest
}

fn latest_event_ts(store: &Store, program: &str) -> Res<Option<DateTime<Utc>>> {
    let mut newest: Option<DateTime<Utc>> = None;
    for event in store.read_events(program)? {
        let ts = parse_event_ts(event.get("ts"));
        if ts.is_some_and(|t| newest.map_or(true, |n| t > n)) {
            newest = ts;
        }
    }
    Ok(newest)
}

/// Why an --update must not overwrite a record, if local writes under its
/// program are newer than the import file's newest event.
fn local_writes_after(
    store: &Store,
    kind: &str,
    record: &Value,
    guard: &ImportGuard,
    cache: &mut HashMap<String, Option<DateTime<Utc>>>,
) -> Res<Option<String>> {
    let Some(source) = guard.source_watermark else {
        return Ok(None);
    };
    let Some(program) = record_program_ref(kind, record) else {
        return Ok(None);
    };
    let latest = match cache.get(&program) {
        Some(cached) => *cached,
        None => {
            let latest = latest_event_ts(store, &program)?;
            cache.insert(program.clone(), latest);
            latest
        }
    };
    Ok(match latest {
        Some(local) if local > source => Some(format!(
            "local writes to {} are newer (latest local event {}, import file newest event {}); re-export or use --force",
            program,
            local.format("%Y-%m-%dT%H:%M:%SZ"),
            source.format("%Y-%m-%dT%H:%M:%SZ")
        )),
        _ => None,
    })
}

fn plan_import(
    store: &Store,
    prepared: Vec<PreparedItem>,
    update: bool,
    guard: &ImportGuard,
) -> Res<Plan> {
    let mut plan = Plan {
        kinds: BTreeMap::new(),
        files: BTreeMap::new(),
        events_appended: 0,
        events_unchanged: 0,
        conflicts: vec![],
        warnings: vec![],
        actions: vec![],
    };
    plan.files.insert("copied".to_string(), 0);
    plan.files.insert("unchanged".to_string(), 0);
    plan.files.insert("conflict".to_string(), 0);
    for item in &prepared {
        for w in &item.warnings {
            plan.warnings.push(w.clone());
        }
    }
    let mut links: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for item in &prepared {
        if item.kind == "finding" {
            if let Some(rec) = &item.record {
                if let Some(hunt_ref) = get_str(rec, "hunt") {
                    if !hunt_ref.is_empty() {
                        let full = format!(
                            "{}/{}",
                            get_str_or_empty(rec, "program"),
                            get_str_or_empty(rec, "id")
                        );
                        links.entry(hunt_ref).or_default().insert(full);
                    }
                }
            }
        }
    }
    let mut ledger_rows: HashMap<String, Value> = HashMap::new();
    for row in store.read_ledger()? {
        ledger_rows.insert(ledger_identity(&row), row);
    }
    let mut local_event_cache: HashMap<String, Option<DateTime<Utc>>> = HashMap::new();
    for item in prepared {
        let kind = item.kind.clone();
        let line = item.line;
        let path = item.path.clone();
        let mut record = item.record.clone();
        let mut action = Action {
            line,
            kind: kind.clone(),
            path: path.clone(),
            record: record.clone(),
            status: None,
            program: None,
            events: vec![],
            files: vec![],
            link: None,
        };
        if kind == "hunt" {
            if let Some(p) = &path {
                let hunt_name = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if let Some(extra) = links.get(&hunt_name) {
                    if let Some(rec) = &record {
                        let mut findings: Vec<Value> = rec
                            .get("findings")
                            .and_then(|v| v.as_array())
                            .cloned()
                            .unwrap_or_default();
                        for reference in extra {
                            if !findings
                                .iter()
                                .any(|x| x.as_str() == Some(reference.as_str()))
                            {
                                findings.push(Value::String(reference.clone()));
                            }
                        }
                        let mut new_rec = rec.clone();
                        obj_mut(&mut new_rec)?
                            .insert("findings".to_string(), Value::Array(findings));
                        record = Some(new_rec.clone());
                        action.record = Some(new_rec);
                    }
                }
            }
        }
        if kind == "ledger" {
            let rec = record.clone().unwrap_or(Value::Null);
            let key = ledger_identity(&rec);
            let prior = ledger_rows.get(&key).cloned();
            let status = match prior {
                None => {
                    ledger_rows.insert(key, rec.clone());
                    "created".to_string()
                }
                Some(prior_rec) => {
                    if canonical_json(&prior_rec) == canonical_json(&rec) {
                        "unchanged".to_string()
                    } else if update {
                        ledger_rows.insert(key, rec.clone());
                        "updated".to_string()
                    } else {
                        let target_v = obj_get(&rec, "target").cloned().unwrap_or(Value::Null);
                        plan.conflicts.push(format!(
                            "line {}: ledger row for \'{}\' differs from the store (use --update)",
                            line,
                            name_text(&target_v)
                        ));
                        "conflict".to_string()
                    }
                }
            };
            action.status = Some(status);
        } else if kind != "archive" {
            let p = path.clone().unwrap_or_default();
            let existing: Option<Value> = if store.record_exists(&p) {
                Some(store.read_record(&p)?)
            } else {
                None
            };
            let rec = record.clone().unwrap_or(Value::Null);
            let status = match existing {
                None => "created".to_string(),
                Some(ex) => {
                    let rel = p
                        .strip_prefix(&store.root)
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|_| p.display().to_string());
                    if ex == rec {
                        "unchanged".to_string()
                    } else if update {
                        let newer = if guard.force {
                            None
                        } else {
                            local_writes_after(store, &kind, &rec, guard, &mut local_event_cache)?
                        };
                        match newer {
                            Some(why) => {
                                plan.conflicts.push(format!(
                                    "line {}: {} {} differs from the store and {}",
                                    line, kind, rel, why
                                ));
                                "conflict".to_string()
                            }
                            None => "updated".to_string(),
                        }
                    } else {
                        plan.conflicts.push(format!(
                            "line {}: {} {} differs from the store (use --update)",
                            line, kind, rel
                        ));
                        "conflict".to_string()
                    }
                }
            };
            if kind == "finding" && status == "created" {
                plan.events_appended += 1;
            }
            action.status = Some(status);
            if !item.events.is_empty() {
                match record
                    .as_ref()
                    .and_then(|rec| record_program_ref(&kind, rec))
                {
                    Some(program) => {
                        let (appended, unchanged) = plan_events(store, &program, &item.events);
                        plan.events_appended += appended.len() as i64;
                        plan.events_unchanged += unchanged;
                        action.events = appended;
                        action.program = Some(program);
                    }
                    None => plan.warnings.push(format!(
                        "line {}: events have no owning program; skipped",
                        line
                    )),
                }
            }
        }
        if kind != "archive" {
            let bucket = plan.kinds.entry(kind.clone()).or_insert_with(|| {
                let mut m = BTreeMap::new();
                m.insert("created".to_string(), 0);
                m.insert("updated".to_string(), 0);
                m.insert("unchanged".to_string(), 0);
                m.insert("conflict".to_string(), 0);
                m
            });
            if let Some(s) = &action.status {
                *bucket.get_mut(s.as_str()).unwrap() += 1;
            }
        }
        for file in &item.files {
            let dest = &file.dest;
            let status = if dest.is_file() {
                let current = std::fs::read(dest).unwrap_or_default();
                if current == file.data {
                    "unchanged".to_string()
                } else if update {
                    let dest_newer = !guard.force
                        && guard.source_mtime.is_some_and(|source| {
                            std::fs::metadata(dest)
                                .and_then(|m| m.modified())
                                .map(|dest| dest > source)
                                .unwrap_or(false)
                        });
                    if dest_newer {
                        let rel = dest
                            .strip_prefix(&store.root)
                            .map(|x| x.display().to_string())
                            .unwrap_or_else(|_| dest.display().to_string());
                        plan.conflicts.push(format!(
                            "line {}: file {} was modified after the import file was written (use --force)",
                            line, rel
                        ));
                        "conflict".to_string()
                    } else {
                        "copied".to_string()
                    }
                } else {
                    let rel = dest
                        .strip_prefix(&store.root)
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|_| dest.display().to_string());
                    plan.conflicts.push(format!(
                        "line {}: file {} differs (use --update)",
                        line, rel
                    ));
                    "conflict".to_string()
                }
            } else {
                "copied".to_string()
            };
            *plan.files.get_mut(status.as_str()).unwrap() += 1;
            action.files.push((file.clone(), status));
        }
        if kind == "finding" {
            if let Some(rec) = &record {
                if let Some(h) = get_str(rec, "hunt") {
                    action.link = Some(h);
                }
            }
        }
        plan.actions.push(action);
    }
    Ok(plan)
}

fn print_import_summary(plan: &Plan, as_json: bool, dry_run: bool) {
    if as_json {
        let mut kinds_obj = Map::new();
        for (kind, counts) in &plan.kinds {
            let mut inner = Map::new();
            for (k, v) in counts {
                inner.insert(k.clone(), Value::from(*v));
            }
            kinds_obj.insert(kind.clone(), Value::Object(inner));
        }
        let mut files_obj = Map::new();
        for (k, v) in &plan.files {
            files_obj.insert(k.clone(), Value::from(*v));
        }
        // Python order for files: copied, unchanged, conflict -- BTreeMap order differs;
        // rebuild in Python insertion order:
        let mut files_ordered = Map::new();
        files_ordered.insert(
            "copied".to_string(),
            Value::from(plan.files.get("copied").cloned().unwrap_or(0)),
        );
        files_ordered.insert(
            "unchanged".to_string(),
            Value::from(plan.files.get("unchanged").cloned().unwrap_or(0)),
        );
        files_ordered.insert(
            "conflict".to_string(),
            Value::from(plan.files.get("conflict").cloned().unwrap_or(0)),
        );
        let mut events_obj = Map::new();
        events_obj.insert("appended".to_string(), Value::from(plan.events_appended));
        events_obj.insert("unchanged".to_string(), Value::from(plan.events_unchanged));
        let _ = files_obj;
        print_json(&make_obj(vec![
            ("dry_run", Value::Bool(dry_run)),
            ("kinds", Value::Object(kinds_obj)),
            ("files", Value::Object(files_ordered)),
            ("events", Value::Object(events_obj)),
            (
                "conflicts",
                Value::Array(
                    plan.conflicts
                        .iter()
                        .map(|c| Value::String(c.clone()))
                        .collect(),
                ),
            ),
            (
                "warnings",
                Value::Array(
                    plan.warnings
                        .iter()
                        .map(|c| Value::String(c.clone()))
                        .collect(),
                ),
            ),
        ]));
        return;
    }
    for (kind, counts) in &plan.kinds {
        println!(
            "{}: {} created, {} updated, {} unchanged, {} conflict",
            kind,
            counts.get("created").cloned().unwrap_or(0),
            counts.get("updated").cloned().unwrap_or(0),
            counts.get("unchanged").cloned().unwrap_or(0),
            counts.get("conflict").cloned().unwrap_or(0)
        );
    }
    println!(
        "files: {} copied, {} unchanged, {} conflict",
        plan.files.get("copied").cloned().unwrap_or(0),
        plan.files.get("unchanged").cloned().unwrap_or(0),
        plan.files.get("conflict").cloned().unwrap_or(0)
    );
    println!(
        "events: {} appended, {} unchanged",
        plan.events_appended, plan.events_unchanged
    );
    if dry_run {
        println!("dry run: nothing written");
    }
}

fn apply_import_plan(store: &Store, plan: &Plan) -> Res<()> {
    for action in &plan.actions {
        let kind = action.kind.as_str();
        let status = action.status.as_deref().unwrap_or("");
        if kind == "ledger" {
            if status == "created" || status == "updated" {
                if let Some(rec) = &action.record {
                    save_ledger_row(store, rec)?;
                }
            }
        } else if let Some(p) = &action.path {
            if status == "created" || status == "updated" {
                if let Some(rec) = &action.record {
                    if let Some(parent) = p.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| os_error_text(&e))?;
                    }
                    store.write_record(p, rec)?;
                }
            }
        }
        if let Some(program) = &action.program {
            for event in &action.events {
                store.append_event_record(program, event)?;
            }
        }
        for (file, fstatus) in &action.files {
            if fstatus == "copied" {
                atomic_copy(&file.dest, &file.data, file.atime_ns, file.mtime_ns)?;
            }
        }
        if let Some(link_hunt) = &action.link {
            if let Some(rec) = &action.record {
                let reference = format!(
                    "{}/{}",
                    get_str_or_empty(rec, "program"),
                    get_str_or_empty(rec, "id")
                );
                link_finding(store, link_hunt, &reference, false)?;
            }
        }
    }
    Ok(())
}

fn save_ledger_row(store: &Store, rec: &Value) -> Res<()> {
    store.append_ledger(rec).map(|_| ())
}

#[allow(dead_code)]
fn _unused_net() {
    let _ = USER_AGENT;
}

pub fn cmd_import_records(
    store: &Store,
    file_arg: String,
    dry_run: bool,
    update: bool,
    force: bool,
    src_root_arg: Option<String>,
    as_json: bool,
) -> Res<i32> {
    let path = expanduser_str(&file_arg);
    let src_root: Option<PathBuf> = match &src_root_arg {
        Some(s) => {
            let resolved = resolve_path(&expanduser_str(s));
            if !resolved.is_dir() {
                return zb_err(format!("not a directory: {}", resolved.display()));
            }
            Some(resolved)
        }
        None => None,
    };
    let (entries, mut errors) = load_import_entries(&path)?;
    let guard = ImportGuard {
        source_watermark: import_source_watermark(&entries),
        source_mtime: std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok()),
        force,
    };
    let (prepared_errors, prepared) = prepare_import_entries(store, entries, src_root.as_deref());
    errors.extend(prepared_errors);
    let errors: Vec<String> = errors.iter().map(|e| redact(e)).collect();
    if !errors.is_empty() {
        if as_json {
            print_json(&make_obj(vec![
                (
                    "errors",
                    Value::Array(errors.iter().map(|e| Value::String(e.clone())).collect()),
                ),
                ("written", Value::Bool(false)),
            ]));
        } else {
            for message in &errors {
                eprintln!("{}", message);
            }
            eprintln!("import aborted: {} error(s); nothing written", errors.len());
        }
        return Ok(1);
    }
    let plan = plan_import(store, prepared, update, &guard)?;
    print_import_summary(&plan, as_json, dry_run);
    if !as_json {
        for message in &plan.warnings {
            eprintln!("WARN {}", message);
        }
    }
    if !plan.conflicts.is_empty() {
        if !as_json {
            for message in &plan.conflicts {
                eprintln!("{}", message);
            }
        }
        return Ok(1);
    }
    if dry_run {
        return Ok(0);
    }
    apply_import_plan(store, &plan)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn record_program_ref_names_the_owner_or_none() {
        assert_eq!(
            record_program_ref(
                "program",
                &json!({"platform": "hackerone", "handle": "acme"})
            ),
            Some("hackerone/acme".to_string())
        );
        assert_eq!(
            record_program_ref("hunt", &json!({"program": "hackerone/acme"})),
            Some("hackerone/acme".to_string())
        );
        // No owner: the callers skip the events instead of writing them
        // under an empty program.
        assert_eq!(
            record_program_ref("program", &json!({"platform": "hackerone"})),
            None
        );
        assert_eq!(record_program_ref("hunt", &json!({})), None);
    }
}
