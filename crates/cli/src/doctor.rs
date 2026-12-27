use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::confined::read_within;
use crate::record_files::{record_dir_of, require_record_dir};
use crate::commands2::policy_snapshot_hashes;
use crate::gc::{gc_registry_problems, resolve_cache_root};
use crate::install_init::{workspace_links, WORKSPACE_LINKS};
use crate::misc::{config_problems, load_config};
use crate::secrets::{redact, scan_secrets_keys, unparsed_detail, value_looks_secret};
use crate::store::*;
use crate::util::*;

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.display().to_string())
}

fn dangling_refs(store: &Store, kind: &str, record: &Value) -> Vec<String> {
    let mut problems = vec![];
    match kind {
        "program" => {
            if let Some(vendor) = get_str(record, "vendor") {
                if !vendor.is_empty() {
                    let exists = store
                        .vendor_file(&vendor)
                        .map(|p| store.record_exists(&p))
                        .unwrap_or(false);
                    if !exists {
                        problems.push(format!(
                            "dangling ref: program.vendor \'{}\'",
                            name_text_str(&vendor)
                        ));
                    }
                }
            }
        }
        "vendor" => {
            if let Some(programs) = record.get("programs").and_then(|v| v.as_array()) {
                for reference in programs {
                    let ref_s = reference
                        .as_str()
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| python_str(reference));
                    if let Err(exc) = store.resolve_program(&ref_s) {
                        problems.push(format!(
                            "dangling ref: vendor.programs \'{}\' ({})",
                            name_text_str(&ref_s),
                            exc
                        ));
                    }
                }
            }
        }
        "hunt" => {
            if let Some(program) = get_str(record, "program") {
                if !program.is_empty() {
                    if let Err(exc) = store.resolve_program(&program) {
                        problems.push(format!(
                            "dangling ref: hunt.program \'{}\' ({})",
                            name_text_str(&program),
                            exc
                        ));
                    }
                }
            }
            if let Some(findings) = record.get("findings").and_then(|v| v.as_array()) {
                for reference in findings {
                    let ref_s = reference
                        .as_str()
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| python_str(reference));
                    if let Err(exc) = store.resolve_finding(&ref_s) {
                        problems.push(format!(
                            "dangling ref: hunt.findings \'{}\' ({})",
                            name_text_str(&ref_s),
                            exc
                        ));
                    }
                }
            }
        }
        "finding" => {
            let program = get_str(record, "program").unwrap_or_default();
            if store.resolve_program(&program).is_err() {
                problems.push(format!(
                    "dangling ref: finding.program \'{}\'",
                    name_text_str(&program)
                ));
            }
            if let Some(hunt) = get_str(record, "hunt") {
                if !hunt.is_empty() && store.load_hunt(&hunt).is_err() {
                    problems.push(format!(
                        "dangling ref: finding.hunt \'{}\'",
                        name_text_str(&hunt)
                    ));
                }
            }
        }
        _ => {}
    }
    problems
}

fn doctor_report(
    errors_orig: Vec<String>,
    warnings_orig: Vec<String>,
    info_orig: Vec<String>,
    as_json: bool,
) -> i32 {
    let errors: Vec<String> = errors_orig.iter().map(|e| redact(e)).collect();
    let warnings: Vec<String> = warnings_orig.iter().map(|e| redact(e)).collect();
    let info: Vec<String> = info_orig.iter().map(|e| redact(e)).collect();
    if as_json {
        print_json(&make_obj(vec![
            (
                "errors",
                Value::Array(errors.iter().map(|e| Value::String(e.clone())).collect()),
            ),
            (
                "warnings",
                Value::Array(warnings.iter().map(|e| Value::String(e.clone())).collect()),
            ),
            (
                "info",
                Value::Array(info.iter().map(|e| Value::String(e.clone())).collect()),
            ),
        ]));
    } else {
        for m in &errors {
            println!("ERROR {}", m);
        }
        for m in &warnings {
            println!("WARN {}", m);
        }
        for m in &info {
            println!("INFO {}", m);
        }
        println!(
            "doctor: {} errors, {} warnings",
            errors.len(),
            warnings.len()
        );
    }
    if errors.is_empty() {
        0
    } else {
        1
    }
}

fn finding_scratch_path(root: &Path, path: &Path) -> bool {
    let Ok(relp) = path.strip_prefix(root) else {
        return false;
    };
    let parts: Vec<String> = relp
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    parts.len() > 5 && parts[0] == "findings" && parts[4] == ".scratch"
}

