use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

use crate::secrets::refuse_secrets;
use crate::util::*;

pub const MARKER: &str = ".zubug";
pub const WORKSPACE_ROLE: &str = "workspace";

pub const PROGRAM_STATES: &[&str] = &["open", "paused", "closed", "unknown", "ineligible"];
pub const HUNT_STATES: &[&str] = &[
    "open",
    "blocked",
    "closed-positive",
    "closed-negative",
    "closed-duplicate",
];
pub const FINDING_STATES: &[&str] = &[
    "provisional",
    "poc",
    "poc_verified",
    "verified",
    "draft",
    "reportable",
    "submitted",
    "duplicate",
    "informative",
    "not_applicable",
    "resolved",
    "blocked",
    "stale",
];
pub const LEDGER_VERDICTS: &[&str] = &["finding", "rejected", "duplicate", "provisional"];
pub const FINDING_TERMINAL_STATES: &[&str] = &[
    "submitted",
    "duplicate",
    "informative",
    "not_applicable",
    "resolved",
    "stale",
];
pub const HUNT_TERMINAL_STATES: &[&str] =
    &["closed-positive", "closed-negative", "closed-duplicate"];

pub fn is_terminal_finding_state(state: &str) -> bool {
    FINDING_TERMINAL_STATES.contains(&state)
}

pub fn is_terminal_hunt_state(state: &str) -> bool {
    HUNT_TERMINAL_STATES.contains(&state)
}

pub fn is_terminal_state(kind: &str, state: &str) -> bool {
    match kind {
        "hunt" => is_terminal_hunt_state(state),
        "finding" => is_terminal_finding_state(state),
        _ => false,
    }
}

pub fn terminal_date(record: &Value, kind: &str) -> Option<chrono::NaiveDate> {
    let state = get_str(record, "state")?;
    if !is_terminal_state(kind, &state) {
        return None;
    }
    let closed = get_str(record, "closed")?;
    let first10: String = closed.chars().take(10).collect();
    parse_date_strict(&first10).ok()
}

pub fn apply_terminal_stamp(
    record: &mut Value,
    kind: &str,
    old_state: Option<&str>,
    explicit_closed: bool,
) -> Res<()> {
    if explicit_closed {
        return Ok(());
    }
    let new_state = get_str(record, "state").unwrap_or_default();
    let was_terminal = old_state
        .map(|s| is_terminal_state(kind, s))
        .unwrap_or(false);
    let now_terminal = is_terminal_state(kind, &new_state);
    if now_terminal && !was_terminal {
        obj_mut(record)?.insert("closed".to_string(), Value::String(utc_today()));
    } else if !now_terminal && was_terminal {
        obj_mut(record)?.insert("closed".to_string(), Value::Null);
    }
    Ok(())
}

pub fn retention_eligible_after(
    terminal: chrono::NaiveDate,
    retention_days: i64,
) -> Option<chrono::NaiveDate> {
    terminal.checked_add_signed(chrono::Duration::days(retention_days))
}

pub fn retention_elapsed(
    today: chrono::NaiveDate,
    terminal: chrono::NaiveDate,
    retention_days: i64,
) -> bool {
    retention_eligible_after(terminal, retention_days)
        .map(|after| today >= after)
        .unwrap_or(false)
}
pub const SCOPE_MAX_SEVERITIES: &[&str] =
    &["critical", "high", "informational", "low", "medium", "none"];
pub const FLAG_MAX_CHARS: usize = 160;
pub const FLAGS_MAX_TOTAL_CHARS: usize = 2000;
pub const SCAN_EXEMPT_KEYS: &[&str] = &["path", "sha256", "reason"];
pub const RISK_LEVELS: &[&str] = &["low", "medium", "high"];
pub const RISK_KEYS: &[&str] = &["level", "reasons", "note"];
/// Documented default vocabulary for finding risk reasons. Not enforced:
/// agents may add slugs, and doctor reports unknown codes as info.
pub const DEFAULT_RISK_CODES: &[&str] = &[
    "duplicate-likely",
    "out-of-scope-likely",
    "archived-repo",
    "misconfig-precondition",
    "intended-behavior",
    "severity-inflated",
    "complex-chain",
    "needs-live-target",
    "public-novelty-unknown",
];

pub fn store_marker() -> Value {
    let mut m = Map::new();
    m.insert("version".to_string(), Value::from(1));
    m.insert("role".to_string(), Value::String("store".to_string()));
    Value::Object(m)
}

/// Loaded records must be JSON objects before any caller mutates them.
/// The error names the path and kind only, never file contents.
pub fn ensure_object(value: &Value, path: &Path, kind: &str) -> Res<()> {
    if value.is_object() {
        Ok(())
    } else {
        zb_err(format!(
            "{}: {} record must be a JSON object",
            path.display(),
            kind
        ))
    }
}

pub fn marker_data(path: &Path) -> Value {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.is_object() => v,
            _ => Value::Object(Map::new()),
        },
        Err(_) => Value::Object(Map::new()),
    }
}

pub fn resolve_root(root_arg: Option<&str>) -> PathBuf {
    if let Some(r) = root_arg {
        if !r.is_empty() {
            return resolve_path(Path::new(r));
        }
    }
    if let Ok(env_root) = std::env::var("ZUBUG_DATA") {
        if !env_root.is_empty() {
            return resolve_path(Path::new(&env_root));
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let cwd_resolved = resolve_path(&cwd);
    let mut candidate = Some(cwd_resolved.clone());
    while let Some(cand) = candidate {
        let marker = cand.join(MARKER);
        if marker.is_file() {
            let data = marker_data(&marker);
            if get_str(&data, "role").as_deref() == Some(WORKSPACE_ROLE) {
                if let Some(store) = get_str(&data, "store") {
                    if !store.is_empty() {
                        let sp = expanduser_str(&store);
                        let joined = if sp.is_absolute() { sp } else { cand.join(sp) };
                        return resolve_path(&joined);
                    }
                }
                // continue walking up
            } else {
                return cand;
            }
        }
        candidate = cand.parent().map(|p| p.to_path_buf());
    }
    resolve_path(&home_dir().join(".local/share/zubug"))
}

pub fn check_component(kind: &str, value: &str) -> Res<String> {
    let ok = !value.is_empty()
        && value
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !ok {
        return zb_err(format!(
            "invalid {}: {} (allowed: letters, digits, '.', '_', '-')",
            kind,
            mask_value_str(value)
        ));
    }
    Ok(value.to_string())
}

pub fn check_component_value(kind: &str, value: &Value) -> Res<String> {
    match value {
        Value::String(s) => check_component(kind, s),
        other => zb_err(format!(
            "invalid {}: {} (allowed: letters, digits, '.', '_', '-')",
            kind,
            mask_value(other)
        )),
    }
}

pub fn split_program_ref(reference: &str) -> Res<(String, String)> {
    let parts: Vec<&str> = reference.split('/').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty()) {
        return zb_err(format!(
            "invalid program ref: {} (expected platform/handle)",
            mask_value_str(reference)
        ));
    }
    Ok((
        check_component("platform", parts[0])?,
        check_component("handle", parts[1])?,
    ))
}

pub fn check_hunt_ref(reference: &str) -> Res<String> {
    if reference.is_empty() || reference.contains('/') {
        return zb_err(format!(
            "invalid hunt ref: {} (expected <date>-<slug> or a unique slug)",
            mask_value_str(reference)
        ));
    }
    check_component("hunt", reference)
}

pub fn split_finding_path(reference: &str) -> Res<(String, String, String)> {
    let parts: Vec<&str> = reference.split('/').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return zb_err(format!(
            "invalid finding ref: {} (expected platform/handle/slug)",
            mask_value_str(reference)
        ));
    }
    Ok((
        check_component("platform", parts[0])?,
        check_component("handle", parts[1])?,
        check_component("slug", parts[2])?,
    ))
}

