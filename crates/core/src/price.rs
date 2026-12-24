//! One price resolver: match a finding asset to a program scope row and look
//! its severity up in the program payout table. Shared by `finding list
//! --with-price`, `finding price`, the submission snapshot and the scope
//! checks in `gate check` / `check finding`.

use serde_json::Value;

use crate::store::Store;
use crate::util::*;

fn severity_rank(level: &str) -> usize {
    crate::severity::LEVELS
        .iter()
        .position(|l| *l == level)
        .unwrap_or(crate::severity::LEVELS.len())
}

fn row_asset(row: &Value) -> String {
    row.get("asset")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

/// Anchored glob for scope assets: `*` matches any run, every other
/// character is literal. Inputs are already lowercased.
fn asset_glob_match(pattern: &str, asset: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == asset;
    }
    let mut rest = asset;
    if let Some(first) = parts.first() {
        if !first.is_empty() {
            let Some(stripped) = rest.strip_prefix(first) else {
                return false;
            };
            rest = stripped;
        }
    }
    for part in &parts[1..parts.len() - 1] {
        if part.is_empty() {
            continue;
        }
        let Some(pos) = rest.find(part) else {
            return false;
        };
        rest = &rest[pos + part.len()..];
    }
    match parts.last() {
        Some(last) if !last.is_empty() => rest.ends_with(last),
        _ => true,
    }
}

pub fn row_is_archived(row: &Value) -> bool {
    row.get("archived") == Some(&Value::Bool(true))
}

/// Match one asset to scope rows. Precedence: exact asset, then a wildcard
/// pattern (`*` glob, not the bare org row), then the org-level row (`*` or
/// an empty asset). No fuzzy matches; the first live row at a level wins.
/// Archived rows (archived: true) never match: they stay in the record
/// only so gate exclusions can see that the asset is archived.
pub fn match_scope_row<'a>(rows: &'a [Value], asset: &str) -> (Option<&'a Value>, &'static str) {
    let asset = asset.trim().to_lowercase();
    if asset.is_empty() {
        return (None, "none");
    }
    for row in rows {
        if !row_is_archived(row) && row_asset(row) == asset {
            return (Some(row), "exact");
        }
    }
    for row in rows {
        if row_is_archived(row) {
            continue;
        }
        let pattern = row_asset(row);
        if pattern.is_empty() || pattern == "*" || !pattern.contains('*') {
            continue;
        }
        if asset_glob_match(&pattern, &asset) {
            return (Some(row), "wildcard");
        }
    }
    for row in rows {
        if row_is_archived(row) {
            continue;
        }
        let pattern = row_asset(row);
        if pattern == "*" || pattern.is_empty() {
            return (Some(row), "org");
        }
    }
    (None, "none")
}

/// Why a selected scope row excludes the tested asset, or None when it does
/// not. excluded_assets entries match like scope patterns (case-insensitive,
/// '*' glob). The archived exclusion fires when the tested asset has an
/// exact archived:true row in the same scope list. Legacy rows without
/// these fields never exclude.
pub fn scope_row_exclusion(row: &Value, rows: &[Value], asset: &str) -> Option<String> {
    let tested = asset.trim().to_lowercase();
    let row_asset_name = row
        .get("asset")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if let Some(Value::Array(entries)) = row.get("excluded_assets") {
        for entry in entries {
            let Some(original) = entry.as_str() else {
                continue;
            };
            let pattern = original.trim().to_lowercase();
            if !pattern.is_empty() && asset_glob_match(&pattern, &tested) {
                return Some(format!(
                    "scope row '{}' excludes tested asset '{}' via excluded_assets entry '{}'",
                    row_asset_name, asset, original
                ));
            }
        }
    }
    if row.get("exclude_archived") == Some(&Value::Bool(true))
        && rows
            .iter()
            .any(|r| row_is_archived(r) && row_asset(r) == tested)
    {
        return Some(format!(
            "scope row '{}' excludes archived tested asset '{}' via exclude_archived",
            row_asset_name, asset
        ));
    }
    None
}

