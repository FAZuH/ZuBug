//! `GET` and `PUT` below `/files/`: list, download and upload the files of a
//! record. The token and the `Origin` header are checked by the caller; the
//! path rules and the wire format are [`zb_core::files`].

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zb_core::confined::{open_inside, Dir};
use zb_core::files::*;
use zb_core::store::is_sha256_hex;
use zb_core::util::{os_error_text, sha256_reader_hex, Sha256Writer};

use crate::httpd;
use crate::serve::DeadlineReader;

/// How long a refused client may keep sending before the connection closes.
/// Closing on unread bytes would reset it and lose the answer.
const LINGER: Duration = Duration::from_secs(2);

/// One lock per record folder: an upload compares and renames under it.
pub(crate) type RecordLocks = Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>;

type Reader = BufReader<DeadlineReader>;

pub(crate) struct Refusal {
    status: u16,
    message: String,
}

fn refusal(status: u16, message: impl Into<String>) -> Refusal {
    Refusal {
        status,
        message: message.into(),
    }
}

fn refused<T>(status: u16, message: impl Into<String>) -> Result<T, Refusal> {
    Err(refusal(status, message))
}

/// Answer a request whose body has not been read, or only partly.
pub(crate) fn refuse(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    failure: Refusal,
) {
    let mut response = crate::web::err_response(failure.status, failure.message);
    if failure.status == 405 {
        response = response.with_header("Allow", "GET, PUT");
    }
    let _ = httpd::write_response(stream, &response);
    if request.header("content-length").is_some() || request.header("transfer-encoding").is_some() {
        let _ = stream.shutdown(Shutdown::Write);
        reader.get_mut().stop_within(LINGER);
        let _ = std::io::copy(reader, &mut std::io::sink());
    }
}

pub(crate) fn unauthorized() -> Refusal {
    refusal(401, "unauthorized")
}

pub(crate) fn forbidden_origin() -> Refusal {
    refusal(403, "requests with an Origin header are refused")
}

pub(crate) fn handle(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    root: Option<&str>,
    locks: &RecordLocks,
) {
    if let Err(failure) = respond(stream, reader, request, root, locks) {
        refuse(stream, reader, request, failure);
    }
}

fn respond(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    root: Option<&str>,
    locks: &RecordLocks,
) -> Result<(), Refusal> {
    let route = FileRoute::parse(&request.target).map_err(|reason| refusal(400, reason))?;
    let access = match request.method.as_str() {
        "GET" => Access::Download,
        "PUT" => Access::Upload,
        _ => return refused(405, "only GET and PUT"),
    };
    let segments = route
        .path
        .as_deref()
        .map(check_file_path)
        .transpose()
        .map_err(|reason| refusal(400, reason))?;
    let length = match access {
        Access::Download => 0,
        Access::Upload => {
            httpd::upload_length(request, MAX_FILE_BYTES).map_err(|e| read_refusal(&e))?
        }
    };
    let Some(root) = root else {
        return refused(500, "no store");
    };
    let store = crate::store::Store::new(PathBuf::from(root));
    let record = record_dir(&store, route.kind, &route.reference).map_err(|e| refusal(404, e))?;
    let Some(segments) = segments else {
        return match access {
            Access::Download => list(stream, &record, route.kind),
            Access::Upload => refused(400, "an upload needs `path`"),
        };
    };
    if !may_access(route.kind, &segments, access) {
        return refused(
            403,
            format!(
                "not a file of a {} that can be {}",
                route.kind.name(),
                match access {
                    Access::Upload => "uploaded",
                    Access::Download => "downloaded",
                }
            ),
        );
    }
    let file = Target {
        kind: route.kind,
        record: &record,
        segments: &segments,
    };
    match access {
        Access::Download => download(stream, &file),
        Access::Upload => upload(stream, reader, request, &file, length, locks),
    }
}

/// One allowed file of an existing record.
struct Target<'a> {
    kind: RecordKind,
    record: &'a Path,
    segments: &'a [&'a str],
}

