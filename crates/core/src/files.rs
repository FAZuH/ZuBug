//! Moving a record's files to and from a server: the `/files/` routes, their
//! wire format, and which paths of a record folder may be read or written.

use std::path::PathBuf;

use serde_json::json;
use serde_json::Value;

use crate::record_files::require_record_dir;
use crate::store::Store;
use crate::util::*;

pub const FILES_PREFIX: &str = "/files";
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// The hash of an uploaded file, so a damaged transfer is not stored.
pub const SHA256_HEADER: &str = "X-Content-SHA256";
/// On a listing: the record folder below the store root, which a client's
/// working copy mirrors. A server without it has no record files.
pub const RECORD_DIR_HEADER: &str = "X-Record-Dir";

pub const FINAL_VIDEO: &str = ".scratch/video/final.mp4";
/// The link to [`FINAL_VIDEO`] at the top of a finding folder.
pub const VIDEO_LINK: &str = "POC.mp4";

/// Folders that hold build output or dependencies, not work.
pub const BUILD_DIR_NAMES: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "virtualenv",
    "__pycache__",
];

const MAX_NAME_BYTES: usize = 200;
const MAX_PATH_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordKind {
    Finding,
    Hunt,
    Program,
}

impl RecordKind {
    pub const ALL: [RecordKind; 3] = [RecordKind::Finding, RecordKind::Hunt, RecordKind::Program];

    pub fn name(self) -> &'static str {
        match self {
            RecordKind::Finding => "finding",
            RecordKind::Hunt => "hunt",
            RecordKind::Program => "program",
        }
    }

    /// The folder of the store that holds records of this kind, and how many
    /// names below it name one record.
    pub fn store_dir(self) -> (&'static str, usize) {
        match self {
            RecordKind::Finding => ("findings", 3),
            RecordKind::Hunt => ("hunts", 1),
            RecordKind::Program => ("programs", 2),
        }
    }

    /// The names of a record folder below the store root, from text that
    /// another machine sent, such as `findings/<platform>/<handle>/<slug>`.
    pub fn parse_record_dir(self, text: &str) -> Option<Vec<&str>> {
        let segments = check_file_path(text).ok()?;
        let (folder, depth) = self.store_dir();
        let fits = segments.len() == depth + 1
            && segments[0] == folder
            && !segments.iter().any(|s| s.starts_with('.'));
        fits.then_some(segments)
    }

    /// The reference that names the record of such a folder.
    pub fn reference_of(self, record_dir: &[&str]) -> String {
        record_dir[1..].join("/")
    }
}

/// Whether a folder of a record holds only what can be made again: a build
/// folder or a nested clone. Nothing under `evidence/` is a build folder.
/// `above` are the folders it is in, below the record folder.
pub fn is_cache_dir(above: &[String], name: &str, holds_git: bool) -> bool {
    holds_git || (BUILD_DIR_NAMES.contains(&name) && !above.iter().any(|s| s == "evidence"))
}

/// Whether a file of a record is left behind when its files move.
pub fn is_cache_file(name: &str) -> bool {
    name == "raw.mp4" || name.ends_with(".tmp")
}

/// `/files/<kind>/<ref>[?path=<rel>]`: one file of a record, or all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRoute {
    pub kind: RecordKind,
    pub reference: String,
    pub path: Option<String>,
}

impl FileRoute {
    /// Decodes once. The reference and the path are still unchecked.
    pub fn parse(target: &str) -> Result<FileRoute, &'static str> {
        let (route, query) = match target.split_once('?') {
            Some((route, query)) => (route, Some(query)),
            None => (target, None),
        };
        let (kind, reference) = route
            .strip_prefix(FILES_PREFIX)
            .and_then(|rest| rest.strip_prefix('/'))
            .and_then(|rest| rest.split_once('/'))
            .ok_or("expected /files/<kind>/<ref>")?;
        let kind = RecordKind::ALL
            .into_iter()
            .find(|k| k.name() == kind)
            .ok_or("kind must be finding, hunt or program")?;
        let path = match query {
            None => None,
            Some(query) => match query.strip_prefix("path=") {
                Some(value) if !value.contains('&') => Some(decode(value)?),
                _ => return Err("the only query parameter is one `path`"),
            },
        };
        Ok(FileRoute {
            kind,
            reference: decode(reference)?,
            path,
        })
    }

    /// The request target that [`FileRoute::parse`] reads back.
    pub fn target(&self) -> String {
        let mut out = format!(
            "{}/{}/{}",
            FILES_PREFIX,
            self.kind.name(),
            percent_encode_path(&self.reference)
        );
        if let Some(path) = &self.path {
            out.push_str("?path=");
            out.push_str(&percent_encode_path(path));
        }
        out
    }
}

