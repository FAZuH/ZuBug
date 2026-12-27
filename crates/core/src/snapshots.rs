//! Full page snapshots of a program and its platform, versioned.

use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;
use serde_json::json;
use serde_json::Value;

use crate::confined::Dir;
use crate::dirs::{cache_root, enclosing_workspace};
use crate::files::check_file_path;
use crate::store::*;
use crate::util::*;

/// One text or HTML field of a snapshot, in bytes.
pub const SNAPSHOT_TEXT_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const SNAPSHOT_HTML_MAX_BYTES: usize = 8 * 1024 * 1024;
/// The largest capture JSON file a client may hand to save_snapshot.
pub const SNAPSHOT_PAYLOAD_FILE_MAX_BYTES: usize = 32 * 1024 * 1024;
pub const DEFAULT_SNAPSHOT_VERSIONS: usize = 5;

/// The contents list of issue #451, in order.
pub const PROGRAM_SNAPSHOT_KINDS: &[&str] = &[
    "scope",
    "program",
    "rules",
    "rewards",
    "excluded",
    "safe_harbor",
    "testing",
    "announcements",
    "attachments",
    "security",
];
pub const PROGRAM_REQUIRED_SNAPSHOTS: &[&str] = &[
    "scope",
    "program",
    "rules",
    "rewards",
    "excluded",
    "safe_harbor",
    "testing",
];
pub const PLATFORM_SNAPSHOT_KINDS: &[&str] = &["code_of_conduct", "disclosure", "severity", "excluded"];
pub const PLATFORM_REQUIRED_SNAPSHOTS: &[&str] = &["code_of_conduct", "disclosure", "severity", "excluded"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubjectKind {
    Program,
    Platform,
}

impl SubjectKind {
    pub fn name(self) -> &'static str {
        match self {
            SubjectKind::Program => "program",
            SubjectKind::Platform => "platform",
        }
    }

    pub fn parse(text: &str) -> Res<SubjectKind> {
        match text {
            "program" => Ok(SubjectKind::Program),
            "platform" => Ok(SubjectKind::Platform),
            _ => zb_err(format!(
                "snapshot subject must be program or platform, got '{}'",
                mask_value_str(text)
            )),
        }
    }

    pub fn kinds(self) -> &'static [&'static str] {
        match self {
            SubjectKind::Program => PROGRAM_SNAPSHOT_KINDS,
            SubjectKind::Platform => PLATFORM_SNAPSHOT_KINDS,
        }
    }

    pub fn required(self) -> &'static [&'static str] {
        match self {
            SubjectKind::Program => PROGRAM_REQUIRED_SNAPSHOTS,
            SubjectKind::Platform => PLATFORM_REQUIRED_SNAPSHOTS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotForm {
    Text,
    Html,
}

impl SnapshotForm {
    pub fn parse(text: &str) -> Res<SnapshotForm> {
        match text {
            "text" => Ok(SnapshotForm::Text),
            "html" => Ok(SnapshotForm::Html),
            _ => zb_err(format!(
                "snapshot form must be text or html, got '{}'",
                mask_value_str(text)
            )),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SnapshotSave<'a> {
    pub subject_kind: SubjectKind,
    pub subject: &'a str,
    pub kind: &'a str,
    pub name: &'a str,
    pub source: &'a str,
    pub text: &'a str,
    pub html: &'a str,
    pub not_stated: bool,
    pub login_wall: bool,
    pub keep_versions: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotOutcome {
    pub version: i64,
    pub changed: bool,
    pub sha256: String,
    pub kept_versions: i64,
}

/// The text and HTML captured from one page, as a client writes a capture file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotPayload {
    pub text: String,
    pub html: String,
}

/// Strip a UTF-8 BOM and fold CRLF/CR to LF, as the policy snapshot does.
pub fn normalize_snapshot_content(text: &str) -> String {
    let stripped = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    stripped.replace("\r\n", "\n").replace('\r', "\n")
}

/// Whether `text` carries at least one visible character. Whitespace and
/// zero-width or format-only characters do not count.
fn has_visible_text(text: &str) -> bool {
    text.chars().any(|c| {
        !c.is_whitespace()
            && !matches!(
                c,
                '\u{00AD}'
                    | '\u{034F}'
                    | '\u{061C}'
                    | '\u{115F}'
                    | '\u{1160}'
                    | '\u{17B4}'
                    | '\u{17B5}'
                    | '\u{180B}'..='\u{180F}'
                    | '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2060}'..='\u{206F}'
                    | '\u{FE00}'..='\u{FE0F}'
                    | '\u{FEFF}'
                    | '\u{FFF9}'..='\u{FFFB}'
            )
    })
}

/// The hash of one snapshot's text and HTML bodies.
pub fn snapshot_sha256(text: &str, html: &str) -> String {
    snapshot_sha256_with_state(text, html, false)
}

fn snapshot_sha256_with_state(text: &str, html: &str, not_stated: bool) -> String {
    let normalized_text = normalize_snapshot_content(text);
    let normalized_html = normalize_snapshot_content(html);
    let mut mixed = Vec::with_capacity(
        normalized_text.len() + normalized_html.len() + 1 + if not_stated { 11 } else { 0 },
    );
    if not_stated {
        mixed.extend_from_slice(b"not_stated\0");
    }
    mixed.extend_from_slice(normalized_text.as_bytes());
    mixed.push(0);
    mixed.extend_from_slice(normalized_html.as_bytes());
    sha256_hex(&mixed)
}

fn validate_snapshot(
    subject_kind: SubjectKind,
    kind: &str,
    name: &str,
    source: &str,
    text: &str,
    html: &str,
    not_stated: bool,
    login_wall: bool,
) -> Res<()> {
    if !subject_kind.kinds().contains(&kind) {
        return zb_err(format!(
            "invalid snapshot kind for {}: '{}' (allowed: {})",
            subject_kind.name(),
            mask_value_str(kind),
            subject_kind.kinds().join(", ")
        ));
    }
    check_component("snapshot name", name)?;
    if source.trim().is_empty() {
        return zb_err("snapshot source must not be empty");
    }
    if source.len() > 4096 || source.chars().any(char::is_control) {
        return zb_err("snapshot source is too long or holds control characters");
    }
    if text.len() > SNAPSHOT_TEXT_MAX_BYTES {
        return zb_err(format!(
            "snapshot text is {} bytes, exceeds the {} byte limit",
            text.len(),
            SNAPSHOT_TEXT_MAX_BYTES
        ));
    }
    if html.len() > SNAPSHOT_HTML_MAX_BYTES {
        return zb_err(format!(
            "snapshot html is {} bytes, exceeds the {} byte limit",
            html.len(),
            SNAPSHOT_HTML_MAX_BYTES
        ));
    }
    if login_wall {
        if not_stated || !text.is_empty() || !html.is_empty() {
            return zb_err(
                "a login wall mark carries no text, html or not-stated flag; omit them instead",
            );
        }
    } else if not_stated {
        if !text.is_empty() || !html.is_empty() {
            return zb_err(
                "a checked, not stated snapshot carries no text or html; omit them instead",
            );
        }
    } else if !has_visible_text(&normalize_snapshot_content(text)) {
        return zb_err(
            "snapshot text is empty: the page yielded no visible text (whitespace-only and invisible-only text count as empty); render it with fetch_snapshot and login: true (CLI zb snapshot fetch --login), or check the page and save it as not stated with save_snapshot/--not-stated if it truly states nothing",
        );
    }
    Ok(())
}

fn ensure_subject(store: &Store, subject_kind: SubjectKind, subject: &str) -> Res<()> {
    match subject_kind {
        SubjectKind::Program => {
            let (platform, handle) = split_program_ref(subject)?;
            let path = store.program_file(&platform, &handle)?;
            if !store.record_exists(&path) {
                return zb_err(format!("program not found: {}", name_text_str(subject)));
            }
        }
        SubjectKind::Platform => {
            let path = store.platform_file(subject)?;
            if !store.record_exists(&path) {
                return zb_err(format!("platform not found: {}", name_text_str(subject)));
            }
        }
    }
    Ok(())
}

/// Save one snapshot version. Identical content only refreshes the source and
/// fetch date of the current version; changed content adds a version and
/// drops all but the newest `keep_versions`.
pub fn save_snapshot(store: &Store, save: &SnapshotSave) -> Res<SnapshotOutcome> {
    ensure_subject(store, save.subject_kind, save.subject)?;
    validate_snapshot(
        save.subject_kind,
        save.kind,
        save.name,
        save.source,
        save.text,
        save.html,
        save.not_stated,
        save.login_wall,
    )?;
    if save.keep_versions < 1 {
        return zb_err("snapshots.versions must be at least 1");
    }
    let text = normalize_snapshot_content(save.text);
    let html = normalize_snapshot_content(save.html);
    let sha = snapshot_sha256_with_state(&text, &html, save.not_stated);
    let fetched_at = utc_now();
    let mut conn = store.open_db()?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("snapshots: {}", e))?;
    let latest: Option<(i64, String)> = tx
        .query_row(
            "SELECT version, sha256 FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4 ORDER BY version DESC LIMIT 1",
            rusqlite::params![save.subject_kind.name(), save.subject, save.kind, save.name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("snapshots: {}", e))?;
    if save.login_wall {
        let Some((latest_version, latest_sha)) = latest else {
            return zb_err(format!(
                "snapshot not found for {} {}: kind={} name={} (no saved version to mark as a login wall)",
                save.subject_kind.name(),
                name_text_str(save.subject),
                mask_value_str(save.kind),
                mask_value_str(save.name)
            ));
        };
        tx.execute(
            "UPDATE snapshots SET login_wall = 1 WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4 AND version = ?5",
            rusqlite::params![
                save.subject_kind.name(),
                save.subject,
                save.kind,
                save.name,
                latest_version
            ],
        )
        .map_err(|e| format!("snapshots: {}", e))?;
        let kept: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4",
                rusqlite::params![save.subject_kind.name(), save.subject, save.kind, save.name],
                |row| row.get(0),
            )
            .map_err(|e| format!("snapshots: {}", e))?;
        tx.commit().map_err(|e| format!("snapshots: {}", e))?;
        return Ok(SnapshotOutcome {
            version: latest_version,
            changed: false,
            sha256: latest_sha,
            kept_versions: kept,
        });
    }
    let (version, changed) = match latest {
        None => {
            tx.execute(
                "INSERT INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                rusqlite::params![
                    save.subject_kind.name(),
                    save.subject,
                    save.kind,
                    save.name,
                    save.source,
                    fetched_at,
                    sha,
                    text,
                    html,
                    text.len() as i64,
                    html.len() as i64,
                ],
            )
            .map_err(|e| format!("snapshots: {}", e))?;
            (1i64, true)
        }
        Some((latest_version, latest_sha)) if latest_sha == sha => {
            tx.execute(
                "UPDATE snapshots SET source = ?1, fetched_at = ?2, login_wall = 0 WHERE subject_kind = ?3 AND subject = ?4 AND kind = ?5 AND name = ?6 AND version = ?7",
                rusqlite::params![
                    save.source,
                    fetched_at,
                    save.subject_kind.name(),
                    save.subject,
                    save.kind,
                    save.name,
                    latest_version
                ],
            )
            .map_err(|e| format!("snapshots: {}", e))?;
            (latest_version, false)
        }
        Some((latest_version, _)) => {
            let next = latest_version + 1;
            tx.execute(
                "INSERT INTO snapshots (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    save.subject_kind.name(),
                    save.subject,
                    save.kind,
                    save.name,
                    next,
                    save.source,
                    fetched_at,
                    sha,
                    text,
                    html,
                    text.len() as i64,
                    html.len() as i64,
                ],
            )
            .map_err(|e| format!("snapshots: {}", e))?;
            let cutoff: Option<i64> = tx
                .query_row(
                    "SELECT version FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4 AND login_wall = 0 ORDER BY version DESC LIMIT 1 OFFSET ?5",
                    rusqlite::params![
                        save.subject_kind.name(),
                        save.subject,
                        save.kind,
                        save.name,
                        (save.keep_versions - 1) as i64
                    ],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("snapshots: {}", e))?;
            if let Some(cutoff) = cutoff {
                tx.execute(
                    "DELETE FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4 AND version < ?5",
                    rusqlite::params![save.subject_kind.name(), save.subject, save.kind, save.name, cutoff],
                )
                .map_err(|e| format!("snapshots: {}", e))?;
            }
            (next, true)
        }
    };
    let kept: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4",
            rusqlite::params![save.subject_kind.name(), save.subject, save.kind, save.name],
            |row| row.get(0),
        )
        .map_err(|e| format!("snapshots: {}", e))?;
    tx.commit().map_err(|e| format!("snapshots: {}", e))?;
    Ok(SnapshotOutcome {
        version,
        changed,
        sha256: sha,
        kept_versions: kept,
    })
}

