//! File access below one trusted folder. [`Dir`] never follows a symlink, so a
//! link planted or swapped under it cannot lead anywhere else.
//! [`require_inside`] and [`open_inside`] follow links, then refuse a path
//! that they led out of the folder.

use std::ffi::CStr;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::io::{self};
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use libc::__errno_location as errno_location;
#[cfg(not(target_os = "linux"))]
use libc::__error as errno_location;

use crate::files::check_file_path;
use crate::util::*;

/// The stat data of one entry in a folder, without following links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryStat {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime: i64,
    pub mtime_nsec: i64,
    pub ctime: i64,
    pub ctime_nsec: i64,
    pub mode: u32,
}

impl EntryStat {
    pub fn from_metadata(meta: &std::fs::Metadata) -> EntryStat {
        use std::os::unix::fs::MetadataExt;
        EntryStat {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.size(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            mode: meta.mode(),
        }
    }

    #[allow(clippy::unnecessary_cast)]
    fn from_stat(stat: &libc::stat) -> EntryStat {
        EntryStat {
            dev: stat.st_dev as u64,
            ino: stat.st_ino as u64,
            size: stat.st_size as u64,
            mtime: stat.st_mtime as i64,
            mtime_nsec: stat.st_mtime_nsec as i64,
            ctime: stat.st_ctime as i64,
            ctime_nsec: stat.st_ctime_nsec as i64,
            mode: stat.st_mode as u32,
        }
    }

    pub fn is_symlink(&self) -> bool {
        (self.mode & libc::S_IFMT) == libc::S_IFLNK
    }
}

/// An open folder.
pub struct Dir(File);

impl Dir {
    /// `path` is trusted and may itself go through links.
    pub fn open(path: &Path) -> io::Result<Dir> {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)
            .map(Dir)
    }

