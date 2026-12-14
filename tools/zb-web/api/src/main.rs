use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use rusqlite::{params, Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;
use tower_http::cors::CorsLayer;

#[derive(Clone)]
struct AppState {
    db_path: String,
    store_mode: String,
    serve_url: String,
    token_file: String,
}

fn err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": msg.into() })))
}

fn db_err(e: rusqlite::Error) -> (StatusCode, Json<Value>) {
    err(StatusCode::INTERNAL_SERVER_ERROR, format!("db: {e}"))
}

fn open(db_path: &str) -> Result<Connection, (StatusCode, Json<Value>)> {
    Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("open db: {e}")))
}

fn parse_data(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| json!({ "_raw": raw }))
}

fn home_dir() -> String {
    std::env::var("HOME").unwrap_or_else(|_| ".".to_string())
}

fn default_store_path() -> String {
    match std::env::var("ZUBUG_STORE") {
        Ok(v) if !v.is_empty() => v,
        _ => format!("{}/.local/share/zubug/store.db", home_dir().trim_end_matches('/')),
    }
}

fn default_token_file() -> String {
    match std::env::var("ZUBUG_SERVE_TOKEN_FILE") {
        Ok(v) if !v.is_empty() => v,
        _ => format!("{}/.config/zubug/serve-token", home_dir().trim_end_matches('/')),
    }
}

fn snapshot_path() -> PathBuf {
    match std::env::var("ZUBUG_SNAPSHOT") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../data/store-snapshot.db"),
    }
}

fn ro_works(path: &str) -> bool {
    let Ok(conn) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    conn.query_row("SELECT COUNT(*) FROM findings", [], |_r| Ok(()))
        .is_ok()
}

fn make_snapshot(store_path: &str, dst_path: &PathBuf) -> Result<(), String> {
    if let Some(parent) = dst_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create snapshot dir: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", dst_path.display(), suffix));
        let _ = std::fs::remove_file(p);
    }
    let src = Connection::open_with_flags(store_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("open store for snapshot: {e}"))?;
    let mut dst =
        Connection::open(dst_path).map_err(|e| format!("open snapshot dest: {e}"))?;
    let backup =
        rusqlite::backup::Backup::new(&src, &mut dst).map_err(|e| format!("backup init: {e}"))?;
    backup
        .run_to_completion(100, Duration::from_millis(10), None)
        .map_err(|e| format!("backup run: {e}"))?;
    drop(backup);
    drop(dst);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dst_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn resolve_db() -> (String, String) {
    let store_path = default_store_path();
    let force_snapshot = std::env::var("ZUBUG_FORCE_SNAPSHOT").map(|v| v == "1").unwrap_or(false);
    if !force_snapshot && ro_works(&store_path) {
        eprintln!("zb-web-api: store {store_path} opened read-only (live_ro)");
        return (store_path, "live_ro".to_string());
    }
    let snap = snapshot_path();
    match make_snapshot(&store_path, &snap) {
        Ok(()) => {
            let p = snap.display().to_string();
            eprintln!("zb-web-api: snapshot taken at {p} (source: {store_path})");
            (p, "snapshot".to_string())
        }
        Err(e) => {
            eprintln!("zb-web-api: read-only open failed ({store_path}) and snapshot failed: {e}");
            eprintln!("zb-web-api: no readable store; requests will error until the store is readable");
            (store_path, "unavailable".to_string())
        }
    }
}

// ---- severity normalization (tolerant reader-side parser) ----

fn bucket_for_word(word: &str) -> Option<&'static str> {
    match word {
        "critical" | "crit" => Some("critical"),
        "high" => Some("high"),
        "medium" | "moderate" => Some("medium"),
        "low" => Some("low"),
        "informational" | "info" | "information" | "none" | "negligible" => Some("info"),
        "unknown" => Some("unknown"),
        _ => None,
    }
}

fn bucket_for_string(s: &str) -> &'static str {
    let lower = s.to_lowercase();
    for tok in lower.split(|c: char| !c.is_alphanumeric()) {
        if tok.is_empty() {
            continue;
        }
        if let Some(b) = bucket_for_word(tok) {
            return b;
        }
    }
    "unknown"
}

fn bucket_for_score(score: f64) -> &'static str {
    if score >= 9.0 {
        "critical"
    } else if score >= 7.0 {
        "high"
    } else if score >= 4.0 {
        "medium"
    } else if score > 0.0 {
        "low"
    } else {
        "info"
    }
}

