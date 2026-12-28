use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use chrono::DateTime;
use chrono::Utc;
use rusqlite::params;
use serde_json::json;
use serde_json::Value;

use super::*;
use crate::store::Store;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct TempStore {
    root: PathBuf,
    store: Store,
}

impl TempStore {
    fn new() -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/core-campaigns")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir.clone());
        store.init().unwrap();
        TempStore { root: dir, store }
    }
}

impl Drop for TempStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn at(text: &str) -> DateTime<Utc> {
    crate::util::parse_ts(text).unwrap()
}

fn stamp(dt: DateTime<Utc>) -> String {
    crate::util::fmt_ts(&dt)
}

fn settings(fleet: Value, machines: Value) -> Value {
    json!({
        "fleet": fleet,
        "machines": machines,
        "warn_grace": {"percent": 120, "seconds": 300},
    })
}

fn settings_with_grace(fleet: Value, percent: i64, seconds: i64) -> Value {
    json!({
        "fleet": fleet,
        "machines": {},
        "warn_grace": {"percent": percent, "seconds": seconds},
    })
}

fn campaign_body(coordinator: Value) -> Value {
    json!({
        "programs": ["example-platform/example-program"],
        "instruction": "Look at the export features.",
        "targets": ["app.example.com"],
        "coordinator_machine": coordinator,
        "permission_timeout_minutes": 30,
    })
}

fn set_budget(store: &Store, value: &Value, now: DateTime<Utc>) {
    set_budgets(store, value, now).unwrap();
}

fn start_one(store: &Store, now: DateTime<Utc>) -> String {
    let mut budgets = get_budgets(store).unwrap();
    let machines = budgets["machines"]
        .as_object_mut()
        .expect("machines object");
    let entry = machines
        .entry("hunt-box-1".to_string())
        .or_insert_with(|| json!({}));
    if let Some(map) = entry.as_object_mut() {
        map.entry("subagents".to_string())
            .or_insert_with(|| json!({"limit": 5}));
    }
    set_budget(store, &budgets, now);
    let body = checkin("hunt-box-1", None, vec![], vec![]);
    plugin_check_in(store, &body, now).unwrap();
    let created = create_campaign(store, &campaign_body(json!("hunt-box-1")), now).unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    let started = start_campaign(store, &id, now).unwrap();
    assert_eq!(started["status"], json!("running"));
    id
}

fn tokens(input: i64, output: i64, reasoning: i64, cache_read: i64, cache_write: i64) -> Value {
    json!({
        "input": input,
        "output": output,
        "reasoning": reasoning,
        "cache_read": cache_read,
        "cache_write": cache_write,
    })
}

fn session(id: &str, role: &str, counts: bool, tokens: Value) -> Value {
    json!({
        "session": id,
        "parent": null,
        "role": role,
        "state": "running",
        "counts": counts,
        "tokens": tokens,
    })
}

fn checkin(
    machine: &str,
    campaign: Option<&str>,
    sessions: Vec<Value>,
    findings: Vec<&str>,
) -> Value {
    json!({
        "api": 1,
        "machine": machine,
        "boot_id": "b-1",
        "zb_version": crate::API_VERSION,
        "ready": {"workspace": true, "model": true, "context_watch": true},
        "campaign": campaign,
        "sessions": sessions,
        "slots": [],
        "findings": findings,
        "quota_wait_until": null,
        "warnings": [],
        "applied": [],
    })
}

fn healthy_checkin(store: &Store, machine: &str, now: DateTime<Utc>) {
    let body = checkin(machine, None, vec![], vec![]);
    plugin_check_in(store, &body, now).unwrap();
}

fn add_program(store: &Store, platform: &str, handle: &str, scope: Value, payout: Value) {
    let record = json!({
        "id": handle,
        "platform": platform,
        "handle": handle,
        "offers_bounties": true,
        "scope": scope,
        "payout": {"rows": payout},
    });
    store
        .write_record(&store.program_file(platform, handle).unwrap(), &record)
        .unwrap();
}

fn add_finding(store: &Store, reference: &str, record: Value) {
    let (platform, handle, slug) = crate::store::split_finding_path(reference).unwrap();
    store
        .write_record(
            &store.finding_dir(&platform, &handle, &slug).unwrap(),
            &record,
        )
        .unwrap();
}

fn finding_record(program: &str, slug: &str, state: &str, severity: Value, asset: &str) -> Value {
    json!({
        "id": slug,
        "program": program,
        "title": "Example finding",
        "state": state,
        "asset": asset,
        "severity": severity,
    })
}

fn add_state_event(store: &Store, program: &str, ts: &str, slug: &str, to: &str) {
    store
        .append_event_record(
            program,
            &json!({
                "ts": ts,
                "event": "finding_set",
                "actor": "tester",
                "finding": slug,
                "data": {"state_from": "provisional", "state_to": to},
            }),
        )
        .unwrap();
}

fn vendor(label: &str) -> Value {
    json!({"type": "vendor", "label": label})
}

#[test]
fn token_budget_counts_true_sessions_keeps_maxima_and_excludes_cache_read() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 600000, "mode": "warn"}}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);

    let s1 = session(
        "ses_a1",
        "hunter",
        true,
        tokens(400000, 60000, 20000, 900000, 50000),
    );
    let s2 = session("ses_b1", "coordinator", false, tokens(5000000, 0, 0, 0, 0));
    let mut first = checkin(
        "hunt-box-1",
        Some(&id),
        vec![s1.clone(), s2.clone()],
        vec![],
    );
    let response = plugin_check_in(store, &first, at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(
        response["stop"],
        Value::Null,
        "cache read excluded: {response}"
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(530000));
    assert_eq!(detail["campaign"]["status"], json!("running"));

    // A repeated report changes nothing.
    plugin_check_in(store, &first, at("2026-01-05T10:00:02Z")).unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:02Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(530000));

    // An out-of-order report with lower totals never lowers the kept maximum.
    first["sessions"] = json!([session("ses_a1", "hunter", true, tokens(100, 10, 1, 0, 0),)]);
    plugin_check_in(store, &first, at("2026-01-05T10:00:03Z")).unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:03Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(530000));

    // Latest counts flag wins: false removes the session from the sum.
    first["sessions"] = json!([session(
        "ses_a1",
        "hunter",
        false,
        tokens(5000000, 0, 0, 0, 0),
    )]);
    plugin_check_in(store, &first, at("2026-01-05T10:00:04Z")).unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:04Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(0));
    assert_eq!(detail["campaign"]["status"], json!("running"));

    // counts true again with a lower report uses the kept maximum and stops.
    first["sessions"] = json!([session("ses_a1", "hunter", true, tokens(10, 0, 0, 0, 0),)]);
    let response = plugin_check_in(store, &first, at("2026-01-05T10:00:05Z")).unwrap();
    assert_eq!(response["stop"]["cause"], json!("budget"));
    assert_eq!(response["stop"]["budget"], json!("tokens"));
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:05Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(5130000));
    assert_eq!(detail["campaign"]["status"], json!("stopped"));
    assert_eq!(detail["stops"][0]["cause"], json!("budget"));
    assert_eq!(detail["stops"][0]["budget"], json!("tokens"));

    // Stored session carries the role and the latest counts flag.
    let sessions = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT data FROM campaign_sessions WHERE session = 'ses_b1'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    let stored: Value = serde_json::from_str(&sessions).unwrap();
    assert_eq!(stored["role"], json!("coordinator"));
    assert_eq!(stored["counts"], json!(false));
}

#[test]
fn check_in_campaign_value_carries_permission_timeout_minutes() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    let mut body = campaign_body(json!("hunt-box-1"));
    body["permission_timeout_minutes"] = json!(15);
    let created = create_campaign(store, &body, t0).unwrap();
    let id = created["id"].as_str().unwrap();
    start_campaign(store, id, t0).unwrap();
    let response = plugin_check_in(
        store,
        &checkin("hunt-box-1", Some(id), vec![], vec![]),
        t0 + chrono::Duration::seconds(1),
    )
    .unwrap();
    assert_eq!(
        response["campaign"]["permission_timeout_minutes"],
        json!(15)
    );
}

#[test]
fn check_in_requires_counts_and_reports_unsupported_api() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["sessions"] = json!([{
        "session": "ses_a1",
        "parent": null,
        "role": "hunter",
        "state": "running",
        "tokens": tokens(1, 0, 0, 0, 0),
    }]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    let mut unsupported = checkin("hunt-box-1", None, vec![], vec![]);
    unsupported["api"] = json!(2);
    assert!(matches!(
        plugin_check_in(store, &unsupported, t0),
        Err(CampaignError::UnsupportedApi(_))
    ));
    let machines = list_machines(store, 10, 0, t0).unwrap();
    assert_eq!(machines["count"], json!(1));
    let machine = &machines["machines"][0];
    assert_eq!(machine["healthy"], json!(false));
    assert!(machine["problems"]
        .as_array()
        .unwrap()
        .iter()
        .any(|problem| problem == "version"));

    let good = checkin("hunt-box-1", None, vec![], vec![]);
    let response = plugin_check_in(store, &good, at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(response["campaign"], Value::Null);
    assert_eq!(response["limits"], json!([]));
    let machines = list_machines(store, 10, 0, at("2026-01-05T10:00:01Z")).unwrap();
    let machine = &machines["machines"][0];
    assert_eq!(machine["healthy"], json!(true), "{machine}");
    assert_eq!(machine["assignment"]["coordinator"], json!(false));
}

#[test]
fn machine_budget_warn_soft_force_strictest_and_grace() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"time_seconds": {"limit": 60, "mode": "soft"}}),
            json!({"hunt-box-1": {"time_seconds": {"limit": 30, "mode": "warn"}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);

    // 31 s: only the machine time budget is reached. Campaign stays running.
    let t31 = at("2026-01-05T10:00:31Z");
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    let response = plugin_check_in(store, &body, t31).unwrap();
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["budget"], json!("time_seconds"));
    assert_eq!(response["stop"]["mode"], json!("warn"));
    assert_eq!(response["stop"]["interrupt"], json!(false));
    let detail = get_campaign(store, &id, t31).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"][0]["scope"], json!("machine"));
    assert_eq!(detail["stops"][0]["machine"], json!("hunt-box-1"));

    // 61 s: fleet soft stop is stored too; the machine warn stop is strictest.
    let t61 = at("2026-01-05T10:01:01Z");
    let response = plugin_check_in(store, &body, t61).unwrap();
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["mode"], json!("warn"));
    let detail = get_campaign(store, &id, t61).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));
    assert_eq!(detail["stops"].as_array().unwrap().len(), 2);

    // At 120% of the machine limit the warn stop interrupts.
    let t72 = at("2026-01-05T10:01:12Z");
    let response = plugin_check_in(store, &body, t72).unwrap();
    assert_eq!(response["stop"]["interrupt"], json!(true));

    // Changing the machine mode to force updates the stored stop at once.
    set_budget(
        store,
        &settings(
            json!({"time_seconds": {"limit": 60, "mode": "soft"}}),
            json!({"hunt-box-1": {
                "time_seconds": {"limit": 30, "mode": "force"},
                "subagents": {"limit": 5},
            }}),
        ),
        t72,
    );
    let response = plugin_check_in(store, &body, t72).unwrap();
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));

    // A fleet force stop outranks the machine force stop by scope order.
    set_budget(
        store,
        &settings(
            json!({"time_seconds": {"limit": 60, "mode": "force"}}),
            json!({"hunt-box-1": {
                "time_seconds": {"limit": 30, "mode": "soft"},
                "subagents": {"limit": 5},
            }}),
        ),
        t72,
    );
    let response = plugin_check_in(store, &body, t72).unwrap();
    assert_eq!(response["stop"]["scope"], json!("fleet"));
    assert_eq!(response["stop"]["mode"], json!("force"));
}

#[test]
fn warn_grace_interrupts_by_percent_or_elapsed_seconds() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings_with_grace(
            json!({"time_seconds": {"limit": 100, "mode": "warn"}}),
            120,
            10000,
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    let at100 = plugin_check_in(store, &body, at("2026-01-05T10:01:40Z")).unwrap();
    assert_eq!(at100["stop"]["interrupt"], json!(false));
    let at119 = plugin_check_in(store, &body, at("2026-01-05T10:01:59Z")).unwrap();
    assert_eq!(at119["stop"]["interrupt"], json!(false));
    let at120 = plugin_check_in(store, &body, at("2026-01-05T10:02:00Z")).unwrap();
    assert_eq!(at120["stop"]["interrupt"], json!(true));

    let tmp = TempStore::new();
    let store = &tmp.store;
    set_budget(
        store,
        &settings_with_grace(
            json!({"time_seconds": {"limit": 100, "mode": "warn"}}),
            1000,
            30,
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    let at100 = plugin_check_in(store, &body, at("2026-01-05T10:01:40Z")).unwrap();
    assert_eq!(at100["stop"]["interrupt"], json!(false));
    let at129 = plugin_check_in(store, &body, at("2026-01-05T10:02:09Z")).unwrap();
    assert_eq!(at129["stop"]["interrupt"], json!(false));
    let at130 = plugin_check_in(store, &body, at("2026-01-05T10:02:10Z")).unwrap();
    assert_eq!(at130["stop"]["interrupt"], json!(true));
}

#[test]
fn time_budget_counts_stopped_time_and_budget_changes_resume() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"time_seconds": {"limit": 60, "mode": "warn"}}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);

    let t61 = at("2026-01-05T10:01:01Z");
    let detail = get_campaign(store, &id, t61).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));
    assert_eq!(detail["usage"]["fleet"]["time_seconds"], json!(61));
    assert_eq!(detail["stops"][0]["budget"], json!("time_seconds"));

    // Stopped time keeps counting.
    let t120 = at("2026-01-05T10:02:00Z");
    let detail = get_campaign(store, &id, t120).unwrap();
    assert_eq!(detail["usage"]["fleet"]["time_seconds"], json!(120));

    // Raising the limit only resumes once it is above the elapsed time.
    set_budget(
        store,
        &settings(
            json!({"time_seconds": {"limit": 120, "mode": "warn"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t120,
    );
    let detail = get_campaign(store, &id, t120).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));
    set_budget(
        store,
        &settings(
            json!({"time_seconds": {"limit": 121, "mode": "warn"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t120,
    );
    let detail = get_campaign(store, &id, t120).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"], json!([]));

    // Removing the budget removes any stop.
    let t200 = at("2026-01-05T10:03:20Z");
    get_campaign(store, &id, t200).unwrap();
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t200,
    );
    let detail = get_campaign(store, &id, t200).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"], json!([]));
}

#[test]
fn finding_budget_uses_severity_state_and_price_rules() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let program = "example-platform/example-program";
    let reference = "example-platform/example-program/idor-export";
    add_program(
        store,
        "example-platform",
        "example-program",
        json!([{
            "asset": "api.example.com",
            "bounty": true,
            "submission": true,
            "payout_row": "standard",
        }]),
        json!([{
            "name": "standard",
            "critical": 1000,
            "high": 500,
            "medium": 250,
            "low": 100,
            "informational": 0,
            "none": 0,
            "unknown": 0,
        }]),
    );
    add_finding(
        store,
        reference,
        finding_record(
            program,
            "idor-export",
            "provisional",
            vendor("high"),
            "api.example.com",
        ),
    );
    add_state_event(
        store,
        program,
        "2026-01-05T10:01:00Z",
        "idor-export",
        "poc_verified",
    );

    set_budget(
        store,
        &settings(
            json!({"findings": {
                "limit": 1,
                "mode": "soft",
                "counts_from": "poc_verified",
                "min_severity": "high",
            }}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let legacy_ref = "example-platform/example-program/legacy-finding";
    add_finding(
        store,
        legacy_ref,
        finding_record(
            program,
            "legacy-finding",
            "provisional",
            vendor("high"),
            "api.example.com",
        ),
    );
    add_state_event(
        store,
        program,
        "2026-01-05T09:00:00Z",
        "legacy-finding",
        "verified",
    );

    let body = checkin("hunt-box-1", Some(&id), vec![], vec![reference, legacy_ref]);
    let t2 = at("2026-01-05T10:02:00Z");
    let response = plugin_check_in(store, &body, t2).unwrap();
    assert_eq!(response["stop"]["budget"], json!("findings"));
    assert_eq!(response["stop"]["mode"], json!("soft"));
    assert_eq!(response["stop"]["interrupt"], json!(false));
    let detail = get_campaign(store, &id, t2).unwrap();
    assert_eq!(detail["findings"], json!([reference]));
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));
    assert_eq!(detail["campaign"]["status"], json!("stopped"));

    // A later state change does not remove a counted finding.
    add_finding(
        store,
        reference,
        finding_record(
            program,
            "idor-export",
            "duplicate",
            vendor("high"),
            "api.example.com",
        ),
    );
    add_state_event(
        store,
        program,
        "2026-01-05T10:03:00Z",
        "idor-export",
        "duplicate",
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:03:00Z")).unwrap();
    assert_eq!(detail["findings"], json!([reference]));
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));

    // Lowering the current severity moves the count, but the stored stop stays.
    add_finding(
        store,
        reference,
        finding_record(
            program,
            "idor-export",
            "duplicate",
            vendor("low"),
            "api.example.com",
        ),
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:04:00Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(0));
    assert_eq!(detail["findings"], json!([]));
    assert_eq!(detail["stops"].as_array().unwrap().len(), 1);
    assert_eq!(detail["campaign"]["status"], json!("stopped"));

    // Raising the severity restores the count; resume clears the under-limit stop.
    add_finding(
        store,
        reference,
        finding_record(
            program,
            "idor-export",
            "duplicate",
            vendor("high"),
            "api.example.com",
        ),
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:05:00Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));
    add_finding(
        store,
        reference,
        finding_record(
            program,
            "idor-export",
            "duplicate",
            vendor("low"),
            "api.example.com",
        ),
    );
    let resumed = resume_campaign(store, &id, at("2026-01-05T10:06:00Z")).unwrap();
    assert_eq!(resumed["status"], json!("running"));
    let detail = get_campaign(store, &id, at("2026-01-05T10:06:00Z")).unwrap();
    assert_eq!(detail["stops"], json!([]));
}

#[test]
fn finding_budget_counts_from_and_price_filter() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let program = "example-platform/example-program";
    add_program(
        store,
        "example-platform",
        "example-program",
        json!([{
            "asset": "api.example.com",
            "bounty": true,
            "submission": true,
            "payout_row": "standard",
        }]),
        json!([{
            "name": "standard",
            "critical": 1000,
            "high": 500,
            "medium": 250,
            "low": 100,
            "informational": 0,
            "none": 0,
            "unknown": 0,
        }]),
    );
    let priced = "example-platform/example-program/priced";
    let unpriced = "example-platform/example-program/unpriced";
    add_finding(
        store,
        priced,
        finding_record(program, "priced", "poc", vendor("high"), "api.example.com"),
    );
    add_finding(
        store,
        unpriced,
        finding_record(
            program,
            "unpriced",
            "poc",
            vendor("high"),
            "other.example.com",
        ),
    );
    add_state_event(
        store,
        program,
        "2026-01-05T10:01:00Z",
        "priced",
        "poc_verified",
    );
    add_state_event(
        store,
        program,
        "2026-01-05T10:01:00Z",
        "unpriced",
        "poc_verified",
    );
    set_budget(
        store,
        &settings(
            json!({"findings": {
                "limit": 2,
                "mode": "soft",
                "counts_from": "verified",
                "min_price_usd": 400,
            }}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![priced, unpriced]);
    plugin_check_in(store, &body, at("2026-01-05T10:02:00Z")).unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:02:00Z")).unwrap();
    assert_eq!(
        detail["usage"]["fleet"]["findings"],
        json!(0),
        "poc_verified is below counts_from verified"
    );

    add_state_event(store, program, "2026-01-05T10:03:00Z", "priced", "verified");
    add_state_event(
        store,
        program,
        "2026-01-05T10:03:00Z",
        "unpriced",
        "verified",
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:03:00Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));
    assert_eq!(detail["findings"], json!([priced]));

    // Raising min_price above the resolved band makes it stop counting, and
    // because the budget changed the stop under the old limit is cleared.
    set_budget(
        store,
        &settings(
            json!({"findings": {
                "limit": 1,
                "mode": "soft",
                "counts_from": "verified",
                "min_price_usd": 600,
            }}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        at("2026-01-05T10:04:00Z"),
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:04:00Z")).unwrap();
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(0));
    assert_eq!(detail["campaign"]["status"], json!("running"));
}

#[test]
fn machine_findings_budget_is_scoped_and_uses_join_time() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let program = "example-platform/example-program";
    let reference = "example-platform/example-program/idor-export";
    add_finding(
        store,
        reference,
        finding_record(
            program,
            "idor-export",
            "provisional",
            vendor("high"),
            "app.example.com",
        ),
    );
    add_state_event(
        store,
        program,
        "2026-01-05T10:01:00Z",
        "idor-export",
        "poc_verified",
    );
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"findings": {"limit": 1, "mode": "force"}},
                "hunt-box-2": {
                    "findings": {"limit": 1, "mode": "force"},
                    "subagents": {"limit": 5},
                },
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);

    let body_one = checkin("hunt-box-1", Some(&id), vec![], vec![reference]);
    let response = plugin_check_in(store, &body_one, at("2026-01-05T10:02:00Z")).unwrap();
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));
    let detail = get_campaign(store, &id, at("2026-01-05T10:02:00Z")).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(
        detail["usage"]["machines"]["hunt-box-1"]["findings"],
        json!(1)
    );
    assert_eq!(detail["stops"].as_array().unwrap().len(), 1);
    assert_eq!(detail["stops"][0]["machine"], json!("hunt-box-1"));

    // hunt-box-2 joins after the finding reached poc_verified, so it does not count.
    let body_two = checkin("hunt-box-2", Some(&id), vec![], vec![reference]);
    let response = plugin_check_in(store, &body_two, at("2026-01-05T10:10:00Z")).unwrap();
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(
        response["campaign"]["assignment"]["orchestrator"],
        json!(true)
    );
    assert_eq!(
        response["campaign"]["assignment"]["coordinator"],
        json!(false)
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:10:00Z")).unwrap();
    assert_eq!(
        detail["usage"]["machines"]["hunt-box-2"]["findings"],
        json!(0)
    );
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));
}

