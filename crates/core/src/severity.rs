//! Typed finding severity (`cvss`, `vendor` or `text`) and its derived
//! read-only view: CVSS score/range/level or vendor label level. Scores are a
//! pure function of the vector, so they are never stored.

use serde_json::{Map, Value};
use std::collections::BTreeMap;

use crate::cvss;
use crate::util::*;

pub const SEVERITY_TYPES: &[&str] = &["cvss", "vendor", "text"];
/// Severity levels in reporting order: worst first, `unknown` last.
pub const LEVELS: &[&str] = &[
    "critical",
    "high",
    "medium",
    "low",
    "informational",
    "none",
    "unknown",
];
/// Keys derived on read; storing any of them is refused.
pub const DERIVED_KEYS: &[&str] = &[
    "score",
    "min_score",
    "max_score",
    "level",
    "min_vector",
    "max_vector",
    "warnings",
];
pub const UNCERTAIN_CAP: usize = 32;

const CVSS_VERSIONS: &[&str] = &["2.0", "3.0", "3.1", "4.0"];

fn typed_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "cvss" => &["version", "vector", "uncertain"],
        "vendor" => &["vendor", "label", "min_label", "max_label", "source"],
        _ => &["value"],
    }
}

fn req_string(obj: &Map<String, Value>, key: &str) -> Res<String> {
    match obj.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Null) | None => zb_err(format!(
            "finding: severity.{} is required for type {}",
            key,
            obj.get("type").and_then(|v| v.as_str()).unwrap_or("?")
        )),
        Some(other) => zb_err(format!(
            "finding: severity.{} must be a string, got {}",
            key,
            mask_value(other)
        )),
    }
}

fn opt_string(obj: &Map<String, Value>, key: &str) -> Res<()> {
    match obj.get(key) {
        None | Some(Value::Null) | Some(Value::String(_)) => Ok(()),
        Some(other) => zb_err(format!(
            "finding: severity.{} must be a string or null, got {}",
            key,
            mask_value(other)
        )),
    }
}

/// Validate a typed severity object. Returns non-fatal warnings.
pub fn validate(value: &Value) -> Res<Vec<String>> {
    let Some(obj) = value.as_object() else {
        return zb_err("finding: severity must be an object, a legacy string or null");
    };
    let kind = match obj.get("type") {
        Some(Value::String(s)) => s.as_str(),
        Some(other) => {
            return zb_err(format!(
                "finding: severity.type must be a string, got {}",
                mask_value(other)
            ))
        }
        None => return zb_err("finding: severity.type is required (cvss, vendor or text)"),
    };
    if !SEVERITY_TYPES.contains(&kind) {
        return zb_err(format!(
            "finding: bad enum for severity.type: {} (allowed: cvss, text, vendor)",
            mask_value_str(kind)
        ));
    }
    for key in obj.keys() {
        if key == "type" || key == "note" {
            continue;
        }
        if typed_fields(kind).contains(&key.as_str()) {
            continue;
        }
        if DERIVED_KEYS.contains(&key.as_str()) {
            return zb_err(format!(
                "finding: severity.{} is a derived read-only field (expected: absent; it is computed from the vector)",
                key
            ));
        }
        return zb_err(format!(
            "finding: severity.{} is not a field of severity type {}",
            key, kind
        ));
    }
    opt_string(obj, "note")?;
    match kind {
        "cvss" => validate_cvss(obj),
        "vendor" => validate_vendor(obj),
        _ => validate_text(obj),
    }
}

fn validate_cvss(obj: &Map<String, Value>) -> Res<Vec<String>> {
    let version = req_string(obj, "version")?;
    if !CVSS_VERSIONS.contains(&version.as_str()) {
        return zb_err(format!(
            "finding: severity.version must be one of {} (CVSS 3.1 and 4.0 are scored; other versions are accepted but unscored)",
            CVSS_VERSIONS.join(", ")
        ));
    }
    let vector = req_string(obj, "vector")?;
    let (parsed_version, values) = cvss::parse_vector(&vector, Some(&version))?;
    if parsed_version != version {
        return zb_err(format!(
            "finding: severity.vector version {} does not match severity.version {}",
            parsed_version, version
        ));
    }
    let (_, warnings) = uncertain_entries(&version, &values, obj.get("uncertain"))?;
    Ok(warnings)
}

