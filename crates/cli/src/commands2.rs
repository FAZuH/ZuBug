use serde_json::{Map, Value};
use zb_core::review::{latest_round, verdict_token, VIDEO_REVIEWS};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::confined::{read_text_within, read_within};
use crate::record_files::require_own_git_dir;
use crate::record_files::{make_record_dir, require_record_dir};
use crate::commands::program_ref_matches;
use crate::git::Repo;
use crate::history::{commit_new_finding, finding_git_init, FINDING_FILES};
use crate::git::git_line;
use crate::net::*;
use crate::secrets::{redact, refuse_secrets};
use crate::store::*;
use crate::util::*;

fn opt_str(v: &Option<String>) -> Value {
    match v {
        Some(s) => Value::String(s.clone()),
        None => Value::Null,
    }
}

fn has_report_id(record: &Value) -> bool {
    record
        .get("report_id")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

fn severity_kind(record: &Value) -> &str {
    match record.get("severity_type").and_then(|v| v.as_str()) {
        Some(s) if s.starts_with("cvss-") => s,
        _ => "text",
    }
}

fn canonicalize_typed_severity(record: &mut Value) -> Res<()> {
    let Some(obj) = record
        .get_mut("severity")
        .and_then(|value| value.as_object_mut())
    else {
        return Ok(());
    };
    let kind = obj
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let keep: &[&str] = match kind.as_str() {
        "cvss" => &["type", "version", "vector", "uncertain", "note"],
        "vendor" => &[
            "type",
            "vendor",
            "label",
            "min_label",
            "max_label",
            "source",
            "note",
        ],
        "text" => &["type", "value", "note"],
        _ => return Ok(()),
    };
    // Drop fields that belong to another severity type, but keep unknown
    // keys so validation can refuse them (a stored score must never be
    // silently pruned away).
    for key in [
        "version",
        "vector",
        "uncertain",
        "vendor",
        "label",
        "min_label",
        "max_label",
        "source",
        "value",
    ] {
        if !keep.contains(&key) {
            obj.remove(key);
        }
    }
    if kind != "cvss" {
        return Ok(());
    }
    let version = match obj.get("version") {
        Some(Value::String(version)) => version.clone(),
        _ => return Ok(()),
    };
    if let Some(Value::String(vector)) = obj.get("vector").cloned() {
        let canonical = crate::cvss::canonical_for_version(&vector, &version)?;
        obj.insert("vector".to_string(), Value::String(canonical));
    }
    let Some(Value::Object(uncertain)) = obj.get("uncertain").cloned() else {
        return Ok(());
    };
    let mut sorted: Vec<(String, Value)> = uncertain.into_iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut canonical_map = Map::new();
    for (name, value) in sorted {
        let metric = crate::cvss::canonical_metric(&version, &name).ok_or_else(|| {
            format!(
                "finding: severity.uncertain.{} is not a CVSS {} metric",
                name_text_str(&name),
                version
            )
        })?;
        let allowed = crate::cvss::metric_values(&version, metric).unwrap_or(&[]);
        let Some(items) = value.as_array() else {
            return zb_err(format!(
                "finding: severity.uncertain.{} must be a list of values",
                metric
            ));
        };
        let mut values: Vec<Value> = vec![];
        for item in items {
            let Some(text) = item.as_str() else {
                return zb_err(format!(
                    "finding: severity.uncertain.{} values must be strings",
                    metric
                ));
            };
            let canonical = crate::cvss::canonical_metric_value(&version, metric, text)
                .ok_or_else(|| {
                    format!(
                        "finding: severity.uncertain.{}: {} is not one of {}",
                        metric,
                        name_text_str(text),
                        allowed.join(", ")
                    )
                })?;
            values.push(Value::String(canonical.to_string()));
        }
        canonical_map.insert(metric.to_string(), Value::Array(values));
    }
    obj.insert("uncertain".to_string(), Value::Object(canonical_map));
    Ok(())
}
fn relative_link_target(from_dir: &Path, target: &Path) -> PathBuf {
    let from: Vec<_> = from_dir.components().collect();
    let to: Vec<_> = target.components().collect();
    let mut common = 0;
    while common < from.len().min(to.len()) && from[common] == to[common] {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for comp in &to[common..] {
        out.push(comp.as_os_str());
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

#[derive(Default)]
pub struct FindingParams {
    pub path_arg: Option<String>,
    pub reference: Option<String>,
    pub title: Option<String>,
    pub hunt: Option<String>,
    pub state: Option<String>,
    pub asset: Option<String>,
    pub kv: Vec<String>,
    pub files: Vec<String>,
    pub own_files: bool,
    /// Read `files` from the finding folder and keep them inside it.
    pub in_finding: bool,
    pub program_filter: Option<String>,
    pub state_filter: Option<String>,
    pub as_json: bool,
    pub with_report_id: bool,
    pub without_report_id: bool,
    pub severity_filter: Option<String>,
    pub asset_filter: Option<String>,
    pub sort: Option<String>,
    pub ready: bool,
    pub with_price: bool,
    pub group_by: Option<String>,
    pub search_text: Option<String>,
    pub in_scope: Option<String>,
    pub max_hits: Option<i64>,
    pub apply: bool,
}

fn explicit_stage_hash_blocks(amap: &Map<String, Value>) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for block in ["compliance", "report", "poc", "draft_receipt", "video"] {
        let leaf = format!("{}.view_sha256", block);
        let wholesale = amap
            .get(block)
            .and_then(|v| v.as_object())
            .map(|o| o.contains_key("view_sha256"))
            .unwrap_or(false);
        if wholesale || amap.contains_key(&leaf) {
            out.push(block);
        }
    }
    out
}

const COMMIT_KINDS: &[&str] = &["form", "notes", "video"];

fn resolve_commit_title(kind: &str, round: Option<i64>, title: Option<String>) -> Res<String> {
    let default_subject = match kind {
        "form" => "form: update FORM.md".to_string(),
        "notes" => "notes: update NOTES.md".to_string(),
        "video" => format!("video: v{}", round.unwrap_or(1)),
        _ => {
            return zb_err(format!(
                "finding commit: --kind must be {}, got '{}'",
                COMMIT_KINDS.join("|"),
                kind
            ))
        }
    };
    let Some(given) = title else {
        return Ok(default_subject);
    };
    let given = given.trim();
    if given.is_empty() {
        return zb_err("finding commit: --title must not be empty");
    }
    if given.contains('\n') || given.contains('\r') {
        return zb_err("finding commit: --title must be a single line");
    }
    let text = if let Some((head, rest)) = given.split_once(':') {
        let head = head.trim();
        let head_lower = head.to_lowercase();
        if head_lower == kind {
            let rest = rest.trim();
            if rest.is_empty() {
                return zb_err("finding commit: --title text after prefix must not be empty");
            }
            rest.to_string()
        } else if COMMIT_KINDS.contains(&head_lower.as_str()) {
            return zb_err(format!(
                "finding commit: --title prefix '{}:' does not match --kind '{}'",
                head, kind
            ));
        } else {
            given.to_string()
        }
    } else {
        given.to_string()
    };
    Ok(format!("{}: {}", kind, text))
}

fn resolve_video_round(dir: &Path, round: Option<i64>) -> Res<i64> {
    if let Some(n) = round {
        if n < 1 {
            return zb_err(format!("finding commit: --round must be >= 1, got {}", n));
        }
        return Ok(n);
    }
    if git_line(dir, &["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        return Ok(1);
    }
    let log = git_line(dir, &["log", "--format=%s"])?;
    let mut max_seen: i64 = 0;
    for subject in log.lines() {
        let Some(rest) = subject.strip_prefix("video: v") else {
            continue;
        };
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        if let Ok(n) = digits.parse::<i64>() {
            max_seen = max_seen.max(n);
        }
    }
    Ok(max_seen + 1)
}

pub fn cmd_finding_commit(
    store: &Store,
    reference: &str,
    kind: &str,
    round: Option<i64>,
    title: Option<String>,
    note: Option<String>,
) -> Res<i32> {
    if !COMMIT_KINDS.contains(&kind) {
        return zb_err(format!(
            "finding commit: --kind must be {}, got '{}'",
            COMMIT_KINDS.join("|"),
            kind
        ));
    }
    if round.is_some() && kind != "video" {
        return zb_err(format!(
            "finding commit: --round is only valid with --kind video (got --kind {})",
            kind
        ));
    }
    if let Some(n) = &note {
        if n.trim().is_empty() {
            return zb_err("finding commit: --note must not be empty");
        }
        if n.contains('\n') || n.contains('\r') {
            return zb_err("finding commit: --note must be a single line");
        }
    }
    let (dir, record) = store.load_finding(reference)?;
    require_own_git_dir(&dir)?;
    if !dir.join(".git").exists() {
        return zb_err(format!(
            "finding {} is not a git repository ({}); run: zb finding git-init {}",
            reference,
            dir.display(),
            reference
        ));
    }
    let backups = crate::git::form_backup_files(&dir);
    if !backups.is_empty() {
        return zb_err(format!(
            "finding commit: refusing to commit with FORM backup file present: {} (history is git log -p FORM.md)",
            backups.join(", ")
        ));
    }
    let repo = Repo::lock(store, &dir)?;
    // Only a form commit needs the form: an unreportable candidate never gets one.
    let pin_line = if kind == "form" || dir.join("FORM.md").exists() {
        let pin = crate::stages::form_pin(&dir)?;
        Some(format!(
            "form-pin: {}:{}",
            get_str_or_empty(&pin, "kind"),
            get_str_or_empty(&pin, "value")
        ))
    } else {
        None
    };
    let round_v = if kind == "video" {
        Some(resolve_video_round(&dir, round)?)
    } else {
        None
    };
    let subject = resolve_commit_title(kind, round_v, title)?;
    let staged = repo.stage(&FINDING_FILES)?;
    if staged.is_empty() {
        return zb_err("finding commit: nothing staged after add; refusing empty commit");
    }
    let finding_ref = format!(
        "{}/{}",
        get_str_or_empty(&record, "program"),
        get_str_or_empty(&record, "id")
    );
    let mut body_lines = vec![
        format!("kind: {}", kind),
        format!("finding: {}", finding_ref),
    ];
    body_lines.extend(pin_line);
    let names: Vec<_> = staged.iter().map(|p| String::from_utf8_lossy(p)).collect();
    body_lines.push(format!("files: {}", names.join(", ")));
    if let Some(n) = round_v {
        body_lines.push(format!("round: v{}", n));
    }
    if let Some(n) = &note {
        let text = n.trim();
        if !text.is_empty() {
            body_lines.push(format!("note: {}", text));
        }
    }
    repo.commit(&staged, &subject, &body_lines.join("\n"))?;
    let short = git_line(&dir, &["rev-parse", "--short", "HEAD"])?;
    println!("{}", short);
    Ok(0)
}

fn resolve_local_finding_dir(store: &Store, reference: &str) -> Res<(PathBuf, String)> {
    match store.load_finding(reference) {
        Ok((path, record)) => {
            let dir = path.clone();
            let program = get_str_or_empty(&record, "program");
            let id = get_str_or_empty(&record, "id");
            let canonical = if !program.is_empty() && !id.is_empty() {
                format!("{}/{}", program, id)
            } else {
                reference.to_string()
            };
            Ok((dir, canonical))
        }
        Err(first) => match split_finding_path(reference) {
            Ok((platform, handle, slug)) => {
                let dir = store.finding_dir(&platform, &handle, &slug)?;
                require_record_dir(store, &dir)?;
                Ok((dir, reference.to_string()))
            }
            Err(_) => Err(first),
        },
    }
}

fn canonical_finding_ref(dir: &Path) -> Res<String> {
    let parts: Vec<String> = dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let n = parts.len();
    if n < 3 {
        return zb_err(format!(
            "finding directory is not under findings/<platform>/<handle>/<slug>: {}",
            dir.display()
        ));
    }
    Ok(parts[n - 3..].join("/"))
}

fn normalize_git_origin(raw: &str) -> Res<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return zb_err(
            "invalid git endpoint URL: value is empty (expected an http:// or https:// origin)",
        );
    }
    let origin = zb_http::parse_origin(trimmed).map_err(|e| {
        format!(
            "invalid git endpoint URL: {} (expected an http:// or https:// origin)",
            e
        )
    })?;
    Ok(origin.normalized())
}

fn default_git_origin(store: &Store) -> Res<String> {
    let config = crate::misc::load_config(store)?;
    let server = config.get("server");
    if let Some(origin) = server.and_then(|s| s.get("origin")) {
        let raw = origin.as_str().ok_or_else(|| {
            "config.json: server.origin must be an http:// or https:// origin string".to_string()
        })?;
        return zb_http::parse_origin(raw)
            .map(|origin| origin.normalized())
            .map_err(|e| format!("config.json: server.origin: {}", e));
    }
    let bind = server
        .and_then(|s| s.get("bind"))
        .and_then(|v| v.as_str())
        .unwrap_or("127.0.0.1");
    let port = server
        .and_then(|s| s.get("port"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if port <= 0 {
        return zb_err(
            "zb serve has no fixed port (server.port is 0 or unset); set it with zb config set server.port=8765 or set server.origin, or pass --url http://HOST:PORT",
        );
    }
    let host = if bind == "0.0.0.0" {
        "127.0.0.1".to_string()
    } else if bind == "::" {
        "[::1]".to_string()
    } else if bind.contains(':') {
        format!("[{}]", bind)
    } else {
        bind.to_string()
    };
    Ok(format!("http://{}:{}", host, port))
}

pub fn cmd_finding_remote(store: &Store, reference: &str, url: Option<String>) -> Res<i32> {
    let dir = store.resolve_finding(reference)?;
    if !dir.join(".git").exists() {
        return zb_err(format!(
            "finding {} is not a git repository ({}); run: zb finding git-init {}",
            reference,
            dir.display(),
            reference
        ));
    }
    let canonical = canonical_finding_ref(&dir)?;
    let origin = match url {
        Some(url) => normalize_git_origin(&url)?,
        None => default_git_origin(store)?,
    };
    println!("{}/git/{}", origin, canonical);
    Ok(0)
}

fn print_ahead_behind(dir: &Path, name: &str) -> Res<()> {
    let branch = git_line(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap_or_else(|_| "HEAD".to_string());
    let remote_ref = format!("refs/remotes/{}/{}", name, branch);
    if git_line(dir, &["rev-parse", "--verify", "-q", &remote_ref]).is_err() {
        println!(
            "ahead/behind vs {}/{}: unknown (no remote ref)",
            name, branch
        );
        return Ok(());
    }
    let counts = git_line(
        dir,
        &[
            "rev-list",
            "--left-right",
            "--count",
            &format!("HEAD...{}", remote_ref),
        ],
    )?;
    let parts: Vec<&str> = counts.split_whitespace().collect();
    println!(
        "ahead/behind vs {}/{}: {}/{}",
        name,
        branch,
        parts.first().copied().unwrap_or("?"),
        parts.get(1).copied().unwrap_or("?")
    );
    Ok(())
}

pub(crate) fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | '=' | ':' | ',')
        })
    {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn git_credential_helper() -> Res<String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate the zb executable: {}", os_error_text(&e)))?;
    let stable = crate::mcp_connect::stable_exe_path_for_connect(&exe);
    Ok(format!(
        "!{} auth git-credential",
        shell_quote(&stable.to_string_lossy())
    ))
}

fn run_git_with_credential(dir: &Path, helper: &str, args: &[&str]) -> Res<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .arg("-c")
        .arg(format!("credential.helper={}", helper))
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "git is not installed".to_string()
            } else {
                format!("git {} failed: {}", args.join(" "), os_error_text(&e))
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = stderr.trim();
        let detail = if detail.is_empty() {
            stdout.trim()
        } else {
            detail
        };
        return zb_err(format!(
            "git {} failed (exit {}): {}",
            args.join(" "),
            output.status,
            detail
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn ensure_repo_credential_helper(dir: &Path, helper: &str) -> Res<()> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["config", "--local", "--get-all", "credential.helper"])
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "git is not installed".to_string()
            } else {
                os_error_text(&e)
            }
        })?;
    if output.status.success() {
        let existing = String::from_utf8_lossy(&output.stdout);
        if existing.lines().any(|line| line.trim_end() == helper) {
            return Ok(());
        }
    }
    git_line(
        dir,
        &["config", "--local", "--add", "credential.helper", helper],
    )?;
    Ok(())
}

