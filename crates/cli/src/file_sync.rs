//! `zb file`: working copies of server records under `$ZUBUG_CACHE/work/`,
//! laid out like the store, and the moves between them and the server.
//!
//! A working copy remembers each file's server hash as of the last pull or
//! push. That is what tells a local change from a server one, and what a push
//! sends so that the server refuses to overwrite what was never seen.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use zb_core::files::*;
use zb_core::record_files::{make_record_dir, require_record_dir, FileError, Listing, RecordFiles};
use zb_core::store::Store;

use crate::commands2::shell_quote;
use crate::file_remote::{server_text, Put, RecordListing, Remote};
use crate::mcp_connect::WorkspaceServer;
use crate::util::*;

const MANIFEST: &str = ".zb-manifest.json";
/// Under the work folder: the server copies that conflicts set aside.
const CONFLICTS: &str = ".conflicts";
const LOCKS: &str = ".locks";
const LOCK_RETRIES: u32 = 30_000 / FILE_LOCK_SLEEP_MS as u32;

fn work_root() -> PathBuf {
    crate::dirs::cache_root().join("work")
}

/// The conflict copies are laid out like a store, so the rules for record
/// folders hold there too.
fn conflict_store() -> Store {
    Store::new(work_root().join(CONFLICTS))
}

/// A path for printing. A server chose the names in it.
fn shown_path(path: &str) -> String {
    let names: Vec<String> = path.split('/').map(server_text).collect();
    names.join("/")
}

fn remote_for(store: &Store) -> Res<Remote> {
    match crate::server_guard::server_of(store)? {
        Some(WorkspaceServer::Url(url)) => Remote::new(&url),
        Some(WorkspaceServer::Other(name)) => zb_err(format!(
            "this workspace reaches its server ({name}) without an HTTP URL, so zb file cannot move files; run: zb mcp connect --http http://HOST:PORT/mcp (or https://HOST/mcp)"
        )),
        None => zb_err(
            "this workspace uses a local store: edit its folders directly; zb file only moves files to and from a server",
        ),
    }
}

fn file_error(error: FileError) -> String {
    match error {
        FileError::NotFound(message) | FileError::Refused(message) => message,
        FileError::BadPath(message) => message.to_string(),
        FileError::Locked(message) => message,
        FileError::Changed { .. } => "the file changed meanwhile; run it again".to_string(),
        FileError::Damaged => "the content does not have the announced hash".to_string(),
        FileError::Io(e) => os_error_text(&e),
    }
}

/// What the working copy knows about the server.
struct Manifest {
    server: String,
    kind: RecordKind,
    reference: String,
    /// Server hash of each file as of the last pull or push.
    base: BTreeMap<String, String>,
    /// For each conflict, the server copy that was set aside to be read
    /// (`None`: the server no longer has the file).
    seen: BTreeMap<String, Option<String>>,
}

impl Manifest {
    fn load(dir: &Path) -> Res<Option<Manifest>> {
        let path = dir.join(MANIFEST);
        if !path.is_file() {
            return Ok(None);
        }
        let value = read_json(&path)?;
        let parse = || {
            let text = |key: &str| value.get(key)?.as_str().map(str::to_string);
            let map = |key: &str| value.get(key)?.as_object();
            let kind = text("kind")?;
            Some(Manifest {
                server: text("server")?,
                kind: RecordKind::ALL.into_iter().find(|k| k.name() == kind)?,
                reference: text("ref")?,
                base: map("files")?
                    .iter()
                    .map(|(path, hash)| Some((path.clone(), hash.as_str()?.to_string())))
                    .collect::<Option<_>>()?,
                seen: map("conflicts")?
                    .iter()
                    .map(|(path, hash)| (path.clone(), hash.as_str().map(str::to_string)))
                    .collect(),
            })
        };
        parse()
            .map(Some)
            .ok_or_else(|| format!("{}: not a zb file manifest", path.display()))
    }

