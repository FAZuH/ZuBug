//! The review rounds of a finding folder and what their verdict files say.

use std::io::Read;
use std::path::Path;

use crate::confined::Dir;
use crate::util::*;

pub const VIDEO_REVIEWS: &str = ".scratch/video/review";
const CRITIC_REVIEWS: &str = ".scratch/critic";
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
            let (latest, blockers) = latest_round(dir, rel, name);
            let (_, round) = latest.filter(|_| blockers.is_empty())?;
            let path = format!("{rel}/{round}/{file}");
            let segments: Vec<&str> = path.split('/').collect();
            let file = Dir::open(dir).ok()?.open_rel(&segments).ok()?;
            let changed = file.metadata().ok()?.modified().ok()?;
            let mut text = Vec::new();
            file.take(MAX_VERDICT_BYTES).read_to_end(&mut text).ok()?;
            let token = verdict_token(&String::from_utf8_lossy(&text));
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
