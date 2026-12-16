use serde_json::{Map, Value};

use crate::secrets::refuse_secrets;
use crate::store::*;
use crate::util::*;

fn opt_str(v: &Option<String>) -> Value {
    match v {
        Some(s) => Value::String(s.clone()),
        None => Value::Null,
    }
}

pub fn cmd_platform(
    store: &Store,
    sub: &str,
    id: Option<String>,
    name: Option<String>,
    url: Option<String>,
    as_json: bool,
) -> Res<i32> {
    match sub {
        "add" => {
            let id = id.unwrap();
            let path = store.platform_file(&id)?;
            if store.record_exists(&path) {
                return zb_err(format!("platform already exists: {}", id));
            }
            let mut record = make_obj(vec![
                ("id", Value::String(id.clone())),
                ("name", Value::String(name.unwrap())),
            ]);
            if let Some(u) = url {
                obj_mut(&mut record)?.insert("url".to_string(), Value::String(u));
            }
            validate_record("platform", &record)?;
            store.write_record(&path, &record)?;
            println!("{}", store.db_path().display());
        }
        "show" => {
            let id = id.unwrap();
            let path = store.platform_file(&id)?;
            if !store.record_exists(&path) {
                return zb_err(format!("platform not found: {}", id));
            }
            print_json(&store.read_record(&path)?);
        }
        "list" => {
            let mut records: Vec<Value> = store.list_records("platform")?;
            records.sort_by(|a, b| get_str_or_empty(a, "id").cmp(&get_str_or_empty(b, "id")));
            print_records(&records, as_json, |r| {
                format!(
                    "{}\t{}",
                    get_str_or_empty(r, "id"),
                    get_str_or_empty(r, "name")
                )
            });
        }
        _ => unreachable!(),
    }
    Ok(0)
}

