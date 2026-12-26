//! The web review page's routes for one finding: its files, saving one, its
//! verdicts and its check results. The caller has already checked the web
//! session, and on a save the `Origin` header.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::io::{self};
use std::net::TcpStream;
use std::os::unix::fs::MetadataExt;
use std::path::Component;
use std::path::Path;
use std::sync::Condvar;
use std::sync::Mutex;

use serde_json::json;
use serde_json::Value;
use zb_core::confined::open_inside;
use zb_core::confined::Dir;
use zb_core::evidence::EvidenceZipFingerprint;
use zb_core::evidence::EvidenceZipStamp;
use zb_core::evidence::PackageError;
use zb_core::files::*;
use zb_core::git::Repo;
use zb_core::history::commit_file;
use zb_core::history::git_ignored;
use zb_core::history::uncommitted_file;
use zb_core::history::Track;
use zb_core::record_files::require_own_git_dir;
use zb_core::record_files::FileError;
use zb_core::record_files::RecordFiles;
use zb_core::record_files::GIT_DIR_NOT_OWN;
use zb_core::util::os_error_text;
use zb_core::util::percent_encode_path;
use zb_core::util::sha256_hex;
use zb_core::util::sha256_reader_hex;
use zb_core::util::Res;

use crate::files::file_error;
use crate::files::precondition;
use crate::files::Reader;
use crate::httpd;
use crate::store::Store;
use crate::web::err_response;
use crate::web::finding_data;
use crate::web::WebState;
use crate::webauth::Account;
use crate::webauth::AuthDb;
use crate::webauth::Role;

/// The largest file shown and edited as text.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;

/// How many findings keep a cached evidence-zip stale answer.
const EVIDENCE_ZIP_CACHE_MAX: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ZipCacheKey {
    reference: String,
    fingerprint: EvidenceZipFingerprint,
}

struct CachedZip {
    fingerprint: EvidenceZipFingerprint,
    stale: bool,
}

struct ZipCacheState {
    entries: HashMap<String, CachedZip>,
    order: VecDeque<String>,
    busy: Option<ZipCacheKey>,
    waiting: usize,
    epoch: u64,
    last: Option<(ZipCacheKey, Option<bool>)>,
}

/// The server's per-finding cache for the evidence-zip stale answer. The
/// stat-only stamp decides when the answer may be reused; one full compare
/// runs at a time, and a recent change is never cached.
pub(crate) struct EvidenceZipCache {
    state: Mutex<ZipCacheState>,
    wake: Condvar,
}

