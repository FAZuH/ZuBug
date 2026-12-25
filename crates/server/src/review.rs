//! The web review page's routes for one finding: its files, saving one, its
//! verdicts and its check results. The caller has already checked the web
//! session, and on a save the `Origin` header.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::io::{self};
use std::net::TcpStream;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use serde_json::json;
use serde_json::Value;
use zb_core::confined::open_inside;
use zb_core::files::*;
use zb_core::git::Repo;
use zb_core::history::commit_file;
use zb_core::record_files::require_own_git_dir;
use zb_core::record_files::FileError;
use zb_core::record_files::RecordFiles;
use zb_core::record_files::GIT_DIR_NOT_OWN;
use zb_core::stages::STAGE_VIEWS;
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

/// The largest file shown and edited as text.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;

/// What one caller may do with the files of one finding. Every route here asks
/// this, so that accounts and roles (#375) need no other place.
struct FindingAccess<'a> {
    reference: String,
    /// The finding's folder; `None` while the server has none.
    record: Option<RecordFiles<'a>>,
}

/// The finding is looked up in the database the other web routes read, so that
/// a server on a snapshot never needs the live one.
fn finding_access<'a>(
    st: &WebState,
    store: &'a Store,
    reference: &str,
) -> Result<FindingAccess<'a>, httpd::Response> {
    let unknown = || err_response(404, "finding not found");
    let parts: Vec<&str> = reference.split('/').collect();
    let [platform, handle, slug] = parts[..] else {
        return Err(unknown());
    };
    finding_data(st, platform, handle, slug).map_err(|e| err_response(e.status, e.msg))?;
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
    })
}

/// Everything but dot names, build folders and repositories cloned into the
/// finding. `.scratch` is the one dot folder shown.
fn may_read(dir: &Path, segments: &[&str]) -> bool {
    let Some((_, folders)) = segments.split_last() else {
        return false;
    };
    let hidden = segments.iter().enumerate().any(|(at, name)| {
        name.starts_with('.') && !(at == 0 && *name == ".scratch" && !folders.is_empty())
    });
    !hidden
        && !folders.iter().any(|f| BUILD_DIR_NAMES.contains(f))
        && !(1..=folders.len()).any(|end| {
            dir.join(folders[..end].join("/"))
                .join(".git")
                .symlink_metadata()
                .is_ok()
        })
}

/// Whether a save may make this file: the next brief of the user's comments on
/// the video, `.scratch/video/feedback/<NN>.md` with `NN` from `01` to `99`.
/// Nothing else is new from the page, and a brief that is there stays read only.
fn may_create(path: &str) -> bool {
    path.strip_prefix(".scratch/video/feedback/")
        .and_then(|name| name.strip_suffix(".md"))
        .is_some_and(|nn| nn.len() == 2 && nn != "00" && nn.bytes().all(|b| b.is_ascii_digit()))
}

/// Top-level text files only, and none that zb generates. Files reached
/// through `attachments/` stay read only until the page can edit them.
fn may_write(path: &str, kind: &str, attached: &BTreeSet<String>) -> bool {
    let view_only = [".log", ".zip", ".sha256"];
    kind == "text"
        && !path.contains('/')
        && !path.starts_with('.')
        && !view_only
            .iter()
            .any(|end| path.to_ascii_lowercase().ends_with(end))
        && !attached.contains(path)
        && !STAGE_VIEWS.iter().any(|view| view.file == path)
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

fn listing(record: &RecordFiles, dir: &Path) -> Result<Vec<Value>, FileError> {
    let read = |segments: &[&str]| may_read(dir, segments);
    let mut entries = vec![];
    let mut attached = BTreeSet::new();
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
            attached.insert(target.clone());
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
    for value in &mut entries {
        let writable = value["target"].is_null()
            && value["kind"].as_str().is_some_and(|kind| {
                may_write(value["path"].as_str().unwrap_or(""), kind, &attached)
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
) {
    if let Err(response) = respond(stream, reader, request, st) {
        crate::files::refuse(stream, reader, request, response);
    }
}

fn respond(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    st: &WebState,
) -> Result<(), httpd::Response> {
    let target = request.target.strip_prefix("/api").unwrap_or_default();
    let route = FileRoute::parse(target).map_err(|reason| err_response(400, reason))?;
    if route.kind != RecordKind::Finding {
        return Err(err_response(404, "not found"));
    }
    let store = Store::new(st.root.clone());
    let access = finding_access(st, &store, &route.reference)?;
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
            let entries = match record {
                Some(record) => listing(&record, record.dir()).map_err(file_error)?,
                None => vec![],
            };
            let response = httpd::Response::json(200, &json!({ "files": entries }));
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

/// Where the finding's attachment links lead.
fn attached(record: &RecordFiles, dir: &Path) -> Result<BTreeSet<String>, FileError> {
    let read = |segments: &[&str]| segments[0] == "attachments" && may_read(dir, segments);
    Ok(record
        .paths(&read)?
        .iter()
        .filter(|path| dir.join(path).is_symlink())
        .filter_map(|path| link_target(dir, path))
        .collect())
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
    let attached = attached(record, dir).map_err(file_error)?;
    let allowed = match expected {
        Precondition::Absent => may_create(path),
        Precondition::Sha256(_) => may_write(path, kind, &attached),
    };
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
    // Taken before the record lock that `finish_then` takes: a commit of the
    // server that runs long must not hold up other writers of the record.
    let repo = Repo::lock(store, dir);
    let (written, committed) = upload
        .finish_then(&sha256_hex(&content), || {
            commit(store, repo, dir, &access.reference, path)
        })
        .map_err(file_error)?;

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

/// Commit the saved file. The error is for the page, so without server paths.
fn commit(
    store: &Store,
    repo: Res<Repo>,
    dir: &Path,
    reference: &str,
    path: &str,
) -> Result<(), String> {
    let (kind, subject) = match path {
        "FORM.md" => ("form", "form: update FORM.md".to_string()),
        _ => ("notes", format!("notes: update {path}")),
    };
    let mut body = vec![format!("kind: {kind}"), format!("finding: {reference}")];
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
    let repo = repo.map_err(|why| {
        eprintln!("zb serve: saved but not committed: {why}");
        // Why it could not be locked names the server's folders.
        "the finding's repository is busy or cannot be locked".to_string()
    })?;
    commit_file(store, &repo, dir, path, &subject, &body.join("\n")).map_err(|why| {
        eprintln!("zb serve: saved but not committed: {why}");
        // Git's own words, without the command line and the server's folders.
        let ran_in = format!(" failed in {}: ", dir.display());
        let why = why
            .split_once(&ran_in)
            .map_or(why.as_str(), |(_, said)| said);
        why.replace(&format!("{}/", dir.display()), "")
            .replace(&dir.display().to_string(), "the finding folder")
    })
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

/// `GET /api/findings/<platform>/<handle>/<slug>/review`.
pub(crate) fn review(st: &WebState, platform: &str, handle: &str, slug: &str) -> httpd::Response {
    let store = Store::new(st.root.clone());
    let access = match finding_access(st, &store, &format!("{platform}/{handle}/{slug}")) {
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
}
