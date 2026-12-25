use std::path::Path;
use std::process::Command;

use crate::record_files::require_own_git_dir;
use crate::util::*;

pub fn git_line(repo: &Path, args: &[&str]) -> Res<String> {
    let output = match Command::new("git").arg("-C").arg(repo).args(args).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err("git is not installed")
        }
        Err(e) => {
            return zb_err(format!(
                "git {} failed in {}: {}",
                args.join(" "),
                repo.display(),
                os_error_text(&e)
            ))
        }
    };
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
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub const FINDING_GITIGNORE: &str = "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n";

pub fn finding_git_init(directory: &Path) -> Res<Vec<String>> {
    require_own_git_dir(directory)?;
    let mut notes: Vec<String> = vec![];
    let ignore = directory.join(".gitignore");
    if !ignore.exists() {
        atomic_write(&ignore, FINDING_GITIGNORE)?;
        notes.push("wrote .gitignore".to_string());
    } else {
        let current = std::fs::read_to_string(&ignore).unwrap_or_default();
        if current != FINDING_GITIGNORE {
            atomic_write(&ignore, FINDING_GITIGNORE)?;
            notes.push("updated .gitignore to the zb whitelist".to_string());
        }
    }
    if !directory.join(".git").exists() {
        git_line(directory, &["-c", "init.defaultBranch=main", "init", "-q"])?;
        notes.push("initialized git repo".to_string());
    }
    if directory.join(".git").exists() {
        git_line(
            directory,
            &["config", "receive.denyCurrentBranch", "updateInstead"],
        )?;
    }
    Ok(notes)
}

/// Commit under zb's own identity: everything staged, or `only` these paths.
pub fn zubug_commit(dir: &Path, subject: &str, body: &str, only: &[&str]) -> Res<()> {
    let mut args = vec![
        "--literal-pathspecs",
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
    ];
    if !only.is_empty() {
        args.push("--");
        args.extend(only);
    }
    git_line(dir, &args).map(|_| ())
}

/// Commit one file of a finding as it is on disk; whatever else is staged or
/// changed stays that way. Nothing to commit is not an error.
pub fn commit_file(dir: &Path, path: &str, subject: &str, body: &str) -> Res<()> {
    require_own_git_dir(dir)?;
    if !dir.join(".git").exists() {
        finding_git_init(dir)?;
    }
    // Exit 0 means ignored. `./` keeps a leading `:` from being pathspec magic.
    if git_line(dir, &["check-ignore", "-q", "--", &format!("./{path}")]).is_ok() {
        return zb_err("not in the finding's history: its .gitignore leaves this file out");
    }
    git_line(dir, &["--literal-pathspecs", "add", "--", path])?;
    let staged = ["diff", "--cached", "--name-only", "--", path];
    if git_line(dir, &[&["--literal-pathspecs"], &staged[..]].concat())?.is_empty() {
        return Ok(());
    }
    zubug_commit(dir, subject, body, &[path])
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