#[test]
fn subagent_caps_are_per_machine_and_permit_repeats_and_stopped() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 2}},
                "hunt-box-2": {"subagents": {"limit": 1}},
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);
    healthy_checkin(store, "hunt-box-2", t0);
    let body = |machine: &str, session: &str| json!({"campaign": id, "machine": machine, "session": session});
    let first = plugin_slot_put(store, "s-1", &body("hunt-box-1", "ses_a1"), t0).unwrap();
    assert_eq!(first["granted"], json!(true));
    assert_eq!(
        first["expires_at"],
        json!(stamp(t0 + chrono::Duration::seconds(90)))
    );

    // The same slot id repeated returns the same grant and adds no slot.
    let repeated = plugin_slot_put(store, "s-1", &body("hunt-box-1", "ses_a1"), t0).unwrap();
    assert_eq!(repeated, first);

    let second = plugin_slot_put(store, "s-2", &body("hunt-box-1", "ses_a2"), t0).unwrap();
    assert_eq!(second["granted"], json!(true));
    let machine_cap = plugin_slot_put(store, "s-3", &body("hunt-box-1", "ses_a3"), t0).unwrap();
    assert_eq!(
        machine_cap,
        json!({"granted": false, "reason": "machine_cap"})
    );

    // The second machine keeps its own number.
    let other = plugin_slot_put(store, "s-4", &body("hunt-box-2", "ses_b1"), t0).unwrap();
    assert_eq!(other["granted"], json!(true));
    let other_cap = plugin_slot_put(store, "s-5", &body("hunt-box-2", "ses_b2"), t0).unwrap();
    assert_eq!(
        other_cap,
        json!({"granted": false, "reason": "machine_cap"})
    );

    plugin_slot_delete(store, "s-1").unwrap();
    // Deleting twice is safe.
    plugin_slot_delete(store, "s-1").unwrap();
    let after_free = plugin_slot_put(store, "s-6", &body("hunt-box-1", "ses_a3"), t0).unwrap();
    assert_eq!(after_free["granted"], json!(true));

    stop_campaign(store, &id, &json!({}), at("2026-01-05T10:00:01Z")).unwrap();
    let stopped = plugin_slot_put(
        store,
        "s-7",
        &body("hunt-box-1", "ses_a4"),
        at("2026-01-05T10:00:01Z"),
    )
    .unwrap();
    assert_eq!(stopped, json!({"granted": false, "reason": "stopped"}));
}

#[test]
fn fleet_subagents_budget_is_rejected_omitted_and_dropped_from_stored_settings() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");

    let error = set_budgets(
        store,
        &json!({"fleet": {"subagents": {"limit": 2}}, "machines": {}}),
        t0,
    )
    .unwrap_err();
    assert!(
        matches!(&error, CampaignError::Invalid(msg) if msg.contains("subagents")),
        "{error:?}"
    );
    let error = set_budgets(
        store,
        &json!({"fleet": {"subagents": {"limit": 2, "mode": "warn"}}, "machines": {}}),
        t0,
    )
    .unwrap_err();
    assert!(matches!(error, CampaignError::Invalid(_)));

    let saved = set_budgets(
        store,
        &json!({
            "fleet": {"tokens": {"limit": 1000, "mode": "warn"}},
            "machines": {"hunt-box-1": {"subagents": {"limit": 2}}},
        }),
        t0,
    )
    .unwrap();
    assert!(saved["fleet"].get("subagents").is_none());
    assert_eq!(
        saved["machines"]["hunt-box-1"]["subagents"]["limit"],
        json!(2)
    );
    assert!(get_budgets(store).unwrap()["fleet"]
        .get("subagents")
        .is_none());

    // A stored fleet subagents entry from an older server is ignored and
    // dropped on the next save.
    store
        .open_db()
        .unwrap()
        .execute(
            "UPDATE campaign_budget_settings SET data = ?1 WHERE id = 1",
            params![json!({
                "fleet": {
                    "tokens": {"limit": 1000, "mode": "warn"},
                    "subagents": {"limit": 4}
                },
                "machines": {"hunt-box-1": {"subagents": {"limit": 2}}},
                "warn_grace": {"percent": 120, "seconds": 300}
            })
            .to_string()],
        )
        .unwrap();
    let loaded = get_budgets(store).unwrap();
    assert!(loaded["fleet"].get("subagents").is_none());
    assert_eq!(loaded["fleet"]["tokens"]["limit"], json!(1000));
    assert_eq!(
        loaded["machines"]["hunt-box-1"]["subagents"]["limit"],
        json!(2)
    );

    let saved = set_budgets(
        store,
        &json!({"fleet": {"tokens": {"limit": 2000, "mode": "warn"}}, "machines": {}}),
        t0,
    )
    .unwrap();
    assert!(saved["fleet"].get("subagents").is_none());
    let stored: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT data FROM campaign_budget_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!stored.contains("subagents"), "{stored}");
}

#[test]
fn machine_budget_entries_without_subagents_roundtrip_and_clear_cap() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");

    let saved = set_budgets(
        store,
        &json!({
            "fleet": {},
            "machines": {
                "hunt-box-1": {},
                "hunt-box-2": {"tokens": {"limit": 1000, "mode": "warn"}},
                "hunt-box-3": {"subagents": {"limit": 2}}
            }
        }),
        t0,
    )
    .unwrap();
    assert_eq!(saved["machines"]["hunt-box-1"], json!({}));
    assert_eq!(
        saved["machines"]["hunt-box-2"],
        json!({"tokens": {"limit": 1000, "mode": "warn"}})
    );
    assert_eq!(
        saved["machines"]["hunt-box-3"],
        json!({"subagents": {"limit": 2}})
    );
    assert_eq!(get_budgets(store).unwrap(), saved);

    let replaced = set_budgets(
        store,
        &json!({
            "fleet": {},
            "machines": {"hunt-box-3": {"tokens": {"limit": 500, "mode": "warn"}}}
        }),
        t0,
    )
    .unwrap();
    assert_eq!(
        replaced["machines"],
        json!({"hunt-box-3": {"tokens": {"limit": 500, "mode": "warn"}}})
    );
    assert!(replaced["machines"]["hunt-box-3"]
        .get("subagents")
        .is_none());
    let settings = BudgetSettings::from_json(&replaced).unwrap();
    assert_eq!(settings.subagent_cap("hunt-box-3"), None);
}

#[test]
fn machine_without_subagent_cap_gets_no_work_and_no_slots() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 2}},
                "hunt-box-3": {"tokens": {"limit": 1000, "mode": "warn"}},
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);
    healthy_checkin(store, "hunt-box-2", t0);
    healthy_checkin(store, "hunt-box-3", t0);

    for machine in ["hunt-box-2", "hunt-box-3"] {
        let body = checkin(machine, Some(&id), vec![], vec![]);
        let response = plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
        assert_eq!(response["campaign"], Value::Null, "{machine}");
        let joined: i64 = store
            .open_db()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM campaign_machine_joins WHERE campaign = ?1 AND machine = ?2",
                params![id, machine],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(joined, 0, "{machine} must not join without a cap");
        let slot = plugin_slot_put(
            store,
            &format!("s-{machine}"),
            &json!({"campaign": id, "machine": machine, "session": "ses_a1"}),
            t0 + chrono::Duration::seconds(1),
        )
        .unwrap();
        assert_eq!(
            slot,
            json!({"granted": false, "reason": "no_cap"}),
            "{machine}"
        );
    }

    let body = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    let response = plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    assert_eq!(
        response["campaign"]["assignment"],
        json!({"coordinator": true, "orchestrator": true})
    );
    let slot = plugin_slot_put(
        store,
        "s-1",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"}),
        t0 + chrono::Duration::seconds(1),
    )
    .unwrap();
    assert_eq!(slot["granted"], json!(true));
}

#[test]
fn no_cap_machine_is_not_picked_as_coordinator() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-2": {"subagents": {"limit": 1}}}),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    healthy_checkin(store, "hunt-box-2", t0);
    let created = create_campaign(store, &campaign_body(Value::Null), t0).unwrap();
    let id = created["id"].as_str().unwrap();
    let started = start_campaign(store, id, t0).unwrap();
    assert_eq!(started["coordinator_machine"], json!("hunt-box-2"));

    stop_campaign(store, id, &json!({}), t0).unwrap();
    let named = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    let named_id = named["id"].as_str().unwrap();
    let error = start_campaign(store, named_id, t0).unwrap_err();
    assert!(
        matches!(&error, CampaignError::Conflict(msg) if msg.contains("subagent cap")),
        "{error:?}"
    );

    // With only a no-cap machine healthy, automatic pick finds none.
    let tmp2 = TempStore::new();
    let store2 = &tmp2.store;
    healthy_checkin(store2, "hunt-box-1", t0);
    let only = create_campaign(store2, &campaign_body(Value::Null), t0).unwrap();
    let error = start_campaign(store2, only["id"].as_str().unwrap(), t0).unwrap_err();
    assert!(
        matches!(&error, CampaignError::Conflict(msg) if msg.contains("no_subagent_cap")),
        "{error:?}"
    );
}

#[test]
fn automatic_coordinator_pick_is_random_among_healthy_machines() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 5}},
                "hunt-box-2": {"subagents": {"limit": 5}},
            }),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    healthy_checkin(store, "hunt-box-2", t0);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..64 {
        let created = create_campaign(store, &campaign_body(Value::Null), t0).unwrap();
        let id = created["id"].as_str().unwrap();
        let started = start_campaign(store, id, t0).unwrap();
        seen.insert(started["coordinator_machine"].as_str().unwrap().to_string());
        stop_campaign(store, id, &json!({}), t0).unwrap();
    }
    assert_eq!(
        seen,
        ["hunt-box-1".to_string(), "hunt-box-2".to_string()]
            .into_iter()
            .collect()
    );
}

#[test]
fn no_cap_machine_keeps_running_slots_and_subagents() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 2}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap()["granted"],
        json!(true)
    );
    let mut running = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(10, 0, 0, 0, 0))],
        vec![],
    );
    running["slots"] = json!(["s-1"]);
    plugin_check_in(store, &running, t0 + chrono::Duration::seconds(1)).unwrap();

    // Admin removes the cap mid-campaign.
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"tokens": {"limit": 1000, "mode": "warn"}}}),
        ),
        t0 + chrono::Duration::seconds(2),
    );
    let t3 = t0 + chrono::Duration::seconds(3);
    let mut after = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(20, 0, 0, 0, 0))],
        vec![],
    );
    after["slots"] = json!(["s-1"]);
    let response = plugin_check_in(store, &after, t3).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["gone_slots"], json!([]));
    let expiry: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT expires_at FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(expiry, stamp(t3 + chrono::Duration::seconds(90)));
    let sessions: i64 = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM campaign_sessions WHERE campaign = ?1 AND machine = 'hunt-box-1' AND session = 'ses_a1'",
            params![id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sessions, 1, "running subagent session stays recorded");
    let new_slot = plugin_slot_put(
        store,
        "s-2",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"}),
        t3,
    )
    .unwrap();
    assert_eq!(new_slot, json!({"granted": false, "reason": "no_cap"}));
}

#[test]
fn no_cap_machine_not_joined_keeps_held_slot() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 2}},
                "hunt-box-2": {"subagents": {"limit": 2}},
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);
    healthy_checkin(store, "hunt-box-2", t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-2", "session": "ses_b1"});
    assert_eq!(
        plugin_slot_put(store, "s-2", &slot_body, t0).unwrap()["granted"],
        json!(true)
    );
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 2}}}),
        ),
        t0 + chrono::Duration::seconds(1),
    );
    let t2 = t0 + chrono::Duration::seconds(2);
    let mut body = checkin("hunt-box-2", Some(&id), vec![], vec![]);
    body["slots"] = json!(["s-2"]);
    let response = plugin_check_in(store, &body, t2).unwrap();
    assert_eq!(response["campaign"], Value::Null);
    assert_eq!(response["gone_slots"], json!([]));
    let expiry: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT expires_at FROM campaign_slots WHERE slot = 's-2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(expiry, stamp(t2 + chrono::Duration::seconds(90)));
}

#[test]
fn machine_objects_report_subagent_cap_and_work_blocked_priority() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 2}},
                "hunt-box-3": {"subagents": {"limit": 1}},
            }),
        ),
        t0,
    );
    for machine in ["hunt-box-1", "hunt-box-2", "hunt-box-3"] {
        healthy_checkin(store, machine, t0);
    }
    let machines = list_machines(store, 10, 0, t0).unwrap();
    let row = |name: &str| {
        machines["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == json!(name))
            .unwrap()
            .clone()
    };
    assert_eq!(row("hunt-box-1")["subagent_cap"], json!(2));
    assert_eq!(row("hunt-box-1")["work_blocked"], Value::Null);
    assert_eq!(row("hunt-box-2")["subagent_cap"], Value::Null);
    assert_eq!(row("hunt-box-2")["work_blocked"], json!("no_subagent_cap"));
    assert_eq!(row("hunt-box-2")["healthy"], json!(true));
    assert_eq!(row("hunt-box-2")["problems"], json!([]));
    assert_eq!(row("hunt-box-3")["subagent_cap"], json!(1));
    assert_eq!(row("hunt-box-3")["work_blocked"], Value::Null);

    // Excluded wins over no cap, but unhealthy wins over both.
    let excluded =
        set_machine_auto_accept(store, "hunt-box-2", &json!({"excluded": true}), t0).unwrap();
    assert_eq!(excluded["subagent_cap"], Value::Null);
    assert_eq!(excluded["work_blocked"], json!("excluded"));
    assert_eq!(excluded["healthy"], json!(true));
    assert_eq!(excluded["problems"], json!([]));

    let mut unhealthy = checkin("hunt-box-2", None, vec![], vec![]);
    unhealthy["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &unhealthy, t0).unwrap();
    let machines = list_machines(store, 10, 0, t0).unwrap();
    let row = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-2"))
        .unwrap();
    assert_eq!(row["work_blocked"], json!("unhealthy"));
    assert_eq!(row["healthy"], json!(false));
    assert_eq!(row["problems"], json!(["workspace"]));

    // An excluded healthy machine with a cap is blocked by exclusion.
    set_machine_auto_accept(store, "hunt-box-1", &json!({"excluded": true}), t0).unwrap();
    let machines = list_machines(store, 10, 0, t0).unwrap();
    let row = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-1"))
        .unwrap();
    assert_eq!(row["subagent_cap"], json!(2));
    assert_eq!(row["work_blocked"], json!("excluded"));
    assert_eq!(row["healthy"], json!(true));
    assert_eq!(row["problems"], json!([]));
}

#[test]
fn changing_machine_subagent_cap_does_not_stop_or_resume_campaign() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 1000, "mode": "warn"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 2}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(2000, 0, 0, 0, 0))],
        vec![],
    );
    plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    let detail = get_campaign(store, &id, t0 + chrono::Duration::seconds(1)).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));

    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 1000, "mode": "warn"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 1}}}),
        ),
        t0 + chrono::Duration::seconds(2),
    );
    let detail = get_campaign(store, &id, t0 + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));
    assert_eq!(detail["stops"][0]["budget"], json!("tokens"));

    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 5000, "mode": "warn"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 3}}}),
        ),
        t0 + chrono::Duration::seconds(3),
    );
    let detail = get_campaign(store, &id, t0 + chrono::Duration::seconds(3)).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"], json!([]));
}

#[test]
fn slots_expire_renew_and_boot_id_change_frees_them() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 1}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});

    let granted = plugin_slot_put(store, "s-1", &slot_body, t0).unwrap();
    assert_eq!(granted["granted"], json!(true));

    let mut renew = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    renew["slots"] = json!(["s-1"]);
    let t80 = at("2026-01-05T10:01:20Z");
    let response = plugin_check_in(store, &renew, t80).unwrap();
    assert_eq!(response["gone_slots"], json!([]));
    let expires_after_renew = stamp(t80 + chrono::Duration::seconds(90));
    let stored_expiry: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT expires_at FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored_expiry, expires_after_renew);
    // A new slot is refused because the renewed slot is still active.
    let cap = plugin_slot_put(store, "s-2", &slot_body, at("2026-01-05T10:01:40Z")).unwrap();
    assert_eq!(cap, json!({"granted": false, "reason": "machine_cap"}));

    let t171 = at("2026-01-05T10:02:51Z");
    let response = plugin_check_in(store, &renew, t171).unwrap();
    assert_eq!(response["gone_slots"], json!(["s-1"]));
    let again = plugin_slot_put(store, "s-2", &slot_body, t171).unwrap();
    assert_eq!(again["granted"], json!(true));

    // A new boot_id frees the machine's slots and reports them gone.
    let mut new_boot = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    new_boot["boot_id"] = json!("b-2");
    new_boot["slots"] = json!(["s-2"]);
    let response = plugin_check_in(store, &new_boot, at("2026-01-05T10:02:52Z")).unwrap();
    assert_eq!(response["gone_slots"], json!(["s-2"]));
    let regrant = plugin_slot_put(store, "s-2", &slot_body, at("2026-01-05T10:02:52Z")).unwrap();
    assert_eq!(regrant["granted"], json!(true));
}

