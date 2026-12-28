use std::collections::BTreeSet;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::TransactionBehavior;
use serde_json::json;
use serde_json::Map;
use serde_json::Value;

use crate::store::Store;
use crate::util::compact_json;
use crate::util::fmt_ts;
use crate::util::rand_hex;

mod budget;
mod model;
mod plugin;
mod requests;

pub use model::*;
pub use plugin::plugin_check_in;
pub use plugin::plugin_slot_delete;
pub use plugin::plugin_slot_put;
pub use requests::decide_request;
pub use requests::list_requests;
pub use requests::plugin_request_delete;
pub use requests::plugin_request_put;
pub use requests::plugin_request_put_outcome;
pub use requests::revoke_grant;
pub use requests::RequestPutOutcome;

pub(super) const MAX_RETRY_ROUNDS: usize = 64;

#[cfg(test)]
mod tests;

pub(super) fn now_text(now: DateTime<Utc>) -> String {
    fmt_ts(&now)
}

pub fn utc_now() -> DateTime<Utc> {
    Utc::now()
}

pub(super) fn open_conn(store: &Store) -> CampaignResult<Connection> {
    store.open_db().map_err(CampaignError::Internal)
}

pub(super) fn with_tx<T>(
    store: &Store,
    f: impl FnOnce(&rusqlite::Transaction<'_>) -> CampaignResult<T>,
) -> CampaignResult<T> {
    let mut conn = open_conn(store)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("begin transaction", e))?;
    let value = f(&tx)?;
    tx.commit().map_err(|e| db_err("commit transaction", e))?;
    Ok(value)
}

pub(super) fn with_conn<T>(
    store: &Store,
    f: impl FnOnce(&Connection) -> CampaignResult<T>,
) -> CampaignResult<T> {
    let mut conn = open_conn(store)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(|e| db_err("begin read transaction", e))?;
    let value = f(&tx)?;
    tx.commit()
        .map_err(|e| db_err("commit read transaction", e))?;
    Ok(value)
}

#[derive(Debug, Clone)]
pub(super) struct CampaignRow {
    pub seq: i64,
    pub id: String,
    pub status: String,
    pub data: Value,
}

fn campaign_row(seq: i64, id: String, status: String, text: String) -> CampaignResult<CampaignRow> {
    let data: Value = serde_json::from_str(&text)
        .map_err(|e| internal(format!("campaign {id}: invalid stored JSON: {e}")))?;
    Ok(CampaignRow {
        seq,
        id,
        status,
        data,
    })
}

pub(super) fn load_campaign(conn: &Connection, id: &str) -> CampaignResult<Option<CampaignRow>> {
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT seq, id, status, data FROM campaigns WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|e| db_err("load campaign", e))?;
    row.map(|(seq, id, status, text)| campaign_row(seq, id, status, text))
        .transpose()
}

pub(super) fn active_campaign(conn: &Connection) -> CampaignResult<Option<CampaignRow>> {
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT seq, id, status, data FROM campaigns WHERE status IN ('running', 'stopped') ORDER BY seq DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|e| db_err("load active campaign", e))?;
    row.map(|(seq, id, status, text)| campaign_row(seq, id, status, text))
        .transpose()
}

pub(super) fn active_campaigns(conn: &Connection) -> CampaignResult<Vec<CampaignRow>> {
    let mut stmt = conn
        .prepare("SELECT seq, id, status, data FROM campaigns WHERE status IN ('running', 'stopped') ORDER BY seq")
        .map_err(|e| db_err("load active campaigns", e))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| db_err("load active campaigns", e))?;
    let mut out = vec![];
    for row in rows {
        let (seq, id, status, text) = row.map_err(|e| db_err("load active campaigns", e))?;
        out.push(campaign_row(seq, id, status, text)?);
    }
    Ok(out)
}

pub(super) fn save_campaign(conn: &Connection, row: &CampaignRow) -> CampaignResult<()> {
    conn.execute(
        "UPDATE campaigns SET status = ?1, data = ?2 WHERE seq = ?3",
        params![row.status, compact_json(&row.data), row.seq],
    )
    .map_err(|e| db_err("save campaign", e))?;
    Ok(())
}

pub(super) fn set_campaign_status(row: &mut CampaignRow, status: &str) {
    row.status = status.to_string();
    if let Some(obj) = row.data.as_object_mut() {
        obj.insert("status".to_string(), json!(status));
    }
}

