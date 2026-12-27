use std::io::{BufRead, Write};
use serde_json::Value;

pub const MAX_HEADER_BYTES: usize = 32 * 1024;
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
/// /mcp accepts a page snapshot capture payload (base64 JSON up to 32 MiB).
pub const MCP_MAX_BODY_BYTES: usize = 48 * 1024 * 1024;
pub const MAX_HEADERS: usize = 100;

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn headers_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn path(&self) -> &str {
        match self.target.find('?') {
            Some(index) => &self.target[..index],
            None => self.target.as_str(),
        }
    }

    /// Value of the first non-empty cookie with this name, if any.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        for value in self.headers_named("cookie") {
            for part in value.split(';') {
                let part = part.trim();
                if let Some((key, val)) = part.split_once('=') {
                    if key.trim().eq_ignore_ascii_case(name) {
                        let val = val.trim().trim_matches('"');
                        if !val.is_empty() {
                            return Some(val);
                        }
                    }
                }
            }
        }
        None
    }

    pub fn has_origin(&self) -> bool {
        self.headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("origin"))
    }

    /// Exactly one Authorization header, if any.
    fn authorization(&self) -> Option<&str> {
        let mut found = None;
        let mut count = 0;
        for value in self.headers_named("authorization") {
            count += 1;
            if count > 1 {
                return None;
            }
            found = Some(value);
        }
        found
    }

    /// Exactly one Authorization header carrying a non-empty Bearer token.
    pub fn bearer_token(&self) -> Option<&str> {
        let value = self.authorization()?;
        let (scheme, rest) = value.split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("bearer") {
            return None;
        }
        let token = rest.trim();
        if token.is_empty() {
            None
        } else {
            Some(token)
        }
    }

    /// The password of a Basic credential (user:password), for git clients
    /// that only know how to send Basic auth. The password is the same
    /// bearer token the MCP endpoint takes.
    pub fn basic_password(&self) -> Option<String> {
        let value = self.authorization()?;
        let (scheme, rest) = value.split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("basic") {
            return None;
        }
        let decoded = base64_decode(rest.trim())?;
        let text = String::from_utf8(decoded).ok()?;
        let (_, password) = text.split_once(':')?;
        if password.is_empty() {
            None
        } else {
            Some(password.to_string())
        }
    }
}

/// Strict standard-alphabet base64 (padded). None on any malformed input.
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    let mut padding = 0usize;
    for &byte in bytes {
        let value = match byte {
            b'A'..=b'Z' => (byte - b'A') as u32,
            b'a'..=b'z' => (byte - b'a' + 26) as u32,
            b'0'..=b'9' => (byte - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    if padding > 2 {
        return None;
    }
    Some(out)
}

#[derive(Debug)]
pub enum ReadError {
    BadRequest(&'static str),
    HeadersTooLarge,
    BodyTooLarge,
    LengthRequired,
    Timeout,
    Io,
    /// The body could not be written where it was being copied to.
    Write(std::io::Error),
}

// `io::Error` has no equality, so two write failures match on their kind.
impl PartialEq for ReadError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::BadRequest(a), Self::BadRequest(b)) => a == b,
            (Self::Write(a), Self::Write(b)) => a.kind() == b.kind(),
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

fn read_error(e: std::io::Error) -> ReadError {
    match e.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ReadError::Timeout,
        _ => ReadError::Io,
    }
}

fn read_byte<R: BufRead>(reader: &mut R) -> Result<Option<u8>, ReadError> {
    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) => return Err(read_error(e)),
        };
        if available.is_empty() {
            return Ok(None);
        }
        let byte = available[0];
        reader.consume(1);
        return Ok(Some(byte));
    }
}

fn read_head<R: BufRead>(reader: &mut R, cap: usize) -> Result<Option<Vec<u8>>, ReadError> {
    let mut head: Vec<u8> = Vec::new();
    loop {
        let Some(byte) = read_byte(reader)? else {
            if head.is_empty() {
                return Ok(None);
            }
            return Err(ReadError::BadRequest("incomplete request head"));
        };
        head.push(byte);
        if head.len() > cap {
            return Err(ReadError::HeadersTooLarge);
        }
        if head.ends_with(b"\r\n\r\n") {
            return Ok(Some(head));
        }
    }
}

