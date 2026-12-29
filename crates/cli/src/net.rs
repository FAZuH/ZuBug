use serde_json::{Map, Value};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::util::*;

pub const USER_AGENT: &str = "zb/1";
pub const H1_GRAPHQL: &str = "https://hackerone.com/graphql";
pub const BUGCROWD_BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
pub const BUGCROWD_API_BASE_DEFAULT: &str = "https://hacker-api.bugcrowd.com";
pub const YESWEHACK_API_BASE_DEFAULT: &str = "https://api.yeswehack.com";
pub const YESWEHACK_VDP_URL_DEFAULT: &str = "https://vdp.yeswehack.com/api/v2/content.json";

fn http_request_full(
    url: &str,
    data: Option<&[u8]>,
    content_type: Option<&str>,
    headers: &[(&str, &str)],
    user_agent: &str,
) -> Res<String> {
    let mut cmd = Command::new("curl");
    cmd.arg("-sS")
        .arg("-L")
        .arg("--proto")
        .arg("=http,https")
        .arg("--proto-redir")
        .arg("=http,https")
        .arg("--max-time")
        .arg("30")
        .arg("-A")
        .arg(user_agent)
        .arg("-w")
        .arg("\n__ZB_HTTP_CODE__:%{http_code}")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let use_config_stdin = data.is_none() && !headers.is_empty();
    if use_config_stdin {
        cmd.arg("-K").arg("-");
    } else {
        for (k, v) in headers {
            cmd.arg("-H").arg(format!("{}: {}", k, v));
        }
    }
    if let Some(ct) = content_type {
        cmd.arg("-H").arg(format!("Content-Type: {}", ct));
    }
    if data.is_some() {
        cmd.arg("-X").arg("POST").arg("--data-binary").arg("@-");
    }
    cmd.arg("--").arg(url);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(format!(
                "cannot reach {}: curl is not installed",
                url_text(url)
            ));
        }
        Err(e) => {
            return zb_err(format!(
                "cannot reach {}: {}",
                url_text(url),
                mask_value_str(&os_error_text(&e))
            ))
        }
    };
    if let Some(bytes) = data {
        if let Some(stdin) = child.stdin.as_mut() {
            let _ = stdin.write_all(bytes);
        }
    } else if use_config_stdin {
        if let Some(stdin) = child.stdin.as_mut() {
            for (k, v) in headers {
                let esc_k = k.replace('\\', "\\\\").replace('"', "\\\"");
                let esc_v = v.replace('\\', "\\\\").replace('"', "\\\"");
                let _ = writeln!(stdin, "header = \"{}: {}\"", esc_k, esc_v);
            }
        }
    }
    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => {
            return zb_err(format!(
                "request to {} failed: {}",
                url_text(url),
                os_error_text(&e)
            ))
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    // Split off the marker suffix.
    let marker = "\n__ZB_HTTP_CODE__:";
    let (body, code_str) = match stdout.rfind(marker) {
        Some(idx) => (
            stdout[..idx].to_string(),
            stdout[idx + marker.len()..].trim().to_string(),
        ),
        None => (stdout.clone(), "000".to_string()),
    };
    let code: i64 = code_str.parse().unwrap_or(0);
    if code >= 400 {
        return zb_err(format!("HTTP {} from {}", code, url_text(url)));
    }
    if !output.status.success() || code == 0 {
        let exit_code = output.status.code().unwrap_or(-1);
        return zb_err(format!(
            "cannot reach {}: request failed (curl exit {})",
            url_text(url),
            exit_code
        ));
    }
    Ok(body)
}

pub fn http_request(url: &str, data: Option<&[u8]>, content_type: Option<&str>) -> Res<String> {
    http_request_full(url, data, content_type, &[], USER_AGENT)
}

/// Tests reach loopback stubs; any other use must refuse local addresses.
fn private_network_allowed() -> bool {
    std::env::var("ZB_HTTP_ALLOW_PRIVATE")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

fn ipv4_forbidden(octets: [u8; 4]) -> bool {
    let o = octets;
    o[0] == 0
        || o[0] == 127
        || o[0] == 10
        || (o[0] == 172 && (16..=31).contains(&o[1]))
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        || o[0] >= 224
}

fn ip_forbidden(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => ipv4_forbidden(v4.octets()),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            if s.iter().all(|x| *x == 0) {
                return true;
            }
            if s == [0, 0, 0, 0, 0, 0, 0, 1] {
                return true;
            }
            if (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xff00) == 0xff00
            {
                return true;
            }
            if s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 {
                if s[5] == 0xffff {
                    let o = [
                        (s[6] >> 8) as u8,
                        (s[6] & 0xff) as u8,
                        (s[7] >> 8) as u8,
                        (s[7] & 0xff) as u8,
                    ];
                    return ipv4_forbidden(o);
                }
                // IPv4-compatible ::a.b.c.d is obsolete but still local for
                // the same forbidden ranges.
                let o = [
                    (s[6] >> 8) as u8,
                    (s[6] & 0xff) as u8,
                    (s[7] >> 8) as u8,
                    (s[7] & 0xff) as u8,
                ];
                return ipv4_forbidden(o);
            }
            false
        }
    }
}

/// A resolved address curl is pinned to for one checked host and port.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CurlPin {
    host: String,
    port: u16,
    addr: std::net::IpAddr,
}

impl CurlPin {
    /// `curl --resolve` argument, with bracketed IPv6.
    fn resolve_arg(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let addr = if self.addr.is_ipv6() {
            format!("[{}]", self.addr)
        } else {
            self.addr.to_string()
        };
        format!("{}:{}:{}", host, self.port, addr)
    }
}

/// A checked URL and, for a domain, the address curl must use instead of
/// resolving the hostname again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CheckedUrl {
    url: String,
    pin: Option<CurlPin>,
}

type ResolveFn<'a> = dyn Fn(&str, u16) -> Result<Vec<std::net::SocketAddr>, String> + 'a;

fn resolve_addrs(host: &str, port: u16) -> Result<Vec<std::net::SocketAddr>, String> {
    use std::net::ToSocketAddrs;
    (host, port)
        .to_socket_addrs()
        .map(|addrs| addrs.collect())
        .map_err(|e| os_error_text(&e))
}

/// Accept only http/https URLs and, unless a test override is set, refuse a
/// host that resolves to a local, loopback, private or link-local address.
/// Every resolved address is checked; a domain is pinned to the checked
/// address so curl cannot resolve it differently.
fn check_url_allowed_with<'a>(
    url: &str,
    allow_private: bool,
    resolve: &ResolveFn<'a>,
) -> Res<CheckedUrl> {
    let parsed = zb_http::parse_url(url)?;
    let literal = parsed.host.parse::<std::net::IpAddr>().ok();
    if allow_private {
        return Ok(CheckedUrl {
            url: url.to_string(),
            pin: None,
        });
    }
    if let Some(ip) = literal {
        if ip_forbidden(ip) {
            return Err(forbidden_url(url));
        }
        return Ok(CheckedUrl {
            url: url.to_string(),
            pin: None,
        });
    }
    let addrs = resolve(&parsed.host, parsed.port).map_err(|e| {
        format!(
            "cannot resolve {}: {}",
            url_text(url),
            mask_value_str(&e)
        )
    })?;
    if addrs.is_empty() {
        return zb_err(format!(
            "cannot resolve {}: no addresses",
            url_text(url)
        ));
    }
    if addrs.iter().any(|a| ip_forbidden(a.ip())) {
        return Err(forbidden_url(url));
    }
    Ok(CheckedUrl {
        url: url.to_string(),
        pin: Some(CurlPin {
            host: parsed.host,
            port: parsed.port,
            addr: addrs[0].ip(),
        }),
    })
}

fn forbidden_url(url: &str) -> String {
    format!(
        "refusing to fetch {}: resolves to a loopback, private, link-local or local address; set ZB_HTTP_ALLOW_PRIVATE=1 only for tests",
        url_text(url)
    )
}

struct GetReply {
    code: i64,
    body: String,
    redirect: String,
    success: bool,
    exit_code: i32,
}

/// Marker bytes allowed past the body limit: curl appends the status and
/// redirect markers after the body.
const GET_MARKER_SLACK: usize = 64 * 1024;

fn size_limit_error(url: &str, max_bytes: usize) -> String {
    format!(
        "response from {} exceeds the {} byte limit",
        url_text(url),
        max_bytes
    )
}

fn curl_get_once(
    url: &str,
    max_bytes: usize,
    pin: Option<&CurlPin>,
    curl_program: &str,
) -> Res<GetReply> {
    let mut cmd = Command::new(curl_program);
    cmd.arg("-sS")
        .arg("--proto")
        .arg("=http,https")
        .arg("--proto-redir")
        .arg("=http,https")
        .arg("--max-time")
        .arg("30")
        .arg("--max-filesize")
        .arg(max_bytes.to_string())
        .arg("-A")
        .arg(USER_AGENT)
        .arg("--noproxy")
        .arg("*");
    if let Some(pin) = pin {
        cmd.arg("--resolve").arg(pin.resolve_arg());
    }
    cmd.arg("-w")
        .arg("\n__ZB_HTTP_CODE__:%{http_code}\n__ZB_REDIRECT__:%{redirect_url}")
        .arg("--")
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err(format!(
                "cannot reach {}: curl is not installed",
                url_text(url)
            ))
        }
        Err(e) => {
            return zb_err(format!(
                "cannot reach {}: {}",
                url_text(url),
                mask_value_str(&os_error_text(&e))
            ))
        }
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return zb_err(format!(
            "cannot reach {}: request failed (curl produced no output)",
            url_text(url)
        ));
    };
    let cap = max_bytes.saturating_add(GET_MARKER_SLACK);
    let mut raw = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let mut read_error = None;
    loop {
        match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len().saturating_add(n) > cap {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(size_limit_error(url, max_bytes));
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                read_error = Some(e);
                break;
            }
        }
    }
    drop(stdout);
    if let Some(e) = read_error {
        let _ = child.kill();
        let _ = child.wait();
        return zb_err(format!(
            "cannot reach {}: {}",
            url_text(url),
            mask_value_str(&os_error_text(&e))
        ));
    }
    let output = match child.wait_with_output() {
        Ok(output) => output,
        Err(e) => {
            return zb_err(format!(
                "cannot reach {}: {}",
                url_text(url),
                mask_value_str(&os_error_text(&e))
            ))
        }
    };
    if output.status.code() == Some(63) {
        return Err(size_limit_error(url, max_bytes));
    }
    let stdout = String::from_utf8_lossy(&raw).to_string();
    let marker = "\n__ZB_HTTP_CODE__:";
    let (body, rest) = match stdout.rfind(marker) {
        Some(idx) => (
            stdout[..idx].to_string(),
            stdout[idx + marker.len()..].to_string(),
        ),
        None => (stdout.clone(), "000".to_string()),
    };
    if body.len() > max_bytes {
        return Err(size_limit_error(url, max_bytes));
    }
    let (code_line, redirect_part) = match rest.find("\n__ZB_REDIRECT__:") {
        Some(idx) => (
            rest[..idx].to_string(),
            rest[idx + "\n__ZB_REDIRECT__:".len()..].to_string(),
        ),
        None => (rest.clone(), String::new()),
    };
    let code: i64 = code_line.trim().parse().unwrap_or(0);
    let redirect = redirect_part
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    Ok(GetReply {
        code,
        body,
        redirect,
        success: output.status.success(),
        exit_code: output.status.code().unwrap_or(-1),
    })
}

/// Fetch a URL and return the body with the final URL after redirects.
pub fn http_get_final(url: &str) -> Res<(String, String)> {
    http_get_with_final(
        url,
        crate::snapshots::SNAPSHOT_HTML_MAX_BYTES,
        private_network_allowed(),
        &resolve_addrs,
        "curl",
    )
}

fn is_login_wall_token(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "login"
            | "signin"
            | "sign-in"
            | "sign_in"
            | "auth"
            | "authenticate"
            | "sso"
            | "oauth"
            | "authorize"
            | "session-expired"
            | "session_expired"
            | "expired"
            | "account"
            | "accounts"
    )
}

pub fn has_login_wall_segment(url: &str) -> bool {
    let Ok(parsed) = zb_http::parse_url(url) else {
        return false;
    };
    let path = parsed.path.split(['?', '#']).next().unwrap_or("");
    if path.split('/').any(is_login_wall_token) {
        return true;
    }
    parsed.host.split('.').any(is_login_wall_token)
}

pub fn redirected_to_login_wall(requested: &str, final_url: &str) -> bool {
    has_login_wall_segment(final_url) && !has_login_wall_segment(requested)
}

#[cfg(test)]
fn http_get_with<'a>(
    url: &str,
    max_bytes: usize,
    allow_private: bool,
    resolve: &ResolveFn<'a>,
    curl_program: &str,
) -> Res<String> {
    Ok(http_get_with_final(url, max_bytes, allow_private, resolve, curl_program)?.0)
}

fn http_get_with_final<'a>(
    url: &str,
    max_bytes: usize,
    allow_private: bool,
    resolve: &ResolveFn<'a>,
    curl_program: &str,
) -> Res<(String, String)> {
    let mut current = check_url_allowed_with(url, allow_private, resolve)?;
    for _ in 0..10 {
        let reply = curl_get_once(&current.url, max_bytes, current.pin.as_ref(), curl_program)?;
        if matches!(reply.code, 301 | 302 | 303 | 307 | 308) {
            if reply.redirect.is_empty() {
                return zb_err(format!(
                    "HTTP {} from {} has no redirect location",
                    reply.code,
                    url_text(&current.url)
                ));
            }
            current = check_url_allowed_with(&reply.redirect, allow_private, resolve)?;
            continue;
        }
        if reply.code >= 400 {
            return zb_err(format!(
                "HTTP {} from {}",
                reply.code,
                url_text(&current.url)
            ));
        }
        if !reply.success || reply.code == 0 {
            return zb_err(format!(
                "cannot reach {}: request failed (curl exit {})",
                url_text(&current.url),
                reply.exit_code
            ));
        }
        return Ok((reply.body, current.url));
    }
    zb_err(format!("too many redirects fetching {}", url_text(url)))
}

pub fn http_get_with_headers(
    url: &str,
    headers: &[(&str, &str)],
    user_agent: Option<&str>,
) -> Res<String> {
    http_request_full(url, None, None, headers, user_agent.unwrap_or(USER_AGENT))
}

pub const GITHUB_API_BASE_DEFAULT: &str = "https://api.github.com";

/// Metadata for one GitHub repository, or None when it is not publicly
/// visible (404). GITHUB_TOKEN or GH_TOKEN raises the rate limit when set;
/// ZB_GITHUB_API_BASE overrides the base URL (tests).
pub fn github_repo_meta(owner: &str, repo: &str) -> Res<Option<Value>> {
    let base = std::env::var("ZB_GITHUB_API_BASE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| GITHUB_API_BASE_DEFAULT.to_string());
    let url = format!("{}/repos/{}/{}", base.trim_end_matches('/'), owner, repo);
    let token = std::env::var("GITHUB_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            std::env::var("GH_TOKEN")
                .ok()
                .filter(|t| !t.trim().is_empty())
        });
    let auth = token.map(|t| format!("Bearer {}", t.trim()));
    let mut headers: Vec<(&str, &str)> = vec![("Accept", "application/vnd.github+json")];
    if let Some(a) = &auth {
        headers.push(("Authorization", a));
    }
    match http_get_with_headers(&url, &headers, None) {
        Ok(body) => {
            let parsed: Value = serde_json::from_str(&body)
                .map_err(|e| format!("github returned invalid JSON: {}", e))?;
            Ok(Some(parsed))
        }
        Err(e) if e.starts_with("HTTP 404") => Ok(None),
        Err(e) => Err(e),
    }
}

fn validated_https_url(url: &str) -> Res<String> {
    let trimmed = url.trim();
    let invalid = || "discord webhook URL is invalid".to_string();
    if trimmed.len() < 9
        || trimmed
            .get(..8)
            .map_or(true, |p| !p.eq_ignore_ascii_case("https://"))
    {
        return zb_err(invalid());
    }
    let after_scheme = &trimmed[8..];
    let host = after_scheme
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    if host.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '"' || c == '\\')
    {
        return zb_err(invalid());
    }
    Ok(trimmed.to_string())
}

fn escape_curl_config_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