fn is_string(v: &Value) -> bool {
    v.is_string()
}
fn is_opt_string(v: &Value) -> bool {
    v.is_null() || v.is_string()
}
fn is_bool_or_null(v: &Value) -> bool {
    v.is_null() || v.is_boolean()
}
fn is_number_or_null(v: &Value) -> bool {
    v.is_null() || (v.is_number() && !v.is_boolean())
}
fn is_list(v: &Value) -> bool {
    v.is_array()
}
fn is_dict(v: &Value) -> bool {
    v.is_object()
}
fn is_dict_or_null(v: &Value) -> bool {
    v.is_null() || v.is_object()
}
fn is_string_list(v: &Value) -> bool {
    v.as_array()
        .map(|a| a.iter().all(|i| i.is_string()))
        .unwrap_or(false)
}
fn is_date_string(v: &Value) -> bool {
    v.as_str().map(is_valid_date).unwrap_or(false)
}
fn is_date_or_datetime_or_null(v: &Value) -> bool {
    if v.is_null() {
        return true;
    }
    let Some(s) = v.as_str() else { return false };
    let text = s.trim();
    if text.is_empty() {
        return false;
    }
    if is_valid_date(text) {
        return true;
    }
    parse_ts(text).is_ok()
}

const LEGACY_KEYS: &[&str] = &["path", "state", "date_source", "batch", "notes"];
const LEGACY_DATE_SOURCES: &[&str] = &["written", "mtime", "wave"];

pub fn validate_legacy(kind: &str, legacy: &Value) -> Res<()> {
    let obj = legacy
        .as_object()
        .ok_or_else(|| format!("{}: record must be a JSON object", kind))?;
    let mut unknown: Vec<String> = obj
        .keys()
        .filter(|k| !LEGACY_KEYS.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
        return zb_err(format!(
            "{}: unknown legacy key(s): {}",
            kind,
            names.join(", ")
        ));
    }
    match obj.get("path") {
        Some(Value::String(s)) if !s.is_empty() => {}
        _ => return zb_err(format!("{}: legacy.path must be a non-empty string", kind)),
    }
    for key in ["state", "batch", "notes"] {
        if let Some(v) = obj.get(key) {
            if !is_opt_string(v) {
                return zb_err(format!("{}: legacy.{} must be a string or null", kind, key));
            }
        }
    }
    if let Some(source) = obj.get("date_source") {
        if !source.is_null() {
            let ok = source
                .as_str()
                .map(|s| LEGACY_DATE_SOURCES.contains(&s))
                .unwrap_or(false);
            if !ok {
                return zb_err(format!(
                    "{}: bad legacy.date_source: {} (allowed: mtime, wave, written)",
                    kind,
                    mask_value(source)
                ));
            }
        }
    }
    Ok(())
}

fn required_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "platform" => &["id", "name"],
        "vendor" => &["id", "name"],
        "program" => &["platform", "handle", "state"],
        "hunt" => &["id", "date", "state"],
        "finding" => &["id", "program", "title", "state"],
        _ => &[],
    }
}

