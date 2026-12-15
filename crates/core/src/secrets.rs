use serde_json::Value;
use std::sync::OnceLock;

use crate::util::*;

pub const SECRET_KEY_PARTS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "cookie",
    "session_id",
    "authorization",
    "bearer",
    "private_key",
    "otp",
];

struct Pat {
    re: regex::Regex,
    token_boundary: bool,
}

fn patterns() -> &'static Vec<Pat> {
    static PATS: OnceLock<Vec<Pat>> = OnceLock::new();
    PATS.get_or_init(|| {
        let mk = |p: &str, b: bool| Pat {
            re: regex::Regex::new(p).unwrap(),
            token_boundary: b,
        };
        vec![
            mk(r"github_pat_[A-Za-z0-9_]{8,}", true),
            mk(r"gh[pousr]_[A-Za-z0-9]{8,}", true),
            mk(r"sk-[A-Za-z0-9_-]{8,}", true),
            mk(r"sk_(?:live|test)_[A-Za-z0-9]{8,}", true),
            mk(r"AKIA[0-9A-Z]{16}", true),
            mk(r"xox[baprs]-[A-Za-z0-9-]{4,}", true),
            mk(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----", false),
            mk(
                r"eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
                false,
            ),
        ]
    })
}

fn is_hex(b: u8) -> bool {
    b.is_ascii_hexdigit()
}

/// Python TOKEN_START lookbehinds evaluated at byte position `pos` in `s`.
fn boundary_ok(s: &str, pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let bytes = s.as_bytes();
    let prev = bytes[pos - 1];
    if !prev.is_ascii_alphanumeric() {
        return true;
    }
    // (?<=%[0-9A-Fa-f]{2})
    if pos >= 3 && bytes[pos - 3] == b'%' && is_hex(bytes[pos - 2]) && is_hex(bytes[pos - 1]) {
        return true;
    }
    // (?<=\\[nrt])  -- a literal backslash followed by n/r/t
    if pos >= 2 && bytes[pos - 2] == b'\\' && matches!(bytes[pos - 1], b'n' | b'r' | b't') {
        return true;
    }
    // (?<=\\u[0-9A-Fa-f]{4})
    if pos >= 6
        && bytes[pos - 6] == b'\\'
        && bytes[pos - 5] == b'u'
        && (pos - 4..pos).all(|i| is_hex(bytes[i]))
    {
        return true;
    }
    false
}

fn find_matches(pat: &Pat, text: &str) -> Vec<(usize, usize)> {
    pat.re
        .find_iter(text)
        .filter(|m| !pat.token_boundary || boundary_ok(text, m.start()))
        .map(|m| (m.start(), m.end()))
        .collect()
}

pub fn value_looks_secret(value: &str) -> Option<String> {
    for pat in patterns() {
        if let Some((s, e)) = find_matches(pat, value).first() {
            return Some(value[*s..*e].to_string());
        }
    }
    None
}

pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    for pat in patterns() {
        let matches = find_matches(pat, &out);
        if matches.is_empty() {
            continue;
        }
        let mut rebuilt = String::new();
        let mut last = 0;
        for (s, e) in matches {
            if s < last {
                continue;
            }
            rebuilt.push_str(&out[last..s]);
            rebuilt.push_str(&mask_value_str(&out[s..e]));
            last = e;
        }
        rebuilt.push_str(&out[last..]);
        out = rebuilt;
    }
    out
}

pub fn key_looks_secret(key: &str) -> bool {
    // camelCase -> snake, lower, '-'->'_'
    let mut normalized = String::new();
    let mut prev: Option<char> = None;
    for c in key.chars() {
        if let Some(p) = prev {
            if (p.is_ascii_lowercase() || p.is_ascii_digit()) && c.is_ascii_uppercase() {
                normalized.push('_');
            }
        }
        normalized.push(c);
        prev = Some(c);
    }
    let normalized = normalized.to_lowercase().replace('-', "_");
    let parts: Vec<&str> = normalized.split('_').collect();
    for pattern in SECRET_KEY_PARTS {
        if parts.iter().any(|p| p == pattern) {
            return true;
        }
        if pattern.contains('_') && normalized.contains(pattern) {
            return true;
        }
    }
    false
}

const SCAN_MAX_DEPTH: usize = 100;

struct Frame<'a> {
    value: &'a Value,
    where_: String,
    depth: usize,
    key: Option<String>,
}

pub fn scan_secrets(value: &Value) -> Vec<String> {
    scan_secrets_keys(value, true)
}

pub fn scan_secrets_keys(value: &Value, keys: bool) -> Vec<String> {
    scan_secrets_loc(value, "", keys)
}