pub(super) fn load_settings(conn: &Connection) -> CampaignResult<BudgetSettings> {
    let text: Option<String> = conn
        .query_row(
            "SELECT data FROM campaign_budget_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_err("load budget settings", e))?;
    match text {
        None => Ok(BudgetSettings::default()),
        Some(text) => {
            let mut value: Value = serde_json::from_str(&text)
                .map_err(|e| internal(format!("stored budget settings are not JSON: {e}")))?;
            if let Some(fleet) = value.get_mut("fleet").and_then(Value::as_object_mut) {
                fleet.remove(BUDGET_SUBAGENTS);
            }
            BudgetSettings::from_json(&value)
                .map_err(|e| internal(format!("stored budget settings are invalid: {:?}", e)))
        }
    }
}

pub(super) fn save_settings(conn: &Connection, settings: &BudgetSettings) -> CampaignResult<()> {
    conn.execute(
        "INSERT INTO campaign_budget_settings (id, data) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET data = excluded.data",
        params![compact_json(&settings.to_json())],
    )
    .map_err(|e| db_err("save budget settings", e))?;
    Ok(())
}

pub(super) fn load_machine(conn: &Connection, name: &str) -> CampaignResult<Option<Value>> {
    let text: Option<String> = conn
        .query_row(
            "SELECT data FROM campaign_machines WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_err("load machine", e))?;
    match text {
        None => Ok(None),
        Some(text) => {
            let mut value: Value = serde_json::from_str(&text)
                .map_err(|e| internal(format!("machine {name}: invalid stored JSON: {e}")))?;
            if let Some(map) = value.as_object_mut() {
                map.remove("quota_wait_until");
            }
            Ok(Some(value))
        }
    }
}

pub(super) fn save_machine(conn: &Connection, name: &str, value: &Value) -> CampaignResult<()> {
    conn.execute(
        "INSERT INTO campaign_machines (name, data) VALUES (?1, ?2)
         ON CONFLICT(name) DO UPDATE SET data = excluded.data",
        params![name, compact_json(value)],
    )
    .map_err(|e| db_err("save machine", e))?;
    Ok(())
}

pub(super) fn ensure_join(
    conn: &Connection,
    campaign: &str,
    machine: &str,
    joined_at: &str,
) -> CampaignResult<String> {
    conn.execute(
        "INSERT OR IGNORE INTO campaign_machine_joins (campaign, machine, joined_at) VALUES (?1, ?2, ?3)",
        params![campaign, machine, joined_at],
    )
    .map_err(|e| db_err("join campaign", e))?;
    let stored: String = conn
        .query_row(
            "SELECT joined_at FROM campaign_machine_joins WHERE campaign = ?1 AND machine = ?2",
            params![campaign, machine],
            |row| row.get(0),
        )
        .map_err(|e| db_err("join campaign", e))?;
    Ok(stored)
}

pub(super) fn load_join(
    conn: &Connection,
    campaign: &str,
    machine: &str,
) -> CampaignResult<Option<String>> {
    conn.query_row(
        "SELECT joined_at FROM campaign_machine_joins WHERE campaign = ?1 AND machine = ?2",
        params![campaign, machine],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| db_err("load campaign join", e))
}

pub(super) fn joined_machines(
    conn: &Connection,
    campaign: &str,
) -> CampaignResult<Vec<(String, String)>> {
    let mut stmt = conn
        .prepare("SELECT machine, joined_at FROM campaign_machine_joins WHERE campaign = ?1 ORDER BY machine")
        .map_err(|e| db_err("load campaign joins", e))?;
    let rows = stmt
        .query_map(params![campaign], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| db_err("load campaign joins", e))?;
    let mut out = vec![];
    for row in rows {
        out.push(row.map_err(|e| db_err("load campaign joins", e))?);
    }
    Ok(out)
}

pub(super) fn load_stops(conn: &Connection, campaign: &str) -> CampaignResult<Vec<CampaignStop>> {
    let mut stmt = conn
        .prepare(
            "SELECT scope, machine, budget, cause, mode, since FROM campaign_stops
             WHERE campaign = ?1 ORDER BY scope, machine, budget, cause",
        )
        .map_err(|e| db_err("load stops", e))?;
    let rows = stmt
        .query_map(params![campaign], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(|e| db_err("load stops", e))?;
    let mut out = vec![];
    for row in rows {
        let (scope, machine, budget, cause, mode, since) =
            row.map_err(|e| db_err("load stops", e))?;
        let scope = StopScope::parse(&scope).ok_or_else(|| {
            internal(format!(
                "campaign {campaign}: bad stored stop scope {scope}"
            ))
        })?;
        let cause = StopCause::parse(&cause).ok_or_else(|| {
            internal(format!(
                "campaign {campaign}: bad stored stop cause {cause}"
            ))
        })?;
        let mode = Mode::parse(&mode)
            .ok_or_else(|| internal(format!("campaign {campaign}: bad stored stop mode {mode}")))?;
        out.push(CampaignStop {
            campaign: campaign.to_string(),
            scope,
            machine,
            budget,
            cause,
            mode,
            since,
        });
    }
    Ok(out)
}

pub(super) fn upsert_stop(conn: &Connection, stop: &CampaignStop) -> CampaignResult<()> {
    conn.execute(
        "INSERT INTO campaign_stops (campaign, scope, machine, budget, cause, mode, since)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(campaign, scope, machine, budget, cause)
         DO UPDATE SET mode = excluded.mode",
        params![
            stop.campaign,
            stop.scope.as_str(),
            stop.machine,
            stop.budget,
            stop.cause.as_str(),
            stop.mode.as_str(),
            stop.since
        ],
    )
    .map_err(|e| db_err("save stop", e))?;
    Ok(())
}

pub(super) fn delete_stop(
    conn: &Connection,
    campaign: &str,
    key: &BudgetKey,
    cause: StopCause,
) -> CampaignResult<()> {
    conn.execute(
        "DELETE FROM campaign_stops
         WHERE campaign = ?1 AND scope = ?2 AND machine = ?3 AND budget = ?4 AND cause = ?5",
        params![
            campaign,
            key.scope.as_str(),
            key.machine,
            key.budget,
            cause.as_str()
        ],
    )
    .map_err(|e| db_err("delete stop", e))?;
    Ok(())
}

pub(super) fn machine_problems(data: &Value, now: DateTime<Utc>) -> Vec<String> {
    let mut problems = Vec::new();
    let last_check_in = data.get("last_check_in").and_then(Value::as_str);
    match last_check_in.and_then(|text| parse_timestamp(text).ok()) {
        Some(seen) => {
            let age = (now - seen).num_seconds();
            if age > MACHINE_OFFLINE_SECONDS {
                problems.push("no_check_in".to_string());
            }
        }
        None => problems.push("no_check_in".to_string()),
    }
    if last_check_in.is_some() {
        let api_supported = data
            .get("api_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let version_ok = data
            .get("zb_version")
            .and_then(Value::as_str)
            .is_some_and(version_compatible);
        if !api_supported || !version_ok {
            problems.push("version".to_string());
        }
        let ready = data.get("ready");
        let flag = |key: &str| -> bool {
            ready
                .and_then(|r| r.get(key))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        if !flag("workspace") {
            problems.push("workspace".to_string());
        }
        if !flag("model") {
            problems.push("model".to_string());
        }
        if !flag("context_watch") {
            problems.push("context_watch".to_string());
        }
    }
    problems
}

pub(super) fn machine_healthy(data: &Value, now: DateTime<Utc>) -> bool {
    machine_problems(data, now).is_empty()
}

/// When the machine became unhealthy, without clamping to server uptime.
pub(super) fn machine_unhealthy_since_raw(
    data: &Value,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if machine_healthy(data, now) {
        return None;
    }
    if let Some(since) = data
        .get("unhealthy_since")
        .and_then(Value::as_str)
        .and_then(|text| parse_timestamp(text).ok())
    {
        return Some(since);
    }
    let last = data
        .get("last_check_in")
        .and_then(Value::as_str)
        .and_then(|text| parse_timestamp(text).ok())?;
    let problems = machine_problems(data, now);
    if problems.iter().any(|problem| problem == "no_check_in") {
        Some(last + Duration::seconds(MACHINE_OFFLINE_SECONDS))
    } else {
        Some(last)
    }
}

pub(super) fn machine_excluded(data: &Value) -> bool {
    data.get("excluded")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(super) fn machine_stop(data: &Value) -> Option<&Value> {
    data.get("stop").filter(|value| value.is_object())
}

pub(super) fn machine_stop_reason(data: &Value) -> Option<&'static str> {
    let reason = machine_stop(data)?.get("reason")?.as_str()?;
    match reason {
        "model" => Some("model"),
        "quota" => Some("quota"),
        _ => None,
    }
}

pub(super) fn machine_stop_value(data: &Value) -> Value {
    match machine_stop(data) {
        Some(stop) => json!({
            "reason": stop.get("reason").cloned().unwrap_or(Value::Null),
            "since": stop.get("since").cloned().unwrap_or(Value::Null),
            "detail": stop.get("detail").cloned().unwrap_or(Value::Null),
        }),
        None => Value::Null,
    }
}

pub(super) fn machine_stop_check_in_value(data: &Value, machine: &str) -> Option<Value> {
    let stop = machine_stop(data)?;
    let reason = machine_stop_reason(data)?;
    Some(json!({
        "scope": "machine",
        "machine": machine,
        "cause": reason,
        "mode": "force",
        "since": stop.get("since").cloned().unwrap_or(Value::Null),
        "interrupt": true,
    }))
}

pub(super) fn machine_ignored_error_id(data: &Value, error_id: &str) -> bool {
    data.get("ignored_error_ids")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(error_id)))
}

fn remember_ignored_error_id(map: &mut Map<String, Value>, error_id: &str) {
    let mut ids: Vec<String> = map
        .get("ignored_error_ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if !ids.iter().any(|id| id == error_id) {
        ids.push(error_id.to_string());
    }
    if ids.len() > 64 {
        let excess = ids.len() - 64;
        ids.drain(0..excess);
    }
    map.insert("ignored_error_ids".to_string(), json!(ids));
}

pub(super) fn clear_machine_stop(data: &mut Value) {
    let Some(map) = data.as_object_mut() else {
        return;
    };
    if let Some(stop) = map.remove("stop") {
        if let Some(error_id) = stop.get("error_id").and_then(Value::as_str) {
            remember_ignored_error_id(map, error_id);
        }
    }
    map.insert("stop".to_string(), Value::Null);
}

/// The one place that decides why a machine gets no new work, in priority
/// order: unhealthy, excluded, model/quota stop, then no subagent cap.
pub(super) fn machine_work_blocked(
    data: &Value,
    now: DateTime<Utc>,
    has_subagent_cap: bool,
) -> Option<&'static str> {
    if !machine_healthy(data, now) {
        return Some("unhealthy");
    }
    if machine_excluded(data) {
        return Some("excluded");
    }
    if let Some(reason) = machine_stop_reason(data) {
        return Some(reason);
    }
    if !has_subagent_cap {
        return Some("no_subagent_cap");
    }
    None
}

/// The one place that decides whether a machine gets new work.
pub(super) fn machine_gets_work(data: &Value, now: DateTime<Utc>, has_subagent_cap: bool) -> bool {
    machine_work_blocked(data, now, has_subagent_cap).is_none()
}

pub(super) fn machine_assignment(conn: &Connection, name: &str) -> CampaignResult<(bool, bool)> {
    let Some(active) = active_campaign(conn)? else {
        return Ok((false, false));
    };
    let coordinator = active
        .data
        .get("coordinator_machine")
        .and_then(Value::as_str)
        .is_some_and(|m| m == name);
    let joined = load_join(conn, &active.id, name)?.is_some();
    Ok((coordinator, joined || coordinator))
}

fn machine_value(
    conn: &Connection,
    name: &str,
    data: &Value,
    now: DateTime<Utc>,
    settings: &BudgetSettings,
) -> CampaignResult<Value> {
    let problems = machine_problems(data, now);
    let (coordinator, orchestrator) = machine_assignment(conn, name)?;
    let warnings = data
        .get("warnings")
        .cloned()
        .unwrap_or_else(|| Value::Array(vec![]));
    let subagent_cap = settings.subagent_cap(name);
    let work_blocked = machine_work_blocked(data, now, subagent_cap.is_some());
    Ok(json!({
        "name": name,
        "healthy": problems.is_empty(),
        "problems": problems,
        "last_check_in": data.get("last_check_in").cloned().unwrap_or(Value::Null),
        "zb_version": data.get("zb_version").cloned().unwrap_or(Value::Null),
        "auto_accept": data.get("auto_accept").and_then(Value::as_bool).unwrap_or(false),
        "excluded": machine_excluded(data),
        "subagent_cap": subagent_cap,
        "work_blocked": work_blocked,
        "model": data.get("model").cloned().unwrap_or(Value::Null),
        "current_model": data.get("current_model").cloned().unwrap_or(Value::Null),
        "models": data.get("models").cloned().unwrap_or_else(|| json!([])),
        "stop": machine_stop_value(data),
        "assignment": {"coordinator": coordinator, "orchestrator": orchestrator},
        "warnings": warnings,
    }))
}

fn string_list(value: &Value, field: &str) -> CampaignResult<Vec<String>> {
    let Some(items) = value.as_array() else {
        return Err(invalid(format!("{field} must be a list of strings")));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| invalid(format!("{field} entries must be non-empty strings")))?;
        out.push(text.to_string());
    }
    Ok(out)
}

fn coordinator_value(value: &Value) -> CampaignResult<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(text) if !text.trim().is_empty() => {
            Ok(Value::String(text.trim().to_string()))
        }
        _ => Err(invalid(
            "coordinator_machine must be a machine name or null",
        )),
    }
}