fn enum_field(kind: &str) -> Option<(&'static str, &'static [&'static str])> {
    match kind {
        "program" => Some(("state", PROGRAM_STATES)),
        "hunt" => Some(("state", HUNT_STATES)),
        "finding" => Some(("state", FINDING_STATES)),
        _ => None,
    }
}

fn field_type(kind: &str, field: &str) -> Option<(fn(&Value) -> bool, &'static str)> {
    match (kind, field) {
        ("platform", "url") => Some((is_opt_string, "a string or null")),
        ("platform", "notes") => Some((is_opt_string, "a string or null")),
        ("vendor", "domains") => Some((is_string_list, "a list of strings")),
        ("vendor", "programs") => Some((is_string_list, "a list of strings")),
        ("program", "platform") => Some((is_string, "a string")),
        ("program", "handle") => Some((is_string, "a string")),
        ("program", "name") => Some((is_opt_string, "a string or null")),
        ("program", "vendor") => Some((is_opt_string, "a string or null")),
        ("program", "url") => Some((is_opt_string, "a string or null")),
        ("program", "policy_url") => Some((is_opt_string, "a string or null")),
        ("program", "offers_bounties") => Some((is_bool_or_null, "a boolean or null")),
        ("program", "idv_required") => Some((is_bool_or_null, "a boolean or null")),
        ("program", "paid_90d") => Some((is_number_or_null, "a number or null")),
        ("program", "scope") => Some((is_list, "a list")),
        ("program", "payout") => Some((is_dict, "an object")),
        ("program", "gate") => Some((is_dict, "an object")),
        ("program", "policy") => Some((is_dict_or_null, "an object or null")),
        ("program", "tags") => Some((is_string_list, "a list of strings")),
        ("program", "legacy") => Some((is_dict_or_null, "an object or null")),
        ("hunt", "id") => Some((is_string, "a string")),
        ("hunt", "date") => Some((is_date_string, "a YYYY-MM-DD date")),
        ("hunt", "program") => Some((is_opt_string, "a string or null")),
        ("hunt", "asset") => Some((is_opt_string, "a string or null")),
        ("hunt", "pin") => Some((is_opt_string, "a string or null")),
        ("hunt", "batch") => Some((is_opt_string, "a string or null")),
        ("hunt", "started") => Some((is_date_or_datetime_or_null, "an ISO date, datetime or null")),
        ("hunt", "closed") => Some((is_date_or_datetime_or_null, "an ISO date, datetime or null")),
        ("hunt", "findings") => Some((is_string_list, "a list of strings")),
        ("hunt", "summary") => Some((is_opt_string, "a string or null")),
        ("hunt", "legacy") => Some((is_dict_or_null, "an object or null")),
        ("finding", "id") => Some((is_string, "a string")),
        ("finding", "program") => Some((is_string, "a string")),
        ("finding", "title") => Some((is_string, "a string")),
        ("finding", "hunt") => Some((is_opt_string, "a string or null")),
        ("finding", "asset") => Some((is_opt_string, "a string or null")),
        ("finding", "severity_raw") => Some((is_opt_string, "a string or null")),
        ("finding", "severity") => Some((is_severity_field, "an object, a legacy string or null")),
        ("finding", "severity_type") => Some((is_opt_string, "a string or null")),
        ("finding", "cvss_vector") => Some((is_opt_string, "a string or null")),
        ("finding", "risk") => Some((is_dict_or_null, "an object or null")),
        ("finding", "flags") => Some((is_list, "a list")),
        ("finding", "legacy") => Some((is_dict_or_null, "an object or null")),
        ("finding", "compliance") => Some((is_dict_or_null, "an object or null")),
        ("finding", "report") => Some((is_dict_or_null, "an object or null")),
        ("finding", "poc") => Some((is_dict_or_null, "an object or null")),
        ("finding", "draft_receipt") => Some((is_dict_or_null, "an object or null")),
        ("finding", "video") => Some((is_dict_or_null, "an object or null")),
        ("finding", "closed") => {
            Some((is_date_or_datetime_or_null, "an ISO date, datetime or null"))
        }
        ("finding", "price_resolution") => Some((is_dict_or_null, "an object or null")),
        _ => None,
    }
}

const FIELD_ORDER: &[(&str, &[&str])] = &[
    ("platform", &["url", "notes"]),
    ("vendor", &["domains", "programs"]),
    (
        "program",
        &[
            "platform",
            "handle",
            "name",
            "vendor",
            "url",
            "policy_url",
            "offers_bounties",
            "idv_required",
            "paid_90d",
            "scope",
            "payout",
            "gate",
            "policy",
            "tags",
            "legacy",
        ],
    ),
    (
        "hunt",
        &[
            "id", "date", "program", "asset", "pin", "batch", "started", "closed", "findings",
            "summary", "legacy",
        ],
    ),
    (
        "finding",
        &[
            "id",
            "program",
            "title",
            "hunt",
            "asset",
            "severity",
            "severity_raw",
            "severity_type",
            "cvss_vector",
            "risk",
            "flags",
            "legacy",
            "compliance",
            "report",
            "poc",
            "draft_receipt",
            "video",
            "closed",
            "price_resolution",
        ],
    ),
];

pub fn validate_finding_flags(entries: &Value) -> Res<()> {
    let Some(arr) = entries.as_array() else {
        return zb_err("finding: flags must be a list");
    };
    let mut total: usize = 0;
    for (index, entry) in arr.iter().enumerate() {
        let Some(entry_s) = entry.as_str() else {
            return zb_err(format!("finding: flags[{}] must be a string", index));
        };
        if entry_s.chars().count() > FLAG_MAX_CHARS {
            return zb_err(format!(
                "finding: flags[{}] exceeds {} characters",
                index, FLAG_MAX_CHARS
            ));
        }
        total += entry_s.chars().count();
    }
    if total > FLAGS_MAX_TOTAL_CHARS {
        return zb_err(format!(
            "finding: flags exceed {} characters in total",
            FLAGS_MAX_TOTAL_CHARS
        ));
    }
    Ok(())
}

pub fn validate_scan_exempt(entries: &Value) -> Res<()> {
    let Some(arr) = entries.as_array() else {
        return zb_err("finding: scan_exempt must be a list");
    };
    let mut seen: Vec<String> = vec![];
    for (index, entry) in arr.iter().enumerate() {
        let name = format!("finding: scan_exempt[{}]", index);
        let Some(obj) = entry.as_object() else {
            return zb_err(format!(
                "{} must be an object with exactly {}",
                name,
                SCAN_EXEMPT_KEYS.join(", ")
            ));
        };
        let keys_ok = obj.len() == SCAN_EXEMPT_KEYS.len()
            && SCAN_EXEMPT_KEYS.iter().all(|k| obj.contains_key(*k));
        if !keys_ok {
            return zb_err(format!(
                "{} must be an object with exactly {}",
                name,
                SCAN_EXEMPT_KEYS.join(", ")
            ));
        }
        for key in SCAN_EXEMPT_KEYS {
            match obj.get(*key) {
                Some(Value::String(s)) if !s.trim().is_empty() => {}
                _ => {
                    return zb_err(format!(
                        "{}: {} must be non-empty strings",
                        name,
                        SCAN_EXEMPT_KEYS.join(", ")
                    ))
                }
            }
        }
        let Some(path_s) = obj.get("path").and_then(|v| v.as_str()) else {
            return zb_err(format!(
                "{}.path must be a normalized file path under .scratch/",
                name
            ));
        };
        if !is_normalized_scratch_path(path_s) {
            return zb_err(format!(
                "{}.path must be a normalized file path under .scratch/",
                name
            ));
        }
        let Some(sha) = obj.get("sha256").and_then(|v| v.as_str()) else {
            return zb_err(format!(
                "{}.sha256 must be 64 lowercase hex characters",
                name
            ));
        };
        if !is_sha256_hex(sha) {
            return zb_err(format!(
                "{}.sha256 must be 64 lowercase hex characters",
                name
            ));
        }
        if seen.iter().any(|p| p == path_s) {
            return zb_err(format!("{}.path is listed twice", name));
        }
        seen.push(path_s.to_string());
    }
    Ok(())
}

pub fn is_normalized_scratch_path(p: &str) -> bool {
    let parts: Vec<&str> = p.split('/').collect();
    if parts.len() < 2 {
        return false;
    }
    if parts[0] != ".scratch" {
        return false;
    }
    if parts
        .iter()
        .any(|x| x.is_empty() || *x == "." || *x == "..")
    {
        return false;
    }
    parts.join("/") == p
}

pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub fn validate_record(kind: &str, data: &Value) -> Res<()> {
    let Some(obj) = data.as_object() else {
        return zb_err(format!("{}: record must be a JSON object", kind));
    };
    for key in required_keys(kind) {
        match obj.get(*key) {
            None | Some(Value::Null) => {
                return zb_err(format!("{}: missing required key '{}'", kind, key))
            }
            Some(Value::String(s)) if s.is_empty() => {
                return zb_err(format!("{}: missing required key '{}'", kind, key))
            }
            _ => {}
        }
    }
    if let Some((field, allowed)) = enum_field(kind) {
        if let Some(value) = obj.get(field) {
            if !value.is_null() {
                let ok = value
                    .as_str()
                    .map(|s| allowed.contains(&s))
                    .unwrap_or(false);
                if !ok {
                    let mut sorted: Vec<&str> = allowed.to_vec();
                    sorted.sort();
                    return zb_err(format!(
                        "{}: bad enum for {}: {} (allowed: {})",
                        kind,
                        field,
                        mask_value(value),
                        sorted.join(", ")
                    ));
                }
            }
        }
    }
    if let Some((_, fields)) = FIELD_ORDER.iter().find(|(k, _)| *k == kind) {
        for field in *fields {
            if let Some(value) = obj.get(*field) {
                if let Some((check, expected)) = field_type(kind, field) {
                    if !check(value) {
                        return zb_err(format!("{}: field '{}' must be {}", kind, field, expected));
                    }
                }
            }
        }
    }
    if matches!(kind, "program" | "hunt" | "finding") {
        if let Some(legacy) = obj.get("legacy") {
            if legacy.is_object() {
                validate_legacy(kind, legacy)?;
            }
        }
    }
    if kind == "finding" {
        if let Some(entries) = obj.get("scan_exempt") {
            validate_scan_exempt(entries)?;
        }
        if let Some(flags) = obj.get("flags") {
            validate_finding_flags(flags)?;
        }
        validate_finding_severity(obj)?;
        validate_finding_risk(obj)?;
        validate_stage_blocks(data, obj)?;
    }
    if kind == "program" {
        if let Some(Value::Array(rows)) = obj.get("scope") {
            for (index, row) in rows.iter().enumerate() {
                let Some(row_obj) = row.as_object() else {
                    return zb_err(format!("program: scope[{}] must be an object", index));
                };
                match row_obj.get("asset") {
                    Some(Value::String(s)) if !s.is_empty() => {}
                    _ => {
                        return zb_err(format!(
                            "program: scope[{}] missing required key 'asset'",
                            index
                        ))
                    }
                }
                if let Some(bounty) = row_obj.get("bounty") {
                    if !bounty.is_null() && !bounty.is_boolean() {
                        return zb_err(format!(
                            "program: scope[{}].bounty must be a boolean or null",
                            index
                        ));
                    }
                }
                if let Some(submission) = row_obj.get("submission") {
                    if !submission.is_null() && !submission.is_boolean() {
                        return zb_err(format!(
                            "program: scope[{}].submission must be a boolean or null",
                            index
                        ));
                    }
                }
                if let Some(max_severity) = row_obj.get("max_severity") {
                    let ok = max_severity
                        .as_str()
                        .map(|s| SCOPE_MAX_SEVERITIES.contains(&s))
                        .unwrap_or(false);
                    if !max_severity.is_null() && !ok {
                        return zb_err(format!(
                            "program: scope[{}].max_severity must be one of ['critical', 'high', 'informational', 'low', 'medium', 'none'] or null",
                            index
                        ));
                    }
                }
                if let Some(payout_row) = row_obj.get("payout_row") {
                    if !payout_row.is_null() && !payout_row.is_string() {
                        return zb_err(format!(
                            "program: scope[{}].payout_row must be a string or null",
                            index
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn stage_strict_keys(obj: &Map<String, Value>, allowed: &[&str], name: &str) -> Res<()> {
    let mut unknown: Vec<String> = obj
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
        return zb_err(format!(
            "finding: {} has unknown key(s): {}",
            name,
            names.join(", ")
        ));
    }
    Ok(())
}

fn stage_req_string(obj: &Map<String, Value>, key: &str, name: &str) -> Res<String> {
    match obj.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => zb_err(format!("finding: {}.{} must be a string", name, key)),
    }
}

fn stage_req_nonempty_string(obj: &Map<String, Value>, key: &str, name: &str) -> Res<String> {
    let s = stage_req_string(obj, key, name)?;
    if s.trim().is_empty() {
        return zb_err(format!(
            "finding: {}.{} must be a non-empty string",
            name, key
        ));
    }
    Ok(s)
}

fn stage_valid_date(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && (is_valid_date(t) || parse_ts(t).is_ok())
}

fn stage_check_view_hash(_record: &Value, block: &Value, name: &str, rendered: String) -> Res<()> {
    match block.get("view_sha256") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) => {
            if !is_sha256_hex(s) {
                return zb_err(format!(
                    "finding: {}.view_sha256 must be 64 lowercase hex characters",
                    name
                ));
            }
            let expected = sha256_hex(rendered.as_bytes());
            if *s != expected {
                return zb_err(format!(
                    "finding: {}.view_sha256 is a derived read-only field (expected: sha256 of the generated view, {})",
                    name, expected
                ));
            }
            Ok(())
        }
        Some(other) => zb_err(format!(
            "finding: {}.view_sha256 must be a string: {}",
            name,
            mask_value(other)
        )),
    }
}

fn validate_stage_blocks(record: &Value, obj: &Map<String, Value>) -> Res<()> {
    if let Some(block) = obj.get("compliance").filter(|v| !v.is_null()) {
        validate_compliance_block(record, block)?;
    }
    if let Some(block) = obj.get("report").filter(|v| !v.is_null()) {
        validate_report_block(record, block)?;
    }
    if let Some(block) = obj.get("poc").filter(|v| !v.is_null()) {
        validate_poc_block(record, obj, block)?;
    }
    if let Some(block) = obj.get("draft_receipt").filter(|v| !v.is_null()) {
        validate_draft_receipt_block(record, block)?;
    }
    if let Some(block) = obj.get("video").filter(|v| !v.is_null()) {
        validate_video_block(record, block)?;
    }
    Ok(())
}

fn validate_compliance_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: compliance must be an object");
    };
    stage_strict_keys(
        bobj,
        &["version", "rows", "verdict", "view_sha256"],
        "compliance",
    )?;
    let version = match bobj.get("version") {
        Some(v) if v.is_number() => v
            .as_i64()
            .ok_or_else(|| "finding: compliance.version must be an integer".to_string())?,
        _ => return zb_err("finding: compliance.version must be an integer"),
    };
    let Some(rules) = crate::stages::compliance_rules(version) else {
        return zb_err(format!(
            "finding: compliance.version {} does not exist in the registry (allowed: 1)",
            version
        ));
    };
    let _verdict = stage_req_string(bobj, "verdict", "compliance")?;
    let Some(rows) = bobj.get("rows").and_then(|v| v.as_array()) else {
        return zb_err("finding: compliance.rows must be a list");
    };
    if rows.len() != rules.len() {
        return zb_err(format!(
            "finding: compliance.rows must contain exactly {} rows for version {} (got {})",
            rules.len(),
            version,
            rows.len()
        ));
    }
    for (index, row) in rows.iter().enumerate() {
        let name = format!("compliance.rows[{}]", index);
        let Some(robj) = row.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(robj, &["n", "status", "evidence", "checked_at"], &name)?;
        let n = robj.get("n").and_then(|v| v.as_i64()).unwrap_or(-1);
        if n != (index + 1) as i64 {
            return zb_err(format!(
                "finding: {}.n must be {} (rows are exactly the registry rules in order)",
                name,
                index + 1
            ));
        }
        let status = stage_req_string(robj, "status", &name)?;
        if !crate::stages::COMPLIANCE_STATUSES.contains(&status.as_str()) {
            return zb_err(format!(
                "finding: {}.status is a bad enum: {} (allowed: FLAG, NA, PASS, PASS_NOTE; stored tokens)",
                name,
                mask_value_str(&status)
            ));
        }
        let evidence = stage_req_string(robj, "evidence", &name)?;
        if status != "NA" && evidence.trim().is_empty() {
            return zb_err(format!(
                "finding: {}.evidence is required for status {}",
                name, status
            ));
        }
        let checked = stage_req_string(robj, "checked_at", &name)?;
        if !stage_valid_date(&checked) {
            return zb_err(format!(
                "finding: {}.checked_at must be a valid YYYY-MM-DD date: {}",
                name,
                mask_value_str(&checked)
            ));
        }
    }
    stage_check_view_hash(
        record,
        block,
        "compliance",
        crate::stages::render_compliance(record),
    )
}

fn validate_report_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: report must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "fingerprint",
            "affected_version",
            "classification",
            "duplicate_search",
            "remediation",
            "negative_controls",
            "limitations",
            "view_sha256",
        ],
        "report",
    )?;
    let Some(fobj) = bobj.get("fingerprint").and_then(|v| v.as_object()) else {
        return zb_err("finding: report.fingerprint must be an object with a complete fingerprint");
    };
    stage_strict_keys(
        fobj,
        crate::stages::FINGERPRINT_FIELDS,
        "report.fingerprint",
    )?;
    for field in crate::stages::FINGERPRINT_FIELDS {
        let value = match fobj.get(*field) {
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            _ => {
                return zb_err(format!(
                    "finding: report.fingerprint.{} must be a non-empty string (complete fingerprint required when the report block is present)",
                    field
                ))
            }
        };
        let _ = value;
    }
    for key in [
        "affected_version",
        "classification",
        "duplicate_search",
        "remediation",
        "negative_controls",
    ] {
        stage_req_string(bobj, key, "report")?;
    }
    if let Some(limitations) = bobj.get("limitations") {
        if !limitations.is_string() {
            return zb_err("finding: report.limitations must be a string");
        }
    }
    // D8 exception: the report view renders live finding-dir facts (FORM
    // steps, evidence hashes), so report.view_sha256 cannot be recomputed
    // from the record alone here. It is enforced dir-aware instead: doctor
    // errors on mismatch, generic finding set rejects an explicit forged
    // hash once the directory is known, and zb check finding warns B14.
    let _ = record;
    Ok(())
}