impl EvidenceZipCache {
    pub(crate) fn new() -> EvidenceZipCache {
        EvidenceZipCache {
            state: Mutex::new(ZipCacheState {
                entries: HashMap::new(),
                order: VecDeque::new(),
                busy: None,
                waiting: 0,
                epoch: 0,
                last: None,
            }),
            wake: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ZipCacheState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn lookup(
        state: &ZipCacheState,
        reference: &str,
        fingerprint: &EvidenceZipFingerprint,
    ) -> Option<bool> {
        state
            .entries
            .get(reference)
            .filter(|entry| &entry.fingerprint == fingerprint)
            .map(|entry| entry.stale)
    }

    fn remove_entry(state: &mut ZipCacheState, reference: &str) {
        if state.entries.remove(reference).is_some() {
            state.order.retain(|key| key != reference);
        }
    }

    fn remember(
        state: &mut ZipCacheState,
        reference: &str,
        fingerprint: EvidenceZipFingerprint,
        stale: bool,
    ) {
        if let Some(entry) = state.entries.get_mut(reference) {
            entry.fingerprint = fingerprint;
            entry.stale = stale;
            return;
        }
        while state.entries.len() >= EVIDENCE_ZIP_CACHE_MAX {
            let Some(oldest) = state.order.pop_front() else {
                break;
            };
            state.entries.remove(&oldest);
        }
        state.order.push_back(reference.to_string());
        state
            .entries
            .insert(reference.to_string(), CachedZip { fingerprint, stale });
    }

    pub(crate) fn status(&self, reference: &str, dir: &Path) -> Option<(String, bool)> {
        self.status_with(
            reference,
            dir,
            zb_core::evidence::evidence_zip_stamp,
            |path| zb_core::evidence::evidence_zip_status(path).map(|status| status.stale),
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn status_with<F, G>(
        &self,
        reference: &str,
        dir: &Path,
        stamp: F,
        compare: G,
    ) -> Option<(String, bool)>
    where
        F: Fn(&Path) -> Option<EvidenceZipStamp>,
        G: Fn(&Path) -> Option<bool>,
    {
        let arrived_epoch = self.lock().epoch;
        let stamp_before = stamp(dir)?;
        let key = ZipCacheKey {
            reference: reference.to_string(),
            fingerprint: stamp_before.fingerprint.clone(),
        };
        let cacheable = stamp_before.cacheable;
        let mut state = self.lock();
        if cacheable {
            if let Some(stale) = Self::lookup(&state, reference, &stamp_before.fingerprint) {
                return Some((stamp_before.path, stale));
            }
        } else {
            Self::remove_entry(&mut state, reference);
        }
        loop {
            if let Some((last_key, last_result)) = &state.last {
                if state.epoch > arrived_epoch && last_key == &key {
                    return (*last_result).map(|stale| (stamp_before.path.clone(), stale));
                }
            }
            if state.busy.is_none() {
                state.busy = Some(key.clone());
                break;
            }
            state.waiting += 1;
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
            state.waiting -= 1;
        }
        drop(state);
        let computed = compare(dir);
        let stamp_after = if cacheable && computed.is_some() {
            stamp(dir)
        } else {
            None
        };
        let mut state = self.lock();
        state.busy = None;
        state.epoch += 1;
        state.last = Some((key.clone(), computed));
        if cacheable {
            match (computed, stamp_after) {
                (Some(stale), Some(after))
                    if after.cacheable && after.fingerprint == stamp_before.fingerprint =>
                {
                    Self::remember(
                        &mut state,
                        reference,
                        stamp_before.fingerprint.clone(),
                        stale,
                    );
                }
                _ => Self::remove_entry(&mut state, reference),
            }
        }
        self.wake.notify_all();
        drop(state);
        computed.map(|stale| (stamp_before.path, stale))
    }
}

/// What one caller may do with the files of one finding. Every route here asks
/// this, so that accounts and roles (#375) need no other place.
struct FindingAccess<'a> {
    reference: String,
    /// The finding's folder; `None` while the server has none.
    record: Option<RecordFiles<'a>>,
    /// The finding record from the database, for checks that read it.
    data: Value,
    /// The account that asked.
    account: Account,
}

/// The finding is looked up in the database the other web routes read, so that
/// a server on a snapshot never needs the live one.
fn finding_access<'a>(
    st: &WebState,
    store: &'a Store,
    auth: &AuthDb,
    account: &Account,
    reference: &str,
) -> Result<FindingAccess<'a>, httpd::Response> {
    let unknown = || err_response(404, "finding not found");
    let parts: Vec<&str> = reference.split('/').collect();
    let [platform, handle, slug] = parts[..] else {
        return Err(unknown());
    };
    if !auth.may_see(account, reference) {
        return Err(unknown());
    }
    let raw =
        finding_data(st, platform, handle, slug).map_err(|e| err_response(e.status, e.msg))?;
    let data = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let path = store
        .finding_dir(platform, handle, slug)
        .map_err(|_| unknown())?;
    let absent = std::fs::metadata(&path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    let record = if absent {
        None
    } else {
        let found = RecordFiles::resolve_with(store, RecordKind::Finding, |_| Ok(path));
        Some(found.map_err(|e| {
            if let FileError::NotFound(why) = &e {
                eprintln!("zb serve: cannot read a finding folder: {why}");
                return err_response(500, "cannot read the finding folder");
            }
            file_error(e)
        })?)
    };
    Ok(FindingAccess {
        reference: reference.to_string(),
        record,
        data,
        account: account.clone(),
    })
}

/// Whether a folder below `dir` holds a repository of its own.
fn nested_repo(dir: &Path, segments: &[&str]) -> bool {
    let Some((_, folders)) = segments.split_last() else {
        return false;
    };
    (1..=folders.len()).any(|end| {
        dir.join(folders[..end].join("/"))
            .join(".git")
            .symlink_metadata()
            .is_ok()
    })
}

/// Everything but dot names, build folders and repositories cloned into the
/// finding. `.scratch` is the one dot folder shown.
fn may_read(dir: &Path, segments: &[&str]) -> bool {
    may_show_path(segments) && !nested_repo(dir, segments)
}

/// Whether a save may make this file: the next brief of the user's comments on
/// the video. Nothing else is new from the page, and a brief that is there
/// stays read only.
fn may_create(account: &Account, path: &str) -> bool {
    account.role == Role::Admin && zb_core::review::brief_round(path).is_some()
}

/// Logs, zips and checksums of the finding, whatever their extension's case.
fn view_only(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".log", ".zip", ".sha256"]
        .iter()
        .any(|end| lower.ends_with(end))
}

fn is_top_level_text_path(path: &str) -> bool {
    !path.contains('/') && !path.starts_with('.')
}

/// Top-level text files, and none that zb generates or that is only logged or
/// packaged. The rule does not depend on attachment links or history.track.
fn may_write_top(path: &str, kind: &str) -> bool {
    kind == "text"
        && is_top_level_text_path(path)
        && !view_only(path)
        && !zb_core::review::protected_path(path)
}

/// Whether a direct `attachments/` link leads to `path`, which is text the page
/// may replace: not a log, zip, checksum, view, verdict, brief or hidden path.
fn attachment_target_allowed(path: &str, kind: &str, direct: &BTreeSet<String>) -> bool {
    kind == "text"
        && direct.contains(path)
        && !is_attachment(path)
        && check_file_path(path)
            .ok()
            .is_some_and(|segments| may_show_path(&segments))
        && !view_only(path)
        && !zb_core::review::protected_path(path)
}

/// Whether a protected view, verdict or brief folder or file has another name
/// inside the finding, such as a linked `.scratch/stages` folder.
fn protected_by_alias(dir: &Path, path: &str) -> bool {
    let Ok(base) = std::fs::canonicalize(dir) else {
        return false;
    };
    for folder in zb_core::review::protected_dirs() {
        let Ok(real) = std::fs::canonicalize(dir.join(folder)) else {
            continue;
        };
        let Ok(rel) = real.strip_prefix(&base) else {
            continue;
        };
        if let Some(prefix) = rel.to_str().filter(|prefix| !prefix.is_empty()) {
            if path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
            {
                return true;
            }
        }
    }
    let Ok(target) = std::fs::canonicalize(dir.join(path)) else {
        return false;
    };
    zb_core::review::protected_files()
        .iter()
        .any(|file| std::fs::canonicalize(dir.join(file)).is_ok_and(|real| real == target))
}

/// Non-top-level attachment targets also need a direct link, folders without a
/// nested repository, documents tracking and not to be ignored.
fn may_write_attached(dir: &Path, path: &str, kind: &str, direct: &BTreeSet<String>) -> bool {
    attachment_target_allowed(path, kind, direct)
        && check_file_path(path)
            .ok()
            .is_some_and(|segments| !nested_repo(dir, &segments))
}

/// A reviewer may change only the two finding documents, never a script or
/// another text file.
fn may_write_reviewer(path: &str, kind: &str) -> bool {
    kind == "text" && matches!(path, "FORM.md" | "NOTES.md")
}

/// Whether the page may replace `path`: a top-level text file, or a
/// non-top-level attachment target while the history keeps documents.
fn may_write(
    account: &Account,
    dir: &Path,
    path: &str,
    kind: &str,
    targets: &Targets,
    documents: bool,
) -> bool {
    if account.role == Role::Reviewer {
        return may_write_reviewer(path, kind);
    }
    if is_top_level_text_path(path) {
        return may_write_top(path, kind);
    }
    may_write_attached(dir, path, kind, &targets.direct)
        && !protected_by_alias(dir, path)
        && documents
        && !git_ignored(dir, path)
}

/// Whether edits to attached targets are kept: only with
/// `history.track=documents` and a finding repository of its own.
fn attachment_history(store: &Store, dir: &Path) -> bool {
    Track::of_store(store).is_ok_and(|track| track == Track::Documents)
        && std::fs::symlink_metadata(dir.join(".git")).is_ok_and(|meta| meta.is_dir())
}

/// Where the attachment link at `path` leads, relative to the finding folder,
/// when that is a file the page may show.
fn link_target(dir: &Path, path: &str) -> Option<String> {
    let (target, _) = open_inside(dir, path).ok()?;
    let target = target.strip_prefix(dir).ok()?.to_str()?;
    let segments = check_file_path(target).ok()?;
    may_read(dir, &segments).then(|| target.to_string())
}

fn is_attachment(path: &str) -> bool {
    path.starts_with("attachments/")
}

/// Where the finding's attachment links lead, and which of those lead there
/// directly, with no link on the way.
#[derive(Default)]
struct Targets {
    all: BTreeSet<String>,
    direct: BTreeSet<String>,
}

impl Targets {
    fn add(&mut self, dir: &Path, link_path: &str, target: String) {
        if link_is_direct(dir, link_path, &target) {
            self.direct.insert(target.clone());
        }
        self.all.insert(target);
    }
}

/// Whether the symlink at `link_path` names `target` itself, with no other
/// link on the way: each component is opened from a folder handle without
/// following links, and the path must name the file that `open_inside`
/// resolved to.
fn link_is_direct(dir: &Path, link_path: &str, target: &str) -> bool {
    let Ok(raw) = std::fs::read_link(dir.join(link_path)) else {
        return false;
    };
    // The links `finding attach` makes are relative; an absolute target is
    // never a direct attachment target.
    if raw.is_absolute() {
        return false;
    }
    let Some(raw_text) = raw.to_str() else {
        return false;
    };
    if raw_text.ends_with('/') {
        return false;
    }
    let Ok(root) = Dir::open(dir) else {
        return false;
    };
    let mut stack: Vec<Dir> = vec![root];
    let mut names: Vec<String> = Vec::new();
    let parent = Path::new(link_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    for part in parent.components() {
        match part {
            Component::Normal(name) => {
                let Some(name) = name.to_str() else {
                    return false;
                };
                let Some(top) = stack.last() else {
                    return false;
                };
                let Ok(child) = top.child(name) else {
                    return false;
                };
                stack.push(child);
                names.push(name.to_string());
            }
            Component::CurDir => {}
            _ => return false,
        }
    }
    let parts: Vec<Component> = Path::new(raw_text).components().collect();
    match parts.last() {
        Some(Component::Normal(_)) => {}
        _ => return false,
    }
    for (index, part) in parts.iter().enumerate() {
        let is_last = index + 1 == parts.len();
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if stack.len() < 2 {
                    return false;
                }
                stack.pop();
                names.pop();
            }
            Component::Normal(name) => {
                let Some(name) = name.to_str() else {
                    return false;
                };
                let Some(top) = stack.last() else {
                    return false;
                };
                if is_last {
                    if top.file(name).is_err() {
                        return false;
                    }
                    names.push(name.to_string());
                } else {
                    let Ok(child) = top.child(name) else {
                        return false;
                    };
                    stack.push(child);
                    names.push(name.to_string());
                }
            }
            _ => return false,
        }
    }
    names.join("/") == target
}