fn sync_endpoint_failure(what: &str, origin: &str, detail: &str) -> String {
    format!(
        "sync-setup: {} {}: {}; remedy: check that zb serve is running and reachable at {} and that the saved credential matches the server token (run: zb auth login --url {})",
        what, origin, detail, origin, origin
    )
}

pub fn cmd_finding_sync_setup(
    store: &Store,
    reference: &str,
    remote_name: Option<String>,
    url: Option<String>,
) -> Res<i32> {
    let (dir, canonical_ref) = resolve_local_finding_dir(store, reference)?;
    require_own_git_dir(&dir)?;
    let name = remote_name.unwrap_or_else(|| "host".to_string());
    check_component("remote name", &name)?;
    let origin = match url {
        Some(url) => normalize_git_origin(&url)?,
        None => default_git_origin(store)?,
    };
    let key = zb_http::parse_origin(&origin)?.key();
    match crate::auth::saved_token(&key)? {
        Some(token) if token.is_empty() || token.chars().any(|c| c.is_control()) => {
            return zb_err(format!(
                "sync-setup: saved credential for {} is malformed; run: zb auth login --url {}",
                key, origin
            ));
        }
        Some(_) => {}
        None => {
            return zb_err(format!(
                "sync-setup: no saved credential for {}; run: zb auth login --url {}",
                origin, origin
            ));
        }
    }
    let helper = git_credential_helper()?;
    let endpoint = format!("{}/git/{}", origin, canonical_ref);
    run_git_with_credential(&store.root, &helper, &["ls-remote", &endpoint, "HEAD"])
        .map_err(|e| sync_endpoint_failure("cannot reach git endpoint", &origin, &e))?;
    if dir.join(".git").exists() {
        match git_line(&dir, &["remote", "get-url", &name]) {
            Ok(existing) => {
                if existing.trim() != endpoint {
                    return zb_err(format!(
                        "sync-setup: remote '{}' already points to {} (wanted {}); refusing to overwrite — remove it first: git remote remove {}",
                        name,
                        existing.trim(),
                        endpoint,
                        name
                    ));
                }
            }
            Err(_) => {
                git_line(&dir, &["remote", "add", &name, &endpoint])?;
            }
        }
        run_git_with_credential(&dir, &helper, &["fetch", &name])
            .map_err(|e| sync_endpoint_failure("cannot fetch from git endpoint", &origin, &e))?;
        ensure_repo_credential_helper(&dir, &helper)?;
        println!("remote {} -> {}", name, endpoint);
        print_ahead_behind(&dir, &name)?;
    } else if dir.exists()
        && std::fs::read_dir(&dir)
            .map(|mut it| it.next().is_some())
            .unwrap_or(false)
    {
        return zb_err(format!(
            "sync-setup: {} exists but is not a git repository (legacy rsync copy?); move it aside and re-run sync-setup to clone fresh: mv {} {}.pre-sync",
            dir.display(),
            dir.display(),
            dir.display()
        ));
    } else {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| os_error_text(&e))?;
        }
        let anchor = dir.parent().unwrap_or(&store.root);
        run_git_with_credential(
            anchor,
            &helper,
            &["clone", &endpoint, &dir.display().to_string()],
        )
        .map_err(|e| sync_endpoint_failure("cannot clone from git endpoint", &origin, &e))?;
        if name != "origin" {
            git_line(&dir, &["remote", "rename", "origin", &name])?;
        }
        ensure_repo_credential_helper(&dir, &helper)?;
        println!("cloned {} -> {} (remote {})", endpoint, dir.display(), name);
    }
    Ok(0)
}

const SEVERITY_LEVELS: &[&str] = crate::severity::LEVELS;
const SORT_KEYS: &[&str] = &["ref", "severity", "state", "program"];
const READY_STATES: &[&str] = &["reportable", "verified", "poc_verified"];
const STATS_GROUPS: &[&str] = &["severity", "state", "program", "program,severity"];
const SEARCH_IN_VALUES: &[&str] = &["meta", "reports"];
const SEARCH_DEFAULT_MAX_HITS: i64 = 100;
const SEARCH_TEXT_MAX_HITS: i64 = 10;
const SEARCH_MAX_RECORD_BYTES: usize = 2 * 1024 * 1024;
const SEARCH_SUMMARY_MAX_CHARS: usize = 120;

const FINDING_SEARCH_FIELDS: &[&str] = &[
    "id",
    "program",
    "title",
    "state",
    "hunt",
    "asset",
    "cwe",
    "severity",
    "severity_raw",
    "severity_type",
    "cvss_vector",
    "risk",
    "report_id",
    "duplicate_of",
    "submitted",
    "closed",
    "payout",
    "fingerprint",
    "flags",
];

fn finding_key(record: &Value) -> String {
    format!(
        "{}/{}",
        get_str_or_empty(record, "program"),
        get_str_or_empty(record, "id")
    )
}

fn load_finding_records(store: &Store) -> Res<Vec<Value>> {
    store.list_records("finding")
}

fn severity_rank(level: &str) -> usize {
    SEVERITY_LEVELS
        .iter()
        .position(|l| *l == level)
        .unwrap_or(SEVERITY_LEVELS.len())
}

/// Derived severity level for filters, sorts and stats. Malformed severity
/// data degrades to `unknown` here so one bad record never hides the rest;
/// `zb doctor` reports it.
fn derived_level(record: &Value) -> String {
    crate::severity::view(record)
        .map(|view| view.level)
        .unwrap_or_else(|_| "unknown".to_string())
}

fn derived_fields(record: &Value) -> (Value, Value, Option<Value>) {
    match crate::severity::view(record) {
        Ok(view) => {
            let derived = record
                .get("severity")
                .map(|v| v.is_object())
                .unwrap_or(false)
                .then(|| view.derived_json());
            (view.score, view.band, derived)
        }
        Err(_) => (Value::Null, Value::Null, None),
    }
}

fn sort_findings(records: &mut [Value], order: &str) {
    records.sort_by_cached_key(|r| {
        let reference = finding_key(r);
        let primary = match order {
            "severity" => format!("{:02}", severity_rank(&derived_level(r))),
            "state" => get_str_or_empty(r, "state"),
            "program" => get_str_or_empty(r, "program"),
            _ => String::new(),
        };
        (primary, reference)
    });
}

const REVIEW_DEFAULT_LIMIT: i64 = 6;
const REVIEW_MAX_LIMIT: i64 = 20;
const REVIEW_FLAG_PATTERNS: &[&str] = &["duplicate", "closed", "submitted"];

struct ReviewCandidate {
    reference: String,
    haystack: String,
    severity_score: f64,
    price_high: f64,
    item: Value,
}

fn review_number(value: Option<&Value>) -> Value {
    match value {
        Some(v) if v.is_number() => v.clone(),
        _ => Value::Null,
    }
}

fn review_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn review_legacy(record: &Value) -> bool {
    match record.get("legacy") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        _ => true,
    }
}

fn review_is_candidate(record: &Value) -> bool {
    let state = get_str_or_empty(record, "state");
    if !READY_STATES.contains(&state.as_str()) || has_report_id(record) {
        return false;
    }
    if matches!(state.as_str(), "closed" | "submitted" | "duplicate") {
        return false;
    }
    for key in ["submitted", "closed", "duplicate_of"] {
        if value_is_truthy(record.get(key)) {
            return false;
        }
    }
    if review_legacy(record) {
        return false;
    }
    if let Some(Value::Array(flags)) = record.get("flags") {
        for flag in flags {
            let text = flag
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| compact_json(flag))
                .to_lowercase();
            if REVIEW_FLAG_PATTERNS.iter().any(|pattern| text.contains(pattern)) {
                return false;
            }
        }
    }
    !get_str_or_empty(record, "id").is_empty()
}

fn review_candidate(record: &Value, price: &Value) -> Option<ReviewCandidate> {
    let reference = get_str(record, "id")?;
    if reference.is_empty() {
        return None;
    }
    let title = review_string(record.get("title")).unwrap_or_else(|| reference.clone());
    let program = get_str_or_empty(record, "program");
    let state = get_str_or_empty(record, "state");
    let view = crate::severity::view(record).ok();
    let band = view.as_ref().map(|v| v.band.clone()).unwrap_or(Value::Null);
    let view_score = view.as_ref().map(|v| v.score.clone()).unwrap_or(Value::Null);
    let severity_score = if view_score.is_number() {
        view_score
    } else {
        review_number(price.pointer("/severity/score"))
    };
    let severity_label = review_string(Some(&band))
        .or_else(|| review_string(price.get("effective_severity")))
        .or_else(|| review_string(price.pointer("/severity/level")))
        .or_else(|| review_string(record.get("severity")))
        .unwrap_or_else(|| "unknown".to_string());
    let price_band = price.get("band");
    let price_currency = review_string(price_band.and_then(|b| b.get("currency")));
    let price_low = review_number(price_band.and_then(|b| b.get("low")));
    let price_high = review_number(price_band.and_then(|b| b.get("high")));
    let price_tier = review_string(price.get("tier"));
    let haystack = vec![
        reference.clone(),
        title.clone(),
        program.clone(),
        state.clone(),
        severity_label.clone(),
    ]
    .join(" ")
    .to_lowercase();
    let item = make_obj(vec![
        ("ref", Value::String(reference.clone())),
        ("title", Value::String(title)),
        ("program", Value::String(program)),
        ("state", Value::String(state)),
        ("severityLabel", Value::String(severity_label)),
        ("severityScore", severity_score.clone()),
        (
            "priceCurrency",
            price_currency
                .map(Value::String)
                .unwrap_or(Value::Null),
        ),
        ("priceLow", price_low.clone()),
        ("priceHigh", price_high.clone()),
        (
            "priceTier",
            price_tier.map(Value::String).unwrap_or(Value::Null),
        ),
    ]);
    Some(ReviewCandidate {
        reference,
        haystack,
        severity_score: severity_score.as_f64().unwrap_or(-1.0),
        price_high: price_high.as_f64().unwrap_or(-1.0),
        item,
    })
}

fn review_band_text(item: &Value) -> String {
    let tier = item
        .get("priceTier")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|t| format!(" ({})", t))
        .unwrap_or_default();
    let low = item.get("priceLow").filter(|v| v.is_number());
    let high = item.get("priceHigh").filter(|v| v.is_number());
    let (Some(lo), Some(hi)) = (low.or(high), high.or(low)) else {
        return format!("unknown{}", tier);
    };
    let currency = item
        .get("priceCurrency")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|c| format!("{} ", c))
        .unwrap_or_default();
    let lo_text = lo.to_string();
    let hi_text = hi.to_string();
    let band = if lo.as_f64() == hi.as_f64() {
        format!("{}{}", currency, lo_text)
    } else {
        format!("{}{}–{}", currency, lo_text, hi_text)
    };
    format!("{}{}", band, tier)
}

/// `finding review`: read-only candidate list for picking a finding to review.
pub fn cmd_finding_review(
    store: &Store,
    query: Option<String>,
    limit: Option<i64>,
    as_json: bool,
) -> Res<i32> {
    let query = query.map(|q| q.trim().to_string()).unwrap_or_default();
    let limit = limit
        .unwrap_or(REVIEW_DEFAULT_LIMIT)
        .clamp(1, REVIEW_MAX_LIMIT);
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_lowercase())
        .collect();
    let records = load_finding_records(store)?;
    let mut candidates: Vec<ReviewCandidate> = Vec::new();
    for record in &records {
        if !review_is_candidate(record) {
            continue;
        }
        let price = crate::price::resolve_price(store, record);
        let Some(candidate) = review_candidate(record, &price) else {
            continue;
        };
        if !tokens.iter().all(|token| candidate.haystack.contains(token)) {
            continue;
        }
        candidates.push(candidate);
    }
    candidates.sort_by(|a, b| {
        b.severity_score
            .partial_cmp(&a.severity_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.price_high
                    .partial_cmp(&a.price_high)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.reference.cmp(&b.reference))
    });
    let total = candidates.len();
    let shown = candidates.len().min(limit as usize);
    candidates.truncate(limit as usize);
    let items: Vec<Value> = candidates.into_iter().map(|c| c.item).collect();
    let payload = make_obj(vec![
        ("query", Value::String(query.clone())),
        ("total", Value::from(total)),
        ("shown", Value::from(shown)),
        ("items", Value::Array(items.clone())),
    ]);
    if as_json {
        print_json(&payload);
        return Ok(0);
    }
    if items.is_empty() {
        if query.is_empty() {
            println!("No ZuBug findings candidates ({} ready).", total);
        } else {
            println!(
                "No ZuBug findings candidates match \"{}\" ({} ready).",
                query, total
            );
        }
        return Ok(0);
    }
    println!(
        "ZuBug findings candidates{}: showing {} of {}.",
        if query.is_empty() {
            String::new()
        } else {
            format!(" for \"{}\"", query)
        },
        shown,
        total
    );
    for (index, item) in items.iter().enumerate() {
        let severity = match item.get("severityScore").filter(|v| v.is_number()) {
            Some(score) => format!(
                "{} {}",
                item.get("severityLabel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown"),
                score
            ),
            None => item
                .get("severityLabel")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string(),
        };
        println!(
            "{}. [{}] {} — {} · {} · severity {} · payout {}",
            index + 1,
            item.get("ref").and_then(|v| v.as_str()).unwrap_or(""),
            item.get("title").and_then(|v| v.as_str()).unwrap_or(""),
            item.get("program").and_then(|v| v.as_str()).unwrap_or(""),
            item.get("state").and_then(|v| v.as_str()).unwrap_or(""),
            severity,
            review_band_text(item)
        );
    }
    Ok(0)
}

/// `finding price`: resolve one or more findings with the same resolver as
/// `list --with-price`. JSON is the bare resolution for one ref and an array
/// with `ref` added for several; text is `ref<TAB>price`.
pub fn cmd_finding_price(store: &Store, refs: &[String], as_json: bool) -> Res<i32> {
    let mut resolutions: Vec<Value> = Vec::new();
    for reference in refs {
        let (_, record) = store.load_finding(reference)?;
        let mut price = crate::price::resolve_price(store, &record);
        if as_json && refs.len() > 1 {
            let mut with_ref = Map::new();
            with_ref.insert("ref".to_string(), Value::String(reference.clone()));
            if let Some(obj) = price.as_object() {
                for (key, value) in obj {
                    with_ref.insert(key.clone(), value.clone());
                }
            }
            price = Value::Object(with_ref);
        }
        resolutions.push(price);
    }
    if as_json {
        if resolutions.len() == 1 {
            print_json(&resolutions[0]);
        } else {
            print_json(&Value::Array(resolutions));
        }
    } else {
        for (reference, price) in refs.iter().zip(resolutions.iter()) {
            println!("{}\t{}", reference, crate::price::price_text(price));
        }
    }
    Ok(0)
}

