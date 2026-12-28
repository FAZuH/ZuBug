use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use serde_json::json;
use serde_json::Map;
use serde_json::Value;

use super::db_err;
use super::invalid;
use super::load_campaign;
use super::now_text;
use super::with_conn;
use super::with_tx;
use super::CampaignResult;
use super::CampaignRow;
use crate::secrets::redact;
use crate::store::Store;
use crate::util::compact_json;
use crate::util::sha256_hex;

pub(super) const TEXT_LIMIT: usize = 16 * 1024;
const TARGET_LIMIT: usize = TEXT_LIMIT;
const DETAIL_LIMIT: usize = 4 * 1024;
pub(super) const ID_LIMIT: usize = 1024;
pub(super) const MAX_LIST_ITEMS: usize = 4096;
pub(super) const MAX_QUESTIONS: usize = 64;
pub(super) const MAX_OPTIONS: usize = 256;
pub(super) const MAX_ANSWERS: usize = 256;
pub const REQUEST_STATUSES: &[&str] = &["pending", "decided", "expired", "withdrawn", "stale"];
pub const REQUEST_KINDS: &[&str] = &["permission", "question", "needs_you"];

pub(super) fn check_len(label: &str, text: &str, limit: usize) -> CampaignResult<()> {
    if text.len() > limit {
        return Err(invalid(format!("{label} is too long")));
    }
    Ok(())
}

pub(super) fn check_count(plural: &str, count: usize, limit: usize) -> CampaignResult<()> {
    if count > limit {
        return Err(invalid(format!("too many {plural}")));
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct RequestRow {
    seq: i64,
    id: String,
    campaign: String,
    machine: String,
    session: String,
    kind: String,
    status: String,
    outcome: Option<String>,
    deadline: Option<String>,
    applied: bool,
    created_at: String,
    tool: String,
    target_hash: String,
    data: Value,
}

impl RequestRow {
    fn key(&self) -> CampaignResult<String> {
        Ok(self
            .data
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }

    fn message(&self) -> Option<&str> {
        self.data.get("message").and_then(Value::as_str)
    }

    fn answers(&self) -> Option<&Value> {
        self.data.get("answers")
    }

    fn decision(&self) -> Option<&Value> {
        self.data.get("decision")
    }

    fn data_flag(&self, key: &str) -> bool {
        self.data.get(key).and_then(Value::as_bool).unwrap_or(false)
    }
}

fn load_request(conn: &Connection, id: &str) -> CampaignResult<Option<RequestRow>> {
    let row: Option<(
        i64,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        i64,
        String,
        String,
        String,
        String,
    )> = conn
        .query_row(
            "SELECT seq, id, campaign, machine, session, boot_id, kind, status, outcome, deadline,
                    applied, created_at, tool, target_hash, data
             FROM campaign_requests WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                    row.get(12)?,
                    row.get(13)?,
                    row.get(14)?,
                ))
            },
        )
        .optional()
        .map_err(|e| db_err("load request", e))?;
    let Some((
        seq,
        id,
        campaign,
        machine,
        session,
        _boot_id,
        kind,
        status,
        outcome,
        deadline,
        applied,
        created_at,
        tool,
        target_hash,
        text,
    )) = row
    else {
        return Ok(None);
    };
    let data: Value = serde_json::from_str(&text)
        .map_err(|e| super::internal(format!("request {id}: invalid stored JSON: {e}")))?;
    Ok(Some(RequestRow {
        seq,
        id,
        campaign,
        machine,
        session,
        kind,
        status,
        outcome,
        deadline,
        applied: applied != 0,
        created_at,
        tool,
        target_hash,
        data,
    }))
}

fn save_request(conn: &Connection, row: &RequestRow) -> CampaignResult<()> {
    conn.execute(
        "UPDATE campaign_requests SET status = ?1, outcome = ?2, applied = ?3, data = ?4 WHERE seq = ?5",
        params![
            row.status,
            row.outcome,
            if row.applied { 1 } else { 0 },
            compact_json(&row.data),
            row.seq
        ],
    )
    .map_err(|e| db_err("save request", e))?;
    Ok(())
}