fn read_line<R: BufRead>(reader: &mut R, cap: usize) -> Result<Vec<u8>, ReadError> {
    let mut line: Vec<u8> = Vec::new();
    loop {
        let Some(byte) = read_byte(reader)? else {
            return Err(ReadError::BadRequest("incomplete body"));
        };
        line.push(byte);
        if line.len() > cap {
            return Err(ReadError::HeadersTooLarge);
        }
        if line.ends_with(b"\r\n") {
            line.truncate(line.len() - 2);
            return Ok(line);
        }
    }
}

/// Copy exactly `len` body bytes, a buffer at a time.
pub fn copy_body<R: BufRead, W: Write>(
    reader: &mut R,
    len: u64,
    out: &mut W,
) -> Result<(), ReadError> {
    let mut left = len;
    while left > 0 {
        let available = reader.fill_buf().map_err(read_error)?;
        if available.is_empty() {
            return Err(ReadError::BadRequest("incomplete body"));
        }
        let take = usize::try_from(left).map_or(available.len(), |l| l.min(available.len()));
        out.write_all(&available[..take])
            .map_err(ReadError::Write)?;
        reader.consume(take);
        left -= take as u64;
    }
    Ok(())
}

fn parse_head(head: &[u8]) -> Result<(String, String, String, Vec<(String, String)>), ReadError> {
    let text = std::str::from_utf8(head)
        .map_err(|_| ReadError::BadRequest("request head is not valid text"))?;
    let mut lines = text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or(ReadError::BadRequest("missing request line"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or(ReadError::BadRequest("missing method"))?
        .to_string();
    let target = parts
        .next()
        .ok_or(ReadError::BadRequest("missing target"))?
        .to_string();
    let version = parts
        .next()
        .ok_or(ReadError::BadRequest("missing version"))?
        .to_string();
    if parts.next().is_some() {
        return Err(ReadError::BadRequest("malformed request line"));
    }
    if method.is_empty()
        || !method
            .chars()
            .all(|c| c.is_ascii_uppercase() || c == '-' || c == '_')
    {
        return Err(ReadError::BadRequest("malformed method"));
    }
    if !target.starts_with('/') {
        return Err(ReadError::BadRequest("target must be an absolute path"));
    }
    if target.contains(|c: char| c.is_control() || c == ' ') {
        return Err(ReadError::BadRequest("malformed target"));
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(ReadError::BadRequest("unsupported HTTP version"));
    }
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(ReadError::BadRequest("obsolete line folding"));
        }
        let Some(colon) = line.find(':') else {
            return Err(ReadError::BadRequest("malformed header"));
        };
        let name = &line[..colon];
        let value = line[colon + 1..].trim();
        if name.is_empty()
            || !name.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || matches!(
                        c,
                        '!' | '#'
                            | '$'
                            | '%'
                            | '&'
                            | '\''
                            | '*'
                            | '+'
                            | '-'
                            | '.'
                            | '^'
                            | '_'
                            | '`'
                            | '|'
                            | '~'
                    )
            })
        {
            return Err(ReadError::BadRequest("malformed header name"));
        }
        if value.chars().any(|c| c.is_control()) {
            return Err(ReadError::BadRequest("malformed header value"));
        }
        headers.push((name.to_string(), value.to_string()));
        if headers.len() > MAX_HEADERS {
            return Err(ReadError::HeadersTooLarge);
        }
    }
    Ok((method, target, version, headers))
}

fn header_values<'a>(headers: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

fn content_length(headers: &[(String, String)]) -> Result<Option<usize>, ReadError> {
    let values = header_values(headers, "content-length");
    if values.is_empty() {
        return Ok(None);
    }
    let first = values[0].trim();
    for value in &values[1..] {
        if value.trim() != first {
            return Err(ReadError::BadRequest("conflicting content-length"));
        }
    }
    if first.is_empty() || !first.chars().all(|c| c.is_ascii_digit()) {
        return Err(ReadError::BadRequest("malformed content-length"));
    }
    first
        .parse::<usize>()
        .map(Some)
        .map_err(|_| ReadError::BadRequest("malformed content-length"))
}