fn media_type(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        _ => return None,
    })
}

/// `text`, `image`, `video` or `other`. Leaves the file at its start.
fn kind_of(path: &str, file: &mut File, size: u64) -> io::Result<&'static str> {
    if let Some(media) = media_type(path) {
        return Ok(if media.starts_with("image/") {
            "image"
        } else {
            "video"
        });
    }
    if size > MAX_TEXT_BYTES {
        return Ok("other");
    }
    let mut content = Vec::new();
    file.take(MAX_TEXT_BYTES + 1).read_to_end(&mut content)?;
    file.rewind()?;
    let text = !content.contains(&0) && std::str::from_utf8(&content).is_ok();
    Ok(if text { "text" } else { "other" })
}

fn entry(path: &str, size: u64, kind: &str, target: Option<&str>, outside: bool) -> Value {
    json!({"path": path, "size": size, "kind": kind, "write": false,
           "target": target, "outside": outside})
}

fn listing(
    store: &Store,
    record: &RecordFiles,
    dir: &Path,
    account: &Account,
) -> Result<Vec<Value>, FileError> {
    let read = |segments: &[&str]| may_read(dir, segments);
    let mut entries = vec![];
    let mut targets = Targets::default();
    for path in record.paths(&read)? {
        let target = if is_attachment(&path) {
            // Anything else in that folder was not made by `finding attach`.
            if !dir.join(&path).is_symlink() {
                continue;
            }
            let Some(target) = link_target(dir, &path) else {
                entries.push(entry(&path, 0, "other", None, true));
                continue;
            };
            targets.add(dir, &path, target.clone());
            Some(target)
        } else {
            None
        };
        let shown = target.as_deref().unwrap_or(&path);
        let mut file = match record.open_unhashed(shown, &read) {
            Ok(file) => file,
            // A link, not to be followed, or gone.
            Err(FileError::Refused(_) | FileError::NotFound(_)) => continue,
            Err(e) => return Err(e),
        };
        let size = file.metadata()?.len();
        let kind = kind_of(shown, &mut file, size)?;
        entries.push(entry(&path, size, kind, target.as_deref(), false));
    }
    let documents = attachment_history(store, dir);
    for value in &mut entries {
        let writable = value["target"].is_null()
            && value["kind"].as_str().is_some_and(|kind| {
                may_write(
                    account,
                    dir,
                    value["path"].as_str().unwrap_or(""),
                    kind,
                    &targets,
                    documents,
                )
            });
        value["write"] = Value::Bool(writable);
    }
    Ok(entries)
}

