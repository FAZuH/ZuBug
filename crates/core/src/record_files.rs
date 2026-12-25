//! The files of one record on disk: list them, open one, and replace one only
//! if it is still what the caller last saw. Nothing here knows how the caller
//! was authenticated; the caller also says which files it may write.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::confined::{open_inside, require_inside, Dir};
use crate::files::*;
use crate::store::Store;
use crate::util::*;

/// Under the store root, so no lock is ever inside a record folder.
const LOCK_DIR: &str = ".locks";
/// 30 s: the writer ahead may be hashing the largest file.
const LOCK_RETRIES: u32 = 30_000 / FILE_LOCK_SLEEP_MS as u32;

/// One writer at a time per record folder, in this process or another. Every
/// command that writes a file a client can upload takes it.
pub fn lock_record(store: &Store, dir: &Path) -> Res<FileLock> {
    let dir = std::fs::canonicalize(dir)
        .map_err(|e| format!("{}: {}", dir.display(), os_error_text(&e)))?;
    let name = format!("{}.lock", sha256_hex(dir.as_os_str().as_bytes()));
    acquire_file_lock_retrying(
        &store.root.join(LOCK_DIR).join(name),
        "record lock",
        FILE_LOCK_STALE_SECS,
        LOCK_RETRIES,
    )
}

/// The record folder that a file under the store root belongs to, if any.
pub fn record_dir_of(store: &Store, file: &Path) -> Option<PathBuf> {
    let parts: Vec<_> = file.strip_prefix(&store.root).ok()?.iter().collect();
    let first = parts.first()?.to_str()?;
    let depth = RecordKind::ALL
        .into_iter()
        .map(RecordKind::store_dir)
        .find_map(|(folder, depth)| (folder == first).then_some(depth + 1))?;
    (parts.len() > depth).then(|| store.root.join(parts[..depth].iter().collect::<PathBuf>()))
}

/// Refuse a record folder that links lead out of the store's record folders: a
/// linked record folder must not hand out, or take, other files. A whole
/// `findings`, `hunts` or `programs` tree may be a link. A folder that is not
/// there is checked at its deepest existing part, so nothing is made through a
/// link either.
pub fn require_record_dir(store: &Store, dir: &Path) -> Res<()> {
    if record_dir_is_inside(store, dir) {
        return Ok(());
    }
    zb_err(format!(
        "resolves outside the store's record folders: {}",
        dir.display()
    ))
}

fn record_dir_is_inside(store: &Store, dir: &Path) -> bool {
    // The names of `dir` must be those of a record folder.
    if record_dir_of(store, &dir.join("file")).as_deref() != Some(dir) {
        return false;
    }
    let mut there = dir;
    let mut missing = 0;
    while matches!(std::fs::symlink_metadata(there), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        let Some(parent) = there.parent() else {
            return false;
        };
        there = parent;
        missing += 1;
    }
    let Ok(rel) = dir.strip_prefix(&store.root) else {
        return false;
    };
    let own_tree = rel.iter().next();
    // Not even the tree is there.
    if missing >= rel.iter().count() {
        return true;
    }
    let Ok(reached) = std::fs::canonicalize(there) else {
        return false;
    };
    // `reached` must be as many folders below a tree as `dir` is, less those
    // that are not there. An existing folder may be in another tree.
    RecordKind::ALL.into_iter().any(|kind| {
        let (tree, depth) = kind.store_dir();
        (missing == 0 || own_tree == Some(tree.as_ref()))
            && below_tree(store, kind, &reached).map(|p| p.iter().count()) == Some(depth - missing)
    })
}

/// Where a canonical path is below the tree of `kind`. The tree itself may be a
/// link.
fn below_tree(store: &Store, kind: RecordKind, reached: &Path) -> Option<PathBuf> {
    let base = std::fs::canonicalize(store.root.join(kind.store_dir().0)).ok()?;
    reached.strip_prefix(base).ok().map(Path::to_path_buf)
}