fn program_policy_path(root: &Path, path: &Path) -> bool {
    let Ok(relp) = path.strip_prefix(root) else {
        return false;
    };
    let parts: Vec<String> = relp
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    parts.len() == 4 && parts[0] == "programs" && parts[3] == "policy.md"
}

fn load_scan_exemptions(store: &Store) -> Res<HashMap<PathBuf, String>> {
    let mut exemptions: HashMap<PathBuf, String> = HashMap::new();
    for (finding_dir, data) in store.records_of("finding")? {
        let Some(entries) = data.get("scan_exempt") else {
            continue;
        };
        if validate_scan_exempt(entries).is_err() {
            continue;
        }
        if let Some(arr) = entries.as_array() {
            for entry in arr {
                let Some(p) = entry.get("path").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(sha) = entry.get("sha256").and_then(|v| v.as_str()) else {
                    continue;
                };
                let base = finding_dir.clone();
                exemptions.insert(base.join(p), sha.to_string());
            }
        }
    }
    Ok(exemptions)
}

pub fn payout_band_not_recorded(
    state: Option<&str>,
    offers: Option<&Value>,
    payout: Option<&Value>,
) -> bool {
    let rows_recorded = matches!(
        payout.and_then(|p| p.get("rows")),
        Some(Value::Array(rows)) if !rows.is_empty()
    );
    let fetched_recorded = payout
        .and_then(|p| p.get("fetched_at"))
        .map(|v| value_is_truthy(Some(v)))
        .unwrap_or(false);
    state == Some("open")
        && offers == Some(&Value::Bool(true))
        && !rows_recorded
        && !fetched_recorded
}

/// A link in a record folder that leads out of it, which the content scans do
/// not follow. An attachment is a link to any file that was attached.
fn scan_stays_out(store: &Store, path: &Path) -> bool {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return false;
    }
    let Some(dir) = record_dir_of(store, path) else {
        return false;
    };
    let Some(inner) = path.strip_prefix(&dir).ok().and_then(Path::to_str) else {
        return false;
    };
    !inner.starts_with("attachments/")
        && matches!(read_within(&dir, inner), Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
}

/// The record files that no report or check will read, as links lead them out.
fn files_leading_out(root: &Path, dir: &Path, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            matches!(read_within(dir, name), Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
        })
        .map(|name| format!("{}: leads out of its folder", rel(root, &dir.join(name))))
        .collect()
}