impl Target<'_> {
    fn path(&self) -> String {
        self.segments.join("/")
    }

    /// The file a download reads: below the record folder with no link on the
    /// way, except an attachment, whose link must lead back inside it.
    fn open(&self) -> Result<File, Refusal> {
        let root = Dir::open(self.record).map_err(|e| io_refusal(&e))?;
        if self.kind == RecordKind::Finding && self.segments.first() == Some(&"attachments") {
            root.child("attachments").map_err(|e| io_refusal(&e))?;
            let path = self.path();
            let link =
                std::fs::symlink_metadata(self.record.join(&path)).map_err(|e| io_refusal(&e))?;
            if !link.file_type().is_symlink() {
                return refused(403, "not an attachment link");
            }
            return match open_inside(self.record, &path) {
                Ok((_, file)) => Ok(file),
                Err(e) => refused(403, e),
            };
        }
        root.open_rel(self.segments).map_err(|e| io_refusal(&e))
    }

    /// Hash of the server's copy, `None` when there is none.
    fn current_hash(&self) -> Result<Option<String>, Refusal> {
        let root = Dir::open(self.record).map_err(|e| io_refusal(&e))?;
        match root.open_rel(self.segments) {
            Ok(mut file) => sha256_reader_hex(&mut file)
                .map(|(_, hash)| Some(hash))
                .map_err(|e| io_refusal(&e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_refusal(&e)),
        }
    }
}

fn io_refusal(e: &std::io::Error) -> Refusal {
    if e.kind() == std::io::ErrorKind::NotFound {
        return refusal(404, "file not found");
    }
    let unsafe_path = e.kind() == std::io::ErrorKind::InvalidInput
        || matches!(
            e.raw_os_error(),
            Some(libc::ELOOP) | Some(libc::ENOTDIR) | Some(libc::EISDIR)
        );
    if unsafe_path {
        return refusal(
            403,
            "the path goes through a symlink, or is not a file below folders",
        );
    }
    refusal(500, os_error_text(e))
}

fn read_refusal(e: &httpd::ReadError) -> Refusal {
    let message = match e {
        httpd::ReadError::LengthRequired => "an upload needs Content-Length".to_string(),
        httpd::ReadError::BodyTooLarge => {
            format!("a file may hold at most {MAX_FILE_BYTES} bytes")
        }
        httpd::ReadError::BadRequest(reason) => reason.to_string(),
        httpd::ReadError::Timeout => "no data for too long".to_string(),
        httpd::ReadError::Write(e) => os_error_text(e),
        _ => "cannot read the request".to_string(),
    };
    refusal(crate::serve::read_error_status(e), message)
}

fn download(stream: &mut TcpStream, target: &Target) -> Result<(), Refusal> {
    let file = target.open()?;
    let length = file.metadata().map_err(|e| io_refusal(&e))?.len();
    // Once the head is out, a failure can only cut the body short, which the
    // declared length shows.
    if httpd::write_head(stream, 200, length, Some("application/octet-stream"), &[]).is_ok() {
        let _ = std::io::copy(&mut file.take(length), stream);
    }
    Ok(())
}

fn list(stream: &mut TcpStream, record: &Path, kind: RecordKind) -> Result<(), Refusal> {
    let mut entries = vec![];
    walk(record, kind, &mut vec![], &mut entries)?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let value = entries.iter().map(FileEntry::to_json).collect();
    let _ = httpd::write_response(stream, &httpd::Response::json(200, &value));
    Ok(())
}

