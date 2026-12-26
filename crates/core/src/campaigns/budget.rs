use std::collections::BTreeMap;
use std::collections::BTreeSet;

use chrono::DateTime;
use chrono::Utc;
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use serde_json::json;
use serde_json::Map;
use serde_json::Value;

use super::db_err;
use super::delete_stop;
use super::joined_machines;
use super::load_join;
use super::load_machine;
use super::load_stops;
use super::model::*;
use super::now_text;
use super::set_campaign_status;
use super::upsert_stop;
use super::CampaignRow;
use crate::store::split_finding_path;
use crate::store::Store;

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

fn event_finding_matches(event: &Value, reference: &str, slug: &str) -> bool {
    let raw = event
        .get("finding")
        .and_then(Value::as_str)
        .or_else(|| event.pointer("/data/finding").and_then(Value::as_str));
    match raw {
        Some(raw) if raw.contains('/') => raw == reference,
        Some(raw) => raw == slug,
        None => false,
    }
}

fn first_reached_after(
    conn: &Connection,
    program: &str,
    reference: &str,
    slug: &str,
    counts_from: &str,
    started: DateTime<Utc>,
) -> CampaignResult<bool> {
    let mut stmt = conn
        .prepare("SELECT data FROM events WHERE program = ?1 ORDER BY seq")
        .map_err(|e| db_err("finding events", e))?;
    let rows = stmt
        .query_map(params![program], |row| row.get::<_, String>(0))
        .map_err(|e| db_err("finding events", e))?;
    for row in rows {
        let text = row.map_err(|e| db_err("finding events", e))?;
        let Ok(event) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if event.get("event").and_then(Value::as_str) != Some("finding_set") {
            continue;
        }
        if !event_finding_matches(&event, reference, slug) {
            continue;
        }
        let Some(state_to) = event.pointer("/data/state_to").and_then(Value::as_str) else {
            continue;
        };
        if !state_reaches(counts_from, state_to) {
            continue;
        }
        let Some(ts) = event.get("ts").and_then(Value::as_str) else {
            return Ok(false);
        };
        let Ok(reached) = parse_timestamp(ts) else {
            return Ok(false);
        };
        return Ok(reached >= started);
    }
    Ok(false)
}

