use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

use crate::commands::program_ref_matches;
use crate::misc::load_config;
use crate::record_files::lock_records_of;
use crate::secrets::refuse_secrets;
use crate::store::*;
use crate::util::*;

pub const LANE_RECORD_VERSION: i64 = 1;
pub const LANE_STATES: &[&str] = &[
    "open",
    "claimed",
    "working",
    "parked",
    "blocked",
    "done",
    "cancelled",
];
pub const LANE_PRIORITIES: &[&str] = &["normal", "high", "low"];
pub const LANE_CLAIM_OUTCOMES: &[&str] = &["done", "parked", "blocked"];
pub const LANE_EVENT_ACTIONS: &[&str] = &[
    "open",
    "claim",
    "heartbeat",
    "expiring",
    "expire",
    "release",
    "done",
    "park",
    "block",
    "cancel",
    "materialize",
    "submit",
];
pub const LANE_DEFAULT_TTL_SECONDS: i64 = 7200;
pub const LANE_DEFAULT_HEARTBEAT_SECONDS: i64 = 300;
pub const LANE_DEFAULT_STALE_LOCK_SECONDS: i64 = 60;
pub const LANE_DEFAULT_WATCH_POLL_SECONDS: i64 = 2;
pub const LANE_EXPIRY_WINDOW_CAP_SECONDS: i64 = 900;
/// Upper bound for any lease: 30 days. Keeps chrono arithmetic in range and
/// turns absurd TTLs into a clean error instead of a panic.
pub const LANE_MAX_TTL_SECONDS: i64 = 30 * 24 * 60 * 60;
/// Focus is a short area slug shared across the board, never a sentence.
pub const LANE_FOCUS_MAX_CHARS: usize = 48;

// ---------------------------------------------------------------- settings

#[derive(Clone, Debug)]
pub struct LaneSettings {
    pub default_ttl_seconds: i64,
    pub heartbeat_seconds: i64,
    pub stale_lock_seconds: i64,
    pub watch_poll_seconds: i64,
}

pub fn lane_settings(config: &Value) -> Res<LaneSettings> {
    let mut settings = LaneSettings {
        default_ttl_seconds: LANE_DEFAULT_TTL_SECONDS,
        heartbeat_seconds: LANE_DEFAULT_HEARTBEAT_SECONDS,
        stale_lock_seconds: LANE_DEFAULT_STALE_LOCK_SECONDS,
        watch_poll_seconds: LANE_DEFAULT_WATCH_POLL_SECONDS,
    };
    let Some(lanes) = config.get("lanes") else {
        return Ok(settings);
    };
    if lanes.is_null() {
        return Ok(settings);
    }
    if !lanes.is_object() {
        return zb_err("config lanes must be an object");
    }
    let positive = |key: &str, default: i64| -> Res<i64> {
        match lanes.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(v) => match v.as_i64() {
                Some(n) if n > 0 => Ok(n),
                _ => zb_err(format!("lanes.{} must be a positive integer", key)),
            },
        }
    };
    settings.default_ttl_seconds = positive("default_ttl_seconds", settings.default_ttl_seconds)?;
    settings.heartbeat_seconds = positive("heartbeat_seconds", settings.heartbeat_seconds)?;
    settings.stale_lock_seconds = positive("stale_lock_seconds", settings.stale_lock_seconds)?;
    settings.watch_poll_seconds = positive("watch_poll_seconds", settings.watch_poll_seconds)?;
    if settings.default_ttl_seconds > LANE_MAX_TTL_SECONDS {
        return zb_err(format!(
            "lanes.default_ttl_seconds must be at most {} (30d)",
            LANE_MAX_TTL_SECONDS
        ));
    }
    Ok(settings)
}

pub fn load_lane_settings(store: &Store) -> Res<LaneSettings> {
    lane_settings(&load_config(store)?)
}

// ---------------------------------------------------------------- lane ids

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartRef {
    pub index: i64,
    pub total: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneId {
    pub hunt: String,
    pub kind: String,
    pub part: Option<PartRef>,
}

impl LaneId {
    pub fn base(hunt: &str, kind: &str) -> Self {
        LaneId {
            hunt: hunt.to_string(),
            kind: kind.to_string(),
            part: None,
        }
    }

    pub fn as_string(&self) -> String {
        match &self.part {
            Some(p) => format!("{}/{}#{}/{}", self.hunt, self.kind, p.index, p.total),
            None => format!("{}/{}", self.hunt, self.kind),
        }
    }

    /// File stem under lanes/<hunt>/: <kind> for a lane, <kind>-p<i>-<n> for a part.
    pub fn file_stem(&self) -> String {
        match &self.part {
            Some(p) => format!("{}-p{}-{}", self.kind, p.index, p.total),
            None => self.kind.clone(),
        }
    }

    /// The parent lane id of a part lane.
    pub fn parent_id(&self) -> Option<LaneId> {
        self.part.as_ref()?;
        Some(LaneId::base(&self.hunt, &self.kind))
    }
}

/// Kind is an open token: [a-z0-9-]+, so it can never be a path separator,
/// a "." or ".." segment, or an absolute path.
pub fn check_lane_kind(kind: &str) -> Res<String> {
    let trimmed = kind.trim();
    let ok = !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok {
        return zb_err(format!(
            "invalid lane kind: {} (allowed: lowercase letters, digits, '-')",
            mask_value_str(kind)
        ));
    }
    // <kind>-p<i>-<n> is the part lane file name, so a kind ending that way
    // would collide with a split lane's record.
    if let Some((_, suffix)) = trimmed.rsplit_once("-p") {
        let numbers: Vec<&str> = suffix.split('-').collect();
        if numbers.len() == 2 && numbers.iter().all(|n| n.parse::<i64>().is_ok()) {
            return zb_err(format!(
                "invalid lane kind: {} ('-p<index>-<total>' is reserved for part lanes)",
                mask_value_str(kind)
            ));
        }
    }
    Ok(trimmed.to_string())
}

fn parse_part_number(text: &str, value: &str) -> Res<i64> {
    text.parse::<i64>().map_err(|_| {
        format!(
            "invalid lane id: {} (part index and total must be integers)",
            mask_value_str(value)
        )
    })
}

pub fn parse_lane_id(value: &str) -> Res<LaneId> {
    let parts: Vec<&str> = value.split('/').collect();
    if parts.iter().any(|p| p.is_empty()) || !(parts.len() == 2 || parts.len() == 3) {
        return zb_err(format!(
            "invalid lane id: {} (expected <hunt-ref>/<kind> or <hunt-ref>/<kind>#<index>/<total>)",
            mask_value_str(value)
        ));
    }
    let hunt = check_hunt_ref(parts[0])
        .map_err(|e| format!("invalid lane id: {}: {}", mask_value_str(value), e))?;
    if parts.len() == 2 {
        return Ok(LaneId {
            hunt,
            kind: check_lane_kind(parts[1])?,
            part: None,
        });
    }
    let (kind, index) = parts[1].split_once('#').ok_or_else(|| {
        format!(
            "invalid lane id: {} (expected <hunt-ref>/<kind>#<index>/<total>)",
            mask_value_str(value)
        )
    })?;
    let kind = check_lane_kind(kind)?;
    let index = parse_part_number(index, value)?;
    let total = parse_part_number(parts[2], value)?;
    if total < 1 || index < 1 || index > total {
        return zb_err(format!(
            "invalid lane id: {} (part must satisfy 1 <= index <= total)",
            mask_value_str(value)
        ));
    }
    Ok(LaneId {
        hunt,
        kind,
        part: Some(PartRef { index, total }),
    })
}

/// Resolve a hunt reference to the hunt directory name lanes are stored
/// under. Missing hunts fall back to the literal reference unless the caller
/// requires the hunt to exist.
pub fn resolve_hunt_component(store: &Store, reference: &str, must_exist: bool) -> Res<String> {
    let literal = check_hunt_ref(reference)?;
    let candidates = store.hunt_candidates(&literal)?;
    if candidates.len() > 1 {
        store.resolve_hunt(&literal)?;
    }
    if let Some(path) = candidates.first() {
        if let Some(name) = path.parent().and_then(|d| d.file_name()) {
            return Ok(name.to_string_lossy().to_string());
        }
    }
    if must_exist {
        return zb_err(format!("hunt not found: {}", name_text_str(&literal)));
    }
    Ok(literal)
}

fn canonical_lane_id(store: &Store, value: &str) -> Res<LaneId> {
    let id = parse_lane_id(value)?;
    Ok(LaneId {
        hunt: resolve_hunt_component(store, &id.hunt, false)?,
        kind: id.kind,
        part: id.part,
    })
}

// ---------------------------------------------------------------- board fields

fn focus_is_normalized(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => {}
        _ => return false,
    }
    value.len() <= LANE_FOCUS_MAX_CHARS
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Focus is written normalised: trimmed, lowercased, then validated. It is
/// one shared field per lane (poster intent, claimer intent, holder update),
/// never a sentence - those belong in the title or a note.
pub fn normalize_focus(value: &str) -> Res<String> {
    let focus = value.trim().to_lowercase();
    if !focus_is_normalized(&focus) {
        return zb_err(format!(
            "invalid focus: {} (allowed: [a-z0-9][a-z0-9-]*, max {} chars)",
            mask_value_str(value.trim()),
            LANE_FOCUS_MAX_CHARS
        ));
    }
    Ok(focus)
}

/// Filters normalise the same way but leniently: a filter that no stored
/// focus could match simply matches nothing.
fn normalize_focus_filter(value: &str) -> String {
    value.trim().to_lowercase()
}

/// Text written into board fields goes through the same secret-refusal check
/// as the event path, before anything is stored.
fn refuse_board_text(field: &str, text: &str) -> Res<()> {
    refuse_secrets(&make_obj(vec![(field, Value::String(text.to_string()))]))
}

/// A title is a single trimmed line; blank means no title.
pub fn normalize_title(value: &str) -> Res<Option<String>> {
    let title = value.trim();
    if title.is_empty() {
        return Ok(None);
    }
    if title.chars().any(|c| c.is_control()) {
        return zb_err("--title must be a single line (sentences belong in notes)");
    }
    refuse_board_text("title", title)?;
    Ok(Some(title.to_string()))
}

// ---------------------------------------------------------------- storage

pub fn lanes_root(store: &Store) -> PathBuf {
    store.root.join("lanes")
}

pub fn lane_events_path(store: &Store) -> PathBuf {
    lanes_root(store).join("events.jsonl")
}

pub fn lane_record_path(store: &Store, id: &LaneId) -> Res<PathBuf> {
    let hunt = check_hunt_ref(&id.hunt)?;
    check_lane_kind(&id.kind)?;
    if let Some(part) = &id.part {
        if part.total < 1 || part.index < 1 || part.index > part.total {
            return zb_err(format!(
                "invalid lane id: {} (part must satisfy 1 <= index <= total)",
                mask_value_str(&id.as_string())
            ));
        }
    }
    let root = lanes_root(store);
    let path = root.join(&hunt).join(format!("{}.json", id.file_stem()));
    if !is_relative_to(&path, &root) {
        return zb_err(format!(
            "lane path escapes the store: {}",
            mask_value_str(&id.as_string())
        ));
    }
    Ok(path)
}

pub fn lane_lock_path(store: &Store, id: &LaneId) -> Res<PathBuf> {
    Ok(lane_record_path(store, id)?.with_extension("lock"))
}

/// The lane's own artifact directory in the store, next to its record file:
/// `lanes/<hunt>/<kind>/` for the record `lanes/<hunt>/<kind>.json`. Both
/// components are validated by lane_record_path, so the dir stays under the
/// lanes root.
fn lane_dir(store: &Store, id: &LaneId) -> Res<PathBuf> {
    Ok(lane_record_path(store, id)?.with_extension(""))
}

fn lock_lane(store: &Store, id: &LaneId, settings: &LaneSettings) -> Res<FileLock> {
    acquire_file_lock(
        &lane_lock_path(store, id)?,
        "lane lock",
        settings.stale_lock_seconds as u64,
    )
}

pub fn load_lane_record(store: &Store, id: &LaneId) -> Res<(PathBuf, Value)> {
    let path = lane_record_path(store, id)?;
    if !path.is_file() {
        return zb_err(format!(
            "lane not found: {}",
            mask_value_str(&id.as_string())
        ));
    }
    let value = read_json(&path)?;
    validate_lane_record(&value)
        .map_err(|e| format!("{}: malformed lane record: {}", path.display(), e))?;
    Ok((path, value))
}

/// Every well-formed lane record plus the malformed files, named. A missing
/// lanes directory is an empty store.
pub fn lane_records(store: &Store) -> (Vec<(PathBuf, Value)>, Vec<String>) {
    let root = lanes_root(store);
    let mut records: Vec<(PathBuf, Value)> = vec![];
    let mut malformed: Vec<String> = vec![];
    if !root.is_dir() {
        return (records, malformed);
    }
    for path in glob_rel(&root, "*/*.json") {
        if !path.is_file() {
            continue;
        }
        match read_json(&path) {
            Ok(value) => match validate_lane_record(&value) {
                Ok(()) => records.push((path, value)),
                Err(e) => {
                    malformed.push(format!("{}: malformed lane record: {}", path.display(), e))
                }
            },
            Err(e) => malformed.push(e),
        }
    }
    records.sort_by(|a, b| a.0.cmp(&b.0));
    malformed.sort();
    (records, malformed)
}

/// Part lanes whose `parent` is the given lane.
pub fn lane_parts_of(store: &Store, parent: &LaneId) -> Res<Vec<(PathBuf, Value)>> {
    let parent_text = parent.as_string();
    let (records, _) = lane_records(store);
    Ok(records
        .into_iter()
        .filter(|(_, record)| get_str(record, "parent").as_deref() == Some(parent_text.as_str()))
        .collect())
}

fn parts_summary(parts: &[(PathBuf, Value)]) -> (i64, i64) {
    let done = parts
        .iter()
        .filter(|(_, record)| get_str(record, "state").as_deref() == Some("done"))
        .count();
    (done as i64, parts.len() as i64)
}

// ---------------------------------------------------------------- time

fn now_utc() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}

fn lease_deadline(now: chrono::DateTime<chrono::Utc>, ttl_seconds: i64) -> Res<String> {
    let ttl = chrono::Duration::try_seconds(ttl_seconds)
        .ok_or_else(|| format!("ttl is too large: {}", ttl_seconds))?;
    let lease = now
        .checked_add_signed(ttl)
        .ok_or_else(|| format!("ttl is too large: {}", ttl_seconds))?;
    Ok(fmt_ts(&lease))
}

pub fn claim_lease_until(claim: &Value) -> Option<chrono::DateTime<chrono::Utc>> {
    get_str(claim, "lease_until").and_then(|s| parse_ts(&s).ok())
}

pub fn claim_expired(claim: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    match claim_lease_until(claim) {
        Some(lease) => lease <= now,
        None => true,
    }
}

pub fn expiry_window(ttl_seconds: i64) -> i64 {
    (ttl_seconds / 4).min(LANE_EXPIRY_WINDOW_CAP_SECONDS).max(0)
}

/// expires_in_seconds and expiring for a claimed lane.
pub fn expiry_fields(record: &Value, now: chrono::DateTime<chrono::Utc>) -> Option<(i64, bool)> {
    let claim = record.get("claim").filter(|c| !c.is_null())?;
    let lease = claim_lease_until(claim)?;
    let expires_in = (lease - now).num_seconds();
    let ttl = claim
        .get("ttl_seconds")
        .and_then(|v| v.as_i64())
        .unwrap_or(LANE_DEFAULT_TTL_SECONDS);
    Some((expires_in, expires_in <= expiry_window(ttl)))
}

fn with_expiry(record: &Value, now: chrono::DateTime<chrono::Utc>) -> Value {
    let mut out = record.clone();
    if let Some((expires_in, expiring)) = expiry_fields(record, now) {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("expires_in_seconds".to_string(), Value::from(expires_in));
            obj.insert("expiring".to_string(), Value::Bool(expiring));
        }
    }
    out
}

fn parse_duration(text: &str, label: &str) -> Res<i64> {
    let t = text.trim();
    if t.is_empty() {
        return zb_err(format!("invalid {}: '' (use e.g. 2h, 30m, 90s)", label));
    }
    let (number, multiplier) = match t.chars().last().unwrap() {
        's' => (&t[..t.len() - 1], 1),
        'm' => (&t[..t.len() - 1], 60),
        'h' => (&t[..t.len() - 1], 3600),
        'd' => (&t[..t.len() - 1], 86400),
        c if c.is_ascii_digit() => (t, 1),
        _ => {
            return zb_err(format!(
                "invalid {}: {} (use e.g. 2h, 30m, 90s)",
                label,
                mask_value_str(t)
            ))
        }
    };
    let n: i64 = number.parse().map_err(|_| {
        format!(
            "invalid {}: {} (use e.g. 2h, 30m, 90s)",
            label,
            mask_value_str(t)
        )
    })?;
    if n <= 0 {
        return zb_err(format!("{} must be positive", label));
    }
    n.checked_mul(multiplier)
        .filter(|v| *v > 0)
        .ok_or_else(|| format!("{} is too large", label))
}

