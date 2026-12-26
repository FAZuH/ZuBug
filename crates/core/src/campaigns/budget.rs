use std::collections::BTreeMap;
use std::collections::BTreeSet;

use chrono::DateTime;
use chrono::Utc;
use rusqlite::params;
use rusqlite::params_from_iter;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use serde_json::json;
use serde_json::Map;
use serde_json::Value;

use super::db_err;
use super::delete_stop;
use super::joined_machines;
use super::load_campaign;
use super::load_machine;
use super::load_settings;
use super::load_stops;
use super::model::*;
use super::now_text;
use super::save_campaign;
use super::set_campaign_status;
use super::upsert_stop;
use super::with_conn;
use super::with_tx;
use super::CampaignRow;
use crate::store::split_finding_path;
use crate::store::Store;

#[cfg(test)]
pub(super) static EVENT_ROWS_PARSED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub(super) fn active_slot_count(
    conn: &Connection,
    campaign: &str,
    machine: Option<&str>,
    now_string: &str,
) -> CampaignResult<i64> {
    match machine {
        Some(machine) => conn
            .query_row(
                "SELECT COUNT(*) FROM campaign_slots WHERE campaign = ?1 AND machine = ?2 AND expires_at > ?3",
                params![campaign, machine, now_string],
                |row| row.get(0),
            )
            .map_err(|e| db_err("active slots", e)),
        None => conn
            .query_row(
                "SELECT COUNT(*) FROM campaign_slots WHERE campaign = ?1 AND expires_at > ?2",
                params![campaign, now_string],
                |row| row.get(0),
            )
            .map_err(|e| db_err("active slots", e)),
    }
}

#[derive(Debug, Clone)]
struct ReachEvent {
    state_to: String,
    ts: Option<DateTime<Utc>>,
}

fn load_reach_events(
    conn: &Connection,
    programs: &BTreeSet<String>,
) -> CampaignResult<BTreeMap<String, Vec<ReachEvent>>> {
    let mut out: BTreeMap<String, Vec<ReachEvent>> = BTreeMap::new();
    if programs.is_empty() {
        return Ok(out);
    }
    let placeholders = vec!["?"; programs.len()].join(", ");
    let sql =
        format!("SELECT program, data FROM events WHERE program IN ({placeholders}) ORDER BY seq");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| db_err("finding events", e))?;
    let rows = stmt
        .query_map(
            params_from_iter(programs.iter().map(String::as_str)),
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .map_err(|e| db_err("finding events", e))?;
    for row in rows {
        let (program, text) = row.map_err(|e| db_err("finding events", e))?;
        #[cfg(test)]
        EVENT_ROWS_PARSED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let Ok(event) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if event.get("event").and_then(Value::as_str) != Some("finding_set") {
            continue;
        }
        let Some(raw) = event
            .get("finding")
            .and_then(Value::as_str)
            .or_else(|| event.pointer("/data/finding").and_then(Value::as_str))
        else {
            continue;
        };
        let reference = if raw.contains('/') {
            raw.to_string()
        } else if program.is_empty() {
            continue;
        } else {
            format!("{program}/{raw}")
        };
        let Some(state_to) = event.pointer("/data/state_to").and_then(Value::as_str) else {
            continue;
        };
        let ts = event
            .get("ts")
            .and_then(Value::as_str)
            .and_then(|text| parse_timestamp(text).ok());
        out.entry(reference).or_default().push(ReachEvent {
            state_to: state_to.to_string(),
            ts,
        });
    }
    Ok(out)
}

fn first_reach_after(
    events: Option<&Vec<ReachEvent>>,
    counts_from: &str,
    started: DateTime<Utc>,
) -> bool {
    let Some(events) = events else {
        return false;
    };
    for event in events {
        if state_reaches(counts_from, &event.state_to) {
            return event.ts.is_some_and(|ts| ts >= started);
        }
    }
    false
}

fn finding_passes_filter(
    spec: Option<&BudgetSpec>,
    reference: &str,
    severity_levels: &BTreeMap<String, String>,
    prices: &BTreeMap<String, Value>,
) -> bool {
    let Some(spec) = spec else {
        return true;
    };
    if let Some(min_severity) = &spec.min_severity {
        let level = severity_levels
            .get(reference)
            .map(String::as_str)
            .unwrap_or("unknown");
        if severity_level_rank(level) < severity_level_rank(min_severity) {
            return false;
        }
    }
    if let Some(min_price) = spec.min_price_usd {
        let Some(price) = prices.get(reference) else {
            return false;
        };
        let resolved = price.get("status").and_then(Value::as_str) == Some("resolved");
        if !resolved {
            return false;
        }
        let low = price
            .pointer("/band/low")
            .and_then(Value::as_f64)
            .unwrap_or(-1.0);
        if low < min_price {
            return false;
        }
    }
    true
}