fn score_of(obj: &serde_json::Map<String, Value>) -> Option<f64> {
    match obj.get("score") {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn normalize_severity(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "label": "unknown", "bucket": "unknown" }),
        Value::Bool(b) => json!({ "label": b.to_string(), "bucket": "unknown" }),
        Value::Number(n) => json!({
            "label": n.to_string(),
            "bucket": n.as_f64().map(bucket_for_score).unwrap_or("unknown"),
        }),
        Value::String(s) => {
            let label = s.trim();
            if label.is_empty() {
                json!({ "label": "unknown", "bucket": "unknown" })
            } else {
                json!({ "label": label, "bucket": bucket_for_string(label) })
            }
        }
        Value::Object(obj) => {
            let score = score_of(obj);
            let str_field = |keys: &[&str]| -> Option<String> {
                for k in keys {
                    if let Some(Value::String(s)) = obj.get(*k) {
                        let t = s.trim();
                        if !t.is_empty() {
                            return Some(t.to_string());
                        }
                    }
                }
                None
            };
            let bucket = if let Some(sc) = score {
                bucket_for_score(sc)
            } else if let Some(word_src) = str_field(&["level", "label", "value", "severity"]) {
                bucket_for_string(&word_src)
            } else {
                "unknown"
            };
            let vector = str_field(&["vector"]);
            let version = str_field(&["version"]);
            let label = if let (Some(ver), Some(vec)) = (&version, &vector) {
                if vec.to_ascii_lowercase().starts_with("cvss:") {
                    vec.clone()
                } else {
                    format!("CVSS {ver} {vec}")
                }
            } else if let Some(vec) = &vector {
                vec.clone()
            } else if let Some(sc) = score {
                sc.to_string()
            } else if let Some(l) = str_field(&["label", "value", "level", "severity"]) {
                l
            } else if let Some(t) = obj.get("type").and_then(|x| x.as_str()) {
                t.to_string()
            } else {
                "unknown".to_string()
            };
            json!({ "label": label, "bucket": bucket })
        }
        Value::Array(_) => {
            let text = v.to_string();
            let label: String = text.chars().take(80).collect();
            json!({ "label": label, "bucket": "unknown" })
        }
    }
}

fn normalize_bucket_filter(raw: &str) -> String {
    let t = raw.trim().to_lowercase();
    match bucket_for_word(&t) {
        Some(b) => b.to_string(),
        None => t,
    }
}

// ---- handlers ----

async fn health(State(st): State<AppState>) -> Json<Value> {
    Json(json!({
        "ok": st.store_mode != "unavailable",
        "store_mode": st.store_mode,
        "store_path": st.db_path,
    }))
}

async fn stats(State(st): State<AppState>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let conn = open(&st.db_path)?;
    let mut out = serde_json::Map::new();
    for t in ["findings", "programs", "hunts", "events", "ledger", "platforms", "vendors"] {
        let n: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .map_err(db_err)?;
        out.insert(t.to_string(), json!(n));
    }
    Ok(Json(Value::Object(out)))
}

fn scope_count(v: &Value) -> usize {
    match v.get("scope") {
        Some(Value::Array(a)) => a.len(),
        _ => 0,
    }
}

async fn list_programs(
    State(st): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let conn = open(&st.db_path)?;
    let mut stmt = conn
        .prepare("SELECT platform, handle, data FROM programs ORDER BY platform, handle")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })
        .map_err(db_err)?;
    let mut items = Vec::new();
    for row in rows {
        let (platform, handle, data) = row.map_err(db_err)?;
        let v = parse_data(&data);
        let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
        let name = get("name");
        let name = if name.is_null() { json!(handle) } else { name };
        let tags = match get("tags") {
            Value::Array(a) => Value::Array(a),
            _ => json!([]),
        };
        items.push(json!({
            "platform": platform,
            "handle": handle,
            "name": name,
            "state": get("state"),
            "gate": get("gate"),
            "tags": tags,
            "scope_count": scope_count(&v),
            "offers_bounties": get("offers_bounties"),
        }));
    }
    Ok(Json(json!({ "count": items.len(), "programs": items })))
}