/// `GET /api/files/finding/<platform>/<handle>/<slug>[?path=<rel>]`, and
/// `PUT` with a `path`.
pub(crate) fn files(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    st: &WebState,
    auth: &AuthDb,
    account: &Account,
) {
    if let Err(response) = respond(stream, reader, request, st, auth, account) {
        crate::files::refuse(stream, reader, request, response);
    }
}

fn respond(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    st: &WebState,
    auth: &AuthDb,
    account: &Account,
) -> Result<(), httpd::Response> {
    let target = request.target.strip_prefix("/api").unwrap_or_default();
    let route = FileRoute::parse(target).map_err(|reason| err_response(400, reason))?;
    if route.kind != RecordKind::Finding {
        return Err(err_response(404, "not found"));
    }
    let store = Store::new(st.root.clone());
    let access = finding_access(st, &store, auth, account, &route.reference)?;
    if request.method == "PUT" {
        let Some(path) = route.path else {
            return Err(err_response(400, "a save needs `path`"));
        };
        let Some(record) = &access.record else {
            return Err(err_response(404, "file not found"));
        };
        return save(
            stream,
            reader,
            request,
            &store,
            record,
            record.dir(),
            &access,
            &path,
        );
    }
    match (access.record, route.path) {
        (record, None) => {
            let reference = access.reference.clone();
            let (entries, evidence_zip) = match record {
                Some(record) => {
                    let entries = listing(&store, &record, record.dir(), &access.account)
                        .map_err(file_error)?;
                    let evidence_zip = st
                        .evidence_zip_cache
                        .status(&reference, record.dir())
                        .map(|(path, stale)| json!({"path": path, "stale": stale}))
                        .unwrap_or(Value::Null);
                    (entries, evidence_zip)
                }
                None => (vec![], Value::Null),
            };
            let body = json!({"files": entries, "evidence_zip": evidence_zip});
            let response = httpd::Response::json(200, &body);
            let _ = httpd::write_response(stream, &response);
            Ok(())
        }
        (None, Some(_)) => Err(err_response(404, "file not found")),
        (Some(record), Some(path)) => download(stream, request, &record, record.dir(), &path),
    }
}

fn download(
    stream: &mut TcpStream,
    request: &httpd::Request,
    record: &RecordFiles,
    dir: &Path,
    path: &str,
) -> Result<(), httpd::Response> {
    let segments = check_file_path(path).map_err(|reason| err_response(400, reason))?;
    let refused = || err_response(403, "not a file of this finding that can be read");
    if !may_read(dir, &segments) {
        return Err(refused());
    }
    let shown = if is_attachment(path) {
        if !dir.join(path).is_symlink() {
            return Err(refused());
        }
        link_target(dir, path).ok_or_else(refused)?
    } else {
        path.to_string()
    };
    let read = |segments: &[&str]| may_read(dir, segments);
    let mut file = record.open_unhashed(&shown, &read).map_err(file_error)?;
    let broken = |e: io::Error| err_response(500, os_error_text(&e));
    let meta = file.metadata().map_err(broken)?;
    let size = meta.len();
    let kind = kind_of(&shown, &mut file, size).map_err(broken)?;
    let content_type = match kind {
        "text" => "text/plain; charset=utf-8",
        "image" | "video" => media_type(&shown).unwrap_or("application/octet-stream"),
        _ => "application/octet-stream",
    };
    // A save names text by its hash. Nothing else is written from the page, and
    // hashing it would read a whole video for every range of it.
    let tag = if kind == "text" {
        let (_, hash) = sha256_reader_hex(&mut file).map_err(broken)?;
        etag(&hash)
    } else {
        stat_tag(&meta)
    };
    let mut headers = vec![
        ("ETag".to_string(), tag.clone()),
        ("Accept-Ranges".to_string(), "bytes".to_string()),
        ("X-Content-Type-Options".to_string(), "nosniff".to_string()),
        ("Content-Security-Policy".to_string(), "sandbox".to_string()),
    ];
    if kind == "other" {
        let name = shown.rsplit('/').next().unwrap_or(&shown);
        headers.push((
            "Content-Disposition".to_string(),
            format!("attachment; filename*=UTF-8''{}", percent_encode_path(name)),
        ));
    }
    let range = request
        .header("range")
        .filter(|_| request.header("if-range").is_none_or(|seen| seen == tag))
        .and_then(|value| byte_range(value, size));
    let (status, first, length) = match range {
        None => (200, 0, size),
        Some(Ok((first, last))) => {
            let range = format!("bytes {first}-{last}/{size}");
            headers.push(("Content-Range".to_string(), range));
            (206, first, last - first + 1)
        }
        Some(Err(())) => {
            let range = format!("bytes */{size}");
            return Err(
                err_response(416, "range past the end").with_header("Content-Range", &range)
            );
        }
    };
    file.seek(SeekFrom::Start(first)).map_err(broken)?;
    // Once the head is out, a failure can only cut the body short, which the
    // declared length shows.
    if httpd::write_head(stream, status, length, Some(content_type), &headers).is_ok() {
        let _ = io::copy(&mut file.take(length), stream);
    }
    Ok(())
}

/// Every file some `attachments/` link resolves to, and the direct ones.
fn linked(record: &RecordFiles, dir: &Path) -> Result<Targets, FileError> {
    let read = |segments: &[&str]| segments[0] == "attachments" && may_read(dir, segments);
    let mut targets = Targets::default();
    for path in record.paths(&read)? {
        if !dir.join(&path).is_symlink() {
            continue;
        }
        if let Some(target) = link_target(dir, &path) {
            targets.add(dir, &path, target);
        }
    }
    Ok(targets)
}

