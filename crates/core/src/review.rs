//! The review rounds of a finding folder and what their verdict files say.

use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::Value;

use crate::confined::open_inside;
use crate::confined::Dir;
use crate::stages::stage_rel_path;
use crate::stages::STAGE_VIEWS;
use crate::stages::STAGE_VIEWS_DIR;
use crate::util::*;

pub const VIDEO_REVIEWS: &str = ".scratch/video/review";
pub const CRITIC_REVIEWS: &str = ".scratch/critic";
pub const VIDEO_FEEDBACK: &str = ".scratch/video/feedback";
/// Generated view names from before the stage folders.
pub const LEGACY_VIEWS: [&str; 3] = ["POC.md", "POC-RECEIPT.md", "DRAFT-RECEIPT.md"];

/// Folders the page never writes: the folder itself or anything below it.
pub fn protected_dirs() -> [&'static str; 4] {
    [
        STAGE_VIEWS_DIR,
        VIDEO_REVIEWS,
        CRITIC_REVIEWS,
        VIDEO_FEEDBACK,
    ]
}

/// Files the page never writes: generated views, legacy views and reports.
pub fn protected_files() -> &'static [String] {
    static FILES: OnceLock<Vec<String>> = OnceLock::new();
    FILES.get_or_init(|| {
        let mut files: Vec<String> = Vec::new();
        for view in STAGE_VIEWS {
            files.push(view.file.to_string());
            files.push(stage_rel_path(view.file));
        }
        for legacy in LEGACY_VIEWS {
            files.push(legacy.to_string());
            files.push(format!(".scratch/{legacy}"));
        }
        files.sort();
        files.dedup();
        files
    })
}

/// Whether `path` is a folder zb owns, a generated or legacy view, or a
/// verdict or brief path. None of it is writable by the page.
pub fn protected_path(path: &str) -> bool {
    protected_dirs().iter().any(|folder| {
        path == *folder
            || path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
    }) || protected_files().iter().any(|file| file == path)
}

/// The round number of a video feedback brief path, `01` to `99`.
pub fn brief_round(path: &str) -> Option<&str> {
    let name = path.strip_prefix(VIDEO_FEEDBACK)?.strip_prefix('/')?;
    let nn = name.strip_suffix(".md")?;
    (nn.len() == 2 && nn != "00" && nn.bytes().all(|b| b.is_ascii_digit())).then_some(nn)
}
/// A verdict file is a page of text.
const MAX_VERDICT_BYTES: u64 = 1024 * 1024;

/// The highest numbered round folder under `dir/rel`, and what is wrong with
/// the others. `label` names the review in those messages.
pub fn latest_round(dir: &Path, rel: &str, label: &str) -> (Option<(u64, String)>, Vec<String>) {
    let mut blockers: Vec<String> = Vec::new();
    let review_root = dir.join(rel);
    let rd = match std::fs::read_dir(&review_root) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, blockers),
        Err(e) => {
            blockers.push(format!(
                "{}: cannot read {}: {}",
                label,
                review_root.display(),
                os_error_text(&e)
            ));
            return (None, blockers);
        }
    };
    let mut best: Option<(u64, String)> = None;
    for entry in rd {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                blockers.push(format!(
                    "{}: cannot read an entry in {}: {}",
                    label,
                    review_root.display(),
                    os_error_text(&e)
                ));
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let file_type = match entry.file_type() {
            Ok(f) => f,
            Err(e) => {
                blockers.push(format!(
                    "invalid round dir '{}': cannot stat entry: {}",
                    name,
                    os_error_text(&e)
                ));
                continue;
            }
        };
        if file_type.is_symlink() {
            blockers.push(format!(
                "invalid round dir '{}': symlinked round directories are refused",
                name
            ));
            continue;
        }
        if !file_type.is_dir() {
            continue;
        }
        match name.parse::<u64>() {
            Ok(0) => blockers.push(format!(
                "invalid round dir '{}': round numbers start at 1",
                name
            )),
            Ok(n) => {
                if best.as_ref().map(|(b, _)| n > *b).unwrap_or(true) {
                    best = Some((n, name));
                }
            }
            Err(_) => blockers.push(format!(
                "invalid round dir '{}': numeric round name overflows u64",
                name
            )),
        }
    }
    (best, blockers)
}

/// The verdict line anywhere in a verdict file: reviewers often put a heading
/// before it, so the first non-empty line is not the contract.
pub fn verdict_token(text: &str) -> Option<String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| line.to_ascii_lowercase().starts_with("verdict:"))?;
    let lower = line.to_ascii_lowercase();
    let rest = lower.strip_prefix("verdict:")?;
    let token = rest.split_whitespace().next().unwrap_or("");
    Some(token.to_uppercase())
}

