use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::store::resolve_root;
use crate::util::*;

pub const SERVER_NAME: &str = "zb";
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const ADD_TIMEOUT: Duration = Duration::from_secs(30);

/// Global OpenCode config path, mirroring what "opencode mcp add --global"
/// consults: $OPENCODE_CONFIG_DIR/opencode.json, else
/// $XDG_CONFIG_HOME/opencode/opencode.json, else
/// $HOME/.config/opencode/opencode.json. Empty env values count as unset;
/// OPENCODE_CONFIG (single file) is ignored by "mcp add", so it is ignored
/// here too. Env values are taken literally: opencode does not expand a
/// leading "~" in OPENCODE_CONFIG_DIR or XDG_CONFIG_HOME, so neither do we
/// (a "~/..." value stays a relative path literally named "~").
pub fn config_path_from(config_dir: Option<&str>, xdg: Option<&str>, home: &Path) -> PathBuf {
    if let Some(dir) = config_dir.filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join("opencode.json");
    }
    if let Some(dir) = xdg.filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join("opencode").join("opencode.json");
    }
    home.join(".config").join("opencode").join("opencode.json")
}

fn absolutize_literal(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return normalize_lexical(path);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    normalize_lexical(&cwd.join(path))
}

pub fn opencode_config_path() -> PathBuf {
    let raw = config_path_from(
        std::env::var("OPENCODE_CONFIG_DIR").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        &home_dir(),
    );
    absolutize_literal(&raw)
}

/// Which existing file the direct (opencode-absent) fallback writes: an
/// existing opencode.jsonc with no opencode.json wins (that is the file
/// opencode edits in a jsonc-only directory), otherwise opencode.json.
pub fn fallback_config_file(dir: &Path) -> PathBuf {
    let json = dir.join("opencode.json");
    let jsonc = dir.join("opencode.jsonc");
    if jsonc.is_file() && !json.is_file() {
        jsonc
    } else {
        json
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectTarget {
    Local { exe: String, store: PathBuf },
    Remote { dest: String, remote_store: String },
    Http { exe: String, url: String },
}

impl ConnectTarget {
    pub fn command_argv(&self) -> Vec<String> {
        match self {
            ConnectTarget::Local { exe, .. } => vec![exe.clone(), "mcp".to_string()],
            ConnectTarget::Remote { dest, remote_store } => remote_command(dest, remote_store),
            ConnectTarget::Http { exe, url } => vec![
                exe.clone(),
                "mcp".to_string(),
                "proxy".to_string(),
                "--url".to_string(),
                url.clone(),
            ],
        }
    }

    pub fn store_label(&self) -> String {
        match self {
            ConnectTarget::Local { store, .. } => store.display().to_string(),
            ConnectTarget::Remote { remote_store, .. } => remote_store.clone(),
            ConnectTarget::Http { url, .. } => url.clone(),
        }
    }

    fn describe(&self) -> String {
        match self {
            ConnectTarget::Local { exe, store } => format!(
                "type local, command [{}, mcp], environment ZUBUG_DATA={}",
                exe,
                store.display()
            ),
            ConnectTarget::Remote { dest, remote_store } => format!(
                "type local, command [ssh, {}, {}]",
                dest,
                remote_command_string(remote_store)
            ),
            ConnectTarget::Http { exe, url } => {
                format!("type local, command [{}, mcp, proxy, --url, {}]", exe, url)
            }
        }
    }
}

pub fn remote_command_string(remote_store: &str) -> String {
    format!("ZUBUG_DATA={} zb mcp", remote_store)
}

pub fn remote_command(dest: &str, remote_store: &str) -> Vec<String> {
    vec![
        "ssh".to_string(),
        dest.to_string(),
        remote_command_string(remote_store),
    ]
}

pub fn validate_remote_store(remote_store: &str) -> Res<()> {
    let bad = remote_store.is_empty()
        || remote_store.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '`'
                        | '$'
                        | '\\'
                        | ';'
                        | '&'
                        | '|'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '~'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '#'
                        | '!'
                )
        });
    if bad {
        return zb_err(
            "--remote-store must be a plain absolute path on the remote host: no whitespace, no '~' (it would expand on the remote shell), and no shell metacharacters"
                .to_string(),
        );
    }
    Ok(())
}

pub fn remote_target(dest: &str, remote_store: &str) -> Res<ConnectTarget> {
    if dest.is_empty() {
        return zb_err("--remote needs a destination: an ssh alias or user@host".to_string());
    }
    if dest.starts_with('-') {
        return zb_err(
            "--remote destination must not start with '-' (ssh would parse it as an option)"
                .to_string(),
        );
    }
    if dest.chars().any(|c| c.is_whitespace()) {
        return zb_err("--remote destination must not contain whitespace".to_string());
    }
    validate_remote_store(remote_store)?;
    Ok(ConnectTarget::Remote {
        dest: dest.to_string(),
        remote_store: remote_store.to_string(),
    })
}

pub fn connect_target_for(
    exe: &str,
    store: &Path,
    remote: Option<&str>,
    remote_store: Option<&str>,
    http: Option<&str>,
) -> Res<ConnectTarget> {
    if let Some(http) = http {
        if remote.is_some() || remote_store.is_some() {
            return zb_err("--http cannot be combined with --remote/--remote-store".to_string());
        }
        let parsed = crate::client::parse_url(http)?;
        return Ok(ConnectTarget::Http {
            exe: exe.to_string(),
            url: format!("http://{}{}", parsed.authority(), parsed.path),
        });
    }
    match (remote, remote_store) {
        (None, None) => Ok(ConnectTarget::Local {
            exe: exe.to_string(),
            store: store.to_path_buf(),
        }),
        (Some(dest), Some(remote_store)) => remote_target(dest, remote_store),
        (Some(_), None) => {
            zb_err("--remote requires --remote-store <store path on the remote host>".to_string())
        }
        (None, Some(_)) => zb_err("--remote-store requires --remote".to_string()),
    }
}

pub fn expected_entry_for(target: &ConnectTarget) -> Value {
    match target {
        ConnectTarget::Local { exe, store } => json!({
            "type": "local",
            "command": [exe, "mcp"],
            "environment": {"ZUBUG_DATA": store.display().to_string()},
        }),
        ConnectTarget::Remote { .. } | ConnectTarget::Http { .. } => json!({
            "type": "local",
            "command": target.command_argv(),
        }),
    }
}

fn entry_shape_ok_for(entry: &Value, target: &ConnectTarget) -> bool {
    let common_ok = entry.get("type") == Some(&json!("local"))
        && entry.get("url").is_none()
        && entry.get("disabled") != Some(&Value::Bool(true))
        && entry.get("oauth").is_none();
    if !common_ok {
        return false;
    }
    match target {
        ConnectTarget::Local { exe, store } => {
            entry.get("command") == Some(&json!([exe, "mcp"]))
                && entry.get("environment")
                    == Some(&json!({"ZUBUG_DATA": store.display().to_string()}))
        }
        ConnectTarget::Remote { .. } | ConnectTarget::Http { .. } => {
            entry.get("command") == Some(&json!(target.command_argv()))
                && entry.get("environment").is_none()
        }
    }
}

