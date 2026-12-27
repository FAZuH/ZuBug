use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

use crate::confined::{read_text_within, read_within};
use crate::record_files::require_own_git_dir;
use crate::record_files::GIT_DIR_NOT_OWN;
use crate::store::Store;
use crate::util::*;

struct Warning {
    code: &'static str,
    message: String,
}

fn warn(warnings: &mut Vec<Warning>, code: &'static str, message: String) {
    warnings.push(Warning { code, message });
}

const REQUIRED_KEYS: &[&str] = &["target", "asset", "weakness", "cwe", "severity", "title"];

const PLACEHOLDER_TOKENS: &[&str] = &[
    "<hackerone | bugcrowd>",
    "<covering scope row, as written>",
    "<program scope row, exact>",
    "<asset>",
    "<weakness picker entry (HackerOne) | VRT node (Bugcrowd)>",
    "CWE-<id>",
    "(<name>)",
    "<rating>",
    "<score>",
    "<version>",
    "<vector>",
    "<one line: artifact, concrete effect; no version>",
    "<One short paragraph: the mechanism",
    "<Optional: one Mermaid diagram of the flow.",
    "<commit, tag or package@version>",
    "<Root cause with file:line and permalinks.",
    "<Optional last paragraph: limits that constrain a claim",
    "<concrete outcome the PoC showed>",
    "<action>",
    "<command>",
    "<what a correct system prints>",
    "<what it printed>",
    "<negative control: the same action without the payload>",
    "<no effect>",
    "<Optional: the minimal correct fix, naming the function and the check.>",
];

const CORE_ORDER: &[(&str, &str)] = &[
    ("summary", "Summary"),
    ("description", "Description"),
    ("steps to reproduce", "Steps to reproduce"),
    ("suggested fix", "Suggested fix"),
    ("impact", "Impact"),
];

const TITLE_MAX_CHARS: usize = 150;

fn strip_quotes(v: &str) -> String {
    let t = v.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FmState {
    Present,
    Missing,
    Unclosed,
}

fn parse_front_matter(text: &str) -> (HashMap<String, String>, String, String, FmState) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return (
            HashMap::new(),
            String::new(),
            text.to_string(),
            FmState::Missing,
        );
    }
    let mut close: Option<usize> = None;
    for (i, line) in lines.iter().enumerate().skip(1) {
        if line.trim() == "---" {
            close = Some(i);
            break;
        }
    }
    let Some(close) = close else {
        return (
            HashMap::new(),
            String::new(),
            text.to_string(),
            FmState::Unclosed,
        );
    };
    let mut fm: HashMap<String, String> = HashMap::new();
    for line in &lines[1..close] {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(colon) = t.find(':') {
            let key = t[..colon].trim().to_lowercase();
            if !key.is_empty() {
                fm.insert(key, strip_quotes(&t[colon + 1..]));
            }
        }
    }
    let fm_raw = lines[..=close].join("\n");
    let body = lines[close + 1..].join("\n");
    (fm, fm_raw, body, FmState::Present)
}

fn fm_get<'a>(fm: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    fm.get(key).map(|s| s.trim()).filter(|s| !s.is_empty())
}

struct Section {
    name: String,
    lines: Vec<String>,
}

fn fence_lang(line: &str) -> Option<String> {
    let t = line.trim_start();
    t.strip_prefix("```").map(|rest| rest.trim().to_string())
}

fn col0_fence(line: &str) -> Option<String> {
    line.strip_prefix("```").map(|rest| rest.trim().to_string())
}

fn leading_backticks(line: &str) -> usize {
    line.chars().take_while(|c| *c == '`').count()
}

fn parse_sections(body: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut in_fence = false;
    for line in body.lines() {
        if col0_fence(line).is_some() {
            in_fence = !in_fence;
            if let Some(s) = sections.last_mut() {
                s.lines.push(line.to_string());
            }
            continue;
        }
        if !in_fence {
            if let Some(rest) = line.strip_prefix("## ") {
                sections.push(Section {
                    name: rest.trim().to_string(),
                    lines: Vec::new(),
                });
                continue;
            }
            if line.trim() == "##" {
                sections.push(Section {
                    name: String::new(),
                    lines: Vec::new(),
                });
                continue;
            }
        }
        if let Some(s) = sections.last_mut() {
            s.lines.push(line.to_string());
        }
    }
    sections
}

pub(crate) fn form_step_commands(text: &str) -> Vec<String> {
    let (_fm, _fm_raw, body, _state) = parse_front_matter(text);
    let sections = parse_sections(&body);
    let mut out: Vec<String> = Vec::new();
    for section in &sections {
        if norm_heading(&section.name) != "steps to reproduce" {
            continue;
        }
        let mut in_fence = false;
        let mut open_len = 0usize;
        let mut block: Vec<String> = Vec::new();
        for line in &section.lines {
            if !in_fence {
                if line.starts_with("```") {
                    in_fence = true;
                    open_len = leading_backticks(line);
                }
                continue;
            }
            if line.starts_with("```") && leading_backticks(line) >= open_len {
                flush_form_block(&mut block, &mut out);
                in_fence = false;
                open_len = 0;
                continue;
            }
            block.push(line.clone());
        }
        flush_form_block(&mut block, &mut out);
    }
    out
}