fn require_known_coordinator(conn: &Connection, coordinator: &Value) -> CampaignResult<()> {
    if let Value::String(name) = coordinator {
        if load_machine(conn, name)?.is_none() {
            return Err(invalid(format!("unknown coordinator machine: {name}")));
        }
    }
    Ok(())
}

fn timeout_value(value: &Value) -> CampaignResult<i64> {
    value
        .as_i64()
        .filter(|minutes| *minutes > 0)
        .ok_or_else(|| invalid("permission_timeout_minutes must be a positive integer"))
}

pub(super) fn permission_timeout_minutes(data: &Value) -> i64 {
    data.get("permission_timeout_minutes")
        .and_then(Value::as_i64)
        .filter(|minutes| *minutes > 0)
        .unwrap_or(DEFAULT_PERMISSION_TIMEOUT_MINUTES)
}

fn changed_budget_keys(old: &BudgetSettings, new: &BudgetSettings) -> BTreeSet<BudgetKey> {
    let mut changed = BTreeSet::new();
    for budget in FLEET_BUDGETS {
        if old.fleet.get(*budget) != new.fleet.get(*budget) {
            changed.insert(BudgetKey {
                scope: StopScope::Fleet,
                machine: String::new(),
                budget: (*budget).to_string(),
            });
        }
    }
    let mut machines: BTreeSet<&String> = BTreeSet::new();
    machines.extend(old.machines.keys());
    machines.extend(new.machines.keys());
    for machine in machines {
        for budget in MACHINE_BUDGETS {
            let old_spec = old.machines.get(machine).and_then(|m| m.get(*budget));
            let new_spec = new.machines.get(machine).and_then(|m| m.get(*budget));
            if old_spec != new_spec {
                changed.insert(BudgetKey {
                    scope: StopScope::Machine,
                    machine: machine.clone(),
                    budget: (*budget).to_string(),
                });
            }
        }
    }
    changed
}