fn validate_vendor(obj: &Map<String, Value>) -> Res<Vec<String>> {
    for key in ["vendor", "label"] {
        if req_string(obj, key)?.trim().is_empty() {
            return zb_err(format!("finding: severity.{} must be non-empty", key));
        }
    }
    for key in ["min_label", "max_label", "source"] {
        opt_string(obj, key)?;
    }
    Ok(vec![])
}

fn validate_text(obj: &Map<String, Value>) -> Res<Vec<String>> {
    req_string(obj, "value")?;
    Ok(vec![])
}

/// Non-fatal warnings for a typed severity value (empty when it does not validate).
pub fn warnings(value: &Value) -> Vec<String> {
    validate(value).unwrap_or_default()
}

/// Parse and validate `uncertain`: returns sorted (metric, alternatives) pairs
/// and warnings. The vector's own value is never required in the alternatives;
/// it is only warned about, and enumeration always includes it.
fn uncertain_entries(
    version: &str,
    values: &BTreeMap<String, String>,
    uncertain: Option<&Value>,
) -> Res<(Vec<(String, Vec<String>)>, Vec<String>)> {
    let Some(uncertain) = uncertain else {
        return Ok((vec![], vec![]));
    };
    if uncertain.is_null() {
        return Ok((vec![], vec![]));
    }
    let Some(obj) = uncertain.as_object() else {
        return zb_err("finding: severity.uncertain must be an object mapping metric -> [values]");
    };
    let mut names: Vec<&String> = obj.keys().collect();
    names.sort();
    let mut entries: Vec<(String, Vec<String>)> = vec![];
    let mut warnings: Vec<String> = vec![];
    for name in names {
        let metric = cvss::canonical_metric(version, name).ok_or_else(|| {
            format!(
                "finding: severity.uncertain.{} is not a CVSS {} metric",
                name_text_str(name),
                version
            )
        })?;
        let Some(items) = obj.get(name).and_then(|v| v.as_array()) else {
            return zb_err(format!(
                "finding: severity.uncertain.{} must be a list of values",
                metric
            ));
        };
        if items.is_empty() {
            return zb_err(format!(
                "finding: severity.uncertain.{} must list at least one alternative",
                metric
            ));
        }
        let allowed = cvss::metric_values(version, metric).unwrap_or(&[]);
        let mut alternatives: Vec<String> = vec![];
        for item in items {
            let Some(text) = item.as_str() else {
                return zb_err(format!(
                    "finding: severity.uncertain.{} values must be strings",
                    metric
                ));
            };
            let Some(canonical) = cvss::canonical_metric_value(version, metric, text) else {
                return zb_err(format!(
                    "finding: severity.uncertain.{}: {} is not one of {}",
                    metric,
                    name_text_str(text),
                    allowed.join(", ")
                ));
            };
            if alternatives.iter().any(|a| a == canonical) {
                return zb_err(format!(
                    "finding: severity.uncertain.{} lists {} twice",
                    metric, canonical
                ));
            }
            alternatives.push(canonical.to_string());
        }
        let center = values
            .get(metric)
            .cloned()
            .or_else(|| cvss::canonical_metric_value(version, metric, "X").map(str::to_string));
        if let Some(center) = center {
            if !alternatives.iter().any(|a| a == &center) {
                warnings.push(format!(
                    "finding: severity.uncertain.{} does not include the vector value {}",
                    metric, center
                ));
            }
        }
        entries.push((metric.to_string(), alternatives));
    }
    Ok((entries, warnings))
}

/// Level enum from a CVSS score in tenths.
pub fn level_for_tenths(tenths: i64) -> &'static str {
    if tenths <= 0 {
        "none"
    } else if tenths < 40 {
        "low"
    } else if tenths < 70 {
        "medium"
    } else if tenths < 90 {
        "high"
    } else {
        "critical"
    }
}

/// Level enum from a vendor severity label.
pub fn level_for_label(label: &str) -> &'static str {
    match label.trim().to_lowercase().as_str() {
        "critical" | "crit" => "critical",
        "high" => "high",
        "medium" | "moderate" => "medium",
        "low" => "low",
        "informational" | "info" => "informational",
        "none" | "negligible" => "none",
        _ => "unknown",
    }
}

fn tenths(payload: &Value) -> i64 {
    let score = payload.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
    (score * 10.0).round() as i64
}