/// What [`require_own_git_dir`] refuses, without the server's paths.
pub const GIT_DIR_NOT_OWN: &str = ".git is a symlink or a file, not a directory, so zb does not \
     run git here. Put the repository itself at .git, or remove .git and run \
     `zb finding git-init` to start a new history";

/// git may write to a finding only when its `.git` is a directory of its own,
/// or is not there yet: a symlink or a `gitdir:` file sends git elsewhere.
pub fn require_own_git_dir(dir: &Path) -> Res<()> {
    match std::fs::symlink_metadata(dir.join(".git")) {
        Ok(meta) if !meta.is_dir() => zb_err(format!("{}/{}", dir.display(), GIT_DIR_NOT_OWN)),
        _ => Ok(()),
    }
}

/// Make the folder of a new record, not through a link that leads elsewhere.
pub fn make_record_dir(store: &Store, dir: &Path) -> Res<()> {
    require_record_dir(store, dir)?;
    std::fs::create_dir_all(dir).map_err(|e| os_error_text(&e))
}

/// The record folder of a store path that a lane names: a file of one finding,
/// hunt or program. The store's secrets and state are in no record folder.
/// Looks at the name only.
pub fn lane_record_dir(store: &Store, rel: &str) -> Res<PathBuf> {
    check_file_path(rel)
        .map_err(|reason| format!("lane file {}: {}", mask_value_str(rel), reason))?;
    record_dir_of(store, &store.root.join(rel)).ok_or_else(|| {
        format!(
            "not a file of a finding, hunt or program: {}",
            mask_value_str(rel)
        )
    })
}

/// [`lane_record_dir`] that is there, and is still a record folder.
fn existing_lane_record(store: &Store, rel: &str) -> Res<PathBuf> {
    let dir = lane_record_dir(store, rel)?;
    std::fs::metadata(&dir)
        .map_err(|e| format!("{}: {}", mask_value_str(rel), os_error_text(&e)))?;
    require_record_dir(store, &dir)?;
    Ok(dir)
}

/// Open a lane input, which links must not lead out of its record folder.
pub fn open_lane_input(store: &Store, rel: &str) -> Res<File> {
    let dir = existing_lane_record(store, rel)?;
    let inner = store.root.join(rel);
    let inner = inner.strip_prefix(&dir).ok().and_then(Path::to_str);
    inner
        .and_then(|inner| open_inside(&dir, inner).ok())
        .map(|(_, file)| file)
        .ok_or_else(|| {
            format!(
                "input {}: not a file inside its record folder",
                mask_value_str(rel)
            )
        })
}

/// Why a file may not be written to a place in a record folder.
#[derive(Debug)]
pub enum Misplaced {
    /// Links lead it out of the folder.
    Outside(String),
    /// No record file can be where it lands.
    Unfit(&'static str),
}

/// Whether a write to `target`, following the links on the way, lands where a
/// record file of the folder `dir` can be.
pub fn check_destination(target: &Path, dir: &Path, label: &str) -> Result<(), Misplaced> {
    let inner = require_inside(target, dir, label).map_err(Misplaced::Outside)?;
    match inner.to_str() {
        Some("") => Ok(()),
        Some(inner) => check_file_path(inner).map(drop).map_err(Misplaced::Unfit),
        None => Err(Misplaced::Unfit("not UTF-8")),
    }
}

/// Refuse a lane output that links would write out of its record folder.
pub fn check_lane_output(store: &Store, rel: &str) -> Res<()> {
    let dir = existing_lane_record(store, rel)?;
    check_destination(&store.root.join(rel), &dir, "lane output").map_err(|misplaced| {
        match misplaced {
            Misplaced::Outside(message) => message,
            Misplaced::Unfit(reason) => {
                format!("lane output {}: {}", mask_value_str(rel), reason)
            }
        }
    })
}

/// [`lock_record`] for every existing record one of these store files is in,
/// in one order so that two writers cannot deadlock.
pub fn lock_records_of<'a>(
    store: &Store,
    files: impl Iterator<Item = &'a Path>,
) -> Res<Vec<FileLock>> {
    let dirs: BTreeSet<PathBuf> = files
        .filter_map(|file| record_dir_of(store, file))
        .filter(|dir| dir.is_dir())
        .collect();
    dirs.iter().map(|dir| lock_record(store, dir)).collect()
}

