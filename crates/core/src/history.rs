//! What goes into the git histories of a store. Each finding has a repository.
//! With `history.track=documents` the store root has one too, for the other
//! documents, and `zb serve` commits after each write.

use std::path::Path;

use serde_json::Value;

use crate::files::RecordKind;
use crate::files::BUILD_DIR_NAMES;
use crate::files::VIDEO_LINK;
use crate::git::git_line;
use crate::git::Repo;
use crate::record_files::require_own_git_dir;
use crate::record_files::require_record_dir;
use crate::store::Store;
use crate::util::*;

pub const TRACK_KEY: &str = "history.track";

/// What `zb finding commit` records, and all that the default ignore file lets
/// into a finding's history.
pub const FINDING_FILES: [&str; 4] = [".gitignore", "FORM.md", "NOTES.md", VIDEO_LINK];
/// The ignore file of a finding with the default key.
pub const FINDING_GITIGNORE: &str = "/*\n!/.gitignore\n!/FORM.md\n!/NOTES.md\n!/POC.mp4\n";
/// What the server records in a finding with `documents`.
const FINDING_DOCUMENTS: [&str; 3] = [".gitignore", ".scratch", "attachments"];
/// What the store's own repository holds: nothing outside these.
const STORE_DOCUMENTS: [&str; 5] = [".gitignore", "hunts", "programs", "archive", "wiki-notes"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Track {
    /// Only the findings, only what `zb finding commit` records.
    #[default]
    Finding,
    Documents,
}

impl Track {
    pub fn name(self) -> &'static str {
        match self {
            Track::Finding => "finding",
            Track::Documents => "documents",
        }
    }

    pub fn parse(text: &str) -> Res<Track> {
        [Track::Finding, Track::Documents]
            .into_iter()
            .find(|track| track.name() == text)
            .ok_or_else(|| format!("{TRACK_KEY} must be finding or documents"))
    }

    pub fn of_config(config: &Value) -> Res<Track> {
        let history = match config.get("history") {
            None | Some(Value::Null) => return Ok(Track::default()),
            Some(Value::Object(history)) => history,
            Some(_) => return zb_err("history must be an object"),
        };
        match history.get("track") {
            None => Ok(Track::default()),
            Some(track) => Track::parse(track.as_str().unwrap_or_default()),
        }
    }

    pub fn of_store(store: &Store) -> Res<Track> {
        let path = store.root.join("config.json");
        if !path.is_file() {
            return Ok(Track::default());
        }
        Track::of_config(&read_json(&path)?)
    }

    fn finding_ignore(self) -> String {
        match self {
            Track::Finding => FINDING_GITIGNORE.to_string(),
            // The evidence package is made again from `evidence/`.
            Track::Documents => format!("{}/.scratch/*-evidence.zip*\n", cache_ignores()),
        }
    }
}

/// The ignore lines for what is cache, see [`crate::files::is_cache_dir`] and
/// [`crate::files::is_cache_file`]. Folders with a `.git` cannot be named here;
/// [`Repo::stage`] leaves them out.
fn cache_ignores() -> String {
    let mut out = String::new();
    for name in BUILD_DIR_NAMES {
        out.push_str(&format!("{name}/\n!**/evidence/**/{name}/\n"));
    }
    out.push_str("raw.mp4\n*.tmp\n!*.tmp/\n.zb-tmp-*\n");
    out
}

fn store_ignore() -> String {
    let mut out = "/*\n".to_string();
    for name in STORE_DOCUMENTS {
        let folder = if name.starts_with('.') { "" } else { "/" };
        out.push_str(&format!("!/{name}{folder}\n"));
    }
    out.push_str(&cache_ignores());
    // A record folder may be named like a build folder.
    for kind in [RecordKind::Hunt, RecordKind::Program] {
        let (tree, depth) = kind.store_dir();
        for level in 1..=depth {
            out.push_str(&format!("!/{tree}{}/\n", "/*".repeat(level)));
        }
    }
    out
}

/// Make the repository of a finding, or bring its ignore file up to date.
pub fn finding_git_init(store: &Store, dir: &Path) -> Res<Vec<&'static str>> {
    init_finding(store, &Repo::lock(store, dir)?)
}

fn init_finding(store: &Store, repo: &Repo) -> Res<Vec<&'static str>> {
    let done = repo.setup(&Track::of_store(store)?.finding_ignore())?;
    repo.accept_pushes()?;
    Ok(done)
}

/// The message line that marks the commit made with a new finding. It holds
/// starting text that nobody chose to record.
const CREATION_MARK: &str = "kind: create";

/// Commit the files a new finding starts with, in the repository made for it.
/// A history of those files that is already there gets nothing added.
pub fn commit_new_finding(store: &Store, dir: &Path, reference: &str) -> Res<()> {
    let repo = Repo::lock(store, dir)?;
    if has_commit_of_files(dir, &[]) {
        return Ok(());
    }
    let staged = repo.stage(&FINDING_FILES)?;
    let body = format!("{CREATION_MARK}\nfinding: {reference}");
    repo.commit(&staged, "create: new finding", &body)
}

