//! Repo hygiene for configs/ (issue #17 ticket 09): coded checks replace
//! prose-only rules in AGENTS.md. Per test-guidelines, "A test must be
//! falsifiable" and a new predicate is proved against both an idle tree
//! and an injected-violation fixture below.

mod common;

use common::force_rmtree;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const ALLOWED_PLACEHOLDERS: [&str; 3] =
    ["{{ZUBUG_DATA}}", "{{ZUBUG_CACHE}}", "{{ZUBUG_WORKSPACE}}"];
const IMAGE_EXTENSIONS: [&str; 14] = [
    "png", "svg", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "tif", "tiff", "avif", "heic",
    "heif", "jxl",
];
// (search prefix, display token): unbraced and braced shell spellings.
// The braced prefix has no closing brace so `${ZUBUG_DATA:-default}`
// and `${ZUBUG_DATA}` both match; a following identifier char rejects
// lookalikes such as `$ZUBUG_DATAX` (see line_contains_env_form).
const LITERAL_ENV_FORMS: [(&str, &str); 6] = [
    ("$ZUBUG_DATA", "$ZUBUG_DATA"),
    ("${ZUBUG_DATA", "${ZUBUG_DATA}"),
    ("$ZUBUG_CACHE", "$ZUBUG_CACHE"),
    ("${ZUBUG_CACHE", "${ZUBUG_CACHE}"),
    ("$ZUBUG_WORKSPACE", "$ZUBUG_WORKSPACE"),
    ("${ZUBUG_WORKSPACE", "${ZUBUG_WORKSPACE}"),
];

// Exact trimmed prose lines allowed to name a literal `$ZUBUG_*` env var.
// Reasons: DRAFT_GUIDELINES lists `$ZUBUG_DATA` as a forbidden token in
// submission text; zubug-data SKILL.md prose names the env vars and their
// defaults. Executable/config surfaces must use the `{{...}}` placeholder
// rendered at install time instead. Any other line, in any file, fails.
const LITERAL_ENV_ALLOWLIST: [(&str, &str); 3] = [
    (
        "skills/submit-report/DRAFT_GUIDELINES.md",
        "(`$ZUBUG_DATA`, `{{ZUBUG_WORKSPACE}}`);",
    ),
    (
        "skills/zubug-data/SKILL.md",
        "Hunt data lives outside git in the store root (`--root` > `$ZUBUG_DATA` > nearest `.zubug` marker > `$XDG_DATA_HOME/zubug` > `~/.local/share/zubug`).",
    ),
    (
        "skills/zubug-data/SKILL.md",
        "(`$ZUBUG_CACHE` > `$XDG_CACHE_HOME/zubug` > `~/.cache/zubug`). `zb` refuses",
    ),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn configs_root() -> PathBuf {
    repo_root().join("configs")
}

fn collect_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
        let entries = fs::read_dir(dir)
            .map_err(|e| format!("{}: cannot read directory: {}", dir.display(), e))?;
        for entry in entries {
            let entry = entry
                .map_err(|e| format!("{}: cannot read directory entry: {}", dir.display(), e))?;
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|e| format!("{}: cannot stat entry: {}", path.display(), e))?;
            if file_type.is_dir() {
                walk(&path, out)?;
            } else if file_type.is_symlink() {
                let metadata = fs::metadata(&path).map_err(|e| {
                    format!("{}: cannot stat symlink target: {}", path.display(), e)
                })?;
                if metadata.is_dir() {
                    walk(&path, out)?;
                } else {
                    out.push(path);
                }
            } else {
                out.push(path);
            }
        }
        Ok(())
    }
    if root.is_dir() {
        walk(root, &mut out)?;
    }
    out.sort();
    Ok(out)
}

fn collect_or_violation(root: &Path) -> Result<Vec<PathBuf>, Vec<String>> {
    collect_files(root).map_err(|e| vec![e])
}

// configs/ ships text only, so an unreadable or non-UTF8 file is a
// violation naming the file -- never a silent skip past the scanners.
fn read_config_text(root: &Path, path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| {
        format!(
            "{}: unreadable or non-UTF8 file (configs/ is text-only): {}",
            rel_display(root, path),
            e
        )
    })
}

fn rel_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn line_number(content: &str, byte_index: usize) -> usize {
    content[..byte_index].matches('\n').count() + 1
}

fn placeholder_violations(root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let files = match collect_or_violation(root) {
        Ok(files) => files,
        Err(e) => return e,
    };
    for path in files {
        let content = match read_config_text(root, &path) {
            Ok(content) => content,
            Err(violation) => {
                violations.push(violation);
                continue;
            }
        };
        let mut offset = 0;
        while let Some(start_rel) = content[offset..].find("{{") {
            let start = offset + start_rel;
            match content[start..].find("}}") {
                Some(end_rel) => {
                    let end = start + end_rel + 2;
                    let token = &content[start..end];
                    if !ALLOWED_PLACEHOLDERS.contains(&token) {
                        violations.push(format!(
                            "{}:{}: non-allowlisted placeholder {}",
                            rel_display(root, &path),
                            line_number(&content, start),
                            token
                        ));
                    }
                    offset = end;
                }
                None => {
                    violations.push(format!(
                        "{}:{}: unclosed placeholder",
                        rel_display(root, &path),
                        line_number(&content, start)
                    ));
                    break;
                }
            }
        }
    }
    violations
}