fn cmd_finding_stats(store: &Store, group_by: &str, as_json: bool) -> Res<i32> {
    if !STATS_GROUPS.contains(&group_by) {
        return zb_err(format!(
            "finding stats: --group-by must be one of {}, got '{}'",
            STATS_GROUPS.join("|"),
            group_by
        ));
    }
    let fields: Vec<&str> = group_by.split(',').collect();
    let records = load_finding_records(store)?;
    let mut buckets: BTreeMap<Vec<String>, usize> = BTreeMap::new();
    for record in &records {
        let key: Vec<String> = fields
            .iter()
            .map(|field| match *field {
                "severity" => derived_level(record),
                "state" => {
                    let state = get_str_or_empty(record, "state");
                    if state.is_empty() {
                        "unknown".to_string()
                    } else {
                        state
                    }
                }
                "program" => {
                    let program = get_str_or_empty(record, "program");
                    if program.is_empty() {
                        "unknown".to_string()
                    } else {
                        program
                    }
                }
                _ => unreachable!(),
            })
            .collect();
        *buckets.entry(key).or_insert(0) += 1;
    }
    let mut entries: Vec<(Vec<String>, usize)> = buckets.into_iter().collect();
    entries.sort_by(|a, b| {
        for (index, field) in fields.iter().enumerate() {
            let order = if *field == "severity" {
                severity_rank(&a.0[index]).cmp(&severity_rank(&b.0[index]))
            } else {
                a.0[index].cmp(&b.0[index])
            };
            if order != std::cmp::Ordering::Equal {
                return order;
            }
        }
        std::cmp::Ordering::Equal
    });
    if as_json {
        let buckets: Vec<Value> = entries
            .iter()
            .map(|(key, count)| {
                let mut bucket = Map::new();
                for (index, field) in fields.iter().enumerate() {
                    bucket.insert(field.to_string(), Value::String(key[index].clone()));
                }
                bucket.insert("count".to_string(), Value::from(*count));
                Value::Object(bucket)
            })
            .collect();
        print_json(&make_obj(vec![
            ("group_by", Value::String(group_by.to_string())),
            ("total", Value::from(records.len())),
            ("buckets", Value::Array(buckets)),
        ]));
        return Ok(0);
    }
    println!("{}\tcount", fields.join("\t"));
    for (key, count) in &entries {
        println!("{}\t{}", key.join("\t"), count);
    }
    println!("total\t{}", records.len());
    Ok(0)
}

fn cmd_finding_search(
    store: &Store,
    text: &str,
    scope: &str,
    max_hits: usize,
    as_json: bool,
) -> Res<i32> {
    if !SEARCH_IN_VALUES.contains(&scope) {
        return zb_err(format!(
            "finding search: --in must be one of {}, got '{}'",
            SEARCH_IN_VALUES.join("|"),
            scope
        ));
    }
    let needle = text.trim().to_lowercase();
    if needle.is_empty() {
        return zb_err("finding search: text must not be empty");
    }
    let mut paths: Vec<PathBuf> = store.record_paths("finding")?;
    paths.sort();
    let mut skipped: usize = 0;
    let mut hits: Vec<Value> = vec![];
    for path in &paths {
        let Ok(record) = store.read_record(path) else {
            skipped += 1;
            continue;
        };
        if compact_json(&record).len() > SEARCH_MAX_RECORD_BYTES {
            skipped += 1;
            continue;
        }
        let mut fields = matched_search_fields(&record, FINDING_SEARCH_FIELDS, &None, &needle);
        if scope == "reports" && require_record_dir(store, path).is_ok() {
            let dir = path;
            for (name, rel) in [
                ("NOTES.md", "NOTES.md"),
                ("10_HUNTER_REPORT.md", ".scratch/stages/10_HUNTER_REPORT.md"),
            ] {
                if let Ok(body) = read_text_within(dir, rel) {
                    if body.to_lowercase().contains(&needle) {
                        fields.push(name.to_string());
                    }
                }
            }
        }
        if fields.is_empty() {
            continue;
        }
        hits.push(search_hit(
            "finding",
            finding_key(&record),
            rel_record_path(store, path),
            fields,
            record,
        ));
    }
    if skipped > 0 {
        eprintln!(
            "zb: warning: skipped {} record(s) over 2MiB or unparseable in finding search",
            skipped
        );
    }
    hits.sort_by_key(|hit| get_str_or_empty(hit, "ref"));
    let total = hits.len();
    hits.truncate(max_hits);
    if as_json {
        if total > max_hits {
            eprintln!(
                "zb: note: showing {} of {} hits (raise --max-hits to see more)",
                max_hits, total
            );
        }
        print_json(&Value::Array(hits));
    } else {
        for hit in &hits {
            let record = hit.get("record").unwrap_or(&Value::Null);
            println!(
                "{}\t{}\t{}",
                get_str_or_empty(hit, "ref"),
                get_str_or_empty(record, "state"),
                search_summary(record)
            );
        }
        if total > max_hits {
            println!("showing {} of {}", max_hits, total);
        }
    }
    Ok(0)
}

/// One bounded line for a compact search row. Whitespace collapses (a title
/// is not a body) and the text is capped so a pathological value cannot
/// flood the output; the full record stays one `--json` or `finding show`
/// away.
fn search_summary(record: &Value) -> String {
    let title = get_str_or_empty(record, "title");
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= SEARCH_SUMMARY_MAX_CHARS {
        return collapsed;
    }
    let mut summary: String = collapsed
        .chars()
        .take(SEARCH_SUMMARY_MAX_CHARS - 3)
        .collect();
    summary.push_str("...");
    summary
}

// ------------------------------------------------------- finding migrate

/// Lock held while a migration writes. Agents writing the store do not take
/// it, so run a migration with hunts stopped.
const MIGRATION_LOCK: &str = ".migrate.lock";

struct MigrateEntry {
    path: PathBuf,
    reference: String,
    legacy: String,
    typed: String,
    record: Value,
}

#[derive(Default)]
struct MigratePlan {
    scanned: usize,
    already_typed: usize,
    without_severity: usize,
    entries: Vec<MigrateEntry>,
}

enum FindingMigration {
    Change {
        record: Value,
        legacy: String,
        typed: String,
    },
    AlreadyTyped,
    NoSeverity,
}

/// Hidden maintenance command: parse every pre-migration severity into the
/// typed union, keeping the original string in severity_raw. Dry run is the
/// default; apply backs up the store root and then writes each record.
fn finding_migrate(store: &Store, apply: bool) -> Res<i32> {
    let mut lock = if apply {
        Some(acquire_file_lock(
            &store.root.join(MIGRATION_LOCK),
            "finding migrate lock",
            FILE_LOCK_STALE_SECS,
        )?)
    } else {
        None
    };
    let plan = plan_finding_migration(store)?;
    for entry in &plan.entries {
        println!("{}: {} -> {}", entry.reference, entry.legacy, entry.typed);
    }
    if !apply {
        println!(
            "summary: {} findings, {} changed, {} already typed, {} without a legacy severity (dry run, nothing written)",
            plan.scanned,
            plan.entries.len(),
            plan.already_typed,
            plan.without_severity
        );
        return Ok(0);
    }
    if let Some(lock) = lock.as_mut() {
        if !plan.entries.is_empty() {
            let backup = migrate_backup(store, lock)?;
            println!("backup: {}", backup.display());
        }
    }
    for entry in &plan.entries {
        store.write_record(&entry.path, &entry.record)?;
    }
    println!(
        "summary: {} findings, {} changed, {} already typed, {} without a legacy severity ({} written)",
        plan.scanned,
        plan.entries.len(),
        plan.already_typed,
        plan.without_severity,
        plan.entries.len()
    );
    Ok(0)
}

fn plan_finding_migration(store: &Store) -> Res<MigratePlan> {
    let mut plan = MigratePlan::default();
    let mut paths = store.record_paths("finding")?;
    paths.sort();
    for path in paths {
        plan.scanned += 1;
        let record = store.read_record(&path)?;
        let planned = plan_finding_record(store, &record)
            .map_err(|error| format!("{}: {}", path.display(), error))?;
        match planned {
            FindingMigration::Change {
                record,
                legacy,
                typed,
            } => {
                let reference = finding_key(&record);
                plan.entries.push(MigrateEntry {
                    path,
                    reference,
                    legacy,
                    typed,
                    record,
                });
            }
            FindingMigration::AlreadyTyped => plan.already_typed += 1,
            FindingMigration::NoSeverity => plan.without_severity += 1,
        }
    }
    Ok(plan)
}

/// Parse one record, or leave it alone. A typed object is already migrated
/// (idempotency), and a record with no severity at all has nothing to keep.
fn plan_finding_record(store: &Store, record: &Value) -> Res<FindingMigration> {
    let obj = record
        .as_object()
        .ok_or_else(|| "finding record must be a JSON object".to_string())?;
    let severity = obj.get("severity");
    if severity.map(Value::is_object).unwrap_or(false) {
        return Ok(FindingMigration::AlreadyTyped);
    }
    let raw: Option<String> = match severity {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(python_str(other)),
    };
    let pair = legacy_severity_pair(obj)?;
    let (typed, legacy) = match (&raw, &pair) {
        (Some(raw), _) => (
            parse_legacy_severity(store, obj, raw),
            serde_json::to_string(raw).unwrap_or_else(|_| format!("{:?}", raw)),
        ),
        (None, Some((version, vector))) => (
            typed_from_legacy_pair(version, vector)?,
            format!("legacy pair cvss-{}", version),
        ),
        (None, None) => return Ok(FindingMigration::NoSeverity),
    };
    let typed_summary = typed_severity_summary(&typed);
    let mut planned = record.clone();
    let planned_obj = planned
        .as_object_mut()
        .ok_or_else(|| "finding record must be a JSON object".to_string())?;
    if let Some(raw) = &raw {
        match planned_obj.get("severity_raw") {
            Some(Value::String(existing)) if existing != raw => {
                return zb_err(format!(
                    "severity_raw already holds {}; refusing to overwrite it with {}",
                    name_text_str(existing),
                    name_text_str(raw)
                ));
            }
            _ => {
                planned_obj.insert("severity_raw".to_string(), Value::String(raw.clone()));
            }
        }
    } else if let Some((_, vector)) = &pair {
        if planned_obj
            .get("severity_raw")
            .map(Value::is_null)
            .unwrap_or(true)
        {
            planned_obj.insert("severity_raw".to_string(), Value::String(vector.clone()));
        }
    }
    planned_obj.insert("severity".to_string(), typed);
    planned_obj.insert(
        "severity_type".to_string(),
        Value::String("text".to_string()),
    );
    planned_obj.insert("cvss_vector".to_string(), Value::Null);
    validate_record("finding", &planned)?;
    Ok(FindingMigration::Change {
        record: planned,
        legacy,
        typed: typed_summary,
    })
}

/// The pre-migration legacy pair, when the record still carries a CVSS one.
fn legacy_severity_pair(obj: &Map<String, Value>) -> Res<Option<(String, String)>> {
    let kind = match obj.get("severity_type") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => text.as_str(),
        Some(other) => {
            return zb_err(format!(
                "severity_type must be a string or null, got {}",
                mask_value(other)
            ))
        }
    };
    let Some(version) = kind.strip_prefix("cvss-") else {
        return Ok(None);
    };
    match obj.get("cvss_vector") {
        Some(Value::String(vector)) if !vector.trim().is_empty() => {
            Ok(Some((version.to_string(), vector.clone())))
        }
        None | Some(Value::Null) => zb_err(format!(
            "severity_type is {} but cvss_vector is empty",
            name_text_str(kind)
        )),
        Some(other) => zb_err(format!(
            "cvss_vector must be a string or null, got {}",
            mask_value(other)
        )),
    }
}

fn typed_from_legacy_pair(version: &str, vector: &str) -> Res<Value> {
    let canonical = crate::cvss::canonical_for_version(vector, version)?;
    Ok(make_obj(vec![
        ("type", Value::String("cvss".to_string())),
        ("version", Value::String(version.to_string())),
        ("vector", Value::String(canonical)),
    ]))
}

/// The documented parse order: pure vector, label with an embedded vector,
/// bare number, then text. uncertain is never invented.
fn parse_legacy_severity(store: &Store, record: &Map<String, Value>, raw: &str) -> Value {
    let text = raw.trim();
    if let Ok((version, values)) = crate::cvss::parse_vector(text, None) {
        return typed_cvss(&version, &crate::cvss::canonical_vector(&version, &values));
    }
    if let Some(index) = raw.find("CVSS:") {
        let token = raw[index..].split_whitespace().next().unwrap_or("");
        let token = token.trim_end_matches([',', ';', ')', ']', '.']);
        if let Ok((version, values)) = crate::cvss::parse_vector(token, None) {
            let vector = crate::cvss::canonical_vector(&version, &values);
            let label = raw[..index]
                .trim()
                .trim_end_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '(' | '[' | '-' | ':' | ';' | ',')
                })
                .trim();
            if label.is_empty() {
                return typed_cvss(&version, &vector);
            }
            return make_obj(vec![
                ("type", Value::String("vendor".to_string())),
                ("vendor", Value::String(migrate_vendor(store, record))),
                ("label", Value::String(label.to_string())),
                ("note", Value::String(vector)),
            ]);
        }
    }
    if let Ok(number) = text.parse::<f64>() {
        if number.is_finite() && (0.0..=10.0).contains(&number) {
            let level = crate::severity::level_for_tenths((number * 10.0).round() as i64);
            if let Some(row) = program_band_row(store, record, level) {
                return make_obj(vec![
                    ("type", Value::String("vendor".to_string())),
                    ("vendor", Value::String(migrate_vendor(store, record))),
                    ("label", Value::String(band_label(level))),
                    (
                        "note",
                        Value::String(format!(
                            "legacy numeric severity {}; {} band named by program payout row {}",
                            text,
                            level,
                            name_text_str(&row)
                        )),
                    ),
                ]);
            }
        }
    }
    make_obj(vec![
        ("type", Value::String("text".to_string())),
        ("value", Value::String(raw.to_string())),
    ])
}

fn typed_cvss(version: &str, vector: &str) -> Value {
    make_obj(vec![
        ("type", Value::String("cvss".to_string())),
        ("version", Value::String(version.to_string())),
        ("vector", Value::String(vector.to_string())),
    ])
}

fn typed_severity_summary(severity: &Value) -> String {
    match severity.get("type").and_then(Value::as_str) {
        Some("cvss") => format!(
            "cvss {}",
            severity
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("?")
        ),
        Some("vendor") => format!(
            "vendor {}",
            serde_json::to_string(severity.get("label").and_then(Value::as_str).unwrap_or(""))
                .unwrap_or_default()
        ),
        _ => "text".to_string(),
    }
}

