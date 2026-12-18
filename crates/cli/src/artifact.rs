use std::path::Path;
use std::path::PathBuf;

use serde_json::json;
use serde_json::Value;

use crate::store::Store;
use crate::util::*;

/// Hard cap on one shown artifact; over this the read is refused with an
/// error naming the limit.
pub const ARTIFACT_MAX_BYTES: u64 = 2 * 1024 * 1024;

const ARTIFACT_KINDS: &[&str] = &["all", "form", "notes", "video-review", "critic"];

struct ArtifactEntry {
    kind: &'static str,
    round: Option<u64>,
    path: String,
    bytes: u64,
}

fn artifact_entry_json(entry: &ArtifactEntry) -> Value {
    json!({
        "kind": entry.kind,
        "round": entry.round,
        "path": entry.path,
        "bytes": entry.bytes,
    })
}

fn resolve_finding_dir(store: &Store, reference: &str) -> Res<PathBuf> {
    let record_path = store.resolve_finding(reference)?;
    let dir = record_path
        .parent()
        .ok_or_else(|| {
            format!(
                "finding directory missing for {}",
                mask_value_str(reference)
            )
        })?
        .to_path_buf();
    let canon = std::fs::canonicalize(&dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("finding directory not found: {}", dir.display())
        } else {
            format!("finding directory {}: {}", dir.display(), os_error_text(&e))
        }
    })?;
    if !canon.is_dir() {
        return zb_err(format!(
            "finding directory is not a directory: {}",
            dir.display()
        ));
    }
    Ok(canon)
}

fn regular_file_size(path: &Path) -> Option<u64> {
    let md = std::fs::symlink_metadata(path).ok()?;
    if md.file_type().is_symlink() || !md.is_file() {
        return None;
    }
    Some(md.len())
}

/// Numeric round directories directly under a finding-relative artifact root,
/// sorted ascending by round then raw directory name. Symlinked round
/// directories and invalid round numbers are refused; non-numeric entries and
/// non-directories are skipped.
fn list_round_dirs(dir: &Path, rel_dir: &str) -> Res<Vec<(u64, String)>> {
    let root = dir.join(rel_dir);
    match std::fs::symlink_metadata(&root) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => {
            return zb_err(format!(
                "cannot read artifact directory {}: {}",
                mask_value_str(rel_dir),
                os_error_text(&e)
            ))
        }
    }
    let canon_root = std::fs::canonicalize(&root).map_err(|e| {
        format!(
            "cannot read artifact directory {}: {}",
            mask_value_str(rel_dir),
            os_error_text(&e)
        )
    })?;
    if !is_relative_to(&canon_root, dir) {
        return zb_err(format!(
            "refusing artifact directory {}: resolves outside the finding directory",
            mask_value_str(rel_dir)
        ));
    }
    if !canon_root.is_dir() {
        return Ok(vec![]);
    }
    let rd = match std::fs::read_dir(&root) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => {
            return zb_err(format!(
                "cannot read artifact directory {}: {}",
                mask_value_str(rel_dir),
                os_error_text(&e)
            ))
        }
    };
    let mut rounds: Vec<(u64, String)> = vec![];
    for entry in rd {
        let entry = entry.map_err(|e| {
            format!(
                "cannot read an entry in {}: {}",
                mask_value_str(rel_dir),
                os_error_text(&e)
            )
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let entry_path = entry.path();
        let md = std::fs::symlink_metadata(&entry_path).map_err(|e| {
            format!(
                "invalid round dir '{}': cannot stat entry: {}",
                name,
                os_error_text(&e)
            )
        })?;
        if md.file_type().is_symlink() {
            return zb_err(format!(
                "invalid round dir '{}': symlinked round directories are refused",
                name
            ));
        }
        if !md.is_dir() {
            continue;
        }
        let canon_round = std::fs::canonicalize(&entry_path)
            .map_err(|e| format!("invalid round dir '{}': {}", name, os_error_text(&e)))?;
        if !is_relative_to(&canon_round, dir) {
            return zb_err(format!(
                "invalid round dir '{}': resolves outside the finding directory",
                name
            ));
        }
        let round = match name.parse::<u64>() {
            Ok(0) => {
                return zb_err(format!(
                    "invalid round dir '{}': round numbers start at 1",
                    name
                ))
            }
            Ok(n) => n,
            Err(_) => {
                return zb_err(format!(
                    "invalid round dir '{}': numeric round name overflows u64",
                    name
                ))
            }
        };
        rounds.push((round, name));
    }
    rounds.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(rounds)
}

fn list_artifacts(dir: &Path, kind: &str) -> Res<Vec<ArtifactEntry>> {
    let mut entries: Vec<ArtifactEntry> = vec![];
    if kind == "all" || kind == "form" {
        if let Some(bytes) = regular_file_size(&dir.join("FORM.md")) {
            entries.push(ArtifactEntry {
                kind: "form",
                round: None,
                path: "FORM.md".to_string(),
                bytes,
            });
        }
    }
    if kind == "all" || kind == "notes" {
        if let Some(bytes) = regular_file_size(&dir.join("NOTES.md")) {
            entries.push(ArtifactEntry {
                kind: "notes",
                round: None,
                path: "NOTES.md".to_string(),
                bytes,
            });
        }
    }
    if kind == "all" || kind == "video-review" {
        for (round, raw) in list_round_dirs(dir, ".scratch/video/review")? {
            let rel = format!(".scratch/video/review/{}/REVIEW.md", raw);
            if let Some(bytes) = regular_file_size(&dir.join(&rel)) {
                entries.push(ArtifactEntry {
                    kind: "video-review",
                    round: Some(round),
                    path: rel,
                    bytes,
                });
            }
        }
    }
    if kind == "all" || kind == "critic" {
        for (round, raw) in list_round_dirs(dir, ".scratch/critic")? {
            let rel = format!(".scratch/critic/{}/CRITIQUE.md", raw);
            if let Some(bytes) = regular_file_size(&dir.join(&rel)) {
                entries.push(ArtifactEntry {
                    kind: "critic",
                    round: Some(round),
                    path: rel,
                    bytes,
                });
            }
        }
    }
    Ok(entries)
}

pub fn cmd_finding_artifact_list(
    store: &Store,
    reference: &str,
    kind: &str,
    as_json: bool,
) -> Res<i32> {
    if !ARTIFACT_KINDS.contains(&kind) {
        return zb_err(format!(
            "invalid artifact kind '{}' (allowed: {})",
            mask_value_str(kind),
            ARTIFACT_KINDS.join(", ")
        ));
    }
    let dir = resolve_finding_dir(store, reference)?;
    let entries = list_artifacts(&dir, kind)?;
    if as_json {
        print_json(&Value::Array(
            entries.iter().map(artifact_entry_json).collect(),
        ));
    } else {
        for entry in &entries {
            let round = entry
                .round
                .map(|n| n.to_string())
                .unwrap_or_else(|| "-".to_string());
            println!("{}\t{}\t{}\t{}", entry.kind, round, entry.path, entry.bytes);
        }
    }
    Ok(0)
}

fn validate_artifact_path(input: &str) -> Res<String> {
    let text = input.trim();
    if text.is_empty() {
        return zb_err("invalid finding artifact path: path must not be empty");
    }
    if text.contains('\\') {
        return zb_err(format!(
            "invalid finding artifact path: {} (backslash separators are not allowed)",
            mask_value_str(text)
        ));
    }
    if Path::new(text).is_absolute() || text.starts_with('/') {
        return zb_err(format!(
            "invalid finding artifact path: {} (absolute paths are not allowed)",
            mask_value_str(text)
        ));
    }
    let segments: Vec<&str> = text.split('/').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return zb_err(format!(
            "invalid finding artifact path: {} (empty path segments are not allowed)",
            mask_value_str(text)
        ));
    }
    if segments.iter().any(|s| *s == "." || *s == "..") {
        return zb_err(format!(
            "invalid finding artifact path: {} ('.' and '..' segments are not allowed)",
            mask_value_str(text)
        ));
    }
    let allowed = text == "FORM.md"
        || text == "NOTES.md"
        || (segments[0] == ".scratch"
            && text.ends_with(".md")
            && !segments.iter().any(|s| *s == ".git"));
    if !allowed {
        return zb_err(format!(
            "finding artifact path is not allowed: {} (allowed: FORM.md, NOTES.md, or .scratch/**/*.md)",
            mask_value_str(text)
        ));
    }
    Ok(text.to_string())
}