fn validate_poc_block(record: &Value, finding: &Map<String, Value>, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: poc must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "tier",
            "verdict",
            "asset",
            "version_digest",
            "checklist",
            "sections",
            "evidence",
            "deviations",
            "view_sha256",
        ],
        "poc",
    )?;
    let tier = stage_req_string(bobj, "tier", "poc")?;
    if !crate::stages::POC_TIERS.contains(&tier.as_str()) {
        return zb_err(format!(
            "finding: poc.tier is a bad enum: {} (allowed: A, B, needs_validation)",
            mask_value_str(&tier)
        ));
    }
    let verdict = stage_req_string(bobj, "verdict", "poc")?;
    if !crate::stages::POC_VERDICTS.contains(&verdict.as_str()) {
        return zb_err(format!(
            "finding: poc.verdict is a bad enum: {} (allowed: BLOCKED, NEEDS_APPROVAL, NEGATIVE, PASS)",
            mask_value_str(&verdict)
        ));
    }
    let asset = stage_req_nonempty_string(bobj, "asset", "poc")?;
    let finding_asset = finding
        .get("asset")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty());
    match finding_asset {
        Some(expected) if expected == asset => {}
        Some(expected) => {
            return zb_err(format!(
                "finding: poc.asset {} must equal finding.asset {}",
                mask_value_str(&asset),
                mask_value_str(expected)
            ))
        }
        None => {
            return zb_err(
                "finding: poc.asset must equal finding.asset (finding asset is missing)"
                    .to_string(),
            )
        }
    }
    stage_req_string(bobj, "version_digest", "poc")?;
    let Some(checklist) = bobj.get("checklist").and_then(|v| v.as_array()) else {
        return zb_err("finding: poc.checklist must be a list");
    };
    if checklist.len() != 7 {
        return zb_err(format!(
            "finding: poc.checklist must contain exactly 7 items (got {})",
            checklist.len()
        ));
    }
    let mut any_fail = false;
    for (index, item) in checklist.iter().enumerate() {
        let name = format!("poc.checklist[{}]", index);
        let Some(iobj) = item.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(iobj, &["n", "status", "evidence"], &name)?;
        let n = iobj.get("n").and_then(|v| v.as_i64()).unwrap_or(-1);
        if n != (index + 1) as i64 {
            return zb_err(format!("finding: {}.n must be {}", name, index + 1));
        }
        let status = stage_req_string(iobj, "status", &name)?;
        if !crate::stages::POC_CHECKLIST_STATUSES.contains(&status.as_str()) {
            return zb_err(format!(
                "finding: {}.status is a bad enum: {} (allowed: NA, fail, pass)",
                name,
                mask_value_str(&status)
            ));
        }
        if status == "fail" {
            any_fail = true;
        }
        let evidence = stage_req_string(iobj, "evidence", &name)?;
        if status != "NA" && evidence.trim().is_empty() {
            return zb_err(format!(
                "finding: {}.evidence is required for status {}",
                name, status
            ));
        }
    }
    let Some(sections) = bobj.get("sections").and_then(|v| v.as_object()) else {
        return zb_err("finding: poc.sections must be an object with the 9 section texts");
    };
    let section_names: Vec<&str> = crate::stages::POC_SECTIONS
        .iter()
        .map(|(n, _)| *n)
        .collect();
    stage_strict_keys(sections, &section_names, "poc.sections")?;
    for name in &section_names {
        match sections.get(*name) {
            Some(Value::String(s)) if !s.trim().is_empty() => {}
            _ => {
                return zb_err(format!(
                    "finding: poc.sections.{} must be a non-empty string (all 9 section texts are required when the poc block is present)",
                    name
                ))
            }
        }
    }
    let Some(evidence) = bobj.get("evidence").and_then(|v| v.as_array()) else {
        return zb_err("finding: poc.evidence must be a list");
    };
    let mut seen_paths: Vec<String> = Vec::new();
    for (index, item) in evidence.iter().enumerate() {
        let name = format!("poc.evidence[{}]", index);
        let Some(eobj) = item.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(eobj, &["path", "sha256"], &name)?;
        let path = stage_req_nonempty_string(eobj, "path", &name)?;
        let bad_path = path.starts_with('/') || path.split('/').any(|p| p == ".." || p.is_empty());
        if bad_path {
            return zb_err(format!(
                "finding: {}.path must be a relative path without '..': {}",
                name,
                mask_value_str(&path)
            ));
        }
        if seen_paths.iter().any(|p| p == &path) {
            return zb_err(format!("finding: {}.path is listed twice", name));
        }
        seen_paths.push(path);
        let sha = stage_req_string(eobj, "sha256", &name)?;
        if !is_sha256_hex(&sha) {
            return zb_err(format!(
                "finding: {}.sha256 must be 64 lowercase hex characters",
                name
            ));
        }
    }
    let Some(deviations) = bobj.get("deviations").and_then(|v| v.as_array()) else {
        return zb_err("finding: poc.deviations must be a list");
    };
    for (index, item) in deviations.iter().enumerate() {
        if !item.is_string() {
            return zb_err(format!(
                "finding: poc.deviations[{}] must be a string",
                index
            ));
        }
    }
    if verdict == "PASS" && any_fail {
        return zb_err(
            "finding: poc.verdict PASS is forbidden when a checklist item is fail".to_string(),
        );
    }
    if verdict == "PASS" && tier == "needs_validation" {
        return zb_err(
            "finding: poc.verdict PASS is forbidden when poc.tier is needs_validation".to_string(),
        );
    }
    stage_check_view_hash(record, block, "poc", crate::stages::render_poc(record))
}