type VersionMeta = (i64, String, String, String, i64, i64, bool, bool);

/// Current metadata for every snapshot of a subject, ordered by kind and name.
pub fn list_snapshots(store: &Store, subject_kind: SubjectKind, subject: &str) -> Res<Vec<Value>> {
    ensure_subject(store, subject_kind, subject)?;
    let conn = store.open_db()?;
    let mut stmt = conn
        .prepare(
            "SELECT kind, name, version, source, fetched_at, sha256, text_bytes, html_bytes, login_wall FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 ORDER BY kind, name, version DESC",
        )
        .map_err(|e| format!("snapshots: {}", e))?;
    let rows = stmt
        .query_map(rusqlite::params![subject_kind.name(), subject], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })
        .map_err(|e| format!("snapshots: {}", e))?;
    let mut grouped: Vec<(String, String, Vec<VersionMeta>)> = vec![];
    for row in rows {
        let (kind, name, version, source, fetched_at, sha256, text_bytes, html_bytes, login_wall) =
            row.map_err(|e| format!("snapshots: {}", e))?;
        let entry = (
            version,
            source,
            fetched_at,
            sha256,
            text_bytes,
            html_bytes,
            text_bytes == 0 && html_bytes == 0 && login_wall == 0,
            login_wall != 0,
        );
        match grouped
            .iter_mut()
            .find(|(k, n, _)| *k == kind && *n == name)
        {
            Some((_, _, versions)) => versions.push(entry),
            None => grouped.push((kind, name, vec![entry])),
        }
    }
    let mut out = vec![];
    for (kind, name, mut versions) in grouped {
        versions.sort_by_key(|a| std::cmp::Reverse(a.0));
        let Some((
            version,
            source,
            fetched_at,
            sha256,
            text_bytes,
            html_bytes,
            not_stated,
            login_wall,
        )) = versions.first().cloned()
        else {
            continue;
        };
        let mut numbers: Vec<i64> = versions.iter().map(|v| v.0).collect();
        numbers.sort_unstable();
        out.push(json!({
            "kind": kind,
            "name": name,
            "version": version,
            "versions": numbers,
            "source": source,
            "fetched_at": fetched_at,
            "sha256": sha256,
            "text_bytes": text_bytes,
            "html_bytes": html_bytes,
            "not_stated": not_stated,
            "login_wall": login_wall,
        }));
    }
    let order = |kind: &str| {
        subject_kind
            .kinds()
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(usize::MAX)
    };
    out.sort_by(|a, b| {
        let ka = a["kind"].as_str().unwrap_or("");
        let kb = b["kind"].as_str().unwrap_or("");
        let na = a["name"].as_str().unwrap_or("");
        let nb = b["name"].as_str().unwrap_or("");
        (order(ka), ka, na).cmp(&(order(kb), kb, nb))
    });
    Ok(out)
}