    fn save(&self, dir: &Path) -> Res<()> {
        let value = json!({
            "server": self.server,
            "kind": self.kind.name(),
            "ref": self.reference,
            "files": self.base,
            "conflicts": self.seen.iter().map(|(path, hash)| {
                (path.clone(), hash.clone().map_or(Value::Null, Value::String))
            }).collect::<serde_json::Map<_, _>>(),
        });
        atomic_write(&dir.join(MANIFEST), &json_dumps(&value))
    }
}

/// One record's working copy, held by one `zb file` at a time.
struct WorkingCopy<'a> {
    files: RecordFiles<'a>,
    /// Where the server copies of conflicting files go.
    conflicts: RecordFiles<'a>,
    manifest: Manifest,
    _lock: FileLock,
}

impl<'a> WorkingCopy<'a> {
    /// The copy of a listed record. Without `create`, one must be there.
    fn open(
        work: &'a Store,
        remote: &Remote,
        kind: RecordKind,
        record: &RecordListing,
        create: bool,
    ) -> Res<WorkingCopy<'a>> {
        let dir = work.root.join(&record.dir);
        let conflicts = conflict_store().root.join(&record.dir);
        // Before anything is read or written through them.
        require_record_dir(work, &dir)?;
        require_record_dir(&conflict_store(), &conflicts)?;
        let name = format!("{}.sync.lock", sha256_hex(record.dir.as_bytes()));
        let lock = acquire_file_lock_retrying(
            &work.root.join(LOCKS).join(name),
            "working copy lock",
            // Every holder keeps a flock: a lock without one is left over from
            // a killed command.
            0,
            LOCK_RETRIES,
        )?;
        let manifest = match Manifest::load(&dir)? {
            Some(manifest) if manifest.server != remote.origin() => {
                return zb_err(format!(
                    "the working copy {} was pulled from {}, and the workspace now uses {}; push it there first, or delete the folder",
                    dir.display(),
                    manifest.server,
                    remote.origin()
                ))
            }
            Some(manifest) => manifest,
            None if create => Manifest {
                server: remote.origin().to_string(),
                kind,
                reference: record.reference.clone(),
                base: BTreeMap::new(),
                seen: BTreeMap::new(),
            },
            None => {
                return zb_err(format!(
                    "no working copy of {} {}: run zb file pull --{} {} first",
                    kind.name(),
                    record.reference,
                    kind.name(),
                    record.reference
                ))
            }
        };
        make_record_dir(work, &dir)?;
        Ok(WorkingCopy {
            files: RecordFiles::at(work, kind, dir),
            conflicts: RecordFiles::at(work, kind, conflicts),
            manifest,
            _lock: lock,
        })
    }

    fn route(&self, path: &str) -> FileRoute {
        FileRoute {
            kind: self.manifest.kind,
            reference: self.manifest.reference.clone(),
            path: Some(path.to_string()),
        }
    }

    fn save(&self) -> Res<()> {
        self.manifest.save(self.files.dir())
    }

    /// The file is now the same as, or newer than, what the server has.
    fn settle(&mut self, path: &str, server: &str) {
        self.manifest
            .base
            .insert(path.to_string(), server.to_string());
        // Not through a link that has appeared since it was set aside.
        if self.manifest.seen.remove(path).is_some()
            && local_hash(&self.conflicts, path).is_ok_and(|hash| hash.is_some())
        {
            let _ = std::fs::remove_file(self.conflicts.dir().join(path));
        }
    }

    /// [`WorkingCopy::conflict`], for a caller that goes on to the next file.
    fn report_conflict(&mut self, remote: &Remote, path: &str, server: Option<&str>) {
        if let Err(e) = self.conflict(remote, path, server) {
            println!("failed: {}: {e}", shown_path(path));
        }
    }

    /// Put the server copy of a conflicting file beside the working copy, and
    /// say what can be done about it.
    fn conflict(&mut self, remote: &Remote, path: &str, server: Option<&str>) -> Res<()> {
        let shown = shown_path(path);
        let command = if shown == path {
            format!(
                "zb file push --{} {} --overwrite {}",
                self.manifest.kind.name(),
                shown_path(&self.manifest.reference),
                shell_quote(path)
            )
        } else {
            // The command could not be pasted back.
            "push --overwrite on its folder, which replaces every conflict in it".to_string()
        };
        let beside = |files: &RecordFiles| shown_path(&files.dir().join(path).to_string_lossy());
        println!("conflict: {shown}: your copy and the server's both changed");
        println!("  yours:  {}", beside(&self.files));
        match server {
            Some(_) => {
                make_record_dir(&conflict_store(), self.conflicts.dir())?;
                let had = local_hash(&self.conflicts, path)?;
                let hash = fetch(remote, &self.route(path), &self.conflicts, path, had)?;
                println!("  server: {}", beside(&self.conflicts));
                println!("  Merge what you need into yours, then: {command}");
                println!("  To take the server's instead, copy it over yours.");
                self.manifest.seen.insert(path.to_string(), Some(hash));
            }
            None => {
                println!("  server: the file is gone");
                println!("  To create it again: {command}");
                self.manifest.seen.insert(path.to_string(), None);
            }
        }
        Ok(())
    }
}

