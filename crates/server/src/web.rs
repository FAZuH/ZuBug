use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OpenFlags;
use serde_json::json;
use serde_json::Value;

use crate::httpd;

/// Parsed query string that keeps every occurrence of a key, in order.
/// `get` keeps the historical last-wins single-value behavior; `get_all`
/// exposes repeated params plus comma-joined values for token filters.
#[derive(Debug, Default, Clone)]
pub struct QueryMap {
    pairs: Vec<(String, String)>,
}

impl QueryMap {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.pairs.iter().any(|(k, _)| k == key)
    }

    /// Every value for `key`: repeated params and comma-joined values are
    /// split, trimmed, de-duplicated and stripped of empties.
    pub fn get_all(&self, key: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (k, v) in &self.pairs {
            if k != key {
                continue;
            }
            for part in v.split(',') {
                let t = part.trim();
                if !t.is_empty() && !out.iter().any(|x| x == t) {
                    out.push(t.to_string());
                }
            }
        }
        out
    }
}

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub msg: String,
}

pub type ApiResult<T> = Result<T, ApiError>;

pub fn api_err(status: u16, msg: impl Into<String>) -> ApiError {
    ApiError {
        status,
        msg: msg.into(),
    }
}

pub fn err_response(status: u16, msg: impl Into<String>) -> httpd::Response {
    httpd::Response::json(status, &json!({"error": msg.into()}))
}

fn ok_json(status: u16, value: Value) -> httpd::Response {
    httpd::Response::json(status, &value)
}

fn db_err(e: rusqlite::Error) -> ApiError {
    eprintln!("zb serve: database error: {e}");
    api_err(500, "database error")
}

fn open(db_path: &str) -> ApiResult<Connection> {
    Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| {
        eprintln!("zb serve: cannot open store: {e}");
        api_err(500, "database error")
    })
}

pub struct WebState {
    pub(crate) executor: Arc<dyn crate::mcp::ToolExecutor>,
    pub db_path: String,
    pub store_mode: String,
    pub root: PathBuf,
    lanes_cache: Arc<Mutex<Option<(Instant, Value)>>>,
    by_state_cache: Arc<Mutex<BTreeMap<String, (Instant, BTreeMap<String, i64>)>>>,
}

impl WebState {
    pub fn new(root: PathBuf, executor: Arc<dyn crate::mcp::ToolExecutor>) -> WebState {
        let (db_path, store_mode) = resolve_db(&root);
        WebState {
            executor,
            db_path,
            store_mode,
            root,
            lanes_cache: Arc::new(Mutex::new(None)),
            by_state_cache: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }
}

fn open_conn(st: &WebState) -> ApiResult<Connection> {
    open(&st.db_path)
}

fn parse_data(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| json!({ "_raw": raw }))
}

fn snapshot_path(root: &Path) -> PathBuf {
    zb_core::dirs::snapshot_path(root)
}

fn resolve_db(root: &Path) -> (String, String) {
    let store_path = root.join(crate::store::DB_NAME).display().to_string();
    let force_snapshot = std::env::var("ZUBUG_FORCE_SNAPSHOT")
        .map(|v| v == "1")
        .unwrap_or(false);
    if !force_snapshot && ro_works(&store_path) {
        eprintln!("zb serve: store {store_path} opened read-only (live_ro)");
        return (store_path, "live_ro".to_string());
    }
    let snap = snapshot_path(root);
    match make_snapshot(&store_path, &snap) {
        Ok(()) => {
            let p = snap.display().to_string();
            eprintln!("zb serve: snapshot taken at {p} (source: {store_path})");
            (p, "snapshot".to_string())
        }
        Err(e) => {
            eprintln!("zb serve: read-only open failed ({store_path}) and snapshot failed: {e}");
            eprintln!(
                "zb serve: no readable store; requests will error until the store is readable"
            );
            (store_path, "unavailable".to_string())
        }
    }
}

fn detail_query<T>(result: Result<T, rusqlite::Error>, not_found: &str) -> ApiResult<T> {
    match result {
        Ok(v) => Ok(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(api_err(404, not_found.to_string())),
        Err(e) => Err(db_err(e)),
    }
}

fn q_trimmed(query: &QueryMap, key: &str) -> Option<String> {
    trimmed_filter(&query.get(key).map(str::to_string))
}

fn q_i64(query: &QueryMap, key: &str) -> ApiResult<Option<i64>> {
    match query.get(key) {
        None => Ok(None),
        Some(v) => v.trim().parse::<i64>().map(Some).map_err(|_| {
            eprintln!("zb serve: invalid query parameter {key}");
            api_err(400, "invalid query parameters")
        }),
    }
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// Append `values` to `params` and return a `column IN (...)` clause.
fn in_clause(column_sql: &str, values: &[String], params: &mut Vec<String>) -> String {
    params.extend(values.iter().cloned());
    format!("{column_sql} IN ({})", placeholders(values.len()))
}

/// Whitelisted sort: only names in `allowed` reach SQL, and the direction is
/// exactly asc or desc. Returns (column, descending).
fn parse_sort<'a>(
    query: &QueryMap,
    allowed: &[&'a str],
    default: (&'a str, bool),
) -> ApiResult<(&'a str, bool)> {
    let column = match q_trimmed(query, "sort") {
        None => default.0,
        Some(raw) => {
            let lower = raw.to_ascii_lowercase();
            *allowed
                .iter()
                .find(|c| **c == lower)
                .ok_or_else(|| api_err(400, "invalid sort"))?
        }
    };
    let dir = match q_trimmed(query, "dir") {
        None => {
            if default.1 {
                "desc"
            } else {
                "asc"
            }
        }
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "asc" => "asc",
            "desc" => "desc",
            _ => return Err(api_err(400, "invalid sort direction")),
        },
    };
    Ok((column, dir == "desc"))
}

pub fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let (bytes, _) = zb_core::util::percent_decode_bytes(input, plus_as_space);
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn parse_query(target: &str) -> QueryMap {
    let mut map = QueryMap::default();
    if let Some(query) = target.split_once('?').map(|(_, q)| q) {
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            map.pairs
                .push((percent_decode(k, true), percent_decode(v, true)));
        }
    }
    map
}

pub fn path_segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| percent_decode(s, false))
        .collect()
}

fn ro_works(path: &str) -> bool {
    let Ok(conn) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    conn.query_row("SELECT COUNT(*) FROM findings", [], |_r| Ok(()))
        .is_ok()
}

fn make_snapshot(store_path: &str, dst_path: &PathBuf) -> Result<(), String> {
    let parent = dst_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf());
    if let Some(parent) = &parent {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create snapshot dir {}: {e}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("chmod snapshot dir {}: {e}", parent.display()))?;
        }
    }
    let dir = parent.unwrap_or_else(|| PathBuf::from("."));
    let unique = format!(
        "snapshot.db.tmp.{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_path = dir.join(unique);
    let cleanup = |p: &PathBuf| {
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_file(PathBuf::from(format!("{}-wal", p.display())));
        let _ = std::fs::remove_file(PathBuf::from(format!("{}-shm", p.display())));
    };
    let result = (|| -> Result<(), String> {
        // Create the temp file 0600 before any backup bytes land in it.
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(&tmp_path)
                .map_err(|e| format!("create snapshot temp {}: {e}", tmp_path.display()))?;
        }
        let src = Connection::open_with_flags(store_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("open store for snapshot: {e}"))?;
        let mut dst =
            Connection::open(&tmp_path).map_err(|e| format!("open snapshot temp: {e}"))?;
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)
            .map_err(|e| format!("backup init: {e}"))?;
        backup
            .run_to_completion(100, Duration::from_millis(10), None)
            .map_err(|e| format!("backup run: {e}"))?;
        drop(backup);
        drop(dst);
        let conn = Connection::open_with_flags(&tmp_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("open snapshot temp for validation: {e}"))?;
        if !required_tables_present(&conn) {
            return Err("snapshot validation failed: required tables missing".to_string());
        }
        drop(conn);
        std::fs::rename(&tmp_path, dst_path).map_err(|e| {
            format!(
                "install snapshot {} -> {}: {e}",
                tmp_path.display(),
                dst_path.display()
            )
        })?;
        Ok(())
    })();
    if let Err(e) = result {
        cleanup(&tmp_path);
        return Err(e);
    }
    for suffix in ["-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", dst_path.display(), suffix));
        if let Err(e) = std::fs::remove_file(&p) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "zb serve: warning: cannot remove stale snapshot sidecar {}: {e}",
                    p.display()
                );
            }
        }
    }
    Ok(())
}

// ---- severity normalization (tolerant reader-side parser) ----

fn bucket_for_word(word: &str) -> Option<&'static str> {
    match word {
        "critical" | "crit" => Some("critical"),
        "high" => Some("high"),
        "medium" | "moderate" => Some("medium"),
        "low" => Some("low"),
        "informational" | "info" | "information" | "none" | "negligible" => Some("info"),
        "unknown" => Some("unknown"),
        _ => None,
    }
}

fn bucket_for_string(s: &str) -> &'static str {
    bucket_for_string_opt(s).unwrap_or("unknown")
}

fn bucket_for_string_opt(s: &str) -> Option<&'static str> {
    let lower = s.to_lowercase();
    for tok in lower.split(|c: char| !c.is_alphanumeric()) {
        if tok.is_empty() {
            continue;
        }
        if let Some(b) = bucket_for_word(tok) {
            return Some(b);
        }
    }
    None
}

fn bucket_for_tenths(tenths: i64) -> &'static str {
    if tenths <= 0 {
        "info"
    } else if tenths < 40 {
        "low"
    } else if tenths < 70 {
        "medium"
    } else if tenths < 90 {
        "high"
    } else {
        "critical"
    }
}

// Mirrors zb severity.rs: score is rounded to tenths first (3.95 -> medium),
// then banded; 0.0 is zb level "none", collapsed to our "info" bucket.
fn bucket_for_score(score: f64) -> &'static str {
    if score.is_nan() {
        return "info";
    }
    bucket_for_tenths((score * 10.0).round() as i64)
}

fn parse_finite_number(s: &str) -> Option<f64> {
    let v: f64 = s.trim().parse().ok()?;
    v.is_finite().then_some(v)
}

// ---- CVSS scoring (minimal port of crates/core/src/cvss.rs equations) ----
// zb severity view scores typed CVSS 3.1/4.0 and legacy cvss-* pairs via
// score_cvss_vector (2.0 unscored here -> unknown bucket, never panic).

const CVSS20_METRICS: &[(&str, &[&str])] = &[
    ("AV", &["L", "A", "N"]),
    ("AC", &["H", "M", "L"]),
    ("Au", &["M", "S", "N"]),
    ("C", &["N", "P", "C"]),
    ("I", &["N", "P", "C"]),
    ("A", &["N", "P", "C"]),
    ("E", &["U", "POC", "F", "H", "ND"]),
    ("RL", &["OF", "TF", "W", "U", "ND"]),
    ("RC", &["UC", "UR", "C", "ND"]),
    ("CDP", &["N", "L", "LM", "MH", "H", "ND"]),
    ("TD", &["N", "L", "M", "H", "ND"]),
    ("CR", &["L", "M", "H", "ND"]),
    ("IR", &["L", "M", "H", "ND"]),
    ("AR", &["L", "M", "H", "ND"]),
];
const CVSS3_METRICS: &[(&str, &[&str])] = &[
    ("AV", &["N", "A", "L", "P"]),
    ("AC", &["L", "H"]),
    ("PR", &["N", "L", "H"]),
    ("UI", &["N", "R"]),
    ("S", &["U", "C"]),
    ("C", &["N", "L", "H"]),
    ("I", &["N", "L", "H"]),
    ("A", &["N", "L", "H"]),
    ("E", &["X", "H", "F", "P", "U"]),
    ("RL", &["X", "U", "W", "T", "O"]),
    ("RC", &["X", "U", "R", "C"]),
    ("CR", &["X", "H", "M", "L"]),
    ("IR", &["X", "H", "M", "L"]),
    ("AR", &["X", "H", "M", "L"]),
    ("MAV", &["X", "N", "A", "L", "P"]),
    ("MAC", &["X", "L", "H"]),
    ("MPR", &["X", "N", "L", "H"]),
    ("MUI", &["X", "N", "R"]),
    ("MS", &["X", "U", "C"]),
    ("MC", &["X", "N", "L", "H"]),
    ("MI", &["X", "N", "L", "H"]),
    ("MA", &["X", "N", "L", "H"]),
];
const CVSS40_METRICS: &[(&str, &[&str])] = &[
    ("AV", &["N", "A", "L", "P"]),
    ("AC", &["L", "H"]),
    ("AT", &["N", "P"]),
    ("PR", &["N", "L", "H"]),
    ("UI", &["N", "P", "A"]),
    ("VC", &["H", "L", "N"]),
    ("VI", &["H", "L", "N"]),
    ("VA", &["H", "L", "N"]),
    ("SC", &["H", "L", "N"]),
    ("SI", &["H", "L", "N"]),
    ("SA", &["H", "L", "N"]),
    ("E", &["X", "A", "P", "U"]),
    ("CR", &["X", "H", "M", "L"]),
    ("IR", &["X", "H", "M", "L"]),
    ("AR", &["X", "H", "M", "L"]),
    ("MAV", &["X", "N", "A", "L", "P"]),
    ("MAC", &["X", "L", "H"]),
    ("MAT", &["X", "N", "P"]),
    ("MPR", &["X", "N", "L", "H"]),
    ("MUI", &["X", "N", "P", "A"]),
    ("MVC", &["X", "H", "L", "N"]),
    ("MVI", &["X", "H", "L", "N"]),
    ("MVA", &["X", "H", "L", "N"]),
    ("MSC", &["X", "H", "L", "N"]),
    ("MSI", &["X", "S", "H", "L", "N"]),
    ("MSA", &["X", "S", "H", "L", "N"]),
    ("S", &["X", "N", "P"]),
    ("AU", &["X", "N", "Y"]),
    ("R", &["X", "A", "U", "I"]),
    ("V", &["X", "D", "C"]),
    ("RE", &["X", "L", "M", "H"]),
    ("U", &["X", "Clear", "Green", "Amber", "Red"]),
];

fn cvss_metrics_for(version: &str) -> Option<&'static [(&'static str, &'static [&'static str])]> {
    match version {
        "2.0" => Some(CVSS20_METRICS),
        "3.0" | "3.1" => Some(CVSS3_METRICS),
        "4.0" => Some(CVSS40_METRICS),
        _ => None,
    }
}

fn cvss_required_for(version: &str) -> &'static [&'static str] {
    match version {
        "2.0" => &["AV", "AC", "Au", "C", "I", "A"],
        "4.0" => &[
            "AV", "AC", "AT", "PR", "UI", "VC", "VI", "VA", "SC", "SI", "SA",
        ],
        _ => &["AV", "AC", "PR", "UI", "S", "C", "I", "A"],
    }
}

fn cvss_split_version_prefix(raw: &str) -> Option<(String, &str)> {
    let head = raw.get(..5)?;
    if !head.eq_ignore_ascii_case("CVSS:") {
        return None;
    }
    let rest = &raw[5..];
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i >= bytes.len() || bytes[i] != b'.' {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() && bytes[j].is_ascii_digit() {
        j += 1;
    }
    if j == i + 1 || j >= bytes.len() || bytes[j] != b'/' {
        return None;
    }
    Some((rest[..j].to_string(), &rest[j + 1..]))
}

fn parse_cvss_vector(
    text: &str,
    version_flag: Option<&str>,
) -> Option<(String, BTreeMap<String, String>)> {
    let raw = text.trim();
    if raw.is_empty() {
        return None;
    }
    let (mut version, body) = match cvss_split_version_prefix(raw) {
        Some((v, b)) => (Some(v), b),
        None => (None, raw),
    };
    if let Some(flag_raw) = version_flag {
        let flag = flag_raw.trim();
        if cvss_metrics_for(flag).is_none() {
            return None;
        }
        match &version {
            None => version = Some(flag.to_string()),
            Some(v) if v != flag => return None,
            _ => {}
        }
    }
    if version.is_none() {
        let has_au = body.split('/').any(|seg| {
            seg.split(':')
                .next()
                .unwrap_or("")
                .eq_ignore_ascii_case("Au")
        });
        if has_au {
            version = Some("2.0".to_string());
        } else {
            return None;
        }
    }
    let version = version?;
    let metrics = cvss_metrics_for(&version)?;
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    for segment in body.split('/') {
        if segment.is_empty() || segment.matches(':').count() != 1 {
            return None;
        }
        let (name, value) = segment.split_once(':')?;
        let canonical_name = metrics
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(n, _)| *n)?;
        if values.contains_key(canonical_name) {
            return None;
        }
        let allowed: &[&str] = metrics
            .iter()
            .find(|(n, _)| *n == canonical_name)
            .map(|(_, v)| *v)?;
        let canonical_value = allowed
            .iter()
            .find(|v| v.eq_ignore_ascii_case(value))
            .copied()?;
        values.insert(canonical_name.to_string(), canonical_value.to_string());
    }
    for name in cvss_required_for(&version) {
        if !values.contains_key(*name) {
            return None;
        }
    }
    Some((version, values))
}