fn count_scope_findings(
    refs: &BTreeSet<String>,
    started: Option<DateTime<Utc>>,
    spec: Option<&BudgetSpec>,
    reach: &BTreeMap<String, Vec<ReachEvent>>,
    records: &BTreeMap<String, Value>,
    severity_levels: &BTreeMap<String, String>,
    prices: &BTreeMap<String, Value>,
) -> Vec<String> {
    let Some(started) = started else {
        return Vec::new();
    };
    let counts_from = spec
        .and_then(|spec| spec.counts_from.as_deref())
        .unwrap_or(DEFAULT_COUNTS_FROM);
    let mut counted = Vec::new();
    for reference in refs {
        if !records.contains_key(reference) {
            continue;
        }
        if !first_reach_after(reach.get(reference), counts_from, started) {
            continue;
        }
        if !finding_passes_filter(spec, reference, severity_levels, prices) {
            continue;
        }
        counted.push(reference.clone());
    }
    counted
}

#[derive(Debug, Clone)]
pub(super) struct BudgetSnapshot {
    pub settings: BudgetSettings,
    usage: BTreeMap<(StopScope, String), Usage>,
    pub fleet_findings: Vec<String>,
}

impl BudgetSnapshot {
    pub(super) fn usage_for(&self, scope: StopScope, machine: &str) -> Usage {
        let key = (
            scope,
            match scope {
                StopScope::Fleet => String::new(),
                StopScope::Machine => machine.to_string(),
            },
        );
        self.usage.get(&key).cloned().unwrap_or_default()
    }

    pub(super) fn used_for_key(&self, key: &BudgetKey) -> i64 {
        self.usage_for(key.scope, &key.machine).get(&key.budget)
    }
}

fn note_findings_spec(spec: Option<&BudgetSpec>, need_severity: &mut bool, need_price: &mut bool) {
    if let Some(spec) = spec {
        if spec.min_severity.is_some() {
            *need_severity = true;
        }
        if spec.min_price_usd.is_some() {
            *need_price = true;
        }
    }
}