fn finding_passes_filter(
    store: &Store,
    finding: &Value,
    spec: Option<&BudgetSpec>,
) -> CampaignResult<bool> {
    let Some(spec) = spec else {
        return Ok(true);
    };
    if let Some(min_severity) = &spec.min_severity {
        let level = crate::severity::view(finding)
            .map(|view| view.level)
            .unwrap_or_else(|_| "unknown".to_string());
        if severity_level_rank(&level) < severity_level_rank(min_severity) {
            return Ok(false);
        }
    }
    if let Some(min_price) = spec.min_price_usd {
        let price = crate::price::resolve_price(store, finding);
        let resolved = price.get("status").and_then(Value::as_str) == Some("resolved");
        if !resolved {
            return Ok(false);
        }
        let low = price
            .pointer("/band/low")
            .and_then(Value::as_f64)
            .unwrap_or(-1.0);
        if low < min_price {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn counted_finding_refs(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    findings_spec: Option<&BudgetSpec>,
    scope: StopScope,
    machine: &str,
    _now: DateTime<Utc>,
) -> CampaignResult<Vec<String>> {
    let start_text = match scope {
        StopScope::Fleet => campaign
            .data
            .get("started_at")
            .and_then(Value::as_str)
            .map(str::to_string),
        StopScope::Machine => load_join(conn, &campaign.id, machine)?,
    };
    let Some(start_text) = start_text else {
        return Ok(Vec::new());
    };
    let started = parse_timestamp(&start_text)?;
    let counts_from = findings_spec
        .and_then(|spec| spec.counts_from.as_deref())
        .unwrap_or(DEFAULT_COUNTS_FROM);

    let mut stmt = match scope {
        StopScope::Fleet => conn
            .prepare(
                "SELECT DISTINCT ref FROM campaign_reported_findings WHERE campaign = ?1 ORDER BY ref",
            )
            .map_err(|e| db_err("reported findings", e))?,
        StopScope::Machine => conn
            .prepare(
                "SELECT DISTINCT ref FROM campaign_reported_findings WHERE campaign = ?1 AND machine = ?2 ORDER BY ref",
            )
            .map_err(|e| db_err("reported findings", e))?,
    };
    let refs: Vec<String> = match scope {
        StopScope::Fleet => stmt
            .query_map(params![campaign.id], |row| row.get::<_, String>(0))
            .map_err(|e| db_err("reported findings", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| db_err("reported findings", e))?,
        StopScope::Machine => stmt
            .query_map(params![campaign.id, machine], |row| row.get::<_, String>(0))
            .map_err(|e| db_err("reported findings", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| db_err("reported findings", e))?,
    };

    let mut counted = BTreeSet::new();
    for reference in refs {
        let Ok((platform, handle, slug)) = split_finding_path(&reference) else {
            continue;
        };
        let program = format!("{platform}/{handle}");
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
        if !first_reached_after(conn, &program, &reference, &slug, counts_from, started)? {
            continue;
        }
        if !finding_passes_filter(store, &finding, findings_spec)? {
            continue;
        }
        counted.insert(reference);
    }
    Ok(counted.into_iter().collect())
}

pub(super) fn compute_usage(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    now: DateTime<Utc>,
    scope: StopScope,
    machine: &str,
    findings_spec: Option<&BudgetSpec>,
) -> CampaignResult<Usage> {
    let started_text = match scope {
        StopScope::Fleet => campaign
            .data
            .get("started_at")
            .and_then(Value::as_str)
            .map(str::to_string),
        StopScope::Machine => load_join(conn, &campaign.id, machine)?,
    };
    let time_seconds = match started_text {
        None => 0,
        Some(text) => {
            let started = parse_timestamp(&text)?;
            let ended = if campaign.status == "ended" {
                campaign
                    .data
                    .get("ended_at")
                    .and_then(Value::as_str)
                    .and_then(|text| parse_timestamp(text).ok())
                    .unwrap_or(now)
            } else {
                now
            };
            (ended - started).num_seconds().max(0)
        }
    };

    let mut tokens = 0i64;
    {
        let mut stmt = match scope {
            StopScope::Fleet => conn
                .prepare("SELECT data FROM campaign_sessions WHERE campaign = ?1")
                .map_err(|e| db_err("campaign sessions", e))?,
            StopScope::Machine => conn
                .prepare("SELECT data FROM campaign_sessions WHERE campaign = ?1 AND machine = ?2")
                .map_err(|e| db_err("campaign sessions", e))?,
        };
        let rows = match scope {
            StopScope::Fleet => stmt
                .query_map(params![campaign.id], |row| row.get::<_, String>(0))
                .map_err(|e| db_err("campaign sessions", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| db_err("campaign sessions", e))?,
            StopScope::Machine => stmt
                .query_map(params![campaign.id, machine], |row| row.get::<_, String>(0))
                .map_err(|e| db_err("campaign sessions", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| db_err("campaign sessions", e))?,
        };
        for row in rows {
            let Ok(data) = serde_json::from_str::<Value>(&row) else {
                continue;
            };
            if data.get("counts").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let Some(tokens_value) = data.get("tokens") else {
                continue;
            };
            let parsed = SessionTokens::parse(tokens_value)?;
            tokens = tokens.saturating_add(parsed.counted_total());
        }
    }

    let findings = counted_finding_refs(store, conn, campaign, findings_spec, scope, machine, now)?
        .len() as i64;
    let now_string = now_text(now);
    let subagents = active_slot_count(
        conn,
        &campaign.id,
        if scope == StopScope::Machine {
            Some(machine)
        } else {
            None
        },
        &now_string,
    )?;

    Ok(Usage {
        time_seconds,
        tokens,
        findings,
        subagents,
    })
}

pub(super) fn usage_for_budget(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    settings: &BudgetSettings,
    scope: StopScope,
    machine: &str,
    budget: &str,
    spec: Option<&BudgetSpec>,
    now: DateTime<Utc>,
) -> CampaignResult<i64> {
    let findings_spec = if budget == BUDGET_FINDINGS {
        spec
    } else {
        settings.findings_spec(scope, machine)
    };
    let usage = compute_usage(store, conn, campaign, now, scope, machine, findings_spec)?;
    Ok(usage.get(budget))
}

pub(super) fn evaluate_budgets(
    store: &Store,
    conn: &Connection,
    campaign: &mut CampaignRow,
    settings: &BudgetSettings,
    now: DateTime<Utc>,
    changed: &BTreeSet<BudgetKey>,
) -> CampaignResult<()> {
    if campaign.status != "running" && campaign.status != "stopped" {
        return Ok(());
    }
    let now_string = now_text(now);
    let existing = load_stops(conn, &campaign.id)?;
    let mut budget_stops: BTreeMap<BudgetKey, CampaignStop> = existing
        .iter()
        .filter(|stop| stop.cause == StopCause::Budget)
        .map(|stop| (stop.key(), stop.clone()))
        .collect();

    let mut specs: Vec<(BudgetKey, BudgetSpec)> = vec![];
    for budget in STOP_BUDGETS {
        if let Some(spec) = settings.fleet.get(*budget) {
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
    for (machine, budgets) in &settings.machines {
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
        let used = usage_for_budget(
            store,
            conn,
            campaign,
            settings,
            key.scope,
            &key.machine,
            &key.budget,
            Some(&spec),
            now,
        )?;
        let existing_stop = budget_stops.get(&key).cloned();
        if used >= spec.limit {
            let mode = spec
                .mode
                .unwrap_or_else(|| Mode::default_for(&key.budget).unwrap_or(Mode::Soft));
            let since = existing_stop
                .as_ref()
                .map(|stop| stop.since.clone())
                .unwrap_or_else(|| now_string.clone());
            let changed_stop = existing_stop
                .as_ref()
                .map(|stop| stop.mode != mode || stop.since != since)
                .unwrap_or(true);
            if changed_stop {
                let stop = CampaignStop {
                    campaign: campaign.id.clone(),
                    scope: key.scope,
                    machine: key.machine.clone(),
                    budget: key.budget.clone(),
                    cause: StopCause::Budget,
                    mode,
                    since,
                };
                upsert_stop(conn, &stop)?;
                budget_stops.insert(key.clone(), stop);
            }
        } else if let Some(_stop) = existing_stop {
            if changed.contains(&key) {
                delete_stop(conn, &campaign.id, &key, StopCause::Budget)?;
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
        delete_stop(conn, &campaign.id, &key, StopCause::Budget)?;
        budget_stops.remove(&key);
    }

    let stops_after = load_stops(conn, &campaign.id)?;
    let has_fleet_stop = stops_after
        .iter()
        .any(|stop| stop.scope == StopScope::Fleet);
    if has_fleet_stop && campaign.status == "running" {
        set_campaign_status(campaign, "stopped");
        super::save_campaign(conn, campaign)?;
    } else if !has_fleet_stop && campaign.status == "stopped" {
        set_campaign_status(campaign, "running");
        super::save_campaign(conn, campaign)?;
    }
    Ok(())
}

fn stop_interrupt(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    settings: &BudgetSettings,
    stop: &CampaignStop,
    now: DateTime<Utc>,
) -> CampaignResult<bool> {
    match stop.mode {
        Mode::Force => Ok(true),
        Mode::Soft => Ok(false),
        Mode::Warn => {
            let elapsed = parse_timestamp(&stop.since)
                .map(|since| (now - since).num_seconds() >= settings.warn_grace_seconds)
                .unwrap_or(false);
            if elapsed {
                return Ok(true);
            }
            if stop.cause == StopCause::Budget {
                let Some(spec) = settings.spec(stop.scope, &stop.machine, &stop.budget) else {
                    return Ok(false);
                };
                let used = usage_for_budget(
                    store,
                    conn,
                    campaign,
                    settings,
                    stop.scope,
                    &stop.machine,
                    &stop.budget,
                    Some(spec),
                    now,
                )?;
                let threshold =
                    (spec.limit as i128).saturating_mul(settings.warn_grace_percent as i128);
                Ok((used as i128).saturating_mul(100) >= threshold)
            } else {
                Ok(false)
            }
        }
    }
}

pub(super) fn stop_json(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    settings: &BudgetSettings,
    stop: &CampaignStop,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    let interrupt = stop_interrupt(store, conn, campaign, settings, stop, now)?;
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
    Ok(Value::Object(map))
}

pub(super) fn strictest_stop_for_machine(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    settings: &BudgetSettings,
    machine: &str,
    now: DateTime<Utc>,
) -> CampaignResult<Option<Value>> {
    let mut best: Option<(i32, Value)> = None;
    for stop in load_stops(conn, &campaign.id)? {
        let applies = stop.scope == StopScope::Fleet
            || (stop.scope == StopScope::Machine && stop.machine == machine);
        if !applies {
            continue;
        }
        let value = stop_json(store, conn, campaign, settings, &stop, now)?;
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
    Ok(best.map(|(_, value)| value))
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

pub(super) fn limits_for_machines(
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    settings: &BudgetSettings,
    now: DateTime<Utc>,
    machine_names: &[String],
) -> CampaignResult<Vec<Value>> {
    let mut out = Vec::new();
    for budget in ALL_BUDGETS {
        let Some(spec) = settings.fleet.get(*budget) else {
            continue;
        };
        let findings_spec = if *budget == BUDGET_FINDINGS {
            Some(spec)
        } else {
            settings.fleet.get(BUDGET_FINDINGS)
        };
        let usage = compute_usage(
            store,
            conn,
            campaign,
            now,
            StopScope::Fleet,
            "",
            findings_spec,
        )?;
        out.push(limit_item(
            StopScope::Fleet,
            None,
            budget,
            spec,
            usage.get(budget),
        ));
    }
    let mut machines: Vec<String> = machine_names.to_vec();
    machines.sort();
    machines.dedup();
    for machine in machines {
        let Some(budgets) = settings.machines.get(&machine) else {
            continue;
        };
        for budget in ALL_BUDGETS {
            let Some(spec) = budgets.get(*budget) else {
                continue;
            };
            let findings_spec = if *budget == BUDGET_FINDINGS {
                Some(spec)
            } else {
                budgets.get(BUDGET_FINDINGS)
            };
            let usage = compute_usage(
                store,
                conn,
                campaign,
                now,
                StopScope::Machine,
                &machine,
                findings_spec,
            )?;
            out.push(limit_item(
                StopScope::Machine,
                Some(&machine),
                budget,
                spec,
                usage.get(budget),
            ));
        }
    }
    Ok(out)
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
    store: &Store,
    conn: &Connection,
    campaign: &CampaignRow,
    settings: &BudgetSettings,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    let joins = joined_machines(conn, &campaign.id)?;
    let fleet_findings = settings.fleet.get(BUDGET_FINDINGS);
    let fleet_usage = compute_usage(
        store,
        conn,
        campaign,
        now,
        StopScope::Fleet,
        "",
        fleet_findings,
    )?;
    let mut machines_usage = Map::new();
    for (machine, _) in &joins {
        let findings_spec = settings.spec(StopScope::Machine, machine, BUDGET_FINDINGS);
        let usage = compute_usage(
            store,
            conn,
            campaign,
            now,
            StopScope::Machine,
            machine,
            findings_spec,
        )?;
        machines_usage.insert(machine.clone(), usage.to_json());
    }
    let machine_names: Vec<String> = joins.iter().map(|(machine, _)| machine.clone()).collect();
    let limits = limits_for_machines(store, conn, campaign, settings, now, &machine_names)?;
    let mut stops = Vec::new();
    for stop in load_stops(conn, &campaign.id)? {
        stops.push(stop_json(store, conn, campaign, settings, &stop, now)?);
    }
    let waiting = waiting_value(conn, &joins, now)?;
    let findings = counted_finding_refs(
        store,
        conn,
        campaign,
        fleet_findings,
        StopScope::Fleet,
        "",
        now,
    )?;
    Ok(json!({
        "campaign": campaign.data,
        "usage": {
            "fleet": fleet_usage.to_json(),
            "machines": Value::Object(machines_usage),
        },
        "limits": limits,
        "stops": stops,
        "waiting": waiting,
        "findings": findings,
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