fn video_resolve_geometry(position: &str) -> Option<(u64, u64, u64, u64)> {
    match position {
        "left" => return Some((960, 1080, 0, 0)),
        "right" => return Some((960, 1080, 960, 0)),
        "full" => return Some((1920, 1080, 0, 0)),
        _ => {}
    }
    let (wh, xy) = position.split_once('+')?;
    let (w, h) = wh.split_once('x')?;
    let (x, y) = xy.split_once('+')?;
    let parse = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<u64>().ok()
    };
    let (w, h, x, y) = (parse(w)?, parse(h)?, parse(x)?, parse(y)?);
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h, x, y))
}

fn video_valid_geometry(position: &str) -> bool {
    match video_resolve_geometry(position) {
        Some((w, h, x, y)) => {
            x.checked_add(w).map(|s| s <= 1920).unwrap_or(false)
                && y.checked_add(h).map(|s| s <= 1080).unwrap_or(false)
        }
        None => false,
    }
}

fn video_valid_pane_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn video_event_has_raw_newline(text: &str) -> bool {
    if text.contains('\r') {
        return true;
    }
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if c == '\n' && prev != Some('\\') {
            return true;
        }
        prev = Some(c);
    }
    false
}

fn validate_video_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: video must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "form_pin",
            "panes",
            "cases",
            "off_camera_setup",
            "boundary_step",
            "props",
            "scripted_exceptions",
            "disclosures",
            "duration_s",
            "frame_count",
            "view_sha256",
        ],
        "video",
    )?;
    let Some(pobj) = bobj.get("form_pin").and_then(|v| v.as_object()) else {
        return zb_err("finding: video.form_pin must be an object with kind and value");
    };
    stage_strict_keys(pobj, &["kind", "value"], "video.form_pin")?;
    let pin_kind = stage_req_string(pobj, "kind", "video.form_pin")?;
    let pin_value = stage_req_string(pobj, "value", "video.form_pin")?;
    match pin_kind.as_str() {
        "sha256" => {
            if !is_sha256_hex(&pin_value) {
                return zb_err(
                    "finding: video.form_pin.value must be 64 lowercase hex characters for kind sha256"
                        .to_string(),
                );
            }
        }
        "commit" => {
            let ok = (7..=40).contains(&pin_value.len())
                && pin_value
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
            if !ok {
                return zb_err(
                    "finding: video.form_pin.value must be a short/full lowercase hex commit for kind commit"
                        .to_string(),
                );
            }
        }
        _ => {
            return zb_err(format!(
                "finding: video.form_pin.kind is a bad enum: {} (allowed: commit, sha256)",
                mask_value_str(&pin_kind)
            ))
        }
    }
    let Some(panes) = bobj.get("panes").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.panes must be a list");
    };
    if panes.is_empty() {
        return zb_err("finding: video.panes must be a non-empty list");
    }
    let mut pane_names: Vec<String> = Vec::new();
    let mut pane_rects: Vec<(String, (u64, u64, u64, u64))> = Vec::new();
    for (index, pane) in panes.iter().enumerate() {
        let name = format!("video.panes[{}]", index);
        let Some(pane_obj) = pane.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(
            pane_obj,
            &["name", "role", "account", "position", "shows", "command"],
            &name,
        )?;
        let pane_name = stage_req_nonempty_string(pane_obj, "name", &name)?;
        if !video_valid_pane_name(&pane_name) {
            return zb_err(format!(
                "finding: {}.name must match ^[a-z][a-z0-9-]*$ (record.sh pane names): {}",
                name,
                mask_value_str(&pane_name)
            ));
        }
        if pane_names.iter().any(|n| n == &pane_name) {
            return zb_err(format!(
                "finding: {}.name is listed twice: {}",
                name,
                mask_value_str(&pane_name)
            ));
        }
        pane_names.push(pane_name);
        stage_req_nonempty_string(pane_obj, "role", &name)?;
        stage_req_string(pane_obj, "account", &name)?;
        let position = stage_req_nonempty_string(pane_obj, "position", &name)?;
        if !video_valid_geometry(&position) {
            return zb_err(format!(
                "finding: {}.position must be left, right, full or WxH+X+Y: {}",
                name,
                mask_value_str(&position)
            ));
        }
        stage_req_string(pane_obj, "shows", &name)?;
        match pane_obj.get("command") {
            None | Some(Value::String(_)) => {
                if let Some(Value::String(cmd)) = pane_obj.get("command") {
                    if cmd.contains('\n') || cmd.contains('\r') {
                        return zb_err(format!(
                            "finding: {}.command must be a single line (no newline)",
                            name
                        ));
                    }
                }
            }
            Some(other) => {
                return zb_err(format!(
                    "finding: {}.command must be a string: {}",
                    name,
                    mask_value(other)
                ))
            }
        }
        if let Some(rect) = video_resolve_geometry(&position) {
            pane_rects.push((pane_names.last().cloned().unwrap_or_default(), rect));
        }
    }
    for i in 0..pane_rects.len() {
        for j in (i + 1)..pane_rects.len() {
            let (aw, ah, ax, ay) = pane_rects[i].1;
            let (bw, bh, bx, by) = pane_rects[j].1;
            if ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah {
                return zb_err(format!(
                    "finding: video.panes geometry overlaps: {} and {} overlap inside the 1920x1080 frame",
                    pane_rects[i].0, pane_rects[j].0
                ));
            }
        }
    }
    let Some(cases) = bobj.get("cases").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.cases must be a list");
    };
    if cases.is_empty() {
        return zb_err("finding: video.cases must be a non-empty list");
    }
    let mut first_event: Option<String> = None;
    for (index, case) in cases.iter().enumerate() {
        let name = format!("video.cases[{}]", index);
        let Some(case_obj) = case.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(
            case_obj,
            &["name", "capability", "on_camera_events", "readback"],
            &name,
        )?;
        stage_req_nonempty_string(case_obj, "name", &name)?;
        stage_req_nonempty_string(case_obj, "capability", &name)?;
        stage_req_nonempty_string(case_obj, "readback", &name)?;
        let Some(events) = case_obj.get("on_camera_events").and_then(|v| v.as_array()) else {
            return zb_err(format!("finding: {}.on_camera_events must be a list", name));
        };
        if events.is_empty() {
            return zb_err(format!(
                "finding: {}.on_camera_events must be a non-empty list",
                name
            ));
        }
        for (ev_index, event) in events.iter().enumerate() {
            let ev_name = format!("{}.on_camera_events[{}]", name, ev_index);
            let Some(event_s) = event.as_str().filter(|s| !s.trim().is_empty()) else {
                return zb_err(format!("finding: {} must be a non-empty string", ev_name));
            };
            if video_event_has_raw_newline(event_s) {
                return zb_err(format!(
                    "finding: {} must be a single-line directive (no newline except backslash continuations)",
                    ev_name
                ));
            }
            let Some(parsed) = crate::stages::parse_video_event(event_s) else {
                return zb_err(format!(
                    "finding: {} must be a run/send/pause directive: {}",
                    ev_name,
                    mask_value_str(event_s)
                ));
            };
            if parsed.verb == "run" || parsed.verb == "send" {
                if !pane_names.iter().any(|n| n == &parsed.pane) {
                    return zb_err(format!(
                        "finding: {} references unknown pane {} (known panes: {})",
                        ev_name,
                        mask_value_str(&parsed.pane),
                        pane_names.join(", ")
                    ));
                }
            }
            if index == 0 && ev_index == 0 {
                first_event = Some(event_s.to_string());
            }
        }
    }
    let boundary = stage_req_nonempty_string(bobj, "boundary_step", "video")?;
    if video_event_has_raw_newline(&boundary) {
        return zb_err(
            "finding: video.boundary_step must be a single-line directive (no newline except backslash continuations)"
                .to_string(),
        );
    }
    let first = first_event.unwrap_or_default();
    let first_is_run_send = crate::stages::parse_video_event(&first)
        .map(|p| p.verb == "run" || p.verb == "send")
        .unwrap_or(false);
    if !first_is_run_send {
        return zb_err(format!(
            "finding: video.boundary_step must be a run/send event; the first on-camera event is: {}",
            mask_value_str(&first)
        ));
    }
    if boundary != first {
        return zb_err(format!(
            "finding: video.boundary_step must equal cases[0].on_camera_events[0] (the first on-camera event): boundary_step is not the first on-camera event"
        ));
    }
    let Some(setup) = bobj.get("off_camera_setup").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.off_camera_setup must be a list");
    };
    for (index, entry) in setup.iter().enumerate() {
        let name = format!("video.off_camera_setup[{}]", index);
        let Some(entry_obj) = entry.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(entry_obj, &["pane", "command"], &name)?;
        let pane = stage_req_nonempty_string(entry_obj, "pane", &name)?;
        if !pane_names.iter().any(|n| n == &pane) {
            return zb_err(format!(
                "finding: {}.pane references unknown pane {} (known panes: {})",
                name,
                mask_value_str(&pane),
                pane_names.join(", ")
            ));
        }
        let setup_cmd = stage_req_nonempty_string(entry_obj, "command", &name)?;
        if setup_cmd.contains('\n') || setup_cmd.contains('\r') {
            return zb_err(format!(
                "finding: {}.command must be a single line (no newline)",
                name
            ));
        }
    }
    for key in ["props", "disclosures"] {
        let Some(items) = bobj.get(key).and_then(|v| v.as_array()) else {
            return zb_err(format!("finding: video.{} must be a list", key));
        };
        for (index, item) in items.iter().enumerate() {
            if !item.is_string() {
                return zb_err(format!(
                    "finding: video.{}[{}] must be a string",
                    key, index
                ));
            }
        }
    }
    let Some(exceptions) = bobj.get("scripted_exceptions").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.scripted_exceptions must be a list");
    };
    for (index, entry) in exceptions.iter().enumerate() {
        let name = format!("video.scripted_exceptions[{}]", index);
        let Some(entry_obj) = entry.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(entry_obj, &["command", "reason"], &name)?;
        stage_req_nonempty_string(entry_obj, "command", &name)?;
        match entry_obj.get("reason") {
            Some(Value::String(s)) if !s.trim().is_empty() => {}
            _ => {
                return zb_err(format!(
                    "finding: {}.reason must be a non-empty string",
                    name
                ))
            }
        }
    }
    for key in ["duration_s", "frame_count"] {
        match bobj.get(key) {
            Some(Value::Null) => {}
            Some(v) if v.as_i64().map(|n| n >= 0).unwrap_or(false) => {}
            _ => {
                return zb_err(format!(
                    "finding: video.{} must be a non-negative integer or null",
                    key
                ))
            }
        }
    }
    stage_check_view_hash(
        record,
        block,
        "video",
        crate::stages::video_views_combined(record),
    )
}
fn validate_draft_receipt_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: draft_receipt must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "pin",
            "guideline_score",
            "deviations",
            "flags",
            "form_title_chars",
            "form_body_chars",
            "attachment_count",
            "attachments",
            "gate_state",
            "scan_outcome",
            "view_sha256",
        ],
        "draft_receipt",
    )?;
    let Some(pobj) = bobj.get("pin").and_then(|v| v.as_object()) else {
        return zb_err("finding: draft_receipt.pin must be an object with kind and value");
    };
    stage_strict_keys(pobj, &["kind", "value"], "draft_receipt.pin")?;
    let kind = stage_req_string(pobj, "kind", "draft_receipt.pin")?;
    let value = stage_req_string(pobj, "value", "draft_receipt.pin")?;
    match kind.as_str() {
        "sha256" => {
            if !is_sha256_hex(&value) {
                return zb_err(
                    "finding: draft_receipt.pin.value must be 64 lowercase hex characters for kind sha256"
                        .to_string(),
                );
            }
        }
        "commit" => {
            let ok = (7..=40).contains(&value.len())
                && value
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
            if !ok {
                return zb_err(
                    "finding: draft_receipt.pin.value must be a short/full lowercase hex commit for kind commit"
                        .to_string(),
                );
            }
        }
        _ => {
            return zb_err(format!(
                "finding: draft_receipt.pin.kind is a bad enum: {} (allowed: commit, sha256)",
                mask_value_str(&kind)
            ))
        }
    }
    let score = stage_req_string(bobj, "guideline_score", "draft_receipt")?;
    let score_ok = {
        let parts: Vec<&str> = score.split('/').collect();
        parts.len() == 2
            && parts[0].trim().parse::<u64>().is_ok()
            && parts[1]
                .trim()
                .parse::<u64>()
                .map(|d| d > 0)
                .unwrap_or(false)
    };
    if !score_ok {
        return zb_err(format!(
            "finding: draft_receipt.guideline_score must look like '<passed>/<total>': {}",
            mask_value_str(&score)
        ));
    }
    for key in ["form_title_chars", "form_body_chars", "attachment_count"] {
        let ok = bobj
            .get(key)
            .and_then(|v| v.as_i64())
            .map(|n| n >= 0)
            .unwrap_or(false);
        if !ok {
            return zb_err(format!(
                "finding: draft_receipt.{} must be a non-negative integer",
                key
            ));
        }
    }
    let Some(attachments) = bobj.get("attachments").and_then(|v| v.as_array()) else {
        return zb_err("finding: draft_receipt.attachments must be a list");
    };
    for (index, item) in attachments.iter().enumerate() {
        let name = format!("draft_receipt.attachments[{}]", index);
        let Some(aobj) = item.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(aobj, &["name", "sha256"], &name)?;
        let aname = stage_req_nonempty_string(aobj, "name", &name)?;
        if aname.contains('/') || aname.contains('\\') || aname == "." || aname == ".." {
            return zb_err(format!(
                "finding: {}.name must be a single file name: {}",
                name,
                mask_value_str(&aname)
            ));
        }
        let sha = stage_req_string(aobj, "sha256", &name)?;
        if !is_sha256_hex(&sha) {
            return zb_err(format!(
                "finding: {}.sha256 must be 64 lowercase hex characters",
                name
            ));
        }
    }
    let declared_count = bobj
        .get("attachment_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1);
    if declared_count != attachments.len() as i64 {
        return zb_err(format!(
            "finding: draft_receipt.attachment_count {} must equal attachments length {}",
            declared_count,
            attachments.len()
        ));
    }
    stage_req_nonempty_string(bobj, "gate_state", "draft_receipt")?;
    let scan = stage_req_string(bobj, "scan_outcome", "draft_receipt")?;
    let scan_ok = scan == "clean"
        || scan
            .strip_prefix("hits:")
            .and_then(|n| n.trim().parse::<u64>().ok())
            .map(|n| n > 0)
            .unwrap_or(false);
    if !scan_ok {
        return zb_err(format!(
            "finding: draft_receipt.scan_outcome must be 'clean' or 'hits:<n>': {}",
            mask_value_str(&scan)
        ));
    }
    for key in ["deviations", "flags"] {
        let Some(items) = bobj.get(key).and_then(|v| v.as_array()) else {
            return zb_err(format!("finding: draft_receipt.{} must be a list", key));
        };
        for (index, item) in items.iter().enumerate() {
            if !item.is_string() {
                return zb_err(format!(
                    "finding: draft_receipt.{}[{}] must be a string",
                    key, index
                ));
            }
        }
    }
    stage_check_view_hash(
        record,
        block,
        "draft_receipt",
        crate::stages::render_draft_receipt(record),
    )
}
fn is_severity_field(value: &Value) -> bool {
    value.is_null() || value.is_string() || value.is_object()
}

