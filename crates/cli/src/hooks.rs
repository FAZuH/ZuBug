use serde_json::{Map, Value};
use zb_core::review::{latest_round, verdict_token, VIDEO_REVIEWS};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::confined::read_text_within;
use crate::secrets::refuse_secrets;
use crate::store::{actor_name, split_program_ref, Store};
use crate::util::*;

pub const HOOK_TIMEOUT_SECS: u64 = 10;
pub const HOOK_FAILED_EVENT: &str = "hook_failed";

const PAYOUT_BANDS: &[&str] = &["low", "medium", "high", "critical"];

#[derive(Clone, Debug, PartialEq)]
enum HookKind {
    Command(Vec<String>),
    Discord { url_env: String },
}

#[derive(Clone, Debug)]
struct ParsedHook {
    index: usize,
    matchers: Vec<String>,
    kind: HookKind,
}

fn valid_matcher(entry: &str) -> bool {
    if entry.is_empty() || entry.chars().any(|c| c.is_whitespace()) {
        return false;
    }
    if entry == "*" {
        return true;
    }
    if entry.contains('*') {
        return false;
    }
    if let Some((left, right)) = entry.split_once(':') {
        return !left.is_empty()
            && !right.is_empty()
            && !right.contains(':')
            && left
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && right
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    }
    entry
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn valid_env_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap();
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn resolve_matchers(obj: &Map<String, Value>) -> Option<Vec<String>> {
    let has_event = obj.contains_key("event");
    let has_events = obj.contains_key("events");
    if has_event == has_events {
        return None;
    }
    if has_event {
        let entry = obj.get("event")?.as_str()?;
        if !valid_matcher(entry) {
            return None;
        }
        return Some(vec![entry.to_string()]);
    }
    let arr = obj.get("events")?.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for entry in arr {
        let entry = entry.as_str()?;
        if !valid_matcher(entry) {
            return None;
        }
        out.push(entry.to_string());
    }
    Some(out)
}

fn parse_one_hook(index: usize, value: &Value) -> Option<ParsedHook> {
    let obj = value.as_object()?;
    let hook_type = obj.get("type")?.as_str()?;
    let matchers = resolve_matchers(obj)?;
    let kind = match hook_type {
        "command" => {
            let unknown: Vec<String> = obj
                .keys()
                .filter(|k| !["event", "events", "type", "command"].contains(&k.as_str()))
                .cloned()
                .collect();
            if !unknown.is_empty() {
                return None;
            }
            let argv = obj.get("command")?.as_array()?;
            if argv.is_empty() {
                return None;
            }
            let mut command = Vec::new();
            for part in argv {
                let part = part.as_str()?;
                if part.is_empty() || part.contains('\0') {
                    return None;
                }
                command.push(part.to_string());
            }
            HookKind::Command(command)
        }
        "discord" => {
            let unknown: Vec<String> = obj
                .keys()
                .filter(|k| !["event", "events", "type", "preset", "url_env"].contains(&k.as_str()))
                .cloned()
                .collect();
            if !unknown.is_empty() {
                return None;
            }
            if obj.get("preset")?.as_str()? != "discord" {
                return None;
            }
            let url_env = obj.get("url_env")?.as_str()?;
            if !valid_env_name(url_env) {
                return None;
            }
            HookKind::Discord {
                url_env: url_env.to_string(),
            }
        }
        _ => return None,
    };
    Some(ParsedHook {
        index,
        matchers,
        kind,
    })
}

pub fn hook_config_problems(config: &Value) -> Vec<String> {
    let Some(obj) = config.as_object() else {
        return vec![];
    };
    let Some(hooks) = obj.get("hooks") else {
        return vec![];
    };
    let mut problems = vec![];
    let arr = match hooks {
        Value::Array(arr) => arr,
        _ => {
            problems.push("config.json: hooks must be a list".to_string());
            return problems;
        }
    };
    for (index, entry) in arr.iter().enumerate() {
        let name = format!("config.json: hooks[{}]", index);
        let Some(eobj) = entry.as_object() else {
            problems.push(format!("{} must be an object", name));
            continue;
        };
        let hook_type = match eobj.get("type") {
            Some(Value::String(s)) if s == "command" || s == "discord" => s.clone(),
            _ => {
                problems.push(format!("{}: type must be \"command\" or \"discord\"", name));
                continue;
            }
        };
        let allowed: &[&str] = if hook_type == "command" {
            &["event", "events", "type", "command"]
        } else {
            &["event", "events", "type", "preset", "url_env"]
        };
        let mut unknown: Vec<String> = eobj
            .keys()
            .filter(|k| !allowed.contains(&k.as_str()))
            .map(|k| name_text_str(k))
            .collect();
        unknown.sort();
        if !unknown.is_empty() {
            problems.push(format!(
                "{} has unknown key(s): {}",
                name,
                unknown.join(", ")
            ));
        }
        let has_event = eobj.contains_key("event");
        let has_events = eobj.contains_key("events");
        if has_event && has_events {
            problems.push(format!("{}: set only one of event and events", name));
        } else if !has_event && !has_events {
            problems.push(format!("{}: event is required (or events)", name));
        } else if has_event {
            match eobj.get("event") {
                Some(Value::String(s)) if valid_matcher(s) => {}
                _ => problems.push(format!(
                    "{}: event must be a non-empty event name, \"*\", or \"<event>:<state>\"",
                    name
                )),
            }
        } else {
            match eobj.get("events") {
                Some(Value::Array(items)) if !items.is_empty() => {
                    for (i, item) in items.iter().enumerate() {
                        match item {
                            Value::String(s) if valid_matcher(s) => {}
                            _ => problems.push(format!(
                                "{}: events[{}] must be a non-empty event name, \"*\", or \"<event>:<state>\"",
                                name, i
                            )),
                        }
                    }
                }
                _ => problems.push(format!("{}: events must be a non-empty list", name)),
            }
        }
        if hook_type == "command" {
            match eobj.get("command") {
                Some(Value::Array(argv)) if !argv.is_empty() => {
                    for (i, part) in argv.iter().enumerate() {
                        match part {
                            Value::String(s) if !s.is_empty() && !s.contains('\0') => {}
                            _ => problems.push(format!(
                                "{}: command[{}] must be a non-empty string",
                                name, i
                            )),
                        }
                    }
                }
                _ => problems.push(format!(
                    "{}: command must be a non-empty list of strings (argv; no shell string form)",
                    name
                )),
            }
        } else {
            match eobj.get("preset") {
                Some(Value::String(s)) if s == "discord" => {}
                _ => problems.push(format!("{}: preset must be \"discord\"", name)),
            }
            match eobj.get("url_env") {
                Some(Value::String(s)) if valid_env_name(s) => {}
                _ => problems.push(format!(
                    "{}: url_env must be an environment variable name (the webhook URL itself is never stored in config)",
                    name
                )),
            }
        }
    }
    problems
}

fn parse_hooks(config: &Value) -> Vec<ParsedHook> {
    let Some(arr) = config.get("hooks").and_then(|v| v.as_array()) else {
        return vec![];
    };
    arr.iter()
        .enumerate()
        .filter_map(|(index, entry)| parse_one_hook(index, entry))
        .collect()
}

fn matcher_matches(matchers: &[String], event_name: &str, event_record: &Value) -> bool {
    let state_to = event_record
        .get("data")
        .and_then(|d| d.get("state_to"))
        .and_then(|v| v.as_str());
    matchers.iter().any(|m| {
        m == "*"
            || m == event_name
            || matches!(state_to, Some(state) if *m == format!("{}:{}", event_name, state))
    })
}

fn record_hook_failed(
    store: &Store,
    program_ref: &str,
    event_record: &Value,
    hook_index: usize,
    error: &str,
) {
    let Ok((platform, handle)) = split_program_ref(program_ref) else {
        return;
    };
    if !store.program_exists(&platform, &handle) {
        return;
    }
    let for_event = get_str(event_record, "event").unwrap_or_default();
    let mut record = make_obj(vec![
        ("ts", Value::String(utc_now())),
        ("event", Value::String(HOOK_FAILED_EVENT.to_string())),
        ("actor", Value::String(actor_name())),
        (
            "data",
            make_obj(vec![
                ("hook_index", Value::from(hook_index as i64)),
                ("for_event", Value::String(for_event)),
                ("error", Value::String(error.to_string())),
            ]),
        ),
    ]);
    if let Some(finding) = get_str(event_record, "finding") {
        if let Ok(obj) = obj_mut(&mut record) {
            obj.insert("finding".to_string(), Value::String(finding));
        }
    }
    if refuse_secrets(&record).is_ok() {
        let _ = store.append_event_record(program_ref, &record);
    }
}

fn run_command_hook(
    argv: &[String],
    store: &Store,
    program_ref: &str,
    event_name: &str,
    payload_json: &str,
) -> Result<(), String> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .env("ZB_EVENT_JSON", payload_json)
        .env("ZB_EVENT", event_name)
        .env("ZB_STORE_ROOT", store.root.display().to_string())
        .env("ZB_PROGRAM", program_ref)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run command: {}", os_error_text(&e)))?;
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = payload_json.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let deadline = Instant::now() + Duration::from_secs(HOOK_TIMEOUT_SECS);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(match status.code() {
                    Some(code) => format!("command exited with code {}", code),
                    None => "command terminated by signal".to_string(),
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    // Direct child only: grandchildren are not killed on timeout.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("command timed out after {}s", HOOK_TIMEOUT_SECS));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                return Err(format!("waiting for command failed: {}", os_error_text(&e)));
            }
        }
    }
}