/// The scope half of `gate check`: the row that lets `asset` pass, or why
/// the gate blocks it.
pub fn gate_scope_row<'a>(rows: &'a [Value], asset: &str) -> Result<&'a Value, String> {
    let Some(row) = match_scope_row(rows, asset).0 else {
        return Err(format!("no scope row with asset '{}'", asset));
    };
    if row.get("bounty") != Some(&Value::Bool(true)) {
        return Err(format!(
            "scope row for asset '{}' does not have bounty true",
            asset
        ));
    }
    match scope_row_exclusion(row, rows, asset) {
        Some(reason) => Err(reason),
        None => Ok(row),
    }
}

/// Whether a concrete `asset` may stand in for the wildcard scope asset
/// `wildcard`: the gate passes it on that very row.
pub fn covered_by_wildcard(rows: &[Value], wildcard: &str, asset: &str) -> bool {
    wildcard.contains('*')
        && gate_scope_row(rows, asset)
            .is_ok_and(|row| row_asset(row) == wildcard.trim().to_lowercase())
}

fn opt<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&Value::Null)
}

fn non_empty_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn band_bounds(value: &Value) -> Option<(Value, Value)> {
    match value {
        Value::Number(_) => Some((value.clone(), value.clone())),
        Value::Array(items) => {
            let numbers: Vec<Value> = items.iter().filter(|v| v.is_number()).cloned().collect();
            match numbers.len() {
                0 => None,
                1 => Some((numbers[0].clone(), numbers[0].clone())),
                _ => Some((numbers[0].clone(), numbers[numbers.len() - 1].clone())),
            }
        }
        _ => None,
    }
}

fn money_text(value: &Value) -> String {
    match value.as_i64() {
        Some(n) => n.to_string(),
        None => value
            .as_f64()
            .map(|f| {
                if f.fract() == 0.0 {
                    format!("{}", f as i64)
                } else {
                    format!("{}", f)
                }
            })
            .unwrap_or_default(),
    }
}

/// Human text for the price column: the resolved amount (or range),
/// `unresolved` when a tier/table/severity is missing, `0` when not eligible.
pub fn price_text(price: &Value) -> String {
    match price.get("status").and_then(|v| v.as_str()) {
        Some("resolved") => {
            let low = price.pointer("/band/low").unwrap_or(&Value::Null);
            let high = price.pointer("/band/high").unwrap_or(&Value::Null);
            if low == high {
                money_text(low)
            } else {
                format!("{}-{}", money_text(low), money_text(high))
            }
        }
        Some("unresolved") => "unresolved".to_string(),
        _ => "0".to_string(),
    }
}