fn migrate_vendor(store: &Store, record: &Map<String, Value>) -> String {
    record
        .get("program")
        .and_then(Value::as_str)
        .and_then(|program| store.load_program(program).ok())
        .and_then(|(_, program)| {
            program
                .get("vendor")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|vendor| !vendor.trim().is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// A program payout row that names this severity band, if any.
fn program_band_row(store: &Store, record: &Map<String, Value>, level: &str) -> Option<String> {
    let program_ref = record.get("program").and_then(Value::as_str)?;
    let (_, program) = store.load_program(program_ref).ok()?;
    let rows = program.get("payout")?.get("rows")?.as_array()?;
    rows.iter().find_map(|row| {
        let named = row
            .get(level)
            .map(|amount| !amount.is_null())
            .unwrap_or(false);
        if named {
            Some(
                row.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(level)
                    .to_string(),
            )
        } else {
            None
        }
    })
}

fn band_label(level: &str) -> String {
    let mut chars = level.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Copy the whole store root next to itself before the first write, so a bad
/// migration is one rename away from being undone. The lock is refreshed as
/// the copy advances, so a multi-GiB backup never looks stale to a peer.
fn migrate_backup(store: &Store, lock: &mut FileLock) -> Res<PathBuf> {
    store.checkpoint()?;
    let root = store.root.as_path();
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "store".to_string());
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let mut candidate = root.with_file_name(format!("{}.migrate-backup-{}", name, stamp));
    let mut counter = 2;
    while candidate.exists() {
        candidate = root.with_file_name(format!("{}.migrate-backup-{}-{}", name, stamp, counter));
        counter += 1;
    }
    if let Err(error) = copy_store_tree(root, &candidate, lock) {
        let _ = std::fs::remove_dir_all(&candidate);
        return Err(error);
    }
    // The database is copied by SQLite, never by reading store.db while
    // another process writes it: VACUUM INTO sees one consistent snapshot.
    if let Err(error) = store.backup_db_to(&candidate.join(DB_NAME)) {
        let _ = std::fs::remove_dir_all(&candidate);
        return Err(error);
    }
    Ok(candidate)
}

fn copy_store_tree(src: &Path, dst: &Path, lock: &mut FileLock) -> Res<()> {
    copy_store_tree_at(src, dst, lock, true)
}

fn copy_store_tree_at(src: &Path, dst: &Path, lock: &mut FileLock, at_root: bool) -> Res<()> {
    std::fs::create_dir_all(dst).map_err(|e| os_error_text(&e))?;
    let entries = std::fs::read_dir(src).map_err(|e| os_error_text(&e))?;
    for entry in entries {
        lock.refresh()?;
        let entry = entry.map_err(|e| os_error_text(&e))?;
        let entry_name = entry.file_name().to_string_lossy().to_string();
        // Only the store's own database is copied by VACUUM INTO afterwards;
        // an artifact inside a finding/program dir that happens to share the
        // name is a normal file and stays in the backup.
        if entry_name == MIGRATION_LOCK
            || (at_root && (entry_name == DB_NAME || entry_name.starts_with("store.db-")))
        {
            continue;
        }
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let file_type = entry.file_type().map_err(|e| os_error_text(&e))?;
        if file_type.is_symlink() {
            let target = std::fs::read_link(&from).map_err(|e| os_error_text(&e))?;
            std::os::unix::fs::symlink(&target, &to).map_err(|e| os_error_text(&e))?;
        } else if file_type.is_dir() {
            copy_store_tree_at(&from, &to, lock, false)?;
        } else if file_type.is_file() {
            copy_file_refreshing(&from, &to, lock)?;
        }
    }
    Ok(())
}

/// Copy one file in chunks, refreshing the migration lock between chunks: a
/// single huge blob must not outlive the stale window either.
fn copy_file_refreshing(from: &Path, to: &Path, lock: &mut FileLock) -> Res<()> {
    use std::io::{Read, Write};
    let mut source = std::fs::File::open(from).map_err(|e| os_error_text(&e))?;
    let mut target = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(|e| os_error_text(&e))?;
    let mut buffer = vec![0u8; 8 * 1024 * 1024];
    loop {
        let read = source.read(&mut buffer).map_err(|e| os_error_text(&e))?;
        if read == 0 {
            break;
        }
        target
            .write_all(&buffer[..read])
            .map_err(|e| os_error_text(&e))?;
        lock.refresh()?;
    }
    target.sync_all().map_err(|e| os_error_text(&e))?;
    drop(target);
    let permissions = std::fs::metadata(from)
        .map_err(|e| os_error_text(&e))?
        .permissions();
    std::fs::set_permissions(to, permissions).map_err(|e| os_error_text(&e))?;
    Ok(())
}

pub fn cmd_finding(store: &Store, sub: &str, params: FindingParams) -> Res<i32> {
    let FindingParams {
        path_arg,
        reference,
        title,
        hunt,
        state,
        asset,
        kv,
        files,
        own_files,
        in_finding,
        program_filter,
        state_filter,
        as_json,
        with_report_id,
        without_report_id,
        severity_filter,
        asset_filter,
        sort,
        ready,
        with_price,
        group_by,
        search_text,
        in_scope,
        max_hits,
        apply,
    } = params;
    match sub {
        "new" => {
            let (platform, handle, slug) = split_finding_path(&path_arg.unwrap())?;
            store.resolve_program(&format!("{}/{}", platform, handle))?;
            let directory = store.finding_dir(&platform, &handle, &slug)?;
            if store.record_exists(&directory) {
                return zb_err(format!(
                    "finding already exists: {}/{}/{}",
                    platform, handle, slug
                ));
            }
            let mut hunt_path: Option<PathBuf> = None;
            let mut hunt_rec: Option<Value> = None;
            if let Some(h) = &hunt {
                let (hp, hr) = store.load_hunt(h)?;
                let want = format!("{}/{}", platform, handle);
                if get_str(&hr, "program").as_deref() != Some(want.as_str()) {
                    let hpv = obj_get(&hr, "program").cloned().unwrap_or(Value::Null);
                    return zb_err(format!(
                        "hunt {} belongs to program {}, not {}",
                        name_text_str(h),
                        name_text(&hpv),
                        want
                    ));
                }
                hunt_path = Some(hp);
                hunt_rec = Some(hr);
            }
            let mut asset_val: Option<String> =
                hunt_rec.as_ref().and_then(|hr| get_str(hr, "asset"));
            if let Some(a) = &asset {
                if let Some(existing) = &asset_val {
                    if !existing.is_empty()
                        && existing != a
                        && !crate::scope::covered_by_wildcard(
                            &program_scope(store, &platform, &handle)?,
                            existing,
                            a,
                        )
                    {
                        return zb_err(format!("--asset {} conflicts with hunt asset {}; pass the hunt asset or omit --asset", a, existing));
                    }
                }
                asset_val = Some(a.clone());
            }
            let title_v = title.unwrap();
            let hunt_name_val: Value = match &hunt_path {
                Some(hp) => Value::String(
                    hp.parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                ),
                None => Value::Null,
            };
            let finding_state = state.unwrap_or_else(|| "provisional".to_string());
            let finding_closed = if is_terminal_finding_state(&finding_state) {
                Value::String(utc_today())
            } else {
                Value::Null
            };
            let record = make_obj(vec![
                ("id", Value::String(slug.clone())),
                ("program", Value::String(format!("{}/{}", platform, handle))),
                ("title", Value::String(title_v.clone())),
                ("state", Value::String(finding_state)),
                ("hunt", hunt_name_val),
                ("asset", opt_str(&asset_val)),
                ("cwe", Value::Null),
                ("severity", Value::Null),
                ("severity_raw", Value::Null),
                ("severity_type", Value::String("text".to_string())),
                ("cvss_vector", Value::Null),
                ("report_id", Value::Null),
                ("duplicate_of", Value::Null),
                ("submitted", Value::Null),
                ("closed", finding_closed),
                ("payout", Value::Null),
                ("fingerprint", Value::Null),
                ("flags", Value::Array(vec![])),
            ]);
            validate_record("finding", &record)?;
            make_record_dir(store, &directory)?;
            store.write_record(&directory, &record)?;
            atomic_write(&directory.join("NOTES.md"), &format!("# {}\n", title_v))?;
            std::fs::create_dir_all(directory.join(".scratch")).map_err(|e| os_error_text(&e))?;
            let full_ref = format!("{}/{}/{}", platform, handle, slug);
            if let Err(exc) = finding_git_init(store, &directory) {
                eprintln!(
                    "warning: {}; run \'zb finding git-init {}\' later",
                    exc, full_ref
                );
            } else if let Err(exc) = commit_new_finding(store, &directory, &full_ref) {
                eprintln!("warning: {}; {} has no first commit", exc, full_ref);
            }
            if let (Some(hp), Some(mut hr)) = (&hunt_path, hunt_rec.clone()) {
                let already = hr
                    .get("findings")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().any(|x| x.as_str() == Some(full_ref.as_str())))
                    .unwrap_or(false);
                if !already {
                    let entry = obj_mut(&mut hr)?
                        .entry("findings".to_string())
                        .or_insert_with(|| Value::Array(vec![]));
                    if let Value::Array(a) = entry {
                        a.push(Value::String(full_ref.clone()));
                    }
                    validate_record("hunt", &hr)?;
                    store.write_record(hp, &hr)?;
                }
            }
            println!("{}", directory.display());
        }
        "show" => {
            let (path, record) = store.load_finding(&reference.unwrap())?;
            let view = crate::severity::view(&record)?;
            let mut shown = record.clone();
            let obj = obj_mut(&mut shown)?;
            obj.insert("severity_score".to_string(), view.score.clone());
            obj.insert("severity_band".to_string(), view.band.clone());
            if record
                .get("severity")
                .map(|v| v.is_object())
                .unwrap_or(false)
            {
                obj.insert("severity_derived".to_string(), view.derived_json());
            }
            if crate::stages::block_of(&record, "report").is_some() {
                let dir = &path;
                obj.insert(
                    "report_body".to_string(),
                    Value::String(crate::stages::render_report(dir, &record)),
                );
            }
            print_json(&shown);
        }
        "git-init" => {
            let (dir, _) = store.load_finding(&reference.unwrap())?;
            let notes = finding_git_init(store, &dir)?;
            if notes.is_empty() {
                println!("already initialized");
            } else {
                for note in &notes {
                    println!("{}", note);
                }
            }
        }
        "migrate" => return finding_migrate(store, apply),
        "set" => {
            let (path, mut record) = store.load_finding(&reference.unwrap())?;
            let assignments = parse_assignments(&kv)?;
            let amap = assignments.as_object().cloned().unwrap_or_default();
            if amap.contains_key("id") {
                return zb_err("cannot change finding \'id\'; create a new finding instead");
            }
            if amap.contains_key("program") {
                return zb_err("cannot change finding \'program\'; create a new finding instead");
            }
            if let Some(hv) = amap.get("hunt") {
                if value_is_truthy(Some(hv)) {
                    let hunt_ref = hv.as_str().unwrap_or("").to_string();
                    let (_, hunt_record) = store.load_hunt(&hunt_ref)?;
                    if obj_get(&hunt_record, "program") != obj_get(&record, "program") {
                        let hpv = obj_get(&hunt_record, "program")
                            .cloned()
                            .unwrap_or(Value::Null);
                        let rp = obj_get(&record, "program").cloned().unwrap_or(Value::Null);
                        return zb_err(format!(
                            "hunt {} belongs to program {}, not {}",
                            name_text_str(&hunt_ref),
                            name_text(&hpv),
                            name_text(&rp)
                        ));
                    }
                }
            }
            if let Some(av) = amap.get("asset") {
                let prog_ref = get_str(&record, "program").unwrap_or_default();
                let (_, program_record) = store.load_program(&prog_ref)?;
                let scope_assets: Vec<Value> = program_record
                    .get("scope")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter(|r| !crate::scope::row_is_archived(r))
                            .filter_map(|r| r.as_object())
                            .filter_map(|o| o.get("asset").cloned())
                            .collect()
                    })
                    .unwrap_or_default();
                if !scope_assets.iter().any(|x| x == av) {
                    return zb_err(format!(
                        "finding asset {} is not in scope for program {}",
                        name_text(av),
                        name_text_str(&prog_ref)
                    ));
                }
            }
            for key in amap.keys() {
                if let Some(rest) = key.strip_prefix("severity.") {
                    let leaf = rest.split('.').next().unwrap_or(rest);
                    if crate::severity::DERIVED_KEYS.contains(&leaf) {
                        return zb_err(format!(
                            "finding: severity.{} is a derived read-only field (expected: absent; it is computed from the vector)",
                            leaf
                        ));
                    }
                }
            }
            let old_severity = record.get("severity").cloned().unwrap_or(Value::Null);
            let touches_typed_severity = amap
                .keys()
                .any(|key| key == "severity" || key.starts_with("severity."));
            let old_kind = severity_kind(&record).to_string();
            let old_state = obj_get(&record, "state").cloned().unwrap_or(Value::Null);
            let old_state_str = old_state.as_str().map(|s| s.to_string());
            let old_submitted = record.get("submitted").cloned().unwrap_or(Value::Null);
            apply_assignments(&mut record, &assignments)?;
            apply_terminal_stamp(
                &mut record,
                "finding",
                old_state_str.as_deref(),
                amap.contains_key("closed"),
            )?;
            if touches_typed_severity
                && record
                    .get("severity")
                    .map(|value| value.is_object())
                    .unwrap_or(false)
            {
                let raw_is_null = record
                    .get("severity_raw")
                    .map(|value| value.is_null())
                    .unwrap_or(true);
                if let (Value::String(raw), true) = (&old_severity, raw_is_null) {
                    if !amap.contains_key("severity_raw") {
                        if let Some(obj) = record.as_object_mut() {
                            obj.insert("severity_raw".to_string(), Value::String(raw.clone()));
                        }
                    }
                }
                if !amap.contains_key("severity_type") && !amap.contains_key("cvss_vector") {
                    if let Some(obj) = record.as_object_mut() {
                        obj.insert(
                            "severity_type".to_string(),
                            Value::String("text".to_string()),
                        );
                        obj.insert("cvss_vector".to_string(), Value::Null);
                    }
                }
                canonicalize_typed_severity(&mut record)?;
            }
            let switched_to_text = amap.get("severity_type").and_then(|v| v.as_str())
                == Some("text")
                && old_kind != "text";
            if switched_to_text {
                if let Some(obj) = record.as_object_mut() {
                    obj.insert("cvss_vector".to_string(), Value::Null);
                }
            }
            let resulting_kind = severity_kind(&record).to_string();
            if resulting_kind.starts_with("cvss-") {
                let version = resulting_kind["cvss-".len()..].to_string();
                let stored_vector = record
                    .get("cvss_vector")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                if let Some(vector_text) = stored_vector {
                    let canonical = crate::cvss::canonical_for_version(&vector_text, &version)?;
                    if let Some(obj) = record.as_object_mut() {
                        obj.insert("cvss_vector".to_string(), Value::String(canonical));
                    }
                }
            }
            let new_submitted = record.get("submitted").cloned().unwrap_or(Value::Null);
            if new_submitted != old_submitted && value_is_truthy(Some(&new_submitted)) {
                let mut snapshot = crate::price::resolve_price(store, &record);
                if let Some(obj) = snapshot.as_object_mut() {
                    obj.insert("resolved_at".to_string(), Value::String(utc_now()));
                }
                obj_mut(&mut record)?.insert("price_resolution".to_string(), snapshot);
            }
            let stage_dir = path.clone();
            let skip_hash_blocks = explicit_stage_hash_blocks(&amap);
            let stage_views = crate::stages::refresh_stage_views_except(
                &stage_dir,
                &mut record,
                &skip_hash_blocks,
            )?;
            validate_record("finding", &record)?;
            if let Some(value) = record.get("severity") {
                if value.is_object() {
                    for warning in crate::severity::warnings(value) {
                        eprintln!("warning: {}", warning);
                    }
                }
            }
            if skip_hash_blocks.contains(&"report") {
                if let Some(Value::Object(report_block)) = record.get("report") {
                    if let Some(Value::String(given)) = report_block.get("view_sha256") {
                        let view = crate::stages::saved_report_view(&stage_dir, &record);
                        let expected = sha256_hex(view.as_bytes());
                        if *given != expected {
                            return zb_err(format!(
                                "finding: report.view_sha256 is a derived read-only field (expected: sha256 of the generated view, {})",
                                expected
                            ));
                        }
                    }
                }
            }
            if amap.keys().any(|k| k == "video" || k.starts_with("video.")) {
                if let Some(Value::Object(video_block)) = record.get("video") {
                    let given_pin = video_block.get("form_pin").cloned().unwrap_or(Value::Null);
                    if let Some(current_pin) =
                        crate::stages::stale_form_pin(&stage_dir, &given_pin)?
                    {
                        return zb_err(format!(
                            "finding: video.form_pin {} does not match the current FORM pin {}; the pin is captured at video write time (run zb video set)",
                            crate::stages::pin_text(&given_pin),
                            crate::stages::pin_text(&current_pin)
                        ));
                    }
                }
                crate::stages::validate_video_form_commands(&stage_dir, &record)?;
            }
            store.write_record(&path, &record)?;
            crate::stages::write_stage_views(&stage_views)?;
            let mut data = make_obj(vec![("fields", assignments.clone())]);
            let cur_state = obj_get(&record, "state").cloned().unwrap_or(Value::Null);
            if cur_state != old_state {
                let m = obj_mut(&mut data)?;
                m.insert("state_from".to_string(), old_state);
                m.insert("state_to".to_string(), cur_state);
            }
            append_event(
                store,
                get_str(&record, "program").as_deref(),
                "finding_set",
                Some(data),
                Some(&get_str_or_empty(&record, "id")),
            )?;
        }
        "attach" => {
            let (directory, _) = store.load_finding(&reference.unwrap())?;
            let attachments = directory.join("attachments");
            match std::fs::symlink_metadata(&attachments) {
                Ok(md) if md.file_type().is_symlink() => {
                    return zb_err(format!(
                        "finding attach: {} is a symlink; refusing to attach through it",
                        path_text_str(&attachments.display().to_string())
                    ));
                }
                Ok(md) if !md.is_dir() => {
                    return zb_err(format!(
                        "finding attach: {} is not a directory",
                        path_text_str(&attachments.display().to_string())
                    ));
                }
                _ => {}
            }
            let mut planned: Vec<(PathBuf, PathBuf, bool)> = vec![];
            let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
            for item in &files {
                let resolved = if in_finding {
                    crate::confined::open_inside(&directory, item)
                        .map_err(|e| format!("finding attach: {}", e))?
                        .0
                } else {
                    resolve_path(&PathBuf::from(item))
                };
                if !resolved.is_file() {
                    return zb_err(format!(
                        "finding attach: source file not found: {}",
                        path_text_str(item)
                    ));
                }
                if own_files && !resolved.starts_with(resolve_path(&directory)) {
                    return zb_err(format!(
                        "finding attach: {} is outside the finding directory",
                        path_text_str(item)
                    ));
                }
                // Named after the path given, so a link keeps its own name.
                let base = Path::new(item)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if !seen.insert(base.to_lowercase()) {
                    return zb_err(format!(
                        "finding attach: duplicate file name {} in arguments",
                        base
                    ));
                }
                let destination = attachments.join(&base);
                let dest_is_link = std::fs::symlink_metadata(&destination)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                if dest_is_link && destination.canonicalize().ok().as_ref() == Some(&resolved) {
                    planned.push((destination, resolved, true));
                } else if destination.exists() || dest_is_link {
                    return zb_err(format!(
                        "finding attach: attachments/{} already exists and points elsewhere; refusing to repoint",
                        base
                    ));
                } else {
                    planned.push((destination, resolved, false));
                }
            }
            std::fs::create_dir_all(&attachments).map_err(|e| os_error_text(&e))?;
            for (destination, resolved, existing) in planned {
                if !existing {
                    let target = relative_link_target(&attachments, &resolved);
                    std::os::unix::fs::symlink(&target, &destination)
                        .map_err(|e| os_error_text(&e))?;
                }
                println!("{}", destination.display());
            }
        }
        "list" => {
            if let Some(level) = &severity_filter {
                if !SEVERITY_LEVELS.contains(&level.as_str()) {
                    return zb_err(format!(
                        "finding list: --severity must be one of {}, got '{}'",
                        SEVERITY_LEVELS.join("|"),
                        level
                    ));
                }
            }
            if let Some(order) = &sort {
                if !SORT_KEYS.contains(&order.as_str()) {
                    return zb_err(format!(
                        "finding list: --sort must be one of {}, got '{}'",
                        SORT_KEYS.join("|"),
                        order
                    ));
                }
            }
            let mut records = load_finding_records(store)?;
            if let Some(pf) = &program_filter {
                records.retain(|r| program_ref_matches(obj_get(r, "program"), pf));
            }
            if let Some(sf) = &state_filter {
                records
                    .retain(|r| obj_get(r, "state").and_then(|v| v.as_str()) == Some(sf.as_str()));
            }
            if let Some(level) = &severity_filter {
                records.retain(|r| derived_level(r) == *level);
            }
            if let Some(needle) = &asset_filter {
                if !needle.is_empty() {
                    let needle = needle.to_lowercase();
                    records.retain(|r| {
                        get_str(r, "asset")
                            .map(|a| a.to_lowercase().contains(&needle))
                            .unwrap_or(false)
                    });
                }
            }
            if ready {
                records.retain(|r| {
                    READY_STATES.contains(&get_str_or_empty(r, "state").as_str())
                        && !has_report_id(r)
                });
            }
            if with_report_id {
                records.retain(|r| has_report_id(r));
            } else if without_report_id {
                records.retain(|r| !has_report_id(r));
            }
            if let Some(order) = &sort {
                sort_findings(&mut records, order);
            }
            let mut priced: std::collections::HashMap<String, Value> =
                std::collections::HashMap::new();
            if with_price {
                for r in &records {
                    priced.insert(finding_key(r), crate::price::resolve_price(store, r));
                }
            }
            if as_json {
                let views: Vec<Value> = records
                    .iter()
                    .map(|r| {
                        let (score, band, derived) = derived_fields(r);
                        let mut out = r.clone();
                        if let Some(obj) = out.as_object_mut() {
                            obj.insert("severity_score".to_string(), score);
                            obj.insert("severity_band".to_string(), band);
                            if let Some(derived) = derived {
                                obj.insert("severity_derived".to_string(), derived);
                            }
                            if let Some(price) = priced.get(&finding_key(r)) {
                                obj.insert("price".to_string(), price.clone());
                            }
                        }
                        out
                    })
                    .collect();
                print_json(&Value::Array(views));
            } else {
                for r in &records {
                    let level = derived_level(r);
                    let (score, band, _) = derived_fields(r);
                    let mut line = format!(
                        "{}\t{}\t{}\t{}\t{}\t{}",
                        finding_key(r),
                        get_str_or_empty(r, "state"),
                        get_str_or_empty(r, "title"),
                        level,
                        get_str_or_empty(r, "asset"),
                        get_str_or_empty(r, "program")
                    );
                    let price = priced.get(&finding_key(r));
                    if !score.is_null() {
                        line.push('\t');
                        line.push_str(&python_str(&score));
                        line.push('\t');
                        line.push_str(&band.as_str().map(str::to_string).unwrap_or_default());
                    } else if price.is_some() {
                        line.push_str("\t\t");
                    }
                    if let Some(price) = price {
                        line.push('\t');
                        line.push_str(&crate::price::price_text(price));
                    }
                    println!("{}", line);
                }
            }
        }
        "stats" => {
            let group = group_by.unwrap_or_else(|| "severity".to_string());
            cmd_finding_stats(store, &group, as_json)?;
        }
        "search" => {
            let text = search_text.unwrap_or_default();
            let scope = in_scope.unwrap_or_else(|| "meta".to_string());
            let default_max = if as_json {
                SEARCH_DEFAULT_MAX_HITS
            } else {
                SEARCH_TEXT_MAX_HITS
            };
            let max = max_hits.unwrap_or(default_max);
            if max < 1 {
                return zb_err("finding search: --max-hits must be >= 1");
            }
            cmd_finding_search(store, &text, &scope, max as usize, as_json)?;
        }
        _ => unreachable!(),
    }
    Ok(0)
}

