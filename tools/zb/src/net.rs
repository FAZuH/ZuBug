use serde_json::{Map, Value};
use std::io::Write;
use std::process::{Command, Stdio};

use crate::util::*;

pub const USER_AGENT: &str = "zb/1";
pub const H1_GRAPHQL: &str = "https://hackerone.com/graphql";

pub fn http_request(url: &str, data: Option<&[u8]>, content_type: Option<&str>) -> Res<String> {
    let mut cmd = Command::new("curl");
    cmd.arg("-sS")
        .arg("-L")
        .arg("--max-time")
        .arg("30")
        .arg("-A")
        .arg(USER_AGENT)
        .arg("-w")
        .arg("\n__ZB_HTTP_CODE__:%{http_code}")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ct) = content_type {
        cmd.arg("-H").arg(format!("Content-Type: {}", ct));
    }
    if data.is_some() {
        cmd.arg("-X").arg("POST").arg("--data-binary").arg("@-");
    }
    cmd.arg("--").arg(url);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(format!(
                "cannot reach {}: curl is not installed",
                url_text(url)
            ));
        }
        Err(e) => {
            return zb_err(format!(
                "cannot reach {}: {}",
                url_text(url),
                mask_value_str(&os_error_text(&e))
            ))
        }
    };
    if let Some(bytes) = data {
        if let Some(stdin) = child.stdin.as_mut() {
            let _ = stdin.write_all(bytes);
        }
    }
    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => {
            return zb_err(format!(
                "request to {} failed: {}",
                url_text(url),
                os_error_text(&e)
            ))
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    // Split off the marker suffix.
    let marker = "\n__ZB_HTTP_CODE__:";
    let (body, code_str) = match stdout.rfind(marker) {
        Some(idx) => (
            stdout[..idx].to_string(),
            stdout[idx + marker.len()..].trim().to_string(),
        ),
        None => (stdout.clone(), "000".to_string()),
    };
    let code: i64 = code_str.parse().unwrap_or(0);
    if code >= 400 {
        return zb_err(format!("HTTP {} from {}", code, url_text(url)));
    }
    if !output.status.success() || code == 0 {
        let exit_code = output.status.code().unwrap_or(-1);
        return zb_err(format!(
            "cannot reach {}: request failed (curl exit {})",
            url_text(url),
            exit_code
        ));
    }
    Ok(body)
}

pub fn http_get(url: &str) -> Res<String> {
    http_request(url, None, None)
}