/// "2h", "30m", "90s", "1d" or plain seconds.
pub fn parse_ttl(text: &str) -> Res<i64> {
    let ttl = parse_duration(text, "ttl")?;
    if ttl > LANE_MAX_TTL_SECONDS {
        return zb_err(format!(
            "ttl is too large: {} (max {}s = 30d)",
            mask_value_str(text.trim()),
            LANE_MAX_TTL_SECONDS
        ));
    }
    Ok(ttl)
}

/// The same units for stats windows, without the lease cap.
pub fn parse_since(text: &str) -> Res<i64> {
    parse_duration(text, "--since")
}

// ---------------------------------------------------------------- record

fn new_lane_record(
    id: &LaneId,
    priority: &str,
    source_event: Option<Value>,
    requires: Vec<String>,
    part: Option<Value>,
) -> Value {
    make_obj(vec![
        ("version", Value::from(LANE_RECORD_VERSION)),
        ("lane", Value::String(id.as_string())),
        ("hunt", Value::String(id.hunt.clone())),
        ("kind", Value::String(id.kind.clone())),
        ("part", part.unwrap_or(Value::Null)),
        ("parent", Value::Null),
        ("state", Value::String("open".to_string())),
        ("priority", Value::String(priority.to_string())),
        ("created_at", Value::String(utc_now())),
        ("source_event", source_event.unwrap_or(Value::Null)),
        (
            "requires",
            Value::Array(requires.into_iter().map(Value::String).collect()),
        ),
        ("claim", Value::Null),
        ("progress", Value::Null),
        ("inputs", Value::Array(vec![])),
        ("outputs", Value::Array(vec![])),
        ("result", Value::Null),
        ("focus", Value::Null),
        ("title", Value::Null),
        ("handoff", Value::Null),
    ])
}

fn require_timestamp(value: &Value, what: &str) -> Res<()> {
    match value.as_str() {
        Some(s) if parse_ts(s).is_ok() => Ok(()),
        _ => zb_err(format!("{} must be an ISO8601 timestamp", what)),
    }
}

fn require_opt_string(obj: &Map<String, Value>, key: &str, what: &str) -> Res<()> {
    match obj.get(key) {
        None | Some(Value::Null) | Some(Value::String(_)) => Ok(()),
        Some(_) => zb_err(format!("{}.{} must be a string or null", what, key)),
    }
}

fn validate_lane_claim(claim: &Value) -> Res<()> {
    let Some(obj) = claim.as_object() else {
        return zb_err("claim must be an object or null");
    };
    for key in ["agent", "machine", "nonce"] {
        match obj.get(key).and_then(|v| v.as_str()) {
            Some(s) if !s.is_empty() => {}
            _ => return zb_err(format!("claim.{} must be a non-empty string", key)),
        }
    }
    for key in ["claimed_at", "heartbeat_at", "lease_until"] {
        let value = obj
            .get(key)
            .ok_or_else(|| format!("claim.{} is required", key))?;
        require_timestamp(value, &format!("claim.{}", key))?;
    }
    match obj.get("attempt").and_then(|v| v.as_i64()) {
        Some(n) if n >= 1 => {}
        _ => return zb_err("claim.attempt must be an integer >= 1"),
    }
    match obj.get("ttl_seconds").and_then(|v| v.as_i64()) {
        Some(n) if n > 0 => {}
        _ => return zb_err("claim.ttl_seconds must be a positive integer"),
    }
    for key in ["session", "user"] {
        require_opt_string(obj, key, "claim")?;
    }
    Ok(())
}

fn validate_lane_handoff(handoff: &Value) -> Res<()> {
    let Some(obj) = handoff.as_object() else {
        return zb_err("handoff must be an object or null");
    };
    match obj.get("note").and_then(|v| v.as_str()) {
        Some(s) if !s.trim().is_empty() => {}
        _ => return zb_err("handoff.note must be a non-empty string"),
    }
    match obj.get("by").and_then(|v| v.as_str()) {
        Some(s) if !s.trim().is_empty() => {}
        _ => return zb_err("handoff.by must be a non-empty string"),
    }
    let at = obj
        .get("at")
        .ok_or_else(|| "handoff.at is required".to_string())?;
    require_timestamp(at, "handoff.at")?;
    for key in obj.keys() {
        if !["note", "by", "at"].contains(&key.as_str()) {
            return zb_err(format!("handoff: unknown key {}", mask_value_str(key)));
        }
    }
    Ok(())
}

pub fn validate_lane_record(record: &Value) -> Res<()> {
    let Some(obj) = record.as_object() else {
        return zb_err("lane record must be a JSON object");
    };
    match obj.get("version").and_then(|v| v.as_i64()) {
        Some(LANE_RECORD_VERSION) => {}
        _ => return zb_err("version must be 1"),
    }
    let lane = match obj.get("lane").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return zb_err("lane must be a string"),
    };
    let id = parse_lane_id(&lane)?;
    if get_str(record, "hunt").as_deref() != Some(id.hunt.as_str()) {
        return zb_err("hunt must match the lane id");
    }
    if get_str(record, "kind").as_deref() != Some(id.kind.as_str()) {
        return zb_err("kind must match the lane id");
    }
    let state = match obj.get("state").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return zb_err("state must be a string"),
    };
    if !LANE_STATES.contains(&state.as_str()) {
        return zb_err(format!(
            "invalid state: {} (allowed: {})",
            mask_value_str(&state),
            LANE_STATES.join(", ")
        ));
    }
    let priority = get_str(record, "priority").unwrap_or_else(|| "normal".to_string());
    if !LANE_PRIORITIES.contains(&priority.as_str()) {
        return zb_err(format!(
            "invalid priority: {} (allowed: {})",
            mask_value_str(&priority),
            LANE_PRIORITIES.join(", ")
        ));
    }
    let created = obj
        .get("created_at")
        .ok_or_else(|| "created_at is required".to_string())?;
    require_timestamp(created, "created_at")?;
    let record_part = match obj.get("part") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let Some(part) = v.as_object() else {
                return zb_err("part must be an object or null");
            };
            let index = part.get("index").and_then(|v| v.as_i64());
            let total = part.get("total").and_then(|v| v.as_i64());
            match (index, total) {
                (Some(i), Some(n)) if i >= 1 && n >= 1 && i <= n => {
                    Some(PartRef { index: i, total: n })
                }
                _ => return zb_err("part must be {index, total} with 1 <= index <= total"),
            }
        }
    };
    if record_part != id.part {
        return zb_err("part must match the lane id");
    }
    let parent = match obj.get("parent") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str() {
            Some(s) => Some(parse_lane_id(s)?),
            None => return zb_err("parent must be a lane id or null"),
        },
    };
    if id.part.is_some() {
        let base = id.parent_id().unwrap_or_else(|| id.clone());
        match &parent {
            Some(p) if p == &base => {}
            Some(_) => return zb_err("parent must be the lane id without its part"),
            None => return zb_err("a part lane requires a parent lane id"),
        }
    }
    if let Some(source) = obj.get("source_event") {
        if !source.is_null() {
            let Some(se) = source.as_object() else {
                return zb_err("source_event must be an object or null");
            };
            match se.get("event").and_then(|v| v.as_str()) {
                Some(s) if !s.is_empty() => {}
                _ => return zb_err("source_event.event must be a non-empty string"),
            }
            for key in ["finding", "ts"] {
                if let Some(v) = se.get(key) {
                    if key == "ts" && !v.is_null() {
                        require_timestamp(v, "source_event.ts")?;
                    } else if !v.is_null() && !v.is_string() {
                        return zb_err(format!("source_event.{} must be a string or null", key));
                    }
                }
            }
            for key in se.keys() {
                if !["event", "finding", "ts"].contains(&key.as_str()) {
                    return zb_err(format!("source_event: unknown key {}", mask_value_str(key)));
                }
            }
        }
    }
    if let Some(requires) = obj.get("requires") {
        let Some(items) = requires.as_array() else {
            return zb_err("requires must be an array of lane ids");
        };
        for item in items {
            match item.as_str() {
                Some(s) => {
                    parse_lane_id(s)?;
                }
                None => return zb_err("requires must be an array of lane ids"),
            }
        }
    }
    if let Some(claim) = obj.get("claim") {
        if !claim.is_null() {
            validate_lane_claim(claim)?;
        }
    }
    if let Some(progress) = obj.get("progress") {
        if !progress.is_null() {
            let Some(p) = progress.as_object() else {
                return zb_err("progress must be an object or null");
            };
            for key in ["phase", "note"] {
                require_opt_string(p, key, "progress")?;
            }
            if let Some(percent) = p.get("percent") {
                match percent {
                    Value::Null => {}
                    Value::Number(n)
                        if n.as_i64().map(|v| (0..=100).contains(&v)).unwrap_or(false) => {}
                    _ => return zb_err("progress.percent must be an integer 0-100 or null"),
                }
            }
            if let Some(at) = p.get("updated_at") {
                if !at.is_null() {
                    require_timestamp(at, "progress.updated_at")?;
                }
            }
        }
    }
    for key in ["inputs", "outputs"] {
        match obj.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::Array(_)) => {}
            Some(_) => return zb_err(format!("{} must be an array", key)),
        }
    }
    if let Some(result) = obj.get("result") {
        if !result.is_null() {
            let Some(r) = result.as_object() else {
                return zb_err("result must be an object or null");
            };
            match r.get("outcome").and_then(|v| v.as_str()) {
                Some(o) if LANE_CLAIM_OUTCOMES.contains(&o) => {}
                _ => {
                    return zb_err(format!(
                        "result.outcome must be one of {}",
                        LANE_CLAIM_OUTCOMES.join(", ")
                    ))
                }
            }
            for key in ["note", "by"] {
                require_opt_string(r, key, "result")?;
            }
            if let Some(at) = r.get("at") {
                if !at.is_null() {
                    require_timestamp(at, "result.at")?;
                }
            }
        }
    }
    if let Some(focus) = obj.get("focus") {
        match focus {
            Value::Null => {}
            Value::String(s) if focus_is_normalized(s) => {}
            Value::String(_) => {
                return zb_err(format!(
                    "focus must be normalised: [a-z0-9][a-z0-9-]*, max {} chars",
                    LANE_FOCUS_MAX_CHARS
                ))
            }
            _ => return zb_err("focus must be a string or null"),
        }
    }
    if let Some(title) = obj.get("title") {
        match title {
            Value::Null => {}
            Value::String(s) => {
                if s.trim().is_empty() || s != s.trim() || s.chars().any(|c| c.is_control()) {
                    return zb_err("title must be a non-empty single line string or null");
                }
            }
            _ => return zb_err("title must be a string or null"),
        }
    }
    if let Some(handoff) = obj.get("handoff") {
        if !handoff.is_null() {
            validate_lane_handoff(handoff)?;
        }
    }
    Ok(())
}

pub fn claim_eligible(record: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    let state = get_str(record, "state").unwrap_or_default();
    match record.get("claim").filter(|c| !c.is_null()) {
        Some(claim) => !matches!(state.as_str(), "done" | "cancelled") && claim_expired(claim, now),
        None => matches!(state.as_str(), "open" | "parked"),
    }
}

// ---------------------------------------------------------------- events

fn append_lane_event(
    store: &Store,
    id: &LaneId,
    action: &str,
    agent: Option<&str>,
    machine: Option<&str>,
    nonce: Option<&str>,
    attempt: Option<i64>,
    data: Value,
) -> Res<()> {
    let opt = |v: Option<&str>| {
        v.map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null)
    };
    let event = make_obj(vec![
        ("ts", Value::String(utc_now())),
        ("lane", Value::String(id.as_string())),
        ("hunt", Value::String(id.hunt.clone())),
        ("kind", Value::String(id.kind.clone())),
        ("action", Value::String(action.to_string())),
        ("agent", opt(agent)),
        ("machine", opt(machine)),
        ("nonce", opt(nonce)),
        ("attempt", attempt.map(Value::from).unwrap_or(Value::Null)),
        ("data", data),
    ]);
    refuse_secrets(&event)?;
    append_jsonl(&lane_events_path(store), &event)
}

/// Highest attempt ever recorded for a lane, from the append-only event
/// log. A released claim is cleared from the record, so the log is what
/// keeps attempts strictly increasing across releases.
fn last_claim_attempt(store: &Store, id: &LaneId) -> Res<i64> {
    let path = lane_events_path(store);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return zb_err(os_error_text(&e)),
    };
    let lane = id.as_string();
    let mut highest = 0;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if get_str(&value, "action").as_deref() == Some("claim")
            && get_str(&value, "lane").as_deref() == Some(lane.as_str())
        {
            if let Some(attempt) = value.get("attempt").and_then(|v| v.as_i64()) {
                highest = highest.max(attempt);
            }
        }
    }
    Ok(highest)
}

/// Poll-driven claim-expiry producer for the addressed agent channel
/// (#224): scan every live lane claim and enqueue exactly one
/// `claim_expiring` agent event per warning window - the claim identity
/// (lane, nonce, attempt) plus the lease deadline it warns about - once
/// `lease_until - now` enters `min(ttl/4, 900)s`. The agent_events dedupe
/// index makes the scan idempotent, so a restarted server needs no
/// background task: the lane files and the event table are the whole state.
/// Returns how many events were newly enqueued.
pub fn enqueue_claim_expiry_events(store: &Store) -> Res<usize> {
    let now = now_utc();
    let (records, malformed) = lane_records(store);
    for bad in &malformed {
        eprintln!("zb agent events: {}", bad);
    }
    let mut enqueued = 0;
    for (_, record) in records {
        let Some(claim) = live_claim(&record, now) else {
            continue;
        };
        let Some(lease) = claim_lease_until(claim) else {
            continue;
        };
        let expires_in = (lease - now).num_seconds();
        let ttl = claim
            .get("ttl_seconds")
            .and_then(|v| v.as_i64())
            .unwrap_or(LANE_DEFAULT_TTL_SECONDS);
        let window = expiry_window(ttl);
        if expires_in > window {
            continue;
        }
        let agent = get_str(claim, "agent").unwrap_or_default();
        if agent.trim().is_empty() {
            continue;
        }
        let lane = get_str(&record, "lane").unwrap_or_default();
        let nonce = get_str(claim, "nonce").unwrap_or_default();
        let attempt = claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
        let lease_text = fmt_ts(&lease);
        let dedupe = format!(
            "claim_expiring:{}:{}:{}:{}",
            lane, nonce, attempt, lease_text
        );
        let payload = make_obj(vec![
            ("lane", Value::String(lane)),
            ("hunt", record.get("hunt").cloned().unwrap_or(Value::Null)),
            ("kind", record.get("kind").cloned().unwrap_or(Value::Null)),
            ("agent", Value::String(agent.clone())),
            (
                "machine",
                claim.get("machine").cloned().unwrap_or(Value::Null),
            ),
            ("nonce", Value::String(nonce)),
            ("attempt", Value::from(attempt)),
            ("lease_until", Value::String(lease_text)),
            ("expires_in_seconds", Value::from(expires_in)),
            ("warning_window_seconds", Value::from(window)),
        ]);
        if store
            .agent_event_append(&agent, "claim_expiring", &payload, Some(&dedupe))?
            .is_some()
        {
            enqueued += 1;
        }
    }
    Ok(enqueued)
}

fn expiring_event_exists(store: &Store, id: &LaneId, attempt: i64) -> Res<bool> {
    let path = lane_events_path(store);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return zb_err(os_error_text(&e)),
    };
    let lane = id.as_string();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if get_str(&value, "action").as_deref() == Some("expiring")
            && get_str(&value, "lane").as_deref() == Some(lane.as_str())
            && value.get("attempt").and_then(|v| v.as_i64()) == Some(attempt)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------- open