/// JSON Schema for the record shapes agents query. Hand-maintained next to
/// the validators in `store.rs`; `docs/zb.md` carries examples that the
/// integration suite validates against this output.
pub fn cmd_schema(record_type: Option<String>) -> Res<i32> {
    use serde_json::json;
    let severity = json!({
        "oneOf": [
            {"type": "null"},
            {"type": "string"},
            {
                "type": "object",
                "required": ["type", "version", "vector"],
                "properties": {
                    "type": {"enum": ["cvss"]},
                    "version": {"enum": ["2.0", "3.0", "3.1", "4.0"]},
                    "vector": {"type": "string"},
                    "uncertain": {
                        "type": "object",
                        "additionalProperties": {"type": "array", "items": {"type": "string"}}
                    },
                    "note": {"type": ["string", "null"]}
                },
                "additionalProperties": true
            },
            {
                "type": "object",
                "required": ["type", "vendor", "label"],
                "properties": {
                    "type": {"enum": ["vendor"]},
                    "vendor": {"type": "string"},
                    "label": {"type": "string"},
                    "min_label": {"type": ["string", "null"]},
                    "max_label": {"type": ["string", "null"]},
                    "source": {"type": ["string", "null"]},
                    "note": {"type": ["string", "null"]}
                },
                "additionalProperties": true
            },
            {
                "type": "object",
                "required": ["type"],
                "properties": {
                    "type": {"enum": ["text"]},
                    "value": {"type": "string"},
                    "note": {"type": ["string", "null"]}
                },
                "additionalProperties": true
            }
        ]
    });
    let finding = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "zb:finding",
        "title": "zb finding record",
        "description": "One finding record (the findings row in store.db addressed by <platform>/<handle>/<slug>). Unknown fields are tolerated by the reader.",
        "type": "object",
        "required": ["id", "program", "title", "state"],
        "properties": {
            "id": {"type": "string", "minLength": 1},
            "program": {"type": "string"},
            "title": {"type": "string"},
            "state": {"enum": FINDING_STATES},
            "hunt": {"type": ["string", "null"]},
            "asset": {"type": ["string", "null"]},
            "cwe": {"type": ["string", "null"]},
            "severity": severity,
            "severity_raw": {"type": ["string", "null"]},
            "severity_type": {"enum": [null, "text", "cvss-2.0", "cvss-3.0", "cvss-3.1", "cvss-4.0"]},
            "cvss_vector": {"type": ["string", "null"]},
            "risk": {
                "oneOf": [
                    {"type": "null"},
                    {
                        "type": "object",
                        "properties": {
                            "level": {"enum": ["low", "medium", "high", null]},
                            "reasons": {
                                "type": ["object", "null"],
                                "additionalProperties": {"type": "string"}
                            },
                            "note": {"type": ["string", "null"]}
                        },
                        "additionalProperties": false
                    }
                ]
            },
            "report_id": {"type": ["string", "null"]},
            "duplicate_of": {"type": ["string", "null"]},
            "submitted": {"type": ["string", "null"]},
            "closed": {"type": ["string", "null"]},
            "payout": {"type": ["object", "null"]},
            "fingerprint": {"type": ["string", "null"]},
            "flags": {"type": "array", "items": {"type": "string"}},
            "legacy": {"type": ["object", "null"]},
            "compliance": {"type": ["object", "null"]},
            "report": {"type": ["object", "null"]},
            "poc": {"type": ["object", "null"]},
            "draft_receipt": {"type": ["object", "null"]},
            "video": {"type": ["object", "null"]},
            "price_resolution": {"type": ["object", "null"]}
        },
        "additionalProperties": true
    });
    let program = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "zb:program",
        "title": "zb program record",
        "description": "One programs/<platform>/<handle>/program.json record.",
        "type": "object",
        "required": ["platform", "handle", "state"],
        "properties": {
            "platform": {"type": "string"},
            "handle": {"type": "string"},
            "name": {"type": ["string", "null"]},
            "vendor": {"type": ["string", "null"]},
            "url": {"type": ["string", "null"]},
            "policy_url": {"type": ["string", "null"]},
            "state": {"enum": PROGRAM_STATES},
            "offers_bounties": {"type": ["boolean", "null"]},
            "idv_required": {"type": ["boolean", "null"]},
            "paid_90d": {"type": ["number", "null"]},
            "scope": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["asset"],
                    "properties": {
                        "asset": {"type": "string"},
                        "type": {"type": ["string", "null"]},
                        "bounty": {"type": ["boolean", "null"]},
                        "submission": {"type": ["boolean", "null"]},
                        "max_severity": {"enum": ["critical", "high", "medium", "low", "informational", "none", null]},
                        "payout_row": {"type": ["string", "null"]},
                        "instruction": {"type": "string"},
                        "archived": {"type": ["boolean", "null"]},
                        "exclude_archived": {"type": ["boolean", "null"]},
                        "excluded_assets": {"type": ["array", "null"], "items": {"type": "string"}}
                    },
                    "additionalProperties": true
                }
            },
            "payout": {
                "type": "object",
                "properties": {
                    "rows": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["name"],
                            "properties": {
                                "name": {"type": "string"},
                                "use_range": {"type": "boolean"},
                                "low": {},
                                "medium": {},
                                "high": {},
                                "critical": {}
                            },
                            "additionalProperties": true
                        }
                    },
                    "source": {"type": ["string", "null"]},
                    "fetched_at": {"type": ["string", "null"]}
                },
                "additionalProperties": true
            },
            "gate": {"type": "object"},
            "policy": {"type": ["object", "null"]},
            "tags": {"type": "array", "items": {"type": "string"}},
            "legacy": {"type": ["object", "null"]}
        },
        "additionalProperties": true
    });
    let price_resolution = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "zb:price-resolution",
        "title": "zb finding price resolution",
        "description": "One resolution of a finding to a program payout band: the scope-row match (exact, wildcard, org), the severity cap and the payout-table lookup, computed at read time by finding list --with-price and finding price. A submission snapshot stores a copy with resolved_at added.",
        "type": "object",
        "required": ["asset_match", "in_scope", "bounty_eligible", "severity", "effective_severity", "cap", "tier", "band", "source", "confidence", "signals", "status", "warnings"],
        "properties": {
            "ref": {"type": "string"},
            "asset_match": {"enum": ["exact", "wildcard", "org", "none"]},
            "in_scope": {"type": "boolean"},
            "bounty_eligible": {"type": "boolean"},
            "severity": {
                "type": "object",
                "required": ["level", "score"],
                "properties": {
                    "level": {"enum": SEVERITY_LEVELS},
                    "score": {"type": ["number", "null"]}
                },
                "additionalProperties": false
            },
            "effective_severity": {"enum": ["critical", "high", "medium", "low", "informational", "none", null]},
            "cap": {"enum": ["critical", "high", "medium", "low", "informational", "none", null]},
            "tier": {"type": ["string", "null"]},
            "band": {
                "type": "object",
                "required": ["low", "high", "currency"],
                "properties": {
                    "low": {"type": ["number", "null"]},
                    "high": {"type": ["number", "null"]},
                    "currency": {"type": "string"}
                },
                "additionalProperties": false
            },
            "source": {"enum": ["program-table", "unresolved", "not-eligible", "out-of-scope", "no-program"]},
            "confidence": {"enum": ["high", "medium", "low", "none"]},
            "signals": {
                "type": "object",
                "required": ["offers_bounties", "paid_90d"],
                "properties": {
                    "offers_bounties": {"type": ["boolean", "null"]},
                    "paid_90d": {"type": ["number", "null"]}
                },
                "additionalProperties": false
            },
            "status": {"enum": ["not-eligible", "unresolved", "resolved"]},
            "warnings": {"type": "array", "items": {"type": "string"}},
            "resolved_at": {"type": ["string", "null"]}
        },
        "additionalProperties": false
    });
    let selected = match record_type.as_deref() {
        None => json!({
            "finding": finding,
            "program": program,
            "price-resolution": price_resolution
        }),
        Some("finding") => finding,
        Some("program") => program,
        Some("price-resolution") => price_resolution,
        Some(other) => {
            return zb_err(format!(
                "schema: unknown record type '{}' (choose from finding, program, price-resolution)",
                other
            ))
        }
    };
    print_json(&selected);
    Ok(0)
}
pub const LEDGER_OPTIONAL_FIELDS: &[&str] = &[
    "component",
    "entry",
    "sink",
    "root_cause",
    "cwe",
    "impact",
    "prereqs",
    "reason",
    "program",
    "finding",
    "hunt",
    "source",
];

fn matched_search_fields(
    record: &Value,
    searchable: &[&str],
    field: &Option<String>,
    needle: &str,
) -> Vec<String> {
    let mut matched = vec![];
    for name in searchable {
        if let Some(f) = field {
            if f != name {
                continue;
            }
        }
        let Some(v) = obj_get(record, name) else {
            continue;
        };
        let text = match v {
            Value::String(s) => s.clone(),
            other => compact_json(other),
        };
        if text.to_lowercase().contains(needle) {
            matched.push(name.to_string());
        }
    }
    matched
}

fn search_hit(
    kind: &str,
    reference: String,
    path: String,
    fields: Vec<String>,
    record: Value,
) -> Value {
    make_obj(vec![
        ("kind", Value::String(kind.to_string())),
        ("ref", Value::String(reference)),
        ("path", Value::String(path)),
        (
            "fields",
            Value::Array(fields.into_iter().map(Value::String).collect()),
        ),
        ("record", record),
    ])
}

fn rel_record_path(store: &Store, path: &Path) -> String {
    path.strip_prefix(&store.root)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.display().to_string())
}