pub fn scan_secrets_loc<'a>(value: &'a Value, location: &str, keys: bool) -> Vec<String> {
    let mut hits = vec![];
    let mut stack: Vec<Frame<'a>> = vec![Frame {
        value,
        where_: location.to_string(),
        depth: 0,
        key: None,
    }];
    while let Some(frame) = stack.pop() {
        if let Some(k) = &frame.key {
            if keys && key_looks_secret(k) {
                hits.push(format!("secret-looking key: {}", frame.where_));
            }
        }
        if frame.depth >= SCAN_MAX_DEPTH {
            continue;
        }
        match frame.value {
            Value::Object(map) => {
                let mut keys_sorted: Vec<String> = map.keys().cloned().collect();
                keys_sorted.sort();
                for entry in keys_sorted.iter().rev() {
                    let child = if frame.where_.is_empty() {
                        name_text_str(entry)
                    } else {
                        format!("{}.{}", frame.where_, name_text_str(entry))
                    };
                    stack.push(Frame {
                        value: map.get(entry).unwrap(),
                        where_: child,
                        depth: frame.depth + 1,
                        key: Some(entry.clone()),
                    });
                }
            }
            Value::Array(arr) => {
                for index in (0..arr.len()).rev() {
                    stack.push(Frame {
                        value: &arr[index],
                        where_: format!("{}[{}]", frame.where_, index),
                        depth: frame.depth + 1,
                        key: None,
                    });
                }
            }
            Value::String(st) => {
                if let Some(found) = value_looks_secret(st) {
                    let loc = if frame.where_.is_empty() {
                        "<value>".to_string()
                    } else {
                        frame.where_.clone()
                    };
                    hits.push(format!(
                        "secret-looking value at {}: {}",
                        loc,
                        mask_value_str(&found)
                    ));
                }
            }
            _ => {}
        }
    }
    hits
}

pub fn refuse_secrets(data: &Value) -> Res<()> {
    let hits = scan_secrets(data);
    if !hits.is_empty() {
        return zb_err(format!(
            "refusing to write secret-looking data: {}",
            hits[..hits.len().min(5)].join("; ")
        ));
    }
    Ok(())
}

pub fn unparsed_detail(text: &str, suffix: &str) -> Option<String> {
    let parses = |chunk: &str| serde_json::from_str::<Value>(chunk).is_ok();
    if suffix == ".json" {
        return if parses(text) {
            None
        } else {
            Some("not valid JSON; scanned as text".to_string())
        };
    }
    let mut bad: Vec<usize> = vec![];
    for (i, line) in text.lines().enumerate() {
        if !line.trim().is_empty() && !parses(line) {
            bad.push(i + 1);
        }
    }
    if bad.is_empty() {
        return None;
    }
    let mut named = bad[..bad.len().min(20)]
        .iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if bad.len() > 20 {
        named += &format!(" and {} more", bad.len() - 20);
    }
    Some(format!("invalid JSONL line(s) {}; scanned as text", named))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value};

    fn nested(depth: usize, inner: Value) -> Value {
        let mut v = inner;
        for _ in 0..depth {
            let mut m = Map::new();
            m.insert("nested".to_string(), v);
            v = Value::Object(m);
        }
        v
    }

    #[test]
    fn deeply_nested_json_does_not_hit_the_recursion_limit() {
        let value = nested(5000, Value::Object(Map::new()));
        assert_eq!(scan_secrets(&value), Vec::<String>::new());
        std::mem::forget(value);
    }

    #[test]
    fn secrets_within_the_depth_cap_are_still_found() {
        let mut inner = Map::new();
        inner.insert("password".to_string(), Value::String("hunter2".to_string()));
        let value = nested(50, Value::Object(inner));
        let hits = scan_secrets(&value);
        assert!(
            hits.iter().any(|h| h.contains("secret-looking key")),
            "{:?}",
            hits
        );
        std::mem::forget(value);
    }

    #[test]
    fn token_boundaries_accept_percent_and_escape_prefixes() {
        let body = "a1B2c3D4".repeat(5);
        for text in [
            format!("sk-{}", body),
            format!("key=sk-{}", body),
            format!("url?k%3Dsk-{}", body),
            format!("line one\\nsk-{}", body),
            format!("\\u003dsk-{}", body),
            format!("ghp_{}", body),
            format!("AKIA{}", "ABCD2345".repeat(2)),
        ] {
            assert!(
                value_looks_secret(&text).is_some(),
                "expected secret in {}",
                &text[..text.len().min(16)]
            );
        }
        for text in [
            "helpdesk-web-widget-scheme-check",
            "mygithub_pat_rotation",
            "foxoxb-testing",
        ] {
            assert!(
                value_looks_secret(text).is_none(),
                "unexpected secret in {}",
                text
            );
        }
    }

    #[test]
    fn policy_hash_normalizes_crlf_and_cr() {
        let lf = policy_text_sha256("# Policy");
        assert_eq!(policy_text_sha256("# Policy"), lf);
        let with_cr = format!("# Policy{}", char::from_u32(13).unwrap());
        assert_eq!(
            policy_text_sha256(&with_cr),
            policy_text_sha256("# Policy\n")
        );
    }
}