fn validate_finding_severity(obj: &Map<String, Value>) -> Res<()> {
    if let Some(raw) = obj.get("severity_raw") {
        if !raw.is_null() && !raw.is_string() {
            return zb_err("finding: severity_raw must be a string or null");
        }
    }
    match obj.get("severity") {
        None | Some(Value::Null) => {}
        // Pre-migration free string, moved to severity_raw by `finding migrate`.
        Some(Value::String(_)) => {}
        Some(value @ Value::Object(_)) => {
            crate::severity::validate(value)?;
        }
        Some(other) => {
            return zb_err(format!(
                "finding: severity must be an object, a legacy string or null, got {}",
                mask_value(other)
            ))
        }
    }
    for derived_key in ["severity_score", "severity_band"] {
        if obj.contains_key(derived_key) {
            return zb_err(format!(
                "finding: {} is a derived read-only field (expected: absent; score and band are derived from cvss_vector)",
                derived_key
            ));
        }
    }
    let severity_type = match obj.get("severity_type") {
        None | Some(Value::Null) => "text",
        Some(Value::String(s)) => s.as_str(),
        Some(other) => {
            return zb_err(format!(
                "finding: severity_type must be a string or null (expected one of: text, cvss-2.0, cvss-3.0, cvss-3.1, cvss-4.0), got {}",
                mask_value(other)
            ));
        }
    };
    const SEVERITY_TYPES: &[&str] = &["text", "cvss-2.0", "cvss-3.0", "cvss-3.1", "cvss-4.0"];
    if !SEVERITY_TYPES.contains(&severity_type) {
        let mut sorted: Vec<&str> = SEVERITY_TYPES.to_vec();
        sorted.sort();
        return zb_err(format!(
            "finding: bad enum for severity_type: {} (allowed: {})",
            mask_value_str(severity_type),
            sorted.join(", ")
        ));
    }
    let vector = obj.get("cvss_vector");
    if severity_type == "text" {
        if let Some(v) = vector {
            if !v.is_null() {
                return zb_err(
                    "finding: cvss_vector is set but severity_type is text (expected cvss_vector null, or severity_type cvss-<version>)",
                );
            }
        }
        return Ok(());
    }
    if let Some(severity) = obj.get("severity") {
        if !severity.is_null() {
            return zb_err(format!(
                "finding: severity is set but severity_type is {} (expected severity null; clear the typed severity or the legacy severity_type/cvss_vector pair - the score is derived)",
                severity_type
            ));
        }
    }
    let version = &severity_type["cvss-".len()..];
    match vector {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            crate::cvss::canonical_for_version(s, version)?;
        }
        _ => {
            return zb_err(format!(
                "finding: cvss_vector is required for severity_type {} (expected a CVSS {} vector string)",
                severity_type, version
            ));
        }
    }
    Ok(())
}