fn search_prior_work(
    store: &Store,
    needle: &str,
    field: &Option<String>,
    as_json: bool,
) -> Res<()> {
    let mut hits: Vec<Value> = vec![];
    let mut skipped: usize = 0;
    for (index, record) in store.read_ledger()?.iter().enumerate() {
        let keys: Vec<String> = record
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let searchable: Vec<&str> = keys.iter().map(|s| s.as_str()).collect();
        let fields = matched_search_fields(record, &searchable, field, needle);
        if !fields.is_empty() {
            hits.push(search_hit(
                "ledger",
                format!("ledger.jsonl:{}", index + 1),
                "ledger.jsonl".to_string(),
                fields,
                record.clone(),
            ));
        }
    }
    let finding_paths = store.record_paths("finding")?;
    for path in &finding_paths {
        let Ok(record) = store.read_record(path) else {
            skipped += 1;
            continue;
        };
        if compact_json(&record).len() > SEARCH_MAX_RECORD_BYTES {
            skipped += 1;
            continue;
        }
        let fields = matched_search_fields(&record, &["title", "fingerprint"], field, needle);
        if fields.is_empty() {
            continue;
        }
        let dir = path;
        let parts: Vec<String> = dir
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect();
        let reference = if parts.len() >= 3 {
            parts[parts.len() - 3..].join("/")
        } else {
            dir.display().to_string()
        };
        hits.push(search_hit(
            "finding",
            reference,
            rel_record_path(store, path),
            fields,
            record,
        ));
    }
    let hunt_paths = store.record_paths("hunt")?;
    for path in &hunt_paths {
        let Ok(record) = store.read_record(path) else {
            skipped += 1;
            continue;
        };
        if compact_json(&record).len() > SEARCH_MAX_RECORD_BYTES {
            skipped += 1;
            continue;
        }
        let fields = matched_search_fields(&record, &["summary"], field, needle);
        if fields.is_empty() {
            continue;
        }
        let reference = path
            .parent()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        hits.push(search_hit(
            "hunt",
            reference,
            rel_record_path(store, path),
            fields,
            record,
        ));
    }
    if skipped > 0 {
        eprintln!(
            "zb: warning: skipped {} record(s) over 2MiB or unparseable in --findings search",
            skipped
        );
    }
    if as_json {
        print_json(&Value::Array(hits));
    } else {
        for hit in &hits {
            let fields: Vec<String> = hit
                .get("fields")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            println!(
                "{} {} fields={}",
                get_str_or_empty(hit, "kind"),
                get_str_or_empty(hit, "ref"),
                fields.join(",")
            );
        }
    }
    Ok(())
}

fn notify_eligibility(
    store: &Store,
    dir: &Path,
    record: &Value,
    round_arg: Option<i64>,
) -> (Vec<String>, Option<u64>) {
    let mut blockers: Vec<String> = Vec::new();
    // The workflow can notify right after the video PASS, before the
    // foreman records `verified`; any post-PoC state is eligible.
    const NOTIFY_STATES: &[&str] = &["poc_verified", "verified", "draft", "reportable"];
    let state = get_str_or_empty(record, "state");
    if !NOTIFY_STATES.contains(&state.as_str()) {
        blockers.push(format!(
            "state: finding state is '{}', expected one of {}",
            state,
            NOTIFY_STATES.join(", ")
        ));
    }
    match record.get("poc") {
        None | Some(Value::Null) => {
            blockers.push("poc: no poc block (PoC verdict record missing)".to_string())
        }
        Some(poc) => {
            let verdict = poc
                .get("verdict")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if !verdict.trim().eq_ignore_ascii_case("PASS") {
                blockers.push(format!("poc verdict is '{}', expected PASS", verdict));
            }
        }
    }
    let (latest, mut round_blockers) = latest_round(dir, VIDEO_REVIEWS, "video-review");
    blockers.append(&mut round_blockers);
    let latest_round: Option<u64> = latest.as_ref().map(|(n, _)| *n);
    match &latest {
        None => blockers.push(
            "video-review: no review round under .scratch/video/review/<round>/REVIEW.md"
                .to_string(),
        ),
        Some((round_num, round_raw)) => {
            if let Some(requested) = round_arg {
                if requested < 0 || requested as u64 != *round_num {
                    blockers.push(format!(
                        "round: --round {} does not match latest video-review round {}",
                        requested, round_num
                    ));
                }
            }
            let review_rel = format!("{}/{}/REVIEW.md", VIDEO_REVIEWS, round_raw);
            let review_path = dir.join(&review_rel);
            match read_text_within(dir, &review_rel) {
                Ok(text) => match verdict_token(&text) {
                    Some(v) if v == "PASS" => {}
                    Some(v) if v == "REWORK" => blockers.push(format!(
                        "video-review round {} verdict is REWORK, expected PASS",
                        round_num
                    )),
                    Some(other) => blockers.push(format!(
                        "video-review round {} REVIEW.md verdict token '{}' is not PASS or REWORK (malformed)",
                        round_num, other
                    )),
                    None => blockers.push(format!(
                        "video-review round {} REVIEW.md has no 'Verdict:' line (expected 'Verdict: PASS')",
                        round_num
                    )),
                },
                Err(_) => blockers.push(format!(
                    "video-review round {} REVIEW.md is missing or unreadable at {}",
                    round_num,
                    review_path.display()
                )),
            }
        }
    }
    blockers.extend(notify_duplicate_blockers(store, record, latest_round));
    (blockers, latest_round)
}

/// Duplicate scan over the program-scoped event log (the events rows
/// append_event writes). Exact-round dedup: an event counts only when
/// data.round equals the latest round; roundless legacy events never
/// block (notify-record always writes a round). When data.finding is
/// present it must equal the full ref; the top-level slug counts only
/// when data.finding is absent.
fn notify_duplicate_blockers(
    store: &Store,
    record: &Value,
    latest_round: Option<u64>,
) -> Vec<String> {
    let mut blockers: Vec<String> = Vec::new();
    let program_ref = get_str(record, "program").unwrap_or_default();
    let finding_id = get_str_or_empty(record, "id");
    let full_ref = format!("{}/{}", program_ref, finding_id);
    match split_program_ref(&program_ref) {
        Ok((platform, handle)) => match store.program_dir(&platform, &handle) {
            Ok(program_dir) => {
                let program_file = program_dir.join("program.json");
                if !store.record_exists(&program_file) {
                    blockers.push(format!("program: program record not found at {} (needed to read/persist notify events)", program_file.display()));
                } else {
                    match store.read_events(&program_ref) {
                        Ok(events) => {
                            for event in &events {
                                if event.get("event").and_then(|v| v.as_str()) != Some("notify") {
                                    continue;
                                }
                                let data = event.get("data");
                                let matches_finding = match data.and_then(|d| d.get("finding")) {
                                    Some(v) => v.as_str() == Some(full_ref.as_str()),
                                    None => {
                                        event.get("finding").and_then(|v| v.as_str())
                                            == Some(finding_id.as_str())
                                    }
                                };
                                if !matches_finding {
                                    continue;
                                }
                                enum EvRound {
                                    Absent,
                                    Exact(i64),
                                    Unparseable,
                                }
                                let ev_round = match data.and_then(|d| d.get("round")) {
                                    None => EvRound::Absent,
                                    Some(Value::Number(n)) => match n.as_i64() {
                                        Some(r) => EvRound::Exact(r),
                                        None => EvRound::Unparseable,
                                    },
                                    Some(Value::String(s)) => {
                                        if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
                                            match s.parse::<i64>() {
                                                Ok(r) => EvRound::Exact(r),
                                                Err(_) => EvRound::Unparseable,
                                            }
                                        } else {
                                            EvRound::Unparseable
                                        }
                                    }
                                    Some(_) => EvRound::Unparseable,
                                };
                                match ev_round {
                                    EvRound::Exact(r) => {
                                        if let Some(n) = latest_round {
                                            if r >= 0 && r as u64 == n {
                                                blockers.push(format!("duplicate: a prior notify event already exists for this finding+round (round {})", r));
                                            }
                                        }
                                    }
                                    EvRound::Unparseable => blockers.push(
                                        "duplicate: a prior notify event for this finding has an unparseable round field (fail-closed)"
                                            .to_string(),
                                    ),
                                    EvRound::Absent => {}
                                }
                            }
                        }
                        Err(e) => {
                            blockers.push(format!("events: cannot read {}: {}", program_ref, e))
                        }
                    }
                }
            }
            Err(e) => blockers.push(format!(
                "events: cannot resolve program directory for '{}': {}",
                program_ref, e
            )),
        },
        Err(_) => blockers.push(format!(
            "program: finding program ref '{}' is not a valid platform/handle",
            program_ref
        )),
    }
    blockers
}

pub fn cmd_finding_notify_check(store: &Store, reference: String, round: Option<i64>) -> Res<i32> {
    let (path, record) = store.load_finding(&reference)?;
    let dir = path.clone();
    let (blockers, latest) = notify_eligibility(store, &dir, &record, round);
    if blockers.is_empty() {
        match latest {
            Some(n) => println!("PASS round={}", n),
            None => {
                return zb_err(format!(
                    "notify-check blocked for {}:\n- video-review: no latest round",
                    reference
                ))
            }
        }
        Ok(0)
    } else {
        zb_err(format!(
            "notify-check blocked for {}:\n- {}",
            reference,
            blockers.join("\n- ")
        ))
    }
}

pub fn cmd_finding_notify_record(
    store: &Store,
    reference: String,
    round: Option<i64>,
    sent: bool,
) -> Res<i32> {
    let (path, record) = store.load_finding(&reference)?;
    let dir = path.clone();
    let (blockers, latest) = if sent {
        // The ping already left: record it for dedupe without re-running the
        // eligibility gate, but never twice for one round.
        let round_num = match round {
            Some(r) if r >= 0 => Some(r as u64),
            Some(_) => {
                return zb_err(format!(
                    "notify-record refused for {}:\n- round: --round must be >= 0",
                    reference
                ))
            }
            None => {
                let (latest, round_blockers) = latest_round(&dir, VIDEO_REVIEWS, "video-review");
                if !round_blockers.is_empty() {
                    return zb_err(format!(
                        "notify-record refused for {}:\n- {}",
                        reference,
                        round_blockers.join("\n- ")
                    ));
                }
                latest.map(|(n, _)| n)
            }
        };
        let Some(round_num) = round_num else {
            return zb_err(format!(
                "notify-record refused for {}:\n- round: --sent needs --round N when there is no video-review round",
                reference
            ));
        };
        let dupes = notify_duplicate_blockers(store, &record, Some(round_num));
        if !dupes.is_empty() {
            return zb_err(format!(
                "notify-record refused for {}:\n- {}",
                reference,
                dupes.join("\n- ")
            ));
        }
        (Vec::new(), Some(round_num))
    } else {
        notify_eligibility(store, &dir, &record, round)
    };
    if !blockers.is_empty() {
        return zb_err(format!(
            "notify-record refused for {}:\n- {}",
            reference,
            blockers.join("\n- ")
        ));
    }
    let Some(round_num) = latest else {
        return zb_err(format!(
            "notify-record refused for {}:\n- video-review: no latest round",
            reference
        ));
    };
    let program_ref = get_str(&record, "program").unwrap_or_default();
    let finding_id = get_str_or_empty(&record, "id");
    let full_ref = format!("{}/{}", program_ref, finding_id);
    append_event(
        store,
        Some(&program_ref),
        "notify",
        Some(make_obj(vec![
            ("finding", Value::String(full_ref)),
            ("round", Value::from(round_num as i64)),
        ])),
        Some(&finding_id),
    )?;
    println!("recorded notify round={}", round_num);
    Ok(0)
}
pub fn cmd_ledger(
    store: &Store,
    sub: &str,
    target: Option<String>,
    verdict: Option<String>,
    optional: &BTreeMap<String, String>,
    json_data: Option<String>,
    text: Option<String>,
    field: Option<String>,
    findings: bool,
    as_json: bool,
) -> Res<i32> {
    match sub {
        "add" => {
            let mut record = make_obj(vec![
                ("ts", Value::String(utc_now())),
                ("target", Value::String(target.unwrap())),
                ("verdict", Value::String(verdict.unwrap())),
            ]);
            for f in LEDGER_OPTIONAL_FIELDS {
                if let Some(v) = optional.get(*f) {
                    obj_mut(&mut record)?.insert(f.to_string(), Value::String(v.clone()));
                }
            }
            if let Some(jd) = &json_data {
                let extra: Value = match serde_json::from_str(jd) {
                    Ok(v) => v,
                    Err(e) => return zb_err(format!("--json: {}", e)),
                };
                if !extra.is_object() {
                    return zb_err("--json must be a JSON object");
                }
                if let Some(extra_obj) = extra.as_object() {
                    for (k, v) in extra_obj.iter() {
                        obj_mut(&mut record)?.insert(k.clone(), v.clone());
                    }
                }
            }
            validate_ledger(&record)?;
            refuse_secrets(&record)?;
            let created = store.append_ledger(&record)?;
            print_json(&created);
        }
        "search" => {
            let needle = text.unwrap().to_lowercase();
            if findings {
                search_prior_work(store, &needle, &field, as_json)?;
                return Ok(0);
            }
            let mut matches: Vec<Value> = vec![];
            for record in store.read_ledger()? {
                let keys: Vec<String> = record
                    .as_object()
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                let searchable: Vec<&str> = keys.iter().map(|s| s.as_str()).collect();
                if !matched_search_fields(&record, &searchable, &field, &needle).is_empty() {
                    matches.push(record);
                }
            }
            if as_json {
                print_json(&Value::Array(matches));
            } else {
                for record in &matches {
                    println!("{}", compact_json(record));
                }
            }
        }
        _ => unreachable!(),
    }
    Ok(0)
}

pub fn cmd_policy(store: &Store, sub: &str, program_ref: String, url: Option<String>) -> Res<i32> {
    let (path, record) = store.load_program(&program_ref)?;
    match sub {
        "show" => {
            let policy_path = path.parent().unwrap().join("policy.md");
            if !policy_path.is_file() {
                return zb_err(format!(
                    "no policy snapshot for {}/{}",
                    get_str_or_empty(&record, "platform"),
                    get_str_or_empty(&record, "handle")
                ));
            }
            let meta = obj_get(&record, "policy").cloned().unwrap_or(Value::Null);
            let empty = "";
            println!("path: {}", policy_path.display());
            println!(
                "source: {}",
                meta.get("source").and_then(|v| v.as_str()).unwrap_or(empty)
            );
            println!(
                "fetched_at: {}",
                meta.get("fetched_at")
                    .and_then(|v| v.as_str())
                    .unwrap_or(empty)
            );
            println!(
                "sha256: {}",
                meta.get("sha256").and_then(|v| v.as_str()).unwrap_or(empty)
            );
            match read_text_within(path.parent().unwrap(), "policy.md") {
                Ok(snapshot) => {
                    let body = policy_snapshot_body(&normalize_policy_snapshot(&snapshot));
                    if !body.is_empty() {
                        println!();
                        println!("{}", body);
                    }
                }
                Err(error) => eprintln!("policy body unavailable: {}", error),
            }
        }
        "fetch" => {
            fetch_policy(store, &path, record, url)?;
        }
        _ => unreachable!(),
    }
    Ok(0)
}

/// Shorter text than this is more likely a login or script-only page than a policy.
const POLICY_TEXT_MIN_CHARS: usize = 200;

fn policy_text_warning(text: &str, password_field: bool) -> Option<String> {
    let chars = text.trim().chars().count();
    if chars == 0 {
        Some("the fetched policy text is empty".to_string())
    } else if password_field {
        Some("the fetched page has a password field; it may be a login page".to_string())
    } else if chars < POLICY_TEXT_MIN_CHARS {
        Some(format!(
            "the fetched policy text is only {} characters; it may be a login or script-only page",
            chars
        ))
    } else {
        None
    }
}

fn has_password_field(html: &str) -> bool {
    let html = html.to_ascii_lowercase();
    ["type=\"password\"", "type='password'", "type=password"]
        .iter()
        .any(|attribute| html.contains(attribute))
}

