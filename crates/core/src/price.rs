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

/// The github.com owner or repository `asset` names, without the URL scheme,
/// trailing slashes or a repository `.git`; None for every other asset. A
/// pattern only loses its scheme: dropping a suffix would widen it. Input is
/// lowercased.
fn repo_key(asset: &str) -> Option<String> {
    let rest = asset
        .strip_prefix("https://")
        .or_else(|| asset.strip_prefix("http://"))
        .unwrap_or(asset);
    let path = rest.strip_prefix("github.com/")?;
    if path.contains('*') {
        return Some(rest.to_string());
    }
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return None;
    }
    let path = match path.split_once('/') {
        Some((_, repo)) if !repo.contains('/') && repo != ".git" => {
            path.strip_suffix(".git").unwrap_or(path)
        }
        _ => path,
    };
    Some(format!("github.com/{path}"))
}

/// Every way to write `asset`: as given and, for a repository, with no scheme,
/// `https://` and `http://`, both with and without its suffix.
fn spellings(asset: &str) -> Vec<String> {
    let mut all = vec![asset.to_string()];
    if let Some(key) = repo_key(asset) {
        let bare = asset
            .strip_prefix("https://")
            .or_else(|| asset.strip_prefix("http://"))
            .unwrap_or(asset);
        for body in [bare, key.as_str()] {
            all.extend(["", "https://", "http://"].map(|scheme| format!("{scheme}{body}")));
        }
    }
    all
}

/// Whether two lowercased asset strings are one asset.
fn same_asset(a: &str, b: &str) -> bool {
    a == b || repo_key(a).is_some_and(|key| repo_key(b) == Some(key))
}

/// Whether the lowercased `pattern` matches `asset`, however either is written.
fn pattern_names(pattern: &str, asset: &str) -> bool {
    let key = repo_key(pattern);
    spellings(asset).iter().any(|written| {
        asset_glob_match(pattern, written)
            || key
                .as_deref()
                .is_some_and(|key| asset_glob_match(key, written))
    })
}

/// A bare owner as the glob it means; anything else unchanged.
fn owner_as_glob(asset: &str) -> String {
    bare_owner(asset).map_or_else(|| asset.to_string(), |owner| format!("{owner}/*"))
}

/// The owner of a bare `github.com/<owner>` row, which covers the same
/// repositories as `github.com/<owner>/*`.
fn bare_owner(pattern: &str) -> Option<String> {
    repo_key(pattern).filter(|key| !key.contains('*') && key.matches('/').count() == 1)
}

fn owner_row_covers(pattern: &str, asset: &str) -> bool {
    bare_owner(pattern)
        .zip(repo_key(asset))
        .is_some_and(|(owner, key)| key.starts_with(&format!("{owner}/")))
}

/// Whether the row's asset is `asset`, however either is written.
pub fn row_names(row: &Value, asset: &str) -> bool {
    same_asset(&row_asset(row), &asset.trim().to_lowercase())
}

/// Whether the row is the entry for `asset`: however either is written, a
/// bare owner and its `/*` glob being one.
pub fn same_scope_entry(row: &Value, asset: &str) -> bool {
    same_asset(
        &owner_as_glob(&row_asset(row)),
        &owner_as_glob(&asset.trim().to_lowercase()),
    )
}

/// A wildcard-level row as the glob of what it matches: a bare owner is its
/// `/*`, and a repository pattern drops its scheme.
fn row_glob(row: &Value) -> String {
    let glob = owner_as_glob(&row_asset(row));
    repo_key(&glob).unwrap_or(glob)
}

/// Whether everything the glob `inner` matches, `outer` matches too, and not
/// the other way round. `inner`'s own `*` reads as a character only a `*` of
/// `outer` can take, which is what containment of two globs means.
fn is_narrower(inner: &str, outer: &str) -> bool {
    pattern_names(outer, inner) && !pattern_names(inner, outer)
}

/// Orders the rows that refuse the asset first, so the row read for a price is
/// never a paying one while another deciding row refuses.
fn standing(row: &Value) -> u8 {
    let no = Some(&Value::Bool(false));
    if row.get("bounty") == no || row.get("submission") == no {
        0
    } else if row.get("bounty") != Some(&Value::Bool(true)) {
        1
    } else {
        2
    }
}