fn tenths_value(tenths: i64) -> Value {
    let text = format!("{}.{}", tenths / 10, tenths.abs() % 10);
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// Derived, read-only severity view. Never stored on the record.
#[derive(Clone, Debug)]
pub struct SeverityView {
    pub source: String,
    pub level: String,
    pub score: Value,
    pub band: Value,
    pub min_score: Value,
    pub max_score: Value,
    pub min_vector: Value,
    pub max_vector: Value,
    pub version: Option<String>,
    pub vector: Option<String>,
    pub warnings: Vec<String>,
}

impl SeverityView {
    fn empty(source: &str) -> Self {
        SeverityView {
            source: source.to_string(),
            level: "unknown".to_string(),
            score: Value::Null,
            band: Value::Null,
            min_score: Value::Null,
            max_score: Value::Null,
            min_vector: Value::Null,
            max_vector: Value::Null,
            version: None,
            vector: None,
            warnings: vec![],
        }
    }

    /// The JSON object printed next to a record by `finding show`.
    pub fn derived_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("level".to_string(), Value::String(self.level.clone()));
        obj.insert("score".to_string(), self.score.clone());
        obj.insert("min_score".to_string(), self.min_score.clone());
        obj.insert("max_score".to_string(), self.max_score.clone());
        obj.insert("min_vector".to_string(), self.min_vector.clone());
        obj.insert("max_vector".to_string(), self.max_vector.clone());
        obj.insert(
            "warnings".to_string(),
            Value::Array(
                self.warnings
                    .iter()
                    .map(|w| Value::String(w.clone()))
                    .collect(),
            ),
        );
        Value::Object(obj)
    }
}

/// Derive the severity view for a record: typed `severity` wins, then the
/// legacy `severity_type`/`cvss_vector` pair.
pub fn view(record: &Value) -> Res<SeverityView> {
    if let Some(sev) = record.get("severity") {
        if let Some(obj) = sev.as_object() {
            return view_typed(obj);
        }
    }
    view_legacy(record)
}

fn view_typed(obj: &Map<String, Value>) -> Res<SeverityView> {
    match obj.get("type").and_then(|v| v.as_str()) {
        Some("cvss") => view_cvss_typed(obj),
        Some("vendor") => {
            let mut view = SeverityView::empty("vendor");
            let label = obj.get("label").and_then(|v| v.as_str()).unwrap_or("");
            view.level = level_for_label(label).to_string();
            Ok(view)
        }
        Some("text") => Ok(SeverityView::empty("text")),
        _ => Ok(SeverityView::empty("severity")),
    }
}

fn view_cvss_typed(obj: &Map<String, Value>) -> Res<SeverityView> {
    let version = obj
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let vector = obj
        .get("vector")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut view = SeverityView::empty("cvss");
    view.version = Some(version.clone());
    let parsed =
        cvss::parse_vector(&vector, Some(&version)).and_then(|(parsed_version, values)| {
            if parsed_version != version {
                return zb_err(format!(
                    "finding: severity.vector version {} does not match severity.version {}",
                    parsed_version, version
                ));
            }
            Ok((parsed_version, values))
        });
    let (parsed_version, values) = match parsed {
        Ok(parsed) => parsed,
        Err(e) => {
            view.warnings.push(e);
            return Ok(view);
        }
    };
    let canonical = cvss::canonical_vector(&parsed_version, &values);
    view.vector = Some(canonical.clone());
    if !matches!(parsed_version.as_str(), "3.1" | "4.0") {
        view.warnings.push(format!(
            "CVSS {} scoring is not implemented; level is unknown (CVSS 3.1 and 4.0 are scored)",
            parsed_version
        ));
        return Ok(view);
    }
    let (uncertain, mut warnings) =
        uncertain_entries(&parsed_version, &values, obj.get("uncertain"))?;
    let center_payload = cvss::score_cvss_vector(&canonical, Some(&parsed_version))?;
    let center_tenths = tenths(&center_payload);
    let center_band = center_payload
        .get("severity")
        .cloned()
        .unwrap_or(Value::Null);
    let (combos, total) = enumerate(&values, &uncertain, UNCERTAIN_CAP);
    if total > combos.len() {
        warnings.push(format!(
            "uncertain enumeration capped at {} of {} combinations",
            combos.len(),
            total
        ));
    }
    let mut min = (center_tenths, canonical.clone());
    let mut max = (center_tenths, canonical.clone());
    for combo in &combos {
        let mut combo_values = values.clone();
        for (metric, value) in combo {
            combo_values.insert(metric.clone(), value.clone());
        }
        let combo_vector = cvss::canonical_vector(&parsed_version, &combo_values);
        let payload = cvss::score_cvss_vector(&combo_vector, Some(&parsed_version))?;
        let score = tenths(&payload);
        if score < min.0 {
            min = (score, combo_vector.clone());
        }
        if score > max.0 {
            max = (score, combo_vector);
        }
    }
    view.level = level_for_tenths(center_tenths).to_string();
    view.score = tenths_value(center_tenths);
    view.band = center_band;
    view.min_score = tenths_value(min.0);
    view.max_score = tenths_value(max.0);
    view.min_vector = Value::String(min.1);
    view.max_vector = Value::String(max.1);
    view.warnings = warnings;
    Ok(view)
}