pub fn read_snapshot(
    store: &Store,
    subject_kind: SubjectKind,
    subject: &str,
    kind: &str,
    name: &str,
    version: Option<i64>,
    form: SnapshotForm,
) -> Res<String> {
    ensure_subject(store, subject_kind, subject)?;
    if !subject_kind.kinds().contains(&kind) {
        return zb_err(format!(
            "invalid snapshot kind for {}: '{}' (allowed: {})",
            subject_kind.name(),
            mask_value_str(kind),
            subject_kind.kinds().join(", ")
        ));
    }
    check_component("snapshot name", name)?;
    let conn = store.open_db()?;
    let value: Option<String> = match version {
        Some(v) => conn
            .query_row(
                "SELECT CASE WHEN ?5 = 'html' THEN html ELSE text END FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4 AND version = ?6",
                rusqlite::params![
                    subject_kind.name(),
                    subject,
                    kind,
                    name,
                    form_name(form),
                    v
                ],
                |row| row.get(0),
            )
            .optional(),
        None => conn
            .query_row(
                "SELECT CASE WHEN ?5 = 'html' THEN html ELSE text END FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4 ORDER BY version DESC LIMIT 1",
                rusqlite::params![
                    subject_kind.name(),
                    subject,
                    kind,
                    name,
                    form_name(form)
                ],
                |row| row.get(0),
            )
            .optional(),
    }
    .map_err(|e| format!("snapshots: {}", e))?;
    match value {
        Some(text) => Ok(text),
        None => {
            let which = match version {
                Some(v) => format!("version {}", v),
                None => "any version".to_string(),
            };
            zb_err(format!(
                "snapshot not found for {} {}: kind={} name={} ({})",
                subject_kind.name(),
                name_text_str(subject),
                mask_value_str(kind),
                mask_value_str(name),
                which
            ))
        }
    }
}