pub(super) fn load_snapshot(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    settings: &BudgetSettings,
    now: DateTime<Utc>,
) -> CampaignResult<BudgetSnapshot> {
    let joins_list = joined_machines(conn, &campaign.id)?;
    let joins: BTreeMap<String, String> = joins_list.iter().cloned().collect();
    let end = if campaign.status == "ended" {
        campaign
            .data
            .get("ended_at")
            .and_then(Value::as_str)
            .and_then(|text| parse_timestamp(text).ok())
            .unwrap_or(now)
    } else {
        now
    };

    let mut fleet_refs: BTreeSet<String> = BTreeSet::new();
    let mut machine_refs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT machine, ref FROM campaign_reported_findings
                 WHERE campaign = ?1 ORDER BY ref, machine",
            )
            .map_err(|e| db_err("reported findings", e))?;
        let rows = stmt
            .query_map(params![campaign.id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| db_err("reported findings", e))?;
        for row in rows {
            let (machine, reference) = row.map_err(|e| db_err("reported findings", e))?;
            fleet_refs.insert(reference.clone());
            machine_refs.entry(machine).or_default().insert(reference);
        }
    }

    let mut machine_tokens: BTreeMap<String, i64> = BTreeMap::new();
    let mut fleet_tokens = 0i64;
    {
        let mut stmt = conn
            .prepare("SELECT machine, data FROM campaign_sessions WHERE campaign = ?1")
            .map_err(|e| db_err("campaign sessions", e))?;
        let rows = stmt
            .query_map(params![campaign.id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| db_err("campaign sessions", e))?;
        for row in rows {
            let (machine, text) = row.map_err(|e| db_err("campaign sessions", e))?;
            let Ok(data) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if data.get("counts").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let Some(tokens_value) = data.get("tokens") else {
                continue;
            };
            let parsed = SessionTokens::parse(tokens_value)?;
            let total = parsed.counted_total();
            fleet_tokens = fleet_tokens.saturating_add(total);
            let entry = machine_tokens.entry(machine).or_insert(0);
            *entry = entry.saturating_add(total);
        }
    }

    let now_string = now_text(now);
    let mut machine_slots: BTreeMap<String, i64> = BTreeMap::new();
    let mut fleet_slots = 0i64;
    {
        let mut stmt = conn
            .prepare(
                "SELECT machine, COUNT(*) FROM campaign_slots
                 WHERE campaign = ?1 AND expires_at > ?2 GROUP BY machine ORDER BY machine",
            )
            .map_err(|e| db_err("active slots", e))?;
        let rows = stmt
            .query_map(params![campaign.id, now_string], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| db_err("active slots", e))?;
        for row in rows {
            let (machine, count) = row.map_err(|e| db_err("active slots", e))?;
            fleet_slots = fleet_slots.saturating_add(count);
            machine_slots.insert(machine, count);
        }
    }

    let mut machine_names: BTreeSet<String> = BTreeSet::new();
    for machine in joins.keys() {
        machine_names.insert(machine.clone());
    }
    for machine in settings.machines.keys() {
        machine_names.insert(machine.clone());
    }
    for machine in machine_refs.keys() {
        machine_names.insert(machine.clone());
    }
    for machine in machine_tokens.keys() {
        machine_names.insert(machine.clone());
    }
    for machine in machine_slots.keys() {
        machine_names.insert(machine.clone());
    }

    let mut programs: BTreeSet<String> = BTreeSet::new();
    for reference in &fleet_refs {
        if let Ok((platform, handle, _)) = split_finding_path(reference) {
            programs.insert(format!("{platform}/{handle}"));
        }
    }
    let mut records: BTreeMap<String, Value> = BTreeMap::new();
    for reference in &fleet_refs {
        let Ok((platform, handle, slug)) = split_finding_path(reference) else {
            continue;
        };
        let record_text: Option<String> = conn
            .query_row(
                "SELECT data FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3",
                params![platform, handle, slug],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| db_err("load reported finding", e))?;
        let Some(record_text) = record_text else {
            continue;
        };
        let Ok(finding) = serde_json::from_str::<Value>(&record_text) else {
            continue;
        };
        records.insert(reference.clone(), finding);
    }

    let mut need_severity = false;
    let mut need_price = false;
    note_findings_spec(
        settings.fleet.get(BUDGET_FINDINGS),
        &mut need_severity,
        &mut need_price,
    );
    for budgets in settings.machines.values() {
        note_findings_spec(
            budgets.get(BUDGET_FINDINGS),
            &mut need_severity,
            &mut need_price,
        );
    }
    let mut severity_levels: BTreeMap<String, String> = BTreeMap::new();
    if need_severity {
        for (reference, finding) in &records {
            let level = crate::severity::view(finding)
                .map(|view| view.level)
                .unwrap_or_else(|_| "unknown".to_string());
            severity_levels.insert(reference.clone(), level);
        }
    }
    let mut prices: BTreeMap<String, Value> = BTreeMap::new();
    if need_price {
        for (reference, finding) in &records {
            prices.insert(
                reference.clone(),
                crate::price::resolve_price(store, finding),
            );
        }
    }
    let reach = load_reach_events(conn, &programs)?;

    let fleet_start = match campaign
        .data
        .get("started_at")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        Some(text) => Some(parse_timestamp(&text)?),
        None => None,
    };
    let fleet_time = fleet_start
        .map(|started| (end - started).num_seconds().max(0))
        .unwrap_or(0);
    let fleet_findings = count_scope_findings(
        &fleet_refs,
        fleet_start,
        settings.fleet.get(BUDGET_FINDINGS),
        &reach,
        &records,
        &severity_levels,
        &prices,
    );

    let mut usage: BTreeMap<(StopScope, String), Usage> = BTreeMap::new();
    usage.insert(
        (StopScope::Fleet, String::new()),
        Usage {
            time_seconds: fleet_time,
            tokens: fleet_tokens,
            findings: fleet_findings.len() as i64,
            subagents: fleet_slots,
        },
    );

    for machine in machine_names {
        let tokens = *machine_tokens.get(&machine).unwrap_or(&0);
        let subagents = *machine_slots.get(&machine).unwrap_or(&0);
        let started = match joins.get(&machine) {
            Some(text) => Some(parse_timestamp(text)?),
            None => None,
        };
        let time_seconds = started
            .map(|started| (end - started).num_seconds().max(0))
            .unwrap_or(0);
        let refs = machine_refs.get(&machine).cloned().unwrap_or_default();
        let counted = count_scope_findings(
            &refs,
            started,
            settings.findings_spec(StopScope::Machine, &machine),
            &reach,
            &records,
            &severity_levels,
            &prices,
        );
        usage.insert(
            (StopScope::Machine, machine),
            Usage {
                time_seconds,
                tokens,
                findings: counted.len() as i64,
                subagents,
            },
        );
    }

    Ok(BudgetSnapshot {
        settings: settings.clone(),
        usage,
        fleet_findings,
    })
}