pub fn get_budgets(store: &Store) -> CampaignResult<Value> {
    with_conn(store, |conn| Ok(load_settings(conn)?.to_json()))
}

pub fn set_budgets(store: &Store, value: &Value, now: DateTime<Utc>) -> CampaignResult<Value> {
    let new_settings = BudgetSettings::from_json(value)?;
    for _ in 0..MAX_RETRY_ROUNDS {
        let (old, changed, states) = with_conn(store, |conn| {
            let old = load_settings(conn)?;
            let changed = changed_budget_keys(&old, &new_settings);
            let mut states = Vec::new();
            for row in active_campaigns(conn)? {
                let state = budget::read_budget_state_conn(
                    store,
                    conn,
                    &row.id,
                    &new_settings,
                    now,
                    &changed,
                )?;
                states.push((row.id, state.snapshot));
            }
            Ok((old, changed, states))
        })?;
        let applied = with_tx(store, |tx| {
            if load_settings(tx)? != old {
                return Ok(false);
            }
            let current_ids: Vec<String> = active_campaigns(tx)?
                .into_iter()
                .map(|row| row.id)
                .collect();
            let planned_ids: Vec<String> = states.iter().map(|(id, _)| id.clone()).collect();
            if current_ids != planned_ids {
                return Ok(false);
            }
            for (id, snapshot) in &states {
                if !budget::snapshot_fingerprint_matches(tx, id, snapshot)? {
                    return Ok(false);
                }
            }
            save_settings(tx, &new_settings)?;
            for (id, snapshot) in &states {
                let row = load_campaign(tx, id)?.ok_or_else(|| not_found("campaign not found"))?;
                let stops = load_stops(tx, id)?;
                let plan =
                    budget::plan_budget_changes(&row, snapshot, &stops, &now_text(now), &changed);
                budget::apply_budget_plan_tx(tx, id, &plan)?;
            }
            Ok(true)
        })?;
        if applied {
            return Ok(new_settings.to_json());
        }
    }
    Err(conflict("campaign state changed concurrently; retry"))
}