fn scope_rows_by_asset(record: &Value) -> BTreeMap<String, Vec<&serde_json::Map<String, Value>>> {
    let mut rows: BTreeMap<String, Vec<&serde_json::Map<String, Value>>> = BTreeMap::new();
    for row in obj_get(record, "scope")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_object())
    {
        let asset = row.get("asset").and_then(|v| v.as_str()).unwrap_or("");
        rows.entry(asset.trim().to_string()).or_default().push(row);
    }
    rows
}

/// One line for each asset whose scope rows are gone or differ after a fetch.
fn scope_changes(old: &Value, new: &Value) -> Vec<String> {
    let new_rows = scope_rows_by_asset(new);
    let mut lines = vec![];
    for (asset, before) in scope_rows_by_asset(old) {
        let Some(after) = new_rows.get(&asset) else {
            lines.push(format!("scope row removed: {}", asset));
            continue;
        };
        let keys: std::collections::BTreeSet<&String> = before
            .iter()
            .chain(after)
            .flat_map(|row| row.keys())
            .collect();
        let values = |rows: &[&serde_json::Map<String, Value>], key: &str| {
            let mut values: Vec<String> = rows
                .iter()
                .map(|row| row.get(key).map(compact_json).unwrap_or_default())
                .collect();
            values.sort();
            values
        };
        let fields: Vec<&str> = keys
            .into_iter()
            .filter(|key| key.as_str() != "asset" && values(&before, key) != values(after, key))
            .map(|key| key.as_str())
            .collect();
        if !fields.is_empty() {
            lines.push(format!(
                "scope row changed: {} ({})",
                asset,
                fields.join(", ")
            ));
        }
    }
    lines
}

fn fetch_policy(store: &Store, path: &Path, mut record: Value, url: Option<String>) -> Res<()> {
    let platform = get_str(&record, "platform").unwrap_or_default();
    let handle = get_str(&record, "handle").unwrap_or_default();
    let reference = format!("{}/{}", platform, handle);
    let mut source = url
        .clone()
        .or_else(|| get_str(&record, "policy_url"))
        .unwrap_or_default();
    let result: Res<()> = (|| {
        let mut team: Option<Value> = None;
        let mut bugcrowd: Option<BugcrowdFetch> = None;
        let mut password_field = false;
        let mut raw_html: Option<String> = None;
        let mut fetch_page = |source: &str| -> Res<String> {
            let (html, final_url) = http_get_final(source)?;
            if redirected_to_login_wall(source, &final_url) {
                return zb_err(format!(
                    "policy fetch refused: {} redirected to a login wall ({}); file a needs-you request, or mark the saved version with save_snapshot loginWall/--login-wall",
                    url_text(source),
                    url_text(&final_url)
                ));
            }
            password_field = has_password_field(&html);
            let text = html_to_text(&html);
            raw_html = Some(html);
            Ok(text)
        };
        let policy_text: String;
        if platform == "hackerone" && url.is_none() {
            let t = fetch_h1_team(&handle)?;
            policy_text = t
                .get("policy")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            source = format!("https://hackerone.com/{}", handle);
            team = Some(t);
        } else if platform == "bugcrowd" && url.is_none() {
            match fetch_bugcrowd(&handle).ok() {
                Some((f, from_brief)) => {
                    if from_brief {
                        eprintln!(
                            "warning: fetched the public Bugcrowd brief; its in-scope targets are group-level only, so a hostname gate check may find no scope row - set a Bugcrowd API token for target-level scope"
                        );
                    }
                    source = f.source.clone();
                    policy_text = html_to_text(&f.policy_text);
                    bugcrowd = Some(f);
                }
                None => {
                    if source.is_empty() {
                        return zb_err("no policy URL: pass --url or set policy_url");
                    }
                    policy_text = fetch_page(&source)?;
                }
            }
        } else {
            if source.is_empty() {
                return zb_err("no policy URL: pass --url or set policy_url");
            }
            policy_text = fetch_page(&source)?;
        }
        let sha = policy_text_sha256(&policy_text);
        let fetched_at = utc_now();
        let previous = obj_get(&record, "policy").cloned().unwrap_or(Value::Null);
        let changed = previous.get("sha256").and_then(|v| v.as_str()) != Some(sha.as_str());
        let html = raw_html.as_deref().unwrap_or("");
        crate::snapshots::save_snapshot(
            store,
            &crate::snapshots::SnapshotSave {
                subject_kind: crate::snapshots::SubjectKind::Program,
                subject: &reference,
                kind: "rules",
                name: "policy",
                source: &source,
                text: &policy_text,
                html,
                not_stated: false,
                login_wall: false,
                keep_versions: crate::misc::snapshot_versions(store)?,
            },
        )?;
        let front_matter = format!(
            "---\nsource: {}\nfetched_at: {}\nsha256: {}\n---\n\n{}\n",
            source, fetched_at, sha, policy_text
        );
        atomic_write(&path.parent().unwrap().join("policy.md"), &front_matter)?;
        obj_mut(&mut record)?.insert(
            "policy".to_string(),
            make_obj(vec![
                ("fetched_at", Value::String(fetched_at.clone())),
                ("source", Value::String(source.clone())),
                ("sha256", Value::String(sha.clone())),
            ]),
        );
        let before = record.clone();
        if let Some(t) = &team {
            apply_h1_team(&mut record, t, Some(&fetched_at));
        }
        if let Some(b) = &bugcrowd {
            apply_bugcrowd_result(
                &mut record,
                b.rows.clone(),
                b.scope_rows.clone(),
                b.offers_bounties,
                &b.source,
                &fetched_at,
            );
        }
        validate_record("program", &record)?;
        store.write_record(path, &record)?;
        append_event(
            store,
            Some(&reference),
            "policy_fetch",
            Some(make_obj(vec![
                ("sha256", Value::String(sha)),
                ("changed", Value::Bool(changed)),
                ("source", Value::String(source.clone())),
            ])),
            None,
        )?;
        println!(
            "{}: policy fetched ({})",
            reference,
            if changed { "changed" } else { "unchanged" }
        );
        let text_warning = policy_text_warning(&policy_text, password_field);
        for warning in text_warning
            .into_iter()
            .chain(scope_changes(&before, &record))
        {
            eprintln!("warning: {}", redact(&warning));
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(()),
        Err(msg) => {
            let _ = append_event(
                store,
                Some(&reference),
                "policy_fetch_failed",
                Some(make_obj(vec![
                    ("source", Value::String(source.clone())),
                    ("error", Value::String(msg.clone())),
                ])),
                None,
            );
            zb_err(format!("policy fetch failed for {}: {}", reference, msg))
        }
    }
}

fn ruled_out_reason(store: &Store, program: &str) -> Option<String> {
    let events = store.read_events(program).ok()?;
    for event in events.iter().rev() {
        if get_str(event, "event").as_deref() != Some("ruled_out") {
            continue;
        }
        let mut reason: Option<String> = None;
        if let Some(data) = event.get("data") {
            if data.is_object() {
                reason = get_str(data, "reason");
            }
        }
        if reason.is_none() {
            reason = get_str(event, "reason");
        }
        if let Some(r) = reason {
            if !r.is_empty() {
                return Some(r);
            }
        }
    }
    None
}

fn normalize_policy_snapshot(text: &str) -> String {
    let bom = char::from_u32(0xFEFF).unwrap();
    let nl = char::from_u32(10).unwrap();
    let cr = char::from_u32(13).unwrap();
    let mut normalized = text.to_string();
    if let Some(stripped) = normalized.strip_prefix(bom) {
        normalized = stripped.to_string();
    }
    normalized
        .replace(&format!("{}{}", cr, nl), &nl.to_string())
        .replace(cr, &nl.to_string())
}

fn policy_snapshot_front_matter_sha(normalized: &str) -> Option<String> {
    let lines: Vec<&str> = normalized.split('\n').collect();
    if lines.is_empty() || lines[0] != "---" {
        return None;
    }
    let close_idx = (1..lines.len()).find(|&i| lines[i] == "---")?;
    let mut front_sha: Option<String> = None;
    for line in &lines[1..close_idx] {
        if let Some(rest) = line.strip_prefix("sha256:") {
            let v = rest.trim();
            front_sha = if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            };
        }
    }
    front_sha
}

fn policy_snapshot_body(normalized: &str) -> String {
    let nl = '\n';
    let lines: Vec<&str> = normalized.split(nl).collect();
    let mut body = normalized.to_string();
    if !lines.is_empty() && lines[0] == "---" {
        if let Some(close_idx) = (1..lines.len()).find(|&i| lines[i] == "---") {
            body = lines[close_idx + 1..].join(&nl.to_string());
            if let Some(stripped) = body.strip_prefix(nl) {
                body = stripped.to_string();
            }
        }
    }
    if body.ends_with(nl) {
        body.pop();
    }
    body
}

pub fn policy_snapshot_hashes(
    policy_path: &Path,
) -> (Option<String>, Option<String>, Option<&'static str>) {
    let program_dir = policy_path.parent().unwrap_or(Path::new("."));
    let bytes = match read_within(program_dir, "policy.md") {
        Ok(b) => b,
        Err(_) => return (None, None, Some("unreadable")),
    };
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(_) => return (None, None, Some("utf8")),
    };
    let normalized = normalize_policy_snapshot(&text);
    (
        policy_snapshot_front_matter_sha(&normalized),
        Some(policy_text_sha256(&policy_snapshot_body(&normalized))),
        None,
    )
}

fn program_scope(store: &Store, platform: &str, handle: &str) -> Res<Vec<Value>> {
    let (_, program) = store.load_program(&format!("{}/{}", platform, handle))?;
    Ok(program
        .get("scope")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default())
}

fn bound_program_matches(record_program: Option<&Value>, wanted: &str) -> bool {
    let Some(s) = record_program.and_then(|v| v.as_str()) else {
        return false;
    };
    if s.is_empty() {
        return false;
    }
    if s == wanted {
        return true;
    }
    let s_handle = s.rsplit('/').next().unwrap_or(s);
    let wanted_handle = wanted.rsplit('/').next().unwrap_or(wanted);
    (!s.contains('/') && s == wanted_handle) || (!wanted.contains('/') && s_handle == wanted)
}

fn resolve_bound_asset(
    store: &Store,
    program_ref: &str,
    explicit: &Option<String>,
    asset_from: &Option<(String, String)>,
) -> Res<Option<String>> {
    let Some((kind, reference)) = asset_from else {
        return Ok(explicit.clone());
    };
    if kind != "finding" && kind != "hunt" {
        return zb_err(format!(
            "gate check: --asset-from kind must be finding or hunt, got '{}'",
            kind
        ));
    }
    if reference.trim().is_empty() {
        return zb_err(format!("gate check: --asset-from {} needs a ref", kind));
    }
    let (_, record) = if kind == "finding" {
        store.load_finding(reference)?
    } else {
        store.load_hunt(reference)?
    };
    let record_program = obj_get(&record, "program");
    if !bound_program_matches(record_program, program_ref) {
        let shown = record_program
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("(none)");
        return zb_err(format!(
            "gate check: --asset-from {} {} belongs to program {}, not {}",
            kind, reference, shown, program_ref
        ));
    }
    let bound = match obj_get(&record, "asset") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    };
    let Some(bound_asset) = bound else {
        return zb_err(format!(
            "gate check: --asset-from {} {} has no asset (empty, null, or omitted); refusing to run",
            kind, reference
        ));
    };
    if let Some(given) = explicit {
        if given != &bound_asset {
            return zb_err(format!(
                "gate check: --asset '{}' disagrees with asset '{}' resolved from --asset-from {} {}",
                given, bound_asset, kind, reference
            ));
        }
    }
    Ok(Some(bound_asset))
}

fn ruled_out(record: &Value) -> bool {
    get_str(record, "state").as_deref() == Some("ineligible")
}

fn program_reference(record: &Value) -> String {
    format!(
        "{}/{}",
        get_str_or_empty(record, "platform"),
        get_str_or_empty(record, "handle")
    )
}

/// The whole gate check of an ineligible program.
fn gate_ruled_out(
    store: &Store,
    path: &Path,
    mut record: Value,
    asset: &Option<String>,
    as_json: bool,
) -> Res<i32> {
    let reference = program_reference(&record);
    let reason =
        ruled_out_reason(store, &reference).unwrap_or_else(|| "(no reason recorded)".to_string());
    let checked_at = utc_now();
    let mut gate_record = make_obj(vec![
        ("state", Value::String("ruled_out".to_string())),
        ("checked_at", Value::String(checked_at.clone())),
    ]);
    if let Some(a) = asset {
        obj_mut(&mut gate_record)?.insert("asset".to_string(), Value::String(a.clone()));
    }
    obj_mut(&mut record)?.insert("gate".to_string(), gate_record);
    validate_record("program", &record)?;
    store.write_record(path, &record)?;
    append_event(
        store,
        Some(&reference),
        "gate_check",
        Some(make_obj(vec![
            ("result", Value::String("RULED_OUT".to_string())),
            ("reasons", Value::Array(vec![Value::String(reason.clone())])),
        ])),
        None,
    )?;
    if as_json {
        print_json(&make_obj(vec![
            ("program", Value::String(reference.clone())),
            ("result", Value::String("RULED_OUT".to_string())),
            ("reason", Value::String(reason.clone())),
            ("checked_at", Value::String(checked_at)),
        ]));
    } else {
        println!("RULED_OUT: {}", reference);
        println!("  - {}", reason);
    }
    Ok(3)
}