fn decode(text: &str) -> Result<String, &'static str> {
    let (bytes, valid) = percent_decode_bytes(text, false);
    if !valid {
        return Err("bad percent-encoding");
    }
    String::from_utf8(bytes).map_err(|_| "not UTF-8 after percent-decoding")
}

/// One entry of a listing, and the answer to an upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

impl FileEntry {
    pub fn to_json(&self) -> Value {
        json!({"path": self.path, "size": self.size, "sha256": self.sha256})
    }

    pub fn from_json(value: &Value) -> Option<FileEntry> {
        Some(FileEntry {
            path: value.get("path")?.as_str()?.to_string(),
            size: value.get("size")?.as_u64()?,
            sha256: value.get("sha256")?.as_str()?.to_string(),
        })
    }
}

/// The `ETag` of a file with this hash.
pub fn etag(sha256: &str) -> String {
    format!("\"{sha256}\"")
}

/// What a writer last saw of a file, so nothing changed since then is
/// overwritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Precondition {
    Absent,
    Sha256(String),
}

impl Precondition {
    pub fn holds(&self, current: Option<&str>) -> bool {
        match self {
            Precondition::Absent => current.is_none(),
            Precondition::Sha256(hash) => current == Some(hash),
        }
    }
}

/// The hash in an `If-Match` value, quoted or bare.
pub fn parse_etag(value: &str) -> Option<&str> {
    let hash = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    crate::store::is_sha256_hex(hash).then_some(hash)
}

/// The segments of a path that cannot leave the folder it is joined to:
/// relative, with no empty, `.` or `..` part and no backslash.
pub fn split_rel_path(path: &str) -> Result<Vec<&str>, &'static str> {
    if path.is_empty() {
        return Err("path must not be empty");
    }
    if path.contains('\\') {
        return Err("backslash separators are not allowed");
    }
    if path.starts_with('/') {
        return Err("absolute paths are not allowed");
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return Err("empty path segments are not allowed");
    }
    if segments.iter().any(|s| *s == "." || *s == "..") {
        return Err("'.' and '..' segments are not allowed");
    }
    Ok(segments)
}

/// Whether a path that passed [`check_file_path`] is one the review page may
/// show: only the `.scratch` folder may be a dot name, and no build folder may
/// be a parent. Callers still check the folders for a nested repository.
pub fn may_show_path(segments: &[&str]) -> bool {
    let Some((_, folders)) = segments.split_last() else {
        return false;
    };
    let hidden = segments.iter().enumerate().any(|(at, name)| {
        name.starts_with('.') && !(at == 0 && *name == ".scratch" && !folders.is_empty())
    });
    !hidden
        && !folders
            .iter()
            .any(|folder| BUILD_DIR_NAMES.contains(folder))
}

/// [`split_rel_path`] plus what a file named by another machine may not hold.
pub fn check_file_path(path: &str) -> Result<Vec<&str>, &'static str> {
    let segments = split_rel_path(path)?;
    if path.chars().any(char::is_control) {
        return Err("control characters are not allowed");
    }
    if path.len() > MAX_PATH_BYTES || segments.iter().any(|s| s.len() > MAX_NAME_BYTES) {
        return Err("name too long");
    }
    let is_git = |s: &&str| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".gitignore");
    if segments.iter().any(is_git) {
        return Err(".git and .gitignore are not allowed");
    }
    if segments.iter().any(|s| s.starts_with(".zb-tmp-")) {
        return Err("zb temporary files are not allowed");
    }
    Ok(segments)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Upload,
    Download,
}

/// Whether a record of this kind holds this file for this direction. The path
/// must already have passed [`check_file_path`].
pub fn may_access(kind: RecordKind, segments: &[&str], access: Access) -> bool {
    let download = access == Access::Download;
    match kind {
        RecordKind::Finding => match segments {
            ["FORM.md"] | ["NOTES.md"] => true,
            // zb writes the stage views and the video commands itself.
            [".scratch", "stages", ..] | [".scratch", "video", "video-commands.txt"] => download,
            [".scratch", "video"] => false,
            [".scratch", _, ..] => true,
            // A link made by `finding attach`, not a file to upload.
            ["attachments", _] => download,
            _ => false,
        },
        RecordKind::Hunt => !segments.iter().any(|s| s.starts_with('.')),
        RecordKind::Program => match segments {
            ["notes.md"] => true,
            ["policy.md"] => download,
            _ => false,
        },
    }
}

/// The canonical folder of an existing record.
pub fn record_dir(store: &Store, kind: RecordKind, reference: &str) -> Res<PathBuf> {
    let parent = |file: PathBuf| file.parent().map(PathBuf::from).unwrap_or(file);
    record_dir_by(store, kind, |store| {
        Ok(match kind {
            RecordKind::Finding => store.resolve_finding(reference)?,
            RecordKind::Hunt => parent(store.resolve_hunt(reference)?),
            RecordKind::Program => parent(store.resolve_program(reference)?),
        })
    })
}