#[derive(Debug)]
pub enum FileError {
    /// No such record, or no such file in it.
    NotFound(String),
    /// Not a path a record file can have.
    BadPath(&'static str),
    /// Not on the caller's list, or not reachable without a symlink.
    Refused(String),
    /// The file is not what the caller expected; nothing was written.
    Changed {
        current: Option<String>,
    },
    /// The content does not have the hash it was announced with.
    Damaged,
    /// Another writer kept the record lock too long.
    Locked(String),
    Io(io::Error),
}

impl From<io::Error> for FileError {
    fn from(e: io::Error) -> FileError {
        if e.kind() == io::ErrorKind::NotFound {
            return FileError::NotFound("file not found".to_string());
        }
        let not_a_plain_file = e.kind() == io::ErrorKind::InvalidInput
            || matches!(
                e.raw_os_error(),
                Some(libc::ELOOP) | Some(libc::ENOTDIR) | Some(libc::EISDIR)
            );
        if not_a_plain_file {
            return FileError::Refused(
                "the path goes through a symlink, or is not a file below folders".to_string(),
            );
        }
        FileError::Io(e)
    }
}

/// What a record folder holds, seen from outside.
#[derive(Debug, Default)]
pub struct Listing {
    pub files: Vec<FileEntry>,
    /// Links, and what [`is_cache_dir`] and [`is_cache_file`] leave behind.
    pub skipped: Vec<String>,
}

/// Paths below a record folder, sorted; folders are walked, not named.
#[derive(Default)]
struct Walked {
    found: Vec<String>,
    skipped: Vec<String>,
}

/// `folder` is what `above` names below `root`; neither it nor anything in it
/// is reached through a link. `leave_cache` reports cache and links as skipped.
fn walk(
    root: &Path,
    folder: &Dir,
    may_read: &dyn Fn(&[&str]) -> bool,
    leave_cache: bool,
    above: &mut Vec<String>,
    out: &mut Walked,
) -> Result<(), FileError> {
    for name in folder.names()? {
        let Ok(name) = name.into_string() else {
            continue;
        };
        // `None` for a file or a link.
        let child = folder.child(&name).ok();
        let cache = leave_cache
            && match &child {
                Some(child) => {
                    let holds_git = child.names()?.iter().any(|n| n == ".git");
                    is_cache_dir(above, &name, holds_git)
                }
                None => is_cache_file(&name),
            };
        above.push(name);
        let path = above.join("/");
        if let Ok(mut segments) = check_file_path(&path) {
            // Only walk into a folder that could hold a listed file.
            if child.is_some() {
                segments.push("x");
            }
            if may_read(&segments) {
                // An attachment is a link by design.
                let link = leave_cache
                    && child.is_none()
                    && !path.starts_with("attachments/")
                    && std::fs::symlink_metadata(root.join(&path)).is_ok_and(|m| m.is_symlink());
                if cache || link {
                    out.skipped.push(path);
                } else if let Some(child) = &child {
                    walk(root, child, may_read, leave_cache, above, out)?;
                } else {
                    out.found.push(path);
                }
            }
        }
        above.pop();
    }
    Ok(())
}

/// The files of one existing record: in the store, or a copy of one.
pub struct RecordFiles<'a> {
    store: &'a Store,
    kind: RecordKind,
    dir: PathBuf,
}

impl<'a> RecordFiles<'a> {
    pub fn resolve(store: &'a Store, kind: RecordKind, reference: &str) -> Result<Self, FileError> {
        let dir = record_dir(store, kind, reference).map_err(FileError::NotFound)?;
        Ok(RecordFiles { store, kind, dir })
    }

    /// [`RecordFiles::resolve`] for a caller that looks the record up itself,
    /// see [`record_dir_by`].
    pub fn resolve_with(
        store: &'a Store,
        kind: RecordKind,
        find: impl FnOnce(&Store) -> Res<PathBuf>,
    ) -> Result<Self, FileError> {
        let dir = record_dir_by(store, kind, find).map_err(FileError::NotFound)?;
        Ok(RecordFiles { store, kind, dir })
    }