/// The scope rows that apply to one asset.
pub struct ScopeHits<'a> {
    /// The rows at the best level, the one to read a price from first. Each
    /// must allow the asset.
    pub deciding: Vec<&'a Value>,
    /// Rows a better match overrides, whose exclusions still apply.
    pub shadowed: Vec<&'a Value>,
    /// `exact`, `wildcard`, `org` or `none`.
    pub level: &'static str,
}

const LEVELS: [&str; 3] = ["exact", "wildcard", "org"];

/// The one scope matcher. Precedence: exact asset, then a wildcard row (`*`
/// glob, or a bare repository owner), then the catch-all row (`*` or an empty
/// asset). No fuzzy matches. Among wildcard rows the narrowest decide: a row
/// that contains another matching row is overridden by it, and rows where
/// neither contains the other, or both do, all decide. Row order never changes
/// which rows decide. Repository rows may be written with or without a scheme,
/// `.git` or a trailing slash, and an exact row hides the wildcard rows written
/// its way. Archived rows (archived: true) never match: they stay in the record
/// only so gate exclusions can see that the asset is archived.
pub fn scope_hits<'a>(rows: &'a [Value], asset: &str) -> ScopeHits<'a> {
    let asset = asset.trim().to_lowercase();
    let mut hits = ScopeHits {
        deciding: vec![],
        shadowed: vec![],
        level: "none",
    };
    if asset.is_empty() {
        return hits;
    }
    let key = repo_key(&asset);
    // The way a repository string is written: the parts that do not change what
    // it names. A glob that is not a repository pattern is a way of its own, so
    // it never hides a repository row.
    let spelling = |text: &str| -> (String, String) {
        if key.is_none() {
            return Default::default();
        }
        repo_key(text)
            .and_then(|k| {
                text.split_once(k.as_str())
                    .map(|(a, b)| (a.into(), b.into()))
            })
            .unwrap_or_else(|| (text.into(), String::new()))
    };
    let live = || rows.iter().filter(|row| !row_is_archived(row));
    let mut catch_all: Vec<&Value> = live()
        .filter(|row| matches!(row_asset(row).as_str(), "" | "*"))
        .collect();
    catch_all.sort_by_key(|row| standing(row));

    // (level, is a bare owner cover, spelling, row)
    let mut found: Vec<(usize, bool, (String, String), &Value)> = vec![];
    for level in 0..2 {
        for row in live() {
            let pattern = row_asset(row);
            let (matched, owner) = if level == 0 {
                (same_asset(&pattern, &asset), false)
            } else if pattern != "*" && pattern.contains('*') {
                (pattern_names(&pattern, &asset), false)
            } else {
                (owner_row_covers(&pattern, &asset), true)
            };
            if !matched {
                continue;
            }
            let written = spelling(&pattern);
            let hidden = level == 1 && found.iter().any(|(l, _, w, _)| *l == 0 && *w == written);
            if !hidden {
                found.push((level, owner, written, row));
            }
        }
    }

    let Some(best) = found.iter().map(|hit| hit.0).min() else {
        if !catch_all.is_empty() {
            hits.deciding = catch_all;
            hits.level = LEVELS[2];
        }
        return hits;
    };
    // The catch-all row's exclusions name assets outright: no better match
    // lifts one.
    hits.shadowed.extend(catch_all);
    let tested = spelling(&asset);
    found.sort_by_key(|hit| (standing(hit.3), hit.2 != tested, hit.1));
    let globs: Vec<String> = found
        .iter()
        .filter(|hit| hit.0 == 1)
        .map(|hit| row_glob(hit.3))
        .collect();
    for (level, _, _, row) in found {
        let overridden = level == 1 && {
            let glob = row_glob(row);
            globs.iter().any(|other| is_narrower(other, &glob))
        };
        if level == best && !overridden {
            hits.deciding.push(row);
        } else {
            hits.shadowed.push(row);
        }
    }
    hits.level = LEVELS[best];
    hits
}

/// The row to read one asset's severity cap and payout tier from, and the
/// level it matched at. See [`scope_hits`].
pub fn match_scope_row<'a>(rows: &'a [Value], asset: &str) -> (Option<&'a Value>, &'static str) {
    let hits = scope_hits(rows, asset);
    (hits.deciding.first().copied(), hits.level)
}

