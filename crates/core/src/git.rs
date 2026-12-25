use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use crate::record_files::lock_repo;
use crate::record_files::require_own_git_dir;
use crate::store::Store;
use crate::util::*;

pub fn git_line(repo: &Path, args: &[&str]) -> Res<String> {
    let stdout = git_output(repo, args, None)?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

/// Run git in `repo`, with `input` on its stdin, and return its stdout as is.
fn git_output(repo: &Path, args: &[&str], input: Option<&[u8]>) -> Res<Vec<u8>> {
    let failed = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::NotFound {
            return "git is not installed".to_string();
        }
        format!(
            "git {} failed in {}: {}",
            args.join(" "),
            repo.display(),
            os_error_text(&e)
        )
    };
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    // Git reads a list from stdin to its end before it answers. One that
    // stops early says why in its exit status.
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(input);
    }
    let output = child.wait_with_output().map_err(failed)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let m = stderr.trim();
        let message = if !m.is_empty() {
            m.to_string()
        } else {
            stdout.trim().to_string()
        };
        return zb_err(format!(
            "git {} failed in {}: {}",
            args.join(" "),
            repo.display(),
            message
        ));
    }
    Ok(output.stdout)
}

/// A folder of the store that zb may run a writing git in: its `.git` is a
/// directory of its own (or not there yet), and no other zb writer holds it.
pub struct Repo {
    dir: PathBuf,
    _lock: FileLock,
}

impl Repo {
    pub fn lock(store: &Store, dir: &Path) -> Res<Repo> {
        require_own_git_dir(dir)?;
        Ok(Repo {
            dir: dir.to_path_buf(),
            _lock: lock_repo(store, dir)?,
        })
    }

    pub fn has_git(&self) -> bool {
        self.dir.join(".git").exists()
    }

    /// Write the ignore file and make the repository, each only if needed.
    /// Returns what was done.
    pub fn setup(&self, ignore: &str) -> Res<Vec<&'static str>> {
        let mut done = vec![];
        let path = self.dir.join(".gitignore");
        if !path.exists() {
            atomic_write(&path, ignore)?;
            done.push("wrote .gitignore");
        } else if std::fs::read_to_string(&path).unwrap_or_default() != ignore {
            atomic_write(&path, ignore)?;
            done.push("updated .gitignore");
        }
        if !self.has_git() {
            git_line(&self.dir, &["-c", "init.defaultBranch=main", "init", "-q"])?;
            done.push("initialized git repo");
        }
        Ok(done)
    }

    /// Let a push over `/git/` update the working tree.
    pub fn accept_pushes(&self) -> Res<()> {
        git_line(
            &self.dir,
            &["config", "receive.denyCurrentBranch", "updateInstead"],
        )
        .map(|_| ())
    }

    /// Run git on paths taken as they are written. Without a repository of its
    /// own, git would act on the one above, such as the store's.
    fn paths_git(&self, args: &[&str], input: Option<&[u8]>) -> Res<Vec<u8>> {
        if !self.has_git() {
            return zb_err(format!("{} is not a git repository", self.dir.display()));
        }
        git_output(&self.dir, &[&["--literal-pathspecs"], args].concat(), input)
    }

    /// Whether `path` is in a folder that has a `.git` of its own.
    fn in_nested_repo(&self, path: &[u8]) -> bool {
        path.iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'/')
            .any(|(end, _)| {
                let folder = self.dir.join(OsStr::from_bytes(&path[..end]));
                std::fs::symlink_metadata(folder.join(".git")).is_ok()
            })
    }

    /// Stage what changed under `specs`, except nested repositories, and
    /// return every staged path under them. The rest is left as it is.
    pub fn stage(&self, specs: &[&str]) -> Res<Vec<Vec<u8>>> {
        let status = [
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--",
        ];
        let status = self.paths_git(&[&status[..], specs].concat(), None)?;
        if status.is_empty() {
            return Ok(vec![]);
        }
        // `XY path`: a blank Y has nothing left to stage.
        let changed: Vec<&[u8]> = nul_list(&status)
            .filter(|entry| entry.len() > 3 && entry[1] != b' ')
            .map(|entry| &entry[3..])
            .filter(|path| !self.in_nested_repo(path))
            .collect();
        if !changed.is_empty() {
            let add = ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"];
            self.paths_git(&add, Some(&changed.join(&0)))?;
        }
        let staged = [
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "--",
        ];
        let staged = self.paths_git(&[&staged[..], specs].concat(), None)?;
        Ok(nul_list(&staged).map(<[u8]>::to_vec).collect())
    }

    /// Commit these staged paths, and nothing else, under zb's own identity.
    pub fn commit(&self, paths: &[Vec<u8>], subject: &str, body: &str) -> Res<()> {
        // Git reads an empty list as "everything staged".
        if paths.is_empty() {
            return Ok(());
        }
        let args = [
            "-c",
            "user.name=zubug",
            "-c",
            "user.email=zubug@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            subject,
            "-m",
            body,
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        self.paths_git(&args, Some(&paths.join(&0))).map(|_| ())
    }
}

fn nul_list(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
}

pub fn form_backup_files(dir: &Path) -> Vec<String> {
    fn is_form_backup(name: &str) -> bool {
        name.strip_prefix("FORM.v")
            .and_then(|rest| rest.strip_suffix(".md"))
            .map(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false)
    }
    let mut out = vec![];
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_form_backup(&name) {
                out.push(name);
            }
        }
    }
    out.sort();
    out
}