#[derive(Debug, Default, Clone)]
pub(super) struct BudgetPlan {
    upserts: Vec<CampaignStop>,
    deletes: Vec<(BudgetKey, StopCause)>,
    status: Option<&'static str>,
}

impl BudgetPlan {
    pub(super) fn is_empty(&self) -> bool {
        self.upserts.is_empty() && self.deletes.is_empty() && self.status.is_none()
    }
}

pub(super) fn plan_budget_changes(
    campaign: &CampaignRow,
    snapshot: &BudgetSnapshot,
    existing: &[CampaignStop],
    now_string: &str,
    changed: &BTreeSet<BudgetKey>,
) -> BudgetPlan {
    let mut plan = BudgetPlan::default();
    if campaign.status != "running" && campaign.status != "stopped" {
        return plan;
    }
    let mut budget_stops: BTreeMap<BudgetKey, CampaignStop> = existing
        .iter()
        .filter(|stop| stop.cause == StopCause::Budget)
        .map(|stop| (stop.key(), stop.clone()))
        .collect();

    let mut specs: Vec<(BudgetKey, BudgetSpec)> = Vec::new();
    for budget in STOP_BUDGETS {
        if let Some(spec) = snapshot.settings.fleet.get(*budget) {
            specs.push((
                BudgetKey {
                    scope: StopScope::Fleet,
                    machine: String::new(),
                    budget: (*budget).to_string(),
                },
                spec.clone(),
            ));
        }
    }
    for (machine, budgets) in &snapshot.settings.machines {
        for budget in STOP_BUDGETS {
            if let Some(spec) = budgets.get(*budget) {
                specs.push((
                    BudgetKey {
                        scope: StopScope::Machine,
                        machine: machine.clone(),
                        budget: (*budget).to_string(),
                    },
                    spec.clone(),
                ));
            }
        }
    }

    let mut configured = BTreeSet::new();
    for (key, spec) in specs {
        configured.insert(key.clone());
        let used = snapshot.used_for_key(&key);
        let existing_stop = budget_stops.get(&key).cloned();
        if used >= spec.limit {
            let mode = spec
                .mode
                .unwrap_or_else(|| Mode::default_for(&key.budget).unwrap_or(Mode::Soft));
            let since = existing_stop
                .as_ref()
                .map(|stop| stop.since.clone())
                .unwrap_or_else(|| now_string.to_string());
            let needs_upsert = existing_stop
                .as_ref()
                .map(|stop| stop.mode != mode)
                .unwrap_or(true);
            if needs_upsert {
                let stop = CampaignStop {
                    campaign: campaign.id.clone(),
                    scope: key.scope,
                    machine: key.machine.clone(),
                    budget: key.budget.clone(),
                    cause: StopCause::Budget,
                    mode,
                    since,
                };
                plan.upserts.push(stop.clone());
                budget_stops.insert(key.clone(), stop);
            }
        } else if let Some(_stop) = existing_stop {
            if changed.contains(&key) {
                plan.deletes.push((key.clone(), StopCause::Budget));
                budget_stops.remove(&key);
            }
        }
    }

    let removed_keys: Vec<BudgetKey> = budget_stops
        .keys()
        .filter(|key| !configured.contains(*key))
        .cloned()
        .collect();
    for key in removed_keys {
        plan.deletes.push((key.clone(), StopCause::Budget));
        budget_stops.remove(&key);
    }

    let admin_fleet_stop = existing
        .iter()
        .any(|stop| stop.cause != StopCause::Budget && stop.scope == StopScope::Fleet);
    let has_fleet_stop = admin_fleet_stop
        || budget_stops
            .values()
            .any(|stop| stop.scope == StopScope::Fleet);
    let desired = if has_fleet_stop { "stopped" } else { "running" };
    if campaign.status != desired {
        plan.status = Some(desired);
    }
    plan
}

