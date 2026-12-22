//! Turns CLI output into tool text: nulls and internal keys dropped, lists
//! paged, and every payload capped so one call cannot fill a context window.

use std::collections::HashMap;

use serde_json::{json, Map, Value};

/// Ceiling on one result's text, in bytes (about 10k tokens).
pub(crate) const MAX_TEXT: usize = 40_000;

/// Keys that only the store's own consistency checks read.
const INTERNAL_KEYS: &[&str] = &["view_sha256"];

/// What a finding or hunt search hit keeps of its record.
const HIT_KEYS: &[&str] = &[
    "id",
    "title",
    "program",
    "hunt",
    "state",
    "asset",
    "severity",
    "severity_band",
    "cwe",
    "report_id",
    "duplicate_of",
    "fingerprint",
    "summary",
];

pub(crate) fn strip(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|key, v| !v.is_null() && !INTERNAL_KEYS.contains(&key.as_str()));
            map.values_mut().for_each(strip);
        }
        Value::Array(items) => items.iter_mut().for_each(strip),
        _ => {}
    }
}

/// Largest index at or below `max` that does not split a character.
fn floor_boundary(text: &str, max: usize) -> usize {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

pub(crate) fn cap_text(text: &str) -> String {
    if text.len() <= MAX_TEXT {
        return text.to_string();
    }
    let end = floor_boundary(text, MAX_TEXT);
    format!(
        "{}\n[truncated: {} of {} bytes shown; narrow the request]",
        &text[..end],
        end,
        text.len()
    )
}

fn shorten_strings(value: &mut Value, max: usize) {
    match value {
        Value::String(text) if text.len() > max => {
            let end = floor_boundary(text, max);
            *text = format!("{}…[{} bytes cut]", &text[..end], text.len() - end);
        }
        Value::Object(map) => map.values_mut().for_each(|v| shorten_strings(v, max)),
        Value::Array(items) => items.iter_mut().for_each(|v| shorten_strings(v, max)),
        _ => {}
    }
}

/// Compact JSON that stays valid JSON when long strings have to be cut.
fn fit(mut value: Value, budget: usize) -> (Value, usize) {
    let mut size = value.to_string().len();
    for max in [8_000, 2_000, 500, 120] {
        if size <= budget {
            break;
        }
        shorten_strings(&mut value, max);
        size = value.to_string().len();
    }
    (value, size)
}

/// JSON output stripped and compacted, other text as is. Nothing is cut: for a
/// result the caller can read in windows.
pub(crate) fn whole(stdout: &str) -> String {
    match serde_json::from_str::<Value>(stdout) {
        Ok(mut value @ (Value::Object(_) | Value::Array(_))) => {
            strip(&mut value);
            value.to_string()
        }
        _ => stdout.to_string(),
    }
}

/// JSON output is stripped and compacted; anything else is capped as text.
pub(crate) fn auto(stdout: &str) -> String {
    match serde_json::from_str::<Value>(stdout) {
        Ok(mut value @ (Value::Object(_) | Value::Array(_))) => {
            strip(&mut value);
            cap_text(&fit(value, MAX_TEXT).0.to_string())
        }
        _ => cap_text(stdout),
    }
}

/// Move a lane record's `claim` to the top level, so that `nonce` sits where
/// claiming a named lane puts it. Anything else is returned unchanged.
pub(crate) fn lift_claim(stdout: &str) -> String {
    let Ok(Value::Object(mut record)) = serde_json::from_str::<Value>(stdout) else {
        return stdout.to_string();
    };
    if let Some(Value::Object(claim)) = record.remove("claim") {
        record.extend(claim);
    }
    Value::Object(record).to_string()
}

/// Keep the identifying fields of a finding or hunt hit; ledger entries are
/// already the whole record.
pub(crate) fn slim_hit(hit: &mut Value) {
    if hit.get("kind").and_then(Value::as_str) == Some("ledger") {
        return;
    }
    if let Some(record) = hit.get_mut("record").and_then(Value::as_object_mut) {
        record.retain(|key, _| HIT_KEYS.contains(&key.as_str()));
    }
}

/// One hit list out of several searches. A record found twice is kept once with
/// the fields of both, and the kinds take turns, so the first page shows each of
/// them. `field` keeps only hits that matched in that field.
pub(crate) fn merge_hits(lists: Vec<Vec<Value>>, field: Option<&str>) -> Vec<Value> {
    let mut kinds: Vec<(String, Vec<Value>)> = ["finding", "ledger", "hunt"]
        .map(|kind| (kind.to_string(), vec![]))
        .into();
    let mut seen: HashMap<String, (usize, usize)> = HashMap::new();
    for hit in lists.into_iter().flatten() {
        let text = |key: &str| hit.get(key).and_then(Value::as_str).unwrap_or_default();
        let fields = hit.get("fields").and_then(Value::as_array);
        if field.is_some_and(|f| !fields.is_some_and(|all| all.iter().any(|v| v == f))) {
            continue;
        }
        let kind = text("kind").to_string();
        // Every ledger entry lives in one file, so only its ref tells them apart.
        let place = text(if kind == "ledger" { "ref" } else { "path" });
        let key = format!("{}:{}", kind, place);
        if let Some(&(group, index)) = seen.get(&key) {
            if let Some(all) = kinds[group].1[index]["fields"].as_array_mut() {
                for name in fields.into_iter().flatten() {
                    if !all.contains(name) {
                        all.push(name.clone());
                    }
                }
            }
            continue;
        }
        let group = match kinds.iter().position(|(k, _)| *k == kind) {
            Some(group) => group,
            None => {
                kinds.push((kind, vec![]));
                kinds.len() - 1
            }
        };
        seen.insert(key, (group, kinds[group].1.len()));
        kinds[group].1.push(hit);
    }
    let longest = kinds.iter().map(|(_, hits)| hits.len()).max().unwrap_or(0);
    let mut queues: Vec<_> = kinds
        .into_iter()
        .map(|(_, hits)| hits.into_iter())
        .collect();
    let mut merged = vec![];
    for _ in 0..longest {
        merged.extend(queues.iter_mut().filter_map(Iterator::next));
    }
    merged
}

/// One page of a JSON array as `{total, items, next_offset}`. A page stops
/// early rather than exceed the cap, so it is always complete JSON.
pub(crate) fn page(items: Vec<Value>, offset: usize, limit: usize) -> Value {
    let total = items.len();
    let mut used = 100;
    let mut out: Vec<Value> = vec![];
    for mut item in items.into_iter().skip(offset).take(limit) {
        strip(&mut item);
        let (item, size) = fit(item, MAX_TEXT / 2);
        if !out.is_empty() && used + size + 1 > MAX_TEXT {
            break;
        }
        used += size + 1;
        out.push(item);
    }
    let next = offset.saturating_add(out.len());
    let mut page = Map::new();
    page.insert("total".to_string(), json!(total));
    page.insert("items".to_string(), Value::Array(out));
    if next < total {
        page.insert("next_offset".to_string(), json!(next));
    }
    Value::Object(page)
}

/// A slice of a long text, starting `offset` characters in, with a note on how
/// to read on.
pub(crate) fn window(text: &str, offset: usize) -> (String, Option<String>) {
    let start = text
        .char_indices()
        .nth(offset)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    let rest = &text[start..];
    let end = floor_boundary(rest, MAX_TEXT);
    let shown = &rest[..end];
    if offset == 0 && end == rest.len() {
        return (shown.to_string(), None);
    }
    let next = offset + shown.chars().count();
    let total = text.chars().count();
    let note = if end == rest.len() {
        format!(
            "[characters {}-{} of {}; end]",
            offset.min(total),
            total,
            total
        )
    } else {
        format!(
            "[characters {}-{} of {}; pass offset={} for more]",
            offset, next, total, next
        )
    };
    (shown.to_string(), Some(note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_drops_nulls_and_internal_keys_at_any_depth() {
        let mut value = json!({"a": null, "b": [{"c": null, "view_sha256": "x", "d": 0}], "e": ""});
        strip(&mut value);
        assert_eq!(value, json!({"b": [{"d": 0}], "e": ""}));
    }

    #[test]
    fn page_reports_total_and_next_offset_until_the_end() {
        let items: Vec<Value> = (0..5).map(|n| json!(n)).collect();
        assert_eq!(
            page(items.clone(), 0, 2),
            json!({"total": 5, "items": [0, 1], "next_offset": 2})
        );
        assert_eq!(page(items.clone(), 4, 2), json!({"total": 5, "items": [4]}));
        assert_eq!(page(items, 9, 2), json!({"total": 5, "items": []}));
    }

    #[test]
    fn page_stops_at_the_cap_and_stays_json() {
        let items: Vec<Value> = (0..100).map(|_| json!({"t": "x".repeat(1_000)})).collect();
        let out = page(items, 0, 100);
        let text = out.to_string();
        assert!(text.len() <= MAX_TEXT, "{}", text.len());
        let next = out["next_offset"].as_u64().expect("more pages");
        assert_eq!(out["items"].as_array().unwrap().len() as u64, next);
        assert!(next > 0 && next < 100);
    }

    #[test]
    fn auto_keeps_an_oversized_object_valid_json() {
        let raw = json!({"id": "f", "report_body": "é".repeat(60_000)}).to_string();
        let out = auto(&raw);
        assert!(out.len() <= MAX_TEXT, "{}", out.len());
        let parsed: Value = serde_json::from_str(&out).expect("still JSON");
        assert_eq!(parsed["id"], json!("f"));
        assert!(parsed["report_body"]
            .as_str()
            .unwrap()
            .contains("bytes cut"));
    }

    #[test]
    fn window_walks_a_long_text_without_losing_characters() {
        let text = "é".repeat(MAX_TEXT);
        let mut offset = 0;
        let mut seen = String::new();
        loop {
            let (chunk, note) = window(&text, offset);
            offset += chunk.chars().count();
            seen.push_str(&chunk);
            if !note.map(|n| n.contains("for more")).unwrap_or(false) {
                break;
            }
        }
        assert_eq!(seen, text);
    }
}