const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "tr",
    "table",
    "section",
    "article",
    "header",
    "footer",
    "pre",
    "blockquote",
    "hr",
];

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let semi = rest[idx..].find(';');
        match semi {
            Some(rel) if rel <= 12 => {
                let ent = &rest[idx + 1..idx + rel];
                let decoded: Option<String> = match ent {
                    "amp" => Some("&".to_string()),
                    "lt" => Some("<".to_string()),
                    "gt" => Some(">".to_string()),
                    "quot" => Some("\"".to_string()),
                    "apos" => Some("'".to_string()),
                    "nbsp" => Some("\u{a0}".to_string()),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    _ if ent.starts_with('#') => ent[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string()),
                    _ => None,
                };
                match decoded {
                    Some(d) => {
                        out.push_str(&d);
                        rest = &rest[idx + rel + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &rest[idx + 1..];
                    }
                }
            }
            _ => {
                out.push('&');
                rest = &rest[idx + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn html_to_text(html: &str) -> String {
    let mut parts: Vec<String> = vec![];
    let mut skip: i32 = 0;
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        if lt > 0 && skip == 0 {
            parts.push(decode_entities(&rest[..lt]));
        }
        let Some(gt_rel) = rest[lt..].find('>') else {
            break;
        };
        let tag_raw = &rest[lt + 1..lt + gt_rel];
        let tag_trimmed = tag_raw.trim();
        let (closing, name_part) = if let Some(stripped) = tag_trimmed.strip_prefix('/') {
            (true, stripped)
        } else {
            (false, tag_trimmed)
        };
        let name: String = name_part
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if name == "script" || name == "style" {
            if closing {
                skip = (skip - 1).max(0);
            } else {
                skip += 1;
            }
        } else if BLOCK_TAGS.contains(&name.as_str()) {
            parts.push("\n".to_string());
        }
        rest = &rest[lt + gt_rel + 1..];
    }
    if skip == 0 && !rest.is_empty() {
        parts.push(decode_entities(rest));
    }
    // Python logic: strip lines, drop leading/repeated blank lines
    let joined: String = parts.concat();
    let mut out: Vec<String> = vec![];
    for line in joined.split('\n') {
        let stripped = line.trim().to_string();
        if stripped.is_empty()
            && (out.is_empty() || out.last().map(|l: &String| l.is_empty()).unwrap_or(false))
        {
            continue;
        }
        out.push(stripped);
    }
    out.join("\n").trim().to_string()
}

fn band_value(node: &Value, key: &str, use_range: bool) -> Value {
    let value = node.get(key).cloned().unwrap_or(Value::Null);
    if value.is_null() {
        return Value::Null;
    }
    if use_range {
        let minimum = node
            .get(&format!("{}_minimum", key))
            .cloned()
            .unwrap_or(Value::Null);
        return Value::Array(vec![minimum, value]);
    }
    value
}

pub fn map_h1_payout_rows(team: &Value) -> Vec<Value> {
    let table = team.get("bounty_table").cloned().unwrap_or(Value::Null);
    let edges = table
        .get("bounty_table_rows")
        .and_then(|t| t.get("edges"))
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rows = vec![];
    for edge in edges.iter() {
        let node = edge.get("node").cloned().unwrap_or(Value::Null);
        let use_range = value_is_truthy(node.get("use_range"));
        let mut row = make_obj(vec![
            ("name", node.get("name").cloned().unwrap_or(Value::Null)),
            ("use_range", Value::Bool(use_range)),
            ("low", band_value(&node, "low", use_range)),
            ("medium", band_value(&node, "medium", use_range)),
            ("high", band_value(&node, "high", use_range)),
            ("critical", band_value(&node, "critical", use_range)),
        ]);
        let all_none = ["low", "medium", "high", "critical"]
            .iter()
            .all(|k| row.get(*k).map(|v| v.is_null()).unwrap_or(true));
        if all_none {
            continue;
        }
        let scope_asset = node
            .get("structured_scope")
            .and_then(|sc| sc.get("asset_identifier"))
            .cloned()
            .unwrap_or(Value::Null);
        if value_is_truthy(Some(&scope_asset)) {
            row.as_object_mut()
                .map(|o| o.insert("_scope_asset".to_string(), scope_asset));
        }
        rows.push(row);
    }
    rows
}

pub fn payout_row_for_scope(node: &Value, rows: &[Value]) -> Value {
    // Fallback order: API link, reverse scope link, the only row, then a
    // bracketed row-name token in the instruction text. None = unmapped.
    let linked = node
        .get("bounty_table_rows")
        .and_then(|t| t.get("edges"))
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default();
    for edge in linked.iter() {
        let name = edge
            .get("node")
            .and_then(|n| n.get("name"))
            .cloned()
            .unwrap_or(Value::Null);
        if rows.iter().any(|r| r.get("name") == Some(&name)) {
            return name;
        }
    }
    let asset = node.get("asset_identifier").cloned().unwrap_or(Value::Null);
    for row in rows {
        if row.get("_scope_asset") == Some(&asset) {
            return row.get("name").cloned().unwrap_or(Value::Null);
        }
    }
    if rows.len() == 1 {
        return rows[0].get("name").cloned().unwrap_or(Value::Null);
    }
    let instruction = node
        .get("instruction")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let lower_instruction = instruction.to_lowercase();
    for row in rows {
        if let Some(name) = row.get("name").and_then(|v| v.as_str()) {
            if !name.is_empty() && lower_instruction.contains(&format!("[{}]", name.to_lowercase()))
            {
                return Value::String(name.to_string());
            }
        }
    }
    Value::Null
}

pub fn map_scopes(structured: Option<&Value>, payout_rows: &[Value]) -> Vec<Value> {
    let mut scopes = vec![];
    let edges = structured
        .and_then(|s| s.get("edges"))
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default();
    for edge in edges.iter() {
        let node = edge.get("node").cloned().unwrap_or(Value::Null);
        let Some(asset) = node
            .get("asset_identifier")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
        else {
            continue;
        };
        if asset.is_empty() || value_is_truthy(node.get("archived_at")) {
            continue;
        }
        let bounty_v = node
            .get("eligible_for_bounty")
            .cloned()
            .unwrap_or(Value::Null);
        let bounty = if bounty_v.is_null() {
            Value::Null
        } else {
            Value::Bool(value_is_truthy(Some(&bounty_v)))
        };
        let submission_v = node
            .get("eligible_for_submission")
            .cloned()
            .unwrap_or(Value::Null);
        let submission = if submission_v.is_null() {
            Value::Null
        } else {
            Value::Bool(value_is_truthy(Some(&submission_v)))
        };
        let max_severity_v = node.get("max_severity").cloned().unwrap_or(Value::Null);
        let max_severity = if value_is_truthy(Some(&max_severity_v)) {
            Value::String(python_str(&max_severity_v).to_lowercase())
        } else {
            Value::Null
        };
        let instruction = node
            .get("instruction")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        scopes.push(make_obj(vec![
            ("asset", Value::String(asset)),
            (
                "type",
                node.get("asset_type").cloned().unwrap_or(Value::Null),
            ),
            ("bounty", bounty),
            ("submission", submission),
            ("max_severity", max_severity),
            ("payout_row", payout_row_for_scope(&node, payout_rows)),
            ("instruction", Value::String(instruction)),
        ]));
    }
    scopes
}

pub const H1_STATES: &[(&str, &str)] = &[
    ("open", "open"),
    ("paused", "paused"),
    ("disabled", "closed"),
    ("closed", "closed"),
];

pub fn clean_payout_rows(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let mut clean = Map::new();
            if let Some(row_obj) = row.as_object() {
                for (k, v) in row_obj.iter() {
                    if !k.starts_with('_') {
                        clean.insert(k.clone(), v.clone());
                    }
                }
            }
            Value::Object(clean)
        })
        .collect()
}

pub fn payout_value(source: &str, rows: Vec<Value>, fetched_at: &str) -> Value {
    make_obj(vec![
        ("rows", Value::Array(rows)),
        ("source", Value::String(source.to_string())),
        ("fetched_at", Value::String(fetched_at.to_string())),
    ])
}

pub fn derive_offers_bounties(scopes: &[Value]) -> Option<bool> {
    if scopes.is_empty() {
        return None;
    }
    if scopes
        .iter()
        .any(|s| s.get("bounty") == Some(&Value::Bool(true)))
    {
        return Some(true);
    }
    if scopes
        .iter()
        .all(|s| s.get("bounty") == Some(&Value::Bool(false)))
    {
        return Some(false);
    }
    None
}

pub fn apply_h1_team(record: &mut Value, team: &Value, fetched_at: Option<&str>) {
    let state_raw = team
        .get("submission_state")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let state = H1_STATES
        .iter()
        .find(|(k, _)| *k == state_raw)
        .map(|(_, v)| *v);
    let Some(obj) = record.as_object_mut() else {
        return;
    };
    if let Some(s) = state {
        obj.insert("state".to_string(), Value::String(s.to_string()));
    }
    for (team_key, rec_key) in [
        ("offers_bounties", "offers_bounties"),
        ("i_must_verify_identity_to_submit", "idv_required"),
        ("formatted_bounties_paid_last_90_days", "paid_90d"),
    ] {
        if let Some(v) = team.get(team_key) {
            if !v.is_null() {
                obj.insert(rec_key.to_string(), v.clone());
            }
        }
    }
    let payout_rows = map_h1_payout_rows(team);
    let handle_v = if value_is_truthy(team.get("handle")) {
        team.get("handle").cloned().unwrap_or(Value::Null)
    } else {
        obj.get("handle").cloned().unwrap_or(Value::Null)
    };
    let fetched = match fetched_at {
        Some(f) if !f.is_empty() => f.to_string(),
        _ => utc_now(),
    };
    obj.insert(
        "payout".to_string(),
        payout_value(
            &format!("https://hackerone.com/{}", python_str(&handle_v)),
            clean_payout_rows(&payout_rows),
            &fetched,
        ),
    );
    if team
        .get("structured_scopes")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        let scopes = map_scopes(team.get("structured_scopes"), &payout_rows);
        if let Some(derived) = derive_offers_bounties(&scopes) {
            obj.insert("offers_bounties".to_string(), Value::Bool(derived));
        }
        obj.insert("scope".to_string(), Value::Array(scopes));
    }
}