/// Replace one file with the body, if it is still the version the page saw, or
/// make a new brief, and commit that file alone.
fn save(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    store: &Store,
    record: &RecordFiles,
    dir: &Path,
    access: &FindingAccess<'_>,
    path: &str,
) -> Result<(), httpd::Response> {
    let not_text = || err_response(422, "only UTF-8 text without NUL bytes can be saved");
    let length = httpd::upload_length(request, MAX_TEXT_BYTES).map_err(|e| {
        let message = match e {
            httpd::ReadError::LengthRequired => "a save needs Content-Length",
            httpd::ReadError::BodyTooLarge => "a saved file may hold at most 1 MiB",
            _ => "cannot read the request",
        };
        err_response(crate::serve::read_error_status(&e), message)
    })?;
    let expected = precondition(request)?;
    check_file_path(path).map_err(|reason| err_response(400, reason))?;
    // Before the write, so that no save is left that cannot be committed.
    require_own_git_dir(dir)
        .map_err(|_| err_response(409, format!("this finding's {GIT_DIR_NOT_OWN}")))?;

    let broken = |e: io::Error| err_response(500, os_error_text(&e));
    let read = |segments: &[&str]| may_read(dir, segments);
    let (kind, permissions) = match record.open_unhashed(path, &read) {
        Ok(mut file) => {
            let meta = file.metadata().map_err(broken)?;
            let kind = kind_of(path, &mut file, meta.len()).map_err(broken)?;
            (kind, Some(meta.permissions()))
        }
        // The precondition below says it is gone.
        Err(FileError::NotFound(_)) => ("text", None),
        Err(e) => return Err(file_error(e)),
    };
    let targets = linked(record, dir).map_err(file_error)?;
    let documents = attachment_history(store, dir);
    let allowed = match expected {
        Precondition::Absent => may_create(&access.account, path),
        Precondition::Sha256(_) => may_write(&access.account, dir, path, kind, &targets, documents),
    };
    let attached_save = allowed && !is_top_level_text_path(path) && targets.all.contains(path);
    let mut upload = record
        .begin_write(path, |_| allowed, expected)
        .map_err(file_error)?;

    if request
        .header("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
    }
    let mut content = Vec::new();
    httpd::copy_body(reader, length, &mut content)
        .map_err(|e| err_response(crate::serve::read_error_status(&e), "cannot read the file"))?;
    if content.contains(&0) || std::str::from_utf8(&content).is_err() {
        return Err(not_text());
    }
    upload.write_all(&content).map_err(broken)?;
    if let Some(permissions) = permissions {
        upload.set_permissions(permissions).map_err(broken)?;
    }
    // Taken before the record lock that `finish_between` takes: a commit of the
    // server that runs long must not hold up other writers of the record.
    let repo = Repo::lock(store, dir);
    let (written, committed) = upload.finish_between(
        &sha256_hex(&content),
        || -> Result<(), httpd::Response> {
            if attached_save {
                keep_original(
                    store,
                    &repo,
                    dir,
                    &access.reference,
                    path,
                    &access.account.name,
                )?;
            }
            Ok(())
        },
        || {
            commit(
                store,
                &repo,
                dir,
                &access.reference,
                path,
                &access.account.name,
            )
        },
    )?;

    let status = if written.created { 201 } else { 200 };
    let mut body = json!({"sha256": written.entry.sha256, "committed": committed.is_ok()});
    if let Err(why) = committed {
        body["commit_error"] = Value::String(why);
    }
    let response =
        httpd::Response::json(status, &body).with_header("ETag", &etag(&written.entry.sha256));
    let _ = httpd::write_response(stream, &response);
    Ok(())
}

/// The body of a web commit: what file, what finding, the form pin when there
/// is one, and that the page made it.
fn web_commit_body(dir: &Path, reference: &str, kind: &str, path: &str, by: &str) -> String {
    let mut body = vec![
        format!("kind: {kind}"),
        format!("finding: {reference}"),
        format!("by: {by}"),
    ];
    // The pin is read by name, and a link could lead anywhere.
    let form = dir.join("FORM.md");
    if form.is_file() && !form.is_symlink() {
        if let Ok(pin) = zb_core::stages::form_pin(dir) {
            let part = |key: &str| pin[key].as_str().unwrap_or("?").to_string();
            body.push(format!("form-pin: {}:{}", part("kind"), part("value")));
        }
    }
    body.push(format!("files: {path}"));
    body.push("via: web".to_string());
    body.join("\n")
}

/// Git's own words for a failed commit, without the command line and the
/// server's folders.
fn git_failure_why(dir: &Path, why: String) -> String {
    let ran_in = format!(" failed in {}: ", dir.display());
    let why = why
        .split_once(&ran_in)
        .map_or(why.as_str(), |(_, said)| said);
    why.replace(&format!("{}/", dir.display()), "")
        .replace(&dir.display().to_string(), "the finding folder")
}

/// Commit the saved file. The error is for the page, so without server paths.
fn commit(
    store: &Store,
    repo: &Res<Repo>,
    dir: &Path,
    reference: &str,
    path: &str,
    by: &str,
) -> Result<(), String> {
    let (kind, subject) = match path {
        "FORM.md" => ("form", "form: update FORM.md".to_string()),
        _ => ("notes", format!("notes: update {path}")),
    };
    let body = web_commit_body(dir, reference, kind, path, by);
    let repo = repo.as_ref().map_err(|why| {
        eprintln!("zb serve: saved but not committed: {why}");
        // Why it could not be locked names the server's folders.
        "the finding's repository is busy or cannot be locked".to_string()
    })?;
    commit_file(store, repo, dir, path, &subject, &body).map_err(|why| {
        eprintln!("zb serve: saved but not committed: {why}");
        git_failure_why(dir, why)
    })
}