static HOOK_CURL_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_post_curl_config(dir: &Path, url: &str, timeout_secs: u64) -> Res<PathBuf> {
    let content = format!(
        "url = \"{}\"\nheader = \"Content-Type: application/json\"\nmax-time = {}\n",
        escape_curl_config_value(url),
        timeout_secs
    );
    for _ in 0..16 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let name = format!(
            ".zb-hook-curl-{}-{}-{}.cfg",
            std::process::id(),
            HOOK_CURL_COUNTER.fetch_add(1, Ordering::Relaxed),
            nanos
        );
        let path = dir.join(name);
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return zb_err(format!(
                    "discord webhook request failed: {}",
                    os_error_text(&e)
                ));
            }
        };
        if let Err(e) = file.write_all(content.as_bytes()) {
            let _ = std::fs::remove_file(&path);
            return zb_err(format!(
                "discord webhook request failed: {}",
                os_error_text(&e)
            ));
        }
        return Ok(path);
    }
    zb_err("discord webhook request failed: cannot create curl config")
}
pub fn http_post_json(store_root: &Path, url: &str, body: &[u8], timeout_secs: u64) -> Res<String> {
    let validated = validated_https_url(url)?;
    let config_path = write_post_curl_config(store_root, &validated, timeout_secs)?;
    let result = run_post_curl(&config_path, body);
    let _ = std::fs::remove_file(&config_path);
    result
}

fn run_post_curl(config_path: &Path, body: &[u8]) -> Res<String> {
    let mut cmd = Command::new("curl");
    // The webhook URL travels only in the 0600 -K config file, never in argv
    // (/proc/<pid>/cmdline is world-readable); the body stays on stdin.
    cmd.arg("-sS")
        .arg("-A")
        .arg(USER_AGENT)
        .arg("-K")
        .arg(config_path)
        .arg("-X")
        .arg("POST")
        .arg("--data-binary")
        .arg("@-")
        .arg("-w")
        .arg("\n__ZB_HTTP_CODE__:%{http_code}")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zb_err("discord webhook request failed: curl is not installed");
        }
        Err(e) => {
            return zb_err(format!(
                "discord webhook request failed: {}",
                os_error_text(&e)
            ));
        }
    };
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(body);
    }
    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => {
            return zb_err(format!(
                "discord webhook request failed: {}",
                os_error_text(&e)
            ));
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let marker = "\n__ZB_HTTP_CODE__:";
    let (response_body, code_str) = match stdout.rfind(marker) {
        Some(idx) => (
            stdout[..idx].to_string(),
            stdout[idx + marker.len()..].trim().to_string(),
        ),
        None => (stdout.clone(), "000".to_string()),
    };
    let code: i64 = code_str.parse().unwrap_or(0);
    let exit_code = output.status.code().unwrap_or(-1);
    if (200..300).contains(&code) && output.status.success() {
        return Ok(response_body);
    }
    if code != 0 {
        return zb_err(format!(
            "discord webhook HTTP {} (curl exit {})",
            code, exit_code
        ));
    }
    zb_err(format!(
        "discord webhook request failed (curl exit {})",
        exit_code
    ))
}

const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "tr",
    "table",
    "section",
    "article",
    "header",
    "footer",
    "pre",
    "blockquote",
    "hr",
];

pub(crate) fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let semi = rest[idx..].find(';');
        match semi {
            Some(rel) if rel <= 12 => {
                let ent = &rest[idx + 1..idx + rel];
                let decoded: Option<String> = match ent {
                    "amp" => Some("&".to_string()),
                    "lt" => Some("<".to_string()),
                    "gt" => Some(">".to_string()),
                    "quot" => Some("\"".to_string()),
                    "apos" => Some("'".to_string()),
                    "nbsp" => Some("\u{a0}".to_string()),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    _ if ent.starts_with('#') => ent[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string()),
                    _ => None,
                };
                match decoded {
                    Some(d) => {
                        out.push_str(&d);
                        rest = &rest[idx + rel + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &rest[idx + 1..];
                    }
                }
            }
            _ => {
                out.push('&');
                rest = &rest[idx + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

const NON_RENDERED_TAGS: &[&str] = &["title", "noscript", "template", "script", "style"];
const HEAD_TAGS: &[&str] = &[
    "base",
    "basefont",
    "bgsound",
    "link",
    "meta",
    "title",
    "noscript",
    "noframes",
    "style",
    "script",
    "template",
];

pub fn html_to_text(html: &str) -> String {
    let mut parts: Vec<String> = vec![];
    let mut hidden: Vec<&'static str> = vec![];
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        if lt > 0 {
            push_text(&mut parts, &mut hidden, &rest[..lt]);
        }
        let tail = &rest[lt..];
        if tail.starts_with("<!--") {
            rest = match tail.find("-->") {
                Some(end) => &tail[end + 3..],
                None => "",
            };
            continue;
        }
        let Some(gt_rel) = tail.find('>') else {
            push_text(&mut parts, &mut hidden, tail);
            rest = "";
            break;
        };
        let tag_raw = &tail[1..gt_rel];
        let tag_trimmed = tag_raw.trim();
        let (closing, name_part) = if let Some(stripped) = tag_trimmed.strip_prefix('/') {
            (true, stripped.trim_start())
        } else {
            (false, tag_trimmed)
        };
        let name: String = name_part
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        let self_closing = !closing && tag_trimmed.ends_with('/');
        rest = &tail[gt_rel + 1..];
        if name.is_empty() {
            continue;
        }

        if closing {
            if let Some(pos) = hidden.iter().rposition(|tag| *tag == name) {
                hidden.truncate(pos);
            } else if name == "head" {
                if let Some(pos) = hidden.iter().rposition(|tag| *tag == "title") {
                    hidden.truncate(pos);
                }
            }
            if BLOCK_TAGS.contains(&name.as_str()) && hidden.is_empty() {
                parts.push("\n".to_string());
            }
            continue;
        }

        let in_head = hidden.iter().any(|tag| *tag == "head");
        let top_title = hidden.last().map(|tag| *tag == "title").unwrap_or(false);
        let head_tag = HEAD_TAGS.contains(&name.as_str());
        if (in_head || top_title) && !head_tag {
            if let Some(pos) = hidden.iter().rposition(|tag| *tag == "head") {
                hidden.truncate(pos);
            } else if top_title {
                hidden.pop();
            }
        }

        if name == "head" {
            if !self_closing && !hidden.contains(&"head") {
                hidden.push("head");
            }
        } else if let Some(tag) = NON_RENDERED_TAGS
            .iter()
            .find(|tag| **tag == name)
            .copied()
        {
            let top_is_raw = matches!(
                hidden.last().copied(),
                Some("title") | Some("script") | Some("style")
            );
            if !top_is_raw {
                hidden.push(tag);
            }
        } else if BLOCK_TAGS.contains(&name.as_str()) && hidden.is_empty() {
            parts.push("\n".to_string());
        }
    }
    push_text(&mut parts, &mut hidden, rest);
    // Python logic: strip lines, drop leading/repeated blank lines
    let joined: String = parts.concat();
    let mut out: Vec<String> = vec![];
    for line in joined.split('\n') {
        let stripped = line.trim().to_string();
        if stripped.is_empty()
            && (out.is_empty() || out.last().map(|l: &String| l.is_empty()).unwrap_or(false))
        {
            continue;
        }
        out.push(stripped);
    }
    out.join("\n").trim().to_string()
}

fn push_text(parts: &mut Vec<String>, hidden: &mut Vec<&'static str>, text: &str) {
    if text.is_empty() {
        return;
    }
    if hidden.is_empty() {
        parts.push(decode_entities(text));
        return;
    }
    if hidden.len() == 1 && hidden[0] == "head" {
        let decoded = decode_entities(text);
        if decoded.chars().any(|c| !c.is_whitespace()) {
            hidden.pop();
            parts.push(decoded);
        }
    }
}

fn band_value(node: &Value, key: &str, use_range: bool) -> Value {
    let value = node.get(key).cloned().unwrap_or(Value::Null);
    if value.is_null() {
        return Value::Null;
    }
    if use_range {
        let minimum = node
            .get(&format!("{}_minimum", key))
            .cloned()
            .unwrap_or(Value::Null);
        return Value::Array(vec![minimum, value]);
    }
    value
}

pub fn map_h1_payout_rows(team: &Value) -> Vec<Value> {
    let table = team.get("bounty_table").cloned().unwrap_or(Value::Null);
    let edges = table
        .get("bounty_table_rows")
        .and_then(|t| t.get("edges"))
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rows = vec![];
    for edge in edges.iter() {
        let node = edge.get("node").cloned().unwrap_or(Value::Null);
        let use_range = value_is_truthy(node.get("use_range"));
        let mut row = make_obj(vec![
            ("name", node.get("name").cloned().unwrap_or(Value::Null)),
            ("use_range", Value::Bool(use_range)),
            ("low", band_value(&node, "low", use_range)),
            ("medium", band_value(&node, "medium", use_range)),
            ("high", band_value(&node, "high", use_range)),
            ("critical", band_value(&node, "critical", use_range)),
        ]);
        let all_none = ["low", "medium", "high", "critical"]
            .iter()
            .all(|k| row.get(*k).map(|v| v.is_null()).unwrap_or(true));
        if all_none {
            continue;
        }
        let scope_asset = node
            .get("structured_scope")
            .and_then(|sc| sc.get("asset_identifier"))
            .cloned()
            .unwrap_or(Value::Null);
        if value_is_truthy(Some(&scope_asset)) {
            row.as_object_mut()
                .map(|o| o.insert("_scope_asset".to_string(), scope_asset));
        }
        rows.push(row);
    }
    rows
}

pub fn payout_row_for_scope(node: &Value, rows: &[Value]) -> Value {
    // Fallback order: API link, reverse scope link, the only row, then a
    // bracketed row-name token in the instruction text. None = unmapped.
    let linked = node
        .get("bounty_table_rows")
        .and_then(|t| t.get("edges"))
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default();
    for edge in linked.iter() {
        let name = edge
            .get("node")
            .and_then(|n| n.get("name"))
            .cloned()
            .unwrap_or(Value::Null);
        if rows.iter().any(|r| r.get("name") == Some(&name)) {
            return name;
        }
    }
    let asset = node.get("asset_identifier").cloned().unwrap_or(Value::Null);
    for row in rows {
        if row.get("_scope_asset") == Some(&asset) {
            return row.get("name").cloned().unwrap_or(Value::Null);
        }
    }
    if rows.len() == 1 {
        return rows[0].get("name").cloned().unwrap_or(Value::Null);
    }
    let instruction = node
        .get("instruction")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let lower_instruction = instruction.to_lowercase();
    for row in rows {
        if let Some(name) = row.get("name").and_then(|v| v.as_str()) {
            if !name.is_empty() && lower_instruction.contains(&format!("[{}]", name.to_lowercase()))
            {
                return Value::String(name.to_string());
            }
        }
    }
    Value::Null
}

pub fn map_scopes(structured: Option<&Value>, payout_rows: &[Value]) -> Vec<Value> {
    let mut scopes = vec![];
    let edges = structured
        .and_then(|s| s.get("edges"))
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default();
    for edge in edges.iter() {
        let node = edge.get("node").cloned().unwrap_or(Value::Null);
        let Some(asset) = node
            .get("asset_identifier")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
        else {
            continue;
        };
        if asset.is_empty() {
            continue;
        }
        let bounty_v = node
            .get("eligible_for_bounty")
            .cloned()
            .unwrap_or(Value::Null);
        let bounty = if bounty_v.is_null() {
            Value::Null
        } else {
            Value::Bool(value_is_truthy(Some(&bounty_v)))
        };
        let submission_v = node
            .get("eligible_for_submission")
            .cloned()
            .unwrap_or(Value::Null);
        let submission = if submission_v.is_null() {
            Value::Null
        } else {
            Value::Bool(value_is_truthy(Some(&submission_v)))
        };
        let max_severity_v = node.get("max_severity").cloned().unwrap_or(Value::Null);
        let max_severity = if value_is_truthy(Some(&max_severity_v)) {
            Value::String(python_str(&max_severity_v).to_lowercase())
        } else {
            Value::Null
        };
        let instruction = node
            .get("instruction")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut row = make_obj(vec![
            ("asset", Value::String(asset)),
            (
                "type",
                node.get("asset_type").cloned().unwrap_or(Value::Null),
            ),
            ("bounty", bounty),
            ("submission", submission),
            ("max_severity", max_severity),
            ("payout_row", payout_row_for_scope(&node, payout_rows)),
            ("instruction", Value::String(instruction)),
        ]);
        if value_is_truthy(node.get("archived_at")) {
            if let Some(obj) = row.as_object_mut() {
                obj.insert("archived".to_string(), Value::Bool(true));
            }
        }
        scopes.push(row);
    }
    scopes
}

pub const H1_STATES: &[(&str, &str)] = &[
    ("open", "open"),
    ("paused", "paused"),
    ("disabled", "closed"),
    ("closed", "closed"),
];

pub fn clean_payout_rows(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let mut clean = Map::new();
            if let Some(row_obj) = row.as_object() {
                for (k, v) in row_obj.iter() {
                    if !k.starts_with('_') {
                        clean.insert(k.clone(), v.clone());
                    }
                }
            }
            Value::Object(clean)
        })
        .collect()
}

pub fn payout_value(source: &str, rows: Vec<Value>, fetched_at: &str) -> Value {
    make_obj(vec![
        ("rows", Value::Array(rows)),
        ("source", Value::String(source.to_string())),
        ("fetched_at", Value::String(fetched_at.to_string())),
    ])
}

pub fn derive_offers_bounties(scopes: &[Value]) -> Option<bool> {
    let live: Vec<&Value> = scopes
        .iter()
        .filter(|s| !crate::scope::row_is_archived(s))
        .collect();
    if live.is_empty() {
        return None;
    }
    if live
        .iter()
        .any(|s| s.get("bounty") == Some(&Value::Bool(true)))
    {
        return Some(true);
    }
    if live
        .iter()
        .all(|s| s.get("bounty") == Some(&Value::Bool(false)))
    {
        return Some(false);
    }
    None
}

pub fn apply_h1_team(record: &mut Value, team: &Value, fetched_at: Option<&str>) {
    let state_raw = team
        .get("submission_state")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let state = H1_STATES
        .iter()
        .find(|(k, _)| *k == state_raw)
        .map(|(_, v)| *v);
    let Some(obj) = record.as_object_mut() else {
        return;
    };
    if let Some(s) = state {
        obj.insert("state".to_string(), Value::String(s.to_string()));
    }
    for (team_key, rec_key) in [
        ("offers_bounties", "offers_bounties"),
        ("i_must_verify_identity_to_submit", "idv_required"),
        ("formatted_bounties_paid_last_90_days", "paid_90d"),
    ] {
        if let Some(v) = team.get(team_key) {
            if !v.is_null() {
                obj.insert(rec_key.to_string(), v.clone());
            }
        }
    }
    let payout_rows = map_h1_payout_rows(team);
    let handle_v = if value_is_truthy(team.get("handle")) {
        team.get("handle").cloned().unwrap_or(Value::Null)
    } else {
        obj.get("handle").cloned().unwrap_or(Value::Null)
    };
    let fetched = match fetched_at {
        Some(f) if !f.is_empty() => f.to_string(),
        _ => utc_now(),
    };
    obj.insert(
        "payout".to_string(),
        payout_value(
            &format!("https://hackerone.com/{}", python_str(&handle_v)),
            clean_payout_rows(&payout_rows),
            &fetched,
        ),
    );
    if team
        .get("structured_scopes")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        let scopes = map_scopes(team.get("structured_scopes"), &payout_rows);
        if let Some(derived) = derive_offers_bounties(&scopes) {
            obj.insert("offers_bounties".to_string(), Value::Bool(derived));
        }
        obj.insert("scope".to_string(), Value::Array(scopes));
    }
}

/// The most scope rows one team query returns.
pub const H1_SCOPE_CAP: usize = 500;

pub fn fetch_h1_team(handle: &str) -> Res<Value> {
    let query_template = "query { team(handle: __HANDLE__) { handle name submission_state offers_bounties formatted_bounties_paid_last_90_days i_must_verify_identity_to_submit policy bounty_table { bounty_table_rows(first: 20) { edges { node { name use_range low low_minimum medium medium_minimum high high_minimum critical critical_minimum structured_scope { asset_identifier } } } } } structured_scopes(first: __CAP__) { pageInfo { hasNextPage } edges { node { asset_identifier asset_type eligible_for_bounty eligible_for_submission max_severity archived_at instruction bounty_table_rows(first: 5) { edges { node { name } } } } } } } }";
    let query = query_template
        .replace("__CAP__", &H1_SCOPE_CAP.to_string())
        .replace("__HANDLE__", &serde_json::to_string(handle).unwrap());
    let mut body_map = Map::new();
    body_map.insert("query".to_string(), Value::String(query));
    let body = serde_json::to_string(&Value::Object(body_map))
        .unwrap()
        .into_bytes();
    let raw = http_request(H1_GRAPHQL, Some(&body), Some("application/json"))?;
    let payload: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return zb_err("hackerone graphql returned invalid JSON"),
    };
    if let Some(errors) = payload.get("errors") {
        if value_is_truthy(Some(errors)) {
            let first = errors
                .as_array()
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or(Value::Null);
            let message = match &first {
                Value::Object(_) => first.get("message").cloned().unwrap_or(Value::Null),
                other => other.clone(),
            };
            return zb_err(format!("hackerone graphql error: {}", python_str(&message)));
        }
    }
    let team = payload
        .get("data")
        .and_then(|d| d.get("team"))
        .cloned()
        .unwrap_or(Value::Null);
    if !team.is_object() {
        return zb_err(format!("hackerone team not found: {}", handle));
    }
    Ok(team)
}