pub struct OpenOpts {
    pub hunt: String,
    pub kind: String,
    pub focus: Option<String>,
    pub title: Option<String>,
    pub parts: Option<i64>,
    pub source_event: Option<String>,
    pub priority: Option<String>,
    pub requires: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

fn parse_source_event(text: Option<String>) -> Res<Option<Value>> {
    let Some(raw) = text else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return zb_err("--source-event must not be empty");
    }
    if !trimmed.starts_with('{') {
        return Ok(Some(make_obj(vec![(
            "event",
            Value::String(trimmed.to_string()),
        )])));
    }
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("--source-event is not valid JSON: {}", e))?;
    let Some(obj) = value.as_object() else {
        return zb_err("--source-event JSON must be an object");
    };
    let event = match obj.get("event").and_then(|v| v.as_str()) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => return zb_err("--source-event needs an \"event\" string"),
    };
    let mut out = Map::new();
    out.insert("event".to_string(), Value::String(event));
    if let Some(finding) = obj.get("finding") {
        if !finding.is_null() {
            let Some(s) = finding.as_str() else {
                return zb_err("--source-event finding must be a string");
            };
            out.insert("finding".to_string(), Value::String(s.to_string()));
        }
    }
    if let Some(ts) = obj.get("ts") {
        if !ts.is_null() {
            require_timestamp(ts, "source_event.ts")?;
            out.insert("ts".to_string(), ts.clone());
        }
    }
    for key in obj.keys() {
        if !["event", "finding", "ts"].contains(&key.as_str()) {
            return zb_err(format!(
                "--source-event: unknown key {}",
                mask_value_str(key)
            ));
        }
    }
    Ok(Some(Value::Object(out)))
}

// ---------------------------------------------------------------- manifests

/// A manifest path is store-relative: no absolute paths, no '.' or '..'
/// components, so joining it to a root can never leave that root.
pub fn check_store_relative_path(value: &str) -> Res<String> {
    let text = value.trim();
    if text.is_empty() {
        return zb_err("path must not be empty");
    }
    let path = Path::new(text);
    if path.is_absolute() {
        return zb_err(format!(
            "path must be store-relative: {}",
            mask_value_str(text)
        ));
    }
    for component in path.components() {
        match component {
            std::path::Component::Normal(_) => {}
            _ => {
                return zb_err(format!(
                    "path must be store-relative without '.' or '..': {}",
                    mask_value_str(text)
                ))
            }
        }
    }
    Ok(text.to_string())
}

fn store_rooted(store: &Store, rel: &str) -> Res<PathBuf> {
    let rel = check_store_relative_path(rel)?;
    let full = store.root.join(&rel);
    if !is_relative_to(&full, &store.root) {
        return zb_err(format!("path escapes the store: {}", mask_value_str(&rel)));
    }
    Ok(full)
}

fn require_within(path: &Path, base: &Path, label: &str) -> Res<()> {
    let canon = path
        .canonicalize()
        .map_err(|e| format!("{} {}: {}", label, path.display(), os_error_text(&e)))?;
    let base = base
        .canonicalize()
        .map_err(|e| format!("{} {}: {}", label, base.display(), os_error_text(&e)))?;
    if !is_relative_to(&canon, &base) {
        return zb_err(format!(
            "{} escapes {}: {}",
            label,
            base.display(),
            path.display()
        ));
    }
    Ok(())
}

/// Canonical form of the deepest existing ancestor of a path, without
/// creating anything.
fn existing_ancestor(path: &Path) -> Res<PathBuf> {
    let mut current = path;
    while !current.exists() {
        current = current
            .parent()
            .ok_or_else(|| format!("no existing ancestor for {}", path.display()))?;
    }
    current
        .canonicalize()
        .map_err(|e| format!("{}: {}", current.display(), os_error_text(&e)))
}

/// Create a path's parent only after proving the intended location is inside
/// the canonical base. A symlinked ancestor that points elsewhere is refused
/// before any directory is created; the parent is checked again afterwards.
fn ensure_parent_within(path: &Path, base: &Path, label: &str) -> Res<()> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent: {}", label, path.display()))?;
    if !is_relative_to(&existing_ancestor(parent)?, base) {
        return zb_err(format!(
            "{} escapes {}: {}",
            label,
            base.display(),
            path.display()
        ));
    }
    ensure_parent(path)?;
    let created = parent
        .canonicalize()
        .map_err(|e| format!("{} {}: {}", label, parent.display(), os_error_text(&e)))?;
    if !is_relative_to(&created, base) {
        return zb_err(format!(
            "{} escapes {}: {}",
            label,
            base.display(),
            path.display()
        ));
    }
    Ok(())
}

fn manifest_entries(record: &Value, key: &str) -> Res<Vec<Value>> {
    match record.get(key) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(_) => zb_err(format!("{} must be an array", key)),
    }
}

fn manifest_entry_path(entry: &Value, key: &str) -> Res<String> {
    let Some(obj) = entry.as_object() else {
        return zb_err(format!("{} entries must be objects", key));
    };
    let Some(path) = obj.get("path").and_then(|v| v.as_str()) else {
        return zb_err(format!("{} entries need a path", key));
    };
    check_store_relative_path(path)
}

fn manifest_entry_hash(entry: &Value) -> Option<String> {
    get_str(entry, "sha256")
}

fn hash_store_file(store: &Store, rel: &str) -> Res<Value> {
    let full = store_rooted(store, rel)?;
    let md =
        std::fs::metadata(&full).map_err(|e| format!("input {}: {}", rel, os_error_text(&e)))?;
    if !md.is_file() {
        return zb_err(format!("input is not a file: {}", rel));
    }
    require_within(&full, &store.root, "input")?;
    let data = std::fs::read(&full).map_err(|e| format!("input {}: {}", rel, os_error_text(&e)))?;
    Ok(make_obj(vec![
        ("path", Value::String(rel.to_string())),
        ("sha256", Value::String(sha256_hex(&data))),
        ("bytes", Value::from(data.len() as i64)),
    ]))
}

fn output_entry(rel: &str) -> Value {
    make_obj(vec![
        ("path", Value::String(rel.to_string())),
        ("sha256", Value::Null),
        ("bytes", Value::Null),
    ])
}

pub const LANE_MAX_PARTS: i64 = 1000;

/// Create one lane, or a parent plus N part lanes with --parts N. Part lanes
/// share the parent id as `parent` and carry `part {index,total}`; each is a
/// separate record with its own lock, so parts claim independently.
pub fn cmd_lane_open(store: &Store, opts: OpenOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let hunt = resolve_hunt_component(store, &opts.hunt, true)?;
    let kind = check_lane_kind(&opts.kind)?;
    let base = LaneId::base(&hunt, &kind);
    let priority = opts.priority.unwrap_or_else(|| "normal".to_string());
    if !LANE_PRIORITIES.contains(&priority.as_str()) {
        return zb_err(format!(
            "invalid lane priority: {} (allowed: {})",
            mask_value_str(&priority),
            LANE_PRIORITIES.join(", ")
        ));
    }
    let parts = match opts.parts {
        None | Some(1) => 1,
        Some(n) if n > 0 && n <= LANE_MAX_PARTS => n,
        Some(n) if n > LANE_MAX_PARTS => {
            return zb_err(format!(
                "lane open --parts {} is too large (max {})",
                n, LANE_MAX_PARTS
            ))
        }
        Some(_) => return zb_err("lane open --parts must be a positive integer"),
    };
    let focus = match &opts.focus {
        Some(f) => Some(normalize_focus(f)?),
        None => None,
    };
    let title = match &opts.title {
        Some(t) => normalize_title(t)?,
        None => None,
    };
    let source_event = parse_source_event(opts.source_event)?;
    let mut requires: Vec<String> = vec![];
    for reference in opts.requires {
        // Canonicalize to the hunt directory so lane1/poc and <dir>/poc name
        // the same lane.
        let canonical = canonical_lane_id(store, &reference)?.as_string();
        if !requires.contains(&canonical) {
            requires.push(canonical);
        }
    }
    let mut inputs: Vec<Value> = vec![];
    for path in opts.inputs {
        let rel = check_store_relative_path(&path)?;
        if inputs
            .iter()
            .any(|e| get_str(e, "path").as_deref() == Some(rel.as_str()))
        {
            continue;
        }
        inputs.push(hash_store_file(store, &rel)?);
    }
    let mut outputs: Vec<Value> = vec![];
    for path in opts.outputs {
        let rel = check_store_relative_path(&path)?;
        if outputs
            .iter()
            .any(|e| get_str(e, "path").as_deref() == Some(rel.as_str()))
        {
            continue;
        }
        outputs.push(output_entry(&rel));
    }
    let ids: Vec<LaneId> = if parts == 1 {
        vec![base.clone()]
    } else {
        let mut ids = vec![base.clone()];
        for index in 1..=parts {
            ids.push(LaneId {
                hunt: hunt.clone(),
                kind: kind.clone(),
                part: Some(PartRef {
                    index,
                    total: parts,
                }),
            });
        }
        ids
    };
    // The parent lock serializes every creation under this kind, so two opens
    // cannot both pass the existence check.
    let _lock = lock_lane(store, &base, &settings)?;
    for id in &ids {
        if lane_record_path(store, id)?.exists() {
            return zb_err(format!("lane already exists: {}", id.as_string()));
        }
    }
    let mut paths = vec![];
    for id in &ids {
        let part = id.part.as_ref().map(|p| {
            make_obj(vec![
                ("index", Value::from(p.index)),
                ("total", Value::from(p.total)),
            ])
        });
        let mut record =
            new_lane_record(id, &priority, source_event.clone(), requires.clone(), part);
        obj_mut(&mut record)?.insert(
            "parent".to_string(),
            id.parent_id()
                .map(|p| Value::String(p.as_string()))
                .unwrap_or(Value::Null),
        );
        if let Some(focus) = &focus {
            obj_mut(&mut record)?.insert("focus".to_string(), Value::String(focus.clone()));
        }
        if let Some(title) = &title {
            obj_mut(&mut record)?.insert("title".to_string(), Value::String(title.clone()));
        }
        if !inputs.is_empty() {
            obj_mut(&mut record)?.insert("inputs".to_string(), Value::Array(inputs.clone()));
        }
        if !outputs.is_empty() {
            obj_mut(&mut record)?.insert("outputs".to_string(), Value::Array(outputs.clone()));
        }
        validate_lane_record(&record)?;
        let path = lane_record_path(store, id)?;
        save_json(&path, &record)?;
        append_lane_event(
            store,
            id,
            "open",
            None,
            Some(&hostname()),
            None,
            None,
            make_obj(vec![
                ("priority", Value::String(priority.clone())),
                ("source_event", source_event.clone().unwrap_or(Value::Null)),
            ]),
        )?;
        paths.push(path);
    }
    for path in paths {
        println!("{}", path.display());
    }
    Ok(0)
}

// ---------------------------------------------------------------- board

/// One lane as the board sees it: the stored record plus fields derived at
/// read time. Nothing here is written back.
#[derive(Clone, Debug)]
pub struct BoardEntry {
    pub record: Value,
    pub id: LaneId,
    pub program: Option<String>,
    pub available: bool,
    pub display_state: String,
    pub last_activity_at: Option<String>,
    pub expires_in_seconds: Option<i64>,
    pub expiring: Option<bool>,
    pub focus_overlap: bool,
    pub parts: Option<(i64, i64)>,
}

fn record_timestamp(record: &Value, path: &[&str]) -> Option<chrono::DateTime<chrono::Utc>> {
    let mut value = record;
    for key in path {
        value = value.get(*key)?;
    }
    value.as_str().and_then(|s| parse_ts(s).ok())
}

/// Newest timestamp the record itself carries (created, claim heartbeat,
/// progress, result, handoff). The event log stays the exact history; the
/// board never scans it.
pub fn last_activity_at(record: &Value) -> Option<String> {
    [
        record_timestamp(record, &["created_at"]),
        record_timestamp(record, &["claim", "heartbeat_at"]),
        record_timestamp(record, &["progress", "updated_at"]),
        record_timestamp(record, &["result", "at"]),
        record_timestamp(record, &["handoff", "at"]),
    ]
    .into_iter()
    .flatten()
    .max()
    .map(|ts| fmt_ts(&ts))
}

/// A claim that is live right now: stored claimed/working and lease not passed.
fn live_claim<'a>(record: &'a Value, now: chrono::DateTime<chrono::Utc>) -> Option<&'a Value> {
    let claim = record.get("claim").filter(|c| !c.is_null())?;
    let state = get_str(record, "state").unwrap_or_default();
    if !matches!(state.as_str(), "claimed" | "working") {
        return None;
    }
    if claim_expired(claim, now) {
        return None;
    }
    Some(claim)
}

/// Fence errors name their cause: a missing claim needs a re-read, a nonce
/// mismatch needs the current nonce from the record. The attempt number makes
/// a stale card or an old claim obvious without guessing.
fn fenced_no_claim(id: &LaneId) -> String {
    format!(
        "claim lost (fenced): {} (no live claim; re-read the lane, zb lane show --json, before retrying)",
        id.as_string()
    )
}

fn fenced_nonce_mismatch(id: &LaneId, attempt: i64) -> String {
    format!(
        "claim lost (fenced): {} (nonce mismatch on attempt {}; re-read the lane, zb lane show --json, for the current nonce)",
        id.as_string(),
        attempt
    )
}

fn display_state(record: &Value, split_parent: bool, now: chrono::DateTime<chrono::Utc>) -> String {
    let state = get_str(record, "state").unwrap_or_default();
    if let Some(claim) = record.get("claim").filter(|c| !c.is_null()) {
        if matches!(state.as_str(), "claimed" | "working") && claim_expired(claim, now) {
            return "expired".to_string();
        }
    }
    if split_parent {
        return "split".to_string();
    }
    // Working is derived from recorded activity, not from an optional
    // progress call: a claimed lane whose current claim carries any activity
    // (lease heartbeat, progress, result or handoff) is being worked.
    if state == "claimed" && has_claim_activity(record) {
        return "working".to_string();
    }
    state
}

/// Whether the record carries activity stamped after the current claim was
/// taken. A fresh claim only holds its own timestamps (claimed_at ==
/// heartbeat_at), so it stays "claimed" until something actually happens.
fn has_claim_activity(record: &Value) -> bool {
    let Some(claimed_at) = record_timestamp(record, &["claim", "claimed_at"]) else {
        return false;
    };
    [
        record_timestamp(record, &["claim", "heartbeat_at"]),
        record_timestamp(record, &["progress", "updated_at"]),
        record_timestamp(record, &["result", "at"]),
        record_timestamp(record, &["handoff", "at"]),
    ]
    .into_iter()
    .flatten()
    .any(|ts| ts > claimed_at)
}

fn available_now(record: &Value, split_parent: bool, now: chrono::DateTime<chrono::Utc>) -> bool {
    !split_parent && claim_eligible(record, now)
}

fn board_entry(
    record: Value,
    id: LaneId,
    program: Option<String>,
    split_parent: bool,
    parts: Option<(i64, i64)>,
    now: chrono::DateTime<chrono::Utc>,
) -> BoardEntry {
    let (expires_in_seconds, expiring) = match expiry_fields(&record, now) {
        Some((expires_in, expiring)) => (Some(expires_in), Some(expiring)),
        None => (None, None),
    };
    BoardEntry {
        available: available_now(&record, split_parent, now),
        display_state: display_state(&record, split_parent, now),
        last_activity_at: last_activity_at(&record),
        expires_in_seconds,
        expiring,
        program,
        focus_overlap: false,
        parts,
        id,
        record,
    }
}

fn priority_rank(record: &Value) -> i64 {
    match get_str(record, "priority")
        .unwrap_or_else(|| "normal".to_string())
        .as_str()
    {
        "high" => 0,
        "normal" => 1,
        _ => 2,
    }
}

