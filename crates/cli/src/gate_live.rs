//! The submission-day half of `gate check --live`: the platform's scope as it
//! is now, judged with the hand-set flags of the saved rows. Nothing here
//! writes the program record.

use serde_json::Value;

use crate::net::*;
use crate::secrets::redact;
use crate::util::*;

struct LiveScope {
    source: String,
    rows: Vec<Value>,
    /// What the answer says against the program as a whole.
    program_blockers: Vec<String>,
    /// The public Bugcrowd brief may list target groups instead of targets.
    from_brief: bool,
    /// Why some rows may be missing; no verdict can rest on such a list.
    incomplete: Option<String>,
}

/// Why HackerOne's answer, read as `parsed` rows, may not hold every row.
fn h1_incomplete(team: &Value, parsed: usize) -> Option<String> {
    let edges = team
        .pointer("/structured_scopes/edges")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len);
    match team.pointer("/structured_scopes/pageInfo/hasNextPage") {
        Some(Value::Bool(true)) => Some("HackerOne has more pages".to_string()),
        _ if edges >= H1_SCOPE_CAP => Some(format!("{edges} rows, the most one request returns")),
        Some(Value::Bool(false)) if parsed < edges => {
            Some(format!("{} row(s) could not be read", edges - parsed))
        }
        Some(Value::Bool(false)) => None,
        _ => Some("HackerOne did not say the list is complete".to_string()),
    }
}

pub struct LiveCheck {
    /// Why the live scope refuses the asset.
    pub blockers: Vec<String>,
    /// Why the live scope could not be judged; a person has to.
    pub unverified: Option<String>,
    /// Live rows with the saved hand-set flags, empty when unreadable.
    pub rows: Vec<Value>,
    /// The dated evidence for the gate output and event.
    pub evidence: Value,
}

fn row_name(row: &Value) -> &str {
    row.get("asset").and_then(|v| v.as_str()).unwrap_or("")
}

fn scope_page(platform: &str, handle: &str) -> Option<String> {
    match platform {
        "hackerone" => Some(format!("https://hackerone.com/{handle}/policy_scopes")),
        "bugcrowd" => Some(format!("https://bugcrowd.com/engagements/{handle}")),
        _ => None,
    }
}

fn read_scope(platform: &str, handle: &str) -> Result<LiveScope, String> {
    match platform {
        "hackerone" => {
            let team = fetch_h1_team(handle)?;
            let mut program_blockers = vec![];
            let state = team
                .get("submission_state")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_lowercase();
            if state != "open" {
                program_blockers.push(format!("program state is '{state}', not 'open'"));
            }
            if team.get("offers_bounties") == Some(&Value::Bool(false)) {
                program_blockers.push("offers_bounties is false".to_string());
            }
            let rows = map_scopes(team.get("structured_scopes"), &map_h1_payout_rows(&team));
            Ok(LiveScope {
                source: format!("https://hackerone.com/{handle}"),
                incomplete: h1_incomplete(&team, rows.len()),
                rows,
                program_blockers,
                from_brief: false,
            })
        }
        "bugcrowd" => {
            let (fetched, from_brief) = fetch_bugcrowd(handle)?;
            Ok(LiveScope {
                source: fetched.source,
                rows: fetched.scope_rows,
                program_blockers: vec![],
                from_brief,
                incomplete: None,
            })
        }
        _ => Err(format!("zb cannot read live scope on {platform}")),
    }
}

/// The live rows carrying `excluded_assets` and `exclude_archived` of the
/// saved rows that name the same asset, plus the saved archived rows. A fetch
/// knows none of the hand-set flags.
fn with_saved_flags(live: Vec<Value>, saved: &[Value]) -> Vec<Value> {
    let mut rows: Vec<Value> = live
        .into_iter()
        .map(|mut row| {
            let asset = row_name(&row);
            let same = saved
                .iter()
                .filter(|r| crate::price::same_scope_entry(r, asset));
            let mut excluded: Vec<Value> = vec![];
            let mut no_archived = false;
            for kept in same {
                if let Some(Value::Array(entries)) = kept.get("excluded_assets") {
                    excluded.extend(entries.clone());
                }
                no_archived |= kept.get("exclude_archived") == Some(&Value::Bool(true));
            }
            if let Some(object) = row.as_object_mut() {
                if !excluded.is_empty() {
                    object.insert("excluded_assets".to_string(), Value::Array(excluded));
                }
                if no_archived {
                    object.insert("exclude_archived".to_string(), Value::Bool(true));
                }
            }
            row
        })
        .collect();
    rows.extend(
        saved
            .iter()
            .filter(|r| crate::price::row_is_archived(r))
            .cloned(),
    );
    rows
}