fn cvss_get<'a>(m: &'a BTreeMap<String, String>, name: &str) -> &'a str {
    m.get(name).map(|s| s.as_str()).unwrap_or("")
}

fn cvss_get_or<'a>(m: &'a BTreeMap<String, String>, name: &str, default: &'a str) -> &'a str {
    m.get(name).map(|s| s.as_str()).unwrap_or(default)
}

fn cvss_table(table: &[(&str, f64)], value: &str) -> f64 {
    table
        .iter()
        .find(|(k, _)| *k == value)
        .map(|(_, v)| *v)
        .unwrap_or(0.0)
}

fn cvss3_roundup(v: f64, version: &str) -> f64 {
    if version == "3.1" {
        let scaled = (v * 100000.0).round();
        ((scaled / 10000.0) - 1e-9).ceil() / 10.0
    } else {
        ((v * 10.0) - 1e-9).ceil() / 10.0
    }
}

fn cvss3_score(m: &BTreeMap<String, String>, version: &str) -> f64 {
    let av_table: &[(&str, f64)] = &[("N", 0.85), ("A", 0.62), ("L", 0.55), ("P", 0.2)];
    let ac_table: &[(&str, f64)] = &[("L", 0.77), ("H", 0.44)];
    let ui_table: &[(&str, f64)] = &[("N", 0.85), ("R", 0.62)];
    let cia_table: &[(&str, f64)] = &[("N", 0.0), ("L", 0.22), ("H", 0.56)];
    let pr_table = |scope: &str| -> &'static [(&'static str, f64)] {
        if scope == "C" {
            &[("N", 0.85), ("L", 0.68), ("H", 0.5)]
        } else {
            &[("N", 0.85), ("L", 0.62), ("H", 0.27)]
        }
    };
    let modified = |base_name: &str| -> String {
        let mod_value = cvss_get_or(m, &format!("M{base_name}"), "X");
        if mod_value == "X" {
            cvss_get(m, base_name).to_string()
        } else {
            mod_value.to_string()
        }
    };
    let scope = cvss_get(m, "S").to_string();
    let modified_scope = modified("S");
    let c = cvss_table(cia_table, cvss_get(m, "C"));
    let i = cvss_table(cia_table, cvss_get(m, "I"));
    let a = cvss_table(cia_table, cvss_get(m, "A"));
    let iss = 1.0 - (1.0 - c) * (1.0 - i) * (1.0 - a);
    let impact = if scope == "U" {
        6.42 * iss
    } else {
        7.52 * (iss - 0.029) - 3.25 * (iss - 0.02).powi(15)
    };
    let exploitability = 8.22
        * cvss_table(av_table, cvss_get(m, "AV"))
        * cvss_table(ac_table, cvss_get(m, "AC"))
        * cvss_table(pr_table(&scope), cvss_get(m, "PR"))
        * cvss_table(ui_table, cvss_get(m, "UI"));
    let base = if impact <= 0.0 {
        0.0
    } else if scope == "U" {
        cvss3_roundup((impact + exploitability).min(10.0), version)
    } else {
        cvss3_roundup((1.08 * (impact + exploitability)).min(10.0), version)
    };
    let e = cvss_table(
        &[
            ("X", 1.0),
            ("H", 1.0),
            ("F", 0.97),
            ("P", 0.94),
            ("U", 0.91),
        ],
        cvss_get_or(m, "E", "X"),
    );
    let rl = cvss_table(
        &[
            ("X", 1.0),
            ("O", 0.95),
            ("T", 0.96),
            ("W", 0.97),
            ("U", 1.0),
        ],
        cvss_get_or(m, "RL", "X"),
    );
    let rc = cvss_table(
        &[("X", 1.0), ("U", 0.92), ("R", 0.96), ("C", 1.0)],
        cvss_get_or(m, "RC", "X"),
    );
    let temporal = cvss3_roundup(base * e * rl * rc, version);
    let temporal_present = ["E", "RL", "RC"]
        .iter()
        .any(|n| cvss_get_or(m, n, "X") != "X");
    let environmental_names = [
        "CR", "IR", "AR", "MAV", "MAC", "MPR", "MUI", "MS", "MC", "MI", "MA",
    ];
    let environmental_present = environmental_names
        .iter()
        .any(|n| cvss_get_or(m, n, "X") != "X");
    if !environmental_present {
        return if temporal_present { temporal } else { base };
    }
    let req_table: &[(&str, f64)] = &[("X", 1.0), ("L", 0.5), ("M", 1.0), ("H", 1.5)];
    let mc = cvss_table(cia_table, &modified("C"));
    let mi = cvss_table(cia_table, &modified("I"));
    let ma = cvss_table(cia_table, &modified("A"));
    let miss = (1.0
        - (1.0 - mc * cvss_table(req_table, cvss_get_or(m, "CR", "X")))
            * (1.0 - mi * cvss_table(req_table, cvss_get_or(m, "IR", "X")))
            * (1.0 - ma * cvss_table(req_table, cvss_get_or(m, "AR", "X"))))
    .min(0.915);
    let mod_coefficient = if modified_scope == "U" { 6.42 } else { 7.52 };
    let modified_impact = if modified_scope == "U" {
        mod_coefficient * miss
    } else if version == "3.1" {
        mod_coefficient * (miss - 0.029) - 3.25 * (miss * 0.9731 - 0.02).powi(13)
    } else {
        mod_coefficient * (miss - 0.029) - 3.25 * (miss - 0.02).powi(15)
    };
    if modified_impact <= 0.0 {
        return 0.0;
    }
    let modified_exploitability = 8.22
        * cvss_table(av_table, &modified("AV"))
        * cvss_table(ac_table, &modified("AC"))
        * cvss_table(pr_table(&modified_scope), &modified("PR"))
        * cvss_table(ui_table, &modified("UI"));
    let inner = if modified_scope == "U" {
        cvss3_roundup(
            (modified_impact + modified_exploitability).min(10.0),
            version,
        )
    } else {
        cvss3_roundup(
            (1.08 * (modified_impact + modified_exploitability)).min(10.0),
            version,
        )
    };
    cvss3_roundup(inner * e * rl * rc, version)
}

fn gcd128(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.abs()
}

#[derive(Clone, Copy)]
struct Rat {
    num: i128,
    den: i128,
}

impl Rat {
    fn new(num: i128, den: i128) -> Rat {
        let g = gcd128(num, den);
        let (mut n, mut d) = (num / g, den / g);
        if d < 0 {
            n = -n;
            d = -d;
        }
        Rat { num: n, den: d }
    }
    fn from_tenths_str(s: &str) -> Rat {
        match s.split_once('.') {
            Some((a, b)) => {
                let whole: i128 = if a.is_empty() {
                    0
                } else {
                    a.parse().unwrap_or(0)
                };
                let frac: i128 = b.parse().unwrap_or(0);
                let scale = 10i128.pow(b.len() as u32);
                Rat::new(whole * scale + frac, scale)
            }
            None => Rat::new(s.parse().unwrap_or(0), 1),
        }
    }
    fn add(self, o: Rat) -> Rat {
        Rat::new(self.num * o.den + o.num * self.den, self.den * o.den)
    }
    fn sub(self, o: Rat) -> Rat {
        self.add(Rat {
            num: -o.num,
            den: o.den,
        })
    }
    fn mul_rat(self, o: Rat) -> Rat {
        Rat::new(self.num * o.num, self.den * o.den)
    }
    fn div_int(self, d: i128) -> Rat {
        Rat::new(self.num, self.den * d)
    }
    fn cmp_rat(self, o: Rat) -> std::cmp::Ordering {
        (self.num * o.den).cmp(&(o.num * self.den))
    }
}

const CVSS40_LOOKUP: &[(&str, &str)] = &[
    ("000000", "10"),
    ("000001", "9.9"),
    ("000010", "9.8"),
    ("000011", "9.5"),
    ("000020", "9.5"),
    ("000021", "9.2"),
    ("000100", "10"),
    ("000101", "9.6"),
    ("000110", "9.3"),
    ("000111", "8.7"),
    ("000120", "9.1"),
    ("000121", "8.1"),
    ("000200", "9.3"),
    ("000201", "9"),
    ("000210", "8.9"),
    ("000211", "8"),
    ("000220", "8.1"),
    ("000221", "6.8"),
    ("001000", "9.8"),
    ("001001", "9.5"),
    ("001010", "9.5"),
    ("001011", "9.2"),
    ("001020", "9"),
    ("001021", "8.4"),
    ("001100", "9.3"),
    ("001101", "9.2"),
    ("001110", "8.9"),
    ("001111", "8.1"),
    ("001120", "8.1"),
    ("001121", "6.5"),
    ("001200", "8.8"),
    ("001201", "8"),
    ("001210", "7.8"),
    ("001211", "7"),
    ("001220", "6.9"),
    ("001221", "4.8"),
    ("002001", "9.2"),
    ("002011", "8.2"),
    ("002021", "7.2"),
    ("002101", "7.9"),
    ("002111", "6.9"),
    ("002121", "5"),
    ("002201", "6.9"),
    ("002211", "5.5"),
    ("002221", "2.7"),
    ("010000", "9.9"),
    ("010001", "9.7"),
    ("010010", "9.5"),
    ("010011", "9.2"),
    ("010020", "9.2"),
    ("010021", "8.5"),
    ("010100", "9.5"),
    ("010101", "9.1"),
    ("010110", "9"),
    ("010111", "8.3"),
    ("010120", "8.4"),
    ("010121", "7.1"),
    ("010200", "9.2"),
    ("010201", "8.1"),
    ("010210", "8.2"),
    ("010211", "7.1"),
    ("010220", "7.2"),
    ("010221", "5.3"),
    ("011000", "9.5"),
    ("011001", "9.3"),
    ("011010", "9.2"),
    ("011011", "8.5"),
    ("011020", "8.5"),
    ("011021", "7.3"),
    ("011100", "9.2"),
    ("011101", "8.2"),
    ("011110", "8"),
    ("011111", "7.2"),
    ("011120", "7"),
    ("011121", "5.9"),
    ("011200", "8.4"),
    ("011201", "7"),
    ("011210", "7.1"),
    ("011211", "5.2"),
    ("011220", "5"),
    ("011221", "3"),
    ("012001", "8.6"),
    ("012011", "7.5"),
    ("012021", "5.2"),
    ("012101", "7.1"),
    ("012111", "5.2"),
    ("012121", "2.9"),
    ("012201", "6.3"),
    ("012211", "2.9"),
    ("012221", "1.7"),
    ("100000", "9.8"),
    ("100001", "9.5"),
    ("100010", "9.4"),
    ("100011", "8.7"),
    ("100020", "9.1"),
    ("100021", "8.1"),
    ("100100", "9.4"),
    ("100101", "8.9"),
    ("100110", "8.6"),
    ("100111", "7.4"),
    ("100120", "7.7"),
    ("100121", "6.4"),
    ("100200", "8.7"),
    ("100201", "7.5"),
    ("100210", "7.4"),
    ("100211", "6.3"),
    ("100220", "6.3"),
    ("100221", "4.9"),
    ("101000", "9.4"),
    ("101001", "8.9"),
    ("101010", "8.8"),
    ("101011", "7.7"),
    ("101020", "7.6"),
    ("101021", "6.7"),
    ("101100", "8.6"),
    ("101101", "7.6"),
    ("101110", "7.4"),
    ("101111", "5.8"),
    ("101120", "5.9"),
    ("101121", "5"),
    ("101200", "7.2"),
    ("101201", "5.7"),
    ("101210", "5.7"),
    ("101211", "5.2"),
    ("101220", "5.2"),
    ("101221", "2.5"),
    ("102001", "8.3"),
    ("102011", "7"),
    ("102021", "5.4"),
    ("102101", "6.5"),
    ("102111", "5.8"),
    ("102121", "2.6"),
    ("102201", "5.3"),
    ("102211", "2.1"),
    ("102221", "1.3"),
    ("110000", "9.5"),
    ("110001", "9"),
    ("110010", "8.8"),
    ("110011", "7.6"),
    ("110020", "7.6"),
    ("110021", "7"),
    ("110100", "9"),
    ("110101", "7.7"),
    ("110110", "7.5"),
    ("110111", "6.2"),
    ("110120", "6.1"),
    ("110121", "5.3"),
    ("110200", "7.7"),
    ("110201", "6.6"),
    ("110210", "6.8"),
    ("110211", "5.9"),
    ("110220", "5.2"),
    ("110221", "3"),
    ("111000", "8.9"),
    ("111001", "7.8"),
    ("111010", "7.6"),
    ("111011", "6.7"),
    ("111020", "6.2"),
    ("111021", "5.8"),
    ("111100", "7.4"),
    ("111101", "5.9"),
    ("111110", "5.7"),
    ("111111", "5.7"),
    ("111120", "4.7"),
    ("111121", "2.3"),
    ("111200", "6.1"),
    ("111201", "5.2"),
    ("111210", "5.7"),
    ("111211", "2.9"),
    ("111220", "2.4"),
    ("111221", "1.6"),
    ("112001", "7.1"),
    ("112011", "5.9"),
    ("112021", "3"),
    ("112101", "5.8"),
    ("112111", "2.6"),
    ("112121", "1.5"),
    ("112201", "2.3"),
    ("112211", "1.3"),
    ("112221", "0.6"),
    ("200000", "9.3"),
    ("200001", "8.7"),
    ("200010", "8.6"),
    ("200011", "7.2"),
    ("200020", "7.5"),
    ("200021", "5.8"),
    ("200100", "8.6"),
    ("200101", "7.4"),
    ("200110", "7.4"),
    ("200111", "6.1"),
    ("200120", "5.6"),
    ("200121", "3.4"),
    ("200200", "7"),
    ("200201", "5.4"),
    ("200210", "5.2"),
    ("200211", "4"),
    ("200220", "4"),
    ("200221", "2.2"),
    ("201000", "8.5"),
    ("201001", "7.5"),
    ("201010", "7.4"),
    ("201011", "5.5"),
    ("201020", "6.2"),
    ("201021", "5.1"),
    ("201100", "7.2"),
    ("201101", "5.7"),
    ("201110", "5.5"),
    ("201111", "4.1"),
    ("201120", "4.6"),
    ("201121", "1.9"),
    ("201200", "5.3"),
    ("201201", "3.6"),
    ("201210", "3.4"),
    ("201211", "1.9"),
    ("201220", "1.9"),
    ("201221", "0.8"),
    ("202001", "6.4"),
    ("202011", "5.1"),
    ("202021", "2"),
    ("202101", "4.7"),
    ("202111", "2.1"),
    ("202121", "1.1"),
    ("202201", "2.4"),
    ("202211", "0.9"),
    ("202221", "0.4"),
    ("210000", "8.8"),
    ("210001", "7.5"),
    ("210010", "7.3"),
    ("210011", "5.3"),
    ("210020", "6"),
    ("210021", "5"),
    ("210100", "7.3"),
    ("210101", "5.5"),
    ("210110", "5.9"),
    ("210111", "4"),
    ("210120", "4.1"),
    ("210121", "2"),
    ("210200", "5.4"),
    ("210201", "4.3"),
    ("210210", "4.5"),
    ("210211", "2.2"),
    ("210220", "2"),
    ("210221", "1.1"),
    ("211000", "7.5"),
    ("211001", "5.5"),
    ("211010", "5.8"),
    ("211011", "4.5"),
    ("211020", "4"),
    ("211021", "2.1"),
    ("211100", "6.1"),
    ("211101", "5.1"),
    ("211110", "4.8"),
    ("211111", "1.8"),
    ("211120", "2"),
    ("211121", "0.9"),
    ("211200", "4.6"),
    ("211201", "1.8"),
    ("211210", "1.7"),
    ("211211", "0.7"),
    ("211220", "0.8"),
    ("211221", "0.2"),
    ("212001", "5.3"),
    ("212011", "2.4"),
    ("212021", "1.4"),
    ("212101", "2.4"),
    ("212111", "1.2"),
    ("212121", "0.5"),
    ("212201", "1"),
    ("212211", "0.3"),
    ("212221", "0.1"),
];