/// Resolve one finding record to its bounty price. Every number comes from
/// the program payout table; `paid_90d` is a signal only, never a price.
/// Unknowns stay `unresolved` with a reason in `warnings`.
pub fn resolve_price(store: &Store, finding: &Value) -> Value {
    let asset = get_str(finding, "asset").unwrap_or_default();
    let program_ref = get_str(finding, "program").unwrap_or_default();
    let severity_view = crate::severity::view(finding).ok();
    let level = severity_view
        .as_ref()
        .map(|v| v.level.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let score = severity_view
        .as_ref()
        .map(|v| v.score.clone())
        .unwrap_or(Value::Null);

    let mut warnings: Vec<String> = vec![];
    let mut offers_bounties = Value::Null;
    let mut paid_90d = Value::Null;
    let mut program: Option<Value> = None;
    if asset.trim().is_empty() {
        warnings.push("finding has no asset".to_string());
    }
    if program_ref.is_empty() {
        warnings.push("finding has no program".to_string());
    } else {
        match store.load_program(&program_ref) {
            Ok((_, record)) => {
                offers_bounties = opt(&record, "offers_bounties").clone();
                paid_90d = opt(&record, "paid_90d").clone();
                program = Some(record);
            }
            Err(_) => warnings.push(format!("no program record for {}", program_ref)),
        }
    }

    let rows: Vec<Value> = program
        .as_ref()
        .and_then(|p| p.get("scope"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let (row, asset_match) = match_scope_row(&rows, &asset);

    let in_scope = row.is_some();
    let mut bounty_eligible = false;
    let mut cap = Value::Null;
    let mut tier = Value::Null;
    let mut effective_severity = Value::Null;
    let mut band_low = Value::from(0);
    let mut band_high = Value::from(0);
    let mut status = "not-eligible";
    let mut source = if program.is_none() {
        "no-program"
    } else {
        "out-of-scope"
    };
    let mut confidence = "none";

    if let Some(row) = row {
        cap = non_empty_str(row, "max_severity")
            .map(Value::String)
            .unwrap_or(Value::Null);
        tier = non_empty_str(row, "payout_row")
            .map(Value::String)
            .unwrap_or(Value::Null);
        let bounty = opt(row, "bounty");
        let submission = opt(row, "submission");
        bounty_eligible = bounty != &Value::Bool(false) && submission != &Value::Bool(false);
        if bounty.is_null() || submission.is_null() {
            warnings.push(
                "scope row does not state bounty/submission; treated as eligible".to_string(),
            );
        }
        if !bounty_eligible {
            warnings.push("scope row is not eligible for a bounty submission".to_string());
            band_low = Value::from(0);
            band_high = Value::from(0);
            source = "not-eligible";
        } else {
            status = "unresolved";
            source = "unresolved";
            confidence = "low";
            band_low = Value::Null;
            band_high = Value::Null;
            if level == "unknown" {
                warnings.push("severity is unknown; no payout band can be selected".to_string());
            } else {
                let capped = cap
                    .as_str()
                    .map(|c| severity_rank(c) > severity_rank(&level))
                    .unwrap_or(false);
                effective_severity = if capped {
                    warnings.push(format!(
                        "severity capped from {} to {}",
                        level,
                        cap.as_str().unwrap_or("")
                    ));
                    cap.clone()
                } else {
                    Value::String(level.clone())
                };
                let table_rows: Vec<Value> = program
                    .as_ref()
                    .and_then(|p| p.get("payout"))
                    .and_then(|p| p.get("rows"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                match tier.as_str() {
                    None => warnings.push(
                        "payout row is missing on the matched scope row; price is unresolved"
                            .to_string(),
                    ),
                    Some(name) => match table_rows
                        .iter()
                        .find(|r| r.get("name").and_then(|v| v.as_str()) == Some(name))
                    {
                        None => warnings.push(format!(
                            "payout tier '{}' is not in the program payout table; price is unresolved",
                            name
                        )),
                        Some(payout_row) => {
                            let effective = effective_severity.as_str().unwrap_or("");
                            match band_bounds(opt(payout_row, effective)) {
                                Some((low, high)) => {
                                    band_low = low;
                                    band_high = high;
                                    status = "resolved";
                                    source = "program-table";
                                    confidence = if asset_match == "exact" {
                                        "high"
                                    } else {
                                        "medium"
                                    };
                                }
                                None => warnings.push(format!(
                                    "payout tier '{}' has no '{}' band; price is unresolved",
                                    name, effective
                                )),
                            }
                        }
                    },
                }
            }
        }
    } else if !warnings.iter().any(|w| w.contains("program record")) {
        warnings.push("no scope row matches the finding asset".to_string());
    }
    if offers_bounties == Value::Bool(false) {
        warnings.push("program offers_bounties is false".to_string());
    }

    make_obj(vec![
        ("asset_match", Value::String(asset_match.to_string())),
        ("in_scope", Value::Bool(in_scope)),
        ("bounty_eligible", Value::Bool(bounty_eligible)),
        (
            "severity",
            make_obj(vec![("level", Value::String(level)), ("score", score)]),
        ),
        ("effective_severity", effective_severity),
        ("cap", cap),
        ("tier", tier),
        (
            "band",
            make_obj(vec![
                ("low", band_low),
                ("high", band_high),
                ("currency", Value::String("USD".to_string())),
            ]),
        ),
        ("source", Value::String(source.to_string())),
        ("confidence", Value::String(confidence.to_string())),
        (
            "signals",
            make_obj(vec![
                ("offers_bounties", offers_bounties),
                ("paid_90d", paid_90d),
            ]),
        ),
        ("status", Value::String(status.to_string())),
        (
            "warnings",
            Value::Array(warnings.into_iter().map(Value::String).collect()),
        ),
    ])
}