/// [`record_dir`] for a caller that looks the record up itself. `find` gives
/// its folder; what a record folder may be is decided here.
pub fn record_dir_by(
    store: &Store,
    kind: RecordKind,
    find: impl FnOnce(&Store) -> Res<PathBuf>,
) -> Res<PathBuf> {
    let dir = find(store)?;
    require_record_dir(store, &dir)?;
    let kind = kind.name();
    let canon = std::fs::canonicalize(&dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("{} directory not found: {}", kind, dir.display())
        } else {
            format!(
                "{} directory {}: {}",
                kind,
                dir.display(),
                os_error_text(&e)
            )
        }
    })?;
    if !canon.is_dir() {
        return zb_err(format!(
            "{} directory is not a directory: {}",
            kind,
            dir.display()
        ));
    }
    Ok(canon)
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::*;

    fn route(kind: RecordKind, reference: &str, path: Option<&str>) -> FileRoute {
        FileRoute {
            kind,
            reference: reference.to_string(),
            path: path.map(str::to_string),
        }
    }

    #[test]
    fn route_decodes_exactly_once() {
        assert_eq!(
            FileRoute::parse("/files/finding/hackerone/acme/x?path=%2e%2e%2Fa%20b+c"),
            Ok(route(
                RecordKind::Finding,
                "hackerone/acme/x",
                Some("../a b+c")
            ))
        );
        assert_eq!(
            FileRoute::parse("/files/hunt/h?path=%252e"),
            Ok(route(RecordKind::Hunt, "h", Some("%2e")))
        );
        assert_eq!(
            FileRoute::parse("/files/program/p/h"),
            Ok(route(RecordKind::Program, "p/h", None))
        );
    }

    #[test]
    fn route_refuses_what_it_cannot_read_exactly() {
        for target in [
            "/files",
            "/files/",
            "/files/finding",
            "/files/ledger/x",
            "/filesx/hunt/x",
            "/files/hunt/h?",
            "/files/hunt/h?file=a",
            "/files/hunt/h?path=a&path=b",
            "/files/hunt/h?path=%zz",
            "/files/hunt/h?path=%2",
            "/files/hunt/h?path=%+1",
            "/files/hunt/h?path=%ff",
            "/files/hunt/%ff",
        ] {
            assert!(FileRoute::parse(target).is_err(), "{target}");
        }
    }

    #[test]
    fn etag_is_a_quoted_or_bare_hash() {
        let hash = "a".repeat(64);
        assert_eq!(parse_etag(&hash), Some(hash.as_str()));
        assert_eq!(parse_etag(&format!("\"{hash}\"")), Some(hash.as_str()));
        for bad in ["*", "", "\"abc\"", "W/\"x\""] {
            assert_eq!(parse_etag(bad), None, "{bad}");
        }
    }

    /// Pieces that paths are built from, so dangerous shapes come up often.
    fn path_gen() -> Gen<String> {
        let part = gens::constant_from([
            "a", "b.md", ".", "..", "", "/", "\\", ".git", ".GiT", ".scratch", " ", "%", "%2e",
            "+", "?", "&", "#", "é", "\n", "\0",
        ]);
        gens::vec(part, 0..=8).map(|parts: Vec<&str>| parts.concat())
    }

    #[tear_pbt::test]
    fn an_accepted_path_stays_inside_its_folder() {
        property(path_gen(), |_cx, path: String| {
            let base = std::path::Path::new("/store/record");
            if check_file_path(&path).is_ok() {
                let joined = base.join(&path);
                prop_assert_eq!(&normalize_lexical(&joined), &joined);
                prop_assert!(joined.starts_with(base) && joined != base);
                for part in std::path::Path::new(&path).components() {
                    prop_assert!(matches!(part, std::path::Component::Normal(_)));
                }
                prop_assert!(!path.split('/').any(|s| s.eq_ignore_ascii_case(".git")));
                prop_assert!(!path.chars().any(char::is_control));
            }
        })
        .example("..".to_string())
        .example(".scratch/a".to_string())
        .check();
    }

    #[tear_pbt::test]
    fn a_route_reads_back_what_it_wrote() {
        property(
            gens::tuple((path_gen(), path_gen())),
            |_cx, (reference, path): (String, String)| {
                let wrote = route(RecordKind::Finding, &reference, Some(&path));
                let target = wrote.target();
                prop_assert!(target.is_ascii() && !target.contains(' '));
                prop_assert_eq!(FileRoute::parse(&target), Ok(wrote));
            },
        )
        .check();
    }
}