/// Hash of a file of a local record folder, `None` when there is none.
fn local_hash(files: &RecordFiles, path: &str) -> Res<Option<String>> {
    let segments = check_file_path(path)?;
    files.current_hash(&segments).map_err(file_error)
}

/// Download one file into `into`, replacing only the content `had` names.
fn fetch(
    remote: &Remote,
    route: &FileRoute,
    into: &RecordFiles,
    path: &str,
    had: Option<String>,
) -> Res<String> {
    let kind = route.kind;
    let expected = had.map_or(Precondition::Absent, Precondition::Sha256);
    let may_write = |segments: &[&str]| may_access(kind, segments, Access::Download);
    let mut file = into
        .begin_write(path, may_write, expected)
        .map_err(file_error)?;
    let hash = remote.download(route, &mut file)?;
    file.finish(&hash).map_err(file_error)?;
    Ok(hash)
}

/// The paths a command was limited to, in the form the listings use.
struct Selection {
    wanted: Vec<(String, bool)>,
}

impl Selection {
    fn new(paths: &[String], dir: &Path) -> Res<Selection> {
        let wanted = paths
            .iter()
            .map(|given| {
                let path = Path::new(given)
                    .strip_prefix(dir)
                    .ok()
                    .and_then(Path::to_str)
                    .unwrap_or(given);
                let path = path.strip_prefix("./").unwrap_or(path);
                let path = path.trim_end_matches('/');
                check_file_path(path)
                    .map_err(|reason| format!("{}: {reason}", path_text_str(given)))?;
                Ok((path.to_string(), false))
            })
            .collect::<Res<_>>()?;
        Ok(Selection { wanted })
    }