fn form_name(form: SnapshotForm) -> &'static str {
    match form {
        SnapshotForm::Text => "text",
        SnapshotForm::Html => "html",
    }
}

/// Programs missing a required program snapshot or platform rule, with the
/// exact kinds missing. Platforms with a missing record report that problem.
pub fn snapshot_gaps(store: &Store) -> Res<Vec<Value>> {
    let mut out = vec![];
    for (_, record) in store.records_of("program")? {
        let platform = get_str_or_empty(&record, "platform");
        let handle = get_str_or_empty(&record, "handle");
        let reference = format!("{}/{}", platform, handle);
        let missing_program =
            missing_required_snapshots(store, SubjectKind::Program, &reference)?;
        let (platform_found, missing_platform, platform_problem) =
            platform_gap(store, &platform)?;
        if missing_program.is_empty() && platform_found && missing_platform.is_empty() {
            continue;
        }
        out.push(json!({
            "program": reference,
            "missing_program_snapshots": missing_program,
            "platform": platform,
            "platform_found": platform_found,
            "missing_platform_rules": missing_platform,
            "platform_problem": platform_problem.map(Value::String).unwrap_or(Value::Null),
        }));
    }
    out.sort_by(|a, b| {
        a["program"]
            .as_str()
            .unwrap_or("")
            .cmp(b["program"].as_str().unwrap_or(""))
    });
    Ok(out)
}

