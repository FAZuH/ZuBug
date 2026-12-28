use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use rusqlite::params;
use rusqlite::OptionalExtension;
use serde_json::json;
use serde_json::Map;
use serde_json::Value;

use super::active_campaign;
use super::budget;
use super::db_err;
use super::ensure_join;
use super::load_join;
use super::load_machine;
use super::load_settings;
use super::machine_gets_work;
use super::machine_healthy;
use super::machine_ignored_error_id;
use super::machine_stop;
use super::machine_stop_check_in_value;
use super::machine_stop_reason;
use super::model::*;
use super::now_text;
use super::save_machine;
use super::with_conn;
use super::with_tx;
use super::CampaignRow;
use crate::store::Store;

#[derive(Default)]
struct Ready {
    workspace: bool,
    model: bool,
    context_watch: bool,
}

struct SessionReport {
    session: String,
    parent: Option<Value>,
    role: Option<String>,
    state: Option<String>,
    counts: bool,
    tokens: SessionTokens,
}

struct ModelError {
    id: String,
    reason: String,
    detail: String,
}

struct CheckIn {
    machine: String,
    boot_id: Option<String>,
    zb_version: Option<String>,
    ready: Ready,
    campaign: Option<String>,
    sessions: Vec<SessionReport>,
    slots: Vec<String>,
    findings: Vec<String>,
    models: Vec<ModelRef>,
    current_model: Option<ModelRef>,
    model_error: Option<ModelError>,
    warnings: Vec<Value>,
    applied: Vec<String>,
}

struct WrittenCheckIn {
    auto_accept: bool,
    gets_work: bool,
    resolved: Option<(String, String)>,
    gone_slots: Vec<String>,
    model: Value,
    machine_stop: Option<Value>,
}

fn required_string(obj: &Map<String, Value>, key: &str) -> CampaignResult<String> {
    let Some(text) = obj.get(key).and_then(Value::as_str) else {
        return Err(invalid(format!("{key} is required")));
    };
    if text.len() > super::requests::ID_LIMIT {
        return Err(invalid(format!("{key} is too long")));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(invalid(format!("{key} is required")));
    }
    Ok(trimmed.to_string())
}

fn optional_string(obj: &Map<String, Value>, key: &str) -> CampaignResult<Option<String>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            if text.len() > super::requests::ID_LIMIT {
                return Err(invalid(format!("{key} is too long")));
            }
            if text.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(text.clone()))
            }
        }
        Some(_) => Err(invalid(format!("{key} must be a string or null"))),
    }
}

fn parse_string_array(obj: &Map<String, Value>, key: &str) -> CampaignResult<Vec<String>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            super::requests::check_count(key, items.len(), super::requests::MAX_LIST_ITEMS)?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let text = item
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .ok_or_else(|| invalid(format!("{key} entries must be non-empty strings")))?;
                super::requests::check_len(
                    &format!("{key} entry"),
                    text,
                    super::requests::ID_LIMIT,
                )?;
                out.push(text.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(invalid(format!("{key} must be a list of strings"))),
    }
}

fn parse_ready(obj: &Map<String, Value>) -> CampaignResult<Ready> {
    let Some(value) = obj.get("ready") else {
        return Ok(Ready::default());
    };
    if value.is_null() {
        return Ok(Ready::default());
    }
    let Some(map) = value.as_object() else {
        return Err(invalid("ready must be an object"));
    };
    let flag = |key: &str| -> CampaignResult<bool> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(_) => Err(invalid(format!("ready.{key} must be true or false"))),
        }
    };
    Ok(Ready {
        workspace: flag("workspace")?,
        model: flag("model")?,
        context_watch: flag("context_watch")?,
    })
}

fn optional_session_text(entry: &Map<String, Value>, key: &str) -> CampaignResult<Option<String>> {
    match entry.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            super::requests::check_len(
                &format!("sessions[].{key}"),
                text,
                super::requests::ID_LIMIT,
            )?;
            Ok(Some(text.clone()))
        }
        Some(_) => Err(invalid(format!(
            "sessions[].{key} must be a string or null"
        ))),
    }
}