fn flush_form_block(block: &mut Vec<String>, mut out: &mut Vec<String>) {
    let mut current: Option<String> = None;
    let mut flush_current = |current: &mut Option<String>, out: &mut Vec<String>| {
        if let Some(done) = current.take() {
            let done = done.trim().to_string();
            if !done.is_empty() {
                out.push(done);
            }
        }
    };
    for raw in block.drain(..) {
        let t = raw.trim();
        if t.starts_with("# expected:") || t.starts_with("# actual:") {
            flush_current(&mut current, &mut *out);
            continue;
        }
        match &mut current {
            None => current = Some(raw.trim_end().to_string()),
            Some(cur) => {
                cur.push('\n');
                cur.push_str(raw.trim_end());
            }
        }
        if !raw.trim_end().ends_with('\\') {
            flush_current(&mut current, &mut *out);
        }
    }
    flush_current(&mut current, &mut *out);
}

fn core_index(norm: &str) -> Option<usize> {
    CORE_ORDER.iter().position(|(n, _)| *n == norm)
}

fn norm_heading(name: &str) -> String {
    name.trim().to_lowercase()
}

fn contains_stem(text_lower: &str, stem: &str) -> bool {
    let bytes = text_lower.as_bytes();
    let mut start = 0usize;
    while start < text_lower.len() {
        match text_lower[start..].find(stem) {
            Some(off) => {
                let i = start + off;
                let prev_ok = i == 0 || {
                    let c = bytes[i - 1] as char;
                    !c.is_ascii_alphanumeric() && c != '_'
                };
                if prev_ok {
                    return true;
                }
                start = i + stem.len();
            }
            None => return false,
        }
    }
    false
}