fn transfer_encoding(headers: &[(String, String)]) -> Option<String> {
    let values = header_values(headers, "transfer-encoding");
    if values.is_empty() {
        return None;
    }
    let joined: Vec<String> = values
        .iter()
        .flat_map(|value| value.split(','))
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    Some(joined.join(","))
}

fn read_chunked<R: BufRead>(
    reader: &mut R,
    max_body: usize,
    body: &mut Vec<u8>,
) -> Result<(), ReadError> {
    loop {
        let line = read_line(reader, 256)?;
        let text = std::str::from_utf8(&line)
            .map_err(|_| ReadError::BadRequest("malformed chunk size"))?;
        let size_text = text.split(';').next().unwrap_or("").trim();
        if size_text.is_empty() || !size_text.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(ReadError::BadRequest("malformed chunk size"));
        }
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| ReadError::BadRequest("malformed chunk size"))?;
        if size == 0 {
            let mut trailers = 0usize;
            loop {
                let trailer = read_line(reader, 4096)?;
                if trailer.is_empty() {
                    return Ok(());
                }
                trailers += 1;
                if trailers > MAX_HEADERS {
                    return Err(ReadError::HeadersTooLarge);
                }
            }
        }
        if body.len().saturating_add(size) > max_body {
            return Err(ReadError::BodyTooLarge);
        }
        copy_body(reader, size as u64, body)?;
        let mut crlf = [0u8; 2];
        for slot in crlf.iter_mut() {
            *slot = read_byte(reader)?.ok_or(ReadError::BadRequest("incomplete chunk"))?;
        }
        if crlf != [b'\r', b'\n'] {
            return Err(ReadError::BadRequest("malformed chunk terminator"));
        }
    }
}

/// Reads one HTTP/1.1 request. Ok(None) is a clean EOF before any byte.
pub fn read_request<R: BufRead>(
    reader: &mut R,
    max_header: usize,
    max_body: usize,
) -> Result<Option<Request>, ReadError> {
    let Some(mut request) = read_request_head(reader, max_header)? else {
        return Ok(None);
    };
    read_body(reader, &mut request, max_body)?;
    Ok(Some(request))
}

/// [`read_request`] up to the blank line, so a caller can refuse a request
/// before reading its body.
pub fn read_request_head<R: BufRead>(
    reader: &mut R,
    max_header: usize,
) -> Result<Option<Request>, ReadError> {
    let Some(head) = read_head(reader, max_header)? else {
        return Ok(None);
    };
    let (method, target, version, headers) = parse_head(&head)?;
    Ok(Some(Request {
        method,
        target,
        version,
        headers,
        body: Vec::new(),
    }))
}

/// How the body is delimited: the two headers that could disagree are refused
/// together.
fn framing(headers: &[(String, String)]) -> Result<(Option<usize>, Option<String>), ReadError> {
    let length = content_length(headers)?;
    let encoding = transfer_encoding(headers);
    if length.is_some() && encoding.is_some() {
        return Err(ReadError::BadRequest(
            "both transfer-encoding and content-length",
        ));
    }
    Ok((length, encoding))
}

pub fn read_body<R: BufRead>(
    reader: &mut R,
    request: &mut Request,
    max_body: usize,
) -> Result<(), ReadError> {
    match framing(&request.headers)? {
        (_, Some(encoding)) => {
            // Only chunked is decoded: a stacked coding such as
            // "gzip, chunked" would hand back gzip bytes as if they were the body.
            if encoding != "chunked" {
                return Err(ReadError::BadRequest("unsupported transfer-encoding"));
            }
            read_chunked(reader, max_body, &mut request.body)
        }
        (Some(length), None) => {
            if length > max_body {
                return Err(ReadError::BodyTooLarge);
            }
            copy_body(reader, length as u64, &mut request.body)
        }
        (None, None) => Ok(()),
    }
}