// Flags a concrete `/home/<user>` token terminated by `/`, EOL, backtick,
// quote, space, or any other non-segment char. Pattern literals in prose
// and in the scan engine still pass by construction: `/home/...` is an all-dots
// segment, `/home/|` has no segment, and `/home/[A-Za-z0-9._-]+` has an
// empty segment because `[` is not a segment char.
fn absolute_home_violations(root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let files = match collect_or_violation(root) {
        Ok(files) => files,
        Err(e) => return e,
    };
    for path in files {
        let content = match read_config_text(root, &path) {
            Ok(content) => content,
            Err(violation) => {
                violations.push(violation);
                continue;
            }
        };
        let mut offset = 0;
        while let Some(rel) = content[offset..].find("/home/") {
            let start = offset + rel;
            let segment_start = start + "/home/".len();
            let segment_end = content[segment_start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-'))
                .map(|i| segment_start + i)
                .unwrap_or(content.len());
            let segment = &content[segment_start..segment_end];
            if !segment.is_empty() && segment.chars().any(|c| c.is_ascii_alphanumeric()) {
                violations.push(format!(
                    "{}:{}: absolute home path /home/{}",
                    rel_display(root, &path),
                    line_number(&content, start),
                    segment
                ));
            }
            offset = if segment_end > segment_start {
                segment_end
            } else {
                segment_start
            };
        }
    }
    violations
}

fn line_contains_env_form(line: &str, needle: &str) -> bool {
    let mut offset = 0;
    while let Some(rel) = line[offset..].find(needle) {
        let end = offset + rel + needle.len();
        let at_boundary = line[end..]
            .chars()
            .next()
            .map(|c| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(true);
        if at_boundary {
            return true;
        }
        offset = end;
    }
    false
}

fn literal_env_violations(root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let files = match collect_or_violation(root) {
        Ok(files) => files,
        Err(e) => return e,
    };
    for path in files {
        let content = match read_config_text(root, &path) {
            Ok(content) => content,
            Err(violation) => {
                violations.push(violation);
                continue;
            }
        };
        let rel = rel_display(root, &path);
        for (index, line) in content.lines().enumerate() {
            if LITERAL_ENV_ALLOWLIST
                .iter()
                .any(|(allowed_path, allowed_line)| {
                    *allowed_path == rel && *allowed_line == line.trim()
                })
            {
                continue;
            }
            for (needle, token) in LITERAL_ENV_FORMS {
                if line_contains_env_form(line, needle) {
                    violations.push(format!(
                        "{}:{}: literal {} outside allowlisted prose (use the {{{{...}}}} placeholder)",
                        rel,
                        index + 1,
                        token
                    ));
                }
            }
        }
    }
    violations
}

fn image_violations(root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let files = match collect_or_violation(root) {
        Ok(files) => files,
        Err(e) => return e,
    };
    for path in files {
        // Any dotted segment after the stem counts, so `x.png.md`
        // flags on its `png` segment, not only its final extension.
        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        let has_image_segment = file_name
            .split('.')
            .skip(1)
            .any(|segment| IMAGE_EXTENSIONS.contains(&segment.to_lowercase().as_str()));
        if has_image_segment {
            violations.push(format!(
                "{}: image file under configs/ (Mermaid .mmd only)",
                rel_display(root, &path)
            ));
        }
    }
    violations
}

fn strip_quotes(value: &str) -> &str {
    let value = value.trim();
    let double_quoted = value.len() >= 2 && value.starts_with('"') && value.ends_with('"');
    let single_quoted = value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'');
    if double_quoted || single_quoted {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn permission_entries(content: &str) -> Result<Vec<(String, String, String)>, Vec<String>> {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut in_front_matter = false;
    let mut in_permissions = false;
    let mut has_resource = false;
    let mut has_effect = false;
    let mut last_action_line = 0;
    let check_complete = |entries_len: usize,
                          has_resource: bool,
                          has_effect: bool,
                          last_action_line: usize,
                          errors: &mut Vec<String>| {
        if entries_len > 0 && (!has_resource || !has_effect) {
            let missing = match (has_resource, has_effect) {
                (false, false) => "resource: and effect:",
                (false, true) => "resource:",
                (true, false) => "effect:",
                (true, true) => "",
            };
            errors.push(format!(
                "permission entry at line {} is missing {}",
                last_action_line, missing
            ));
        }
    };
    for (index, line) in content.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = line.trim();
        if !in_front_matter {
            if trimmed == "---" {
                in_front_matter = true;
            }
            continue;
        }
        if trimmed == "---" {
            check_complete(
                entries.len(),
                has_resource,
                has_effect,
                last_action_line,
                &mut errors,
            );
            break;
        }
        if trimmed == "permissions:" {
            in_permissions = true;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- action:") {
            check_complete(
                entries.len(),
                has_resource,
                has_effect,
                last_action_line,
                &mut errors,
            );
            entries.push((strip_quotes(rest).to_string(), String::new(), String::new()));
            has_resource = false;
            has_effect = false;
            last_action_line = line_number;
        } else if let Some(rest) = trimmed.strip_prefix("resource:") {
            if entries.is_empty() {
                errors.push(format!(
                    "line {}: resource: before any - action: `{}`",
                    line_number, trimmed
                ));
            } else if has_resource {
                errors.push(format!(
                    "line {}: duplicate resource: for entry at line {}",
                    line_number, last_action_line
                ));
            } else {
                has_resource = true;
                if let Some(entry) = entries.last_mut() {
                    entry.1 = strip_quotes(rest).to_string();
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("effect:") {
            if entries.is_empty() {
                errors.push(format!(
                    "line {}: effect: before any - action: `{}`",
                    line_number, trimmed
                ));
            } else if has_effect {
                errors.push(format!(
                    "line {}: duplicate effect: for entry at line {}",
                    line_number, last_action_line
                ));
            } else {
                has_effect = true;
                if let Some(entry) = entries.last_mut() {
                    entry.2 = strip_quotes(rest).to_string();
                }
            }
        } else if in_permissions && !trimmed.is_empty() {
            errors.push(format!(
                "line {}: unrecognized permission line `{}`",
                line_number, trimmed
            ));
        }
    }
    if errors.is_empty() {
        Ok(entries)
    } else {
        Err(errors)
    }
}

fn render_permission_snapshot(agents_dir: &Path) -> Result<String, String> {
    let mut files = collect_files(agents_dir)?;
    files.retain(|p| {
        p.extension()
            .map(|e| e.to_string_lossy().to_lowercase() == "md")
            .unwrap_or(false)
    });
    files.sort_by_key(|p| rel_display(agents_dir, p));
    let mut out = String::new();
    for path in files {
        let rel = rel_display(agents_dir, &path);
        out.push_str(&format!("# {}\n", rel));
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("{}: unreadable or non-UTF8 agent file: {}", rel, e))?;
        let entries =
            permission_entries(&content).map_err(|errs| format!("{}: {}", rel, errs.join("; ")))?;
        for (action, resource, effect) in entries {
            out.push_str(&format!("{} | {} | {}\n", action, resource, effect));
        }
    }
    Ok(out)
}

fn first_difference(expected: &str, actual: &str) -> String {
    let expected_lines: Vec<&str> = expected.lines().collect();
    let actual_lines: Vec<&str> = actual.lines().collect();
    let max = expected_lines.len().max(actual_lines.len());
    for i in 0..max {
        let expected_line = expected_lines.get(i);
        let actual_line = actual_lines.get(i);
        if expected_line == actual_line {
            continue;
        }
        let agent = (0..=i)
            .rev()
            .find_map(|j| actual_lines.get(j).filter(|l| l.starts_with("# ")))
            .or_else(|| {
                (0..=i)
                    .rev()
                    .find_map(|j| expected_lines.get(j).filter(|l| l.starts_with("# ")))
            })
            .unwrap_or(&"<unknown>");
        return format!(
            "agent {} line {}: expected `{}`, found `{}`",
            agent,
            i + 1,
            expected_line.copied().unwrap_or("<missing>"),
            actual_line.copied().unwrap_or("<missing>")
        );
    }
    "no differing line (trailing whitespace only)".to_string()
}

// Normalized `action | resource | effect` lines per agent, in file order,
// captured from the tree on 2026-12-27 (674 entries, 14 agents). This snapshot encodes
// current state only -- update it in the same change as any intentional
// permission edit, after review.
const EXPECTED_PERMISSION_SNAPSHOT: &str = r##"# coordinator.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
question | * | allow
zubug_needs_you | * | allow
skill | zubug-workflow | allow
skill | zubug-data | allow
skill | zubug-scope | allow
subagent | * | deny
subagent | scout | allow
shell | * | deny
write | * | deny
edit | * | deny
webfetch | * | deny
websearch | * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_records | * | allow
zb*_list_findings | * | allow
zb*_search_records | * | allow
zb*_get_status | * | allow
zb*_add_hunt | * | allow
zb*_update_hunt | * | allow
zboard_task | * | allow
zboard_tasks | * | allow
zboard_post | * | allow
zboard_read | * | allow
zboard_inbox | * | allow
zmemory_note | * | deny
zmemory_recall | * | deny
# critic.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
skill | zubug-hunting | allow
skill | submit-report | allow
skill | hackerone-report-format | allow
skill | zubug-data | allow
skill | zubug-scope | allow
write | {{ZUBUG_DATA}}/findings/**/.scratch/critic/** | allow
edit | {{ZUBUG_DATA}}/findings/**/.scratch/critic/** | allow
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/critic/** | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/critic/** | allow
shell | sha256sum * | allow
shell | unzip -l * | allow
shell | wc * | allow
shell | rg * | allow
shell | jq * | allow
shell | zb file * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb hunt set * | deny
shell | zb program set * | deny
shell | zb policy fetch * | deny
shell | zb import * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_records | * | allow
zb*_search_records | * | allow
zb*_read_artifact | * | allow
zb*_check_finding | * | allow
zb*_score_cvss | * | allow
zb*_run_gate | * | allow
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | deny
zmemory_recall | * | deny
# drafter.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
skill | submit-report | allow
skill | hackerone-report-format | allow
skill | zubug-data | allow
skill | zubug-scope | allow
write | {{ZUBUG_DATA}}/findings/**/.scratch/DRAFT.md | allow
edit | {{ZUBUG_DATA}}/findings/**/.scratch/DRAFT.md | allow
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/DRAFT.md | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/DRAFT.md | allow
shell | sha256sum * | allow
shell | wc * | allow
shell | rg * | allow
shell | curl * | allow
shell | jq * | allow
shell | find * | allow
shell | zb file * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb hunt set * | deny
shell | zb program set * | deny
shell | zb policy fetch * | deny
shell | zb import * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_findings | * | allow
zb*_search_records | * | allow
zb*_read_artifact | * | allow
zb*_check_finding | * | allow
zb*_score_cvss | * | allow
zb*_run_gate | * | allow
zb*_set_receipt | * | allow
zb*_render_stages | * | allow
zb*_package_evidence | * | allow
zb*_attach_file | * | allow
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | allow
zmemory_recall | * | allow
# environment.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
skill | zubug-environment | allow
skill | zubug-data | allow
write | {{ZUBUG_CACHE}}/** | allow
edit | {{ZUBUG_CACHE}}/** | allow
write | {{ZUBUG_CACHE}}/work/** | ask
edit | {{ZUBUG_CACHE}}/work/** | ask
shell | rg * | allow
shell | jq * | allow
shell | find * | allow
shell | sha256sum * | allow
shell | git clone * | allow
shell | git -C {{ZUBUG_CACHE}}/* fetch * | allow
shell | git -C {{ZUBUG_CACHE}}/* checkout * | allow
shell | git -C {{ZUBUG_CACHE}}/* log | allow
shell | git -C {{ZUBUG_CACHE}}/* log * | allow
shell | git -C {{ZUBUG_CACHE}}/* status | allow
shell | git -C {{ZUBUG_CACHE}}/* status * | allow
shell | zb file pull * | allow
shell | zb file status | allow
shell | zb file status * | allow
shell | zb gc register * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb gate check * | deny
shell | zb program set * | deny
shell | zb hunt set * | deny
shell | zb hunt add * | deny
shell | zb hunt link * | deny
shell | zb finding new * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb init * | deny
shell | zb ledger add * | deny
shell | zb platform add * | deny
shell | zb vendor add * | deny
shell | zb vendor set * | deny
shell | zb program add * | deny
shell | zb policy fetch * | deny
shell | zb import * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_records | * | allow
zboard_task | * | allow
zboard_tasks | * | allow
zboard_post | * | allow
zboard_read | * | allow
zboard_inbox | * | allow
zb*_register_gc | * | allow
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | allow
zmemory_recall | * | allow
# foreman.md
* | * | allow
huntbrowser_browser_run_code_unsafe | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
# hunter.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
webfetch | * | allow
websearch | * | allow
skill | zubug-hunting | allow
skill | zubug-data | allow
skill | zubug-workflow | allow
skill | zubug-scope | allow
skill | hunter-wiki | allow
write | {{ZUBUG_DATA}}/findings/**/FORM.md | allow
edit | {{ZUBUG_DATA}}/findings/**/FORM.md | allow
write | {{ZUBUG_DATA}}/findings/**/NOTES.md | allow
edit | {{ZUBUG_DATA}}/findings/**/NOTES.md | allow
write | {{ZUBUG_DATA}}/findings/**/.scratch/** | allow
edit | {{ZUBUG_DATA}}/findings/**/.scratch/** | allow
write | {{ZUBUG_DATA}}/hunts/*/notes.md | allow
edit | {{ZUBUG_DATA}}/hunts/*/notes.md | allow
write | {{ZUBUG_CACHE}}/** | allow
edit | {{ZUBUG_CACHE}}/** | allow
write | {{ZUBUG_CACHE}}/work/** | ask
edit | {{ZUBUG_CACHE}}/work/** | ask
write | {{ZUBUG_CACHE}}/work/findings/**/FORM.md | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/FORM.md | allow
write | {{ZUBUG_CACHE}}/work/findings/**/NOTES.md | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/NOTES.md | allow
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/** | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/** | allow
write | {{ZUBUG_CACHE}}/work/hunts/*/notes.md | allow
edit | {{ZUBUG_CACHE}}/work/hunts/*/notes.md | allow
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/stages/** | deny
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/stages/** | deny
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/POC.md | deny
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/POC.md | deny
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/POC-RECEIPT.md | deny
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/POC-RECEIPT.md | deny
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/DRAFT-RECEIPT.md | deny
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/DRAFT-RECEIPT.md | deny
shell | sha256sum * | allow
shell | wc * | allow
shell | unzip * | allow
shell | tar * | allow
shell | rg * | allow
shell | jq * | allow
shell | curl * | allow
shell | python3 * | allow
shell | node * | allow
shell | npm * | allow
shell | docker * | allow
shell | file * | allow
shell | strings * | allow
shell | bash * | allow
shell | go version* | allow
shell | git clone * | allow
shell | zb file * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb import * | deny
write | {{ZUBUG_DATA}}/findings/**/.scratch/stages/** | deny
edit | {{ZUBUG_DATA}}/findings/**/.scratch/stages/** | deny
write | {{ZUBUG_DATA}}/findings/**/.scratch/POC.md | deny
edit | {{ZUBUG_DATA}}/findings/**/.scratch/POC.md | deny
write | {{ZUBUG_DATA}}/findings/**/.scratch/POC-RECEIPT.md | deny
edit | {{ZUBUG_DATA}}/findings/**/.scratch/POC-RECEIPT.md | deny
write | {{ZUBUG_DATA}}/findings/**/.scratch/DRAFT-RECEIPT.md | deny
edit | {{ZUBUG_DATA}}/findings/**/.scratch/DRAFT-RECEIPT.md | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_records | * | allow
zb*_list_findings | * | allow
zb*_search_records | * | allow
zb*_read_artifact | * | allow
zb*_check_finding | * | allow
zb*_get_status | * | allow
zb*_score_cvss | * | allow
zb*_check_repo | * | allow
zb*_run_gate | * | allow
zb*_add_ledger_entry | * | allow
zb*_add_hunt | * | allow
zb*_update_hunt | * | allow
zb*_create_finding | * | allow
zb*_update_finding | * | allow
zb*_commit_finding | * | allow
zboard_task | * | allow
zboard_tasks | * | allow
zboard_post | * | allow
zboard_read | * | allow
zboard_inbox | * | allow
zb*_set_report | * | allow
zb*_set_compliance | * | allow
zb*_render_stages | * | allow
zb*_package_evidence | * | allow
zb*_read_wiki | * | allow
zb*_add_wiki_note | * | allow
zb*_plan_gc | * | allow
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | allow
zmemory_recall | * | allow
# memory.md
* | * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zmemory_due | * | allow
zmemory_summary | * | allow
# poc-video.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
skill | zubug-data | allow
skill | zubug-workflow | allow
skill | poc-video-production | allow
write | {{ZUBUG_DATA}}/findings/**/.scratch/video/** | allow
edit | {{ZUBUG_DATA}}/findings/**/.scratch/video/** | allow
write | {{ZUBUG_DATA}}/findings/**/POC.mp4 | allow
edit | {{ZUBUG_DATA}}/findings/**/POC.mp4 | allow
write | {{ZUBUG_CACHE}}/** | allow
edit | {{ZUBUG_CACHE}}/** | allow
write | {{ZUBUG_CACHE}}/work/** | ask
edit | {{ZUBUG_CACHE}}/work/** | ask
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/video/** | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/video/** | allow
write | {{ZUBUG_CACHE}}/work/findings/**/POC.mp4 | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/POC.mp4 | allow
shell | ffmpeg * | allow
shell | ffprobe * | allow
shell | xdotool * | allow
shell | wmctrl * | allow
shell | Xvfb * | allow
shell | xterm * | allow
shell | xsetroot * | allow
shell | xwininfo * | allow
shell | zb video record * | allow
shell | zb video frames * | allow
shell | zb video scan * | allow
shell | zb video fillcheck * | allow
shell | fc-match * | allow
shell | docker * | allow
shell | sha256sum * | allow
shell | git -C * log * | allow
shell | git -C * status * | allow
shell | git -C * --output* | deny
shell | wc * | allow
shell | rg * | allow
shell | find * | allow
shell | python3 * | allow
shell | zb file * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb hunt set * | deny
shell | zb program set * | deny
shell | zb policy fetch * | deny
shell | zb import * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_read_artifact | * | allow
zb*_check_finding | * | allow
zboard_task | * | allow
zboard_tasks | * | allow
zboard_post | * | allow
zboard_read | * | allow
zboard_inbox | * | allow
zb*_set_video | * | allow
zb*_attach_file | * | allow
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | allow
zmemory_recall | * | allow
# poc.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
webfetch | * | allow
websearch | * | allow
skill | zubug-data | allow
skill | zubug-workflow | allow
skill | hackerone-report-format | allow
skill | zubug-scope | allow
write | {{ZUBUG_DATA}}/findings/**/.scratch/approval-packet.md | allow
edit | {{ZUBUG_DATA}}/findings/**/.scratch/approval-packet.md | allow
write | {{ZUBUG_CACHE}}/** | allow
edit | {{ZUBUG_CACHE}}/** | allow
write | {{ZUBUG_CACHE}}/work/** | ask
edit | {{ZUBUG_CACHE}}/work/** | ask
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/approval-packet.md | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/approval-packet.md | allow
shell | sha256sum * | allow
shell | wc * | allow
shell | curl * | allow
shell | docker * | allow
shell | python3 * | allow
shell | node * | allow
shell | npm * | allow
shell | tar * | allow
shell | unzip * | allow
shell | zip * | allow
shell | file * | allow
shell | strings * | allow
shell | rg * | allow
shell | jq * | allow
shell | find * | allow
shell | diff * | allow
shell | bash * | allow
shell | go version* | allow
shell | git clone * | allow
shell | zb file * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb hunt set * | deny
shell | zb program set * | deny
shell | zb policy fetch * | deny
shell | zb import * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_records | * | allow
zb*_list_findings | * | allow
zb*_search_records | * | allow
zb*_read_artifact | * | allow
zb*_check_finding | * | allow
zb*_get_status | * | allow
zb*_score_cvss | * | allow
zb*_check_repo | * | allow
zb*_run_gate | * | allow
zb*_set_poc | * | allow
zb*_render_stages | * | allow
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | allow
zmemory_recall | * | allow
# research-synthesis.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
webfetch | * | allow
websearch | * | allow
skill | zubug-data | allow
skill | zubug-scope | allow
shell | rg * | allow
shell | jq * | allow
shell | find * | allow
shell | sort * | allow
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_records | * | allow
zb*_list_findings | * | allow
zb*_search_records | * | allow
zb*_read_artifact | * | allow
zb*_get_status | * | allow
shell | zb file pull * | allow
shell | zb file status | allow
shell | zb file status * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb policy fetch * | deny
shell | zb gate check * | deny
shell | zb program set * | deny
shell | zb hunt set * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb ledger add * | deny
shell | zb import * | deny
shell | zb file push * | deny
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | allow
zmemory_recall | * | allow
# review-assistant.md
* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_record | * | allow
zb*_read_artifact | * | allow
zb*_check_finding | * | allow
zboard_tasks | * | allow
zboard_task | * | allow
zboard_read | * | allow
zboard_post | * | allow
zmemory_note | * | deny
zmemory_recall | * | deny
# review-desk.md
huntbrowser_browser_run_code_unsafe | * | deny
zboard_task | * | deny
zboard_tasks | * | deny
zboard_post | * | deny
zboard_read | * | deny
zboard_inbox | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
shell | zb file * | allow
zmemory_note | * | deny
zmemory_recall | * | deny
# scout.md
* | * | ask
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
webfetch | * | allow
websearch | * | allow
huntbrowser_browser_* | * | allow
huntbrowser_browser_run_code_unsafe | * | deny
skill | zubug-hunting | allow
skill | zubug-data | allow
skill | zubug-workflow | allow
skill | zubug-scope | allow
shell | rg * | allow
shell | jq * | allow
shell | find * | allow
shell | sort * | allow
zb*_* | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_list_records | * | allow
zb*_list_findings | * | allow
zb*_search_records | * | allow
zb*_read_artifact | * | allow
zb*_get_status | * | allow
zb*_fetch_policy | * | allow
zb*_list_snapshots | * | allow
zb*_read_snapshot | * | allow
zb*_save_snapshot | * | allow
zb*_fetch_snapshot | * | allow
zb*_add_program | * | allow
zb*_update_program | * | allow
shell | zb file pull * | allow
shell | zb file status | allow
shell | zb file status * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb gate check * | deny
shell | zb program set * | deny
shell | zb hunt set * | deny
shell | zb hunt add * | deny
shell | zb hunt link * | deny
shell | zb finding new * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb ledger add * | deny
shell | zb platform add * | deny
shell | zb vendor add * | deny
shell | zb vendor set * | deny
shell | zb program add * | deny
shell | zb import * | deny
shell | zb file push * | deny
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | allow
zmemory_recall | * | allow
# video-review.md
* | * | ask
huntbrowser_browser_run_code_unsafe | * | deny
external_directory | {{ZUBUG_DATA}}/* | allow
external_directory | {{ZUBUG_CACHE}}/* | allow
read | * | allow
read | *.env | ask
read | *.env.* | ask
read | *.env.example | allow
glob | * | allow
grep | * | allow
skill | zubug-data | allow
skill | poc-video-production | allow
write | {{ZUBUG_DATA}}/findings/**/.scratch/video/review/** | allow
edit | {{ZUBUG_DATA}}/findings/**/.scratch/video/review/** | allow
write | {{ZUBUG_CACHE}}/work/findings/**/.scratch/video/review/** | allow
edit | {{ZUBUG_CACHE}}/work/findings/**/.scratch/video/review/** | allow
shell | ffprobe * | allow
shell | ffmpeg * | allow
shell | sha256sum * | allow
shell | wc * | allow
shell | rg * | allow
shell | find * | allow
shell | python3 * | allow
shell | zb video frames * | allow
shell | zb video scan * | allow
shell | zb video fillcheck * | allow
shell | tesseract * | allow
shell | git -C * diff * | allow
shell | git -C * log * | allow
shell | git -C * status * | allow
shell | git -C * --output* | deny
shell | zb file * | allow
shell | zb init * | deny
shell | zb config * | deny
shell | zb finding set * | deny
shell | zb finding attach * | deny
shell | zb hunt set * | deny
shell | zb program set * | deny
shell | zb policy fetch * | deny
shell | zb import * | deny
zb*_* | * | deny
zb*_add_program | * | deny
zb*_update_program | * | deny
zb*_save_snapshot | * | deny
zb*_fetch_snapshot | * | deny
zb*_get_path | * | allow
zb*_get_record | * | allow
zb*_read_artifact | * | allow
zb*_check_finding | * | allow
question | * | allow
zubug_needs_you | * | allow
zmemory_note | * | deny
zmemory_recall | * | deny
"##;

struct FixtureDir {
    path: PathBuf,
}

impl FixtureDir {
    fn new(name: &str) -> Self {
        static CTR: AtomicU64 = AtomicU64::new(0);
        let n = CTR.fetch_add(1, Ordering::SeqCst);
        let path = repo_root().join("target").join("zb-tests").join(format!(
            "hygiene-{}-{}-{}",
            std::process::id(),
            n,
            name
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        FixtureDir { path }
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        force_rmtree(&self.path);
    }
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn configs_use_only_allowlisted_placeholders() {
    let root = configs_root();
    assert!(root.is_dir(), "configs/ not found at {}", root.display());
    assert!(
        !collect_files(&root)
            .expect("collect configs files")
            .is_empty(),
        "configs/ is empty at {}",
        root.display()
    );
    let violations = placeholder_violations(&root);
    assert!(
        violations.is_empty(),
        "non-allowlisted placeholder(s) in configs/:\n{}",
        violations.join("\n")
    );
}

#[test]
fn configs_contain_no_absolute_home_paths() {
    let root = configs_root();
    let violations = absolute_home_violations(&root);
    assert!(
        violations.is_empty(),
        "absolute home path(s) in configs/:\n{}",
        violations.join("\n")
    );
}

#[test]
fn configs_contain_no_literal_zubug_env_paths_outside_allowlisted_prose() {
    let root = configs_root();
    let violations = literal_env_violations(&root);
    assert!(
        violations.is_empty(),
        "literal $ZUBUG_* path(s) in configs/:\n{}",
        violations.join("\n")
    );
}

#[test]
fn configs_contain_no_image_files() {
    let root = configs_root();
    let violations = image_violations(&root);
    assert!(
        violations.is_empty(),
        "image file(s) in configs/:\n{}",
        violations.join("\n")
    );
}

#[test]
fn agent_permission_front_matter_matches_embedded_snapshot() {
    let agents_dir = configs_root().join("agents");
    assert!(
        agents_dir.is_dir(),
        "agents dir not found at {}",
        agents_dir.display()
    );
    let actual =
        render_permission_snapshot(&agents_dir).expect("permission snapshot render failed");
    assert_eq!(
        actual.trim_end(),
        EXPECTED_PERMISSION_SNAPSHOT.trim_end(),
        "agent permission front matter drifted from embedded snapshot in crates/cli/tests/hygiene.rs; update the snapshot only with a reviewed permission change. First difference: {}",
        first_difference(EXPECTED_PERMISSION_SNAPSHOT, &actual)
    );
}

#[test]
fn configs_use_huntbrowser_and_never_browse() {
    let root = configs_root();
    let mut files = collect_files(&root).expect("collect configs files");
    files.sort();
    let mut browse_hits = vec![];
    for path in files {
        let rel = rel_display(&root, &path);
        let text = fs::read_to_string(&path).unwrap_or_default();
        for needle in [
            "browse_execute",
            "browse_status",
            "browse_tabs",
            "tabs_cleanup",
            "session_reset",
        ] {
            if text.contains(needle) {
                browse_hits.push(format!("{}: {}", rel, needle));
            }
        }
    }
    assert!(
        browse_hits.is_empty(),
        "old browse MCP references remain in configs/:\n{}",
        browse_hits.join("\n")
    );

    let agents_dir = root.join("agents");
    let scout = fs::read_to_string(agents_dir.join("scout.md")).unwrap();
    let entries = permission_entries(&scout).unwrap();
    assert!(
        entries
            .iter()
            .any(|(a, r, e)| a == "huntbrowser_browser_*" && r == "*" && e == "allow"),
        "scout must allow huntbrowser_browser_*"
    );
    assert!(
        entries.iter().any(|(a, r, e)| {
            a == "huntbrowser_browser_run_code_unsafe" && r == "*" && e == "deny"
        }),
        "scout must deny huntbrowser_browser_run_code_unsafe"
    );
    for path in collect_files(&agents_dir).unwrap() {
        if path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase() != "md")
            .unwrap_or(true)
        {
            continue;
        }
        let name = rel_display(&agents_dir, &path);
        let text = fs::read_to_string(&path).unwrap();
        let entries = permission_entries(&text).unwrap();
        let blanket_deny = entries
            .iter()
            .any(|(a, r, e)| a == "*" && r == "*" && e == "deny");
        let explicit_deny = entries.iter().any(|(a, r, e)| {
            a == "huntbrowser_browser_run_code_unsafe" && r == "*" && e == "deny"
        });
        assert!(
            blanket_deny || explicit_deny,
            "{name} must deny huntbrowser_browser_run_code_unsafe"
        );
    }

    let agents_md = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    for needle in ["huntbrowser", "login: true", "loginWall"] {
        assert!(
            agents_md.contains(needle),
            "configs/AGENTS.md must mention {needle}"
        );
    }
    for needle in ["huntbrowser", "login: true", "loginWall"] {
        assert!(
            scout.contains(needle),
            "configs/agents/scout.md must mention {needle}"
        );
    }

    let data_skill =
        fs::read_to_string(root.join("skills/zubug-data/SKILL.md")).unwrap();
    for (name, text) in [
        ("configs/AGENTS.md", &agents_md),
        ("configs/agents/scout.md", &scout),
        ("configs/skills/zubug-data/SKILL.md", &data_skill),
    ] {
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in [
            "login browser not configured (enable the login browser)",
            "login browser not configured (server upgrade needed)",
            "login browser not configured (zb binary upgrade needed)",
        ] {
            assert!(
                flat.contains(needle),
                "{name} must report the split Needs message: {needle}"
            );
        }
    }
}

#[test]
fn memory_tools_are_allowed_for_working_agents_and_denied_for_reviewing_agents() {
    let agents_dir = configs_root().join("agents");
    let profile = |name: &str| -> Vec<(String, String, String)> {
        let content = fs::read_to_string(agents_dir.join(format!("{name}.md"))).unwrap();
        permission_entries(&content).unwrap()
    };
    let working = [
        "hunter",
        "environment",
        "scout",
        "poc",
        "poc-video",
        "drafter",
        "research-synthesis",
    ];
    let reviewing = ["critic", "video-review", "review-desk", "review-assistant"];
    for name in working {
        let entries = profile(name);
        for tool in ["zmemory_note", "zmemory_recall"] {
            assert!(
                entries.iter().any(|(a, r, e)| a == tool && r == "*" && e == "allow"),
                "{name} must allow {tool}"
            );
        }
    }
    for name in reviewing {
        let entries = profile(name);
        for tool in ["zmemory_note", "zmemory_recall"] {
            assert!(
                entries.iter().any(|(a, r, e)| a == tool && r == "*" && e == "deny"),
                "{name} must deny {tool}"
            );
        }
    }
    let coordinator = profile("coordinator");
    for tool in ["zmemory_note", "zmemory_recall"] {
        assert!(
            coordinator.iter().any(|(a, r, e)| a == tool && r == "*" && e == "deny"),
            "coordinator must deny {tool}"
        );
    }
    let memory = profile("memory");
    assert!(memory.iter().any(|(a, _, e)| a == "zmemory_due" && e == "allow"));
    assert!(memory.iter().any(|(a, _, e)| a == "zmemory_summary" && e == "allow"));
    assert!(!memory
        .iter()
        .any(|(a, _, e)| (a == "zmemory_note" || a == "zmemory_recall") && e == "allow"));
    for tool in [
        "zb*_add_program",
        "zb*_update_program",
        "zb*_save_snapshot",
        "zb*_fetch_snapshot",
    ] {
        assert!(
            memory
                .iter()
                .any(|(a, r, e)| a == tool && r == "*" && e == "deny"),
            "memory must deny {tool}"
        );
    }
    let allowed: Vec<&str> = memory
        .iter()
        .filter(|(_, _, e)| e == "allow")
        .map(|(a, _, _)| a.as_str())
        .collect();
    assert_eq!(allowed, ["zmemory_due", "zmemory_summary"]);
}

#[test]
fn scanner_flags_injected_violations_in_fixture_tree() {
    let fixture = FixtureDir::new("injected");
    let root = fixture.path.join("configs");
    write_file(
        &root.join("BAD.md"),
        "see {{ZUBUG_SECRET}} and /home/tester/secret and $ZUBUG_DATA/secret\n",
    );
    write_file(&root.join("UNCLOSED.md"), "{{ZUBUG_DATA}\n");
    write_file(
        &root.join("BRACED.md"),
        "${ZUBUG_DATA:-/tmp/x} ${ZUBUG_CACHE} ${ZUBUG_WORKSPACE:-x}\n",
    );
    write_file(
        &root.join("HOME_BARE.md"),
        "`/home/tester` \"/home/alice\" /home/bob\n",
    );
    write_file(&root.join("diagram.png"), "");
    write_file(&root.join("diagram.bmp"), "");
    write_file(&root.join("scan.tiff"), "");
    write_file(&root.join("photo.avif"), "");
    write_file(&root.join("UPPER.PNG"), "");
    write_file(&root.join("disguised.png.md"), "");
    fs::write(root.join("binary.md"), [0xff, 0xfe, 0x41]).unwrap();
    write_file(
        &root.join("agents/fixture-agent.md"),
        "---\npermissions:\n  - action: shell\n    resource: \"rm *\"\n    effect: allow\n---\nbody\n",
    );
    write_file(
        &root.join("agents/nested/deep-agent.md"),
        "---\npermissions:\n  - action: shell\n    resource: \"nested *\"\n    effect: allow\n---\nbody\n",
    );

    let placeholders = placeholder_violations(&root).join("\n");
    assert!(
        placeholders.contains("BAD.md") && placeholders.contains("{{ZUBUG_SECRET}}"),
        "placeholder scanner missed injected token: {}",
        placeholders
    );
    assert!(
        placeholders.contains("UNCLOSED.md") && placeholders.contains("unclosed placeholder"),
        "placeholder scanner missed unclosed token: {}",
        placeholders
    );
    assert!(
        placeholders.contains("binary.md") && placeholders.contains("non-UTF8"),
        "placeholder scanner silently skipped non-UTF8 file: {}",
        placeholders
    );

    let home_paths = absolute_home_violations(&root).join("\n");
    assert!(
        home_paths.contains("BAD.md") && home_paths.contains("/home/tester"),
        "absolute-home scanner missed injected path: {}",
        home_paths
    );
    assert!(
        home_paths.contains("HOME_BARE.md")
            && home_paths.contains("/home/tester")
            && home_paths.contains("/home/alice")
            && home_paths.contains("/home/bob"),
        "absolute-home scanner missed bare /home/<user> forms: {}",
        home_paths
    );
    assert!(
        home_paths.contains("binary.md") && home_paths.contains("non-UTF8"),
        "absolute-home scanner silently skipped non-UTF8 file: {}",
        home_paths
    );

    let literal_env = literal_env_violations(&root).join("\n");
    assert!(
        literal_env.contains("BAD.md") && literal_env.contains("$ZUBUG_DATA"),
        "literal-env scanner missed injected token: {}",
        literal_env
    );
    assert!(
        literal_env.contains("BRACED.md")
            && literal_env.contains("${ZUBUG_DATA}")
            && literal_env.contains("${ZUBUG_CACHE}")
            && literal_env.contains("${ZUBUG_WORKSPACE}"),
        "literal-env scanner missed braced forms: {}",
        literal_env
    );
    assert!(
        literal_env.contains("binary.md") && literal_env.contains("non-UTF8"),
        "literal-env scanner silently skipped non-UTF8 file: {}",
        literal_env
    );

    let images = image_violations(&root).join("\n");
    for expected in [
        "diagram.png",
        "diagram.bmp",
        "scan.tiff",
        "photo.avif",
        "UPPER.PNG",
        "disguised.png.md",
    ] {
        assert!(
            images.contains(expected),
            "image scanner missed injected {:?}: {}",
            expected,
            images
        );
    }

    let rendered = render_permission_snapshot(&root.join("agents")).expect("fixture render");
    assert!(
        rendered.contains("# fixture-agent.md") && rendered.contains("shell | rm * | allow"),
        "permission renderer missed injected agent entry: {}",
        rendered
    );
    assert!(
        rendered.contains("# nested/deep-agent.md")
            && rendered.contains("shell | nested * | allow"),
        "permission renderer missed nested agent entry: {}",
        rendered
    );
    assert_ne!(
        rendered.trim_end(),
        EXPECTED_PERMISSION_SNAPSHOT.trim_end(),
        "injected permission tree must drift from the embedded snapshot"
    );

    let orphan_fixture = FixtureDir::new("orphan");
    let orphan_root = orphan_fixture.path.join("configs");
    write_file(
        &orphan_root.join("agents/orphan-agent.md"),
        "---\npermissions:\n  resource: \"orphan *\"\n  - action: shell\n    resource: \"rm *\"\n    resource: \"rm -rf *\"\n    bogus: \"x\"\n    effect: allow\n---\nbody\n",
    );
    let orphan_err = render_permission_snapshot(&orphan_root.join("agents"))
        .expect_err("orphan/duplicate/unrecognized permission lines must fail render");
    assert!(
        orphan_err.contains("orphan-agent.md")
            && orphan_err.contains("before any - action:")
            && orphan_err.contains("duplicate resource:")
            && orphan_err.contains("unrecognized permission line"),
        "permission parser dropped orphan/duplicate/unrecognized lines: {}",
        orphan_err
    );

    let unreadable = root.join("unreadable");
    fs::create_dir_all(&unreadable).unwrap();
    write_file(&unreadable.join("hidden.md"), "x\n");
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    }
    let unreadable_violations = placeholder_violations(&root).join("\n");
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(
        unreadable_violations.contains("unreadable")
            && unreadable_violations.contains("cannot read directory"),
        "collect_files swallowed unreadable directory error: {}",
        unreadable_violations
    );
}

#[test]
fn scanner_accepts_clean_fixture_tree_with_pattern_literals() {
    let fixture = FixtureDir::new("clean");
    let root = fixture.path.join("configs");
    write_file(
        &root.join("CLEAN.md"),
        "data is {{ZUBUG_DATA}}; forbidden examples: /home/... and /home/[A-Za-z0-9._-]+ and /home/|\n",
    );
    write_file(&root.join("chart.mmd"), "flowchart TD\n  A-->B\n");
    write_file(&root.join("notes.md.txt"), "not an image\n");
    write_file(&root.join("archive.tar.gz"), "");
    write_file(
        &root.join("BOUNDARY.md"),
        "$ZUBUG_DATAX ${ZUBUG_CACHE2} $ZUBUG_REVIEW\n",
    );
    write_file(
        &root.join("skills/zubug-data/SKILL.md"),
        "Hunt data lives outside git in the store root (`--root` > `$ZUBUG_DATA` > nearest `.zubug` marker > `$XDG_DATA_HOME/zubug` > `~/.local/share/zubug`).\n",
    );

    assert!(
        placeholder_violations(&root).is_empty(),
        "clean fixture wrongly flagged for placeholders: {:?}",
        placeholder_violations(&root)
    );
    assert!(
        absolute_home_violations(&root).is_empty(),
        "clean fixture wrongly flagged for home paths: {:?}",
        absolute_home_violations(&root)
    );
    assert!(
        literal_env_violations(&root).is_empty(),
        "clean fixture wrongly flagged for literal env paths: {:?}",
        literal_env_violations(&root)
    );
    assert!(
        image_violations(&root).is_empty(),
        "clean fixture wrongly flagged for images: {:?}",
        image_violations(&root)
    );
}