fn first_decimal_tenths(s: &str) -> Option<i64> {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            let mut saw_dot = false;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                if chars[i] == '.' {
                    if saw_dot {
                        break;
                    }
                    saw_dot = true;
                }
                i += 1;
            }
            if saw_dot {
                let tok: String = chars[start..i].iter().collect();
                let tok = tok.trim_end_matches('.');
                if let Ok(v) = tok.parse::<f64>() {
                    if tok
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_digit())
                        .unwrap_or(false)
                        && tok
                            .split('.')
                            .nth(1)
                            .map(|p| !p.is_empty())
                            .unwrap_or(false)
                    {
                        return Some((v * 10.0).round() as i64);
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    None
}

fn has_digit_dot_digit(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    chars
        .windows(3)
        .any(|w| w[0].is_ascii_digit() && w[1] == '.' && w[2].is_ascii_digit())
}

fn justified_counts(notes: &str) -> HashMap<String, usize> {
    let mut out: HashMap<String, usize> = HashMap::new();
    let mut in_section = false;
    for line in notes.lines() {
        let t = line.trim();
        if t.eq_ignore_ascii_case("## Lint justifications") {
            in_section = true;
            continue;
        }
        if in_section && (t.starts_with("# ") || t.starts_with("## ")) {
            in_section = false;
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(rest) = t.strip_prefix('-') else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('B') else {
            continue;
        };
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        let after = &rest[digits.len()..];
        let Some(reason) = after.strip_prefix(':') else {
            continue;
        };
        if !reason.trim().is_empty() {
            *out.entry(format!("B{}", digits)).or_insert(0) += 1;
        }
    }
    out
}

fn expand_token(text: &str, start: usize, predicate: fn(char) -> bool) -> String {
    let mut end = start;
    for (off, c) in text[start..].char_indices() {
        if !predicate(c) {
            end = start + off;
            break;
        }
        end = start + off + c.len_utf8();
    }
    text[start..end].to_string()
}

fn home_hits(text: &str) -> Vec<String> {
    let mut hits = Vec::new();
    for needle in ["/home/", "~/"] {
        let mut start = 0;
        while let Some(off) = text[start..].find(needle) {
            let i = start + off;
            hits.push(expand_token(text, i, |c| {
                !c.is_whitespace()
                    && c != '"'
                    && c != '\''
                    && c != '`'
                    && c != ')'
                    && c != ','
                    && c != ';'
            }));
            start = i + needle.len();
        }
    }
    if text.contains("$USER") {
        hits.push("$USER".to_string());
    }
    hits
}

fn word_hits(text: &str, needle: &str) -> Vec<String> {
    let mut hits = Vec::new();
    if needle.is_empty() {
        return hits;
    }
    let boundary = |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let mut start = 0;
    while let Some(off) = text[start..].find(needle) {
        let i = start + off;
        let after = i + needle.len();
        let prev_ok = i == 0 || text[..i].chars().last().map(boundary).unwrap_or(true);
        let next_ok =
            after >= text.len() || text[after..].chars().next().map(boundary).unwrap_or(true);
        if prev_ok && next_ok {
            hits.push(needle.to_string());
        }
        start = after;
    }
    hits
}

fn store_hits(text: &str) -> Vec<String> {
    let mut hits = Vec::new();
    for needle in [
        ".scratch/",
        "findings/",
        "hunts/",
        "hunt/",
        "ZUBUG_DATA",
        "ZUBUG_WORKSPACE",
    ] {
        let mut start = 0;
        while let Some(off) = text[start..].find(needle) {
            let i = start + off;
            hits.push(expand_token(text, i, |c| {
                !c.is_whitespace() && c != '"' && c != '\'' && c != '`' && c != ')' && c != ','
            }));
            start = i + needle.len();
        }
    }
    hits
}

fn session_hits(text: &str) -> Vec<String> {
    let mut hits = Vec::new();
    let mut start = 0;
    while let Some(off) = text[start..].find("ses_") {
        let i = start + off;
        let tok = expand_token(text, i, |c| {
            c.is_ascii_alphanumeric() || c == '_' || c == '-'
        });
        if tok.len() > "ses_".len() + 5 {
            hits.push(tok);
        }
        start = i + 4;
    }
    hits
}

fn private_ip_hits(text: &str) -> Vec<String> {
    let mut hits = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let cand = raw.trim_end_matches('.');
            let parts: Vec<&str> = cand.split('.').collect();
            if parts.len() == 4
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
            {
                let nums: Vec<i64> = parts.iter().filter_map(|p| p.parse().ok()).collect();
                if nums.len() == 4 && nums.iter().all(|n| (0..=255).contains(n)) {
                    let (a, b) = (nums[0], nums[1]);
                    let private = a == 10
                        || (a == 172 && (16..=31).contains(&b))
                        || (a == 192 && b == 168)
                        || (a == 100 && (64..=127).contains(&b));
                    if private {
                        hits.push(cand.to_string());
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    hits
}

fn email_hits(text: &str) -> Vec<String> {
    let mut hits = Vec::new();
    let bytes: Vec<char> = text.chars().collect();
    for (idx, c) in bytes.iter().enumerate() {
        if *c != '@' {
            continue;
        }
        let mut lo = idx;
        while lo > 0 {
            let p = bytes[lo - 1];
            if p.is_ascii_alphanumeric() || "._%+-".contains(p) {
                lo -= 1;
            } else {
                break;
            }
        }
        let mut hi = idx + 1;
        while hi < bytes.len() {
            let p = bytes[hi];
            if p.is_ascii_alphanumeric() || p == '.' || p == '-' {
                hi += 1;
            } else {
                break;
            }
        }
        if lo == idx || hi == idx + 1 {
            continue;
        }
        let mut end = hi;
        while end > idx + 1 && (bytes[end - 1] == '.' || bytes[end - 1] == '-') {
            end -= 1;
        }
        let local: String = bytes[lo..idx].iter().collect();
        let domain: String = bytes[idx + 1..end].iter().collect();
        if local.starts_with('.') || local.ends_with('.') || !domain.contains('.') {
            continue;
        }
        let labels: Vec<&str> = domain.split('.').collect();
        let Some(tld) = labels.last() else { continue };
        if labels.iter().any(|l| l.is_empty())
            || tld.len() < 2
            || !tld.chars().all(|c| c.is_ascii_alphabetic())
        {
            continue;
        }
        hits.push(format!("{}@{}", local, domain));
    }
    hits
}

fn scan_private(
    text: &str,
    source: &str,
    warnings: &mut Vec<Warning>,
    username: Option<&str>,
    hostname: Option<&str>,
) {
    let detectors: Vec<(&str, Vec<String>)> = vec![
        ("home path", home_hits(text)),
        (
            "username",
            username.map(|u| word_hits(text, u)).unwrap_or_default(),
        ),
        (
            "hostname",
            hostname.map(|h| word_hits(text, h)).unwrap_or_default(),
        ),
        ("store path", store_hits(text)),
        ("session id", session_hits(text)),
        ("private IP", private_ip_hits(text)),
        ("email", email_hits(text)),
    ];
    for (kind, hits) in detectors {
        if hits.is_empty() {
            continue;
        }
        let first = &hits[0];
        let extra = if hits.len() > 1 {
            format!(" (+{} more)", hits.len() - 1)
        } else {
            String::new()
        };
        warn(
            warnings,
            "B8",
            format!("private {} in {}: '{}'{}", kind, source, first, extra),
        );
    }
}

pub(crate) fn form_scan_outcome(text: &str) -> String {
    let (_fm, fm_raw, body, _state) = parse_front_matter(text);
    let mut prose_lines: Vec<String> = Vec::new();
    if !fm_raw.is_empty() {
        prose_lines.push(fm_raw);
    }
    let mut in_fence = false;
    for line in body.lines() {
        if fence_lang(line).is_some() {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            prose_lines.push(line.to_string());
        }
    }
    let env_username = std::env::var("USER")
        .ok()
        .filter(|v| v.chars().count() >= 3);
    let env_hostname = std::env::var("HOSTNAME")
        .ok()
        .filter(|v| v.chars().count() >= 4);
    let mut warnings: Vec<Warning> = Vec::new();
    scan_private(
        &prose_lines.join("\n"),
        "FORM.md",
        &mut warnings,
        env_username.as_deref(),
        env_hostname.as_deref(),
    );
    if warnings.is_empty() {
        "clean".to_string()
    } else {
        format!("hits:{}", warnings.len())
    }
}

fn stage_present(record: &Value, name: &str) -> bool {
    record.get(name).map(|v| v.is_object()).unwrap_or(false)
}

fn stage_stored_hash(block: &Value) -> Option<String> {
    block
        .get("view_sha256")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn stage_drift_reasons(
    dir: &Path,
    view_file: &str,
    regenerated: &str,
    stored_check: Option<Option<String>>,
) -> Vec<String> {
    let mut reasons: Vec<String> = Vec::new();
    let rel_path = if view_file.contains('/') {
        view_file.to_string()
    } else {
        format!(".scratch/stages/{}", view_file)
    };
    let mut link_rels: Vec<&str> = vec![".scratch", ".scratch/stages"];
    if rel_path.contains("video-commands") {
        link_rels.push(".scratch/video");
    }
    for rel in link_rels {
        let parent = dir.join(rel);
        if std::fs::symlink_metadata(&parent)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            reasons.push(format!(
                "view directory {} is a symlink; refusing to read through it",
                rel
            ));
            return reasons;
        }
    }
    match read_within(dir, &rel_path) {
        Ok(bytes) => {
            if bytes != regenerated.as_bytes() {
                reasons.push(format!(
                    "view file {} differs from the regenerated view",
                    rel_path
                ));
            }
        }
        Err(_) => reasons.push(format!("view file {} is missing", rel_path)),
    }
    if let Some(stored) = stored_check {
        match stored {
            None => reasons.push("stored view_sha256 is missing".to_string()),
            Some(h) => {
                if h != sha256_hex(regenerated.as_bytes()) {
                    reasons
                        .push("stored view_sha256 does not match the regenerated view".to_string());
                }
            }
        }
    }
    reasons
}

fn stage_warn_drift(
    warnings: &mut Vec<Warning>,
    code: &'static str,
    label: &str,
    view_file: &str,
    dir: &Path,
    regenerated: &str,
    stored_check: Option<Option<String>>,
    reference: &str,
) {
    let reasons = stage_drift_reasons(dir, view_file, regenerated, stored_check);
    if !reasons.is_empty() {
        warn(
            warnings,
            code,
            format!(
                "generated {} view drift ({}): {}; remedy: use the MCP tool {} for {}",
                label,
                view_file,
                reasons.join("; "),
                crate::server_guard::tool_for(&["stages"]),
                reference
            ),
        );
    }
}
pub fn cmd_check_finding(store: &Store, reference: String) -> Res<i32> {
    let (path, record) = store.load_finding(&reference)?;
    let dir = path.clone();
    let form_path = dir.join("FORM.md");
    let text = match read_text_within(&dir, "FORM.md") {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(format!(
                "FORM.md not found for finding {}: {}",
                reference,
                form_path.display()
            ));
        }
        Err(e) => {
            return zb_err(format!("{}: {}", form_path.display(), os_error_text(&e)));
        }
    };
    let notes_text = match read_text_within(&dir, "NOTES.md") {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return zb_err(format!(
                "{}: {}",
                dir.join("NOTES.md").display(),
                os_error_text(&e)
            ));
        }
        Err(_) => String::new(),
    };
    let justified = justified_counts(&notes_text);

    let (fm, fm_raw, body, fm_state) = parse_front_matter(&text);
    let sections = parse_sections(&body);

    let program_ref = get_str(&record, "program").filter(|s| !s.is_empty());
    let program_rec: Option<Value> = program_ref
        .as_deref()
        .and_then(|r| store.load_program(r).ok().map(|(_, v)| v));
    let scope_rows: Vec<Value> = program_rec
        .as_ref()
        .and_then(|p| p.get("scope"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let finding_asset = get_str(&record, "asset").filter(|s| !s.is_empty());
    let form_target = fm_get(&fm, "target").map(|s| s.to_string());
    let fm_asset = fm_get(&fm, "asset").map(|s| s.to_string());

    let row_for = |asset: &Option<String>| -> Option<&Value> {
        let a = asset.as_deref()?;
        crate::scope::match_scope_row(&scope_rows, a).0
    };
    let b1_row = row_for(&finding_asset)
        .or_else(|| row_for(&form_target))
        .or_else(|| row_for(&fm_asset));
    let scope_max_suffix = b1_row
        .and_then(|row| row.as_object().and_then(|o| o.get("max_severity")))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|m| format!("; scope row max_severity={}", m))
        .unwrap_or_default();

    let mut warnings: Vec<Warning> = Vec::new();

    match crate::severity::view(&record) {
        Ok(view) if view.source == "cvss" || view.vector.is_some() => {
            if let Some(derived_score) = view.score.as_f64() {
                let derived_band = view
                    .band
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| view.level.clone());
                let derived_tenths = (derived_score * 10.0).round() as i64;
                let form_raw = fm_get(&fm, "severity").unwrap_or("");
                let mut reasons: Vec<String> = Vec::new();
                if form_raw.is_empty() {
                    reasons.push("FORM severity is missing".to_string());
                } else {
                    let rating_part = form_raw
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .split('(')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_lowercase();
                    let rating_word = rating_part
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    let bands = ["none", "low", "medium", "high", "critical"];
                    let form_score = first_decimal_tenths(form_raw);
                    if !bands.contains(&rating_word.as_str()) && form_score.is_none() {
                        reasons.push(format!("cannot parse FORM severity '{}'", form_raw));
                    } else {
                        if bands.contains(&rating_word.as_str())
                            && rating_word != derived_band.to_lowercase()
                        {
                            reasons.push(format!(
                                "FORM band '{}' != derived band '{}'",
                                rating_word, derived_band
                            ));
                        }
                        if let Some(tenths) = form_score {
                            if tenths != derived_tenths {
                                reasons.push(format!(
                                    "FORM score {}.{} != derived score {:.1}",
                                    tenths / 10,
                                    tenths.abs() % 10,
                                    derived_score
                                ));
                            }
                        }
                    }
                }
                if !reasons.is_empty() {
                    warn(
                        &mut warnings,
                        "B1",
                        format!(
                            "{}; FORM severity '{}' vs derived score {:.1} band {} from stored cvss_vector{}",
                            reasons.join("; "),
                            form_raw,
                            derived_score,
                            derived_band,
                            scope_max_suffix
                        ),
                    );
                }
            } else {
                for message in &view.warnings {
                    warn(
                        &mut warnings,
                        "B1",
                        format!(
                            "cannot derive score/band from stored severity: {}{}",
                            message, scope_max_suffix
                        ),
                    );
                }
            }
        }
        Ok(_) => {}
        Err(e) => {
            warn(
                &mut warnings,
                "B1",
                format!(
                    "cannot derive score/band from stored cvss_vector: {}{}",
                    e, scope_max_suffix
                ),
            );
        }
    }
    let prose_lines: Vec<String> = {
        let mut in_fence = false;
        let mut out: Vec<String> = Vec::new();
        if !fm_raw.is_empty() {
            out.push(fm_raw.clone());
        }
        for line in body.lines() {
            if fence_lang(line).is_some() {
                in_fence = !in_fence;
                continue;
            }
            if !in_fence {
                out.push(line.to_string());
            }
        }
        out
    };
    let prose_lower = prose_lines.join("\n").to_lowercase();

    let boilerplate = [
        "reproduction is local",
        "reproduced locally",
        "local-only reproduction",
        "local reproduction",
        "reproduction is synthetic",
        "synthetic reproduction",
    ];
    for phrase in boilerplate {
        if prose_lower.contains(phrase) {
            warn(
                &mut warnings,
                "B2",
                format!(
                    "banned Limits boilerplate phrase '{}'; state only what constrains a claim",
                    phrase
                ),
            );
        }
    }

    let section_text = |wanted_norm: &str| -> String {
        sections
            .iter()
            .filter(|s| norm_heading(&s.name) == wanted_norm)
            .flat_map(|s| s.lines.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let steps_text_lower = section_text("steps to reproduce").to_lowercase();
    if !steps_text_lower.is_empty() {
        let description_lower = section_text("description").to_lowercase();
        let mut missing: Vec<&str> = Vec::new();
        for stem in ["mock", "double", "seed", "stub"] {
            if contains_stem(&steps_text_lower, stem) && !contains_stem(&description_lower, stem) {
                missing.push(stem);
            }
        }
        if !missing.is_empty() {
            warn(
                &mut warnings,
                "B2",
                format!(
                    "steps name {} but Description does not name {}; synthetic inputs and doubles must be named in Description",
                    missing.join(", "),
                    missing.join(", ")
                ),
            );
        }
    }

    match fm_state {
        FmState::Missing => warn(&mut warnings, "B5", "missing YAML front matter".to_string()),
        FmState::Unclosed => warn(
            &mut warnings,
            "B5",
            "front matter is not closed".to_string(),
        ),
        FmState::Present => {
            let missing: Vec<&&str> = REQUIRED_KEYS
                .iter()
                .filter(|k| fm_get(&fm, k).is_none())
                .collect();
            if !missing.is_empty() {
                let names: Vec<&str> = missing.iter().map(|k| **k).collect();
                warn(
                    &mut warnings,
                    "B5",
                    format!("front matter missing required key(s): {}", names.join(", ")),
                );
            }
        }
    }
    for token in PLACEHOLDER_TOKENS {
        if text.contains(token) {
            warn(
                &mut warnings,
                "B5",
                format!("leftover template placeholder '{}' from FORM.min.md", token),
            );
        }
    }
    if let Some(title) = fm_get(&fm, "title") {
        let n_chars = title.chars().count();
        if n_chars > TITLE_MAX_CHARS {
            warn(
                &mut warnings,
                "B5",
                format!(
                    "title is {} characters (limit {}): '{}'",
                    n_chars, TITLE_MAX_CHARS, title
                ),
            );
        }
        if contains_stem(&title.to_lowercase(), "version") || has_digit_dot_digit(title) {
            warn(
                &mut warnings,
                "B5",
                format!("title must not contain a version: '{}'", title),
            );
        }
        if title.split_whitespace().count() < 3 {
            warn(
                &mut warnings,
                "B5",
                format!(
                    "title must name the artifact and concrete effect: '{}'",
                    title
                ),
            );
        }
    }

    let present_norms: Vec<String> = sections.iter().map(|s| norm_heading(&s.name)).collect();
    for (norm, display) in CORE_ORDER {
        if *norm == "suggested fix" {
            continue;
        }
        if !present_norms.iter().any(|n| n == norm) {
            warn(
                &mut warnings,
                "B6",
                format!("missing required section '{}'", display),
            );
        }
    }
    let found_core: Vec<&str> = sections
        .iter()
        .filter_map(|s| {
            let n = norm_heading(&s.name);
            core_index(&n).map(|_| {
                CORE_ORDER
                    .iter()
                    .find(|(cn, _)| *cn == n)
                    .map(|(_, d)| *d)
                    .unwrap_or("")
            })
        })
        .collect();
    let found_indices: Vec<usize> = sections
        .iter()
        .filter_map(|s| core_index(&norm_heading(&s.name)))
        .collect();
    let order_ok = found_indices.windows(2).all(|w| w[0] < w[1]);
    if !order_ok {
        warn(
            &mut warnings,
            "B6",
            format!(
                "section order must be Summary, Description, Steps to reproduce, Suggested fix, Impact last; found: {}",
                found_core.join(", ")
            ),
        );
    }
    for section in &sections {
        let n = norm_heading(&section.name);
        let banned: Option<&str> = if n.contains("how it works") {
            Some("that content belongs in Description")
        } else if n.contains("matrix") {
            Some("test/evidence matrices are not in the form")
        } else if n.contains("video") {
            Some("video is an attachment, not a section")
        } else if n.contains("duplicate") {
            Some("duplicates belong in NOTES.md, not the form")
        } else if n.contains("severity") {
            Some("severity is a front-matter key, not a body section")
        } else {
            None
        };
        if let Some(why) = banned {
            warn(
                &mut warnings,
                "B6",
                format!("banned section '{}' in the form: {}", section.name, why),
            );
        } else if core_index(&n).is_none() {
            warn(
                &mut warnings,
                "B6",
                format!(
                    "extra section '{}'; its justification bullet in NOTES.md is the one-line reason",
                    section.name
                ),
            );
        }
    }

    let mut mermaids: Vec<String> = Vec::new();
    {
        let mut in_fence = false;
        let mut current: Option<String> = None;
        for line in body.lines() {
            if let Some(rest) = line.strip_prefix("## ") {
                if !in_fence {
                    current = Some(rest.trim().to_string());
                    continue;
                }
            }
            if let Some(lang) = fence_lang(line) {
                if !in_fence && lang.eq_ignore_ascii_case("mermaid") {
                    mermaids.push(current.clone().unwrap_or_else(|| "(preamble)".to_string()));
                }
                in_fence = !in_fence;
            }
        }
    }
    if mermaids.len() > 1 {
        warn(
            &mut warnings,
            "B6",
            format!(
                "at most one mermaid diagram in the form (found {})",
                mermaids.len()
            ),
        );
    }
    for where_ in &mermaids {
        if !where_.eq_ignore_ascii_case("Summary") {
            warn(
                &mut warnings,
                "B6",
                format!(
                    "mermaid diagram outside Summary (in '{}'); at most one diagram, inside Summary only",
                    where_
                ),
            );
        }
    }

    let impact_bullets = {
        let mut count = 0usize;
        let mut in_fence = false;
        let mut in_impact = false;
        for line in body.lines() {
            if fence_lang(line).is_some() {
                in_fence = !in_fence;
                continue;
            }
            if !in_fence && line.starts_with("## ") {
                in_impact = norm_heading(&line[3..]) == "impact";
                continue;
            }
            if in_impact && !in_fence {
                let t = line.trim_start();
                if t.starts_with("- ") || t.starts_with("* ") {
                    count += 1;
                }
            }
        }
        count
    };
    if impact_bullets > 4 {
        warn(
            &mut warnings,
            "B6",
            format!("Impact section has {} bullets (limit 4)", impact_bullets),
        );
    }

    if let Some(steps) = sections
        .iter()
        .find(|s| norm_heading(&s.name) == "steps to reproduce")
    {
        struct Block {
            indent: usize,
            lines: Vec<String>,
        }
        let mut blocks: Vec<Block> = Vec::new();
        let mut cur: Option<Block> = None;
        for line in &steps.lines {
            if let Some(_lang) = col0_fence(line) {
                match cur.take() {
                    Some(b) => blocks.push(b),
                    None => {
                        let indent = line.len() - line.trim_start().len();
                        cur = Some(Block {
                            indent,
                            lines: Vec::new(),
                        });
                    }
                }
                continue;
            }
            if let Some(b) = cur.as_mut() {
                b.lines.push(line.clone());
            }
        }
        if let Some(b) = cur {
            blocks.push(b);
        }
        if blocks.is_empty() {
            warn(
                &mut warnings,
                "B7",
                "Steps to reproduce has no fenced step blocks".to_string(),
            );
        }
        for (i, block) in blocks.iter().enumerate() {
            if block.indent > 0 {
                warn(
                    &mut warnings,
                    "B7",
                    format!(
                        "step block {} fence is indented {} spaces; steps must be fenced at column 0",
                        i + 1,
                        block.indent
                    ),
                );
            }
            let has_expected = block
                .lines
                .iter()
                .any(|l| l.trim_start().starts_with("# expected:"));
            let has_actual = block
                .lines
                .iter()
                .any(|l| l.trim_start().starts_with("# actual:"));
            if !has_expected {
                warn(
                    &mut warnings,
                    "B7",
                    format!("step block {} is missing a '# expected:' line", i + 1),
                );
            }
            if !has_actual {
                warn(
                    &mut warnings,
                    "B7",
                    format!("step block {} is missing a '# actual:' line", i + 1),
                );
            }
        }
        if !steps_text_lower.contains("negative control") {
            warn(
                &mut warnings,
                "B7",
                "Steps to reproduce has no negative control step".to_string(),
            );
        }
    }

    let env_username = std::env::var("USER")
        .ok()
        .filter(|v| v.chars().count() >= 3);
    let env_hostname = std::env::var("HOSTNAME")
        .ok()
        .filter(|v| v.chars().count() >= 4);
    scan_private(
        &prose_lines.join("\n"),
        "FORM.md",
        &mut warnings,
        env_username.as_deref(),
        env_hostname.as_deref(),
    );

    let attachments = dir.join("attachments");
    match std::fs::symlink_metadata(&attachments) {
        Err(_) => {}
        Ok(md) if md.file_type().is_symlink() => warn(
            &mut warnings,
            "B8",
            "attachments/ is a symlink and was not scanned".to_string(),
        ),
        Ok(md) if !md.is_dir() => warn(
            &mut warnings,
            "B8",
            "attachments/ is not a directory and was not scanned".to_string(),
        ),
        Ok(_) => match std::fs::read_dir(&attachments) {
            Err(e) => warn(
                &mut warnings,
                "B8",
                format!(
                    "attachments/ is unreadable and was not scanned: {}",
                    os_error_text(&e)
                ),
            ),
            Ok(entries) => {
                let mut paths: Vec<std::path::PathBuf> =
                    entries.flatten().map(|e| e.path()).collect();
                paths.sort();
                for p in paths {
                    let Ok(meta) = std::fs::metadata(&p) else {
                        continue;
                    };
                    if !meta.is_file() || meta.len() > 2_000_000 {
                        continue;
                    }
                    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                        warn(
                            &mut warnings,
                            "B8",
                            "an attachment with a name that is not UTF-8 was not scanned"
                                .to_string(),
                        );
                        continue;
                    };
                    // A warning quotes what it finds, so a symlink that leads
                    // out of the finding is not read.
                    let bytes = match read_within(&dir, &format!("attachments/{}", name)) {
                        Ok(bytes) => bytes,
                        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                            warn(
                                &mut warnings,
                                "B8",
                                format!(
                                    "attachments/{} was not scanned: {}",
                                    name,
                                    os_error_text(&e)
                                ),
                            );
                            continue;
                        }
                        Err(_) => continue,
                    };
                    if bytes.contains(&0) {
                        continue;
                    }
                    let Ok(text_att) = String::from_utf8(bytes) else {
                        continue;
                    };
                    scan_private(
                        &text_att,
                        &format!("attachments/{}", name),
                        &mut warnings,
                        env_username.as_deref(),
                        env_hostname.as_deref(),
                    );
                }
            }
        },
    }

    match (&program_ref, &program_rec) {
        (None, _) => warn(
            &mut warnings,
            "B9",
            "finding has no program; FORM target cannot be matched to a scope row".to_string(),
        ),
        (Some(prog), None) => warn(
            &mut warnings,
            "B9",
            format!(
                "program '{}' not found; no scope row to match FORM target",
                prog
            ),
        ),
        (Some(_), Some(_)) => {
            if let Some(asset) = &finding_asset {
                for reason in crate::scope::judge(&scope_rows, asset).exclusions() {
                    warn(&mut warnings, "B9", reason);
                }
            }
            if let Some(target) = &form_target {
                match &finding_asset {
                    Some(asset) => {
                        if !crate::scope::target_fits(&scope_rows, target, asset) {
                            warn(
                                &mut warnings,
                                "B9",
                                format!(
                                    "FORM target '{}' != finding asset '{}' and is no scope row the gate passes the asset on",
                                    target, asset
                                ),
                            );
                        }
                        let row_asset = row_for(&finding_asset);
                        let row_target = row_for(&form_target);
                        if row_asset.is_none() && row_target.is_none() {
                            warn(
                                &mut warnings,
                                "B9",
                                format!(
                                    "no scope row for asset '{}' (FORM target '{}')",
                                    asset, target
                                ),
                            );
                        } else if row_asset.is_none() {
                            warn(
                                &mut warnings,
                                "B9",
                                format!("finding asset '{}' has no scope row", asset),
                            );
                        }
                    }
                    None => warn(
                        &mut warnings,
                        "B9",
                        format!(
                            "finding asset is missing; FORM target '{}' cannot be matched",
                            target
                        ),
                    ),
                }
            }
        }
    }

    if stage_present(&record, "compliance") {
        let block = record.get("compliance").expect("present checked");
        let version = block.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
        if crate::stages::compliance_rules(version).is_none() {
            warn(
                &mut warnings,
                "B13",
                format!(
                    "compliance.version {} is not in the registry (allowed: 1); remedy: fix the compliance block then use the MCP tool {} for {}",
                    version,
                    crate::server_guard::tool_for(&["stages"]),
                    reference
                ),
            );
        } else {
            stage_warn_drift(
                &mut warnings,
                "B13",
                "compliance",
                "10_HUNTER_COMPLIANCE.md",
                &dir,
                &crate::stages::saved_compliance_view(&record),
                Some(stage_stored_hash(block)),
                &reference,
            );
        }
    }
    if stage_present(&record, "report") {
        let block = record.get("report").expect("present checked");
        stage_warn_drift(
            &mut warnings,
            "B14",
            "report",
            "10_HUNTER_REPORT.md",
            &dir,
            &crate::stages::saved_report_view(&dir, &record),
            Some(stage_stored_hash(block)),
            &reference,
        );
    }
    if stage_present(&record, "poc") {
        let block = record.get("poc").expect("present checked");
        stage_warn_drift(
            &mut warnings,
            "B12",
            "poc",
            "30_POC.md",
            &dir,
            &crate::stages::saved_poc_view(&record),
            Some(stage_stored_hash(block)),
            &reference,
        );
        stage_warn_drift(
            &mut warnings,
            "B12",
            "poc receipt",
            "30_POC_RECEIPT.md",
            &dir,
            &crate::stages::saved_poc_receipt(&record),
            None,
            &reference,
        );
    }
    if stage_present(&record, "draft_receipt") {
        let block = record.get("draft_receipt").expect("present checked");
        stage_warn_drift(
            &mut warnings,
            "B18",
            "draft receipt",
            "60_DRAFTER_RECEIPT.md",
            &dir,
            &crate::stages::saved_draft_receipt_view(&record),
            Some(stage_stored_hash(block)),
            &reference,
        );
        let stored_pin = block.get("pin").cloned().unwrap_or(Value::Null);
        match crate::stages::stale_form_pin(&dir, &stored_pin) {
            Ok(stale) => {
                if let Some(current) = stale {
                    warn(
                        &mut warnings,
                        "B18",
                        format!(
                            "stale draft receipt pin: stored {} != current {}; remedy: re-run the MCP tool {} for {} to re-confirm the judgment fields",
                            crate::stages::pin_text(&stored_pin),
                            crate::stages::pin_text(&current),
                            crate::server_guard::tool_for(&["receipt"]),
                            reference
                        ),
                    );
                }
            }
            Err(e) => warn(
                &mut warnings,
                "B18",
                format!("cannot recompute the current FORM pin: {}", e),
            ),
        }
    }
    if stage_present(&record, "video") {
        let block = record.get("video").expect("present checked");
        let (script, commands, receipt) = crate::stages::saved_video_views(&record);
        stage_warn_drift(
            &mut warnings,
            "B21",
            "video script",
            "40_VIDEO_SCRIPT.md",
            &dir,
            &script,
            None,
            &reference,
        );
        stage_warn_drift(
            &mut warnings,
            "B21",
            "video commands",
            ".scratch/video/video-commands.txt",
            &dir,
            &commands,
            None,
            &reference,
        );
        stage_warn_drift(
            &mut warnings,
            "B21",
            "video receipt",
            "40_VIDEO_RECEIPT.md",
            &dir,
            &receipt,
            None,
            &reference,
        );
        let expected_hash = crate::stages::video_view_hash(&record);
        match stage_stored_hash(block) {
            None => warn(
                &mut warnings,
                "B21",
                format!(
                    "generated video views drift: stored view_sha256 is missing; remedy: use the MCP tool {} for {}",
                    crate::server_guard::tool_for(&["stages"]),
                    reference
                ),
            ),
            Some(h)
                if h != expected_hash
                    && h != crate::stages::video_view_hash_legacy(&record) =>
            {
                warn(
                    &mut warnings,
                    "B21",
                    format!(
                        "generated video views drift: stored view_sha256 does not match the regenerated views (expected {}); remedy: use the MCP tool {} for {}",
                        expected_hash,
                        crate::server_guard::tool_for(&["stages"]),
                        reference
                    ),
                )
            }
            _ => {}
        }
        let stored_pin = block.get("form_pin").cloned().unwrap_or(Value::Null);
        match crate::stages::stale_form_pin(&dir, &stored_pin) {
            Ok(stale) => {
                if let Some(current) = stale {
                    warn(
                        &mut warnings,
                        "B21",
                        format!(
                            "stale video FORM pin: stored {} != current {}; remedy: re-run the MCP tool {} for {} to recapture the pin ({} does not recapture it)",
                            crate::stages::pin_text(&stored_pin),
                            crate::stages::pin_text(&current),
                            crate::server_guard::tool_for(&["video", "set"]),
                            reference,
                            crate::server_guard::tool_for(&["stages"])
                        ),
                    );
                }
            }
            Err(e) => warn(
                &mut warnings,
                "B21",
                format!(
                    "cannot recompute the current FORM pin for the video record: {}",
                    e
                ),
            ),
        }
        if let Err(e) = crate::stages::validate_video_form_commands(&dir, &record) {
            warn(
                &mut warnings,
                "B21",
                format!(
                    "video commands do not match FORM.md steps: {}; remedy: fix the video block or FORM.md then use the MCP tool {} for {}",
                    e,
                    crate::server_guard::tool_for(&["stages"]),
                    reference
                ),
            );
        }
    }
    if require_own_git_dir(&dir).is_err() {
        // No path: the web review page shows these warnings.
        warn(&mut warnings, "B16", format!("finding {GIT_DIR_NOT_OWN}"));
    } else if dir.join(".git").exists() {
        let count = crate::history::uncommitted_files(&dir);
        if count > 0 {
            warn(
                &mut warnings,
                "B16",
                format!(
                    "finding git tree is dirty ({count} uncommitted path(s)); commit with the MCP tool {}",
                    crate::server_guard::tool_for(&["finding", "commit"])
                ),
            );
        }
        for name in crate::git::form_backup_files(&dir) {
            warn(
                &mut warnings,
                "B16",
                format!(
                    "FORM backup file present: {} (history is git log -p FORM.md)",
                    name
                ),
            );
        }
    }
    let mut any_unjustified = false;
    let mut remaining = justified;
    for w in &warnings {
        let is_justified = match remaining.get_mut(w.code) {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        };
        if !is_justified {
            any_unjustified = true;
        }
        println!(
            "{} {}: {}",
            w.code,
            if is_justified {
                "justified"
            } else {
                "unjustified"
            },
            w.message
        );
    }
    Ok(if any_unjustified { 1 } else { 0 })
}