fn request_json(row: &RequestRow) -> Value {
    let data = &row.data;
    json!({
        "id": row.id,
        "campaign": row.campaign,
        "machine": row.machine,
        "session": row.session,
        "role": data.get("role").cloned().unwrap_or_else(|| json!("")),
        "kind": row.kind,
        "tool": row.tool,
        "target": data.get("target").cloned().unwrap_or_else(|| json!("")),
        "target_truncated": row.data_flag("target_truncated"),
        "target_redacted": row.data_flag("target_redacted"),
        "detail": data.get("detail").cloned().unwrap_or_else(|| json!("")),
        "detail_truncated": row.data_flag("detail_truncated"),
        "detail_redacted": row.data_flag("detail_redacted"),
        "questions": data.get("questions").cloned().unwrap_or_else(|| json!([])),
        "task": data.get("task").cloned().unwrap_or(Value::Null),
        "created_at": row.created_at,
        "deadline": row.deadline.clone().map(Value::String).unwrap_or(Value::Null),
        "status": row.status,
        "outcome": row.outcome.clone().map(Value::String).unwrap_or(Value::Null),
    })
}

fn decision_json(row: &RequestRow) -> Value {
    let mut value = request_json(row);
    if let Some(map) = value.as_object_mut() {
        if let Some(message) = row.message() {
            map.insert("message".to_string(), json!(message));
        }
        if let Some(answers) = row.answers() {
            map.insert("answers".to_string(), answers.clone());
        }
    }
    value
}

fn required_text(
    obj: &Map<String, Value>,
    key: &str,
    limit: usize,
) -> CampaignResult<String> {
    match obj.get(key) {
        Some(Value::String(text)) => {
            check_len(key, text, limit)?;
            if text.trim().is_empty() {
                Err(invalid(format!("{key} is required")))
            } else {
                Ok(text.trim().to_string())
            }
        }
        None | Some(Value::Null) => Err(invalid(format!("{key} is required"))),
        Some(_) => Err(invalid(format!("{key} must be a string"))),
    }
}

fn optional_string(
    obj: &Map<String, Value>,
    key: &str,
    limit: usize,
) -> CampaignResult<Option<String>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            check_len(key, text, limit)?;
            if text.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(text.clone()))
            }
        }
        Some(_) => Err(invalid(format!("{key} must be a string or null"))),
    }
}

fn prepare_text(raw: &str, limit: usize) -> (String, bool, bool) {
    let redacted_text = redact(raw);
    let redacted = redacted_text != raw;
    let truncated = raw.len() > limit;
    let mut end = if truncated {
        limit.min(redacted_text.len())
    } else {
        redacted_text.len()
    };
    while end > 0 && !redacted_text.is_char_boundary(end) {
        end -= 1;
    }
    (redacted_text[..end].to_string(), truncated, redacted)
}

fn parse_question_fields(value: &Value) -> CampaignResult<Value> {
    let Some(obj) = value.as_object() else {
        return Err(invalid("questions entries must be objects"));
    };
    let header = match obj.get("header") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => {
            check_len("question header", text, TEXT_LIMIT)?;
            redact(text)
        }
        Some(_) => return Err(invalid("questions[].header must be a string")),
    };
    let question = match obj.get("question") {
        Some(Value::String(text)) => {
            check_len("question", text, TEXT_LIMIT)?;
            if text.trim().is_empty() {
                return Err(invalid("questions[].question is required"));
            }
            redact(text)
        }
        None | Some(Value::Null) => return Err(invalid("questions[].question is required")),
        Some(_) => return Err(invalid("questions[].question must be a string")),
    };
    let option_values = match obj.get("options") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(invalid("questions[].options must be a list")),
    };
    check_count("options", option_values.len(), MAX_OPTIONS)?;
    let mut options = Vec::with_capacity(option_values.len());
    for item in option_values {
        let Some(option) = item.as_object() else {
            return Err(invalid("questions[].options entries must be objects"));
        };
        let label = match option.get("label") {
            Some(Value::String(text)) => {
                check_len("option label", text, TEXT_LIMIT)?;
                if text.trim().is_empty() {
                    return Err(invalid("questions[].options[].label is required"));
                }
                redact(text)
            }
            None | Some(Value::Null) => {
                return Err(invalid("questions[].options[].label is required"))
            }
            Some(_) => return Err(invalid("questions[].options[].label must be a string")),
        };
        let description = match option.get("description") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => {
                check_len("option description", text, TEXT_LIMIT)?;
                redact(text)
            }
            Some(_) => {
                return Err(invalid(
                    "questions[].options[].description must be a string",
                ))
            }
        };
        options.push(json!({"label": label, "description": description}));
    }
    let multiple = match obj.get("multiple") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err(invalid("questions[].multiple must be true or false")),
    };
    let custom = match obj.get("custom") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err(invalid("questions[].custom must be true or false")),
    };
    Ok(json!({
        "header": header,
        "question": question,
        "options": options,
        "multiple": multiple,
        "custom": custom,
    }))
}