fn entry_of(config: &Value) -> Option<&Value> {
    config.get("mcp")?.get("servers")?.get(SERVER_NAME)
}

/// A legacy v1 direct "mcp"."zb" entry of any shape. "opencode mcp add"
/// only writes "mcp"."servers"."zb" and leaves such an entry in place, so
/// delegation would silently leave two zb entries; the postcheck rejects
/// it instead (the direct fallback merge removes it itself).
fn has_direct_legacy_zb(config: &Value) -> bool {
    config
        .get("mcp")
        .and_then(|mcp| mcp.as_object())
        .map(|mcp| mcp.contains_key(SERVER_NAME))
        .unwrap_or(false)
}

fn legacy_direct_error(path: &Path) -> String {
    format!(
        "{}: contains a legacy direct mcp.zb entry alongside mcp.servers.zb (opencode mcp add does not remove it); remove the direct mcp.zb entry, keep only mcp.servers.zb, then rerun zb mcp connect",
        path.display()
    )
}

/// Minimal JSONC tolerance for readback: strip // and /* */ comments and
/// trailing commas outside string literals, then strict-parse. String
/// contents (including "//" in URLs and escaped quotes) are preserved.
pub fn parse_jsonc(text: &str) -> Result<Value, String> {
    let stripped = strip_trailing_commas(&strip_comments(text));
    serde_json::from_str::<Value>(&stripped).map_err(|e| e.to_string())
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.next();
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                let mut closed = false;
                for skipped in chars.by_ref() {
                    if prev == '*' && skipped == '/' {
                        closed = true;
                        break;
                    }
                    prev = skipped;
                }
                let _ = closed;
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

fn strip_trailing_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            ',' => {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j >= chars.len() || (chars[j] != '}' && chars[j] != ']') {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

fn read_tolerant(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    parse_jsonc(&text).map_err(|e| format!("{}: {}", path.display(), e))
}

/// The exact delegation argv: opencode mcp add --global
/// --env ZUBUG_DATA=<store> zb -- <exe> mcp
pub fn delegation_argv_for(target: &ConnectTarget) -> Vec<String> {
    match target {
        ConnectTarget::Local { exe, store } => {
            vec![
                "mcp".to_string(),
                "add".to_string(),
                "--global".to_string(),
                "--env".to_string(),
                format!("ZUBUG_DATA={}", store.display()),
                SERVER_NAME.to_string(),
                "--".to_string(),
                exe.clone(),
                "mcp".to_string(),
            ]
        }
        ConnectTarget::Remote { .. } | ConnectTarget::Http { .. } => {
            let mut argv = vec![
                "mcp".to_string(),
                "add".to_string(),
                "--global".to_string(),
                SERVER_NAME.to_string(),
                "--".to_string(),
            ];
            argv.extend(target.command_argv());
            argv
        }
    }
}

/// Extract the edited file path from "opencode mcp add" stdout
/// (MCP server "zb" added to <path>).
pub fn parse_edited_path(output: &str) -> Option<PathBuf> {
    for line in output.lines() {
        if let Some(pos) = line.find("added to ") {
            let rest = line[pos + "added to ".len()..].trim();
            if !rest.is_empty() {
                return Some(PathBuf::from(rest));
            }
        }
    }
    None
}

fn edited_candidate(dir: &Path, hint: Option<&Path>) -> PathBuf {
    if let Some(p) = hint {
        if p.is_file() {
            return p.to_path_buf();
        }
    }
    let json = dir.join("opencode.json");
    if json.is_file() {
        return json;
    }
    let jsonc = dir.join("opencode.jsonc");
    if jsonc.is_file() {
        return jsonc;
    }
    json
}

/// Post-registration readback check after delegating to "opencode mcp add".
/// Probes (opencode 2.4.6) showed add replaces an existing zb entry
/// wholesale (type/url/disabled/environment/custom all replaced) and edits
/// opencode.jsonc in a jsonc-only directory, but edits opencode.json when
/// both files exist while list still reads a conflicting zb entry from the
/// .jsonc sibling, and exits 0 while corrupting a garbage file. So: the
/// edited file must tolerant-parse and hold the expected shape, and no
/// sibling file may hold a different zb entry or fail to parse. A legacy
/// direct "mcp"."zb" entry in either file is likewise rejected (add never
/// removes it; only the direct fallback merge does). Any mismatch is an
/// honest error naming the file to fix.
pub fn postcheck_registration_for(
    dir: &Path,
    edited_hint: Option<&Path>,
    target: &ConnectTarget,
) -> Res<PathBuf> {
    let edited = edited_candidate(dir, edited_hint);
    let config = read_tolerant(&edited).map_err(|e| {
        format!(
            "{}: opencode mcp add reported success but the registered zb entry could not be verified ({}); repair the file manually, then rerun zb mcp connect",
            edited.display(),
            e
        )
    })?;
    match entry_of(&config) {
        Some(entry) if entry_shape_ok_for(entry, target) => {}
        _ => {
            return zb_err(format!(
                "{}: opencode mcp add reported success but mcp.servers.zb does not have the expected local shape ({}); fix the entry manually, then rerun zb mcp connect",
                edited.display(),
                target.describe()
            ));
        }
    }
    if has_direct_legacy_zb(&config) {
        return zb_err(legacy_direct_error(&edited));
    }
    for sibling in [dir.join("opencode.json"), dir.join("opencode.jsonc")] {
        if sibling == edited || !sibling.is_file() {
            continue;
        }
        let config = read_tolerant(&sibling).map_err(|e| {
            format!(
                "{}: sibling config could not be parsed ({}); it may shadow the registered zb entry - fix or remove it, then rerun zb mcp connect",
                sibling.display(),
                e
            )
        })?;
        if has_direct_legacy_zb(&config) {
            return zb_err(legacy_direct_error(&sibling));
        }
        if let Some(entry) = entry_of(&config) {
            if !entry_shape_ok_for(entry, target) {
                return zb_err(format!(
                    "{}: contains a zb entry that differs from the registered one and shadows it (opencode reads this file for zb); remove or update that entry, then rerun zb mcp connect",
                    sibling.display()
                ));
            }
        }
    }
    Ok(edited)
}

/// Insert (or wholesale replace) the "zb" local MCP server entry in an
/// OpenCode config value shaped like {"mcp": {"servers": {"zb": ...}}},
/// preserving every unrelated key and server. A legacy v1 direct
/// "mcp"."zb" entry is removed so exactly one "zb" entry remains.
/// Validation happens before any mutation: a config whose "mcp" or
/// "servers" is not an object is rejected unchanged, so a caller
/// persisting the value afterwards never clobbers a bad file with a
/// half-applied edit. Used only by the direct fallback when opencode is
/// absent from PATH.
pub fn apply_zb_entry_for(config: &mut Value, target: &ConnectTarget) -> Res<()> {
    let Some(root) = config.as_object() else {
        return zb_err("top level must be a JSON object".to_string());
    };
    if let Some(mcp) = root.get("mcp") {
        if !mcp.is_object() {
            return zb_err("\"mcp\" must be a JSON object".to_string());
        }
        if let Some(servers) = mcp.as_object().and_then(|m| m.get("servers")) {
            if !servers.is_object() {
                return zb_err("\"mcp.servers\" must be a JSON object".to_string());
            }
        }
    }
    let root = config.as_object_mut().expect("checked object above");
    let mcp = root
        .entry("mcp".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let mcp = mcp.as_object_mut().expect("checked object above");
    mcp.remove("zb");
    let servers = mcp
        .entry("servers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers = servers.as_object_mut().expect("checked object above");
    servers.insert(SERVER_NAME.to_string(), expected_entry_for(target));
    Ok(())
}

/// Direct fallback (opencode absent from PATH): read (when present), merge
/// and atomically rewrite the OpenCode config at "path". A missing file
/// starts from an empty object; an empty or whitespace-only file does the
/// same. Any other unparsable or wrongly shaped content is an error and
/// the file is left byte-for-byte untouched: this strict-JSON merge
/// refuses JSONC (comments, trailing commas) rather than silently
/// rewriting it. When opencode is present, registration is delegated to
/// "opencode mcp add" instead, which handles JSONC itself.
pub fn write_zb_entry_for(path: &Path, target: &ConnectTarget) -> Res<()> {
    let mut config = if path.is_file() {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
        if text.trim().is_empty() {
            Value::Object(Map::new())
        } else {
            serde_json::from_str::<Value>(&text)
                .map_err(|e| format!("{}: invalid JSON: {}", path.display(), e))?
        }
    } else {
        Value::Object(Map::new())
    };
    apply_zb_entry_for(&mut config, target).map_err(|e| format!("{}: {}", path.display(), e))?;
    atomic_write(path, &json_dumps(&config))
}

#[derive(Debug)]
pub enum Verify {
    Connected,
    NotShown { detail: String },
    ListFailed { detail: String },
    OpencodeAbsent,
}

fn find_on_path(prog: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(prog);
        if let Ok(meta) = std::fs::metadata(&candidate) {
            use std::os::unix::fs::PermissionsExt;
            if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
                return Some(candidate);
            }
        }
    }
    None
}

fn summarize(output: &str) -> String {
    let joined: Vec<&str> = output
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .take(3)
        .collect();
    let text = joined.join(" | ");
    text.chars().take(300).collect()
}

fn list_output_shows_connected(output: &str) -> bool {
    output.lines().any(|line| {
        let mut has_name = false;
        let mut has_connected = false;
        for token in line.split_whitespace() {
            if token == SERVER_NAME {
                has_name = true;
            }
            if token == "connected" {
                has_connected = true;
            }
        }
        has_name && has_connected
    })
}

struct RunOut {
    timed_out: bool,
    succeeded: bool,
    output: String,
}

/// Run a command with captured stdout+stderr and a hard deadline. On
/// timeout the child is killed and the reader handles are dropped (not
/// joined): a grandchild holding the pipes must not block past the
/// deadline. On normal exit the readers are joined.
fn run_capture(exe: &Path, args: &[String], timeout: Duration) -> RunOut {
    let mut child = match Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RunOut {
                timed_out: false,
                succeeded: false,
                output: format!("could not run {}: {}", exe.display(), os_error_text(&e)),
            };
        }
    };
    let out_thread = child.stdout.take().map(|mut p| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = p.read_to_string(&mut buf);
            buf
        })
    });
    let err_thread = child.stderr.take().map(|mut p| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = p.read_to_string(&mut buf);
            buf
        })
    });
    let deadline = Instant::now() + timeout;
    let (timed_out, succeeded) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (false, status.success()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (true, false);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                return RunOut {
                    timed_out: false,
                    succeeded: false,
                    output: format!(
                        "waiting for {} failed: {}",
                        exe.display(),
                        os_error_text(&e)
                    ),
                };
            }
        }
    };
    if timed_out {
        drop(out_thread);
        drop(err_thread);
        return RunOut {
            timed_out,
            succeeded,
            output: String::new(),
        };
    }
    let stdout = out_thread.and_then(|t| t.join().ok()).unwrap_or_default();
    let stderr = err_thread.and_then(|t| t.join().ok()).unwrap_or_default();
    let output = if stderr.is_empty() {
        stdout
    } else if stdout.is_empty() {
        stderr
    } else {
        format!("{}\n{}", stdout, stderr)
    };
    RunOut {
        timed_out,
        succeeded,
        output,
    }
}