/// Whether a program's platform record exists and which required platform
/// snapshot kinds it lacks.
pub fn platform_gap(
    store: &Store,
    platform: &str,
) -> Res<(bool, Vec<&'static str>, Option<String>)> {
    if platform.trim().is_empty() {
        return Ok((
            false,
            vec![],
            Some("program has no platform".to_string()),
        ));
    }
    let exists = store
        .platform_file(platform)
        .map(|path| store.record_exists(&path))
        .unwrap_or(false);
    if !exists {
        return Ok((false, vec![], Some("platform record not found".to_string())));
    }
    let missing = missing_required_snapshots(store, SubjectKind::Platform, platform)?;
    Ok((true, missing, None))
}

/// Required snapshot kinds whose latest saved version for every name has no
/// visible text and is not a checked not-stated marker.
pub fn missing_required_snapshots(
    store: &Store,
    subject_kind: SubjectKind,
    subject: &str,
) -> Res<Vec<&'static str>> {
    let conn = store.open_db()?;
    let mut stmt = conn
        .prepare(
            "SELECT kind, name, text, html, login_wall FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 ORDER BY kind, name, version DESC",
        )
        .map_err(|e| format!("snapshots: {}", e))?;
    let rows = stmt
        .query_map(rusqlite::params![subject_kind.name(), subject], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .map_err(|e| format!("snapshots: {}", e))?;
    let mut seen: Vec<(String, String)> = vec![];
    let mut have: Vec<String> = vec![];
    for row in rows {
        let (kind, name, text, html, login_wall) = row.map_err(|e| format!("snapshots: {}", e))?;
        if login_wall != 0 {
            continue;
        }
        if seen.iter().any(|(k, n)| *k == kind && *n == name) {
            continue;
        }
        seen.push((kind.clone(), name));
        let has_text = has_visible_text(&text);
        let checked_not_stated = text.is_empty() && html.is_empty();
        if (has_text || checked_not_stated) && !have.contains(&kind) {
            have.push(kind);
        }
    }
    Ok(subject_kind
        .required()
        .iter()
        .copied()
        .filter(|kind| !have.iter().any(|h| h == kind))
        .collect())
}