/// Every file below `record` that [`Target::open`] would hand out.
fn walk(
    record: &Path,
    kind: RecordKind,
    above: &mut Vec<String>,
    out: &mut Vec<FileEntry>,
) -> Result<(), Refusal> {
    let dir = record.join(above.join("/"));
    for entry in std::fs::read_dir(dir).map_err(|e| io_refusal(&e))? {
        let entry = entry.map_err(|e| io_refusal(&e))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        above.push(name);
        let path = above.join("/");
        if let Ok(segments) = check_file_path(&path) {
            if entry.file_type().map_err(|e| io_refusal(&e))?.is_dir() {
                // Only walk into a folder that could hold a listed file.
                let mut inside = segments.clone();
                inside.push("x");
                if may_access(kind, &inside, Access::Download) {
                    walk(record, kind, above, out)?;
                }
            } else if may_access(kind, &segments, Access::Download) {
                let target = Target {
                    kind,
                    record,
                    segments: &segments,
                };
                match target.open() {
                    Ok(mut file) => {
                        let (size, sha256) =
                            sha256_reader_hex(&mut file).map_err(|e| io_refusal(&e))?;
                        out.push(FileEntry {
                            path: path.clone(),
                            size,
                            sha256,
                        });
                    }
                    // A link that may not be followed, or a file gone since.
                    Err(failure) if matches!(failure.status, 403 | 404) => {}
                    Err(failure) => return Err(failure),
                }
            }
        }
        above.pop();
    }
    Ok(())
}

/// What the client says the server copy is, so nothing changed since it last
/// looked is overwritten.
enum Precondition {
    Absent,
    Hash(String),
}

impl Precondition {
    fn of(request: &httpd::Request) -> Result<Precondition, Refusal> {
        match (request.header("if-match"), request.header("if-none-match")) {
            (Some(value), None) => match parse_etag(value) {
                Some(hash) => Ok(Precondition::Hash(hash.to_string())),
                None => refused(400, "If-Match takes the sha256 of the server copy"),
            },
            (None, Some("*")) => Ok(Precondition::Absent),
            (None, None) => refused(428, "send If-Match, or If-None-Match: * for a new file"),
            _ => refused(400, "send If-Match or If-None-Match: *, not both"),
        }
    }

    fn check(&self, current: Option<&str>) -> Result<(), Refusal> {
        match (self, current) {
            (Precondition::Absent, None) => Ok(()),
            (Precondition::Hash(hash), Some(current)) if hash == current => Ok(()),
            _ => refused(412, "the server copy differs; nothing was written"),
        }
    }
}

fn upload(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    target: &Target,
    length: u64,
    locks: &RecordLocks,
) -> Result<(), Refusal> {
    let Some(sha256) = request.header(SHA256_HEADER).filter(|h| is_sha256_hex(h)) else {
        return refused(400, format!("an upload needs {SHA256_HEADER}"));
    };
    let precondition = Precondition::of(request)?;
    // Refused here, before the body, and checked again before the rename.
    precondition.check(target.current_hash()?.as_deref())?;
    if request
        .header("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
    }
    let Some((name, folders)) = target.segments.split_last() else {
        return refused(400, "an upload needs `path`");
    };
    let root = Dir::open(target.record).map_err(|e| io_refusal(&e))?;
    let mut parent = Dir::open(target.record).map_err(|e| io_refusal(&e))?;
    for folder in folders {
        parent = parent.create_child(folder).map_err(|e| io_refusal(&e))?;
    }
    let temp = parent.temp().map_err(|e| io_refusal(&e))?;
    let mut writer = Sha256Writer::new(&temp.file);
    httpd::copy_body(reader, length, &mut writer).map_err(|e| read_refusal(&e))?;
    if writer.finish().1 != sha256 {
        return refused(422, "the body does not have the declared sha256");
    }
    let lock = locks
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(target.record.to_path_buf())
        .or_default()
        .clone();
    let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let current = target.current_hash()?;
    precondition.check(current.as_deref())?;
    temp.persist(Path::new(name)).map_err(|e| io_refusal(&e))?;
    let path = target.path();
    if target.kind == RecordKind::Finding && path == FINAL_VIDEO {
        // Whatever already holds the name is left as it is.
        match root.symlink(FINAL_VIDEO, VIDEO_LINK) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_refusal(&e)),
        }
    }
    drop(guard);
    let entry = FileEntry {
        path,
        size: length,
        sha256: sha256.to_string(),
    };
    let status = if current.is_some() { 200 } else { 201 };
    let _ = httpd::write_response(stream, &httpd::Response::json(status, &entry.to_json()));
    Ok(())
}