#[test]
fn concurrent_slot_grants_never_exceed_the_machine_cap() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 3}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let root = tmp.root.clone();
    let mut handles = Vec::new();
    for index in 0..8 {
        let root = root.clone();
        let id = id.clone();
        handles.push(std::thread::spawn(move || {
            let store = Store::new(root);
            let slot = format!("s-{index}");
            let body = json!({
                "campaign": id,
                "machine": "hunt-box-1",
                "session": format!("ses_{index}"),
            });
            plugin_slot_put(&store, &slot, &body, t0).unwrap()
        }));
    }
    let mut granted = 0;
    for handle in handles {
        let result = handle.join().unwrap();
        if result["granted"] == json!(true) {
            granted += 1;
        } else {
            assert_eq!(result["reason"], json!("machine_cap"), "{result}");
        }
    }
    assert_eq!(granted, 3);
    let count: i64 = store
        .open_db()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM campaign_slots", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn campaign_lifecycle_status_updates_and_coordinator_selection() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    let first = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    assert_eq!(first["status"], json!("prepared"));
    assert_eq!(first["id"], json!("c-1"));
    assert!(matches!(
        create_campaign(store, &campaign_body(json!("hunt-box-1")), t0),
        Err(CampaignError::Conflict(_))
    ));
    let first_id = first["id"].as_str().unwrap();
    let updated = update_campaign(
        store,
        first_id,
        &json!({"instruction": "Updated", "targets": ["new.example.com"],
                "permission_timeout_minutes": 10, "programs": ["example-platform/other"]}),
    )
    .unwrap();
    assert_eq!(updated["instruction"], json!("Updated"));
    assert_eq!(updated["targets"], json!(["new.example.com"]));
    assert_eq!(updated["permission_timeout_minutes"], json!(10));
    assert_eq!(updated["programs"], json!(["example-platform/other"]));

    start_campaign(store, first_id, t0).unwrap();
    assert!(matches!(
        update_campaign(store, first_id, &json!({"programs": []})),
        Err(CampaignError::Conflict(_))
    ));
    assert!(matches!(
        update_campaign(
            store,
            first_id,
            &json!({"coordinator_machine": "hunt-box-2"}),
        ),
        Err(CampaignError::Conflict(_))
    ));

    let second = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    let second_id = second["id"].as_str().unwrap();
    assert!(matches!(
        start_campaign(store, second_id, t0),
        Err(CampaignError::Conflict(_))
    ));
    stop_campaign(store, first_id, &json!({"mode": "force"}), t0).unwrap();
    let started = start_campaign(store, second_id, at("2026-01-05T10:00:05Z")).unwrap();
    assert_eq!(started["status"], json!("running"));
    let ended = get_campaign(store, first_id, at("2026-01-05T10:00:05Z")).unwrap();
    assert_eq!(ended["campaign"]["status"], json!("ended"));
    assert_eq!(ended["campaign"]["ended_at"], json!("2026-01-05T10:00:05Z"));
    assert!(matches!(
        start_campaign(store, first_id, at("2026-01-05T10:00:06Z")),
        Err(CampaignError::Conflict(_))
    ));

    // Coordinator null picks a healthy machine at start.
    let tmp2 = TempStore::new();
    let store2 = &tmp2.store;
    set_budget(
        store2,
        &settings(
            json!({}),
            json!({"hunt-box-9": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    let picked = create_campaign(store2, &campaign_body(Value::Null), t0).unwrap();
    assert!(matches!(
        start_campaign(store2, picked["id"].as_str().unwrap(), t0),
        Err(CampaignError::Conflict(_))
    ));
    let mut bad = checkin("hunt-box-9", None, vec![], vec![]);
    bad["ready"]["context_watch"] = json!(false);
    let response = plugin_check_in(store2, &bad, t0).unwrap();
    assert_eq!(response["campaign"], Value::Null);
    assert!(matches!(
        start_campaign(store2, picked["id"].as_str().unwrap(), t0),
        Err(CampaignError::Conflict(_))
    ));
    plugin_check_in(store2, &checkin("hunt-box-9", None, vec![], vec![]), t0).unwrap();
    let started = start_campaign(store2, picked["id"].as_str().unwrap(), t0).unwrap();
    assert_eq!(started["coordinator_machine"], json!("hunt-box-9"));
    let response =
        plugin_check_in(store2, &checkin("hunt-box-9", None, vec![], vec![]), t0).unwrap();
    assert_eq!(response["campaign"]["id"], picked["id"]);
    assert_eq!(
        response["campaign"]["assignment"]["coordinator"],
        json!(true)
    );
    assert_eq!(
        response["campaign"]["assignment"]["orchestrator"],
        json!(true)
    );
    assert_eq!(
        response["campaign"]["task_label"],
        json!(format!("campaign={}", picked["id"].as_str().unwrap()))
    );
    assert_eq!(response["campaign"]["joined_at"], json!(stamp(t0)));

    // Discarding works only for a prepared campaign.
    let discard = create_campaign(store2, &campaign_body(json!("hunt-box-9")), t0).unwrap();
    let prepared = create_campaign(store2, &campaign_body(json!("hunt-box-9")), t0);
    assert!(matches!(prepared, Err(CampaignError::Conflict(_))));
    delete_campaign(store2, discard["id"].as_str().unwrap()).unwrap();
    assert!(matches!(
        delete_campaign(store2, discard["id"].as_str().unwrap()),
        Err(CampaignError::NotFound(_))
    ));
    let running_id = picked["id"].as_str().unwrap();
    assert!(matches!(
        delete_campaign(store2, running_id),
        Err(CampaignError::Conflict(_))
    ));
    assert!(matches!(
        stop_campaign(store2, "c-999", &json!({}), t0),
        Err(CampaignError::NotFound(_))
    ));
    assert!(matches!(
        stop_campaign(store2, running_id, &json!({"mode": "nope"}), t0),
        Err(CampaignError::Invalid(_))
    ));
}

#[test]
fn resume_removes_admin_and_under_limit_budget_stops_and_reports_reason() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 1000, "mode": "warn"}}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(2000, 0, 0, 0, 0))],
        vec![],
    );
    plugin_check_in(store, &body, at("2026-01-05T10:00:01Z")).unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));
    let error = resume_campaign(store, &id, at("2026-01-05T10:00:02Z")).unwrap_err();
    assert!(matches!(&error, CampaignError::Conflict(msg) if msg.contains("tokens")));
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:02Z")).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("stopped"));

    // An admin stop is also added, and a resume that still sees the budget
    // removes the admin stop and keeps the budget stop.
    stop_campaign(
        store,
        &id,
        &json!({"mode": "force"}),
        at("2026-01-05T10:00:03Z"),
    )
    .unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:03Z")).unwrap();
    assert!(detail["stops"]
        .as_array()
        .unwrap()
        .iter()
        .any(|stop| stop["cause"] == json!("admin")));
    let error = resume_campaign(store, &id, at("2026-01-05T10:00:04Z")).unwrap_err();
    assert!(matches!(&error, CampaignError::Conflict(msg) if msg.contains("tokens")));
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:04Z")).unwrap();
    assert!(detail["stops"]
        .as_array()
        .unwrap()
        .iter()
        .all(|stop| stop["cause"] != json!("admin")));

    // Raising the limit under the usage resumes automatically.
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 5000, "mode": "warn"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        at("2026-01-05T10:00:05Z"),
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:05Z")).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"], json!([]));

    // Admin stop alone is removed by resume.
    stop_campaign(
        store,
        &id,
        &json!({"mode": "force"}),
        at("2026-01-05T10:00:06Z"),
    )
    .unwrap();
    let resumed = resume_campaign(store, &id, at("2026-01-05T10:00:07Z")).unwrap();
    assert_eq!(resumed["status"], json!("running"));
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:07Z")).unwrap();
    assert_eq!(detail["stops"], json!([]));
}

#[test]
fn machines_report_health_auto_accept_warnings_and_ignore_quota_waiting() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let machines = list_machines(store, 10, 0, t0).unwrap();
    assert_eq!(machines["count"], json!(0));

    let toggled =
        set_machine_auto_accept(store, "hunt-box-1", &json!({"auto_accept": true}), t0).unwrap();
    assert_eq!(toggled["auto_accept"], json!(true));
    assert_eq!(toggled["healthy"], json!(false));
    assert_eq!(toggled["problems"], json!(["no_check_in"]));

    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["warnings"] = json!([
        {"kind": "woken_without_work", "session": "ses_a1", "at": "2026-01-05T11:00:00Z"}
    ]);
    body["quota_wait_until"] = json!("2026-01-05T15:00:00Z");
    let response = plugin_check_in(store, &body, t0).unwrap();
    assert_eq!(response["auto_accept"], json!(true));
    let machines = list_machines(store, 10, 0, t0).unwrap();
    let machine = &machines["machines"][0];
    assert_eq!(machine["healthy"], json!(true));
    assert_eq!(machine["auto_accept"], json!(true));
    assert_eq!(machine["warnings"][0]["kind"], json!("woken_without_work"));
    assert_eq!(machine["last_check_in"], json!(stamp(t0)));
    assert_eq!(machine["zb_version"], json!(crate::API_VERSION));

    // Readiness problems are listed in order, and a stale check-in is no_check_in.
    let mut bad = checkin("hunt-box-1", None, vec![], vec![]);
    bad["ready"] = json!({"workspace": false, "model": true, "context_watch": false});
    plugin_check_in(store, &bad, t0).unwrap();
    let machine = &list_machines(store, 10, 0, t0).unwrap()["machines"][0];
    assert_eq!(machine["healthy"], json!(false));
    assert_eq!(machine["problems"], json!(["workspace", "context_watch"]));
    let stale = &list_machines(store, 10, 0, at("2026-01-05T10:02:01Z")).unwrap()["machines"][0];
    assert_eq!(
        stale["problems"],
        json!(["no_check_in", "workspace", "context_watch"])
    );

    // quota_wait_until is accepted and ignored; campaign detail has no waiting.
    set_budget(store, &settings(json!({}), json!({})), t0);
    let id = start_one(store, t0);
    plugin_check_in(store, &body, t0).unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:01Z")).unwrap();
    assert!(detail.get("waiting").is_none());
    let detail = get_campaign(store, &id, at("2026-01-05T15:00:01Z")).unwrap();
    assert!(detail.get("waiting").is_none());

    // An unknown warning kind is refused.
    let mut invalid = checkin("hunt-box-1", None, vec![], vec![]);
    invalid["warnings"] = json!([{"kind": "not_a_kind"}]);
    assert!(matches!(
        plugin_check_in(store, &invalid, t0),
        Err(CampaignError::Invalid(_))
    ));
}

#[test]
fn check_in_limits_include_fleet_and_that_machines_budgets() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({
                "tokens": {"limit": 5000000, "mode": "warn"},
            }),
            json!({
                "hunt-box-1": {
                    "tokens": {"limit": 2000000, "mode": "warn"},
                    "subagents": {"limit": 4},
                },
                "hunt-box-2": {"tokens": {"limit": 9000000, "mode": "force"}},
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session(
            "ses_a1",
            "hunter",
            true,
            tokens(400000, 60000, 20000, 900000, 50000),
        )],
        vec![],
    );
    let response = plugin_check_in(store, &body, at("2026-01-05T10:00:01Z")).unwrap();
    let limits = response["limits"].as_array().unwrap();
    assert_eq!(
        limits[0],
        json!({"scope": "fleet", "budget": "tokens", "limit": 5000000, "used": 530000, "mode": "warn"})
    );
    assert_eq!(
        limits[1],
        json!({"scope": "machine", "machine": "hunt-box-1", "budget": "tokens", "limit": 2000000, "used": 530000, "mode": "warn"})
    );
    assert_eq!(
        limits[2],
        json!({"scope": "machine", "machine": "hunt-box-1", "budget": "subagents", "limit": 4, "used": 0})
    );
    assert_eq!(
        response["warn_grace"],
        json!({"percent": 120, "seconds": 300})
    );
    assert_eq!(response["open_requests"], json!([]));
    assert_eq!(response["decisions"], json!([]));
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(
        response["campaign"]["programs"],
        json!(["example-platform/example-program"])
    );
    assert_eq!(
        response["campaign"]["instruction"],
        json!("Look at the export features.")
    );
    assert_eq!(response["campaign"]["targets"], json!(["app.example.com"]));
    assert_eq!(
        response["campaign"]["task_label"],
        json!(format!("campaign={id}"))
    );
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(detail["limits"].as_array().unwrap().len(), 3);
    assert_eq!(detail["grants"], json!([]));
}

#[test]
fn budget_settings_validation_and_replace() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    assert_eq!(
        get_budgets(store).unwrap()["warn_grace"]["percent"],
        json!(120)
    );
    let saved = json!({
        "fleet": {
            "time_seconds": {"limit": 14400, "mode": "warn"},
            "tokens": {"limit": 5000000, "mode": "warn"},
            "findings": {"limit": 3, "mode": "soft", "min_severity": "high", "counts_from": "poc_verified"}
        },
        "machines": {
            "hunt-box-1": {
                "tokens": {"limit": 2000000, "mode": "warn"},
                "subagents": {"limit": 4}
            }
        },
        "warn_grace": {"percent": 120, "seconds": 300}
    });
    let stored = set_budgets(store, &saved, t0).unwrap();
    assert_eq!(stored, saved);
    assert_eq!(get_budgets(store).unwrap(), saved);

    let replacement = json!({"fleet": {"tokens": {"limit": 10, "mode": "force"}}, "machines": {}});
    let stored = set_budgets(store, &replacement, t0).unwrap();
    assert!(stored["fleet"].get("time_seconds").is_none());
    assert_eq!(stored["fleet"]["tokens"]["mode"], json!("force"));
    assert_eq!(
        stored["warn_grace"],
        json!({"percent": 120, "seconds": 300})
    );

    for bad in [
        json!({"fleet": {"tokens": {"limit": 0, "mode": "warn"}}}),
        json!({"fleet": {"tokens": {"limit": 10, "mode": "nope"}}}),
        json!({"fleet": {"subagents": {"limit": 2}}}),
        json!({"fleet": {"subagents": {"limit": 2, "mode": "warn"}}}),
        json!({"fleet": {"findings": {"limit": 1, "mode": "soft", "min_severity": "high", "min_price_usd": 10}}}),
        json!({"fleet": {"tokens": {"limit": 10, "mode": "warn", "min_severity": "high"}}}),
        json!({"fleet": {"tokens": {"limit": 10, "mode": "warn"}}, "warn_grace": {"percent": 50}}),
        json!({"fleet": {"unknown": {"limit": 1, "mode": "warn"}}}),
        json!({"unknown": {}}),
    ] {
        assert!(
            set_budgets(store, &bad, t0).is_err(),
            "expected invalid budgets: {bad}"
        );
    }
}

#[test]
fn machine_token_budget_stops_only_that_machine_without_stopping_the_campaign() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 1000000, "mode": "warn"}}),
            json!({
                "hunt-box-1": {"tokens": {"limit": 1000, "mode": "force"}},
                "hunt-box-2": {"subagents": {"limit": 5}},
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body_one = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(2000, 0, 0, 0, 0))],
        vec![],
    );
    let response = plugin_check_in(store, &body_one, at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["machine"], json!("hunt-box-1"));
    assert_eq!(response["stop"]["budget"], json!("tokens"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));

    let body_two = checkin(
        "hunt-box-2",
        Some(&id),
        vec![session("ses_b1", "hunter", true, tokens(1500, 0, 0, 0, 0))],
        vec![],
    );
    let response = plugin_check_in(store, &body_two, at("2026-01-05T10:00:02Z")).unwrap();
    assert_eq!(response["stop"], Value::Null);

    let detail = get_campaign(store, &id, at("2026-01-05T10:00:02Z")).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(3500));
    assert_eq!(
        detail["usage"]["machines"]["hunt-box-1"]["tokens"],
        json!(2000)
    );
    assert_eq!(
        detail["usage"]["machines"]["hunt-box-2"]["tokens"],
        json!(1500)
    );
    assert_eq!(detail["stops"].as_array().unwrap().len(), 1);
    assert_eq!(detail["stops"][0]["machine"], json!("hunt-box-1"));
}

#[test]
fn finding_created_during_campaign_counts_at_its_initial_state() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let now = utc_now();
    set_budget(
        store,
        &settings(
            json!({"findings": {
                "limit": 1,
                "mode": "soft",
                "counts_from": "provisional",
            }}),
            json!({}),
        ),
        now,
    );
    let id = start_one(store, now);
    add_program(
        store,
        "example-platform",
        "example-program",
        json!([]),
        json!([]),
    );
    let reference = "example-platform/example-program/created";
    add_finding(
        store,
        reference,
        finding_record(
            "example-platform/example-program",
            "created",
            "provisional",
            vendor("high"),
            "app.example.com",
        ),
    );
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![reference]);
    let response = plugin_check_in(store, &body, now + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(response["stop"]["budget"], json!("findings"));
    let detail = get_campaign(store, &id, now + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));
    assert_eq!(detail["findings"], json!([reference]));

    let tmp = TempStore::new();
    let store = &tmp.store;
    let now = utc_now();
    set_budget(
        store,
        &settings(json!({"findings": {"limit": 1, "mode": "soft"}}), json!({})),
        now,
    );
    let id = start_one(store, now);
    add_program(
        store,
        "example-platform",
        "example-program",
        json!([]),
        json!([]),
    );
    let reference = "example-platform/example-program/created-verified";
    add_finding(
        store,
        reference,
        finding_record(
            "example-platform/example-program",
            "created-verified",
            "poc_verified",
            vendor("high"),
            "app.example.com",
        ),
    );
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![reference]);
    let response = plugin_check_in(store, &body, now + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(response["stop"]["budget"], json!("findings"));
    let detail = get_campaign(store, &id, now + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(detail["usage"]["fleet"]["findings"], json!(1));
}

#[test]
fn reach_rows_are_read_once_regardless_of_refs_and_budgets() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let program = "example-platform/example-program";
    add_program(
        store,
        "example-platform",
        "example-program",
        json!([]),
        json!([]),
    );
    set_budget(
        store,
        &settings(
            json!({
                "time_seconds": {"limit": 10000, "mode": "warn"},
                "tokens": {"limit": 1000000, "mode": "warn"},
                "findings": {"limit": 100, "mode": "soft", "counts_from": "poc_verified", "min_severity": "high"},
            }),
            json!({
                "hunt-box-1": {
                    "time_seconds": {"limit": 10000, "mode": "warn"},
                    "tokens": {"limit": 1000000, "mode": "warn"},
                    "findings": {"limit": 100, "mode": "soft", "counts_from": "poc_verified", "min_price_usd": 1},
                    "subagents": {"limit": 4},
                }
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let mut refs = Vec::new();
    for index in 0..20 {
        let slug = format!("finding-{index}");
        let reference = format!("{program}/{slug}");
        add_finding(
            store,
            &reference,
            finding_record(
                program,
                &slug,
                "provisional",
                vendor("high"),
                "app.example.com",
            ),
        );
        add_state_event(
            store,
            program,
            "2026-01-05T10:01:00Z",
            &slug,
            "poc_verified",
        );
        refs.push(reference);
    }
    for _ in 0..100 {
        store
            .append_event_record(
                program,
                &json!({"ts": "2026-01-05T10:01:30Z", "event": "gate_check", "actor": "tester", "data": {}}),
            )
            .unwrap();
    }
    let total_events: i64 = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM events WHERE program = ?1",
            params![program],
            |row| row.get(0),
        )
        .unwrap();
    assert!(total_events >= 140, "{total_events}");
    let reach_rows: i64 = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM finding_reach WHERE program = ?1",
            params![program],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reach_rows, 40, "20 findings x 2 states");
    let empty = std::collections::BTreeSet::new();
    let ref_strs: Vec<&str> = refs.iter().map(String::as_str).collect();
    let body = checkin("hunt-box-1", Some(&id), vec![], ref_strs);
    plugin_check_in(store, &body, at("2026-01-05T10:02:00Z")).unwrap();
    let evaluated =
        budget::evaluate_campaign(store, &id, at("2026-01-05T10:02:00Z"), &empty).unwrap();
    assert_eq!(
        evaluated.snapshot.event_rows_parsed as i64, reach_rows,
        "one evaluation reads each reach row once, not per ref or budget"
    );
    get_campaign(store, &id, at("2026-01-05T10:02:00Z")).unwrap();
    let more_budgets = settings(
        json!({
            "time_seconds": {"limit": 10000, "mode": "warn"},
            "tokens": {"limit": 1000000, "mode": "warn"},
            "findings": {"limit": 100, "mode": "soft", "counts_from": "poc_verified", "min_severity": "high"},
        }),
        json!({
            "hunt-box-1": {
                "time_seconds": {"limit": 10000, "mode": "warn"},
                "tokens": {"limit": 1000000, "mode": "warn"},
                "findings": {"limit": 100, "mode": "soft", "counts_from": "poc_verified", "min_price_usd": 1},
                "subagents": {"limit": 4},
            },
            "hunt-box-2": {
                "time_seconds": {"limit": 10000, "mode": "warn"},
                "tokens": {"limit": 1000000, "mode": "warn"},
                "findings": {"limit": 100, "mode": "soft", "counts_from": "poc_verified", "min_price_usd": 1},
            },
        }),
    );
    set_budgets(store, &more_budgets, at("2026-01-05T10:02:00Z")).unwrap();
    let evaluated =
        budget::evaluate_campaign(store, &id, at("2026-01-05T10:02:00Z"), &empty).unwrap();
    assert_eq!(
        evaluated.snapshot.event_rows_parsed as i64, reach_rows,
        "more budgets do not multiply reach reads"
    );
    get_campaign(store, &id, at("2026-01-05T10:02:00Z")).unwrap();
}

#[test]
fn pure_reads_do_not_need_the_write_lock() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let mut conn = store.open_db().unwrap();
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let budgets = get_budgets(store).unwrap();
    assert_eq!(budgets["warn_grace"]["percent"], json!(120));
    let machines = list_machines(store, 10, 0, t0).unwrap();
    assert_eq!(machines["count"], json!(1));
    let detail = get_campaign(store, &id, t0).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    let campaigns = list_campaigns(store, 10, 0, t0).unwrap();
    assert_eq!(campaigns["count"], json!(1));
    let requests = list_requests(store, Some("pending"), 10, 0, t0).unwrap();
    assert_eq!(requests["total"], json!(0));
    drop(tx);
    drop(conn);

    // Planning a stop is also a pure read; only applying the plan takes the
    // write lock.
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 1000, "mode": "warn"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    store
        .open_db()
        .unwrap()
        .execute(
            "INSERT INTO campaign_sessions (campaign, machine, session, data, updated_at)
             VALUES (?1, 'hunt-box-1', 'ses_a1', ?2, ?3)",
            params![
                id,
                crate::util::compact_json(&json!({
                    "session": "ses_a1",
                    "counts": true,
                    "tokens": tokens(2000, 0, 0, 0, 0),
                })),
                stamp(t0)
            ],
        )
        .unwrap();
    let mut conn = store.open_db().unwrap();
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let state =
        budget::read_budget_state_db(store, &id, t0, &std::collections::BTreeSet::new()).unwrap();
    assert!(
        !state.plan.is_empty(),
        "a non-empty plan is still computed under a read"
    );
    drop(tx);
    drop(conn);
    let evaluated =
        budget::evaluate_campaign(store, &id, t0, &std::collections::BTreeSet::new()).unwrap();
    assert_eq!(evaluated.campaign.status, "stopped");
}

#[test]
fn first_boot_id_frees_preexisting_slots() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_machine_auto_accept(store, "hunt-box-1", &json!({"auto_accept": true}), t0).unwrap();
    store
        .open_db()
        .unwrap()
        .execute(
            "INSERT INTO campaign_slots (slot, campaign, machine, session, granted_at, expires_at)
             VALUES ('s-first', 'c-1', 'hunt-box-1', 'ses_a1', ?1, ?2)",
            params![stamp(t0), stamp(t0 + chrono::Duration::seconds(90))],
        )
        .unwrap();
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["slots"] = json!(["s-first"]);
    body["boot_id"] = json!("b-first");
    let response = plugin_check_in(store, &body, t0).unwrap();
    assert_eq!(response["gone_slots"], json!(["s-first"]));
    let left: i64 = store
        .open_db()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM campaign_slots", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn check_in_null_tolerance_and_empty_campaign_sessions_cleanup() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["sessions"] = json!([{
        "session": "ses_a1",
        "parent": null,
        "role": null,
        "state": null,
        "counts": false,
        "tokens": null,
    }]);
    plugin_check_in(store, &body, t0).unwrap();
    let rows: i64 = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM campaign_sessions WHERE campaign = '' AND machine = 'hunt-box-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1);
    let data: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT data FROM campaign_sessions WHERE campaign = '' AND session = 'ses_a1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let stored: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(stored["role"], json!(""));
    assert_eq!(stored["state"], json!(""));
    assert_eq!(stored["counts"], json!(false));

    body["sessions"] = Value::Null;
    body["slots"] = Value::Null;
    body["findings"] = Value::Null;
    body["warnings"] = Value::Null;
    body["ready"] = Value::Null;
    plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    let rows: i64 = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM campaign_sessions WHERE campaign = '' AND machine = 'hunt-box-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        rows, 0,
        "empty-campaign sessions are cleared on the next check-in"
    );

    let mut bad = checkin("hunt-box-1", None, vec![], vec![]);
    bad["sessions"] = json!([{"session": null, "counts": true}]);
    assert!(matches!(
        plugin_check_in(store, &bad, t0),
        Err(CampaignError::Invalid(_))
    ));
}