pub fn validate_finding_risk(obj: &Map<String, Value>) -> Res<()> {
    let Some(risk) = obj.get("risk").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let Some(robj) = risk.as_object() else {
        return zb_err("finding: risk must be an object or null");
    };
    let mut unknown: Vec<String> = robj
        .keys()
        .filter(|k| !RISK_KEYS.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
        return zb_err(format!(
            "finding: risk has unknown key(s): {} (allowed: {})",
            names.join(", "),
            RISK_KEYS.join(", ")
        ));
    }
    if let Some(level) = robj.get("level") {
        if !level.is_null() {
            let ok = level
                .as_str()
                .map(|s| RISK_LEVELS.contains(&s))
                .unwrap_or(false);
            if !ok {
                let mut sorted: Vec<&str> = RISK_LEVELS.to_vec();
                sorted.sort();
                return zb_err(format!(
                    "finding: bad enum for risk.level: {} (allowed: {})",
                    mask_value(level),
                    sorted.join(", ")
                ));
            }
        }
    }
    if let Some(reasons) = robj.get("reasons") {
        if !reasons.is_null() {
            let Some(rmap) = reasons.as_object() else {
                return zb_err("finding: risk.reasons must be an object of code -> note");
            };
            for (code, note) in rmap {
                if code.trim().is_empty() {
                    return zb_err("finding: risk.reasons keys must be non-empty slugs");
                }
                match note.as_str() {
                    Some(text) if !text.trim().is_empty() => {}
                    _ => {
                        return zb_err(format!(
                            "finding: risk.reasons[{}] must be a non-empty string",
                            name_text_str(code)
                        ))
                    }
                }
            }
        }
    }
    if let Some(note) = robj.get("note") {
        if !is_opt_string(note) {
            return zb_err("finding: risk.note must be a string or null");
        }
    }
    Ok(())
}

pub fn validate_ledger(record: &Value) -> Res<()> {
    for key in ["ts", "target", "verdict"] {
        if !value_is_truthy(obj_get(record, key)) {
            return zb_err(format!("ledger: missing required key '{}'", key));
        }
    }
    let verdict = obj_get(record, "verdict").cloned().unwrap_or(Value::Null);
    let ok = verdict
        .as_str()
        .map(|s| LEDGER_VERDICTS.contains(&s))
        .unwrap_or(false);
    if !ok {
        return zb_err(format!(
            "ledger: bad enum for verdict: {} (allowed: duplicate, finding, provisional, rejected)",
            mask_value(&verdict)
        ));
    }
    Ok(())
}