fn parse_sessions(obj: &Map<String, Value>) -> CampaignResult<Vec<SessionReport>> {
    let Some(value) = obj.get("sessions") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = value.as_array() else {
        return Err(invalid("sessions must be a list"));
    };
    super::requests::check_count("sessions", items.len(), super::requests::MAX_LIST_ITEMS)?;
    let mut sessions = Vec::with_capacity(items.len());
    for item in items {
        let Some(entry) = item.as_object() else {
            return Err(invalid("sessions entries must be objects"));
        };
        let session = required_string(entry, "session")?;
        let counts = match entry.get("counts") {
            Some(Value::Bool(flag)) => *flag,
            None | Some(Value::Null) => return Err(invalid("sessions[].counts is required")),
            Some(_) => return Err(invalid("sessions[].counts must be true or false")),
        };
        let parent = optional_session_text(entry, "parent")?.map(|parent| json!(parent));
        let role = optional_session_text(entry, "role")?;
        let state = optional_session_text(entry, "state")?;
        let tokens = match entry.get("tokens") {
            None | Some(Value::Null) => SessionTokens::default(),
            Some(value) => SessionTokens::parse(value)?,
        };
        sessions.push(SessionReport {
            session,
            parent,
            role,
            state,
            counts,
            tokens,
        });
    }
    Ok(sessions)
}

fn parse_warnings(obj: &Map<String, Value>) -> CampaignResult<Vec<Value>> {
    let Some(value) = obj.get("warnings") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = value.as_array() else {
        return Err(invalid("warnings must be a list"));
    };
    super::requests::check_count("warnings", items.len(), super::requests::MAX_LIST_ITEMS)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(entry) = item.as_object() else {
            return Err(invalid("warnings entries must be objects"));
        };
        let value = Value::Object(entry.clone());
        super::requests::check_len(
            "warnings entry",
            &crate::util::compact_json(&value),
            super::requests::TEXT_LIMIT,
        )?;
        let kind = entry
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("warnings[].kind is required"))?;
        if !WARNING_KINDS.contains(&kind) {
            return Err(invalid(format!("warnings[].kind is unknown: {kind}")));
        }
        out.push(value);
    }
    Ok(out)
}

fn parse_models(obj: &Map<String, Value>) -> CampaignResult<Vec<ModelRef>> {
    let Some(value) = obj.get("models") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = value.as_array() else {
        return Err(invalid("models must be a list"));
    };
    super::requests::check_count("models", items.len(), super::requests::MAX_LIST_ITEMS)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(ModelRef::parse(item)?);
    }
    Ok(out)
}

fn parse_current_model(obj: &Map<String, Value>) -> CampaignResult<Option<ModelRef>> {
    match obj.get("current_model") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Ok(Some(ModelRef::parse(value)?)),
    }
}

fn parse_model_error(obj: &Map<String, Value>) -> CampaignResult<Option<ModelError>> {
    let Some(value) = obj.get("model_error") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let Some(entry) = value.as_object() else {
        return Err(invalid("model_error must be an object or null"));
    };
    for key in entry.keys() {
        if !matches!(key.as_str(), "id" | "reason" | "detail") {
            return Err(invalid(format!("unknown field in model_error: {key}")));
        }
    }
    let id = required_string(entry, "id")?;
    let reason = entry
        .get("reason")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("model_error.reason is required"))?;
    if !MODEL_ERROR_REASONS.contains(&reason) {
        return Err(invalid(format!("model_error.reason is invalid: {reason}")));
    }
    let detail = match entry.get("detail") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => {
            super::requests::check_len("model_error.detail", text, super::requests::TEXT_LIMIT)?;
            text.clone()
        }
        Some(_) => return Err(invalid("model_error.detail must be a string")),
    };
    Ok(Some(ModelError {
        id,
        reason: reason.to_string(),
        detail,
    }))
}

fn parse_check_in(body: &Value) -> CampaignResult<CheckIn> {
    let Some(obj) = body.as_object() else {
        return Err(invalid("check-in body must be a JSON object"));
    };
    let machine = required_string(obj, "machine")?;
    let sessions = parse_sessions(obj)?;
    let slots = parse_string_array(obj, "slots")?;
    let findings = parse_string_array(obj, "findings")?;
    let ready = parse_ready(obj)?;
    let camp = match obj.get("campaign") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => {
            super::requests::check_len("campaign", id, super::requests::ID_LIMIT)?;
            if id.trim().is_empty() {
                None
            } else {
                Some(id.trim().to_string())
            }
        }
        Some(_) => return Err(invalid("campaign must be a campaign id or null")),
    };
    let boot_id = optional_string(obj, "boot_id")?;
    let zb_version = match obj.get("zb_version") {
        None | Some(Value::Null) => None,
        Some(Value::String(version)) => {
            super::requests::check_len("zb_version", version, super::requests::ID_LIMIT)?;
            Some(version.clone())
        }
        Some(_) => return Err(invalid("zb_version must be a string")),
    };
    Ok(CheckIn {
        machine,
        boot_id,
        zb_version,
        ready,
        campaign: camp,
        sessions,
        slots,
        findings,
        models: parse_models(obj)?,
        current_model: parse_current_model(obj)?,
        model_error: parse_model_error(obj)?,
        warnings: parse_warnings(obj)?,
        applied: parse_string_array(obj, "applied")?,
    })
}