pub fn create_campaign(store: &Store, body: &Value, now: DateTime<Utc>) -> CampaignResult<Value> {
    let Some(obj) = body.as_object() else {
        return Err(invalid("campaign body must be a JSON object"));
    };
    let programs = match obj.get("programs") {
        Some(value) => string_list(value, "programs")?,
        None => Vec::new(),
    };
    let instruction = obj
        .get("instruction")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("instruction is required"))?
        .to_string();
    let targets = match obj.get("targets") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => string_list(value, "targets")?,
    };
    let coordinator = match obj.get("coordinator_machine") {
        None => Value::Null,
        Some(value) => coordinator_value(value)?,
    };
    let timeout = match obj.get("permission_timeout_minutes") {
        None | Some(Value::Null) => DEFAULT_PERMISSION_TIMEOUT_MINUTES,
        Some(value) => timeout_value(value)?,
    };
    with_tx(store, |tx| {
        let prepared: Option<String> = tx
            .query_row(
                "SELECT id FROM campaigns WHERE status = 'prepared' LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| db_err("prepared campaign", e))?;
        if prepared.is_some() {
            return Err(conflict("a prepared campaign already exists"));
        }
        require_known_coordinator(tx, &coordinator)?;
        let mut data = json!({
            "id": "",
            "status": "prepared",
            "programs": programs,
            "instruction": instruction,
            "targets": targets,
            "coordinator_machine": coordinator,
            "permission_timeout_minutes": timeout,
            "created_at": now_text(now),
            "started_at": Value::Null,
            "ended_at": Value::Null,
        });
        tx.execute(
            "INSERT INTO campaigns (id, status, data) VALUES ('', 'prepared', ?1)",
            params![compact_json(&data)],
        )
        .map_err(|e| db_err("create campaign", e))?;
        let seq = tx.last_insert_rowid();
        let id = format!("c-{seq}");
        data["id"] = json!(id);
        tx.execute(
            "UPDATE campaigns SET id = ?1, data = ?2 WHERE seq = ?3",
            params![id, compact_json(&data), seq],
        )
        .map_err(|e| db_err("create campaign", e))?;
        Ok(data)
    })
}

pub fn update_campaign(store: &Store, id: &str, body: &Value) -> CampaignResult<Value> {
    let Some(obj) = body.as_object() else {
        return Err(invalid("campaign body must be a JSON object"));
    };
    let programs = match obj.get("programs") {
        Some(value) => Some(string_list(value, "programs")?),
        None => None,
    };
    let instruction = match obj.get("instruction") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => return Err(invalid("instruction must be a string")),
        None => None,
    };
    let targets = match obj.get("targets") {
        Some(value) => Some(string_list(value, "targets")?),
        None => None,
    };
    let coordinator = match obj.get("coordinator_machine") {
        Some(value) => Some(coordinator_value(value)?),
        None => None,
    };
    let timeout = match obj.get("permission_timeout_minutes") {
        Some(value) => Some(timeout_value(value)?),
        None => None,
    };
    with_tx(store, |tx| {
        let mut row = load_campaign(tx, id)?.ok_or_else(|| not_found("campaign not found"))?;
        if row.status == "ended" {
            return Err(conflict("an ended campaign cannot change"));
        }
        if (programs.is_some() || coordinator.is_some()) && row.status != "prepared" {
            return Err(conflict(
                "programs and coordinator can change only while prepared",
            ));
        }
        if let Some(coordinator) = &coordinator {
            require_known_coordinator(tx, coordinator)?;
        }
        let Some(data) = row.data.as_object_mut() else {
            return Err(internal("campaign data is not an object"));
        };
        if let Some(programs) = programs {
            data.insert("programs".to_string(), json!(programs));
        }
        if let Some(instruction) = instruction {
            data.insert("instruction".to_string(), json!(instruction));
        }
        if let Some(targets) = targets {
            data.insert("targets".to_string(), json!(targets));
        }
        if let Some(coordinator) = coordinator {
            data.insert("coordinator_machine".to_string(), coordinator);
        }
        if let Some(timeout) = timeout {
            data.insert("permission_timeout_minutes".to_string(), json!(timeout));
        }
        save_campaign(tx, &row)?;
        Ok(row.data)
    })
}