fn parse_questions(value: &Value) -> CampaignResult<Vec<Value>> {
    let Some(items) = value.as_array() else {
        return Err(invalid("questions must be a list"));
    };
    if items.is_empty() {
        return Err(invalid("questions must not be empty"));
    }
    check_count("questions", items.len(), MAX_QUESTIONS)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(parse_question_fields(item)?);
    }
    Ok(out)
}

struct RequestInput {
    campaign: String,
    machine: String,
    boot_id: String,
    session: String,
    kind: String,
    tool: String,
    target_hash: String,
    data: Value,
}

fn parse_request(id: &str, body: &Value) -> CampaignResult<RequestInput> {
    if id.trim().is_empty() {
        return Err(invalid("request id must not be empty"));
    }
    check_len("request id", id, ID_LIMIT)?;
    let Some(obj) = body.as_object() else {
        return Err(invalid("request body must be a JSON object"));
    };
    let campaign = required_text(obj, "campaign", ID_LIMIT)?;
    let machine = required_text(obj, "machine", ID_LIMIT)?;
    let boot_id = required_text(obj, "boot_id", ID_LIMIT)?;
    let session = required_text(obj, "session", ID_LIMIT)?;
    let kind = required_text(obj, "kind", ID_LIMIT)?;
    if !REQUEST_KINDS.contains(&kind.as_str()) {
        return Err(invalid(format!("unknown request kind: {kind}")));
    }
    let (tool, target_hash, target, target_truncated, target_redacted) = match kind.as_str() {
        "permission" => {
            let tool = redact(&required_text(obj, "tool", TEXT_LIMIT)?);
            let raw_target = match obj.get("target") {
                Some(Value::String(text)) if !text.trim().is_empty() => text,
                Some(Value::String(_)) | None | Some(Value::Null) => {
                    return Err(invalid("target is required"))
                }
                Some(_) => return Err(invalid("target must be a string")),
            };
            let target_hash = sha256_hex(raw_target.as_bytes());
            let (target, target_truncated, target_redacted) =
                prepare_text(raw_target, TARGET_LIMIT);
            (tool, target_hash, target, target_truncated, target_redacted)
        }
        _ => (String::new(), String::new(), String::new(), false, false),
    };
    let detail_raw = match obj.get("detail") {
        None | Some(Value::Null) => {
            if kind.as_str() == "needs_you" {
                return Err(invalid("detail is required"));
            }
            ""
        }
        Some(Value::String(text)) => {
            if kind.as_str() == "needs_you" && text.trim().is_empty() {
                return Err(invalid("detail must not be empty"));
            }
            text.as_str()
        }
        Some(_) => return Err(invalid("detail must be a string")),
    };
    let (detail, detail_truncated, detail_redacted) = prepare_text(detail_raw, DETAIL_LIMIT);
    let questions = match kind.as_str() {
        "question" => match obj.get("questions") {
            None | Some(Value::Null) => return Err(invalid("questions is required")),
            Some(value) => parse_questions(value)?,
        },
        _ => Vec::new(),
    };
    let task = match kind.as_str() {
        "needs_you" => optional_string(obj, "task", TEXT_LIMIT)?
            .map(|text| text.trim().to_string()),
        _ => None,
    };
    Ok(RequestInput {
        campaign,
        machine,
        boot_id,
        session,
        kind,
        tool,
        target_hash,
        data: json!({
            "role": "",
            "target": target,
            "target_truncated": target_truncated,
            "target_redacted": target_redacted,
            "detail": detail,
            "detail_truncated": detail_truncated,
            "detail_redacted": detail_redacted,
            "questions": questions,
            "task": task,
        }),
    })
}