/// Folders a browser may write a snapshot capture file into: the workspace
/// `.scratch`, the configured workspace `.scratch`, and the cache `work` folder.
pub fn snapshot_payload_roots(store_root: Option<&Path>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![cache_root().join("work")];
    if let Some(ws) = enclosing_workspace() {
        roots.push(ws.join(".scratch"));
    }
    if let Some(root) = store_root {
        let config_path = root.join("config.json");
        if let Ok(text) = std::fs::read_to_string(&config_path) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                if let Some(ws) = get_str(&value, "workspace")
                    .map(|w| w.trim().to_string())
                    .filter(|w| !w.is_empty())
                {
                    roots.push(expanduser_str(&ws).join(".scratch"));
                }
            }
        }
    }
    let mut unique = vec![];
    for root in roots {
        if !unique.contains(&root) {
            unique.push(root);
        }
    }
    unique
}

/// Read a snapshot capture file (`{text, html}`) named by a client, confined
/// to the allowed payload roots. The caller guarantees `roots` are trusted.
pub fn read_snapshot_payload_file(given: &str, roots: &[PathBuf]) -> Res<SnapshotPayload> {
    if given.is_empty() {
        return zb_err("snapshot capture file must not be empty");
    }
    if given.chars().any(char::is_control) {
        return zb_err("snapshot capture file must not hold control characters");
    }
    let given_path = expanduser_str(given);
    let candidate = if given_path.is_absolute() {
        given_path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(given_path)
    };
    let canonical = match std::fs::canonicalize(&candidate) {
        Ok(path) => path,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(format!(
                "snapshot capture file not found: {}",
                path_text_str(given)
            ))
        }
        Err(e) => {
            return zb_err(format!(
                "snapshot capture file {}: {}",
                path_text_str(given),
                os_error_text(&e)
            ))
        }
    };
    let mut chosen: Option<(PathBuf, PathBuf)> = None;
    for root in roots {
        let Ok(root_canon) = std::fs::canonicalize(root) else {
            continue;
        };
        if !root_canon.is_dir() {
            continue;
        }
        if let Ok(inner) = canonical.strip_prefix(&root_canon) {
            if !inner.as_os_str().is_empty() {
                chosen = Some((root_canon, inner.to_path_buf()));
                break;
            }
        }
    }
    let Some((root_canon, inner)) = chosen else {
        return zb_err(format!(
            "snapshot capture file {} is outside the allowed workspace and cache work folders",
            path_text_str(given)
        ));
    };
    let inner_text = inner
        .to_str()
        .ok_or_else(|| "snapshot capture file path is not UTF-8".to_string())?;
    let segments = check_file_path(inner_text)
        .map_err(|why| format!("snapshot capture file path refused: {}", why))?;
    let meta = std::fs::metadata(&canonical).map_err(|e| {
        format!(
            "snapshot capture file {}: {}",
            path_text_str(given),
            os_error_text(&e)
        )
    })?;
    if !meta.is_file() {
        return zb_err(format!(
            "snapshot capture file {} is not a regular file",
            path_text_str(given)
        ));
    }
    if meta.len() > SNAPSHOT_PAYLOAD_FILE_MAX_BYTES as u64 {
        return zb_err(format!(
            "snapshot capture file is {} bytes, exceeds the {} byte limit",
            meta.len(),
            SNAPSHOT_PAYLOAD_FILE_MAX_BYTES
        ));
    }
    let file = Dir::open(&root_canon)
        .and_then(|dir| dir.open_rel(&segments))
        .map_err(|e| {
            format!(
                "snapshot capture file {}: {}",
                path_text_str(given),
                os_error_text(&e)
            )
        })?;
    let mut data = Vec::new();
    file.take(SNAPSHOT_PAYLOAD_FILE_MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| {
            format!(
                "snapshot capture file {}: {}",
                path_text_str(given),
                os_error_text(&e)
            )
        })?;
    if data.len() > SNAPSHOT_PAYLOAD_FILE_MAX_BYTES {
        return zb_err(format!(
            "snapshot capture file exceeds the {} byte limit",
            SNAPSHOT_PAYLOAD_FILE_MAX_BYTES
        ));
    }
    let text = String::from_utf8(data)
        .map_err(|_| "snapshot capture file is not valid UTF-8".to_string())?;
    parse_snapshot_payload(&text).map_err(|e| {
        format!(
            "snapshot capture file {}: {}",
            path_text_str(given),
            e
        )
    })
}