    /// A folder laid out like a record of this kind, such as a working copy.
    /// `store` is where its write locks go.
    pub fn at(store: &'a Store, kind: RecordKind, dir: PathBuf) -> Self {
        RecordFiles { store, kind, dir }
    }

    /// The record folder, links followed.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The record folder below the store root, as [`RECORD_DIR_HEADER`] sends
    /// it.
    pub fn store_path(&self) -> Result<String, FileError> {
        below_tree(self.store, self.kind, &self.dir)
            .and_then(|below| Some(format!("{}/{}", self.kind.store_dir().0, below.to_str()?)))
            .ok_or_else(|| {
                FileError::Refused("the record folder is not under the store".to_string())
            })
    }

    /// Every file that [`RecordFiles::open`] would hand out and that is worth
    /// moving, by path. Cache is not read at all: it can be large.
    pub fn list(&self) -> Result<Listing, FileError> {
        let walked = self.walked(&self.download_list(), true)?;
        let mut files = vec![];
        for path in walked.found {
            match self.open(&path) {
                Ok((_, entry)) => files.push(entry),
                // Not to be read, a link not to be followed, or gone.
                Err(FileError::Refused(_) | FileError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Listing {
            files,
            skipped: walked.skipped,
        })
    }

    fn download_list(&self) -> impl Fn(&[&str]) -> bool {
        let kind = self.kind;
        move |segments| may_access(kind, segments, Access::Download)
    }

    /// Everything but folders that `may_read` allows, links included, unopened.
    pub fn paths(&self, may_read: &dyn Fn(&[&str]) -> bool) -> Result<Vec<String>, FileError> {
        Ok(self.walked(may_read, false)?.found)
    }

    fn walked(
        &self,
        may_read: &dyn Fn(&[&str]) -> bool,
        leave_cache: bool,
    ) -> Result<Walked, FileError> {
        let mut out = Walked::default();
        let root = Dir::open(&self.dir)?;
        walk(
            &self.dir,
            &root,
            may_read,
            leave_cache,
            &mut vec![],
            &mut out,
        )?;
        out.found.sort();
        out.skipped.sort();
        Ok(out)
    }

    /// A file opened for reading at its start, and what it holds.
    pub fn open(&self, path: &str) -> Result<(File, FileEntry), FileError> {
        let mut file = self.open_unhashed(path, &self.download_list())?;
        let (size, sha256) = sha256_reader_hex(&mut file)?;
        file.rewind()?;
        let entry = FileEntry {
            path: path.to_string(),
            size,
            sha256,
        };
        Ok((file, entry))
    }

    /// [`RecordFiles::open`] with the caller's own list of what may be read,
    /// and without reading the content.
    pub fn open_unhashed(
        &self,
        path: &str,
        may_read: &dyn Fn(&[&str]) -> bool,
    ) -> Result<File, FileError> {
        let segments = check_file_path(path).map_err(FileError::BadPath)?;
        if !may_read(&segments) {
            return Err(self.not_allowed("read"));
        }
        self.open_file(&segments)
    }

    fn not_allowed(&self, verb: &str) -> FileError {
        FileError::Refused(format!(
            "not a file of a {} that can be {}",
            self.kind.name(),
            verb
        ))
    }

    /// Below the record folder with no link on the way, except an attachment,
    /// whose link must lead back inside it.
    fn open_file(&self, segments: &[&str]) -> Result<File, FileError> {
        let root = Dir::open(&self.dir)?;
        if self.kind == RecordKind::Finding && segments.first() == Some(&"attachments") {
            root.child("attachments")?;
            let path = segments.join("/");
            let link = std::fs::symlink_metadata(self.dir.join(&path))?;
            if !link.file_type().is_symlink() {
                return Err(FileError::Refused("not an attachment link".to_string()));
            }
            return open_inside(&self.dir, &path)
                .map(|(_, file)| file)
                .map_err(FileError::Refused);
        }
        Ok(root.open_rel(segments)?)
    }

    /// Hash of the file as it is now, `None` when there is none.
    pub fn current_hash(&self, segments: &[&str]) -> Result<Option<String>, FileError> {
        match Dir::open(&self.dir)?.open_rel(segments) {
            Ok(mut file) => Ok(Some(sha256_reader_hex(&mut file)?.1)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Make [`VIDEO_LINK`] in a finding that has its final video.
    pub fn link_video(&self) -> Result<(), FileError> {
        let video = self.dir.join(FINAL_VIDEO);
        if self.kind != RecordKind::Finding
            || !video.is_file()
            || require_inside(&video, &self.dir, "final video").is_err()
        {
            return Ok(());
        }
        // Whatever already holds the name is left as it is.
        match Dir::open(&self.dir)?.symlink(FINAL_VIDEO, VIDEO_LINK) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn expect(&self, segments: &[&str], expected: &Precondition) -> Result<bool, FileError> {
        let current = self.current_hash(segments)?;
        if !expected.holds(current.as_deref()) {
            return Err(FileError::Changed { current });
        }
        Ok(current.is_some())
    }

    /// Start writing one file. `may_write` is the caller's list, asked about a
    /// path already known to stay in the folder. The content goes into the
    /// returned [`Upload`]; nothing is replaced until [`Upload::finish`].
    pub fn begin_write(
        &self,
        path: &str,
        may_write: impl FnOnce(&[&str]) -> bool,
        expected: Precondition,
    ) -> Result<Upload<'_>, FileError> {
        let segments = check_file_path(path).map_err(FileError::BadPath)?;
        if !may_write(&segments) {
            return Err(self.not_allowed("written"));
        }
        // Refused before any content is sent, and checked again in `finish`.
        self.expect(&segments, &expected)?;
        let mut parent = Dir::open(&self.dir)?;
        for folder in &segments[..segments.len() - 1] {
            parent = parent.create_child(folder)?;
        }
        Ok(Upload {
            record: self,
            path: path.to_string(),
            expected,
            content: Sha256Writer::new(parent.temp()?),
            size: 0,
        })
    }
}

/// A file being written beside its destination; dropped unfinished, it is gone.
pub struct Upload<'a> {
    record: &'a RecordFiles<'a>,
    path: String,
    expected: Precondition,
    content: Sha256Writer<TempFile>,
    size: u64,
}

impl Write for Upload<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.content.write(buf)?;
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.content.flush()
    }
}

/// What [`Upload::finish`] did.
pub struct Written {
    pub entry: FileEntry,
    /// There was no file under this path before.
    pub created: bool,
}

impl Upload<'_> {
    /// Give the new content the permissions of the file it replaces.
    pub fn set_permissions(&mut self, permissions: std::fs::Permissions) -> io::Result<()> {
        self.content.get_ref().file.set_permissions(permissions)
    }

    /// Put the content in place: it must have the announced hash, and under
    /// the record lock the file must still be what the caller expected.
    pub fn finish(self, sha256: &str) -> Result<Written, FileError> {
        Ok(self.finish_then(sha256, || ())?.0)
    }

    /// [`Upload::finish`], then `after` before another writer of the record
    /// can change the file.
    pub fn finish_then<T>(
        self,
        sha256: &str,
        after: impl FnOnce() -> T,
    ) -> Result<(Written, T), FileError> {
        let (temp, hash) = self.content.finish();
        if hash != sha256 {
            return Err(FileError::Damaged);
        }
        let record = self.record;
        let segments: Vec<&str> = self.path.split('/').collect();
        let _lock = lock_record(record.store, &record.dir).map_err(FileError::Locked)?;
        let replaced = record.expect(&segments, &self.expected)?;
        let name = segments.last().copied().unwrap_or_default();
        temp.persist(Path::new(name))?;
        if self.path == FINAL_VIDEO {
            record.link_video()?;
        }
        let written = Written {
            entry: FileEntry {
                path: self.path,
                size: self.size,
                sha256: hash,
            },
            created: !replaced,
        };
        Ok((written, after()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(name: &str, file: &str) -> Store {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/record-files")
            .join(format!("{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        std::fs::write(root.join(file), "old").unwrap();
        Store::new(std::fs::canonicalize(root).unwrap())
    }

    fn hunt<'a>(store: &'a Store) -> RecordFiles<'a> {
        RecordFiles {
            store,
            kind: RecordKind::Hunt,
            dir: store.root.join("hunts/h"),
        }
    }

    /// The predicate runs after a name is listed and before the file is looked
    /// at, so it can take the file away at that point.
    #[test]
    fn a_file_removed_during_the_walk_does_not_fail_it() {
        let store = store_with("vanish", "hunts/h/notes.md");
        let record = hunt(&store);
        let remove_then_allow = |_: &[&str]| {
            std::fs::remove_file(record.dir.join("notes.md")).unwrap();
            true
        };
        let walked = record.walked(&remove_then_allow, true);
        assert!(walked.is_ok(), "{:?}", walked.err());
    }

    #[test]
    fn a_folder_removed_during_the_walk_does_not_fail_it() {
        let store = store_with("vanish-folder", "hunts/h/sub/notes.md");
        let record = hunt(&store);
        let remove_then_allow = |segments: &[&str]| {
            if segments.first() == Some(&"sub") {
                let _ = std::fs::remove_dir_all(record.dir.join("sub"));
            }
            true
        };
        let walked = record.walked(&remove_then_allow, true);
        assert!(walked.is_ok(), "{:?}", walked.err());
    }

    /// A caller with a narrower list than `/files/` gets only what it allows,
    /// and cannot widen what a path may be.
    #[test]
    fn the_write_list_is_the_callers() {
        let store = store_with("list", "hunts/h/notes.md");
        let record = hunt(&store);
        let only_notes = |segments: &[&str]| segments == ["notes.md"];
        let absent = || Precondition::Absent;
        assert!(matches!(
            record.begin_write("other.md", only_notes, absent()),
            Err(FileError::Refused(_))
        ));
        assert!(matches!(
            record.begin_write("../x", |_| true, absent()),
            Err(FileError::BadPath(_))
        ));
        let mut upload = record
            .begin_write(
                "notes.md",
                only_notes,
                Precondition::Sha256(sha256_hex(b"old")),
            )
            .unwrap();
        upload.write_all(b"new").unwrap();
        let written = upload.finish(&sha256_hex(b"new")).unwrap();
        assert!(!written.created);
        assert_eq!(written.entry.size, 3);
    }

    #[test]
    fn a_change_made_during_the_upload_wins() {
        let store = store_with("race", "hunts/h/notes.md");
        let record = hunt(&store);
        let mut upload = record
            .begin_write(
                "notes.md",
                |_| true,
                Precondition::Sha256(sha256_hex(b"old")),
            )
            .unwrap();
        upload.write_all(b"mine").unwrap();
        std::fs::write(record.dir.join("notes.md"), "theirs").unwrap();
        match upload.finish(&sha256_hex(b"mine")) {
            Err(FileError::Changed { current }) => {
                assert_eq!(current, Some(sha256_hex(b"theirs")))
            }
            _ => panic!("overwrote a newer file"),
        }
        assert_eq!(
            std::fs::read(record.dir.join("notes.md")).unwrap(),
            b"theirs"
        );
        assert_eq!(std::fs::read_dir(&record.dir).unwrap().count(), 1);
    }

    #[test]
    fn store_files_belong_to_their_record_folder() {
        let store = Store::new(PathBuf::from("/s"));
        for (file, dir) in [
            (
                "/s/findings/p/h/slug/NOTES.md",
                Some("/s/findings/p/h/slug"),
            ),
            ("/s/hunts/h/a/b", Some("/s/hunts/h")),
            ("/s/programs/p/h/notes.md", Some("/s/programs/p/h")),
            ("/s/findings/p/h/slug", None),
            ("/s/lanes/h/x", None),
            ("/elsewhere/findings/p/h/slug/x", None),
        ] {
            assert_eq!(
                record_dir_of(&store, Path::new(file)),
                dir.map(PathBuf::from),
                "{file}"
            );
        }
    }
}