pub(super) fn session_role(
    conn: &Connection,
    campaign: &str,
    machine: &str,
    session: &str,
) -> CampaignResult<String> {
    let text: Option<String> = conn
        .query_row(
            "SELECT data FROM campaign_sessions WHERE campaign = ?1 AND machine = ?2 AND session = ?3",
            params![campaign, machine, session],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_err("load request session role", e))?;
    let Some(text) = text else {
        return Ok(String::new());
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Ok(String::new());
    };
    Ok(data
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

fn request_deadline(kind: &str, campaign: &CampaignRow, now: DateTime<Utc>) -> Option<String> {
    if kind == "needs_you" {
        return None;
    }
    let minutes = super::permission_timeout_minutes(&campaign.data);
    let seconds = minutes.saturating_mul(60);
    let deadline = now
        .checked_add_signed(Duration::seconds(seconds))
        .unwrap_or(now);
    Some(now_text(deadline))
}

fn grant_matches(
    conn: &Connection,
    campaign: &str,
    tool: &str,
    target_hash: &str,
) -> CampaignResult<bool> {
    let found: Option<String> = conn
        .query_row(
            "SELECT id FROM campaign_grants WHERE campaign = ?1 AND tool = ?2 AND target_hash = ?3 LIMIT 1",
            params![campaign, tool, target_hash],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_err("match grant", e))?;
    Ok(found.is_some())
}

fn create_grant_tx(
    conn: &Connection,
    campaign: &str,
    tool: &str,
    target_hash: &str,
    target: &str,
    now_string: &str,
) -> CampaignResult<String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM campaign_grants WHERE campaign = ?1 AND tool = ?2 AND target_hash = ?3",
            params![campaign, tool, target_hash],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_err("match grant", e))?;
    if let Some(id) = existing {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO campaign_grants (id, campaign, tool, target_hash, target, created_at)
         VALUES ('', ?1, ?2, ?3, ?4, ?5)",
        params![campaign, tool, target_hash, target, now_string],
    )
    .map_err(|e| db_err("create grant", e))?;
    let seq = conn.last_insert_rowid();
    let id = format!("g-{seq}");
    conn.execute(
        "UPDATE campaign_grants SET id = ?1 WHERE seq = ?2",
        params![id, seq],
    )
    .map_err(|e| db_err("name grant", e))?;
    Ok(id)
}

pub fn grants_for_campaign(conn: &Connection, campaign: &str) -> CampaignResult<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT id, tool, target, created_at FROM campaign_grants
             WHERE campaign = ?1 ORDER BY seq ASC",
        )
        .map_err(|e| db_err("load grants", e))?;
    let rows = stmt
        .query_map(params![campaign], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| db_err("load grants", e))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, tool, target, created_at) = row.map_err(|e| db_err("load grants", e))?;
        out.push(json!({
            "id": id,
            "tool": tool,
            "target": target,
            "created_at": created_at,
        }));
    }
    Ok(Value::Array(out))
}

pub fn revoke_grant(store: &Store, campaign: &str, grant: &str) -> CampaignResult<()> {
    if grant.trim().is_empty() {
        return Err(invalid("grant id must not be empty"));
    }
    with_tx(store, |tx| {
        let found: Option<String> = tx
            .query_row(
                "SELECT id FROM campaign_grants WHERE id = ?1 AND campaign = ?2",
                params![grant, campaign],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| db_err("load grant", e))?;
        let Some(_) = found else {
            return Err(super::not_found("grant not found"));
        };
        tx.execute(
            "DELETE FROM campaign_grants WHERE id = ?1 AND campaign = ?2",
            params![grant, campaign],
        )
        .map_err(|e| db_err("revoke grant", e))?;
        Ok(())
    })
}

fn close_other_permissions_tx(
    conn: &Connection,
    campaign: &str,
    machine: &str,
    session: &str,
    exclude: &str,
) -> CampaignResult<()> {
    conn.execute(
        "UPDATE campaign_requests
         SET status = 'decided', outcome = 'refused_with_other'
         WHERE status = 'pending' AND kind = 'permission'
           AND campaign = ?1 AND machine = ?2 AND session = ?3 AND id != ?4",
        params![campaign, machine, session, exclude],
    )
    .map_err(|e| db_err("close other permissions", e))?;
    Ok(())
}