/// What one request for the live scope answered.
pub struct Fetched {
    at: String,
    page: Option<String>,
    scope: Result<LiveScope, String>,
}

/// The network half. It reads nothing of the program record, so the caller
/// can finish it before reading the record it judges and writes.
pub fn fetch(platform: &str, handle: &str) -> Fetched {
    Fetched {
        at: utc_now(),
        page: scope_page(platform, handle),
        scope: read_scope(platform, handle),
    }
}

/// The verdict on `asset`, with the saved rows as they are now.
pub fn judge(fetched: Fetched, saved: &[Value], asset: &str) -> LiveCheck {
    let Fetched { at, page, scope } = fetched;
    let by_hand = format!(
        "open {} and find the row that covers '{}': its exact row, else the narrowest wildcard or owner rows, else the org-level row. It must be live, open to submission, with bounty true, and not exclude the asset",
        page.as_deref().unwrap_or("the program's live scope page"),
        asset
    );
    let mut evidence = make_obj(vec![
        ("fetched_at", Value::String(at)),
        ("tested_asset", Value::String(asset.to_string())),
    ]);
    let mut put = |key: &str, value: Value| {
        if let Some(object) = evidence.as_object_mut() {
            object.insert(key.to_string(), value);
        }
    };
    let mut blockers = vec![];
    let mut rows = vec![];
    let mut unverified = None;
    match scope {
        Err(why) => unverified = Some(redact(&why)),
        Ok(live) => {
            put("source", Value::String(live.source));
            put("rows", Value::from(live.rows.len()));
            blockers = live.program_blockers;
            if live.rows.is_empty() {
                unverified = Some("the live scope is empty".to_string());
            } else if let Some(why) = live.incomplete {
                unverified = Some(format!("the live scope may be truncated: {why}"));
            } else {
                rows = with_saved_flags(live.rows, saved);
                let hits = crate::price::scope_hits(&rows, asset);
                put("match", Value::String(hits.level.to_string()));
                if let Some(row) = hits.deciding.first() {
                    put("covering_row", (*row).clone());
                }
                for row in &hits.deciding {
                    if row.get("submission") == Some(&Value::Bool(false)) {
                        blockers.push(format!(
                            "row '{}' is not eligible for submission",
                            row_name(row)
                        ));
                    }
                }
                if hits.deciding.is_empty() && live.from_brief {
                    unverified = Some(
                        "no target in the public Bugcrowd brief covers the asset, and the brief may list group-level targets only"
                            .to_string(),
                    );
                } else if let Err(reason) = crate::price::gate_scope_row(&rows, asset) {
                    blockers.push(reason);
                }
            }
        }
    }
    let status = if unverified.is_some() {
        put("check_by_hand", Value::String(by_hand));
        "by_hand"
    } else {
        "checked"
    };
    put("status", Value::String(status.to_string()));
    LiveCheck {
        blockers,
        unverified,
        rows,
        evidence,
    }
}

/// The evidence as the one text line of `gate check --live`.
pub fn evidence_line(evidence: &Value) -> String {
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    if let Some(by_hand) = evidence.get("check_by_hand").and_then(|v| v.as_str()) {
        return format!("check by hand: {by_hand}");
    }
    let mut line = format!(
        "live: {} at {}",
        text(evidence, "source"),
        text(evidence, "fetched_at")
    );
    if let Some(row) = evidence.get("covering_row") {
        line.push_str(&format!(
            ", row '{}' ({}) bounty {}",
            row_name(row),
            text(evidence, "match"),
            row.get("bounty").unwrap_or(&Value::Null)
        ));
        let instruction = text(row, "instruction");
        if !instruction.is_empty() {
            let words: Vec<&str> = instruction.split_whitespace().collect();
            line.push_str(&format!(", instruction: {}", words.join(" ")));
        }
    }
    line
}