/// Enumerate uncertain combinations in a deterministic order: the center
/// first, then increasing Hamming distance, lexicographic within a distance.
/// The center is always included, so min <= score <= max holds even when the
/// enumeration is capped. Returns the combinations and the uncapped total.
fn enumerate(
    values: &BTreeMap<String, String>,
    uncertain: &[(String, Vec<String>)],
    cap: usize,
) -> (Vec<Vec<(String, String)>>, usize) {
    let mut lists: Vec<Vec<String>> = vec![];
    let mut centers: Vec<bool> = vec![];
    for (metric, alternatives) in uncertain {
        let mut list: Vec<String> = vec![];
        if let Some(center) = values.get(metric) {
            list.push(center.clone());
            centers.push(true);
        } else {
            centers.push(false);
        }
        for alt in alternatives {
            if !list.contains(alt) {
                list.push(alt.clone());
            }
        }
        lists.push(list);
    }
    let mut total: usize = 1;
    for list in &lists {
        total = total.saturating_mul(list.len());
    }
    let mut combos: Vec<Vec<(usize, usize)>> = vec![vec![]];
    for distance in 1..=lists.len() {
        if combos.len() >= cap {
            break;
        }
        let mut chosen: Vec<(usize, usize)> = vec![];
        collect_distance(&lists, &centers, 0, distance, &mut chosen, &mut combos, cap);
    }
    combos.truncate(cap);
    let named: Vec<Vec<(String, String)>> = combos
        .into_iter()
        .map(|indices| {
            indices
                .into_iter()
                .map(|(index, alt)| (uncertain[index].0.clone(), lists[index][alt].clone()))
                .collect()
        })
        .collect();
    (named, total)
}

fn collect_distance(
    lists: &[Vec<String>],
    centers: &[bool],
    index: usize,
    left: usize,
    chosen: &mut Vec<(usize, usize)>,
    out: &mut Vec<Vec<(usize, usize)>>,
    cap: usize,
) {
    if out.len() >= cap {
        return;
    }
    if index == lists.len() {
        if left == 0 {
            out.push(chosen.clone());
        }
        return;
    }
    let remaining = lists.len() - index;
    if left > remaining {
        return;
    }
    // Center value: only when this metric has one and the remaining metrics
    // can still carry `left` deviations.
    if centers[index] && left < remaining {
        collect_distance(lists, centers, index + 1, left, chosen, out, cap);
    }
    let start = if centers[index] { 1 } else { 0 };
    for alt in start..lists[index].len() {
        if left == 0 || out.len() >= cap {
            break;
        }
        chosen.push((index, alt));
        collect_distance(lists, centers, index + 1, left - 1, chosen, out, cap);
        chosen.pop();
    }
}

fn view_legacy(record: &Value) -> Res<SeverityView> {
    let kind = match record.get("severity_type").and_then(|v| v.as_str()) {
        Some(s) if s.starts_with("cvss-") => s,
        _ => return Ok(SeverityView::empty("legacy-text")),
    };
    let version = kind["cvss-".len()..].to_string();
    let vector = record
        .get("cvss_vector")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if vector.trim().is_empty() {
        return Ok(SeverityView::empty("legacy-cvss"));
    }
    let payload = cvss::score_cvss_vector(vector, Some(&version))?;
    let center = tenths(&payload);
    let mut view = SeverityView::empty("legacy-cvss");
    view.version = Some(version);
    view.vector = payload
        .get("vector")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    view.level = level_for_tenths(center).to_string();
    view.score = tenths_value(center);
    view.band = payload.get("severity").cloned().unwrap_or(Value::Null);
    view.min_score = tenths_value(center);
    view.max_score = tenths_value(center);
    view.min_vector = view
        .vector
        .clone()
        .map(Value::String)
        .unwrap_or(Value::Null);
    view.max_vector = view.min_vector.clone();
    Ok(view)
}