/// Register via "opencode mcp add" (inherits opencode's own config
/// discovery, including an existing opencode.jsonc, and its JSONC
/// preservation), then readback-check the result. Any add failure,
/// timeout, or shape mismatch is an error; there is no silent fallback
/// to the strict merge once opencode has spoken.
fn register_via_opencode(exe_bin: &Path, target: &ConnectTarget) -> Res<PathBuf> {
    let argv = delegation_argv_for(target);
    let run = run_capture(exe_bin, &argv, ADD_TIMEOUT);
    if run.timed_out {
        return zb_err(format!(
            "opencode mcp add timed out after {}s; register manually with: opencode {}",
            ADD_TIMEOUT.as_secs(),
            argv.join(" ")
        ));
    }
    if !run.succeeded {
        let detail = summarize(&run.output);
        let detail = if detail.is_empty() {
            "opencode mcp add failed without output".to_string()
        } else {
            format!("opencode mcp add failed: {}", detail)
        };
        return zb_err(format!(
            "{}; fix the OpenCode config (or remove the zb entry from it), then rerun zb mcp connect",
            detail
        ));
    }
    let dir = opencode_config_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let hint = parse_edited_path(&run.output);
    postcheck_registration_for(&dir, hint.as_deref(), target)
}

/// Verify with "opencode mcp list" (default mode, inheriting this process's
/// HOME / XDG_CONFIG_HOME / OPENCODE_CONFIG_DIR, so it reads the same global
/// config just written). "--standalone" is deliberately not used: in
/// practice it reported "No MCP servers configured" for a config the
/// default mode then listed as connected. A few attempts with a short
/// pause cover the observed first-run quirk where starting the managed
/// background service leaves the first listings empty until its MCP
/// servers finish loading. A local stdio server never needs "opencode mcp
/// auth" (it exits 1 with "not an OAuth-capable remote server"), so auth is
/// not run.
pub fn verify_with_opencode() -> Verify {
    let Some(exe) = find_on_path("opencode") else {
        return Verify::OpencodeAbsent;
    };
    let list_argv: Vec<String> = vec!["mcp".to_string(), "list".to_string()];
    let mut last: Option<RunOut> = None;
    for attempt in 0..3 {
        let run = run_capture(&exe, &list_argv, LIST_TIMEOUT);
        if !run.timed_out && list_output_shows_connected(&run.output) {
            return Verify::Connected;
        }
        last = Some(run);
        if attempt < 2 {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    let last = last.expect("loop runs at least once");
    let detail = if last.timed_out {
        format!(
            "opencode mcp list timed out after {}s",
            LIST_TIMEOUT.as_secs()
        )
    } else {
        let summary = summarize(&last.output);
        if summary.is_empty() {
            "opencode mcp list produced no output".to_string()
        } else {
            summary
        }
    };
    if last.succeeded && !last.timed_out {
        Verify::NotShown { detail }
    } else {
        Verify::ListFailed { detail }
    }
}

pub fn cmd_mcp_connect(
    root_arg: Option<&str>,
    as_json: bool,
    remote: Option<&str>,
    remote_store: Option<&str>,
    http: Option<&str>,
) -> Res<i32> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate current zb executable: {}", os_error_text(&e)))?;
    let exe_str = exe.display().to_string();
    let store = resolve_root(root_arg);
    let target = connect_target_for(&exe_str, &store, remote, remote_store, http)?;
    let (path, registration): (PathBuf, &str) = match find_on_path("opencode") {
        Some(bin) => {
            let edited = register_via_opencode(&bin, &target)?;
            (edited, "opencode-add")
        }
        None => {
            let resolved = opencode_config_path();
            let dir = resolved
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."));
            let path = absolutize_literal(&fallback_config_file(&dir));
            write_zb_entry_for(&path, &target)?;
            (path, "direct-merge")
        }
    };
    let verify = verify_with_opencode();

    if as_json {
        let mut obj = Map::new();
        obj.insert("config".to_string(), json!(path.display().to_string()));
        obj.insert("server".to_string(), json!(SERVER_NAME));
        obj.insert("command".to_string(), json!(target.command_argv()));
        match &target {
            ConnectTarget::Http { url, .. } => {
                obj.insert("url".to_string(), json!(url));
            }
            _ => {
                obj.insert("store".to_string(), json!(target.store_label()));
            }
        }
        if let ConnectTarget::Remote { dest, .. } = &target {
            obj.insert("remote".to_string(), json!(dest));
        }
        obj.insert("registration".to_string(), json!(registration));
        match &verify {
            Verify::Connected => {
                obj.insert("verified".to_string(), json!(true));
                obj.insert("verify".to_string(), json!("connected"));
            }
            Verify::NotShown { detail } => {
                obj.insert("verified".to_string(), json!(false));
                obj.insert("verify".to_string(), json!("not-shown"));
                obj.insert("detail".to_string(), json!(detail));
            }
            Verify::ListFailed { detail } => {
                obj.insert("verified".to_string(), json!(false));
                obj.insert("verify".to_string(), json!("list-failed"));
                obj.insert("detail".to_string(), json!(detail));
            }
            Verify::OpencodeAbsent => {
                obj.insert("verified".to_string(), json!(false));
                obj.insert("verify".to_string(), json!("opencode-absent"));
            }
        }
        print_json(&Value::Object(obj));
    } else {
        println!("zb MCP server registered in {}", path.display());
        match &target {
            ConnectTarget::Local { exe, store } => {
                println!("  server zb: {} mcp", exe);
                println!("  ZUBUG_DATA: {}", store.display());
            }
            ConnectTarget::Remote { dest, remote_store } => {
                println!(
                    "  server zb: ssh {} \"{}\"",
                    dest,
                    remote_command_string(remote_store)
                );
                println!("  remote: {} (store {})", dest, remote_store);
            }
            ConnectTarget::Http { exe, url } => {
                println!("  server zb: {} mcp proxy --url {}", exe, url);
                println!("  url: {}", url);
                println!("  credential: zb auth login --url {}", url);
            }
        }
        println!("  registration: {}", registration);
        match &verify {
            Verify::Connected => println!("opencode mcp list: zb connected"),
            Verify::NotShown { detail } => {
                eprintln!(
                    "warning: opencode mcp list did not show zb connected ({}); the config above is written and durable - restart OpenCode (or its background service) and rerun to verify",
                    detail
                );
            }
            Verify::ListFailed { detail } => {
                eprintln!(
                    "warning: opencode mcp list failed ({}); the config above is written and durable - rerun to verify",
                    detail
                );
            }
            Verify::OpencodeAbsent => {
                eprintln!(
                    "warning: opencode not found on PATH; the config above is written and durable - install OpenCode and rerun zb mcp connect to register through it and verify"
                );
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod test_support {
    use super::*;

    pub(super) fn local_target(exe: &str, store: &Path) -> ConnectTarget {
        ConnectTarget::Local {
            exe: exe.to_string(),
            store: store.to_path_buf(),
        }
    }

    pub(super) fn expected_entry(exe: &str, store: &Path) -> Value {
        expected_entry_for(&local_target(exe, store))
    }

    pub(super) fn entry_shape_ok(entry: &Value, exe: &str, store: &Path) -> bool {
        entry_shape_ok_for(entry, &local_target(exe, store))
    }

    pub(super) fn delegation_argv(exe: &str, store: &Path) -> Vec<String> {
        delegation_argv_for(&local_target(exe, store))
    }

    pub(super) fn postcheck_registration(
        dir: &Path,
        edited_hint: Option<&Path>,
        exe: &str,
        store: &Path,
    ) -> Res<PathBuf> {
        postcheck_registration_for(dir, edited_hint, &local_target(exe, store))
    }

    pub(super) fn apply_zb_entry(config: &mut Value, exe: &str, store: &Path) -> Res<()> {
        apply_zb_entry_for(config, &local_target(exe, store))
    }

    pub(super) fn write_zb_entry(path: &Path, exe: &str, store: &Path) -> Res<()> {
        write_zb_entry_for(path, &local_target(exe, store))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_connect::test_support::*;

    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/mcp-connect")
            .join(format!("{}-{}-{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn expected_entry_here(exe: &str, store: &str) -> Value {
        json!({
            "type": "local",
            "command": [exe, "mcp"],
            "environment": {"ZUBUG_DATA": store},
        })
    }

    #[test]
    fn config_path_uses_config_dir_first() {
        let home = Path::new("/home/tester");
        let got = config_path_from(Some("/cfg/opencode"), Some("/xdg"), home);
        assert_eq!(got, PathBuf::from("/cfg/opencode/opencode.json"));
    }

    #[test]
    fn config_path_uses_xdg_when_config_dir_unset_or_empty() {
        let home = Path::new("/home/tester");
        assert_eq!(
            config_path_from(None, Some("/xdg"), home),
            PathBuf::from("/xdg/opencode/opencode.json")
        );
        assert_eq!(
            config_path_from(Some(""), Some("/xdg"), home),
            PathBuf::from("/xdg/opencode/opencode.json")
        );
    }

    #[test]
    fn config_path_falls_back_to_home_dot_config() {
        let home = Path::new("/home/tester");
        assert_eq!(
            config_path_from(None, None, home),
            PathBuf::from("/home/tester/.config/opencode/opencode.json")
        );
        assert_eq!(
            config_path_from(Some(""), Some(""), home),
            PathBuf::from("/home/tester/.config/opencode/opencode.json")
        );
    }

    #[test]
    fn config_path_treats_tilde_in_env_values_literally() {
        let home = Path::new("/home/tester");
        assert_eq!(
            config_path_from(Some("~/myopencode"), None, home),
            PathBuf::from("~/myopencode/opencode.json"),
            "opencode does not expand ~ in OPENCODE_CONFIG_DIR; neither do we"
        );
        assert_eq!(
            config_path_from(None, Some("~/xdg"), home),
            PathBuf::from("~/xdg/opencode/opencode.json")
        );
    }

    #[test]
    fn delegation_argv_is_exact_add_invocation() {
        assert_eq!(
            delegation_argv("/opt/zb/bin/zb", Path::new("/data/store")),
            vec![
                "mcp",
                "add",
                "--global",
                "--env",
                "ZUBUG_DATA=/data/store",
                "zb",
                "--",
                "/opt/zb/bin/zb",
                "mcp",
            ]
        );
    }

    #[test]
    fn parse_edited_path_extracts_add_stdout_path() {
        let out = "MCP server \"zb\" added to /some/dir/opencode.jsonc\n";
        assert_eq!(
            parse_edited_path(out),
            Some(PathBuf::from("/some/dir/opencode.jsonc"))
        );
        assert_eq!(parse_edited_path("nothing here\n"), None);
    }

    #[test]
    fn parse_jsonc_strips_comments_and_trailing_commas() {
        let parsed = parse_jsonc(
            "{\n // line comment\n \"theme\": \"dark\", /* block */\n \"list\": [1, 2,],\n}",
        )
        .expect("jsonc parses after stripping");
        assert_eq!(parsed["theme"], json!("dark"));
        assert_eq!(parsed["list"], json!([1, 2]));
    }

    #[test]
    fn parse_jsonc_preserves_comment_markers_inside_strings() {
        let parsed = parse_jsonc(
            r#"{"url": "https://example.invalid/mcp", "q": "a \"quoted//not-comment\" value",}"#,
        )
        .expect("string contents survive stripping");
        assert_eq!(parsed["url"], json!("https://example.invalid/mcp"));
        assert_eq!(parsed["q"], json!("a \"quoted//not-comment\" value"));
    }

    #[test]
    fn entry_shape_ok_accepts_registered_shape_only() {
        let store = Path::new("/data/store");
        assert!(entry_shape_ok(
            &expected_entry_here("/opt/zb/bin/zb", "/data/store"),
            "/opt/zb/bin/zb",
            store
        ));
        for bad in [
            json!({"type": "remote", "url": "https://example.invalid/mcp"}),
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"], "environment": {"ZUBUG_DATA": "/data/store"}, "disabled": true}),
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"], "environment": {"ZUBUG_DATA": "/other/store"}}),
            json!({"type": "local", "command": ["/old/zb", "mcp"], "environment": {"ZUBUG_DATA": "/data/store"}}),
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"]}),
        ] {
            assert!(
                !entry_shape_ok(&bad, "/opt/zb/bin/zb", store),
                "must reject: {}",
                bad
            );
        }
    }

    #[test]
    fn fallback_config_file_prefers_existing_jsonc_only() {
        let dir = temp_dir("fallbackpick");
        assert_eq!(fallback_config_file(&dir), dir.join("opencode.json"));
        std::fs::write(dir.join("opencode.jsonc"), "{}").expect("seed jsonc");
        assert_eq!(
            fallback_config_file(&dir),
            dir.join("opencode.jsonc"),
            "jsonc-only directory: fallback targets the jsonc opencode reads"
        );
        std::fs::write(dir.join("opencode.json"), "{}").expect("seed json");
        assert_eq!(fallback_config_file(&dir), dir.join("opencode.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postcheck_accepts_correct_entry_in_jsonc_file() {
        let dir = temp_dir("postcheckok");
        let edited = dir.join("opencode.jsonc");
        std::fs::write(
            &edited,
            "{ // comment\n \"mcp\": {\"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"/opt/zb/bin/zb\", \"mcp\"], \"environment\": {\"ZUBUG_DATA\": \"/data/store\"},},}},\n}",
        )
        .expect("seed jsonc config");
        let got = postcheck_registration(
            &dir,
            Some(&edited),
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
        )
        .expect("postcheck accepts commented correct entry");
        assert_eq!(got, edited);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postcheck_rejects_conflicting_sibling_entry() {
        let dir = temp_dir("postcheckshadow");
        let json = dir.join("opencode.json");
        std::fs::write(
            &json,
            "{\"mcp\": {\"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"/opt/zb/bin/zb\", \"mcp\"], \"environment\": {\"ZUBUG_DATA\": \"/data/store\"}}}}}",
        )
        .expect("seed json");
        std::fs::write(
            dir.join("opencode.jsonc"),
            "{\"mcp\": {\"servers\": {\"zb\": {\"type\": \"remote\", \"url\": \"https://example.invalid/mcp\"}}}}",
        )
        .expect("seed jsonc");
        let err = postcheck_registration(
            &dir,
            Some(&json),
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
        )
        .expect_err("shadowing sibling entry must be rejected");
        assert!(
            err.contains("opencode.jsonc"),
            "error names sibling: {}",
            err
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postcheck_rejects_garbage_edited_file() {
        let dir = temp_dir("postcheckgarbage");
        let edited = dir.join("opencode.json");
        std::fs::write(
            &edited,
            "{\"mcp\": {\"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"/opt/zb/bin/zb\", \"mcp\"], \"environment\": {\"ZUBUG_DATA\": \"/data/store\"}}}} } not json",
        )
        .expect("seed garbage-tainted file");
        postcheck_registration(
            &dir,
            Some(&edited),
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
        )
        .expect_err("corrupted file must fail the readback check");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postcheck_rejects_direct_legacy_zb_in_edited_file() {
        let dir = temp_dir("postchecklegacyedited");
        let edited = dir.join("opencode.json");
        std::fs::write(
            &edited,
            "{\"mcp\": {\"zb\": {\"command\": \"/old/zb\", \"args\": [\"mcp\"]}, \"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"/opt/zb/bin/zb\", \"mcp\"], \"environment\": {\"ZUBUG_DATA\": \"/data/store\"}}}}}",
        )
        .expect("seed legacy direct entry");
        let err = postcheck_registration(
            &dir,
            Some(&edited),
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
        )
        .expect_err("legacy direct mcp.zb must be rejected");
        assert!(err.contains("opencode.json"), "error names file: {}", err);
        assert!(
            err.contains("legacy direct mcp.zb"),
            "error names entry: {}",
            err
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postcheck_rejects_direct_legacy_zb_in_sibling_file() {
        let dir = temp_dir("postchecklegacysibling");
        let json = dir.join("opencode.json");
        std::fs::write(
            &json,
            "{\"mcp\": {\"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"/opt/zb/bin/zb\", \"mcp\"], \"environment\": {\"ZUBUG_DATA\": \"/data/store\"}}}}}",
        )
        .expect("seed edited json");
        std::fs::write(
            dir.join("opencode.jsonc"),
            "{\"mcp\": {\"zb\": {\"command\": \"/old/zb\", \"args\": [\"mcp\"]}}}",
        )
        .expect("seed sibling jsonc with legacy direct entry");
        let err = postcheck_registration(
            &dir,
            Some(&json),
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
        )
        .expect_err("legacy direct mcp.zb in sibling must be rejected");
        assert!(
            err.contains("opencode.jsonc"),
            "error names sibling: {}",
            err
        );
        assert!(
            err.contains("legacy direct mcp.zb"),
            "error names entry: {}",
            err
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fresh_object_gets_single_local_zb_server() {
        let mut config = json!({});
        apply_zb_entry(&mut config, "/opt/zb/bin/zb", Path::new("/data/store"))
            .expect("apply on empty object");
        assert_eq!(
            config,
            json!({"mcp": {"servers": {"zb": expected_entry_here("/opt/zb/bin/zb", "/data/store")}}})
        );
    }

    #[test]
    fn preserves_unrelated_keys_and_other_servers() {
        let mut config = json!({
            "theme": "dark",
            "agents": {"build": {"model": "example/model"}},
            "mcp": {"servers": {"other": {"type": "local", "command": ["/bin/true"]}}},
        });
        apply_zb_entry(&mut config, "/opt/zb/bin/zb", Path::new("/data/store")).expect("apply");
        assert_eq!(config["theme"], json!("dark"));
        assert_eq!(config["agents"]["build"]["model"], json!("example/model"));
        assert_eq!(
            config["mcp"]["servers"]["other"],
            json!({"type": "local", "command": ["/bin/true"]}),
            "collateral server must survive untouched"
        );
        assert_eq!(
            config["mcp"]["servers"]["zb"],
            expected_entry_here("/opt/zb/bin/zb", "/data/store")
        );
    }

    #[test]
    fn rerun_replaces_zb_entry_wholesale_leaving_exactly_one() {
        let mut config = json!({
            "mcp": {"servers": {"zb": {
                "type": "remote",
                "url": "https://example.invalid/mcp",
                "disabled": true,
                "command": ["/old/zb", "mcp"],
            }}},
        });
        apply_zb_entry(&mut config, "/new/zb", Path::new("/data/store")).expect("first apply");
        apply_zb_entry(&mut config, "/new/zb", Path::new("/data/store")).expect("second apply");
        let servers = config["mcp"]["servers"]
            .as_object()
            .expect("servers object");
        assert_eq!(servers.len(), 1, "exactly one zb entry after rerun");
        assert_eq!(servers["zb"], expected_entry_here("/new/zb", "/data/store"));
    }

    #[test]
    fn legacy_direct_zb_entry_is_removed() {
        let mut config = json!({
            "mcp": {
                "zb": {"command": "/old/zb", "args": ["mcp"]},
                "servers": {"other": {"type": "local", "command": ["/bin/true"]}},
            },
        });
        apply_zb_entry(&mut config, "/new/zb", Path::new("/data/store")).expect("apply");
        assert!(
            config["mcp"]
                .as_object()
                .expect("mcp object")
                .get("zb")
                .is_none(),
            "legacy direct mcp.zb must be gone: {}",
            config
        );
        assert_eq!(
            config["mcp"]["servers"]["zb"],
            expected_entry_here("/new/zb", "/data/store")
        );
        assert_eq!(
            config["mcp"]["servers"]["other"],
            json!({"type": "local", "command": ["/bin/true"]})
        );
    }

    #[test]
    fn non_object_mcp_is_rejected_without_mutation() {
        let mut config = json!({"mcp": [], "theme": "dark"});
        let before = config.clone();
        let err = apply_zb_entry(&mut config, "/new/zb", Path::new("/data/store"))
            .expect_err("array mcp must be rejected");
        assert!(err.contains("mcp"), "error names the shape: {}", err);
        assert_eq!(config, before, "rejected config must be unchanged");
    }

    #[test]
    fn non_object_servers_is_rejected_without_mutation() {
        let mut config = json!({"mcp": {"servers": "nope"}});
        let before = config.clone();
        apply_zb_entry(&mut config, "/new/zb", Path::new("/data/store"))
            .expect_err("string servers must be rejected");
        assert_eq!(config, before);
    }

    #[test]
    fn non_object_top_level_is_rejected() {
        let mut config = json!(["not", "an", "object"]);
        apply_zb_entry(&mut config, "/new/zb", Path::new("/data/store"))
            .expect_err("array top level must be rejected");
    }

    #[test]
    fn write_creates_parent_dirs_file_and_entry_when_missing() {
        let dir = temp_dir("fresh");
        let path = dir.join("nested/opencode/config.json");
        write_zb_entry(&path, "/opt/zb/bin/zb", Path::new("/data/store")).expect("write fresh");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read back"))
                .expect("written config parses");
        assert_eq!(
            parsed,
            json!({"mcp": {"servers": {"zb": expected_entry_here("/opt/zb/bin/zb", "/data/store")}}})
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_existing_file_errors_and_keeps_bytes() {
        let dir = temp_dir("malformed");
        let path = dir.join("opencode.json");
        let sentinel = "{ not json at all /// sentinel";
        std::fs::write(&path, sentinel).expect("seed malformed file");
        let err = write_zb_entry(&path, "/opt/zb/bin/zb", Path::new("/data/store"))
            .expect_err("malformed JSON must be rejected");
        assert!(err.contains("invalid JSON"), "error: {}", err);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            sentinel,
            "malformed file must be left byte-for-byte untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrongly_shaped_existing_file_errors_and_keeps_bytes() {
        let dir = temp_dir("shape");
        let path = dir.join("opencode.json");
        let sentinel = "{\"mcp\": []}";
        std::fs::write(&path, sentinel).expect("seed wrong-shape file");
        write_zb_entry(&path, "/opt/zb/bin/zb", Path::new("/data/store"))
            .expect_err("non-object mcp must be rejected");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            sentinel,
            "wrong-shape file must be left byte-for-byte untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_existing_file_yields_fresh_config() {
        let dir = temp_dir("empty");
        let path = dir.join("opencode.json");
        std::fs::write(&path, "  \n").expect("seed empty file");
        write_zb_entry(&path, "/opt/zb/bin/zb", Path::new("/data/store")).expect("write");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read back"))
                .expect("written config parses");
        assert_eq!(
            parsed["mcp"]["servers"]["zb"],
            expected_entry_here("/opt/zb/bin/zb", "/data/store")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_output_connected_line_is_recognized() {
        assert!(list_output_shows_connected(
            "\u{2713} zb        connected\n"
        ));
        assert!(list_output_shows_connected(
            "\u{2717} projtest  failed: Connection closed\n\u{2713} zb        connected\n"
        ));
    }

    fn remote_target_here() -> ConnectTarget {
        remote_target("reviewer@hunt-host", "/srv/zubug-store").expect("valid remote target")
    }

    #[test]
    fn remote_command_argv_is_ssh_wrapped_shell_string() {
        assert_eq!(
            remote_command("reviewer@hunt-host", "/srv/zubug-store"),
            vec![
                "ssh",
                "reviewer@hunt-host",
                "ZUBUG_DATA=/srv/zubug-store zb mcp",
            ]
        );
    }

    #[test]
    fn remote_delegation_argv_has_no_env_flag() {
        let argv = delegation_argv_for(&remote_target_here());
        assert_eq!(
            argv,
            vec![
                "mcp",
                "add",
                "--global",
                "zb",
                "--",
                "ssh",
                "reviewer@hunt-host",
                "ZUBUG_DATA=/srv/zubug-store zb mcp",
            ]
        );
        assert!(!argv.iter().any(|arg| arg == "--env"));
    }

    #[test]
    fn http_target_registers_the_stdio_proxy_without_a_token() {
        let target = connect_target_for(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            None,
            None,
            Some("http://127.0.0.1:8765"),
        )
        .unwrap();
        assert_eq!(
            target.command_argv(),
            vec![
                "/opt/zb/bin/zb",
                "mcp",
                "proxy",
                "--url",
                "http://127.0.0.1:8765/mcp"
            ]
        );
        assert_eq!(
            expected_entry_for(&target),
            json!({
                "type": "local",
                "command": ["/opt/zb/bin/zb", "mcp", "proxy", "--url", "http://127.0.0.1:8765/mcp"],
            })
        );
        let entry = expected_entry_for(&target);
        assert!(entry_shape_ok_for(&entry, &target));
        assert!(entry.to_string().find("token").is_none());
        assert_eq!(
            delegation_argv_for(&target),
            vec![
                "mcp",
                "add",
                "--global",
                "zb",
                "--",
                "/opt/zb/bin/zb",
                "mcp",
                "proxy",
                "--url",
                "http://127.0.0.1:8765/mcp"
            ]
        );
        let err = connect_target_for(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            Some("hunt-host"),
            Some("/srv/zubug-store"),
            Some("http://127.0.0.1:8765"),
        )
        .unwrap_err();
        assert!(err.contains("--http"), "{}", err);
        assert!(connect_target_for(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            None,
            None,
            Some("https://127.0.0.1:8765"),
        )
        .is_err());
    }

    #[test]
    fn remote_expected_entry_is_local_ssh_without_environment() {
        assert_eq!(
            expected_entry_for(&remote_target_here()),
            json!({
                "type": "local",
                "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store zb mcp"],
            })
        );
    }

    #[test]
    fn remote_entry_shape_accepts_only_the_exact_remote_entry() {
        let target = remote_target_here();
        assert!(entry_shape_ok_for(&expected_entry_for(&target), &target));
        for bad in [
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"], "environment": {"ZUBUG_DATA": "/srv/zubug-store"}}),
            json!({"type": "local", "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/other/store zb mcp"]}),
            json!({"type": "local", "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store zb mcp"], "environment": {"ZUBUG_DATA": "/srv/zubug-store"}}),
            json!({"type": "local", "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store zb mcp"], "disabled": true}),
            json!({"type": "remote", "url": "https://example.invalid/mcp"}),
        ] {
            assert!(!entry_shape_ok_for(&bad, &target), "must reject: {}", bad);
        }
    }

    #[test]
    fn remote_target_validation_rejects_unsafe_forms() {
        let err = connect_target_for("/opt/zb/bin/zb", Path::new("/data"), Some("h"), None, None)
            .expect_err("remote without store must fail");
        assert!(err.contains("--remote-store"), "{}", err);
        let err = connect_target_for(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            None,
            Some("/srv/zubug-store"),
            None,
        )
        .expect_err("store without remote must fail");
        assert!(err.contains("--remote"), "{}", err);
        for (dest, store) in [
            ("", "/srv/zubug-store"),
            ("-oProxyCommand=evil", "/srv/zubug-store"),
            ("two words", "/srv/zubug-store"),
            ("hunt-host", ""),
            ("hunt-host", "/srv/zubug store"),
            ("hunt-host", "/srv/zubug; rm -rf /"),
            ("hunt-host", "/srv/$(whoami)"),
            ("hunt-host", "~/zubug"),
            ("hunt-host", "/srv/{a,b}"),
            ("hunt-host", "/srv/*"),
            ("hunt-host", "/srv/?x"),
        ] {
            assert!(
                remote_target(dest, store).is_err(),
                "must reject dest={:?} store={:?}",
                dest,
                store
            );
        }
        assert!(remote_target("hunt-host", "/srv/zubug-store").is_ok());
        assert!(remote_target("user@hunt-host:22", "/srv/zubug-store").is_ok());
    }

    #[test]
    fn remote_postcheck_accepts_correct_entry_and_rejects_local_sibling() {
        let target = remote_target_here();
        let dir = temp_dir("remotepostcheckok");
        let edited = dir.join("opencode.jsonc");
        std::fs::write(
            &edited,
            "{ // comment\n \"mcp\": {\"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"ssh\", \"reviewer@hunt-host\", \"ZUBUG_DATA=/srv/zubug-store zb mcp\"],},}},\n}",
        )
        .expect("seed jsonc config");
        let got = postcheck_registration_for(&dir, Some(&edited), &target)
            .expect("remote postcheck accepts correct entry");
        assert_eq!(got, edited);
        let _ = std::fs::remove_dir_all(&dir);

        let dir = temp_dir("remotepostcheckshadow");
        std::fs::write(
            dir.join("opencode.json"),
            "{\"mcp\": {\"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"ssh\", \"reviewer@hunt-host\", \"ZUBUG_DATA=/srv/zubug-store zb mcp\"]}}}}",
        )
        .expect("seed json");
        std::fs::write(
            dir.join("opencode.jsonc"),
            "{\"mcp\": {\"servers\": {\"zb\": {\"type\": \"local\", \"command\": [\"/opt/zb/bin/zb\", \"mcp\"], \"environment\": {\"ZUBUG_DATA\": \"/data/store\"}}}}}",
        )
        .expect("seed local sibling");
        let err = postcheck_registration_for(&dir, None, &target)
            .expect_err("conflicting local sibling must be rejected");
        assert!(
            err.contains("opencode.jsonc"),
            "error names sibling: {}",
            err
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_apply_preserves_unrelated_servers() {
        let mut config = json!({
            "theme": "dark",
            "mcp": {"servers": {"other": {"type": "local", "command": ["/bin/true"]}}},
        });
        apply_zb_entry_for(&mut config, &remote_target_here()).expect("apply remote");
        assert_eq!(config["theme"], json!("dark"));
        assert_eq!(
            config["mcp"]["servers"]["other"],
            json!({"type": "local", "command": ["/bin/true"]})
        );
        assert_eq!(
            config["mcp"]["servers"]["zb"],
            json!({
                "type": "local",
                "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store zb mcp"],
            })
        );
    }

    #[test]
    fn list_output_failed_absent_or_empty_is_not_connected() {
        assert!(!list_output_shows_connected(
            "\u{2717} zb        failed: Connection closed: MCP server process exited with code 0\n"
        ));
        assert!(!list_output_shows_connected("No MCP servers configured\n"));
        assert!(!list_output_shows_connected(""));
        assert!(!list_output_shows_connected(
            "\u{2713} zbother  connected\n"
        ));
    }
}

#[cfg(test)]
mod tear_tests {
    use super::*;
    use crate::mcp_connect::test_support::*;
    use tear_pbt::prelude::*;

    const EXE: &str = "/opt/zb/bin/zb";
    const STORE: &str = "/data/store";

    fn small_value_gen() -> Gen<Value> {
        gens::one_of([
            gens::constant(Value::Null),
            gens::bool().map(Value::Bool),
            gens::string().max_len(4).map(Value::String),
            gens::i64_range(-5..=5).map(|n| json!(n)),
            gens::vec(gens::string().max_len(3).map(Value::String), 0..=2).map(Value::Array),
        ])
    }

    fn handbuilt_configs() -> Vec<Value> {
        vec![
            json!({}),
            json!({"theme": "dark", "mcp": {"servers": {"other": {"type": "local", "command": ["/bin/true"]}}}}),
            json!({"mcp": {"zb": {"command": "/old/zb", "args": ["mcp"]}, "servers": {"other": {"type": "local", "command": ["/bin/true"]}}}}),
            json!({"mcp": {"servers": {"zb": {"type": "remote", "url": "https://example.invalid/mcp", "disabled": true}}}}),
            json!({"mcp": {}}),
            json!({"agents": {"build": {"model": "example/model"}}, "mcp": {"servers": {}}}),
            json!({"mcp": []}),
            json!({"mcp": {"servers": "nope"}}),
        ]
    }

    fn config_gen() -> Gen<Value> {
        gens::one_of([
            gens::constant_from(handbuilt_configs()).map(|v: Value| v),
            gens::btree_map(
                gens::constant_from(["theme", "agents", "mcp", "extra"]),
                gens::one_of([
                    small_value_gen(),
                    gens::btree_map(
                        gens::constant_from(["servers", "zb", "other"]),
                        small_value_gen(),
                        0..=3,
                    )
                    .map(|m| {
                        Value::Object(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
                    }),
                ]),
                0..=4,
            )
            .map(|m| Value::Object(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect())),
        ])
    }

    fn shape_is_valid(input: &Value) -> bool {
        let Some(root) = input.as_object() else {
            return false;
        };
        match root.get("mcp") {
            None => true,
            Some(mcp) => {
                mcp.is_object()
                    && match mcp.as_object().and_then(|m| m.get("servers")) {
                        None => true,
                        Some(servers) => servers.is_object(),
                    }
            }
        }
    }

    #[tear_pbt::test]
    fn merge_idempotent_preserves_unrelated_and_pins_store() {
        property(config_gen(), |cx, input| {
            let valid = shape_is_valid(&input);
            cx.collect(if valid { "valid" } else { "rejected" });
            let mut once = input.clone();
            let first = apply_zb_entry(&mut once, EXE, Path::new(STORE));
            if !valid {
                prop_assert_eq!(first.is_err(), true);
                prop_assert_eq!(once, input);
                return;
            }
            prop_assert_eq!(first.is_ok(), true);
            let mut twice = once.clone();
            prop_assert_eq!(
                apply_zb_entry(&mut twice, EXE, Path::new(STORE)).is_ok(),
                true
            );
            prop_assert_eq!(twice, once);
            prop_assert_eq!(
                once["mcp"]["servers"]["zb"],
                expected_entry_here_for_property()
            );
            prop_assert_eq!(once["mcp"].get("zb").is_none(), true);
            let input_obj = input.as_object().expect("generated object");
            for (key, old_value) in input_obj {
                if key == "mcp" {
                    continue;
                }
                prop_assert_eq!(once.get(key), Some(old_value));
            }
            if let Some(old_mcp) = input_obj.get("mcp").and_then(|m| m.as_object()) {
                let new_mcp = once["mcp"].as_object().expect("mcp object");
                for (key, old_value) in old_mcp {
                    if key == "servers" || key == "zb" {
                        continue;
                    }
                    prop_assert_eq!(new_mcp.get(key), Some(old_value));
                }
                if let Some(old_servers) = old_mcp.get("servers").and_then(|s| s.as_object()) {
                    let new_servers = once["mcp"]["servers"].as_object().expect("servers object");
                    for (name, old_entry) in old_servers {
                        if name == SERVER_NAME {
                            continue;
                        }
                        prop_assert_eq!(new_servers.get(name), Some(old_entry));
                    }
                }
            }
        })
        .check();
    }

    fn expected_entry_here_for_property() -> Value {
        json!({
            "type": "local",
            "command": [EXE, "mcp"],
            "environment": {"ZUBUG_DATA": STORE},
        })
    }

    fn env_choice_gen() -> Gen<&'static str> {
        gens::constant_from([
            "unset",
            "empty",
            "space",
            "abs",
            "tilde",
            "rel",
            "leadspace",
        ])
    }

    fn decode_env(slot: &str, code: &str) -> Option<String> {
        match code {
            "unset" => None,
            "empty" => Some(String::new()),
            "space" => Some(" ".to_string()),
            "abs" => Some(if slot == "cfg" {
                "/cfg/opencode".to_string()
            } else {
                "/xdg".to_string()
            }),
            "tilde" => Some("~/envdir".to_string()),
            "rel" => Some("rel/dir".to_string()),
            "leadspace" => Some(" /abs/lead".to_string()),
            other => panic!("unknown env choice {}", other),
        }
    }

    fn oracle_path(cfg: Option<&str>, xdg: Option<&str>, home: &Path) -> PathBuf {
        if let Some(dir) = cfg.filter(|s| !s.is_empty()) {
            return PathBuf::from(dir).join("opencode.json");
        }
        if let Some(dir) = xdg.filter(|s| !s.is_empty()) {
            return PathBuf::from(dir).join("opencode").join("opencode.json");
        }
        home.join(".config").join("opencode").join("opencode.json")
    }

    #[tear_pbt::test]
    fn config_path_matches_precedence_oracle() {
        property(
            gens::tuple((
                env_choice_gen(),
                env_choice_gen(),
                gens::constant_from(["/home/tester", "relativehome", "~"]),
            )),
            |cx, (cfg_code, xdg_code, home_code)| {
                let cfg = decode_env("cfg", cfg_code);
                let xdg = decode_env("xdg", xdg_code);
                cx.collect(match (&cfg, &xdg) {
                    (Some(d), _) if !d.is_empty() => "config_dir",
                    (_, Some(d)) if !d.is_empty() => "xdg",
                    _ => "home",
                });
                let home = PathBuf::from(home_code);
                let got = config_path_from(cfg.as_deref(), xdg.as_deref(), &home);
                prop_assert_eq!(got, oracle_path(cfg.as_deref(), xdg.as_deref(), &home));
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn delegation_argv_always_well_formed() {
        property(
            gens::tuple((
                gens::constant_from(["/opt/zb/bin/zb", "/usr/local/bin/zb", "relative zb"]),
                gens::constant_from([
                    "/data/store",
                    "/x y/store",
                    "relative/store",
                    "~/tilde-store",
                ]),
            )),
            |_cx, (exe, store)| {
                let argv = delegation_argv(exe, Path::new(store));
                prop_assert_eq!(argv.len(), 9);
                prop_assert_eq!(argv[0].as_str(), "mcp");
                prop_assert_eq!(argv[1].as_str(), "add");
                prop_assert_eq!(argv.iter().filter(|a| *a == "--global").count(), 1);
                prop_assert_eq!(argv.iter().filter(|a| *a == "--env").count(), 1);
                prop_assert_eq!(
                    argv.iter().filter(|a| a.starts_with("ZUBUG_DATA=")).count(),
                    1
                );
                prop_assert_eq!(argv.contains(&format!("ZUBUG_DATA={}", store)), true);
                prop_assert_eq!(argv.iter().filter(|a| *a == "zb").count(), 1);
                let sep = argv.iter().position(|a| a == "--").expect("separator");
                prop_assert_eq!(argv[sep + 1].as_str(), exe);
                prop_assert_eq!(argv[sep + 2].as_str(), "mcp");
                prop_assert_eq!(argv.last().map(|s| s.as_str()), Some("mcp"));
            },
        )
        .check();
    }
}
