//! The `/files/` routes: HTTP around [`zb_core::record_files`]. The caller has
//! already checked the token and the `Origin` header.

use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use zb_core::files::*;
use zb_core::record_files::{FileError, RecordFiles};
use zb_core::store::is_sha256_hex;
use zb_core::util::{os_error_text, percent_encode_path};

use crate::httpd;
use crate::serve::DeadlineReader;
use crate::web::err_response;

/// How long a refused client may keep sending before the connection closes.
/// Closing on unread bytes would reset it and lose the answer.
const LINGER: Duration = Duration::from_secs(2);

pub(crate) type Reader = BufReader<DeadlineReader>;

/// Answer a request whose body has not been read, or only partly.
pub(crate) fn refuse(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    response: httpd::Response,
) {
    let _ = httpd::write_response(stream, &response);
    if request.header("content-length").is_some() || request.header("transfer-encoding").is_some() {
        let _ = stream.shutdown(Shutdown::Write);
        reader.get_mut().stop_within(LINGER);
        let _ = std::io::copy(reader, &mut std::io::sink());
    }
}

pub(crate) fn handle(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    root: Option<&str>,
) {
    if let Err(response) = respond(stream, reader, request, root) {
        refuse(stream, reader, request, response);
    }
}

fn respond(
    stream: &mut TcpStream,
    reader: &mut Reader,
    request: &httpd::Request,
    root: Option<&str>,
) -> Result<(), httpd::Response> {
    let route = FileRoute::parse(&request.target).map_err(|reason| err_response(400, reason))?;
    let access = match request.method.as_str() {
        "GET" => Access::Download,
        "PUT" => Access::Upload,
        _ => return Err(err_response(405, "only GET and PUT").with_header("Allow", "GET, PUT")),
    };
    // An upload that is too big is refused before anything else is looked at.
    let length = match access {
        Access::Download => 0,
        Access::Upload => {
            httpd::upload_length(request, MAX_FILE_BYTES).map_err(|e| read_refusal(&e))?
        }
    };
    let Some(root) = root else {
        return Err(err_response(500, "no store"));
    };
    let store = crate::store::Store::new(PathBuf::from(root));
    let record = RecordFiles::resolve(&store, route.kind, &route.reference).map_err(file_error)?;
    match (access, &route.path) {
        (Access::Download, None) => {
            let listing = record.list().map_err(file_error)?;
            let value = listing.files.iter().map(FileEntry::to_json).collect();
            let dir = record.store_path().map_err(file_error)?;
            let response = httpd::Response::json(200, &value)
                .with_header(RECORD_DIR_HEADER, &percent_encode_path(&dir));
            let _ = httpd::write_response(stream, &response);
        }
        (Access::Download, Some(path)) => download(stream, &record, path)?,
        (Access::Upload, None) => return Err(err_response(400, "an upload needs `path`")),
        (Access::Upload, Some(path)) => {
            let Some(sha256) = request.header(SHA256_HEADER).filter(|h| is_sha256_hex(h)) else {
                return Err(err_response(
                    400,
                    format!("an upload needs {SHA256_HEADER}"),
                ));
            };
            let may_write = |segments: &[&str]| may_access(route.kind, segments, Access::Upload);
            let mut upload = record
                .begin_write(path, may_write, precondition(request)?)
                .map_err(file_error)?;
            if request
                .header("expect")
                .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
            {
                let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            }
            httpd::copy_body(reader, length, &mut upload).map_err(|e| read_refusal(&e))?;
            let written = upload.finish(sha256).map_err(file_error)?;
            let status = if written.created { 201 } else { 200 };
            let response = httpd::Response::json(status, &written.entry.to_json())
                .with_header("ETag", &etag(&written.entry.sha256));
            let _ = httpd::write_response(stream, &response);
        }
    }
    Ok(())
}

/// What a `PUT` says it saw of the file.
pub(crate) fn precondition(request: &httpd::Request) -> Result<Precondition, httpd::Response> {
    match (request.header("if-match"), request.header("if-none-match")) {
        (Some(value), None) => match parse_etag(value) {
            Some(hash) => Ok(Precondition::Sha256(hash.to_string())),
            None => Err(err_response(
                400,
                "If-Match takes the sha256 of the server copy",
            )),
        },
        (None, Some("*")) => Ok(Precondition::Absent),
        (None, None) => Err(err_response(
            428,
            "send If-Match, or If-None-Match: * for a new file",
        )),
        _ => Err(err_response(
            400,
            "send If-Match or If-None-Match: *, not both",
        )),
    }
}

impl From<FileError> for httpd::Response {
    fn from(error: FileError) -> Self {
        file_error(error)
    }
}

pub(crate) fn file_error(error: FileError) -> httpd::Response {
    match error {
        FileError::NotFound(message) => err_response(404, message),
        FileError::BadPath(message) => err_response(400, message),
        FileError::Refused(message) => err_response(403, message),
        FileError::Changed { current } => {
            let body = json!({
                "error": "the server copy differs; nothing was written",
                "sha256": current,
            });
            let response = httpd::Response::json(412, &body);
            match current {
                Some(hash) => response.with_header("ETag", &etag(&hash)),
                None => response,
            }
        }
        FileError::Damaged => err_response(422, "the body does not have the declared sha256"),
        FileError::Locked(message) => err_response(503, message),
        FileError::Io(e) => err_response(500, os_error_text(&e)),
    }
}

fn read_refusal(e: &httpd::ReadError) -> httpd::Response {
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
    err_response(crate::serve::read_error_status(e), message)
}

fn download(
    stream: &mut TcpStream,
    record: &RecordFiles,
    path: &str,
) -> Result<(), httpd::Response> {
    let (file, entry) = record.open(path).map_err(file_error)?;
    let headers = [("ETag".to_string(), etag(&entry.sha256))];
    // Once the head is out, a failure can only cut the body short, which the
    // declared length shows.
    if httpd::write_head(
        stream,
        200,
        entry.size,
        Some("application/octet-stream"),
        &headers,
    )
    .is_ok()
    {
        let _ = std::io::copy(&mut file.take(entry.size), stream);
    }
    Ok(())
}