#[test]
fn unhealthy_machine_gets_no_campaign_no_slots_and_unhealthy_slot_reason() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    let granted = plugin_slot_put(store, "s-1", &slot_body, t0).unwrap();
    assert_eq!(granted["granted"], json!(true));

    let mut unhealthy = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    unhealthy["ready"]["workspace"] = json!(false);
    unhealthy["slots"] = json!(["s-1"]);
    let response = plugin_check_in(store, &unhealthy, at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("running"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(
        response["limits"],
        json!([{"scope": "machine", "machine": "hunt-box-1", "budget": "subagents", "limit": 5, "used": 0}])
    );
    assert_eq!(response["gone_slots"], json!(["s-1"]));
    let left: i64 = store
        .open_db()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM campaign_slots", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
    let slot = plugin_slot_put(store, "s-2", &slot_body, at("2026-01-05T10:00:02Z")).unwrap();
    assert_eq!(slot, json!({"granted": false, "reason": "unhealthy"}));

    let healthy = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    let response = plugin_check_in(store, &healthy, at("2026-01-05T10:00:03Z")).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(
        response["campaign"]["assignment"],
        json!({"coordinator": true, "orchestrator": true})
    );
    let slot = plugin_slot_put(store, "s-2", &slot_body, at("2026-01-05T10:00:03Z")).unwrap();
    assert_eq!(slot["granted"], json!(true));
}

#[test]
fn coordinator_must_exist_when_prepared_and_be_healthy_when_started() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    assert!(matches!(
        create_campaign(store, &campaign_body(json!("ghost")), t0),
        Err(CampaignError::Invalid(_))
    ));
    set_machine_auto_accept(store, "hunt-box-1", &json!({"auto_accept": true}), t0).unwrap();
    let created = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    let id = created["id"].as_str().unwrap();
    assert!(matches!(
        update_campaign(store, id, &json!({"coordinator_machine": "ghost"})),
        Err(CampaignError::Invalid(_))
    ));
    assert!(matches!(
        start_campaign(store, id, t0),
        Err(CampaignError::Conflict(_))
    ));
    healthy_checkin(store, "hunt-box-1", t0);
    let started = start_campaign(store, id, t0).unwrap();
    assert_eq!(started["status"], json!("running"));
    assert_eq!(started["coordinator_machine"], json!("hunt-box-1"));
}

#[test]
fn duplicate_slot_put_checks_stopped_and_caps_before_granting() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 2}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    let second_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"});
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap()["granted"],
        json!(true)
    );
    assert_eq!(
        plugin_slot_put(store, "s-2", &second_body, t0).unwrap()["granted"],
        json!(true)
    );
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap(),
        json!({"granted": true, "expires_at": stamp(t0 + chrono::Duration::seconds(90))})
    );
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 1}}}),
        ),
        t0,
    );
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap(),
        json!({"granted": false, "reason": "machine_cap"})
    );
    plugin_slot_delete(store, "s-2").unwrap();
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap()["granted"],
        json!(true)
    );
    stop_campaign(store, &id, &json!({}), at("2026-01-05T10:00:01Z")).unwrap();
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, at("2026-01-05T10:00:01Z")).unwrap(),
        json!({"granted": false, "reason": "stopped"})
    );
    resume_campaign(store, &id, at("2026-01-05T10:00:02Z")).unwrap();
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, at("2026-01-05T10:00:02Z")).unwrap()["granted"],
        json!(true)
    );
}

#[test]
fn stale_plan_and_stale_usage_snapshot_are_rejected_between_connections() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let empty = std::collections::BTreeSet::new();
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 1000, "mode": "warn"}}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let body = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(500, 0, 0, 0, 0))],
        vec![],
    );
    plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    let detail = get_campaign(store, &id, t0 + chrono::Duration::seconds(1)).unwrap();
    assert_eq!(detail["stops"], json!([]));

    let session_text = json!({
        "session": "ses_a1",
        "parent": null,
        "role": "hunter",
        "state": "running",
        "counts": true,
        "tokens": tokens(1500, 0, 0, 0, 0),
    })
    .to_string();
    store
        .open_db()
        .unwrap()
        .execute(
            "UPDATE campaign_sessions SET data = ?1 WHERE campaign = ?2 AND session = 'ses_a1'",
            params![session_text, id],
        )
        .unwrap();

    let read_now = t0 + chrono::Duration::seconds(2);
    let state = budget::read_budget_state_db(store, &id, read_now, &empty).unwrap();
    assert!(!state.plan.is_empty(), "usage over the limit plans a stop");

    let mut admin_conn = store.open_db().unwrap();
    let admin_tx = admin_conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let raised = BudgetSettings::from_json(&settings(
        json!({"tokens": {"limit": 5000, "mode": "warn"}}),
        json!({}),
    ))
    .unwrap();
    super::save_settings(&admin_tx, &raised).unwrap();
    admin_tx.commit().unwrap();
    drop(admin_conn);

    let mut apply_conn = store.open_db().unwrap();
    let apply_tx = apply_conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let applied =
        budget::validate_and_apply_plan_tx(&apply_tx, &id, &state.snapshot, read_now, &empty)
            .unwrap();
    assert!(
        applied.is_none(),
        "a plan read before the settings change must not be applied"
    );
    apply_tx.commit().unwrap();
    drop(apply_conn);
    let detail = get_campaign(store, &id, read_now).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"], json!([]));
    assert_eq!(detail["usage"]["fleet"]["tokens"], json!(1500));

    let fresh = budget::read_budget_state_db(store, &id, read_now, &empty).unwrap();
    assert!(
        fresh.plan.is_empty(),
        "under the raised limit no stop is planned"
    );
    let risen_text = json!({
        "session": "ses_a1",
        "parent": null,
        "role": "hunter",
        "state": "running",
        "counts": true,
        "tokens": tokens(6000, 0, 0, 0, 0),
    })
    .to_string();
    store
        .open_db()
        .unwrap()
        .execute(
            "UPDATE campaign_sessions SET data = ?1 WHERE campaign = ?2 AND session = 'ses_a1'",
            params![risen_text, id],
        )
        .unwrap();
    let mut apply_conn = store.open_db().unwrap();
    let apply_tx = apply_conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let applied =
        budget::validate_and_apply_plan_tx(&apply_tx, &id, &fresh.snapshot, read_now, &empty)
            .unwrap();
    assert!(
        applied.is_none(),
        "a snapshot whose session usage changed is not applied"
    );
    apply_tx.commit().unwrap();
    drop(apply_conn);
    let evaluated = budget::evaluate_campaign(store, &id, read_now, &empty).unwrap();
    assert_eq!(evaluated.campaign.status, "stopped");
    assert_eq!(evaluated.stops.len(), 1);
    assert_eq!(evaluated.stops[0].budget, "tokens");
}

#[test]
fn unsupported_api_frees_the_machines_slots() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap()["granted"],
        json!(true)
    );
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["api"] = json!(2);
    assert!(matches!(
        plugin_check_in(store, &bad, t0),
        Err(CampaignError::UnsupportedApi(_))
    ));
    let left: i64 = store
        .open_db()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM campaign_slots", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn unhealthy_joined_machine_receives_operator_force_stop_and_limits() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"time_seconds": {"limit": 100000, "mode": "warn"}}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    stop_campaign(
        store,
        &id,
        &json!({"mode": "force"}),
        t0 + chrono::Duration::seconds(1),
    )
    .unwrap();
    let mut unhealthy = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    unhealthy["ready"]["workspace"] = json!(false);
    let response = plugin_check_in(store, &unhealthy, t0 + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("stopped"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"]["scope"], json!("fleet"));
    assert_eq!(response["stop"]["cause"], json!("admin"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));
    assert_eq!(response["limits"][0]["budget"], json!("time_seconds"));
    assert_eq!(response["limits"][0]["limit"], json!(100000));
}

#[test]
fn unhealthy_joined_machine_receives_machine_budget_stop() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"tokens": {"limit": 1000, "mode": "force"}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let healthy = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(1500, 0, 0, 0, 0))],
        vec![],
    );
    plugin_check_in(store, &healthy, t0 + chrono::Duration::seconds(1)).unwrap();
    let mut unhealthy = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    unhealthy["ready"]["model"] = json!(false);
    let response = plugin_check_in(store, &unhealthy, t0 + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("running"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["machine"], json!("hunt-box-1"));
    assert_eq!(response["stop"]["budget"], json!("tokens"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));
    assert_eq!(
        response["limits"][0],
        json!({"scope": "machine", "machine": "hunt-box-1", "budget": "tokens", "limit": 1000, "used": 1500, "mode": "force"})
    );
}

#[test]
fn unhealthy_never_joined_machine_gets_null_and_does_not_join() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-9": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let mut unhealthy = checkin("hunt-box-9", Some(&id), vec![], vec![]);
    unhealthy["ready"]["context_watch"] = json!(false);
    let response = plugin_check_in(store, &unhealthy, t0 + chrono::Duration::seconds(1)).unwrap();
    assert_eq!(response["campaign"], Value::Null);
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(response["limits"], json!([]));
    let joined: i64 = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM campaign_machine_joins WHERE campaign = ?1 AND machine = 'hunt-box-9'",
            params![id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(joined, 0, "unhealthy machine must not join");
    let healthy = checkin("hunt-box-9", Some(&id), vec![], vec![]);
    let response = plugin_check_in(store, &healthy, t0 + chrono::Duration::seconds(2)).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(
        response["campaign"]["assignment"],
        json!({"coordinator": false, "orchestrator": true})
    );
}

fn request_body(campaign: &str, machine: &str, session: &str, kind: &str, fields: Value) -> Value {
    let mut value = json!({
        "campaign": campaign,
        "machine": machine,
        "boot_id": "b-1",
        "session": session,
        "kind": kind,
    });
    if let (Some(target), Some(extra)) = (value.as_object_mut(), fields.as_object()) {
        for (key, item) in extra {
            target.insert(key.clone(), item.clone());
        }
    }
    value
}

fn permission_fields(tool: &str, target: &str, detail: &str) -> Value {
    json!({"tool": tool, "target": target, "detail": detail})
}

fn checked_in(store: &Store, campaign: &str, now: DateTime<Utc>) {
    let body = checkin(
        "hunt-box-1",
        Some(campaign),
        vec![session("ses_a1", "hunter", true, tokens(0, 0, 0, 0, 0))],
        vec![],
    );
    plugin_check_in(store, &body, now).unwrap();
}

#[test]
fn permission_requests_decide_dedup_grants_and_revoke() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    checked_in(store, &id, t0);

    let target = "curl https://app.example.com/export";
    let first = plugin_request_put(
        store,
        "r-hunt-box-1-per_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields(
                "shell",
                target,
                "Fetch the export file to check who owns it.",
            ),
        ),
        t0,
    )
    .unwrap();
    assert_eq!(first["status"], json!("pending"));
    assert_eq!(
        first["deadline"],
        json!(stamp(t0 + chrono::Duration::minutes(30)))
    );
    assert_eq!(first["role"], json!("hunter"));

    let decided = decide_request(
        store,
        "r-hunt-box-1-per_1",
        &json!({"decision": "approve_once"}),
        t0,
    )
    .unwrap();
    assert_eq!(decided["status"], json!("decided"));
    assert_eq!(decided["outcome"], json!("approved_once"));
    let duplicate = decide_request(
        store,
        "r-hunt-box-1-per_1",
        &json!({"decision": "approve_once"}),
        t0,
    )
    .unwrap();
    assert_eq!(duplicate["deduplicated"], json!(true));
    assert_eq!(duplicate["outcome"], json!("approved_once"));
    assert!(matches!(
        decide_request(
            store,
            "r-hunt-box-1-per_1",
            &json!({"decision": "refuse"}),
            t0
        ),
        Err(CampaignError::Conflict(_))
    ));

    let response = plugin_check_in(
        store,
        &checkin("hunt-box-1", Some(&id), vec![], vec![]),
        at("2026-01-05T10:00:01Z"),
    )
    .unwrap();
    assert_eq!(
        response["decisions"],
        json!([{"id": "r-hunt-box-1-per_1", "outcome": "approved_once"}])
    );
    let mut applied = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    applied["applied"] = json!(["r-hunt-box-1-per_1"]);
    let response = plugin_check_in(store, &applied, at("2026-01-05T10:00:02Z")).unwrap();
    assert_eq!(response["decisions"], json!([]));

    plugin_request_put(
        store,
        "r-hunt-box-1-per_2",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", target, ""),
        ),
        at("2026-01-05T10:00:03Z"),
    )
    .unwrap();
    let granted = decide_request(
        store,
        "r-hunt-box-1-per_2",
        &json!({"decision": "approve_campaign"}),
        at("2026-01-05T10:00:04Z"),
    )
    .unwrap();
    assert_eq!(granted["outcome"], json!("approved_campaign"));
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:04Z")).unwrap();
    assert_eq!(
        detail["grants"],
        json!([{
            "id": "g-1",
            "tool": "shell",
            "target": target,
            "created_at": stamp(at("2026-01-05T10:00:04Z")),
        }])
    );

    let auto = plugin_request_put_outcome(
        store,
        "r-hunt-box-1-per_3",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", target, ""),
        ),
        at("2026-01-05T10:00:05Z"),
    )
    .unwrap();
    assert_eq!(auto.value["status"], json!("decided"));
    assert_eq!(auto.value["outcome"], json!("approved_campaign"));
    assert!(!auto.notify, "an auto-approved request is never pending");

    revoke_grant(store, &id, "g-1").unwrap();
    let detail = get_campaign(store, &id, at("2026-01-05T10:00:06Z")).unwrap();
    assert_eq!(detail["grants"], json!([]));
    let pending = plugin_request_put(
        store,
        "r-hunt-box-1-per_4",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", target, ""),
        ),
        at("2026-01-05T10:00:07Z"),
    )
    .unwrap();
    assert_eq!(pending["status"], json!("pending"));
    assert!(matches!(
        revoke_grant(store, &id, "g-1"),
        Err(CampaignError::NotFound(_))
    ));
}

#[test]
fn request_text_is_redacted_truncated_and_grant_matching_uses_the_raw_hash() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let secret = "sk-abcdefghijklmnop";
    let raw_target = format!("curl https://app.example.com/a?token={secret}");
    let raw_detail = format!(
        "header Authorization: Bearer {secret}\n{}",
        "x".repeat(5000)
    );
    let request = plugin_request_put(
        store,
        "r-hunt-box-1-per_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", &raw_target, &raw_detail),
        ),
        t0,
    )
    .unwrap();
    assert_eq!(request["target_redacted"], json!(true));
    assert_eq!(request["detail_redacted"], json!(true));
    assert_eq!(request["detail_truncated"], json!(true));
    assert!(!request.to_string().contains(secret));
    assert!(!request["target"].as_str().unwrap().contains(secret));
    assert!(request["detail"].as_str().unwrap().len() <= 4 * 1024);
    assert!(!request["target"].as_str().unwrap().contains(secret));

    decide_request(
        store,
        "r-hunt-box-1-per_1",
        &json!({"decision": "approve_campaign"}),
        t0,
    )
    .unwrap();
    let detail = get_campaign(store, &id, t0).unwrap();
    assert!(!detail.to_string().contains(secret));
    assert_eq!(detail["grants"][0]["target"], request["target"]);

    let same = plugin_request_put(
        store,
        "r-hunt-box-1-per_2",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", &raw_target, ""),
        ),
        at("2026-01-05T10:00:01Z"),
    )
    .unwrap();
    assert_eq!(same["outcome"], json!("approved_campaign"));
    let different = plugin_request_put(
        store,
        "r-hunt-box-1-per_3",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields(
                "shell",
                &format!("curl https://app.example.com/a?token={secret}x"),
                "",
            ),
        ),
        at("2026-01-05T10:00:02Z"),
    )
    .unwrap();
    assert_eq!(different["status"], json!("pending"));

    let long = format!("echo {}", "y".repeat(16 * 1024 + 10));
    let truncated = plugin_request_put(
        store,
        "r-hunt-box-1-per_4",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", &long, ""),
        ),
        at("2026-01-05T10:00:03Z"),
    )
    .unwrap();
    assert_eq!(truncated["target_truncated"], json!(true));
    assert!(truncated["target"].as_str().unwrap().len() <= 16 * 1024);
    assert!(matches!(
        decide_request(
            store,
            "r-hunt-box-1-per_4",
            &json!({"decision": "approve_once"}),
            at("2026-01-05T10:00:04Z")
        ),
        Err(CampaignError::Conflict(_))
    ));
}

#[test]
fn target_under_the_limit_that_grows_through_redaction_stays_approvable() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let secret = "sk-12345678";
    let raw_target = vec![secret; 1300].join(" ");
    assert!(raw_target.len() <= super::requests::TEXT_LIMIT);
    let request = plugin_request_put(
        store,
        "r-hunt-box-1-per_grow",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", &raw_target, ""),
        ),
        t0,
    )
    .unwrap();
    assert_eq!(request["target_redacted"], json!(true));
    assert_eq!(request["target_truncated"], json!(false));
    let target = request["target"].as_str().unwrap();
    assert!(!target.contains(secret));
    assert!(target.len() > super::requests::TEXT_LIMIT);
    let decided = decide_request(
        store,
        "r-hunt-box-1-per_grow",
        &json!({"decision": "approve_once"}),
        t0,
    )
    .unwrap();
    assert_eq!(decided["outcome"], json!("approved_once"));
}