/// Keep the original of an attached target before the page overwrites it: an
/// untracked or changed file would otherwise be gone from the history.
fn keep_original(
    store: &Store,
    repo: &Res<Repo>,
    dir: &Path,
    reference: &str,
    path: &str,
    by: &str,
) -> Result<(), httpd::Response> {
    let repo = repo.as_ref().map_err(|why| {
        eprintln!("zb serve: not saved: {why}");
        err_response(
            503,
            "the finding's repository is busy or cannot be locked; nothing was written",
        )
    })?;
    let not_kept = |why: String| {
        eprintln!("zb serve: not saved: {why}");
        let why = git_failure_why(dir, why);
        err_response(
            409,
            format!("the original was not committed; nothing was written: {why}"),
        )
    };
    if !uncommitted_file(dir, path).map_err(not_kept)? {
        return Ok(());
    }
    let body = web_commit_body(dir, reference, "history", path, by);
    commit_file(
        store,
        repo,
        dir,
        path,
        &format!("history: keep {path} before a web save"),
        &body,
    )
    .map_err(not_kept)
}

/// A strong validator from `stat` alone: a file put in place by a rename has
/// another inode, and one changed in place another change time.
fn stat_tag(meta: &std::fs::Metadata) -> String {
    format!(
        "\"{:x}-{:x}-{:x}.{:x}\"",
        meta.ino(),
        meta.len(),
        meta.ctime(),
        meta.ctime_nsec()
    )
}

/// The one byte range a `Range` header asks for, as first and last offset.
/// `None`: not one byte range, so send it all. `Err`: it starts past the end.
fn byte_range(value: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let (first, last) = value.strip_prefix("bytes=")?.split_once('-')?;
    let end = size.checked_sub(1);
    if first.is_empty() {
        let tail: u64 = last.parse().ok()?;
        return Some(match end {
            Some(end) if tail > 0 => Ok((size - tail.min(size), end)),
            _ => Err(()),
        });
    }
    let first: u64 = first.parse().ok()?;
    let last: u64 = match last {
        "" => u64::MAX,
        last => last.parse().ok()?,
    };
    if last < first {
        return None;
    }
    Some(match end {
        Some(end) if first <= end => Ok((first, last.min(end))),
        _ => Err(()),
    })
}

/// `POST /api/findings/<platform>/<handle>/<slug>/evidence-zip`: rebuild the
/// evidence zip and its checksum from `.scratch/evidence/`. Nothing is
/// committed.
pub(crate) fn evidence_zip(
    st: &WebState,
    auth: &AuthDb,
    account: &Account,
    platform: &str,
    handle: &str,
    slug: &str,
) -> httpd::Response {
    let store = Store::new(st.root.clone());
    let access = match finding_access(
        st,
        &store,
        auth,
        account,
        &format!("{platform}/{handle}/{slug}"),
    ) {
        Ok(access) => access,
        Err(response) => return response,
    };
    let Some(record) = &access.record else {
        return err_response(404, "no evidence directory");
    };
    match zb_core::evidence::package_evidence(&store, record.dir(), true, Some(MAX_FILE_BYTES)) {
        Ok(packaged) => httpd::Response::json(
            200,
            &json!({"path": packaged.path, "size": packaged.size, "sha256": packaged.sha256}),
        ),
        Err(PackageError::NoEvidence(_)) => err_response(404, "no evidence directory"),
        Err(PackageError::Outside(why) | PackageError::Symlink(why)) => {
            eprintln!("zb serve: evidence zip not rebuilt: {why}");
            err_response(
                409,
                "a link is in the way of the evidence zip; nothing was rebuilt",
            )
        }
        Err(PackageError::TooLarge { .. }) => {
            err_response(413, "the evidence is too large to zip here")
        }
        Err(PackageError::Locked(why)) => {
            eprintln!("zb serve: evidence zip not rebuilt: {why}");
            err_response(503, "the finding is busy; try again")
        }
        Err(PackageError::Failed(why)) => {
            eprintln!("zb serve: evidence zip not rebuilt: {why}");
            err_response(500, "the evidence zip could not be built")
        }
    }
}

/// `GET /api/findings/<platform>/<handle>/<slug>/review`.
pub(crate) fn review(
    st: &WebState,
    auth: &AuthDb,
    account: &Account,
    platform: &str,
    handle: &str,
    slug: &str,
) -> httpd::Response {
    let store = Store::new(st.root.clone());
    let access = match finding_access(
        st,
        &store,
        auth,
        account,
        &format!("{platform}/{handle}/{slug}"),
    ) {
        Ok(access) => access,
        Err(response) => return response,
    };
    let verdicts: Vec<Value> = access
        .record
        .as_ref()
        .map(|record| zb_core::review::verdicts(record.dir()))
        .unwrap_or_default()
        .into_iter()
        .map(|v| json!({"name": v.name, "result": v.result, "at": v.at}))
        .collect();
    let mut checks = checks(st, &access);
    if let Some(record) = &access.record {
        let changed = zb_core::review::critic_warnings(record.dir());
        checks.extend(changed.iter().map(|m| check("CRITIC", "warning", m)));
        let evidence = zb_core::review::evidence_warnings(record.dir(), &access.data);
        checks.extend(evidence.iter().map(|m| check("EVIDENCE", "warning", m)));
    }
    httpd::Response::json(200, &json!({"verdicts": verdicts, "checks": checks}))
}

fn check(code: &str, level: &str, message: &str) -> Value {
    json!({"code": code, "level": level, "message": message})
}

