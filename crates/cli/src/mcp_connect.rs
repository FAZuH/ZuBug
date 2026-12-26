use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::store::resolve_root;
use crate::util::*;

pub const SERVER_NAME: &str = "zb";
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const MCP_EXECUTION_TIMEOUT_MS: u64 = 180_000;

/// What `zb mcp connect` offers: the default tools plus report stages, the
/// wiki and finding operations, and the program write tools. Admin and
/// presence stay opt-in.
pub const REGISTERED_TOOLSETS: &str = "default,stages,wiki,ops,programs";
/// The program write toolset, added to already-registered URLs on connect.
pub const PROGRAM_WRITE_TOOLSET: &str = "programs";

/// Map an executable under `<root>/configs/releases/<release>/bin/<name>`
/// to `<root>/configs/current/bin/<name>` so a registered MCP command
/// follows release swaps. Any other path is returned unchanged.
pub fn stable_exe_path(exe: &Path) -> PathBuf {
    fn mapped(exe: &Path) -> Option<PathBuf> {
        let name = exe.file_name()?;
        let bin_dir = exe.parent()?;
        if bin_dir.file_name() != Some(std::ffi::OsStr::new("bin")) {
            return None;
        }
        let release_dir = bin_dir.parent()?;
        if release_dir.file_name().is_none() {
            return None;
        }
        let releases_dir = release_dir.parent()?;
        if releases_dir.file_name() != Some(std::ffi::OsStr::new("releases")) {
            return None;
        }
        let configs_dir = releases_dir.parent()?;
        if configs_dir.file_name() != Some(std::ffi::OsStr::new("configs")) {
            return None;
        }
        let root = configs_dir.parent()?;
        Some(root.join("configs").join("current").join("bin").join(name))
    }
    mapped(exe).unwrap_or_else(|| exe.to_path_buf())
}

/// Stable installed path when the current symlink resolves to a real
/// file; otherwise the real executable, so a missing current target
/// cannot leave OpenCode pointing at a nonexistent binary.
pub fn stable_exe_path_for_connect(exe: &Path) -> PathBuf {
    let stable = stable_exe_path(exe);
    if stable != exe && stable.is_file() {
        stable
    } else {
        exe.to_path_buf()
    }
}

/// Canonical workspace path: symlink-resolved when it exists, otherwise
/// absolutized against the cwd with lexical normalization.
pub fn resolve_workspace_path(workspace: &Path) -> PathBuf {
    match std::fs::canonicalize(workspace) {
        Ok(path) => path,
        Err(_) => absolutize_literal(workspace),
    }
}

/// The one derivation of the project MCP server name: "zb-" plus the
/// first 8 hex characters of the sha256 of the canonical workspace path.
/// Reruns for the same workspace overwrite the same key. A collision
/// between different workspaces is harmless: each entry lives in its
/// own workspace's project file.
fn server_name_for_resolved(resolved_workspace: &Path) -> String {
    let digest = sha256_hex(resolved_workspace.to_string_lossy().as_bytes());
    format!("zb-{}", &digest[..8])
}

/// The exact project config file a workspace registers into. Connect
/// only ever writes this path; the global OpenCode config is never
/// written by it (the verify listing may read it via OpenCode).
fn project_config_path_for_resolved(resolved_workspace: &Path) -> PathBuf {
    resolved_workspace.join(".opencode").join("opencode.json")
}

/// Refuse a `.opencode` symlink escaping the workspace: the atomic
/// temp+rename lands inside that directory, so an escape could write
/// outside the workspace. (The config file itself is safe to symlink:
/// rename replaces the link instead of following it.)
fn guard_opencode_dir_contained(resolved_workspace: &Path) -> Res<()> {
    let dir = resolved_workspace.join(".opencode");
    if dir.symlink_metadata().is_err() {
        return Ok(());
    }
    let canonical = std::fs::canonicalize(&dir).map_err(|e| {
        format!(
            "{}: {}; repair the .opencode entry, then rerun zb mcp connect",
            dir.display(),
            os_error_text(&e)
        )
    })?;
    if !canonical.starts_with(resolved_workspace) {
        return zb_err(format!(
            "{}: .opencode resolves outside the workspace {}; replace the symlink with a real directory inside the workspace, then rerun zb mcp connect",
            dir.display(),
            resolved_workspace.display()
        ));
    }
    Ok(())
}