pub fn delete_campaign(store: &Store, id: &str) -> CampaignResult<()> {
    with_tx(store, |tx| {
        let row = load_campaign(tx, id)?.ok_or_else(|| not_found("campaign not found"))?;
        if row.status != "prepared" {
            return Err(conflict("only a prepared campaign can be discarded"));
        }
        for table in [
            "campaign_machine_joins",
            "campaign_sessions",
            "campaign_reported_findings",
            "campaign_stops",
            "campaign_slots",
            "campaign_requests",
            "campaign_grants",
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE campaign = ?1"),
                params![id],
            )
            .map_err(|e| db_err("delete campaign data", e))?;
        }
        tx.execute("DELETE FROM campaigns WHERE id = ?1", params![id])
            .map_err(|e| db_err("delete campaign", e))?;
        Ok(())
    })
}

fn eligible_machines(
    conn: &Connection,
    now: DateTime<Utc>,
    settings: &BudgetSettings,
    exclude: Option<&str>,
) -> CampaignResult<(Vec<String>, Option<&'static str>)> {
    let mut stmt = conn
        .prepare("SELECT name, data FROM campaign_machines ORDER BY name")
        .map_err(|e| db_err("pick coordinator", e))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| db_err("pick coordinator", e))?;
    let mut eligible: Vec<String> = Vec::new();
    let mut blocked: Option<&'static str> = None;
    for candidate in rows {
        let (name, text) = candidate.map_err(|e| db_err("pick coordinator", e))?;
        if exclude == Some(name.as_str()) {
            continue;
        }
        let data: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        match machine_work_blocked(&data, now, settings.subagent_cap(&name).is_some()) {
            None => eligible.push(name),
            Some(reason) => {
                if blocked.is_none() {
                    blocked = Some(reason);
                }
            }
        }
    }
    Ok((eligible, blocked))
}

fn pick_random_machine(eligible: &mut Vec<String>) -> String {
    let index = u64::from_str_radix(&rand_hex(8), 16).unwrap_or(0) as usize % eligible.len();
    eligible.swap_remove(index)
}

fn coordinator_move_due(
    conn: &Connection,
    now: DateTime<Utc>,
    server_started_at: DateTime<Utc>,
) -> CampaignResult<Option<(CampaignRow, String)>> {
    let Some(row) = active_campaign(conn)? else {
        return Ok(None);
    };
    if row.status != "running" {
        return Ok(None);
    }
    let Some(coordinator) = row
        .data
        .get("coordinator_machine")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_string)
    else {
        return Ok(None);
    };
    let since = match load_machine(conn, &coordinator)? {
        Some(data) => {
            if machine_healthy(&data, now) {
                return Ok(None);
            }
            machine_unhealthy_since_raw(&data, now)
                .unwrap_or(server_started_at)
                .max(server_started_at)
        }
        None => server_started_at,
    };
    if (now - since).num_seconds() < COORDINATOR_UNHEALTHY_SECONDS {
        return Ok(None);
    }
    Ok(Some((row, coordinator)))
}

/// Move a running campaign's coordinator when its machine has been unhealthy
/// for ten minutes, counting only time the server was up to observe it.
pub fn maybe_move_coordinator(
    store: &Store,
    now: DateTime<Utc>,
    server_started_at: DateTime<Utc>,
) -> CampaignResult<Option<String>> {
    let due = with_conn(store, |conn| {
        Ok(coordinator_move_due(conn, now, server_started_at)?.is_some())
    })?;
    if !due {
        return Ok(None);
    }
    with_tx(store, |tx| {
        let Some((mut row, coordinator)) = coordinator_move_due(tx, now, server_started_at)? else {
            return Ok(None);
        };
        let settings = load_settings(tx)?;
        let (mut eligible, _) = eligible_machines(tx, now, &settings, Some(&coordinator))?;
        if eligible.is_empty() {
            return Ok(None);
        }
        let next = pick_random_machine(&mut eligible);
        let now_string = now_text(now);
        if let Some(obj) = row.data.as_object_mut() {
            obj.insert("coordinator_machine".to_string(), json!(next));
        }
        ensure_join(tx, &row.id, &next, &now_string)?;
        save_campaign(tx, &row)?;
        Ok(Some(next))
    })
}

pub fn start_campaign(store: &Store, id: &str, now: DateTime<Utc>) -> CampaignResult<Value> {
    with_tx(store, |tx| {
        let mut row = load_campaign(tx, id)?.ok_or_else(|| not_found("campaign not found"))?;
        if row.status != "prepared" {
            return Err(conflict("only a prepared campaign can be started"));
        }
        let others = active_campaigns(tx)?;
        for other in &others {
            if other.status == "running" {
                return Err(conflict("a campaign is already running"));
            }
        }
        let now_string = now_text(now);
        for other in &others {
            if other.id == row.id {
                continue;
            }
            if other.status == "stopped" {
                let mut ended = other.clone();
                set_campaign_status(&mut ended, "ended");
                if let Some(obj) = ended.data.as_object_mut() {
                    obj.insert("ended_at".to_string(), json!(now_string));
                }
                save_campaign(tx, &ended)?;
                tx.execute(
                    "DELETE FROM campaign_slots WHERE campaign = ?1",
                    params![ended.id],
                )
                .map_err(|e| db_err("end campaign slots", e))?;
                requests::stale_campaign_requests_tx(tx, &ended.id)?;
            }
        }
        let settings = load_settings(tx)?;
        let coordinator = match row
            .data
            .get("coordinator_machine")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .map(str::to_string)
        {
            Some(name) => {
                let data = load_machine(tx, &name)?
                    .ok_or_else(|| conflict("coordinator machine is not healthy"))?;
                if machine_excluded(&data) {
                    return Err(conflict("coordinator machine is excluded"));
                }
                if !machine_healthy(&data, now) {
                    return Err(conflict("coordinator machine is not healthy"));
                }
                if machine_stop_reason(&data).is_some() {
                    return Err(conflict("coordinator machine is stopped"));
                }
                if settings.subagent_cap(&name).is_none() {
                    return Err(conflict("coordinator machine has no subagent cap"));
                }
                name
            }
            None => {
                let (mut eligible, blocked) = eligible_machines(tx, now, &settings, None)?;
                if eligible.is_empty() {
                    let Some(reason) = blocked else {
                        return Err(conflict("no machine has checked in"));
                    };
                    return Err(conflict(format!("no machine can take work: {reason}")));
                }
                pick_random_machine(&mut eligible)
            }
        };
        set_campaign_status(&mut row, "running");
        if let Some(obj) = row.data.as_object_mut() {
            obj.insert("coordinator_machine".to_string(), json!(coordinator));
            obj.insert("started_at".to_string(), json!(now_string));
            obj.insert("ended_at".to_string(), Value::Null);
        }
        ensure_join(tx, &row.id, &coordinator, &now_string)?;
        save_campaign(tx, &row)?;
        Ok(row.data)
    })
}