/// What `zb check finding` says, or one `error` entry when it cannot run.
fn checks(st: &WebState, access: &FindingAccess) -> Vec<Value> {
    let not_run = |why: &str| vec![check("CHECK", "error", why)];
    let Some(record) = &access.record else {
        return not_run("FORM.md not found");
    };
    let dir = record.dir();
    // The check reads both by name, and a link could lead anywhere.
    if ["FORM.md", "NOTES.md"]
        .iter()
        .any(|name| dir.join(name).is_symlink())
    {
        return not_run("FORM.md or NOTES.md is a link; not checked");
    }
    if !dir.join("FORM.md").is_file() {
        return not_run("FORM.md not found");
    }
    // The check reads the same database as this page, and cannot write it.
    let root = st.root.display().to_string();
    let argv = [
        "check",
        "finding",
        &access.reference,
        "--read-db",
        &st.db_path,
        "--root",
        &root,
    ]
    .map(str::to_string);
    let outcome = st.executor.run("check_finding", &argv);
    let failed = |detail: &str| {
        eprintln!("zb serve: check finding failed: {detail}");
        not_run("the check could not run; see the server log")
    };
    match outcome {
        // 1 is also the exit code of a failure, which prints no result.
        Ok(out) if out.code == 0 || (out.code == 1 && !out.stdout.is_empty()) => {
            parse_checks(&out.stdout)
        }
        Ok(out) => failed(&out.stderr),
        Err(message) => failed(&message),
    }
}