/// Keys this writer owns and prunes: the legacy plain "zb", opencode's
/// numeric overflow renames "zb-<digits>", and suffixed names from
/// other workspaces ("zb-<8 hex>"). Anything else (notably
/// "zb-backup") is a user's own server name and is left alone.
pub fn is_zb_family_key(key: &str) -> bool {
    if key == SERVER_NAME {
        return true;
    }
    let Some(rest) = key.strip_prefix("zb-") else {
        return false;
    };
    if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_stale_zb_key(key: &str, keep: &str) -> bool {
    key != keep && is_zb_family_key(key)
}

fn absolutize_literal(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return normalize_lexical(path);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    normalize_lexical(&cwd.join(path))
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
                "type local, command [{}, mcp], environment ZUBUG_DATA={} ZB_MCP_TOOLSETS={}",
                exe,
                store.display(),
                REGISTERED_TOOLSETS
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
    format!("ZUBUG_DATA={remote_store} ZB_MCP_TOOLSETS={REGISTERED_TOOLSETS} zb mcp")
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
        let parsed = crate::client::parse_mcp_url(http)?;
        return Ok(ConnectTarget::Http {
            exe: exe.to_string(),
            url: with_toolsets(format!(
                "{}://{}{}",
                parsed.scheme,
                parsed.authority(),
                parsed.path
            ))?,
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

/// The endpoint URL with the registered toolsets, or the URL's own toolsets
/// plus the new program-write toolset. The query is checked here so that a
/// typo fails now, not on every call.
fn with_toolsets(url: String) -> Res<String> {
    let Some((base, query)) = url.split_once('?') else {
        let mut url = url;
        url.push('?');
        url.push_str("toolsets=");
        url.push_str(REGISTERED_TOOLSETS);
        return Ok(url);
    };
    let mut pairs: Vec<String> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(str::to_string)
        .collect();
    match pairs.iter_mut().find(|pair| pair.starts_with("toolsets=")) {
        None => pairs.push(format!("toolsets={REGISTERED_TOOLSETS}")),
        Some(pair) => {
            let value = &pair["toolsets=".len()..];
            let decoded = value.replace("%2C", ",").replace("%2c", ",");
            let list: Vec<&str> = decoded
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .collect();
            if !list.contains(&"all") && !list.contains(&PROGRAM_WRITE_TOOLSET) && !value.trim().is_empty() {
                let sep = if value.contains("%2C") { "%2C" } else { "," };
                pair.push_str(sep);
                pair.push_str(PROGRAM_WRITE_TOOLSET);
            }
        }
    }
    let query = pairs.join("&");
    let rebuilt = format!("{base}?{query}");
    zb_mcp::Scope::from_query(&query).map_err(|e| format!("--http: {e}"))?;
    Ok(rebuilt)
}

/// A workspace's existing HTTP endpoint, as written by hand or by connect.
fn entry_http_url(entry: &Value) -> Option<String> {
    if entry.get("disabled") == Some(&Value::Bool(true))
        || entry.get("enabled") == Some(&Value::Bool(false))
    {
        return None;
    }
    if let Some(url) = entry.get("url").and_then(Value::as_str) {
        return Some(url.to_string());
    }
    let words: Vec<&str> = entry
        .get("command")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .flat_map(str::split_whitespace)
        .map(|word| word.trim_matches(['"', '\'']))
        .collect();
    let after_mcp = words
        .iter()
        .position(|word| *word == "mcp")
        .map(|at| &words[at + 1..])?;
    if !after_mcp.contains(&"proxy") {
        return None;
    }
    after_mcp.iter().enumerate().find_map(|(at, arg)| {
        if *arg == "--url" {
            after_mcp.get(at + 1).map(|url| (*url).to_string())
        } else {
            arg.strip_prefix("--url=").map(str::to_string)
        }
    })
}

/// The workspace's registered HTTP URL under this name, or any hand-edited zb
/// entry in the project config.
fn existing_http_url(config: &Value, server_name: &str) -> Option<String> {
    if let Some(url) = entry_of(config, server_name).and_then(entry_http_url) {
        return Some(url);
    }
    let mcp = config.get("mcp")?.as_object()?;
    [mcp.get("servers").and_then(Value::as_object), Some(mcp)]
        .into_iter()
        .flatten()
        .flatten()
        .filter(|(key, _)| is_zb_family_key(key))
        .find_map(|(_, entry)| entry_http_url(entry))
}

/// Choose the registration target. Without an explicit --http/--remote, an
/// existing HTTP URL is kept (its toolsets updated) instead of replacing the
/// workspace's server entry with a local one.
fn target_for_connect(
    exe: &str,
    store: &Path,
    remote: Option<&str>,
    remote_store: Option<&str>,
    http: Option<&str>,
    existing_url: Option<&str>,
) -> Res<ConnectTarget> {
    if http.is_none() && remote.is_none() && remote_store.is_none() {
        if let Some(url) = existing_url {
            return Ok(ConnectTarget::Http {
                exe: exe.to_string(),
                url: with_toolsets(url.to_string())?,
            });
        }
    }
    connect_target_for(exe, store, remote, remote_store, http)
}

/// The environment of the local registration. An older `zb` ignores the
/// toolsets variable, so rolling the binary back keeps the entry working.
fn local_environment(store: &Path) -> Value {
    json!({
        "ZUBUG_DATA": store.display().to_string(),
        "ZB_MCP_TOOLSETS": REGISTERED_TOOLSETS,
    })
}

fn mcp_timeout() -> Value {
    json!({"execution": MCP_EXECUTION_TIMEOUT_MS})
}

pub fn expected_entry_for(target: &ConnectTarget) -> Value {
    match target {
        ConnectTarget::Local { exe, store } => json!({
            "type": "local",
            "command": [exe, "mcp"],
            "environment": local_environment(store),
            "timeout": mcp_timeout(),
        }),
        ConnectTarget::Remote { .. } | ConnectTarget::Http { .. } => json!({
            "type": "local",
            "command": target.command_argv(),
            "timeout": mcp_timeout(),
        }),
    }
}

fn entry_shape_ok_for(entry: &Value, target: &ConnectTarget) -> bool {
    let common_ok = entry.get("type") == Some(&json!("local"))
        && entry.get("url").is_none()
        && entry.get("disabled") != Some(&Value::Bool(true))
        && entry.get("oauth").is_none()
        && entry.get("timeout") == Some(&mcp_timeout());
    if !common_ok {
        return false;
    }
    match target {
        ConnectTarget::Local { exe, store } => {
            entry.get("command") == Some(&json!([exe, "mcp"]))
                && entry.get("environment") == Some(&local_environment(store))
        }
        ConnectTarget::Remote { .. } | ConnectTarget::Http { .. } => {
            entry.get("command") == Some(&json!(target.command_argv()))
                && entry.get("environment").is_none()
        }
    }
}

fn entry_of<'a>(config: &'a Value, server_name: &str) -> Option<&'a Value> {
    config.get("mcp")?.get("servers")?.get(server_name)
}

/// The host an ssh command line connects to: its first argument that is neither
/// an option nor an option's value.
fn ssh_destination<'a>(args: &[&'a str]) -> Option<&'a str> {
    const TAKE_A_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        let Some(flags) = arg.strip_prefix('-') else {
            return Some(arg);
        };
        // In `-p 22` the value is the next argument; in `-p22` it is attached.
        if flags
            .find(|flag| TAKE_A_VALUE.contains(flag))
            .is_some_and(|at| at + 1 == flags.len())
        {
            args.next();
        }
    }
    None
}

/// The server a workspace's zb entry reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceServer {
    /// `zb serve`, at this URL without its query.
    Url(String),
    /// Over ssh, or a proxy entry naming no URL: no HTTP address to use.
    Other(String),
}

impl std::fmt::Display for WorkspaceServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkspaceServer::Url(text) | WorkspaceServer::Other(text) => f.write_str(text),
        }
    }
}

/// The server an entry reaches. `None` for a local or disabled entry. Entries written by hand count too, so
/// arguments are split at spaces to see into a `sh -c` line.
fn entry_server(entry: &Value) -> Option<WorkspaceServer> {
    let without_query = |url: &str| url.split('?').next().unwrap_or(url).to_string();
    if entry.get("disabled") == Some(&Value::Bool(true))
        || entry.get("enabled") == Some(&Value::Bool(false))
    {
        return None;
    }
    // OpenCode's own HTTP entry, straight at `zb serve`.
    if let Some(url) = entry.get("url").and_then(Value::as_str) {
        return Some(WorkspaceServer::Url(without_query(url)));
    }
    let words: Vec<&str> = entry
        .get("command")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .flat_map(str::split_whitespace)
        .map(|word| word.trim_matches(['"', '\'']))
        .collect();
    let after_mcp = words
        .iter()
        .position(|word| *word == "mcp")
        .map(|at| &words[at + 1..]);
    if let Some(args) = after_mcp.filter(|args| args.contains(&"proxy")) {
        let url = args.iter().enumerate().find_map(|(at, arg)| {
            if *arg == "--url" {
                args.get(at + 1).copied()
            } else {
                arg.strip_prefix("--url=")
            }
        });
        return Some(url.map_or_else(
            || WorkspaceServer::Other("zb mcp proxy".to_string()),
            |url| WorkspaceServer::Url(without_query(url)),
        ));
    }
    let ssh = words
        .iter()
        .position(|word| Path::new(word).file_name() == Some("ssh".as_ref()))?;
    Some(WorkspaceServer::Other(
        ssh_destination(&words[ssh + 1..])
            .unwrap_or("ssh")
            .to_string(),
    ))
}

/// The server a zb entry of this config points at, in either config shape.
fn config_server(config: &Value) -> Option<WorkspaceServer> {
    let mcp = config.get("mcp");
    [mcp.and_then(|mcp| mcp.get("servers")), mcp]
        .into_iter()
        .filter_map(|entries| entries?.as_object())
        .flatten()
        .filter(|(key, _)| is_zb_family_key(key))
        .find_map(|(_, entry)| entry_server(entry))
}