fn record_unsupported_api(
    store: &Store,
    machine: &str,
    obj: &Map<String, Value>,
    now: DateTime<Utc>,
) -> CampaignError {
    let zb_version = match obj.get("zb_version") {
        Some(Value::String(version)) => {
            if let Err(error) =
                super::requests::check_len("zb_version", version, super::requests::ID_LIMIT)
            {
                return error;
            }
            Some(version.clone())
        }
        _ => None,
    };
    let result = with_tx(store, |tx| {
        let mut data = load_machine(tx, machine)?.unwrap_or_else(|| {
            let mut map = Map::new();
            map.insert("name".to_string(), json!(machine));
            Value::Object(map)
        });
        let old_unhealthy_since = super::machine_unhealthy_since_raw(&data, now);
        to_object(&mut data, "machine")?;
        if let Some(map) = data.as_object_mut() {
            map.insert("name".to_string(), json!(machine));
            map.insert("last_check_in".to_string(), json!(now_text(now)));
            map.insert("api_supported".to_string(), json!(false));
            if let Some(version) = &zb_version {
                map.insert("zb_version".to_string(), json!(version));
            }
            map.entry("auto_accept".to_string())
                .or_insert_with(|| json!(false));
            if !map.contains_key("unhealthy_since") {
                let since = old_unhealthy_since.unwrap_or(now);
                map.insert("unhealthy_since".to_string(), json!(now_text(since)));
            }
        }
        tx.execute(
            "DELETE FROM campaign_slots WHERE machine = ?1",
            params![machine],
        )
        .map_err(|e| db_err("free slots for unsupported api", e))?;
        save_machine(tx, machine, &data)?;
        Ok(())
    });
    match result {
        Ok(()) => CampaignError::UnsupportedApi("unsupported api version".to_string()),
        Err(error) => error,
    }
}

fn to_object<'a>(value: &'a mut Value, label: &str) -> CampaignResult<&'a mut Map<String, Value>> {
    value
        .as_object_mut()
        .ok_or_else(|| internal(format!("{label} stored as non-object")))
}

fn upsert_session(
    conn: &rusqlite::Connection,
    campaign: &str,
    machine: &str,
    report: &SessionReport,
    now_string: &str,
) -> CampaignResult<()> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT data FROM campaign_sessions WHERE campaign = ?1 AND machine = ?2 AND session = ?3",
            params![campaign, machine, report.session],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_err("load session", e))?;
    let mut data = match existing {
        Some(text) => serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({})),
        None => json!({}),
    };
    let map = to_object(&mut data, "session")?;
    map.insert("session".to_string(), json!(report.session));
    if let Some(parent) = &report.parent {
        map.insert("parent".to_string(), parent.clone());
    } else {
        map.entry("parent".to_string()).or_insert(Value::Null);
    }
    if let Some(role) = &report.role {
        map.insert("role".to_string(), json!(role));
    } else {
        map.entry("role".to_string()).or_insert_with(|| json!(""));
    }
    if let Some(state) = &report.state {
        map.insert("state".to_string(), json!(state));
    } else {
        map.entry("state".to_string()).or_insert_with(|| json!(""));
    }
    map.insert("counts".to_string(), json!(report.counts));
    let mut tokens = match map.get("tokens") {
        Some(value) => SessionTokens::parse(value).unwrap_or_default(),
        None => SessionTokens::default(),
    };
    tokens.merge_max(&report.tokens);
    map.insert("tokens".to_string(), tokens.to_json());
    conn.execute(
        "INSERT INTO campaign_sessions (campaign, machine, session, data, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(campaign, machine, session) DO UPDATE SET data = excluded.data, updated_at = excluded.updated_at",
        params![
            campaign,
            machine,
            report.session,
            crate::util::compact_json(&data),
            now_string
        ],
    )
    .map_err(|e| db_err("save session", e))?;
    Ok(())
}

