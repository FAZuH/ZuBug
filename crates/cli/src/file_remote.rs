//! The client side of the `/files/` routes of `zb serve`: the wire format and
//! what each answer means. Nothing here touches a working copy.

use std::fs::File;
use std::io::{Read, Write};
use std::time::Duration;

use serde_json::Value;
use zb_core::files::*;
use zb_core::secrets::redact;
use zb_core::store::is_sha256_hex;
use zb_http::Transfer;

use crate::client::{parse_mcp_url, saved_client, ServerClient};
use crate::util::*;

/// How long the server may take to start an answer: it hashes what it is
/// asked about first.
const SERVER_WAIT: Duration = Duration::from_secs(300);
const MAX_LISTING_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ERROR_BYTES: u64 = 64 * 1024;

pub struct Remote {
    client: ServerClient,
    /// What the server serves below, `""` unless a proxy adds a prefix.
    prefix: String,
    origin: String,
}

/// A record as the server holds it.
pub struct RecordListing {
    /// Its folder below the store root, checked: `findings/...`.
    pub dir: String,
    pub reference: String,
    pub files: Vec<FileEntry>,
}

pub enum Put {
    Stored,
    /// The server copy is not what was expected; nothing was written.
    Changed(Option<String>),
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
}

impl Answer {
    fn read(transfer: &mut Transfer) -> Res<Answer> {
        let (status, headers) = transfer.head(SERVER_WAIT)?;
        Ok(Answer { status, headers })
    }

    /// Reads until a `100 Continue`, which the body waits for.
    fn read_until_continue(transfer: &mut Transfer) -> Res<Answer> {
        let (status, headers) = transfer.head_until_continue(SERVER_WAIT)?;
        Ok(Answer { status, headers })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn length(&self) -> Option<u64> {
        self.header("content-length")?.parse().ok()
    }

    /// The JSON body, when there is one of a sane size.
    fn json(&self, transfer: &mut Transfer, limit: u64) -> Option<Value> {
        let length = self.length().filter(|length| *length <= limit)?;
        let mut body = vec![];
        transfer.body().take(length).read_to_end(&mut body).ok()?;
        serde_json::from_slice(&body).ok()
    }
}

impl Remote {
    /// The server a workspace's zb entry names, such as `http://host:port/mcp`
    /// or `https://host/mcp`.
    pub fn new(server: &str) -> Res<Remote> {
        let url = parse_mcp_url(server)?;
        let path = url.path.trim_end_matches('/');
        let prefix = path.strip_suffix("/mcp").unwrap_or(path).to_string();
        let origin = format!("{}{}", url.key(), prefix);
        Ok(Remote {
            client: saved_client(url)?,
            prefix,
            origin,
        })
    }

    /// The URL a working copy is tied to.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    fn start(&self, method: &str, route: &FileRoute, headers: &[(&str, String)]) -> Res<Transfer> {
        let target = format!("{}{}", self.prefix, route.target());
        self.client.start_transfer(method, &target, headers)
    }

    fn outdated(&self) -> String {
        format!(
            "the server at {} does not serve record files: upgrade the server",
            self.origin
        )
    }

    /// Why a request was refused.
    fn refusal(&self, answer: &Answer, transfer: &mut Transfer) -> String {
        if answer.status == 401 {
            return format!(
                "unauthorized: server rejected the saved credential (401); run: zb auth login --url {}",
                self.origin
            );
        }
        let body = answer.json(transfer, MAX_ERROR_BYTES);
        match body.as_ref().and_then(|body| body["error"].as_str()) {
            Some(reason) => format!("server: {} (HTTP {})", server_text(reason), answer.status),
            // An old server answers these paths as its web app does.
            None => self.outdated(),
        }
    }