#[test]
fn refusal_closes_only_other_permissions_of_the_same_session() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let put = |suffix: &str, session: &str, kind: &str, fields: Value| {
        plugin_request_put(
            store,
            &format!("r-hunt-box-1-{suffix}"),
            &request_body(&id, "hunt-box-1", session, kind, fields),
            t0,
        )
        .unwrap()
    };
    put(
        "per_1",
        "ses_a1",
        "permission",
        permission_fields("shell", "echo one", ""),
    );
    put(
        "per_2",
        "ses_a1",
        "permission",
        permission_fields("shell", "echo two", ""),
    );
    put(
        "per_3",
        "ses_a1",
        "permission",
        permission_fields("edit", "a\nb", ""),
    );
    put(
        "per_4",
        "ses_a2",
        "permission",
        permission_fields("shell", "echo four", ""),
    );
    put(
        "q_1",
        "ses_a1",
        "question",
        json!({"questions": [{
            "header": "Test account",
            "question": "Which test account?",
            "options": [{"label": "account A", "description": "Owns the export."}],
            "multiple": false,
            "custom": true
        }]}),
    );
    let refused = decide_request(
        store,
        "r-hunt-box-1-per_1",
        &json!({"decision": "refuse", "message": "Use the test account."}),
        t0,
    )
    .unwrap();
    assert_eq!(refused["outcome"], json!("refused"));
    assert_eq!(refused["message"], json!("Use the test account."));
    let listings = list_requests(store, Some("pending"), 50, 0, t0).unwrap();
    let pending_ids: Vec<&str> = listings["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(pending_ids, vec!["r-hunt-box-1-per_4", "r-hunt-box-1-q_1"]);
    let response =
        plugin_check_in(store, &checkin("hunt-box-1", Some(&id), vec![], vec![]), t0).unwrap();
    let decisions = response["decisions"].as_array().unwrap();
    let other = decisions
        .iter()
        .find(|d| d["id"] == json!("r-hunt-box-1-per_2"))
        .unwrap();
    assert_eq!(other["outcome"], json!("refused_with_other"));
    let third = decisions
        .iter()
        .find(|d| d["id"] == json!("r-hunt-box-1-per_3"))
        .unwrap();
    assert_eq!(third["outcome"], json!("refused_with_other"));
    let first = decisions
        .iter()
        .find(|d| d["id"] == json!("r-hunt-box-1-per_1"))
        .unwrap();
    assert_eq!(first["message"], json!("Use the test account."));
}

#[test]
fn question_answers_and_needs_you_decisions_follow_the_contract() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let question = plugin_request_put(
        store,
        "r-hunt-box-1-que_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "question",
            json!({"questions": [
                {
                    "header": "Test account",
                    "question": "Which test account?",
                    "options": [{"label": "account A", "description": "Owns the export."}],
                    "multiple": false,
                    "custom": true
                },
                {
                    "header": "Scope",
                    "question": "Which pages?",
                    "options": [
                        {"label": "exports", "description": ""},
                        {"label": "uploads", "description": ""}
                    ],
                    "multiple": true,
                    "custom": false
                }
            ]}),
        ),
        t0,
    )
    .unwrap();
    assert_eq!(
        question["deadline"],
        json!(stamp(t0 + chrono::Duration::minutes(30)))
    );
    for bad in [
        json!({"decision": "answer", "answers": []}),
        json!({"decision": "answer", "answers": [[""], ["exports"]]}),
        json!({"decision": "answer", "answers": [["account A", "other"], ["exports"]]}),
        json!({"decision": "answer", "answers": [["account A"], []]}),
        json!({"decision": "approve_once"}),
    ] {
        assert!(matches!(
            decide_request(store, "r-hunt-box-1-que_1", &bad, t0),
            Err(CampaignError::Invalid(_))
        ));
    }
    let answered = decide_request(
        store,
        "r-hunt-box-1-que_1",
        &json!({"decision": "answer", "answers": [["account A"], ["exports", "uploads"]]}),
        t0,
    )
    .unwrap();
    assert_eq!(answered["outcome"], json!("answered"));
    let response =
        plugin_check_in(store, &checkin("hunt-box-1", Some(&id), vec![], vec![]), t0).unwrap();
    assert_eq!(
        response["decisions"][0]["answers"],
        json!([["account A"], ["exports", "uploads"]])
    );

    let needs = plugin_request_put(
        store,
        "r-hunt-box-1-neu_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "needs_you",
            json!({"detail": "Needs a second account to continue.", "task": "41"}),
        ),
        t0,
    )
    .unwrap();
    assert_eq!(needs["deadline"], Value::Null);
    let response =
        plugin_check_in(store, &checkin("hunt-box-1", Some(&id), vec![], vec![]), t0).unwrap();
    assert_eq!(
        response["open_requests"],
        json!([{"id": "r-hunt-box-1-neu_1", "kind": "needs_you", "task": "41"}])
    );
    let done = decide_request(
        store,
        "r-hunt-box-1-neu_1",
        &json!({"decision": "done", "message": "Account created: deadbolt://example-vault/example-item/password"}),
        t0,
    )
    .unwrap();
    assert_eq!(done["outcome"], json!("done"));
    let response =
        plugin_check_in(store, &checkin("hunt-box-1", Some(&id), vec![], vec![]), t0).unwrap();
    let decisions = response["decisions"].as_array().unwrap();
    let needs = decisions
        .iter()
        .find(|d| d["id"] == json!("r-hunt-box-1-neu_1"))
        .unwrap();
    assert_eq!(needs["outcome"], json!("done"));
    assert_eq!(needs["task"], json!("41"));
    assert_eq!(
        needs["message"],
        json!("Account created: deadbolt://example-vault/example-item/password")
    );
    let duplicate = decide_request(
        store,
        "r-hunt-box-1-neu_1",
        &json!({"decision": "done", "message": "Account created: deadbolt://example-vault/example-item/password"}),
        t0,
    )
    .unwrap();
    assert_eq!(duplicate["deduplicated"], json!(true));
}

#[test]
fn request_expiry_cascades_questions_cancel_and_web_reads_expire() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    plugin_request_put(
        store,
        "r-hunt-box-1-per_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo one", ""),
        ),
        t0,
    )
    .unwrap();
    plugin_request_put(
        store,
        "r-hunt-box-1-per_2",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo two", ""),
        ),
        t0,
    )
    .unwrap();
    plugin_request_put(
        store,
        "r-hunt-box-1-que_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "question",
            json!({"questions": [{
                "header": "Account",
                "question": "Which?",
                "options": [],
                "multiple": false,
                "custom": true
            }]}),
        ),
        t0,
    )
    .unwrap();
    plugin_request_put(
        store,
        "r-hunt-box-1-neu_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "needs_you",
            json!({"detail": "Needs an account."}),
        ),
        t0,
    )
    .unwrap();
    let due = at("2026-01-05T10:30:00Z");
    let response = plugin_check_in(
        store,
        &checkin("hunt-box-1", Some(&id), vec![], vec![]),
        due,
    )
    .unwrap();
    let decisions = response["decisions"].as_array().unwrap();
    let find = |suffix: &str| {
        decisions
            .iter()
            .find(|d| d["id"] == json!(format!("r-hunt-box-1-{suffix}")))
    };
    assert_eq!(find("per_1").unwrap()["outcome"], json!("expired"));
    assert_eq!(
        find("per_2").unwrap()["outcome"],
        json!("refused_with_other")
    );
    assert_eq!(find("que_1").unwrap()["outcome"], json!("expired"));
    assert!(find("neu_1").is_none());
    let late = decide_request(
        store,
        "r-hunt-box-1-per_1",
        &json!({"decision": "refuse"}),
        due,
    )
    .unwrap_err();
    assert!(
        matches!(&late, CampaignError::Conflict(msg) if msg == "request ran out"),
        "{late:?}"
    );
    let listings = list_requests(store, Some("pending"), 50, 0, due).unwrap();
    let ids: Vec<&str> = listings["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["r-hunt-box-1-neu_1"]);
    let expired = list_requests(store, Some("expired"), 50, 0, due).unwrap();
    assert_eq!(expired["total"], json!(2));

    // Web read expiry: make a pending permission due, then read the list.
    let web_request = plugin_request_put(
        store,
        "r-hunt-box-1-per_3",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo three", ""),
        ),
        due,
    )
    .unwrap();
    assert_eq!(web_request["status"], json!("pending"));
    store
        .open_db()
        .unwrap()
        .execute(
            "UPDATE campaign_requests SET deadline = ?1 WHERE id = 'r-hunt-box-1-per_3'",
            params![stamp(t0)],
        )
        .unwrap();
    let listings = list_requests(store, Some("pending"), 50, 0, due).unwrap();
    let ids: Vec<&str> = listings["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["r-hunt-box-1-neu_1"]);
}

#[test]
fn boot_id_change_stales_permissions_and_questions_but_keeps_needs_you() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let put = |suffix: &str, kind: &str, fields: Value| {
        plugin_request_put(
            store,
            &format!("r-hunt-box-1-{suffix}"),
            &request_body(&id, "hunt-box-1", "ses_a1", kind, fields),
            t0,
        )
        .unwrap()
    };
    put(
        "per_1",
        "permission",
        permission_fields("shell", "echo one", ""),
    );
    put(
        "que_1",
        "question",
        json!({"questions": [{
            "header": "A", "question": "Q?", "options": [], "multiple": false, "custom": true
        }]}),
    );
    put("neu_1", "needs_you", json!({"detail": "Needs an account."}));
    let mut reboot = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    reboot["boot_id"] = json!("b-2");
    let response = plugin_check_in(store, &reboot, t0).unwrap();
    assert_eq!(
        response["open_requests"],
        json!([{"id": "r-hunt-box-1-neu_1", "kind": "needs_you", "task": null}])
    );
    let stale = list_requests(store, Some("stale"), 50, 0, t0).unwrap();
    let ids: Vec<&str> = stale["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["r-hunt-box-1-que_1", "r-hunt-box-1-per_1"]);
}

#[test]
fn ending_a_campaign_stales_its_pending_requests_and_delete_withdraws() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    plugin_request_put(
        store,
        "r-hunt-box-1-per_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo one", ""),
        ),
        t0,
    )
    .unwrap();
    plugin_request_delete(store, "r-hunt-box-1-per_1").unwrap();
    plugin_request_delete(store, "r-hunt-box-1-per_1").unwrap();
    let withdrawn = list_requests(store, Some("withdrawn"), 50, 0, t0).unwrap();
    assert_eq!(withdrawn["total"], json!(1));
    assert_eq!(withdrawn["requests"][0]["status"], json!("withdrawn"));

    plugin_request_put(
        store,
        "r-hunt-box-1-per_2",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo two", ""),
        ),
        t0,
    )
    .unwrap();
    let next = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    let next_id = next["id"].as_str().unwrap();
    stop_campaign(store, &id, &json!({}), t0).unwrap();
    start_campaign(store, next_id, t0).unwrap();
    let stale = list_requests(store, Some("stale"), 50, 0, t0).unwrap();
    assert_eq!(stale["total"], json!(1));
    assert_eq!(stale["requests"][0]["id"], json!("r-hunt-box-1-per_2"));
}

#[test]
fn pending_requests_sort_by_deadline_with_no_deadline_last_and_paginate_totals() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    plugin_request_put(
        store,
        "r-hunt-box-1-per_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo one", ""),
        ),
        t0,
    )
    .unwrap();
    plugin_request_put(
        store,
        "r-hunt-box-1-neu_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "needs_you",
            json!({"detail": "Needs an account."}),
        ),
        t0,
    )
    .unwrap();
    let second = plugin_request_put(
        store,
        "r-hunt-box-1-que_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "question",
            json!({"questions": [{
                "header": "A", "question": "Q?", "options": [], "multiple": false, "custom": true
            }]}),
        ),
        at("2026-01-05T10:01:00Z"),
    )
    .unwrap();
    assert!(second["deadline"].as_str().unwrap() > "2026-01-05T10:30:00Z");
    let listing = list_requests(store, Some("pending"), 1, 0, t0).unwrap();
    assert_eq!(listing["count"], json!(1));
    assert_eq!(listing["total"], json!(3));
    assert_eq!(listing["requests"][0]["id"], json!("r-hunt-box-1-per_1"));
    let listing = list_requests(store, Some("pending"), 10, 1, t0).unwrap();
    assert_eq!(listing["count"], json!(2));
    assert_eq!(
        listing["requests"].as_array().unwrap()[1]["id"],
        json!("r-hunt-box-1-neu_1"),
        "no-deadline requests sort last"
    );
}

#[test]
fn unhealthy_joined_machine_still_receives_its_decisions() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    plugin_request_put(
        store,
        "r-hunt-box-1-per_1",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo one", ""),
        ),
        t0,
    )
    .unwrap();
    decide_request(
        store,
        "r-hunt-box-1-per_1",
        &json!({"decision": "approve_once"}),
        t0,
    )
    .unwrap();
    let mut unhealthy = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    unhealthy["ready"]["workspace"] = json!(false);
    let response = plugin_check_in(store, &unhealthy, t0).unwrap();
    assert_eq!(
        response["decisions"],
        json!([{"id": "r-hunt-box-1-per_1", "outcome": "approved_once"}])
    );
}

#[test]
fn excluded_machine_never_joined_gets_no_work_and_keeps_the_setting() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let machine =
        set_machine_auto_accept(store, "hunt-box-9", &json!({"excluded": true}), t0).unwrap();
    assert_eq!(machine["excluded"], json!(true));
    let machines = list_machines(store, 10, 0, t0).unwrap();
    let row = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-9"))
        .unwrap();
    assert_eq!(row["excluded"], json!(true));

    let mut body = checkin("hunt-box-9", Some(&id), vec![], vec![]);
    body["ready"]["workspace"] = json!(true);
    let response = plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    assert_eq!(response["campaign"], Value::Null);
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(response["limits"], json!([]));
    let joined: i64 = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM campaign_machine_joins WHERE machine = 'hunt-box-9'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(joined, 0, "an excluded machine never joins");

    let updated =
        set_machine_auto_accept(store, "hunt-box-9", &json!({"excluded": false}), t0).unwrap();
    assert_eq!(updated["excluded"], json!(false));
    assert_eq!(updated["auto_accept"], json!(false));
    let both = set_machine_auto_accept(
        store,
        "hunt-box-9",
        &json!({"auto_accept": true, "excluded": true}),
        t0,
    )
    .unwrap();
    assert_eq!(both["excluded"], json!(true));
    assert_eq!(both["auto_accept"], json!(true));
    assert!(matches!(
        set_machine_auto_accept(store, "hunt-box-9", &json!({}), t0),
        Err(CampaignError::Invalid(_))
    ));
    assert!(matches!(
        set_machine_auto_accept(store, "hunt-box-9", &json!({"excluded": "yes"}), t0),
        Err(CampaignError::Invalid(_))
    ));
}

#[test]
fn excluded_joined_machine_keeps_slots_gets_no_assignment_refuses_new_and_gets_stops() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({"tokens": {"limit": 1000, "mode": "force"}}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    let granted = plugin_slot_put(store, "s-1", &slot_body, t0).unwrap();
    assert_eq!(granted["granted"], json!(true));
    set_machine_auto_accept(store, "hunt-box-1", &json!({"excluded": true}), t0).unwrap();

    let t1 = t0 + chrono::Duration::seconds(10);
    let mut excluded = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    excluded["slots"] = json!(["s-1"]);
    let response = plugin_check_in(store, &excluded, t1).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("running"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["gone_slots"], json!([]));
    let expiry: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT expires_at FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(expiry, stamp(t1 + chrono::Duration::seconds(90)));

    let fresh = plugin_slot_put(
        store,
        "s-2",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"}),
        t1,
    )
    .unwrap();
    assert_eq!(fresh, json!({"granted": false, "reason": "excluded"}));
    let repeated = plugin_slot_put(store, "s-1", &slot_body, t1).unwrap();
    assert_eq!(repeated["granted"], json!(true));

    let tokens = checkin(
        "hunt-box-1",
        Some(&id),
        vec![session("ses_a1", "hunter", true, tokens(2000, 0, 0, 0, 0))],
        vec![],
    );
    let response = plugin_check_in(store, &tokens, t1 + chrono::Duration::seconds(1)).unwrap();
    assert_eq!(response["campaign"]["status"], json!("stopped"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"]["budget"], json!("tokens"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["limits"][0]["used"], json!(2000));

    stop_campaign(
        store,
        &id,
        &json!({"mode": "force"}),
        t1 + chrono::Duration::seconds(2),
    )
    .unwrap();
    let mut stopped = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    stopped["slots"] = json!(["s-1"]);
    let response = plugin_check_in(store, &stopped, t1 + chrono::Duration::seconds(3)).unwrap();
    assert_eq!(response["campaign"]["status"], json!("stopped"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"]["cause"], json!("admin"));
    assert_eq!(response["stop"]["mode"], json!("force"));
    assert_eq!(response["stop"]["interrupt"], json!(true));
    assert_eq!(response["gone_slots"], json!([]));
    let new_slot = plugin_slot_put(
        store,
        "s-3",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a3"}),
        t1 + chrono::Duration::seconds(4),
    )
    .unwrap();
    assert_eq!(
        new_slot,
        json!({"granted": false, "reason": "stopped"}),
        "stopped wins over excluded"
    );
}

#[test]
fn excluded_machine_is_never_coordinator_and_the_setting_survives_campaigns() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 5}},
                "hunt-box-2": {"subagents": {"limit": 5}},
            }),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    healthy_checkin(store, "hunt-box-2", t0);
    set_machine_auto_accept(store, "hunt-box-1", &json!({"excluded": true}), t0).unwrap();
    let created = create_campaign(store, &campaign_body(Value::Null), t0).unwrap();
    let id = created["id"].as_str().unwrap();
    let started = start_campaign(store, id, t0).unwrap();
    assert_eq!(started["coordinator_machine"], json!("hunt-box-2"));

    stop_campaign(store, id, &json!({}), t0).unwrap();
    let next = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    let next_id = next["id"].as_str().unwrap();
    assert!(matches!(
        start_campaign(store, next_id, t0),
        Err(CampaignError::Conflict(msg)) if msg.contains("excluded")
    ));
    let updated = update_campaign(store, next_id, &json!({"coordinator_machine": null})).unwrap();
    assert_eq!(updated["coordinator_machine"], Value::Null);
    let next_start = start_campaign(store, next_id, t0).unwrap();
    assert_eq!(next_start["coordinator_machine"], json!("hunt-box-2"));

    let response = plugin_check_in(
        store,
        &checkin("hunt-box-1", Some(next_id), vec![], vec![]),
        t0 + chrono::Duration::seconds(1),
    )
    .unwrap();
    assert_eq!(response["campaign"], Value::Null);
    let machines = list_machines(store, 10, 0, t0).unwrap();
    let row = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-1"))
        .unwrap();
    assert_eq!(row["excluded"], json!(true));
    assert_eq!(
        row["assignment"],
        json!({"coordinator": false, "orchestrator": false})
    );
    let fresh = plugin_slot_put(
        store,
        "s-1",
        &json!({"campaign": next_id, "machine": "hunt-box-1", "session": "ses_a1"}),
        t0 + chrono::Duration::seconds(2),
    )
    .unwrap();
    assert_eq!(fresh, json!({"granted": false, "reason": "excluded"}));
}

#[test]
fn excluded_unhealthy_machine_keeps_held_slots_and_new_slots_answer_excluded() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap()["granted"],
        json!(true)
    );
    set_machine_auto_accept(store, "hunt-box-1", &json!({"excluded": true}), t0).unwrap();

    let t1 = t0 + chrono::Duration::seconds(10);
    let mut unhealthy = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    unhealthy["ready"]["workspace"] = json!(false);
    unhealthy["slots"] = json!(["s-1"]);
    let response = plugin_check_in(store, &unhealthy, t1).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("running"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["gone_slots"], json!([]));
    let expiry: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT expires_at FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(expiry, stamp(t1 + chrono::Duration::seconds(90)));

    let repeated = plugin_slot_put(store, "s-1", &slot_body, t1).unwrap();
    assert_eq!(
        repeated,
        json!({"granted": true, "expires_at": stamp(t1 + chrono::Duration::seconds(90))})
    );
    let fresh = plugin_slot_put(
        store,
        "s-2",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"}),
        t1,
    )
    .unwrap();
    assert_eq!(
        fresh,
        json!({"granted": false, "reason": "excluded"}),
        "excluded wins over unhealthy for a new slot"
    );
}

