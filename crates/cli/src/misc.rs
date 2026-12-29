use std::path::Path;
use std::path::PathBuf;

use serde_json::Map;
use serde_json::Value;

use crate::confined::read_text_within;
use crate::history::Track;
use crate::history::TRACK_KEY;
use crate::net::*;
use crate::record_files::make_record_dir;
use crate::secrets::redact;
use crate::store::*;
use crate::util::*;

pub fn default_config() -> Value {
    make_obj(vec![
        ("workspace", Value::Null),
        ("payout_gate", Value::Null),
        ("installed", Value::Null),
        ("releases", Value::Array(vec![])),
        (
            "gc",
            make_obj(vec![
                (
                    "retention_days",
                    Value::from(crate::gc::GC_DEFAULT_RETENTION_DAYS),
                ),
                ("sweep_categories", Value::Array(vec![])),
            ]),
        ),
        (
            "snapshots",
            make_obj(vec![(
                "versions",
                Value::from(crate::snapshots::DEFAULT_SNAPSHOT_VERSIONS),
            )]),
        ),
    ])
}

pub fn config_path(store: &Store) -> PathBuf {
    store.root.join("config.json")
}

pub fn load_config(store: &Store) -> Res<Value> {
    let path = config_path(store);
    let mut config = default_config();
    if !path.is_file() {
        return Ok(config);
    }
    let data = read_json(&path)?;
    if !data.is_object() {
        return zb_err(format!("{}: config must be a JSON object", path.display()));
    }
    if let Some(data_obj) = data.as_object() {
        for (k, v) in data_obj.iter() {
            config
                .as_object_mut()
                .map(|o| o.insert(k.clone(), v.clone()));
        }
    }
    Ok(config)
}

pub fn save_config(store: &Store, config: &Value) -> Res<()> {
    atomic_write(&config_path(store), &json_dumps(config))
}