pub(super) fn expire_due_tx(conn: &Connection, now_string: &str) -> CampaignResult<usize> {
    let due: Vec<(i64, String, String, String, String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT seq, id, campaign, machine, session, kind FROM campaign_requests
                 WHERE status = 'pending' AND deadline IS NOT NULL AND deadline <= ?1
                 ORDER BY seq ASC",
            )
            .map_err(|e| db_err("due requests", e))?;
        let rows = stmt
            .query_map(params![now_string], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| db_err("due requests", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| db_err("due requests", e))?);
        }
        out
    };
    let mut expired = 0usize;
    for (seq, id, campaign, machine, session, kind) in due {
        let changed = conn
            .execute(
                "UPDATE campaign_requests
                 SET status = 'expired', outcome = 'expired'
                 WHERE seq = ?1 AND status = 'pending'",
                params![seq],
            )
            .map_err(|e| db_err("expire request", e))?;
        if changed == 0 {
            continue;
        }
        expired += 1;
        if kind == "permission" {
            close_other_permissions_tx(conn, &campaign, &machine, &session, &id)?;
        }
    }
    Ok(expired)
}

pub(super) fn expire_due_if_needed(store: &Store, now: DateTime<Utc>) -> CampaignResult<()> {
    let now_string = now_text(now);
    let due: i64 = with_conn(store, |conn| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM campaign_requests
             WHERE status = 'pending' AND deadline IS NOT NULL AND deadline <= ?1)",
            params![now_string],
            |row| row.get(0),
        )
        .map_err(|e| db_err("check due requests", e))
    })?;
    if due == 0 {
        return Ok(());
    }
    with_tx(store, |tx| {
        expire_due_tx(tx, &now_text(now))?;
        Ok(())
    })
}

pub struct RequestPutOutcome {
    pub value: Value,
    pub notify: bool,
}