async fn program_detail(
    State(st): State<AppState>,
    Path((platform, handle)): Path<(String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let conn = open(&st.db_path)?;
    let data: Option<String> = conn
        .query_row(
            "SELECT data FROM programs WHERE platform = ?1 AND handle = ?2",
            params![platform, handle],
            |r| r.get(0),
        )
        .ok();
    match data {
        Some(d) => {
            let mut v = parse_data(&d);
            if let Value::Object(ref mut m) = v {
                m.insert("platform".into(), json!(platform));
                m.insert("handle".into(), json!(handle));
            }
            Ok(Json(v))
        }
        None => Err(err(StatusCode::NOT_FOUND, "program not found")),
    }
}

#[derive(Deserialize, Default)]
struct FindingsQuery {
    state: Option<String>,
    severity: Option<String>,
    program: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

fn project_finding(platform: &str, handle: &str, slug: &str, data: &str) -> Value {
    let v = parse_data(data);
    let raw = v.get("severity").cloned().unwrap_or(Value::Null);
    let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "platform": platform,
        "handle": handle,
        "slug": slug,
        "id": get("id"),
        "title": get("title"),
        "state": get("state"),
        "program": get("program"),
        "cwe": get("cwe"),
        "severity_raw": raw,
        "severity_normalized": normalize_severity(&raw),
    })
}