#[test]
fn request_and_decision_fields_have_length_and_list_caps_and_tool_is_redacted() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let text_limit = super::requests::TEXT_LIMIT;
    let id_limit = super::requests::ID_LIMIT;
    let max_questions = super::requests::MAX_QUESTIONS;
    let max_options = super::requests::MAX_OPTIONS;
    let max_answers = super::requests::MAX_ANSWERS;
    let big = |n: usize| "x".repeat(n);
    let permission = |fields: Value| {
        plugin_request_put(
            store,
            "r-hunt-box-1-per_cap",
            &request_body(&id, "hunt-box-1", "ses_a1", "permission", fields),
            t0,
        )
    };
    for bad in [
        permission(permission_fields(&big(text_limit + 1), "echo hi", "")),
        plugin_request_put(
            store,
            &big(id_limit + 1),
            &request_body(
                &id,
                "hunt-box-1",
                "ses_a1",
                "permission",
                permission_fields("shell", "echo hi", ""),
            ),
            t0,
        ),
    ] {
        assert!(matches!(bad, Err(CampaignError::Invalid(_))), "{bad:?}");
    }
    for body in [
        request_body(
            &big(id_limit + 1),
            "hunt-box-1",
            "ses_a1",
            "permission",
            permission_fields("shell", "echo hi", ""),
        ),
        request_body(
            &id,
            &big(id_limit + 1),
            "ses_a1",
            "permission",
            permission_fields("shell", "echo hi", ""),
        ),
        request_body(
            &id,
            "hunt-box-1",
            &big(id_limit + 1),
            "permission",
            permission_fields("shell", "echo hi", ""),
        ),
    ] {
        let mut value = body;
        value["boot_id"] = json!("b-1");
        assert!(matches!(
            plugin_request_put(store, "r-hunt-box-1-per_cap2", &value, t0),
            Err(CampaignError::Invalid(_))
        ));
    }
    let secret = "sk-abcdefghijklmnop";
    let redacted = permission(permission_fields(
        &format!("shell {secret}"),
        "echo secret",
        "",
    ))
    .unwrap();
    assert!(!redacted.to_string().contains(secret));
    assert_eq!(redacted["target_redacted"], json!(false));

    let needs = |detail: &str, task: Option<String>| {
        let mut fields = json!({"detail": detail});
        if let Some(task) = task {
            fields["task"] = json!(task);
        }
        plugin_request_put(
            store,
            "r-hunt-box-1-neu_cap",
            &request_body(&id, "hunt-box-1", "ses_a1", "needs_you", fields),
            t0,
        )
    };
    assert!(matches!(needs("", None), Err(CampaignError::Invalid(_))));
    assert!(matches!(
        needs("   \t", None),
        Err(CampaignError::Invalid(_))
    ));
    assert!(matches!(
        needs("Needs an account.", Some(big(text_limit + 1))),
        Err(CampaignError::Invalid(_))
    ));
    assert!(needs("Needs an account.", None).is_ok());

    let question = |questions: Value| {
        plugin_request_put(
            store,
            "r-hunt-box-1-que_cap",
            &request_body(
                &id,
                "hunt-box-1",
                "ses_a1",
                "question",
                json!({"questions": questions}),
            ),
            t0,
        )
    };
    let one_question = |header: &str, text: &str, options: Value| {
        json!([{
            "header": header,
            "question": text,
            "options": options,
            "multiple": false,
            "custom": true,
        }])
    };
    for bad in [
        question(one_question(&big(text_limit + 1), "Which?", json!([]))),
        question(one_question("Account", &big(text_limit + 1), json!([]))),
        question(one_question(
            "Account",
            "Which?",
            json!([{"label": big(text_limit + 1), "description": ""}]),
        )),
        question(one_question(
            "Account",
            "Which?",
            json!([{"label": "a", "description": big(text_limit + 1)}]),
        )),
        question(json!(vec![
            json!({
                "header": "A", "question": "Q?", "options": [], "multiple": false, "custom": true
            });
            max_questions + 1
        ])),
        question(one_question(
            "Account",
            "Which?",
            json!(vec![
                json!({"label": "a", "description": ""});
                max_options + 1
            ]),
        )),
    ] {
        assert!(matches!(bad, Err(CampaignError::Invalid(_))), "{bad:?}");
    }

    let valid_question = question(one_question(
        "Account",
        "Which?",
        json!([
            {"label": "account A", "description": ""},
            {"label": "account B", "description": ""}
        ]),
    ))
    .unwrap();
    assert_eq!(valid_question["status"], json!("pending"));
    let question_request = plugin_request_put(
        store,
        "r-hunt-box-1-que_answer",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "question",
            json!({"questions": one_question(
                "Pick",
                "Which?",
                json!([{"label": "account A", "description": ""}])
            )}),
        ),
        t0,
    )
    .unwrap();
    assert_eq!(question_request["status"], json!("pending"));
    for bad in [
        json!({"decision": "answer", "answers": [vec![big(text_limit + 1)]]}),
        json!({"decision": "answer", "answers": [vec!["account A".to_string(); max_answers + 1]]}),
        json!({"decision": "answer", "answers": vec![vec!["account A".to_string()]; max_answers + 1]}),
        json!({"decision": "refuse", "message": big(text_limit + 1)}),
    ] {
        // The first question is single-select, so oversized answer lists are
        // rejected by a cap before the single-select rule matters.
        assert!(matches!(
            decide_request(store, "r-hunt-box-1-que_answer", &bad, t0),
            Err(CampaignError::Invalid(_))
        ));
    }
    let done = plugin_request_put(
        store,
        "r-hunt-box-1-neu_message",
        &request_body(
            &id,
            "hunt-box-1",
            "ses_a1",
            "needs_you",
            json!({"detail": "Needs an account."}),
        ),
        t0,
    )
    .unwrap();
    assert_eq!(done["status"], json!("pending"));
    assert!(matches!(
        decide_request(
            store,
            "r-hunt-box-1-neu_message",
            &json!({"decision": "done", "message": big(text_limit + 1)}),
            t0
        ),
        Err(CampaignError::Invalid(_))
    ));
    assert!(matches!(
        plugin_slot_put(
            store,
            &big(id_limit + 1),
            &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"}),
            t0
        ),
        Err(CampaignError::Invalid(_))
    ));
    assert!(matches!(
        plugin_request_delete(store, &big(id_limit + 1)),
        Err(CampaignError::Invalid(_))
    ));
    assert!(matches!(
        decide_request(
            store,
            &big(id_limit + 1),
            &json!({"decision": "refuse"}),
            t0
        ),
        Err(CampaignError::Invalid(_))
    ));
}

#[test]
fn check_in_campaign_and_id_lists_are_bounded() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = start_one(store, t0);
    let id_limit = super::requests::ID_LIMIT;
    let list_limit = super::requests::MAX_LIST_ITEMS;
    let big = "x".repeat(id_limit + 1);

    let response = plugin_check_in(
        store,
        &checkin("hunt-box-1", Some(&big), vec![], vec![]),
        t0,
    );
    assert!(
        matches!(response, Err(CampaignError::Invalid(_))),
        "{response:?}"
    );

    for key in ["slots", "findings", "applied"] {
        let mut body = checkin("hunt-box-1", Some(&id), vec![], vec![]);
        body[key] = json!([big.clone()]);
        let response = plugin_check_in(store, &body, t0);
        assert!(
            matches!(response, Err(CampaignError::Invalid(_))),
            "{key}: {response:?}"
        );

        let mut body = checkin("hunt-box-1", Some(&id), vec![], vec![]);
        body[key] = json!(vec!["x".to_string(); list_limit + 1]);
        let response = plugin_check_in(store, &body, t0);
        assert!(
            matches!(response, Err(CampaignError::Invalid(_))),
            "{key} list bound: {response:?}"
        );
    }

    let mut boundary = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    boundary["slots"] = json!(vec!["s".to_string(); list_limit]);
    boundary["findings"] = json!(vec![
        format!(
            "example-platform/example-program/f-{list_limit}"
        );
        list_limit
    ]);
    let response = plugin_check_in(store, &boundary, t0);
    assert!(response.is_ok(), "{response:?}");
}

#[test]
fn check_in_sessions_list_and_fields_are_bounded() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id_limit = super::requests::ID_LIMIT;
    let list_limit = super::requests::MAX_LIST_ITEMS;
    let multibyte = "é".repeat(id_limit / 2);
    assert_eq!(multibyte.len(), id_limit);
    let one = session("ses_a1", "member", false, tokens(0, 0, 0, 0, 0));

    let mut body = checkin("hunt-box-1", None, vec![one.clone(); list_limit], vec![]);
    assert!(plugin_check_in(store, &body, t0).is_ok());

    body["sessions"] = json!(vec![one.clone(); list_limit + 1]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    for key in ["parent", "role", "state"] {
        let mut ok = one.clone();
        ok[key] = json!(multibyte);
        let mut body = checkin("hunt-box-1", None, vec![ok], vec![]);
        assert!(plugin_check_in(store, &body, t0).is_ok(), "{key} boundary");

        let mut bad = one.clone();
        bad[key] = json!(format!("{multibyte}x"));
        body["sessions"] = json!([bad]);
        assert!(
            matches!(
                plugin_check_in(store, &body, t0),
                Err(CampaignError::Invalid(_))
            ),
            "{key} multibyte over limit"
        );

        let mut bad = one.clone();
        bad[key] = json!("x".repeat(id_limit + 1));
        body["sessions"] = json!([bad]);
        assert!(
            matches!(
                plugin_check_in(store, &body, t0),
                Err(CampaignError::Invalid(_))
            ),
            "{key} over limit"
        );
    }
}

#[test]
fn check_in_warnings_are_bounded() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let list_limit = super::requests::MAX_LIST_ITEMS;
    let text_limit = super::requests::TEXT_LIMIT;
    let warning = json!({"kind": "gave_up"});

    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["warnings"] = json!(vec![warning.clone(); list_limit]);
    assert!(plugin_check_in(store, &body, t0).is_ok());

    body["warnings"] = json!(vec![warning; list_limit + 1]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    let base = json!({"kind": "gave_up", "detail": ""});
    let overhead = crate::util::compact_json(&base).len();
    let filler = "x".repeat(text_limit - overhead);
    let at_limit = json!({"kind": "gave_up", "detail": filler});
    assert_eq!(crate::util::compact_json(&at_limit).len(), text_limit);
    body["warnings"] = json!([at_limit]);
    assert!(plugin_check_in(store, &body, t0).is_ok());

    let over = json!({"kind": "gave_up", "detail": format!("{filler}x")});
    body["warnings"] = json!([over]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    let multibyte_filler = format!("{}x", "é".repeat((text_limit - overhead - 1) / 2));
    let multibyte = json!({"kind": "gave_up", "detail": multibyte_filler});
    assert_eq!(crate::util::compact_json(&multibyte).len(), text_limit);
    body["warnings"] = json!([multibyte]);
    assert!(plugin_check_in(store, &body, t0).is_ok());

    let multibyte_over = json!({"kind": "gave_up", "detail": format!("{multibyte_filler}x")});
    body["warnings"] = json!([multibyte_over]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));
}

#[test]
fn check_in_version_is_bounded_and_quota_wait_until_is_ignored() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id_limit = super::requests::ID_LIMIT;
    let multibyte = "é".repeat(id_limit / 2);
    assert_eq!(multibyte.len(), id_limit);

    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["zb_version"] = json!(multibyte);
    assert!(plugin_check_in(store, &body, t0).is_ok());

    body["zb_version"] = json!(format!("{multibyte}x"));
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    body["zb_version"] = json!("x".repeat(id_limit + 1));
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    let mut unsupported = checkin("hunt-box-1", None, vec![], vec![]);
    unsupported["api"] = json!(2);
    unsupported["zb_version"] = json!(multibyte);
    assert!(matches!(
        plugin_check_in(store, &unsupported, t0),
        Err(CampaignError::UnsupportedApi(_))
    ));
    unsupported["zb_version"] = json!("x".repeat(id_limit + 1));
    assert!(matches!(
        plugin_check_in(store, &unsupported, t0),
        Err(CampaignError::Invalid(_))
    ));

    // quota_wait_until is accepted and ignored, whatever its shape or length.
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["quota_wait_until"] = json!("2026-01-05T15:00:00Z");
    assert!(plugin_check_in(store, &body, t0).is_ok());
    body["quota_wait_until"] = json!("x".repeat(id_limit + 1));
    assert!(plugin_check_in(store, &body, t0).is_ok());
    body["quota_wait_until"] = json!(12345);
    assert!(plugin_check_in(store, &body, t0).is_ok());
}

fn downgrade_to_v8(store: &Store) {
    let conn = store.open_db().unwrap();
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS events_finding_reach_insert;
         DROP TRIGGER IF EXISTS events_finding_reach_delete;
         DROP TRIGGER IF EXISTS events_finding_reach_update;
         DROP VIEW IF EXISTS event_reach;
         DROP TABLE IF EXISTS finding_reach;
         UPDATE schema_version SET version = 8;",
    )
    .unwrap();
}