fn run_discord_hook(
    store: &Store,
    program_ref: &str,
    event_record: &Value,
    url_env: &str,
) -> Result<(), String> {
    let Some(slug) = get_str(event_record, "finding").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let url = std::env::var(url_env)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("webhook env var {} is not set", url_env))?;
    let full_ref = format!("{}/{}", program_ref, slug);
    let (path, finding) = store
        .load_finding(&full_ref)
        .map_err(|_| "finding record not found for discord hook".to_string())?;
    let program = store.load_program(program_ref).map(|(_, v)| v).ok();
    let dir: &Path = &path;
    let evidence_rel = dir
        .strip_prefix(&store.root)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| full_ref.clone());
    let excerpt = read_form_excerpt(dir);
    let video_next = video_review_next(dir);
    let ts = get_str(event_record, "ts").unwrap_or_default();
    let payload = render_discord_payload(
        &finding,
        program.as_ref(),
        &evidence_rel,
        excerpt.as_deref(),
        video_next.as_deref(),
        &ts,
    );
    let body = serde_json::to_string(&payload)
        .unwrap_or_else(|_| "{}".to_string())
        .into_bytes();
    crate::net::http_post_json(&store.root, &url, &body, HOOK_TIMEOUT_SECS)?;
    Ok(())
}

pub fn dispatch_hooks(store: &Store, program_ref: &str, event_record: &Value) {
    let Some(event_name) = get_str(event_record, "event") else {
        return;
    };
    if event_name.is_empty() || event_name == HOOK_FAILED_EVENT {
        return;
    }
    let Ok(config) = crate::misc::load_config(store) else {
        return;
    };
    let hooks = parse_hooks(&config);
    if hooks.is_empty() {
        return;
    }
    let payload_json = compact_json(event_record);
    for hook in &hooks {
        if !matcher_matches(&hook.matchers, &event_name, event_record) {
            continue;
        }
        let result = match &hook.kind {
            HookKind::Command(argv) => {
                run_command_hook(argv, store, program_ref, &event_name, &payload_json)
            }
            HookKind::Discord { url_env } => {
                run_discord_hook(store, program_ref, event_record, url_env)
            }
        };
        if let Err(error) = result {
            record_hook_failed(store, program_ref, event_record, hook.index, &error);
        }
    }
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn form_section(text: &str, wanted: &str) -> Option<String> {
    let mut in_fence = false;
    let mut capturing = false;
    let mut found = false;
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            if capturing {
                out.push(line.to_string());
            }
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && trimmed.starts_with("## ") {
            let heading = trimmed[3..]
                .trim()
                .trim_end_matches('#')
                .trim()
                .to_lowercase();
            capturing = heading == wanted;
            if capturing {
                found = true;
            }
            continue;
        }
        if capturing {
            out.push(line.to_string());
        }
    }
    if found {
        Some(out.join("\n"))
    } else {
        None
    }
}

pub fn form_excerpt(text: &str) -> Option<String> {
    for heading in ["summary", "description"] {
        if let Some(section) = form_section(text, heading) {
            let collapsed = collapse_ws(&section);
            if !collapsed.is_empty() {
                return Some(collapsed);
            }
        }
    }
    None
}