fn cvss40_level(name: &str, value: &str) -> i32 {
    let table: &[(&str, i32)] = match name {
        "AV" => &[("N", 0), ("A", 1), ("L", 2), ("P", 3)],
        "PR" => &[("N", 0), ("L", 1), ("H", 2)],
        "UI" => &[("N", 0), ("P", 1), ("A", 2)],
        "AC" => &[("L", 0), ("H", 1)],
        "AT" => &[("N", 0), ("P", 1)],
        "SI" | "SA" => &[("S", 0), ("H", 1), ("L", 2), ("N", 3)],
        "CR" | "IR" | "AR" => &[("H", 0), ("M", 1), ("L", 2)],
        _ => &[("H", 0), ("L", 1), ("N", 2)],
    };
    table
        .iter()
        .find(|(k, _)| *k == value)
        .map(|(_, v)| *v)
        .unwrap_or(0)
}

fn cvss40_depth(group: &str, eqs: &[i32; 6]) -> i32 {
    match group {
        "eq1" => [1, 4, 5][eqs[0] as usize],
        "eq2" => [1, 2][eqs[1] as usize],
        "eq4" => [6, 5, 4][eqs[3] as usize],
        _ => match (eqs[2], eqs[5]) {
            (0, 0) => 7,
            (0, 1) => 6,
            (1, 0) | (1, 1) => 8,
            _ => 10,
        },
    }
}

type MaxVec = &'static [(&'static str, &'static str)];

fn cvss40_maxes(group: &str, eqs: &[i32; 6]) -> &'static [MaxVec] {
    match group {
        "eq1" => match eqs[0] {
            0 => &[&[("AV", "N"), ("PR", "N"), ("UI", "N")]],
            1 => &[
                &[("AV", "A"), ("PR", "N"), ("UI", "N")],
                &[("AV", "N"), ("PR", "L"), ("UI", "N")],
                &[("AV", "N"), ("PR", "N"), ("UI", "P")],
            ],
            _ => &[
                &[("AV", "P"), ("PR", "N"), ("UI", "N")],
                &[("AV", "A"), ("PR", "L"), ("UI", "P")],
            ],
        },
        "eq2" => match eqs[1] {
            0 => &[&[("AC", "L"), ("AT", "N")]],
            _ => &[&[("AC", "H"), ("AT", "N")], &[("AC", "L"), ("AT", "P")]],
        },
        "eq4" => match eqs[3] {
            0 => &[&[("SC", "H"), ("SI", "S"), ("SA", "S")]],
            1 => &[&[("SC", "H"), ("SI", "H"), ("SA", "H")]],
            _ => &[&[("SC", "L"), ("SI", "L"), ("SA", "L")]],
        },
        _ => match (eqs[2], eqs[5]) {
            (0, 0) => &[&[
                ("VC", "H"),
                ("VI", "H"),
                ("VA", "H"),
                ("CR", "H"),
                ("IR", "H"),
                ("AR", "H"),
            ]],
            (0, 1) => &[
                &[
                    ("VC", "H"),
                    ("VI", "H"),
                    ("VA", "L"),
                    ("CR", "M"),
                    ("IR", "M"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "H"),
                    ("VA", "H"),
                    ("CR", "M"),
                    ("IR", "M"),
                    ("AR", "M"),
                ],
            ],
            (1, 0) => &[
                &[
                    ("VC", "L"),
                    ("VI", "H"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "H"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "L"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "H"),
                    ("AR", "H"),
                ],
            ],
            (1, 1) => &[
                &[
                    ("VC", "L"),
                    ("VI", "H"),
                    ("VA", "L"),
                    ("CR", "H"),
                    ("IR", "M"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "L"),
                    ("VI", "H"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "M"),
                    ("AR", "M"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "L"),
                    ("VA", "H"),
                    ("CR", "M"),
                    ("IR", "H"),
                    ("AR", "M"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "L"),
                    ("VA", "L"),
                    ("CR", "M"),
                    ("IR", "H"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "L"),
                    ("VI", "L"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "H"),
                    ("AR", "M"),
                ],
            ],
            _ => &[&[
                ("VC", "L"),
                ("VI", "L"),
                ("VA", "L"),
                ("CR", "H"),
                ("IR", "H"),
                ("AR", "H"),
            ]],
        },
    }
}

fn cvss40_tenths(m: &BTreeMap<String, String>) -> Option<i64> {
    fn effective(m: &BTreeMap<String, String>, name: &str) -> String {
        if name == "E" {
            let v = cvss_get_or(m, "E", "X");
            return if v == "X" {
                "A".to_string()
            } else {
                v.to_string()
            };
        }
        if ["CR", "IR", "AR"].contains(&name) {
            let v = cvss_get_or(m, name, "X");
            return if v == "X" {
                "H".to_string()
            } else {
                v.to_string()
            };
        }
        let mod_value = cvss_get_or(m, &format!("M{name}"), "X");
        if mod_value != "X" {
            return mod_value.to_string();
        }
        cvss_get(m, name).to_string()
    }
    if ["VC", "VI", "VA", "SC", "SI", "SA"]
        .iter()
        .all(|n| effective(m, n) == "N")
    {
        return Some(0);
    }
    let av = effective(m, "AV");
    let pr = effective(m, "PR");
    let ui = effective(m, "UI");
    let eq1 = if av == "N" && pr == "N" && ui == "N" {
        0
    } else if (av == "N" || pr == "N" || ui == "N") && av != "P" {
        1
    } else {
        2
    };
    let eq2 = if effective(m, "AC") == "L" && effective(m, "AT") == "N" {
        0
    } else {
        1
    };
    let eq3 = if effective(m, "VC") == "H" && effective(m, "VI") == "H" {
        0
    } else if ["VC", "VI", "VA"].iter().any(|n| effective(m, n) == "H") {
        1
    } else {
        2
    };
    let eq4 = if cvss_get_or(m, "MSI", "X") == "S" || cvss_get_or(m, "MSA", "X") == "S" {
        0
    } else if ["SC", "SI", "SA"].iter().any(|n| effective(m, n) == "H") {
        1
    } else {
        2
    };
    let eq5 = match effective(m, "E").as_str() {
        "A" => 0,
        "P" => 1,
        _ => 2,
    };
    let eq6 = if (effective(m, "CR") == "H" && effective(m, "VC") == "H")
        || (effective(m, "IR") == "H" && effective(m, "VI") == "H")
        || (effective(m, "AR") == "H" && effective(m, "VA") == "H")
    {
        0
    } else {
        1
    };
    let eqs: [i32; 6] = [eq1, eq2, eq3, eq4, eq5, eq6];
    let lookup = |e: [i32; 6]| -> Option<Rat> {
        let key: String = e.iter().map(|v| v.to_string()).collect();
        CVSS40_LOOKUP
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| Rat::from_tenths_str(v))
    };
    let value = lookup(eqs)?;
    let lower = |delta: [i32; 6]| -> Option<Rat> {
        let mut e = eqs;
        for i in 0..6 {
            e[i] += delta[i];
        }
        lookup(e)
    };
    let mut lowers: Vec<(&str, Option<Rat>)> = vec![
        ("eq1", lower([1, 0, 0, 0, 0, 0])),
        ("eq2", lower([0, 1, 0, 0, 0, 0])),
        ("eq4", lower([0, 0, 0, 1, 0, 0])),
        ("eq5", lower([0, 0, 0, 0, 1, 0])),
    ];
    let eq3eq6_lower = match (eq3, eq6) {
        (0, 0) => {
            use std::cmp::Ordering;
            match (lower([0, 0, 0, 0, 0, 1]), lower([0, 0, 1, 0, 0, 0])) {
                (Some(a), Some(b)) => Some(if a.cmp_rat(b) == Ordering::Greater {
                    a
                } else {
                    b
                }),
                (Some(a), None) => Some(a),
                (None, b) => b,
            }
        }
        (0, 1) | (1, 1) => lower([0, 0, 1, 0, 0, 0]),
        (1, 0) => lower([0, 0, 0, 0, 0, 1]),
        _ => lower([0, 0, 1, 0, 0, 1]),
    };
    lowers.push(("eq3eq6", eq3eq6_lower));
    let groups: [(&str, &[&str]); 5] = [
        ("eq1", &["AV", "PR", "UI"]),
        ("eq2", &["AC", "AT"]),
        ("eq3eq6", &["VC", "VI", "VA", "CR", "IR", "AR"]),
        ("eq4", &["SC", "SI", "SA"]),
        ("eq5", &[]),
    ];
    let level_names = [
        "AV", "PR", "UI", "AC", "AT", "VC", "VI", "VA", "SC", "SI", "SA", "CR", "IR", "AR",
    ];
    let mut distances: Option<BTreeMap<&str, i32>> = None;
    'outer: for part1 in cvss40_maxes("eq1", &eqs) {
        for part2 in cvss40_maxes("eq2", &eqs) {
            for part3 in cvss40_maxes("eq3eq6", &eqs) {
                for part4 in cvss40_maxes("eq4", &eqs) {
                    let mut maximum: BTreeMap<&str, &str> = BTreeMap::new();
                    for part in [part1, part2, part3, part4] {
                        for (k, v) in part.iter() {
                            maximum.insert(k, v);
                        }
                    }
                    let mut per_metric: BTreeMap<&str, i32> = BTreeMap::new();
                    let mut ok = true;
                    for name in level_names {
                        let d = cvss40_level(name, &effective(m, name))
                            - cvss40_level(name, maximum[name]);
                        if d < 0 {
                            ok = false;
                            break;
                        }
                        per_metric.insert(name, d);
                    }
                    if !ok {
                        continue;
                    }
                    let mut dist: BTreeMap<&str, i32> = BTreeMap::new();
                    for (group, names) in groups {
                        dist.insert(group, names.iter().map(|n| per_metric[n]).sum());
                    }
                    distances = Some(dist);
                    break 'outer;
                }
            }
        }
    }
    let distances = distances?;
    let mut terms: Vec<Rat> = Vec::new();
    for (group, lower_score) in &lowers {
        let lower_score = match lower_score {
            Some(s) => *s,
            None => continue,
        };
        if *group == "eq5" {
            terms.push(Rat::new(0, 1));
        } else {
            let diff = value.sub(lower_score);
            let frac = Rat::new(distances[*group] as i128, cvss40_depth(group, &eqs) as i128);
            terms.push(diff.mul_rat(frac));
        }
    }
    let mut mean = Rat::new(0, 1);
    if !terms.is_empty() {
        let n_terms = terms.len() as i128;
        let mut sum = Rat::new(0, 1);
        for t in terms {
            sum = sum.add(t);
        }
        mean = sum.div_int(n_terms);
    }
    let mut score = value.sub(mean);
    if score.cmp_rat(Rat::new(0, 1)) == std::cmp::Ordering::Less {
        score = Rat::new(0, 1);
    }
    if score.cmp_rat(Rat::new(10, 1)) == std::cmp::Ordering::Greater {
        score = Rat::new(10, 1);
    }
    Some(((score.num * 20 + score.den) / (2 * score.den)) as i64)
}

// Score a CVSS vector to tenths; None for unsupported version/shape.
fn score_cvss(text: &str, expected_version: Option<&str>) -> Option<i64> {
    let (version, values) = parse_cvss_vector(text, expected_version)?;
    match version.as_str() {
        "3.0" | "3.1" => Some((cvss3_score(&values, &version) * 10.0).round() as i64),
        "4.0" => cvss40_tenths(&values),
        _ => None,
    }
}

fn extract_cvss_score(raw: &str) -> Option<i64> {
    let lower = raw.to_lowercase();
    let start = lower.find("cvss:")?;
    let token = raw[start..]
        .split_whitespace()
        .next()?
        .trim_end_matches([',', ';', ')', ']', '.']);
    score_cvss(token, None)
}

fn score_of(obj: &serde_json::Map<String, Value>) -> Option<f64> {
    match obj.get("score") {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn severity_str_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(Value::String(s)) = obj.get(*k) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn cvss_label(version: Option<&str>, vector: Option<&str>) -> String {
    match (version, vector) {
        (Some(ver), Some(vec)) => {
            if vec.to_ascii_lowercase().starts_with("cvss:") {
                vec.to_string()
            } else {
                format!("CVSS {ver} {vec}")
            }
        }
        (None, Some(vec)) => vec.to_string(),
        (Some(ver), None) => ver.to_string(),
        (None, None) => "unknown".to_string(),
    }
}

fn cvss_normalized(version: Option<&str>, vector: Option<&str>, bucket: &str) -> Value {
    let mut out = json!({ "label": bucket, "bucket": bucket });
    if let Some(vec) = vector {
        if let Some(tenths) = score_cvss(vec, version) {
            out["score"] = json!(tenths as f64 / 10.0);
        }
    }
    out["vector"] = json!(cvss_label(version, vector));
    out
}

fn normalize_severity(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "label": "unknown", "bucket": "unknown" }),
        Value::Bool(b) => json!({ "label": b.to_string(), "bucket": "unknown" }),
        Value::Number(n) => json!({
            "label": n.to_string(),
            "bucket": n.as_f64().map(bucket_for_score).unwrap_or("unknown"),
        }),
        Value::String(s) => {
            let label = s.trim();
            if label.is_empty() {
                json!({ "label": "unknown", "bucket": "unknown" })
            } else if let Some(n) = parse_finite_number(label) {
                json!({ "label": label, "bucket": bucket_for_score(n) })
            } else {
                json!({ "label": label, "bucket": bucket_for_string(label) })
            }
        }
        Value::Object(obj) => {
            // Typed CVSS objects score their vector (mirrors zb view_typed).
            // All other objects use one precedence chain for label and
            // bucket alike: score > level > label > value > severity >
            // type. Vendor-typed objects land in the chain at label,
            // matching zb deriving vendor level from its label.
            let typed = severity_str_field(obj, &["type"]);
            if typed
                .as_deref()
                .map(|t| t.eq_ignore_ascii_case("cvss"))
                .unwrap_or(false)
            {
                let version = severity_str_field(obj, &["version"]);
                let vector = severity_str_field(obj, &["vector"]);
                if version.is_some() || vector.is_some() {
                    let bucket = match (&version, &vector) {
                        (Some(ver), Some(vec)) => score_cvss(vec, Some(ver))
                            .map(bucket_for_tenths)
                            .unwrap_or("unknown"),
                        _ => "unknown",
                    };
                    return cvss_normalized(version.as_deref(), vector.as_deref(), bucket);
                }
            }
            if let Some(sc) = score_of(obj) {
                return json!({ "label": sc.to_string(), "bucket": bucket_for_score(sc) });
            }
            for key in ["level", "label", "value", "severity", "type"] {
                if let Some(s) = severity_str_field(obj, &[key]) {
                    if let Some(n) = parse_finite_number(&s) {
                        return json!({ "label": s, "bucket": bucket_for_score(n) });
                    }
                    return json!({ "label": s, "bucket": bucket_for_string(&s) });
                }
            }
            if let Some(vec) = severity_str_field(obj, &["vector"]) {
                let version = severity_str_field(obj, &["version"]);
                return cvss_normalized(version.as_deref(), Some(&vec), "unknown");
            }
            json!({ "label": "unknown", "bucket": "unknown" })
        }
        Value::Array(_) => {
            let text = v.to_string();
            let label: String = text.chars().take(80).collect();
            json!({ "label": label, "bucket": "unknown" })
        }
    }
}

