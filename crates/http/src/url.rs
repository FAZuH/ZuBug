use zb_core::util::{mask_value_str, zb_err, Res};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl HttpUrl {
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// The per-server credential key: scheme, host and port, no path.
    pub fn key(&self) -> String {
        format!("{}://{}", self.scheme, self.authority())
    }

    pub(crate) fn is_https(&self) -> bool {
        self.scheme == "https"
    }
}

/// An http or https server origin accepted by zb auth and server.origin:
/// scheme, host, optional explicit port, optional path prefix. The credential
/// key always carries scheme://host:port (default ports 80/443); the
/// normalized URL keeps the input's port presence and drops a trailing slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerOrigin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub explicit_port: bool,
    pub path: String,
}

impl ServerOrigin {
    fn host_authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }

    pub fn authority(&self) -> String {
        let host = self.host_authority();
        if self.explicit_port {
            format!("{}:{}", host, self.port)
        } else {
            host
        }
    }

    /// The per-server credential key: scheme, host and port, no path.
    pub fn key(&self) -> String {
        format!("{}://{}:{}", self.scheme, self.host_authority(), self.port)
    }

    pub fn normalized(&self) -> String {
        format!("{}://{}{}", self.scheme, self.authority(), self.path)
    }
}

pub fn parse_origin(input: &str) -> Res<ServerOrigin> {
    let text = input.trim();
    if text.is_empty() {
        return zb_err("origin is empty");
    }
    let lower = text.to_ascii_lowercase();
    let (scheme, default_port, rest) = if lower.starts_with("http://") {
        ("http", 80u16, &text["http://".len()..])
    } else if lower.starts_with("https://") {
        ("https", 443u16, &text["https://".len()..])
    } else {
        return zb_err("origin must start with http:// or https://");
    };
    if rest.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return zb_err("origin is malformed: contains whitespace or control characters");
    }
    let (authority, raw_path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return zb_err("origin has no host");
    }
    if authority.contains('@') {
        return zb_err(
            "origin must not contain credentials; zb auth login stores the token separately",
        );
    }
    let (host, port, explicit_port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some(end) = after_bracket.find(']') else {
            return zb_err("origin has an unclosed IPv6 host bracket");
        };
        let host = &after_bracket[..end];
        let tail = &after_bracket[end + 1..];
        let port = if tail.is_empty() {
            (default_port, false)
        } else {
            let Some(port_text) = tail.strip_prefix(':') else {
                return zb_err("origin has trailing text after the IPv6 host");
            };
            (parse_port(port_text)?, true)
        };
        if host.is_empty() {
            return zb_err("origin has no host");
        }
        (host.to_string(), port.0, port.1)
    } else if let Some((host, port_text)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return zb_err("origin IPv6 hosts must be bracketed");
        }
        if host.is_empty() {
            return zb_err("origin has no host");
        }
        (host.to_string(), parse_port(port_text)?, true)
    } else {
        (authority.to_string(), default_port, false)
    };
    if host.contains(|c: char| {
        c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@')
    }) {
        return zb_err("origin host is malformed");
    }
    if raw_path.contains(['?', '#']) {
        return zb_err("origin must not contain a query or fragment");
    }
    if raw_path
        .chars()
        .any(|c| c.is_control() || c.is_whitespace())
    {
        return zb_err("origin path is malformed");
    }
    if raw_path.split('/').any(|seg| seg == "..") {
        return zb_err("origin path must not contain '..'");
    }
    let path = raw_path.trim_end_matches('/').to_string();
    Ok(ServerOrigin {
        scheme: scheme.to_string(),
        host: host.to_ascii_lowercase(),
        port,
        explicit_port,
        path,
    })
}

pub fn parse_origin_key(input: &str) -> Res<String> {
    Ok(parse_origin(input)?.key())
}

fn parse_port(text: &str) -> Res<u16> {
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return zb_err(format!("url has an invalid port: {}", mask_value_str(text)));
    }
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => zb_err(format!("url has an invalid port: {}", mask_value_str(text))),
    }
}