pub fn cmd_vendor(
    store: &Store,
    sub: &str,
    id: Option<String>,
    name: Option<String>,
    domains: Vec<String>,
    kv: Vec<String>,
    as_json: bool,
) -> Res<i32> {
    match sub {
        "add" => {
            let id = id.unwrap();
            let path = store.vendor_file(&id)?;
            if store.record_exists(&path) {
                return zb_err(format!("vendor already exists: {}", id));
            }
            let record = make_obj(vec![
                ("id", Value::String(id)),
                ("name", Value::String(name.unwrap())),
                (
                    "domains",
                    Value::Array(domains.iter().map(|d| Value::String(d.clone())).collect()),
                ),
                ("programs", Value::Array(vec![])),
            ]);
            validate_record("vendor", &record)?;
            store.write_record(&path, &record)?;
            println!("{}", store.db_path().display());
        }
        "show" => {
            let id = id.unwrap();
            let path = store.vendor_file(&id)?;
            if !store.record_exists(&path) {
                return zb_err(format!("vendor not found: {}", id));
            }
            print_json(&store.read_record(&path)?);
        }
        "set" => {
            let id = id.unwrap();
            let path = store.vendor_file(&id)?;
            if !store.record_exists(&path) {
                return zb_err(format!("vendor not found: {}", id));
            }
            let mut record = store.read_record(&path)?;
            ensure_object(&record, &path, "vendor")?;
            let assignments = parse_assignments(&kv)?;
            if assignments
                .as_object()
                .map(|m| m.contains_key("id"))
                .unwrap_or(false)
            {
                return zb_err("cannot change vendor \'id\'; create a new vendor instead");
            }
            apply_assignments(&mut record, &assignments)?;
            validate_record("vendor", &record)?;
            store.write_record(&path, &record)?;
        }
        "list" => {
            let mut records: Vec<Value> = store.list_records("vendor")?;
            records.sort_by(|a, b| get_str_or_empty(a, "id").cmp(&get_str_or_empty(b, "id")));
            print_records(&records, as_json, |r| {
                let domains = r
                    .get("domains")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                format!(
                    "{}\t{}\t{}",
                    get_str_or_empty(r, "id"),
                    get_str_or_empty(r, "name"),
                    domains
                )
            });
        }
        _ => unreachable!(),
    }
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_program(
    store: &Store,
    sub: &str,
    reference: Option<String>,
    name: Option<String>,
    vendor: Option<String>,
    url: Option<String>,
    policy_url: Option<String>,
    state: Option<String>,
    kv: Vec<String>,
    reason: Option<String>,
    platform_filter: Option<String>,
    state_filter: Option<String>,
    as_json: bool,
) -> Res<i32> {
    match sub {
        "add" => {
            let reference = reference.unwrap();
            let (platform, handle) = split_program_ref(&reference)?;
            let path = store.program_file(&platform, &handle)?;
            if store.record_exists(&path) {
                return zb_err(format!("program already exists: {}/{}", platform, handle));
            }
            let mut fields: Vec<(&str, Value)> = vec![(
                "state",
                Value::String(state.unwrap_or_else(|| "unknown".to_string())),
            )];
            if let Some(v) = &name {
                fields.push(("name", Value::String(v.clone())));
            }
            if let Some(v) = &vendor {
                fields.push(("vendor", Value::String(v.clone())));
            }
            if let Some(v) = &url {
                fields.push(("url", Value::String(v.clone())));
            }
            if let Some(v) = &policy_url {
                fields.push(("policy_url", Value::String(v.clone())));
            }
            let record = new_program(&platform, &handle, fields);
            validate_record("program", &record)?;
            std::fs::create_dir_all(store.program_dir(&platform, &handle)?)
                .map_err(|e| os_error_text(&e))?;
            store.write_record(&path, &record)?;
            println!("{}", path.display());
        }
        "show" => {
            let (_, record) = store.load_program(&reference.unwrap())?;
            print_json(&record);
        }
        "set" => {
            let (path, mut record) = store.load_program(&reference.unwrap())?;
            let assignments = parse_assignments(&kv)?;
            for key in ["platform", "handle"] {
                if assignments
                    .as_object()
                    .map(|m| m.contains_key(key))
                    .unwrap_or(false)
                {
                    return zb_err(format!(
                        "cannot change program \'{}\'; create a new program instead",
                        key
                    ));
                }
            }
            let old_state = obj_get(&record, "state").cloned().unwrap_or(Value::Null);
            apply_assignments(&mut record, &assignments)?;
            validate_record("program", &record)?;
            let new_state = obj_get(&record, "state").cloned().unwrap_or(Value::Null);
            let reason_trimmed: Option<String> = reason.as_ref().map(|r| r.trim().to_string());
            if reason.is_some()
                && reason_trimmed
                    .as_ref()
                    .map(|r| r.is_empty())
                    .unwrap_or(false)
            {
                return zb_err("--reason must not be empty");
            }
            let new_state_str = new_state.as_str().unwrap_or("").to_string();
            if new_state_str == "ineligible"
                && reason.is_none()
                && old_state.as_str() != Some("ineligible")
            {
                return zb_err("state=ineligible requires --reason TEXT");
            }
            let mut data_map = Map::new();
            data_map.insert("fields".to_string(), assignments.clone());
            if new_state != old_state {
                data_map.insert("state_from".to_string(), old_state.clone());
                data_map.insert("state_to".to_string(), new_state.clone());
            }
            if let Some(r) = &reason_trimmed {
                data_map.insert("reason".to_string(), Value::String(r.clone()));
            }
            refuse_secrets(&Value::Object(data_map.clone()))?;
            store.write_record(&path, &record)?;
            let prog_ref = format!(
                "{}/{}",
                get_str_or_empty(&record, "platform"),
                get_str_or_empty(&record, "handle")
            );
            append_event(
                store,
                Some(&prog_ref),
                "program_set",
                Some(Value::Object(data_map)),
                None,
            )?;
            if new_state_str == "ineligible" {
                if let Some(r) = &reason_trimmed {
                    append_event(
                        store,
                        Some(&prog_ref),
                        "ruled_out",
                        Some(make_obj(vec![("reason", Value::String(r.clone()))])),
                        None,
                    )?;
                }
            }
        }
        "list" => {
            let mut records: Vec<Value> = store.list_records("program")?;
            if let Some(pf) = &platform_filter {
                records.retain(|r| {
                    obj_get(r, "platform").and_then(|v| v.as_str()) == Some(pf.as_str())
                });
            }
            if let Some(sf) = &state_filter {
                records
                    .retain(|r| obj_get(r, "state").and_then(|v| v.as_str()) == Some(sf.as_str()));
            }
            print_records(&records, as_json, |r| {
                format!(
                    "{}/{}\t{}\t{}\t{}",
                    get_str_or_empty(r, "platform"),
                    get_str_or_empty(r, "handle"),
                    get_str_or_empty(r, "state"),
                    get_str(r, "name").unwrap_or_default(),
                    get_str(r, "vendor").unwrap_or_default()
                )
            });
        }
        _ => unreachable!(),
    }
    Ok(0)
}

pub fn program_ref_matches(record_ref: Option<&Value>, wanted: &str) -> bool {
    let Some(Value::String(s)) = record_ref else {
        return false;
    };
    if s.is_empty() {
        return false;
    }
    if wanted.contains('/') {
        return s == wanted;
    }
    s.rsplit('/').next() == Some(wanted)
}

pub fn link_finding(store: &Store, hunt_ref: &str, finding_ref: &str, strict: bool) -> Res<bool> {
    let (hunt_path, mut hunt) = store.load_hunt(hunt_ref)?;
    let (finding_path, mut finding) = store.load_finding(finding_ref)?;
    if strict && obj_get(&hunt, "program") != obj_get(&finding, "program") {
        let hp = obj_get(&hunt, "program").cloned().unwrap_or(Value::Null);
        let fp = obj_get(&finding, "program").cloned().unwrap_or(Value::Null);
        return zb_err(format!(
            "hunt {} belongs to program {}, finding belongs to {}; refusing cross-program link",
            name_text_str(hunt_ref),
            name_text(&hp),
            name_text(&fp)
        ));
    }
    let full_ref = format!(
        "{}/{}",
        get_str_or_empty(&finding, "program"),
        get_str_or_empty(&finding, "id")
    );
    let hunt_name = hunt_path
        .parent()
        .and_then(|d| d.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut changed = false;
    {
        let findings = obj_mut(&mut hunt)?
            .entry("findings".to_string())
            .or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(a) = findings {
            if !a.iter().any(|x| x.as_str() == Some(full_ref.as_str())) {
                a.push(Value::String(full_ref.clone()));
                validate_record("hunt", &hunt)?;
                store.write_record(&hunt_path, &hunt)?;
                changed = true;
            }
        }
    }
    let previous = get_str(&finding, "hunt");
    if let Some(prev) = &previous {
        if *prev != hunt_name {
            if let Ok((previous_path, mut previous_hunt)) = store.load_hunt(prev) {
                let has = previous_hunt
                    .get("findings")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().any(|x| x.as_str() == Some(full_ref.as_str())))
                    .unwrap_or(false);
                if has {
                    if let Some(Value::Array(a)) = previous_hunt.get_mut("findings") {
                        a.retain(|x| x.as_str() != Some(full_ref.as_str()));
                    }
                    store.write_record(&previous_path, &previous_hunt)?;
                    changed = true;
                }
            }
        }
    }
    let mut stamped = false;
    let finding_asset_empty = !value_is_truthy(obj_get(&finding, "asset"));
    if finding_asset_empty {
        if let Some(ha) = get_str(&hunt, "asset") {
            if !ha.is_empty() {
                if obj_get(&finding, "program") == obj_get(&hunt, "program") {
                    obj_mut(&mut finding)?.insert("asset".to_string(), Value::String(ha));
                    stamped = true;
                } else {
                    eprintln!("zb: warning: not stamping asset on {}: hunt program differs from finding program", full_ref);
                }
            }
        }
    }
    if previous.as_deref() != Some(hunt_name.as_str()) {
        obj_mut(&mut finding)?.insert("hunt".to_string(), Value::String(hunt_name.clone()));
        validate_record("finding", &finding)?;
        store.write_record(&finding_path, &finding)?;
        changed = true;
    } else if stamped {
        validate_record("finding", &finding)?;
        store.write_record(&finding_path, &finding)?;
        changed = true;
    }
    if changed {
        let prog = get_str(&hunt, "program").or_else(|| get_str(&finding, "program"));
        append_event(
            store,
            prog.as_deref(),
            "hunt_link",
            Some(make_obj(vec![
                ("hunt", Value::String(hunt_name.clone())),
                ("finding", Value::String(full_ref.clone())),
            ])),
            Some(&get_str_or_empty(&finding, "id")),
        )?;
    }
    Ok(changed)
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_hunt(
    store: &Store,
    sub: &str,
    slug_or_ref: Option<String>,
    program: Option<String>,
    date: Option<String>,
    batch: Option<String>,
    asset: Option<String>,
    pin: Option<String>,
    state: Option<String>,
    kv: Vec<String>,
    link_hunt: Option<String>,
    link_finding_ref: Option<String>,
    state_filter: Option<String>,
    program_filter: Option<String>,
    batch_filter: Option<String>,
    as_json: bool,
) -> Res<i32> {
    match sub {
        "add" => {
            let raw_slug = slug_or_ref.unwrap();
            let stripped = hunt_slug_of(&raw_slug).unwrap_or_else(|| raw_slug.clone());
            let slug = check_component("hunt", &stripped).map_err(|_| {
                format!(
                    "invalid hunt: {} (allowed: letters, digits, '.', '_', '-')",
                    name_text_str(&raw_slug)
                )
            })?;
            let hunt_date = date.unwrap_or_else(utc_today);
            if !is_valid_date(&hunt_date) {
                return zb_err(format!(
                    "invalid --date: {} (expected YYYY-MM-DD)",
                    mask_value_str(&hunt_date)
                ));
            }
            let directory = store
                .root
                .join("hunts")
                .join(format!("{}-{}", hunt_date, slug));
            let path = directory.join("hunt.json");
            if store.record_exists(&path) {
                let nm = directory
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                return zb_err(format!("hunt already exists: {}", nm));
            }
            let program_path = store.resolve_program(&program.unwrap())?;
            let platform = program_path
                .parent()
                .and_then(|d| d.parent())
                .and_then(|d| d.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let handle = program_path
                .parent()
                .and_then(|d| d.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let hunt_state = state.unwrap_or_else(|| "open".to_string());
            let hunt_closed = if is_terminal_hunt_state(&hunt_state) {
                Value::String(utc_today())
            } else {
                Value::Null
            };
            let record = make_obj(vec![
                ("id", Value::String(slug)),
                ("date", Value::String(hunt_date)),
                ("program", Value::String(format!("{}/{}", platform, handle))),
                ("asset", opt_str(&asset)),
                ("pin", opt_str(&pin)),
                ("state", Value::String(hunt_state)),
                ("batch", opt_str(&batch)),
                ("started", Value::String(utc_now())),
                ("closed", hunt_closed),
                ("findings", Value::Array(vec![])),
                ("summary", Value::Null),
            ]);
            validate_record("hunt", &record)?;
            std::fs::create_dir_all(&directory).map_err(|e| os_error_text(&e))?;
            store.write_record(&path, &record)?;
            println!("{}", directory.display());
        }
        "show" => {
            let (_, record) = store.load_hunt(&slug_or_ref.unwrap())?;
            print_json(&record);
        }
        "set" => {
            let (path, mut record) = store.load_hunt(&slug_or_ref.unwrap())?;
            let assignments = parse_assignments(&kv)?;
            for key in ["id", "date"] {
                if assignments
                    .as_object()
                    .map(|m| m.contains_key(key))
                    .unwrap_or(false)
                {
                    return zb_err(format!(
                        "cannot change hunt \'{}\'; create a new hunt instead",
                        key
                    ));
                }
            }
            if let Some(v) = assignments.as_object().and_then(|m| m.get("asset")) {
                if !value_is_truthy(Some(v)) {
                    return zb_err(
                        "cannot clear hunt \'asset\'; it is the hunt\'s tested-asset identity",
                    );
                }
            }
            let old_state = obj_get(&record, "state").cloned().unwrap_or(Value::Null);
            let old_state_str = old_state.as_str().map(|s| s.to_string());
            apply_assignments(&mut record, &assignments)?;
            apply_terminal_stamp(
                &mut record,
                "hunt",
                old_state_str.as_deref(),
                assignments
                    .as_object()
                    .map(|m| m.contains_key("closed"))
                    .unwrap_or(false),
            )?;
            validate_record("hunt", &record)?;
            store.write_record(&path, &record)?;
            if value_is_truthy(assignments.as_object().and_then(|m| m.get("asset"))) {
                let hunt_name = path
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let refs: Vec<String> = record
                    .get("findings")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                for finding_ref in refs {
                    let (finding_path, mut finding) = match store.load_finding(&finding_ref) {
                        Ok(v) => v,
                        Err(_) => {
                            eprintln!("zb: warning: hunt asset not backfilled to {}: finding not found (dangling hunt.findings ref)", name_text_str(&finding_ref));
                            continue;
                        }
                    };
                    if value_is_truthy(obj_get(&finding, "asset")) {
                        continue;
                    }
                    let wrong = obj_get(&finding, "program") != obj_get(&record, "program")
                        || get_str(&finding, "hunt").as_deref() != Some(hunt_name.as_str());
                    if wrong {
                        eprintln!("zb: warning: hunt asset not backfilled to {}: finding program/hunt linkage does not match this hunt", name_text_str(&finding_ref));
                        continue;
                    }
                    let asset_v = obj_get(&record, "asset").cloned().unwrap_or(Value::Null);
                    obj_mut(&mut finding)?.insert("asset".to_string(), asset_v);
                    validate_record("finding", &finding)?;
                    store.write_record(&finding_path, &finding)?;
                }
            }
            let hunt_name = path
                .parent()
                .and_then(|d| d.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut data = make_obj(vec![
                ("hunt", Value::String(hunt_name)),
                ("fields", assignments.clone()),
            ]);
            let cur_state = obj_get(&record, "state").cloned().unwrap_or(Value::Null);
            if cur_state != old_state {
                let m = obj_mut(&mut data)?;
                m.insert("state_from".to_string(), old_state.clone());
                m.insert("state_to".to_string(), cur_state);
            }
            append_event(
                store,
                get_str(&record, "program").as_deref(),
                "hunt_set",
                Some(data),
                None,
            )?;
        }
        "link" => {
            link_finding(store, &link_hunt.unwrap(), &link_finding_ref.unwrap(), true)?;
        }
        "list" => {
            let mut records: Vec<Value> = store.list_records("hunt")?;
            if let Some(sf) = &state_filter {
                records
                    .retain(|r| obj_get(r, "state").and_then(|v| v.as_str()) == Some(sf.as_str()));
            }
            if let Some(pf) = &program_filter {
                records.retain(|r| program_ref_matches(obj_get(r, "program"), pf));
            }
            if let Some(bf) = &batch_filter {
                records
                    .retain(|r| obj_get(r, "batch").and_then(|v| v.as_str()) == Some(bf.as_str()));
            }
            print_records(&records, as_json, |r| {
                format!(
                    "{}-{}\t{}\t{}\t{}",
                    get_str_or_empty(r, "date"),
                    get_str_or_empty(r, "id"),
                    get_str_or_empty(r, "state"),
                    get_str(r, "program").unwrap_or_default(),
                    get_str(r, "batch").unwrap_or_default()
                )
            });
        }
        _ => unreachable!(),
    }
    Ok(0)
}

/// `zb agent status`: upsert the caller's presence row. `last_seen` is
/// stamped here; the store keeps `first_seen` and merges over the previous
/// row, so a report only updates the fields it carries. `--machine` defaults
/// to this host's name only when the agent has no stored machine yet: a
/// report from a remote harness must name its machine instead of inheriting
/// the zb process host.
pub fn cmd_agent_status(
    store: &Store,
    agent: String,
    machine: Option<String>,
    session: Option<String>,
    project: Option<String>,
    lanes: Vec<String>,
    state: Option<String>,
    as_json: bool,
) -> Res<i32> {
    let mut fields: Vec<(&str, Value)> = vec![
        ("agent", Value::String(agent.clone())),
        ("last_seen", Value::String(utc_now())),
    ];
    let machine = match machine {
        Some(machine) => Some(machine),
        None => {
            let stored = store.presence_get(&agent)?;
            match stored.as_ref().and_then(|row| get_str(row, "machine")) {
                Some(_) => None,
                None => Some(hostname()),
            }
        }
    };
    if let Some(machine) = machine {
        fields.push(("machine", Value::String(machine)));
    }
    if let Some(session) = session {
        fields.push(("session", Value::String(session)));
    }
    if let Some(project) = project {
        fields.push(("project", Value::String(project)));
    }
    if !lanes.is_empty() {
        fields.push((
            "lanes",
            Value::Array(lanes.into_iter().map(Value::String).collect()),
        ));
    }
    if let Some(state) = state {
        fields.push(("state", Value::String(state)));
    }
    let stored = store.presence_upsert(&make_obj(fields))?;
    if as_json {
        print_json(&stored);
    } else {
        let lanes = stored
            .get("lanes")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        let state = get_str(&stored, "state").unwrap_or_else(|| "idle".to_string());
        let line = [
            get_str_or_empty(&stored, "agent"),
            state,
            get_str_or_empty(&stored, "machine"),
            lanes,
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("	");
        println!("{}", line);
    }
    Ok(0)
}

pub struct AgentEventsOpts {
    pub agent: String,
    pub cursor: Option<i64>,
    pub ack: Option<i64>,
    pub limit: Option<i64>,
    pub as_json: bool,
}

/// `zb agent events`: poll the addressed event channel for one agent. Every
/// call also runs the claim-expiry producer (lane::enqueue_claim_expiry_events),
/// so the poller doubles as the server-side scanner and a restart loses
/// nothing. `--ack N` acknowledges events up to seq N before the poll.
pub fn cmd_agent_events(store: &Store, opts: AgentEventsOpts) -> Res<i32> {
    let agent = opts.agent.trim().to_string();
    if agent.is_empty() {
        return zb_err("agent events: --agent must not be empty");
    }
    if let Some(ack) = opts.ack {
        store.agent_events_ack(&agent, ack)?;
    }
    crate::lane::enqueue_claim_expiry_events(store)?;
    let limit = opts
        .limit
        .unwrap_or(AGENT_EVENTS_DEFAULT_LIMIT);
    let page = store.agent_events_poll(&agent, opts.cursor, limit)?;
    if opts.as_json {
        print_json(&page);
        return Ok(0);
    }
    for event in page["events"].as_array().into_iter().flatten() {
        println!(
            "{}	{}	{}	{}",
            event["seq"], event["kind"], event["created_at"], event["payload"]
        );
    }
    Ok(0)
}