/// A project config as far as zb's entry goes: `None` when it cannot hold one.
/// zb has no JSONC parser, so a file that is not strict JSON and may name zb is
/// an error.
fn read_for_zb_entry(path: &Path) -> Res<Option<Value>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    match serde_json::from_str::<Value>(&text) {
        Ok(config) => Ok(Some(config)),
        // A zb key spells "zb", in letters or as \u escapes.
        Err(_) if !text.contains("zb") && !text.contains("\\u") => Ok(None),
        Err(e) => zb_err(format!(
            "{}: not strict JSON and may hold a zb entry: {}",
            path.display(),
            e
        )),
    }
}

/// The server the workspace's zb entry points at, if it uses one. A config that
/// cannot be read is an error, not "no server".
pub fn workspace_server(workspace: &Path) -> Res<Option<WorkspaceServer>> {
    let json = project_config_path_for_resolved(workspace);
    let jsonc = jsonc_sibling(&json);
    for path in [json.is_file().then_some(json), jsonc]
        .into_iter()
        .flatten()
    {
        if let Some(server) = read_for_zb_entry(&path)?.as_ref().and_then(config_server) {
            return Ok(Some(server));
        }
    }
    Ok(None)
}

/// Whether any stale zb-family key remains besides the suffixed server
/// being registered: a direct "mcp" zb key of any shape, or a
/// "mcp.servers" zb key other than the new suffixed name.
fn has_stale_zb_keys(config: &Value, server_name: &str) -> bool {
    let Some(mcp) = config.get("mcp").and_then(|mcp| mcp.as_object()) else {
        return false;
    };
    if mcp.keys().any(|key| is_zb_family_key(key)) {
        return true;
    }
    match mcp.get("servers").and_then(|servers| servers.as_object()) {
        Some(servers) => servers.keys().any(|key| is_stale_zb_key(key, server_name)),
        None => false,
    }
}

/// Strict-JSON read of the project config. A missing file is an
/// error for the caller to wrap; an empty file reads as `{}`.
fn read_strict_config(path: &Path) -> Res<Value> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    serde_json::from_str::<Value>(&text)
        .map_err(|e| format!("{}: invalid JSON: {}", path.display(), e))
}

fn read_strict_config_if_present(path: &Path) -> Res<Value> {
    if path.is_file() {
        read_strict_config(path)
    } else {
        Ok(Value::Object(Map::new()))
    }
}

/// The `opencode.jsonc` beside a project config, if there is one. OpenCode may
/// read a zb entry from it in preference to the `.json`.
fn jsonc_sibling(path: &Path) -> Option<PathBuf> {
    let jsonc = path.parent()?.join("opencode.jsonc");
    jsonc.symlink_metadata().is_ok().then_some(jsonc)
}

/// Refuse to write beside a sibling `opencode.jsonc`, which would shadow the
/// strict-JSON file this writer creates.
fn guard_no_jsonc_sibling(path: &Path) -> Res<()> {
    if let Some(jsonc) = jsonc_sibling(path) {
        return zb_err(format!(
            "{}: sibling opencode.jsonc exists; zb mcp connect writes strict-JSON opencode.json only; convert or remove {} (including any zb entry it holds), then rerun zb mcp connect",
            jsonc.display(),
            jsonc.display()
        ));
    }
    Ok(())
}

/// Readback check on the exact project config file just written:
/// it must strict-parse, hold the expected entry under the suffixed
/// server name, and hold no stale zb-family key in either shape.
pub fn postcheck_registration_for(
    path: &Path,
    target: &ConnectTarget,
    server_name: &str,
) -> Res<PathBuf> {
    let config = read_strict_config(path).map_err(|e| {
        format!(
            "{}: the registered zb entry could not be verified ({}); repair the file manually, then rerun zb mcp connect",
            path.display(),
            e
        )
    })?;
    match entry_of(&config, server_name) {
        Some(entry) if entry_shape_ok_for(entry, target) => {}
        _ => {
            return zb_err(format!(
                "{}: mcp.servers.{} does not have the expected local shape ({}); fix the entry manually, then rerun zb mcp connect",
                path.display(),
                server_name,
                target.describe()
            ));
        }
    }
    if has_stale_zb_keys(&config, server_name) {
        return zb_err(format!(
            "{}: stale zb entries remain alongside mcp.servers.{}; remove the legacy direct mcp.zb and numeric zb-<n> entries, keeping only mcp.servers.{}, then rerun zb mcp connect",
            path.display(),
            server_name,
            server_name
        ));
    }
    Ok(path.to_path_buf())
}

/// Insert (or wholesale replace) the suffixed zb local MCP server
/// entry in a project OpenCode config value, preserving every unrelated
/// key and server. Every stale zb-family key is pruned first: legacy
/// direct "mcp" zb keys, "mcp.servers" zb, numeric zb-<digits> overflow
/// keys in both shapes, and suffixed names from other workspaces —
/// everything except the new suffixed name, under which the entry is
/// inserted. Validation happens before any mutation: a config whose
/// "mcp" or "servers" is not an object is rejected unchanged, so a
/// caller persisting the value afterwards never clobbers a bad file
/// with a half-applied edit.
pub fn apply_zb_entry_for(
    config: &mut Value,
    target: &ConnectTarget,
    server_name: &str,
) -> Res<()> {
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
    let stale_direct: Vec<String> = mcp
        .keys()
        .filter(|key| is_zb_family_key(key))
        .cloned()
        .collect();
    for key in stale_direct {
        mcp.remove(&key);
    }
    let servers = mcp
        .entry("servers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers = servers.as_object_mut().expect("checked object above");
    let stale_servers: Vec<String> = servers
        .keys()
        .filter(|key| is_stale_zb_key(key, server_name))
        .cloned()
        .collect();
    for key in stale_servers {
        servers.remove(&key);
    }
    servers.insert(server_name.to_string(), expected_entry_for(target));
    Ok(())
}

/// The workspace default permission rules that the shipped agents override:
/// only scout allows the program and snapshot write tools in its own frontmatter. OpenCode
/// prepends workspace rules before agent rules, so scout's allow wins while the
/// built-in build and plan agents stay denied (hand-made agents with their own
/// wildcard allow can still override the workspace rule).
pub fn apply_program_write_rules(config: &mut Value) -> Res<()> {
    let Some(root) = config.as_object_mut() else {
        return zb_err("top level must be a JSON object".to_string());
    };
    if let Some(value) = root.get("permissions") {
        let Some(array) = value.as_array() else {
            return zb_err("\"permissions\" must be a JSON array".to_string());
        };
        if array.iter().any(|rule| !rule.is_object()) {
            return zb_err("\"permissions\" entries must be objects".to_string());
        }
    }
    let rules = root
        .entry("permissions".to_string())
        .or_insert_with(|| Value::Array(vec![]))
        .as_array_mut()
        .expect("validated permissions array");
    for action in [
        "zb*_add_program",
        "zb*_update_program",
        "zb*_save_snapshot",
        "zb*_fetch_snapshot",
    ] {
        let exists = rules.iter().any(|rule| {
            rule.get("action").and_then(Value::as_str) == Some(action)
                && rule.get("resource").and_then(Value::as_str) == Some("*")
                && rule.get("effect").and_then(Value::as_str) == Some("deny")
        });
        if !exists {
            rules.push(json!({"action": action, "resource": "*", "effect": "deny"}));
        }
    }
    Ok(())
}

/// Write the suffixed zb entry into the exact project config at `path`
/// under the file lock. Strict JSON only; a sibling `opencode.jsonc`
/// is refused before anything is written.
pub fn write_zb_entry_for(path: &Path, target: &ConnectTarget, server_name: &str) -> Res<()> {
    guard_no_jsonc_sibling(path)?;
    // Validate before creating anything, so a malformed existing file
    // does not leave a newly created config directory behind.
    let mut probe = read_strict_config_if_present(path)?;
    apply_zb_entry_for(&mut probe, target, server_name)
        .map_err(|e| format!("{}: {}", path.display(), e))?;
    apply_program_write_rules(&mut probe).map_err(|e| format!("{}: {}", path.display(), e))?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| os_error_text(&e))?;
        }
    }
    let lock_path = PathBuf::from(format!("{}.lock", path.display()));
    let _lock = acquire_file_lock(&lock_path, "opencode config lock", FILE_LOCK_STALE_SECS)?;
    let mut config = read_strict_config_if_present(path)?;
    apply_zb_entry_for(&mut config, target, server_name)
        .map_err(|e| format!("{}: {}", path.display(), e))?;
    apply_program_write_rules(&mut config).map_err(|e| format!("{}: {}", path.display(), e))?;
    atomic_write(path, &json_dumps(&config))?;
    postcheck_registration_for(path, target, server_name)?;
    Ok(())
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