fn resolve_work(
    conn: &rusqlite::Connection,
    requested: Option<&str>,
    machine: &str,
    now_string: &str,
) -> CampaignResult<Option<(CampaignRow, String)>> {
    let active = active_campaign(conn)?;
    match requested {
        Some(id) => {
            let Some(campaign) = active.filter(|campaign| campaign.id == id) else {
                return Ok(None);
            };
            let joined = ensure_join(conn, &campaign.id, machine, now_string)?;
            Ok(Some((campaign, joined)))
        }
        None => {
            let Some(campaign) = active else {
                return Ok(None);
            };
            let coordinator = campaign
                .data
                .get("coordinator_machine")
                .and_then(Value::as_str)
                .is_some_and(|name| name == machine);
            let existing_join = load_join(conn, &campaign.id, machine)?;
            if !coordinator && existing_join.is_none() {
                return Ok(None);
            }
            let joined_at = existing_join.unwrap_or_else(|| {
                if coordinator {
                    campaign
                        .data
                        .get("started_at")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| now_string.to_string())
                } else {
                    now_string.to_string()
                }
            });
            let joined = ensure_join(conn, &campaign.id, machine, &joined_at)?;
            Ok(Some((campaign, joined)))
        }
    }
}

fn resolve_joined_work(
    conn: &rusqlite::Connection,
    machine: &str,
) -> CampaignResult<Option<(CampaignRow, String)>> {
    let Some(campaign) = active_campaign(conn)? else {
        return Ok(None);
    };
    let Some(joined_at) = load_join(conn, &campaign.id, machine)? else {
        return Ok(None);
    };
    Ok(Some((campaign, joined_at)))
}