// Record-level normalization: a present non-null severity wins; otherwise
// the legacy severity_type/cvss_vector pair, then stored severity_raw
// (mirrors zb view precedence, plus the raw fallback).
fn normalize_record_severity(record: &Value) -> Value {
    if let Some(sev) = record.get("severity") {
        if !sev.is_null() {
            return normalize_severity(sev);
        }
    }
    let record_str = |key: &str| -> Option<String> {
        record
            .get(key)
            .and_then(|x| x.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    if let Some(kind) = record.get("severity_type").and_then(|x| x.as_str()) {
        if let Some(version) = kind.strip_prefix("cvss-") {
            if let Some(vec) = record_str("cvss_vector") {
                let bucket = score_cvss(&vec, Some(version))
                    .map(bucket_for_tenths)
                    .unwrap_or("unknown");
                return cvss_normalized(Some(version), Some(&vec), bucket);
            }
        }
    }
    if let Some(raw) = record_str("severity_raw") {
        if let Some(tenths) = extract_cvss_score(&raw) {
            return json!({ "label": raw, "bucket": bucket_for_tenths(tenths) });
        }
        return normalize_severity(&Value::String(raw));
    }
    json!({ "label": "unknown", "bucket": "unknown" })
}

// Valid severity filter -> canonical bucket. Accepts bucket names,
// aliases and phrases containing an alias token ("High severity"), and
// numeric strings in 0..10 (banded like scores). Anything else: None.
fn severity_filter_bucket(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(n) = parse_finite_number(t) {
        return (0.0..=10.0)
            .contains(&n)
            .then(|| bucket_for_score(n).to_string());
    }
    bucket_for_string_opt(t).map(|b| b.to_string())
}

fn clamp_limit(limit: Option<i64>) -> i64 {
    limit.unwrap_or(500).clamp(1, 5000)
}

fn trimmed_filter(value: &Option<String>) -> Option<String> {
    value
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\\' || c == '%' || c == '_' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// Mirrors zb program_ref_matches: a filter containing '/' matches the
// stored ref exactly; otherwise it matches the ref's trailing segment.
fn program_clause(filter: &str, clauses: &mut Vec<String>, params: &mut Vec<String>) {
    if filter.contains('/') {
        clauses.push("json_extract(data, '$.program') = ?".into());
        params.push(filter.to_string());
    } else {
        clauses.push("(json_extract(data, '$.program') = ? OR json_extract(data, '$.program') LIKE '%/' || ? ESCAPE '\\')".into());
        params.push(filter.to_string());
        params.push(escape_like(filter));
    }
}

const REQUIRED_TABLES: [&str; 6] = [
    "findings",
    "programs",
    "hunts",
    "events",
    "ledger",
    "platforms",
];

fn required_tables_present(conn: &Connection) -> bool {
    let Ok(mut stmt) = conn.prepare(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('findings', 'programs', 'hunts', 'events', 'ledger', 'platforms')",
    ) else {
        return false;
    };
    stmt.query_row([], |r| r.get::<_, i64>(0))
        .map(|n| n == REQUIRED_TABLES.len() as i64)
        .unwrap_or(false)
}

fn probe_store(path: &str) -> bool {
    match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => required_tables_present(&conn),
        Err(_) => false,
    }
}

// ---- handlers ----

pub fn version_info() -> Value {
    json!({
        "api_version": zb_core::API_VERSION,
        "protocol_version": zb_core::PROTOCOL_VERSION,
        "min_protocol": zb_core::MIN_SUPPORTED_PROTOCOL,
        "max_protocol": zb_core::MAX_SUPPORTED_PROTOCOL,
    })
}

pub fn health(st: &WebState) -> httpd::Response {
    let ok = probe_store(&st.db_path);
    // Public endpoint: liveness only, never the store path.
    let mut body = json!({
        "ok": ok,
        "store_mode": st.store_mode,
        "api_version": zb_core::API_VERSION,
        "protocol_version": zb_core::PROTOCOL_VERSION,
        "min_protocol": zb_core::MIN_SUPPORTED_PROTOCOL,
        "max_protocol": zb_core::MAX_SUPPORTED_PROTOCOL,
    });
    if st.store_mode == "snapshot" {
        let mtime = std::fs::metadata(&st.db_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        body["snapshot_mtime"] = match mtime {
            Some(secs) => json!(secs),
            None => Value::Null,
        };
    }
    ok_json(if ok { 200 } else { 503 }, body)
}
fn stats(st: &WebState) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let mut out = serde_json::Map::new();
    for t in [
        "findings",
        "programs",
        "hunts",
        "events",
        "ledger",
        "platforms",
    ] {
        let n: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .map_err(db_err)?;
        out.insert(t.to_string(), json!(n));
    }
    Ok(ok_json(200, Value::Object(out)))
}

fn list_programs(st: &WebState, query: &QueryMap) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let state_filters = query.get_all("state");
    for v in &state_filters {
        if !zb_core::store::PROGRAM_STATES.contains(&v.as_str()) {
            return Err(api_err(400, "invalid state filter"));
        }
    }
    let platform_filter = q_trimmed(query, "platform");
    let tag_filter = q_trimmed(query, "tag");
    let search_filter = q_trimmed(query, "q");
    let bounties_filter = q_trimmed(query, "bounties").map(|v| v.to_ascii_lowercase());
    let (sort_col, sort_desc) = parse_sort(
        query,
        &["name", "platform", "handle", "state", "scope_count"],
        ("platform", false),
    )?;
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    if !state_filters.is_empty() {
        clauses.push(in_clause(
            "json_extract(data, '$.state')",
            &state_filters,
            &mut params,
        ));
    }
    if let Some(v) = &platform_filter {
        clauses.push("platform = ?".into());
        params.push(v.clone());
    }
    match bounties_filter.as_deref() {
        Some("true") => clauses.push("(CASE WHEN json_valid(data) THEN json_type(data, '$.offers_bounties') = 'true' ELSE 0 END)".into()),
        Some("false") => clauses.push("(CASE WHEN json_valid(data) THEN json_type(data, '$.offers_bounties') = 'false' ELSE 0 END)".into()),
        _ => {}
    }
    if let Some(v) = &tag_filter {
        clauses.push("(CASE WHEN json_valid(data) THEN json_type(data, '$.tags') = 'array' AND EXISTS (SELECT 1 FROM json_each(data, '$.tags') WHERE value = ?) ELSE 0 END)".into());
        params.push(v.clone());
    }
    if let Some(v) = &search_filter {
        let pattern = format!("%{}%", escape_like(&v.to_lowercase()));
        clauses.push("(lower(COALESCE(CAST(json_extract(data, '$.name') AS TEXT), handle)) LIKE ? ESCAPE '\\' OR lower(handle) LIKE ? ESCAPE '\\')".into());
        params.push(pattern.clone());
        params.push(pattern);
    }
    let where_sql = if clauses.is_empty() {
        "1=1".to_string()
    } else {
        clauses.join(" AND ")
    };
    let paginated = query.contains_key("limit");
    let limit = clamp_limit(q_i64(query, "limit")?);
    let offset = q_i64(query, "offset")?.unwrap_or(0).max(0);
    let limit_sql = if paginated {
        format!(" LIMIT {limit} OFFSET {offset}")
    } else {
        String::new()
    };
    // Whitelisted sort names map to fixed SQL expressions; user input never
    // reaches the ORDER BY text. platform,handle breaks ties deterministically.
    let dir_sql = if sort_desc { "DESC" } else { "ASC" };
    let sort_expr = match sort_col {
        "name" => "lower(COALESCE(CAST(json_extract(data, '$.name') AS TEXT), handle))".to_string(),
        "platform" => "platform".to_string(),
        "handle" => "handle".to_string(),
        "state" => "COALESCE(CAST(json_extract(data, '$.state') AS TEXT), '')".to_string(),
        _ => "COALESCE(CASE WHEN NOT json_valid(data) THEN NULL WHEN json_type(data, '$.scope') = 'array' THEN json_array_length(json_extract(data, '$.scope')) ELSE NULL END, -1)".to_string(),
    };
    let order_sql = match (sort_col, sort_desc) {
        ("platform", false) => "platform, handle".to_string(),
        ("handle", false) => "handle, platform".to_string(),
        _ => format!("{sort_expr} {dir_sql}, platform, handle"),
    };
    let sql = format!(
        "SELECT platform, handle, \
              CASE WHEN json_valid(data) THEN COALESCE(CAST(json_extract(data, '$.name') AS TEXT), handle) ELSE handle END, \
              CASE WHEN json_valid(data) THEN CAST(json_extract(data, '$.state') AS TEXT) ELSE NULL END, \
              CASE WHEN NOT json_valid(data) THEN NULL WHEN json_type(data, '$.offers_bounties') = 'true' THEN json('true') WHEN json_type(data, '$.offers_bounties') = 'false' THEN json('false') WHEN json_type(data, '$.offers_bounties') IS NULL THEN NULL ELSE json_quote(json_extract(data, '$.offers_bounties')) END, \
              CASE WHEN NOT json_valid(data) THEN NULL WHEN json_type(data, '$.scope') = 'array' THEN json_array_length(json_extract(data, '$.scope')) ELSE NULL END \
             FROM programs WHERE {where_sql} ORDER BY {order_sql}{limit_sql}",
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Value>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        })
        .map_err(db_err)?;
    let mut items = Vec::new();
    for row in rows {
        let (platform, handle, name, state, offers_bounties, scope_count) = row.map_err(db_err)?;
        items.push(json!({
            "platform": platform,
            "handle": handle,
            "name": name,
            "state": state,
            "scope_count": scope_count,
            "offers_bounties": offers_bounties,
        }));
    }
    let count = items.len();
    let total = if paginated {
        let total_sql = format!("SELECT COUNT(*) FROM programs WHERE {where_sql}");
        let mut tstmt = conn.prepare(&total_sql).map_err(db_err)?;
        tstmt
            .query_row(rusqlite::params_from_iter(params.iter()), |r| r.get(0))
            .map_err(db_err)?
    } else {
        count as i64
    };
    Ok(ok_json(
        200,
        json!({ "count": count, "total": total, "programs": items }),
    ))
}

fn program_detail(st: &WebState, platform: &str, handle: &str) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let data: String = detail_query(
        conn.query_row(
            "SELECT data FROM programs WHERE platform = ?1 AND handle = ?2",
            params![platform, handle],
            |r| r.get(0),
        ),
        "program not found",
    )?;
    let mut v = parse_data(&data);
    if let Value::Object(ref mut m) = v {
        m.insert("platform".into(), json!(platform));
        m.insert("handle".into(), json!(handle));
    }
    Ok(ok_json(200, v))
}

fn project_finding(platform: &str, handle: &str, slug: &str, data: &str) -> Value {
    let v = parse_data(data);
    let raw = v.get("severity").cloned().unwrap_or(Value::Null);
    let stored_raw = v
        .get("severity_raw")
        .cloned()
        .unwrap_or_else(|| raw.clone());
    let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "platform": platform,
        "handle": handle,
        "slug": slug,
        "id": get("id"),
        "title": get("title"),
        "state": get("state"),
        "program": get("program"),
        "cwe": get("cwe"),
        "submitted": get("submitted"),
        "severity_raw": stored_raw,
        "severity_normalized": normalize_record_severity(&v),
    })
}

#[derive(Clone)]
struct FindingRow {
    platform: String,
    handle: String,
    slug: String,
    data: String,
    program: String,
}

impl FindingRow {
    fn new(platform: String, handle: String, slug: String, data: String) -> Self {
        let program = match parse_data(&data).get("program") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        FindingRow {
            platform,
            handle,
            slug,
            data,
            program,
        }
    }
}

// Bucket rank for severity sorting: critical highest, unknown lowest.
fn severity_rank(bucket: &str) -> i32 {
    match bucket {
        "critical" => 5,
        "high" => 4,
        "medium" => 3,
        "low" => 2,
        "info" => 1,
        _ => 0,
    }
}

fn severity_score(normalized: &Value) -> f64 {
    normalized
        .get("score")
        .and_then(Value::as_f64)
        .unwrap_or(-1.0)
}

fn finding_sort_text(row: &FindingRow, column: &str) -> String {
    match column {
        "program" => row.program.clone(),
        "slug" => row.slug.clone(),
        other => match parse_data(&row.data).get(other) {
            Some(Value::String(s)) => s.to_lowercase(),
            Some(value) => value.to_string(),
            None => String::new(),
        },
    }
}

fn list_findings(st: &WebState, query: &QueryMap) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let limit = clamp_limit(q_i64(query, "limit")?) as usize;
    let offset = q_i64(query, "offset")?.unwrap_or(0).max(0) as usize;
    let states = query.get_all("state");
    let mut clauses = vec!["1=1".to_string()];
    let mut param_list: Vec<String> = Vec::new();
    if !states.is_empty() {
        clauses.push(in_clause(
            "json_extract(data, '$.state')",
            &states,
            &mut param_list,
        ));
    }
    if let Some(v) = q_trimmed(query, "program") {
        program_clause(&v, &mut clauses, &mut param_list);
    }
    let where_sql = clauses.join(" AND ");
    let mut severity_buckets: Vec<String> = Vec::new();
    for raw in query.get_all("severity") {
        let bucket =
            severity_filter_bucket(&raw).ok_or_else(|| api_err(400, "invalid severity filter"))?;
        if !severity_buckets.contains(&bucket) {
            severity_buckets.push(bucket);
        }
    }
    let (sort_col, sort_desc) = parse_sort(
        query,
        &["program", "slug", "severity", "state", "title", "submitted"],
        ("program", false),
    )?;

    let fetch = |where_sql: &str,
                 order_sql: &str,
                 page: Option<(usize, usize)>|
     -> Result<Vec<FindingRow>, rusqlite::Error> {
        let limit_sql = page
            .map(|(l, o)| format!(" LIMIT {l} OFFSET {o}"))
            .unwrap_or_default();
        let sql = format!(
            "SELECT platform, handle, slug, data FROM findings WHERE {where_sql} ORDER BY {order_sql}{limit_sql}"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(param_list.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (p, h, s, d) = row?;
            out.push(FindingRow::new(p, h, s, d));
        }
        Ok(out)
    };
    let count = |where_sql: &str| -> Result<i64, rusqlite::Error> {
        let total_sql = format!("SELECT COUNT(*) FROM findings WHERE {where_sql}");
        let mut tstmt = conn.prepare(&total_sql)?;
        tstmt.query_row(rusqlite::params_from_iter(param_list.iter()), |r| r.get(0))
    };

    let items: Vec<Value>;
    let total: i64;
    let needs_severity_pass = !severity_buckets.is_empty() || sort_col == "severity";
    if !needs_severity_pass {
        // Whitelisted column -> fixed SQL expression; never user text.
        let order_sql = match (sort_col, sort_desc) {
            ("program", false) => "json_extract(data, '$.program'), slug".to_string(),
            ("slug", false) => "slug, json_extract(data, '$.program')".to_string(),
            _ => {
                let expr = match sort_col {
                    "program" => "json_extract(data, '$.program')",
                    "slug" => "slug",
                    "state" => "json_extract(data, '$.state')",
                    "title" => "lower(CAST(json_extract(data, '$.title') AS TEXT))",
                    _ => "COALESCE(CAST(json_extract(data, '$.submitted') AS TEXT), '')",
                };
                let dir = if sort_desc { "DESC" } else { "ASC" };
                format!("{expr} {dir}, json_extract(data, '$.program'), slug")
            }
        };
        let rows = fetch(&where_sql, &order_sql, Some((limit, offset))).map_err(db_err)?;
        total = count(&where_sql).map_err(db_err)?;
        items = rows
            .iter()
            .map(|row| project_finding(&row.platform, &row.handle, &row.slug, &row.data))
            .collect();
    } else {
        // Severity normalizes in Rust, so fetch candidates, filter, sort and
        // only then paginate. `unknown` also matches pure-null severity rows,
        // which the SQL candidate superset skips.
        let candidate_where = if severity_buckets.is_empty() {
            where_sql.clone()
        } else if severity_buckets.iter().any(|b| b == "unknown") {
            format!("{where_sql} AND ({SEVERITY_CANDIDATE_SQL} OR json_extract(data, '$.severity') IS NULL)")
        } else {
            format!("{where_sql} AND {SEVERITY_CANDIDATE_SQL}")
        };
        let all = fetch(&candidate_where, "1", None).map_err(db_err)?;
        let mut decorated: Vec<(FindingRow, String, f64)> = all
            .into_iter()
            .filter_map(|row| {
                let normalized = normalize_record_severity(&parse_data(&row.data));
                let bucket = normalized
                    .get("bucket")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                if !severity_buckets.is_empty() && !severity_buckets.contains(&bucket) {
                    return None;
                }
                let score = severity_score(&normalized);
                Some((row, bucket, score))
            })
            .collect();
        total = decorated.len() as i64;
        decorated.sort_by(|a, b| {
            let base = if sort_col == "severity" {
                let cmp = severity_rank(&a.1).cmp(&severity_rank(&b.1));
                let cmp = if sort_desc { cmp.reverse() } else { cmp };
                cmp.then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            } else {
                let cmp = finding_sort_text(&a.0, sort_col).cmp(&finding_sort_text(&b.0, sort_col));
                if sort_desc {
                    cmp.reverse()
                } else {
                    cmp
                }
            };
            base.then_with(|| a.0.program.cmp(&b.0.program))
                .then_with(|| a.0.slug.cmp(&b.0.slug))
        });
        items = decorated
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(row, _, _)| project_finding(&row.platform, &row.handle, &row.slug, &row.data))
            .collect();
    }
    Ok(ok_json(
        200,
        json!({ "count": items.len(), "total": total, "findings": items }),
    ))
}