fn list_output_shows_connected(output: &str, server_name: &str) -> bool {
    output.lines().any(|line| {
        let mut has_name = false;
        let mut has_connected = false;
        for token in line.split_whitespace() {
            if token == server_name {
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
fn run_capture(exe: &Path, args: &[String], timeout: Duration, cwd: Option<&Path>) -> RunOut {
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = match command.spawn() {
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

/// Verify with "opencode mcp list" run in the workspace, so it reads
/// the project config just written. "--standalone" is not used (it
/// missed a config the default listing then showed connected); the
/// retries cover first-run startup lag in OpenCode's background
/// service. Local servers need no `opencode mcp auth`, so it is not run.
pub fn verify_with_opencode(server_name: &str, cwd: &Path) -> Verify {
    let Some(exe) = find_on_path("opencode") else {
        return Verify::OpencodeAbsent;
    };
    let list_argv: Vec<String> = vec!["mcp".to_string(), "list".to_string()];
    let mut last: Option<RunOut> = None;
    for attempt in 0..3 {
        let run = run_capture(&exe, &list_argv, LIST_TIMEOUT, Some(cwd));
        if !run.timed_out && list_output_shows_connected(&run.output, server_name) {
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
    workspace: Option<&str>,
) -> Res<i32> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate current zb executable: {}", os_error_text(&e)))?;
    let exe = stable_exe_path_for_connect(&exe);
    let exe_str = exe.display().to_string();
    let store = resolve_root(root_arg);
    let workspace_input = match workspace {
        Some(path) => PathBuf::from(path),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let resolved_workspace = resolve_workspace_path(&workspace_input);
    let server_name = server_name_for_resolved(&resolved_workspace);
    let path = project_config_path_for_resolved(&resolved_workspace);
    guard_opencode_dir_contained(&resolved_workspace)?;
    let existing = read_strict_config_if_present(&path)
        .map_err(|e| format!("{}: {}", path.display(), e))?;
    let existing_url = existing_http_url(&existing, &server_name);
    let target = target_for_connect(
        &exe_str,
        &store,
        remote,
        remote_store,
        http,
        existing_url.as_deref(),
    )?;
    write_zb_entry_for(&path, &target, &server_name)?;
    let registration = "direct-merge";
    let verify = verify_with_opencode(&server_name, &resolved_workspace);

    if as_json {
        let mut obj = Map::new();
        obj.insert("config".to_string(), json!(path.display().to_string()));
        obj.insert("server".to_string(), json!(server_name));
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
                println!("  server {}: {} mcp", server_name, exe);
                println!("  ZUBUG_DATA: {}", store.display());
                println!("  ZB_MCP_TOOLSETS: {}", REGISTERED_TOOLSETS);
            }
            ConnectTarget::Remote { dest, remote_store } => {
                println!(
                    "  server {}: ssh {} \"{}\"",
                    server_name,
                    dest,
                    remote_command_string(remote_store)
                );
                println!("  remote: {} (store {})", dest, remote_store);
            }
            ConnectTarget::Http { exe, url } => {
                println!("  server {}: {} mcp proxy --url {}", server_name, exe, url);
                println!("  url: {}", url);
                let origin = url.split('?').next().unwrap_or(url);
                println!("  credential: zb auth login --url {}", origin);
            }
        }
        println!("  registration: {}", registration);
        match &verify {
            Verify::Connected => println!("opencode mcp list: {} connected", server_name),
            Verify::NotShown { detail } => {
                eprintln!(
                    "warning: opencode mcp list did not show {} connected ({}); the config above is written and durable - restart OpenCode (or its background service) and rerun to verify",
                    server_name,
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
                    "warning: opencode not found on PATH; the config above is written and durable - install OpenCode and rerun zb mcp connect to verify"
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

    pub(super) fn entry_shape_ok(entry: &Value, exe: &str, store: &Path) -> bool {
        entry_shape_ok_for(entry, &local_target(exe, store))
    }

    pub(super) fn postcheck_registration(
        path: &Path,
        exe: &str,
        store: &Path,
        server_name: &str,
    ) -> Res<PathBuf> {
        postcheck_registration_for(path, &local_target(exe, store), server_name)
    }

    pub(super) fn apply_zb_entry(
        config: &mut Value,
        exe: &str,
        store: &Path,
        server_name: &str,
    ) -> Res<()> {
        apply_zb_entry_for(config, &local_target(exe, store), server_name)
    }

    pub(super) fn write_zb_entry(
        path: &Path,
        exe: &str,
        store: &Path,
        server_name: &str,
    ) -> Res<()> {
        write_zb_entry_for(path, &local_target(exe, store), server_name)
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
            "environment": {"ZUBUG_DATA": store, "ZB_MCP_TOOLSETS": REGISTERED_TOOLSETS},
            "timeout": {"execution": 180000},
        })
    }

    const TEST_SERVER: &str = "zb-0123abcd";

    #[test]
    fn server_name_is_first_eight_hex_of_workspace_path_sha256() {
        let expected = format!("zb-{}", &sha256_hex(b"/data/ws-a")[..8]);
        assert_eq!(server_name_for_resolved(Path::new("/data/ws-a")), expected);
        assert!(expected.starts_with("zb-"));
        assert_eq!(expected.len(), 11);
    }

    #[test]
    fn server_name_is_deterministic_and_workspace_specific() {
        assert_eq!(
            server_name_for_resolved(Path::new("/data/ws-a")),
            server_name_for_resolved(Path::new("/data/ws-a"))
        );
        assert_ne!(
            server_name_for_resolved(Path::new("/data/ws-a")),
            server_name_for_resolved(Path::new("/data/ws-b"))
        );
    }

    #[test]
    fn project_config_path_is_the_exact_project_file() {
        assert_eq!(
            project_config_path_for_resolved(Path::new("/data/ws")),
            PathBuf::from("/data/ws/.opencode/opencode.json")
        );
    }

    #[test]
    fn zb_family_key_matches_only_the_owned_shapes() {
        for key in [
            "zb",
            "zb-1",
            "zb-123",
            "zb-deadbeef",
            "zb-0123abcd",
            "zb-ABCDEF12",
        ] {
            assert!(is_zb_family_key(key), "{}", key);
        }
        for key in ["zb-", "zb-backup", "zbother", "other", "servers"] {
            assert!(!is_zb_family_key(key), "{}", key);
        }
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
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"], "environment": {"ZUBUG_DATA": "/data/store", "ZB_MCP_TOOLSETS": REGISTERED_TOOLSETS}}),
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"], "environment": {"ZUBUG_DATA": "/data/store", "ZB_MCP_TOOLSETS": REGISTERED_TOOLSETS}, "timeout": {"execution": 1}}),
        ] {
            assert!(
                !entry_shape_ok(&bad, "/opt/zb/bin/zb", store),
                "must reject: {}",
                bad
            );
        }
    }

    #[test]
    fn postcheck_accepts_correct_entry_at_project_path() {
        let dir = temp_dir("postcheckok");
        let edited = dir.join("opencode.json");
        let mut servers = Map::new();
        servers.insert(
            TEST_SERVER.to_string(),
            expected_entry_here("/opt/zb/bin/zb", "/data/store"),
        );
        let config = json!({"mcp": {"servers": servers}});
        std::fs::write(&edited, config.to_string()).expect("seed project config");
        let got = postcheck_registration(
            &edited,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("postcheck accepts correct suffixed entry");
        assert_eq!(got, edited);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postcheck_rejects_stale_zb_keys_alongside_new_entry() {
        let dir = temp_dir("postcheckstale");
        let edited = dir.join("opencode.json");
        let mut servers = Map::new();
        servers.insert(
            TEST_SERVER.to_string(),
            expected_entry_here("/opt/zb/bin/zb", "/data/store"),
        );
        servers.insert(
            "zb-1".to_string(),
            json!({"type": "local", "command": ["/stale/zb", "mcp"]}),
        );
        let config = json!({"mcp": {"servers": servers}});
        std::fs::write(&edited, config.to_string()).expect("seed stale config");
        let err = postcheck_registration(
            &edited,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("stale overflow key must be rejected");
        assert!(err.contains("stale zb"), "error: {}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postcheck_rejects_plain_zb_name_in_place_of_suffixed() {
        let dir = temp_dir("postcheckplain");
        let edited = dir.join("opencode.json");
        let config = json!({"mcp": {"servers": {"zb": expected_entry_here("/opt/zb/bin/zb", "/data/store")}}});
        std::fs::write(&edited, config.to_string()).expect("seed plain config");
        let err = postcheck_registration(
            &edited,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("plain zb entry is not the suffixed registration");
        assert!(
            err.contains(TEST_SERVER),
            "error names suffixed server: {}",
            err
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fresh_object_gets_single_local_zb_server() {
        let mut config = json!({});
        apply_zb_entry(
            &mut config,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("apply on empty object");
        let servers = config["mcp"]["servers"]
            .as_object()
            .expect("servers object");
        assert_eq!(servers.len(), 1, "exactly one server entry");
        assert_eq!(
            servers[TEST_SERVER],
            expected_entry_here("/opt/zb/bin/zb", "/data/store")
        );
    }

    #[test]
    fn preserves_unrelated_keys_and_other_servers() {
        let mut config = json!({
            "theme": "dark",
            "agents": {"build": {"model": "example/model"}},
            "mcp": {
                "zb-3": {"command": "/old/zb", "args": ["mcp"]},
                "servers": {
                    "zb": {"type": "remote", "url": "https://example.invalid/mcp"},
                    "zb-1": {"type": "local", "command": ["/stale/zb", "mcp"]},
                    "other": {"type": "local", "command": ["/bin/true"]},
                },
            },
        });
        apply_zb_entry(
            &mut config,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("apply");
        assert_eq!(config["theme"], json!("dark"));
        assert_eq!(config["agents"]["build"]["model"], json!("example/model"));
        assert_eq!(
            config["mcp"]["servers"]["other"],
            json!({"type": "local", "command": ["/bin/true"]}),
            "collateral server must survive untouched"
        );
        assert_eq!(
            config["mcp"]["servers"][TEST_SERVER],
            expected_entry_here("/opt/zb/bin/zb", "/data/store")
        );
        let mcp = config["mcp"].as_object().expect("mcp object");
        assert!(
            !mcp.contains_key("zb-3"),
            "direct overflow key pruned: {}",
            config
        );
        let servers = config["mcp"]["servers"]
            .as_object()
            .expect("servers object");
        assert!(!servers.contains_key("zb"), "plain zb pruned: {}", config);
        assert!(
            !servers.contains_key("zb-1"),
            "overflow zb-1 pruned: {}",
            config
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
        apply_zb_entry(
            &mut config,
            "/new/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("first apply");
        apply_zb_entry(
            &mut config,
            "/new/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("second apply");
        let servers = config["mcp"]["servers"]
            .as_object()
            .expect("servers object");
        assert_eq!(servers.len(), 1, "exactly one zb entry after rerun");
        assert_eq!(
            servers[TEST_SERVER],
            expected_entry_here("/new/zb", "/data/store")
        );
    }

    #[test]
    fn legacy_direct_zb_entry_is_removed() {
        let mut config = json!({
            "mcp": {
                "zb": {"command": "/old/zb", "args": ["mcp"]},
                "zb-2": {"command": "/older/zb", "args": ["mcp"]},
                "servers": {"other": {"type": "local", "command": ["/bin/true"]}},
            },
        });
        apply_zb_entry(
            &mut config,
            "/new/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("apply");
        let mcp = config["mcp"].as_object().expect("mcp object");
        assert!(
            !mcp.contains_key("zb"),
            "legacy direct mcp.zb must be gone: {}",
            config
        );
        assert!(
            !mcp.contains_key("zb-2"),
            "direct overflow mcp.zb-2 must be gone: {}",
            config
        );
        assert_eq!(
            config["mcp"]["servers"][TEST_SERVER],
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
        let err = apply_zb_entry(
            &mut config,
            "/new/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("array mcp must be rejected");
        assert!(err.contains("mcp"), "error names the shape: {}", err);
        assert_eq!(config, before, "rejected config must be unchanged");
    }

    #[test]
    fn non_object_servers_is_rejected_without_mutation() {
        let mut config = json!({"mcp": {"servers": "nope"}});
        let before = config.clone();
        apply_zb_entry(
            &mut config,
            "/new/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("string servers must be rejected");
        assert_eq!(config, before);
    }

    #[test]
    fn non_object_top_level_is_rejected() {
        let mut config = json!(["not", "an", "object"]);
        apply_zb_entry(
            &mut config,
            "/new/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("array top level must be rejected");
    }

    #[test]
    fn write_creates_parent_dirs_file_and_entry_when_missing() {
        let dir = temp_dir("fresh");
        let path = dir.join("nested/opencode/config.json");
        write_zb_entry(
            &path,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("write fresh");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read back"))
                .expect("written config parses");
        let servers = parsed["mcp"]["servers"]
            .as_object()
            .expect("servers object");
        assert_eq!(servers.len(), 1, "exactly one server entry");
        assert_eq!(
            servers[TEST_SERVER],
            expected_entry_here("/opt/zb/bin/zb", "/data/store")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_existing_file_errors_and_keeps_bytes() {
        let dir = temp_dir("malformed");
        let path = dir.join("opencode.json");
        let sentinel = "{ not json at all /// sentinel";
        std::fs::write(&path, sentinel).expect("seed malformed file");
        let err = write_zb_entry(
            &path,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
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
        write_zb_entry(
            &path,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("non-object mcp must be rejected");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            sentinel,
            "wrongly shaped file must be left byte-for-byte untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_refuses_sibling_jsonc_without_creating_json() {
        let dir = temp_dir("jsoncguard");
        let path = dir.join("opencode.json");
        let jsonc = dir.join("opencode.jsonc");
        let sentinel = "{ // comment\n}";
        std::fs::write(&jsonc, sentinel).expect("seed sibling jsonc");
        let err = write_zb_entry(
            &path,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("sibling jsonc must be refused");
        assert!(
            err.contains("opencode.jsonc"),
            "error names the jsonc: {}",
            err
        );
        assert!(
            !path.exists(),
            "no opencode.json may be created beside a jsonc"
        );
        assert_eq!(
            std::fs::read_to_string(&jsonc).expect("read jsonc"),
            sentinel
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_refuses_sibling_jsonc_and_leaves_both_files_untouched() {
        let dir = temp_dir("jsoncboth");
        let path = dir.join("opencode.json");
        let jsonc = dir.join("opencode.jsonc");
        let json_sentinel = "{\"theme\": \"dark\"}";
        let jsonc_sentinel = "{\"theme\": \"light\"}";
        std::fs::write(&path, json_sentinel).expect("seed json");
        std::fs::write(&jsonc, jsonc_sentinel).expect("seed jsonc");
        let err = write_zb_entry(
            &path,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect_err("sibling jsonc must be refused even when json exists");
        assert!(
            err.contains("opencode.jsonc"),
            "error names the jsonc: {}",
            err
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read json"),
            json_sentinel
        );
        assert_eq!(
            std::fs::read_to_string(&jsonc).expect("read jsonc"),
            jsonc_sentinel
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_existing_file_yields_fresh_config() {
        let dir = temp_dir("empty");
        let path = dir.join("opencode.json");
        std::fs::write(&path, "  \n").expect("seed empty file");
        write_zb_entry(
            &path,
            "/opt/zb/bin/zb",
            Path::new("/data/store"),
            TEST_SERVER,
        )
        .expect("write");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read back"))
                .expect("written config parses");
        assert_eq!(
            parsed["mcp"]["servers"][TEST_SERVER],
            expected_entry_here("/opt/zb/bin/zb", "/data/store")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_output_connected_line_is_recognized() {
        assert!(list_output_shows_connected(
            "\u{2713} zb-0123abcd  connected\n",
            TEST_SERVER
        ));
        assert!(list_output_shows_connected(
            "\u{2717} projtest  failed: Connection closed\n\u{2713} zb-0123abcd  connected\n",
            TEST_SERVER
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
                "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp",
            ]
        );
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
                "http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs"
            ]
        );
        assert_eq!(
            expected_entry_for(&target),
            json!({
                "type": "local",
                "command": ["/opt/zb/bin/zb", "mcp", "proxy", "--url", "http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs"],
                "timeout": {"execution": 180000},
            })
        );
        let entry = expected_entry_for(&target);
        assert!(entry_shape_ok_for(&entry, &target));
        assert!(entry.to_string().find("token").is_none());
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
        .is_ok());
        let https = connect_target_for(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            None,
            None,
            Some("https://127.0.0.1:8765"),
        )
        .unwrap();
        assert_eq!(
            https.command_argv(),
            vec![
                "/opt/zb/bin/zb",
                "mcp",
                "proxy",
                "--url",
                "https://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs"
            ]
        );
        let entry = expected_entry_for(&https);
        assert!(entry_shape_ok_for(&entry, &https));
        assert!(entry.to_string().find("token").is_none());
    }

    #[test]
    fn http_url_keeps_its_own_toolsets_and_rejects_an_unreadable_query() {
        let url = |http: &str| {
            connect_target_for("/opt/zb/bin/zb", Path::new("/data"), None, None, Some(http))
                .map(|target| target.store_label())
        };
        assert_eq!(
            url("http://127.0.0.1:8765/mcp?toolsets=all").unwrap(),
            "http://127.0.0.1:8765/mcp?toolsets=all"
        );
        assert_eq!(
            url("https://127.0.0.1:8765/mcp?toolsets=all").unwrap(),
            "https://127.0.0.1:8765/mcp?toolsets=all"
        );
        assert_eq!(
            url("http://127.0.0.1:8765/mcp?read_only=true").unwrap(),
            "http://127.0.0.1:8765/mcp?read_only=true&toolsets=default,stages,wiki,ops,programs"
        );
        assert_eq!(
            url("http://127.0.0.1:8765/mcp?toolsets=default,ops").unwrap(),
            "http://127.0.0.1:8765/mcp?toolsets=default,ops,programs"
        );
        assert_eq!(
            url("http://127.0.0.1:8765/mcp?toolsets=default%2Cops").unwrap(),
            "http://127.0.0.1:8765/mcp?toolsets=default%2Cops%2Cprograms"
        );
        assert_eq!(
            url("http://127.0.0.1:8765/mcp?toolsets=admin").unwrap(),
            "http://127.0.0.1:8765/mcp?toolsets=admin,programs"
        );
        let with_programs = "http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs";
        assert_eq!(url(with_programs).unwrap(), with_programs);
        for bad in ["?toolsets=nope", "?readonly=true"] {
            let err = url(&format!("http://127.0.0.1:8765/mcp{bad}")).unwrap_err();
            assert!(err.starts_with("--http: "), "{}", err);
        }
    }

    #[test]
    fn remote_expected_entry_is_local_ssh_without_environment() {
        assert_eq!(
            expected_entry_for(&remote_target_here()),
            json!({
                "type": "local",
                "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"],
                "timeout": {"execution": 180000},
            })
        );
    }

    #[test]
    fn remote_entry_shape_accepts_only_the_exact_remote_entry() {
        let target = remote_target_here();
        assert!(entry_shape_ok_for(&expected_entry_for(&target), &target));
        for bad in [
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"], "environment": {"ZUBUG_DATA": "/srv/zubug-store"}}),
            json!({"type": "local", "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/other/store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"]}),
            json!({"type": "local", "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"], "environment": {"ZUBUG_DATA": "/srv/zubug-store"}}),
            json!({"type": "local", "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"], "disabled": true}),
            json!({"type": "local", "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"]}),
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
    fn remote_postcheck_accepts_correct_entry_and_rejects_stale_keys() {
        let target = remote_target_here();
        let dir = temp_dir("remotepostcheckok");
        let path = dir.join("opencode.json");
        let mut servers = Map::new();
        servers.insert(TEST_SERVER.to_string(), expected_entry_for(&target));
        let config = json!({"mcp": {"servers": servers}});
        std::fs::write(&path, config.to_string()).expect("seed project config");
        let got = postcheck_registration_for(&path, &target, TEST_SERVER)
            .expect("remote postcheck accepts correct entry");
        assert_eq!(got, path);

        let mut stale = servers.clone();
        stale.insert(
            "zb".to_string(),
            json!({"type": "local", "command": ["/opt/zb/bin/zb", "mcp"], "environment": {"ZUBUG_DATA": "/data/store"}}),
        );
        std::fs::write(&path, json!({"mcp": {"servers": stale}}).to_string())
            .expect("seed stale plain entry");
        let err = postcheck_registration_for(&path, &target, TEST_SERVER)
            .expect_err("stale plain zb entry must be rejected");
        assert!(err.contains("stale zb"), "error: {}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_apply_preserves_unrelated_servers() {
        let mut config = json!({
            "theme": "dark",
            "mcp": {"servers": {"other": {"type": "local", "command": ["/bin/true"]}}},
        });
        apply_zb_entry_for(&mut config, &remote_target_here(), TEST_SERVER).expect("apply remote");
        assert_eq!(config["theme"], json!("dark"));
        assert_eq!(
            config["mcp"]["servers"]["other"],
            json!({"type": "local", "command": ["/bin/true"]})
        );
        assert_eq!(
            config["mcp"]["servers"][TEST_SERVER],
            json!({
                "type": "local",
                "command": ["ssh", "reviewer@hunt-host", "ZUBUG_DATA=/srv/zubug-store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"],
                "timeout": {"execution": 180000},
            })
        );
    }

    #[test]
    fn stable_exe_path_maps_release_bin_to_current_bin() {
        assert_eq!(
            stable_exe_path(Path::new(
                "/srv/store/configs/releases/20261217T120000-abc1234/bin/zb"
            )),
            PathBuf::from("/srv/store/configs/current/bin/zb")
        );
    }

    #[test]
    fn stable_exe_path_preserves_the_binary_file_name() {
        assert_eq!(
            stable_exe_path(Path::new(
                "/srv/store/configs/releases/20261217T120000-abc1234/bin/zb.exe"
            )),
            PathBuf::from("/srv/store/configs/current/bin/zb.exe")
        );
    }

    #[test]
    fn stable_exe_path_leaves_dev_builds_unchanged() {
        assert_eq!(
            stable_exe_path(Path::new("/home/dev/ZuBug/target/debug/zb")),
            PathBuf::from("/home/dev/ZuBug/target/debug/zb")
        );
    }

    #[test]
    fn stable_exe_path_leaves_already_current_paths_unchanged() {
        assert_eq!(
            stable_exe_path(Path::new("/srv/store/configs/current/bin/zb")),
            PathBuf::from("/srv/store/configs/current/bin/zb")
        );
    }

    #[test]
    fn stable_exe_path_leaves_releases_lookalike_paths_unchanged() {
        assert_eq!(
            stable_exe_path(Path::new("/srv/store/configs/releases/r1/zb")),
            PathBuf::from("/srv/store/configs/releases/r1/zb")
        );
        assert_eq!(
            stable_exe_path(Path::new("/srv/store/releases/r1/bin/zb")),
            PathBuf::from("/srv/store/releases/r1/bin/zb")
        );
        assert_eq!(
            stable_exe_path(Path::new("/srv/store/configs/releases/bin/zb")),
            PathBuf::from("/srv/store/configs/releases/bin/zb")
        );
        assert_eq!(
            stable_exe_path(Path::new("/srv/store/configs/releases/r1/lib/zb")),
            PathBuf::from("/srv/store/configs/releases/r1/lib/zb")
        );
    }

    #[test]
    fn stable_exe_path_for_connect_maps_release_bin_when_current_target_exists() {
        let root = temp_dir("stableexe-ok");
        let release_dir = root.join("configs/releases/r1");
        std::fs::create_dir_all(release_dir.join("bin")).unwrap();
        let real_exe = release_dir.join("bin/zb");
        std::fs::write(&real_exe, "binary").unwrap();
        std::os::unix::fs::symlink(
            root.join("configs/releases/r1"),
            root.join("configs/current"),
        )
        .unwrap();
        assert_eq!(
            stable_exe_path_for_connect(&real_exe),
            root.join("configs/current/bin/zb")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stable_exe_path_for_connect_falls_back_when_current_target_missing() {
        let root = temp_dir("stableexe-missing");
        let release_dir = root.join("configs/releases/r2");
        std::fs::create_dir_all(release_dir.join("bin")).unwrap();
        let real_exe = release_dir.join("bin/zb");
        std::fs::write(&real_exe, "binary").unwrap();
        assert_eq!(stable_exe_path_for_connect(&real_exe), real_exe);
        std::os::unix::fs::symlink(
            root.join("configs/releases/gone"),
            root.join("configs/current"),
        )
        .unwrap();
        assert_eq!(stable_exe_path_for_connect(&real_exe), real_exe);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_output_failed_absent_or_empty_is_not_connected() {
        assert!(!list_output_shows_connected(
            "\u{2717} zb-0123abcd  failed: Connection closed: MCP server process exited with code 0\n",
            TEST_SERVER
        ));
        assert!(!list_output_shows_connected(
            "No MCP servers configured\n",
            TEST_SERVER
        ));
        assert!(!list_output_shows_connected("", TEST_SERVER));
        assert!(!list_output_shows_connected(
            "\u{2713} zbother  connected\n",
            TEST_SERVER
        ));
        assert!(!list_output_shows_connected(
            "\u{2713} zb  connected\n",
            TEST_SERVER
        ));
    }
}

#[cfg(test)]
mod program_rules_tests {
    use super::*;
    use crate::mcp_connect::test_support::*;
    use serde_json::json;
    use std::path::Path;

    const TEST_SERVER: &str = "zb-0123abcd";

    #[test]
    fn program_write_rules_preserve_existing_rules_and_are_idempotent() {
        let mut config = json!({
            "theme": "dark",
            "permissions": [{"action": "shell", "resource": "*", "effect": "ask"}],
        });
        apply_program_write_rules(&mut config).expect("apply rules");
        let rules = config["permissions"].as_array().expect("rules array");
        assert_eq!(rules.len(), 5, "{}", config);
        assert_eq!(
            rules[0],
            json!({"action": "shell", "resource": "*", "effect": "ask"})
        );
        assert_eq!(
            rules[1],
            json!({"action": "zb*_add_program", "resource": "*", "effect": "deny"})
        );
        assert_eq!(
            rules[2],
            json!({"action": "zb*_update_program", "resource": "*", "effect": "deny"})
        );
        assert_eq!(
            rules[3],
            json!({"action": "zb*_save_snapshot", "resource": "*", "effect": "deny"})
        );
        assert_eq!(
            rules[4],
            json!({"action": "zb*_fetch_snapshot", "resource": "*", "effect": "deny"})
        );
        assert_eq!(config["theme"], json!("dark"));
        let once = config.clone();
        apply_program_write_rules(&mut config).expect("apply again");
        assert_eq!(config, once, "rules are appended once");
    }

    #[test]
    fn program_write_rules_refuse_bad_shapes_without_mutation() {
        for bad in [
            json!({"permissions": "deny", "theme": "dark"}),
            json!({"permissions": [{"action": "shell", "resource": "*", "effect": "ask"}, "bad"]}),
            json!([]),
        ] {
            let mut config = bad.clone();
            let err = apply_program_write_rules(&mut config)
                .expect_err("invalid config must be refused");
            assert!(!err.is_empty());
            assert_eq!(config, bad, "refused config must stay unchanged");
        }
        let mut fresh = json!({});
        apply_program_write_rules(&mut fresh).expect("empty config gets permissions");
        let fresh_rules = fresh["permissions"].as_array().unwrap();
        assert_eq!(fresh_rules.len(), 4);
        assert_eq!(
            fresh_rules
                .iter()
                .map(|rule| rule["action"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "zb*_add_program",
                "zb*_update_program",
                "zb*_save_snapshot",
                "zb*_fetch_snapshot",
            ]
        );
    }

    #[test]
    fn existing_http_url_is_kept_and_gains_programs() {
        let config = json!({
            "mcp": {"servers": {
                "zb-deadbeef": {"type": "local", "command": [
                    "/opt/zb/bin/zb", "mcp", "proxy", "--url",
                    "https://hunt.example/mcp?toolsets=default,ops"
                ]}
            }}
        });
        let url = existing_http_url(&config, TEST_SERVER).expect("finds hand-edited URL");
        assert_eq!(url, "https://hunt.example/mcp?toolsets=default,ops");
        let target = target_for_connect(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            None,
            None,
            None,
            Some(&url),
        )
        .expect("target keeps existing URL");
        match &target {
            ConnectTarget::Http { url, .. } => {
                assert_eq!(url, "https://hunt.example/mcp?toolsets=default,ops,programs")
            }
            other => panic!("expected http target, got {:?}", other),
        }

        let direct = json!({"mcp": {"zb": {"url": "http://127.0.0.1:8765/mcp"}}});
        assert_eq!(
            existing_http_url(&direct, TEST_SERVER).as_deref(),
            Some("http://127.0.0.1:8765/mcp")
        );
        let disabled = json!({
            "mcp": {"servers": {"zb-deadbeef": {"url": "https://x.example/mcp", "disabled": true}}}
        });
        assert_eq!(existing_http_url(&disabled, TEST_SERVER), None);
        let local = json!({
            "mcp": {"servers": {"zb-deadbeef": {"type": "local", "command": ["zb", "mcp"]}}}
        });
        assert_eq!(existing_http_url(&local, TEST_SERVER), None);
    }

    #[test]
    fn explicit_connect_flags_override_existing_http_url() {
        let existing = "https://old.example/mcp?toolsets=default,ops";
        let http = target_for_connect(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            None,
            None,
            Some("http://127.0.0.1:8765"),
            Some(existing),
        )
        .expect("explicit --http wins");
        assert_eq!(
            http.store_label(),
            "http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs"
        );
        let remote = target_for_connect(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            Some("hunt-host"),
            Some("/srv/store"),
            None,
            Some(existing),
        )
        .expect("explicit --remote wins");
        assert_eq!(remote.store_label(), "/srv/store");
        let local = target_for_connect(
            "/opt/zb/bin/zb",
            Path::new("/data"),
            None,
            None,
            None,
            Some(existing),
        )
        .expect("existing URL keeps HTTP target");
        assert!(matches!(local, ConnectTarget::Http { .. }));
    }

    #[test]
    fn write_entry_also_writes_program_deny_rules_without_touching_existing_config() {
        let dir = std::env::temp_dir().join(format!("zb-program-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("opencode.json");
        std::fs::write(
            &path,
            json!({
                "theme": "dark",
                "permissions": [{"action": "read", "resource": "*", "effect": "allow"}],
                "mcp": {"servers": {"other": {"type": "local", "command": ["/bin/true"]}}},
            })
            .to_string(),
        )
        .unwrap();
        write_zb_entry_for(
            &path,
            &local_target("/opt/zb/bin/zb", Path::new("/data/store")),
            TEST_SERVER,
        )
        .expect("write entry");
        let config: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(config["theme"], json!("dark"));
        assert_eq!(
            config["mcp"]["servers"]["other"],
            json!({"type": "local", "command": ["/bin/true"]})
        );
        let rules = config["permissions"].as_array().unwrap();
        assert_eq!(rules.len(), 5, "{}", config);
        assert_eq!(rules[0], json!({"action": "read", "resource": "*", "effect": "allow"}));
        assert_eq!(rules[1], json!({"action": "zb*_add_program", "resource": "*", "effect": "deny"}));
        assert_eq!(rules[2], json!({"action": "zb*_update_program", "resource": "*", "effect": "deny"}));
        assert_eq!(rules[3], json!({"action": "zb*_save_snapshot", "resource": "*", "effect": "deny"}));
        assert_eq!(rules[4], json!({"action": "zb*_fetch_snapshot", "resource": "*", "effect": "deny"}));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tear_tests {
    use super::*;
    use crate::mcp_connect::test_support::*;
    use tear_pbt::prelude::*;

    const EXE: &str = "/opt/zb/bin/zb";
    const STORE: &str = "/data/store";
    const TEST_SERVER: &str = "zb-0123abcd";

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
            let first = apply_zb_entry(&mut once, EXE, Path::new(STORE), TEST_SERVER);
            if !valid {
                prop_assert_eq!(first.is_err(), true);
                prop_assert_eq!(once, input);
                return;
            }
            prop_assert_eq!(first.is_ok(), true);
            let mut twice = once.clone();
            prop_assert_eq!(
                apply_zb_entry(&mut twice, EXE, Path::new(STORE), TEST_SERVER).is_ok(),
                true
            );
            prop_assert_eq!(twice, once);
            prop_assert_eq!(
                once["mcp"]["servers"][TEST_SERVER],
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
                    if key == "servers" || is_zb_family_key(key) {
                        continue;
                    }
                    prop_assert_eq!(new_mcp.get(key), Some(old_value));
                }
                if let Some(old_servers) = old_mcp.get("servers").and_then(|s| s.as_object()) {
                    let new_servers = once["mcp"]["servers"].as_object().expect("servers object");
                    for (name, old_entry) in old_servers {
                        if is_zb_family_key(name) {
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
            "environment": {"ZUBUG_DATA": STORE, "ZB_MCP_TOOLSETS": REGISTERED_TOOLSETS},
            "timeout": {"execution": 180000},
        })
    }

    #[tear_pbt::test]
    fn server_name_is_suffixed_hex_and_deterministic() {
        property(gens::string().max_len(24), |_cx, s| {
            let name = server_name_for_resolved(&resolve_workspace_path(Path::new(&s)));
            prop_assert_eq!(name.starts_with("zb-"), true);
            prop_assert_eq!(name.len(), 11);
            prop_assert_eq!(
                name[3..]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                true
            );
            prop_assert_eq!(
                server_name_for_resolved(&resolve_workspace_path(Path::new(&s))),
                name
            );
        })
        .check();
    }
}