/// The length of a body that will be streamed: it must be declared up front,
/// so an oversized one is refused before any of it is read.
pub fn upload_length(request: &Request, max: u64) -> Result<u64, ReadError> {
    let (Some(length), None) = framing(&request.headers)? else {
        return Err(ReadError::LengthRequired);
    };
    let length = length as u64;
    if length > max {
        return Err(ReadError::BodyTooLarge);
    }
    Ok(length)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: Option<&'static str>,
    pub extra_headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn empty(status: u16) -> Self {
        Response {
            status,
            content_type: None,
            extra_headers: vec![],
            body: vec![],
        }
    }

    pub fn json(status: u16, value: &Value) -> Self {
        Response {
            status,
            content_type: Some("application/json"),
            extra_headers: vec![],
            body: serde_json::to_vec(value).unwrap_or_default(),
        }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.extra_headers
            .push((name.to_string(), value.to_string()));
        self
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        206 => "Partial Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        409 => "Conflict",
        408 => "Request Timeout",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        422 => "Unprocessable Content",
        428 => "Precondition Required",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

/// The status line and headers of a response whose body the caller writes.
pub fn write_head<W: Write>(
    writer: &mut W,
    status: u16,
    content_length: u64,
    content_type: Option<&str>,
    extra_headers: &[(String, String)],
) -> std::io::Result<()> {
    write!(writer, "HTTP/1.1 {} {}\r\n", status, reason(status))?;
    write!(writer, "Content-Length: {}\r\n", content_length)?;
    if let Some(content_type) = content_type {
        write!(writer, "Content-Type: {}\r\n", content_type)?;
    }
    for (name, value) in extra_headers {
        write!(writer, "{}: {}\r\n", name, value)?;
    }
    if extra_headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("cache-control"))
    {
        write!(writer, "Connection: close\r\n\r\n")
    } else {
        write!(
            writer,
            "Cache-Control: no-store\r\nConnection: close\r\n\r\n"
        )
    }
}

pub fn write_response<W: Write>(writer: &mut W, response: &Response) -> std::io::Result<()> {
    write_head(
        writer,
        response.status,
        response.body.len() as u64,
        response.content_type,
        &response.extra_headers,
    )?;
    writer.write_all(&response.body)?;
    writer.flush()
}

pub fn write_sse_head<W: Write>(writer: &mut W) -> std::io::Result<()> {
    write!(
        writer,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\nX-Accel-Buffering: no\r\n\r\n"
    )?;
    writer.flush()
}

pub fn sse_data(id: Option<u64>, data: &str) -> String {
    let mut out = String::new();
    if let Some(id) = id {
        out.push_str(&format!("id: {}\n", id));
    }
    for line in data.split('\n') {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out
}

pub fn sse_comment(text: &str) -> String {
    format!(": {}\n\n", text)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Chunked<'a> {
        data: &'a [u8],
        step: usize,
    }

    impl std::io::Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.data.is_empty() {
                return Ok(0);
            }
            let take = self.step.min(self.data.len()).min(buf.len());
            buf[..take].copy_from_slice(&self.data[..take]);
            self.data = &self.data[take..];
            Ok(take)
        }
    }

    fn parse_with_steps(
        raw: &[u8],
        step: usize,
        max_body: usize,
    ) -> Result<Option<Request>, ReadError> {
        let mut reader = std::io::BufReader::new(Chunked { data: raw, step });
        read_request(&mut reader, MAX_HEADER_BYTES, max_body)
    }

    #[test]
    fn parses_a_complete_post() {
        let raw = b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 13\r\n\r\n{\"jsonrpc\":1}";
        let request = parse_with_steps(raw, 4096, MAX_BODY_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.target, "/mcp");
        assert_eq!(request.version, "HTTP/1.1");
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(request.body, b"{\"jsonrpc\":1}");
    }

    #[test]
    fn parses_incrementally_one_byte_at_a_time() {
        let raw = b"GET /mcp?x=1 HTTP/1.1\r\nHost: h\r\nAuthorization: Bearer abc\r\n\r\n";
        for step in [1, 2, 3, 5, 7] {
            let request = parse_with_steps(raw, step, MAX_BODY_BYTES)
                .unwrap()
                .unwrap();
            assert_eq!(request.method, "GET");
            assert_eq!(request.path(), "/mcp");
            assert_eq!(request.bearer_token(), Some("abc"));
            assert!(request.body.is_empty());
        }
    }

    #[test]
    fn chunked_body_decodes_incrementally() {
        let raw = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nX-Trailer: t\r\n\r\n";
        for step in [1, 2, 4, 9] {
            let request = parse_with_steps(raw, step, MAX_BODY_BYTES)
                .unwrap()
                .unwrap();
            assert_eq!(request.body, b"hello world");
        }
    }

    #[test]
    fn oversized_body_is_refused() {
        let raw = b"POST /mcp HTTP/1.1\r\nContent-Length: 100\r\n\r\n";
        let padded = [raw.as_slice(), &[b'x'; 100]].concat();
        assert_eq!(
            parse_with_steps(&padded, 8, 64),
            Err(ReadError::BodyTooLarge)
        );
        let raw = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n40\r\n";
        let padded = [raw.as_slice(), &[b'x'; 64], b"\r\n0\r\n\r\n"].concat();
        assert_eq!(
            parse_with_steps(&padded, 8, 32),
            Err(ReadError::BodyTooLarge)
        );
    }

    #[test]
    fn trailer_flood_is_refused() {
        let mut raw: Vec<u8> =
            b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\n0\r\n".to_vec();
        for i in 0..(MAX_HEADERS + 1) {
            raw.extend_from_slice(format!("X-Trailer-{}: v\r\n", i).as_bytes());
        }
        raw.extend_from_slice(b"\r\n");
        assert_eq!(
            parse_with_steps(&raw, 4096, MAX_BODY_BYTES),
            Err(ReadError::HeadersTooLarge)
        );
    }

    #[test]
    fn oversized_head_is_refused() {
        let mut raw = b"GET / HTTP/1.1\r\n".to_vec();
        for i in 0..500 {
            raw.extend_from_slice(format!("X-H{}: v\r\n", i).as_bytes());
        }
        raw.extend_from_slice(b"\r\n");
        assert_eq!(
            parse_with_steps(&raw, 16, MAX_BODY_BYTES),
            Err(ReadError::HeadersTooLarge)
        );
    }

    #[test]
    fn rejects_smuggling_shapes() {
        let both = b"POST /mcp HTTP/1.1\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
        assert_eq!(
            parse_with_steps(both, 4096, MAX_BODY_BYTES),
            Err(ReadError::BadRequest(
                "both transfer-encoding and content-length"
            ))
        );
        let dup = b"POST /mcp HTTP/1.1\r\nContent-Length: 3\r\nContent-Length: 4\r\n\r\nabcd";
        assert_eq!(
            parse_with_steps(dup, 4096, MAX_BODY_BYTES),
            Err(ReadError::BadRequest("conflicting content-length"))
        );
        let te = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n";
        assert_eq!(
            parse_with_steps(te, 4096, MAX_BODY_BYTES),
            Err(ReadError::BadRequest("unsupported transfer-encoding"))
        );
        // A stacked coding is refused rather than chunk-decoded: the body
        // would still be gzip-compressed.
        let stacked = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n";
        assert_eq!(
            parse_with_steps(stacked, 4096, MAX_BODY_BYTES),
            Err(ReadError::BadRequest("unsupported transfer-encoding"))
        );
    }

    #[test]
    fn rejects_malformed_requests() {
        for raw in [
            &b"POST /mcp\r\n\r\n"[..],
            &b"post /mcp HTTP/1.1\r\n\r\n"[..],
            &b"GET mcp HTTP/1.1\r\n\r\n"[..],
            &b"GET /mcp HTTP/2.0\r\n\r\n"[..],
            &b"GET /mcp HTTP/1.1\r\nBad Header: x\r\n\r\n"[..],
            &b"GET /mcp HTTP/1.1\r\nNoColon\r\n\r\n"[..],
            &b"GET /mcp HTTP/1.1\r\nX: a\r\n folded\r\n\r\n"[..],
        ] {
            assert!(
                matches!(
                    parse_with_steps(raw, 4096, MAX_BODY_BYTES),
                    Err(ReadError::BadRequest(_))
                ),
                "{:?}",
                String::from_utf8_lossy(raw)
            );
        }
    }

    #[test]
    fn clean_eof_is_none_and_partial_head_is_an_error() {
        assert_eq!(parse_with_steps(b"", 4, MAX_BODY_BYTES), Ok(None));
        assert!(matches!(
            parse_with_steps(b"GET / HTTP/1.1\r\n", 4, MAX_BODY_BYTES),
            Err(ReadError::BadRequest(_))
        ));
    }

    #[test]
    fn read_timeout_maps_to_timeout_error() {
        struct Blocked;
        impl std::io::Read for Blocked {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "blocked",
                ))
            }
        }
        let mut reader = std::io::BufReader::new(Blocked);
        assert_eq!(
            read_request(&mut reader, MAX_HEADER_BYTES, MAX_BODY_BYTES),
            Err(ReadError::Timeout)
        );
    }

    #[test]
    fn upload_length_must_be_declared_and_within_the_limit() {
        let of = |headers: &str| {
            let raw = format!("PUT /files HTTP/1.1\r\n{headers}\r\n");
            let mut reader = std::io::BufReader::new(raw.as_bytes());
            let request = read_request_head(&mut reader, MAX_HEADER_BYTES)
                .unwrap()
                .unwrap();
            upload_length(&request, 100)
        };
        assert_eq!(of(""), Err(ReadError::LengthRequired));
        assert_eq!(
            of("Transfer-Encoding: chunked\r\n"),
            Err(ReadError::LengthRequired)
        );
        assert_eq!(of("Content-Length: 101\r\n"), Err(ReadError::BodyTooLarge));
        assert_eq!(of("Content-Length: 100\r\n"), Ok(100));
        assert_eq!(of("Content-Length: 0\r\n"), Ok(0));
        assert!(matches!(
            of("Content-Length: 1\r\nTransfer-Encoding: chunked\r\n"),
            Err(ReadError::BadRequest(_))
        ));
    }

    #[test]
    fn head_is_read_without_touching_the_body() {
        let mut reader =
            std::io::BufReader::new(&b"PUT /files HTTP/1.1\r\nContent-Length: 4\r\n\r\nbody"[..]);
        let request = read_request_head(&mut reader, MAX_HEADER_BYTES)
            .unwrap()
            .unwrap();
        assert!(request.body.is_empty());
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
        assert_eq!(rest, b"body");
    }

    #[test]
    fn body_is_copied_in_pieces_and_exactly() {
        /// Records the largest single write.
        #[derive(Default)]
        struct Sink {
            data: Vec<u8>,
            largest: usize,
        }
        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.largest = self.largest.max(buf.len());
                self.data.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let data: Vec<u8> = (0..3 * MAX_BODY_BYTES).map(|i| (i % 251) as u8).collect();
        let mut reader = std::io::BufReader::with_capacity(4096, data.as_slice());
        let mut sink = Sink::default();
        copy_body(&mut reader, data.len() as u64 - 1, &mut sink).unwrap();
        assert!(sink.data == data[..data.len() - 1]);
        assert!(sink.largest <= 4096, "{}", sink.largest);
        assert_eq!(
            copy_body(&mut reader, 2, &mut sink),
            Err(ReadError::BadRequest("incomplete body"))
        );
    }

    #[test]
    fn bearer_header_parsing() {
        let make = |values: &[&str]| Request {
            method: "GET".to_string(),
            target: "/mcp".to_string(),
            version: "HTTP/1.1".to_string(),
            headers: values
                .iter()
                .map(|v| ("Authorization".to_string(), v.to_string()))
                .collect(),
            body: vec![],
        };
        assert_eq!(make(&["Bearer abc"]).bearer_token(), Some("abc"));
        assert_eq!(make(&["bearer   abc  "]).bearer_token(), Some("abc"));
        assert_eq!(make(&["Bearer "]).bearer_token(), None);
        assert_eq!(make(&["Basic abc"]).bearer_token(), None);
        assert_eq!(make(&["abc"]).bearer_token(), None);
        assert_eq!(make(&["Bearer a", "Bearer b"]).bearer_token(), None);
        assert_eq!(make(&[]).bearer_token(), None);
    }

    #[test]
    fn basic_auth_password_parsing() {
        let make = |values: &[&str]| Request {
            method: "GET".to_string(),
            target: "/git/x".to_string(),
            version: "HTTP/1.1".to_string(),
            headers: values
                .iter()
                .map(|v| ("Authorization".to_string(), v.to_string()))
                .collect(),
            body: vec![],
        };
        // base64("user:token") = dXNlcjp0b2tlbg==
        assert_eq!(
            make(&["Basic dXNlcjp0b2tlbg=="]).basic_password(),
            Some("token".to_string())
        );
        // The password keeps everything after the first colon.
        // base64("user:a:b") = dXNlcjphOmI=
        assert_eq!(
            make(&["basic dXNlcjphOmI="]).basic_password(),
            Some("a:b".to_string())
        );
        assert_eq!(make(&["Bearer abc"]).basic_password(), None);
        assert_eq!(make(&["Basic not-base64!"]).basic_password(), None);
        assert_eq!(make(&["Basic dXNlcg=="]).basic_password(), None);
        assert_eq!(make(&["Basic "]).basic_password(), None);
        assert_eq!(
            make(&["Basic dXNlcjp0b2tlbg==", "Basic dXNlcjp0b2tlbg=="]).basic_password(),
            None
        );
        assert!(base64_decode("YQ==").is_some());
        assert_eq!(base64_decode("YQ==").unwrap(), b"a");
        for bad in ["", "YQ=", "YQ===", "=YQ=", "Y Q ==", "!!!!"] {
            assert_eq!(base64_decode(bad), None, "{:?}", bad);
        }
    }

    #[test]
    fn response_serialization_is_well_formed() {
        let mut out: Vec<u8> = vec![];
        let response = Response::json(200, &serde_json::json!({"ok": true}));
        write_response(&mut out, &response).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("Content-Type: application/json\r\n"));
        assert!(text.contains("Content-Length: 11\r\n"));
        assert!(text.ends_with("\r\n\r\n{\"ok\":true}"));
    }

    #[test]
    fn sse_framing() {
        assert_eq!(sse_data(Some(7), "{\"a\":1}"), "id: 7\ndata: {\"a\":1}\n\n");
        assert_eq!(
            sse_data(None, "line1\nline2"),
            "data: line1\ndata: line2\n\n"
        );
        assert_eq!(sse_comment("keepalive"), ": keepalive\n\n");
    }

    mod tear {
        use super::*;
        use tear_pbt::prelude::*;

        #[derive(Clone, Debug)]
        struct RawRequest {
            method: &'static str,
            target: &'static str,
            headers: Vec<(String, String)>,
            body: Vec<u8>,
            chunked: bool,
            chunk_sizes: Vec<usize>,
            read_step: usize,
        }

        fn request_gen() -> Gen<RawRequest> {
            gens::tuple((
                gens::constant_from(["GET", "POST", "DELETE"]),
                gens::constant_from(["/", "/mcp", "/mcp?x=1", "/a/b/c"]),
                gens::vec(
                    gens::tuple((
                        gens::constant_from(["Host", "X-Test", "Accept"]),
                        gens::alphanumeric().max_len(8),
                    )),
                    0..=3,
                ),
                gens::bytes_len(0..=64),
                gens::bool(),
                gens::vec(gens::u8_range(1..=16), 1..=8),
                gens::u8_range(1..=13),
            ))
            .map(
                |(method, target, headers, body, chunked, chunk_sizes, read_step)| RawRequest {
                    method,
                    target,
                    headers: headers
                        .into_iter()
                        .map(|(name, value)| (name.to_string(), value))
                        .collect(),
                    body,
                    chunked,
                    chunk_sizes: chunk_sizes.into_iter().map(usize::from).collect(),
                    read_step: read_step as usize,
                },
            )
        }

        fn render(req: &RawRequest) -> Vec<u8> {
            let mut out: Vec<u8> = Vec::new();
            out.extend_from_slice(format!("{} {} HTTP/1.1\r\n", req.method, req.target).as_bytes());
            for (name, value) in &req.headers {
                out.extend_from_slice(format!("{}: {}\r\n", name, value).as_bytes());
            }
            if req.chunked {
                out.extend_from_slice(b"Transfer-Encoding: chunked\r\n\r\n");
                let mut offset = 0;
                let mut sizes = req.chunk_sizes.iter().cycle();
                while offset < req.body.len() {
                    let take = (*sizes.next().unwrap()).min(req.body.len() - offset);
                    out.extend_from_slice(format!("{:x}\r\n", take).as_bytes());
                    out.extend_from_slice(&req.body[offset..offset + take]);
                    out.extend_from_slice(b"\r\n");
                    offset += take;
                }
                out.extend_from_slice(b"0\r\n\r\n");
            } else {
                out.extend_from_slice(
                    format!("Content-Length: {}\r\n\r\n", req.body.len()).as_bytes(),
                );
                out.extend_from_slice(&req.body);
            }
            out
        }

        fn parse(req: &RawRequest, max_body: usize) -> Result<Option<Request>, ReadError> {
            parse_with_steps(&render(req), req.read_step, max_body)
        }

        fn expected_headers(req: &RawRequest) -> Vec<(String, String)> {
            let mut expected = req.headers.clone();
            if req.chunked {
                expected.push(("Transfer-Encoding".to_string(), "chunked".to_string()));
            } else {
                expected.push(("Content-Length".to_string(), req.body.len().to_string()));
            }
            expected
        }

        #[tear_pbt::test]
        fn request_round_trips_through_partial_reads_and_both_framings() {
            property(request_gen(), |cx, req: RawRequest| {
                cx.collect(if req.chunked {
                    "chunked"
                } else {
                    "content-length"
                });
                let parsed = parse(&req, 4096).unwrap().unwrap();
                prop_assert_eq!(&parsed.method, req.method);
                prop_assert_eq!(&parsed.target, req.target);
                prop_assert_eq!(&parsed.version, "HTTP/1.1");
                prop_assert_eq!(&parsed.body, &req.body);
                prop_assert_eq!(&parsed.headers, &expected_headers(&req));

                let mut other = req.clone();
                other.chunked = !req.chunked;
                let parsed_other = parse(&other, 4096).unwrap().unwrap();
                prop_assert_eq!(&parsed_other.method, &parsed.method);
                prop_assert_eq!(&parsed_other.target, &parsed.target);
                prop_assert_eq!(&parsed_other.body, &parsed.body);
                prop_assert_eq!(parsed_other.header("content-length").is_some(), req.chunked);
                prop_assert_eq!(
                    parsed_other.header("transfer-encoding").is_some(),
                    !req.chunked
                );
            })
            .check();
        }

        /// Issue #128: this never reproduced outside a loaded full-suite run.
        /// The property is total for every input (both framings must hit the
        /// cap), so the only nondeterminism was the harness: an entropy seed,
        /// `assume!` rejection sampling and wall-clock health checks. The
        /// effective input space is small - only the body length, the body
        /// cap, the framing and the read step reach the parser (body bytes are
        /// opaque and copied verbatim) - so this sweeps all of it instead:
        /// no seed, no rejection sampling, no health checks. The loops are the
        /// case table.
        #[test]
        fn oversized_body_is_refused_in_both_encodings() {
            for chunked in [false, true] {
                for read_step in [1, 5, 7] {
                    for max_body in 0..=63usize {
                        for len in 1..=64usize {
                            let body: Vec<u8> = (0..len).map(|i| (i * 37 + len) as u8).collect();
                            let req = RawRequest {
                                method: "POST",
                                target: "/mcp",
                                headers: vec![],
                                body,
                                chunked,
                                chunk_sizes: vec![3, 7, 1],
                                read_step,
                            };
                            let case = format!(
                                "chunked={chunked} step={read_step} max_body={max_body} len={len}"
                            );
                            let got = parse(&req, max_body);
                            if len > max_body {
                                assert_eq!(got, Err(ReadError::BodyTooLarge), "{case}");
                            } else {
                                match &got {
                                    Ok(Some(parsed)) => {
                                        assert_eq!(parsed.body.len(), len, "{case}")
                                    }
                                    other => panic!("{case}: {other:?}"),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