// SQL prefilter superset for the severity filter: every row whose
// normalized bucket could match must be a candidate. Objects, numbers,
// bools and arrays can bucket from any shape, so they always qualify;
// text qualifies on an alias substring or a numeric-looking prefix
// (GLOB); null/missing severity qualifies when a legacy pair or a stored
// severity_raw could supply the bucket.
const SEVERITY_CANDIDATE_SQL: &str = "(json_type(data, '$.severity') IN ('object', 'number', 'true', 'false', 'array') OR (json_type(data, '$.severity') = 'text' AND (trim(json_extract(data, '$.severity')) = '' OR trim(json_extract(data, '$.severity')) GLOB '[0-9]*' OR trim(json_extract(data, '$.severity')) GLOB '-[0-9]*' OR trim(json_extract(data, '$.severity')) GLOB '+[0-9]*' OR trim(json_extract(data, '$.severity')) GLOB '.[0-9]*' OR lower(json_extract(data, '$.severity')) LIKE '%critical%' OR lower(json_extract(data, '$.severity')) LIKE '%crit%' OR lower(json_extract(data, '$.severity')) LIKE '%high%' OR lower(json_extract(data, '$.severity')) LIKE '%medium%' OR lower(json_extract(data, '$.severity')) LIKE '%moderate%' OR lower(json_extract(data, '$.severity')) LIKE '%low%' OR lower(json_extract(data, '$.severity')) LIKE '%informational%' OR lower(json_extract(data, '$.severity')) LIKE '%info%' OR lower(json_extract(data, '$.severity')) LIKE '%information%' OR lower(json_extract(data, '$.severity')) LIKE '%none%' OR lower(json_extract(data, '$.severity')) LIKE '%negligible%' OR lower(json_extract(data, '$.severity')) LIKE '%unknown%')) OR (json_extract(data, '$.severity') IS NULL AND (json_extract(data, '$.severity_type') IS NOT NULL OR json_extract(data, '$.severity_raw') IS NOT NULL)))";

fn finding_detail_value(platform: &str, handle: &str, slug: &str, data: &str) -> Value {
    let mut v = parse_data(data);
    let raw = v.get("severity").cloned().unwrap_or(Value::Null);
    let stored_raw = v
        .get("severity_raw")
        .cloned()
        .unwrap_or_else(|| raw.clone());
    let norm = normalize_record_severity(&v);
    if let Value::Object(ref mut m) = v {
        m.insert("platform".into(), json!(platform));
        m.insert("handle".into(), json!(handle));
        m.insert("slug".into(), json!(slug));
        m.insert("severity_normalized".into(), norm);
        m.insert("severity_raw".into(), stored_raw);
    }
    v
}

/// The stored record of one finding, from the database the web app reads.
pub(crate) fn finding_data(
    st: &WebState,
    platform: &str,
    handle: &str,
    slug: &str,
) -> ApiResult<String> {
    let conn = open_conn(st)?;
    detail_query(
        conn.query_row(
            "SELECT data FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3",
            params![platform, handle, slug],
            |r| r.get(0),
        ),
        "finding not found",
    )
}

fn finding_detail(
    st: &WebState,
    platform: &str,
    handle: &str,
    slug: &str,
) -> ApiResult<httpd::Response> {
    let data = finding_data(st, platform, handle, slug)?;
    Ok(ok_json(
        200,
        finding_detail_value(&platform, &handle, &slug, &data),
    ))
}

fn finding_by_id(st: &WebState, id: &str) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let (p, h, s, d): (String, String, String, String) = detail_query(
        conn.query_row(
            "SELECT platform, handle, slug, data FROM findings WHERE json_extract(data, '$.id') = ?1 LIMIT 1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        ),
        "finding not found",
    )?;
    Ok(ok_json(200, finding_detail_value(&p, &h, &s, &d)))
}

fn hunts_search_clause(filter: &str, clauses: &mut Vec<String>, params: &mut Vec<String>) {
    let pattern = format!("%{}%", escape_like(&filter.to_lowercase()));
    clauses.push("(lower(CAST(json_extract(data, '$.id') AS TEXT)) LIKE ? ESCAPE '\\' OR lower(CAST(json_extract(data, '$.name') AS TEXT)) LIKE ? ESCAPE '\\' OR lower(CAST(json_extract(data, '$.asset') AS TEXT)) LIKE ? ESCAPE '\\')".into());
    params.push(pattern.clone());
    params.push(pattern.clone());
    params.push(pattern);
}

fn hunts_by_state(
    st: &WebState,
    conn: &Connection,
    program_filter: &Option<String>,
    search_filter: &Option<String>,
) -> ApiResult<BTreeMap<String, i64>> {
    // by_state is scoped by program and q, deliberately not by the state
    // filter: the cards show the full state distribution the active
    // program/search scope can reach.
    let cache_key = format!(
        "{}\n{}",
        program_filter.clone().unwrap_or_default(),
        search_filter.clone().unwrap_or_default()
    );
    {
        let cache = st
            .by_state_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((at, map)) = cache.get(&cache_key) {
            if at.elapsed() < Duration::from_secs(5) {
                return Ok(map.clone());
            }
        }
    }
    let mut clauses = vec!["1=1".to_string()];
    let mut params: Vec<String> = Vec::new();
    if let Some(v) = program_filter {
        program_clause(v, &mut clauses, &mut params);
    }
    if let Some(v) = search_filter {
        hunts_search_clause(v, &mut clauses, &mut params);
    }
    let sql = format!(
        "SELECT json_extract(data, '$.state') AS s, COUNT(*) FROM hunts WHERE {} GROUP BY s",
        clauses.join(" AND ")
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(db_err)?;
    let mut by_state: BTreeMap<String, i64> = BTreeMap::new();
    for row in rows {
        let (s, n) = row.map_err(db_err)?;
        by_state.insert(s.unwrap_or_else(|| "(none)".to_string()), n);
    }
    st.by_state_cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(cache_key, (std::time::Instant::now(), by_state.clone()));
    Ok(by_state)
}

fn list_hunts(st: &WebState, query: &QueryMap) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let limit = clamp_limit(q_i64(query, "limit")?);
    let offset = q_i64(query, "offset")?.unwrap_or(0).max(0);
    let state_filters = query.get_all("state");
    let program_filter = q_trimmed(query, "program");
    let search_filter = q_trimmed(query, "q");
    let (sort_col, sort_desc) =
        parse_sort(query, &["date", "name", "state", "id"], ("date", true))?;
    let mut clauses = vec!["1=1".to_string()];
    let mut param_list: Vec<String> = Vec::new();
    if !state_filters.is_empty() {
        // Each value keeps its own semantics: "(none)" matches a missing
        // state, anything else matches that state exactly; values OR.
        let mut parts: Vec<String> = Vec::new();
        for v in &state_filters {
            if v == "(none)" {
                parts.push("json_extract(data, '$.state') IS NULL".into());
            } else {
                parts.push("json_extract(data, '$.state') = ?".into());
                param_list.push(v.clone());
            }
        }
        clauses.push(format!("({})", parts.join(" OR ")));
    }
    if let Some(v) = &program_filter {
        program_clause(v, &mut clauses, &mut param_list);
    }
    if let Some(v) = &search_filter {
        hunts_search_clause(v, &mut clauses, &mut param_list);
    }
    let where_sql = clauses.join(" AND ");
    let dir_sql = if sort_desc { "DESC" } else { "ASC" };
    let order_sql = match sort_col {
        "name" => format!("name {dir_sql}, json_extract(data, '$.date') DESC"),
        "state" => format!("json_extract(data, '$.state') {dir_sql}, name"),
        "id" => format!("json_extract(data, '$.id') {dir_sql}, name"),
        _ if sort_desc => "json_extract(data, '$.date') DESC, name".to_string(),
        _ => "json_extract(data, '$.date') ASC, name".to_string(),
    };
    let sql = format!(
        "SELECT name, data, COUNT(*) OVER() AS total_count FROM hunts WHERE {where_sql} ORDER BY {order_sql} LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(param_list.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(db_err)?;
    let mut items = Vec::new();
    let mut total: Option<i64> = None;
    for row in rows {
        let (name, data, total_count) = row.map_err(db_err)?;
        total = Some(total_count);
        let v = parse_data(&data);
        let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
        items.push(json!({
            "name": name,
            "id": get("id"),
            "date": get("date"),
            "program": get("program"),
            "state": get("state"),
            "asset": get("asset"),
        }));
    }
    let total = match total {
        Some(t) => t,
        None => {
            let total_sql = format!("SELECT COUNT(*) FROM hunts WHERE {where_sql}");
            let mut tstmt = conn.prepare(&total_sql).map_err(db_err)?;
            tstmt
                .query_row(rusqlite::params_from_iter(param_list.iter()), |r| r.get(0))
                .map_err(db_err)?
        }
    };
    let by_state = hunts_by_state(&st, &conn, &program_filter, &search_filter)?;
    Ok(ok_json(
        200,
        json!({
            "count": items.len(),
            "total": total,
            "by_state": by_state,
            "hunts": items,
        }),
    ))
}

// ---- overview aggregate (#175) ----

const SEVERITY_BUCKETS_ALL: [&str; 6] = ["critical", "high", "medium", "low", "info", "unknown"];

// ---- overview daily time series (notes wave #2) ----

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

// Howard Hinnant civil-date conversions; epoch 1970-01-01 = day 0.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn parse_ymd(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

fn fmt_day(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Daily counts over the 30 days ending at the newest valid date in the
/// source column. Only real `YYYY-MM-DD` prefixes count; `dated` reports
/// how many records had one, `total_records` is the table row count.
fn daily_series(
    conn: &Connection,
    date_sql: &str,
    total_records: i64,
) -> Result<Value, rusqlite::Error> {
    let mut counts: std::collections::BTreeMap<i64, i64> = std::collections::BTreeMap::new();
    {
        let mut stmt = conn.prepare(date_sql)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let ds = row?;
            if let Some(day) = parse_ymd(&ds) {
                *counts.entry(day).or_insert(0) += 1;
            }
        }
    }
    let dated: i64 = counts.values().sum();
    let points: Vec<Value> = if counts.is_empty() {
        Vec::new()
    } else {
        let end = *counts.keys().next_back().expect("non-empty counts");
        let start = end - 29;
        (start..=end)
            .map(|day| {
                json!({
                    "date": fmt_day(day),
                    "count": counts.get(&day).copied().unwrap_or(0),
                })
            })
            .collect()
    };
    Ok(json!({
        "dated": dated,
        "total_records": total_records,
        "points": points,
    }))
}
fn build_overview(conn: &Connection) -> Result<Value, rusqlite::Error> {
    let count_table = |table: &str| -> Result<i64, rusqlite::Error> {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
    };
    let totals = json!({
        "programs": count_table("programs")?,
        "findings": count_table("findings")?,
        "hunts": count_table("hunts")?,
        "events": count_table("events")?,
        "ledger": count_table("ledger")?,
        "platforms": count_table("platforms")?,
    });
    let group_counts = |sql: &str| -> Result<serde_json::Map<String, Value>, rusqlite::Error> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut map = serde_json::Map::new();
        for row in rows {
            let (key, n) = row?;
            map.insert(key.unwrap_or_else(|| "(none)".to_string()), json!(n));
        }
        Ok(map)
    };
    let findings_by_state = group_counts(
        "SELECT json_extract(data, '$.state') AS s, COUNT(*) FROM findings GROUP BY s",
    )?;
    let hunts_by_state =
        group_counts("SELECT json_extract(data, '$.state') AS s, COUNT(*) FROM hunts GROUP BY s")?;
    let mut severity_counts: serde_json::Map<String, Value> = SEVERITY_BUCKETS_ALL
        .iter()
        .map(|b| (b.to_string(), json!(0)))
        .collect();
    {
        let mut stmt = conn.prepare("SELECT data FROM findings")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let data = row?;
            let record = parse_data(&data);
            let norm = normalize_record_severity(&record);
            let bucket = norm
                .get("bucket")
                .and_then(|b| b.as_str())
                .unwrap_or("unknown");
            let key = if SEVERITY_BUCKETS_ALL.contains(&bucket) {
                bucket
            } else {
                "unknown"
            };
            let entry = severity_counts.get_mut(key).expect("bucket key");
            *entry = json!(entry.as_i64().unwrap_or(0) + 1);
        }
    }
    let mut recent_findings: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT platform, handle, slug, data FROM findings ORDER BY json_extract(data, '$.submitted') DESC, rowid DESC LIMIT 8",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (platform, handle, slug, data) = row?;
            let record = parse_data(&data);
            let norm = normalize_record_severity(&record);
            let mut item = json!({
                "platform": platform,
                "handle": handle,
                "slug": slug,
                "title": record.get("title").cloned().unwrap_or(Value::Null),
                "state": record.get("state").cloned().unwrap_or(Value::Null),
                "severity": {
                    "label": norm.get("label").cloned().unwrap_or(Value::Null),
                    "bucket": norm.get("bucket").cloned().unwrap_or(Value::Null),
                },
            });
            if let Some(submitted) = record.get("submitted").filter(|v| !v.is_null()) {
                item.as_object_mut()
                    .expect("item object")
                    .insert("submitted".to_string(), submitted.clone());
            }
            recent_findings.push(item);
        }
    }
    let mut recent_hunts: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT name, data FROM hunts ORDER BY json_extract(data, '$.date') DESC, name LIMIT 8",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (name, data) = row?;
            let v = parse_data(&data);
            let get = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
            recent_hunts.push(json!({
                "name": name,
                "id": get("id"),
                "date": get("date"),
                "state": get("state"),
                "asset": get("asset"),
                "program": get("program"),
            }));
        }
    }
    let series = json!({
        "events_per_day": daily_series(
            conn,
            "SELECT substr(json_extract(data, '$.ts'), 1, 10) FROM events WHERE substr(json_extract(data, '$.ts'), 1, 10) GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'",
            totals["events"].as_i64().unwrap_or(0),
        )?,
        "findings_submitted_per_day": daily_series(
            conn,
            "SELECT substr(json_extract(data, '$.submitted'), 1, 10) FROM findings WHERE substr(json_extract(data, '$.submitted'), 1, 10) GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'",
            totals["findings"].as_i64().unwrap_or(0),
        )?,
        "hunts_per_day": daily_series(
            conn,
            "SELECT substr(json_extract(data, '$.date'), 1, 10) FROM hunts WHERE substr(json_extract(data, '$.date'), 1, 10) GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'",
            totals["hunts"].as_i64().unwrap_or(0),
        )?,
    });
    Ok(json!({
        "totals": totals,
        "series": series,
        "findings_by_state": findings_by_state,
        "findings_by_severity": severity_counts,
        "hunts_by_state": hunts_by_state,
        "recent_findings": recent_findings,
        "recent_hunts": recent_hunts,
    }))
}

fn overview(st: &WebState) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let value = build_overview(&conn).map_err(db_err)?;
    Ok(ok_json(200, value))
}

// ---- events feed (#177) ----