/// The names an exclusion may use for `asset`: each way of writing it, and the
/// repository and owner it sits under.
fn excluded_names(asset: &str) -> Vec<String> {
    let mut names = spellings(asset);
    if let Some(key) = repo_key(asset) {
        let parts: Vec<&str> = key.split('/').collect();
        for depth in 2..parts.len().min(4) {
            names.extend(spellings(&parts[..depth].join("/")));
        }
    }
    names
}

/// Whether `asset` is the archived row's asset or sits inside that repository.
fn is_archived_as(row: &Value, asset: &str) -> bool {
    let archived = row_asset(row);
    let repository = repo_key(asset).and_then(|key| {
        let parts: Vec<&str> = key.split('/').collect();
        (parts.len() > 3).then(|| parts[..3].join("/"))
    });
    same_asset(&archived, asset) || repository.is_some_and(|r| same_asset(&archived, &r))
}

/// Why a selected scope row excludes the tested asset, or None when it does
/// not. excluded_assets entries match like scope patterns (case-insensitive,
/// '*' glob) against the asset and, for a repository, against the repository
/// and owner it sits under. The archived exclusion fires when the tested
/// asset has an archived:true row in the same scope list. Legacy rows without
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
            if !pattern.is_empty()
                && excluded_names(&tested)
                    .iter()
                    .any(|name| pattern_names(&pattern, name))
            {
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
            .any(|r| row_is_archived(r) && is_archived_as(r, &tested))
    {
        return Some(format!(
            "scope row '{}' excludes archived tested asset '{}' via exclude_archived",
            row_asset_name, asset
        ));
    }
    None
}

/// Why a row that applies to `asset`, deciding or overridden, excludes it.
pub fn scope_exclusion(rows: &[Value], asset: &str) -> Option<String> {
    let hits = scope_hits(rows, asset);
    hits.deciding
        .iter()
        .chain(&hits.shadowed)
        .find_map(|row| scope_row_exclusion(row, rows, asset))
}

/// The scope half of `gate check`: the row that lets `asset` pass, or why
/// the gate blocks it.
pub fn gate_scope_row<'a>(rows: &'a [Value], asset: &str) -> Result<&'a Value, String> {
    let hits = scope_hits(rows, asset);
    let Some(&row) = hits.deciding.first() else {
        return Err(format!("no scope row with asset '{}'", asset));
    };
    if hits
        .deciding
        .iter()
        .any(|r| r.get("bounty") != Some(&Value::Bool(true)))
    {
        return Err(format!(
            "scope row for asset '{}' does not have bounty true",
            asset
        ));
    }
    match scope_exclusion(rows, asset) {
        Some(reason) => Err(reason),
        None => Ok(row),
    }
}

/// The row covering `asset` that excludes archived repositories, for when the
/// archived fact comes from somewhere other than an archived scope row.
pub fn archived_excluding_row<'a>(rows: &'a [Value], asset: &str) -> Option<&'a Value> {
    let hits = scope_hits(rows, asset);
    hits.deciding
        .iter()
        .chain(&hits.shadowed)
        .copied()
        .find(|row| row.get("exclude_archived") == Some(&Value::Bool(true)))
}

/// Whether a concrete `asset` may stand in for the scope asset `wildcard`, a
/// glob or a bare repository owner: it falls under `wildcard` and the gate
/// passes it on that very row. A bare owner and its `/*` glob are one.
pub fn covered_by_wildcard(rows: &[Value], wildcard: &str, asset: &str) -> bool {
    let wildcard = owner_as_glob(&wildcard.trim().to_lowercase());
    wildcard.contains('*')
        && pattern_names(&wildcard, &asset.trim().to_lowercase())
        && gate_scope_row(rows, asset).is_ok()
        && scope_hits(rows, asset)
            .deciding
            .iter()
            .any(|row| same_asset(&owner_as_glob(&row_asset(row)), &wildcard))
}