fn video_review_next(dir: &Path) -> Option<String> {
    let (latest, _blockers) = latest_round(dir, VIDEO_REVIEWS, "video-review");
    let (round, raw) = latest?;
    let rel = format!("{}/{}/REVIEW.md", VIDEO_REVIEWS, raw);
    let text = match read_text_within(dir, &rel) {
        Ok(text) => text,
        Err(_) => return Some(format!("Video review round {} REVIEW.md missing", round)),
    };
    match verdict_token(&text) {
        Some(verdict) if verdict == "PASS" => None,
        Some(verdict) if verdict == "REWORK" => {
            Some(format!("Video review round {} REWORK", round))
        }
        Some(verdict)
            if !verdict.is_empty()
                && verdict.len() <= 32
                && verdict.chars().all(|c| {
                    c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | '-')
                }) =>
        {
            Some(format!("Video review round {} verdict {}", round, verdict))
        }
        _ => Some(format!("Video review round {} verdict malformed", round)),
    }
}
fn read_form_excerpt(dir: &Path) -> Option<String> {
    let path = dir.join("FORM.md");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 1_000_000 {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    form_excerpt(&text)
}

pub fn truncate_chars(text: &str, limit: usize) -> String {
    if limit == 0 {
        return String::new();
    }
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit - 1).collect();
    out.push('…');
    out
}

pub fn strip_findings_prefix(rel: &str) -> String {
    let trimmed = rel.trim();
    let without_dot = trimmed.strip_prefix("./").unwrap_or(trimmed);
    let without_slash = without_dot.trim_start_matches('/');
    without_slash
        .strip_prefix("findings/")
        .unwrap_or(without_slash)
        .to_string()
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

struct DerivedSeverity {
    score_text: String,
    severity_lower: String,
    version: String,
    vector: String,
}

fn derived_cvss(finding: &Value) -> Option<DerivedSeverity> {
    if finding
        .get("severity")
        .and_then(|value| value.as_object())
        .and_then(|obj| obj.get("type"))
        .and_then(|value| value.as_str())
        == Some("cvss")
    {
        let view = crate::severity::view(finding).ok()?;
        view.score.as_f64()?;
        let band = view
            .band
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| view.level.clone());
        return Some(DerivedSeverity {
            score_text: python_str(&view.score),
            severity_lower: band,
            version: view.version.clone().unwrap_or_default(),
            vector: view.vector.clone().unwrap_or_default(),
        });
    }
    let kind = get_str(finding, "severity_type")?;
    let version_hint = kind.strip_prefix("cvss-")?.to_string();
    let vector = get_str(finding, "cvss_vector").filter(|s| !s.trim().is_empty())?;
    let payload = crate::cvss::score_cvss_vector(&vector, Some(&version_hint)).ok()?;
    Some(DerivedSeverity {
        score_text: python_str(&payload["score"]),
        severity_lower: payload["severity"].as_str()?.to_string(),
        version: payload["version"].as_str()?.to_string(),
        vector: payload["vector"].as_str()?.to_string(),
    })
}

fn text_band_key(finding: &Value) -> Option<String> {
    match finding.get("severity_type") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if s == "text" => {}
        _ => return None,
    }
    let severity = match finding.get("severity") {
        Some(Value::Object(obj)) if obj.get("type").and_then(|v| v.as_str()) == Some("text") => {
            obj.get("value")?.as_str()?.trim().to_lowercase()
        }
        _ => get_str(finding, "severity")?.trim().to_lowercase(),
    };
    if PAYOUT_BANDS.contains(&severity.as_str()) {
        Some(severity)
    } else {
        None
    }
}

fn commafy(value: i128) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let digits = value.unsigned_abs().to_string();
    let bytes = digits.as_bytes();
    let mut out = String::new();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*b as char);
    }
    format!("{}{}", sign, out)
}

fn format_money_number(number: &serde_json::Number) -> String {
    if let Some(i) = number.as_i64() {
        return format!("${}", commafy(i as i128));
    }
    if let Some(u) = number.as_u64() {
        return format!("${}", commafy(u as i128));
    }
    let Some(f) = number.as_f64() else {
        return "$0".to_string();
    };
    if !f.is_finite() {
        return "$0".to_string();
    }
    if f.fract() == 0.0 && f.abs() < 9.0e15 {
        return format!("${}", commafy(f as i128));
    }
    let raw = format!("{:.2}", f);
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    let (sign, rest) = match trimmed.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", trimmed),
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((int_part, frac_part)) => (int_part, format!(".{}", frac_part)),
        None => (rest, String::new()),
    };
    let int_value: i128 = int_part.parse().unwrap_or(0);
    format!("{}${}{}", sign, commafy(int_value), frac_part)
}

fn format_band_value(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => Some(format_money_number(number)),
        Value::Array(items) => {
            let numbers: Vec<&serde_json::Number> =
                items.iter().filter_map(|item| item.as_number()).collect();
            match numbers.len() {
                0 => None,
                1 => Some(format_money_number(numbers[0])),
                _ => {
                    let first = numbers.first().unwrap();
                    let last = numbers.last().unwrap();
                    if first == last {
                        Some(format_money_number(first))
                    } else {
                        Some(format!(
                            "{}-{}",
                            format_money_number(first),
                            format_money_number(last)
                        ))
                    }
                }
            }
        }
        _ => None,
    }
}