pub fn plugin_request_put_outcome(
    store: &Store,
    id: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> CampaignResult<RequestPutOutcome> {
    let input = parse_request(id, body)?;
    let now_string = now_text(now);
    with_tx(store, |tx| {
        if let Some(existing) = load_request(tx, id)? {
            if existing.machine != input.machine {
                return Err(super::conflict("request id belongs to another machine"));
            }
            return Ok(RequestPutOutcome {
                value: request_json(&existing),
                notify: false,
            });
        }
        let campaign = load_campaign(tx, &input.campaign)?
            .ok_or_else(|| super::not_found("campaign not found"))?;
        if campaign.status == "ended" {
            return Err(super::conflict("campaign has ended"));
        }
        let deadline = request_deadline(&input.kind, &campaign, now);
        let role = session_role(tx, &input.campaign, &input.machine, &input.session)?;
        let coordinator_machine = campaign
            .data
            .get("coordinator_machine")
            .and_then(Value::as_str);
        if role == "coordinator" && coordinator_machine != Some(input.machine.as_str()) {
            return Err(super::conflict(
                "session is no longer the campaign coordinator",
            ));
        }
        let mut data = input.data;
        if let Some(map) = data.as_object_mut() {
            map.insert("role".to_string(), json!(role));
        }
        let auto_grant = if input.kind == "permission" {
            grant_matches(tx, &input.campaign, &input.tool, &input.target_hash)?
        } else {
            false
        };
        let status = if auto_grant { "decided" } else { "pending" };
        let outcome = if auto_grant {
            Some("approved_campaign")
        } else {
            None
        };
        tx.execute(
            "INSERT INTO campaign_requests
                (id, campaign, machine, session, boot_id, kind, status, outcome, deadline,
                 applied, created_at, tool, target_hash, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11, ?12, ?13)",
            params![
                id,
                input.campaign,
                input.machine,
                input.session,
                input.boot_id,
                input.kind,
                status,
                outcome,
                deadline,
                now_string,
                input.tool,
                input.target_hash,
                compact_json(&data),
            ],
        )
        .map_err(|e| db_err("create request", e))?;
        let row =
            load_request(tx, id)?.ok_or_else(|| super::internal("created request is missing"))?;
        Ok(RequestPutOutcome {
            notify: status == "pending",
            value: request_json(&row),
        })
    })
}

pub fn plugin_request_put(
    store: &Store,
    id: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    Ok(plugin_request_put_outcome(store, id, body, now)?.value)
}

pub fn plugin_request_delete(store: &Store, id: &str) -> CampaignResult<()> {
    if id.trim().is_empty() {
        return Err(invalid("request id must not be empty"));
    }
    check_len("request id", id, ID_LIMIT)?;
    with_tx(store, |tx| {
        if let Some(mut row) = load_request(tx, id)? {
            if row.status == "pending" {
                row.status = "withdrawn".to_string();
                row.outcome = None;
                save_request(tx, &row)?;
            }
        }
        Ok(())
    })
}

#[derive(Debug, Clone)]
struct DecisionInput {
    decision: String,
    message: Option<String>,
    answers: Option<Vec<Vec<String>>>,
    normalized: Value,
}

fn parse_decision(body: &Value) -> CampaignResult<DecisionInput> {
    let Some(obj) = body.as_object() else {
        return Err(invalid("decision body must be a JSON object"));
    };
    let decision = required_text(obj, "decision", ID_LIMIT)?;
    let message = |required_for: &str| {
        CampaignResult::<Option<String>>::Ok(match obj.get(required_for) {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => {
                check_len("message", text, TEXT_LIMIT)?;
                if text.trim().is_empty() {
                    None
                } else {
                    Some(redact(text))
                }
            }
            Some(_) => return Err(invalid("message must be a string or null")),
        })
    };
    match decision.as_str() {
        "approve_once" | "approve_campaign" => Ok(DecisionInput {
            normalized: json!({"decision": decision}),
            decision,
            message: None,
            answers: None,
        }),
        "refuse" | "done" => {
            let message = message("message")?;
            let normalized = match &message {
                Some(text) => json!({"decision": decision, "message": text}),
                None => json!({"decision": decision}),
            };
            Ok(DecisionInput {
                decision,
                message,
                answers: None,
                normalized,
            })
        }
        "answer" => {
            let values = match obj.get("answers") {
                Some(Value::Array(items)) => items,
                _ => return Err(invalid("answers must be a list of answer lists")),
            };
            check_count("answers", values.len(), MAX_ANSWERS)?;
            let mut answers = Vec::with_capacity(values.len());
            for value in values {
                let Some(items) = value.as_array() else {
                    return Err(invalid("answers must be a list of answer lists"));
                };
                check_count("answers", items.len(), MAX_ANSWERS)?;
                let mut answer = Vec::with_capacity(items.len());
                for item in items {
                    let Some(text) = item.as_str() else {
                        return Err(invalid("answers entries must be strings"));
                    };
                    check_len("answer", text, TEXT_LIMIT)?;
                    if text.trim().is_empty() {
                        return Err(invalid("every question needs a non-empty answer"));
                    }
                    answer.push(redact(text));
                }
                if answer.is_empty() {
                    return Err(invalid("every question needs a non-empty answer"));
                }
                answers.push(answer);
            }
            let normalized = json!({"decision": decision, "answers": answers});
            Ok(DecisionInput {
                decision,
                message: None,
                answers: Some(answers),
                normalized,
            })
        }
        _ => Err(invalid(format!("unknown decision: {decision}"))),
    }
}

fn validate_decision(row: &RequestRow, input: &DecisionInput) -> CampaignResult<String> {
    match row.kind.as_str() {
        "permission" => match input.decision.as_str() {
            "approve_once" | "approve_campaign" => {
                if row.data_flag("target_truncated") {
                    return Err(super::conflict(
                        "the target is truncated and cannot be approved",
                    ));
                }
                Ok(if input.decision == "approve_campaign" {
                    "approved_campaign".to_string()
                } else {
                    "approved_once".to_string()
                })
            }
            "refuse" => Ok("refused".to_string()),
            other => Err(invalid(format!(
                "decision {other} is not valid for a permission request"
            ))),
        },
        "question" => match input.decision.as_str() {
            "answer" => {
                let questions = row
                    .data
                    .get("questions")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0);
                let Some(answers) = &input.answers else {
                    return Err(invalid("answers are required"));
                };
                if answers.len() != questions {
                    return Err(invalid("answers must match the questions"));
                }
                for (index, answer) in answers.iter().enumerate() {
                    if answer.is_empty() || answer.iter().any(|text| text.trim().is_empty()) {
                        return Err(invalid("every question needs a non-empty answer"));
                    }
                    let question = row
                        .data
                        .get("questions")
                        .and_then(Value::as_array)
                        .and_then(|items| items.get(index));
                    let multiple = question
                        .and_then(|value| value.get("multiple"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if !multiple && answer.len() != 1 {
                        return Err(invalid("a single-select question takes exactly one answer"));
                    }
                }
                Ok("answered".to_string())
            }
            "refuse" => Ok("refused".to_string()),
            other => Err(invalid(format!(
                "decision {other} is not valid for a question request"
            ))),
        },
        "needs_you" => match input.decision.as_str() {
            "done" => Ok("done".to_string()),
            "refuse" => Ok("refused".to_string()),
            other => Err(invalid(format!(
                "decision {other} is not valid for a needs_you request"
            ))),
        },
        other => Err(super::internal(format!("unknown request kind: {other}"))),
    }
}

pub fn decide_request(
    store: &Store,
    id: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    if id.trim().is_empty() {
        return Err(invalid("request id must not be empty"));
    }
    check_len("request id", id, ID_LIMIT)?;
    let input = parse_decision(body)?;
    let now_string = now_text(now);
    with_tx(store, |tx| {
        expire_due_tx(tx, &now_string)?;
        let Some(mut row) = load_request(tx, id)? else {
            return Err(super::not_found("request not found"));
        };
        if row.status != "pending" {
            if row.status == "decided" && row.decision() == Some(&input.normalized) {
                let mut value = decision_json(&row);
                if let Some(map) = value.as_object_mut() {
                    map.insert("deduplicated".to_string(), json!(true));
                }
                return Ok(value);
            }
            return Err(super::conflict(match row.status.as_str() {
                "expired" => "request ran out",
                "withdrawn" => "request was withdrawn",
                "stale" => "request is stale",
                "decided" => "request is already decided",
                _ => "request is no longer pending",
            }));
        }
        let outcome = validate_decision(&row, &input)?;
        row.status = "decided".to_string();
        row.outcome = Some(outcome);
        if let Some(map) = row.data.as_object_mut() {
            if let Some(message) = &input.message {
                map.insert("message".to_string(), json!(message));
            }
            if let Some(answers) = &input.answers {
                map.insert("answers".to_string(), json!(answers));
            }
            map.insert("decision".to_string(), input.normalized.clone());
        }
        let target = row.key()?;
        let tool = row.tool.clone();
        let target_hash = row.target_hash.clone();
        let campaign = row.campaign.clone();
        let machine = row.machine.clone();
        let session = row.session.clone();
        let request_id = row.id.clone();
        save_request(tx, &row)?;
        if row.kind == "permission" && input.decision == "approve_campaign" {
            create_grant_tx(tx, &campaign, &tool, &target_hash, &target, &now_string)?;
        }
        if row.kind == "permission" && input.decision == "refuse" {
            close_other_permissions_tx(tx, &campaign, &machine, &session, &request_id)?;
        }
        Ok(decision_json(&row))
    })
}

pub fn list_requests(
    store: &Store,
    status: Option<&str>,
    limit: i64,
    offset: i64,
    now: DateTime<Utc>,
) -> CampaignResult<Value> {
    let status = match status {
        Some(text) => {
            if !REQUEST_STATUSES.contains(&text) {
                return Err(invalid(format!("unknown request status: {text}")));
            }
            text
        }
        None => "pending",
    };
    expire_due_if_needed(store, now)?;
    with_conn(store, |conn| {
        let total: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM campaign_requests WHERE status = ?1",
                params![status],
                |row| row.get(0),
            )
            .map_err(|e| db_err("count requests", e))?;
        let order = if status == "pending" {
            "CASE WHEN deadline IS NULL THEN 1 ELSE 0 END, deadline ASC, seq ASC"
        } else {
            "seq DESC"
        };
        let sql = format!(
            "SELECT seq, id, campaign, machine, session, boot_id, kind, status, outcome, deadline,
                    applied, created_at, tool, target_hash, data
             FROM campaign_requests WHERE status = ?1
             ORDER BY {order} LIMIT ?2 OFFSET ?3"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| db_err("list requests", e))?;
        let rows = stmt
            .query_map(params![status, limit, offset], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, String>(12)?,
                    row.get::<_, String>(13)?,
                    row.get::<_, String>(14)?,
                ))
            })
            .map_err(|e| db_err("list requests", e))?;
        let mut items = Vec::new();
        for row in rows {
            let (
                seq,
                id,
                campaign,
                machine,
                session,
                _boot_id,
                kind,
                row_status,
                outcome,
                deadline,
                applied,
                created_at,
                tool,
                target_hash,
                text,
            ) = row.map_err(|e| db_err("list requests", e))?;
            let data: Value = serde_json::from_str(&text)
                .map_err(|e| super::internal(format!("request {id}: invalid stored JSON: {e}")))?;
            let row = RequestRow {
                seq,
                id,
                campaign,
                machine,
                session,
                kind,
                status: row_status,
                outcome,
                deadline,
                applied: applied != 0,
                created_at,
                tool,
                target_hash,
                data,
            };
            items.push(request_json(&row));
        }
        Ok(json!({
            "count": items.len(),
            "total": total,
            "requests": items,
        }))
    })
}