pub fn cmd_doctor(store: &Store, as_json: bool) -> Res<i32> {
    let root = store.root.clone();
    let mut errors: Vec<String> = vec![];
    let mut warnings: Vec<String> = vec![];
    let mut info: Vec<String> = vec![];
    if !root.exists() {
        errors.push(format!("store root does not exist: {}", root.display()));
        return Ok(doctor_report(errors, warnings, info, as_json));
    }
    let archive = root.join("archive");
    let (db_errors, db_info) = store.schema_problems();
    errors.extend(db_errors);
    info.extend(db_info);
    let marker_path = root.join(MARKER);
    if !marker_path.is_file() {
        errors.push(format!("{}: missing store marker", MARKER));
    } else {
        let marker = marker_data(&marker_path);
        let role = obj_get(&marker, "role").cloned().unwrap_or(Value::Null);
        if role.as_str() == Some(WORKSPACE_ROLE) {
            errors.push(format!(
                "{}: is a workspace marker, not a store marker",
                MARKER
            ));
        } else if !matches!(role, Value::Null) && role.as_str() != Some("store") {
            errors.push(format!("{}: unknown role {}", MARKER, mask_value(&role)));
        }
    }
    let program_records = match store.records_of("program") {
        Ok(records) => records,
        Err(e) => {
            errors.push(e);
            vec![]
        }
    };
    for (program_path, program) in program_records {
        let payout = obj_get(&program, "payout");
        if payout_band_not_recorded(
            get_str(&program, "state").as_deref(),
            obj_get(&program, "offers_bounties"),
            payout,
        ) {
            warnings.push(format!(
                "{}: payout band not recorded; refresh the snapshot (use the MCP tool {})",
                rel(&root, &program_path),
                crate::server_guard::tool_for(&["policy", "fetch"])
            ));
        }
    }
    for policy_path in glob_rel(&root, "programs/*/*/policy.md") {
        if !policy_path.is_file() {
            continue;
        }
        let (front_sha, body_sha, problem) = policy_snapshot_hashes(&policy_path);
        if let Some(p) = problem {
            let label = if p == "utf8" { "utf8" } else { "unreadable" };
            errors.push(format!(
                "{}: policy snapshot {}",
                rel(&root, &policy_path),
                label
            ));
        } else if front_sha.is_some() && front_sha != body_sha {
            errors.push(format!(
                "{}: frontmatter sha256 does not match the policy body; refresh the snapshot (use the MCP tool {})",
                rel(&root, &policy_path),
                crate::server_guard::tool_for(&["policy", "fetch"])
            ));
        }
    }
    for path in walk_all(&root) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with(".zb-tmp-") {
            errors.push(format!("{}: leftover temp file", rel(&root, &path)));
        }
    }
    let exemptions = match load_scan_exemptions(store) {
        Ok(exemptions) => exemptions,
        Err(e) => {
            errors.push(e);
            HashMap::new()
        }
    };
    let mut exemption_items: Vec<(&PathBuf, &String)> = exemptions.iter().collect();
    exemption_items.sort_by(|a, b| a.0.cmp(b.0));
    for (path, _) in &exemption_items {
        if !path.is_file() {
            warnings.push(format!(
                "{}: stale scan_exempt: file not found",
                rel(&root, path)
            ));
        }
    }
    let key_check = |path: &Path| -> (bool, Option<String>) {
        match exemptions.get(path) {
            None => (true, None),
            Some(expected) => {
                let data = std::fs::read(path).unwrap_or_default();
                if sha256_hex(&data) == *expected {
                    (false, None)
                } else {
                    (
                        true,
                        Some(format!(
                            "{}: stale scan_exempt: sha256 no longer matches the file",
                            rel(&root, path)
                        )),
                    )
                }
            }
        }
    };
    // SQLite records: the same checks the JSON tree used to get, now over
    // the database rows with their virtual record paths. Raw rows so one
    // corrupt record is reported without hiding the rest.
    let records = match store.all_records_raw() {
        Ok(records) => records,
        Err(e) => {
            errors.push(e);
            vec![]
        }
    };
    for (path, kind, text) in records {
        let label = rel(&root, &path);
        let data: Value = match serde_json::from_str(&text) {
            Ok(data) => data,
            Err(e) => {
                errors.push(format!("{}: invalid JSON in store: {}", label, e));
                continue;
            }
        };
        if let Err(msg) = validate_record(kind, &data) {
            errors.push(format!("{}: {}", label, msg));
        }
        if kind == "finding" {
            for problem in crate::severity::raw_problems(&data) {
                errors.push(format!("{}: {}", label, problem));
            }
            let finding_dir = path.clone();
            if let Some(problem) = crate::stages::report_doctor_problem(&finding_dir, &data) {
                errors.push(format!("{}: {}", label, problem));
            }
            let mut unknown_codes: Vec<&String> = data
                .get("risk")
                .and_then(|risk| risk.get("reasons"))
                .and_then(|reasons| reasons.as_object())
                .map(|reasons| {
                    reasons
                        .keys()
                        .filter(|code| !DEFAULT_RISK_CODES.contains(&code.as_str()))
                        .collect()
                })
                .unwrap_or_default();
            unknown_codes.sort();
            for code in unknown_codes {
                info.push(format!(
                    "{}: unknown risk code '{}' (custom codes are allowed; defaults are documented in docs/zb.md)",
                    label,
                    name_text_str(code)
                ));
            }
        }
        for problem in dangling_refs(store, kind, &data) {
            errors.push(format!("{}: {}", label, problem));
        }
        for hit in scan_secrets_keys(&data, true) {
            errors.push(format!("{}: {}", label, hit));
        }
    }
    let event_rows = match store.all_events_raw() {
        Ok(rows) => rows,
        Err(e) => {
            errors.push(e);
            vec![]
        }
    };
    for (program, text) in event_rows {
        let label = format!("programs/{}/events.jsonl", program);
        let record: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(e) => {
                errors.push(format!("{}: invalid JSONL line: {}", label, e));
                continue;
            }
        };
        for key in ["ts", "event"] {
            if !value_is_truthy(obj_get(&record, key)) {
                errors.push(format!("{}: missing required key '{}'", label, key));
            }
        }
        for hit in scan_secrets_keys(&record, true) {
            errors.push(format!("{}: {}", label, hit));
        }
    }
    let ledger_rows = match store.ledger_raw() {
        Ok(rows) => rows,
        Err(e) => {
            errors.push(e);
            vec![]
        }
    };
    for (index, text) in ledger_rows.iter().enumerate() {
        let label = format!("ledger.jsonl:{}", index + 1);
        let record: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(e) => {
                errors.push(format!("{}: invalid JSONL line: {}", label, e));
                continue;
            }
        };
        for key in ["ts", "target", "verdict"] {
            if !value_is_truthy(obj_get(&record, key)) {
                errors.push(format!("{}: missing required key '{}'", label, key));
            }
        }
        if let Some(verdict) = record.get("verdict") {
            if value_is_truthy(Some(verdict)) {
                let ok = verdict
                    .as_str()
                    .map(|s| LEDGER_VERDICTS.contains(&s))
                    .unwrap_or(false);
                if !ok {
                    errors.push(format!(
                        "{}: bad enum for verdict: {}",
                        label,
                        mask_value(verdict)
                    ));
                }
            }
        }
        for hit in scan_secrets_keys(&record, true) {
            errors.push(format!("{}: {}", label, hit));
        }
    }
    // JSON files
    for path in rglob_suffix(&root, "*.json") {
        if !path.is_file() || scan_stays_out(store, &path) {
            continue;
        }
        // scan_unparsed_evidence
        if finding_scratch_path(&root, &path) {
            let text =
                String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).to_string();
            if let Some(detail) = unparsed_detail(&text, ".json") {
                warnings.push(format!("{}: {}", rel(&root, &path), detail));
                if let Some(found) = value_looks_secret(&text) {
                    errors.push(format!(
                        "{}: secret-looking value: {}",
                        rel(&root, &path),
                        mask_value_str(&found)
                    ));
                }
                let (_, stale) = key_check(&path);
                if let Some(s) = stale {
                    warnings.push(s);
                }
                continue;
            }
        }
        let archived = path_is_under(&path, &archive);
        let mut target_is_warnings = archived;
        if std::str::from_utf8(&std::fs::read(&path).unwrap_or_default()).is_err() {
            let line = format!("{}: not valid UTF-8", rel(&root, &path));
            if target_is_warnings {
                warnings.push(line);
            } else {
                errors.push(line);
            }
            continue;
        }
        let data = match read_json(&path) {
            Ok(d) => d,
            Err(msg) => {
                if target_is_warnings {
                    warnings.push(msg);
                } else {
                    errors.push(msg);
                }
                continue;
            }
        };
        let (check_keys, stale) = key_check(&path);
        let hits = scan_secrets_keys(&data, check_keys);
        for hit in &hits {
            let line = format!("{}: {}", rel(&root, &path), hit);
            if archived {
                warnings.push(line);
            } else {
                errors.push(line);
            }
        }
        if let Some(s) = stale {
            if !hits.is_empty() {
                if archived {
                    warnings.push(s);
                } else {
                    errors.push(s);
                }
            } else {
                warnings.push(s);
            }
        }
        let _ = &mut target_is_warnings;
    }
    // JSONL files
    for path in rglob_suffix(&root, "*.jsonl") {
        if !path.is_file() || scan_stays_out(store, &path) {
            continue;
        }
        let archived = path_is_under(&path, &archive);
        let evidence = finding_scratch_path(&root, &path);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                let line = format!("{}: {}", rel(&root, &path), os_error_text(&e));
                if archived {
                    warnings.push(line);
                } else {
                    errors.push(line);
                }
                continue;
            }
        };
        let text: String = if evidence {
            String::from_utf8_lossy(&bytes).to_string()
        } else {
            match String::from_utf8(bytes.clone()) {
                Ok(t) => t,
                Err(e) => {
                    let line = format!("{}: {}", rel(&root, &path), e);
                    if archived {
                        warnings.push(line);
                    } else {
                        errors.push(line);
                    }
                    continue;
                }
            }
        };
        let unparsed = if evidence {
            unparsed_detail(&text, ".jsonl")
        } else {
            None
        };
        if let Some(u) = &unparsed {
            warnings.push(format!("{}: {}", rel(&root, &path), u));
        }
        let (check_keys, stale) = key_check(&path);
        let mut found_hits = false;
        for (idx, line_text) in text.lines().enumerate() {
            let number = idx + 1;
            if line_text.trim().is_empty() {
                continue;
            }
            let parsed: Result<Value, serde_json::Error> = serde_json::from_str(line_text);
            let record = match parsed {
                Ok(v) => v,
                Err(e) => {
                    if !evidence {
                        let line = format!(
                            "{}:{}: invalid JSONL line: {}",
                            rel(&root, &path),
                            number,
                            e
                        );
                        if archived {
                            warnings.push(line);
                        } else {
                            errors.push(line);
                        }
                        continue;
                    }
                    if let Some(found) = value_looks_secret(line_text) {
                        found_hits = true;
                        let line = format!(
                            "{}:{}: secret-looking value: {}",
                            rel(&root, &path),
                            number,
                            mask_value_str(&found)
                        );
                        if archived {
                            warnings.push(line);
                        } else {
                            errors.push(line);
                        }
                    }
                    continue;
                }
            };
            if unparsed.is_none() && !record.is_object() {
                let line = format!(
                    "{}:{}: JSONL line is not an object",
                    rel(&root, &path),
                    number
                );
                if archived {
                    warnings.push(line);
                } else {
                    errors.push(line);
                }
                continue;
            }
            if !archived && unparsed.is_none() {
                let fname = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                // lanes/ is data from before lanes were removed, not yet
                // archived by scripts/archive-lane-data.py.
                if fname == "events.jsonl" && path != root.join("lanes").join("events.jsonl") {
                    for key in ["ts", "event"] {
                        if !value_is_truthy(obj_get(&record, key)) {
                            errors.push(format!(
                                "{}:{}: missing required key \'{}\'",
                                rel(&root, &path),
                                number,
                                key
                            ));
                        }
                    }
                }
                if fname == "ledger.jsonl" {
                    for key in ["ts", "target", "verdict"] {
                        if !value_is_truthy(obj_get(&record, key)) {
                            errors.push(format!(
                                "{}:{}: missing required key \'{}\'",
                                rel(&root, &path),
                                number,
                                key
                            ));
                        }
                    }
                    if let Some(verdict) = record.get("verdict") {
                        if value_is_truthy(Some(verdict)) {
                            let ok = verdict
                                .as_str()
                                .map(|s| LEDGER_VERDICTS.contains(&s))
                                .unwrap_or(false);
                            if !ok {
                                errors.push(format!(
                                    "{}:{}: bad enum for verdict: {}",
                                    rel(&root, &path),
                                    number,
                                    mask_value(verdict)
                                ));
                            }
                        }
                    }
                }
            }
            let hits = scan_secrets_keys(&record, check_keys);
            for hit in &hits {
                found_hits = true;
                let line = format!("{}:{}: {}", rel(&root, &path), number, hit);
                if archived {
                    warnings.push(line);
                } else {
                    errors.push(line);
                }
            }
        }
        if let Some(s) = stale {
            if found_hits {
                if archived {
                    warnings.push(s);
                } else {
                    errors.push(s);
                }
            } else {
                warnings.push(s);
            }
        }
    }
    // Markdown files
    for path in rglob_suffix(&root, "*.md") {
        if !path.is_file() || scan_stays_out(store, &path) {
            continue;
        }
        if path.file_name().map(|n| n.to_string_lossy()) == Some("policy.md".into())
            && program_policy_path(&root, &path)
        {
            continue;
        }
        let archived = path_is_under(&path, &archive);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                let line = format!("{}: {}", rel(&root, &path), os_error_text(&e));
                if archived {
                    warnings.push(line);
                } else {
                    errors.push(line);
                }
                continue;
            }
        };
        if let Some(found) = value_looks_secret(&text) {
            let line = format!(
                "{}: secret-looking value: {}",
                rel(&root, &path),
                mask_value_str(&found)
            );
            if archived {
                warnings.push(line);
            } else {
                errors.push(line);
            }
        }
    }
    // Finding directory entries
    let finding_paths = match store.record_paths("finding") {
        Ok(paths) => paths,
        Err(e) => {
            errors.push(e);
            vec![]
        }
    };
    for kind in ["hunt", "program"] {
        for record in store.record_paths(kind).unwrap_or_default() {
            let Some(directory) = record.parent() else {
                continue;
            };
            if let Err(e) = require_record_dir(store, directory) {
                errors.push(e);
                continue;
            }
            if kind == "program" {
                errors.extend(files_leading_out(&root, directory, &["policy.md", "notes.md"]));
            }
        }
    }
    for finding_dir in finding_paths {
        let directory = finding_dir;
        if let Err(e) = require_record_dir(store, &directory) {
            errors.push(e);
            continue;
        }
        errors.extend(files_leading_out(&root, &directory, &["FORM.md", "NOTES.md"]));
        let poc = directory.join("POC.mp4");
        let poc_is_link = std::fs::symlink_metadata(&poc)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if poc_is_link && !poc.exists() {
            errors.push(format!("{}: broken symlink", rel(&root, &poc)));
        }
        let attachments_dir = directory.join("attachments");
        match std::fs::symlink_metadata(&attachments_dir) {
            Ok(md) if md.file_type().is_symlink() => {
                errors.push(format!(
                    "{}: attachments is a symlink (expected a directory of relative symlinks)",
                    rel(&root, &attachments_dir)
                ));
            }
            Ok(md) if !md.is_dir() => {
                errors.push(format!(
                    "{}: attachments is not a directory (expected a directory of relative symlinks)",
                    rel(&root, &attachments_dir)
                ));
            }
            Ok(_) => {
                if let Ok(entries) = std::fs::read_dir(&attachments_dir) {
                    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                    paths.sort();
                    for entry in paths {
                        let shown = rel(&root, &entry);
                        match std::fs::symlink_metadata(&entry) {
                            Ok(md) if md.file_type().is_symlink() => match std::fs::read_link(&entry) {
                                Ok(target) if target.is_absolute() => errors.push(format!(
                                    "{}: attachments entry is an absolute symlink (expected a relative symlink)",
                                    shown
                                )),
                                Ok(_) if !entry.exists() => {
                                    errors.push(format!("{}: broken symlink", shown))
                                }
                                _ => {}
                            },
                            _ => errors.push(format!(
                                "{}: attachments entry is not a symlink (expected a relative symlink)",
                                shown
                            )),
                        }
                    }
                }
            }
            Err(_) => {}
        }
        let allowed: [&str; 7] = [
            "FORM.md",
            "NOTES.md",
            "POC.mp4",
            "attachments",
            ".scratch",
            ".git",
            ".gitignore",
        ];
        if let Ok(entries) = std::fs::read_dir(&directory) {
            let mut names: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            names.sort();
            for entry in names {
                let name = entry
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if !allowed.contains(&name.as_str()) {
                    warnings.push(format!(
                        "{}: unexpected entry in finding directory",
                        rel(&root, &entry)
                    ));
                }
            }
        }
    }
    // Program policy warnings
    for (program_json, record) in store.records_of("program").unwrap_or_default() {
        let directory = program_json.parent().unwrap().to_path_buf();
        if get_str(&record, "state").as_deref() != Some("ineligible")
            && !directory.join("policy.md").is_file()
        {
            warnings.push(format!("{}: no policy.md", rel(&root, &directory)));
        }
        if get_str(&record, "state").as_deref() != Some("ineligible") {
            let shown = rel(&root, &directory);
            let platform = get_str_or_empty(&record, "platform");
            let handle = get_str_or_empty(&record, "handle");
            let reference = format!("{}/{}", platform, handle);
            if let Ok(missing) = crate::snapshots::missing_required_snapshots(
                store,
                crate::snapshots::SubjectKind::Program,
                &reference,
            ) {
                if !missing.is_empty() {
                    warnings.push(format!(
                        "{}: missing program snapshots: {}",
                        shown,
                        missing.join(", ")
                    ));
                }
            }
            if let Ok((platform_found, missing_platform, platform_problem)) =
                crate::snapshots::platform_gap(store, &platform)
            {
                if !platform_found {
                    if platform.trim().is_empty() {
                        warnings.push(format!(
                            "{}: platform rules missing: program has no platform",
                            shown
                        ));
                    } else {
                        warnings.push(format!(
                            "{}: platform rules missing for {}: {}",
                            shown,
                            name_text_str(&platform),
                            platform_problem
                                .unwrap_or_else(|| "platform record not found".to_string())
                        ));
                    }
                } else if !missing_platform.is_empty() {
                    warnings.push(format!(
                        "{}: missing platform rules for {}: {}",
                        shown,
                        name_text_str(&platform),
                        missing_platform.join(", ")
                    ));
                }
            }
        }
        let meta = obj_get(&record, "policy").cloned().unwrap_or(Value::Null);
        if let Some(fetched) = meta.get("fetched_at") {
            if value_is_truthy(Some(fetched)) {
                match fetched.as_str().and_then(|s| parse_ts(s).ok()) {
                    None => warnings.push(format!(
                        "{}: invalid policy fetched_at {}",
                        rel(&root, &directory),
                        mask_value(fetched)
                    )),
                    Some(ts) => {
                        let age = chrono::Utc::now() - ts;
                        if age.num_seconds() > 30 * 86400 {
                            warnings.push(format!(
                                "{}: policy snapshot is older than 30 days",
                                rel(&root, &directory)
                            ));
                        }
                    }
                }
            }
        }
    }
    let mut config_data: Option<Value> = None;
    if root.join("config.json").is_file() {
        match read_json(&root.join("config.json")) {
            Ok(data) => {
                errors.extend(config_problems(&data));
                config_data = Some(data);
            }
            Err(msg) => errors.push(msg),
        }
    }
    let (registry_error, registry_warning) = gc_registry_problems(&resolve_cache_root());
    if let Some(e) = registry_error {
        errors.push(e);
    }
    if let Some(w) = registry_warning {
        warnings.push(w);
    }
    let configs_dir = root.join("configs");
    let releases_dir = configs_dir.join("releases");
    let current = configs_dir.join("current");
    let current_is_link = std::fs::symlink_metadata(&current)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if current_is_link {
        if !current.exists() {
            errors.push("configs/current: broken symlink".to_string());
        } else if let Some(cfg) = &config_data {
            if cfg.is_object() {
                let installed = cfg.get("installed").cloned().unwrap_or(Value::Null);
                let release_id = installed
                    .get("release")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                if let Some(rid) = release_id {
                    if !rid.is_empty() {
                        let resolved_name = resolve_path(&current)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        if resolved_name != rid {
                            errors.push(format!(
                                "configs/current: points to {}, config says {}",
                                resolved_name,
                                name_text_str(&rid)
                            ));
                        }
                    }
                }
            }
        }
    } else if current.exists() {
        errors.push("configs/current: not a symlink".to_string());
    } else if releases_dir.is_dir() {
        let any = std::fs::read_dir(&releases_dir)
            .map(|mut it| it.next().is_some())
            .unwrap_or(false);
        if any {
            errors.push("configs/current: missing".to_string());
        }
    }
    if releases_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&releases_dir) {
            let mut releases: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            releases.sort();
            for release in releases {
                let name = release
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if name.starts_with(".staging-") {
                    errors.push(format!(
                        "{}: leftover staging directory",
                        rel(&root, &release)
                    ));
                    continue;
                }
                if !release.is_dir() {
                    errors.push(format!(
                        "{}: unexpected entry in configs/releases",
                        rel(&root, &release)
                    ));
                    continue;
                }
                let mut writable = 0;
                let mut all = vec![release.clone()];
                all.extend(walk_all(&release));
                for p in &all {
                    use std::os::unix::fs::MetadataExt;
                    if let Ok(m) = std::fs::symlink_metadata(p) {
                        if m.mode() & 0o222 != 0 {
                            writable += 1;
                        }
                    }
                }
                if writable > 0 {
                    errors.push(format!(
                        "{}: release is writable ({} entries)",
                        rel(&root, &release),
                        writable
                    ));
                }
            }
        }
    }
    let workspace_val: Option<String> = config_data.as_ref().and_then(|c| get_str(c, "workspace"));
    match workspace_val {
        None => warnings.push("no workspace configured".to_string()),
        Some(ws_s) if ws_s.is_empty() => warnings.push("no workspace configured".to_string()),
        Some(ws_s) => {
            let ws = expanduser_str(&ws_s);
            if !ws.is_dir() {
                errors.push(format!("workspace: {} does not exist", ws.display()));
            } else {
                for (link, target) in workspace_links(store, &ws) {
                    let is_link = std::fs::symlink_metadata(&link)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false);
                    if !is_link {
                        errors.push(format!(
                            "workspace: {}: missing or not a symlink",
                            link.display()
                        ));
                    } else if !link.exists() {
                        errors.push(format!("workspace: {}: broken symlink", link.display()));
                    } else if resolve_path(&link) != resolve_path(&target) {
                        errors.push(format!("workspace: {}: points elsewhere", link.display()));
                    }
                }
                let marker = ws.join(".zubug");
                if !marker.is_file() {
                    errors.push(format!("workspace: {}: missing", marker.display()));
                } else {
                    let data = marker_data(&marker);
                    let role_v = obj_get(&data, "role").cloned().unwrap_or(Value::Null);
                    let store_field = get_str(&data, "store").unwrap_or_default();
                    if role_v.as_str() != Some(WORKSPACE_ROLE) {
                        errors.push(format!(
                            "workspace: {}: bad role {}",
                            marker.display(),
                            mask_value(&role_v)
                        ));
                    } else if store_field.is_empty() {
                        errors.push(format!("workspace: {}: store is empty", marker.display()));
                    } else if resolve_path(&expanduser_str(&store_field)) != resolve_path(&root) {
                        errors.push(format!(
                            "workspace: {}: store does not match {}",
                            marker.display(),
                            root.display()
                        ));
                    }
                }
            }
        }
    }
    let _ = WORKSPACE_LINKS;
    let _ = load_config;
    // One missing database surfaces from several checks; report it once.
    let mut seen = std::collections::HashSet::new();
    errors.retain(|e| seen.insert(e.clone()));
    Ok(doctor_report(errors, warnings, info, as_json))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::value_is_truthy;
    use serde_json::json;
    use tear_pbt::prelude::*;

    fn payout_shapes() -> Vec<Value> {
        let fetched_truthy = [json!("2026-01-01T00:00:00Z"), json!(5), json!(true)];
        let fetched_falsy = [json!(null), json!("")];
        let mut shapes = vec![
            json!({}),
            json!({"rows": []}),
            json!({"rows": [{"name": "x"}]}),
            json!({"rows": "x"}),
        ];
        for f in fetched_falsy.iter().chain(fetched_truthy.iter()) {
            shapes.push(json!({"rows": [], "fetched_at": f.clone()}));
            shapes.push(json!({"fetched_at": f.clone()}));
        }
        shapes
    }

    fn payout_oracle(state: &str, offers: &Value, payout: &Value) -> bool {
        let rows_nonempty = matches!(payout.get("rows"), Some(Value::Array(r)) if !r.is_empty());
        let fetched_truthy = payout
            .get("fetched_at")
            .map(|v| value_is_truthy(Some(v)))
            .unwrap_or(false);
        state == "open" && *offers == Value::Bool(true) && !rows_nonempty && !fetched_truthy
    }

    #[test]
    fn payout_band_not_recorded_exhaustive_domain() {
        for state in ["open", "paused", "closed", "unknown", "ineligible"] {
            for offers in [Value::Bool(true), Value::Bool(false), Value::Null] {
                for payout in payout_shapes() {
                    let expected = payout_oracle(state, &offers, &payout);
                    assert_eq!(
                        payout_band_not_recorded(Some(state), Some(&offers), Some(&payout)),
                        expected,
                        "state={state} offers={offers} payout={payout}"
                    );
                }
                assert_eq!(
                    payout_band_not_recorded(Some(state), Some(&offers), None),
                    state == "open" && offers == Value::Bool(true)
                );
            }
        }
    }

    #[tear_pbt::test]
    fn payout_band_not_recorded_property() {
        let state_gen = gens::constant_from(["open", "paused", "closed", "unknown", "ineligible"]);
        let offers_gen = gens::constant_from([Value::Bool(true), Value::Bool(false), Value::Null]);
        let payout_gen = gens::constant_from(payout_shapes());
        property(
            gens::tuple((state_gen, offers_gen, payout_gen)),
            |_cx, (state, offers, payout): (&str, Value, Value)| {
                let expected = payout_oracle(state, &offers, &payout);
                prop_assert_eq!(
                    payout_band_not_recorded(Some(state), Some(&offers), Some(&payout)),
                    expected
                );
            },
        )
        .example((
            "open",
            Value::Bool(true),
            json!({"rows": [], "fetched_at": "2026-01-01T00:00:00Z"}),
        ))
        .check();
    }
}

fn path_is_under(path: &Path, dir: &Path) -> bool {
    // Python: archive in path.parents (archive == root/archive)
    let mut cur = path.parent();
    while let Some(p) = cur {
        if p == dir {
            return true;
        }
        cur = p.parent();
    }
    false
}