pub fn brief_version_path(html: &str) -> Option<String> {
    let attr = "data-api-endpoints";
    let start = html.find(attr)?;
    let rest = &html[start + attr.len()..];
    let eq = rest.find('=')?;
    let after = rest[eq + 1..].trim_start();
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &after[quote.len_utf8()..];
    let end = inner.find(quote)?;
    let decoded = decode_entities(&inner[..end]);
    let parsed: Value = serde_json::from_str(&decoded).ok()?;
    let found = parsed
        .get("engagementBriefApi")?
        .get("getBriefVersionDocument")?
        .as_str()?;
    if found.is_empty() {
        None
    } else {
        Some(found.to_string())
    }
}

fn bugcrowd_num(v: Option<&Value>) -> Option<Value> {
    match v {
        Some(Value::Number(n)) => Some(Value::Number(n.clone())),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number),
        _ => None,
    }
}

fn bugcrowd_cents(v: Option<&Value>) -> Option<Value> {
    let cents = match v {
        Some(Value::Number(n)) => n.as_f64()?,
        Some(Value::String(s)) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if !cents.is_finite() {
        return None;
    }
    let dollars = cents / 100.0;
    if dollars.fract() == 0.0 && dollars.abs() < 9.0e15 {
        Some(Value::Number((dollars as i64).into()))
    } else {
        serde_json::Number::from_f64(dollars).map(Value::Number)
    }
}

type BugcrowdBand = (Option<Value>, Option<Value>);

fn bugcrowd_band_value(band: &BugcrowdBand, use_range: bool) -> Value {
    match (&band.0, &band.1) {
        (None, None) => Value::Null,
        _ if use_range => Value::Array(vec![
            band.0.clone().unwrap_or(Value::Null),
            band.1.clone().unwrap_or(Value::Null),
        ]),
        _ => band
            .1
            .clone()
            .or_else(|| band.0.clone())
            .unwrap_or(Value::Null),
    }
}

fn bugcrowd_row_bands(bands: &[BugcrowdBand; 5]) -> [BugcrowdBand; 4] {
    let low = if bands[3].0.is_none() && bands[3].1.is_none() {
        bands[4].clone()
    } else {
        bands[3].clone()
    };
    [bands[0].clone(), bands[1].clone(), bands[2].clone(), low]
}

fn bugcrowd_row(name: Value, bands: [BugcrowdBand; 4]) -> Option<Value> {
    if bands.iter().all(|b| b.0.is_none() && b.1.is_none()) {
        return None;
    }
    let use_range = bands.iter().any(|b| b.0.is_some() && b.1.is_some());
    Some(make_obj(vec![
        ("name", name),
        ("use_range", Value::Bool(use_range)),
        ("low", bugcrowd_band_value(&bands[3], use_range)),
        ("medium", bugcrowd_band_value(&bands[2], use_range)),
        ("high", bugcrowd_band_value(&bands[1], use_range)),
        ("critical", bugcrowd_band_value(&bands[0], use_range)),
    ]))
}

fn bugcrowd_name_value(name: &str) -> Value {
    if name.is_empty() {
        Value::Null
    } else {
        Value::String(name.to_string())
    }
}

fn bugcrowd_brief_bands(group: &Value) -> ([BugcrowdBand; 5], bool) {
    let mut bands: [BugcrowdBand; 5] = Default::default();
    let mut any_end = false;
    for i in 1..=5usize {
        let entry = group
            .get("rewardRangeData")
            .and_then(|r| r.get(i.to_string()));
        let mut min = entry
            .and_then(|e| e.get("min"))
            .and_then(|v| bugcrowd_num(Some(v)));
        let mut max = entry
            .and_then(|e| e.get("max"))
            .and_then(|v| bugcrowd_num(Some(v)));
        if min.is_none() {
            min = group
                .get("rewardRange")
                .and_then(|r| r.get(format!("p{}MinCents", i)))
                .and_then(|v| bugcrowd_cents(Some(v)));
        }
        if max.is_none() {
            max = group
                .get("rewardRange")
                .and_then(|r| r.get(format!("p{}MaxCents", i)))
                .and_then(|v| bugcrowd_cents(Some(v)));
        }
        if min.is_some() || max.is_some() {
            any_end = true;
        }
        bands[i - 1] = (min, max);
    }
    (bands, any_end)
}

/// Bugcrowd target names arrive padded and with glob wildcards escaped;
/// a scope row must be trimmed and matchable.
fn clean_target(asset: &str) -> String {
    asset.trim().replace("\\*", "*")
}

pub fn map_bugcrowd_brief(brief: &Value) -> (Vec<Value>, Vec<Value>, bool) {
    let data = brief.get("data").filter(|v| v.is_object()).unwrap_or(brief);
    let groups = data
        .get("scope")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rows: Vec<Value> = vec![];
    let mut offers = false;
    let mut infos: Vec<(String, bool, bool, Value)> = vec![];
    for group in groups.iter() {
        let name = group
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let in_scope = value_is_truthy(group.get("inScope"));
        let (bands, any_end) = bugcrowd_brief_bands(group);
        if any_end {
            offers = true;
        }
        let row = bugcrowd_row(bugcrowd_name_value(&name), bugcrowd_row_bands(&bands));
        let produced = row.is_some();
        if let Some(r) = row {
            rows.push(r);
        }
        let targets = group.get("targets").cloned().unwrap_or(Value::Null);
        infos.push((name, in_scope, produced, targets));
    }
    let mut scopes: Vec<Value> = vec![];
    for (name, in_scope, produced, targets) in infos.iter() {
        let Some(target_list) = targets.as_array() else {
            continue;
        };
        for target in target_list.iter() {
            let uri = target.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            let tname = target.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let asset = clean_target(if !uri.is_empty() { uri } else { tname });
            if asset.is_empty() {
                continue;
            }
            scopes.push(make_obj(vec![
                ("asset", Value::String(asset)),
                ("bounty", Value::Bool(*in_scope && offers)),
                ("submission", Value::Bool(*in_scope)),
                (
                    "payout_row",
                    if *produced {
                        bugcrowd_name_value(name)
                    } else {
                        Value::Null
                    },
                ),
            ]));
        }
    }
    (rows, scopes, offers)
}

fn official_lookup<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    if let Some(v) = root.get(key) {
        return Some(v);
    }
    if let Some(data) = root.get("data") {
        if let Some(v) = data.get(key) {
            return Some(v);
        }
        if let Some(attrs) = data.get("attributes") {
            if let Some(v) = attrs.get(key) {
                return Some(v);
            }
        }
    }
    if let Some(attrs) = root.get("attributes") {
        if let Some(v) = attrs.get(key) {
            return Some(v);
        }
    }
    None
}