/// `<code> <justified|unjustified>: <message>` lines; any other line belongs
/// to the message above it.
fn parse_checks(stdout: &str) -> Vec<Value> {
    let mut found: Vec<(&str, &str, String)> = vec![];
    for line in stdout.lines() {
        let parsed = line.split_once(' ').and_then(|(code, rest)| {
            let (level, message) = rest.split_once(": ")?;
            let is_code = code
                .strip_prefix('B')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            (is_code && matches!(level, "justified" | "unjustified"))
                .then_some((code, level, message))
        });
        match (parsed, found.last_mut()) {
            (Some((code, level, message)), _) => found.push((code, level, message.to_string())),
            (None, Some((_, _, message))) => {
                message.push('\n');
                message.push_str(line);
            }
            (None, None) => {}
        }
    }
    found
        .iter()
        .map(|(code, level, message)| check(code, level, message))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_lines_keep_their_code_level_and_whole_message() {
        let out = "B5 unjustified: title: too short\nB21 justified: command is\nnot in the steps\n";
        assert_eq!(
            parse_checks(out),
            [
                check("B5", "unjustified", "title: too short"),
                check("B21", "justified", "command is\nnot in the steps"),
            ]
        );
        assert_eq!(parse_checks(""), Vec::<Value>::new());
    }

    /// The static allowlist never passes a path the rest of zb treats as not
    /// plain text, not inside the finding, or not writable.
    #[tear_pbt::test]
    fn an_accepted_attached_path_is_plain_text_the_page_may_replace() {
        use tear_pbt::prelude::*;
        let part = gens::constant_from([
            "a",
            "b.md",
            ".",
            "..",
            "",
            "/",
            "\\",
            ".git",
            ".gitignore",
            ".scratch",
            "attachments",
            "evidence",
            "stages",
            "video",
            "review",
            "critic",
            "feedback",
            "01",
            "01.md",
            "REVIEW.md",
            "CRITIQUE.md",
            "30_POC.md",
            "POC.md",
            "run.log",
            "run.LOG",
            "run.zip",
            "run.sha256",
            "MODEL",
            "\0",
            "\n",
            "é",
        ]);
        let path_gen = gens::vec(part, 0..=6).map(|parts: Vec<&str>| parts.concat());
        property(
            gens::tuple((path_gen, gens::constant_from(["text", "other"]))),
            |_cx, (path, kind): (String, &str)| {
                let direct: BTreeSet<String> = [path.clone()].into();
                if !attachment_target_allowed(&path, kind, &direct) {
                    return;
                }
                prop_assert_eq!(kind, "text");
                prop_assert!(check_file_path(&path).is_ok());
                prop_assert!(!path.starts_with('/'));
                prop_assert!(!path.contains('\\'));
                prop_assert!(!path.chars().any(char::is_control));
                prop_assert!(!path.split('/').any(|s| s == ".." || s == "."));
                prop_assert!(!path.starts_with("attachments/"));
                let lower = path.to_ascii_lowercase();
                for end in [".log", ".zip", ".sha256"] {
                    prop_assert!(!lower.ends_with(end));
                }
                for protected in zb_core::review::protected_dirs() {
                    prop_assert!(path != protected && !path.starts_with(&format!("{protected}/")));
                }
                for file in zb_core::review::protected_files() {
                    prop_assert!(path != *file);
                }
                prop_assert!(!path.split('/').any(
                    |s| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".gitignore")
                ));
                let folders: Vec<&str> = path.split('/').collect();
                prop_assert!(!folders[..folders.len() - 1]
                    .iter()
                    .any(|name| BUILD_DIR_NAMES.contains(name)));
                // Only the `.scratch` dot folder may appear in a target path.
                for (at, name) in path.split('/').enumerate() {
                    prop_assert!(!name.starts_with('.') || (at == 0 && name == ".scratch"));
                }
            },
        )
        .example((".scratch/evidence/run.sh".to_string(), "text"))
        .example((".scratch/stages/30_POC.md".to_string(), "text"))
        .example((".scratch/video/video-commands.txt".to_string(), "text"))
        .example(("30_POC.md".to_string(), "text"))
        .example((".scratch/POC.md".to_string(), "text"))
        .example(("attachments/run.sh".to_string(), "text"))
        .example((".scratch/stages".to_string(), "text"))
        .example((".scratch/video/review".to_string(), "text"))
        .example((".scratch/critic".to_string(), "text"))
        .example((".scratch/video/feedback".to_string(), "text"))
        .check();
    }

    #[test]
    fn reviewer_may_write_only_form_and_notes() {
        let reviewer = Account {
            id: 2,
            name: "dana".to_string(),
            role: Role::Reviewer,
            disabled: false,
            created_at: 1,
        };
        let admin = Account {
            role: Role::Admin,
            ..reviewer.clone()
        };
        let dir = Path::new(".");
        let targets = Targets::default();
        for (path, kind, expected) in [
            ("FORM.md", "text", true),
            ("NOTES.md", "text", true),
            ("FORM.md", "other", false),
            ("run.sh", "text", false),
            (".scratch/evidence/run.sh", "text", false),
            ("attachments/run.sh", "text", false),
            ("POC.mp4", "video", false),
        ] {
            assert_eq!(
                may_write(&reviewer, dir, path, kind, &targets, false),
                expected,
                "{path} {kind}"
            );
        }
        assert!(!may_create(&reviewer, ".scratch/video/feedback/01.md"));
        assert!(may_create(&admin, ".scratch/video/feedback/01.md"));
        let body = web_commit_body(dir, "hackerone/acme/leak", "form", "FORM.md", "dana");
        assert!(body.contains("\nby: dana\n"), "{body}");
    }

    fn test_stamp(bytes: &[u8], cacheable: bool) -> EvidenceZipStamp {
        EvidenceZipStamp {
            path: ".scratch/leak-evidence.zip".to_string(),
            fingerprint: EvidenceZipFingerprint::from(bytes.to_vec()),
            cacheable,
        }
    }

    #[test]
    fn an_unchanged_finding_does_not_compare_the_zip_again() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;
        let cache = EvidenceZipCache::new();
        let compares = AtomicUsize::new(0);
        let compare = |_: &Path| {
            compares.fetch_add(1, Ordering::SeqCst);
            Some(false)
        };
        let stamp = |_: &Path| Some(test_stamp(b"same", true));

        let first = cache.status_with("leak", Path::new("."), stamp, compare);
        let second = cache.status_with("leak", Path::new("."), stamp, compare);

        assert_eq!(
            first,
            Some((".scratch/leak-evidence.zip".to_string(), false))
        );
        assert_eq!(second, first);
        assert_eq!(
            compares.load(Ordering::SeqCst),
            1,
            "second listing compared again"
        );
    }

    #[test]
    fn a_recent_change_is_not_cached() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;
        let cache = EvidenceZipCache::new();
        let compares = AtomicUsize::new(0);
        let compare = |_: &Path| {
            compares.fetch_add(1, Ordering::SeqCst);
            Some(true)
        };
        let stamp = |_: &Path| Some(test_stamp(b"recent", false));

        cache.status_with("leak", Path::new("."), stamp, compare);
        cache.status_with("leak", Path::new("."), stamp, compare);

        assert_eq!(compares.load(Ordering::SeqCst), 2);
        assert!(cache.lock().entries.is_empty());
    }

    #[test]
    fn a_changed_fingerprint_does_not_reuse_the_cached_answer() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;
        let cache = EvidenceZipCache::new();
        let compares = AtomicUsize::new(0);
        let compare = |_: &Path| {
            let call = compares.fetch_add(1, Ordering::SeqCst);
            Some(call > 0)
        };
        let same = |_: &Path| Some(test_stamp(b"first", true));
        let changed = |_: &Path| Some(test_stamp(b"second", true));

        let first = cache.status_with("leak", Path::new("."), same, compare);
        let second = cache.status_with("leak", Path::new("."), changed, |_| {
            compares.fetch_add(1, Ordering::SeqCst);
            Some(true)
        });

        assert_eq!(first.map(|(_, stale)| stale), Some(false));
        assert_eq!(second.map(|(_, stale)| stale), Some(true));
        assert_eq!(compares.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_listings_for_the_same_state_compare_once() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        let cache = Arc::new(EvidenceZipCache::new());
        let compares = Arc::new(AtomicUsize::new(0));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let stamp = |_: &Path| Some(test_stamp(b"busy", false));
        let make_compare = |started: Arc<(Mutex<bool>, Condvar)>,
                            release: Arc<(Mutex<bool>, Condvar)>,
                            compares: Arc<AtomicUsize>| {
            move |_: &Path| {
                compares.fetch_add(1, Ordering::SeqCst);
                {
                    let mut seen = started.0.lock().unwrap();
                    *seen = true;
                    started.1.notify_all();
                }
                let mut go = release.0.lock().unwrap();
                while !*go {
                    go = release.1.wait(go).unwrap();
                }
                Some(false)
            }
        };
        let mut handles = vec![];
        handles.push({
            let cache = cache.clone();
            let compare = make_compare(started.clone(), release.clone(), compares.clone());
            std::thread::spawn(move || cache.status_with("leak", Path::new("."), stamp, compare))
        });
        {
            let mut seen = started.0.lock().unwrap();
            while !*seen {
                seen = started.1.wait(seen).unwrap();
            }
        }
        handles.push({
            let cache = cache.clone();
            let compare = make_compare(started.clone(), release.clone(), compares.clone());
            std::thread::spawn(move || cache.status_with("leak", Path::new("."), stamp, compare))
        });
        let waited = std::time::Instant::now();
        while cache.lock().waiting == 0 {
            assert!(
                waited.elapsed().as_secs() < 10,
                "second listing did not wait"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        {
            let mut go = release.0.lock().unwrap();
            *go = true;
            release.1.notify_all();
        }
        for handle in handles {
            assert_eq!(
                handle.join().unwrap(),
                Some((".scratch/leak-evidence.zip".to_string(), false))
            );
        }
        assert_eq!(
            compares.load(Ordering::SeqCst),
            1,
            "both listings read the evidence"
        );
    }

    #[test]
    fn the_cached_answers_are_bounded() {
        let cache = EvidenceZipCache::new();
        for index in 0..EVIDENCE_ZIP_CACHE_MAX + 5 {
            let reference = format!("finding-{index}");
            let fingerprint = format!("stamp-{index}");
            let stamp = move |_: &Path| Some(test_stamp(fingerprint.as_bytes(), true));
            cache.status_with(&reference, Path::new("."), stamp, |_| Some(false));
        }
        let state = cache.lock();
        assert_eq!(state.entries.len(), EVIDENCE_ZIP_CACHE_MAX);
        assert_eq!(state.order.len(), EVIDENCE_ZIP_CACHE_MAX);
    }
}