/// A URL to send a request to. A URL without a path gets `/`.
pub fn parse_url(input: &str) -> Res<HttpUrl> {
    let text = input.trim();
    if text.is_empty() {
        return zb_err("url is empty");
    }
    let lower = text.to_ascii_lowercase();
    let (scheme, default_port, rest) = if lower.starts_with("https://") {
        ("https", 443u16, &text["https://".len()..])
    } else if lower.starts_with("http://") {
        ("http", 80u16, &text["http://".len()..])
    } else {
        return zb_err("url must start with http:// or https://");
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return zb_err("url has no host");
    }
    if authority.contains('@') {
        return zb_err(
            "url must not contain credentials; zb auth login stores the token separately",
        );
    }
    if authority.contains(|c: char| c.is_control() || c.is_whitespace()) {
        return zb_err("url authority is malformed");
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some(end) = after_bracket.find(']') else {
            return zb_err("url has an unclosed IPv6 host bracket");
        };
        let host = &after_bracket[..end];
        let tail = &after_bracket[end + 1..];
        let port = if tail.is_empty() {
            default_port
        } else {
            let Some(port_text) = tail.strip_prefix(':') else {
                return zb_err("url has trailing text after the IPv6 host");
            };
            parse_port(port_text)?
        };
        if host.is_empty() {
            return zb_err("url has no host");
        }
        (host.to_string(), port)
    } else if let Some((host, port_text)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return zb_err("url IPv6 hosts must be bracketed");
        }
        if host.is_empty() {
            return zb_err("url has no host");
        }
        (host.to_string(), parse_port(port_text)?)
    } else {
        (authority.to_string(), default_port)
    };
    if host.contains(|c: char| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return zb_err("url host is malformed");
    }
    let path = if path.is_empty() { "/" } else { path }.to_string();
    if path.contains(|c: char| c.is_control() || c == ' ') {
        return zb_err("url path is malformed");
    }
    Ok(HttpUrl {
        scheme: scheme.to_string(),
        host: host.to_ascii_lowercase(),
        port,
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_url_defaults_the_port_and_the_root_path() {
        let url = parse_url("http://127.0.0.1:8765").unwrap();
        assert_eq!(url.host, "127.0.0.1");
        assert_eq!(url.port, 8765);
        assert_eq!(url.path, "/");
        assert_eq!(url.key(), "http://127.0.0.1:8765");
        assert_eq!(
            parse_url("http://Example.COM/").unwrap().host,
            "example.com"
        );
        assert_eq!(parse_url("http://example.com").unwrap().port, 80);
        assert_eq!(
            parse_url("http://example.com:81/custom").unwrap().path,
            "/custom"
        );
    }

    #[test]
    fn parse_url_brackets_ipv6() {
        let url = parse_url("http://[::1]:9000").unwrap();
        assert_eq!(url.host, "::1");
        assert_eq!(url.port, 9000);
        assert_eq!(url.authority(), "[::1]:9000");
        assert_eq!(url.key(), "http://[::1]:9000");
    }

    #[test]
    fn parse_url_accepts_https_and_binds_the_key_to_the_scheme() {
        let url = parse_url("HTTPS://Example.COM").unwrap();
        assert_eq!(url.scheme, "https");
        assert_eq!(url.host, "example.com");
        assert_eq!(url.port, 443);
        assert_eq!(url.path, "/");
        assert_eq!(url.authority(), "example.com:443");
        assert_eq!(url.key(), "https://example.com:443");
        assert_ne!(
            parse_url("https://example.com:8765").unwrap().key(),
            parse_url("http://example.com:8765").unwrap().key()
        );
        assert_eq!(
            parse_url("https://example.com:8443/custom").unwrap().port,
            8443
        );
        assert_eq!(
            parse_url("https://example.com:8443/custom").unwrap().path,
            "/custom"
        );
        let six = parse_url("https://[::1]:9443").unwrap();
        assert_eq!(six.host, "::1");
        assert_eq!(six.authority(), "[::1]:9443");
        assert_eq!(six.key(), "https://[::1]:9443");
    }

    #[test]
    fn parse_origin_normalizes_http_and_https_with_optional_prefix() {
        let plain = parse_origin("HTTPS://ZB.Example.com/prefix/").unwrap();
        assert_eq!(plain.scheme, "https");
        assert_eq!(plain.host, "zb.example.com");
        assert_eq!(plain.port, 443);
        assert!(!plain.explicit_port);
        assert_eq!(plain.key(), "https://zb.example.com:443");
        assert_eq!(plain.normalized(), "https://zb.example.com/prefix");

        let http = parse_origin("http://127.0.0.1:8765/").unwrap();
        assert_eq!(http.key(), "http://127.0.0.1:8765");
        assert_eq!(http.normalized(), "http://127.0.0.1:8765");

        let default_http = parse_origin("http://host").unwrap();
        assert_eq!(default_http.port, 80);
        assert_eq!(default_http.key(), "http://host:80");
        assert_eq!(default_http.normalized(), "http://host");

        let explicit = parse_origin("https://host:8443/a/b//").unwrap();
        assert_eq!(explicit.port, 8443);
        assert!(explicit.explicit_port);
        assert_eq!(explicit.normalized(), "https://host:8443/a/b");
        assert_eq!(
            parse_origin_key("https://host:8443/a").unwrap(),
            "https://host:8443"
        );
    }

    #[test]
    fn parse_origin_rejects_non_http_credentials_and_malformed_forms() {
        for bad in [
            "",
            "ssh://host/path",
            "ftp://host",
            "host:path",
            "/tmp/local-store",
            "file:///tmp/store",
            "http://",
            "http://user:super-secret@host:1",
            "http://host:1/path?x=1",
            "http://host:1/path#frag",
            "http://host:1/a b",
            "http://host:0",
            "http://host:notaport",
            "https://host:1/../other",
        ] {
            let err = parse_origin(bad).unwrap_err();
            assert!(parse_origin(bad).is_err(), "{:?} must be rejected", bad);
            assert!(!err.contains("super-secret"), "{:?}: {}", bad, err);
        }
    }

    #[test]
    fn parse_url_rejects_unsafe_forms() {
        for bad in [
            "",
            "ftp://127.0.0.1",
            "http://",
            "http://user:pass@127.0.0.1:8765",
            "http://127.0.0.1:0",
            "http://127.0.0.1:notaport",
            "http://127.0.0.1:70000",
            "http://::1:8765",
            "http://host:80/a b",
            "https://user:pass@127.0.0.1:8765",
            "https://127.0.0.1:0",
            "https://127.0.0.1:notaport",
            "https://127.0.0.1:70000",
            "https://::1:8765",
            "https://host:443/a b",
        ] {
            assert!(parse_url(bad).is_err(), "{:?} must be rejected", bad);
        }
    }

    #[test]
    fn parse_url_never_keeps_credentials() {
        for bad in [
            "http://secret-token@127.0.0.1:8765",
            "https://secret-token@127.0.0.1:8765",
        ] {
            let err = parse_url(bad).unwrap_err();
            assert!(!err.contains("secret-token"), "{}", err);
        }
    }
}