fn mixed_events() -> Vec<(&'static str, String)> {
    let a = "example-platform/example-program";
    let b = "example-platform/other-program";
    let event =
        |program: &'static str, value: Value| (program, serde_json::to_string(&value).unwrap());
    vec![
        event(
            a,
            json!({"ts":"2026-01-05T10:01:00Z","event":"finding_set","actor":"tester","finding":"slug-1","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:02:00Z","event":"finding_set","actor":"tester","finding":"example-platform/example-program/slug-1","data":{"state_from":"poc","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"event":"finding_set","actor":"tester","finding":"slug-2","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:03:00Z","event":"finding_set","actor":"tester","finding":"slug-2","data":{"state_from":"poc","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:04:00Z","event":"finding_set","actor":"tester","data":{"finding":"slug-3","state_from":"provisional","state_to":"poc_verified"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T09:00:00Z","event":"finding_set","actor":"tester","finding":"slug-4","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:05:00Z","event":"finding_set","actor":"tester","finding":"slug-4","data":{"state_from":"poc","state_to":"poc_verified"}}),
        ),
        event(
            a,
            json!({"ts":"not-a-timestamp","event":"finding_set","actor":"tester","finding":"slug-5","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":123,"event":"finding_set","actor":"tester","finding":"slug-6","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:06:00Z","event":"finding_set","actor":"tester","finding":123,"data":{"finding":"slug-7","state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:07:00Z","event":"finding_set","actor":"tester","finding":"slug-8","data":{"state_from":"provisional","state_to":123}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:08:00Z","event":"other","actor":"tester","finding":"slug-9","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        (a, "not json".to_string()),
        (a, "[]".to_string()),
        (a, "null".to_string()),
        (a, "123".to_string()),
        (a, "\"finding_set\"".to_string()),
        event(
            a,
            json!({"ts":"2026-01-05T10:09:00Z","event":"finding_set","actor":"tester","finding":"slug-10","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:10:00Z","event":"finding_set","actor":"tester","finding":"slug-10","data":{"state_from":"poc","state_to":"poc_verified"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:11:00Z","event":"finding_set","actor":"tester","finding":"slug-10","data":{"state_from":"poc_verified","state_to":"poc"}}),
        ),
        event(
            b,
            json!({"ts":"2026-01-05T10:12:00Z","event":"finding_set","actor":"tester","finding":"example-platform/example-program/slug-1","data":{"state_from":"poc","state_to":"poc_verified"}}),
        ),
        event(
            b,
            json!({"ts":"2026-01-05T10:13:00Z","event":"finding_set","actor":"tester","finding":"slug-b","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            b,
            json!({"ts":"2026-01-05T10:14:00Z","event":"finding_set","actor":"tester","finding":"slug-b","data":{"state_from":"poc","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:15:00Z","event":"finding_set","actor":"tester","finding":"slug-11","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:16:00Z","event":"finding_set","actor":"tester","finding":"slug-11","data":{"state_from":"poc","state_to":"poc_verified"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:17:00Z","event":"finding_set","actor":"tester","finding":"slug-11","data":{"state_from":"poc_verified","state_to":"verified"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:18:00Z","event":"finding_set","actor":"tester","finding":"slug-12","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:19:00Z","event":"finding_set","actor":"tester","finding":"slug-12","data":{"state_from":"poc","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:20:00Z","event":"finding_set","actor":"tester","finding":"slug-12","data":{"state_from":"poc","state_to":"poc_verified"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:21:00Z","event":"finding_set","actor":"tester","finding":"slug-13","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:22:00Z","event":"finding_set","actor":"tester","finding":"slug-13","data":{"state_from":"poc","state_to":"poc_verified"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:23:00Z","event":"finding_set","actor":"tester","finding":"slug-13","data":{"state_from":"poc_verified","state_to":"verified"}}),
        ),
        event(
            "",
            json!({"ts":"2026-01-05T10:24:00Z","event":"finding_set","actor":"tester","finding":"example-platform/example-program/slug-1","data":{"state_from":"poc","state_to":"poc"}}),
        ),
        event(
            "",
            json!({"ts":"2026-01-05T10:25:00Z","event":"finding_set","actor":"tester","finding":"slug-empty","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:26:00Z","event":"finding_set","actor":"tester","finding":"","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:27:00Z","event":"finding_set","actor":"tester","finding":"weird/ref","data":{"state_from":"provisional","state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:28:00Z","event":"finding_set","actor":"tester","finding":"slug-20","data":{"state_to":"poc"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:29:00Z","event":"finding_set","actor":"tester","finding":"slug-20","data":{"state_to":"poc_verified"}}),
        ),
        event(
            a,
            json!({"ts":"2026-01-05T10:30:00Z","event":"finding_set","actor":"tester","finding":"slug-20","data":{"state_to":"verified"}}),
        ),
    ]
}

fn seed_mixed_events(store: &Store) {
    let conn = store.open_db().unwrap();
    for (program, data) in mixed_events() {
        conn.execute(
            "INSERT INTO events (program, data) VALUES (?1, ?2)",
            params![program, data],
        )
        .unwrap();
    }
}

fn old_extract_reach_rows(
    conn: &rusqlite::Connection,
) -> std::collections::BTreeMap<(String, String, String), (i64, Option<String>)> {
    let mut out = std::collections::BTreeMap::new();
    let mut stmt = conn
        .prepare("SELECT seq, program, data FROM events ORDER BY seq")
        .unwrap();
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .unwrap();
    for row in rows {
        let (seq, program, text) = row.unwrap();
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
        let ts = event.get("ts").and_then(Value::as_str).map(str::to_string);
        let key = (program, reference, state_to.to_string());
        match out.get(&key) {
            Some((existing_seq, _)) if *existing_seq <= seq => {}
            _ => {
                out.insert(key, (seq, ts));
            }
        }
    }
    out
}

fn table_reach_rows(
    conn: &rusqlite::Connection,
) -> std::collections::BTreeMap<(String, String, String), (i64, Option<String>)> {
    let mut out = std::collections::BTreeMap::new();
    let mut stmt = conn
        .prepare("SELECT program, finding, state, seq, ts FROM finding_reach")
        .unwrap();
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .unwrap();
    for row in rows {
        let (program, finding, state, seq, ts) = row.unwrap();
        out.insert((program, finding, state), (seq, ts));
    }
    out
}

fn old_load_reach_events(
    conn: &rusqlite::Connection,
    programs: &std::collections::BTreeSet<String>,
) -> (
    std::collections::BTreeMap<String, Vec<budget::ReachEvent>>,
    usize,
) {
    let mut out: std::collections::BTreeMap<String, Vec<budget::ReachEvent>> =
        std::collections::BTreeMap::new();
    let placeholders = vec!["?"; programs.len()].join(", ");
    let sql =
        format!("SELECT program, data FROM events WHERE program IN ({placeholders}) ORDER BY seq");
    let mut stmt = conn.prepare(&sql).unwrap();
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(programs.iter().map(String::as_str)),
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap();
    let mut parsed_rows = 0usize;
    for row in rows {
        let (program, text) = row.unwrap();
        parsed_rows += 1;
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
        out.entry(reference).or_default().push(budget::ReachEvent {
            state_to: state_to.to_string(),
            ts,
        });
    }
    (out, parsed_rows)
}

#[test]
fn finding_reach_matches_old_event_scan_on_mixed_history() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    seed_mixed_events(store);
    let conn = store.open_db().unwrap();
    assert_eq!(table_reach_rows(&conn), old_extract_reach_rows(&conn));
    let programs: std::collections::BTreeSet<String> = mixed_events()
        .into_iter()
        .map(|(program, _)| program.to_string())
        .collect();
    let (old_events, _) = old_load_reach_events(&conn, &programs);
    let (new_events, _) = budget::load_reach_events(&conn, &programs).unwrap();
    let started = at("2026-01-05T10:00:00Z");
    for finding in old_events.keys() {
        for counts_from in ["provisional", "poc", "poc_verified", "verified"] {
            assert_eq!(
                budget::first_reach_after(old_events.get(finding), counts_from, started),
                budget::first_reach_after(new_events.get(finding), counts_from, started),
                "{finding} {counts_from}"
            );
        }
    }
}

#[test]
fn init_migrates_v8_store_and_backfills_finding_reach() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    downgrade_to_v8(store);
    seed_mixed_events(store);
    store.bootstrap_schema().unwrap();
    let conn = store.open_db().unwrap();
    let version: i64 = conn
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, crate::store::SCHEMA_VERSION);
    assert_eq!(table_reach_rows(&conn), old_extract_reach_rows(&conn));
    let triggers: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'events_finding_reach_%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 3);
}

#[test]
fn failed_finding_reach_migration_rolls_back() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    downgrade_to_v8(store);
    seed_mixed_events(store);
    let conn = store.open_db().unwrap();
    conn.execute_batch(
        "CREATE TABLE finding_reach (
           program TEXT NOT NULL,
           finding TEXT NOT NULL,
           state TEXT NOT NULL,
           seq INTEGER NOT NULL,
           ts TEXT,
           PRIMARY KEY (program, finding, state)
         );
         CREATE TRIGGER finding_reach_abort BEFORE INSERT ON finding_reach
         BEGIN
           SELECT RAISE(ABORT, 'boom');
         END;",
    )
    .unwrap();
    drop(conn);
    let err = store.bootstrap_schema().unwrap_err();
    assert!(
        err.contains("boom") || err.contains("migration to 9"),
        "{err}"
    );
    let conn = store.open_db().unwrap();
    let version: i64 = conn
        .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 8);
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM finding_reach", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0, "a failed upgrade leaves no half-filled table");
    let view: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'view' AND name = 'event_reach'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(view, 0, "objects created by the failed upgrade roll back");
}

#[test]
fn finding_reach_triggers_follow_direct_sql_insert_update_delete() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let program = "example-platform/example-program";
    let conn = store.open_db().unwrap();
    let insert = |data: &str| {
        conn.execute(
            "INSERT INTO events (program, data) VALUES (?1, ?2)",
            params![program, data],
        )
        .unwrap();
    };
    insert(
        r#"{"ts":"2026-01-05T10:01:00Z","event":"finding_set","finding":"slug","data":{"state_to":"poc"}}"#,
    );
    insert(
        r#"{"ts":"2026-01-05T10:02:00Z","event":"finding_set","finding":"slug","data":{"state_to":"poc"}}"#,
    );
    insert(
        r#"{"ts":"2026-01-05T10:03:00Z","event":"finding_set","finding":"slug","data":{"state_to":"poc_verified"}}"#,
    );
    let rows = table_reach_rows(&conn);
    assert_eq!(
        rows.get(&(
            program.to_string(),
            format!("{program}/slug"),
            "poc".to_string()
        )),
        Some(&(1, Some("2026-01-05T10:01:00Z".to_string())))
    );
    assert_eq!(
        rows.get(&(
            program.to_string(),
            format!("{program}/slug"),
            "poc_verified".to_string()
        )),
        Some(&(3, Some("2026-01-05T10:03:00Z".to_string())))
    );
    conn.execute(
        "UPDATE events SET data = ?1 WHERE seq = 1",
        params![r#"{"ts":"2026-01-05T10:04:00Z","event":"finding_set","finding":"slug","data":{"state_to":"verified"}}"#],
    )
    .unwrap();
    let rows = table_reach_rows(&conn);
    assert_eq!(
        rows.get(&(
            program.to_string(),
            format!("{program}/slug"),
            "poc".to_string()
        )),
        Some(&(2, Some("2026-01-05T10:02:00Z".to_string())))
    );
    assert_eq!(
        rows.get(&(
            program.to_string(),
            format!("{program}/slug"),
            "verified".to_string()
        )),
        Some(&(1, Some("2026-01-05T10:04:00Z".to_string())))
    );
    conn.execute("DELETE FROM events WHERE seq = 2", [])
        .unwrap();
    let rows = table_reach_rows(&conn);
    assert!(!rows.contains_key(&(
        program.to_string(),
        format!("{program}/slug"),
        "poc".to_string()
    )));
    drop(conn);
    let mut conn = store.open_db().unwrap();
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    tx.execute(
        "INSERT INTO events (program, data) VALUES (?1, ?2)",
        params![program, r#"{"ts":"2026-01-05T10:05:00Z","event":"finding_set","finding":"rollback","data":{"state_to":"poc"}}"#],
    )
    .unwrap();
    tx.rollback().unwrap();
    let rows = table_reach_rows(&conn);
    assert!(!rows.contains_key(&(
        program.to_string(),
        format!("{program}/rollback"),
        "poc".to_string()
    )));
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE data LIKE '%rollback%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn budget_checks_read_only_finding_reach_with_large_event_history() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let program = "example-platform/example-program";
    add_program(
        store,
        "example-platform",
        "example-program",
        json!([]),
        json!([]),
    );
    set_budget(
        store,
        &settings(
            json!({
                "time_seconds": {"limit": 10000, "mode": "warn"},
                "tokens": {"limit": 1000000, "mode": "warn"},
                "findings": {"limit": 100, "mode": "soft", "counts_from": "poc_verified", "min_severity": "high"},
            }),
            json!({"hunt-box-1": {"subagents": {"limit": 5}}}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let reference = format!("{program}/finding-0");
    add_finding(
        store,
        &reference,
        finding_record(
            program,
            "finding-0",
            "provisional",
            vendor("high"),
            "app.example.com",
        ),
    );
    add_state_event(
        store,
        program,
        "2026-01-05T10:01:00Z",
        "finding-0",
        "poc_verified",
    );
    let conn = store.open_db().unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    {
        let mut stmt = tx
            .prepare("INSERT INTO events (program, data) VALUES (?1, ?2)")
            .unwrap();
        let data =
            r#"{"ts":"2026-01-05T10:01:30Z","event":"gate_check","actor":"tester","data":{}}"#;
        for _ in 0..100_000 {
            stmt.execute(params![program, data]).unwrap();
        }
    }
    tx.commit().unwrap();
    drop(conn);
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![reference.as_str()]);
    plugin_check_in(store, &body, at("2026-01-05T10:02:00Z")).unwrap();
    let empty = std::collections::BTreeSet::new();
    let evaluated =
        budget::evaluate_campaign(store, &id, at("2026-01-05T10:02:00Z"), &empty).unwrap();
    assert_eq!(evaluated.snapshot.event_rows_parsed, 2);
    assert_eq!(evaluated.snapshot.fleet_findings, vec![reference.clone()]);
    let state =
        budget::read_budget_state_db(store, &id, at("2026-01-05T10:02:00Z"), &empty).unwrap();
    assert_eq!(state.snapshot.event_rows_parsed, 2);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    let granted = plugin_slot_put(store, "s-1", &slot_body, at("2026-01-05T10:02:00Z")).unwrap();
    assert_eq!(granted["granted"], json!(true));
}

#[test]
fn stale_plan_rejects_new_finding_set_event() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let program = "example-platform/example-program";
    add_program(
        store,
        "example-platform",
        "example-program",
        json!([]),
        json!([]),
    );
    set_budget(
        store,
        &settings(
            json!({"findings": {"limit": 1, "mode": "soft", "counts_from": "poc_verified", "min_severity": "high"}}),
            json!({}),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let reference = format!("{program}/finding-0");
    add_finding(
        store,
        &reference,
        finding_record(
            program,
            "finding-0",
            "provisional",
            vendor("high"),
            "app.example.com",
        ),
    );
    let body = checkin("hunt-box-1", Some(&id), vec![], vec![reference.as_str()]);
    plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    let read_now = t0 + chrono::Duration::seconds(2);
    let empty = std::collections::BTreeSet::new();
    let state = budget::read_budget_state_db(store, &id, read_now, &empty).unwrap();
    assert!(
        state.plan.is_empty(),
        "no finding has reached poc_verified yet"
    );
    add_state_event(
        store,
        program,
        "2026-01-05T10:00:03Z",
        "finding-0",
        "poc_verified",
    );
    let mut conn = store.open_db().unwrap();
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let applied =
        budget::validate_and_apply_plan_tx(&tx, &id, &state.snapshot, read_now, &empty).unwrap();
    assert!(
        applied.is_none(),
        "a new finding_set event invalidates the snapshot"
    );
    tx.commit().unwrap();
    drop(conn);
    let evaluated = budget::evaluate_campaign(store, &id, read_now, &empty).unwrap();
    assert_eq!(evaluated.campaign.status, "stopped");
    assert_eq!(evaluated.stops.len(), 1);
    assert_eq!(evaluated.stops[0].budget, "findings");
}

#[test]
fn machine_model_fields_and_admin_model_writes() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 2}}}),
        ),
        t0,
    );
    let model_a = json!({"providerID": "example-provider", "id": "example-model-a"});
    let model_b =
        json!({"providerID": "example-provider", "id": "example-model-b", "variant": "fast"});
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["models"] = json!([model_a, model_b]);
    body["current_model"] = model_a.clone();
    plugin_check_in(store, &body, t0).unwrap();

    let machine = &list_machines(store, 10, 0, t0).unwrap()["machines"][0];
    assert_eq!(machine["model"], Value::Null);
    assert_eq!(machine["current_model"], model_a);
    assert_eq!(machine["models"], json!([model_a, model_b]));
    assert_eq!(machine["stop"], Value::Null);
    assert_eq!(machine["work_blocked"], Value::Null);
    assert!(machine.get("model_error").is_none());

    // Unknown machine answers 404 for model/resume.
    assert!(matches!(
        set_machine_auto_accept(store, "ghost", &json!({"model": model_a}), t0),
        Err(CampaignError::NotFound(_))
    ));
    assert!(matches!(
        set_machine_auto_accept(store, "ghost", &json!({"resume": true}), t0),
        Err(CampaignError::NotFound(_))
    ));
    // Unknown model answers 400.
    assert!(matches!(
        set_machine_auto_accept(
            store,
            "hunt-box-1",
            &json!({"model": {"providerID": "example-provider", "id": "nope"}}),
            t0
        ),
        Err(CampaignError::Invalid(_))
    ));
    // Empty body answers 400.
    assert!(matches!(
        set_machine_auto_accept(store, "hunt-box-1", &json!({}), t0),
        Err(CampaignError::Invalid(_))
    ));

    let chosen =
        set_machine_auto_accept(store, "hunt-box-1", &json!({"model": model_b}), t0).unwrap();
    assert_eq!(chosen["model"], model_b);
    assert_eq!(chosen["stop"], Value::Null);

    // Setting the same model does not clear a stop; a different one does.
    let mut error = checkin("hunt-box-1", None, vec![], vec![]);
    error["models"] = json!([model_a, model_b]);
    error["current_model"] = model_b.clone();
    error["model_error"] = json!({"id": "err-1", "reason": "model", "detail": "switch failed"});
    let t1 = t0 + chrono::Duration::seconds(1);
    let response = plugin_check_in(store, &error, t1).unwrap();
    assert_eq!(response["model"], model_b);
    assert_eq!(
        response["stop"],
        json!({
            "scope": "machine",
            "machine": "hunt-box-1",
            "cause": "model",
            "mode": "force",
            "since": stamp(t1),
            "interrupt": true,
        })
    );
    assert!(response["stop"].get("budget").is_none());
    let machine = &list_machines(store, 10, 0, t1).unwrap()["machines"][0];
    assert_eq!(
        machine["stop"],
        json!({
            "reason": "model",
            "since": stamp(t1),
            "detail": "switch failed",
        })
    );
    assert_eq!(machine["work_blocked"], json!("model"));

    let same = set_machine_auto_accept(
        store,
        "hunt-box-1",
        &json!({"model": model_b}),
        t0 + chrono::Duration::seconds(2),
    )
    .unwrap();
    assert_eq!(same["stop"]["reason"], json!("model"));
    let different = set_machine_auto_accept(
        store,
        "hunt-box-1",
        &json!({"model": model_a}),
        t0 + chrono::Duration::seconds(3),
    )
    .unwrap();
    assert_eq!(different["model"], model_a);
    assert_eq!(different["stop"], Value::Null);
    assert_eq!(different["work_blocked"], Value::Null);

    // A stale report with the cleared error id is ignored.
    let mut stale = checkin("hunt-box-1", None, vec![], vec![]);
    stale["models"] = json!([model_a, model_b]);
    stale["current_model"] = model_a.clone();
    stale["model_error"] = json!({"id": "err-1", "reason": "model", "detail": "switch failed"});
    let response = plugin_check_in(store, &stale, t0 + chrono::Duration::seconds(4)).unwrap();
    assert_eq!(response["stop"], Value::Null);
    let machine = &list_machines(store, 10, 0, t0 + chrono::Duration::seconds(4)).unwrap()
        ["machines"][0]
        .clone();
    assert_eq!(machine["stop"], Value::Null);

    // A new error id sets a quota stop; resume clears it and ignores the id.
    let mut quota = checkin("hunt-box-1", None, vec![], vec![]);
    quota["models"] = json!([model_a, model_b]);
    quota["current_model"] = model_a.clone();
    quota["model_error"] =
        json!({"id": "err-2", "reason": "quota", "detail": "provider quota exhausted"});
    let response = plugin_check_in(store, &quota, t0 + chrono::Duration::seconds(5)).unwrap();
    assert_eq!(response["stop"]["cause"], json!("quota"));
    let machine = &list_machines(store, 10, 0, t0 + chrono::Duration::seconds(5)).unwrap()
        ["machines"][0]
        .clone();
    assert_eq!(machine["work_blocked"], json!("quota"));
    assert_eq!(machine["stop"]["reason"], json!("quota"));

    // model_error null does not clear the stop.
    let mut cleared = checkin("hunt-box-1", None, vec![], vec![]);
    cleared["models"] = json!([model_a, model_b]);
    cleared["current_model"] = model_a.clone();
    cleared["model_error"] = Value::Null;
    let response = plugin_check_in(store, &cleared, t0 + chrono::Duration::seconds(6)).unwrap();
    assert_eq!(response["stop"]["cause"], json!("quota"));

    let resumed = set_machine_auto_accept(
        store,
        "hunt-box-1",
        &json!({"resume": true}),
        t0 + chrono::Duration::seconds(7),
    )
    .unwrap();
    assert_eq!(resumed["stop"], Value::Null);
    assert_eq!(resumed["work_blocked"], Value::Null);
    let again = set_machine_auto_accept(
        store,
        "hunt-box-1",
        &json!({"resume": true}),
        t0 + chrono::Duration::seconds(8),
    )
    .unwrap();
    assert_eq!(again["stop"], Value::Null);

    let mut stale_quota = checkin("hunt-box-1", None, vec![], vec![]);
    stale_quota["models"] = json!([model_a, model_b]);
    stale_quota["current_model"] = model_a.clone();
    stale_quota["model_error"] =
        json!({"id": "err-2", "reason": "quota", "detail": "provider quota exhausted"});
    let response = plugin_check_in(store, &stale_quota, t0 + chrono::Duration::seconds(9)).unwrap();
    assert_eq!(response["stop"], Value::Null);

    // model null clears the chosen model.
    let cleared_model = set_machine_auto_accept(
        store,
        "hunt-box-1",
        &json!({"model": null}),
        t0 + chrono::Duration::seconds(10),
    )
    .unwrap();
    assert_eq!(cleared_model["model"], Value::Null);
}

#[test]
fn machine_stop_blocks_work_slots_and_coordinator() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 2}},
                "hunt-box-2": {"subagents": {"limit": 2}},
            }),
        ),
        t0,
    );
    let id = start_one(store, t0);
    let slot_body = json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a1"});
    assert_eq!(
        plugin_slot_put(store, "s-1", &slot_body, t0).unwrap()["granted"],
        json!(true)
    );
    let expiry_before: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT expires_at FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();

    let model = json!({"providerID": "example-provider", "id": "example-model-a"});
    let mut error = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    error["models"] = json!([model]);
    error["current_model"] = model.clone();
    error["model_error"] = json!({"id": "err-1", "reason": "model", "detail": "switch failed"});
    error["slots"] = json!(["s-1"]);
    let t1 = t0 + chrono::Duration::seconds(10);
    let response = plugin_check_in(store, &error, t1).unwrap();
    assert_eq!(response["campaign"]["id"], json!(id));
    assert_eq!(response["campaign"]["status"], json!("running"));
    assert_eq!(response["campaign"]["assignment"], Value::Null);
    assert_eq!(response["stop"]["scope"], json!("machine"));
    assert_eq!(response["stop"]["cause"], json!("model"));
    assert_eq!(response["gone_slots"], json!([]));
    // Held slot is neither released nor renewed.
    let expiry_after: String = store
        .open_db()
        .unwrap()
        .query_row(
            "SELECT expires_at FROM campaign_slots WHERE slot = 's-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(expiry_after, expiry_before);
    // New and repeated slot requests are refused with stopped.
    let new_slot = plugin_slot_put(
        store,
        "s-2",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a2"}),
        t1,
    )
    .unwrap();
    assert_eq!(new_slot, json!({"granted": false, "reason": "stopped"}));
    let repeat = plugin_slot_put(store, "s-1", &slot_body, t1).unwrap();
    assert_eq!(repeat, json!({"granted": false, "reason": "stopped"}));
    // Campaign stays running.
    let detail = get_campaign(store, &id, t1).unwrap();
    assert_eq!(detail["campaign"]["status"], json!("running"));
    assert_eq!(detail["stops"], json!([]));

    // Resume restores work and slots.
    set_machine_auto_accept(store, "hunt-box-1", &json!({"resume": true}), t1).unwrap();
    let mut after = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    after["models"] = json!([model]);
    after["current_model"] = model.clone();
    let t2 = t1 + chrono::Duration::seconds(1);
    let response = plugin_check_in(store, &after, t2).unwrap();
    assert_eq!(response["stop"], Value::Null);
    assert_eq!(
        response["campaign"]["assignment"],
        json!({"coordinator": true, "orchestrator": true})
    );
    let granted = plugin_slot_put(
        store,
        "s-3",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_a3"}),
        t2,
    )
    .unwrap();
    assert_eq!(granted["granted"], json!(true));

    // Stop again, then check coordinator selection.
    let mut error2 = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    error2["models"] = json!([model]);
    error2["current_model"] = model.clone();
    error2["model_error"] =
        json!({"id": "err-2", "reason": "quota", "detail": "provider quota exhausted"});
    plugin_check_in(store, &error2, t2 + chrono::Duration::seconds(1)).unwrap();
    stop_campaign(store, &id, &json!({}), t2 + chrono::Duration::seconds(1)).unwrap();
    healthy_checkin(store, "hunt-box-2", t2 + chrono::Duration::seconds(1));
    let created = create_campaign(
        store,
        &campaign_body(Value::Null),
        t2 + chrono::Duration::seconds(1),
    )
    .unwrap();
    let started = start_campaign(
        store,
        created["id"].as_str().unwrap(),
        t2 + chrono::Duration::seconds(1),
    )
    .unwrap();
    assert_eq!(started["coordinator_machine"], json!("hunt-box-2"));
    stop_campaign(
        store,
        created["id"].as_str().unwrap(),
        &json!({}),
        t2 + chrono::Duration::seconds(1),
    )
    .unwrap();
    let named = create_campaign(
        store,
        &campaign_body(json!("hunt-box-1")),
        t2 + chrono::Duration::seconds(1),
    )
    .unwrap();
    let error = start_campaign(
        store,
        named["id"].as_str().unwrap(),
        t2 + chrono::Duration::seconds(1),
    )
    .unwrap_err();
    assert!(
        matches!(&error, CampaignError::Conflict(msg) if msg.contains("stopped")),
        "{error:?}"
    );
}

#[test]
fn machine_stop_without_campaign_and_restart_persistence() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({"hunt-box-1": {"subagents": {"limit": 2}}}),
        ),
        t0,
    );
    let model = json!({"providerID": "example-provider", "id": "example-model-a"});
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["models"] = json!([model]);
    body["current_model"] = model.clone();
    plugin_check_in(store, &body, t0).unwrap();
    set_machine_auto_accept(store, "hunt-box-1", &json!({"model": model}), t0).unwrap();
    let mut error = checkin("hunt-box-1", None, vec![], vec![]);
    error["models"] = json!([model]);
    error["current_model"] = model.clone();
    error["model_error"] =
        json!({"id": "err-1", "reason": "quota", "detail": "provider quota exhausted"});
    let t1 = t0 + chrono::Duration::seconds(1);
    let response = plugin_check_in(store, &error, t1).unwrap();
    assert_eq!(response["campaign"], Value::Null);
    assert_eq!(response["model"], model);
    assert_eq!(
        response["stop"],
        json!({
            "scope": "machine",
            "machine": "hunt-box-1",
            "cause": "quota",
            "mode": "force",
            "since": stamp(t1),
            "interrupt": true,
        })
    );

    // A fresh Store over the same directory sees the same machine state.
    let reopened = Store::new(tmp.root.clone());
    let machine =
        &list_machines(&reopened, 10, 0, t0 + chrono::Duration::seconds(2)).unwrap()["machines"][0];
    assert_eq!(machine["model"], model);
    assert_eq!(machine["current_model"], model);
    assert_eq!(machine["models"], json!([model]));
    assert_eq!(machine["stop"]["reason"], json!("quota"));
    assert_eq!(machine["stop"]["detail"], json!("provider quota exhausted"));
    assert_eq!(machine["work_blocked"], json!("quota"));

    // Auto-pick names the work gate reason when the only machine is stopped.
    let created = create_campaign(store, &campaign_body(Value::Null), t1).unwrap();
    let error = start_campaign(store, created["id"].as_str().unwrap(), t1).unwrap_err();
    assert!(
        matches!(&error, CampaignError::Conflict(msg) if msg.contains("no machine can take work: quota")),
        "{error:?}"
    );
}

