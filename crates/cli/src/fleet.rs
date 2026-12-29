use serde_json::json;
use serde_json::Map;
use serde_json::Value;
use zb_core::campaigns;
use zb_core::campaigns::CampaignResult;
use zb_core::store::Store;
use zb_core::util::print_json;

use crate::util::Res;

fn finish(result: CampaignResult<Value>) -> Res<i32> {
    match result {
        Ok(value) => {
            print_json(&value);
            Ok(0)
        }
        Err(error) => Err(error.to_string()),
    }
}

fn json_arg(text: &str, label: &str) -> Res<Value> {
    serde_json::from_str(text).map_err(|e| format!("{label} must be valid JSON: {e}"))
}

fn bool_arg(text: &str, label: &str) -> Res<bool> {
    match text.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(format!("{label} must be true or false, got: {other}")),
    }
}

fn page(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (
        limit.unwrap_or(500).clamp(1, 5000),
        offset.unwrap_or(0).max(0),
    )
}

pub fn cmd_list_machines(store: &Store, limit: Option<i64>, offset: Option<i64>) -> Res<i32> {
    let (limit, offset) = page(limit, offset);
    finish(campaigns::list_machines(
        store,
        limit,
        offset,
        campaigns::utc_now(),
    ))
}

pub fn cmd_update_machine(
    store: &Store,
    name: String,
    model: Option<String>,
    auto_accept: Option<String>,
    excluded: Option<String>,
    resume: Option<String>,
) -> Res<i32> {
    let mut body = Map::new();
    if let Some(model) = model {
        body.insert("model".to_string(), json_arg(&model, "model")?);
    }
    if let Some(value) = auto_accept {
        body.insert(
            "auto_accept".to_string(),
            json!(bool_arg(&value, "auto_accept")?),
        );
    }
    if let Some(value) = excluded {
        body.insert("excluded".to_string(), json!(bool_arg(&value, "excluded")?));
    }
    if let Some(value) = resume {
        body.insert("resume".to_string(), json!(bool_arg(&value, "resume")?));
    }
    finish(campaigns::set_machine_auto_accept(
        store,
        &name,
        &Value::Object(body),
        campaigns::utc_now(),
    ))
}

pub fn cmd_get_budgets(store: &Store) -> Res<i32> {
    finish(campaigns::get_budgets(store))
}

pub fn cmd_set_budgets(store: &Store, budgets: String) -> Res<i32> {
    let body = json_arg(&budgets, "budgets")?;
    finish(campaigns::set_budgets(store, &body, campaigns::utc_now()))
}

pub fn cmd_list_campaigns(store: &Store, limit: Option<i64>, offset: Option<i64>) -> Res<i32> {
    let (limit, offset) = page(limit, offset);
    finish(campaigns::list_campaigns(
        store,
        limit,
        offset,
        campaigns::utc_now(),
    ))
}

pub fn cmd_get_campaign(store: &Store, id: String) -> Res<i32> {
    finish(campaigns::get_campaign(store, &id, campaigns::utc_now()))
}

pub fn cmd_create_campaign(
    store: &Store,
    instruction: String,
    programs: Vec<String>,
    targets: Vec<String>,
    coordinator_machine: Option<String>,
    permission_timeout_minutes: Option<i64>,
) -> Res<i32> {
    let mut body = Map::new();
    body.insert("programs".to_string(), json!(programs));
    body.insert("instruction".to_string(), json!(instruction));
    if !targets.is_empty() {
        body.insert("targets".to_string(), json!(targets));
    }
    if let Some(machine) = coordinator_machine {
        body.insert("coordinator_machine".to_string(), json!(machine));
    }
    if let Some(minutes) = permission_timeout_minutes {
        body.insert("permission_timeout_minutes".to_string(), json!(minutes));
    }
    finish(campaigns::create_campaign(
        store,
        &Value::Object(body),
        campaigns::utc_now(),
    ))
}

pub fn cmd_start_campaign(store: &Store, id: String) -> Res<i32> {
    finish(campaigns::start_campaign(store, &id, campaigns::utc_now()))
}

pub fn cmd_stop_campaign(store: &Store, id: String, mode: Option<String>) -> Res<i32> {
    let body = match mode {
        Some(mode) => json!({"mode": mode}),
        None => json!({}),
    };
    finish(campaigns::stop_campaign(
        store,
        &id,
        &body,
        campaigns::utc_now(),
    ))
}

pub fn cmd_resume_campaign(store: &Store, id: String) -> Res<i32> {
    finish(campaigns::resume_campaign(store, &id, campaigns::utc_now()))
}

pub fn cmd_list_requests(
    store: &Store,
    status: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Res<i32> {
    let (limit, offset) = page(limit, offset);
    finish(campaigns::list_requests(
        store,
        status.as_deref(),
        limit,
        offset,
        campaigns::utc_now(),
    ))
}

pub fn cmd_decide_request(
    store: &Store,
    id: String,
    decision: String,
    message: Option<String>,
    answers: Option<String>,
) -> Res<i32> {
    let mut body = Map::new();
    body.insert("decision".to_string(), json!(decision));
    if let Some(message) = message {
        body.insert("message".to_string(), json!(message));
    }
    if let Some(answers) = answers {
        body.insert("answers".to_string(), json_arg(&answers, "answers")?);
    }
    finish(campaigns::decide_request(
        store,
        &id,
        &Value::Object(body),
        campaigns::utc_now(),
    ))
}