fn official_list(root: &Value, key: &str) -> Vec<Value> {
    official_lookup(root, key)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn official_bands(rr: Option<&Value>) -> ([BugcrowdBand; 5], bool) {
    let mut bands: [BugcrowdBand; 5] = Default::default();
    let mut any_end = false;
    let Some(rr) = rr else {
        return (bands, false);
    };
    for i in 1..=5usize {
        let nested = rr.get(format!("p{}", i));
        let mut min = nested
            .and_then(|n| n.get("min_cents"))
            .and_then(|v| bugcrowd_cents(Some(v)));
        let mut max = nested
            .and_then(|n| n.get("max_cents"))
            .and_then(|v| bugcrowd_cents(Some(v)));
        if min.is_none() {
            min = rr
                .get(format!("p{}_min_cents", i))
                .and_then(|v| bugcrowd_cents(Some(v)));
        }
        if max.is_none() {
            max = rr
                .get(format!("p{}_max_cents", i))
                .and_then(|v| bugcrowd_cents(Some(v)));
        }
        if min.is_some() || max.is_some() {
            any_end = true;
        }
        bands[i - 1] = (min, max);
    }
    (bands, any_end)
}

pub fn map_official(scope_json: &Value, brief_json: &Value) -> (Vec<Value>, Vec<Value>, bool) {
    let in_items = official_list(scope_json, "in_scope");
    let out_items = official_list(scope_json, "out_of_scope");
    let mut offers = false;
    let mut group_order: Vec<String> = vec![];
    let mut group_bands: Vec<[BugcrowdBand; 5]> = vec![];
    for item in in_items.iter() {
        let gname = item
            .get("target_group_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (bands, any_end) = official_bands(item.get("reward_range"));
        if any_end {
            offers = true;
        }
        let idx = match group_order.iter().position(|g| *g == gname) {
            Some(i) => i,
            None => {
                group_order.push(gname);
                group_bands.push(Default::default());
                group_order.len() - 1
            }
        };
        for p in 0..5 {
            if group_bands[idx][p].0.is_none() && bands[p].0.is_some() {
                group_bands[idx][p].0 = bands[p].0.clone();
            }
            if group_bands[idx][p].1.is_none() && bands[p].1.is_some() {
                group_bands[idx][p].1 = bands[p].1.clone();
            }
        }
    }
    let mut rows: Vec<Value> = vec![];
    let mut produced: Vec<bool> = vec![];
    for (idx, gname) in group_order.iter().enumerate() {
        let bands = &group_bands[idx];
        match bugcrowd_row(bugcrowd_name_value(gname), bugcrowd_row_bands(bands)) {
            Some(r) => {
                rows.push(r);
                produced.push(true);
            }
            None => produced.push(false),
        }
    }
    let (brief_bands, brief_any_end) = official_bands(official_lookup(brief_json, "reward_range"));
    if brief_any_end {
        offers = true;
    }
    let program_max = official_lookup(brief_json, "reward_range")
        .and_then(|rr| rr.get("program_max_cents"))
        .and_then(|v| bugcrowd_cents(Some(v)))
        .or_else(|| {
            official_lookup(brief_json, "program_max_cents").and_then(|v| bugcrowd_cents(Some(v)))
        });
    if program_max.is_some() {
        offers = true;
    }
    if rows.is_empty() {
        if let Some(r) = bugcrowd_row(
            Value::String("Bugcrowd rewards".to_string()),
            bugcrowd_row_bands(&brief_bands),
        ) {
            rows.push(r);
        } else if let Some(max) = program_max {
            rows.push(make_obj(vec![
                ("name", Value::String("Bugcrowd rewards".to_string())),
                ("use_range", Value::Bool(false)),
                ("low", Value::Null),
                ("medium", Value::Null),
                ("high", Value::Null),
                ("critical", max),
            ]));
        }
    }
    let mut scopes: Vec<Value> = vec![];
    for item in in_items.iter() {
        let asset = clean_target(item.get("value").and_then(|v| v.as_str()).unwrap_or(""));
        if asset.is_empty() {
            continue;
        }
        let gname = item
            .get("target_group_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let idx = group_order.iter().position(|g| g == gname);
        let payout_row = match idx {
            Some(i) if produced.get(i).copied().unwrap_or(false) => bugcrowd_name_value(gname),
            _ => Value::Null,
        };
        scopes.push(make_obj(vec![
            ("asset", Value::String(asset)),
            ("bounty", Value::Bool(offers)),
            ("submission", Value::Bool(true)),
            ("payout_row", payout_row),
        ]));
    }
    for item in out_items.iter() {
        let asset = clean_target(item.get("value").and_then(|v| v.as_str()).unwrap_or(""));
        if asset.is_empty() {
            continue;
        }
        scopes.push(make_obj(vec![
            ("asset", Value::String(asset)),
            ("bounty", Value::Bool(false)),
            ("submission", Value::Bool(false)),
            ("payout_row", Value::Null),
        ]));
    }
    (rows, scopes, offers)
}

pub struct BugcrowdFetch {
    pub rows: Vec<Value>,
    pub scope_rows: Vec<Value>,
    pub offers_bounties: bool,
    pub source: String,
    pub policy_text: String,
}

pub fn apply_bugcrowd_result(
    record: &mut Value,
    rows: Vec<Value>,
    scope_rows: Vec<Value>,
    offers: bool,
    source: &str,
    fetched_at: &str,
) {
    let Some(obj) = record.as_object_mut() else {
        return;
    };
    obj.insert("offers_bounties".to_string(), Value::Bool(offers));
    obj.insert(
        "payout".to_string(),
        payout_value(source, clean_payout_rows(&rows), fetched_at),
    );
    obj.insert("scope".to_string(), Value::Array(scope_rows));
}

fn bugcrowd_brief_text(brief: &Value) -> String {
    let data = brief.get("data").filter(|v| v.is_object()).unwrap_or(brief);
    let brief_obj = data.get("brief");
    for key in ["descriptionHtml", "description"] {
        if let Some(s) = brief_obj.and_then(|b| b.get(key)).and_then(|v| v.as_str()) {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn official_text(brief: &Value, engagement: &Value) -> String {
    for source in [brief, engagement] {
        for key in ["description_html", "description", "tagline", "name"] {
            if let Some(s) = official_lookup(source, key).and_then(|v| v.as_str()) {
                if !s.is_empty() {
                    return s.to_string();
                }
            }
        }
    }
    String::new()
}

fn bugcrowd_brief_url(found: &str) -> String {
    if found.starts_with("http://") || found.starts_with("https://") {
        if found.ends_with(".json") {
            found.to_string()
        } else {
            format!("{}.json", found)
        }
    } else {
        let with_slash = if found.starts_with('/') {
            found.to_string()
        } else {
            format!("/{}", found)
        };
        if with_slash.ends_with(".json") {
            format!("https://bugcrowd.com{}", with_slash)
        } else {
            format!("https://bugcrowd.com{}.json", with_slash)
        }
    }
}

fn bugcrowd_brief_shape_ok(v: &Value) -> bool {
    v.get("data")
        .and_then(|d| d.get("scope"))
        .map(|s| s.is_array())
        .unwrap_or(false)
}

fn official_scope_shape_ok(v: &Value) -> bool {
    official_lookup(v, "in_scope")
        .map(|s| s.is_array())
        .unwrap_or(false)
}

pub fn fetch_bugcrowd_brief(handle: &str) -> Res<BugcrowdFetch> {
    let page_url = format!("https://bugcrowd.com/engagements/{}", handle);
    let html = http_get_with_headers(&page_url, &[], Some(BUGCROWD_BROWSER_UA))?;
    let found = brief_version_path(&html)
        .ok_or_else(|| format!("bugcrowd brief endpoint not found for {}", handle))?;
    let brief_url = bugcrowd_brief_url(&found);
    let raw = http_get_with_headers(&brief_url, &[], Some(BUGCROWD_BROWSER_UA))?;
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return zb_err("bugcrowd brief returned invalid JSON"),
    };
    if !bugcrowd_brief_shape_ok(&parsed) {
        return zb_err("bugcrowd brief missing data.scope array");
    }
    let (rows, scope_rows, offers) = map_bugcrowd_brief(&parsed);
    Ok(BugcrowdFetch {
        rows,
        scope_rows,
        offers_bounties: offers,
        source: brief_url,
        policy_text: bugcrowd_brief_text(&parsed),
    })
}

fn bugcrowd_resolve_url(base: &str, link: Option<&str>, fallback: &str) -> String {
    match link {
        Some(u) if u.starts_with("http://") || u.starts_with("https://") => u.to_string(),
        Some(u) if u.starts_with('/') => format!("{}{}", base, u),
        Some(u) if !u.is_empty() => format!("{}/{}", base, u.trim_start_matches('/')),
        _ => format!("{}/{}", base, fallback),
    }
}

pub fn bugcrowd_token_file_path_from_with_config(
    token_file_env: Option<String>,
    zubug_config_dir: Option<String>,
    xdg_config_home: Option<String>,
    home: Option<String>,
) -> std::path::PathBuf {
    if let Some(p) = token_file_env {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            if trimmed == "~" {
                if let Some(h) = &home {
                    if !h.is_empty() {
                        return std::path::PathBuf::from(h);
                    }
                }
            } else if let Some(rest) = trimmed.strip_prefix("~/") {
                if let Some(h) = &home {
                    if !h.is_empty() {
                        return std::path::PathBuf::from(h).join(rest);
                    }
                }
            }
            return std::path::PathBuf::from(trimmed);
        }
    }
    let home_path = home
        .as_deref()
        .filter(|h| !h.trim().is_empty())
        .map(std::path::Path::new)
        .unwrap_or_else(|| std::path::Path::new("~"));
    crate::dirs::config_dir_from(zubug_config_dir.as_deref(), xdg_config_home.as_deref(), home_path)
        .join("bugcrowd-token")
}

#[cfg(test)]
pub fn bugcrowd_token_file_path_from(
    token_file_env: Option<String>,
    xdg_config_home: Option<String>,
    home: Option<String>,
) -> std::path::PathBuf {
    bugcrowd_token_file_path_from_with_config(token_file_env, None, xdg_config_home, home)
}

pub fn bugcrowd_token_file_path() -> std::path::PathBuf {
    bugcrowd_token_file_path_from_with_config(
        std::env::var("ZB_BUGCROWD_TOKEN_FILE").ok(),
        std::env::var("ZUBUG_CONFIG_DIR").ok(),
        std::env::var("XDG_CONFIG_HOME").ok(),
        std::env::var("HOME").ok(),
    )
}

pub fn resolve_bugcrowd_token_from(
    env_value: Option<String>,
    file_path: Option<std::path::PathBuf>,
) -> Option<String> {
    if let Some(v) = env_value {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let path = file_path?;
    let content = std::fs::read_to_string(path).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn resolve_bugcrowd_token() -> Option<String> {
    resolve_bugcrowd_token_from(
        std::env::var("ZB_BUGCROWD_API_TOKEN").ok(),
        Some(bugcrowd_token_file_path()),
    )
}

/// The official API when a token is set and answers, else the public brief;
/// true marks the brief.
pub fn fetch_bugcrowd(handle: &str) -> Result<(BugcrowdFetch, bool), String> {
    let mut official = None;
    if let Some(token) = resolve_bugcrowd_token() {
        let base_env = std::env::var("ZB_BUGCROWD_API_BASE").unwrap_or_default();
        let base = if base_env.trim().is_empty() {
            BUGCROWD_API_BASE_DEFAULT.to_string()
        } else {
            base_env
        };
        match fetch_bugcrowd_official(handle, &token, &base) {
            Ok(fetched) => return Ok((fetched, false)),
            Err(e) => official = Some(e),
        }
    }
    match fetch_bugcrowd_brief(handle) {
        Ok(fetched) => Ok((fetched, true)),
        Err(e) => Err(match official {
            Some(api) => format!("{e}; official API: {api}"),
            None => e,
        }),
    }
}

pub fn fetch_bugcrowd_official(handle: &str, token: &str, base: &str) -> Res<BugcrowdFetch> {
    let base = base.trim_end_matches('/');
    let headers: [(&str, &str); 2] = [("Authorization", token), ("Accept", "application/json")];
    let list_url = format!("{}/v1/engagements", base);
    let raw = http_get_with_headers(&list_url, &headers, None)?;
    let listed: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return zb_err("bugcrowd engagements list returned invalid JSON"),
    };
    let items = listed
        .get("data")
        .and_then(|d| d.as_array())
        .cloned()
        .unwrap_or_default();
    let mut found_item: Option<Value> = None;
    for item in items.iter() {
        let code = item
            .get("attributes")
            .and_then(|a| a.get("code"))
            .or_else(|| item.get("code"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if code == handle {
            found_item = Some(item.clone());
            break;
        }
    }
    let Some(item) = found_item else {
        return zb_err(format!("bugcrowd engagement not found: {}", handle));
    };
    let id = match item.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let link_scope = item
        .get("links")
        .and_then(|l| l.get("scope"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let link_brief = item
        .get("links")
        .and_then(|l| l.get("brief"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    if (link_scope.is_none() || link_brief.is_none()) && id.is_empty() {
        return zb_err(format!("bugcrowd engagement id missing for {}", handle));
    }
    let scope_url = bugcrowd_resolve_url(
        base,
        link_scope.as_deref(),
        &format!("v1/engagements/{}/scope", id),
    );
    let brief_url = bugcrowd_resolve_url(
        base,
        link_brief.as_deref(),
        &format!("v1/engagements/{}/brief", id),
    );
    let scope_raw = http_get_with_headers(&scope_url, &headers, None)?;
    let scope_json: Value = match serde_json::from_str(&scope_raw) {
        Ok(v) => v,
        Err(_) => return zb_err("bugcrowd scope returned invalid JSON"),
    };
    if !official_scope_shape_ok(&scope_json) {
        return zb_err("bugcrowd scope missing in_scope array");
    }
    let brief_raw = http_get_with_headers(&brief_url, &headers, None)?;
    let brief_json: Value = match serde_json::from_str(&brief_raw) {
        Ok(v) => v,
        Err(_) => return zb_err("bugcrowd brief returned invalid JSON"),
    };
    let (rows, scope_rows, offers) = map_official(&scope_json, &brief_json);
    let policy_text = official_text(&brief_json, &item);
    Ok(BugcrowdFetch {
        rows,
        scope_rows,
        offers_bounties: offers,
        source: scope_url,
        policy_text,
    })
}

fn yeswehack_api_base() -> String {
    std::env::var("ZB_YESWEHACK_API_BASE")
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| YESWEHACK_API_BASE_DEFAULT.to_string())
}

pub fn yeswehack_vdp_url() -> String {
    std::env::var("ZB_YESWEHACK_VDP_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| YESWEHACK_VDP_URL_DEFAULT.to_string())
}

pub fn platform_snapshot_url(platform: &str, kind: &str) -> Option<String> {
    match (platform, kind) {
        ("yeswehack", "disclosure") => Some(yeswehack_vdp_url()),
        _ => None,
    }
}

pub fn yeswehack_program_shape_ok(v: &Value) -> bool {
    v.is_object()
        && v.get("slug")
            .and_then(|s| s.as_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false)
}

pub fn yeswehack_list_shape_ok(v: &Value) -> bool {
    v.is_object() && v.get("items").map(|i| i.is_array()).unwrap_or(false)
}

pub fn yeswehack_vdp_shape_ok(v: &Value) -> bool {
    v.is_object()
        && (v.get("blocks").map(|b| b.is_object()).unwrap_or(false)
            || v.get("pages").map(|p| p.is_object()).unwrap_or(false))
}

fn yeswehack_band(grid: &Value, key: &str) -> Value {
    match grid.get(key) {
        Some(v) if !v.is_null() => v.clone(),
        _ => Value::Null,
    }
}

fn yeswehack_reward_row(program: &Value, grid_key: &str, name: &str) -> Option<Value> {
    let grid = program.get(grid_key)?;
    if !grid.is_object() {
        return None;
    }
    let low = yeswehack_band(grid, "bounty_low");
    let medium = yeswehack_band(grid, "bounty_medium");
    let high = yeswehack_band(grid, "bounty_high");
    let critical = yeswehack_band(grid, "bounty_critical");
    if [&low, &medium, &high, &critical]
        .iter()
        .all(|v| v.is_null())
    {
        return None;
    }
    Some(make_obj(vec![
        ("name", Value::String(name.to_string())),
        ("use_range", Value::Bool(false)),
        ("low", low),
        ("medium", medium),
        ("high", high),
        ("critical", critical),
    ]))
}

pub fn map_yeswehack_reward_rows(program: &Value) -> Vec<Value> {
    let mut rows = vec![];
    for (grid_key, name) in [
        ("reward_grid_very_low", "very_low"),
        ("reward_grid_low", "low"),
        ("reward_grid_medium", "medium"),
        ("reward_grid_high", "high"),
        ("reward_grid_critical", "critical"),
        ("reward_grid_default", "default"),
    ] {
        if let Some(row) = yeswehack_reward_row(program, grid_key, name) {
            rows.push(row);
        }
    }
    rows
}

fn yeswehack_offers_bounties(program: &Value, rows: &[Value]) -> bool {
    if let Some(bounty) = program.get("bounty").and_then(|v| v.as_bool()) {
        return bounty;
    }
    let vdp = program
        .get("vdp")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || program
            .get("type")
            .and_then(|v| v.as_str())
            .map(|t| t.to_ascii_lowercase().starts_with("vdp"))
            .unwrap_or(false);
    if vdp {
        return false;
    }
    !rows.is_empty()
}

pub fn map_yeswehack_scopes(program: &Value, offers: bool, rows: &[Value]) -> Vec<Value> {
    let row_names: Vec<String> = rows
        .iter()
        .filter_map(|r| r.get("name").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    let default_exists = row_names.iter().any(|n| n == "default");
    let mut scopes: Vec<Value> = vec![];
    for item in program
        .get("scopes")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let Some(scope) = item.get("scope").and_then(|v| v.as_str()) else {
            continue;
        };
        let asset = clean_target(scope);
        if asset.is_empty() {
            continue;
        }
        let asset_value = item
            .get("asset_value")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let payout_row = if !asset_value.is_empty() && row_names.iter().any(|n| *n == asset_value) {
            Value::String(asset_value)
        } else if default_exists {
            Value::String("default".to_string())
        } else {
            Value::Null
        };
        let mut row = make_obj(vec![
            ("asset", Value::String(asset)),
            ("bounty", Value::Bool(offers)),
            ("submission", Value::Bool(true)),
            ("payout_row", payout_row),
        ]);
        if let Some(scope_type) = item
            .get("scope_type")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(obj) = row.as_object_mut() {
                obj.insert("type".to_string(), Value::String(scope_type.to_string()));
            }
        }
        scopes.push(row);
    }
    for item in program
        .get("out_of_scope")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let Some(text) = item.as_str() else {
            continue;
        };
        let asset = clean_target(text);
        if asset.is_empty() {
            continue;
        }
        scopes.push(make_obj(vec![
            ("asset", Value::String(asset)),
            ("bounty", Value::Bool(false)),
            ("submission", Value::Bool(false)),
            ("payout_row", Value::Null),
        ]));
    }
    scopes
}

fn yeswehack_list_values(program: &Value, key: &str) -> Vec<String> {
    program
        .get(key)
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn yeswehack_policy_text(program: &Value) -> String {
    let rules = program.get("rules").and_then(|v| v.as_str()).unwrap_or("");
    if !rules.trim().is_empty() {
        return rules.to_string();
    }
    let html = program
        .get("rules_html")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    html_to_text(html)
}

fn yeswehack_scope_text(program: &Value) -> String {
    let mut lines = vec!["In-scope assets:".to_string()];
    for item in program
        .get("scopes")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let scope = item
            .get("scope")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if scope.is_empty() {
            continue;
        }
        let scope_type = item
            .get("scope_type")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("not specified");
        let asset_value = item
            .get("asset_value")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("not specified");
        lines.push(format!(
            "- {} (type: {}, asset value: {})",
            scope, scope_type, asset_value
        ));
    }
    if lines.len() == 1 {
        lines.push("No in-scope assets in the YesWeHack API response.".to_string());
    }
    lines.join("\n")
}

fn yeswehack_program_text(program: &Value) -> String {
    let title = program
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let slug = program
        .get("slug")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let mut lines = vec![format!(
        "Program: {}",
        if title.is_empty() { slug } else { title }
    )];
    lines.push(format!("Slug: {}", slug));
    for (label, key) in [
        ("Type", "type"),
        ("Status", "status"),
        ("Bounty", "bounty"),
        ("VDP", "vdp"),
        ("Public", "public"),
    ] {
        if let Some(v) = program.get(key) {
            if !v.is_null() {
                lines.push(format!("{}: {}", label, python_str(v)));
            }
        }
    }
    if let Some(business_unit) = program.get("business_unit") {
        for (label, key) in [("Vendor", "name"), ("Vendor description", "description")] {
            if let Some(v) = business_unit.get(key).and_then(|v| v.as_str()) {
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    lines.push(format!("{}: {}", label, trimmed));
                }
            }
        }
    }
    lines.join("\n")
}

fn yeswehack_rewards_text(program: &Value, rows: &[Value]) -> String {
    let mut lines = vec!["Reward grid:".to_string()];
    for row in rows {
        let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let band = |key: &str| {
            row.get(key)
                .map(compact_json)
                .unwrap_or_else(|| "null".to_string())
        };
        lines.push(format!(
            "- {}: low={}, medium={}, high={}, critical={}",
            name,
            band("low"),
            band("medium"),
            band("high"),
            band("critical")
        ));
    }
    if rows.is_empty() {
        lines.push("No reward grid in the YesWeHack API response.".to_string());
    }
    let qualifying = yeswehack_list_values(program, "qualifying_vulnerability");
    if !qualifying.is_empty() {
        lines.push("Qualifying vulnerabilities:".to_string());
        for item in qualifying {
            lines.push(format!("- {}", item));
        }
    }
    lines.join("\n")
}

fn yeswehack_excluded_text(program: &Value) -> String {
    let mut lines = vec!["Out of scope:".to_string()];
    let out = yeswehack_list_values(program, "out_of_scope");
    if out.is_empty() {
        lines.push("No out-of-scope entries in the YesWeHack API response.".to_string());
    } else {
        for item in out {
            lines.push(format!("- {}", item));
        }
    }
    let non_qualifying = yeswehack_list_values(program, "non_qualifying_vulnerability");
    if !non_qualifying.is_empty() {
        lines.push("Non-qualifying vulnerabilities:".to_string());
        for item in non_qualifying {
            lines.push(format!("- {}", item));
        }
    }
    lines.join("\n")
}

fn yeswehack_testing_text(program: &Value) -> String {
    let user_agent = program
        .get("user_agent")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("not specified");
    let vpn = match program.get("vpn_active").and_then(|v| v.as_bool()) {
        Some(true) => "true",
        Some(false) => "false",
        None => "not stated",
    };
    format!("User agent: {}\nVPN active: {}", user_agent, vpn)
}

#[derive(Debug)]
pub struct YesWeHackSnapshot {
    pub kind: &'static str,
    pub text: String,
    pub html: String,
}

#[derive(Debug)]
pub struct YesWeHackFetch {
    pub rows: Vec<Value>,
    pub scope_rows: Vec<Value>,
    pub offers_bounties: bool,
    pub program_blockers: Vec<String>,
    pub source: String,
    pub policy_text: String,
    pub policy_html: String,
    pub snapshots: Vec<YesWeHackSnapshot>,
}

pub fn map_yeswehack_program(program: &Value, source: &str) -> YesWeHackFetch {
    let rows = map_yeswehack_reward_rows(program);
    let offers_bounties = yeswehack_offers_bounties(program, &rows);
    let scope_rows = map_yeswehack_scopes(program, offers_bounties, &rows);
    let mut program_blockers = vec![];
    if program.get("disabled").and_then(|v| v.as_bool()) == Some(true) {
        program_blockers.push("program is disabled".to_string());
    }
    if program.get("archived").and_then(|v| v.as_bool()) == Some(true) {
        program_blockers.push("program is archived".to_string());
    }
    if program.get("public").and_then(|v| v.as_bool()) == Some(false) {
        program_blockers.push("program is not public".to_string());
    }
    let snapshots = vec![
        YesWeHackSnapshot {
            kind: "scope",
            text: yeswehack_scope_text(program),
            html: String::new(),
        },
        YesWeHackSnapshot {
            kind: "program",
            text: yeswehack_program_text(program),
            html: String::new(),
        },
        YesWeHackSnapshot {
            kind: "rewards",
            text: yeswehack_rewards_text(program, &rows),
            html: String::new(),
        },
        YesWeHackSnapshot {
            kind: "excluded",
            text: yeswehack_excluded_text(program),
            html: String::new(),
        },
        YesWeHackSnapshot {
            kind: "testing",
            text: yeswehack_testing_text(program),
            html: String::new(),
        },
    ];
    YesWeHackFetch {
        rows,
        scope_rows,
        offers_bounties,
        program_blockers,
        source: source.to_string(),
        policy_text: yeswehack_policy_text(program),
        policy_html: program
            .get("rules_html")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        snapshots,
    }
}

pub fn parse_yeswehack_program(raw: &str, source: &str) -> Res<YesWeHackFetch> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return zb_err("yeswehack program returned invalid JSON"),
    };
    if !yeswehack_program_shape_ok(&parsed) {
        return zb_err("yeswehack program response missing slug");
    }
    Ok(map_yeswehack_program(&parsed, source))
}

pub fn fetch_yeswehack_program(handle: &str) -> Res<YesWeHackFetch> {
    let handle = handle.trim();
    if handle.is_empty() {
        return zb_err("yeswehack program handle is empty");
    }
    let source = format!("{}/programs/{}", yeswehack_api_base(), handle);
    let raw = http_request(&source, None, None)?;
    parse_yeswehack_program(&raw, &source)
}

pub fn parse_yeswehack_list(raw: &str) -> Res<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return zb_err("yeswehack programs list returned invalid JSON"),
    };
    if !yeswehack_list_shape_ok(&parsed) {
        return zb_err("yeswehack programs list missing items array");
    }
    Ok(parsed)
}

#[allow(dead_code)]
pub fn fetch_yeswehack_programs(page: u32) -> Res<Value> {
    let source = format!("{}/programs?page={}", yeswehack_api_base(), page);
    let raw = http_request(&source, None, None)?;
    parse_yeswehack_list(&raw)
}

pub fn parse_yeswehack_versions(raw: &str) -> Res<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return zb_err("yeswehack program versions returned invalid JSON"),
    };
    if !yeswehack_list_shape_ok(&parsed) {
        return zb_err("yeswehack program versions missing items array");
    }
    Ok(parsed)
}

#[allow(dead_code)]
pub fn fetch_yeswehack_versions(handle: &str) -> Res<Value> {
    let handle = handle.trim();
    if handle.is_empty() {
        return zb_err("yeswehack program handle is empty");
    }
    let source = format!("{}/programs/{}/versions", yeswehack_api_base(), handle);
    let raw = http_request(&source, None, None)?;
    parse_yeswehack_versions(&raw)
}

pub fn apply_yeswehack_result(record: &mut Value, fetch: &YesWeHackFetch, fetched_at: &str) {
    let Some(obj) = record.as_object_mut() else {
        return;
    };
    obj.insert(
        "offers_bounties".to_string(),
        Value::Bool(fetch.offers_bounties),
    );
    obj.insert(
        "payout".to_string(),
        payout_value(&fetch.source, clean_payout_rows(&fetch.rows), fetched_at),
    );
    obj.insert("scope".to_string(), Value::Array(fetch.scope_rows.clone()));
}

fn yeswehack_default_language(content: &Value) -> String {
    content
        .get("languages")
        .and_then(|v| v.as_array())
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("default").and_then(|v| v.as_bool()) == Some(true))
        })
        .and_then(|item| item.get("code").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("en")
        .to_string()
}