/// Whether a report `target` may be named for `asset`: it is that asset,
/// however either is written, or a scope row the gate passes the asset on.
pub fn target_fits(rows: &[Value], target: &str, asset: &str) -> bool {
    same_asset(&target.trim().to_lowercase(), &asset.trim().to_lowercase())
        || covered_by_wildcard(rows, target, asset)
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
        let exclusion = scope_exclusion(&rows, &asset);
        bounty_eligible = bounty != &Value::Bool(false)
            && submission != &Value::Bool(false)
            && exclusion.is_none();
        if bounty.is_null() || submission.is_null() {
            warnings.push(
                "scope row does not state bounty/submission; treated as eligible".to_string(),
            );
        }
        if !bounty_eligible {
            warnings.extend(exclusion);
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SCHEMES: [&str; 3] = ["", "https://", "http://"];

    fn rows(scope: Value) -> Vec<Value> {
        scope.as_array().unwrap().clone()
    }

    fn passes(scope: &[Value], asset: &str) -> bool {
        gate_scope_row(scope, asset).is_ok()
    }

    /// The tested assets the gate passes, so a failure names them.
    fn passing<'a>(scope: &[Value], assets: &[&'a str]) -> Vec<&'a str> {
        assets
            .iter()
            .copied()
            .filter(|a| passes(scope, a))
            .collect()
    }

    #[test]
    fn repository_rows_match_every_scheme() {
        for row_scheme in SCHEMES {
            for name in ["org-alpha/sample", "org-alpha/*"] {
                let row = format!("{row_scheme}github.com/{name}");
                let scope = rows(json!([{"asset": row, "bounty": true}]));
                for scheme in SCHEMES {
                    let asset = format!("{scheme}github.com/Org-Alpha/sample");
                    assert!(passes(&scope, &asset), "row {row}, tested {asset}");
                }
            }
        }
    }

    #[test]
    fn git_suffix_and_trailing_slash_name_the_same_repository() {
        let plain = rows(json!([{"asset": "github.com/org-alpha/sample", "bounty": true}]));
        let suffixed = rows(json!([{"asset": "github.com/org-alpha/sample.git/", "bounty": true}]));
        let tested = [
            "github.com/org-alpha/sample",
            "https://github.com/org-alpha/sample.git",
            "github.com/org-alpha/sample/",
        ];
        assert_eq!(passing(&plain, &tested), tested);
        assert_eq!(passing(&suffixed, &tested), tested);
    }

    #[test]
    fn a_git_suffix_is_not_dropped_from_a_glob_row() {
        let scope = rows(json!([{"asset": "github.com/org-alpha/*.git", "bounty": true}]));
        assert!(!passes(&scope, "github.com/org-alpha/sample"));
    }

    #[test]
    fn a_glob_row_ending_in_git_matches_every_scheme() {
        for row_scheme in SCHEMES {
            let row = format!("{row_scheme}github.com/org-alpha/*.git");
            let included = rows(json!([{"asset": row, "bounty": true}]));
            let excluded = rows(json!([
                {"asset": "*", "bounty": true, "excluded_assets": [row]}
            ]));
            for scheme in SCHEMES {
                let asset = format!("{scheme}github.com/org-alpha/sample.git");
                assert!(passes(&included, &asset), "row {row}, tested {asset}");
                assert!(!passes(&excluded, &asset), "entry {row}, tested {asset}");
            }
        }
    }

    #[test]
    fn the_row_written_like_the_asset_is_read_first_then_a_glob_before_an_owner() {
        let scope = rows(json!([
            {"asset": "github.com/org-alpha", "bounty": true},
            {"asset": "https://github.com/org-alpha/*", "bounty": true},
            {"asset": "github.com/org-alpha/*", "bounty": true}
        ]));
        let first = |asset| match_scope_row(&scope, asset).0.map(row_asset);
        assert_eq!(
            first("github.com/org-alpha/sample").as_deref(),
            Some("github.com/org-alpha/*")
        );
        assert_eq!(
            first("https://github.com/org-alpha/sample").as_deref(),
            Some("https://github.com/org-alpha/*")
        );
    }

    #[test]
    fn excluded_assets_match_every_form_of_the_repository() {
        for entry in [
            "github.com/org-alpha/secret",
            "https://github.com/Org-Alpha/Secret",
            "http://github.com/org-alpha/secret.git",
            "github.com/org-alpha/secret/",
        ] {
            let scope = rows(
                json!([{"asset": "github.com/org-alpha/*", "bounty": true, "excluded_assets": [entry]}]),
            );
            assert_eq!(
                passing(
                    &scope,
                    &[
                        "github.com/org-alpha/secret",
                        "https://github.com/org-alpha/secret",
                        "http://github.com/org-alpha/secret.git",
                        "github.com/org-alpha/secret/",
                        "https://github.com/org-alpha/secret/tree/main",
                    ]
                ),
                Vec::<&str>::new(),
                "entry {entry}"
            );
        }
    }

    #[test]
    fn an_excluded_owner_blocks_its_repositories() {
        for entry in ["github.com/org-alpha", "https://github.com/org-alpha/"] {
            let scope = rows(json!([{"asset": "*", "bounty": true, "excluded_assets": [entry]}]));
            assert_eq!(
                passing(
                    &scope,
                    &[
                        "github.com/org-alpha",
                        "github.com/org-alpha/sample",
                        "https://github.com/org-alpha/sample",
                        "github.com/org-alpha-labs/sample",
                    ]
                ),
                ["github.com/org-alpha-labs/sample"],
                "entry {entry}"
            );
        }
    }

    #[test]
    fn a_bare_owner_row_covers_the_owners_repositories() {
        for row in ["github.com/org-alpha", "https://github.com/Org-Alpha/"] {
            let scope = rows(json!([{"asset": row, "bounty": true}]));
            let tested = [
                "github.com/org-alpha",
                "github.com/org-alpha/sample",
                "https://github.com/org-alpha/sample",
                "github.com/org-alpha/*",
                "github.com/org-alpha-labs/sample",
                "github.com/other/sample",
            ];
            assert_eq!(passing(&scope, &tested), tested[..4], "row {row}");
            assert_eq!(
                match_scope_row(&scope, tested[1]).1,
                "wildcard",
                "row {row}"
            );
        }
    }

    #[test]
    fn an_exact_row_without_bounty_beats_the_owner_row() {
        let scope = rows(json!([
            {"asset": "github.com/org-alpha", "bounty": true},
            {"asset": "https://github.com/org-alpha/unpaid", "bounty": false}
        ]));
        assert!(!passes(&scope, "github.com/org-alpha/unpaid"));
    }

    #[test]
    fn a_glob_and_an_owner_row_must_both_allow_in_either_order() {
        for (first, second) in [
            (
                json!({"asset": "github.com/org-alpha", "bounty": true}),
                json!({"asset": "github.com/org-alpha/lab-*", "bounty": false}),
            ),
            (
                json!({"asset": "github.com/org-alpha/*", "bounty": true}),
                json!({"asset": "github.com/org-alpha", "bounty": false}),
            ),
            (
                json!({"asset": "github.com/org-alpha/*", "bounty": true}),
                json!({"asset": "github.com/org-alpha", "bounty": true,
                       "excluded_assets": ["github.com/org-alpha/lab-one"]}),
            ),
        ] {
            let scope = rows(json!([first, second]));
            assert!(!passes(&scope, "github.com/org-alpha/lab-one"), "{scope:?}");
        }
    }

    #[test]
    fn a_catch_all_exclusion_beats_any_row_covering_a_repository() {
        for row in [
            "github.com/org-alpha",
            "github.com/org-alpha/*",
            "https://github.com/org-alpha/*",
            "github.com/org-alpha/secret",
            "https://github.com/org-alpha/secret",
        ] {
            let scope = rows(json!([
                {"asset": row, "bounty": true},
                {"asset": "*", "bounty": true, "excluded_assets": ["github.com/org-alpha/secret"]}
            ]));
            assert_eq!(
                passing(
                    &scope,
                    &[
                        "github.com/org-alpha/secret",
                        "https://github.com/org-alpha/secret"
                    ]
                ),
                Vec::<&str>::new(),
                "row {row}"
            );
        }
    }

    #[test]
    fn a_catch_all_exclusion_beats_any_row_covering_any_asset() {
        for (asset, row) in [
            ("api.example.com", "*.example.com"),
            ("api.example.com", "api.example.com"),
            ("com.example.app", "com.example.app"),
            ("com.example.app", "com.example.*"),
            ("https://web.example.com/admin", "https://web.example.com/*"),
        ] {
            let scope = json!([
                {"asset": row, "bounty": true},
                {"asset": "*", "bounty": true, "excluded_assets": [asset]}
            ]);
            assert_eq!(
                passing_in_any_order(scope, &[asset]),
                Vec::<&str>::new(),
                "row {row}, tested {asset}"
            );
        }
    }

    #[test]
    fn a_catch_all_without_an_entry_for_the_asset_changes_nothing() {
        let scope = json!([
            {"asset": "*.example.com", "bounty": true},
            {"asset": "*", "bounty": false, "excluded_assets": ["other.example.com"],
             "exclude_archived": true}
        ]);
        let tested = ["api.example.com"];
        assert_eq!(passing_in_any_order(scope, &tested), tested);
    }

    #[test]
    fn a_catch_all_exclude_archived_applies_to_any_asset() {
        for (asset, row) in [
            ("old.example.com", "*.example.com"),
            ("old.example.com", "old.example.com"),
        ] {
            let scope = json!([
                {"asset": row, "bounty": true},
                {"asset": "*", "bounty": true, "exclude_archived": true},
                {"asset": asset, "bounty": true, "archived": true}
            ]);
            assert_eq!(
                passing_in_any_order(scope, &[asset]),
                Vec::<&str>::new(),
                "row {row}, tested {asset}"
            );
        }
    }

    #[test]
    fn a_catch_all_excluded_asset_is_not_stood_in_for() {
        let scope = rows(json!([
            {"asset": "*.example.com", "bounty": true},
            {"asset": "*", "bounty": true, "excluded_assets": ["api.example.com"]}
        ]));
        assert!(!covered_by_wildcard(
            &scope,
            "*.example.com",
            "api.example.com"
        ));
    }

    #[test]
    fn the_owner_row_outranks_a_catch_all_without_bounty() {
        let scope = rows(json!([
            {"asset": "*", "bounty": false},
            {"asset": "github.com/org-alpha", "bounty": true}
        ]));
        assert!(passes(&scope, "github.com/org-alpha/sample"));
    }

    #[test]
    fn a_glob_exclusion_survives_an_exact_row_in_another_form() {
        let scope = rows(json!([
            {"asset": "github.com/org-alpha/*", "bounty": true,
             "excluded_assets": ["github.com/org-alpha/secret"]},
            {"asset": "https://github.com/org-alpha/secret", "bounty": true}
        ]));
        assert!(!passes(&scope, "github.com/org-alpha/secret"));
        assert!(!passes(&scope, "https://github.com/org-alpha/secret"));
    }

    #[test]
    fn an_exact_row_in_the_same_form_still_shadows_a_glob_exclusion() {
        let scope = rows(json!([
            {"asset": "github.com/org-alpha/*", "bounty": true,
             "excluded_assets": ["github.com/org-alpha/secret"]},
            {"asset": "github.com/org-alpha/secret", "bounty": true}
        ]));
        assert!(passes(&scope, "github.com/org-alpha/secret"));
    }

    /// The rows in every order, so a verdict cannot rest on row order.
    fn orders(scope: Value) -> Vec<Vec<Value>> {
        fn permute(left: Vec<Value>) -> Vec<Vec<Value>> {
            if left.is_empty() {
                return vec![vec![]];
            }
            (0..left.len())
                .flat_map(|i| {
                    let mut rest = left.clone();
                    let first = rest.remove(i);
                    permute(rest).into_iter().map(move |mut tail| {
                        tail.insert(0, first.clone());
                        tail
                    })
                })
                .collect()
        }
        permute(rows(scope))
    }

    /// The tested assets the gate passes, the same for every row order.
    fn passing_in_any_order<'a>(scope: Value, assets: &[&'a str]) -> Vec<&'a str> {
        let orders = orders(scope);
        let first = passing(&orders[0], assets);
        for order in &orders {
            assert_eq!(passing(order, assets), first, "{order:?}");
        }
        first
    }

    fn row(asset: &str, bounty: bool) -> Value {
        json!({"asset": asset, "bounty": bounty})
    }

    const HOSTS: [&str; 3] = [
        "www.example.com",
        "x.corp.example.com",
        "x.lab.corp.example.com",
    ];

    #[test]
    fn a_narrower_row_without_bounty_blocks_what_the_broad_row_pays() {
        let scope = json!([row("*.example.com", true), row("*.corp.example.com", false)]);
        assert_eq!(passing_in_any_order(scope, &HOSTS), ["www.example.com"]);
    }

    #[test]
    fn a_narrower_paying_row_passes_under_a_broad_row_without_bounty() {
        let scope = json!([row("*.example.com", false), row("*.corp.example.com", true)]);
        assert_eq!(passing_in_any_order(scope, &HOSTS), HOSTS[1..]);
    }

    #[test]
    fn the_narrowest_of_three_nested_rows_decides() {
        let scope = json!([
            row("*.example.com", true),
            row("*.corp.example.com", false),
            row("*.lab.corp.example.com", true)
        ]);
        assert_eq!(
            passing_in_any_order(scope, &HOSTS),
            ["www.example.com", "x.lab.corp.example.com"]
        );
    }

    #[test]
    fn any_row_without_bounty_blocks_among_incomparable_rows() {
        for (api, corp) in [(true, false), (false, true)] {
            let scope = json!([
                row("*.example.com", true),
                row("api-*.example.com", api),
                row("*.corp.example.com", corp)
            ]);
            assert_eq!(
                passing_in_any_order(scope, &["api-1.corp.example.com"]),
                Vec::<&str>::new(),
                "api {api}, corp {corp}"
            );
        }
    }

    #[test]
    fn a_broad_row_without_bounty_does_not_touch_two_paying_incomparable_rows() {
        let scope = json!([
            row("*.example.com", false),
            row("api-*.example.com", true),
            row("*.corp.example.com", true)
        ]);
        let tested = ["api-1.corp.example.com"];
        assert_eq!(passing_in_any_order(scope, &tested), tested);
    }

    #[test]
    fn any_duplicate_without_bounty_blocks() {
        for (name, other, asset) in [
            ("api.example.com", "API.example.com", "api.example.com"),
            ("*.example.com", "*.example.com", "api.example.com"),
            ("*", "", "api.example.com"),
            (
                "github.com/org-alpha/sample",
                "github.com/org-alpha/sample",
                "github.com/org-alpha/sample",
            ),
        ] {
            let scope = json!([row(name, true), row(other, false)]);
            assert_eq!(
                passing_in_any_order(scope, &[asset]),
                Vec::<&str>::new(),
                "{name} / {other}"
            );
        }
    }

    #[test]
    fn a_narrower_repository_row_decides_however_the_rows_are_written() {
        let lab = "github.com/org-alpha/lab-one";
        for broad in [
            "github.com/*",
            "https://github.com/org-alpha/*",
            "github.com/org-alpha",
        ] {
            for narrow in [
                "github.com/org-alpha/lab-*",
                "http://github.com/org-alpha/lab-*",
            ] {
                let paying = json!([row(broad, false), row(narrow, true)]);
                let unpaid = json!([row(broad, true), row(narrow, false)]);
                assert_eq!(
                    passing_in_any_order(paying, &[lab]),
                    [lab],
                    "{broad} {narrow}"
                );
                assert_eq!(
                    passing_in_any_order(unpaid, &[lab]),
                    Vec::<&str>::new(),
                    "{broad} {narrow}"
                );
            }
        }
    }

    #[test]
    fn an_owner_row_is_narrower_than_a_host_wide_glob() {
        let scope = json!([
            row("github.com/*", false),
            row("github.com/org-alpha", true)
        ]);
        let tested = ["github.com/org-alpha/sample"];
        assert_eq!(passing_in_any_order(scope, &tested), tested);
    }

    #[test]
    fn an_overridden_broad_row_still_excludes() {
        let excluding = json!([
            {"asset": "*.example.com", "bounty": true, "excluded_assets": ["x.corp.example.com"]},
            row("*.corp.example.com", true)
        ]);
        let archived = json!([
            {"asset": "github.com/org-alpha/*", "bounty": true, "exclude_archived": true},
            row("github.com/org-alpha/lab-*", true),
            {"asset": "github.com/org-alpha/lab-one", "bounty": true, "archived": true}
        ]);
        assert_eq!(
            passing_in_any_order(excluding, &["x.corp.example.com"]),
            Vec::<&str>::new()
        );
        assert_eq!(
            passing_in_any_order(archived, &["github.com/org-alpha/lab-one"]),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn the_row_read_for_a_price_is_one_that_refuses() {
        for refusing in [
            json!({"asset": "*.corp.example.com", "bounty": false}),
            json!({"asset": "*.corp.example.com", "bounty": true, "submission": false}),
        ] {
            let scope = json!([row("api-*.example.com", true), refusing]);
            for order in orders(scope) {
                let read = match_scope_row(&order, "api-1.corp.example.com").0;
                assert_eq!(read, Some(&refusing), "{order:?}");
            }
        }
    }

    #[test]
    fn only_the_deciding_wildcard_row_is_stood_in_for() {
        let asset = "x.corp.example.com";
        for scope in orders(json!([
            row("*.example.com", true),
            row("*.corp.example.com", true)
        ])) {
            assert!(covered_by_wildcard(&scope, "*.corp.example.com", asset));
            assert!(!covered_by_wildcard(&scope, "*.example.com", asset));
        }
    }

    #[test]
    fn a_loose_glob_does_not_hide_a_repository_row_without_bounty() {
        for loose in ["*/sample", "https://*"] {
            let scope = rows(json!([
                {"asset": loose, "bounty": true},
                {"asset": "github.com/org-alpha/*", "bounty": false}
            ]));
            assert!(
                !passes(&scope, "github.com/org-alpha/sample"),
                "loose {loose}"
            );
        }
    }

    #[test]
    fn exclude_archived_matches_every_form_of_the_archived_row() {
        let scope = rows(json!([
            {"asset": "github.com/org-alpha/*", "bounty": true, "exclude_archived": true},
            {"asset": "https://github.com/org-alpha/old.git", "bounty": true, "archived": true}
        ]));
        assert_eq!(
            passing(
                &scope,
                &[
                    "github.com/org-alpha/old",
                    "http://github.com/org-alpha/old",
                    "github.com/org-alpha/old/tree/main",
                ]
            ),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn non_repository_assets_are_still_literal() {
        let scope = rows(json!([
            {"asset": "api.example.com", "bounty": true},
            {"asset": "*.apps.example.com", "bounty": true},
            {"asset": "com.example.app", "bounty": true},
            {"asset": "https://gitlab.com/org-alpha/sample", "bounty": true},
            {"asset": "https://web.example.com", "bounty": true}
        ]));
        assert_eq!(
            passing(
                &scope,
                &[
                    "api.example.com",
                    "one.apps.example.com",
                    "com.example.app",
                    "https://api.example.com",
                    "api.example.com/",
                    "com.example.app.git",
                    "gitlab.com/org-alpha/sample",
                    "web.example.com",
                    "apps.example.com",
                ]
            ),
            ["api.example.com", "one.apps.example.com", "com.example.app"]
        );
    }

    #[test]
    fn a_covered_repository_may_stand_in_for_a_wildcard_or_owner_asset() {
        let glob = rows(json!([{"asset": "https://github.com/org-alpha/*", "bounty": true}]));
        let owner = rows(json!([{"asset": "github.com/org-alpha", "bounty": true}]));
        let repo = "github.com/org-alpha/sample";
        assert!(covered_by_wildcard(&glob, "github.com/org-alpha/*", repo));
        assert!(covered_by_wildcard(&owner, "github.com/org-alpha/*", repo));
        assert!(covered_by_wildcard(
            &owner,
            "https://github.com/org-alpha",
            repo
        ));
        assert!(!covered_by_wildcard(&owner, "github.com/other", repo));
    }

    #[test]
    fn a_bare_owner_and_its_glob_stand_in_for_each_other() {
        let glob = rows(json!([{"asset": "github.com/org-alpha/*", "bounty": true}]));
        let owner = rows(json!([{"asset": "github.com/org-alpha", "bounty": true}]));
        let repo = "github.com/org-alpha/sample";
        assert!(covered_by_wildcard(&glob, "github.com/org-alpha", repo));
        assert!(covered_by_wildcard(
            &glob,
            "https://github.com/org-alpha/",
            repo
        ));
        assert!(covered_by_wildcard(&owner, "github.com/org-alpha/*", repo));
        assert!(!covered_by_wildcard(
            &owner,
            "github.com/org-alpha/*",
            "github.com/org-alpha"
        ));
    }
}