pub fn cmd_finding_artifact_show(store: &Store, reference: &str, path: &str) -> Res<i32> {
    let rel = validate_artifact_path(path)?;
    let dir = resolve_finding_dir(store, reference)?;
    let full = dir.join(&rel);
    let md = std::fs::symlink_metadata(&full).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("finding artifact not found: {}", mask_value_str(&rel))
        } else {
            format!(
                "cannot read finding artifact {}: {}",
                mask_value_str(&rel),
                os_error_text(&e)
            )
        }
    })?;
    if md.file_type().is_symlink() {
        return zb_err(format!(
            "refusing symlinked finding artifact: {}",
            mask_value_str(&rel)
        ));
    }
    if !md.is_file() {
        return zb_err(format!(
            "finding artifact is not a regular file: {}",
            mask_value_str(&rel)
        ));
    }
    if md.len() > ARTIFACT_MAX_BYTES {
        return zb_err(format!(
            "finding artifact {} is {} bytes, exceeds the 2 MiB ({} byte) read limit",
            mask_value_str(&rel),
            md.len(),
            ARTIFACT_MAX_BYTES
        ));
    }
    let canon = std::fs::canonicalize(&full).map_err(|e| {
        format!(
            "cannot read finding artifact {}: {}",
            mask_value_str(&rel),
            os_error_text(&e)
        )
    })?;
    if !is_relative_to(&canon, &dir) {
        return zb_err(format!(
            "refusing finding artifact {}: resolves outside the finding directory",
            mask_value_str(&rel)
        ));
    }
    let data = std::fs::read(&canon).map_err(|e| {
        format!(
            "cannot read finding artifact {}: {}",
            mask_value_str(&rel),
            os_error_text(&e)
        )
    })?;
    if data.len() as u64 > ARTIFACT_MAX_BYTES {
        return zb_err(format!(
            "finding artifact {} is {} bytes, exceeds the 2 MiB ({} byte) read limit",
            mask_value_str(&rel),
            data.len(),
            ARTIFACT_MAX_BYTES
        ));
    }
    let text = String::from_utf8(data).map_err(|_| {
        format!(
            "finding artifact {} is not valid UTF-8",
            mask_value_str(&rel)
        )
    })?;
    print!("{}", text);
    Ok(0)
}