pub fn map_yeswehack_vdp(content: &Value) -> (String, String) {
    let lang = yeswehack_default_language(content);
    let pages = content.get("pages").and_then(|v| v.as_object());
    let blocks = content.get("blocks").and_then(|v| v.as_object());
    let mut page_order: Vec<String> = content
        .get("pageOrder")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if page_order.is_empty() {
        if let Some(pages) = pages {
            page_order = pages.keys().cloned().collect();
        }
    }
    let mut block_order: Vec<String> = vec![];
    for page_id in page_order {
        if let Some(page) = pages.and_then(|p| p.get(&page_id)) {
            if let Some(order) = page.get("blockOrder").and_then(|v| v.as_array()) {
                for item in order {
                    if let Some(id) = item.as_str() {
                        block_order.push(id.to_string());
                    }
                }
            }
        }
    }
    if block_order.is_empty() {
        if let Some(blocks) = blocks {
            block_order = blocks.keys().cloned().collect();
        }
    }
    let mut seen: Vec<String> = vec![];
    let mut html_parts: Vec<String> = vec![];
    for block_id in block_order {
        if seen.iter().any(|id| *id == block_id) {
            continue;
        }
        seen.push(block_id.clone());
        let Some(block) = blocks.and_then(|b| b.get(&block_id)) else {
            continue;
        };
        let chosen: Option<String> = match block.get("content") {
            Some(Value::Object(map)) => map
                .get(&lang)
                .and_then(|v| v.as_str())
                .or_else(|| map.get("en").and_then(|v| v.as_str()))
                .or_else(|| map.values().find_map(|v| v.as_str()))
                .map(str::to_string),
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        };
        if let Some(html) = chosen {
            if !html.trim().is_empty() {
                html_parts.push(html);
            }
        }
    }
    let html = html_parts.join("\n");
    let text = html_to_text(&html);
    (text, html)
}

pub fn parse_yeswehack_vdp(raw: &str) -> Res<(String, String)> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return zb_err("yeswehack VDP returned invalid JSON"),
    };
    if !yeswehack_vdp_shape_ok(&parsed) {
        return zb_err("yeswehack VDP content missing pages or blocks");
    }
    let (text, html) = map_yeswehack_vdp(&parsed);
    if text.trim().is_empty() {
        return zb_err("yeswehack VDP content has no visible text");
    }
    Ok((text, html))
}