fn query_events(
    conn: &Connection,
    program_filter: &Option<String>,
    event_filters: &[String],
    actor_filters: &[String],
    seq_desc: bool,
    limit: i64,
    offset: i64,
) -> Result<(Vec<Value>, i64), rusqlite::Error> {
    let mut clauses = vec!["1=1".to_string()];
    let mut params: Vec<String> = Vec::new();
    if let Some(v) = program_filter {
        if v.contains('/') {
            clauses.push("program = ?".into());
            params.push(v.clone());
        } else {
            clauses.push("(program = ? OR program LIKE '%/' || ? ESCAPE '\\')".into());
            params.push(v.clone());
            params.push(escape_like(v));
        }
    }
    if !event_filters.is_empty() {
        clauses.push(in_clause(
            "json_extract(data, '$.event')",
            event_filters,
            &mut params,
        ));
    }
    if !actor_filters.is_empty() {
        clauses.push(in_clause(
            "json_extract(data, '$.actor')",
            actor_filters,
            &mut params,
        ));
    }
    let where_sql = clauses.join(" AND ");
    let order_sql = if seq_desc { "seq DESC" } else { "seq ASC" };
    let sql = format!(
        "SELECT seq, program, data, COUNT(*) OVER() AS total_count FROM events WHERE {where_sql} ORDER BY {order_sql} LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    let mut items = Vec::new();
    let mut total: Option<i64> = None;
    for row in rows {
        let (seq, program, data, total_count) = row?;
        total = Some(total_count);
        let v = parse_data(&data);
        let inner = v.get("data").cloned().unwrap_or(Value::Null);
        let finding = inner
            .get("finding")
            .and_then(|f| f.as_str())
            .map(Value::from)
            .unwrap_or(Value::Null);
        items.push(json!({
            "seq": seq,
            "ts": v.get("ts").cloned().unwrap_or(Value::Null),
            "event": v.get("event").cloned().unwrap_or(Value::Null),
            "actor": v.get("actor").cloned().unwrap_or(Value::Null),
            "program": program,
            "finding": finding,
            "data": inner,
        }));
    }
    let total = match total {
        Some(t) => t,
        None => {
            let total_sql = format!("SELECT COUNT(*) FROM events WHERE {where_sql}");
            let mut tstmt = conn.prepare(&total_sql)?;
            tstmt.query_row(rusqlite::params_from_iter(params.iter()), |r| r.get(0))?
        }
    };
    Ok((items, total))
}

fn list_events(st: &WebState, query: &QueryMap) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let limit = clamp_limit(q_i64(query, "limit")?);
    let offset = q_i64(query, "offset")?.unwrap_or(0).max(0);
    let (_, seq_desc) = parse_sort(query, &["seq"], ("seq", true))?;
    let (items, total) = query_events(
        &conn,
        &q_trimmed(query, "program"),
        &query.get_all("event"),
        &query.get_all("actor"),
        seq_desc,
        limit,
        offset,
    )
    .map_err(db_err)?;
    Ok(ok_json(
        200,
        json!({
            "count": items.len(),
            "total": total,
            "events": items,
        }),
    ))
}

// ---- autocomplete values (#web-filters) ----

// GET /api/values?field=platforms|tags|events|actors|programs&q=&limit=
// Returns distinct stored spellings for filter autocomplete: {"field",
// "count", "values"}. q is a case-insensitive substring match, limit clamps
// to 1..=500 (default 50). Read-only, token/session auth like the rest of
// /api. programs yields "platform/handle", matched on ref and program name.
fn values(st: &WebState, query: &QueryMap) -> ApiResult<httpd::Response> {
    let field = q_trimmed(query, "field").ok_or_else(|| api_err(400, "missing field"))?;
    let q = q_trimmed(query, "q").unwrap_or_default().to_lowercase();
    let limit = q_i64(query, "limit")?.unwrap_or(50).clamp(1, 500);
    let pattern = format!("%{}%", escape_like(&q));
    let conn = open_conn(st)?;
    let sql = match field.as_str() {
        "platforms" => {
            "SELECT DISTINCT platform FROM programs WHERE lower(platform) LIKE ? ESCAPE '\\' ORDER BY 1 LIMIT ?"
        }
        "tags" => {
            "WITH valid AS MATERIALIZED (SELECT data FROM programs WHERE json_valid(data) AND json_type(data, '$.tags') = 'array') \
             SELECT DISTINCT CAST(j.value AS TEXT) FROM valid, json_each(valid.data, '$.tags') j \
             WHERE j.value IS NOT NULL AND lower(CAST(j.value AS TEXT)) LIKE ? ESCAPE '\\' ORDER BY 1 LIMIT ?"
        }
        "events" => {
            "WITH valid AS MATERIALIZED (SELECT json_extract(data, '$.event') AS e FROM events WHERE json_valid(data)) \
             SELECT DISTINCT CAST(e AS TEXT) FROM valid \
             WHERE e IS NOT NULL AND trim(CAST(e AS TEXT)) <> '' AND lower(CAST(e AS TEXT)) LIKE ? ESCAPE '\\' ORDER BY 1 LIMIT ?"
        }
        "actors" => {
            "WITH valid AS MATERIALIZED (SELECT json_extract(data, '$.actor') AS a FROM events WHERE json_valid(data)) \
             SELECT DISTINCT CAST(a AS TEXT) FROM valid \
             WHERE a IS NOT NULL AND trim(CAST(a AS TEXT)) <> '' AND lower(CAST(a AS TEXT)) LIKE ? ESCAPE '\\' ORDER BY 1 LIMIT ?"
        }
        "programs" => {
            "SELECT DISTINCT platform || '/' || handle FROM programs \
             WHERE lower(platform || '/' || handle) LIKE ? ESCAPE '\\' \
                OR lower(CASE WHEN json_valid(data) THEN COALESCE(CAST(json_extract(data, '$.name') AS TEXT), handle) ELSE handle END) LIKE ? ESCAPE '\\' \
             ORDER BY 1 LIMIT ?"
        }
        _ => return Err(api_err(400, "invalid field")),
    };
    let mut stmt = conn.prepare(sql).map_err(db_err)?;
    let read = |r: &rusqlite::Row<'_>| r.get::<_, String>(0);
    let rows: Result<Vec<String>, rusqlite::Error> = if field == "programs" {
        stmt.query_map(params![pattern, pattern, limit], read)
            .map_err(db_err)?
            .collect()
    } else {
        stmt.query_map(params![pattern, limit], read)
            .map_err(db_err)?
            .collect()
    };
    let rows = rows.map_err(db_err)?;
    Ok(ok_json(
        200,
        json!({ "field": field, "count": rows.len(), "values": rows }),
    ))
}

// ---- lanes proxy (zb lane list) ----

const LANES_TTL: Duration = Duration::from_secs(3);
// Lane fields the web UI actually reads (App.tsx LaneCard/agentOf/
// handoffText + lib/lanes.ts grouping/expiry). claim projects to agent and machine.
const LANE_FIELDS: [&str; 15] = [
    "available",
    "display_state",
    "state",
    "expires_in_seconds",
    "expiring",
    "priority",
    "program",
    "focus",
    "title",
    "lane",
    "id",
    "agent",
    "handoff",
    "board_note",
    "kind",
];

fn short(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    t.trim().to_string()
}

enum LanesError {
    Upstream(String),
}

fn strip_nonce_recursive(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.remove("nonce");
            for val in map.values_mut() {
                strip_nonce_recursive(val);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_nonce_recursive(item);
            }
        }
        _ => {}
    }
}

// Mirrors zb lane.rs board_note(): handoff note, then progress note, then
// result note, then "done/total done" from parts. Computed here because
// projection drops progress/result/parts; omitted when the chain is empty
// (zb's "-" placeholder is a text-board rendering, not data).
fn lane_board_note(obj: &serde_json::Map<String, Value>) -> Option<String> {
    let note_of = |key: &str| -> Option<String> {
        obj.get(key)?
            .get("note")?
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
    };
    if let Some(n) = note_of("handoff") {
        return Some(n);
    }
    if let Some(n) = note_of("progress") {
        return Some(n);
    }
    if let Some(n) = note_of("result") {
        return Some(n);
    }
    let parts = obj.get("parts")?;
    let done = parts.get("done")?.as_i64()?;
    let total = parts.get("total")?.as_i64()?;
    Some(format!("{done}/{total} done"))
}

fn project_lane(item: &Value) -> Value {
    let Some(obj) = item.as_object() else {
        return json!({});
    };
    let mut out = serde_json::Map::new();
    for key in LANE_FIELDS {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_string(), v.clone());
        }
    }
    if let Some(Value::Object(claim)) = obj.get("claim") {
        let mut projected = serde_json::Map::new();
        if let Some(agent) = claim.get("agent") {
            projected.insert("agent".to_string(), agent.clone());
        }
        if let Some(machine) = claim.get("machine") {
            projected.insert("machine".to_string(), machine.clone());
        }
        if !projected.is_empty() {
            out.insert("claim".to_string(), Value::Object(projected));
        }
    }
    if let Some(note) = lane_board_note(obj) {
        out.insert("board_note".to_string(), Value::String(note));
    }
    Value::Object(out)
}

fn project_lanes(value: Value) -> Result<Value, LanesError> {
    let Value::Array(items) = value else {
        return Err(LanesError::Upstream(
            "lane_list output was not a JSON array".to_string(),
        ));
    };
    let lanes: Vec<Value> = items.iter().map(project_lane).collect();
    let mut projected = Value::Array(lanes);
    strip_nonce_recursive(&mut projected);
    Ok(projected)
}

// ---- lanes (in-process lane_list) ----

fn lane_list_value(st: &WebState) -> Result<Value, LanesError> {
    // The operation itself, not the MCP tool: the web page wants every lane,
    // and the tool pages and caps its output for a model.
    let root = st.root.to_str().map(|s| s.to_string());
    let dispatched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::mcp::run_op(
            "lane_list",
            &Default::default(),
            root.as_deref(),
            &*st.executor,
        )
    }));
    let outcome = match dispatched {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(message)) => {
            return Err(LanesError::Upstream(format!(
                "lane_list failed: {}",
                short(&message, 200)
            )));
        }
        Err(_) => return Err(LanesError::Upstream("lane_list panicked".to_string())),
    };
    if outcome.code != 0 {
        let text = if outcome.stderr.is_empty() {
            &outcome.stdout
        } else {
            &outcome.stderr
        };
        return Err(LanesError::Upstream(format!(
            "lane_list failed: {}",
            short(text, 200)
        )));
    }
    let lanes: Value = serde_json::from_str(&outcome.stdout)
        .map_err(|e| LanesError::Upstream(format!("lane_list output was not JSON: {e}")))?;
    project_lanes(lanes)
}

fn list_lanes(st: &WebState) -> ApiResult<httpd::Response> {
    let mut guard = st
        .lanes_cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, lanes)) = &*guard {
        if at.elapsed() < LANES_TTL {
            let count = lanes.as_array().map(|a| a.len()).unwrap_or(0);
            return Ok(ok_json(
                200,
                json!({ "count": count, "lanes": lanes.clone() }),
            ));
        }
    }
    let lanes = match lane_list_value(st) {
        Ok(v) => v,
        Err(LanesError::Upstream(detail)) => {
            eprintln!("zb serve: lanes upstream error: {detail}");
            return Err(api_err(502, "upstream unavailable"));
        }
    };
    let count = lanes.as_array().map(|a| a.len()).unwrap_or(0);
    *guard = Some((Instant::now(), lanes.clone()));
    Ok(ok_json(200, json!({ "count": count, "lanes": lanes })))
}

// ---- agents (presence registry) ----

fn list_agents(st: &WebState) -> ApiResult<httpd::Response> {
    let conn = open_conn(st)?;
    let rows = crate::store::Store::presence_list_conn(&conn).map_err(|e| {
        eprintln!("zb serve: presence list: {e}");
        api_err(500, "database error")
    })?;
    let now = crate::util::utc_now();
    let agents: Vec<Value> = rows
        .into_iter()
        .map(|mut record| {
            let state = crate::store::presence_effective_state(
                &record,
                &now,
                crate::store::PRESENCE_OFFLINE_SECONDS,
            );
            if let Some(obj) = record.as_object_mut() {
                obj.insert("state".to_string(), Value::String(state));
            }
            record
        })
        .collect();
    let count = agents.len();
    Ok(ok_json(200, json!({ "count": count, "agents": agents })))
}

/// POST /api/agents/{name}/control: queue one operator command for an
/// agent. The web layer validates shape (JSON object, known action, command
/// id, per-action argument) and the store applies it atomically: `control`
/// event + audit row + presence mark, once per command id.
fn agent_control(st: &WebState, agent: &str, body: &[u8]) -> ApiResult<httpd::Response> {
    let value: Value = match serde_json::from_slice(body) {
        Ok(value @ Value::Object(_)) => value,
        _ => return Err(api_err(400, "invalid JSON body")),
    };
    let obj = value.as_object().unwrap();
    let action = obj
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !crate::store::AGENT_CONTROL_ACTIONS.contains(&action) {
        return Err(api_err(400, "invalid action"));
    }
    let command_id = obj
        .get("command_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if command_id.is_empty() {
        return Err(api_err(400, "command_id is required"));
    }
    let mut args = serde_json::Map::new();
    match action {
        "message" => {
            let text = obj
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if text.is_empty() {
                return Err(api_err(400, "message requires text"));
            }
            args.insert("text".to_string(), json!(text));
        }
        "focus_lane" => {
            let lane = obj
                .get("lane")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if lane.is_empty() {
                return Err(api_err(400, "focus_lane requires lane"));
            }
            args.insert("lane".to_string(), json!(lane));
        }
        _ => {}
    }
    let store = crate::store::Store::new(st.root.clone());
    match store.agent_control_apply(agent, action, command_id, &Value::Object(args), "web") {
        Ok(crate::store::AgentControlOutcome::Applied(value))
        | Ok(crate::store::AgentControlOutcome::Duplicate(value)) => Ok(ok_json(200, value)),
        Ok(crate::store::AgentControlOutcome::UnknownAgent) => {
            Err(api_err(404, "agent not found"))
        }
        Ok(crate::store::AgentControlOutcome::CorruptPresence) => Err(api_err(
            409,
            "agent presence record is corrupt; the agent must re-report presence",
        )),
        Err(e) => {
            eprintln!("zb serve: agent control: {e}");
            Err(api_err(500, "database error"))
        }
    }
}

// ---- API dispatch ----

pub fn dispatch_api(
    st: &WebState,
    method: &str,
    segments: &[String],
    query: &QueryMap,
    body: &[u8],
) -> httpd::Response {
    let seg: Vec<&str> = segments.iter().map(|s| s.as_str()).collect();
    let known = matches!(
        seg.as_slice(),
        ["api", "stats"]
            | ["api", "programs"]
            | ["api", "findings"]
            | ["api", "hunts"]
            | ["api", "lanes"]
            | ["api", "agents"]
            | ["api", "agents", _, "control"]
            | ["api", "overview"]
            | ["api", "events"]
            | ["api", "values"]
            | ["api", "health"]
            | ["api", "auth", "check"]
            | ["api", "programs", _, _]
            | ["api", "findings", "by-id", _]
            | ["api", "findings", _, _, _]
            | ["api", "findings", _, _, _, "review"]
    );
    let result: ApiResult<httpd::Response> = match seg.as_slice() {
        ["api", "stats"] if method == "GET" => stats(st),
        ["api", "programs"] if method == "GET" => list_programs(st, query),
        ["api", "programs", platform, handle] if method == "GET" => {
            program_detail(st, platform, handle)
        }
        ["api", "findings"] if method == "GET" => list_findings(st, query),
        ["api", "findings", "by-id", id] if method == "GET" => finding_by_id(st, id),
        ["api", "findings", platform, handle, slug] if method == "GET" => {
            finding_detail(st, platform, handle, slug)
        }
        ["api", "findings", platform, handle, slug, "review"] if method == "GET" => {
            return crate::review::review(st, platform, handle, slug)
        }
        ["api", "hunts"] if method == "GET" => list_hunts(st, query),
        ["api", "lanes"] if method == "GET" => list_lanes(st),
        ["api", "agents"] if method == "GET" => list_agents(st),
        ["api", "agents", agent, "control"] if method == "POST" => {
            agent_control(st, agent, body)
        }
        ["api", "overview"] if method == "GET" => overview(st),
        ["api", "events"] if method == "GET" => list_events(st, query),
        ["api", "values"] if method == "GET" => values(st, query),
        ["api", "health"] if method == "GET" => return health(st),
        _ => {
            let allow = if matches!(seg.as_slice(), ["api", "agents", _, "control"]) {
                "POST"
            } else {
                "GET"
            };
            return if known {
                err_response(405, "method not allowed").with_header("Allow", allow)
            } else {
                err_response(404, "not found")
            };
        }
    };
    match result {
        Ok(r) => r,
        Err(e) => err_response(e.status, e.msg),
    }
}