/// Parse `{text, html}` capture JSON.
pub fn parse_snapshot_payload(text: &str) -> Res<SnapshotPayload> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("capture payload is not JSON: {}", e))?;
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| "capture payload needs a text string".to_string())?
        .to_string();
    let html = value
        .get("html")
        .and_then(Value::as_str)
        .ok_or_else(|| "capture payload needs an html string".to_string())?
        .to_string();
    Ok(SnapshotPayload { text, html })
}

const B64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard padded base64.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decode standard padded base64.
pub fn base64_decode(text: &str) -> Res<Vec<u8>> {
    let bytes: Vec<u8> = text
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() {
        return Ok(vec![]);
    }
    if bytes.len() % 4 != 0 {
        return zb_err("invalid base64 length in snapshot payload");
    }
    let value = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (index, chunk) in bytes.chunks(4).enumerate() {
        let last = index + 1 == bytes.len() / 4;
        let pad = chunk
            .iter()
            .rev()
            .take_while(|b| **b == b'=')
            .count();
        if pad > 2 || (pad > 0 && !last) {
            return zb_err("invalid base64 padding in snapshot payload");
        }
        let body = &chunk[..4 - pad];
        let mut quadruple = 0u32;
        for (i, b) in body.iter().enumerate() {
            let Some(v) = value(*b) else {
                return zb_err("invalid base64 character in snapshot payload");
            };
            quadruple |= (v as u32) << (18 - 6 * i);
        }
        out.push(((quadruple >> 16) & 0xff) as u8);
        if body.len() > 2 {
            out.push(((quadruple >> 8) & 0xff) as u8);
        }
        if body.len() > 3 {
            out.push((quadruple & 0xff) as u8);
        }
    }
    Ok(out)
}