pub(super) fn apply_budget_plan_tx(
    conn: &Connection,
    campaign_id: &str,
    plan: &BudgetPlan,
) -> CampaignResult<Option<CampaignRow>> {
    for (key, cause) in &plan.deletes {
        delete_stop(conn, campaign_id, key, *cause)?;
    }
    for stop in &plan.upserts {
        upsert_stop(conn, stop)?;
    }
    let Some(mut row) = load_campaign(conn, campaign_id)? else {
        return Ok(None);
    };
    if row.status == "running" || row.status == "stopped" {
        let has_fleet: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM campaign_stops WHERE campaign = ?1 AND scope = 'fleet')",
                params![campaign_id],
                |row| row.get(0),
            )
            .map_err(|e| db_err("reconcile campaign status", e))?;
        let desired = if has_fleet != 0 { "stopped" } else { "running" };
        if row.status != desired {
            set_campaign_status(&mut row, desired);
            save_campaign(conn, &row)?;
        }
    }
    Ok(Some(row))
}

pub(super) fn apply_budget_plan(
    store: &Store,
    campaign_id: &str,
    plan: &BudgetPlan,
) -> CampaignResult<CampaignRow> {
    let row = with_tx(store, |tx| apply_budget_plan_tx(tx, campaign_id, plan))?;
    row.ok_or_else(|| not_found("campaign not found"))
}

pub(super) struct EvaluatedCampaign {
    pub campaign: CampaignRow,
    pub snapshot: BudgetSnapshot,
    pub stops: Vec<CampaignStop>,
}

pub(super) fn evaluate_campaign(
    store: &Store,
    id: &str,
    now: DateTime<Utc>,
    changed: &BTreeSet<BudgetKey>,
) -> CampaignResult<EvaluatedCampaign> {
    let (row, snapshot, stops, plan) = with_conn(store, |conn| {
        let row = load_campaign(conn, id)?.ok_or_else(|| not_found("campaign not found"))?;
        let settings = load_settings(conn)?;
        let stops = load_stops(conn, &row.id)?;
        let snapshot = load_snapshot(store, conn, &row, &settings, now)?;
        let plan = if row.status == "running" || row.status == "stopped" {
            plan_budget_changes(&row, &snapshot, &stops, &now_text(now), changed)
        } else {
            BudgetPlan::default()
        };
        Ok((row, snapshot, stops, plan))
    })?;
    let (campaign, stops) = if plan.is_empty() {
        (row, stops)
    } else {
        let campaign = apply_budget_plan(store, id, &plan)?;
        let stops = with_conn(store, |conn| load_stops(conn, id))?;
        (campaign, stops)
    };
    Ok(EvaluatedCampaign {
        campaign,
        snapshot,
        stops,
    })
}

pub(super) fn strictest_stop_for_machine(
    snapshot: &BudgetSnapshot,
    stops: &[CampaignStop],
    machine: &str,
    now: DateTime<Utc>,
) -> Option<Value> {
    let mut best: Option<(i32, Value)> = None;
    for stop in stops {
        let applies = stop.scope == StopScope::Fleet
            || (stop.scope == StopScope::Machine && stop.machine == machine);
        if !applies {
            continue;
        }
        let value = stop_json(snapshot, stop, now);
        let interrupt = value
            .get("interrupt")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let rank = if interrupt {
            3
        } else if stop.mode == Mode::Warn {
            2
        } else {
            1
        };
        if best.as_ref().map(|(r, _)| rank > *r).unwrap_or(true) {
            best = Some((rank, value));
        }
    }
    best.map(|(_, value)| value)
}

fn stop_interrupt(snapshot: &BudgetSnapshot, stop: &CampaignStop, now: DateTime<Utc>) -> bool {
    let settings = &snapshot.settings;
    match stop.mode {
        Mode::Force => true,
        Mode::Soft => false,
        Mode::Warn => {
            let elapsed = parse_timestamp(&stop.since)
                .map(|since| (now - since).num_seconds() >= settings.warn_grace_seconds)
                .unwrap_or(false);
            if elapsed {
                return true;
            }
            if stop.cause == StopCause::Budget {
                let Some(spec) = settings.spec(stop.scope, &stop.machine, &stop.budget) else {
                    return false;
                };
                let used = snapshot.used_for_key(&stop.key());
                let threshold =
                    (spec.limit as i128).saturating_mul(settings.warn_grace_percent as i128);
                (used as i128).saturating_mul(100) >= threshold
            } else {
                false
            }
        }
    }
}