fn stop_mode(body: &Value) -> CampaignResult<Mode> {
    match body {
        Value::Null => Ok(Mode::Force),
        Value::Object(obj) => match obj.get("mode") {
            None | Some(Value::Null) => Ok(Mode::Force),
            Some(Value::String(text)) => {
                Mode::parse(text).ok_or_else(|| invalid(format!("invalid stop mode: {text}")))
            }
            Some(_) => Err(invalid("stop mode must be a string")),
        },
        _ => Err(invalid("stop body must be an object")),
    }
}

pub fn stop_campaign(
    store: &Store,
    id: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    let mode = stop_mode(body)?;
    with_tx(store, |tx| {
        let mut row = load_campaign(tx, id)?.ok_or_else(|| not_found("campaign not found"))?;
        if row.status == "prepared" || row.status == "ended" {
            return Err(conflict(
                "only a running or stopped campaign can be stopped",
            ));
        }
        if row.status == "running" {
            set_campaign_status(&mut row, "stopped");
        }
        let stop = CampaignStop {
            campaign: row.id.clone(),
            scope: StopScope::Fleet,
            machine: String::new(),
            budget: String::new(),
            cause: StopCause::Admin,
            mode,
            since: now_text(now),
        };
        upsert_stop(tx, &stop)?;
        save_campaign(tx, &row)?;
        Ok(())
    })?;
    let evaluated = budget::evaluate_campaign(store, id, now, &BTreeSet::new())?;
    Ok(evaluated.campaign.data)
}

pub fn resume_campaign(store: &Store, id: &str, now: DateTime<Utc>) -> CampaignResult<Value> {
    for _ in 0..MAX_RETRY_ROUNDS {
        let evaluated = budget::evaluate_campaign(store, id, now, &BTreeSet::new())?;
        if evaluated.campaign.status == "prepared" || evaluated.campaign.status == "ended" {
            return Err(conflict("only a running or stopped campaign can resume"));
        }
        let settings = evaluated.snapshot.settings.clone();
        let snapshot = evaluated.snapshot;
        let mut conn = open_conn(store)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| db_err("begin transaction", e))?;
        if load_settings(&tx)? != settings
            || !budget::snapshot_fingerprint_matches(&tx, id, &snapshot)?
        {
            drop(tx);
            continue;
        }
        let mut row = load_campaign(&tx, id)?.ok_or_else(|| not_found("campaign not found"))?;
        if row.status == "prepared" || row.status == "ended" {
            return Err(conflict("only a running or stopped campaign can resume"));
        }
        tx.execute(
            "DELETE FROM campaign_stops WHERE campaign = ?1 AND cause = 'admin'",
            params![id],
        )
        .map_err(|e| db_err("resume admin stop", e))?;
        for stop in load_stops(&tx, id)? {
            if stop.cause != StopCause::Budget {
                continue;
            }
            let spec = settings.spec(stop.scope, &stop.machine, &stop.budget);
            let remove = match spec {
                None => true,
                Some(spec) => snapshot.used_for_key(&stop.key()) < spec.limit,
            };
            if remove {
                delete_stop(&tx, id, &stop.key(), StopCause::Budget)?;
            }
        }
        let remaining_fleet: Vec<CampaignStop> = load_stops(&tx, id)?
            .into_iter()
            .filter(|stop| stop.scope == StopScope::Fleet)
            .collect();
        if let Some(stop) = remaining_fleet.first() {
            if row.status != "stopped" {
                set_campaign_status(&mut row, "stopped");
                save_campaign(&tx, &row)?;
            }
            tx.commit().map_err(|e| db_err("commit resume", e))?;
            return Err(conflict(format!("fleet {} budget reached", stop.budget)));
        }
        if row.status == "stopped" {
            set_campaign_status(&mut row, "running");
            save_campaign(&tx, &row)?;
        }
        let data = row.data.clone();
        tx.commit().map_err(|e| db_err("commit resume", e))?;
        return Ok(data);
    }
    Err(conflict("campaign state changed concurrently; retry"))
}