pub(super) fn open_requests_for_machine(conn: &Connection, machine: &str) -> CampaignResult<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, data FROM campaign_requests
             WHERE machine = ?1 AND status = 'pending' ORDER BY seq ASC",
        )
        .map_err(|e| db_err("open requests", e))?;
    let rows = stmt
        .query_map(params![machine], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| db_err("open requests", e))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, kind, text) = row.map_err(|e| db_err("open requests", e))?;
        let data: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let task = data.get("task").cloned().unwrap_or(Value::Null);
        out.push(json!({"id": id, "kind": kind, "task": task}));
    }
    Ok(Value::Array(out))
}

pub(super) fn decisions_for_machine(conn: &Connection, machine: &str) -> CampaignResult<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT id, status, outcome, data FROM campaign_requests
             WHERE machine = ?1 AND status IN ('decided', 'expired') AND applied = 0
             ORDER BY seq ASC",
        )
        .map_err(|e| db_err("decisions", e))?;
    let rows = stmt
        .query_map(params![machine], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| db_err("decisions", e))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, status, outcome, text) = row.map_err(|e| db_err("decisions", e))?;
        let data: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let mut map = Map::new();
        map.insert("id".to_string(), json!(id));
        let outcome = outcome.unwrap_or(status);
        map.insert("outcome".to_string(), json!(outcome));
        if let Some(message) = data.get("message").and_then(Value::as_str) {
            map.insert("message".to_string(), json!(message));
        }
        if let Some(task) = data.get("task").filter(|value| !value.is_null()) {
            map.insert("task".to_string(), task.clone());
        }
        if let Some(answers) = data.get("answers").filter(|value| !value.is_null()) {
            map.insert("answers".to_string(), answers.clone());
        }
        out.push(Value::Object(map));
    }
    Ok(Value::Array(out))
}