pub fn fetch_yeswehack_vdp() -> Res<(String, String, String)> {
    let source = yeswehack_vdp_url();
    let raw = http_get_with_headers(&source, &[], None)?;
    let (text, html) = parse_yeswehack_vdp(&raw)?;
    Ok((text, html, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{new_program, validate_record};
    use serde_json::json;

    #[test]
    fn validated_https_url_accepts_webhook_and_rejects_breakout() {
        assert_eq!(
            validated_https_url("https://discord.example.invalid/webhook/1/abc").unwrap(),
            "https://discord.example.invalid/webhook/1/abc"
        );
        for bad in [
            "http://discord.example.invalid/webhook/1/abc",
            "https://discord.example.invalid/webhook/1/abc\nurl = \"https://evil.example/\"",
            "https://discord.example.invalid/web hook",
            "https://discord.example.invalid/web\"hook",
            "https://discord.example.invalid/web\\hook",
            "https:///webhook/1/abc",
            "€€€https://discord.example.invalid/webhook/1/abc",
            "",
        ] {
            let err = validated_https_url(bad).unwrap_err();
            assert_eq!(err, "discord webhook URL is invalid", "input {:?}", bad);
            assert!(!err.contains("discord.example"), "error echoes URL");
        }
    }

    #[test]
    fn escape_curl_config_value_escapes_backslash_and_quote() {
        assert_eq!(escape_curl_config_value("a\\b\"c"), "a\\\\b\\\"c");
    }

    fn net_scratch(tag: &str) -> PathBuf {
        static CTR: AtomicU64 = AtomicU64::new(0);
        let n = CTR.fetch_add(1, Ordering::SeqCst);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/net-unit")
            .join(format!("{}-{}-{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-curl");
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn check_url_allowed_pins_resolved_address_and_rejects_mixed_answers() {
        use std::net::SocketAddr;
        let public: SocketAddr = "203.0.113.10:80".parse().unwrap();
        let resolve = |_: &str, _: u16| Ok(vec![public]);
        let checked =
            check_url_allowed_with("http://Example.TEST/page?q=1", false, &resolve).unwrap();
        assert_eq!(checked.url, "http://Example.TEST/page?q=1");
        assert_eq!(
            checked.pin,
            Some(CurlPin {
                host: "example.test".to_string(),
                port: 80,
                addr: public.ip(),
            })
        );
        assert_eq!(
            checked.pin.as_ref().unwrap().resolve_arg(),
            "example.test:80:203.0.113.10"
        );

        let mixed = |_: &str, _: u16| -> Result<Vec<SocketAddr>, String> {
            Ok(vec![
                public,
                "127.0.0.1:80".parse().unwrap(),
            ])
        };
        let err = check_url_allowed_with("https://rebind.test/x", false, &mixed).unwrap_err();
        assert!(
            err.contains("refusing to fetch") && err.contains("loopback, private, link-local"),
            "{}",
            err
        );
        let err = check_url_allowed_with("http://10.0.0.1/", false, &mixed).unwrap_err();
        assert!(err.contains("refusing to fetch"), "{}", err);

        let never = |_: &str, _: u16| -> Result<Vec<SocketAddr>, String> {
            panic!("literal IP and override must not resolve")
        };
        let literal = check_url_allowed_with("http://203.0.113.10/x", false, &never).unwrap();
        assert_eq!(literal.pin, None);
        let overridden = check_url_allowed_with("http://127.0.0.1:9/x", true, &never).unwrap();
        assert_eq!(overridden.pin, None);

        let v6 = |_: &str, _: u16| -> Result<Vec<SocketAddr>, String> {
            Ok(vec!["[2001:db8::1]:443".parse().unwrap()])
        };
        let checked = check_url_allowed_with("https://ipv6.test/", false, &v6).unwrap();
        assert_eq!(
            checked.pin.as_ref().unwrap().resolve_arg(),
            "ipv6.test:443:[2001:db8::1]"
        );
    }

    #[test]
    fn http_get_pins_each_redirect_hop_to_the_checked_address() {
        use std::net::SocketAddr;
        let dir = net_scratch("pin-hops");
        let log = dir.join("args");
        let script = format!(
            "#!/bin/sh\n{{ for a in \"$@\"; do printf '%s\\n' \"$a\"; done; printf '%s\\n' '---'; }} >> '{}'\nfor url; do :; done\ncase \"$url\" in\n  'https://first.test/start')\n    printf 'first'\n    printf '\\n__ZB_HTTP_CODE__:302\\n__ZB_REDIRECT__:https://second.test/land'\n    ;;\n  *)\n    printf 'landing'\n    printf '\\n__ZB_HTTP_CODE__:200\\n__ZB_REDIRECT__:'\n    ;;\nesac\n",
            log.display()
        );
        let curl = write_script(&dir, &script);
        let resolve = |host: &str, port: u16| -> Result<Vec<SocketAddr>, String> {
            let ip = match host {
                "first.test" => "203.0.113.10",
                "second.test" => "203.0.113.20",
                other => return Err(format!("unexpected host {}", other)),
            };
            Ok(vec![format!("{}:{}", ip, port).parse().unwrap()])
        };
        let body = http_get_with(
            "https://first.test/start",
            1024 * 1024,
            false,
            &resolve,
            curl.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(body, "landing");
        let calls = std::fs::read_to_string(&log).unwrap();
        let calls: Vec<&str> = calls
            .split("---\n")
            .filter(|call| !call.trim().is_empty())
            .collect();
        assert_eq!(calls.len(), 2, "{}", calls.join("===="));
        assert!(
            calls[0].contains("--resolve\nfirst.test:443:203.0.113.10\n"),
            "{}",
            calls[0]
        );
        assert!(calls[0].contains("--noproxy\n*\n"), "{}", calls[0]);
        assert!(calls[0].contains("--max-filesize\n1048576\n"), "{}", calls[0]);
        assert!(calls[0].ends_with("https://first.test/start\n"), "{}", calls[0]);
        assert!(
            calls[1].contains("--resolve\nsecond.test:443:203.0.113.20\n"),
            "{}",
            calls[1]
        );
        assert!(calls[1].contains("--noproxy\n*\n"), "{}", calls[1]);
        assert!(calls[1].ends_with("https://second.test/land\n"), "{}", calls[1]);
    }

    #[test]
    fn http_get_bounds_a_streaming_body_and_maps_size_errors() {
        let dir = net_scratch("size-limit");
        let log = dir.join("args");
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\nhead -c 204800 /dev/zero | tr '\\000' 'a'\nprintf '\\n__ZB_HTTP_CODE__:200\\n__ZB_REDIRECT__:'\n",
            log.display()
        );
        let curl = write_script(&dir, &script);
        let never = |_: &str, _: u16| -> Result<Vec<std::net::SocketAddr>, String> {
            panic!("override must not resolve")
        };
        let err = http_get_with(
            "https://big.test/page",
            1024,
            true,
            &never,
            curl.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(err.contains("exceeds the 1024 byte limit"), "{}", err);
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("--max-filesize\n1024\n"), "{}", args);

        let small_over =
            "#!/bin/sh\nprintf '%01025d' 0 | tr '0' 'a'\nprintf '\\n__ZB_HTTP_CODE__:200\\n__ZB_REDIRECT__:'\n";
        let curl = write_script(&dir, small_over);
        let err = http_get_with(
            "https://over.test/page",
            1024,
            true,
            &never,
            curl.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(err.contains("exceeds the 1024 byte limit"), "{}", err);

        let exit63 = write_script(&dir, "#!/bin/sh\nexit 63\n");
        let err = http_get_with(
            "https://exit63.test/page",
            1024,
            true,
            &never,
            exit63.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(err.contains("exceeds the 1024 byte limit"), "{}", err);
    }
    fn edge(node: Value) -> Value {
        json!({"node": node})
    }

    fn team() -> Value {
        json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "bounty_table": {
                "bounty_table_rows": {
                    "edges": [
                        edge(json!({"name": "Non-Core", "use_range": false, "low": 50, "medium": 250, "high": 1000, "critical": 2000})),
                        edge(json!({"name": "Core", "use_range": true, "low": 500, "low_minimum": 100, "medium": 3500, "medium_minimum": 500, "high": 8500, "high_minimum": 3500, "critical": 20000, "critical_minimum": 8500})),
                    ]
                }
            },
            "structured_scopes": {
                "edges": [
                    edge(json!({"asset_identifier": "core.example.com", "asset_type": "Domain", "eligible_for_bounty": true, "eligible_for_submission": true, "max_severity": "high", "archived_at": null, "instruction": "[Core]\nCore product"})),
                    edge(json!({"asset_identifier": "docs.example.com", "asset_type": "Domain", "eligible_for_bounty": false, "eligible_for_submission": true, "max_severity": "critical", "instruction": "Docs, no tier tag"})),
                    edge(json!({"asset_identifier": "old.example.com", "asset_type": "Domain", "eligible_for_bounty": true, "archived_at": "2026-01-01T00:00:00Z", "instruction": "[Core] retired"})),
                ]
            }
        })
    }

    #[test]
    fn apply_h1_team_stores_payout_rows_and_maps_scope() {
        let mut record = new_program("hackerone", "acme", vec![]);
        apply_h1_team(&mut record, &team(), Some("2026-12-12T00:00:00Z"));
        validate_record("program", &record).unwrap();
        let rows = record["payout"]["rows"].as_array().unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Non-Core", "Core"]);
        assert_eq!(rows[0]["critical"], json!(2000));
        assert_eq!(rows[1]["critical"], json!([8500, 20000]));
        assert_eq!(record["payout"]["fetched_at"], "2026-12-12T00:00:00Z");
        assert_eq!(record["payout"]["source"], "https://hackerone.com/acme");
        assert!(rows.iter().all(|r| r.get("_scope_asset").is_none()));
        let scopes: std::collections::BTreeMap<String, Value> = record["scope"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["asset"].as_str().unwrap().to_string(), r.clone()))
            .collect();
        let keys: Vec<&str> = scopes.keys().map(|k| k.as_str()).collect();
        assert_eq!(
            keys,
            vec!["core.example.com", "docs.example.com", "old.example.com"]
        );
        assert_eq!(scopes["old.example.com"]["archived"], true);
        assert!(scopes["core.example.com"].get("archived").is_none());
        assert_eq!(scopes["core.example.com"]["payout_row"], "Core");
        assert_eq!(scopes["core.example.com"]["max_severity"], "high");
        assert_eq!(scopes["core.example.com"]["submission"], true);
        assert!(scopes["docs.example.com"]["payout_row"].is_null());
    }

    #[test]
    fn payout_row_falls_back_to_api_link_then_single_row() {
        let rows = map_h1_payout_rows(&json!({
            "bounty_table": {"bounty_table_rows": {"edges": [
                edge(json!({"name": "Core", "low": 10})),
                edge(json!({"name": "Extra", "low": 5})),
            ]}}
        }));
        // API link wins even when the name appears nowhere in the text.
        let linked = json!({"asset_identifier": "a.example.com", "bounty_table_rows": {"edges": [edge(json!({"name": "Extra"}))]}});
        assert_eq!(payout_row_for_scope(&linked, &rows), json!("Extra"));
        // Single-row table maps every scope to that row.
        let single = &rows[..1];
        let plain = json!({"asset_identifier": "b.example.com", "instruction": "plain"});
        assert_eq!(payout_row_for_scope(&plain, single), json!("Core"));
        // Multi-row with no link and no bracket token stays unmapped.
        assert!(payout_row_for_scope(&plain, &rows).is_null());
    }

    #[test]
    fn payout_rows_skip_all_none_bands() {
        let rows = map_h1_payout_rows(&json!({
            "bounty_table": {"bounty_table_rows": {"edges": [
                edge(json!({"name": "Empty"})),
                edge(json!({"name": "Real", "medium": 10})),
            ]}}
        }));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "Real");
    }

    #[test]
    fn apply_h1_team_records_empty_payout_when_bounty_table_has_no_bands() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let bandless = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "bounty_table": {"bounty_table_rows": {"edges": [
                edge(json!({"name": "Empty"})),
            ]}},
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com", "asset_type": "URL", "eligible_for_bounty": true, "eligible_for_submission": true, "max_severity": "high", "instruction": "test"})),
            ]}
        });
        apply_h1_team(&mut record, &bandless, Some("2026-12-12T00:00:00Z"));
        validate_record("program", &record).unwrap();
        assert_eq!(record["payout"]["rows"], json!([]));
        assert_eq!(record["payout"]["source"], "https://hackerone.com/acme");
        assert_eq!(record["payout"]["fetched_at"], "2026-12-12T00:00:00Z");
        assert_eq!(record["scope"][0]["bounty"], true);
        assert_eq!(record["offers_bounties"], true);
    }

    #[test]
    fn apply_h1_team_derives_offers_false_when_no_scope_row_earns_bounty() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com", "eligible_for_bounty": false})),
                edge(json!({"asset_identifier": "www.example.com", "eligible_for_bounty": false})),
            ]}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert_eq!(record["offers_bounties"], false);
    }

    #[test]
    fn apply_h1_team_derives_offers_true_when_any_scope_row_earns_bounty() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": false,
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com", "eligible_for_bounty": false})),
                edge(json!({"asset_identifier": "www.example.com", "eligible_for_bounty": true})),
            ]}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert_eq!(record["offers_bounties"], true);
    }

    #[test]
    fn apply_h1_team_keeps_offers_flag_when_scope_is_empty() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "structured_scopes": {"edges": []}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert_eq!(record["offers_bounties"], true);
        assert_eq!(record["scope"], json!([]));
    }

    #[test]
    fn apply_h1_team_keeps_offers_flag_when_scope_bounty_is_null() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": true,
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "api.example.com"})),
            ]}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert!(record["scope"][0]["bounty"].is_null());
        assert_eq!(record["offers_bounties"], true);
    }

    #[test]
    fn apply_h1_team_keeps_offers_flag_when_only_archived_rows_earn_bounty() {
        let mut record = new_program("hackerone", "acme", vec![]);
        let team = json!({
            "handle": "acme",
            "submission_state": "open",
            "offers_bounties": false,
            "structured_scopes": {"edges": [
                edge(json!({"asset_identifier": "old.example.com", "eligible_for_bounty": true, "archived_at": "2026-01-01T00:00:00Z"})),
            ]}
        });
        apply_h1_team(&mut record, &team, Some("2026-12-12T00:00:00Z"));
        assert_eq!(record["scope"][0]["archived"], true);
        assert_eq!(record["offers_bounties"], false);
    }

    fn bugcrowd_brief_fixture() -> Value {
        json!({
            "data": {
                "brief": {"description": "Acme policy", "descriptionHtml": "<p>Acme <b>policy</b></p>"},
                "scope": [
                    {
                        "name": "Core",
                        "inScope": true,
                        "rewardRangeData": {
                            "1": {"min": 500, "max": 2000},
                            "2": {"min": 250, "max": 1000},
                            "3": {"min": 100, "max": 500},
                            "4": {"min": 50, "max": 250},
                            "5": {"min": 10, "max": 50}
                        },
                        "rewardRange": {"p1MinCents": 50000, "p1MaxCents": 200000},
                        "targets": [
                            {"name": "core.example.com", "uri": "https://core.example.com", "category": "domain"},
                            {"name": "api.example.com", "uri": "", "category": "api"}
                        ]
                    },
                    {
                        "name": "Docs",
                        "inScope": false,
                        "rewardRangeData": {
                            "1": {"min": 100, "max": 300},
                            "2": null, "3": null, "4": null, "5": null
                        },
                        "targets": [
                            {"name": "docs.example.com", "uri": "", "category": "domain"}
                        ]
                    },
                    {
                        "name": "Free",
                        "inScope": true,
                        "rewardRangeData": {"1": null, "2": null, "3": null, "4": null, "5": null},
                        "targets": [
                            {"name": "free.example.com", "uri": "", "category": "other"}
                        ]
                    }
                ]
            }
        })
    }

    #[test]
    fn brief_version_path_reads_escaped_data_api_endpoints() {
        let html = r#"<div data-api-endpoints="{&quot;engagementBriefApi&quot;:{&quot;getBriefVersionDocument&quot;:&quot;/engagements/acme-bounty/changelog/abc123&quot;}}">x</div>"#;
        assert_eq!(
            brief_version_path(html).as_deref(),
            Some("/engagements/acme-bounty/changelog/abc123")
        );
        let html2 = "<div data-api-endpoints='{&quot;engagementBriefApi&quot;:{&quot;getBriefVersionDocument&quot;:&quot;/engagements/x/changelog/it&#x27;s&quot;}}'></div>";
        assert_eq!(
            brief_version_path(html2).as_deref(),
            Some("/engagements/x/changelog/it's")
        );
        assert_eq!(brief_version_path("<html>no endpoints</html>"), None);
        assert_eq!(
            brief_version_path(r#"<div data-api-endpoints="{&quot;other&quot;:{}}"></div>"#),
            None
        );
    }

    #[test]
    fn bugcrowd_targets_are_trimmed_and_unescaped() {
        let brief = json!({"data": {"scope": [{
            "name": "G",
            "inScope": true,
            "rewardRangeData": null,
            "targets": [
                {"name": " docs.example.com  ", "uri": ""},
                {"name": "\\*.acme.com ", "uri": ""},
                {"name": "   ", "uri": ""}
            ]
        }]}});
        let (_rows, scopes, _offers) = map_bugcrowd_brief(&brief);
        assert_eq!(scopes.len(), 2);
        assert_eq!(scopes[0]["asset"], "docs.example.com");
        assert_eq!(scopes[1]["asset"], "*.acme.com");
        let scope = json!({
            "in_scope": [{"value": " api.example.com ", "target_group_name": "G", "reward_range": null}],
            "out_of_scope": [{"value": "\\*.old.example.com ", "target_group_name": "G"}]
        });
        let (_rows, scopes, _offers) = map_official(&scope, &json!({}));
        assert_eq!(scopes.len(), 2);
        assert_eq!(scopes[0]["asset"], "api.example.com");
        assert_eq!(scopes[1]["asset"], "*.old.example.com");
    }

    #[test]
    fn map_bugcrowd_brief_maps_groups_scope_and_offers() {
        let (rows, scopes, offers) = map_bugcrowd_brief(&bugcrowd_brief_fixture());
        assert!(offers);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["name"], "Core");
        assert_eq!(rows[0]["use_range"], true);
        assert_eq!(rows[0]["critical"], json!([500, 2000]));
        assert_eq!(rows[0]["high"], json!([250, 1000]));
        assert_eq!(rows[0]["medium"], json!([100, 500]));
        assert_eq!(rows[0]["low"], json!([50, 250]));
        assert_eq!(rows[1]["name"], "Docs");
        assert_eq!(rows[1]["critical"], json!([100, 300]));
        assert!(rows[1]["high"].is_null());
        assert_eq!(scopes.len(), 4);
        assert_eq!(scopes[0]["asset"], "https://core.example.com");
        assert_eq!(scopes[0]["bounty"], true);
        assert_eq!(scopes[0]["submission"], true);
        assert_eq!(scopes[0]["payout_row"], "Core");
        assert_eq!(scopes[1]["asset"], "api.example.com");
        assert_eq!(scopes[1]["bounty"], true);
        assert_eq!(scopes[1]["payout_row"], "Core");
        assert_eq!(scopes[2]["asset"], "docs.example.com");
        assert_eq!(scopes[2]["bounty"], false);
        assert_eq!(scopes[2]["submission"], false);
        assert_eq!(scopes[2]["payout_row"], "Docs");
        assert_eq!(scopes[3]["asset"], "free.example.com");
        assert_eq!(scopes[3]["bounty"], true);
        assert!(scopes[3]["payout_row"].is_null());
        assert!(scopes.iter().all(|s| s.get("max_severity").is_none()));
    }

    #[test]
    fn map_bugcrowd_brief_falls_back_to_reward_range_cents() {
        let brief = json!({
            "data": {"scope": [{
                "name": "OnlyCents",
                "inScope": true,
                "rewardRangeData": null,
                "rewardRange": {"p2MinCents": 25000, "p2MaxCents": 100000, "p4MinCents": 5000, "p4MaxCents": null},
                "targets": [{"name": "cents.example.com", "uri": ""}]
            }]}
        });
        let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["high"], json!([250, 1000]));
        assert_eq!(rows[0]["low"], json!([50, null]));
        assert_eq!(rows[0]["use_range"], true);
        assert!(rows[0]["critical"].is_null());
        assert_eq!(scopes[0]["payout_row"], "OnlyCents");
    }

    #[test]
    fn map_bugcrowd_brief_single_end_band_stays_scalar_without_ranges() {
        let brief = json!({
            "data": {"scope": [{
                "name": "MinOnly",
                "inScope": true,
                "rewardRangeData": {"1": {"min": 500, "max": null}},
                "targets": [{"name": "min.example.com", "uri": ""}]
            }]}
        });
        let (rows, _scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["use_range"], false);
        assert_eq!(rows[0]["critical"], 500);
    }

    #[test]
    fn map_bugcrowd_brief_vdp_all_null_ranges_gives_no_rows_and_offers_false() {
        let brief = json!({
            "data": {"scope": [{
                "name": "Disclosure",
                "inScope": true,
                "rewardRangeData": {"1": null, "2": null, "3": null, "4": null, "5": null},
                "rewardRange": {"p1MinCents": null, "p1MaxCents": null},
                "targets": [{"name": "vdp.example.com", "uri": ""}, {"name": "", "uri": ""}]
            }]}
        });
        let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(!offers);
        assert!(rows.is_empty());
        assert_eq!(scopes.len(), 1);
        assert_eq!(scopes[0]["asset"], "vdp.example.com");
        assert_eq!(scopes[0]["bounty"], false);
        assert_eq!(scopes[0]["submission"], true);
        assert!(scopes[0]["payout_row"].is_null());
    }

    #[test]
    fn map_official_groups_rows_and_marks_out_of_scope_not_bounty() {
        let scope = json!({
            "in_scope": [
                {"value": "core.example.com", "type": "Domain", "target_group_name": "Core",
                 "reward_range": {"p1": {"min_cents": 50000, "max_cents": 200000}, "p2": {"min_cents": 25000, "max_cents": 100000}, "p3": null, "p4": null, "p5": null}},
                {"value": "api.example.com", "type": "URL", "target_group_name": "Core",
                 "reward_range": {"p1": {"min_cents": 50000, "max_cents": 200000}}},
                {"value": "beta.example.com", "type": "Domain", "target_group_name": "Beta",
                 "reward_range": {"p4": {"min_cents": 5000, "max_cents": 20000}}}
            ],
            "out_of_scope": [
                {"value": "old.example.com", "type": "Domain", "target_group_name": "Core", "reward_range": null}
            ]
        });
        let brief = json!({
            "reward_range": {
                "p1": {"min_cents": 50000, "max_cents": 200000},
                "p2": {"min_cents": null, "max_cents": null},
                "p3": {"min_cents": null, "max_cents": null},
                "p4": {"min_cents": null, "max_cents": null},
                "p5": {"min_cents": null, "max_cents": null},
                "program_max_cents": 200000
            }
        });
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["name"], "Core");
        assert_eq!(rows[0]["critical"], json!([500, 2000]));
        assert_eq!(rows[0]["high"], json!([250, 1000]));
        assert_eq!(rows[1]["name"], "Beta");
        assert_eq!(rows[1]["low"], json!([50, 200]));
        assert_eq!(scopes.len(), 4);
        assert_eq!(scopes[0]["asset"], "core.example.com");
        assert_eq!(scopes[0]["bounty"], true);
        assert_eq!(scopes[0]["submission"], true);
        assert_eq!(scopes[0]["payout_row"], "Core");
        assert_eq!(scopes[1]["payout_row"], "Core");
        assert_eq!(scopes[2]["payout_row"], "Beta");
        assert_eq!(scopes[3]["asset"], "old.example.com");
        assert_eq!(scopes[3]["bounty"], false);
        assert!(scopes[3]["payout_row"].is_null());
    }

    #[test]
    fn map_official_uses_brief_aggregate_when_no_group_rows() {
        let scope = json!({
            "in_scope": [
                {"value": "only.example.com", "type": "Domain", "target_group_name": "Core", "reward_range": null}
            ],
            "out_of_scope": []
        });
        let brief = json!({
            "reward_range": {
                "p1": {"min_cents": 10000, "max_cents": 50000},
                "p2": {"min_cents": null, "max_cents": null},
                "p3": {"min_cents": null, "max_cents": null},
                "p4": {"min_cents": null, "max_cents": null},
                "p5": {"min_cents": null, "max_cents": null},
                "program_max_cents": 50000
            }
        });
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "Bugcrowd rewards");
        assert_eq!(rows[0]["critical"], json!([100, 500]));
        assert_eq!(scopes[0]["bounty"], true);
        assert!(scopes[0]["payout_row"].is_null());
    }

    #[test]
    fn map_official_all_null_ranges_gives_offers_false() {
        let scope = json!({"in_scope": [{"value": "x.example.com", "target_group_name": "G", "reward_range": null}], "out_of_scope": []});
        let brief = json!({"reward_range": null});
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(!offers);
        assert!(rows.is_empty());
        assert_eq!(scopes[0]["bounty"], false);
    }

    #[test]
    fn apply_bugcrowd_result_writes_payout_scope_and_offers() {
        let mut record = new_program("bugcrowd", "acme-bounty", vec![]);
        let (rows, scopes, offers) = map_bugcrowd_brief(&bugcrowd_brief_fixture());
        apply_bugcrowd_result(
            &mut record,
            rows,
            scopes,
            offers,
            "https://bugcrowd.com/engagements/acme-bounty/changelog/abc123.json",
            "2026-12-13T00:00:00Z",
        );
        validate_record("program", &record).unwrap();
        assert_eq!(record["offers_bounties"], true);
        assert_eq!(record["payout"]["rows"].as_array().unwrap().len(), 2);
        assert_eq!(record["payout"]["rows"][0]["critical"], json!([500, 2000]));
        assert_eq!(
            record["payout"]["source"],
            "https://bugcrowd.com/engagements/acme-bounty/changelog/abc123.json"
        );
        assert_eq!(record["payout"]["fetched_at"], "2026-12-13T00:00:00Z");
        assert_eq!(record["scope"].as_array().unwrap().len(), 4);
        assert_eq!(record["scope"][0]["payout_row"], "Core");
    }

    #[test]
    fn apply_bugcrowd_result_vdp_records_fetched_empty_payout_and_offers_false() {
        let mut record = new_program("bugcrowd", "acme-vdp", vec![]);
        apply_bugcrowd_result(
            &mut record,
            vec![],
            vec![
                json!({"asset": "vdp.example.com", "bounty": false, "submission": true, "payout_row": null}),
            ],
            false,
            "https://bugcrowd.com/engagements/acme-vdp/changelog/x.json",
            "2026-12-13T00:00:00Z",
        );
        validate_record("program", &record).unwrap();
        assert_eq!(record["offers_bounties"], false);
        assert_eq!(record["payout"]["rows"], json!([]));
        assert_eq!(record["payout"]["fetched_at"], "2026-12-13T00:00:00Z");
    }

    #[test]
    fn bugcrowd_shape_guards_require_scope_arrays() {
        assert!(!bugcrowd_brief_shape_ok(&json!({})));
        assert!(!bugcrowd_brief_shape_ok(&json!({"data": {}})));
        assert!(!bugcrowd_brief_shape_ok(&json!({"data": {"scope": {}}})));
        assert!(bugcrowd_brief_shape_ok(&json!({"data": {"scope": []}})));
        assert!(!official_scope_shape_ok(&json!({})));
        assert!(!official_scope_shape_ok(&json!({"in_scope": {}})));
        assert!(official_scope_shape_ok(&json!({"in_scope": []})));
        assert!(official_scope_shape_ok(&json!({"data": {"in_scope": []}})));
    }

    #[test]
    fn map_bugcrowd_brief_max_only_band_offers_true() {
        let brief = json!({
            "data": {"scope": [{
                "name": "MaxOnly",
                "inScope": true,
                "rewardRangeData": {"1": {"min": null, "max": 2000}},
                "rewardRange": {"p1MinCents": null, "p1MaxCents": null},
                "targets": [{"name": "max.example.com", "uri": ""}]
            }]}
        });
        let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["critical"], 2000);
        assert_eq!(rows[0]["use_range"], false);
        assert_eq!(scopes[0]["bounty"], true);
        assert_eq!(scopes[0]["payout_row"], "MaxOnly");
    }

    #[test]
    fn map_official_max_only_band_offers_true() {
        let scope = json!({
            "in_scope": [
                {"value": "max.example.com", "type": "Domain", "target_group_name": "Core",
                 "reward_range": {"p2": {"min_cents": null, "max_cents": 100000}}}
            ],
            "out_of_scope": []
        });
        let brief = json!({"reward_range": null});
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["high"], 1000);
        assert_eq!(scopes[0]["bounty"], true);
        assert_eq!(scopes[0]["payout_row"], "Core");
    }

    #[test]
    fn map_official_program_max_only_offers_true_with_row() {
        let scope = json!({
            "in_scope": [
                {"value": "pm.example.com", "type": "Domain", "target_group_name": "Core", "reward_range": null}
            ],
            "out_of_scope": []
        });
        let brief = json!({
            "reward_range": {
                "p1": {"min_cents": null, "max_cents": null},
                "p2": {"min_cents": null, "max_cents": null},
                "p3": {"min_cents": null, "max_cents": null},
                "p4": {"min_cents": null, "max_cents": null},
                "p5": {"min_cents": null, "max_cents": null},
                "program_max_cents": 50000
            }
        });
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "Bugcrowd rewards");
        assert_eq!(rows[0]["critical"], 500);
        assert_eq!(scopes[0]["bounty"], true);
    }

    #[test]
    fn map_official_ignores_undocumented_bare_min_max_bands() {
        let scope = json!({
            "in_scope": [
                {"value": "bare.example.com", "type": "Domain", "target_group_name": "Core",
                 "reward_range": {"p1": {"min": 50000, "max": 200000}}}
            ],
            "out_of_scope": []
        });
        let brief = json!({
            "reward_range": {"p1": {"min": 50000, "max": 200000}, "program_max_cents": null}
        });
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(!offers);
        assert!(rows.is_empty());
        assert_eq!(scopes[0]["bounty"], false);
    }

    type BandSpec = (u8, Option<i64>, Option<i64>);
    type GroupSpec = (bool, BandSpec);

    fn amount_value(v: Option<i64>) -> Value {
        match v {
            Some(n) => json!(n),
            None => Value::Null,
        }
    }

    fn brief_payload_from_groups(groups: &[GroupSpec]) -> Value {
        let scope: Vec<Value> = groups
            .iter()
            .enumerate()
            .map(|(i, (in_scope, (priority, min, max)))| {
                json!({
                    "name": format!("G{}", i),
                    "inScope": in_scope,
                    "rewardRangeData": {
                        priority.to_string(): {"min": amount_value(*min), "max": amount_value(*max)}
                    },
                    "rewardRange": {},
                    "targets": [{"name": format!("asset{}.example.com", i), "uri": ""}]
                })
            })
            .collect();
        json!({"data": {"scope": scope}})
    }

    fn official_payloads_from_groups(
        groups: &[GroupSpec],
        program_max: Option<i64>,
    ) -> (Value, Value) {
        let in_scope: Vec<Value> = groups
            .iter()
            .enumerate()
            .map(|(i, (_in_scope, (priority, min, max)))| {
                let mut rr = serde_json::Map::new();
                rr.insert(
                    format!("p{}", priority),
                    json!({"min_cents": amount_value(*min), "max_cents": amount_value(*max)}),
                );
                json!({
                    "value": format!("asset{}.example.com", i),
                    "target_group_name": format!("G{}", i),
                    "reward_range": Value::Object(rr),
                })
            })
            .collect();
        let mut brief_rr = serde_json::Map::new();
        brief_rr.insert(
            "p1".to_string(),
            json!({"min_cents": null, "max_cents": null}),
        );
        if let Some(pm) = program_max {
            brief_rr.insert("program_max_cents".to_string(), json!(pm));
        }
        (
            json!({"in_scope": in_scope, "out_of_scope": []}),
            json!({"reward_range": Value::Object(brief_rr)}),
        )
    }

    fn band_gen() -> tear_pbt::prelude::Gen<BandSpec> {
        use tear_pbt::prelude::*;
        gens::tuple((
            gens::u8_range(1..=5),
            gens::constant_from([None, Some(0), Some(100), Some(5000), Some(120000)]),
            gens::constant_from([None, Some(0), Some(100), Some(5000), Some(120000)]),
        ))
    }

    fn group_gen() -> tear_pbt::prelude::Gen<GroupSpec> {
        use tear_pbt::prelude::*;
        gens::tuple((gens::bool(), band_gen()))
    }

    #[tear_pbt::test]
    fn bugcrowd_brief_parser_invariants_property() {
        use tear_pbt::prelude::*;
        property(
            gens::vec(group_gen(), 0..=3),
            |_cx, groups: Vec<GroupSpec>| {
                let brief = brief_payload_from_groups(&groups);
                let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
                let any_end = groups
                    .iter()
                    .any(|(_, (_, min, max))| min.is_some() || max.is_some());
                prop_assert_eq!(offers, any_end);
                prop_assert_eq!(!rows.is_empty(), any_end);
                if offers {
                    prop_assert_eq!(!rows.is_empty(), true);
                }
                for scope in scopes.iter() {
                    prop_assert_eq!(scope["bounty"] != Value::Bool(true) || offers, true);
                }
            },
        )
        .example(vec![(true, (2, None, Some(1000)))])
        .example(vec![(true, (5, Some(10), Some(50)))])
        .example(vec![(false, (1, None, None))])
        .check();
    }

    #[tear_pbt::test]
    fn bugcrowd_official_parser_invariants_property() {
        use tear_pbt::prelude::*;
        let program_max_gen =
            gens::constant_from([None, Some(0), Some(100), Some(5000), Some(120000)]);
        property(
            gens::tuple((gens::vec(group_gen(), 0..=3), program_max_gen)),
            |_cx, (groups, program_max): (Vec<GroupSpec>, Option<i64>)| {
                let (scope_json, brief_json) = official_payloads_from_groups(&groups, program_max);
                let (rows, scopes, offers) = map_official(&scope_json, &brief_json);
                let any_end = groups
                    .iter()
                    .any(|(_, (_, min, max))| min.is_some() || max.is_some());
                let expected_offers = any_end || program_max.is_some();
                prop_assert_eq!(offers, expected_offers);
                prop_assert_eq!(!rows.is_empty(), expected_offers);
                if offers {
                    prop_assert_eq!(!rows.is_empty(), true);
                }
                for scope in scopes.iter() {
                    prop_assert_eq!(scope["bounty"] != Value::Bool(true) || offers, true);
                }
            },
        )
        .example((vec![(true, (5, Some(1000), None))], None))
        .example((vec![(true, (3, None, Some(50000)))], None))
        .example((vec![(true, (5, None, None))], Some(120000)))
        .check();
    }

    #[test]
    fn bugcrowd_p5_only_offers_true_with_low_fallback_row() {
        let brief = brief_payload_from_groups(&[(true, (5, Some(10), Some(50)))]);
        let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(
            offers,
            "p5 band end counts toward offers in map_bugcrowd_brief"
        );
        assert_eq!(rows.len(), 1, "p5-only brief maps p5 into the low slot");
        assert_eq!(rows[0]["name"], "G0");
        assert_eq!(rows[0]["low"], json!([10, 50]));
        assert_eq!(rows[0]["use_range"], true);
        assert!(rows[0]["critical"].is_null());
        assert!(rows[0]["high"].is_null());
        assert!(rows[0]["medium"].is_null());
        assert_eq!(scopes[0]["bounty"], true);
        assert_eq!(scopes[0]["payout_row"], "G0");

        let (scope_json, brief_json) =
            official_payloads_from_groups(&[(true, (5, Some(1000), None))], None);
        let (rows, scopes, offers) = map_official(&scope_json, &brief_json);
        assert!(offers, "p5 band end counts toward offers in map_official");
        assert_eq!(rows.len(), 1, "p5-only official maps p5 into the low slot");
        assert_eq!(rows[0]["name"], "G0");
        assert_eq!(rows[0]["low"], 10);
        assert_eq!(rows[0]["use_range"], false);
        assert!(rows[0]["critical"].is_null());
        assert_eq!(scopes[0]["bounty"], true);
        assert_eq!(scopes[0]["payout_row"], "G0");
    }

    #[test]
    fn map_bugcrowd_brief_p5_only_maps_to_low_row() {
        let brief = json!({
            "data": {"scope": [{
                "name": "InfoOnly",
                "inScope": true,
                "rewardRangeData": {"5": {"min": 10, "max": 50}},
                "rewardRange": {},
                "targets": [{"name": "info.example.com", "uri": ""}]
            }]}
        });
        let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "InfoOnly");
        assert_eq!(rows[0]["low"], json!([10, 50]));
        assert_eq!(rows[0]["use_range"], true);
        assert_eq!(scopes[0]["payout_row"], "InfoOnly");
    }

    #[test]
    fn map_official_p5_only_maps_to_low_row() {
        let scope = json!({
            "in_scope": [
                {"value": "info.example.com", "type": "Domain", "target_group_name": "InfoOnly",
                 "reward_range": {"p5": {"min_cents": 1000, "max_cents": 5000}}}
            ],
            "out_of_scope": []
        });
        let brief = json!({"reward_range": null});
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "InfoOnly");
        assert_eq!(rows[0]["low"], json!([10, 50]));
        assert_eq!(rows[0]["use_range"], true);
        assert_eq!(scopes[0]["payout_row"], "InfoOnly");
    }

    #[test]
    fn map_bugcrowd_brief_p4_plus_p5_drops_p5_low_is_p4() {
        let brief = json!({
            "data": {"scope": [{
                "name": "Core",
                "inScope": true,
                "rewardRangeData": {
                    "4": {"min": 50, "max": 250},
                    "5": {"min": 10, "max": 50}
                },
                "rewardRange": {},
                "targets": [{"name": "core.example.com", "uri": ""}]
            }]}
        });
        let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["low"], json!([50, 250]));
        assert_eq!(rows[0]["use_range"], true);
        assert_eq!(scopes[0]["payout_row"], "Core");
    }

    #[test]
    fn map_official_p4_plus_p5_drops_p5_low_is_p4() {
        let scope = json!({
            "in_scope": [
                {"value": "core.example.com", "type": "Domain", "target_group_name": "Core",
                 "reward_range": {
                     "p4": {"min_cents": 5000, "max_cents": 20000},
                     "p5": {"min_cents": 1000, "max_cents": 5000}
                 }}
            ],
            "out_of_scope": []
        });
        let brief = json!({"reward_range": null});
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["low"], json!([50, 200]));
        assert_eq!(rows[0]["use_range"], true);
        assert_eq!(scopes[0]["payout_row"], "Core");
    }

    #[test]
    fn map_bugcrowd_brief_p5_max_only_maps_to_low_scalar() {
        let brief = json!({
            "data": {"scope": [{
                "name": "MaxInfo",
                "inScope": true,
                "rewardRangeData": {"5": {"min": null, "max": 75}},
                "rewardRange": {},
                "targets": [{"name": "maxinfo.example.com", "uri": ""}]
            }]}
        });
        let (rows, scopes, offers) = map_bugcrowd_brief(&brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["low"], 75);
        assert_eq!(rows[0]["use_range"], false);
        assert_eq!(scopes[0]["payout_row"], "MaxInfo");
    }

    #[test]
    fn map_official_p5_max_only_maps_to_low_scalar() {
        let scope = json!({
            "in_scope": [
                {"value": "maxinfo.example.com", "type": "Domain", "target_group_name": "MaxInfo",
                 "reward_range": {"p5": {"min_cents": null, "max_cents": 5000}}}
            ],
            "out_of_scope": []
        });
        let brief = json!({"reward_range": null});
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["low"], 50);
        assert_eq!(rows[0]["use_range"], false);
        assert_eq!(scopes[0]["payout_row"], "MaxInfo");
    }

    #[test]
    fn map_official_brief_aggregate_p5_only_maps_to_low_row() {
        let scope = json!({
            "in_scope": [
                {"value": "only.example.com", "type": "Domain", "target_group_name": "Core", "reward_range": null}
            ],
            "out_of_scope": []
        });
        let brief = json!({
            "reward_range": {
                "p5": {"min_cents": 1000, "max_cents": 5000},
                "program_max_cents": null
            }
        });
        let (rows, scopes, offers) = map_official(&scope, &brief);
        assert!(offers);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "Bugcrowd rewards");
        assert_eq!(rows[0]["low"], json!([10, 50]));
        assert_eq!(rows[0]["use_range"], true);
        assert_eq!(scopes[0]["bounty"], true);
        assert!(scopes[0]["payout_row"].is_null());
    }

    #[test]
    fn bugcrowd_missing_containers_fail_shape_guards_and_map_empty() {
        for payload in [
            json!({}),
            json!({"data": {}}),
            json!({"data": {"scope": null}}),
            json!({"data": {"scope": {}}}),
        ] {
            assert!(!bugcrowd_brief_shape_ok(&payload), "{}", payload);
            let (rows, scopes, offers) = map_bugcrowd_brief(&payload);
            assert!(
                rows.is_empty() && scopes.is_empty() && !offers,
                "{}",
                payload
            );
        }
        for payload in [
            json!({}),
            json!({"in_scope": null}),
            json!({"in_scope": {}}),
            json!({"data": {}}),
        ] {
            assert!(!official_scope_shape_ok(&payload), "{}", payload);
            let (rows, scopes, offers) = map_official(&payload, &json!({"reward_range": null}));
            assert!(
                rows.is_empty() && scopes.is_empty() && !offers,
                "{}",
                payload
            );
        }
    }

    fn bugcrowd_token_test_file(name: &str, content: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/bugcrowd-token")
            .join(format!("{}-{}", name, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugcrowd-token");
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn bugcrowd_token_env_wins_over_file_and_trims_ends() {
        let path = bugcrowd_token_test_file("env-wins", "Token file-id:file-secret\n");
        let resolved = resolve_bugcrowd_token_from(
            Some("  Token env-id:env-secret  ".to_string()),
            Some(path),
        );
        assert_eq!(resolved.as_deref(), Some("Token env-id:env-secret"));
    }

    #[test]
    fn bugcrowd_token_file_fallback_trims_surrounding_whitespace() {
        let path = bugcrowd_token_test_file("file-fallback", "\n\t Token file-id:file-secret \r\n");
        let resolved = resolve_bugcrowd_token_from(None, Some(path));
        assert_eq!(resolved.as_deref(), Some("Token file-id:file-secret"));
    }

    #[test]
    fn bugcrowd_token_whitespace_only_env_falls_through_to_file() {
        let path = bugcrowd_token_test_file("ws-env", "Token file-id:file-secret\n");
        let resolved = resolve_bugcrowd_token_from(Some("   \n".to_string()), Some(path));
        assert_eq!(resolved.as_deref(), Some("Token file-id:file-secret"));
    }

    #[test]
    fn bugcrowd_token_missing_both_is_none() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/bugcrowd-token")
            .join(format!("missing-{}", std::process::id()));
        let resolved = resolve_bugcrowd_token_from(None, Some(dir.join("does-not-exist")));
        assert_eq!(resolved, None);
        assert_eq!(resolve_bugcrowd_token_from(None, None), None);
    }

    #[test]
    fn bugcrowd_token_empty_or_whitespace_file_is_none() {
        let empty = bugcrowd_token_test_file("empty-file", "");
        assert_eq!(resolve_bugcrowd_token_from(None, Some(empty)), None);
        let ws = bugcrowd_token_test_file("ws-file", "  \n\t ");
        assert_eq!(
            resolve_bugcrowd_token_from(Some(" ".to_string()), Some(ws)),
            None
        );
    }

    #[test]
    fn bugcrowd_token_file_path_precedence() {
        assert_eq!(
            bugcrowd_token_file_path_from(
                Some("/tmp/custom-token".to_string()),
                Some("/xdg".to_string()),
                Some("/home/u".to_string()),
            ),
            std::path::PathBuf::from("/tmp/custom-token")
        );
        assert_eq!(
            bugcrowd_token_file_path_from(
                None,
                Some("/xdg".to_string()),
                Some("/home/u".to_string())
            ),
            std::path::PathBuf::from("/xdg/zubug/bugcrowd-token")
        );
        assert_eq!(
            bugcrowd_token_file_path_from(None, None, Some("/home/u".to_string())),
            std::path::PathBuf::from("/home/u/.config/zubug/bugcrowd-token")
        );
        assert_eq!(
            bugcrowd_token_file_path_from(
                Some("  ".to_string()),
                Some("/xdg".to_string()),
                Some("/home/u".to_string())
            ),
            std::path::PathBuf::from("/xdg/zubug/bugcrowd-token")
        );
    }

    #[test]
    fn bugcrowd_token_config_dir_override_beats_xdg_and_empty_falls_through() {
        assert_eq!(
            bugcrowd_token_file_path_from_with_config(
                None,
                Some("/custom/config".to_string()),
                Some("/xdg".to_string()),
                Some("/home/u".to_string()),
            ),
            std::path::PathBuf::from("/custom/config/bugcrowd-token")
        );
        assert_eq!(
            bugcrowd_token_file_path_from_with_config(
                None,
                Some("".to_string()),
                Some("/xdg".to_string()),
                Some("/home/u".to_string()),
            ),
            std::path::PathBuf::from("/xdg/zubug/bugcrowd-token")
        );
    }

    #[test]
    fn html_to_text_ignores_non_rendered_elements() {
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...</title></head><body><div id=\"root\"></div><script>boot()</script></body></html>"),
            ""
        );
        assert_eq!(
            html_to_text("<html><body><noscript>Enable JavaScript and cookies to continue</noscript><div id=\"root\"></div></body></html>"),
            ""
        );
        assert_eq!(
            html_to_text("<html><body><template><p>Template only</p></template><div id=\"root\"></div></body></html>"),
            ""
        );
        assert_eq!(
            html_to_text("<HTML><HEAD class=\"x\"><TITLE id=\"t\">Just a moment...</TITLE></HEAD><BODY><P>Real body text</P></BODY></HTML>"),
            "Real body text"
        );
    }

    #[test]
    fn html_to_text_recovers_from_unclosed_head_or_title() {
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...</title><body><p>Real body text</p></body></html>"),
            "Real body text"
        );
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...<body><p>Real body text</p></body></html>"),
            "Real body text"
        );
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...</head><p>Real body text</p></html>"),
            "Real body text"
        );
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...</title><p>Real body text</p></html>"),
            "Real body text"
        );
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...<p>Real body text</p></html>"),
            "Real body text"
        );
        assert_eq!(
            html_to_text("<html><TITLE>Just a moment...<P>Real body text</P></HTML>"),
            "Real body text"
        );
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...</title>Real body text"),
            "Real body text"
        );
        assert_eq!(
            html_to_text("<html><head><title>Just a moment...</title><body>Real body text</body>"),
            "Real body text"
        );
    }

    #[test]
    fn html_to_text_treats_self_closing_script_as_open() {
        assert_eq!(
            html_to_text("<html><body><script/>alert('secret')</script><p>Body</p></body></html>"),
            "Body"
        );
        assert_eq!(
            html_to_text("<html><body><script src=\"x\"/><p>Body</p></body></html>"),
            ""
        );
    }

    #[test]
    fn html_to_text_keeps_newline_after_closing_block_tags() {
        assert_eq!(
            html_to_text("<html><body><div>First</div>Second</body></html>"),
            "First\nSecond"
        );
        assert_eq!(
            html_to_text("<html><body><p>First</p>Second</body></html>"),
            "First\nSecond"
        );
    }

    #[test]
    fn html_to_text_keeps_unclosed_tag_text() {
        assert_eq!(html_to_text("hello <x"), "hello <x");
        assert_eq!(html_to_text("a < b"), "a < b");
    }

    #[test]
    fn html_to_text_matches_python_for_adjacent_blocks() {
        assert_eq!(html_to_text("<p>a</p><p>b</p>"), "a\n\nb");
        assert_eq!(html_to_text("<div>a</div><div>b</div>"), "a\n\nb");
    }

    #[test]
    fn login_wall_urls_match_whole_path_segments_and_host_labels() {
        for url in [
            "http://example.test/login",
            "http://example.test/signin",
            "http://example.test/sign-in",
            "http://example.test/auth",
            "http://example.test/sso",
            "http://example.test/oauth/authorize",
            "http://example.test/session-expired",
            "http://example.test/account",
            "http://example.test/accounts",
            "http://login.example.test/page",
            "http://auth.example.test/page",
            "http://sso.example.test/page",
            "http://oauth.example.test/page",
            "http://accounts.example.test/page",
        ] {
            assert!(has_login_wall_segment(url), "{}", url);
        }
        for url in [
            "http://example.test/authors",
            "http://example.test/authorization-testing-rules",
            "http://example.test/login-help",
            "http://example.test/page",
            "http://myaccount.example.test/page",
            "http://example.test/",
        ] {
            assert!(!has_login_wall_segment(url), "{}", url);
        }
    }

    #[test]
    fn redirected_to_login_wall_ignores_direct_login_urls() {
        assert!(redirected_to_login_wall(
            "http://example.test/page",
            "http://example.test/login"
        ));
        assert!(redirected_to_login_wall(
            "http://example.test/page",
            "http://login.example.test/page"
        ));
        assert!(!redirected_to_login_wall(
            "http://example.test/login",
            "http://example.test/login"
        ));
        assert!(!redirected_to_login_wall(
            "http://example.test/page",
            "http://example.test/authors"
        ));
        assert!(!redirected_to_login_wall(
            "http://example.test/page",
            "http://example.test/authorization-testing-rules"
        ));
    }

    fn yeswehack_program_fixture() -> Value {
        json!({
            "slug": "acme",
            "title": "Acme Bounty",
            "type": "bug-bounty",
            "status": "published",
            "bounty": true,
            "vdp": false,
            "public": true,
            "disabled": false,
            "archived": false,
            "rules": "Only test assets you own. Do not pivot.",
            "rules_html": "<p>Only test assets you own. Do not pivot.</p>",
            "scopes": [
                {"scope": "api.acme.example", "scope_type": "web-application", "asset_value": "HIGH"},
                {"scope": "www.acme.example", "scope_type": "web-application", "asset_value": "LOW"}
            ],
            "out_of_scope": ["Client sites", "Third-party services"],
            "reward_grid_low": {
                "bounty_low": null,
                "bounty_medium": null,
                "bounty_high": null,
                "bounty_critical": null
            },
            "reward_grid_high": {
                "bounty_low": 100,
                "bounty_medium": 300,
                "bounty_high": 1000,
                "bounty_critical": 5000
            },
            "reward_grid_default": {
                "bounty_low": 50,
                "bounty_medium": 150,
                "bounty_high": 400,
                "bounty_critical": 2000
            },
            "qualifying_vulnerability": ["SQL Injection (SQLi)", "Cross-Site Scripting (XSS)"],
            "non_qualifying_vulnerability": ["Self-XSS"],
            "user_agent": "acme-researcher",
            "vpn_active": true,
            "business_unit": {"name": "Acme", "description": "Acme vendor"}
        })
    }

    #[test]
    fn map_yeswehack_program_maps_rewards_scopes_policy_and_snapshots() {
        let f = map_yeswehack_program(
            &yeswehack_program_fixture(),
            "https://api.yeswehack.com/programs/acme",
        );
        assert!(f.offers_bounties);
        assert_eq!(f.rows.len(), 2);
        assert_eq!(f.rows[0]["name"], "high");
        assert_eq!(f.rows[0]["use_range"], false);
        assert_eq!(f.rows[0]["low"], 100);
        assert_eq!(f.rows[0]["medium"], 300);
        assert_eq!(f.rows[0]["high"], 1000);
        assert_eq!(f.rows[0]["critical"], 5000);
        assert_eq!(f.rows[1]["name"], "default");
        assert_eq!(f.rows[1]["low"], 50);
        assert_eq!(f.scope_rows.len(), 4);
        assert_eq!(f.scope_rows[0]["asset"], "api.acme.example");
        assert_eq!(f.scope_rows[0]["bounty"], true);
        assert_eq!(f.scope_rows[0]["submission"], true);
        assert_eq!(f.scope_rows[0]["payout_row"], "high");
        assert_eq!(f.scope_rows[0]["type"], "web-application");
        assert_eq!(f.scope_rows[1]["asset"], "www.acme.example");
        assert_eq!(f.scope_rows[1]["payout_row"], "default");
        assert_eq!(f.scope_rows[2]["asset"], "Client sites");
        assert_eq!(f.scope_rows[2]["bounty"], false);
        assert_eq!(f.scope_rows[2]["submission"], false);
        assert!(f.scope_rows[2]["payout_row"].is_null());
        assert_eq!(f.policy_text, "Only test assets you own. Do not pivot.");
        assert_eq!(
            f.policy_html,
            "<p>Only test assets you own. Do not pivot.</p>"
        );
        assert!(f.program_blockers.is_empty());
        let kinds: Vec<&str> = f.snapshots.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            vec!["scope", "program", "rewards", "excluded", "testing"]
        );
        let scope_snap = &f.snapshots[0].text;
        assert!(scope_snap.contains("api.acme.example"));
        assert!(scope_snap.contains("web-application"));
        assert!(scope_snap.contains("HIGH"));
        let rewards_snap = &f.snapshots[2].text;
        assert!(rewards_snap.contains("- high: low=100"));
        assert!(rewards_snap.contains("Qualifying vulnerabilities:"));
        assert!(rewards_snap.contains("- SQL Injection (SQLi)"));
        let excluded_snap = &f.snapshots[3].text;
        assert!(excluded_snap.contains("- Client sites"));
        assert!(excluded_snap.contains("Non-qualifying vulnerabilities:"));
        assert!(excluded_snap.contains("- Self-XSS"));
        let testing_snap = &f.snapshots[4].text;
        assert!(testing_snap.contains("User agent: acme-researcher"));
        assert!(testing_snap.contains("VPN active: true"));
    }

    #[test]
    fn map_yeswehack_program_falls_back_to_rules_html_and_flags_blockers() {
        let program = json!({
            "slug": "acme",
            "rules": "   ",
            "rules_html": "<p>Only test assets.</p>",
            "disabled": true,
            "archived": true,
            "public": false,
            "scopes": []
        });
        let f = map_yeswehack_program(&program, "https://api.yeswehack.com/programs/acme");
        assert_eq!(f.policy_text, "Only test assets.");
        assert_eq!(f.policy_html, "<p>Only test assets.</p>");
        assert_eq!(
            f.program_blockers,
            vec![
                "program is disabled".to_string(),
                "program is archived".to_string(),
                "program is not public".to_string()
            ]
        );
        assert!(f.snapshots[0].text.contains("No in-scope assets"));
        assert!(f.snapshots[2].text.contains("No reward grid"));
        assert!(f.snapshots[3].text.contains("No out-of-scope entries"));
        assert!(f.snapshots[4].text.contains("VPN active: not stated"));
    }

    #[test]
    fn map_yeswehack_offers_bounties_prefers_bounty_then_vdp_then_rows() {
        let with_rows = json!({
            "slug": "acme",
            "reward_grid_default": {
                "bounty_low": 50,
                "bounty_medium": 100,
                "bounty_high": 200,
                "bounty_critical": 400
            }
        });
        assert!(map_yeswehack_program(&with_rows, "s").offers_bounties);
        let vdp = json!({
            "slug": "acme",
            "vdp": true,
            "reward_grid_default": {
                "bounty_low": 50,
                "bounty_medium": 100,
                "bounty_high": 200,
                "bounty_critical": 400
            }
        });
        assert!(!map_yeswehack_program(&vdp, "s").offers_bounties);
        let vdp_type = json!({
            "slug": "acme",
            "type": "vdp-bug-bounty",
            "reward_grid_default": {
                "bounty_low": 50,
                "bounty_medium": 100,
                "bounty_high": 200,
                "bounty_critical": 400
            }
        });
        assert!(!map_yeswehack_program(&vdp_type, "s").offers_bounties);
        let explicit =
            json!({"slug": "acme", "bounty": false, "reward_grid_default": {"bounty_low": 50}});
        assert!(!map_yeswehack_program(&explicit, "s").offers_bounties);
        let no_rows = json!({"slug": "acme"});
        assert!(!map_yeswehack_program(&no_rows, "s").offers_bounties);
    }

    #[test]
    fn apply_yeswehack_result_writes_canonical_record_fields() {
        let f = map_yeswehack_program(
            &yeswehack_program_fixture(),
            "https://api.yeswehack.com/programs/acme",
        );
        let mut record = new_program("yeswehack", "acme", vec![]);
        apply_yeswehack_result(&mut record, &f, "2026-01-02T03:04:05Z");
        validate_record("program", &record).unwrap();
        assert_eq!(record["offers_bounties"], true);
        assert_eq!(
            record["payout"]["source"],
            "https://api.yeswehack.com/programs/acme"
        );
        assert_eq!(record["payout"]["fetched_at"], "2026-01-02T03:04:05Z");
        assert_eq!(record["payout"]["rows"].as_array().unwrap().len(), 2);
        assert_eq!(record["scope"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn parse_yeswehack_program_rejects_bad_shape_and_json() {
        assert!(parse_yeswehack_program("not json", "s")
            .unwrap_err()
            .contains("invalid JSON"));
        assert!(parse_yeswehack_program("{}", "s")
            .unwrap_err()
            .contains("missing slug"));
        assert!(parse_yeswehack_program(r#"{"slug":""}"#, "s")
            .unwrap_err()
            .contains("missing slug"));
        let parsed = parse_yeswehack_program(r#"{"slug":"acme"}"#, "s").unwrap();
        assert!(!parsed.offers_bounties);
    }

    #[test]
    fn parse_yeswehack_list_and_versions_require_items_array() {
        assert_eq!(
            parse_yeswehack_list(r#"{"items":[{"slug":"acme"}]}"#).unwrap()["items"][0]["slug"],
            "acme"
        );
        assert!(parse_yeswehack_list(r#"{"pagination":{}}"#)
            .unwrap_err()
            .contains("missing items array"));
        assert!(parse_yeswehack_list("nope")
            .unwrap_err()
            .contains("invalid JSON"));
        assert_eq!(
            parse_yeswehack_versions(r#"{"items":[{"version":1}]}"#).unwrap()["items"][0]
                ["version"],
            1
        );
        assert!(parse_yeswehack_versions(r#"{"items":{}}"#)
            .unwrap_err()
            .contains("missing items array"));
    }

    #[test]
    fn map_yeswehack_vdp_uses_default_language_and_page_order() {
        let content = json!({
            "languages": [
                {"code": "en", "default": true},
                {"code": "fr-fr"}
            ],
            "pageOrder": ["p1"],
            "pages": {
                "p1": {"blockOrder": ["b2", "b1"]},
                "p2": {"blockOrder": ["b3"]}
            },
            "blocks": {
                "b1": {"typename": "TEXT", "content": {"en": "<p>Second block.</p>", "fr-fr": "<p>Deuxieme.</p>"}},
                "b2": {"typename": "TEXT", "content": {"en": "<h1>Disclosure Policy</h1>", "fr-fr": "<h1>Politique</h1>"}},
                "b3": {"typename": "TEXT", "content": {"en": "<p>Unused page.</p>"}}
            }
        });
        let (text, html) = map_yeswehack_vdp(&content);
        assert_eq!(html, "<h1>Disclosure Policy</h1>\n<p>Second block.</p>");
        assert!(text.contains("Disclosure Policy"));
        assert!(text.contains("Second block."));
        assert!(!text.contains("Politique"));
        assert!(!text.contains("Unused page."));
    }

    #[test]
    fn map_yeswehack_vdp_falls_back_to_english_and_all_blocks() {
        let content = json!({
            "languages": [{"code": "de"}, {"code": "en"}],
            "pages": {"p1": {}},
            "blocks": {
                "b1": {"content": {"de": "<p>Deutsch</p>"}},
                "b2": {"content": {"en": "<p>English</p>"}}
            }
        });
        let (text, html) = map_yeswehack_vdp(&content);
        assert!(text.contains("Deutsch"));
        assert!(text.contains("English"));
        assert!(html.contains("<p>Deutsch</p>"));
    }

    #[test]
    fn parse_yeswehack_vdp_rejects_bad_shape_and_empty_text() {
        assert!(parse_yeswehack_vdp("nope")
            .unwrap_err()
            .contains("invalid JSON"));
        assert!(parse_yeswehack_vdp("{}")
            .unwrap_err()
            .contains("missing pages or blocks"));
        let empty = json!({
            "pages": {"p1": {"blockOrder": ["b1"]}},
            "blocks": {"b1": {"content": {"en": "   "}}}
        });
        assert!(parse_yeswehack_vdp(&empty.to_string())
            .unwrap_err()
            .contains("no visible text"));
        let ok = json!({
            "pages": {"p1": {"blockOrder": ["b1"]}},
            "blocks": {"b1": {"content": {"en": "<p>Policy text.</p>"}}}
        });
        let (text, html) = parse_yeswehack_vdp(&ok.to_string()).unwrap();
        assert_eq!(text, "Policy text.");
        assert_eq!(html, "<p>Policy text.</p>");
    }

    #[test]
    fn platform_snapshot_url_routes_yeswehack_disclosure() {
        let url = platform_snapshot_url("yeswehack", "disclosure").unwrap();
        assert!(url.contains("content.json"), "{}", url);
        assert!(platform_snapshot_url("yeswehack", "severity").is_none());
        assert!(platform_snapshot_url("hackerone", "disclosure").is_none());
    }
}