impl BoardEntry {
    fn holder(&self) -> String {
        match self.record.get("claim").filter(|c| !c.is_null()) {
            Some(claim) => format!(
                "{}@{} attempt {}",
                get_str(claim, "agent").unwrap_or_default(),
                get_str(claim, "machine").unwrap_or_default(),
                claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0)
            ),
            None => "-".to_string(),
        }
    }

    fn board_note(&self) -> String {
        if let Some(note) = self.record.get("handoff").and_then(|h| get_str(h, "note")) {
            return note;
        }
        if let Some(note) = self.record.get("progress").and_then(|p| get_str(p, "note")) {
            return note;
        }
        if let Some(note) = self.record.get("result").and_then(|r| get_str(r, "note")) {
            return note;
        }
        if let Some((done, total)) = self.parts {
            return format!("{}/{} done", done, total);
        }
        "-".to_string()
    }

    /// Fixed 14 tab-separated columns, same order on every row, '-' for
    /// absent values. Free text is flattened (every control char becomes a
    /// space) so a note can never add a column or drive the terminal.
    pub fn text_line(&self) -> String {
        let field = |text: String| {
            text.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
        };
        [
            self.id.as_string(),
            get_str(&self.record, "state").unwrap_or_default(),
            self.holder(),
            self.display_state.clone(),
            self.program.clone().unwrap_or_else(|| "-".to_string()),
            get_str(&self.record, "focus").unwrap_or_else(|| "-".to_string()),
            if self.focus_overlap { "1" } else { "0" }.to_string(),
            get_str(&self.record, "priority").unwrap_or_else(|| "normal".to_string()),
            get_str(&self.record, "title").unwrap_or_else(|| "-".to_string()),
            self.last_activity_at
                .clone()
                .unwrap_or_else(|| "-".to_string()),
            if self.available { "1" } else { "0" }.to_string(),
            self.expires_in_seconds
                .map(|n| n.to_string())
                .unwrap_or_else(|| "-".to_string()),
            if self.expiring.unwrap_or(false) {
                "1"
            } else {
                "0"
            }
            .to_string(),
            self.board_note(),
        ]
        .into_iter()
        .map(field)
        .collect::<Vec<String>>()
        .join("\t")
    }

    /// Stored fields plus the derived board fields. Additive: nothing stored
    /// is removed or renamed.
    pub fn json_row(&self) -> Value {
        let mut out = self.record.clone();
        if let Some(obj) = out.as_object_mut() {
            for key in ["focus", "title", "handoff"] {
                obj.entry(key.to_string()).or_insert(Value::Null);
            }
            obj.insert(
                "program".to_string(),
                self.program
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert("available".to_string(), Value::Bool(self.available));
            obj.insert(
                "display_state".to_string(),
                Value::String(self.display_state.clone()),
            );
            obj.insert(
                "last_activity_at".to_string(),
                self.last_activity_at
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert("focus_overlap".to_string(), Value::Bool(self.focus_overlap));
            obj.insert(
                "parts".to_string(),
                match self.parts {
                    Some((done, total)) => make_obj(vec![
                        ("done", Value::from(done)),
                        ("total", Value::from(total)),
                    ]),
                    None => Value::Null,
                },
            );
            if let Some(expires_in) = self.expires_in_seconds {
                obj.insert("expires_in_seconds".to_string(), Value::from(expires_in));
                obj.insert(
                    "expiring".to_string(),
                    Value::Bool(self.expiring.unwrap_or(false)),
                );
            }
        }
        out
    }
}

// ---------------------------------------------------------------- list

pub struct ListOpts {
    pub kind: Option<String>,
    pub hunt: Option<String>,
    pub state: Option<String>,
    pub agent: Option<String>,
    pub program: Option<String>,
    pub focus: Option<String>,
    pub available: bool,
    pub mine: bool,
    pub as_json: bool,
}

fn claim_agent(record: &Value) -> Option<String> {
    record
        .get("claim")
        .filter(|c| !c.is_null())
        .and_then(|c| get_str(c, "agent"))
}

fn require_agent_env() -> Res<String> {
    match std::env::var("ZB_AGENT_ID") {
        Ok(value) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => zb_err("lane list --mine needs ZB_AGENT_ID set to your agent id"),
    }
}

pub fn cmd_lane_list(store: &Store, opts: ListOpts) -> Res<i32> {
    let kind = match &opts.kind {
        Some(k) => Some(check_lane_kind(k)?),
        None => None,
    };
    let hunt = match &opts.hunt {
        Some(h) => Some(resolve_hunt_component(store, h, false)?),
        None => None,
    };
    let state = match &opts.state {
        Some(s) => {
            if !LANE_STATES.contains(&s.as_str()) {
                return zb_err(format!(
                    "invalid lane state: {} (allowed: {})",
                    mask_value_str(s),
                    LANE_STATES.join(", ")
                ));
            }
            Some(s.clone())
        }
        None => None,
    };
    let agent = opts.agent.as_ref().map(|a| a.trim().to_string());
    let program = opts.program.as_ref().map(|p| p.trim().to_string());
    let focus = opts.focus.as_deref().map(normalize_focus_filter);
    let mine_agent = if opts.mine {
        Some(require_agent_env()?)
    } else {
        None
    };
    let (records, malformed) = lane_records(store);
    for bad in &malformed {
        eprintln!("zb lane list: {}", bad);
    }
    // A lane is a split parent when a part record names it: it is never
    // claimable, and its parts roll up into one summary.
    let mut split_parents: std::collections::BTreeSet<String> = Default::default();
    let mut parts_map: std::collections::BTreeMap<String, (i64, i64)> = Default::default();
    for (_, record) in &records {
        if let Some(parent) = get_str(record, "parent") {
            split_parents.insert(parent.clone());
            let entry = parts_map.entry(parent).or_insert((0, 0));
            entry.1 += 1;
            if get_str(record, "state").as_deref() == Some("done") {
                entry.0 += 1;
            }
        }
    }
    // Hunt -> program join, cached once per hunt for this listing.
    let mut programs: std::collections::BTreeMap<String, Option<String>> = Default::default();
    for (_, record) in &records {
        if let Some(hunt) = get_str(record, "hunt") {
            if !programs.contains_key(&hunt) {
                programs.insert(hunt.clone(), hunt_program_ref(store, &hunt));
            }
        }
    }
    let now = now_utc();
    let mut entries: Vec<BoardEntry> = vec![];
    for (_, record) in records {
        let Some(lane) = get_str(&record, "lane") else {
            continue;
        };
        let id = parse_lane_id(&lane)?;
        let program = programs.get(&id.hunt).cloned().flatten();
        let parts = parts_map.get(&lane).copied();
        entries.push(board_entry(
            record,
            id,
            program,
            split_parents.contains(&lane),
            parts,
            now,
        ));
    }
    // Advisory focus overlap: (program, focus) held live by another agent.
    let mut holdings: std::collections::BTreeMap<
        (String, String),
        std::collections::BTreeSet<String>,
    > = Default::default();
    for entry in &entries {
        let Some(claim) = live_claim(&entry.record, now) else {
            continue;
        };
        let (Some(program), Some(focus)) = (entry.program.clone(), get_str(&entry.record, "focus"))
        else {
            continue;
        };
        if focus.trim().is_empty() {
            continue;
        }
        holdings
            .entry((program, normalize_focus_filter(&focus)))
            .or_default()
            .insert(get_str(claim, "agent").unwrap_or_default());
    }
    for entry in &mut entries {
        let Some(claim) = live_claim(&entry.record, now) else {
            continue;
        };
        let (Some(program), Some(focus)) = (entry.program.clone(), get_str(&entry.record, "focus"))
        else {
            continue;
        };
        if focus.trim().is_empty() {
            continue;
        }
        let key = (program, normalize_focus_filter(&focus));
        let holder = get_str(claim, "agent").unwrap_or_default();
        entry.focus_overlap = holdings
            .get(&key)
            .map(|agents| agents.iter().any(|other| other != &holder))
            .unwrap_or(false);
    }
    // Every filter ANDs with the others; none excludes another.
    entries.retain(|entry| {
        if let Some(k) = &kind {
            if &entry.id.kind != k {
                return false;
            }
        }
        if let Some(h) = &hunt {
            if &entry.id.hunt != h {
                return false;
            }
        }
        if let Some(s) = &state {
            if get_str(&entry.record, "state").as_deref() != Some(s.as_str()) {
                return false;
            }
        }
        if opts.available && !entry.available {
            return false;
        }
        for wanted in [mine_agent.as_ref(), agent.as_ref()].into_iter().flatten() {
            match claim_agent(&entry.record) {
                Some(holder) if &holder == wanted => {}
                _ => return false,
            }
        }
        if let Some(p) = &program {
            let stored = entry.program.clone().map(Value::String);
            if !program_ref_matches(stored.as_ref(), p) {
                return false;
            }
        }
        if let Some(f) = &focus {
            match get_str(&entry.record, "focus") {
                Some(stored) if &normalize_focus_filter(&stored) == f => {}
                _ => return false,
            }
        }
        true
    });
    // Claimable work first (priority high -> normal -> low, then lane id);
    // everything else in lane-id order.
    entries.sort_by(|a, b| match (a.available, b.available) {
        (true, true) => priority_rank(&a.record)
            .cmp(&priority_rank(&b.record))
            .then_with(|| a.id.as_string().cmp(&b.id.as_string())),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => a.id.as_string().cmp(&b.id.as_string()),
    });
    if opts.as_json {
        let out: Vec<Value> = entries.iter().map(|entry| entry.json_row()).collect();
        print_json(&Value::Array(out));
        return Ok(0);
    }
    for entry in &entries {
        println!("{}", entry.text_line());
    }
    Ok(0)
}

// ---------------------------------------------------------------- show

pub fn print_lane_record(
    id: &LaneId,
    record: &Value,
    now: chrono::DateTime<chrono::Utc>,
    as_json: bool,
    program: Option<&str>,
) {
    if as_json {
        print_json(&with_expiry(record, now));
        return;
    }
    println!("lane: {}", id.as_string());
    println!("hunt: {}", get_str(&record, "hunt").unwrap_or_default());
    println!("kind: {}", get_str(&record, "kind").unwrap_or_default());
    if let Some(program) = program {
        println!("program: {}", program);
    }
    println!("state: {}", get_str(&record, "state").unwrap_or_default());
    println!(
        "priority: {}",
        get_str(&record, "priority").unwrap_or_else(|| "normal".to_string())
    );
    println!(
        "created_at: {}",
        get_str(&record, "created_at").unwrap_or_default()
    );
    match expiry_fields(&record, now) {
        Some((expires_in, expiring)) => {
            let claim = record.get("claim").cloned().unwrap_or(Value::Null);
            println!(
                "claim: {} attempt {} nonce {} expires_in_seconds={} {}",
                get_str(&claim, "agent").unwrap_or_default(),
                claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0),
                get_str(&claim, "nonce").unwrap_or_default(),
                expires_in,
                if expiring { "EXPIRING" } else { "ok" }
            );
        }
        None => println!("claim: -"),
    }
    if let Some(focus) = get_str(record, "focus") {
        println!("focus: {}", focus);
    }
    if let Some(title) = get_str(record, "title") {
        println!("title: {}", title);
    }
    if let Some(progress) = record.get("progress").filter(|p| !p.is_null()) {
        println!(
            "progress: phase={} percent={} note={}",
            get_str(progress, "phase").unwrap_or_else(|| "-".to_string()),
            progress
                .get("percent")
                .and_then(|v| v.as_i64())
                .map(|n| n.to_string())
                .unwrap_or_else(|| "-".to_string()),
            get_str(progress, "note").unwrap_or_else(|| "-".to_string())
        );
    }
    if let Some(result) = record.get("result").filter(|r| !r.is_null()) {
        println!(
            "result: {} {}",
            get_str(result, "outcome").unwrap_or_default(),
            get_str(result, "note").unwrap_or_default()
        );
    }
    if let Some(handoff) = record.get("handoff").filter(|h| !h.is_null()) {
        println!(
            "handoff: {} (by {}, {})",
            get_str(handoff, "note").unwrap_or_default(),
            get_str(handoff, "by").unwrap_or_default(),
            get_str(handoff, "at").unwrap_or_default()
        );
    }
}

