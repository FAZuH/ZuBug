//! File access below one trusted folder that never follows a symlink, so a
//! link planted or swapped under it cannot lead anywhere else.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::files::check_file_path;
use crate::util::*;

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
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::fs::symlink;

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