pub fn config_problems(config: &Value) -> Vec<String> {
    let Some(obj) = config.as_object() else {
        return vec!["config.json: must be a JSON object".to_string()];
    };
    let mut problems = vec![];
    if let Some(w) = obj.get("workspace") {
        if !w.is_null() && !w.is_string() {
            problems.push("config.json: workspace must be a string or null".to_string());
        }
    }
    if let Some(p) = obj.get("payout_gate") {
        if !p.is_null() && !p.is_string() {
            problems.push("config.json: payout_gate must be a string or null".to_string());
        }
    }
    if let Some(installed) = obj.get("installed") {
        if !installed.is_null() {
            match installed.as_object() {
                None => {
                    problems.push("config.json: installed must be an object or null".to_string())
                }
                Some(im) => {
                    for key in ["release", "commit", "at"] {
                        let ok = im
                            .get(key)
                            .and_then(|v| v.as_str())
                            .map(|s| !s.is_empty())
                            .unwrap_or(false);
                        if !ok {
                            problems.push(format!(
                                "config.json: installed.{} must be a non-empty string",
                                key
                            ));
                        }
                    }
                    if !im.get("dirty").map(|v| v.is_boolean()).unwrap_or(false) {
                        problems.push("config.json: installed.dirty must be a boolean".to_string());
                    }
                }
            }
        }
    }
    match obj.get("releases") {
        None => {}
        Some(Value::Null) => problems.push("config.json: releases must be a list".to_string()),
        Some(Value::Array(arr)) => {
            for (index, entry) in arr.iter().enumerate() {
                let ok = entry
                    .as_object()
                    .map(|o| o.get("release").map(|v| v.is_string()).unwrap_or(false))
                    .unwrap_or(false);
                if !ok {
                    problems.push(format!(
                        "config.json: releases[{}] must be an object with a release string",
                        index
                    ));
                }
            }
        }
        Some(_) => problems.push("config.json: releases must be a list".to_string()),
    }
    if let Some(gc_value) = obj.get("gc") {
        if gc_value.is_null() {
            // absent gc is valid; defaults apply
        } else if !gc_value.is_object() {
            problems.push("config.json: gc must be an object".to_string());
        } else if let Some(gc_obj) = gc_value.as_object() {
            let mut unknown: Vec<String> = gc_obj
                .keys()
                .filter(|k| !["retention_days", "sweep_categories"].contains(&k.as_str()))
                .cloned()
                .collect();
            unknown.sort();
            if !unknown.is_empty() {
                let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
                problems.push(format!(
                    "config.json: gc has unknown key(s): {}",
                    names.join(", ")
                ));
            }
            if let Some(retention) = gc_obj.get("retention_days") {
                let ok = retention.as_i64().map(|n| n >= 0).unwrap_or(false)
                    || retention.as_u64().is_some();
                if !ok {
                    problems.push(
                        "config.json: gc.retention_days must be a non-negative integer".to_string(),
                    );
                }
            }
            if let Some(cats) = gc_obj.get("sweep_categories") {
                match cats.as_array() {
                    None => problems.push(
                        "config.json: gc.sweep_categories must be a list of category names"
                            .to_string(),
                    ),
                    Some(arr) => {
                        for entry in arr {
                            match entry.as_str() {
                                Some(name) if crate::gc::GC_CATEGORIES.contains(&name) => {}
                                Some(name) => problems.push(format!("config.json: gc.sweep_categories has unknown category: {}", name_text_str(name))),
                                None => problems.push("config.json: gc.sweep_categories must be a list of category names".to_string()),
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(snapshots_value) = obj.get("snapshots") {
        if !snapshots_value.is_null() {
            if !snapshots_value.is_object() {
                problems.push("config.json: snapshots must be an object".to_string());
            } else if let Some(snapshots_obj) = snapshots_value.as_object() {
                let mut unknown: Vec<String> = snapshots_obj
                    .keys()
                    .filter(|k| !["versions"].contains(&k.as_str()))
                    .cloned()
                    .collect();
                unknown.sort();
                if !unknown.is_empty() {
                    let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
                    problems.push(format!(
                        "config.json: snapshots has unknown key(s): {}",
                        names.join(", ")
                    ));
                }
                if let Some(versions) = snapshots_obj.get("versions") {
                    let ok = versions.as_i64().map(|n| n >= 1).unwrap_or(false);
                    if !ok {
                        problems.push(
                            "config.json: snapshots.versions must be an integer of at least 1"
                                .to_string(),
                        );
                    }
                }
            }
        }
    }
    // An absent (or null) server block is valid; serve has its own defaults.
    if let Some(server_value) = obj.get("server").filter(|value| !value.is_null()) {
        if !server_value.is_object() {
            problems.push("config.json: server must be an object".to_string());
        } else if let Some(server_obj) = server_value.as_object() {
            let mut unknown: Vec<String> = server_obj
                .keys()
                .filter(|k| {
                    !["bind", "port", "token_file", "origin", "webhook_file"].contains(&k.as_str())
                })
                .cloned()
                .collect();
            unknown.sort();
            if !unknown.is_empty() {
                let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
                problems.push(format!(
                    "config.json: server has unknown key(s): {}",
                    names.join(", ")
                ));
            }
            if let Some(bind) = server_obj.get("bind") {
                let ok = bind
                    .as_str()
                    .map(|s| s.parse::<std::net::IpAddr>().is_ok())
                    .unwrap_or(false);
                if !ok {
                    problems
                        .push("config.json: server.bind must be an IP address string".to_string());
                }
            }
            if let Some(port) = server_obj.get("port") {
                let ok = port
                    .as_i64()
                    .map(|n| (0..=65535).contains(&n))
                    .unwrap_or(false);
                if !ok {
                    problems.push(
                        "config.json: server.port must be an integer between 0 and 65535"
                            .to_string(),
                    );
                }
            }
            if let Some(token) = server_obj.get("token_file") {
                let ok = token.as_str().map(|s| !s.is_empty()).unwrap_or(false);
                if !ok {
                    problems.push(
                        "config.json: server.token_file must be a non-empty string".to_string(),
                    );
                }
            }
            if let Some(token) = server_obj.get("admin_token_file") {
                let ok = token.as_str().map(|s| !s.is_empty()).unwrap_or(false);
                if !ok {
                    problems.push(
                        "config.json: server.admin_token_file must be a non-empty string"
                            .to_string(),
                    );
                }
            }
            if let Some(origin) = server_obj.get("origin") {
                let ok = origin
                    .as_str()
                    .map(|s| zb_http::parse_origin(s).is_ok())
                    .unwrap_or(false);
                if !ok {
                    problems.push(
                        "config.json: server.origin must be an http:// or https:// origin (host[:port] with optional path prefix, no credentials, query, fragment or whitespace)"
                            .to_string(),
                    );
                }
            }
            if let Some(webhook) = server_obj.get("webhook_file") {
                let ok = webhook.as_str().map(|s| !s.is_empty()).unwrap_or(false);
                if !ok {
                    problems.push(
                        "config.json: server.webhook_file must be a non-empty string".to_string(),
                    );
                }
            }
        }
    }
    if let Err(problem) = Track::of_config(config) {
        problems.push(format!("config.json: {problem}"));
    }
    problems.extend(crate::hooks::hook_config_problems(config));
    problems
}

const CONFIG_KEYS: &[&str] = &[
    "payout_gate",
    "gc.retention_days",
    "gc.sweep_categories",
    "snapshots.versions",
    "server.bind",
    "server.port",
    "server.token_file",
    "server.admin_token_file",
    "server.origin",
    "server.webhook_file",
    TRACK_KEY,
];

fn ensure_gc_obj(config: &mut Value) -> Res<&mut Map<String, Value>> {
    let root = obj_mut(config)?;
    match root.get("gc") {
        Some(Value::Object(_)) => {}
        Some(Value::Null) | None => {
            root.insert(
                "gc".to_string(),
                make_obj(vec![
                    (
                        "retention_days",
                        Value::from(crate::gc::GC_DEFAULT_RETENTION_DAYS),
                    ),
                    ("sweep_categories", Value::Array(vec![])),
                ]),
            );
        }
        Some(_) => return zb_err("config gc must be an object"),
    }
    root.get_mut("gc")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| "config gc must be an object".to_string())
}

fn ensure_snapshots_obj(config: &mut Value) -> Res<&mut Map<String, Value>> {
    let root = obj_mut(config)?;
    match root.get("snapshots") {
        Some(Value::Object(_)) => {}
        Some(Value::Null) | None => {
            root.insert(
                "snapshots".to_string(),
                make_obj(vec![(
                    "versions",
                    Value::from(crate::snapshots::DEFAULT_SNAPSHOT_VERSIONS),
                )]),
            );
        }
        Some(_) => return zb_err("config snapshots must be an object"),
    }
    root.get_mut("snapshots")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| "config snapshots must be an object".to_string())
}

/// How many changed versions of each snapshot to keep.
pub fn snapshot_versions(store: &Store) -> Res<usize> {
    let config = load_config(store)?;
    let versions = obj_get(&config, "snapshots")
        .and_then(|v| v.get("versions"))
        .and_then(Value::as_i64)
        .unwrap_or(crate::snapshots::DEFAULT_SNAPSHOT_VERSIONS as i64);
    if versions < 1 {
        return zb_err("config snapshots.versions must be at least 1");
    }
    Ok(versions as usize)
}

fn ensure_server_obj(config: &mut Value) -> Res<&mut Map<String, Value>> {
    let root = obj_mut(config)?;
    match root.get("server") {
        Some(Value::Object(_)) => {}
        Some(Value::Null) | None => {
            root.insert("server".to_string(), Value::Object(Map::new()));
        }
        Some(_) => return zb_err("config server must be an object"),
    }
    root.get_mut("server")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| "config server must be an object".to_string())
}

fn parse_gc_categories(raw: &str) -> Res<Vec<String>> {
    let text = raw.trim();
    let names: Vec<String> = if text.is_empty() {
        vec![]
    } else if text.starts_with('[') {
        let parsed = parse_value(text);
        let Some(arr) = parsed.as_array() else {
            return zb_err(
                "gc.sweep_categories must be a comma-list or JSON list of category names",
            );
        };
        let mut out = vec![];
        for entry in arr {
            let Some(s) = entry.as_str() else {
                return zb_err("gc.sweep_categories must be a list of category names");
            };
            out.push(s.trim().to_string());
        }
        out
    } else {
        text.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let mut out: Vec<String> = vec![];
    for name in names {
        if !crate::gc::GC_CATEGORIES.contains(&name.as_str()) {
            return zb_err(format!(
                "gc.sweep_categories has unknown category: {} (known: {})",
                name_text_str(&name),
                crate::gc::GC_CATEGORIES.join(", ")
            ));
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

pub fn cmd_config(store: &Store, sub: &str, kv: Vec<String>) -> Res<i32> {
    let mut config = load_config(store)?;
    if sub == "show" {
        print_json(&config);
        return Ok(0);
    }
    for pair in &kv {
        let Some(eq) = pair.find('=') else {
            return zb_err(format!("expected key=value: {}", mask_value_str(pair)));
        };
        let key = &pair[..eq];
        if key.is_empty() {
            return zb_err(format!("expected key=value: {}", mask_value_str(pair)));
        }
        if key == "workspace" {
            return zb_err("workspace is managed by zb init and zb workspace move");
        }
        if !CONFIG_KEYS.contains(&key) {
            return zb_err(format!(
                "cannot set \'{}\'; editable keys: {}",
                name_text_str(key),
                CONFIG_KEYS.join(", ")
            ));
        }
        if key == "gc.retention_days" || key == "gc.sweep_categories" {
            let raw = &pair[eq + 1..];
            let gc_obj = ensure_gc_obj(&mut config)?;
            if key == "gc.retention_days" {
                let days: i64 = match raw.trim().parse() {
                    Ok(n) if n >= 0 => n,
                    _ => return zb_err("gc.retention_days must be a non-negative integer"),
                };
                gc_obj.insert("retention_days".to_string(), Value::from(days));
            } else {
                let cats = parse_gc_categories(raw)?;
                gc_obj.insert(
                    "sweep_categories".to_string(),
                    Value::Array(cats.into_iter().map(Value::String).collect()),
                );
            }
            continue;
        }
        if key == "snapshots.versions" {
            let raw = &pair[eq + 1..];
            let versions: i64 = match raw.trim().parse() {
                Ok(n) if n >= 1 => n,
                _ => return zb_err("snapshots.versions must be an integer of at least 1"),
            };
            ensure_snapshots_obj(&mut config)?
                .insert("versions".to_string(), Value::from(versions));
            continue;
        }
        if key == TRACK_KEY {
            let track = Track::parse(pair[eq + 1..].trim())?;
            let history = serde_json::json!({ "track": track.name() });
            obj_mut(&mut config)?.insert("history".to_string(), history);
            continue;
        }
        if key.starts_with("server.") {
            let raw = &pair[eq + 1..];
            let server_obj = ensure_server_obj(&mut config)?;
            match key {
                "server.bind" => {
                    let value = raw.trim();
                    if value.parse::<std::net::IpAddr>().is_err() {
                        return zb_err(format!(
                            "server.bind must be an IP address, got: {}",
                            mask_value_str(value)
                        ));
                    }
                    server_obj.insert("bind".to_string(), Value::String(value.to_string()));
                }
                "server.port" => {
                    let port: i64 = match raw.trim().parse() {
                        Ok(n) if (0..=65535).contains(&n) => n,
                        _ => return zb_err("server.port must be an integer between 0 and 65535"),
                    };
                    server_obj.insert("port".to_string(), Value::from(port));
                }
                "server.token_file" => {
                    let value = raw.trim();
                    if value.is_empty() {
                        return zb_err("server.token_file must not be empty");
                    }
                    server_obj.insert("token_file".to_string(), Value::String(value.to_string()));
                }
                "server.admin_token_file" => {
                    let value = raw.trim();
                    if value.is_empty() {
                        return zb_err("server.admin_token_file must not be empty");
                    }
                    server_obj.insert(
                        "admin_token_file".to_string(),
                        Value::String(value.to_string()),
                    );
                }
                "server.origin" => {
                    let value = raw.trim();
                    if value.is_empty() {
                        return zb_err("server.origin must not be empty");
                    }
                    let origin = zb_http::parse_origin(value)
                        .map_err(|e| format!("server.origin: {}", e))?;
                    server_obj.insert("origin".to_string(), Value::String(origin.normalized()));
                }
                "server.webhook_file" => {
                    let value = raw.trim();
                    if value.is_empty() {
                        return zb_err("server.webhook_file must not be empty");
                    }
                    server_obj.insert("webhook_file".to_string(), Value::String(value.to_string()));
                }
                _ => return zb_err("unknown server config key"),
            }
            continue;
        }
        let mut value = parse_value(&pair[eq + 1..]);
        if key == "payout_gate" && !value.is_null() && !value.is_string() {
            value = Value::String(python_str(&value));
        }
        obj_mut(&mut config)?.insert(key.to_string(), value);
    }
    save_config(store, &config)?;
    Ok(0)
}

pub fn record_date(value: Option<&Value>) -> Option<chrono::NaiveDate> {
    let v = value?;
    if !value_is_truthy(Some(v)) {
        return None;
    }
    let s = python_str(v);
    let first10: String = s.chars().take(10).collect();
    parse_date_strict(&first10).ok()
}

pub fn cmd_status(store: &Store, since: Option<String>, as_json: bool) -> Res<i32> {
    let config = load_config(store)?;
    let mut since_date: Option<chrono::NaiveDate> = None;
    if let Some(s) = &since {
        match parse_date_strict(s) {
            Ok(d) => since_date = Some(d),
            Err(_) => {
                return zb_err(format!(
                    "invalid --since date: {} (expected YYYY-MM-DD)",
                    mask_value_str(s)
                ))
            }
        }
    }
    let hunts: Vec<Value> = store.list_records("hunt")?;
    let findings: Vec<Value> = store.list_records("finding")?;
    let programs: Vec<Value> = store.list_records("program")?;
    let open_hunts: Vec<Value> = hunts
        .iter()
        .filter(|h| get_str(h, "state").as_deref() == Some("open"))
        .cloned()
        .collect();
    let blocked_hunts: Vec<Value> = hunts
        .iter()
        .filter(|h| get_str(h, "state").as_deref() == Some("blocked"))
        .cloned()
        .collect();
    let ineligible: Vec<Value> = programs
        .iter()
        .filter(|p| get_str(p, "state").as_deref() == Some("ineligible"))
        .cloned()
        .collect();
    let mut by_state: Vec<(String, Vec<Value>)> = vec![];
    for finding in &findings {
        let key = match obj_get(finding, "state") {
            Some(Value::String(s)) => s.clone(),
            _ => "unknown".to_string(),
        };
        if let Some((_, group)) = by_state.iter_mut().find(|(k, _)| *k == key) {
            group.push(finding.clone());
        } else {
            by_state.push((key, vec![finding.clone()]));
        }
    }
    let submitted: Vec<Value> = findings
        .iter()
        .filter(|f| match record_date(obj_get(f, "submitted")) {
            Some(when) => since_date.map(|s| when >= s).unwrap_or(true),
            None => false,
        })
        .cloned()
        .collect();
    let resolved: Vec<Value> = findings
        .iter()
        .filter(|f| match record_date(obj_get(f, "closed")) {
            Some(when) => since_date.map(|s| when >= s).unwrap_or(true),
            None => false,
        })
        .cloned()
        .collect();
    let mut attention: Vec<Value> = vec![];
    for program in &programs {
        if get_str(program, "state").as_deref() == Some("ineligible") {
            continue;
        }
        let gate = obj_get(program, "gate").cloned().unwrap_or(Value::Null);
        let checked = gate.get("checked_at").cloned().unwrap_or(Value::Null);
        let reason: Option<String> =
            if gate.get("state").and_then(|v| v.as_str()) == Some("blocked") {
                Some("gate BLOCKED".to_string())
            } else if !value_is_truthy(Some(&checked)) {
                Some("no gate check".to_string())
            } else {
                let checked_str = checked.as_str().unwrap_or("");
                match parse_ts(checked_str) {
                    Err(_) => Some("invalid gate checked_at".to_string()),
                    Ok(ts) => {
                        let age = chrono::Utc::now() - ts;
                        if age.num_seconds() > 30 * 86400 {
                            Some("gate check older than 30 days".to_string())
                        } else {
                            None
                        }
                    }
                }
            };
        if let Some(r) = reason {
            attention.push(make_obj(vec![
                (
                    "program",
                    Value::String(format!(
                        "{}/{}",
                        get_str_or_empty(program, "platform"),
                        get_str_or_empty(program, "handle")
                    )),
                ),
                ("reason", Value::String(r)),
                ("checked_at", checked),
            ]));
        }
    }
    if as_json {
        let mut by_state_map = Map::new();
        for (k, group) in &by_state {
            by_state_map.insert(k.clone(), Value::from(group.len() as u64));
        }
        let payload = make_obj(vec![
            ("store", Value::String(store.root.display().to_string())),
            (
                "workspace",
                obj_get(&config, "workspace")
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
            (
                "payout_gate",
                obj_get(&config, "payout_gate")
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
            (
                "hunts",
                make_obj(vec![
                    ("open", Value::Array(open_hunts.clone())),
                    ("blocked", Value::Array(blocked_hunts.clone())),
                ]),
            ),
            (
                "findings",
                make_obj(vec![("by_state", Value::Object(by_state_map))]),
            ),
            ("submitted", Value::Array(submitted.clone())),
            ("resolved", Value::Array(resolved.clone())),
            (
                "since",
                match &since {
                    Some(s) => Value::String(s.clone()),
                    None => Value::Null,
                },
            ),
            ("ineligible_programs", Value::from(ineligible.len() as u64)),
            (
                "programs_needing_attention",
                Value::Array(attention.clone()),
            ),
        ]);
        print_json(&payload);
        return Ok(0);
    }
    println!("store: {}", store.root.display());
    let ws_display = get_str(&config, "workspace").unwrap_or_else(|| "(none)".to_string());
    println!(
        "workspace: {}",
        if ws_display.is_empty() {
            "(none)"
        } else {
            ws_display.as_str()
        }
    );
    let pg_display = get_str(&config, "payout_gate").unwrap_or_else(|| "(none)".to_string());
    println!(
        "payout gate: {}",
        if pg_display.is_empty() {
            "(none)"
        } else {
            pg_display.as_str()
        }
    );
    println!(
        "hunts: {} open, {} blocked",
        open_hunts.len(),
        blocked_hunts.len()
    );
    for hunt in open_hunts.iter().chain(blocked_hunts.iter()) {
        println!(
            "  {}-{}  {}  {}",
            get_str_or_empty(hunt, "date"),
            get_str_or_empty(hunt, "id"),
            get_str_or_empty(hunt, "state"),
            get_str(hunt, "program").unwrap_or_default()
        );
    }
    println!("findings: {}", findings.len());
    let mut sorted_states = by_state.clone();
    sorted_states.sort_by(|a, b| a.0.cmp(&b.0));
    for (state, records) in &sorted_states {
        println!("  {}: {}", state, records.len());
    }
    let label = match &since {
        Some(s) => format!("since {}", s),
        None => "all time".to_string(),
    };
    println!(
        "submitted/resolved ({}): {} submitted, {} resolved",
        label,
        submitted.len(),
        resolved.len()
    );
    for f in &submitted {
        println!(
            "  {}/{}  submitted {}",
            get_str_or_empty(f, "program"),
            get_str_or_empty(f, "id"),
            obj_get(f, "submitted").map(python_str).unwrap_or_default()
        );
    }
    for f in &resolved {
        println!(
            "  {}/{}  resolved {}",
            get_str_or_empty(f, "program"),
            get_str_or_empty(f, "id"),
            obj_get(f, "closed").map(python_str).unwrap_or_default()
        );
    }
    println!("ineligible programs: {}", ineligible.len());
    println!("programs needing attention: {}", attention.len());
    for item in &attention {
        let checked_s = match obj_get(item, "checked_at") {
            Some(v) if value_is_truthy(Some(v)) => python_str(v),
            _ => "never".to_string(),
        };
        println!(
            "  {}: {} ({})",
            get_str_or_empty(item, "program"),
            get_str_or_empty(item, "reason"),
            checked_s
        );
    }
    Ok(0)
}

pub fn cmd_path(
    store: &Store,
    program: Option<String>,
    vendor: Option<String>,
    platform: Option<String>,
    hunt: Option<String>,
    finding: Option<String>,
    ledger: bool,
) -> Res<i32> {
    let path: PathBuf;
    let mut identity: Option<PathBuf> = None;
    if let Some(p) = &program {
        let record = store.resolve_program(p)?;
        identity = Some(record.clone());
        path = record.parent().unwrap().to_path_buf();
    } else if let Some(v) = &vendor {
        store.read_record(&store.vendor_file(v)?)?;
        path = store.db_path();
    } else if let Some(p) = &platform {
        store.read_record(&store.platform_file(p)?)?;
        path = store.db_path();
    } else if let Some(h) = &hunt {
        let (record, _) = store.load_hunt(h)?;
        identity = Some(record.clone());
        path = record.parent().unwrap().to_path_buf();
    } else if let Some(f) = &finding {
        let record = store.resolve_finding(f)?;
        identity = Some(record.clone());
        path = record;
    } else if ledger {
        path = store.db_path();
    } else {
        path = store.root.clone();
    }
    if path.exists() {
        print!("{}", resolve_path(&path).display());
        return Ok(0);
    }
    // A record is a store row first: a served or migrated store can hold it
    // while its artifact directory is absent on this host. Never print a
    // location the caller cannot map: fall back to the store-relative
    // identity path, which resolves under the caller's own store root.
    if let Some(identity) = &identity {
        if store.record_exists(identity) {
            let Ok(relative) = path.strip_prefix(&store.root) else {
                return zb_err(format!(
                    "record path is outside the store root: {}",
                    path.display()
                ));
            };
            print!("{}", relative.display());
            return Ok(0);
        }
    }
    zb_err(format!("path does not exist: {}", path.display()))
}

fn team_object(payload: &Value) -> Res<Value> {
    let Some(obj) = payload.as_object() else {
        return zb_err("expected a JSON object");
    };
    if let Some(data) = obj.get("data") {
        if data.is_object()
            && data
                .as_object()
                .map(|d| d.contains_key("team"))
                .unwrap_or(false)
        {
            let team = data.get("team").cloned().unwrap_or(Value::Null);
            if !team.is_object() || team.as_object().map(|m| m.is_empty()).unwrap_or(true) {
                return zb_err("no team object in data");
            }
            return Ok(team);
        }
        return zb_err("no team object in data");
    }
    if obj.contains_key("team") {
        let team = obj.get("team").cloned().unwrap_or(Value::Null);
        if !team.is_object() || team.as_object().map(|m| m.is_empty()).unwrap_or(true) {
            return zb_err("no team object in team");
        }
        return Ok(team);
    }
    if obj.is_empty() {
        return zb_err("empty payload");
    }
    Ok(payload.clone())
}

fn import_policy_file(store: &Store, file: &Path, platform: &str) -> Res<String> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("{}: {}", file.display(), os_error_text(&e)))?;
    let payload: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return zb_err(format!("invalid JSON: {}", e)),
    };
    let team = team_object(&payload)?;
    let handle_raw = team
        .get("handle")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            file.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        });
    let handle = check_component("handle", &handle_raw)?;
    let platform = check_component("platform", platform)?;
    let path = store.program_file(&platform, &handle)?;
    let created = !store.record_exists(&path);
    let mut record = if created {
        new_program(&platform, &handle, vec![])
    } else {
        let existing = store.read_record(&path)?;
        ensure_object(&existing, &path, "program")?;
        existing
    };
    let mut fields: Vec<(&str, Value)> = vec![];
    if let Some(submission) = team.get("submission_state") {
        if !submission.is_null() {
            let lower = submission.as_str().unwrap_or("").to_lowercase();
            let mapped = H1_STATES
                .iter()
                .find(|(k, _)| *k == lower)
                .map(|(_, v)| *v)
                .unwrap_or("unknown");
            fields.push(("state", Value::String(mapped.to_string())));
        }
    }
    if let Some(name_v) = team.get("name") {
        if value_is_truthy(Some(name_v)) {
            fields.push(("name", name_v.clone()));
        }
    }
    let payout_rows = map_h1_payout_rows(&team);
    let mapped_scopes: Option<Vec<Value>> = if team
        .get("structured_scopes")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        Some(map_scopes(team.get("structured_scopes"), &payout_rows))
    } else {
        None
    };
    let derived_offers = mapped_scopes
        .as_ref()
        .and_then(|scopes| derive_offers_bounties(scopes));
    match derived_offers {
        Some(derived) => fields.push(("offers_bounties", Value::Bool(derived))),
        None => {
            if let Some(v) = team.get("offers_bounties") {
                if !v.is_null() {
                    fields.push(("offers_bounties", v.clone()));
                }
            }
        }
    }
    for (tk, rk) in [
        ("i_must_verify_identity_to_submit", "idv_required"),
        ("formatted_bounties_paid_last_90_days", "paid_90d"),
    ] {
        if let Some(v) = team.get(tk) {
            if !v.is_null() {
                fields.push((rk, v.clone()));
            }
        }
    }
    if let Some(scopes) = mapped_scopes {
        fields.push(("scope", Value::Array(scopes)));
    }
    if team
        .get("bounty_table")
        .map(|v| !v.is_null())
        .unwrap_or(false)
    {
        let payout_fetched_at = {
            let mtime = std::fs::metadata(file)
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            let dt: chrono::DateTime<chrono::Utc> = mtime.into();
            fmt_ts(&dt)
        };
        fields.push((
            "payout",
            payout_value(
                &format!(
                    "import:{}",
                    file.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                ),
                clean_payout_rows(&payout_rows),
                &payout_fetched_at,
            ),
        ));
    }
    let mut policy_content: Option<String> = None;
    let mut policy_sha: Option<String> = None;
    if let Some(policy_text_v) = team.get("policy") {
        if let Some(policy_text) = policy_text_v.as_str() {
            if !policy_text.trim().is_empty() {
                let mtime = std::fs::metadata(file)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                let dt: chrono::DateTime<chrono::Utc> = mtime.into();
                let fetched_at = fmt_ts(&dt);
                let sha = policy_text_sha256(policy_text);
                policy_sha = Some(sha.clone());
                fields.push((
                    "policy",
                    make_obj(vec![
                        ("fetched_at", Value::String(fetched_at.clone())),
                        (
                            "source",
                            Value::String(format!(
                                "import:{}",
                                file.file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_default()
                            )),
                        ),
                        ("sha256", Value::String(sha.clone())),
                    ]),
                ));
                policy_content = Some(format!(
                    "---\nsource: import:{}\nfetched_at: {}\nsha256: {}\n---\n\n{}\n",
                    file.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    fetched_at,
                    sha,
                    policy_text
                ));
            }
        }
    }
    let mut changed: Vec<String> = vec![];
    for (key, value) in fields {
        if obj_get(&record, key) != Some(&value) {
            obj_mut(&mut record)?.insert(key.to_string(), value);
            changed.push(key.to_string());
        }
    }
    let policy_path = path.parent().unwrap().join("policy.md");
    let policy_changed = match &policy_content {
        None => false,
        Some(content) => {
            !policy_path.is_file()
                || read_text_within(path.parent().unwrap(), "policy.md").unwrap_or_default()
                    != *content
        }
    };
    if !created && changed.is_empty() && !policy_changed {
        return Ok("unchanged".to_string());
    }
    validate_record("program", &record)?;
    make_record_dir(store, path.parent().unwrap())?;
    store.write_record(&path, &record)?;
    if policy_changed {
        atomic_write(&policy_path, policy_content.as_ref().unwrap())?;
    }
    let mut sorted_changed = changed.clone();
    sorted_changed.sort();
    let mut event_data = make_obj(vec![
        (
            "source",
            Value::String(format!(
                "import:{}",
                file.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            )),
        ),
        (
            "fields",
            Value::Array(
                sorted_changed
                    .iter()
                    .map(|s| Value::String(s.clone()))
                    .collect(),
            ),
        ),
    ]);
    if policy_changed {
        if let Some(sha) = policy_sha {
            obj_mut(&mut event_data)?.insert("policy_sha256".to_string(), Value::String(sha));
        }
    }
    append_event(
        store,
        Some(&format!("{}/{}", platform, handle)),
        "import",
        Some(event_data),
        None,
    )?;
    Ok(if created {
        "created".to_string()
    } else {
        "updated".to_string()
    })
}

// H1_STATES table lives in net.rs
use crate::net::H1_STATES;

pub fn cmd_import_policies(store: &Store, dir: String, platform: String) -> Res<i32> {
    let directory = expanduser_str(&dir);
    if !directory.is_dir() {
        return zb_err(format!("not a directory: {}", directory.display()));
    }
    let mut files: Vec<PathBuf> = glob_rel(&directory, "*.json")
        .into_iter()
        .filter(|p| p.parent() == Some(directory.as_path()))
        .collect();
    files.sort();
    if files.is_empty() {
        return zb_err(format!("no *.json files in {}", directory.display()));
    }
    let mut failed = false;
    for file in &files {
        let fname = file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match import_policy_file(store, file, &platform) {
            Ok(outcome) => println!("{}: {}", fname, outcome),
            Err(msg) => {
                println!("{}: error: {}", fname, redact(&msg));
                failed = true;
            }
        }
    }
    Ok(if failed { 1 } else { 0 })
}

/// owner/repo from owner/repo, github.com/owner/repo or a GitHub URL.
fn parse_repo_ref(raw: &str) -> Res<(String, String)> {
    let s = raw.trim();
    let s = crate::github::path(s).unwrap_or(s).trim_end_matches('/');
    let s = s.strip_suffix(".git").unwrap_or(s);
    let mut parts = s.split('/');
    let owner = parts.next().unwrap_or("");
    let repo = parts.next().unwrap_or("");
    for (label, part) in [("owner", owner), ("repository", repo)] {
        // A dot segment would move the API request to another path.
        let ok = !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !ok {
            return zb_err(format!(
                "invalid {} in repository reference (expected owner/repo or a github.com URL)",
                label
            ));
        }
    }
    Ok((owner.to_string(), repo.to_string()))
}

fn rate_limit_hint(error: &str) -> &'static str {
    if error.contains("HTTP 403") || error.contains("HTTP 429") {
        " (rate limited; set GITHUB_TOKEN to raise the limit)"
    } else {
        ""
    }
}

/// Whether GitHub reports the repository `asset` names as archived; Err says
/// why that cannot be told. None when `asset` is not a GitHub repository.
pub fn github_archived(asset: &str) -> Option<Result<bool, String>> {
    let lower = asset.trim().to_lowercase();
    // An owner alone or a glob names no single repository.
    let mut parts = crate::github::path(&lower)?
        .trim_end_matches('/')
        .split('/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    if owner.contains('*') || repo.contains('*') {
        return None;
    }
    Some(match parse_repo_ref(&lower) {
        Ok((owner, repo)) => repo_archived(&owner, &repo),
        Err(_) => Err(format!("cannot read a repository from '{}'", asset)),
    })
}

fn repo_archived(owner: &str, repo: &str) -> Result<bool, String> {
    match github_repo_meta(owner, repo) {
        Ok(Some(meta)) => meta
            .get("archived")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| "GitHub's answer has no archived flag".to_string()),
        Ok(None) => {
            Err("repository not found on GitHub (deleted, renamed or not public)".to_string())
        }
        Err(e) => Err(format!("github check failed: {}{}", e, rate_limit_hint(&e))),
    }
}

/// Repository eligibility: the program's machine-readable scope
/// rows (archived / excluded_assets / submission) plus the live GitHub
/// archived flag. Exit 0 eligible, 1 ineligible, 2 unknown.
pub fn cmd_repo_check(
    store: &Store,
    program_ref: String,
    repo_arg: String,
    offline: bool,
    as_json: bool,
) -> Res<i32> {
    let (owner, repo) = parse_repo_ref(&repo_arg)?;
    let asset = format!(
        "github.com/{}/{}",
        owner.to_lowercase(),
        repo.to_lowercase()
    );
    let (path, program) = store.load_program(&program_ref)?;
    let rows: Vec<Value> = program
        .get("scope")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    // The gate's verdict, so both agree on which rows apply and why they refuse.
    let verdict = crate::scope::judge(&rows, &asset);
    let hits = &verdict.hits;
    let mut blockers: Vec<String> = vec![];
    let mut notes: Vec<String> = vec![];
    // The matcher skips archived rows, so an archived row for the repository
    // or its owner is checked separately: it still means ineligible.
    for row in crate::scope::archived_rows(&rows, &asset) {
        let blocker = format!("scope row {} is archived", crate::scope::row_name(row));
        if !blockers.contains(&blocker) {
            blockers.push(blocker);
        }
    }
    for row in &hits.deciding {
        let name = crate::scope::row_name(row);
        notes.push(format!("scope row {} matched ({})", name, hits.level));
    }
    // No row at all is `unknown`, not `ineligible`.
    if !hits.deciding.is_empty() {
        blockers.extend(verdict.reasons());
    }
    let matched_any = !hits.deciding.is_empty();
    let row_asset = hits
        .deciding
        .first()
        .and_then(|row| row.get("asset"))
        .cloned()
        .unwrap_or(Value::Null);
    let how = hits.level;
    if !matched_any {
        notes.push(format!(
            "no scope row matches {} (program scope may be product-level)",
            asset
        ));
    }
    let mut github_ok = false;
    if offline {
        notes.push("github check skipped (--offline)".to_string());
    } else {
        match github_repo_meta(&owner, &repo) {
            Ok(Some(meta)) => {
                let flag = |k: &str| meta.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
                let (archived, disabled, private) =
                    (flag("archived"), flag("disabled"), flag("private"));
                let full = meta
                    .get("full_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&asset)
                    .to_string();
                notes.push(format!(
                    "github: {} (archived={}, disabled={}, private={})",
                    full, archived, disabled, private
                ));
                if archived {
                    blockers.push("repository is archived on GitHub".to_string());
                }
                if disabled {
                    blockers.push("repository is disabled on GitHub".to_string());
                }
                if private {
                    blockers.push("repository is not public on GitHub".to_string());
                }
                github_ok = !archived && !disabled && !private;
            }
            Ok(None) => {
                blockers.push(
                    "repository not found on GitHub (deleted, renamed or not public)".to_string(),
                );
            }
            Err(e) => notes.push(format!("github check failed: {}{}", e, rate_limit_hint(&e))),
        }
    }
    let mut mentions: Vec<Value> = vec![];
    let needle = format!("{}/{}", owner.to_lowercase(), repo.to_lowercase());
    if let Ok(text) = read_text_within(path.parent().unwrap_or(Path::new(".")), "policy.md") {
        for (idx, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                let short: String = line.trim().chars().take(200).collect();
                mentions.push(make_obj(vec![
                    ("line", Value::from(idx + 1)),
                    ("text", Value::String(short)),
                ]));
                if mentions.len() == 10 {
                    break;
                }
            }
        }
    }
    if !mentions.is_empty() {
        notes.push(format!(
            "policy snapshot mentions {} on {} line(s) - read them (out-of-scope lists are prose)",
            needle,
            mentions.len()
        ));
    }
    let verdict = if !blockers.is_empty() {
        "ineligible"
    } else if matched_any && (offline || github_ok) {
        "eligible"
    } else {
        "unknown"
    };
    if as_json {
        print_json(&make_obj(vec![
            ("repo", Value::String(asset.clone())),
            ("program", Value::String(program_ref.clone())),
            ("scope_row", row_asset.clone()),
            ("matched", Value::Bool(matched_any)),
            ("match", Value::String(how.to_string())),
            ("policy_mentions", Value::Array(mentions.clone())),
            (
                "notes",
                Value::Array(notes.iter().map(|n| Value::String(n.clone())).collect()),
            ),
            (
                "blockers",
                Value::Array(blockers.iter().map(|b| Value::String(b.clone())).collect()),
            ),
            ("verdict", Value::String(verdict.to_string())),
        ]));
    } else {
        println!("{}", asset);
        println!("program: {}", program_ref);
        if matched_any {
            println!(
                "scope row: {} ({}, tested {})",
                row_asset.as_str().unwrap_or(""),
                how,
                asset
            );
        } else {
            println!("scope row: none");
        }
        for note in &notes {
            println!("note: {}", note);
        }
        for mention in &mentions {
            println!(
                "policy line {}: {}",
                mention.get("line").cloned().unwrap_or(Value::Null),
                mention.get("text").and_then(|v| v.as_str()).unwrap_or("")
            );
        }
        println!("verdict: {}", verdict.to_uppercase());
        for blocker in &blockers {
            println!("- {}", blocker);
        }
    }
    Ok(match verdict {
        "eligible" => 0,
        "ineligible" => 1,
        _ => 2,
    })
}