pub fn fetch_h1_team(handle: &str) -> Res<Value> {
    let query_template = "query { team(handle: __HANDLE__) { handle name submission_state offers_bounties formatted_bounties_paid_last_90_days i_must_verify_identity_to_submit policy bounty_table { bounty_table_rows(first: 20) { edges { node { name use_range low low_minimum medium medium_minimum high high_minimum critical critical_minimum structured_scope { asset_identifier } } } } } structured_scopes(first: 500) { edges { node { asset_identifier asset_type eligible_for_bounty eligible_for_submission max_severity archived_at instruction bounty_table_rows(first: 5) { edges { node { name } } } } } } } }";
    let query = query_template.replace("__HANDLE__", &serde_json::to_string(handle).unwrap());
    let mut body_map = Map::new();
    body_map.insert("query".to_string(), Value::String(query));
    let body = serde_json::to_string(&Value::Object(body_map))
        .unwrap()
        .into_bytes();
    let raw = http_request(H1_GRAPHQL, Some(&body), Some("application/json"))?;
    let payload: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return zb_err("hackerone graphql returned invalid JSON"),
    };
    if let Some(errors) = payload.get("errors") {
        if value_is_truthy(Some(errors)) {
            let first = errors
                .as_array()
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or(Value::Null);
            let message = match &first {
                Value::Object(_) => first.get("message").cloned().unwrap_or(Value::Null),
                other => other.clone(),
            };
            return zb_err(format!("hackerone graphql error: {}", python_str(&message)));
        }
    }
    let team = payload
        .get("data")
        .and_then(|d| d.get("team"))
        .cloned()
        .unwrap_or(Value::Null);
    if !team.is_object() {
        return zb_err(format!("hackerone team not found: {}", handle));
    }
    Ok(team)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{new_program, validate_record};
    use serde_json::json;

    fn edge(node: Value) -> Value {
        json!({"node": node})
    }

    fn team() -> Value {
        json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "bounty_table": {
                "bounty_table_rows": {
                    "edges": [
                        edge(json!({"name": "Non-Core", "use_range": false, "low": 50, "medium": 250, "high": 1000, "critical": 2000})),
                        edge(json!({"name": "Core", "use_range": true, "low": 500, "low_minimum": 100, "medium": 3500, "medium_minimum": 500, "high": 8500, "high_minimum": 3500, "critical": 20000, "critical_minimum": 8500})),
                    ]
                }
            },
            "structured_scopes": {
                "edges": [
                    edge(json!({"asset_identifier": "core.example.com", "asset_type": "Domain", "eligible_for_bounty": true, "eligible_for_submission": true, "max_severity": "high", "archived_at": null, "instruction": "[Core]\nCore product"})),
                    edge(json!({"asset_identifier": "docs.example.com", "asset_type": "Domain", "eligible_for_bounty": false, "eligible_for_submission": true, "max_severity": "critical", "instruction": "Docs, no tier tag"})),
                    edge(json!({"asset_identifier": "old.example.com", "asset_type": "Domain", "eligible_for_bounty": true, "archived_at": "2026-01-01T00:00:00Z", "instruction": "[Core] retired"})),
                ]
            }
        })
    }

    #[test]
    fn apply_h1_team_stores_payout_rows_and_maps_scope() {
        let mut record = new_program("hackerone", "acme", vec![]);
        apply_h1_team(&mut record, &team(), Some("2026-12-12T00:00:00Z"));
        validate_record("program", &record).unwrap();
        let rows = record["payout"]["rows"].as_array().unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Non-Core", "Core"]);
        assert_eq!(rows[0]["critical"], json!(2000));
        assert_eq!(rows[1]["critical"], json!([8500, 20000]));
        assert_eq!(record["payout"]["fetched_at"], "2026-12-12T00:00:00Z");
        assert_eq!(record["payout"]["source"], "https://hackerone.com/acme");
        assert!(rows.iter().all(|r| r.get("_scope_asset").is_none()));
        let scopes: std::collections::BTreeMap<String, Value> = record["scope"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["asset"].as_str().unwrap().to_string(), r.clone()))
            .collect();
        let keys: Vec<&str> = scopes.keys().map(|k| k.as_str()).collect();
        assert_eq!(keys, vec!["core.example.com", "docs.example.com"]);
        assert_eq!(scopes["core.example.com"]["payout_row"], "Core");
        assert_eq!(scopes["core.example.com"]["max_severity"], "high");
        assert_eq!(scopes["core.example.com"]["submission"], true);
        assert!(scopes["docs.example.com"]["payout_row"].is_null());
    }

    #[test]
    fn payout_row_falls_back_to_api_link_then_single_row() {
        let rows = map_h1_payout_rows(&json!({
            "bounty_table": {"bounty_table_rows": {"edges": [
                edge(json!({"name": "Core", "low": 10})),
                edge(json!({"name": "Extra", "low": 5})),
            ]}}
        }));
        // API link wins even when the name appears nowhere in the text.
        let linked = json!({"asset_identifier": "a.example.com", "bounty_table_rows": {"edges": [edge(json!({"name": "Extra"}))]}});
        assert_eq!(payout_row_for_scope(&linked, &rows), json!("Extra"));
        // Single-row table maps every scope to that row.
        let single = &rows[..1];
        let plain = json!({"asset_identifier": "b.example.com", "instruction": "plain"});
        assert_eq!(payout_row_for_scope(&plain, single), json!("Core"));
        // Multi-row with no link and no bracket token stays unmapped.
        assert!(payout_row_for_scope(&plain, &rows).is_null());
    }

    #[test]
    fn payout_rows_skip_all_none_bands() {
        let rows = map_h1_payout_rows(&json!({
            "bounty_table": {"bounty_table_rows": {"edges": [
                edge(json!({"name": "Empty"})),
                edge(json!({"name": "Real", "medium": 10})),
            ]}}
        }));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "Real");
    }

    #[test]
    fn apply_h1_team_records_empty_payout_when_bounty_table_has_no_bands() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let bandless = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "bounty_table": {"bounty_table_rows": {"edges": [
                edge(json!({"name": "Empty"})),
            ]}},
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com", "asset_type": "URL", "eligible_for_bounty": true, "eligible_for_submission": true, "max_severity": "high", "instruction": "test"})),
            ]}
        });
        apply_h1_team(&mut record, &bandless, Some("2026-12-12T00:00:00Z"));
        validate_record("program", &record).unwrap();
        assert_eq!(record["payout"]["rows"], json!([]));
        assert_eq!(record["payout"]["source"], "https://hackerone.com/acme");
        assert_eq!(record["payout"]["fetched_at"], "2026-12-12T00:00:00Z");
        assert_eq!(record["scope"][0]["bounty"], true);
        assert_eq!(record["offers_bounties"], true);
    }

    #[test]
    fn apply_h1_team_derives_offers_false_when_no_scope_row_earns_bounty() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com", "eligible_for_bounty": false})),
                edge(json!({"asset_identifier": "www.example.com", "eligible_for_bounty": false})),
            ]}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert_eq!(record["offers_bounties"], false);
    }

    #[test]
    fn apply_h1_team_derives_offers_true_when_any_scope_row_earns_bounty() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": false,
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com", "eligible_for_bounty": false})),
                edge(json!({"asset_identifier": "www.example.com", "eligible_for_bounty": true})),
            ]}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert_eq!(record["offers_bounties"], true);
    }

    #[test]
    fn apply_h1_team_keeps_offers_flag_when_scope_is_empty() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "structured_scopes": {"edges": []}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert_eq!(record["offers_bounties"], true);
        assert_eq!(record["scope"], json!([]));
    }

    #[test]
    fn apply_h1_team_keeps_offers_flag_when_scope_bounty_is_null() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com"})),
            ]}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert!(record["scope"][0]["bounty"].is_null());
        assert_eq!(record["offers_bounties"], true);
    }
}