fn apply_check_in_writes(
    tx: &rusqlite::Transaction<'_>,
    check_in: &CheckIn,
    now: DateTime<Utc>,
) -> CampaignResult<WrittenCheckIn> {
    let now_string = now_text(now);
    let machine = check_in.machine.clone();
    let old_machine = load_machine(tx, &machine)?;
    let old_unhealthy_since = old_machine
        .as_ref()
        .and_then(|data| super::machine_unhealthy_since_raw(data, now));
    let old_boot = old_machine
        .as_ref()
        .and_then(|data| data.get("boot_id"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut data = old_machine.unwrap_or_else(|| {
        let mut map = Map::new();
        map.insert("name".to_string(), json!(machine));
        Value::Object(map)
    });
    to_object(&mut data, "machine")?;

    let boot_changed = match (&check_in.boot_id, old_boot.as_deref()) {
        (Some(new_boot), Some(old_boot)) => old_boot != new_boot,
        (Some(_), None) => true,
        _ => false,
    };
    if boot_changed {
        tx.execute(
            "DELETE FROM campaign_slots WHERE machine = ?1",
            params![machine],
        )
        .map_err(|e| db_err("free slots on boot", e))?;
        if let Some(new_boot) = &check_in.boot_id {
            super::requests::stale_old_requests_tx(tx, &machine, new_boot)?;
        }
    }
    super::requests::expire_due_tx(tx, &now_string)?;
    super::requests::mark_applied_tx(tx, &machine, &check_in.applied)?;

    let ignored_error = check_in
        .model_error
        .as_ref()
        .is_some_and(|error| machine_ignored_error_id(&data, &error.id));
    let has_stop = machine_stop(&data).is_some();
    if let Some(map) = data.as_object_mut() {
        map.insert("name".to_string(), json!(machine));
        map.insert("last_check_in".to_string(), json!(now_string));
        map.insert("api_supported".to_string(), json!(true));
        map.insert(
            "zb_version".to_string(),
            check_in
                .zb_version
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "ready".to_string(),
            json!({
                "workspace": check_in.ready.workspace,
                "model": check_in.ready.model,
                "context_watch": check_in.ready.context_watch,
            }),
        );
        map.insert(
            "warnings".to_string(),
            Value::Array(check_in.warnings.clone()),
        );
        map.remove("quota_wait_until");
        map.insert(
            "models".to_string(),
            Value::Array(check_in.models.iter().map(ModelRef::to_json).collect()),
        );
        map.insert(
            "current_model".to_string(),
            check_in
                .current_model
                .as_ref()
                .map(ModelRef::to_json)
                .unwrap_or(Value::Null),
        );
        if let Some(error) = &check_in.model_error {
            if !ignored_error && !has_stop {
                map.insert(
                    "stop".to_string(),
                    json!({
                        "reason": &error.reason,
                        "since": &now_string,
                        "detail": &error.detail,
                        "error_id": &error.id,
                    }),
                );
            }
        }
        if let Some(boot_id) = &check_in.boot_id {
            map.insert("boot_id".to_string(), json!(boot_id));
        } else {
            map.entry("boot_id".to_string()).or_insert(Value::Null);
        }
        map.entry("auto_accept".to_string())
            .or_insert_with(|| json!(false));
    }
    let model = data.get("model").cloned().unwrap_or(Value::Null);
    let machine_stop_value = machine_stop_check_in_value(&data, &machine);
    let stopped = machine_stop_reason(&data).is_some();
    let healthy = machine_healthy(&data, now);
    if let Some(map) = data.as_object_mut() {
        if healthy {
            map.remove("unhealthy_since");
        } else if !map.contains_key("unhealthy_since") {
            let since = old_unhealthy_since.unwrap_or(now);
            map.insert("unhealthy_since".to_string(), json!(now_text(since)));
        }
    }
    let excluded = super::machine_excluded(&data);
    // A stop wins over unhealthy: a stopped machine keeps its held slots
    // (they are not released here) and does not renew them below.
    if !healthy && !excluded && !stopped {
        tx.execute(
            "DELETE FROM campaign_slots WHERE machine = ?1",
            params![machine],
        )
        .map_err(|e| db_err("free slots for unhealthy machine", e))?;
    }
    let settings = load_settings(tx)?;
    let has_cap = settings.subagent_cap(&machine).is_some();
    let gets_work = machine_gets_work(&data, now, has_cap);
    let resolved = if gets_work {
        resolve_work(tx, check_in.campaign.as_deref(), &machine, &now_string)?
    } else {
        resolve_joined_work(tx, &machine)?
    };
    let resolved_id = resolved.as_ref().map(|(campaign, _)| campaign.id.clone());
    let keep_slot_for = if excluded || !has_cap {
        active_campaign(tx)?.map(|row| row.id)
    } else {
        resolved_id.clone()
    };
    if let Some(map) = data.as_object_mut() {
        map.insert(
            "campaign".to_string(),
            resolved_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
    }
    let auto_accept = data
        .get("auto_accept")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    save_machine(tx, &machine, &data)?;

    tx.execute(
        "DELETE FROM campaign_sessions WHERE campaign = '' AND machine = ?1",
        params![machine],
    )
    .map_err(|e| db_err("clear non-campaign sessions", e))?;
    let session_campaign = resolved_id.clone().unwrap_or_default();
    for report in &check_in.sessions {
        upsert_session(tx, &session_campaign, &machine, report, &now_string)?;
    }
    if let Some(campaign) = &resolved_id {
        for reference in &check_in.findings {
            tx.execute(
                "INSERT OR IGNORE INTO campaign_reported_findings (campaign, machine, ref, first_reported_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![campaign, machine, reference, now_string],
            )
            .map_err(|e| db_err("report finding", e))?;
        }
    }

    let mut gone_slots: Vec<String> = Vec::new();
    for slot in &check_in.slots {
        let row: Option<(String, String, String)> = tx
            .query_row(
                "SELECT campaign, machine, expires_at FROM campaign_slots WHERE slot = ?1",
                params![slot],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| db_err("check slot", e))?;
        let Some((slot_campaign, slot_machine, expires_at)) = row else {
            gone_slots.push(slot.clone());
            continue;
        };
        if slot_machine != machine {
            gone_slots.push(slot.clone());
            continue;
        }
        if expires_at <= now_string {
            tx.execute("DELETE FROM campaign_slots WHERE slot = ?1", params![slot])
                .map_err(|e| db_err("expire slot", e))?;
            gone_slots.push(slot.clone());
            continue;
        }
        // Stopped wins over unhealthy: keep the slot, do not renew it.
        if stopped {
            continue;
        }
        if keep_slot_for.as_deref() != Some(slot_campaign.as_str()) {
            tx.execute("DELETE FROM campaign_slots WHERE slot = ?1", params![slot])
                .map_err(|e| db_err("free stale slot", e))?;
            gone_slots.push(slot.clone());
            continue;
        }
        let renewed = now_text(now + Duration::seconds(SLOT_TTL_SECONDS));
        tx.execute(
            "UPDATE campaign_slots SET expires_at = ?1 WHERE slot = ?2",
            params![renewed, slot],
        )
        .map_err(|e| db_err("renew slot", e))?;
    }

    Ok(WrittenCheckIn {
        auto_accept,
        gets_work,
        resolved: resolved.map(|(row, joined_at)| (row.id, joined_at)),
        gone_slots,
        model,
        machine_stop: machine_stop_value,
    })
}

pub fn plugin_check_in(store: &Store, body: &Value, now: DateTime<Utc>) -> CampaignResult<Value> {
    let Some(obj) = body.as_object() else {
        return Err(invalid("check-in body must be a JSON object"));
    };
    let machine = required_string(obj, "machine")?;
    let api = obj.get("api").and_then(Value::as_i64);
    if api != Some(PLUGIN_API) {
        return Err(record_unsupported_api(store, &machine, obj, now));
    }
    let check_in = parse_check_in(body)?;
    let written = with_tx(store, |tx| apply_check_in_writes(tx, &check_in, now))?;
    let settings = with_conn(store, load_settings)?;
    let evaluated = match &written.resolved {
        Some((campaign_id, _)) => Some(budget::evaluate_campaign(
            store,
            campaign_id,
            now,
            &std::collections::BTreeSet::new(),
        )?),
        None => None,
    };
    let campaign_value = match (&evaluated, &written.resolved) {
        (Some(evaluated), Some((_, joined_at))) => {
            let row = &evaluated.campaign;
            let coordinator = row
                .data
                .get("coordinator_machine")
                .and_then(Value::as_str)
                .is_some_and(|name| name == machine);
            json!({
                "id": &row.id,
                "status": row.status,
                "programs": row.data.get("programs").cloned().unwrap_or_else(|| json!([])),
                "instruction": row.data.get("instruction").cloned().unwrap_or(Value::Null),
                "targets": row.data.get("targets").cloned().unwrap_or_else(|| json!([])),
                "assignment": if written.gets_work {
                    json!({
                        "coordinator": coordinator,
                        "orchestrator": true,
                    })
                } else {
                    Value::Null
                },
                "task_label": format!("campaign={}", row.id),
                "joined_at": joined_at,
                "permission_timeout_minutes": super::permission_timeout_minutes(&row.data),
            })
        }
        _ => Value::Null,
    };
    let stop = match &written.machine_stop {
        Some(stop) => stop.clone(),
        None => match &evaluated {
            Some(evaluated) => budget::strictest_stop_for_machine(
                &evaluated.snapshot,
                &evaluated.stops,
                &machine,
                now,
            )
            .unwrap_or(Value::Null),
            None => Value::Null,
        },
    };
    let limits = match &evaluated {
        Some(evaluated) => {
            budget::limits_from_snapshot(&evaluated.snapshot, std::slice::from_ref(&machine))
        }
        None => Vec::new(),
    };
    let (open_requests, decisions) = with_conn(store, |conn| {
        Ok((
            super::requests::open_requests_for_machine(conn, &machine)?,
            super::requests::decisions_for_machine(conn, &machine)?,
        ))
    })?;
    Ok(json!({
        "campaign": campaign_value,
        "stop": stop,
        "limits": limits,
        "warn_grace": {
            "percent": settings.warn_grace_percent,
            "seconds": settings.warn_grace_seconds,
        },
        "auto_accept": written.auto_accept,
        "gone_slots": written.gone_slots,
        "open_requests": open_requests,
        "decisions": decisions,
        "model": written.model,
    }))
}

pub fn plugin_slot_put(
    store: &Store,
    slot: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    if slot.trim().is_empty() {
        return Err(invalid("slot id must not be empty"));
    }
    if slot.len() > super::requests::ID_LIMIT {
        return Err(invalid("slot id is too long"));
    }
    let Some(obj) = body.as_object() else {
        return Err(invalid("slot body must be a JSON object"));
    };
    let campaign_id = required_string(obj, "campaign")?;
    let machine = required_string(obj, "machine")?;
    let session = required_string(obj, "session")?;
    let now_string = now_text(now);
    let changed = std::collections::BTreeSet::new();
    for _ in 0..super::MAX_RETRY_ROUNDS {
        let state = budget::read_budget_state_db(store, &campaign_id, now, &changed)?;
        let outcome = with_tx(store, |tx| {
            let Some(applied) = budget::validate_and_apply_plan_tx_without_fingerprint(
                tx,
                &campaign_id,
                &state.snapshot,
                now,
                &changed,
            )?
            else {
                return Ok(None);
            };
            let campaign = applied.campaign;
            if campaign.status != "running" {
                return Ok(Some(json!({"granted": false, "reason": "stopped"})));
            }
            let role = super::requests::session_role(tx, &campaign.id, &machine, &session)?;
            let coordinator_machine = campaign
                .data
                .get("coordinator_machine")
                .and_then(Value::as_str);
            if role == "coordinator" && coordinator_machine != Some(machine.as_str()) {
                return Ok(Some(json!({"granted": false, "reason": "not_coordinator"})));
            }
            if budget::has_applicable_stop(tx, &campaign.id, &machine)? {
                return Ok(Some(json!({"granted": false, "reason": "stopped"})));
            }
            let machine_data = load_machine(tx, &machine)?;
            if machine_data
                .as_ref()
                .is_some_and(|data| machine_stop_reason(data).is_some())
            {
                return Ok(Some(json!({"granted": false, "reason": "stopped"})));
            }
            let healthy = machine_data
                .as_ref()
                .is_some_and(|data| machine_healthy(data, now));
            let excluded = machine_data.as_ref().is_some_and(super::machine_excluded);
            if !healthy && !excluded {
                return Ok(Some(json!({"granted": false, "reason": "unhealthy"})));
            }
            let settings = &state.snapshot.settings;
            tx.execute(
                "DELETE FROM campaign_slots WHERE expires_at <= ?1",
                params![now_string],
            )
            .map_err(|e| db_err("expire slots", e))?;
            let existing: Option<(String, String, String, String)> = tx
                .query_row(
                    "SELECT campaign, machine, session, expires_at FROM campaign_slots WHERE slot = ?1",
                    params![slot],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()
                .map_err(|e| db_err("load slot", e))?;
            let mut existing_grant: Option<String> = None;
            if let Some((slot_campaign, slot_machine, slot_session, expires_at)) = existing {
                if expires_at > now_string {
                    if slot_campaign == campaign_id
                        && slot_machine == machine
                        && slot_session == session
                    {
                        existing_grant = Some(expires_at);
                    } else {
                        return Err(conflict("slot belongs to another session"));
                    }
                } else {
                    tx.execute("DELETE FROM campaign_slots WHERE slot = ?1", params![slot])
                        .map_err(|e| db_err("expire slot", e))?;
                }
            }
            if excluded && existing_grant.is_none() {
                return Ok(Some(json!({"granted": false, "reason": "excluded"})));
            }
            let Some(cap) = settings.subagent_cap(&machine) else {
                return Ok(Some(json!({"granted": false, "reason": "no_cap"})));
            };
            let own = if existing_grant.is_some() { 1 } else { 0 };
            let used =
                budget::active_slot_count(tx, &campaign.id, Some(&machine), &now_string)? - own;
            if used >= cap {
                return Ok(Some(json!({"granted": false, "reason": "machine_cap"})));
            }
            if let Some(expires_at) = existing_grant {
                return Ok(Some(json!({"granted": true, "expires_at": expires_at})));
            }
            let expires_at = now_text(now + Duration::seconds(SLOT_TTL_SECONDS));
            tx.execute(
                "INSERT INTO campaign_slots (slot, campaign, machine, session, granted_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![slot, campaign_id, machine, session, now_string, expires_at],
            )
            .map_err(|e| db_err("grant slot", e))?;
            Ok(Some(json!({"granted": true, "expires_at": expires_at})))
        })?;
        if let Some(response) = outcome {
            return Ok(response);
        }
    }
    Err(conflict("campaign state changed concurrently; retry"))
}

pub fn plugin_slot_delete(store: &Store, slot: &str) -> CampaignResult<()> {
    if slot.trim().is_empty() {
        return Err(invalid("slot id must not be empty"));
    }
    if slot.len() > super::requests::ID_LIMIT {
        return Err(invalid("slot id is too long"));
    }
    with_tx(store, |tx| {
        tx.execute("DELETE FROM campaign_slots WHERE slot = ?1", params![slot])
            .map_err(|e| db_err("delete slot", e))?;
        Ok(())
    })
}