pub struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Store { root }
    }

    pub fn init(&self) -> Res<PathBuf> {
        std::fs::create_dir_all(&self.root).map_err(|e| os_error_text(&e))?;
        let marker = self.root.join(MARKER);
        if marker.exists()
            && get_str(&marker_data(&marker), "role").as_deref() == Some(WORKSPACE_ROLE)
        {
            return zb_err(format!(
                "{} is a workspace, not a store",
                self.root.display()
            ));
        }
        if !marker.exists() {
            atomic_write(&marker, &json_dumps(&store_marker()))?;
        }
        for name in [
            "platforms",
            "vendors",
            "programs",
            "hunts",
            "findings",
            "archive",
        ] {
            std::fs::create_dir_all(self.root.join(name)).map_err(|e| os_error_text(&e))?;
        }
        let ledger = self.root.join("ledger.jsonl");
        if !ledger.exists() {
            std::fs::write(&ledger, "").map_err(|e| os_error_text(&e))?;
        }
        Ok(self.root.clone())
    }

    pub fn platform_file(&self, platform: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("platforms")
            .join(format!("{}.json", check_component("platform", platform)?)))
    }
    pub fn vendor_file(&self, vendor: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("vendors")
            .join(format!("{}.json", check_component("vendor", vendor)?)))
    }
    pub fn program_dir(&self, platform: &str, handle: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("programs")
            .join(check_component("platform", platform)?)
            .join(check_component("handle", handle)?))
    }
    pub fn program_file(&self, platform: &str, handle: &str) -> Res<PathBuf> {
        Ok(self.program_dir(platform, handle)?.join("program.json"))
    }
    pub fn finding_dir(&self, platform: &str, handle: &str, slug: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("findings")
            .join(check_component("platform", platform)?)
            .join(check_component("handle", handle)?)
            .join(check_component("slug", slug)?))
    }
    pub fn ledger_file(&self) -> PathBuf {
        self.root.join("ledger.jsonl")
    }

    pub fn program_candidates(&self, reference: &str) -> Res<Vec<PathBuf>> {
        if reference.contains('/') {
            let (p, h) = split_program_ref(reference)?;
            let path = self.program_file(&p, &h)?;
            return Ok(if path.is_file() { vec![path] } else { vec![] });
        }
        let handle = check_component("handle", reference)?;
        let mut out: Vec<PathBuf> =
            glob_rel(&self.root, &format!("programs/*/{}/program.json", handle))
                .into_iter()
                .filter(|p| p.is_file())
                .collect();
        out.sort();
        Ok(out)
    }

    pub fn resolve_program(&self, reference: &str) -> Res<PathBuf> {
        let candidates = self.program_candidates(reference)?;
        if candidates.is_empty() {
            return zb_err(format!("program not found: {}", name_text_str(reference)));
        }
        if candidates.len() > 1 {
            let names: Vec<String> = candidates
                .iter()
                .map(|p| {
                    let plat = p
                        .parent()
                        .and_then(|d| d.parent())
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let handle = p
                        .parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    format!("{}/{}", plat, handle)
                })
                .collect();
            return zb_err(format!(
                "ambiguous program ref '{}': {}",
                name_text_str(reference),
                names.join(", ")
            ));
        }
        Ok(candidates[0].clone())
    }

    pub fn load_program(&self, reference: &str) -> Res<(PathBuf, Value)> {
        let path = self.resolve_program(reference)?;
        let value = read_json(&path)?;
        ensure_object(&value, &path, "program")?;
        Ok((path.clone(), value))
    }

    pub fn finding_candidates(&self, reference: &str) -> Res<Vec<PathBuf>> {
        if reference.contains('/') {
            let (p, h, s) = split_finding_path(reference)?;
            let path = self.finding_dir(&p, &h, &s)?.join("finding.json");
            return Ok(if path.is_file() { vec![path] } else { vec![] });
        }
        let slug = check_component("slug", reference)?;
        let mut out: Vec<PathBuf> =
            glob_rel(&self.root, &format!("findings/*/*/{}/finding.json", slug))
                .into_iter()
                .filter(|p| p.is_file())
                .collect();
        out.sort();
        Ok(out)
    }

    pub fn resolve_finding(&self, reference: &str) -> Res<PathBuf> {
        let candidates = self.finding_candidates(reference)?;
        if candidates.is_empty() {
            return zb_err(format!("finding not found: {}", name_text_str(reference)));
        }
        if candidates.len() > 1 {
            let names: Vec<String> = candidates
                .iter()
                .map(|p| {
                    // parent.parts[-3:] = platform/handle/slug
                    let dir = p.parent().map(|x| x.to_path_buf()).unwrap_or_default();
                    let parts: Vec<String> = dir
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().to_string())
                        .collect();
                    let n = parts.len();
                    if n >= 3 {
                        parts[n - 3..].join("/")
                    } else {
                        dir.display().to_string()
                    }
                })
                .collect();
            return zb_err(format!(
                "ambiguous finding ref '{}': {}",
                name_text_str(reference),
                names.join(", ")
            ));
        }
        Ok(candidates[0].clone())
    }

    pub fn load_finding(&self, reference: &str) -> Res<(PathBuf, Value)> {
        let path = self.resolve_finding(reference)?;
        let value = read_json(&path)?;
        ensure_object(&value, &path, "finding")?;
        Ok((path.clone(), value))
    }

    pub fn hunt_candidates(&self, reference: &str) -> Res<Vec<PathBuf>> {
        let text = check_hunt_ref(reference)?;
        let exact = self.root.join("hunts").join(&text).join("hunt.json");
        if exact.is_file() {
            return Ok(vec![exact]);
        }
        let mut matches = vec![];
        for path in glob_rel(&self.root, "hunts/*/hunt.json") {
            if !path.is_file() {
                continue;
            }
            let dir_name = path
                .parent()
                .and_then(|d| d.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if dir_name == text || hunt_slug_of(&dir_name).as_deref() == Some(text.as_str()) {
                matches.push(path);
            }
        }
        matches.sort();
        Ok(matches)
    }

    pub fn resolve_hunt(&self, reference: &str) -> Res<PathBuf> {
        let candidates = self.hunt_candidates(reference)?;
        if candidates.is_empty() {
            return zb_err(format!("hunt not found: {}", name_text_str(reference)));
        }
        if candidates.len() > 1 {
            let names: Vec<String> = candidates
                .iter()
                .map(|p| {
                    p.parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                })
                .collect();
            return zb_err(format!(
                "ambiguous hunt ref '{}': {}",
                name_text_str(reference),
                names.join(", ")
            ));
        }
        Ok(candidates[0].clone())
    }

    pub fn load_hunt(&self, reference: &str) -> Res<(PathBuf, Value)> {
        let path = self.resolve_hunt(reference)?;
        let value = read_json(&path)?;
        ensure_object(&value, &path, "hunt")?;
        Ok((path.clone(), value))
    }
}

pub fn hunt_slug_of(dir_name: &str) -> Option<String> {
    // ^(\d{4}-\d{2}-\d{2})-(.+)$
    let bytes = dir_name.as_bytes();
    if bytes.len() > 11
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'-'
        && bytes[..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
    {
        Some(dir_name[11..].to_string())
    } else {
        None
    }
}

pub fn actor_name() -> String {
    match std::env::var("USER") {
        Ok(u) if !u.is_empty() => u,
        _ => "zb".to_string(),
    }
}

pub fn append_event(
    store: &Store,
    program: Option<&str>,
    event: &str,
    data: Option<Value>,
    finding: Option<&str>,
) -> Res<()> {
    let Some(program_ref) = program else {
        return Ok(());
    };
    if program_ref.is_empty() {
        return Ok(());
    }
    let (platform, handle) = split_program_ref(program_ref)?;
    if !store.program_file(&platform, &handle)?.is_file() {
        return Ok(());
    }
    let mut record = make_obj(vec![
        ("ts", Value::String(utc_now())),
        ("event", Value::String(event.to_string())),
        ("actor", Value::String(actor_name())),
        ("data", data.unwrap_or_else(|| Value::Object(Map::new()))),
    ]);
    if let Some(f) = finding {
        obj_mut(&mut record)?.insert("finding".to_string(), Value::String(f.to_string()));
    }
    refuse_secrets(&record)?;
    append_jsonl(
        &store.program_dir(&platform, &handle)?.join("events.jsonl"),
        &record,
    )?;
    crate::hooks::dispatch_hooks(store, program_ref, &record);
    Ok(())
}

pub fn new_program(platform: &str, handle: &str, fields: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    let pairs: Vec<(&str, Value)> = vec![
        ("platform", Value::String(platform.to_string())),
        ("handle", Value::String(handle.to_string())),
        ("name", Value::Null),
        ("vendor", Value::Null),
        ("url", Value::Null),
        ("policy_url", Value::Null),
        ("state", Value::String("unknown".to_string())),
        ("offers_bounties", Value::Null),
        ("idv_required", Value::Null),
        ("paid_90d", Value::Null),
        ("scope", Value::Array(vec![])),
        ("payout", Value::Object(Map::new())),
        ("gate", Value::Object(Map::new())),
        ("policy", Value::Null),
        ("tags", Value::Array(vec![])),
    ];
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    for (k, v) in fields {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

pub fn parse_value(text: &str) -> Value {
    serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.to_string()))
}

pub fn parse_assignments(pairs: &[String]) -> Res<Value> {
    let mut result = Map::new();
    for pair in pairs {
        let Some(eq) = pair.find('=') else {
            return zb_err(format!("expected key=value: {}", mask_value_str(pair)));
        };
        let key = &pair[..eq];
        if key.is_empty() {
            return zb_err(format!("expected key=value: {}", mask_value_str(pair)));
        }
        result.insert(key.to_string(), parse_value(&pair[eq + 1..]));
    }
    Ok(Value::Object(result))
}

pub fn apply_assignments(record: &mut Value, assignments: &Value) -> Res<()> {
    if !record.is_object() {
        return zb_err("record must be a JSON object");
    }
    let Some(obj) = assignments.as_object() else {
        return Ok(());
    };
    for (key, value) in obj.iter() {
        let parts: Vec<&str> = key.split('.').collect();
        if parts.iter().any(|p| p.is_empty()) {
            return zb_err(format!("invalid key: {}", mask_value_str(key)));
        }
        apply_dotted(record, &parts, value.clone())?;
    }
    Ok(())
}

fn apply_dotted(current: &mut Value, parts: &[&str], value: Value) -> Res<()> {
    if !current.is_object() {
        *current = Value::Object(Map::new());
    }
    let obj = obj_mut(current)?;
    if parts.len() == 1 {
        obj.insert(parts[0].to_string(), value);
        return Ok(());
    }
    let child = obj
        .entry(parts[0].to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !child.is_object() {
        *child = Value::Object(Map::new());
    }
    apply_dotted(child, &parts[1..], value)
}

pub fn save_json(path: &Path, data: &Value) -> Res<()> {
    refuse_secrets(data)?;
    atomic_write(path, &json_dumps(data))
}

pub fn print_records(records: &[Value], as_json: bool, row: impl Fn(&Value) -> String) {
    if as_json {
        print_json(&Value::Array(records.to_vec()));
        return;
    }
    for record in records {
        println!("{}", row(record));
    }
}