/// Doctor check for `severity_raw` (or a legacy string `severity`): a raw
/// value that carries a CVSS vector must carry a parseable one.
pub fn raw_problems(record: &Value) -> Vec<String> {
    let raw = record
        .get("severity_raw")
        .and_then(|v| v.as_str())
        .or_else(|| record.get("severity").and_then(|v| v.as_str()))
        .unwrap_or("")
        .trim();
    let Some(start) = raw.find("CVSS:") else {
        return vec![];
    };
    let vector = raw[start..]
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches([',', ';', ')', ']', '.']);
    match cvss::score_cvss_vector(vector, None) {
        Ok(_) => vec![],
        Err(e) => vec![format!(
            "severity_raw: cannot parse CVSS vector {}: {}",
            name_text_str(vector),
            e
        )],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cvss_record(version: &str, vector: &str, uncertain: Value) -> Value {
        json!({
            "severity": {
                "type": "cvss",
                "version": version,
                "vector": vector,
                "uncertain": uncertain,
            }
        })
    }

    const V31: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";

    #[test]
    fn published_cvss31_vectors_score_and_level() {
        let cases = [
            (
                "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
                9.8,
                "critical",
            ),
            (
                "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N",
                6.1,
                "medium",
            ),
            ("CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:H/I:H/A:H", 7.8, "high"),
            ("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:N/A:N", 0.0, "none"),
        ];
        for (vector, score, level) in cases {
            let view = view(&cvss_record("3.1", vector, json!({}))).unwrap();
            assert_eq!(view.score.as_f64(), Some(score), "{}", vector);
            assert_eq!(view.level, level, "{}", vector);
            assert_eq!(view.min_score.as_f64(), Some(score), "{}", vector);
            assert_eq!(view.max_score.as_f64(), Some(score), "{}", vector);
            assert_eq!(view.min_vector, view.max_vector, "{}", vector);
        }
    }

    #[test]
    fn level_bands_cover_the_rounding_edges() {
        let cases = [
            (0, "none"),
            (1, "low"),
            (39, "low"),
            (40, "medium"),
            (69, "medium"),
            (70, "high"),
            (89, "high"),
            (90, "critical"),
            (100, "critical"),
        ];
        let levels = [
            "critical",
            "high",
            "medium",
            "low",
            "informational",
            "none",
            "unknown",
        ];
        for (tenths, level) in cases {
            assert_eq!(level_for_tenths(tenths), level, "{}", tenths);
            assert!(levels.contains(&level));
        }
        assert_eq!(level_for_label("Moderate"), "medium");
        assert_eq!(level_for_label("INFO"), "informational");
        assert_eq!(level_for_label("weird"), "unknown");
    }

    #[test]
    fn uncertain_range_bounds_the_center() {
        let record = cvss_record("3.1", V31, json!({"PR": ["N", "L"]}));
        let view = view(&record).unwrap();
        assert_eq!(view.score.as_f64(), Some(9.8));
        assert_eq!(view.min_score.as_f64(), Some(8.8));
        assert_eq!(view.max_score.as_f64(), Some(9.8));
        let center = cvss::parse_vector(V31, Some("3.1")).unwrap().1;
        for bound in [&view.min_vector, &view.max_vector] {
            let text = bound.as_str().unwrap();
            let values = cvss::parse_vector(text, Some("3.1")).unwrap().1;
            for (metric, value) in &values {
                if metric != "PR" {
                    assert_eq!(
                        Some(value),
                        center.get(metric),
                        "{} differs on {}",
                        text,
                        metric
                    );
                }
            }
        }
    }

    #[test]
    fn uncertain_enumeration_is_capped_and_keeps_bounds() {
        let record = cvss_record(
            "3.1",
            V31,
            json!({"AV": ["A", "L", "P"], "AC": ["H"], "PR": ["L", "H"], "UI": ["R"]}),
        );
        let view = view(&record).unwrap();
        assert!(
            view.warnings.iter().any(|w| w.contains("capped at 32")),
            "{:?}",
            view.warnings
        );
        let score = view.score.as_f64().unwrap();
        assert!(view.min_score.as_f64().unwrap() <= score);
        assert!(score <= view.max_score.as_f64().unwrap());
    }

    #[test]
    fn derived_keys_are_refused_in_stored_severity() {
        for key in DERIVED_KEYS {
            let mut severity = json!({"type": "cvss", "version": "3.1", "vector": V31});
            severity
                .as_object_mut()
                .unwrap()
                .insert(key.to_string(), json!("x"));
            let err = validate(&severity).unwrap_err();
            assert!(err.contains(key), "{}", err);
        }
    }

    #[test]
    fn uncertain_validation_names_bad_metric_value_and_duplicate() {
        let err = view(&cvss_record("3.1", V31, json!({"ZZ": ["N"]}))).unwrap_err();
        assert!(err.contains("ZZ") && err.contains("metric"), "{}", err);
        let err = view(&cvss_record("3.1", V31, json!({"PR": ["Z"]}))).unwrap_err();
        assert!(err.contains("PR") && err.contains("not one of"), "{}", err);
        let err = view(&cvss_record("3.1", V31, json!({"PR": ["L", "L"]}))).unwrap_err();
        assert!(err.contains("twice"), "{}", err);
    }

    #[test]
    fn uncertain_missing_center_is_a_warning_not_an_error() {
        let severity = cvss_record("3.1", V31, json!({"PR": ["L"]}));
        let severity = severity.get("severity").unwrap();
        let warnings = validate(severity).unwrap();
        assert!(
            warnings.iter().any(|w| w.contains("does not include")),
            "{:?}",
            warnings
        );
    }

    #[test]
    fn published_cvss40_vectors_score_and_level() {
        // FIRST CVSS v4.0 specification and examples document scores.
        let cases = [
            (
                "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H",
                10.0,
                "critical",
            ),
            (
                "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:N/VI:N/VA:N/SC:N/SI:N/SA:N",
                0.0,
                "none",
            ),
            (
                "CVSS:4.0/AV:P/AC:H/AT:P/PR:H/UI:A/VC:N/VI:N/VA:N/SC:N/SI:N/SA:N",
                0.0,
                "none",
            ),
            (
                "CVSS:4.0/AV:L/AC:L/AT:P/PR:L/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
                7.3,
                "high",
            ),
            (
                "CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:N/VC:H/VI:L/VA:L/SC:N/SI:N/SA:N",
                8.3,
                "high",
            ),
            (
                "CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:N/VC:H/VI:L/VA:L/SC:N/SI:N/SA:N/CR:H/IR:L/AR:L/MAV:N/MAC:H/MVC:H/MVI:L/MVA:L",
                8.1,
                "high",
            ),
            (
                "CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:P/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
                7.7,
                "high",
            ),
            (
                "CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:P/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/E:U",
                5.2,
                "medium",
            ),
            (
                "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
                9.3,
                "critical",
            ),
            (
                "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:N/VI:N/VA:H/SC:N/SI:N/SA:N",
                8.7,
                "high",
            ),
        ];
        for (vector, score, level) in cases {
            let view = view(&cvss_record("4.0", vector, json!({}))).unwrap();
            assert_eq!(view.score.as_f64(), Some(score), "{}", vector);
            assert_eq!(view.level, level, "{}", vector);
            assert_eq!(view.min_score.as_f64(), Some(score), "{}", vector);
            assert_eq!(view.max_score.as_f64(), Some(score), "{}", vector);
            assert_eq!(view.min_vector, view.max_vector, "{}", vector);
            assert!(view.warnings.is_empty(), "{}: {:?}", vector, view.warnings);
        }
    }

    #[test]
    fn cvss40_uncertain_range_bounds_the_center() {
        let vector = "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N";
        let record = cvss_record("4.0", vector, json!({"PR": ["N", "L"], "E": ["A", "U"]}));
        let view = view(&record).unwrap();
        assert_eq!(view.score.as_f64(), Some(9.3));
        assert_eq!(view.min_score.as_f64(), Some(6.3));
        assert_eq!(view.max_score.as_f64(), Some(9.3));
        let center = cvss::parse_vector(vector, Some("4.0")).unwrap().1;
        for bound in [&view.min_vector, &view.max_vector] {
            let text = bound.as_str().unwrap();
            let values = cvss::parse_vector(text, Some("4.0")).unwrap().1;
            for (metric, value) in &values {
                if metric != "PR" && metric != "E" {
                    assert_eq!(
                        Some(value),
                        center.get(metric),
                        "{} differs on {}",
                        text,
                        metric
                    );
                }
            }
        }
    }

    #[test]
    fn unscored_version_is_unknown_with_a_warning() {
        let record = cvss_record(
            "3.0",
            "CVSS:3.0/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
            json!({}),
        );
        let view = view(&record).unwrap();
        assert_eq!(view.level, "unknown");
        assert!(view.score.is_null());
        assert!(!view.warnings.is_empty());
    }

    #[test]
    fn vendor_and_text_levels() {
        let vendor = json!({"severity": {"type": "vendor", "vendor": "acme", "label": "Moderate"}});
        assert_eq!(view(&vendor).unwrap().level, "medium");
        let text = json!({"severity": {"type": "text", "value": "5.9"}});
        assert_eq!(view(&text).unwrap().level, "unknown");
    }

    #[tear_pbt::test]
    fn typed_cvss_derivation_invariants_property() {
        use tear_pbt::prelude::*;
        let vector_gen = gens::constant_from([
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
            "CVSS:3.1/AV:L/AC:H/PR:L/UI:R/S:C/C:L/I:L/A:N",
            "CVSS:3.1/AV:P/AC:H/PR:H/UI:R/S:U/C:N/I:N/A:N",
            "CVSS:3.1/AV:A/AC:L/PR:L/UI:N/S:C/C:H/I:N/A:L",
        ]);
        let metric_gen = gens::constant_from(["AV", "AC", "PR", "UI", "S", "C", "I", "A"]);
        let picks_gen = gens::vec(gens::tuple((metric_gen, gens::u8_range(0..=255))), 0..=4);
        let derived_gen = gens::constant_from(DERIVED_KEYS.iter().copied().collect::<Vec<_>>());
        property(
            gens::tuple((vector_gen, picks_gen, derived_gen)),
            |_cx, (vector, picks, derived_key): (&str, Vec<(&str, u8)>, &str)| {
                let mut uncertain = Map::new();
                for (metric, pick) in picks {
                    let values = cvss::metric_values("3.1", metric).unwrap();
                    let value = values[(pick as usize) % values.len()];
                    let entry = uncertain
                        .entry(metric.to_string())
                        .or_insert_with(|| Value::Array(vec![]));
                    if let Value::Array(list) = entry {
                        let value = Value::String(value.to_string());
                        if !list.contains(&value) {
                            list.push(value);
                        }
                    }
                }
                let severity = json!({
                    "type": "cvss",
                    "version": "3.1",
                    "vector": vector,
                    "uncertain": uncertain,
                });
                if let Err(e) = validate(&severity) {
                    prop_assert!(false, "generated severity must validate: {}", e);
                    return;
                }
                let record = json!({"severity": severity});
                let view = view(&record).expect("3.1 derives");
                let score = view.score.as_f64().expect("3.1 is scored");
                let min = view.min_score.as_f64().unwrap();
                let max = view.max_score.as_f64().unwrap();
                prop_assert!(
                    min <= score && score <= max,
                    "range bounds the center: {} <= {} <= {}",
                    min,
                    score,
                    max
                );
                prop_assert_eq!(
                    view.level.as_str(),
                    level_for_tenths((score * 10.0).round() as i64)
                );
                let center = cvss::parse_vector(vector, Some("3.1")).unwrap().1;
                for bound in [&view.min_vector, &view.max_vector] {
                    let Some(text) = bound.as_str() else { continue };
                    for (metric, value) in cvss::parse_vector(text, Some("3.1")).unwrap().1 {
                        if !uncertain.contains_key(metric.as_str()) {
                            prop_assert_eq!(
                                Some(&value),
                                center.get(&metric),
                                "{} differs on {}",
                                text,
                                metric
                            );
                        }
                    }
                }
                let mut stored = severity.clone();
                stored
                    .as_object_mut()
                    .unwrap()
                    .insert(derived_key.to_string(), json!(1));
                prop_assert!(
                    validate(&stored).is_err(),
                    "{} must never be stored",
                    derived_key
                );
            },
        )
        .example((
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
            vec![("AV", 1u8)],
            "score",
        ))
        .check();
    }

    #[test]
    fn legacy_fields_still_derive() {
        let record = json!({"severity_type": "cvss-3.1", "cvss_vector": V31});
        let view = view(&record).unwrap();
        assert_eq!(view.score.as_f64(), Some(9.8));
        assert_eq!(view.level, "critical");
    }
}