    /// Whether the command covers this file or folder.
    fn has(&mut self, path: &str) -> bool {
        let mut hit = self.wanted.is_empty();
        for (wanted, used) in &mut self.wanted {
            let below = path
                .strip_prefix(wanted.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
            if below {
                (hit, *used) = (true, true);
            }
        }
        hit
    }

    fn unmatched(&self) -> Option<&str> {
        self.wanted
            .iter()
            .find(|(_, used)| !used)
            .map(|(path, _)| path.as_str())
    }
}

/// What a pull does with one file.
#[derive(Debug, PartialEq, Eq)]
enum PullStep {
    Current,
    Take,
    Keep,
    Conflict,
}

/// `server_owned` files are never edited locally, so the server's always wins.
fn pull_step(
    local: Option<&str>,
    base: Option<&str>,
    server: &str,
    server_owned: bool,
) -> PullStep {
    match local {
        None => PullStep::Take,
        Some(local) if local == server => PullStep::Current,
        Some(_) if server_owned || base == local => PullStep::Take,
        Some(_) if base == Some(server) => PullStep::Keep,
        Some(_) => PullStep::Conflict,
    }
}

/// What a push does with one local file.
#[derive(Debug, PartialEq, Eq)]
enum PushStep {
    Unchanged,
    /// The server already has this content.
    Arrived,
    Send(Precondition),
}

fn push_step(local: &str, base: Option<&str>, server: Option<&str>) -> PushStep {
    if base == Some(local) {
        PushStep::Unchanged
    } else if server == Some(local) {
        PushStep::Arrived
    } else {
        PushStep::Send(match base {
            Some(base) => Precondition::Sha256(base.to_string()),
            None => Precondition::Absent,
        })
    }
}

pub fn cmd_pull(store: &Store, kind: RecordKind, reference: &str, paths: &[String]) -> Res<i32> {
    let remote = remote_for(store)?;
    let record = remote.list(kind, reference)?;
    let work = Store::new(work_root());
    let mut copy = WorkingCopy::open(&work, &remote, kind, &record, true)?;
    let mut selection = Selection::new(paths, copy.files.dir())?;
    println!(
        "working copy: {}",
        shown_path(&copy.files.dir().to_string_lossy())
    );
    let (mut pulled, mut current, mut problems) = (0, 0, 0);
    for entry in &record.files {
        let path = entry.path.as_str();
        if !selection.has(path) {
            continue;
        }
        let shown = shown_path(path);
        let local = match local_hash(&copy.files, path) {
            Ok(local) => local,
            Err(e) => {
                println!("failed: {shown}: {e}");
                problems += 1;
                continue;
            }
        };
        let server_owned = !may_access(kind, &check_file_path(path)?, Access::Upload);
        let base = copy.manifest.base.get(path).map(String::as_str);
        match pull_step(local.as_deref(), base, &entry.sha256, server_owned) {
            PullStep::Current => {
                copy.settle(path, &entry.sha256);
                current += 1;
            }
            PullStep::Take => match fetch(&remote, &copy.route(path), &copy.files, path, local) {
                Ok(hash) => {
                    copy.settle(path, &hash);
                    println!("pulled: {shown}");
                    pulled += 1;
                }
                Err(e) => {
                    println!("failed: {shown}: {e}");
                    problems += 1;
                }
            },
            PullStep::Keep => println!("kept: {shown} has changes to push"),
            PullStep::Conflict => {
                copy.report_conflict(&remote, path, Some(&entry.sha256));
                problems += 1;
            }
        }
        copy.save()?;
    }
    copy.files.link_video().map_err(file_error)?;
    copy.save()?;
    if let Some(path) = selection.unmatched() {
        return zb_err(format!("{path}: not a file of this record on the server"));
    }
    println!("{pulled} pulled, {current} already current, {problems} not pulled");
    Ok(i32::from(problems > 0))
}

/// The files of a local folder that a push may send, and what it leaves.
fn uploadable(files: &RecordFiles, kind: RecordKind) -> Res<Listing> {
    let mut listing = files.list().map_err(file_error)?;
    listing.files.retain(|entry| {
        check_file_path(&entry.path)
            .is_ok_and(|segments| may_access(kind, &segments, Access::Upload))
    });
    Ok(listing)
}

/// Send one local file, as hashed in `entry`.
fn send(
    remote: &Remote,
    files: &RecordFiles,
    route: &FileRoute,
    entry: &FileEntry,
    expected: &Precondition,
) -> Res<Put> {
    if entry.size > MAX_FILE_BYTES {
        return zb_err(format!(
            "{}: larger than {MAX_FILE_BYTES} bytes",
            shown_path(&entry.path)
        ));
    }
    let (file, _) = files.open(&entry.path).map_err(file_error)?;
    remote
        .upload(route, file, entry.size, &entry.sha256, expected)
        .map_err(|e| format!("{}: {e}", shown_path(&entry.path)))
}

fn server_hashes(record: &RecordListing) -> BTreeMap<&str, &str> {
    record
        .files
        .iter()
        .map(|entry| (entry.path.as_str(), entry.sha256.as_str()))
        .collect()
}

fn report_skipped(skipped: &[String], selection: &mut Selection) {
    for path in skipped {
        if selection.has(path) {
            println!("not sent (cache or link): {}", shown_path(path));
        }
    }
}

pub fn cmd_push(
    store: &Store,
    kind: RecordKind,
    reference: &str,
    paths: &[String],
    overwrite: bool,
) -> Res<i32> {
    let remote = remote_for(store)?;
    let record = remote.list(kind, reference)?;
    let work = Store::new(work_root());
    let mut copy = WorkingCopy::open(&work, &remote, kind, &record, false)?;
    let mut selection = Selection::new(paths, copy.files.dir())?;
    let local = uploadable(&copy.files, kind)?;
    let server = server_hashes(&record);
    let (mut sent, mut problems) = (0, 0);
    for entry in &local.files {
        let path = entry.path.as_str();
        if !selection.has(path) {
            continue;
        }
        let base = copy.manifest.base.get(path).map(String::as_str);
        let step = push_step(&entry.sha256, base, server.get(path).copied());
        let expected = if overwrite {
            match copy.manifest.seen.get(path) {
                Some(Some(hash)) => Precondition::Sha256(hash.clone()),
                Some(None) => Precondition::Absent,
                // A folder also names files with nothing to send.
                None if step == PushStep::Unchanged => continue,
                None => {
                    println!(
                        "failed: {}: no conflict was recorded, so there is nothing to overwrite",
                        shown_path(path)
                    );
                    problems += 1;
                    continue;
                }
            }
        } else {
            match step {
                PushStep::Unchanged => continue,
                PushStep::Arrived => {
                    copy.settle(path, &entry.sha256);
                    copy.save()?;
                    continue;
                }
                PushStep::Send(expected) => expected,
            }
        };
        match send(&remote, &copy.files, &copy.route(path), entry, &expected) {
            Ok(Put::Stored) => {
                copy.settle(path, &entry.sha256);
                println!("sent: {}", shown_path(path));
                sent += 1;
            }
            Ok(Put::Changed(Some(hash))) if hash == entry.sha256 => copy.settle(path, &hash),
            Ok(Put::Changed(current)) => {
                copy.report_conflict(&remote, path, current.as_deref());
                problems += 1;
            }
            Err(e) => {
                println!("failed: {e}");
                problems += 1;
            }
        }
        copy.save()?;
    }
    report_skipped(&local.skipped, &mut selection);
    if let Some(path) = selection.unmatched() {
        return zb_err(format!("{path}: no such file to send in the working copy"));
    }
    println!("{sent} sent, {problems} not sent");
    Ok(i32::from(problems > 0))
}

/// Send the files of a folder that is not a working copy, such as one of an old
/// local store. Only files the server does not have are sent.
pub fn cmd_push_from(
    store: &Store,
    kind: RecordKind,
    reference: &str,
    paths: &[String],
    from: &str,
) -> Res<i32> {
    let remote = remote_for(store)?;
    let folder = expanduser_str(from);
    if !folder.is_dir() {
        return zb_err(format!("--from {}: not a folder", path_text_str(from)));
    }
    let record = remote.list(kind, reference)?;
    let work = Store::new(work_root());
    let source = RecordFiles::at(&work, kind, folder.clone());
    let mut selection = Selection::new(paths, &folder)?;
    let local = uploadable(&source, kind)?;
    let server = server_hashes(&record);
    let (mut sent, mut problems) = (0, 0);
    for entry in &local.files {
        let path = entry.path.as_str();
        if !selection.has(path) {
            continue;
        }
        let route = FileRoute {
            kind,
            reference: record.reference.clone(),
            path: Some(path.to_string()),
        };
        let put = match server.get(path) {
            Some(hash) if *hash == entry.sha256 => continue,
            Some(hash) => Ok(Put::Changed(Some(hash.to_string()))),
            None => send(&remote, &source, &route, entry, &Precondition::Absent),
        };
        match put {
            Ok(Put::Stored) => {
                println!("sent: {}", shown_path(path));
                sent += 1;
            }
            Ok(Put::Changed(Some(hash))) if hash == entry.sha256 => {}
            Ok(Put::Changed(_)) => {
                println!("differs on the server, not sent: {}", shown_path(path));
                problems += 1;
            }
            Err(e) => {
                println!("failed: {e}");
                problems += 1;
            }
        }
    }
    report_skipped(&local.skipped, &mut selection);
    if folder.join("attachments").is_dir() {
        println!("not sent: attachments/ holds links; attach those files again with attach_file");
    }
    if let Some(path) = selection.unmatched() {
        return zb_err(format!("{path}: no such file to send in {from}"));
    }
    println!("{sent} sent, {problems} not sent");
    Ok(i32::from(problems > 0))
}

/// Every working copy below `dir`, which is at most a record folder deep.
fn working_copies(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join(MANIFEST).is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        if depth > 0 && !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
            working_copies(&entry.path(), depth - 1, out);
        }
    }
}