#[test]
fn check_in_models_and_model_error_are_bounded() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id_limit = super::requests::ID_LIMIT;
    let text_limit = super::requests::TEXT_LIMIT;
    let model = json!({"providerID": "example-provider", "id": "example-model-a"});

    // models list max 4096.
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["models"] = Value::Array(vec![model.clone(); super::requests::MAX_LIST_ITEMS]);
    assert!(plugin_check_in(store, &body, t0).is_ok());
    body["models"] = Value::Array(vec![model.clone(); super::requests::MAX_LIST_ITEMS + 1]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    // Model ids max 1 KiB.
    let long_id = "x".repeat(id_limit + 1);
    body["models"] = json!([{"providerID": "example-provider", "id": long_id}]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));
    body["models"] = json!([{"providerID": long_id, "id": "example-model-a"}]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));
    body["models"] =
        json!([{"providerID": "example-provider", "id": "example-model-a", "variant": long_id}]);
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));
    body["models"] = json!([model]);
    body["current_model"] = json!({"providerID": "example-provider", "id": long_id});
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));

    // model_error id max 1 KiB, detail max 16 KiB, reason model or quota.
    body["current_model"] = model.clone();
    body["model_error"] = json!({"id": long_id, "reason": "model", "detail": "x"});
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));
    body["model_error"] = json!({"id": "err-1", "reason": "other", "detail": "x"});
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));
    body["model_error"] =
        json!({"id": "err-1", "reason": "model", "detail": "x".repeat(text_limit + 1)});
    assert!(matches!(
        plugin_check_in(store, &body, t0),
        Err(CampaignError::Invalid(_))
    ));
    body["model_error"] =
        json!({"id": "err-1", "reason": "model", "detail": "x".repeat(text_limit)});
    assert!(plugin_check_in(store, &body, t0).is_ok());
}

#[test]
fn model_ref_trims_ids_and_variant() {
    let parsed = ModelRef::parse(&json!({
        "providerID": "  example-provider  ",
        "id": "\texample-model-a\n",
        "variant": "  fast  "
    }))
    .unwrap();
    assert_eq!(parsed.provider_id, "example-provider");
    assert_eq!(parsed.id, "example-model-a");
    assert_eq!(parsed.variant.as_deref(), Some("fast"));
    assert_eq!(
        parsed.to_json(),
        json!({"providerID": "example-provider", "id": "example-model-a", "variant": "fast"})
    );

    let blank_variant = ModelRef::parse(&json!({
        "providerID": "example-provider",
        "id": "example-model-a",
        "variant": "   "
    }))
    .unwrap();
    assert_eq!(blank_variant.variant, None);
    assert_eq!(
        blank_variant.to_json(),
        json!({"providerID": "example-provider", "id": "example-model-a"})
    );

    for bad in [
        json!({"providerID": "   ", "id": "example-model-a"}),
        json!({"providerID": "example-provider", "id": " \t "}),
    ] {
        assert!(matches!(
            ModelRef::parse(&bad),
            Err(CampaignError::Invalid(_))
        ));
    }

    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["models"] = json!([{"providerID": " example-provider ", "id": " example-model-a "}]);
    body["current_model"] = json!({"providerID": "example-provider", "id": "example-model-a"});
    plugin_check_in(store, &body, t0).unwrap();
    let machine = &list_machines(store, 10, 0, t0).unwrap()["machines"][0];
    assert_eq!(
        machine["models"],
        json!([{"providerID": "example-provider", "id": "example-model-a"}])
    );
    assert_eq!(
        machine["current_model"],
        json!({"providerID": "example-provider", "id": "example-model-a"})
    );
}

#[test]
fn chosen_model_disappearing_from_reported_models() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let model_a = json!({"providerID": "example-provider", "id": "example-model-a"});
    let model_b = json!({"providerID": "example-provider", "id": "example-model-b"});
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["models"] = json!([model_a, model_b]);
    body["current_model"] = model_a.clone();
    plugin_check_in(store, &body, t0).unwrap();
    set_machine_auto_accept(store, "hunt-box-1", &json!({"model": model_b}), t0).unwrap();

    let mut gone = checkin("hunt-box-1", None, vec![], vec![]);
    gone["models"] = json!([model_a]);
    gone["current_model"] = model_a.clone();
    plugin_check_in(store, &gone, t0 + chrono::Duration::seconds(1)).unwrap();
    let machine =
        &list_machines(store, 10, 0, t0 + chrono::Duration::seconds(1)).unwrap()["machines"][0];
    assert_eq!(machine["model"], model_b);
    assert_eq!(machine["models"], json!([model_a]));
    assert_eq!(machine["stop"], Value::Null);
    assert!(matches!(
        set_machine_auto_accept(
            store,
            "hunt-box-1",
            &json!({"model": model_b}),
            t0 + chrono::Duration::seconds(2)
        ),
        Err(CampaignError::Invalid(_))
    ));
    let chosen = set_machine_auto_accept(
        store,
        "hunt-box-1",
        &json!({"model": model_a}),
        t0 + chrono::Duration::seconds(2),
    )
    .unwrap();
    assert_eq!(chosen["model"], model_a);
}

#[test]
fn machine_work_blocked_priority_with_stop() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    // No cap + stop -> stop reason wins over no_subagent_cap.
    let mut body = checkin("hunt-box-1", None, vec![], vec![]);
    body["model_error"] = json!({"id": "err-1", "reason": "model", "detail": "switch failed"});
    plugin_check_in(store, &body, t0).unwrap();
    let machine = &list_machines(store, 10, 0, t0).unwrap()["machines"][0];
    assert_eq!(machine["work_blocked"], json!("model"));
    // Excluded wins over stop.
    set_machine_auto_accept(store, "hunt-box-1", &json!({"excluded": true}), t0).unwrap();
    let machine = &list_machines(store, 10, 0, t0).unwrap()["machines"][0];
    assert_eq!(machine["work_blocked"], json!("excluded"));
    // Unhealthy wins over excluded and stop.
    let mut bad = checkin("hunt-box-1", None, vec![], vec![]);
    bad["ready"] = json!({"workspace": false, "model": true, "context_watch": true});
    plugin_check_in(store, &bad, t0).unwrap();
    let machine = &list_machines(store, 10, 0, t0).unwrap()["machines"][0];
    assert_eq!(machine["work_blocked"], json!("unhealthy"));
}

fn two_machine_campaign(store: &Store, t0: DateTime<Utc>) -> String {
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 5}},
                "hunt-box-2": {"subagents": {"limit": 5}},
            }),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    healthy_checkin(store, "hunt-box-2", t0);
    let created = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    start_campaign(store, &id, t0).unwrap();
    id
}

#[test]
fn coordinator_moves_after_ten_minutes_unhealthy() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let before = t0 + chrono::Duration::seconds(719);
    healthy_checkin(store, "hunt-box-2", before);
    assert_eq!(maybe_move_coordinator(store, before, t0).unwrap(), None);
    assert_eq!(
        get_campaign(store, &id, before).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-1")
    );
    let after = t0 + chrono::Duration::seconds(720);
    healthy_checkin(store, "hunt-box-2", after);
    assert_eq!(
        maybe_move_coordinator(store, after, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
    assert_eq!(
        get_campaign(store, &id, after).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-2")
    );
}

#[test]
fn coordinator_moves_after_ten_minutes_checking_in_unhealthy() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let t1 = t0 + chrono::Duration::seconds(1);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    let before = t1 + chrono::Duration::seconds(599);
    healthy_checkin(store, "hunt-box-2", before);
    assert_eq!(maybe_move_coordinator(store, before, t0).unwrap(), None);
    let after = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", after);
    assert_eq!(
        maybe_move_coordinator(store, after, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
    assert_eq!(
        get_campaign(store, &id, after).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-2")
    );
}

#[test]
fn coordinator_move_ignores_exclusion_alone_but_moves_when_unhealthy() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    set_machine_auto_accept(store, "hunt-box-1", &json!({"excluded": true}), t0).unwrap();
    let t1 = t0 + chrono::Duration::seconds(10);
    healthy_checkin(store, "hunt-box-2", t1);
    assert_eq!(maybe_move_coordinator(store, t1, t0).unwrap(), None);
    assert_eq!(
        get_campaign(store, &id, t1).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-1")
    );
    let t2 = t0 + chrono::Duration::seconds(20);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t2).unwrap();
    let after = t2 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", after);
    assert_eq!(
        maybe_move_coordinator(store, after, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
}

#[test]
fn model_or_quota_stop_alone_does_not_move_coordinator() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let model = json!({"providerID": "example-provider", "id": "example-model-a"});
    let mut error = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    error["models"] = json!([model]);
    error["current_model"] = model.clone();
    error["model_error"] = json!({"id": "err-1", "reason": "model", "detail": "switch failed"});
    let t1 = t0 + chrono::Duration::seconds(1);
    let response = plugin_check_in(store, &error, t1).unwrap();
    assert_eq!(response["stop"]["cause"], json!("model"));
    let machines = list_machines(store, 10, 0, t1).unwrap();
    let machine = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-1"))
        .unwrap();
    assert_eq!(machine["stop"]["reason"], json!("model"));
    let after = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-1", after);
    healthy_checkin(store, "hunt-box-2", after);
    assert_eq!(maybe_move_coordinator(store, after, t0).unwrap(), None);
    assert_eq!(
        get_campaign(store, &id, after).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-1")
    );

    set_machine_auto_accept(store, "hunt-box-1", &json!({"resume": true}), after).unwrap();
    let mut quota = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    quota["models"] = json!([model]);
    quota["current_model"] = model.clone();
    quota["model_error"] =
        json!({"id": "err-2", "reason": "quota", "detail": "provider quota exhausted"});
    let t2 = after + chrono::Duration::seconds(1);
    let response = plugin_check_in(store, &quota, t2).unwrap();
    assert_eq!(response["stop"]["cause"], json!("quota"));
    let machines = list_machines(store, 10, 0, t2).unwrap();
    let machine = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-1"))
        .unwrap();
    assert_eq!(machine["stop"]["reason"], json!("quota"));
    let later = t2 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-1", later);
    healthy_checkin(store, "hunt-box-2", later);
    assert_eq!(maybe_move_coordinator(store, later, t0).unwrap(), None);
    assert_eq!(
        get_campaign(store, &id, later).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-1")
    );
}

#[test]
fn coordinator_move_keeps_started_at() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let started_before = get_campaign(store, &id, t0).unwrap()["campaign"]["started_at"].clone();
    assert_eq!(started_before, json!(stamp(t0)));
    let t1 = t0 + chrono::Duration::seconds(1);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    let after = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", after);
    assert_eq!(
        maybe_move_coordinator(store, after, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
    let moved = get_campaign(store, &id, after).unwrap();
    assert_eq!(
        moved["campaign"]["coordinator_machine"],
        json!("hunt-box-2")
    );
    assert_eq!(moved["campaign"]["started_at"], started_before);
}

#[test]
fn coordinator_move_waits_for_server_uptime_after_downtime() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let restart = t0 + chrono::Duration::seconds(1200);
    let t1 = restart + chrono::Duration::seconds(1);
    healthy_checkin(store, "hunt-box-2", t1);
    assert_eq!(maybe_move_coordinator(store, t1, restart).unwrap(), None);
    let before = restart + chrono::Duration::seconds(599);
    healthy_checkin(store, "hunt-box-2", before);
    assert_eq!(
        maybe_move_coordinator(store, before, restart).unwrap(),
        None
    );
    let after = restart + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", after);
    assert_eq!(
        maybe_move_coordinator(store, after, restart).unwrap(),
        Some("hunt-box-2".to_string())
    );
    assert_eq!(
        get_campaign(store, &id, after).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-2")
    );
}

#[test]
fn core_reads_do_not_move_coordinator() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let t1 = t0 + chrono::Duration::seconds(1);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    let now = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", now);
    let _ = get_campaign(store, &id, now).unwrap();
    let _ = list_campaigns(store, 10, 0, now).unwrap();
    let _ = list_machines(store, 10, 0, now).unwrap();
    assert_eq!(
        get_campaign(store, &id, now).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-1")
    );
    assert_eq!(
        maybe_move_coordinator(store, now, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
    assert_eq!(
        get_campaign(store, &id, now).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-2")
    );
}

#[test]
fn returning_old_coordinator_gets_false_and_new_gets_true() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let coord_session = session("ses_coord", "coordinator", false, tokens(0, 0, 0, 0, 0));
    let body = checkin("hunt-box-1", Some(&id), vec![coord_session.clone()], vec![]);
    plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    let t1 = t0 + chrono::Duration::seconds(2);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![coord_session.clone()], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    let moved_at = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", moved_at);
    assert_eq!(
        maybe_move_coordinator(store, moved_at, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
    let back = moved_at + chrono::Duration::seconds(1);
    let old = plugin_check_in(
        store,
        &checkin("hunt-box-1", Some(&id), vec![coord_session], vec![]),
        back,
    )
    .unwrap();
    assert_eq!(
        old["campaign"]["assignment"],
        json!({"coordinator": false, "orchestrator": true})
    );
    let new = plugin_check_in(
        store,
        &checkin(
            "hunt-box-2",
            Some(&id),
            vec![session(
                "ses_coord2",
                "coordinator",
                false,
                tokens(0, 0, 0, 0, 0),
            )],
            vec![],
        ),
        back,
    )
    .unwrap();
    assert_eq!(
        new["campaign"]["assignment"],
        json!({"coordinator": true, "orchestrator": true})
    );
    let machines = list_machines(store, 10, 0, back).unwrap();
    let old_row = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-1"))
        .unwrap();
    assert_eq!(
        old_row["assignment"],
        json!({"coordinator": false, "orchestrator": true})
    );
    let new_row = machines["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == json!("hunt-box-2"))
        .unwrap();
    assert_eq!(
        new_row["assignment"],
        json!({"coordinator": true, "orchestrator": true})
    );
}

#[test]
fn stale_coordinator_slot_and_request_are_refused() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let coord_session = session("ses_coord", "coordinator", false, tokens(0, 0, 0, 0, 0));
    let body = checkin("hunt-box-1", Some(&id), vec![coord_session.clone()], vec![]);
    plugin_check_in(store, &body, t0 + chrono::Duration::seconds(1)).unwrap();
    let t1 = t0 + chrono::Duration::seconds(2);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![coord_session.clone()], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    let moved_at = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", moved_at);
    assert_eq!(
        maybe_move_coordinator(store, moved_at, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
    let back = moved_at + chrono::Duration::seconds(1);
    plugin_check_in(
        store,
        &checkin("hunt-box-1", Some(&id), vec![coord_session], vec![]),
        back,
    )
    .unwrap();
    let slot = plugin_slot_put(
        store,
        "s-stale",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_coord"}),
        back,
    )
    .unwrap();
    assert_eq!(slot, json!({"granted": false, "reason": "not_coordinator"}));
    let request = request_body(
        &id,
        "hunt-box-1",
        "ses_coord",
        "needs_you",
        json!({"detail": "stale"}),
    );
    match plugin_request_put_outcome(store, "r-hunt-box-1-stale", &request, back) {
        Err(CampaignError::Conflict(_)) => {}
        Err(other) => panic!("expected conflict, got {other:?}"),
        Ok(_) => panic!("expected conflict, got ok"),
    }
}

#[test]
fn coordinator_move_does_nothing_without_eligible_machine() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 5}},
                "hunt-box-2": {"subagents": {"limit": 5}},
            }),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    let created = create_campaign(store, &campaign_body(json!("hunt-box-1")), t0).unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    start_campaign(store, &id, t0).unwrap();
    let t1 = t0 + chrono::Duration::seconds(1);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    let now = t1 + chrono::Duration::seconds(600);
    assert_eq!(maybe_move_coordinator(store, now, t0).unwrap(), None);
    assert_eq!(
        get_campaign(store, &id, now).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-1")
    );
    healthy_checkin(store, "hunt-box-2", now);
    assert_eq!(
        maybe_move_coordinator(store, now, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
}

#[test]
fn coordinator_move_does_not_move_stopped_campaign() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let t1 = t0 + chrono::Duration::seconds(1);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    stop_campaign(store, &id, &json!({}), t1).unwrap();
    let now = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", now);
    assert_eq!(maybe_move_coordinator(store, now, t0).unwrap(), None);
    assert_eq!(
        get_campaign(store, &id, now).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-1")
    );
    resume_campaign(store, &id, now).unwrap();
    assert_eq!(
        maybe_move_coordinator(store, now, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
}

#[test]
fn unhealthy_since_survives_restart() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    let id = two_machine_campaign(store, t0);
    let t1 = t0 + chrono::Duration::seconds(1);
    let mut bad = checkin("hunt-box-1", Some(&id), vec![], vec![]);
    bad["ready"]["workspace"] = json!(false);
    plugin_check_in(store, &bad, t1).unwrap();
    let now = t1 + chrono::Duration::seconds(600);
    healthy_checkin(store, "hunt-box-2", now);
    let reopened = Store::new(tmp.root.clone());
    assert_eq!(
        maybe_move_coordinator(&reopened, now, t0).unwrap(),
        Some("hunt-box-2".to_string())
    );
    assert_eq!(
        get_campaign(&reopened, &id, now).unwrap()["campaign"]["coordinator_machine"],
        json!("hunt-box-2")
    );
}

#[test]
fn stale_coordinator_slot_and_request_are_refused_without_move() {
    let tmp = TempStore::new();
    let store = &tmp.store;
    let t0 = at("2026-01-05T10:00:00Z");
    set_budget(
        store,
        &settings(
            json!({}),
            json!({
                "hunt-box-1": {"subagents": {"limit": 5}},
                "hunt-box-2": {"subagents": {"limit": 5}},
            }),
        ),
        t0,
    );
    healthy_checkin(store, "hunt-box-1", t0);
    healthy_checkin(store, "hunt-box-2", t0);
    let created = create_campaign(store, &campaign_body(json!("hunt-box-2")), t0).unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    start_campaign(store, &id, t0).unwrap();
    let t1 = t0 + chrono::Duration::seconds(1);
    let body = checkin(
        "hunt-box-1",
        Some(&id),
        vec![
            session("ses_coord", "coordinator", false, tokens(0, 0, 0, 0, 0)),
            session("ses_hunter", "hunter", true, tokens(0, 0, 0, 0, 0)),
        ],
        vec![],
    );
    plugin_check_in(store, &body, t1).unwrap();
    let slot = plugin_slot_put(
        store,
        "s-stale",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_coord"}),
        t1,
    )
    .unwrap();
    assert_eq!(slot, json!({"granted": false, "reason": "not_coordinator"}));
    let hunter_slot = plugin_slot_put(
        store,
        "s-hunter",
        &json!({"campaign": id, "machine": "hunt-box-1", "session": "ses_hunter"}),
        t1,
    )
    .unwrap();
    assert_eq!(hunter_slot["granted"], json!(true));
    let request = request_body(
        &id,
        "hunt-box-1",
        "ses_coord",
        "needs_you",
        json!({"detail": "stale"}),
    );
    match plugin_request_put_outcome(store, "r-hunt-box-1-stale", &request, t1) {
        Err(CampaignError::Conflict(_)) => {}
        Err(other) => panic!("expected conflict, got {other:?}"),
        Ok(_) => panic!("expected conflict, got ok"),
    }
}