async fn list_findings(
    State(st): State<AppState>,
    Query(q): Query<FindingsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let conn = open(&st.db_path)?;
    let limit = q.limit.unwrap_or(500).clamp(1, 5000) as usize;
    let offset = q.offset.unwrap_or(0).max(0) as usize;
    let mut clauses = vec!["1=1".to_string()];
    let mut param_list: Vec<String> = Vec::new();
    if let Some(v) = &q.state {
        clauses.push("json_extract(data, '$.state') = ?".into());
        param_list.push(v.clone());
    }
    if let Some(v) = &q.program {
        clauses.push("json_extract(data, '$.program') = ?".into());
        param_list.push(v.clone());
    }
    let where_sql = clauses.join(" AND ");
    let sev_filter = q
        .severity
        .as_ref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| normalize_bucket_filter(s));

    let fetch = |sql_limit: Option<usize>| -> Result<Vec<(String, String, String, String)>, rusqlite::Error> {
        let limit_sql = match sql_limit {
            Some(l) => format!(" LIMIT {l} OFFSET {offset}"),
            None => String::new(),
        };
        let sql = format!(
            "SELECT platform, handle, slug, data FROM findings WHERE {where_sql} ORDER BY json_extract(data, '$.program'), slug{limit_sql}"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(param_list.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    };

    let (raw_rows, total): (Vec<(String, String, String, String)>, i64) = if let Some(bucket) = &sev_filter {
        let all = fetch(None).map_err(db_err)?;
        let filtered: Vec<(String, String, String, String)> = all
            .into_iter()
            .filter(|(_, _, _, data)| {
                let v = parse_data(data);
                let raw = v.get("severity").cloned().unwrap_or(Value::Null);
                let norm = normalize_severity(&raw);
                norm.get("bucket").and_then(|b| b.as_str()) == Some(bucket.as_str())
            })
            .collect();
        let total = filtered.len() as i64;
        let page: Vec<_> = filtered.into_iter().skip(offset).take(limit).collect();
        (page, total)
    } else {
        let page = fetch(Some(limit)).map_err(db_err)?;
        let total_sql = format!("SELECT COUNT(*) FROM findings WHERE {where_sql}");
        let mut tstmt = conn.prepare(&total_sql).map_err(db_err)?;
        let total: i64 = tstmt
            .query_row(rusqlite::params_from_iter(param_list.iter()), |r| r.get(0))
            .map_err(db_err)?;
        (page, total)
    };

    let items: Vec<Value> = raw_rows
        .iter()
        .map(|(p, h, s, d)| project_finding(p, h, s, d))
        .collect();
    Ok(Json(json!({ "count": items.len(), "total": total, "findings": items })))
}

fn finding_detail_value(platform: &str, handle: &str, slug: &str, data: &str) -> Value {
    let mut v = parse_data(data);
    let raw = v.get("severity").cloned().unwrap_or(Value::Null);
    let norm = normalize_severity(&raw);
    if let Value::Object(ref mut m) = v {
        m.insert("platform".into(), json!(platform));
        m.insert("handle".into(), json!(handle));
        m.insert("slug".into(), json!(slug));
        m.insert("severity_normalized".into(), norm);
        m.insert("severity_raw".into(), raw);
    }
    v
}

async fn finding_detail(
    State(st): State<AppState>,
    Path((platform, handle, slug)): Path<(String, String, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let conn = open(&st.db_path)?;
    let data: Option<String> = conn
        .query_row(
            "SELECT data FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3",
            params![platform, handle, slug],
            |r| r.get(0),
        )
        .ok();
    match data {
        Some(d) => Ok(Json(finding_detail_value(&platform, &handle, &slug, &d))),
        None => Err(err(StatusCode::NOT_FOUND, "finding not found")),
    }
}

async fn finding_by_id(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let conn = open(&st.db_path)?;
    let row: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT platform, handle, slug, data FROM findings WHERE json_extract(data, '$.id') = ?1 LIMIT 1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .ok();
    match row {
        Some((p, h, s, d)) => Ok(Json(finding_detail_value(&p, &h, &s, &d))),
        None => Err(err(StatusCode::NOT_FOUND, "finding not found")),
    }
}

#[derive(Deserialize, Default)]
struct HuntsQuery {
    state: Option<String>,
    program: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn list_hunts(
    State(st): State<AppState>,
    Query(q): Query<HuntsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let conn = open(&st.db_path)?;
    let limit = q.limit.unwrap_or(500).clamp(1, 5000);
    let offset = q.offset.unwrap_or(0).max(0);
    let mut clauses = vec!["1=1".to_string()];
    let mut param_list: Vec<String> = Vec::new();
    if let Some(v) = &q.state {
        clauses.push("json_extract(data, '$.state') = ?".into());
        param_list.push(v.clone());
    }
    if let Some(v) = &q.program {
        clauses.push("json_extract(data, '$.program') = ?".into());
        param_list.push(v.clone());
    }
    let where_sql = clauses.join(" AND ");
    let sql = format!(
        "SELECT name, data FROM hunts WHERE {where_sql} ORDER BY json_extract(data, '$.date') DESC, name LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(param_list.iter()), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let mut items = Vec::new();
    for row in rows {
        let (name, data) = row.map_err(db_err)?;
        let v = parse_data(&data);
        let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
        items.push(json!({
            "name": name,
            "id": get("id"),
            "date": get("date"),
            "program": get("program"),
            "state": get("state"),
            "asset": get("asset"),
            "batch": get("batch"),
            "summary": get("summary"),
        }));
    }
    let total_sql = format!("SELECT COUNT(*) FROM hunts WHERE {where_sql}");
    let mut tstmt = conn.prepare(&total_sql).map_err(db_err)?;
    let total: i64 = tstmt
        .query_row(rusqlite::params_from_iter(param_list.iter()), |r| r.get(0))
        .map_err(db_err)?;

    let mut by_state_sql = "SELECT json_extract(data, '$.state') AS s, COUNT(*) FROM hunts WHERE 1=1".to_string();
    let mut by_params: Vec<String> = Vec::new();
    if let Some(v) = &q.program {
        by_state_sql.push_str(" AND json_extract(data, '$.program') = ?");
        by_params.push(v.clone());
    }
    by_state_sql.push_str(" GROUP BY s");
    let mut bstmt = conn.prepare(&by_state_sql).map_err(db_err)?;
    let brows = bstmt
        .query_map(rusqlite::params_from_iter(by_params.iter()), |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(db_err)?;
    let mut by_state: BTreeMap<String, i64> = BTreeMap::new();
    for row in brows {
        let (s, n) = row.map_err(db_err)?;
        by_state.insert(s.unwrap_or_else(|| "(none)".to_string()), n);
    }
    Ok(Json(json!({
        "count": items.len(),
        "total": total,
        "by_state": by_state,
        "hunts": items,
    })))
}

// ---- lanes proxy (zb serve MCP lane_list) ----

fn short(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    t.trim().to_string()
}

fn call_lane_list(serve_url: &str, token_file: &str) -> Result<Value, String> {
    let token_raw = std::fs::read_to_string(token_file)
        .map_err(|_| "cannot read serve token file".to_string())?;
    let token = token_raw.trim();
    if token.is_empty() {
        return Err("serve token file is empty".to_string());
    }
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "lane_list", "arguments": {} }
    })
    .to_string();
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(20))
        .timeout_write(Duration::from_secs(10))
        .build();
    let resp = agent
        .post(serve_url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/json")
        .set("Accept", "application/json, text/event-stream")
        .send_string(&payload);
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("zb serve returned HTTP {code}"));
        }
        Err(ureq::Error::Transport(e)) => {
            eprintln!("zb-web-api: lane_list transport error: {e}");
            return Err("cannot reach zb serve".to_string());
        }
    };
    let status = resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("zb serve returned HTTP {status}"));
    }
    let content_type = resp
        .header("content-type")
        .unwrap_or("")
        .to_string()
        .to_ascii_lowercase();
    let mut body = String::new();
    resp.into_reader()
        .read_to_string(&mut body)
        .map_err(|e| format!("cannot read zb serve response: {e}"))?;
    let rpc_text: String = if content_type.contains("text/event-stream") {
        match body
            .lines()
            .find_map(|l| l.strip_prefix("data:").map(|d| d.trim().to_string()))
        {
            Some(d) => d,
            None => return Err("zb serve sent an empty event stream".to_string()),
        }
    } else {
        body
    };
    let rpc: Value = serde_json::from_str(&rpc_text)
        .map_err(|_| "zb serve sent malformed JSON-RPC".to_string())?;
    if let Some(eobj) = rpc.get("error") {
        let msg = eobj
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown error");
        return Err(format!("zb serve error: {}", short(msg, 200)));
    }
    let result = rpc
        .get("result")
        .ok_or_else(|| "zb serve response had no result".to_string())?;
    let text = result
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .and_then(|c| c.get("text"))
        .and_then(|t| t.as_str())
        .ok_or_else(|| "zb serve result had no text content".to_string())?;
    if result.get("isError").and_then(|b| b.as_bool()).unwrap_or(false) {
        return Err(format!("lane_list failed: {}", short(text, 200)));
    }
    let mut lanes: Value = serde_json::from_str(text)
        .map_err(|_| "lane_list output was not JSON".to_string())?;
    if let Value::Array(items) = &mut lanes {
        for item in items.iter_mut() {
            if let Some(claim) = item.get_mut("claim") {
                if let Value::Object(ref mut m) = claim {
                    m.remove("nonce");
                }
            }
        }
    }
    Ok(lanes)
}