pub(super) fn mark_applied_tx(
    conn: &Connection,
    machine: &str,
    applied: &[String],
) -> CampaignResult<()> {
    for id in applied {
        conn.execute(
            "UPDATE campaign_requests SET applied = 1
             WHERE id = ?1 AND machine = ?2 AND status IN ('decided', 'expired')",
            params![id, machine],
        )
        .map_err(|e| db_err("mark request applied", e))?;
    }
    Ok(())
}

pub(super) fn stale_old_requests_tx(
    conn: &Connection,
    machine: &str,
    boot_id: &str,
) -> CampaignResult<()> {
    conn.execute(
        "UPDATE campaign_requests
         SET status = 'stale', outcome = NULL
         WHERE machine = ?1 AND status = 'pending'
           AND kind IN ('permission', 'question') AND boot_id != ?2",
        params![machine, boot_id],
    )
    .map_err(|e| db_err("stale requests on boot", e))?;
    Ok(())
}

pub(super) fn stale_campaign_requests_tx(conn: &Connection, campaign: &str) -> CampaignResult<()> {
    conn.execute(
        "UPDATE campaign_requests
         SET status = 'stale', outcome = NULL
         WHERE campaign = ?1 AND status = 'pending'",
        params![campaign],
    )
    .map_err(|e| db_err("stale requests on campaign end", e))?;
    Ok(())
}