pub fn cmd_gate(
    store: &Store,
    program_ref: String,
    as_json: bool,
    asset: Option<String>,
    asset_from: Option<(String, String)>,
    max_age_days: i64,
    live: bool,
) -> Res<i32> {
    let asset = resolve_bound_asset(store, &program_ref, &asset, &asset_from)?;
    if live && asset.as_deref().map_or(true, |a| a.trim().is_empty()) {
        return zb_err("gate check: --live needs an asset (--asset or --asset-from)");
    }
    let (path, record) = store.load_program(&program_ref)?;
    if ruled_out(&record) {
        return gate_ruled_out(store, &path, record, &asset, as_json);
    }
    // Network waits end before the record is read for the verdict: writing
    // back a copy read before them would undo a change made meanwhile.
    let fetched = live.then(|| {
        crate::gate_live::fetch(
            &get_str_or_empty(&record, "platform"),
            &get_str_or_empty(&record, "handle"),
        )
    });
    let github = asset
        .as_ref()
        .and_then(|a| Some((a, crate::misc::github_archived(a)?)));
    let (path, mut record) = store.load_program(&program_ref)?;
    if ruled_out(&record) {
        return gate_ruled_out(store, &path, record, &asset, as_json);
    }
    let reference = program_reference(&record);
    let mut reasons: Vec<String> = vec![];
    let state_val = obj_get(&record, "state").cloned().unwrap_or(Value::Null);
    if state_val.as_str() != Some("open") {
        let shown = match state_val.as_str() {
            Some(s) if PROGRAM_STATES.contains(&s) => format!("\'{}\'", s),
            _ => mask_value(&state_val),
        };
        reasons.push(format!("state is {}, not \'open\'", shown));
    }
    if obj_get(&record, "offers_bounties") != Some(&Value::Bool(true)) {
        reasons.push("offers_bounties is not true".to_string());
    }
    let scope: Vec<Value> = record
        .get("scope")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if let Some(tested) = &asset {
        reasons.extend(crate::scope::judge(&scope, tested).reasons());
    } else if let Some(reason) = crate::scope::unbound_refusal(&scope) {
        reasons.push(reason.to_string());
    }
    let live_check = fetched
        .zip(asset.as_deref())
        .map(|(fetched, tested)| crate::gate_live::judge(fetched, &scope, tested));
    let live_rows: &[Value] = live_check.as_ref().map_or(&[], |c| &c.rows);
    for blocker in live_check.iter().flat_map(|c| &c.blockers) {
        // The saved rows may have refused the asset for the same reason.
        if !reasons.contains(blocker) {
            reasons.push(format!("live scope: {}", blocker));
        }
    }
    let mut warnings: Vec<String> = vec![];
    if let Some((tested, archived)) = github {
        match archived {
            Ok(false) => {}
            Ok(true) => {
                warnings.push(format!("repository {} is archived on GitHub", tested));
                // With an archived row the verdict reports the exclusion itself.
                if crate::scope::archived_rows(&scope, tested).next().is_none() {
                    let excluding = crate::scope::archived_excluding_row(&scope, tested)
                        .or_else(|| crate::scope::archived_excluding_row(live_rows, tested));
                    if let Some(row) = excluding {
                        reasons.push(format!(
                            "scope row '{}' excludes archived repositories (exclude_archived) and '{}' is archived on GitHub",
                            row.get("asset").and_then(|v| v.as_str()).unwrap_or(""),
                            tested
                        ));
                    }
                }
            }
            Err(why) => warnings.push(format!("archived state not checked: {}", why)),
        }
    }
    let meta = obj_get(&record, "policy").cloned().unwrap_or(Value::Null);
    let policy_path = path.parent().unwrap().join("policy.md");
    let has_fetched = meta
        .get("fetched_at")
        .map(|v| value_is_truthy(Some(v)))
        .unwrap_or(false);
    if !policy_path.is_file() || !has_fetched {
        reasons.push("no policy snapshot".to_string());
    } else {
        let fetched_raw = meta
            .get("fetched_at")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        match parse_ts(&fetched_raw) {
            Err(_) => reasons.push(format!(
                "invalid policy fetched_at: {}",
                mask_value_str(&fetched_raw)
            )),
            Ok(fetched) => {
                let age_days = (chrono::Utc::now() - fetched).num_seconds() as f64 / 86400.0;
                if age_days > max_age_days as f64 {
                    reasons.push(format!(
                        "policy snapshot is older than {} days",
                        max_age_days
                    ));
                }
                let meta_sha = meta
                    .get("sha256")
                    .and_then(|v| v.as_str())
                    .filter(|s| is_sha256_hex(s))
                    .map(|s| s.to_string());
                let (front_sha, body_sha, snapshot_error) = policy_snapshot_hashes(&policy_path);
                if snapshot_error == Some("utf8") {
                    reasons.push("policy snapshot is not valid UTF-8".to_string());
                } else if snapshot_error == Some("unreadable") {
                    reasons.push("policy snapshot unreadable".to_string());
                } else if meta_sha.is_none() {
                    reasons.push("no recorded policy hash; refetch policy snapshot".to_string());
                } else if let Some(stored) = &meta_sha {
                    if let Some(front) = &front_sha {
                        if stored != front {
                            reasons.push("policy snapshot hash mismatch: recorded hash differs from snapshot frontmatter hash".to_string());
                        } else if body_sha.as_deref() != Some(front.as_str()) {
                            reasons.push(
                                "policy snapshot body does not match its frontmatter hash"
                                    .to_string(),
                            );
                        }
                    } else if body_sha.as_deref() != Some(stored.as_str()) {
                        reasons.push(
                            "policy snapshot body does not match the recorded hash".to_string(),
                        );
                    }
                }
            }
        }
    }
    let missing = crate::snapshots::missing_required_snapshots(
        store,
        crate::snapshots::SubjectKind::Program,
        &reference,
    )?;
    if !missing.is_empty() {
        reasons.push(format!(
            "missing program snapshots: {}",
            missing.join(", ")
        ));
    }
    let platform_id = get_str_or_empty(&record, "platform");
    let (platform_found, missing_platform, platform_problem) =
        crate::snapshots::platform_gap(store, &platform_id)?;
    if !platform_found {
        if platform_id.trim().is_empty() {
            reasons.push("platform rules missing: program has no platform".to_string());
        } else {
            reasons.push(format!(
                "platform rules missing for {}: {}",
                name_text_str(&platform_id),
                platform_problem.unwrap_or_else(|| "platform record not found".to_string())
            ));
        }
    } else if !missing_platform.is_empty() {
        reasons.push(format!(
            "missing platform rules for {}: {}",
            name_text_str(&platform_id),
            missing_platform.join(", ")
        ));
    }
    let unverified = live_check.as_ref().and_then(|c| c.unverified.as_ref());
    let result = if !reasons.is_empty() {
        "BLOCKED"
    } else if unverified.is_some() {
        "BY_HAND"
    } else {
        "PASS"
    };
    if let Some(why) = unverified {
        reasons.push(format!("live scope not verified: {}", why));
    }
    let checked_at = utc_now();
    let mut gate_record = make_obj(vec![
        ("state", Value::String(result.to_lowercase())),
        ("checked_at", Value::String(checked_at.clone())),
    ]);
    if let Some(a) = &asset {
        obj_mut(&mut gate_record)?.insert("asset".to_string(), Value::String(a.clone()));
    }
    obj_mut(&mut record)?.insert("gate".to_string(), gate_record);
    validate_record("program", &record)?;
    store.write_record(&path, &record)?;
    let mut event_data = make_obj(vec![
        ("result", Value::String(result.to_string())),
        (
            "reasons",
            Value::Array(reasons.iter().map(|r| Value::String(r.clone())).collect()),
        ),
    ]);
    if let Some(a) = &asset {
        obj_mut(&mut event_data)?.insert("asset".to_string(), Value::String(a.clone()));
    }
    let warning_values: Vec<Value> = warnings.iter().map(|w| Value::String(w.clone())).collect();
    obj_mut(&mut event_data)?.insert("warnings".to_string(), Value::Array(warning_values.clone()));
    if let Some(check) = &live_check {
        obj_mut(&mut event_data)?.insert("live".to_string(), check.evidence.clone());
    }
    append_event(
        store,
        Some(&reference),
        "gate_check",
        Some(event_data),
        None,
    )?;
    if as_json {
        let mut payload = make_obj(vec![
            ("program", Value::String(reference.clone())),
            ("result", Value::String(result.to_string())),
            (
                "reasons",
                Value::Array(reasons.iter().map(|r| Value::String(r.clone())).collect()),
            ),
            ("warnings", Value::Array(warning_values)),
            ("checked_at", Value::String(checked_at)),
        ]);
        if let Some(a) = &asset {
            obj_mut(&mut payload)?.insert("asset".to_string(), Value::String(a.clone()));
        }
        if let Some(check) = &live_check {
            obj_mut(&mut payload)?.insert("live".to_string(), check.evidence.clone());
        }
        print_json(&payload);
    } else {
        println!("{}: {}", result, reference);
        for r in &reasons {
            println!("  - {}", r);
        }
        for w in &warnings {
            println!("  warning: {}", w);
        }
        if let Some(check) = &live_check {
            println!("  {}", crate::gate_live::evidence_line(&check.evidence));
        }
    }
    Ok(if result == "PASS" { 0 } else { 2 })
}

fn snapshot_subject(
    store: &Store,
    program: Option<&str>,
    platform: Option<&str>,
) -> Res<(crate::snapshots::SubjectKind, String)> {
    match (program, platform) {
        (Some(reference), None) => {
            let (_, record) = store.load_program(reference)?;
            Ok((
                crate::snapshots::SubjectKind::Program,
                format!(
                    "{}/{}",
                    get_str_or_empty(&record, "platform"),
                    get_str_or_empty(&record, "handle")
                ),
            ))
        }
        (None, Some(id)) => {
            let path = store.platform_file(id)?;
            if !store.record_exists(&path) {
                return zb_err(format!("platform not found: {}", name_text_str(id)));
            }
            Ok((crate::snapshots::SubjectKind::Platform, id.to_string()))
        }
        (Some(_), Some(_)) => zb_err("pass either --program or --platform, not both"),
        (None, None) => zb_err("pass --program REF or --platform ID"),
    }
}

fn snapshot_outcome_json(
    subject_kind: crate::snapshots::SubjectKind,
    subject: &str,
    kind: &str,
    name: &str,
    outcome: &crate::snapshots::SnapshotOutcome,
) -> Value {
    make_obj(vec![
        ("subject_kind", Value::String(subject_kind.name().to_string())),
        ("subject", Value::String(subject.to_string())),
        ("kind", Value::String(kind.to_string())),
        ("name", Value::String(name.to_string())),
        ("version", Value::from(outcome.version)),
        ("changed", Value::Bool(outcome.changed)),
        ("sha256", Value::String(outcome.sha256.clone())),
        ("kept_versions", Value::from(outcome.kept_versions)),
    ])
}

fn snapshot_body(
    text: Option<String>,
    html: Option<String>,
    payload_stdin: bool,
    not_stated: bool,
    login_wall: bool,
) -> Res<(String, String, bool)> {
    if login_wall {
        if text.is_some() || html.is_some() || payload_stdin || not_stated {
            return zb_err(
                "snapshot save --login-wall takes no --text, --html, --payload-stdin or --not-stated",
            );
        }
        return Ok((String::new(), String::new(), false));
    }
    if payload_stdin {
        if text.is_some() || html.is_some() || not_stated {
            return zb_err(
                "snapshot save takes --payload-stdin or --text/--html/--not-stated, not both",
            );
        }
        let mut raw = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw)
            .map_err(|e| format!("snapshot stdin: {}", e))?;
        let payload = crate::snapshots::parse_snapshot_payload(&raw)
            .map_err(|e| format!("snapshot stdin payload: {}", e))?;
        return Ok((payload.text, payload.html, false));
    }
    if not_stated {
        if text.is_some() || html.is_some() {
            return zb_err("snapshot save --not-stated takes no --text or --html");
        }
        return Ok((String::new(), String::new(), true));
    }
    let text = text.ok_or_else(|| "snapshot save needs --text, --payload-stdin or --not-stated".to_string())?;
    let html = html.ok_or_else(|| "snapshot save needs --html, --payload-stdin or --not-stated".to_string())?;
    Ok((text, html, false))
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_snapshot_save(
    store: &Store,
    program: Option<String>,
    platform: Option<String>,
    kind: String,
    name: String,
    source: String,
    text: Option<String>,
    html: Option<String>,
    payload_stdin: bool,
    not_stated: bool,
    login_wall: bool,
) -> Res<i32> {
    let (subject_kind, subject) = snapshot_subject(store, program.as_deref(), platform.as_deref())?;
    let (text, html, not_stated) =
        snapshot_body(text, html, payload_stdin, not_stated, login_wall)?;
    let outcome = crate::snapshots::save_snapshot(
        store,
        &crate::snapshots::SnapshotSave {
            subject_kind,
            subject: &subject,
            kind: &kind,
            name: &name,
            source: &source,
            text: &text,
            html: &html,
            not_stated,
            login_wall,
            keep_versions: crate::misc::snapshot_versions(store)?,
        },
    )?;
    print_json(&snapshot_outcome_json(
        subject_kind, &subject, &kind, &name, &outcome,
    ));
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_snapshot_fetch(
    store: &Store,
    program: Option<String>,
    platform: Option<String>,
    kind: String,
    name: String,
    url: String,
    login: bool,
) -> Res<i32> {
    let (subject_kind, subject) = snapshot_subject(store, program.as_deref(), platform.as_deref())?;
    let (html, text) = if login {
        let capture = crate::cdp::capture(store, &url)?;
        (capture.html, capture.text)
    } else {
        let (html, final_url) = http_get_final(&url)?;
        if redirected_to_login_wall(&url, &final_url) {
            return zb_err(format!(
                "snapshot fetch refused: {} redirected to a login wall ({}); file a needs-you request, or mark the saved version with save_snapshot loginWall/--login-wall",
                url_text(&url),
                url_text(&final_url)
            ));
        }
        let text = html_to_text(&html);
        (html, text)
    };
    let outcome = crate::snapshots::save_snapshot(
        store,
        &crate::snapshots::SnapshotSave {
            subject_kind,
            subject: &subject,
            kind: &kind,
            name: &name,
            source: &url,
            text: &text,
            html: &html,
            not_stated: false,
            login_wall: false,
            keep_versions: crate::misc::snapshot_versions(store)?,
        },
    )?;
    print_json(&snapshot_outcome_json(
        subject_kind, &subject, &kind, &name, &outcome,
    ));
    Ok(0)
}

fn has_login_wall_segment(url: &str) -> bool {
    let Ok(parsed) = zb_http::parse_url(url) else {
        return false;
    };
    let path = parsed
        .path
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    path.split('/').any(|segment| {
        matches!(
            segment.to_ascii_lowercase().as_str(),
            "login" | "signin" | "sign-in"
        )
    })
}

fn redirected_to_login_wall(requested: &str, final_url: &str) -> bool {
    has_login_wall_segment(final_url) && !has_login_wall_segment(requested)
}

pub fn cmd_snapshot_list(
    store: &Store,
    program: Option<String>,
    platform: Option<String>,
    as_json: bool,
) -> Res<i32> {
    let (subject_kind, subject) = snapshot_subject(store, program.as_deref(), platform.as_deref())?;
    let entries = crate::snapshots::list_snapshots(store, subject_kind, &subject)?;
    if as_json {
        print_json(&Value::Array(entries));
    } else {
        for entry in &entries {
            println!(
                "{}\t{}\t{}\t{}\t{}",
                get_str_or_empty(entry, "kind"),
                get_str_or_empty(entry, "name"),
                entry.get("version").map(python_str).unwrap_or_default(),
                get_str_or_empty(entry, "fetched_at"),
                get_str_or_empty(entry, "source")
            );
        }
    }
    Ok(0)
}

pub fn cmd_snapshot_gaps(store: &Store, as_json: bool) -> Res<i32> {
    let entries = crate::snapshots::snapshot_gaps(store)?;
    if as_json {
        print_json(&Value::Array(entries));
        return Ok(0);
    }
    for entry in &entries {
        let program = get_str_or_empty(entry, "program");
        let missing_program: Vec<String> = entry
            .get("missing_program_snapshots")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if !missing_program.is_empty() {
            println!(
                "{}: missing program snapshots: {}",
                program,
                missing_program.join(", ")
            );
        }
        let platform = get_str_or_empty(entry, "platform");
        let platform_found = entry
            .get("platform_found")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if platform_found {
            let missing_platform: Vec<String> = entry
                .get("missing_platform_rules")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !missing_platform.is_empty() {
                println!(
                    "{}: missing platform rules for {}: {}",
                    program,
                    platform,
                    missing_platform.join(", ")
                );
            }
        } else if platform.trim().is_empty() {
            println!(
                "{}: platform rules missing: program has no platform",
                program
            );
        } else {
            let problem = get_str_or_empty(entry, "platform_problem");
            let problem = if problem.is_empty() {
                "platform record not found".to_string()
            } else {
                problem
            };
            println!(
                "{}: platform rules missing for {}: {}",
                program, platform, problem
            );
        }
    }
    Ok(0)
}

pub fn cmd_snapshot_show(
    store: &Store,
    program: Option<String>,
    platform: Option<String>,
    kind: String,
    name: String,
    version: Option<i64>,
    form: Option<String>,
) -> Res<i32> {
    let (subject_kind, subject) = snapshot_subject(store, program.as_deref(), platform.as_deref())?;
    let form = crate::snapshots::SnapshotForm::parse(form.as_deref().unwrap_or("text"))?;
    let body = crate::snapshots::read_snapshot(
        store,
        subject_kind,
        &subject,
        &kind,
        &name,
        version,
        form,
    )?;
    print!("{}", body);
    Ok(0)
}

#[allow(dead_code)]
fn _unused(_m: &Map<String, Value>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_git_origin_accepts_http_https_and_rejects_ssh_or_local_paths() {
        assert_eq!(
            normalize_git_origin("http://127.0.0.1:8765/").unwrap(),
            "http://127.0.0.1:8765"
        );
        assert_eq!(
            normalize_git_origin("https://zb.example.com/prefix/").unwrap(),
            "https://zb.example.com/prefix"
        );
        for bad in [
            "",
            "ssh://host/path",
            "host:path",
            "/tmp/store",
            "file:///tmp/store",
            "http://user:pass@host:1",
            "https://host/path?x=1",
            "https://host/path#frag",
            "https://host:notaport",
            "http://host/a b",
            "http://host/../escape",
        ] {
            assert!(
                normalize_git_origin(bad).is_err(),
                "{:?} must be rejected",
                bad
            );
        }
    }
}