    pub fn list(&self, kind: RecordKind, reference: &str) -> Res<RecordListing> {
        let route = FileRoute {
            kind,
            reference: reference.to_string(),
            path: None,
        };
        let mut transfer = self.start("GET", &route, &[])?;
        let answer = Answer::read(&mut transfer)?;
        if answer.status != 200 {
            return Err(self.refusal(&answer, &mut transfer));
        }
        let dir = answer
            .header(RECORD_DIR_HEADER)
            .map(|value| percent_decode_bytes(value, false))
            .and_then(|(bytes, valid)| valid.then(|| String::from_utf8(bytes).ok())?)
            .ok_or_else(|| self.outdated())?;
        let segments = kind.parse_record_dir(&dir).ok_or_else(|| {
            let dir = server_text(&dir);
            format!("the server named a record folder zb will not use: {dir}")
        })?;
        let reference = kind.reference_of(&segments);
        let body = answer
            .json(&mut transfer, MAX_LISTING_BYTES)
            .ok_or("the server sent an unreadable file list")?;
        let files = body
            .as_array()
            .ok_or("the server sent an unreadable file list")?
            .iter()
            .map(|value| listed_file(kind, value))
            .collect::<Res<Vec<_>>>()?;
        Ok(RecordListing {
            dir,
            reference,
            files,
        })
    }

    /// Copy one file into `out`; returns the hash the server says it has.
    pub fn download(&self, route: &FileRoute, out: &mut impl Write) -> Res<String> {
        let mut transfer = self.start("GET", route, &[])?;
        let answer = Answer::read(&mut transfer)?;
        if answer.status != 200 {
            return Err(self.refusal(&answer, &mut transfer));
        }
        let hash = answer
            .header("etag")
            .and_then(parse_etag)
            .ok_or_else(|| self.outdated())?
            .to_string();
        let length = answer
            .length()
            .filter(|length| *length <= MAX_FILE_BYTES)
            .ok_or("the server sent a file of unknown or too large a size")?;
        let copied = std::io::copy(&mut transfer.body().take(length), out)
            .map_err(|e| format!("download: {}", os_error_text(&e)))?;
        if copied != length {
            return zb_err("download: the server stopped early");
        }
        Ok(hash)
    }

    /// Send one file of `size` bytes, to replace only what `expected` says.
    pub fn upload(
        &self,
        route: &FileRoute,
        file: File,
        size: u64,
        sha256: &str,
        expected: &Precondition,
    ) -> Res<Put> {
        let condition = match expected {
            Precondition::Absent => ("If-None-Match", "*".to_string()),
            Precondition::Sha256(hash) => ("If-Match", etag(hash)),
        };
        let headers = [
            condition,
            (SHA256_HEADER, sha256.to_string()),
            ("Content-Length", size.to_string()),
            // So that a refusal arrives before the file is sent.
            ("Expect", "100-continue".to_string()),
        ];
        let mut transfer = self.start("PUT", route, &headers)?;
        let mut answer = Answer::read_until_continue(&mut transfer)?;
        if answer.status == 100 {
            let sent = transfer.send(&mut file.take(size));
            if matches!(sent, Ok(sent) if sent != size) {
                return zb_err("the file changed while it was being sent");
            }
            // A failed send may still have an answer that says why.
            answer = Answer::read(&mut transfer)?;
        }
        match answer.status {
            200 | 201 => Ok(Put::Stored),
            412 => {
                let body = answer.json(&mut transfer, MAX_ERROR_BYTES);
                let current = body
                    .as_ref()
                    .and_then(|body| body["sha256"].as_str())
                    .filter(|hash| is_sha256_hex(hash))
                    .map(str::to_string);
                Ok(Put::Changed(current))
            }
            _ => Err(self.refusal(&answer, &mut transfer)),
        }
    }
}

/// Text a server sent, safe to print. What could move the cursor, or reorder or
/// hide what is on the line, becomes `?`; a long text is not shown.
pub fn server_text(text: &str) -> String {
    let unseen = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            )
            || matches!(
                c,
                '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
            )
    };
    let plain: String = text
        .chars()
        .map(|c| if unseen(c) { '?' } else { c })
        .collect();
    redact(&path_text_str(&plain))
}

/// One entry of a listing. The path is about to name a local file, so only one
/// a record of this kind can have is taken.
fn listed_file(kind: RecordKind, value: &Value) -> Res<FileEntry> {
    let entry = FileEntry::from_json(value)
        .filter(|entry| is_sha256_hex(&entry.sha256))
        .ok_or("the server sent an unreadable file list")?;
    let allowed = check_file_path(&entry.path)
        .is_ok_and(|segments| may_access(kind, &segments, Access::Download));
    if !allowed {
        let path = server_text(&entry.path);
        return zb_err(format!(
            "the server listed a path zb will not write: {path}"
        ));
    }
    Ok(entry)
}