/// The changes of one working copy that the server does not have, and the files
/// deleted from it, which the server keeps.
fn unpushed(work: &Store, dir: &Path) -> Res<Vec<String>> {
    let Some(manifest) = Manifest::load(dir)? else {
        return Ok(vec![]);
    };
    let files = RecordFiles::at(work, manifest.kind, dir.to_path_buf());
    let mut changed: Vec<String> = uploadable(&files, manifest.kind)?
        .files
        .into_iter()
        .filter(|entry| manifest.base.get(&entry.path) != Some(&entry.sha256))
        .map(|entry| match manifest.seen.contains_key(&entry.path) {
            true => format!("{} (conflict)", shown_path(&entry.path)),
            false => shown_path(&entry.path),
        })
        .collect();
    let deleted = manifest.base.keys().filter(|path| {
        let editable = check_file_path(path)
            .is_ok_and(|segments| may_access(manifest.kind, &segments, Access::Upload));
        let gone = std::fs::symlink_metadata(dir.join(path))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        editable && gone
    });
    changed.extend(
        deleted.map(|path| format!("{} (deleted here; the server keeps it)", shown_path(path))),
    );
    Ok(changed)
}

pub fn cmd_status(store: &Store) -> Res<i32> {
    match crate::server_guard::server_of(store)? {
        Some(server) => println!("server: {server}"),
        None => println!("local store"),
    }
    let work = Store::new(work_root());
    let mut copies = vec![];
    // By tree, because a tree may be a link.
    for kind in RecordKind::ALL {
        let (tree, depth) = kind.store_dir();
        working_copies(&work.root.join(tree), depth, &mut copies);
    }
    copies.sort();
    let mut code = 0;
    for dir in copies {
        match unpushed(&work, &dir) {
            Ok(changed) if changed.is_empty() => {}
            Ok(changed) => {
                println!("unpushed: {}", shown_path(&dir.to_string_lossy()));
                for path in changed {
                    println!("  {path}");
                }
            }
            Err(e) => {
                println!(
                    "unreadable: {}: {}",
                    shown_path(&dir.to_string_lossy()),
                    shown_path(&e)
                );
                code = 1;
            }
        }
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_never_overwrites_a_local_change() {
        use PullStep::*;
        for (local, base, server, step) in [
            (None, None, "s", Take),
            (None, Some("a"), "s", Take),
            (Some("s"), Some("a"), "s", Current),
            (Some("a"), Some("a"), "s", Take),
            (Some("l"), Some("s"), "s", Keep),
            (Some("l"), Some("a"), "s", Conflict),
            (Some("l"), None, "s", Conflict),
        ] {
            assert_eq!(
                pull_step(local, base, server, false),
                step,
                "{local:?} {base:?}"
            );
        }
        assert_eq!(pull_step(Some("l"), Some("a"), "s", true), Take);
    }

    #[test]
    fn a_push_sends_only_a_change_and_names_what_it_last_saw() {
        let after = |base: &str| PushStep::Send(Precondition::Sha256(base.to_string()));
        for (local, base, server, step) in [
            ("a", Some("a"), Some("s"), PushStep::Unchanged),
            ("a", Some("a"), None, PushStep::Unchanged),
            ("s", Some("a"), Some("s"), PushStep::Arrived),
            ("l", Some("a"), Some("a"), after("a")),
            ("l", Some("a"), Some("s"), after("a")),
            ("l", None, None, PushStep::Send(Precondition::Absent)),
            ("l", None, Some("s"), PushStep::Send(Precondition::Absent)),
        ] {
            assert_eq!(push_step(local, base, server), step, "{local} {base:?}");
        }
    }
}