fn estimate_amount(finding: &Value, program: Option<&Value>, band_key: &str) -> Option<String> {
    let program = program?;
    if program.get("offers_bounties") == Some(&Value::Bool(false)) {
        return None;
    }
    let rows = program.get("payout")?.get("rows")?.as_array()?;
    if rows.is_empty() {
        return None;
    }
    let scope: &[Value] = program
        .get("scope")
        .and_then(|v| v.as_array())
        .map_or(&[], Vec::as_slice);
    let verdict = get_str(finding, "asset")
        .filter(|s| !s.trim().is_empty())
        .map(|asset| crate::scope::judge(scope, &asset));
    // No estimate when a scope row refuses the asset. One that no row covers
    // still falls back to a single payout row.
    if verdict.iter().any(|v| v.stated_reasons().next().is_some()) {
        return None;
    }
    let mapped_row = verdict.and_then(|verdict| {
        let payout_row = verdict
            .hits
            .deciding
            .first()
            .and_then(|r| r.get("payout_row"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())?;
        rows.iter()
            .find(|r| r.get("name").and_then(|v| v.as_str()) == Some(payout_row))
    });
    let row: &Value = match mapped_row {
        Some(row) => row,
        None if rows.len() == 1 => &rows[0],
        None => return None,
    };
    format_band_value(row.get(band_key)?)
}

fn severity_color(band_lower: Option<&str>) -> u32 {
    match band_lower {
        Some("critical") => 0xED4245,
        Some("high") => 0xFF4500,
        Some("medium") => 0xFFD700,
        Some("low") => 0x57F287,
        _ => 0x95A5A6,
    }
}

fn program_url(program: Option<&Value>, platform: &str, handle: &str) -> Option<String> {
    if let Some(url) = program.and_then(|p| get_str(p, "url")) {
        let url = url.trim();
        if (url.starts_with("https://") || url.starts_with("http://"))
            && !url
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, ')' | ']' | '<' | '>'))
        {
            return Some(url.to_string());
        }
    }
    let safe_handle = !handle.is_empty()
        && handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !safe_handle {
        return None;
    }
    match platform.to_lowercase().as_str() {
        "hackerone" => Some(format!("https://hackerone.com/{}", handle)),
        "bugcrowd" => Some(format!("https://bugcrowd.com/engagements/{}", handle)),
        "yeswehack" => Some(format!("https://yeswehack.com/programs/{}", handle)),
        _ => None,
    }
}

fn next_parts(finding: &Value, program: Option<&Value>, video_next: Option<&str>) -> Vec<String> {
    let mut parts: Vec<String> = vec![];
    if let Some(poc) = finding.get("poc").filter(|v| v.is_object()) {
        let verdict = get_str(poc, "verdict").unwrap_or_default();
        if !verdict.trim().is_empty() && verdict != "PASS" {
            parts.push(format!("PoC verdict {}", verdict.trim()));
        }
        if get_str(poc, "tier").as_deref() == Some("needs_validation") {
            parts.push("PoC tier needs_validation".to_string());
        }
    }
    if let Some(rows) = finding
        .get("compliance")
        .and_then(|c| c.get("rows"))
        .and_then(|v| v.as_array())
    {
        let mut flagged: Vec<String> = vec![];
        for (index, row) in rows.iter().enumerate() {
            if row.get("status").and_then(|v| v.as_str()) == Some("FLAG") {
                let n = row
                    .get("n")
                    .and_then(|v| v.as_i64())
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| (index + 1).to_string());
                flagged.push(n);
            }
        }
        if !flagged.is_empty() {
            parts.push(format!("Compliance FLAG on rule(s) {}", flagged.join(", ")));
        }
    }
    if let Some(video) = video_next.filter(|s| !s.trim().is_empty()) {
        parts.push(video.to_string());
    }
    if let Some(scan) = finding
        .get("draft_receipt")
        .and_then(|d| d.get("scan_outcome"))
        .and_then(|v| v.as_str())
    {
        if let Some(n) = scan
            .strip_prefix("hits:")
            .and_then(|n| n.trim().parse::<i64>().ok())
        {
            if n > 0 {
                parts.push(format!("Draft scan hits:{}", n));
            }
        }
    }
    if let Some(gate) = program.and_then(|p| p.get("gate")) {
        match gate.get("state").and_then(|v| v.as_str()) {
            Some("blocked") => parts.push("Program gate blocked".to_string()),
            Some("ruled_out") => parts.push("Program gate ruled out".to_string()),
            _ => {}
        }
    }
    parts
}