pub fn cmd_lane_show(store: &Store, lane: &str, as_json: bool) -> Res<i32> {
    let id = canonical_lane_id(store, lane)?;
    let (_, record) = load_lane_record(store, &id)?;
    let now = now_utc();
    let program = hunt_program_ref(store, &id.hunt);
    let parts = if id.part.is_none() {
        lane_parts_of(store, &id)?
    } else {
        vec![]
    };
    if parts.is_empty() {
        print_lane_record(&id, &record, now, as_json, program.as_deref());
        return Ok(0);
    }
    let (done, total) = parts_summary(&parts);
    if as_json {
        let mut out = with_expiry(&record, now);
        obj_mut(&mut out)?.insert(
            "parts".to_string(),
            make_obj(vec![
                ("done", Value::from(done)),
                ("total", Value::from(total)),
            ]),
        );
        print_json(&out);
        return Ok(0);
    }
    print_lane_record(&id, &record, now, false, program.as_deref());
    println!("parts: {}/{} done", done, total);
    for (_, part) in &parts {
        println!(
            "  {}	{}",
            get_str(part, "lane").unwrap_or_default(),
            get_str(part, "state").unwrap_or_default()
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------- claim

pub struct ClaimOpts {
    pub lane: String,
    pub agent: String,
    pub focus: Option<String>,
    pub ttl: Option<String>,
    pub session: Option<String>,
    pub as_json: bool,
}

#[derive(Clone, Debug)]
pub struct ClaimOutcome {
    pub lane: String,
    pub agent: String,
    pub machine: String,
    pub nonce: String,
    pub attempt: i64,
    pub lease_until: String,
    pub ttl_seconds: i64,
}

pub enum ClaimAttempt {
    Claimed(ClaimOutcome),
    Held {
        agent: String,
        attempt: i64,
        lease_until: String,
    },
    NotClaimable {
        state: String,
    },
    /// A split parent is coordination only: the parts are the claimable work.
    ParentOfParts {
        done: i64,
        total: i64,
    },
    /// The record changed under the lock holder into something unreadable:
    /// a race for watch, an error for claim.
    Unreadable {
        reason: String,
    },
}

pub fn claim_json(outcome: &ClaimOutcome) -> Value {
    make_obj(vec![
        ("lane", Value::String(outcome.lane.clone())),
        ("agent", Value::String(outcome.agent.clone())),
        ("machine", Value::String(outcome.machine.clone())),
        ("nonce", Value::String(outcome.nonce.clone())),
        ("attempt", Value::from(outcome.attempt)),
        ("lease_until", Value::String(outcome.lease_until.clone())),
        ("ttl_seconds", Value::from(outcome.ttl_seconds)),
    ])
}

/// Enqueue the addressed `assignment` event that wakes the agent holding a
/// new claim (#232). The dedupe key is the claim identity (lane + nonce), so a
/// replay of the same claim can never wake the agent twice. Returns the new
/// seq, or None when the event already exists.
fn enqueue_assignment_event(
    store: &Store,
    id: &LaneId,
    agent: &str,
    machine: &str,
    attempt: i64,
    nonce: &str,
    lease_until: &str,
) -> Res<Option<i64>> {
    let dedupe = format!("assignment:lane:{}:{}", id.as_string(), nonce);
    let payload = make_obj(vec![
        ("lane", Value::String(id.as_string())),
        ("hunt", Value::String(id.hunt.clone())),
        ("kind", Value::String(id.kind.clone())),
        ("agent", Value::String(agent.to_string())),
        ("machine", Value::String(machine.to_string())),
        ("attempt", Value::from(attempt)),
        ("nonce", Value::String(nonce.to_string())),
        ("lease_until", Value::String(lease_until.to_string())),
    ]);
    store.agent_event_append(agent, "assignment", &payload, Some(&dedupe))
}

/// The claim protocol under the per-lane lock: exactly one process wins the
/// O_EXCL lock and writes the claim; everyone else re-reads and is told who
/// holds it. Expired leases are claimable, and the new attempt fences the old
/// holder. Watch and claim share this so racing watchers behave like racing
/// claimers.
pub fn attempt_claim(
    store: &Store,
    id: &LaneId,
    agent: &str,
    ttl: i64,
    session: Option<String>,
    focus: Option<&str>,
) -> Res<ClaimAttempt> {
    let settings = load_lane_settings(store)?;
    let (path, _) = load_lane_record(store, id)?;
    let _lock = lock_lane(store, id, &settings)?;
    let mut record = match read_json(&path) {
        Ok(record) => record,
        Err(reason) => return Ok(ClaimAttempt::Unreadable { reason }),
    };
    if let Err(reason) = validate_lane_record(&record) {
        return Ok(ClaimAttempt::Unreadable { reason });
    }
    if id.part.is_none() {
        let parts = lane_parts_of(store, id)?;
        if !parts.is_empty() {
            let (done, total) = parts_summary(&parts);
            return Ok(ClaimAttempt::ParentOfParts { done, total });
        }
    }
    let now = now_utc();
    let previous = record.get("claim").filter(|c| !c.is_null()).cloned();
    if !claim_eligible(&record, now) {
        return Ok(match &previous {
            Some(claim) => ClaimAttempt::Held {
                agent: get_str(claim, "agent").unwrap_or_default(),
                attempt: claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0),
                lease_until: get_str(claim, "lease_until").unwrap_or_default(),
            },
            None => ClaimAttempt::NotClaimable {
                state: get_str(&record, "state").unwrap_or_default(),
            },
        });
    }
    let previous_attempt = previous
        .as_ref()
        .and_then(|c| c.get("attempt"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let attempt = previous_attempt.max(last_claim_attempt(store, id)?) + 1;
    let nonce = rand_hex(16);
    let lease = lease_deadline(now, ttl)?;
    let machine = hostname();
    let now_s = fmt_ts(&now);
    let claim = make_obj(vec![
        ("agent", Value::String(agent.to_string())),
        ("machine", Value::String(machine.clone())),
        ("session", session.map(Value::String).unwrap_or(Value::Null)),
        ("user", Value::String(actor_name())),
        ("nonce", Value::String(nonce.clone())),
        ("attempt", Value::from(attempt)),
        ("claimed_at", Value::String(now_s.clone())),
        ("heartbeat_at", Value::String(now_s)),
        ("lease_until", Value::String(lease.clone())),
        ("ttl_seconds", Value::from(ttl)),
    ]);
    let before = record.clone();
    obj_mut(&mut record)?.insert("claim".to_string(), claim);
    obj_mut(&mut record)?.insert("state".to_string(), Value::String("claimed".to_string()));
    // A new attempt makes the previous attempt's result and progress stale.
    // The handoff note is the one thing that survives: it belongs to the card
    // until the next holder's first progress heartbeat or release.
    obj_mut(&mut record)?.insert("result".to_string(), Value::Null);
    obj_mut(&mut record)?.insert("progress".to_string(), Value::Null);
    if let Some(focus) = focus {
        obj_mut(&mut record)?.insert("focus".to_string(), Value::String(focus.to_string()));
    }
    validate_lane_record(&record)?;
    save_json(&path, &record)?;
    // Wake the agent that won the claim. The lane record and the event queue
    // are two stores (a JSON file and SQLite), so they cannot share one
    // transaction: the append runs right after the claim is saved, and a
    // failed append puts the previous record back - a failed enqueue never
    // leaves a claimed lane. A crash between the two writes is the one
    // window this cannot close.
    if let Err(error) =
        enqueue_assignment_event(store, id, agent, &machine, attempt, &nonce, &lease)
    {
        if let Err(restore) = save_json(&path, &before) {
            return zb_err(format!(
                "lane claim: assignment event failed ({}) and the claim could not be rolled back ({})",
                error, restore
            ));
        }
        return zb_err(format!(
            "lane claim: assignment event failed, claim rolled back: {}",
            error
        ));
    }
    if let Some(old) = &previous {
        append_lane_event(
            store,
            id,
            "expire",
            get_str(old, "agent").as_deref(),
            get_str(old, "machine").as_deref(),
            get_str(old, "nonce").as_deref(),
            old.get("attempt").and_then(|v| v.as_i64()),
            make_obj(vec![
                (
                    "lease_until",
                    Value::String(get_str(old, "lease_until").unwrap_or_default()),
                ),
                ("expired_by", Value::String(agent.to_string())),
            ]),
        )?;
    }
    append_lane_event(
        store,
        id,
        "claim",
        Some(agent),
        Some(&machine),
        Some(&nonce),
        Some(attempt),
        make_obj(vec![
            ("ttl_seconds", Value::from(ttl)),
            ("expires_at", Value::String(lease.clone())),
            (
                "previous_attempt",
                if attempt > 1 {
                    Value::from(attempt - 1)
                } else {
                    Value::Null
                },
            ),
        ]),
    )?;
    mirror_lane_event(
        store,
        id,
        "lane_claimed",
        make_obj(vec![
            ("lane", Value::String(id.as_string())),
            ("kind", Value::String(id.kind.clone())),
            ("agent", Value::String(agent.to_string())),
            ("machine", Value::String(machine.clone())),
            ("attempt", Value::from(attempt)),
            ("expires_at", Value::String(lease.clone())),
        ]),
        lane_finding(&record),
    );
    Ok(ClaimAttempt::Claimed(ClaimOutcome {
        lane: id.as_string(),
        agent: agent.to_string(),
        machine,
        nonce,
        attempt,
        lease_until: lease,
        ttl_seconds: ttl,
    }))
}

pub fn cmd_lane_claim(store: &Store, opts: ClaimOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let id = canonical_lane_id(store, &opts.lane)?;
    let agent = opts.agent.trim().to_string();
    if agent.is_empty() {
        return zb_err("lane claim --agent must not be empty");
    }
    let ttl = match opts.ttl {
        Some(t) => parse_ttl(&t)?,
        None => settings.default_ttl_seconds,
    };
    let focus = match &opts.focus {
        Some(f) => Some(normalize_focus(f)?),
        None => None,
    };
    match attempt_claim(store, &id, &agent, ttl, opts.session, focus.as_deref())? {
        ClaimAttempt::Claimed(outcome) => {
            if opts.as_json {
                print_json(&claim_json(&outcome));
            } else {
                println!(
                    "claimed {} by {} attempt={} nonce={} expires_at={}",
                    outcome.lane,
                    outcome.agent,
                    outcome.attempt,
                    outcome.nonce,
                    outcome.lease_until
                );
            }
            Ok(0)
        }
        ClaimAttempt::Held {
            agent,
            attempt,
            lease_until,
        } => zb_err(format!(
            "lane claimed by {} (attempt {}, lease until {})",
            agent, attempt, lease_until
        )),
        ClaimAttempt::NotClaimable { state } => zb_err(format!(
            "lane not claimable in state {}",
            mask_value_str(&state)
        )),
        ClaimAttempt::ParentOfParts { done, total } => zb_err(format!(
            "lane is split into {} parts ({} done); claim a part lane instead",
            total, done
        )),
        ClaimAttempt::Unreadable { reason } => zb_err(reason),
    }
}

/// A lane record only if it is still claimable right now, checked under the
/// per-lane lock: watch must not print a lane that another agent claimed
/// between its scan and this read. A lane that vanished or went bad is None.
pub fn load_claimable_lane(store: &Store, id: &LaneId) -> Res<Option<Value>> {
    let settings = load_lane_settings(store)?;
    let path = lane_record_path(store, id)?;
    if !path.is_file() {
        return Ok(None);
    }
    let _lock = lock_lane(store, id, &settings)?;
    let record = match read_json(&path) {
        Ok(record) => record,
        Err(_) => return Ok(None),
    };
    if validate_lane_record(&record).is_err() {
        return Ok(None);
    }
    if !claim_eligible(&record, now_utc()) {
        return Ok(None);
    }
    if id.part.is_none() && !lane_parts_of(store, id)?.is_empty() {
        return Ok(None);
    }
    Ok(Some(record))
}

// ---------------------------------------------------------------- heartbeat

pub struct HeartbeatOpts {
    pub lane: String,
    pub nonce: String,
    pub focus: Option<String>,
    pub ttl: Option<String>,
    pub phase: Option<String>,
    pub percent: Option<i64>,
    pub note: Option<String>,
}

pub fn cmd_lane_heartbeat(store: &Store, opts: HeartbeatOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let id = canonical_lane_id(store, &opts.lane)?;
    let nonce = opts.nonce.trim().to_string();
    if nonce.is_empty() {
        return zb_err("lane heartbeat --nonce must not be empty");
    }
    if let Some(p) = opts.percent {
        if !(0..=100).contains(&p) {
            return zb_err("lane heartbeat --percent must be 0-100");
        }
    }
    let focus = match &opts.focus {
        Some(f) => Some(normalize_focus(f)?),
        None => None,
    };
    let (path, _) = load_lane_record(store, &id)?;
    let _lock = lock_lane(store, &id, &settings)?;
    let mut record = read_json(&path)?;
    validate_lane_record(&record)?;
    let mut claim = record
        .get("claim")
        .filter(|c| !c.is_null())
        .cloned()
        .ok_or_else(|| fenced_no_claim(&id))?;
    let attempt = claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
    if get_str(&claim, "nonce").as_deref() != Some(nonce.as_str()) {
        return zb_err(fenced_nonce_mismatch(&id, attempt));
    }
    let now = now_utc();
    let agent = get_str(&claim, "agent").unwrap_or_default();
    let machine = get_str(&claim, "machine").unwrap_or_default();
    let old_ttl = claim
        .get("ttl_seconds")
        .and_then(|v| v.as_i64())
        .unwrap_or(settings.default_ttl_seconds);
    let ttl = match opts.ttl {
        Some(t) => parse_ttl(&t)?,
        None => old_ttl,
    };
    let lease_before = claim_lease_until(&claim);
    let expires_in = lease_before
        .map(|l| (l - now).num_seconds())
        .unwrap_or(i64::MIN);
    let window = expiry_window(old_ttl);
    let expiring = expires_in <= window;
    let already_notified = if expiring {
        expiring_event_exists(store, &id, attempt)?
    } else {
        false
    };
    let lease = lease_deadline(now, ttl)?;
    let now_s = fmt_ts(&now);
    obj_mut(&mut claim)?.insert("heartbeat_at".to_string(), Value::String(now_s.clone()));
    obj_mut(&mut claim)?.insert("lease_until".to_string(), Value::String(lease.clone()));
    obj_mut(&mut claim)?.insert("ttl_seconds".to_string(), Value::from(ttl));
    obj_mut(&mut record)?.insert("claim".to_string(), claim);
    if let Some(focus) = &focus {
        // Focus-only heartbeats never touch the handoff note.
        obj_mut(&mut record)?.insert("focus".to_string(), Value::String(focus.clone()));
    }
    let progress_given = opts.phase.is_some() || opts.percent.is_some() || opts.note.is_some();
    if progress_given {
        // The next holder has started: the handoff note has been read.
        obj_mut(&mut record)?.insert("handoff".to_string(), Value::Null);
        // Merge into the current progress: --note must not null phase/percent.
        let mut progress = record
            .get("progress")
            .filter(|p| !p.is_null())
            .cloned()
            .unwrap_or_else(|| {
                make_obj(vec![
                    ("phase", Value::Null),
                    ("percent", Value::Null),
                    ("note", Value::Null),
                ])
            });
        if let Some(obj) = progress.as_object_mut() {
            if let Some(phase) = &opts.phase {
                obj.insert("phase".to_string(), Value::String(phase.clone()));
            }
            if let Some(percent) = opts.percent {
                obj.insert("percent".to_string(), Value::from(percent));
            }
            if let Some(note) = &opts.note {
                obj.insert("note".to_string(), Value::String(note.clone()));
            }
            obj.insert("updated_at".to_string(), Value::String(now_s));
        }
        obj_mut(&mut record)?.insert("progress".to_string(), progress);
        if get_str(&record, "state").as_deref() == Some("claimed") {
            obj_mut(&mut record)?.insert("state".to_string(), Value::String("working".to_string()));
        }
    }
    validate_lane_record(&record)?;
    save_json(&path, &record)?;
    if progress_given {
        // The first progress heartbeat cleared the handoff: the file goes too.
        warn_project_lane_handoff(store, &id, &record);
    }
    if expiring && !already_notified {
        append_lane_event(
            store,
            &id,
            "expiring",
            Some(&agent),
            Some(&machine),
            Some(&nonce),
            Some(attempt),
            make_obj(vec![
                ("expires_in_seconds", Value::from(expires_in)),
                ("warning_window_seconds", Value::from(window)),
                (
                    "lease_until",
                    lease_before
                        .map(|l| Value::String(fmt_ts(&l)))
                        .unwrap_or(Value::Null),
                ),
            ]),
        )?;
    }
    append_lane_event(
        store,
        &id,
        "heartbeat",
        Some(&agent),
        Some(&machine),
        Some(&nonce),
        Some(attempt),
        make_obj(vec![
            ("ttl_seconds", Value::from(ttl)),
            ("expires_in_seconds", Value::from(expires_in)),
            (
                "phase",
                opts.phase.map(Value::String).unwrap_or(Value::Null),
            ),
            (
                "percent",
                opts.percent.map(Value::from).unwrap_or(Value::Null),
            ),
            ("note", opts.note.map(Value::String).unwrap_or(Value::Null)),
        ]),
    )?;
    println!(
        "heartbeat {} attempt={} expires_in_seconds={} expiring={} lease_until={}",
        id.as_string(),
        attempt,
        expires_in,
        expiring,
        lease
    );
    if expiring {
        println!(
            "WARNING: claim on {} expires in {}s (warning window {}s); renew now with: zb lane heartbeat {} --nonce {} --ttl 2h",
            id.as_string(),
            expires_in,
            window,
            id.as_string(),
            nonce
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------- release

pub struct ReleaseOpts {
    pub lane: String,
    pub nonce: String,
    pub outcome: Option<String>,
    pub note: Option<String>,
}

/// The stored handoff as the readable markdown file the escalation contract
/// expects: the record is authoritative, this is its projection.
fn handoff_markdown(id: &LaneId, handoff: &Value) -> String {
    format!(
        "# Handoff: {}\n\n- By: {} at {}\n\n{}\n",
        id.as_string(),
        get_str(handoff, "by").unwrap_or_default(),
        get_str(handoff, "at").unwrap_or_default(),
        get_str(handoff, "note").unwrap_or_default(),
    )
}

/// Project the record's handoff into the lane dir as handoff.md, and remove a
/// stale projection when the record cleared the handoff. Best effort by
/// design: the caller warns on error, because the record is already saved.
fn project_lane_handoff(store: &Store, id: &LaneId, record: &Value) -> Res<()> {
    let dir = lane_dir(store, id)?;
    let target = dir.join("handoff.md");
    let Some(handoff) = record.get("handoff").filter(|h| !h.is_null()) else {
        if !dir.exists() {
            return Ok(());
        }
        ensure_lane_dir_within(store, &dir)?;
        return match std::fs::remove_file(&target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "remove {}: {}",
                target.display(),
                os_error_text(&e)
            )),
        };
    };
    if std::fs::symlink_metadata(&target)
        .map(|md| md.file_type().is_symlink())
        .unwrap_or(false)
    {
        return zb_err(format!(
            "refusing to write through a symlink: {}",
            target.display()
        ));
    }
    // Verify before creating: a pre-existing symlinked parent must fail
    // before create_dir_all can write outside the lanes root.
    ensure_lane_dir_within(store, &dir)?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{}: {}", dir.display(), os_error_text(&e)))?;
    atomic_write_bytes(&target, handoff_markdown(id, handoff).as_bytes())
}

/// Project the handoff, warning instead of failing: the record is already
/// saved, so a failed file projection must not turn a committed write into an
/// error the caller cannot retry.
fn warn_project_lane_handoff(store: &Store, id: &LaneId, record: &Value) {
    if let Err(e) = project_lane_handoff(store, id, record) {
        eprintln!("zb: warning: handoff.md not materialized: {}", e);
    }
}

/// The dir is built from validated lane components, but a pre-existing
/// symlink could still redirect it: the deepest existing ancestor must
/// resolve under lanes/ before anything is created.
fn ensure_lane_dir_within(store: &Store, dir: &Path) -> Res<()> {
    let mut existing = dir;
    while !existing.exists() {
        existing = existing
            .parent()
            .ok_or_else(|| format!("lane dir has no existing ancestor: {}", dir.display()))?;
    }
    let canon = existing
        .canonicalize()
        .map_err(|e| format!("{}: {}", existing.display(), os_error_text(&e)))?;
    let root = lanes_root(store);
    let canon_root = root
        .canonicalize()
        .map_err(|e| format!("{}: {}", root.display(), os_error_text(&e)))?;
    if !is_relative_to(&canon, &canon_root) {
        return zb_err(format!(
            "lane dir escapes the lanes root: {}",
            dir.display()
        ));
    }
    Ok(())
}

pub fn cmd_lane_release(store: &Store, opts: ReleaseOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let id = canonical_lane_id(store, &opts.lane)?;
    let nonce = opts.nonce.trim().to_string();
    if nonce.is_empty() {
        return zb_err("lane release --nonce must not be empty");
    }
    let outcome = match opts.outcome {
        Some(o) => {
            if !LANE_CLAIM_OUTCOMES.contains(&o.as_str()) {
                return zb_err(format!(
                    "invalid lane release outcome: {} (allowed: {})",
                    mask_value_str(&o),
                    LANE_CLAIM_OUTCOMES.join(", ")
                ));
            }
            Some(o)
        }
        None => None,
    };
    if outcome.is_none() {
        // The handoff note is written into the record: refuse secrets before
        // any write, exactly like the event path does.
        if let Some(note) = &opts.note {
            refuse_board_text("note", note)?;
        }
    }
    let (path, _) = load_lane_record(store, &id)?;
    let _lock = lock_lane(store, &id, &settings)?;
    let mut record = read_json(&path)?;
    validate_lane_record(&record)?;
    let claim = record
        .get("claim")
        .filter(|c| !c.is_null())
        .cloned()
        .ok_or_else(|| fenced_no_claim(&id))?;
    let attempt = claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
    if get_str(&claim, "nonce").as_deref() != Some(nonce.as_str()) {
        return zb_err(fenced_nonce_mismatch(&id, attempt));
    }
    let now = now_utc();
    let agent = get_str(&claim, "agent").unwrap_or_default();
    let machine = get_str(&claim, "machine").unwrap_or_default();
    let state = outcome.clone().unwrap_or_else(|| "open".to_string());
    obj_mut(&mut record)?.insert("claim".to_string(), Value::Null);
    obj_mut(&mut record)?.insert("state".to_string(), Value::String(state.clone()));
    match &outcome {
        Some(o) => {
            obj_mut(&mut record)?.insert(
                "result".to_string(),
                make_obj(vec![
                    ("outcome", Value::String(o.clone())),
                    (
                        "note",
                        opts.note.clone().map(Value::String).unwrap_or(Value::Null),
                    ),
                    ("by", Value::String(agent.clone())),
                    ("at", Value::String(fmt_ts(&now))),
                ]),
            );
            // A finished attempt leaves no handoff behind.
            obj_mut(&mut record)?.insert("handoff".to_string(), Value::Null);
        }
        None => {
            obj_mut(&mut record)?.insert("result".to_string(), Value::Null);
            // Back to open: the next attempt starts from a clean slate.
            obj_mut(&mut record)?.insert("progress".to_string(), Value::Null);
            // A note becomes the card's handoff; without one the card is
            // simply free again. A blank note is no handoff: handoff.note
            // must be non-empty, and storing "" would make the record
            // unreadable on every later read.
            let note = opts.note.as_deref().filter(|n| !n.trim().is_empty());
            let handoff = match note {
                Some(note) => make_obj(vec![
                    ("note", Value::String(note.to_string())),
                    ("by", Value::String(agent.clone())),
                    ("at", Value::String(fmt_ts(&now))),
                ]),
                None => Value::Null,
            };
            obj_mut(&mut record)?.insert("handoff".to_string(), handoff);
        }
    }
    validate_lane_record(&record)?;
    save_json(&path, &record)?;
    // The lane record is the source of truth and is durable before this line,
    // so a failed projection warns instead of failing the close: the release
    // consumed the nonce (a retry is fenced) and the handoff note is never
    // lost from the record. The write is atomic, so a failure leaves the
    // previous file or none, never a partial one.
    warn_project_lane_handoff(store, &id, &record);
    append_lane_event(
        store,
        &id,
        "release",
        Some(&agent),
        Some(&machine),
        Some(&nonce),
        Some(attempt),
        make_obj(vec![
            (
                "outcome",
                outcome.clone().map(Value::String).unwrap_or(Value::Null),
            ),
            (
                "note",
                opts.note.clone().map(Value::String).unwrap_or(Value::Null),
            ),
            ("state", Value::String(state.clone())),
        ]),
    )?;
    match outcome.as_deref() {
        Some("done") => mirror_lane_outcome(
            store,
            &id,
            &record,
            "lane_done",
            &agent,
            &machine,
            Some(attempt),
            opts.note.clone(),
        ),
        Some("blocked") => mirror_lane_outcome(
            store,
            &id,
            &record,
            "lane_blocked",
            &agent,
            &machine,
            Some(attempt),
            opts.note.clone(),
        ),
        _ => {}
    }
    if outcome.as_deref() == Some("done") && id.part.is_some() {
        roll_up_parent(store, &id, &agent, &settings)?;
    }
    println!("released {} state={}", id.as_string(), state);
    Ok(0)
}

/// A split parent is coordination only: when every part is done it rolls up
/// to done, and until then its progress shows how many parts finished. The
/// parent lock is taken after the part lock (never the other way around).
fn roll_up_parent(
    store: &Store,
    part_id: &LaneId,
    agent: &str,
    settings: &LaneSettings,
) -> Res<()> {
    let Some(parent) = part_id.parent_id() else {
        return Ok(());
    };
    let parent_path = lane_record_path(store, &parent)?;
    if !parent_path.is_file() {
        return Ok(());
    }
    let _lock = lock_lane(store, &parent, settings)?;
    if !parent_path.is_file() {
        return Ok(());
    }
    let mut record = read_json(&parent_path)?;
    if validate_lane_record(&record).is_err() {
        return Ok(());
    }
    if get_str(&record, "state").as_deref() == Some("done") {
        return Ok(());
    }
    let parts = lane_parts_of(store, &parent)?;
    if parts.is_empty() {
        return Ok(());
    }
    let (done, total) = parts_summary(&parts);
    let now = now_utc();
    if done == total {
        obj_mut(&mut record)?.insert("state".to_string(), Value::String("done".to_string()));
        obj_mut(&mut record)?.insert(
            "result".to_string(),
            make_obj(vec![
                ("outcome", Value::String("done".to_string())),
                ("note", Value::String(format!("all {} parts done", total))),
                ("by", Value::String(agent.to_string())),
                ("at", Value::String(fmt_ts(&now))),
            ]),
        );
        validate_lane_record(&record)?;
        save_json(&parent_path, &record)?;
        append_lane_event(
            store,
            &parent,
            "done",
            Some(agent),
            Some(&hostname()),
            None,
            None,
            make_obj(vec![
                ("parts", Value::from(total)),
                ("by_part", Value::String(part_id.as_string())),
            ]),
        )?;
        // The hook/Discord mirror must see a split's completion exactly like
        // a single lane's release with --outcome done.
        mirror_lane_outcome(
            store,
            &parent,
            &record,
            "lane_done",
            agent,
            &hostname(),
            None,
            Some(format!("all {} parts done", total)),
        );
        println!(
            "parent {} rolled up to done ({}/{} parts)",
            parent.as_string(),
            done,
            total
        );
        return Ok(());
    }
    obj_mut(&mut record)?.insert(
        "progress".to_string(),
        make_obj(vec![
            ("phase", Value::String("parts".to_string())),
            ("percent", Value::from(done * 100 / total)),
            (
                "note",
                Value::String(format!("{}/{} parts done", done, total)),
            ),
            ("updated_at", Value::String(fmt_ts(&now))),
        ]),
    );
    validate_lane_record(&record)?;
    save_json(&parent_path, &record)?;
    Ok(())
}

// ---------------------------------------------------------------- transfer

/// The claim holder's fencing token, fresh: a stale nonce or an expired
/// lease can never move media on the new holder's behalf.
fn require_claim_nonce(record: &Value, id: &LaneId, nonce: &str) -> Res<Value> {
    let nonce = nonce.trim();
    if nonce.is_empty() {
        return zb_err("--nonce must not be empty");
    }
    let claim = record
        .get("claim")
        .filter(|c| !c.is_null())
        .cloned()
        .ok_or_else(|| fenced_no_claim(id))?;
    if get_str(&claim, "nonce").as_deref() != Some(nonce) {
        return zb_err(fenced_nonce_mismatch(
            id,
            claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0),
        ));
    }
    if claim_expired(&claim, now_utc()) {
        return zb_err(format!(
            "claim expired: {} (renew with zb lane heartbeat, or let another agent take it)",
            id.as_string()
        ));
    }
    Ok(claim)
}

pub struct MaterializeOpts {
    pub lane: String,
    pub nonce: String,
    pub to: String,
}

/// Copy the lane's input manifest out of the store into --to, verifying
/// every sha256 before anything is written and after each copy.
pub fn cmd_lane_materialize(store: &Store, opts: MaterializeOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let id = canonical_lane_id(store, &opts.lane)?;
    if opts.to.trim().is_empty() {
        return zb_err("lane materialize --to must not be empty");
    }
    let (path, _) = load_lane_record(store, &id)?;
    let _lock = lock_lane(store, &id, &settings)?;
    let record = read_json(&path)?;
    validate_lane_record(&record)?;
    let claim = require_claim_nonce(&record, &id, &opts.nonce)?;
    let inputs = manifest_entries(&record, "inputs")?;
    if inputs.is_empty() {
        return zb_err(format!(
            "lane has no input manifest: {} (open it with --input PATH)",
            id.as_string()
        ));
    }
    // Verify every source first: one mismatch writes nothing.
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    for entry in &inputs {
        let rel = manifest_entry_path(entry, "inputs")?;
        let expected = manifest_entry_hash(entry)
            .ok_or_else(|| format!("input {} has no sha256 in the record", rel))?;
        let full = store_rooted(store, &rel)?;
        require_within(&full, &store.root, "input")?;
        let data =
            std::fs::read(&full).map_err(|e| format!("input {}: {}", rel, os_error_text(&e)))?;
        let actual = sha256_hex(&data);
        if actual != expected {
            return zb_err(format!(
                "hash mismatch for input {}: record {}, store {}",
                rel, expected, actual
            ));
        }
        files.push((rel, data));
    }
    let dest = PathBuf::from(&opts.to);
    std::fs::create_dir_all(&dest).map_err(|e| os_error_text(&e))?;
    let dest_canon = dest
        .canonicalize()
        .map_err(|e| format!("--to {}: {}", dest.display(), os_error_text(&e)))?;
    let mut bytes = 0i64;
    for (rel, data) in &files {
        let target = dest.join(rel);
        ensure_parent_within(&target, &dest_canon, "path in --to")?;
        if std::fs::symlink_metadata(&target)
            .map(|md| md.file_type().is_symlink())
            .unwrap_or(false)
        {
            return zb_err(format!(
                "refusing to write through a symlink in --to: {}",
                mask_value_str(rel)
            ));
        }
        atomic_write_bytes(&target, data)?;
        let written =
            std::fs::read(&target).map_err(|e| format!("{}: {}", rel, os_error_text(&e)))?;
        if sha256_hex(&written) != sha256_hex(data) {
            return zb_err(format!("copy verification failed for {}", rel));
        }
        bytes += data.len() as i64;
    }
    append_lane_event(
        store,
        &id,
        "materialize",
        Some(&get_str(&claim, "agent").unwrap_or_default()),
        Some(&get_str(&claim, "machine").unwrap_or_default()),
        Some(opts.nonce.trim()),
        claim.get("attempt").and_then(|v| v.as_i64()),
        make_obj(vec![
            ("files", Value::from(files.len() as i64)),
            ("bytes", Value::from(bytes)),
        ]),
    )?;
    println!(
        "materialized {} file(s), {} bytes, to {}",
        files.len(),
        bytes,
        dest.display()
    );
    Ok(0)
}

pub struct SubmitOpts {
    pub lane: String,
    pub nonce: String,
    pub from: String,
}

/// Verify the lane's expected outputs from --from by hash and write them back
/// into the store atomically under the lane lock, recording their hashes.
pub fn cmd_lane_submit(store: &Store, opts: SubmitOpts) -> Res<i32> {
    let settings = load_lane_settings(store)?;
    let id = canonical_lane_id(store, &opts.lane)?;
    if opts.from.trim().is_empty() {
        return zb_err("lane submit --from must not be empty");
    }
    let (path, _) = load_lane_record(store, &id)?;
    let _lock = lock_lane(store, &id, &settings)?;
    let mut record = read_json(&path)?;
    validate_lane_record(&record)?;
    let claim = require_claim_nonce(&record, &id, &opts.nonce)?;
    let outputs = manifest_entries(&record, "outputs")?;
    if outputs.is_empty() {
        return zb_err(format!(
            "lane has no output manifest: {} (open it with --output PATH)",
            id.as_string()
        ));
    }
    let store_root = store
        .root
        .canonicalize()
        .map_err(|e| format!("{}: {}", store.root.display(), os_error_text(&e)))?;
    // When the lane names the finding it serves, outputs may only land inside
    // that finding's directory, so a manifest can never overwrite other store
    // state (lanes, hunts, programs, another finding). Strict: an
    // unresolvable finding refuses the submit instead of widening the scope,
    // and the finding base must itself stay inside the store (it can be a
    // symlink), so the two scopes are intersected, never swapped.
    let finding_base = match lane_finding(&record) {
        Some(reference) => {
            let path = store
                .resolve_finding(&reference)
                .map_err(|e| format!("cannot scope outputs to source_event.finding: {}", e))?;
            let dir = path.clone();
            let canon = dir
                .canonicalize()
                .map_err(|e| format!("{}: {}", dir.display(), os_error_text(&e)))?;
            if !is_relative_to(&canon, &store_root) {
                return zb_err(format!(
                    "cannot scope outputs to source_event.finding: {} resolves outside the store",
                    mask_value_str(&reference)
                ));
            }
            Some(canon)
        }
        None => None,
    };
    let from = PathBuf::from(&opts.from);
    let from_canon = from
        .canonicalize()
        .map_err(|e| format!("--from {}: {}", from.display(), os_error_text(&e)))?;
    // Verify every output first: one mismatch writes nothing.
    let mut writes: Vec<(PathBuf, String, Vec<u8>, String)> = vec![];
    for entry in &outputs {
        let rel = manifest_entry_path(entry, "outputs")?;
        let local = from.join(&rel);
        let md = std::fs::symlink_metadata(&local)
            .map_err(|_| format!("expected output missing in --from: {}", rel))?;
        if md.file_type().is_symlink() || !md.is_file() {
            return zb_err(format!(
                "expected output must be a regular file, not a symlink: {}",
                rel
            ));
        }
        let local_canon = local
            .canonicalize()
            .map_err(|e| format!("{}: {}", rel, os_error_text(&e)))?;
        if !is_relative_to(&local_canon, &from_canon) {
            return zb_err(format!("path escapes --from: {}", mask_value_str(&rel)));
        }
        let data =
            std::fs::read(&local_canon).map_err(|e| format!("{}: {}", rel, os_error_text(&e)))?;
        let hash = sha256_hex(&data);
        if let Some(expected) = manifest_entry_hash(entry) {
            if expected != hash {
                return zb_err(format!(
                    "hash mismatch for output {}: recorded {}, local {}",
                    rel, expected, hash
                ));
            }
        }
        let target = store_rooted(store, &rel)?;
        if let Ok(md) = std::fs::symlink_metadata(&target) {
            if md.file_type().is_symlink() {
                return zb_err(format!(
                    "output path is a symlink; submit the link target instead: {}",
                    mask_value_str(&rel)
                ));
            }
            if md.is_dir() {
                return zb_err(format!(
                    "output path is a directory: {}",
                    mask_value_str(&rel)
                ));
            }
        }
        match &finding_base {
            Some(base) => {
                ensure_parent_within(&target, base, "output outside source_event.finding")?
            }
            None => ensure_parent_within(&target, &store_root, "output")?,
        }
        writes.push((target, rel, data, hash));
    }
    // Outputs inside a record may be files a client is uploading.
    let record_locks = lock_records_of(store, writes.iter().map(|w| w.0.as_path()))?;
    for (target, _, data, _) in &writes {
        atomic_write_bytes(target, data)?;
    }
    drop(record_locks);
    let mut updated: Vec<Value> = vec![];
    for (index, entry) in outputs.iter().enumerate() {
        let mut entry = entry.clone();
        if let Some((_, _, data, hash)) = writes.get(index) {
            obj_mut(&mut entry)?.insert("sha256".to_string(), Value::String(hash.clone()));
            obj_mut(&mut entry)?.insert("bytes".to_string(), Value::from(data.len() as i64));
        }
        updated.push(entry);
    }
    obj_mut(&mut record)?.insert("outputs".to_string(), Value::Array(updated));
    validate_lane_record(&record)?;
    save_json(&path, &record)?;
    append_lane_event(
        store,
        &id,
        "submit",
        Some(&get_str(&claim, "agent").unwrap_or_default()),
        Some(&get_str(&claim, "machine").unwrap_or_default()),
        Some(opts.nonce.trim()),
        claim.get("attempt").and_then(|v| v.as_i64()),
        make_obj(vec![
            ("outputs", Value::from(writes.len() as i64)),
            (
                "hashes",
                Value::Array(writes.iter().map(|w| Value::String(w.3.clone())).collect()),
            ),
        ]),
    )?;
    println!(
        "submitted {} output(s) for {}",
        writes.len(),
        id.as_string()
    );
    Ok(0)
}

// ---------------------------------------------------------------- stats

pub const LANE_STATS_GROUPS: &[&str] = &["agent", "machine", "kind", "day"];

pub struct StatsOpts {
    pub since: Option<String>,
    pub group_by: Option<String>,
    pub as_json: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StatsCounters {
    claims: i64,
    completions: i64,
    blocked: i64,
    expired: i64,
    working_seconds: i64,
}

fn stats_group_key(event: &Value, group_by: Option<&str>) -> Option<String> {
    match group_by? {
        "agent" => get_str(event, "agent"),
        "machine" => get_str(event, "machine"),
        "kind" => get_str(event, "kind"),
        "day" => get_str(event, "ts").and_then(|ts| ts.split('T').next().map(|d| d.to_string())),
        _ => None,
    }
}

/// One key per claim attempt: the release and expire events carry the same
/// lane, nonce and attempt, so working time pairs without trusting clocks
/// across records.
fn claim_event_key(event: &Value) -> String {
    format!(
        "{}|{}|{}",
        get_str(event, "lane").unwrap_or_default(),
        get_str(event, "nonce").unwrap_or_default(),
        event.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0)
    )
}

fn format_working(seconds: i64) -> String {
    let s = seconds.max(0);
    if s >= 86400 {
        format!("{}d{}h", s / 86400, (s % 86400) / 3600)
    } else if s >= 3600 {
        format!("{}h{}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m{}s", s / 60, s % 60)
    } else {
        format!("{}s", s)
    }
}

fn lane_stats_rows(store: &Store, opts: &StatsOpts) -> Res<Vec<(Option<String>, StatsCounters)>> {
    let group_by = opts.group_by.as_deref();
    if let Some(group) = group_by {
        if !LANE_STATS_GROUPS.contains(&group) {
            return zb_err(format!(
                "invalid lane stats --group-by: {} (allowed: {})",
                mask_value_str(group),
                LANE_STATS_GROUPS.join(", ")
            ));
        }
    }
    let cutoff = match &opts.since {
        Some(text) => {
            let seconds = parse_since(text)?;
            let delta = chrono::Duration::try_seconds(seconds)
                .ok_or_else(|| format!("--since is too large: {}", mask_value_str(text)))?;
            Some(
                now_utc()
                    .checked_sub_signed(delta)
                    .ok_or_else(|| format!("--since is too large: {}", mask_value_str(text)))?,
            )
        }
        None => None,
    };
    let text = match std::fs::read_to_string(lane_events_path(store)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return zb_err(os_error_text(&e)),
    };
    let mut rows: std::collections::BTreeMap<String, StatsCounters> = Default::default();
    // In-flight claims: claim key -> (claimed_at, group at claim time).
    let mut active: std::collections::BTreeMap<String, (chrono::DateTime<chrono::Utc>, String)> =
        Default::default();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ts) = get_str(&event, "ts").and_then(|s| parse_ts(&s).ok()) else {
            continue;
        };
        if let Some(cutoff) = cutoff {
            if ts < cutoff {
                continue;
            }
        }
        match get_str(&event, "action").unwrap_or_default().as_str() {
            "claim" => {
                let group = stats_group_key(&event, group_by).unwrap_or_default();
                rows.entry(group.clone()).or_default().claims += 1;
                active.insert(claim_event_key(&event), (ts, group));
            }
            "release" => {
                let outcome = event.get("data").and_then(|d| get_str(d, "outcome"));
                let (start, group) = match active.remove(&claim_event_key(&event)) {
                    Some((start, group)) => (Some(start), group),
                    None => (None, stats_group_key(&event, group_by).unwrap_or_default()),
                };
                let row = rows.entry(group).or_default();
                if let Some(start) = start {
                    row.working_seconds += (ts - start).num_seconds().max(0);
                }
                match outcome.as_deref() {
                    Some("done") => row.completions += 1,
                    Some("blocked") => row.blocked += 1,
                    _ => {}
                }
            }
            "expire" => {
                active.remove(&claim_event_key(&event));
                let group = stats_group_key(&event, group_by).unwrap_or_default();
                rows.entry(group).or_default().expired += 1;
            }
            _ => {}
        }
    }
    let grouped = group_by.is_some();
    Ok(rows
        .into_iter()
        .map(|(group, counters)| (if grouped { Some(group) } else { None }, counters))
        .collect())
}

pub fn cmd_lane_stats(store: &Store, opts: StatsOpts) -> Res<i32> {
    let rows = lane_stats_rows(store, &opts)?;
    if opts.as_json {
        let out: Vec<Value> = rows
            .iter()
            .map(|(group, c)| {
                make_obj(vec![
                    (
                        "group",
                        group.clone().map(Value::String).unwrap_or(Value::Null),
                    ),
                    ("claims", Value::from(c.claims)),
                    ("completions", Value::from(c.completions)),
                    ("blocked", Value::from(c.blocked)),
                    ("expired", Value::from(c.expired)),
                    ("working_seconds", Value::from(c.working_seconds)),
                ])
            })
            .collect();
        print_json(&Value::Array(out));
        return Ok(0);
    }
    println!("group\tclaims\tcompletions\tblocked\texpired\tworking");
    for (group, c) in &rows {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            group.clone().unwrap_or_else(|| "all".to_string()),
            c.claims,
            c.completions,
            c.blocked,
            c.expired,
            format_working(c.working_seconds)
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------- load

pub struct LoadOpts {
    pub as_json: bool,
}

/// Per-machine live lane load: one row per machine named by a claim (plus
/// `-` for claims without one), live claims split into working and claimed,
/// and expired claims counted apart because their lane is claimable again.
pub fn machine_load(records: &[Value], now: chrono::DateTime<chrono::Utc>) -> Vec<Value> {
    let mut rows: std::collections::BTreeMap<String, [i64; 4]> = Default::default();
    for record in records {
        let Some(claim) = record.get("claim").filter(|c| !c.is_null()) else {
            continue;
        };
        let machine = get_str(claim, "machine")
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "-".to_string());
        let row = rows.entry(machine).or_default();
        match display_state(record, false, now).as_str() {
            "working" => {
                row[0] += 1;
                row[1] += 1;
            }
            "claimed" => {
                row[0] += 1;
                row[2] += 1;
            }
            "expired" => row[3] += 1,
            // A leftover claim on a done/blocked/cancelled lane is not load.
            _ => {}
        }
    }
    rows.into_iter()
        .map(|(machine, [live, working, claimed, expired])| {
            make_obj(vec![
                ("machine", Value::String(machine)),
                ("live", Value::from(live)),
                ("working", Value::from(working)),
                ("claimed", Value::from(claimed)),
                ("expired", Value::from(expired)),
            ])
        })
        .collect()
}

pub fn cmd_lane_load(store: &Store, opts: LoadOpts) -> Res<i32> {
    let (records, malformed) = lane_records(store);
    for bad in &malformed {
        eprintln!("zb lane load: {}", bad);
    }
    let records: Vec<Value> = records.into_iter().map(|(_, record)| record).collect();
    let rows = machine_load(&records, now_utc());
    if opts.as_json {
        print_json(&Value::Array(rows));
        return Ok(0);
    }
    println!("machine\tlive\tworking\tclaimed\texpired");
    for row in &rows {
        println!(
            "{}\t{}\t{}\t{}\t{}",
            row["machine"].as_str().unwrap_or("-"),
            row["live"],
            row["working"],
            row["claimed"],
            row["expired"]
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------- program mirror

pub(crate) fn hunt_program_ref(store: &Store, hunt: &str) -> Option<String> {
    let path = store.root.join("hunts").join(hunt).join("hunt.json");
    store
        .read_record(&path)
        .ok()
        .and_then(|record| get_str(&record, "program"))
}

fn lane_finding(record: &Value) -> Option<String> {
    record
        .get("source_event")
        .and_then(|source| get_str(source, "finding"))
}

/// Mirror a lane lifecycle event into the hunt program's event log so
/// existing command hooks and the Discord preset fire. The nonce never leaves
/// the lane log: it is a fencing token, not something a hook payload needs.
fn mirror_lane_event(
    store: &Store,
    id: &LaneId,
    event: &str,
    mut data: Value,
    finding: Option<String>,
) {
    let Some(program) = hunt_program_ref(store, &id.hunt) else {
        return;
    };
    // The event's finding field is the id inside the program; the full ref
    // travels in data, as notify events do.
    let finding_id = finding.as_ref().map(|full| {
        let slug = full.rsplit('/').next().unwrap_or(full).to_string();
        if let Some(obj) = data.as_object_mut() {
            obj.insert("finding".to_string(), Value::String(full.clone()));
        }
        slug
    });
    if let Err(e) = append_event(
        store,
        Some(&program),
        event,
        Some(data),
        finding_id.as_deref(),
    ) {
        eprintln!("zb lane: could not mirror {} event: {}", event, e);
    }
}

/// The lane_done/lane_blocked payload shared by a direct release and the
/// parent rollup, so hooks see the same event either way.
fn mirror_lane_outcome(
    store: &Store,
    id: &LaneId,
    record: &Value,
    event: &str,
    agent: &str,
    machine: &str,
    attempt: Option<i64>,
    note: Option<String>,
) {
    mirror_lane_event(
        store,
        id,
        event,
        make_obj(vec![
            ("lane", Value::String(id.as_string())),
            ("kind", Value::String(id.kind.clone())),
            ("agent", Value::String(agent.to_string())),
            ("machine", Value::String(machine.to_string())),
            ("attempt", attempt.map(Value::from).unwrap_or(Value::Null)),
            ("note", note.map(Value::String).unwrap_or(Value::Null)),
        ]),
        lane_finding(record),
    );
}

// ---------------------------------------------------------------- doctor

/// Lane checks for zb doctor: malformed records, expired claims, orphan
/// locks and part lanes whose parent is missing or done. A missing lanes
/// directory is fine.
pub fn lane_doctor_problems(root: &Path) -> (Vec<String>, Vec<String>) {
    let mut errors: Vec<String> = vec![];
    let mut warnings: Vec<String> = vec![];
    let lanes = root.join("lanes");
    if !lanes.is_dir() {
        return (errors, warnings);
    }
    let events = lanes.join("events.jsonl");
    if events.is_file() {
        let text = std::fs::read_to_string(&events).unwrap_or_default();
        for (idx, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue; // named by the generic JSONL scan
            };
            for key in ["ts", "lane", "hunt", "kind", "action"] {
                if !value_is_truthy(obj_get(&event, key)) {
                    errors.push(format!(
                        "{}:{}: missing required key '{}'",
                        events.strip_prefix(root).unwrap_or(&events).display(),
                        idx + 1,
                        key
                    ));
                }
            }
            if let Some(action) = get_str(&event, "action") {
                if !LANE_EVENT_ACTIONS.contains(&action.as_str()) {
                    errors.push(format!(
                        "{}:{}: unknown lane event action: {}",
                        events.strip_prefix(root).unwrap_or(&events).display(),
                        idx + 1,
                        mask_value_str(&action)
                    ));
                }
            }
        }
    }
    let now = now_utc();
    let mut records: std::collections::BTreeMap<String, Value> = Default::default();
    for path in glob_rel(&lanes, "*/*.json") {
        if !path.is_file() {
            continue;
        }
        let rel_path = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        // Invalid JSON is named by the generic JSON scan; only schema here.
        let Ok(value) = read_json(&path) else {
            continue;
        };
        if let Err(msg) = validate_lane_record(&value) {
            errors.push(format!("{}: malformed lane record: {}", rel_path, msg));
            continue;
        }
        let lane = get_str(&value, "lane").unwrap_or_default();
        let expected = match parse_lane_id(&lane) {
            Ok(id) => lanes
                .join(&id.hunt)
                .join(format!("{}.json", id.file_stem())),
            Err(_) => lanes.join(&lane).with_extension("json"),
        };
        if path != expected {
            errors.push(format!(
                "{}: lane record path does not match id {}",
                rel_path, lane
            ));
        }
        if let Some(claim) = value.get("claim").filter(|c| !c.is_null()) {
            if claim_expired(claim, now) {
                warnings.push(format!(
                    "{}: expired claim by {} (attempt {}, lease ended {})",
                    rel_path,
                    get_str(claim, "agent").unwrap_or_default(),
                    claim.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0),
                    get_str(claim, "lease_until").unwrap_or_default()
                ));
            }
        }
        records.insert(lane, value);
    }
    for (lane, record) in &records {
        if let Some(parent) = get_str(record, "parent") {
            match records.get(&parent) {
                None => warnings.push(format!(
                    "lanes/{}.json: parent lane missing: {}",
                    lane, parent
                )),
                // A finished split has a done parent and done parts; a part
                // left open under a done parent is the inconsistent case.
                Some(p)
                    if get_str(p, "state").as_deref() == Some("done")
                        && get_str(record, "state").as_deref() != Some("done") =>
                {
                    warnings.push(format!(
                        "lanes/{}.json: parent lane is done but this part is not: {}",
                        lane, parent
                    ))
                }
                _ => {}
            }
        }
    }
    for path in glob_rel(&lanes, "*/*.lock") {
        if !path.is_file() {
            continue;
        }
        if !path.with_extension("json").is_file() {
            warnings.push(format!(
                "{}: orphan lock (no lane record)",
                path.strip_prefix(root).unwrap_or(&path).display()
            ));
        }
    }
    (errors, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lane_ids_reject_traversal_and_bad_tokens() {
        let ok = parse_lane_id("2026-12-13-h1-x/video").unwrap();
        assert_eq!(ok.hunt, "2026-12-13-h1-x");
        assert_eq!(ok.kind, "video");
        assert_eq!(ok.as_string(), "2026-12-13-h1-x/video");
        assert!(parse_lane_id("lane1/poc-2").is_ok());
        for bad in [
            "",
            "video",
            "lane1/",
            "/video",
            "lane1//video",
            "../video",
            "lane1/../video",
            "lane1/..",
            "lane1/Video",
            "lane1/vid eo",
            "lane1/video/extra",
            "/abs/video",
            "lane1/.hidden",
            "lane1/video#0/2",
            "lane1/video#3/2",
            "lane1/video#1/0",
            "lane1/video#1",
            "lane1/video#1/",
            "lane1/video#/2",
            "lane1/video#x/2",
            "lane1/video#1/x",
            "lane1/video#1/2/3",
            "lane1/video-p1-2",
        ] {
            assert!(parse_lane_id(bad).is_err(), "{bad:?}");
        }
        let split = parse_lane_id("lane1/video#2/3").unwrap();
        assert_eq!(split.kind, "video");
        assert_eq!(split.part, Some(PartRef { index: 2, total: 3 }));
        assert_eq!(split.as_string(), "lane1/video#2/3");
        assert_eq!(split.file_stem(), "video-p2-3");
        assert_eq!(split.parent_id().unwrap().as_string(), "lane1/video");
        assert_eq!(parse_lane_id("lane1/video").unwrap().file_stem(), "video");
    }

    #[test]
    fn lane_settings_default_and_override() {
        let defaults = lane_settings(&Value::Object(Map::new())).unwrap();
        assert_eq!(defaults.default_ttl_seconds, 7200);
        assert_eq!(defaults.heartbeat_seconds, 300);
        assert_eq!(defaults.stale_lock_seconds, 60);
        assert_eq!(defaults.watch_poll_seconds, 2);
        let configured = lane_settings(&serde_json::json!({
            "lanes": {"default_ttl_seconds": 90, "stale_lock_seconds": 5, "watch_poll_seconds": 1}
        }))
        .unwrap();
        assert_eq!(configured.default_ttl_seconds, 90);
        assert_eq!(configured.heartbeat_seconds, 300);
        assert_eq!(configured.stale_lock_seconds, 5);
        assert_eq!(configured.watch_poll_seconds, 1);
        assert!(lane_settings(&serde_json::json!({"lanes": {"default_ttl_seconds": 0}})).is_err());
        assert!(lane_settings(&serde_json::json!({"lanes": {"watch_poll_seconds": 0}})).is_err());
        assert!(lane_settings(&serde_json::json!({"lanes": []})).is_err());
        let max = lane_settings(&serde_json::json!({
            "lanes": {"default_ttl_seconds": LANE_MAX_TTL_SECONDS}
        }))
        .unwrap();
        assert_eq!(max.default_ttl_seconds, LANE_MAX_TTL_SECONDS);
        for over in [LANE_MAX_TTL_SECONDS + 1, i64::MAX] {
            let err = lane_settings(&serde_json::json!({
                "lanes": {"default_ttl_seconds": over}
            }))
            .err()
            .unwrap();
            assert!(err.contains("default_ttl_seconds"), "{}", err);
        }
    }

    #[test]
    fn ttl_units_parse_and_reject() {
        assert_eq!(parse_ttl("2h").unwrap(), 7200);
        assert_eq!(parse_ttl("30m").unwrap(), 1800);
        assert_eq!(parse_ttl("90s").unwrap(), 90);
        assert_eq!(parse_ttl("1d").unwrap(), 86400);
        assert_eq!(parse_ttl("45").unwrap(), 45);
        assert_eq!(parse_ttl("30d").unwrap(), LANE_MAX_TTL_SECONDS);
        for bad in [
            "",
            "0",
            "0s",
            "-5m",
            "2x",
            "h",
            "1.5h",
            "31d",
            "1000000000000000",
            "9223372036854775807",
        ] {
            assert!(parse_ttl(bad).is_err(), "{bad:?}");
        }
        let err = parse_ttl("9223372036854775807").err().unwrap();
        assert!(err.contains("too large"), "{}", err);
        // Even a hostile stored ttl cannot overflow the lease arithmetic.
        let now = chrono::Utc::now();
        assert!(lease_deadline(now, i64::MAX).is_err());
    }

    #[test]
    fn record_validation_pins_the_v1_schema() {
        let id = LaneId::base("lane1", "video");
        let record = new_lane_record(&id, "normal", None, vec![], None);
        validate_lane_record(&record).unwrap();
        for field in [
            "version",
            "lane",
            "hunt",
            "kind",
            "part",
            "parent",
            "state",
            "priority",
            "created_at",
            "source_event",
            "requires",
            "claim",
            "progress",
            "inputs",
            "outputs",
            "result",
        ] {
            assert!(record.get(field).is_some(), "schema field {field}");
        }
        let mut bad = record.clone();
        bad.as_object_mut()
            .unwrap()
            .insert("version".into(), Value::from(2));
        assert!(validate_lane_record(&bad).is_err());
        let mut bad = record.clone();
        bad.as_object_mut()
            .unwrap()
            .insert("state".into(), Value::String("sleeping".into()));
        assert!(validate_lane_record(&bad).is_err());
        let mut bad = record.clone();
        bad.as_object_mut()
            .unwrap()
            .insert("lane".into(), Value::String("../video".into()));
        assert!(validate_lane_record(&bad).is_err());
    }

    #[test]
    fn manifest_paths_are_store_relative() {
        assert_eq!(
            check_store_relative_path("findings/hackerone/acme/x/POC.mp4").unwrap(),
            "findings/hackerone/acme/x/POC.mp4"
        );
        for bad in ["", "/abs/path", "../outside", "a/../b", "./x", ".."] {
            assert!(check_store_relative_path(bad).is_err(), "{bad:?}");
        }
        let err = check_store_relative_path("../outside").err().unwrap();
        assert!(err.contains("store-relative"), "{}", err);
    }

    #[test]
    fn working_time_formats_in_coarse_units() {
        assert_eq!(format_working(0), "0s");
        assert_eq!(format_working(45), "45s");
        assert_eq!(format_working(90), "1m30s");
        assert_eq!(format_working(3600), "1h0m");
        assert_eq!(format_working(3725), "1h2m");
        assert_eq!(format_working(90000), "1d1h");
        assert_eq!(format_working(-5), "0s");
    }

    #[test]
    fn expiry_window_is_a_quarter_capped_at_fifteen_minutes() {
        assert_eq!(expiry_window(7200), 900);
        assert_eq!(expiry_window(1800), 450);
        assert_eq!(expiry_window(8), 2);
        assert_eq!(expiry_window(0), 0);
    }

    #[test]
    fn expired_claims_are_claimable_and_fresh_ones_are_not() {
        let now = now_utc();
        let id = LaneId::base("lane1", "video");
        let mut record = new_lane_record(&id, "normal", None, vec![], None);
        assert!(claim_eligible(&record, now));
        let claim = make_obj(vec![
            ("agent", Value::String("a/b".into())),
            ("machine", Value::String("a".into())),
            ("nonce", Value::String("n1".into())),
            ("attempt", Value::from(1)),
            ("claimed_at", Value::String(fmt_ts(&now))),
            ("heartbeat_at", Value::String(fmt_ts(&now))),
            (
                "lease_until",
                Value::String(lease_deadline(now, 60).unwrap()),
            ),
            ("ttl_seconds", Value::from(60)),
        ]);
        record
            .as_object_mut()
            .unwrap()
            .insert("claim".into(), claim);
        record
            .as_object_mut()
            .unwrap()
            .insert("state".into(), Value::String("claimed".into()));
        assert!(!claim_eligible(&record, now));
        let later = now + chrono::Duration::seconds(61);
        assert!(claim_eligible(&record, later));
        record
            .as_object_mut()
            .unwrap()
            .insert("state".into(), Value::String("done".into()));
        assert!(
            !claim_eligible(&record, later),
            "terminal lanes stay closed"
        );
    }

    fn test_claim(now: chrono::DateTime<chrono::Utc>, agent: &str, nonce: &str, ttl: i64) -> Value {
        make_obj(vec![
            ("agent", Value::String(agent.into())),
            ("machine", Value::String("m1".into())),
            ("nonce", Value::String(nonce.into())),
            ("attempt", Value::from(1)),
            ("claimed_at", Value::String(fmt_ts(&now))),
            ("heartbeat_at", Value::String(fmt_ts(&now))),
            (
                "lease_until",
                Value::String(lease_deadline(now, ttl).unwrap()),
            ),
            ("ttl_seconds", Value::from(ttl)),
        ])
    }

    #[test]
    fn focus_is_trimmed_lowercased_and_shape_checked() {
        assert_eq!(normalize_focus("  IDOR ").unwrap(), "idor");
        assert_eq!(normalize_focus("poc-video").unwrap(), "poc-video");
        assert_eq!(normalize_focus("api2").unwrap(), "api2");
        assert_eq!(
            normalize_focus(&"a".repeat(LANE_FOCUS_MAX_CHARS))
                .unwrap()
                .len(),
            48
        );
        assert_eq!(normalize_focus_filter(" IDOR "), "idor");
        for bad in ["", "   ", "-idor", "id or", "idor_", "id/or", "idor!", "é"] {
            assert!(normalize_focus(bad).is_err(), "{bad:?}");
        }
        let long = "a".repeat(LANE_FOCUS_MAX_CHARS + 1);
        assert!(normalize_focus(&long).is_err(), "focus is capped");
        let err = normalize_focus("-idor").err().unwrap();
        assert!(err.contains("invalid focus"), "{}", err);
    }

    #[test]
    fn title_is_one_trimmed_line_and_refuses_secrets() {
        assert_eq!(
            normalize_title("  IDOR on export  ").unwrap(),
            Some("IDOR on export".into())
        );
        assert_eq!(normalize_title("   ").unwrap(), None);
        for bad in ["two\nlines", "tab\there", "bell\u{7}"] {
            assert!(normalize_title(bad).is_err(), "{bad:?}");
        }
        let err = normalize_title("token ghp_abcdefgh1234").err().unwrap();
        assert!(
            err.contains("refusing to write secret-looking data"),
            "{}",
            err
        );
    }

    #[test]
    fn old_records_read_as_absent_and_new_fields_validate() {
        let id = LaneId::base("lane1", "video");
        // A v1 record written before focus/title/handoff existed.
        let old = new_lane_record(&id, "normal", None, vec![], None);
        let mut old = old.as_object().unwrap().clone();
        for key in ["focus", "title", "handoff"] {
            old.remove(key);
        }
        let old = Value::Object(old);
        validate_lane_record(&old).unwrap();
        assert!(old.get("focus").is_none());
        // Additive fields at their valid shapes.
        let now = now_utc();
        let mut good = old.clone();
        good["focus"] = json!("idor");
        good["title"] = json!("IDOR on export");
        good["handoff"] = json!({"note": "next: export", "by": "a/x", "at": fmt_ts(&now)});
        good["future_field"] = json!({"kept": true});
        validate_lane_record(&good).unwrap();
        // Invalid stored shapes are named, not silently ignored.
        for (key, value) in [
            ("focus", json!("IDOR")),
            ("focus", json!("-idor")),
            ("focus", json!(7)),
            ("title", json!(" two ")),
            ("title", json!("two\nlines")),
            ("title", json!(false)),
            ("handoff", json!({"by": "a/x", "at": fmt_ts(&now)})),
            (
                "handoff",
                json!({"note": "n", "by": "", "at": fmt_ts(&now)}),
            ),
            ("handoff", json!({"note": "n", "by": "a/x", "at": "soon"})),
            (
                "handoff",
                json!({"note": "n", "by": "a/x", "at": fmt_ts(&now), "x": 1}),
            ),
            ("handoff", json!("note")),
        ] {
            let mut bad = good.clone();
            bad[key] = value.clone();
            assert!(validate_lane_record(&bad).is_err(), "{}={}", key, value);
        }
    }

    #[test]
    fn last_activity_is_the_newest_record_timestamp() {
        let id = LaneId::base("lane1", "video");
        let mut record = new_lane_record(&id, "normal", None, vec![], None);
        record["created_at"] = json!("2026-01-01T00:00:00Z");
        assert_eq!(last_activity_at(&record).unwrap(), "2026-01-01T00:00:00Z");
        record["progress"] = json!({"updated_at": "2026-01-02T00:00:00Z"});
        record["result"] = json!({"outcome": "parked", "at": "2026-01-03T00:00:00Z"});
        record["handoff"] = json!({"note": "n", "by": "a", "at": "2026-01-04T00:00:00Z"});
        record["claim"] = json!({"heartbeat_at": "2026-01-02T12:00:00Z"});
        assert_eq!(last_activity_at(&record).unwrap(), "2026-01-04T00:00:00Z");
        // Unparseable timestamps are ignored rather than trusted.
        record["handoff"]["at"] = json!("not a time");
        assert_eq!(last_activity_at(&record).unwrap(), "2026-01-03T00:00:00Z");
    }

    #[test]
    fn display_state_overlays_expired_and_split() {
        let now = now_utc();
        let id = LaneId::base("lane1", "video");
        let mut record = new_lane_record(&id, "normal", None, vec![], None);
        assert_eq!(display_state(&record, false, now), "open");
        assert_eq!(display_state(&record, true, now), "split");
        record["state"] = json!("working");
        record["claim"] = test_claim(now, "a/x", "n1", 60);
        assert_eq!(display_state(&record, false, now), "working");
        let later = now + chrono::Duration::seconds(61);
        assert_eq!(display_state(&record, false, later), "expired");
        // A done lane with a leftover claim is not shown as expired work.
        record["state"] = json!("done");
        assert_eq!(display_state(&record, false, later), "done");
    }

    #[test]
    fn display_state_derives_working_from_claim_activity() {
        let now = now_utc();
        let id = LaneId::base("lane1", "video");
        let mut record = new_lane_record(&id, "normal", None, vec![], None);
        record["state"] = json!("claimed");
        record["claim"] = test_claim(now, "a/x", "n1", 600);
        // Claimed with no activity since the claim: claimed, not working.
        assert_eq!(display_state(&record, false, now), "claimed");
        let after = fmt_ts(&(now + chrono::Duration::seconds(5)));
        // Each activity kind stamped after the claim flips the display.
        for (kind, stamp) in [
            ("heartbeat", json!({"claim": {"heartbeat_at": after}})),
            ("progress", json!({"progress": {"updated_at": after}})),
            (
                "result",
                json!({"result": {"outcome": "blocked", "at": after}}),
            ),
            (
                "handoff",
                json!({"handoff": {"note": "n", "by": "a", "at": after}}),
            ),
        ] {
            let mut active = record.clone();
            for (key, value) in stamp.as_object().unwrap() {
                if key == "claim" {
                    active["claim"]["heartbeat_at"] = value["heartbeat_at"].clone();
                } else {
                    active[key] = value.clone();
                }
            }
            assert_eq!(display_state(&active, false, now), "working", "{}", kind);
            // Expiry wins over derived working, and a split parent stays split.
            let later = now + chrono::Duration::seconds(601);
            assert_eq!(display_state(&active, false, later), "expired", "{}", kind);
            assert_eq!(display_state(&active, true, now), "split", "{}", kind);
        }
        // A handoff left by a previous attempt is older than the claim: no flip.
        record["handoff"] =
            json!({"note": "old", "by": "a", "at": fmt_ts(&(now - chrono::Duration::seconds(60)))});
        assert_eq!(display_state(&record, false, now), "claimed");
        // The old progress-call path still shows working (stored state).
        record["state"] = json!("working");
        record["handoff"] = Value::Null;
        assert_eq!(display_state(&record, false, now), "working");
    }

    #[test]
    fn board_note_prefers_handoff_then_progress_then_result_then_parts() {
        let now = now_utc();
        let id = LaneId::base("lane1", "video");
        let mut entry = board_entry(
            new_lane_record(&id, "normal", None, vec![], None),
            id.clone(),
            None,
            false,
            None,
            now,
        );
        assert_eq!(entry.board_note(), "-");
        entry.parts = Some((1, 3));
        assert_eq!(entry.board_note(), "1/3 done");
        entry.record["result"] = json!({"outcome": "parked", "note": "parked note"});
        assert_eq!(entry.board_note(), "parked note");
        entry.record["progress"] = json!({"note": "progress note"});
        assert_eq!(entry.board_note(), "progress note");
        entry.record["handoff"] = json!({"note": "handoff note", "by": "a", "at": fmt_ts(&now)});
        assert_eq!(entry.board_note(), "handoff note");
    }

    #[test]
    fn board_text_line_has_fourteen_fixed_columns() {
        let now = now_utc();
        let id = LaneId::base("lane1", "video");
        let bare = board_entry(
            new_lane_record(&id, "normal", None, vec![], None),
            id.clone(),
            None,
            false,
            None,
            now,
        );
        let bare_line = bare.text_line();
        let columns: Vec<&str> = bare_line.split('\t').collect();
        assert_eq!(columns.len(), 14, "{:?}", columns);
        assert_eq!(columns[0], "lane1/video");
        assert_eq!(columns[1], "open");
        assert_eq!(columns[2], "-");
        assert_eq!(columns[3], "open");
        assert_eq!(columns[4], "-");
        assert_eq!(columns[10], "1");
        assert_eq!(columns[11], "-");
        assert_eq!(columns[13], "-");

        let mut record = new_lane_record(&id, "high", None, vec![], None);
        record["focus"] = json!("idor");
        record["title"] = json!("IDOR on export");
        record["state"] = json!("working");
        record["claim"] = test_claim(now, "a/x", "n1", 60);
        record["progress"] = json!({"note": "half\tway\u{1b}[31m\nred\u{7}"});
        let entry = board_entry(record, id, Some("acme".into()), false, Some((1, 2)), now);
        let line = entry.text_line();
        let columns: Vec<&str> = line.split('\t').collect();
        assert_eq!(columns.len(), 14, "{:?}", columns);
        assert_eq!(columns[4], "acme");
        assert_eq!(columns[5], "idor");
        assert_eq!(columns[8], "IDOR on export");
        assert!(parse_ts(columns[9]).is_ok(), "{}", columns[9]);
        assert_eq!(columns[10], "0");
        assert!(columns[11].parse::<i64>().unwrap() > 0);
        assert_eq!(
            columns[13], "half way [31m red ",
            "every control char (tab, ESC, newline, BEL) becomes one space"
        );
        assert!(
            columns.iter().all(|c| c.chars().all(|ch| !ch.is_control())),
            "no control char survives: {:?}",
            columns
        );
    }

    #[test]
    fn board_json_row_is_additive_and_carries_derived_fields() {
        let now = now_utc();
        let id = LaneId::base("lane1", "video");
        let mut record = new_lane_record(&id, "normal", None, vec![], None);
        record["future_field"] = json!({"kept": true});
        let entry = board_entry(record, id, Some("acme".into()), false, None, now);
        let row = entry.json_row();
        assert_eq!(row["future_field"], json!({"kept": true}));
        assert_eq!(row["focus"], Value::Null);
        assert_eq!(row["title"], Value::Null);
        assert_eq!(row["handoff"], Value::Null);
        assert_eq!(row["program"], json!("acme"));
        assert_eq!(row["available"], json!(true));
        assert_eq!(row["display_state"], json!("open"));
        assert_eq!(row["focus_overlap"], json!(false));
        assert_eq!(row["parts"], Value::Null);
        assert!(row["last_activity_at"].is_string());
        assert!(row.get("expires_in_seconds").is_none());
    }

    #[test]
    fn assignment_events_are_deduped_per_claim_identity() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/lane-assignment")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir);
        store.init().unwrap();
        let id = LaneId::base("lane1", "video");
        let lease = "2026-12-17T12:00:00Z";
        let first = enqueue_assignment_event(
            &store, &id, "hunter-a", "machine-a", 1, "nonce-1", lease,
        )
        .unwrap();
        assert!(first.is_some());
        // A replay of the same claim identity is dropped, not queued twice.
        let again = enqueue_assignment_event(
            &store, &id, "hunter-a", "machine-a", 1, "nonce-1", lease,
        )
        .unwrap();
        assert_eq!(again, None);
        let page = store.agent_events_poll("hunter-a", None, 100).unwrap();
        let events = page["events"].as_array().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["kind"], json!("assignment"));
        assert_eq!(events[0]["payload"]["lane"], json!("lane1/video"));
        assert_eq!(events[0]["payload"]["agent"], json!("hunter-a"));
        // Addressed: another agent has nothing.
        let other = store.agent_events_poll("hunter-b", None, 100).unwrap();
        assert!(other["events"].as_array().unwrap().is_empty());
        // A new claim (new nonce) is a new assignment.
        let next = enqueue_assignment_event(
            &store, &id, "hunter-a", "machine-a", 2, "nonce-2", lease,
        )
        .unwrap();
        assert!(next.is_some());
    }
}
