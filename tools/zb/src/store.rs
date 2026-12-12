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
pub const SCOPE_MAX_SEVERITIES: &[&str] =
    &["critical", "high", "informational", "low", "medium", "none"];
pub const FLAG_MAX_CHARS: usize = 160;
pub const FLAGS_MAX_TOTAL_CHARS: usize = 2000;
pub const SCAN_EXEMPT_KEYS: &[&str] = &["path", "sha256", "reason"];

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
        ("finding", "severity_type") => Some((is_opt_string, "a string or null")),
        ("finding", "cvss_vector") => Some((is_opt_string, "a string or null")),
        ("finding", "flags") => Some((is_list, "a list")),
        ("finding", "legacy") => Some((is_dict_or_null, "an object or null")),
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
            "severity_type",
            "cvss_vector",
            "flags",
            "legacy",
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

fn validate_finding_severity(obj: &Map<String, Value>) -> Res<()> {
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
                "finding: severity is set but severity_type is {} (expected severity null; score is derived from cvss_vector)",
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
    )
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