async fn list_lanes(
    State(st): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let serve_url = st.serve_url.clone();
    let token_file = st.token_file.clone();
    let joined = tokio::task::spawn_blocking(move || call_lane_list(&serve_url, &token_file)).await;
    let lanes = match joined {
        Ok(Ok(v)) => v,
        Ok(Err(msg)) => return Err(err(StatusCode::BAD_GATEWAY, msg)),
        Err(_) => return Err(err(StatusCode::BAD_GATEWAY, "lane_list call failed")),
    };
    let count = lanes.as_array().map(|a| a.len()).unwrap_or(0);
    Ok(Json(json!({ "count": count, "lanes": lanes })))
}

#[tokio::main]
async fn main() {
    let (db_path, store_mode) = resolve_db();
    let serve_url = std::env::var("ZUBUG_SERVE_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:7700/mcp".to_string());
    let token_file = default_token_file();
    let state = AppState {
        db_path: db_path.clone(),
        store_mode: store_mode.clone(),
        serve_url,
        token_file,
    };
    let cors = CorsLayer::new()
        .allow_origin([axum::http::HeaderValue::from_static(
            "http://127.0.0.1:5173",
        )])
        .allow_methods([axum::http::Method::GET]);
    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/stats", get(stats))
        .route("/api/programs", get(list_programs))
        .route("/api/programs/{platform}/{handle}", get(program_detail))
        .route("/api/findings", get(list_findings))
        .route("/api/findings/by-id/{id}", get(finding_by_id))
        .route("/api/findings/{platform}/{handle}/{slug}", get(finding_detail))
        .route("/api/hunts", get(list_hunts))
        .route("/api/lanes", get(list_lanes))
        .layer(cors)
        .with_state(state);
    let port: u16 = std::env::var("ZUBUG_WEB_API_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3100);
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => l,
        Err(e) => panic!("bind 127.0.0.1:{port}: {e}"),
    };
    eprintln!("zb-web-api on http://127.0.0.1:{port} (db: {db_path}, store_mode: {store_mode})");
    axum::serve(listener, app).await.expect("serve");
}