// ---- embedded SPA ----

use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../cli/web-dist/"]
struct WebAssets;

fn asset_content_type(rel: &str) -> &'static str {
    let lower = rel.to_ascii_lowercase();
    if lower.ends_with(".html") {
        "text/html"
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") {
        "text/javascript"
    } else if lower.ends_with(".css") {
        "text/css"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".ico") {
        "image/x-icon"
    } else if lower.ends_with(".woff2") {
        "font/woff2"
    } else if lower.ends_with(".woff") {
        "font/woff"
    } else if lower.ends_with(".txt") {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// What a page of the app may load and who may frame it. It shows text written
/// by the target of a finding.
const APP_CSP: &str =
    "script-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'";

/// Serves one embedded frontend file, falling back to index.html for
/// client routes. Lookups are exact keys in the embedded set, so there is
/// no filesystem path traversal surface. An empty embed 404s.
pub fn static_response(path: &str) -> httpd::Response {
    embedded_response(path).with_header("Content-Security-Policy", APP_CSP)
}

fn embedded_response(path: &str) -> httpd::Response {
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if let Some(file) = WebAssets::get(rel) {
        let mut resp = httpd::Response {
            status: 200,
            content_type: Some(asset_content_type(rel)),
            extra_headers: vec![],
            body: file.data.into_owned(),
        };
        if rel.starts_with("assets/") {
            resp.extra_headers.push((
                "Cache-Control".to_string(),
                "public, max-age=31536000, immutable".to_string(),
            ));
        }
        return resp;
    }
    if rel.starts_with("assets/") {
        return httpd::Response::empty(404);
    }
    let last = rel.rsplit('/').next().unwrap_or("");
    if last.contains('.') {
        return httpd::Response::empty(404);
    }
    match WebAssets::get("index.html") {
        Some(file) => httpd::Response {
            status: 200,
            content_type: Some("text/html"),
            extra_headers: vec![],
            body: file.data.into_owned(),
        },
        None => httpd::Response::empty(404),
    }
}

#[cfg(test)]
mod severity_tests {
    use tear_pbt::prelude::*;

    use super::*;

    const BUCKETS: [&str; 6] = ["critical", "high", "medium", "low", "info", "unknown"];

    fn rank(bucket: &str) -> i32 {
        match bucket {
            "unknown" => 0,
            "info" => 1,
            "low" => 2,
            "medium" => 3,
            "high" => 4,
            "critical" => 5,
            _ => -1,
        }
    }

    fn word_gen() -> Gen<String> {
        gens::one_of([
            gens::constant_from([
                "",
                " ",
                "critical",
                "CRITICAL",
                "Crit",
                "high",
                "HIGH",
                "medium",
                "moderate",
                "MODERATE",
                "low",
                "Low",
                "info",
                "INFO",
                "informational",
                "information",
                "none",
                "negligible",
                "unknown",
                "n/a",
                "sev high",
                "9.5 critical",
                "  high  ",
            ])
            .map(|s| s.to_string()),
            gens::string().max_len(16).map(|s| s),
        ])
    }

    fn score_value_gen() -> Gen<Value> {
        gens::frequency([
            (
                3,
                gens::constant_from([0.0, 0.5, 3.9, 4.0, 6.9, 7.0, 8.9, 9.0, 10.0, -1.0])
                    .map(|f| json!(f)),
            ),
            (1, gens::f64_range(-2.0..=12.0).map(|f| json!(f))),
            (
                2,
                gens::constant_from(["0", "4.0", "7.0", "9.0", "10", "abc", "", " 7.5 "])
                    .map(|s| Value::String(s.to_string())),
            ),
            (1, gens::constant(Value::Bool(true))),
            (1, gens::constant(Value::Null)),
        ])
    }

    fn severity_object_gen() -> Gen<Value> {
        let field = gens::one_of([
            gens::tuple((gens::constant("score"), score_value_gen())),
            gens::tuple((
                gens::constant("vector"),
                gens::constant_from([
                    "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
                    "cvss:3.1/AV:N/AC:L",
                    "AV:N/AC:L/PR:N",
                    "",
                    " ",
                ])
                .map(|s| Value::String(s.to_string())),
            )),
            gens::tuple((
                gens::constant("version"),
                gens::constant_from(["3.1", "4.0", "2.0", "", "v3"])
                    .map(|s| Value::String(s.to_string())),
            )),
            gens::tuple((
                gens::constant_from(["level", "label", "value", "severity"]),
                word_gen().map(Value::String),
            )),
        ]);
        gens::vec(field, 0..=3).map(|pairs| {
            let mut map = serde_json::Map::new();
            for (key, value) in pairs {
                map.insert(key.to_string(), value);
            }
            Value::Object(map)
        })
    }

    fn severity_value_gen() -> Gen<Value> {
        gens::frequency([
            (1, gens::constant(Value::Null)),
            (1, gens::bool().map(Value::Bool)),
            (
                3,
                gens::one_of([
                    gens::i64_range(-2..=12).map(|n| json!(n)),
                    gens::f64_range(-2.0..=12.0).map(|f| json!(f)),
                ]),
            ),
            (3, word_gen().map(Value::String)),
            (3, severity_object_gen()),
            (
                1,
                gens::vec(
                    gens::one_of([
                        gens::i64_range(0..=20).map(|n| json!(n)),
                        word_gen().map(Value::String),
                    ]),
                    0..=3,
                )
                .map(Value::Array),
            ),
        ])
    }

    #[tear_pbt::test]
    fn severity_normalize_total_function() {
        property(severity_value_gen(), |_cx, v| {
            let normalized = normalize_severity(&v);
            let label = normalized
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("");
            let bucket = normalized
                .get("bucket")
                .and_then(Value::as_str)
                .unwrap_or("");
            prop_assert!(normalized.is_object(), "normalized-is-object");
            prop_assert!(BUCKETS.contains(&bucket), "bucket-in-enum");
            prop_assert!(!label.is_empty(), "label-non-empty");
        })
        .example(Value::Null)
        .example(json!(true))
        .example(json!(0))
        .example(json!(-3))
        .example(json!(9.5))
        .example(json!("HIGH"))
        .example(json!("  "))
        .example(json!({"score": 7.0}))
        .example(json!({"score": "8.2"}))
        .example(json!({"vector": "CVSS:3.1/AV:N"}))
        .example(json!([1, 2, 3]))
        .example(json!({"level": "moderate"}))
        .check();
    }

    #[tear_pbt::test]
    fn severity_score_bands_exact() {
        let bands = gens::constant_from([
            (0.0, "info"),
            (0.1, "low"),
            (3.9, "low"),
            (4.0, "medium"),
            (6.99, "high"),
            (3.95, "medium"),
            (0.04, "info"),
            (7.0, "high"),
            (8.9, "high"),
            (9.0, "critical"),
            (10.0, "critical"),
            (-1.0, "info"),
        ]);
        property(bands, |_cx, (score, expected)| {
            prop_assert_eq!(bucket_for_score(score), expected, "band-exact");
        })
        .check();
    }

    #[tear_pbt::test]
    fn severity_numeric_monotone() {
        let pair = gens::tuple((gens::f64_range(0.0..=10.0), gens::f64_range(0.0..=10.0)))
            .map(|(lo, delta)| (lo, lo + delta));
        property(pair, |_cx, (lo, hi)| {
            let lo_rank = rank(bucket_for_score(lo));
            let hi_rank = rank(bucket_for_score(hi));
            prop_assert!(lo_rank >= 0 && hi_rank >= 0, "band-rank-known");
            prop_assert!(hi_rank >= lo_rank, "bands-monotone");
        })
        .check();
    }

    #[tear_pbt::test]
    fn severity_keyword_case_whitespace() {
        let canonical = gens::constant_from([
            ("critical", "critical"),
            ("crit", "critical"),
            ("high", "high"),
            ("medium", "medium"),
            ("moderate", "medium"),
            ("low", "low"),
            ("informational", "info"),
            ("info", "info"),
            ("information", "info"),
            ("none", "info"),
            ("negligible", "info"),
            ("unknown", "unknown"),
        ]);
        let shaped = gens::tuple((canonical, gens::u8_range(0..=2), gens::u8_range(0..=1))).map(
            |((word, expected), casing, padded)| {
                let body: String = match casing {
                    0 => word.to_string(),
                    1 => word.to_uppercase(),
                    _ => word
                        .chars()
                        .enumerate()
                        .map(|(i, c)| {
                            if i % 2 == 0 {
                                c.to_ascii_uppercase()
                            } else {
                                c.to_ascii_lowercase()
                            }
                        })
                        .collect(),
                };
                let text = if padded == 1 {
                    format!("  {body} ")
                } else {
                    body
                };
                (text, expected)
            },
        );
        property(shaped, |_cx, (text, expected)| {
            let normalized = normalize_severity(&Value::String(text.clone()));
            let bucket = normalized
                .get("bucket")
                .and_then(Value::as_str)
                .unwrap_or("");
            prop_assert_eq!(bucket, expected, "keyword-case-whitespace-insensitive");
        })
        .check();
    }

    fn score_value_gen_v2() -> Gen<Value> {
        gens::frequency([
            (
                3,
                gens::constant_from([
                    0.0, 0.5, 3.9, 4.0, 6.9, 7.0, 8.9, 9.0, 10.0, -1.0, 1e308, -1e308,
                ])
                .map(|f| json!(f)),
            ),
            (
                2,
                gens::constant_from([
                    "0", "4.0", "7.0", "9.0", "10", "abc", "", " 7.5 ", "1e2", "NaN", "inf",
                    "-inf", "+7", "7,5", "  9  ", "0x10",
                ])
                .map(|s| Value::String(s.to_string())),
            ),
            (1, gens::constant(Value::Bool(false))),
            (
                1,
                gens::vec(gens::i64_range(0..=9), 0..=2).map(|ns| json!(ns)),
            ),
        ])
    }

    fn severity_object_gen_v2() -> Gen<Value> {
        let field = gens::one_of([
            gens::tuple((gens::constant("score"), score_value_gen_v2())),
            gens::tuple((
                gens::constant("vector"),
                gens::string().max_len(40).map(Value::String),
            )),
            gens::tuple((
                gens::constant("version"),
                gens::constant_from(["3.1", "4.0", "2.0", "", "v3"])
                    .map(|s| Value::String(s.to_string())),
            )),
            gens::tuple((
                gens::constant_from(["level", "label", "value", "severity"]),
                word_gen().map(Value::String),
            )),
            gens::tuple((
                gens::constant("type"),
                gens::one_of([
                    gens::constant_from(["", " ", "cvss", "severity", "HIGH", "7.5"])
                        .map(|s| Value::String(s.to_string())),
                    gens::i64_range(-2..=12).map(|n| json!(n)),
                    gens::constant(Value::Bool(true)),
                    gens::constant(Value::Null),
                ]),
            )),
            gens::tuple((gens::constant("severity"), severity_object_gen())),
            gens::tuple((gens::constant("detail"), severity_object_gen())),
        ]);
        gens::vec(field, 0..=4).map(|pairs| {
            let mut map = serde_json::Map::new();
            for (key, value) in pairs {
                map.insert(key.to_string(), value);
            }
            Value::Object(map)
        })
    }

    fn severity_value_gen_v2() -> Gen<Value> {
        gens::frequency([
            (1, gens::constant(Value::Null)),
            (1, gens::bool().map(Value::Bool)),
            (
                2,
                gens::one_of([
                    gens::i64_range(-2..=12).map(|n| json!(n)),
                    gens::f64_range(-2.0..=12.0).map(|f| json!(f)),
                ]),
            ),
            (2, word_gen().map(Value::String)),
            (
                1,
                gens::string().min_len(400).max_len(1200).map(Value::String),
            ),
            (
                1,
                gens::vec(gens::char_range('\u{0}'..='\u{1f}'), 0..=24)
                    .map(|chars| Value::String(chars.into_iter().collect())),
            ),
            (4, severity_object_gen_v2()),
            (1, gens::vec(severity_object_gen(), 0..=3).map(Value::Array)),
        ])
    }

    #[tear_pbt::test]
    fn severity_normalize_total_function_widened() {
        property(severity_value_gen_v2(), |_cx, v| {
            let normalized = normalize_severity(&v);
            let label = normalized
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("");
            let bucket = normalized
                .get("bucket")
                .and_then(Value::as_str)
                .unwrap_or("");
            prop_assert!(normalized.is_object(), "normalized-is-object");
            prop_assert!(BUCKETS.contains(&bucket), "bucket-in-enum");
            prop_assert!(!label.is_empty(), "label-non-empty");
        })
        .example(json!({"type": ""}))
        .example(json!({"severity": {"score": 9.0}}))
        .example(json!({"score": "inf"}))
        .example(json!({"score": {"value": 7}}))
        .check();
    }

    #[tear_pbt::test]
    fn severity_string_roundtrip_idempotent() {
        let strings = gens::one_of([
            word_gen(),
            gens::string().max_len(24),
            gens::constant_from(["", " ", "  HIGH  ", "sev 7.5 unknown stuff"])
                .map(|s| s.to_string()),
        ]);
        property(strings, |_cx, s| {
            let once = normalize_severity(&Value::String(s));
            let label = once
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let twice = normalize_severity(&Value::String(label));
            prop_assert_eq!(twice, once, "string-renormalize-idempotent");
        })
        .check();
    }

    #[test]
    fn severity_numeric_string_bands_like_number() {
        let numeric = normalize_severity(&json!(7.5));
        assert_eq!(numeric["bucket"], json!("high"));
        let stringy = normalize_severity(&Value::String("7.5".to_string()));
        assert_eq!(stringy["bucket"], json!("high"));
        assert_eq!(stringy["label"], json!("7.5"));
    }

    #[tear_pbt::test]
    fn severity_keyword_first_token_wins() {
        let canonical = gens::constant_from([
            ("critical", "critical"),
            ("crit", "critical"),
            ("high", "high"),
            ("medium", "medium"),
            ("moderate", "medium"),
            ("low", "low"),
            ("info", "info"),
            ("none", "info"),
            ("unknown", "unknown"),
        ]);
        let filler = gens::constant_from(["", "score", "level 3", "sev:", "the"]);
        let shaped = gens::tuple((canonical, filler, gens::bool())).map(
            |((word, expected), filler, word_first)| {
                let text = if word_first {
                    format!("{word} {filler}")
                } else {
                    format!("{filler} {word}")
                };
                (text.trim().to_string(), expected)
            },
        );
        property(shaped, |_cx, (text, expected)| {
            let normalized = normalize_severity(&Value::String(text));
            let bucket = normalized
                .get("bucket")
                .and_then(Value::as_str)
                .unwrap_or("");
            prop_assert_eq!(bucket, expected, "keyword-first-alias-token");
        })
        .check();
    }

    #[tear_pbt::test]
    fn limit_clamp_within_bounds() {
        let limits = gens::one_of([
            gens::constant(None),
            gens::i64_range(-10..=5010).map(Some),
            gens::constant_from([
                Some(i64::MIN),
                Some(i64::MAX),
                Some(0),
                Some(-1),
                Some(1),
                Some(500),
                Some(5000),
                Some(5001),
            ]),
        ]);
        property(limits, |_cx, limit| {
            let clamped = clamp_limit(limit);
            prop_assert!((1..=5000).contains(&clamped), "limit-within-1-5000");
        })
        .example(None)
        .example(Some(0))
        .example(Some(i64::MAX))
        .check();
    }

    #[test]
    fn limit_clamp_defaults_and_bounds() {
        assert_eq!(clamp_limit(None), 500);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(-9)), 1);
        assert_eq!(clamp_limit(Some(i64::MIN)), 1);
        assert_eq!(clamp_limit(Some(1)), 1);
        assert_eq!(clamp_limit(Some(250)), 250);
        assert_eq!(clamp_limit(Some(5000)), 5000);
        assert_eq!(clamp_limit(Some(5001)), 5000);
        assert_eq!(clamp_limit(Some(i64::MAX)), 5000);
    }

    #[test]
    fn cvss_vectors_score_and_bucket() {
        let cases: Vec<(Value, &str)> = vec![
            (
                json!({"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}),
                "critical",
            ),
            (
                json!({"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:N/A:N"}),
                "info",
            ),
            (
                json!({"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"}),
                "medium",
            ),
            (
                json!({"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:H/I:H/A:H"}),
                "high",
            ),
            (
                json!({"type": "cvss", "version": "4.0", "vector": "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H"}),
                "critical",
            ),
            (
                json!({"type": "cvss", "version": "4.0", "vector": "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:N/VI:N/VA:N/SC:N/SI:N/SA:N"}),
                "info",
            ),
        ];
        for (severity, bucket) in cases {
            let normalized = normalize_severity(&severity);
            assert_eq!(normalized["bucket"], json!(bucket), "{severity}");
            assert!(
                !normalized["label"].as_str().unwrap_or("").is_empty(),
                "{severity}"
            );
        }
        let legacy = json!({
            "severity": null,
            "severity_type": "cvss-3.1",
            "cvss_vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
        });
        assert_eq!(
            normalize_record_severity(&legacy)["bucket"],
            json!("critical")
        );
        for severity in [
            json!({"type": "cvss", "version": "2.0", "vector": "AV:L/AC:L/Au:N/C:P/I:P/A:C"}),
            json!({"type": "cvss", "version": "3.1", "vector": "not-a-vector"}),
            json!({"type": "cvss", "version": "3.1", "vector": "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H"}),
        ] {
            let normalized = normalize_severity(&severity);
            assert_eq!(normalized["bucket"], json!("unknown"), "{severity}");
            assert!(
                !normalized["label"].as_str().unwrap_or("").is_empty(),
                "{severity}"
            );
        }
    }

    #[test]
    fn cvss_severity_label_is_bucket_word_with_score_and_vector() {
        let vector = "CVSS:3.1/AV:L/AC:L/PR:N/UI:R/S:U/C:H/I:N/A:N";
        let typed =
            normalize_severity(&json!({"type": "cvss", "version": "3.1", "vector": vector}));
        assert_eq!(typed["bucket"], json!("medium"));
        assert_eq!(typed["label"], json!("medium"));
        assert_eq!(typed["score"], json!(5.5));
        assert_eq!(typed["vector"], json!(vector));
        let legacy = normalize_record_severity(&json!({
            "severity": null,
            "severity_type": "cvss-3.1",
            "cvss_vector": vector,
        }));
        assert_eq!(legacy["bucket"], json!("medium"));
        assert_eq!(legacy["label"], json!("medium"));
        assert_eq!(legacy["score"], json!(5.5));
        assert_eq!(legacy["vector"], json!(vector));
        let fallback = normalize_severity(&json!({"vector": vector}));
        assert_eq!(fallback["bucket"], json!("unknown"));
        assert_eq!(fallback["label"], json!("unknown"));
        assert_eq!(fallback["score"], json!(5.5));
        assert_eq!(fallback["vector"], json!(vector));
    }

    #[test]
    fn severity_numeric_strings_band() {
        for (text, bucket) in [
            ("7.5", "high"),
            (" 9.0 ", "critical"),
            ("0", "info"),
            ("3.95", "medium"),
            ("abc", "unknown"),
            ("inf", "unknown"),
        ] {
            let normalized = normalize_severity(&Value::String(text.to_string()));
            assert_eq!(normalized["bucket"], json!(bucket), "{text}");
        }
        let text_typed = normalize_severity(&json!({"type": "text", "value": "7.5"}));
        assert_eq!(text_typed["bucket"], json!("high"));
        assert_eq!(text_typed["label"], json!("7.5"));
    }

    #[tear_pbt::test]
    fn severity_label_bucket_agreement() {
        property(severity_value_gen(), |_cx, v| {
            let normalized = normalize_severity(&v);
            let label = normalized
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("");
            let bucket = normalized
                .get("bucket")
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some(word_bucket) = bucket_for_word(&label.to_lowercase()) {
                prop_assert_eq!(bucket, word_bucket, "label-bucket-agreement");
            }
        })
        .check();
    }

    #[test]
    fn severity_filter_bucket_cases() {
        let valid: [(&str, &str); 8] = [
            ("critical", "critical"),
            (" Crit ", "critical"),
            ("High severity", "high"),
            ("none", "info"),
            ("7.5", "high"),
            ("9.9", "critical"),
            ("0", "info"),
            ("unknown", "unknown"),
        ];
        for (raw, bucket) in valid {
            assert_eq!(
                severity_filter_bucket(raw),
                Some(bucket.to_string()),
                "{raw}"
            );
        }
        for raw in ["bogus", "11", "-1", ""] {
            assert_eq!(severity_filter_bucket(raw), None, "{raw}");
        }
    }
}

#[cfg(test)]
mod api_delta_tests {
    use super::*;

    fn seeded_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(
            "CREATE TABLE findings (platform TEXT, handle TEXT, slug TEXT, data TEXT);
             CREATE TABLE programs (platform TEXT, handle TEXT, data TEXT);
             CREATE TABLE hunts (name TEXT, data TEXT);
             CREATE TABLE events (seq INTEGER PRIMARY KEY AUTOINCREMENT, program TEXT, data TEXT);
             CREATE TABLE ledger (id TEXT);
             CREATE TABLE platforms (id TEXT);",
        )
        .expect("schema");
        let findings = [
            (
                "hackerone",
                "w",
                "a",
                r#"{"state":"reportable","title":"A","severity":"critical","submitted":"2026-01-03T00:00:00Z"}"#,
            ),
            (
                "hackerone",
                "w",
                "b",
                r#"{"state":"draft","title":"B","severity":{"type":"cvss","version":"3.1","vector":"CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"},"submitted":"2026-01-05T00:00:00Z"}"#,
            ),
            (
                "hackerone",
                "w",
                "c",
                r#"{"title":"C","severity":null,"severity_type":"cvss-3.1","cvss_vector":"CVSS:3.1/AV:L/AC:L/PR:N/UI:R/S:U/C:N/I:L/A:N"}"#,
            ),
            (
                "hackerone",
                "w",
                "d",
                r#"{"state":"reportable","title":"D","severity":"low"}"#,
            ),
        ];
        for (p, h, slug, data) in findings {
            conn.execute(
                "INSERT INTO findings (platform, handle, slug, data) VALUES (?1, ?2, ?3, ?4)",
                params![p, h, slug, data],
            )
            .expect("seed finding");
        }
        conn.execute(
            "INSERT INTO hunts (name, data) VALUES (?1, ?2)",
            params!["2026-01-02-h1", r#"{"id":"h1","date":"2026-01-02","state":"open","asset":"x","program":"hackerone/w"}"#],
        )
        .expect("seed hunt");
        let events = [
            (
                "bugcrowd/acme",
                r#"{"ts":"2026-01-01T00:00:00Z","event":"finding_set","actor":"fazuh","data":{"finding":"bugcrowd/acme/slug-1"}}"#,
            ),
            (
                "hackerone/widget",
                r#"{"ts":"2026-01-02T00:00:00Z","event":"gate_check","actor":"bot","data":{"result":"PASS"}}"#,
            ),
            (
                "bugcrowd/acme",
                r#"{"ts":"2026-01-03T00:00:00Z","event":"finding_set","actor":"bot","data":{}}"#,
            ),
        ];
        for (program, data) in events {
            conn.execute(
                "INSERT INTO events (program, data) VALUES (?1, ?2)",
                params![program, data],
            )
            .expect("seed event");
        }
        conn
    }

    fn count_at(v: &Value, keys: &[&str]) -> i64 {
        keys.iter()
            .map(|k| v.get(k).and_then(Value::as_i64).unwrap_or(0))
            .sum()
    }

    #[test]
    fn overview_severity_buckets_sum_to_findings_total() {
        let conn = seeded_conn();
        let overview = build_overview(&conn).expect("overview");
        let total = overview["totals"]["findings"]
            .as_i64()
            .expect("findings total");
        assert_eq!(total, 4);
        let by_severity = &overview["findings_by_severity"];
        assert_eq!(
            count_at(
                by_severity,
                &["critical", "high", "medium", "low", "info", "unknown"]
            ),
            total
        );
        assert_eq!(by_severity["critical"].as_i64(), Some(2));
        assert_eq!(by_severity["low"].as_i64(), Some(2));
        let by_state = &overview["findings_by_state"];
        assert_eq!(
            count_at(by_state, &["reportable", "draft", "(none)"]),
            total
        );
        assert_eq!(by_state["(none)"].as_i64(), Some(1));
    }

    #[test]
    fn overview_recent_findings_newest_first_with_rowid_fallback() {
        let conn = seeded_conn();
        let overview = build_overview(&conn).expect("overview");
        let recent = overview["recent_findings"]
            .as_array()
            .expect("recent array");
        let titles: Vec<&str> = recent
            .iter()
            .map(|r| r["title"].as_str().expect("title"))
            .collect();
        // B and A carry submitted timestamps (newest first); C and D do not,
        // so they follow in rowid DESC order (D inserted after C).
        assert_eq!(titles, ["B", "A", "D", "C"]);
        assert_eq!(recent[0]["severity"]["bucket"].as_str(), Some("critical"));
        assert!(recent[0].get("submitted").is_some());
        assert!(recent[3].get("submitted").is_none());
        let hunts = overview["recent_hunts"].as_array().expect("hunts array");
        assert_eq!(hunts.len(), 1);
        assert_eq!(hunts[0]["id"].as_str(), Some("h1"));
    }

    #[test]
    fn events_filters_trailing_program_and_totals() {
        let conn = seeded_conn();
        let none: Option<String> = None;
        let (items, total) = query_events(&conn, &none, &[], &[], true, 50, 0).expect("all events");
        assert_eq!(total, 3);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["seq"].as_i64(), Some(3)); // newest first

        let by_event = vec!["finding_set".to_string()];
        let (items, total) =
            query_events(&conn, &none, &by_event, &[], true, 50, 0).expect("by event");
        assert_eq!(total, 2);
        assert_eq!(items.len(), 2);

        // Multiple event/actor values OR together.
        let multi = vec!["finding_set".to_string(), "gate_check".to_string()];
        let (_, total) = query_events(&conn, &none, &multi, &[], true, 50, 0).expect("multi event");
        assert_eq!(total, 3);
        let actors = vec!["fazuh".to_string(), "bot".to_string()];
        let (_, total) =
            query_events(&conn, &none, &[], &actors, true, 50, 0).expect("multi actor");
        assert_eq!(total, 3);
        let (_, total) =
            query_events(&conn, &none, &[], &actors[..1], true, 50, 0).expect("actor slice");
        assert_eq!(total, 1);

        // seq direction is honoured.
        let (items, _) = query_events(&conn, &none, &[], &[], false, 50, 0).expect("seq asc");
        assert_eq!(items[0]["seq"].as_i64(), Some(1));

        // Trailing-segment program match (no slash in filter).
        let trailing = Some("acme".to_string());
        let (items, total) =
            query_events(&conn, &trailing, &[], &[], true, 50, 0).expect("trailing");
        assert_eq!(total, 2);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["program"].as_str(), Some("bugcrowd/acme"));
        assert_eq!(items[0]["finding"], Value::Null);

        // Exact program + actor compose; finding ref projects from payload.
        let exact = Some("bugcrowd/acme".to_string());
        let actor = vec!["fazuh".to_string()];
        let (items, total) =
            query_events(&conn, &exact, &[], &actor, true, 50, 0).expect("exact+actor");
        assert_eq!(total, 1);
        assert_eq!(items[0]["finding"].as_str(), Some("bugcrowd/acme/slug-1"));
        assert_eq!(
            items[0]["data"]["finding"].as_str(),
            Some("bugcrowd/acme/slug-1")
        );

        // Paging keeps the filtered total.
        let (items, total) = query_events(&conn, &none, &by_event, &[], true, 1, 1).expect("paged");
        assert_eq!(total, 2);
        assert_eq!(items.len(), 1);
    }
    fn series_sum(points: &Value) -> i64 {
        points
            .as_array()
            .expect("points array")
            .iter()
            .map(|p| p["count"].as_i64().unwrap_or(0))
            .sum()
    }

    #[test]
    fn overview_time_series_windows_and_coverage() {
        let conn = seeded_conn();
        let overview = build_overview(&conn).expect("overview");
        let series = &overview["series"];

        let events = &series["events_per_day"];
        assert_eq!(events["dated"].as_i64(), Some(3));
        assert_eq!(events["total_records"].as_i64(), Some(3));
        let points = events["points"].as_array().expect("events points");
        assert_eq!(points.len(), 30);
        assert_eq!(points[0]["date"].as_str(), Some("2025-12-05"));
        assert_eq!(points[0]["count"].as_i64(), Some(0));
        assert_eq!(points[29]["date"].as_str(), Some("2026-01-03"));
        assert_eq!(points[29]["count"].as_i64(), Some(1));
        assert_eq!(series_sum(&events["points"]), 3);

        let findings = &series["findings_submitted_per_day"];
        assert_eq!(findings["dated"].as_i64(), Some(2));
        assert_eq!(findings["total_records"].as_i64(), Some(4));
        let points = findings["points"].as_array().expect("findings points");
        assert_eq!(points.len(), 30);
        assert_eq!(points[29]["date"].as_str(), Some("2026-01-05"));
        assert_eq!(series_sum(&findings["points"]), 2);

        let hunts = &series["hunts_per_day"];
        assert_eq!(hunts["dated"].as_i64(), Some(1));
        assert_eq!(hunts["total_records"].as_i64(), Some(1));
        let points = hunts["points"].as_array().expect("hunts points");
        assert_eq!(points.len(), 30);
        assert_eq!(points[29]["date"].as_str(), Some("2026-01-02"));
        assert_eq!(series_sum(&hunts["points"]), 1);
    }
}