fn stop_json(snapshot: &BudgetSnapshot, stop: &CampaignStop, now: DateTime<Utc>) -> Value {
    let interrupt = stop_interrupt(snapshot, stop, now);
    let mut map = Map::new();
    map.insert("scope".to_string(), json!(stop.scope.as_str()));
    if stop.scope == StopScope::Machine {
        map.insert("machine".to_string(), json!(stop.machine));
    }
    map.insert("cause".to_string(), json!(stop.cause.as_str()));
    if stop.cause == StopCause::Budget {
        map.insert("budget".to_string(), json!(stop.budget));
    }
    map.insert("mode".to_string(), json!(stop.mode.as_str()));
    map.insert("since".to_string(), json!(stop.since));
    map.insert("interrupt".to_string(), json!(interrupt));
    Value::Object(map)
}

fn limit_item(
    scope: StopScope,
    machine: Option<&str>,
    budget: &str,
    spec: &BudgetSpec,
    used: i64,
) -> Value {
    let mut map = Map::new();
    map.insert("scope".to_string(), json!(scope.as_str()));
    if let Some(machine) = machine {
        map.insert("machine".to_string(), json!(machine));
    }
    map.insert("budget".to_string(), json!(budget));
    map.insert("limit".to_string(), json!(spec.limit));
    map.insert("used".to_string(), json!(used));
    if let Some(mode) = spec.mode {
        map.insert("mode".to_string(), json!(mode.as_str()));
    }
    Value::Object(map)
}

pub(super) fn limits_from_snapshot(
    snapshot: &BudgetSnapshot,
    machine_names: &[String],
) -> Vec<Value> {
    let settings = &snapshot.settings;
    let mut out = Vec::new();
    let fleet_usage = snapshot.usage_for(StopScope::Fleet, "");
    for budget in ALL_BUDGETS {
        if let Some(spec) = settings.fleet.get(*budget) {
            out.push(limit_item(
                StopScope::Fleet,
                None,
                budget,
                spec,
                fleet_usage.get(budget),
            ));
        }
    }
    let mut machines: Vec<String> = machine_names.to_vec();
    machines.sort();
    machines.dedup();
    for machine in machines {
        let Some(budgets) = settings.machines.get(&machine) else {
            continue;
        };
        let usage = snapshot.usage_for(StopScope::Machine, &machine);
        for budget in ALL_BUDGETS {
            if let Some(spec) = budgets.get(*budget) {
                out.push(limit_item(
                    StopScope::Machine,
                    Some(&machine),
                    budget,
                    spec,
                    usage.get(budget),
                ));
            }
        }
    }
    out
}

fn waiting_value(
    conn: &Connection,
    joins: &[(String, String)],
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    for (machine, _) in joins {
        let Some(data) = load_machine(conn, machine)? else {
            continue;
        };
        let Some(until_text) = data
            .get("quota_wait_until")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let Ok(until) = parse_timestamp(&until_text) else {
            continue;
        };
        if until > now {
            return Ok(json!({"reason": "quota", "until": until_text}));
        }
    }
    Ok(Value::Null)
}

pub(super) fn campaign_detail_value(
    conn: &Connection,
    campaign: &CampaignRow,
    snapshot: &BudgetSnapshot,
    stops: &[CampaignStop],
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    let joins = joined_machines(conn, &campaign.id)?;
    let fleet_usage = snapshot.usage_for(StopScope::Fleet, "");
    let mut machines_usage = Map::new();
    for (machine, _) in &joins {
        machines_usage.insert(
            machine.clone(),
            snapshot.usage_for(StopScope::Machine, machine).to_json(),
        );
    }
    let machine_names: Vec<String> = joins.iter().map(|(machine, _)| machine.clone()).collect();
    let limits = limits_from_snapshot(snapshot, &machine_names);
    let stops: Vec<Value> = stops
        .iter()
        .map(|stop| stop_json(snapshot, stop, now))
        .collect();
    let waiting = waiting_value(conn, &joins, now)?;
    Ok(json!({
        "campaign": campaign.data,
        "usage": {
            "fleet": fleet_usage.to_json(),
            "machines": Value::Object(machines_usage),
        },
        "limits": limits,
        "stops": stops,
        "waiting": waiting,
        "findings": snapshot.fleet_findings,
        "grants": [],
    }))
}

pub(super) fn has_applicable_stop(
    conn: &Connection,
    campaign: &str,
    machine: &str,
) -> CampaignResult<bool> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM campaign_stops WHERE campaign = ?1 AND (scope = 'fleet' OR (scope = 'machine' AND machine = ?2))",
            params![campaign, machine],
            |row| row.get(0),
        )
        .map_err(|e| db_err("applicable stops", e))?;
    Ok(count > 0)
}