fn finding_excerpt_text(finding: &Value, excerpt: Option<&str>) -> Option<String> {
    if let Some(text) = excerpt {
        let collapsed = collapse_ws(text);
        if !collapsed.is_empty() {
            return Some(collapsed);
        }
    }
    for key in ["summary", "description"] {
        if let Some(text) = get_str(finding, key) {
            let collapsed = collapse_ws(&text);
            if !collapsed.is_empty() {
                return Some(collapsed);
            }
        }
    }
    let root_cause = finding
        .get("report")
        .and_then(|r| r.get("fingerprint"))
        .and_then(|f| f.get("root_cause"))
        .and_then(|v| v.as_str())?;
    let collapsed = collapse_ws(root_cause);
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

pub fn render_discord_payload(
    finding: &Value,
    program: Option<&Value>,
    evidence_rel: &str,
    excerpt: Option<&str>,
    video_next: Option<&str>,
    ts: &str,
) -> Value {
    let derived = derived_cvss(finding);
    let text_band = text_band_key(finding);
    let color_band: Option<String> = match &derived {
        Some(d) => Some(d.severity_lower.clone()),
        None => text_band.clone(),
    };
    let payout_band: Option<String> = match &derived {
        Some(d) => {
            if PAYOUT_BANDS.contains(&d.severity_lower.as_str()) {
                Some(d.severity_lower.clone())
            } else {
                None
            }
        }
        None => text_band.clone(),
    };

    let mut fields: Vec<(String, String)> = vec![];
    if let Some(d) = &derived {
        fields.push((
            "Severity".to_string(),
            format!(
                "{} {} (CVSS {})\n{}",
                d.score_text,
                capitalize_first(&d.severity_lower),
                d.version,
                d.vector
            ),
        ));
    }

    let mut content: Option<String> = None;
    if let Some(program_value) = program {
        if let Some(band_key) = &payout_band {
            if let Some(amount) = estimate_amount(finding, Some(program_value), band_key) {
                content = Some(amount.clone());
                fields.push((
                    "Band".to_string(),
                    format!("{}; {}", capitalize_first(band_key), amount),
                ));
            }
        }
    }

    if let Some(text) = finding_excerpt_text(finding, excerpt) {
        fields.push(("Finding".to_string(), truncate_chars(&text, 300)));
    }

    let finding_program = get_str(finding, "program").unwrap_or_default();
    let (finding_platform, finding_handle) = match finding_program.split_once('/') {
        Some((p, h)) => (p.to_string(), h.to_string()),
        None => (String::new(), finding_program.clone()),
    };
    let platform = program
        .and_then(|p| get_str(p, "platform"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(finding_platform);
    let handle = program
        .and_then(|p| get_str(p, "handle"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(finding_handle);
    if !platform.is_empty() || !handle.is_empty() {
        let main = if platform.is_empty() {
            handle.clone()
        } else if handle.is_empty() {
            platform.clone()
        } else {
            format!("{}/{}", platform, handle)
        };
        let state = program
            .and_then(|p| get_str(p, "state"))
            .filter(|s| !s.trim().is_empty());
        let safe_main = main
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'));
        let value = match (program_url(program, &platform, &handle), safe_main) {
            (Some(url), true) => match &state {
                Some(state) => format!("[{}]({}) ({})", main, url, state),
                None => format!("[{}]({})", main, url),
            },
            _ => match &state {
                Some(state) => format!("{} ({})", main, state),
                None => main.clone(),
            },
        };
        fields.push(("Program".to_string(), value));
    }

    let evidence_raw = if !evidence_rel.trim().is_empty() {
        evidence_rel.to_string()
    } else {
        let program_ref = get_str(finding, "program").unwrap_or_default();
        let id = get_str(finding, "id").unwrap_or_default();
        if !program_ref.is_empty() && !id.is_empty() {
            format!("{}/{}", program_ref, id)
        } else {
            String::new()
        }
    };
    let evidence = strip_findings_prefix(&evidence_raw);
    if !evidence.trim().is_empty() {
        fields.push(("Evidence".to_string(), evidence));
    }

    let next = next_parts(finding, program, video_next);
    if !next.is_empty() {
        fields.push(("Next".to_string(), next.join("; ")));
    }

    let title_raw = get_str(finding, "title")
        .unwrap_or_default()
        .trim()
        .to_string();
    let title = truncate_chars(&title_raw, 256);
    let footer_text_raw = if ts.trim().is_empty() {
        "OpenCode Agent".to_string()
    } else {
        format!("OpenCode Agent • {}", ts.trim())
    };
    let footer_text = truncate_chars(&footer_text_raw, 2048);
    let content_text = content.map(|c| truncate_chars(&c, 2000));

    for (_, value) in fields.iter_mut() {
        *value = truncate_chars(value, 1024);
    }
    loop {
        let total: usize = title.chars().count()
            + footer_text.chars().count()
            + fields
                .iter()
                .map(|(name, value)| name.chars().count() + value.chars().count())
                .sum::<usize>();
        if total <= 6000 {
            break;
        }
        let excess = total - 6000;
        let Some((_, longest)) = fields
            .iter_mut()
            .max_by_key(|(_, value)| value.chars().count())
        else {
            break;
        };
        let longest_len = longest.chars().count();
        if longest_len == 0 {
            break;
        }
        let new_len = longest_len.saturating_sub(excess);
        *longest = truncate_chars(longest, new_len);
    }

    fields.retain(|(_, value)| !value.is_empty());
    let mut embed = Map::new();
    if !title.is_empty() {
        embed.insert("title".to_string(), Value::String(title));
    }
    embed.insert(
        "color".to_string(),
        Value::from(severity_color(color_band.as_deref()) as u64),
    );
    let fields_json: Vec<Value> = fields
        .into_iter()
        .map(|(name, value)| {
            make_obj(vec![
                ("name", Value::String(name)),
                ("value", Value::String(value)),
                ("inline", Value::Bool(false)),
            ])
        })
        .collect();
    embed.insert("fields".to_string(), Value::Array(fields_json));
    embed.insert(
        "footer".to_string(),
        make_obj(vec![("text", Value::String(footer_text))]),
    );

    let mut payload = Map::new();
    if let Some(content) = content_text.filter(|c| !c.is_empty()) {
        payload.insert("content".to_string(), Value::String(content));
    }
    payload.insert(
        "embeds".to_string(),
        Value::Array(vec![Value::Object(embed)]),
    );
    Value::Object(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TS: &str = "2026-12-13T00:00:00Z";

    fn finding() -> Value {
        json!({
            "id": "cache-poison",
            "program": "hackerone/acme",
            "title": "Cache poisoning lets attackers fixate sessions",
            "state": "verified",
            "asset": "api.acme.com",
            "severity_type": "cvss-3.1",
            "cvss_vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
            "severity": null
        })
    }

    fn program() -> Value {
        json!({
            "platform": "hackerone",
            "handle": "acme",
            "name": "Acme",
            "url": null,
            "state": "open",
            "offers_bounties": true,
            "scope": [{"asset": "api.acme.com", "bounty": true, "submission": true, "payout_row": "Core"}],
            "payout": {
                "rows": [{"name": "Core", "use_range": false, "low": 100, "medium": 500, "high": 2000, "critical": 5000}],
                "source": "https://hackerone.com/acme",
                "fetched_at": "2026-01-01T00:00:00Z"
            },
            "gate": {}
        })
    }

    fn embed(payload: &Value) -> Value {
        payload["embeds"][0].clone()
    }

    fn field(payload: &Value, name: &str) -> Option<String> {
        embed(payload)["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .and_then(|f| f["value"].as_str())
            .map(|s| s.to_string())
    }

    fn field_names(payload: &Value) -> Vec<String> {
        embed(payload)["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn discord_full_data_payload() {
        let payload = render_discord_payload(
            &finding(),
            Some(&program()),
            "findings/hackerone/acme/cache-poison",
            Some("Sessions can be fixated by a poisoned cache entry."),
            None,
            TS,
        );
        assert_eq!(payload["content"], "$2,000");
        let e = embed(&payload);
        assert_eq!(e["title"], "Cache poisoning lets attackers fixate sessions");
        assert_eq!(e["color"], 0xFF4500);
        assert_eq!(
            field(&payload, "Severity").unwrap(),
            "8.8 High (CVSS 3.1)\nCVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H"
        );
        assert_eq!(field(&payload, "Band").unwrap(), "High; $2,000");
        assert_eq!(
            field(&payload, "Finding").unwrap(),
            "Sessions can be fixated by a poisoned cache entry."
        );
        assert_eq!(
            field(&payload, "Program").unwrap(),
            "[hackerone/acme](https://hackerone.com/acme) (open)"
        );
        assert_eq!(
            field(&payload, "Evidence").unwrap(),
            "hackerone/acme/cache-poison"
        );
        assert!(!field_names(&payload).iter().any(|n| n == "Next"));
        assert_eq!(e["footer"]["text"], "OpenCode Agent • 2026-12-13T00:00:00Z");
    }

    #[test]
    fn discord_missing_cvss_text_severity_still_bands_but_no_severity_field() {
        let mut f = finding();
        f.as_object_mut().unwrap().insert(
            "severity_type".to_string(),
            Value::String("text".to_string()),
        );
        f.as_object_mut()
            .unwrap()
            .insert("cvss_vector".to_string(), Value::Null);
        f.as_object_mut()
            .unwrap()
            .insert("severity".to_string(), Value::String("medium".to_string()));
        let payload = render_discord_payload(&f, Some(&program()), "", None, None, TS);
        assert_eq!(payload["content"], "$500");
        assert_eq!(field(&payload, "Band").unwrap(), "Medium; $500");
        assert!(field(&payload, "Severity").is_none());
        assert_eq!(embed(&payload)["color"], 0xFFD700);
    }

    #[test]
    fn discord_no_severity_data_omits_severity_band_and_content() {
        let mut f = finding();
        f.as_object_mut().unwrap().insert(
            "severity_type".to_string(),
            Value::String("text".to_string()),
        );
        f.as_object_mut()
            .unwrap()
            .insert("cvss_vector".to_string(), Value::Null);
        let payload = render_discord_payload(&f, Some(&program()), "", None, None, TS);
        assert!(payload.get("content").is_none());
        assert!(field(&payload, "Band").is_none());
        assert!(field(&payload, "Severity").is_none());
        assert_eq!(embed(&payload)["color"], 0x95A5A6);
    }

    #[test]
    fn discord_missing_payout_omits_content_and_band() {
        let mut p = program();
        p.as_object_mut()
            .unwrap()
            .insert("payout".to_string(), json!({"rows": []}));
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert!(payload.get("content").is_none());
        assert!(field(&payload, "Band").is_none());
        assert!(field(&payload, "Severity").is_some());
    }

    #[test]
    fn discord_vdp_offers_false_omits_estimate_even_with_rows() {
        let mut p = program();
        p.as_object_mut()
            .unwrap()
            .insert("offers_bounties".to_string(), Value::Bool(false));
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert!(payload.get("content").is_none());
        assert!(field(&payload, "Band").is_none());
    }

    #[test]
    fn discord_range_band_and_single_end_range() {
        let mut p = program();
        p["payout"]["rows"][0]["high"] = json!([500, 2000]);
        p["payout"]["rows"][0]["use_range"] = Value::Bool(true);
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert_eq!(payload["content"], "$500-$2,000");
        assert_eq!(field(&payload, "Band").unwrap(), "High; $500-$2,000");

        p["payout"]["rows"][0]["high"] = json!([Value::Null, 2000]);
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert_eq!(payload["content"], "$2,000");
    }

    #[test]
    fn discord_ambiguous_payout_rows_omit_estimate_without_asset_mapping() {
        let mut f = finding();
        f.as_object_mut().unwrap().remove("asset");
        let mut p = program();
        p["payout"]["rows"].as_array_mut().unwrap().push(json!({
            "name": "Other", "use_range": false, "low": 1, "medium": 2, "high": 3, "critical": 4
        }));
        let payload = render_discord_payload(&f, Some(&p), "", None, None, TS);
        assert!(payload.get("content").is_none());
        assert!(field(&payload, "Band").is_none());
    }

    /// Two payout rows, so that only the scope row can name the band.
    fn program_with_scope(scope: Value) -> Value {
        let mut p = program();
        p["scope"] = scope;
        p["payout"]["rows"].as_array_mut().unwrap().push(json!({
            "name": "Other", "use_range": false, "low": 1, "medium": 2, "high": 3, "critical": 4
        }));
        p
    }

    #[test]
    fn discord_estimate_reads_the_covering_wildcard_row() {
        let p = program_with_scope(
            json!([{"asset": "*.acme.com", "bounty": true, "payout_row": "Core"}]),
        );
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert_eq!(field(&payload, "Band").unwrap(), "High; $2,000");
    }

    #[test]
    fn discord_omits_the_estimate_of_an_asset_the_scope_refuses() {
        for scope in [
            json!([{"asset": "api.acme.com", "bounty": false, "payout_row": "Core"}]),
            json!([
                {"asset": "api.acme.com", "bounty": true, "payout_row": "Core"},
                {"asset": "*", "bounty": true, "excluded_assets": ["api.acme.com"]}
            ]),
        ] {
            let p = program_with_scope(scope);
            let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
            assert!(field(&payload, "Band").is_none(), "{}", p["scope"]);
        }
    }

    #[test]
    fn discord_single_payout_row_fallback_when_asset_unmapped() {
        let mut p = program();
        p["scope"][0]["payout_row"] = Value::Null;
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert_eq!(payload["content"], "$2,000");
        assert_eq!(field(&payload, "Band").unwrap(), "High; $2,000");
    }

    #[test]
    fn discord_unmapped_asset_with_multiple_rows_omits_estimate() {
        let mut p = program();
        p["scope"][0]["payout_row"] = Value::Null;
        p["payout"]["rows"].as_array_mut().unwrap().push(json!({
            "name": "Other", "use_range": false, "low": 1, "medium": 2, "high": 3, "critical": 4
        }));
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert!(payload.get("content").is_none());
        assert!(field(&payload, "Band").is_none());
    }
    #[test]
    fn discord_long_title_and_excerpt_truncated() {
        let mut f = finding();
        f.as_object_mut()
            .unwrap()
            .insert("title".to_string(), Value::String("x".repeat(300)));
        let excerpt = "word ".repeat(200);
        let payload = render_discord_payload(&f, Some(&program()), "", Some(&excerpt), None, TS);
        let embed_value = embed(&payload);
        let title = embed_value["title"].as_str().unwrap();
        assert_eq!(title.chars().count(), 256);
        assert!(title.ends_with('…'));
        let finding_field = field(&payload, "Finding").unwrap();
        assert!(finding_field.chars().count() <= 300);
        assert!(finding_field.ends_with('…'));
    }

    #[test]
    fn discord_next_exception_present_and_usual_path_absent() {
        let mut f = finding();
        f.as_object_mut().unwrap().insert(
            "poc".to_string(),
            json!({"verdict": "BLOCKED", "tier": "A"}),
        );
        f.as_object_mut().unwrap().insert(
            "compliance".to_string(),
            json!({"version": 1, "verdict": "x", "rows": [
                {"n": 1, "status": "PASS", "evidence": "e", "checked_at": "2026-01-01"},
                {"n": 3, "status": "FLAG", "evidence": "e", "checked_at": "2026-01-01"}
            ]}),
        );
        let payload = render_discord_payload(&f, Some(&program()), "", None, None, TS);
        let next = field(&payload, "Next").unwrap();
        assert!(next.contains("PoC verdict BLOCKED"), "{}", next);
        assert!(next.contains("Compliance FLAG on rule(s) 3"), "{}", next);

        let mut ok = finding();
        ok.as_object_mut()
            .unwrap()
            .insert("poc".to_string(), json!({"verdict": "PASS", "tier": "A"}));
        let payload = render_discord_payload(&ok, Some(&program()), "", None, None, TS);
        assert!(field(&payload, "Next").is_none());
    }

    #[test]
    fn discord_next_video_review_signal() {
        let payload = render_discord_payload(
            &finding(),
            Some(&program()),
            "",
            None,
            Some("Video review round 2 REWORK"),
            TS,
        );
        assert_eq!(
            field(&payload, "Next").unwrap(),
            "Video review round 2 REWORK"
        );
    }
    #[test]
    fn discord_next_program_gate_blocked() {
        let mut p = program();
        p.as_object_mut()
            .unwrap()
            .insert("gate".to_string(), json!({"state": "blocked"}));
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert_eq!(field(&payload, "Next").unwrap(), "Program gate blocked");
    }

    #[test]
    fn discord_program_url_derivation() {
        let mut p = program();
        p.as_object_mut().unwrap().insert(
            "url".to_string(),
            Value::String("https://example.com/acme".to_string()),
        );
        let payload = render_discord_payload(&finding(), Some(&p), "", None, None, TS);
        assert_eq!(
            field(&payload, "Program").unwrap(),
            "[hackerone/acme](https://example.com/acme) (open)"
        );

        let p2 = json!({"platform": "bugcrowd", "handle": "acme-bounty", "url": null, "state": "open", "offers_bounties": false, "scope": [], "payout": {"rows": []}, "gate": {}});
        let payload = render_discord_payload(&finding(), Some(&p2), "", None, None, TS);
        assert_eq!(
            field(&payload, "Program").unwrap(),
            "[bugcrowd/acme-bounty](https://bugcrowd.com/engagements/acme-bounty) (open)"
        );

        let p_yes = json!({"platform": "yeswehack", "handle": "acme", "url": null, "state": "open", "offers_bounties": false, "scope": [], "payout": {"rows": []}, "gate": {}});
        let payload = render_discord_payload(&finding(), Some(&p_yes), "", None, None, TS);
        assert_eq!(
            field(&payload, "Program").unwrap(),
            "[yeswehack/acme](https://yeswehack.com/programs/acme) (open)"
        );

        let p3 = json!({"platform": "custom", "handle": "thing", "url": null, "state": "paused", "offers_bounties": false, "scope": [], "payout": {"rows": []}, "gate": {}});
        let payload = render_discord_payload(&finding(), Some(&p3), "", None, None, TS);
        assert_eq!(field(&payload, "Program").unwrap(), "custom/thing (paused)");
    }

    #[test]
    fn discord_evidence_prefix_stripped() {
        assert_eq!(
            strip_findings_prefix("findings/hackerone/acme/cache-poison"),
            "hackerone/acme/cache-poison"
        );
        assert_eq!(
            strip_findings_prefix("/findings/hackerone/acme/cache-poison"),
            "hackerone/acme/cache-poison"
        );
        assert_eq!(
            strip_findings_prefix("hackerone/acme/cache-poison"),
            "hackerone/acme/cache-poison"
        );
        let payload = render_discord_payload(
            &finding(),
            Some(&program()),
            "findings/hackerone/acme/cache-poison",
            None,
            None,
            TS,
        );
        assert_eq!(
            field(&payload, "Evidence").unwrap(),
            "hackerone/acme/cache-poison"
        );
    }

    #[test]
    fn discord_finding_excerpt_fallback_chain() {
        let mut f = finding();
        f.as_object_mut().unwrap().insert(
            "summary".to_string(),
            Value::String("Record summary text.".to_string()),
        );
        let payload = render_discord_payload(&f, Some(&program()), "", None, None, TS);
        assert_eq!(field(&payload, "Finding").unwrap(), "Record summary text.");

        let mut f2 = finding();
        f2.as_object_mut().unwrap().insert(
            "report".to_string(),
            json!({"fingerprint": {"root_cause": "Unsanitized cache key"}}),
        );
        let payload = render_discord_payload(&f2, Some(&program()), "", None, None, TS);
        assert_eq!(field(&payload, "Finding").unwrap(), "Unsanitized cache key");
    }

    #[test]
    fn form_excerpt_prefers_summary_then_description() {
        let text = "# T\n\n## Summary\n\nFirst\nline here.\n\n## Description\n\nLonger text.\n";
        assert_eq!(form_excerpt(text).unwrap(), "First line here.");
        let text2 = "## Summary\n\n\n## Description\n\nDesc text.\n";
        assert_eq!(form_excerpt(text2).unwrap(), "Desc text.");
        assert!(form_excerpt("no sections\n").is_none());
    }

    #[test]
    fn truncate_chars_counts_unicode_chars() {
        let text = "é".repeat(300);
        let out = truncate_chars(&text, 256);
        assert_eq!(out.chars().count(), 256);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn hook_matcher_transition_and_wildcard() {
        let event = json!({"event": "finding_set", "data": {"state_to": "verified"}});
        assert!(matcher_matches(
            &["finding_set".to_string()],
            "finding_set",
            &event
        ));
        assert!(matcher_matches(
            &["finding_set:verified".to_string()],
            "finding_set",
            &event
        ));
        assert!(!matcher_matches(
            &["finding_set:poc_verified".to_string()],
            "finding_set",
            &event
        ));
        assert!(matcher_matches(&["*".to_string()], "gate_check", &event));
    }

    #[test]
    fn hook_config_valid_and_problems() {
        let valid = json!({"hooks": [
            {"event": "finding_set:verified", "type": "command", "command": ["/bin/true"]},
            {"events": ["finding_set", "gate_check"], "type": "discord", "preset": "discord", "url_env": "ZB_DISCORD_WEBHOOK_URL"}
        ]});
        assert!(
            hook_config_problems(&valid).is_empty(),
            "{:?}",
            hook_config_problems(&valid)
        );
        assert!(crate::misc::config_problems(&valid).is_empty());

        let bad = json!({"hooks": [
            {"event": "finding_set", "type": "discord", "preset": "discord", "url_env": "ZB_DISCORD_WEBHOOK_URL", "url": "https://example.invalid/SECRETVALUE123"},
            {"event": "finding_set", "type": "command", "command": "/bin/true"},
            {"type": "command", "command": ["/bin/true"]},
            {"event": "x", "events": ["y"], "type": "command", "command": ["/bin/true"]},
            {"event": "x", "type": "nope"}
        ]});
        let problems = hook_config_problems(&bad);
        let joined = problems.join("\n");
        assert!(joined.contains("unknown key(s): url"), "{}", joined);
        assert!(!joined.contains("SECRETVALUE123"), "{}", joined);
        assert!(
            joined.contains("command must be a non-empty list"),
            "{}",
            joined
        );
        assert!(joined.contains("event is required"), "{}", joined);
        assert!(
            joined.contains("only one of event and events"),
            "{}",
            joined
        );
        assert!(joined.contains("type must be"), "{}", joined);

        let missing_env =
            json!({"hooks": [{"event": "*", "type": "discord", "preset": "discord"}]});
        assert!(hook_config_problems(&missing_env)
            .iter()
            .any(|p| p.contains("url_env")));
        let not_list = json!({"hooks": {"event": "finding_set"}});
        assert_eq!(
            hook_config_problems(&not_list),
            vec!["config.json: hooks must be a list".to_string()]
        );
    }

    #[tear_pbt::test]
    fn discord_renderer_invariants_property() {
        use tear_pbt::prelude::*;
        let title_gen = gens::string().max_len(400);
        let excerpt_gen = gens::string().max_len(600);
        let amount_gen =
            gens::constant_from([None, Some(0i64), Some(500), Some(2000), Some(120000)]);
        let verdict_gen = gens::constant_from(["PASS", "BLOCKED", "NEEDS_APPROVAL"]);
        let evidence_gen = gens::constant_from([
            "findings/hackerone/acme/zslug9",
            "hackerone/acme/zslug9",
            "",
        ]);
        property(
            gens::tuple((
                title_gen,
                excerpt_gen,
                amount_gen,
                gens::bool(),
                gens::bool(),
                verdict_gen,
                evidence_gen,
            )),
            |_cx,
             (title, excerpt, amount, use_range, offers, verdict, evidence): (
                String,
                String,
                Option<i64>,
                bool,
                bool,
                &str,
                &str,
            )| {
                let high = match amount {
                    None => Value::Null,
                    Some(a) if use_range => json!([a, a + 1000]),
                    Some(a) => json!(a),
                };
                let finding_value = json!({
                    "id": "zslug9",
                    "program": "hackerone/acme",
                    "title": title,
                    "state": "verified",
                    "asset": "api.acme.com",
                    "severity_type": "cvss-3.1",
                    "cvss_vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
                    "severity": null,
                    "poc": {"verdict": verdict, "tier": "A"}
                });
                let program_value = json!({
                    "platform": "hackerone",
                    "handle": "acme",
                    "url": null,
                    "state": "open",
                    "offers_bounties": offers,
                    "scope": [{"asset": "api.acme.com", "bounty": true, "payout_row": "Core"}],
                    "payout": {"rows": [{"name": "Core", "use_range": use_range, "low": 100, "medium": 500, "high": high, "critical": 9000}]},
                    "gate": {}
                });
                let payload =
                    render_discord_payload(&finding_value, Some(&program_value), &evidence, Some(&excerpt), None, TS);
                let e = embed(&payload);
                let fields = e["fields"].as_array().unwrap().clone();
                prop_assert!(fields.len() <= 25);
                if let Some(t) = e.get("title").and_then(|v| v.as_str()) {
                    prop_assert!(t.chars().count() <= 256);
                    prop_assert!(!t.starts_with("zslug9"));
                }
                for f in &fields {
                    prop_assert!(f["name"].as_str().unwrap().chars().count() <= 1024);
                    prop_assert!(f["value"].as_str().unwrap().chars().count() <= 1024);
                    prop_assert!(!f["value"].as_str().unwrap().is_empty());
                }
                let total: usize = e
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(|t| t.chars().count())
                    .unwrap_or(0)
                    + e["footer"]["text"].as_str().unwrap().chars().count()
                    + fields
                        .iter()
                        .map(|f| {
                            f["name"].as_str().unwrap().chars().count()
                                + f["value"].as_str().unwrap().chars().count()
                        })
                        .sum::<usize>();
                prop_assert!(total <= 6000, "total {}", total);

                let expected_amount = offers && amount.is_some();
                prop_assert_eq!(payload.get("content").is_some(), expected_amount);
                prop_assert_eq!(field(&payload, "Band").is_some(), expected_amount);
                prop_assert!(field(&payload, "Severity").is_some());

                let expected_finding = !excerpt.trim().is_empty();
                prop_assert_eq!(field(&payload, "Finding").is_some(), expected_finding);
                if let Some(v) = field(&payload, "Finding") {
                    prop_assert!(v.chars().count() <= 300);
                }

                let evidence_out = field(&payload, "Evidence").unwrap();
                prop_assert!(!evidence_out.starts_with("findings/"));
                let expected_evidence = if evidence.is_empty() {
                    "hackerone/acme/zslug9".to_string()
                } else {
                    strip_findings_prefix(&evidence)
                };
                prop_assert_eq!(evidence_out, expected_evidence);

                prop_assert_eq!(field(&payload, "Next").is_some(), verdict != "PASS");
            },
        )
        .example((
            "A clear title here".to_string(),
            "Some excerpt text".to_string(),
            Some(2000i64),
            false,
            true,
            "PASS",
            "findings/hackerone/acme/zslug9",
        ))
        .example((
            "x".repeat(350),
            "y".repeat(550),
            Some(500i64),
            true,
            true,
            "BLOCKED",
            "",
        ))
        .example((
            "".to_string(),
            "".to_string(),
            None,
            false,
            false,
            "PASS",
            "hackerone/acme/zslug9",
        ))
        .check();
    }
}