/// The verdict file of the latest round, not read through a link: the round's
/// folder name, its text and when it last changed.
fn latest_verdict_file(
    dir: &Path,
    rel: &str,
    file: &str,
) -> Option<(String, String, std::time::SystemTime)> {
    let (latest, blockers) = latest_round(dir, rel, "review");
    // An older round must not pass for the current one.
    let (_, round) = latest.filter(|_| blockers.is_empty())?;
    let path = format!("{rel}/{round}/{file}");
    let segments: Vec<&str> = path.split('/').collect();
    let file = Dir::open(dir).ok()?.open_rel(&segments).ok()?;
    let changed = file.metadata().ok()?.modified().ok()?;
    let mut text = Vec::new();
    file.take(MAX_VERDICT_BYTES).read_to_end(&mut text).ok()?;
    let text = String::from_utf8_lossy(&text).into_owned();
    Some((round, text, changed))
}

/// What `Reviewed:` names for a file of the finding as it is now.
fn read_as(dir: &Path, name: &str) -> Option<String> {
    match Dir::open(dir).ok()?.open_rel(&[name]) {
        Ok(mut file) => Some(format!("sha256:{}", sha256_reader_hex(&mut file).ok()?.1)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some("missing".to_string()),
        Err(_) => None,
    }
}

/// Whether the latest critic round still describes `FORM.md` and `NOTES.md`,
/// from the `Reviewed:` lines below its verdict.
pub fn critic_warnings(dir: &Path) -> Vec<String> {
    let Some((round, text, _)) = latest_verdict_file(dir, CRITIC_REVIEWS, "CRITIQUE.md") else {
        return vec![];
    };
    let recorded: Vec<(&str, &str)> = text
        .lines()
        .map(str::trim)
        .skip_while(|line| !line.to_ascii_lowercase().starts_with("verdict:"))
        .skip(1)
        .skip_while(|line| line.is_empty())
        .map_while(|line| line.strip_prefix("Reviewed:"))
        .filter_map(|rest| rest.trim().split_once(' '))
        .collect();
    let files = ["FORM.md", "NOTES.md"];
    let then = |name: &str| recorded.iter().find(|(file, _)| *file == name);
    if files.iter().all(|name| then(name).is_none()) {
        return vec![format!(
            "critic did not record what it read (round {round})"
        )];
    }
    files
        .iter()
        .filter_map(|name| match then(name) {
            None => Some(format!(
                "critic did not record reading {name} (round {round})"
            )),
            Some((_, seen)) => read_as(dir, name)
                .filter(|now| !now.eq_ignore_ascii_case(seen.trim()))
                .map(|_| format!("{name} changed after the critic read it (round {round})")),
        })
        .collect()
}

/// What the latest round of one review decided.
#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    pub name: &'static str,
    /// One of the review's own words, or `UNKNOWN`.
    pub result: &'static str,
    /// When the verdict file last changed, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: String,
}

/// The video review and the critic, each left out while its latest round has
/// no verdict file, or while a round folder is one that cannot be counted: an
/// older round's verdict must not pass for the current one. The file is not
/// read through a link.
pub fn verdicts(dir: &Path) -> Vec<Verdict> {
    let reviews = [
        (
            "Video review",
            VIDEO_REVIEWS,
            "REVIEW.md",
            ["PASS", "REWORK"],
        ),
        ("Critic", CRITIC_REVIEWS, "CRITIQUE.md", ["READY", "REWORK"]),
    ];
    reviews
        .into_iter()
        .filter_map(|(name, rel, file, words)| {
            let (_, text, changed) = latest_verdict_file(dir, rel, file)?;
            let token = verdict_token(&text);
            let result = words
                .into_iter()
                .find(|word| token.as_deref() == Some(word))
                .unwrap_or("UNKNOWN");
            let at = chrono::DateTime::<chrono::Utc>::from(changed)
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string();
            Some(Verdict { name, result, at })
        })
        .collect()
}

/// Evidence files named by the PoC receipt that are missing or no longer match
/// the sha256 the receipt recorded.
pub fn evidence_warnings(dir: &Path, record: &Value) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(items) = record
        .get("poc")
        .and_then(|poc| poc.get("evidence"))
        .and_then(Value::as_array)
    else {
        return warnings;
    };
    for item in items {
        let Some(path) = item.get("path").and_then(Value::as_str) else {
            continue;
        };
        let Some(recorded) = item.get("sha256").and_then(Value::as_str) else {
            continue;
        };
        match open_inside(dir, path) {
            Ok((_, mut file)) => match sha256_reader_hex(&mut file) {
                Ok((_, hash)) if hash.eq_ignore_ascii_case(recorded) => {}
                Ok(_) => warnings.push(format!("evidence changed since the PoC receipt: {path}")),
                Err(_) => warnings.push(format!("evidence missing since the PoC receipt: {path}")),
            },
            Err(_) => warnings.push(format!("evidence missing since the PoC receipt: {path}")),
        }
    }
    warnings
}