#[cfg(test)]
mod query_tests {
    use super::*;

    #[test]
    fn query_map_keeps_repeats_splits_commas_and_keeps_last_wins_get() {
        let q = parse_query(
            "/api/findings?state=open&state=draft&severity=high,low%20&q=a%2Cb&empty=&flag",
        );
        assert_eq!(q.get("state"), Some("draft"), "get keeps last-wins");
        assert_eq!(q.get_all("state"), vec!["open", "draft"]);
        assert_eq!(q.get_all("severity"), vec!["high", "low"], "trimmed");
        assert_eq!(q.get("q"), Some("a,b"), "get does not split commas");
        assert_eq!(q.get_all("q"), vec!["a", "b"]);
        assert!(q.get_all("empty").is_empty());
        assert!(q.contains_key("empty"));
        assert!(q.contains_key("flag"));
        assert_eq!(q.get("missing"), None);
    }

    #[test]
    fn query_map_deduplicates_and_preserves_order() {
        let q = parse_query("?tag=web&tag=api,web&tag=%20api%20");
        assert_eq!(q.get_all("tag"), vec!["web", "api"]);
    }

    #[test]
    fn sort_only_accepts_whitelisted_columns_and_directions() {
        let ok = parse_query("?sort=SEVERITY&dir=DESC");
        assert_eq!(
            parse_sort(&ok, &["severity", "state"], ("state", false)).unwrap(),
            ("severity", true)
        );
        let default = parse_query("");
        assert_eq!(
            parse_sort(&default, &["severity"], ("severity", false)).unwrap(),
            ("severity", false)
        );
        let default_desc = parse_query("?sort=date");
        assert_eq!(
            parse_sort(&default_desc, &["date"], ("date", true)).unwrap(),
            ("date", true)
        );
        let bad_col = parse_query("?sort=id");
        assert!(parse_sort(&bad_col, &["severity"], ("severity", false)).is_err());
        let bad_dir = parse_query("?sort=severity&dir=sideways");
        assert!(parse_sort(&bad_dir, &["severity"], ("severity", false)).is_err());
    }

    #[test]
    fn severity_rank_orders_critical_first_and_unknown_last() {
        let order = ["unknown", "info", "low", "medium", "high", "critical"];
        for pair in order.windows(2) {
            assert!(severity_rank(pair[0]) < severity_rank(pair[1]), "{pair:?}");
        }
        assert_eq!(severity_rank("bogus"), severity_rank("unknown"));
    }
}