pub fn get_campaign(store: &Store, id: &str, now: DateTime<Utc>) -> CampaignResult<Value> {
    requests::expire_due_if_needed(store, now)?;
    let evaluated = budget::evaluate_campaign(store, id, now, &BTreeSet::new())?;
    with_conn(store, |conn| {
        budget::campaign_detail_value(
            conn,
            &evaluated.campaign,
            &evaluated.snapshot,
            &evaluated.stops,
            now,
        )
    })
}

pub fn list_campaigns(
    store: &Store,
    limit: i64,
    offset: i64,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    requests::expire_due_if_needed(store, now)?;
    let active_ids: Vec<String> = with_conn(store, |conn| {
        Ok(active_campaigns(conn)?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })?;
    for id in active_ids {
        budget::evaluate_campaign(store, &id, now, &BTreeSet::new())?;
    }
    with_conn(store, |conn| {
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM campaigns", [], |row| row.get(0))
            .map_err(|e| db_err("count campaigns", e))?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, id, status, data FROM campaigns
                 ORDER BY seq DESC LIMIT ?1 OFFSET ?2",
            )
            .map_err(|e| db_err("list campaigns", e))?;
        let rows = stmt
            .query_map(params![limit, offset], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| db_err("list campaigns", e))?;
        let mut items = vec![];
        for row in rows {
            let (seq, id, status, text) = row.map_err(|e| db_err("list campaigns", e))?;
            let campaign = campaign_row(seq, id, status, text)?;
            items.push(campaign.data);
        }
        Ok(json!({
            "count": items.len(),
            "total": total,
            "campaigns": items,
        }))
    })
}

pub fn list_machines(
    store: &Store,
    limit: i64,
    offset: i64,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    with_conn(store, |conn| {
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM campaign_machines", [], |row| {
                row.get(0)
            })
            .map_err(|e| db_err("count machines", e))?;
        let mut stmt = conn
            .prepare("SELECT name, data FROM campaign_machines ORDER BY name LIMIT ?1 OFFSET ?2")
            .map_err(|e| db_err("list machines", e))?;
        let rows = stmt
            .query_map(params![limit, offset], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| db_err("list machines", e))?;
        let settings = load_settings(conn)?;
        let mut machines = vec![];
        for row in rows {
            let (name, text) = row.map_err(|e| db_err("list machines", e))?;
            let data: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            machines.push(machine_value(conn, &name, &data, now, &settings)?);
        }
        Ok(json!({
            "count": machines.len(),
            "total": total,
            "machines": machines,
        }))
    })
}

pub fn set_machine_auto_accept(
    store: &Store,
    name: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    if name.trim().is_empty() {
        return Err(invalid("machine name must not be empty"));
    }
    let Some(obj) = body.as_object() else {
        return Err(invalid("machine body must be a JSON object"));
    };
    let bool_field = |key: &str| -> CampaignResult<Option<bool>> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(flag)) => Ok(Some(*flag)),
            Some(_) => Err(invalid(format!("{key} must be true or false"))),
        }
    };
    let auto_accept = bool_field("auto_accept")?;
    let excluded = bool_field("excluded")?;
    let resume = bool_field("resume")?;
    let model_present = obj.contains_key("model");
    let model = match obj.get("model") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => Some(Some(ModelRef::parse(value)?)),
    };
    if auto_accept.is_none() && excluded.is_none() && !model_present && resume.is_none() {
        return Err(invalid(
            "auto_accept, excluded, model or resume must be set",
        ));
    }
    with_tx(store, |tx| {
        let existing = load_machine(tx, name)?;
        if (model_present || resume.is_some()) && existing.is_none() {
            return Err(not_found("machine not found"));
        }
        let mut data = existing.unwrap_or_else(|| {
            let mut map = Map::new();
            map.insert("name".to_string(), json!(name));
            map.insert("auto_accept".to_string(), json!(false));
            map.insert("excluded".to_string(), json!(false));
            Value::Object(map)
        });
        if let Some(Some(chosen)) = &model {
            let reported = data
                .get("models")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| ModelRef::parse(item).ok())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !reported.iter().any(|item| item == chosen) {
                return Err(invalid("model is not reported by the machine"));
            }
        }
        let mut clear_stop = false;
        if let Some(chosen) = &model {
            let current = data
                .get("model")
                .filter(|value| !value.is_null())
                .and_then(|value| ModelRef::parse(value).ok());
            if current.as_ref() != chosen.as_ref() {
                clear_stop = true;
            }
        }
        if resume == Some(true) {
            clear_stop = true;
        }
        if let Some(map) = data.as_object_mut() {
            map.insert("name".to_string(), json!(name));
            if let Some(auto_accept) = auto_accept {
                map.insert("auto_accept".to_string(), json!(auto_accept));
            } else {
                map.entry("auto_accept".to_string())
                    .or_insert_with(|| json!(false));
            }
            if let Some(excluded) = excluded {
                map.insert("excluded".to_string(), json!(excluded));
            } else {
                map.entry("excluded".to_string())
                    .or_insert_with(|| json!(false));
            }
            if let Some(chosen) = &model {
                map.insert(
                    "model".to_string(),
                    chosen
                        .as_ref()
                        .map(ModelRef::to_json)
                        .unwrap_or(Value::Null),
                );
            }
        }
        if clear_stop {
            clear_machine_stop(&mut data);
        }
        save_machine(tx, name, &data)?;
        let settings = load_settings(tx)?;
        machine_value(tx, name, &data, now, &settings)
    })
}
