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

pub fn map_scopes(structured: Option<&Value>) -> Vec<Value> {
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
        if asset.is_empty() {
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

pub fn apply_h1_team(record: &mut Value, team: &Value) {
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
    if team
        .get("structured_scopes")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        let scopes = map_scopes(team.get("structured_scopes"));
        obj.insert("scope".to_string(), Value::Array(scopes));
    }
}

pub fn fetch_h1_team(handle: &str) -> Res<Value> {
    let query = format!(
        "query {{ team(handle: {}) {{ handle name submission_state offers_bounties formatted_bounties_paid_last_90_days i_must_verify_identity_to_submit policy structured_scopes(first: 500) {{ edges {{ node {{ asset_identifier asset_type eligible_for_bounty instruction }} }} }} }} }}",
        serde_json::to_string(handle).unwrap()
    );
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