    fn open_at(&self, name: &str, flags: libc::c_int) -> io::Result<File> {
        // A name with a separator would be resolved past this folder.
        if name.contains('/') || name == ".." {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = c_path(Path::new(name))?;
        let flags = flags | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `name` is NUL-terminated and the descriptor is checked
        // before `File` takes ownership of it.
        let fd = unsafe { libc::openat(self.0.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub fn child(&self, name: &str) -> io::Result<Dir> {
        self.open_at(name, libc::O_DIRECTORY).map(Dir)
    }

    /// A second handle to this folder.
    pub fn try_clone(&self) -> io::Result<Dir> {
        self.0.try_clone().map(Dir)
    }

    /// Open a folder below this one, refusing a link on the way.
    pub fn open_dir_rel(&self, segments: &[&str]) -> io::Result<Dir> {
        let mut dir = self.try_clone()?;
        for name in segments {
            dir = dir.child(name)?;
        }
        Ok(dir)
    }

    /// The stat data of `name` in this folder, without following a link.
    /// `None` when the entry is not there.
    pub fn entry_stat(&self, name: &str) -> io::Result<Option<EntryStat>> {
        let c_name = c_path(Path::new(name))?;
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: both the descriptor and the name are valid here.
        let rc = unsafe {
            libc::fstatat(
                self.0.as_raw_fd(),
                c_name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc == 0 {
            return Ok(Some(EntryStat::from_stat(&stat)));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(None);
        }
        Err(error)
    }

    /// Whether `name` in this folder is a symbolic link, without following it.
    /// A missing entry is `false`.
    pub fn is_symlink(&self, name: &str) -> io::Result<bool> {
        Ok(self.entry_stat(name)?.is_some_and(|stat| stat.is_symlink()))
    }

    /// [`Dir::child`], making the folder when it is not there.
    pub fn create_child(&self, name: &str) -> io::Result<Dir> {
        let c_name = c_path(Path::new(name))?;
        // SAFETY: `c_name` is NUL-terminated; `child` checks what is there.
        let made = unsafe { libc::mkdirat(self.0.as_raw_fd(), c_name.as_ptr(), 0o755) };
        if made != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        self.child(name)
    }

    /// A regular file in this folder.
    pub fn file(&self, name: &str) -> io::Result<File> {
        // Non-blocking, so opening a pipe cannot hang.
        let file = self.open_at(name, libc::O_NONBLOCK)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        Ok(file)
    }

    /// The names in this folder, read from the open folder and not from its
    /// path.
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        // A descriptor of its own: reading moves it and `closedir` closes it.
        // SAFETY: a NUL-terminated name; the descriptor is checked below.
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                c".".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the stream takes the descriptor, but only when it opens.
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: still ours, and closed once.
            unsafe { libc::close(fd) };
            return Err(error);
        }
        let mut names = vec![];
        let end = loop {
            // Only errno tells the end of the folder from a failed read.
            // SAFETY: errno of this thread; `stream` is open.
            let entry = unsafe {
                *errno_location() = 0;
                libc::readdir(stream)
            };
            if entry.is_null() {
                break io::Error::last_os_error();
            }
            // SAFETY: `d_name` is NUL-terminated and copied before the next read.
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                names.push(OsStr::from_bytes(name).to_os_string());
            }
        };
        // SAFETY: an open stream that is not used again.
        unsafe { libc::closedir(stream) };
        match end.raw_os_error() {
            Some(0) => Ok(names),
            _ => Err(end),
        }
    }

    /// The regular file at a path below this folder.
    pub fn open_rel(&self, segments: &[&str]) -> io::Result<File> {
        match segments {
            [] => Err(io::ErrorKind::InvalidInput.into()),
            [name] => self.file(name),
            [first, rest @ ..] => self.child(first)?.open_rel(rest),
        }
    }

    pub fn temp(&self) -> io::Result<TempFile> {
        TempFile::create(Some(self.0.try_clone()?), Path::new(""))
    }

    /// Fails when anything is already there under `name`.
    pub fn symlink(&self, target: &str, name: &str) -> io::Result<()> {
        let target = c_path(Path::new(target))?;
        let name = c_path(Path::new(name))?;
        // SAFETY: both strings are NUL-terminated.
        if unsafe { libc::symlinkat(target.as_ptr(), self.0.as_raw_fd(), name.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The canonical form of the deepest existing part of a path, without creating
/// anything. Refused when links lead it out of `base`; what does not exist yet
/// has no link to follow. Returns that part relative to `base`.
pub fn require_inside(path: &Path, base: &Path, label: &str) -> Res<PathBuf> {
    let base_canon = std::fs::canonicalize(base)
        .map_err(|e| format!("{} {}: {}", label, base.display(), os_error_text(&e)))?;
    let mut current = path;
    while !current.exists() {
        current = current
            .parent()
            .ok_or_else(|| format!("no existing ancestor for {}", path.display()))?;
    }
    let reached = std::fs::canonicalize(current)
        .map_err(|e| format!("{}: {}", current.display(), os_error_text(&e)))?;
    match reached.strip_prefix(&base_canon) {
        Ok(inner) => Ok(inner.to_path_buf()),
        Err(_) => zb_err(format!(
            "{} escapes {}: {}",
            label,
            base.display(),
            path.display()
        )),
    }
}

/// The content of a file of a record folder, for a report, a view or a check.
/// Links are followed only while they stay in the folder; one that leads out is
/// an error of kind `PermissionDenied`.
pub fn read_within(dir: &Path, rel: &str) -> io::Result<Vec<u8>> {
    let base = std::fs::canonicalize(dir)?;
    let path = std::fs::canonicalize(base.join(rel))?;
    let leads_out = || io::Error::new(io::ErrorKind::PermissionDenied, "leads out of its folder");
    let inner = path.strip_prefix(&base).ok().and_then(Path::to_str);
    let segments = inner
        .and_then(|inner| check_file_path(inner).ok())
        .ok_or_else(leads_out)?;
    let mut data = Vec::new();
    Dir::open(&base)?
        .open_rel(&segments)?
        .read_to_end(&mut data)?;
    Ok(data)
}

/// [`read_within`] as text.
pub fn read_text_within(dir: &Path, rel: &str) -> io::Result<String> {
    String::from_utf8(read_within(dir, rel)?).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        )
    })
}

/// Open a file that another machine named: a relative path is read from `dir`,
/// and what the path leads to must be a file inside it. Returns the file's
/// canonical path too.
pub fn open_inside(dir: &Path, given: &str) -> Res<(PathBuf, File)> {
    let open = || {
        let base = std::fs::canonicalize(dir).ok()?;
        let path = std::fs::canonicalize(base.join(given)).ok()?;
        let segments = check_file_path(path.strip_prefix(&base).ok()?.to_str()?).ok()?;
        let file = Dir::open(&base).ok()?.open_rel(&segments).ok()?;
        Some((path, file))
    };
    open().ok_or_else(|| {
        format!(
            "{}: not a file inside the finding folder",
            path_text_str(given)
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::symlink;

    use super::*;

    /// `<base>/record` with a secret beside it.
    fn fixture(name: &str) -> PathBuf {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/confined")
            .join(format!("{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("record/sub")).unwrap();
        std::fs::write(base.join("secret"), "secret").unwrap();
        std::fs::write(base.join("record/sub/file"), "inside").unwrap();
        base
    }

    #[test]
    fn links_below_the_folder_are_not_followed() {
        let base = fixture("links");
        let record = base.join("record");
        symlink(&base, record.join("up")).unwrap();
        symlink(base.join("secret"), record.join("leaf")).unwrap();
        let dir = Dir::open(&record).unwrap();
        assert!(dir.open_rel(&["sub", "file"]).is_ok());
        assert!(dir.open_rel(&["up", "secret"]).is_err());
        assert!(dir.open_rel(&["leaf"]).is_err());
        assert!(dir.open_rel(&["..", "secret"]).is_err());
        assert!(dir.open_rel(&["sub/../..", "secret"]).is_err());
        assert!(dir.child("up").is_err());
        assert!(dir.create_child("up").is_err());
        assert!(dir.symlink("x", "leaf").is_err());
    }

    #[test]
    fn an_open_folder_lists_itself_after_its_path_becomes_a_link() {
        let base = fixture("names");
        let record = base.join("record");
        let dir = Dir::open(&record).unwrap().child("sub").unwrap();
        std::fs::rename(record.join("sub"), record.join("moved")).unwrap();
        symlink(&base, record.join("sub")).unwrap();
        assert_eq!(dir.names().unwrap(), ["file"]);
    }

    #[test]
    fn a_dropped_temp_file_is_removed_and_a_persisted_one_replaces() {
        let base = fixture("temp");
        let record = base.join("record");
        let dir = Dir::open(&record).unwrap();
        drop(dir.temp().unwrap());
        assert_eq!(std::fs::read_dir(&record).unwrap().count(), 1);
        let mut temp = dir.temp().unwrap();
        temp.file.write_all(b"new").unwrap();
        temp.persist(Path::new("name")).unwrap();
        let mut text = String::new();
        dir.file("name").unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "new");
        assert_eq!(std::fs::read_dir(&record).unwrap().count(), 2);
    }

    #[test]
    fn a_named_file_must_end_up_inside() {
        let base = fixture("inside");
        let record = base.join("record");
        symlink("sub/file", record.join("good")).unwrap();
        symlink(base.join("secret"), record.join("bad")).unwrap();
        let inside = std::fs::canonicalize(record.join("sub/file")).unwrap();
        for given in ["sub/file", "good", inside.to_str().unwrap()] {
            assert_eq!(open_inside(&record, given).unwrap().0, inside, "{given}");
        }
        for given in [
            "bad",
            "../secret",
            "sub",
            "missing",
            "",
            "/etc/passwd",
            "~/x",
        ] {
            let error = open_inside(&record, given).unwrap_err();
            assert!(error.contains("not a file inside"), "{given}: {error}");
        }
    }
}
