//! Full page snapshots of a program and its platform, versioned.

use rusqlite::OptionalExtension;
use serde_json::json;
use serde_json::Value;

use crate::store::*;
use crate::util::*;

/// One text or HTML field of a snapshot, in bytes.
pub const SNAPSHOT_TEXT_MAX_BYTES: usize = 1024 * 1024;
pub const SNAPSHOT_HTML_MAX_BYTES: usize = 1024 * 1024;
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
pub const PLATFORM_SNAPSHOT_KINDS: &[&str] =
    &["code_of_conduct", "disclosure", "severity", "excluded"];
pub const PLATFORM_REQUIRED_SNAPSHOTS: &[&str] =
    &["code_of_conduct", "disclosure", "severity", "excluded"];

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
    pub keep_versions: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotOutcome {
    pub version: i64,
    pub changed: bool,
    pub sha256: String,
    pub kept_versions: i64,
}

/// Strip a UTF-8 BOM and fold CRLF/CR to LF, as the policy snapshot does.
pub fn normalize_snapshot_content(text: &str) -> String {
    let stripped = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    stripped.replace("\r\n", "\n").replace('\r', "\n")
}

/// The hash of one snapshot's text and HTML bodies.
pub fn snapshot_sha256(text: &str, html: &str) -> String {
    let normalized_text = normalize_snapshot_content(text);
    let normalized_html = normalize_snapshot_content(html);
    let mut mixed = Vec::with_capacity(normalized_text.len() + normalized_html.len() + 1);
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
    if text.is_empty() && html.is_empty() {
        return zb_err("snapshot text and html are both empty");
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
    )?;
    if save.keep_versions < 1 {
        return zb_err("snapshots.versions must be at least 1");
    }
    let text = normalize_snapshot_content(save.text);
    let html = normalize_snapshot_content(save.html);
    let sha = snapshot_sha256(&text, &html);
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
                    html.len() as i64
                ],
            )
            .map_err(|e| format!("snapshots: {}", e))?;
            (1i64, true)
        }
        Some((latest_version, latest_sha)) if latest_sha == sha => {
            tx.execute(
                "UPDATE snapshots SET source = ?1, fetched_at = ?2 WHERE subject_kind = ?3 AND subject = ?4 AND kind = ?5 AND name = ?6 AND version = ?7",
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
                    html.len() as i64
                ],
            )
            .map_err(|e| format!("snapshots: {}", e))?;
            let cutoff = next - save.keep_versions as i64;
            tx.execute(
                "DELETE FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 AND kind = ?3 AND name = ?4 AND version <= ?5",
                rusqlite::params![save.subject_kind.name(), save.subject, save.kind, save.name, cutoff],
            )
            .map_err(|e| format!("snapshots: {}", e))?;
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

type VersionMeta = (i64, String, String, String, i64, i64);

/// Current metadata for every snapshot of a subject, ordered by kind and name.
pub fn list_snapshots(store: &Store, subject_kind: SubjectKind, subject: &str) -> Res<Vec<Value>> {
    ensure_subject(store, subject_kind, subject)?;
    let conn = store.open_db()?;
    let mut stmt = conn
        .prepare(
            "SELECT kind, name, version, source, fetched_at, sha256, text_bytes, html_bytes FROM snapshots WHERE subject_kind = ?1 AND subject = ?2 ORDER BY kind, name, version DESC",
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
            ))
        })
        .map_err(|e| format!("snapshots: {}", e))?;
    let mut grouped: Vec<(String, String, Vec<VersionMeta>)> = vec![];
    for row in rows {
        let (kind, name, version, source, fetched_at, sha256, text_bytes, html_bytes) =
            row.map_err(|e| format!("snapshots: {}", e))?;
        let entry = (version, source, fetched_at, sha256, text_bytes, html_bytes);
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
        let Some((version, source, fetched_at, sha256, text_bytes, html_bytes)) =
            versions.first().cloned()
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

pub fn has_any_snapshot(store: &Store, subject_kind: SubjectKind, subject: &str) -> Res<bool> {
    let conn = store.open_db()?;
    let found: i64 = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM snapshots WHERE subject_kind = ?1 AND subject = ?2)",
            rusqlite::params![subject_kind.name(), subject],
            |row| row.get(0),
        )
        .map_err(|e| format!("snapshots: {}", e))?;
    Ok(found != 0)
}

/// Required snapshot kinds that have no saved version.
pub fn missing_required_snapshots(
    store: &Store,
    subject_kind: SubjectKind,
    subject: &str,
) -> Res<Vec<&'static str>> {
    let conn = store.open_db()?;
    let mut stmt = conn
        .prepare("SELECT DISTINCT kind FROM snapshots WHERE subject_kind = ?1 AND subject = ?2")
        .map_err(|e| format!("snapshots: {}", e))?;
    let rows = stmt
        .query_map(rusqlite::params![subject_kind.name(), subject], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| format!("snapshots: {}", e))?;
    let mut have: Vec<String> = vec![];
    for row in rows {
        have.push(row.map_err(|e| format!("snapshots: {}", e))?);
    }
    Ok(subject_kind
        .required()
        .iter()
        .copied()
        .filter(|kind| !have.iter().any(|h| h == kind))
        .collect())
}