/// `./path` with pathspec wildcards escaped, so git names that one path.
fn literal_pathspec(path: &str) -> String {
    let mut out = String::from("./");
    for ch in path.chars() {
        if matches!(ch, '*' | '?' | '[' | ']') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Whether the finding's ignore file leaves `path` out of its history.
pub fn git_ignored(dir: &Path, path: &str) -> bool {
    // Exit 0 means ignored. check-ignore refuses pathspec magic, so the
    // wildcards a file name may hold are escaped instead.
    let pathspec = literal_pathspec(path);
    git_line(dir, &["check-ignore", "-q", "--", &pathspec]).is_ok()
}

/// Whether `path` is untracked or differs from the finding's last commit.
pub fn uncommitted_file(dir: &Path, path: &str) -> Res<bool> {
    let pathspec = format!("./{path}");
    let status = [
        "--literal-pathspecs",
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--",
        &pathspec,
    ];
    Ok(!git_line(dir, &status)?.trim().is_empty())
}

/// Commit one file of a finding as it is on disk; whatever else is staged or
/// changed stays that way. Nothing to commit is not an error.
pub fn commit_file(
    store: &Store,
    repo: &Repo,
    dir: &Path,
    path: &str,
    subject: &str,
    body: &str,
) -> Res<()> {
    if !repo.has_git() {
        init_finding(store, repo)?;
    }
    if git_ignored(dir, path) {
        return zb_err("not in the finding's history: its .gitignore leaves this file out");
    }
    let staged = repo.stage(&[path])?;
    repo.commit(&staged, subject, body)
}

/// Whether FORM.md, NOTES.md or POC.mp4 is in a commit that `filter` lets
/// through.
fn has_commit_of_files(dir: &Path, filter: &[&str]) -> bool {
    let log = ["log", "-1", "--format=%h"];
    let args = [&log[..], filter, &["--"], &FINDING_FILES[1..]].concat();
    git_line(dir, &args).is_ok_and(|commit| !commit.is_empty())
}

/// How many of [`FINDING_FILES`] are changed since they were last committed. A
/// finding where nobody chose to commit them has none: neither the creation
/// commit nor the server's commits count.
pub fn uncommitted_files(dir: &Path) -> usize {
    let creation = format!("--grep=^{CREATION_MARK}$");
    if !has_commit_of_files(dir, &["--invert-grep", &creation]) {
        return 0;
    }
    let status = ["status", "--porcelain", "--"];
    git_line(dir, &[&status[..], &FINDING_FILES].concat())
        .map_or(0, |status| status.lines().count())
}

/// With `history.track=documents`: set up the repositories of the store and
/// commit the documents that are not committed yet. A repository that cannot
/// be written is warned about and does not stop the others.
pub fn update(store: &Store, via: &str) {
    let warn = |why: String| eprintln!("zb: warning: history: {why}");
    match Track::of_store(store) {
        Ok(Track::Documents) => {}
        Ok(Track::Finding) => return,
        Err(why) => return warn(why),
    }
    if let Err(why) = update_store(store, via) {
        warn(why);
    }
    match store.record_paths("finding") {
        Ok(findings) => {
            for dir in findings.iter().filter(|dir| dir.is_dir()) {
                if let Err(why) = update_finding(store, dir, via) {
                    warn(why);
                }
            }
        }
        Err(why) => warn(why),
    }
}

fn update_store(store: &Store, via: &str) -> Res<()> {
    require_own_git_dir(&store.root).map_err(|_| {
        format!(
            "{}/.git is a symlink or a file, not a directory, so zb does not run git here",
            store.root.display()
        )
    })?;
    let repo = Repo::lock(store, &store.root)?;
    repo.setup(&store_ignore())?;
    commit_documents(&repo, &STORE_DOCUMENTS, None, via)
}

fn update_finding(store: &Store, dir: &Path, via: &str) -> Res<()> {
    require_record_dir(store, dir)?;
    let repo = Repo::lock(store, dir)?;
    if !repo.setup(&Track::Documents.finding_ignore())?.is_empty() {
        repo.accept_pushes()?;
    }
    let mut names: Vec<_> = dir
        .iter()
        .rev()
        .take(3)
        .map(|n| n.to_string_lossy())
        .collect();
    names.reverse();
    commit_documents(&repo, &FINDING_DOCUMENTS, Some(&names.join("/")), via)
}

fn commit_documents(repo: &Repo, specs: &[&str], finding: Option<&str>, via: &str) -> Res<()> {
    let staged = repo.stage(specs)?;
    let mut body = vec!["kind: history".to_string()];
    body.extend(finding.map(|reference| format!("finding: {reference}")));
    body.push(format!("via: {via}"));
    repo.commit(&staged, "history: update documents", &body.join("\n"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A throwaway repository with files made by the test.
    fn repo(name: &str) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/history")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".scratch/evidence")).unwrap();
        git_line(&root, &["init", "-q"]).unwrap();
        git_line(&root, &["config", "core.excludesfile", "/dev/null"]).unwrap();
        root
    }

    fn commit_all(dir: &Path, message: &str) {
        git_line(dir, &["add", "-A"]).unwrap();
        git_line(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@localhost",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                message,
            ],
        )
        .unwrap();
    }

    #[test]
    fn uncommitted_file_does_not_see_other_files_through_a_glob() {
        let dir = repo("glob");
        std::fs::write(dir.join(".scratch/evidence/a[1].txt"), "tracked\n").unwrap();
        commit_all(&dir, "first");
        std::fs::write(dir.join(".scratch/evidence/a1.txt"), "other\n").unwrap();

        let changed = uncommitted_file(&dir, ".scratch/evidence/a[1].txt").unwrap();

        assert!(!changed, "another file matched the glob pathspec");
    }

    #[test]
    fn git_ignored_reads_a_name_with_glob_characters_literally() {
        let dir = repo("ignore-glob");
        std::fs::write(dir.join(".gitignore"), "*.tmp\n").unwrap();
        std::fs::write(dir.join(".scratch/evidence/a[1].tmp"), "x\n").unwrap();
        std::fs::write(dir.join(".scratch/evidence/a[1].txt"), "x\n").unwrap();

        assert!(git_ignored(&dir, ".scratch/evidence/a[1].tmp"));
        assert!(!git_ignored(&dir, ".scratch/evidence/a[1].txt"));
    }
}
