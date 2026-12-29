mod artifact;
mod auth;
mod cdp;
mod check;
mod client;
mod commands;
mod commands2;
mod doctor;
mod file_remote;
mod file_sync;
mod fleet;
mod gate_live;
mod gc;
mod hooks;
mod import_records;
mod install_init;
mod mcp_connect;
mod misc;
mod net;
mod server_guard;
mod wiki;

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;

use check::*;
use commands::*;
use commands2::*;
use doctor::*;
use gc::*;
use import_records::*;
use install_init::*;
use misc::*;
pub use zb_core::confined;
pub use zb_core::cvss;
// zb-core modules (moved in phases B/C) stay reachable as crate::<mod>::
// for cli callers; the globs preserve the flat root namespace below.
use zb_core::cvss::*;
pub use zb_core::dirs;
pub use zb_core::evidence;
use zb_core::evidence::*;
pub use zb_core::files;
use zb_core::files::RecordKind;
pub use zb_core::git;
pub use zb_core::github;
pub use zb_core::history;
pub use zb_core::price;
pub use zb_core::record_files;
pub use zb_core::scope;
pub use zb_core::secrets;
use zb_core::secrets::redact;
pub use zb_core::severity;
pub use zb_core::snapshots;
pub use zb_core::stages;
use zb_core::stages::*;
pub use zb_core::store;
use zb_core::store::*;
pub use zb_core::util;
use zb_core::util::*;
pub use zb_core::video;
pub use zb_mcp::CLI_LEAVES;

#[derive(Debug)]
enum ParseErr {
    Help(String),
    Error(String),
}

struct Parsed {
    pos: Vec<String>,
    vals: HashMap<String, String>,
    bools: HashSet<String>,
    multis: HashMap<String, Vec<String>>,
}

impl Parsed {
    fn get(&self, name: &str) -> Option<String> {
        self.vals.get(name).cloned()
    }
    fn flag(&self, name: &str) -> bool {
        self.bools.contains(name)
    }
    fn all(&self, name: &str) -> Vec<String> {
        self.multis.get(name).cloned().unwrap_or_default()
    }
}

struct Spec {
    values: &'static [&'static str],
    bools: &'static [&'static str],
    multis: &'static [&'static str],
}

fn echo_mask(token: &str) -> String {
    let stripped = token.trim_matches(|c| c == '\'' || c == '"');
    // Keep option-name-shaped values (--foo --bar), mask everything else.
    let is_option_names = {
        let parts: Vec<&str> = stripped.split(' ').collect();
        !parts.is_empty()
            && parts.iter().all(|p| {
                p.starts_with("--")
                    && p.len() >= 3
                    && p[2..]
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_lowercase())
                        .unwrap_or(false)
                    && p[2..].len() <= 31
                    && p[2..]
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            })
    };
    if is_option_names {
        stripped.to_string()
    } else {
        mask_value_str(stripped)
    }
}

fn resolve_option(name: &str, spec: &Spec) -> Result<Option<String>, ParseErr> {
    let mut all: Vec<&str> = vec![];
    all.extend(spec.values.iter().cloned());
    all.extend(spec.bools.iter().cloned());
    all.extend(spec.multis.iter().cloned());
    if all.contains(&name) {
        return Ok(Some(name.to_string()));
    }
    let matches: Vec<&str> = all
        .iter()
        .filter(|o| o.starts_with(name))
        .cloned()
        .collect();
    if matches.len() == 1 {
        return Ok(Some(matches[0].to_string()));
    }
    if matches.len() > 1 {
        let listed: Vec<String> = matches.iter().map(|m| format!("--{}", m)).collect();
        return Err(ParseErr::Error(format!(
            "ambiguous option: --{} could match {}",
            name,
            listed.join(", ")
        )));
    }
    Ok(None)
}

fn parse_leaf(tokens: &[String], spec: Spec, help: String) -> Result<Parsed, ParseErr> {
    let mut parsed = Parsed {
        pos: vec![],
        vals: HashMap::new(),
        bools: HashSet::new(),
        multis: HashMap::new(),
    };
    let mut i = 0;
    let mut only_positional = false;
    while i < tokens.len() {
        let tok = &tokens[i];
        if only_positional {
            parsed.pos.push(tok.clone());
            i += 1;
            continue;
        }
        if tok == "--" {
            only_positional = true;
            i += 1;
            continue;
        }
        if tok == "-h" || tok == "--help" {
            return Err(ParseErr::Help(help));
        }
        if let Some(long) = tok.strip_prefix("--") {
            let (name_part, inline_val) = match long.find('=') {
                Some(eq) => (&long[..eq], Some(long[eq + 1..].to_string())),
                None => (long, None),
            };
            if name_part == "help" {
                return Err(ParseErr::Help(help));
            }
            let Some(resolved) = resolve_option(name_part, &spec)? else {
                return Err(ParseErr::Error(format!(
                    "unrecognized arguments: {}",
                    echo_mask(tok)
                )));
            };
            if spec.bools.contains(&resolved.as_str()) {
                if inline_val.is_some() {
                    return Err(ParseErr::Error(format!(
                        "argument --{}: ignored explicit argument \'{}\'",
                        resolved,
                        echo_mask(inline_val.as_ref().unwrap())
                    )));
                }
                parsed.bools.insert(resolved);
                i += 1;
                continue;
            }
            let value = if let Some(v) = inline_val {
                i += 1;
                v
            } else if i + 1 < tokens.len() {
                let v = tokens[i + 1].clone();
                i += 2;
                v
            } else {
                return Err(ParseErr::Error(format!(
                    "argument --{}: expected one argument",
                    resolved
                )));
            };
            if spec.multis.contains(&resolved.as_str()) {
                parsed.multis.entry(resolved).or_default().push(value);
            } else {
                parsed.vals.insert(resolved, value);
            }
            continue;
        }
        if tok.starts_with('-') && tok.len() > 1 && tok != "-" {
            return Err(ParseErr::Error(format!(
                "unrecognized arguments: {}",
                echo_mask(tok)
            )));
        }
        parsed.pos.push(tok.clone());
        i += 1;
    }
    Ok(parsed)
}

fn split_asset_from_value(value: &str) -> Option<(String, String)> {
    if let Some((kind, reference)) = value.split_once(':') {
        return Some((kind.to_string(), reference.to_string()));
    }
    let ws = value.find(|c: char| c.is_whitespace())?;
    let (kind, rest) = value.split_at(ws);
    Some((kind.to_string(), rest.trim().to_string()))
}

fn extract_asset_from(
    tokens: &[String],
) -> Result<(Vec<String>, Option<(String, String)>), ParseErr> {
    let expected =
        || ParseErr::Error("argument --asset-from: expected finding|hunt <ref>".to_string());
    let validate = |pair: (String, String)| -> Result<(String, String), ParseErr> {
        if (pair.0 == "finding" || pair.0 == "hunt") && !pair.1.trim().is_empty() {
            Ok(pair)
        } else {
            Err(expected())
        }
    };
    let mut rest: Vec<String> = vec![];
    let mut found: Option<(String, String)> = None;
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "--" {
            rest.push(tok.clone());
            rest.extend(tokens[i + 1..].iter().cloned());
            break;
        }
        if tok == "--asset-from" {
            if found.is_some() {
                return Err(ParseErr::Error(
                    "argument --asset-from: given more than once".to_string(),
                ));
            }
            let first = tokens
                .get(i + 1)
                .filter(|t| !t.starts_with("--"))
                .ok_or_else(expected)?;
            if let Some(pair) = split_asset_from_value(first) {
                found = Some(validate(pair)?);
                i += 2;
            } else {
                let reference = tokens
                    .get(i + 2)
                    .filter(|t| !t.starts_with("--"))
                    .ok_or_else(expected)?;
                found = Some(validate((first.clone(), reference.clone()))?);
                i += 3;
            }
            continue;
        }
        if let Some(value) = tok.strip_prefix("--asset-from=") {
            if found.is_some() {
                return Err(ParseErr::Error(
                    "argument --asset-from: given more than once".to_string(),
                ));
            }
            found = Some(validate(
                split_asset_from_value(value).ok_or_else(expected)?,
            )?);
            i += 1;
            continue;
        }
        rest.push(tok.clone());
        i += 1;
    }
    Ok((rest, found))
}

fn check_pos_count(
    parsed: &Parsed,
    min: usize,
    max: Option<usize>,
    names: &[&str],
) -> Result<(), ParseErr> {
    if parsed.pos.len() < min {
        let missing = names.get(parsed.pos.len()).cloned().unwrap_or("arguments");
        return Err(ParseErr::Error(format!(
            "the following arguments are required: {}",
            missing
        )));
    }
    if let Some(mx) = max {
        if parsed.pos.len() > mx {
            let extras: Vec<String> = parsed.pos[mx..].iter().map(|t| echo_mask(t)).collect();
            return Err(ParseErr::Error(format!(
                "unrecognized arguments: {}",
                extras.join(" ")
            )));
        }
    }
    Ok(())
}

fn parse_i64_opt(parsed: &Parsed, name: &str) -> Result<Option<i64>, ParseErr> {
    match parsed.get(name) {
        None => Ok(None),
        Some(v) => match v.parse::<i64>() {
            Ok(n) => Ok(Some(n)),
            Err(_) => Err(ParseErr::Error(format!(
                "argument --{}: invalid int value: {}",
                name,
                echo_mask(&v)
            ))),
        },
    }
}

fn req_opt(parsed: &Parsed, name: &str) -> Result<String, ParseErr> {
    parsed
        .get(name)
        .ok_or_else(|| ParseErr::Error(format!("the following arguments are required: --{}", name)))
}

fn help_text(usage: &str, name: &str, extra: &str) -> String {
    format!("usage: zb {}\n\n{}\n\noptions:\n  -h, --help            show this help message and exit\n  --root PATH           store root (default: $ZUBUG_DATA, nearest .zubug marker, $XDG_DATA_HOME/zubug, or ~/.local/share/zubug)\n{}", usage, name, extra)
}

fn top_help() -> String {
    let mut commands: Vec<&str> = vec![];
    for leaf in CLI_LEAVES {
        if HIDDEN_LEAVES.contains(leaf) || server_guard::is_record_leaf(leaf) {
            continue;
        }
        if !commands.contains(&leaf[0]) {
            commands.push(leaf[0]);
        }
    }
    let commands = commands.join(",");
    format!("usage: zb [-h] {{{commands}}} ...\n\nWrite, validate and locate records in a plain-file bug-bounty store.\n\noptions:\n  -h, --help            show this help message and exit\n  --root PATH           store root (default: $ZUBUG_DATA, nearest .zubug marker, $XDG_DATA_HOME/zubug, or ~/.local/share/zubug)\n")
}

fn group_help(group: &str) -> String {
    let mut subs: Vec<&str> = vec![];
    for leaf in CLI_LEAVES
        .iter()
        .filter(|leaf| leaf.len() > 1 && leaf[0] == group)
        .filter(|leaf| !HIDDEN_LEAVES.contains(leaf) && !server_guard::is_record_leaf(leaf))
    {
        if !subs.contains(&leaf[1]) {
            subs.push(leaf[1]);
        }
    }
    let subs = subs.join(", ");
    let about = format!("{} subcommands: {}", group, subs);
    help_text(
        &format!("{} [-h] {{subcommand}} ...", group),
        &about,
        &format!("  {} subcommands: {}\n", group, subs),
    )
}

fn leaf_help(cmd_path: &str, usage_args: &str, extra: &str) -> String {
    help_text(
        &format!("{} {}", cmd_path, usage_args).trim_end(),
        cmd_path,
        extra,
    )
}

/// Leaves that work but are omitted from `-h`: operator maintenance that
/// should not be advertised to agents. They stay in CLI_LEAVES so the MCP
/// parity test still accounts for them.
pub(crate) const HIDDEN_LEAVES: &[&[&str]] = &[&["finding", "migrate"]];

const EMPTY_SPEC: Spec = Spec {
    values: &[],
    bools: &[],
    multis: &[],
};

fn run_inner(argv: &[String]) -> Result<i32, ParseErr> {
    let mut root_arg: Option<String> = None;
    let mut cleaned: Vec<String> = vec![];
    let mut i = 0;
    while i < argv.len() {
        let item = &argv[i];
        if item == "--root" {
            if i + 1 >= argv.len() {
                eprintln!("zb: --root needs a value");
                return Ok(2);
            }
            root_arg = Some(argv[i + 1].clone());
            i += 2;
            continue;
        }
        if let Some(v) = item.strip_prefix("--root=") {
            root_arg = Some(v.to_string());
            i += 1;
            continue;
        }
        cleaned.push(item.clone());
        i += 1;
    }
    if cleaned.first().map(|t| t == "--version").unwrap_or(false) {
        println!(
            "zb {} (api {}, protocol {})",
            zb_core::API_VERSION,
            zb_core::API_VERSION,
            zb_core::PROTOCOL_VERSION
        );
        return Ok(0);
    }
    if cleaned
        .first()
        .map(|t| t == "-h" || t == "--help")
        .unwrap_or(false)
    {
        return Err(ParseErr::Help(top_help()));
    }
    if cleaned.is_empty() {
        return Err(ParseErr::Error(
            "the following arguments are required: command".to_string(),
        ));
    }
    let command = cleaned[0].clone();
    let rest: Vec<String> = cleaned[1..].to_vec();
    let Some(verb) = server_guard::Verb::parse(&command) else {
        if command.starts_with('-') {
            return Err(ParseErr::Error(format!(
                "unrecognized arguments: {}",
                echo_mask(&command)
            )));
        }
        return Err(ParseErr::Error(format!(
            "argument command: invalid choice: {}",
            echo_mask(&command)
        )));
    };
    let store = Store::new(resolve_root(root_arg.as_deref()));
    let root_override = root_arg
        .as_deref()
        .map_or(false, |root| !root.trim().is_empty());
    zb(server_guard::check(&store, verb, &cleaned, root_override))?;
    match command.as_str() {
        "init" => {
            let spec = Spec {
                values: &["repo"],
                bools: &["rollback"],
                multis: &[],
            };
            let parsed = parse_leaf(&rest, spec, help_text("init [-h] [DIR]", "init", "  --repo PATH           repo path (accepted for compatibility)\n  --rollback            repoint current at the previous release\n"))?;
            check_pos_count(&parsed, 0, Some(1), &["dir"])?;
            zb(cmd_init(
                &store,
                parsed.pos.first().cloned(),
                parsed.flag("rollback"),
            ))
        }
        "path" => {
            let spec = Spec {
                values: &["program", "vendor", "platform", "hunt", "finding"],
                bools: &["ledger"],
                multis: &[],
            };
            let parsed = parse_leaf(&rest, spec, leaf_help("path", "[--program PROGRAM] [--vendor VENDOR] [--platform PLATFORM] [--hunt HUNT] [--finding FINDING] [--ledger]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let present = ["program", "vendor", "platform", "hunt", "finding"]
                .iter()
                .filter(|n| parsed.get(n).is_some())
                .count()
                + if parsed.flag("ledger") { 1 } else { 0 };
            if present > 1 {
                return Err(ParseErr::Error(
                    "argument --ledger: not allowed with argument --program".to_string(),
                ));
            }
            zb(cmd_path(
                &store,
                parsed.get("program"),
                parsed.get("vendor"),
                parsed.get("platform"),
                parsed.get("hunt"),
                parsed.get("finding"),
                parsed.flag("ledger"),
            ))
        }
        "doctor" => {
            let spec = Spec {
                values: &[],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(&rest, spec, leaf_help("doctor", "[--json]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_doctor(&store, parsed.flag("json")))
        }
        "schema" => {
            let parsed = parse_leaf(
                &rest,
                EMPTY_SPEC,
                leaf_help(
                    "schema",
                    "[finding|program|price-resolution]",
                    "  Print JSON Schema for one record type, or an object of all three schemas when no type is given.\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(1), &["record-type"])?;
            zb(cmd_schema(parsed.pos.first().cloned()))
        }
        "status" => {
            let spec = Spec {
                values: &["since"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &rest,
                spec,
                leaf_help("status", "[--since SINCE] [--json]", ""),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_status(&store, parsed.get("since"), parsed.flag("json")))
        }
        "wiki" => crate::wiki::cmd_wiki(&store, &rest),
        "serve" => {
            let spec = Spec {
                values: &["bind", "port", "token-file", "admin-token-file"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &rest,
                spec,
                leaf_help(
                    "serve",
                    "[--bind ADDR] [--port N] [--token-file PATH] [--admin-token-file PATH]",
                    "  --bind ADDR              address to listen on (default: server.bind or 127.0.0.1)\n  --port N                 port to listen on (default: server.port or 0 = ephemeral)\n  --token-file PATH        file holding the bearer token, mode 0600 (default: $ZUBUG_SERVE_TOKEN_FILE, then server.token_file); required\n  --admin-token-file PATH  file holding the admin bearer token, mode 0600 (default: $ZUBUG_ADMIN_TOKEN_FILE, then server.admin_token_file); required\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let port = parse_i64_opt(&parsed, "port")?;
            zb(resolve_serve_config(
                &store,
                parsed.get("bind"),
                port,
                parsed.get("token-file"),
                parsed.get("admin-token-file"),
            )
            .and_then(|config| {
                zb_server::serve::cmd_serve(&store, config, std::sync::Arc::new(CurrentExeExecutor))
            }))
        }
        "mcp" => {
            if rest.len() == 1 && (rest[0] == "-h" || rest[0] == "--help") {
                return Err(ParseErr::Help(help_text(
                    "mcp [-h] [--root PATH] [--toolsets LIST] [--read-only] [connect] [proxy]",
                    "mcp",
                    "  Run an MCP server over stdio: one compact JSON-RPC 2.0 message per line on stdout; logs go to stderr. Exits 0 on stdin EOF.\n\n  --toolsets LIST     Comma-separated toolsets to offer: default, stages, wiki, ops, admin, programs, presence, or all. Without it, $ZB_MCP_TOOLSETS, else default.\n  --read-only         Offer only tools that change nothing (also $ZB_MCP_READ_ONLY=true).\n  connect             Register this zb binary as the suffixed zb MCP server in the workspace project OpenCode config (.opencode/opencode.json; idempotent) and verify with opencode mcp list.\n  proxy --url URL     Bridge stdio MCP to a zb serve HTTP or HTTPS endpoint using the saved client credential.\n",
                )));
            }
            if rest.first().map(|s| s == "proxy").unwrap_or(false) {
                let spec = Spec {
                    values: &["url"],
                    bools: &[],
                    multis: &[],
                };
                let parsed = parse_leaf(
                    &rest[1..],
                    spec,
                    leaf_help(
                        "mcp proxy",
                        "--url URL",
                        "  Bridge stdio MCP to a remote zb serve endpoint (http:// or https://): reads the credential saved by zb auth login for the URL's scheme, host and port and forwards each JSON-RPC message over HTTP or verified HTTPS, streaming server notifications back. An https URL verifies the certificate and host name against the system trust store; there is no skip-verify option and no fallback to http.\n",
                    ),
                )?;
                check_pos_count(&parsed, 0, Some(0), &[])?;
                return zb(crate::client::cmd_mcp_proxy(
                    &store,
                    parsed.get("url").as_deref(),
                ));
            }
            if rest.first().map(|s| s == "connect").unwrap_or(false) {
                let spec = Spec {
                    values: &["remote", "remote-store", "http", "workspace"],
                    bools: &["json"],
                    multis: &[],
                };
                let parsed = parse_leaf(
                    &rest[1..],
                    spec,
                    leaf_help(
                        "mcp connect",
                        "[--json] [--workspace PATH] [--http URL] [--remote DEST --remote-store PATH]",
                        "  Register this zb binary as a suffixed zb-<hash> local MCP server in the workspace project OpenCode config (<workspace>/.opencode/opencode.json; --workspace defaults to the current directory; locked merge, idempotent, stale zb entries pruned, global config never written), pinning ZUBUG_DATA to the resolved store, then verify with opencode mcp list when opencode is on PATH. With --http URL (http:// or https://), register the stdio proxy for a zb serve endpoint instead: the entry runs zb mcp proxy --url URL/mcp, so the token stays in the credential store and never in the config; https verifies the certificate and host name against the system trust store. With --remote DEST --remote-store PATH, register an ssh-wrapped command (ssh DEST \"ZUBUG_DATA=PATH zb mcp\") against the store on the remote host instead.\n",
                    ),
                )?;
                check_pos_count(&parsed, 0, Some(0), &[])?;
                return zb(crate::mcp_connect::cmd_mcp_connect(
                    root_arg.as_deref(),
                    parsed.flag("json"),
                    parsed.get("remote").as_deref(),
                    parsed.get("remote-store").as_deref(),
                    parsed.get("http").as_deref(),
                    parsed.get("workspace").as_deref(),
                ));
            }
            let spec = Spec {
                values: &["toolsets"],
                bools: &["read-only"],
                multis: &[],
            };
            let parsed = parse_leaf(&rest, spec, group_help("mcp"))?;
            if let Some(extra) = parsed.pos.first() {
                return Err(ParseErr::Error(format!(
                    "unrecognized arguments: {}",
                    echo_mask(extra)
                )));
            }
            let scope = stdio_scope(parsed.get("toolsets"), parsed.flag("read-only"))?;
            // Pinned so that the tool processes are not taken for a shell's
            // own commands in a server workspace.
            Ok(zb_mcp::run_server(
                Some(&store.root.display().to_string()),
                &CurrentExeExecutor,
                &scope,
            ))
        }
        _ => run_group_inner(&store, &command, &rest),
    }
}

/// The tools a stdio `zb mcp` offers. The flag wins over `ZB_MCP_TOOLSETS`;
/// either of `--read-only` and `ZB_MCP_READ_ONLY` turns read-only on. A value
/// it cannot read stops the server instead of granting more than was asked.
fn stdio_scope(toolsets: Option<String>, read_only: bool) -> Result<zb_mcp::Scope, ParseErr> {
    let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let env_read_only = match env("ZB_MCP_READ_ONLY").as_deref() {
        None | Some("false" | "0") => false,
        Some("true" | "1") => true,
        Some(_) => {
            return Err(ParseErr::Error(
                "ZB_MCP_READ_ONLY must be true or false".to_string(),
            ))
        }
    };
    let toolsets = toolsets.or_else(|| env("ZB_MCP_TOOLSETS"));
    zb_mcp::Scope::new(toolsets.as_deref(), read_only || env_read_only).map_err(ParseErr::Error)
}

fn zb<T>(r: Res<T>) -> Result<T, ParseErr> {
    r.map_err(|e| ParseErr::Error(format!("__ZBERR__\u{1}{}", e)))
}

fn run_group_inner(store: &Store, group: &str, rest: &[String]) -> Result<i32, ParseErr> {
    if rest.is_empty() {
        return Err(ParseErr::Error(
            "the following arguments are required: subcommand".to_string(),
        ));
    }
    if rest[0] == "-h" || rest[0] == "--help" {
        return Err(ParseErr::Help(group_help(group)));
    }
    let sub = rest[0].clone();
    let sub_rest: Vec<String> = rest[1..].to_vec();
    let valid_owned: Vec<&str> = CLI_LEAVES
        .iter()
        .filter(|leaf| leaf.len() > 1 && leaf[0] == group)
        .map(|leaf| leaf[1])
        .collect();
    let valid_subs: &[&str] = &valid_owned;
    if !valid_subs.contains(&sub.as_str()) && !sub.starts_with('-') {
        return Err(ParseErr::Error(format!(
            "argument {}_command: invalid choice: {}",
            group,
            echo_mask(&sub)
        )));
    }
    if sub.starts_with('-') && sub != "-h" && sub != "--help" {
        return Err(ParseErr::Error(format!(
            "unrecognized arguments: {}",
            echo_mask(&sub)
        )));
    }
    let cmd_path = format!("{} {}", group, sub);
    match (group, sub.as_str()) {
        ("file", "pull" | "push") => {
            let push = sub == "push";
            let spec = Spec {
                values: if push {
                    &["finding", "hunt", "program", "from"]
                } else {
                    &["finding", "hunt", "program"]
                },
                bools: if push { &["overwrite"] } else { &[] },
                multis: &[],
            };
            let usage = if push {
                "--finding|--hunt|--program REF [--from DIR] [--overwrite] [path...]"
            } else {
                "--finding|--hunt|--program REF [path...]"
            };
            let about = if push {
                "  Send changed files of the working copy to the server. A file whose server copy changed too is not sent: the server copy is set aside to merge, and --overwrite then replaces it.\n\n  --from DIR            send the files of this folder that the server does not have\n  --overwrite           replace the server copy of the named paths that a push or pull set aside\n"
            } else {
                "  Copy a record's files from the server to its working copy under $ZUBUG_CACHE/work/. A file with a change to push is never overwritten.\n"
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, usage, about))?;
            let mut records = RecordKind::ALL
                .into_iter()
                .filter_map(|kind| Some((kind, parsed.get(kind.name())?)));
            let (Some((kind, reference)), None) = (records.next(), records.next()) else {
                return Err(ParseErr::Error(
                    "exactly one of the arguments --finding --hunt --program is required"
                        .to_string(),
                ));
            };
            let paths = &parsed.pos;
            if !push {
                return zb(crate::file_sync::cmd_pull(store, kind, &reference, paths));
            }
            let overwrite = parsed.flag("overwrite");
            if overwrite && (paths.is_empty() || parsed.get("from").is_some()) {
                return Err(ParseErr::Error(
                    "--overwrite needs the paths to overwrite, and no --from".to_string(),
                ));
            }
            zb(match parsed.get("from") {
                Some(from) => {
                    crate::file_sync::cmd_push_from(store, kind, &reference, paths, &from)
                }
                None => crate::file_sync::cmd_push(store, kind, &reference, paths, overwrite),
            })
        }
        ("file", "status") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(
                    &cmd_path,
                    "",
                    "  Print \"server: URL\" or \"local store\", then each working copy with changes to push. Does not contact the server.\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::file_sync::cmd_status(store))
        }
        ("platform", "add") => {
            let spec = Spec {
                values: &["name", "url"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "id --name NAME [--url URL]", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            let name = req_opt(&parsed, "name")?;
            zb(cmd_platform(
                store,
                "add",
                Some(parsed.pos[0].clone()),
                Some(name),
                parsed.get("url"),
                false,
            ))
        }
        ("platform", "show") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "id", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            zb(cmd_platform(
                store,
                "show",
                Some(parsed.pos[0].clone()),
                None,
                None,
                false,
            ))
        }
        ("platform", "list") => {
            let spec = Spec {
                values: &[],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "[--json]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_platform(
                store,
                "list",
                None,
                None,
                None,
                parsed.flag("json"),
            ))
        }
        ("vendor", "add") => {
            let spec = Spec {
                values: &["name"],
                bools: &[],
                multis: &["domain"],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "id --name NAME [--domain DOMAIN]", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            let name = req_opt(&parsed, "name")?;
            zb(cmd_vendor(
                store,
                "add",
                Some(parsed.pos[0].clone()),
                Some(name),
                parsed.all("domain"),
                vec![],
                false,
            ))
        }
        ("vendor", "show") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "id", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            zb(cmd_vendor(
                store,
                "show",
                Some(parsed.pos[0].clone()),
                None,
                vec![],
                vec![],
                false,
            ))
        }
        ("vendor", "set") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(&cmd_path, "id kv [kv ...]", ""),
            )?;
            check_pos_count(&parsed, 2, None, &["id", "kv"])?;
            let id = parsed.pos[0].clone();
            let kv = parsed.pos[1..].to_vec();
            zb(cmd_vendor(store, "set", Some(id), None, vec![], kv, false))
        }
        ("vendor", "list") => {
            let spec = Spec {
                values: &[],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "[--json]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_vendor(
                store,
                "list",
                None,
                None,
                vec![],
                vec![],
                parsed.flag("json"),
            ))
        }
        ("program", "add") => {
            let spec = Spec {
                values: &["name", "vendor", "url", "policy-url", "state"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "ref [--name NAME] [--vendor VENDOR] [--url URL] [--policy-url URL] [--state STATE]", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_program(
                store,
                "add",
                Some(parsed.pos[0].clone()),
                parsed.get("name"),
                parsed.get("vendor"),
                parsed.get("url"),
                parsed.get("policy-url"),
                parsed.get("state"),
                vec![],
                None,
                None,
                None,
                false,
            ))
        }
        ("program", "show") => {
            // The output is always JSON; --json is accepted like on `program list`.
            let spec = Spec {
                values: &[],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "ref [--json]", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_program(
                store,
                "show",
                Some(parsed.pos[0].clone()),
                None,
                None,
                None,
                None,
                None,
                vec![],
                None,
                None,
                None,
                false,
            ))
        }
        ("program", "set") => {
            let spec = Spec {
                values: &["reason"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "ref kv [kv ...] [--reason TEXT]", ""),
            )?;
            check_pos_count(&parsed, 2, None, &["ref", "kv"])?;
            let reference = parsed.pos[0].clone();
            let kv = parsed.pos[1..].to_vec();
            zb(cmd_program(
                store,
                "set",
                Some(reference),
                None,
                None,
                None,
                None,
                None,
                kv,
                parsed.get("reason"),
                None,
                None,
                false,
            ))
        }
        ("program", "list") => {
            let spec = Spec {
                values: &["platform", "state"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--platform PLATFORM] [--state STATE] [--json]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_program(
                store,
                "list",
                None,
                None,
                None,
                None,
                None,
                None,
                vec![],
                None,
                parsed.get("platform"),
                parsed.get("state"),
                parsed.flag("json"),
            ))
        }
        ("program", "repo-check") => {
            let spec = Spec {
                values: &["program"],
                bools: &["offline", "json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "repo --program REF [--offline] [--json]",
                    "  repo              owner/repo, github.com/owner/repo or a GitHub URL\n  --program REF     program whose scope rows and policy snapshot are checked\n  --offline         skip the GitHub API check\n  --json            print the result as JSON\nexit 0 eligible, 1 ineligible, 2 unknown",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["repo"])?;
            let program = parsed
                .get("program")
                .ok_or_else(|| ParseErr::Error("argument --program: required".to_string()))?;
            zb(cmd_repo_check(
                store,
                program,
                parsed.pos[0].clone(),
                parsed.flag("offline"),
                parsed.flag("json"),
            ))
        }
        ("hunt", "add") => {
            let spec = Spec {
                values: &["program", "date", "batch", "asset", "pin", "state"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "slug --program PROGRAM [--date DATE] [--batch BATCH] [--asset ASSET] [--pin PIN] [--state STATE]", "  a leading YYYY-MM-DD- in slug is stripped; the hunt date is --date or today\n"))?;
            check_pos_count(&parsed, 1, Some(1), &["slug"])?;
            let _ = req_opt(&parsed, "program")?;
            zb(cmd_hunt(
                store,
                "add",
                Some(parsed.pos[0].clone()),
                parsed.get("program"),
                parsed.get("date"),
                parsed.get("batch"),
                parsed.get("asset"),
                parsed.get("pin"),
                parsed.get("state"),
                vec![],
                None,
                None,
                None,
                None,
                None,
                false,
            ))
        }
        ("hunt", "show") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "ref", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_hunt(
                store,
                "show",
                Some(parsed.pos[0].clone()),
                None,
                None,
                None,
                None,
                None,
                None,
                vec![],
                None,
                None,
                None,
                None,
                None,
                false,
            ))
        }
        ("hunt", "set") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(&cmd_path, "ref kv [kv ...]", ""),
            )?;
            check_pos_count(&parsed, 2, None, &["ref", "kv"])?;
            let reference = parsed.pos[0].clone();
            let kv = parsed.pos[1..].to_vec();
            zb(cmd_hunt(
                store,
                "set",
                Some(reference),
                None,
                None,
                None,
                None,
                None,
                None,
                kv,
                None,
                None,
                None,
                None,
                None,
                false,
            ))
        }
        ("hunt", "link") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(&cmd_path, "hunt finding", ""),
            )?;
            check_pos_count(&parsed, 2, Some(2), &["hunt", "finding"])?;
            zb(cmd_hunt(
                store,
                "link",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                vec![],
                Some(parsed.pos[0].clone()),
                Some(parsed.pos[1].clone()),
                None,
                None,
                None,
                false,
            ))
        }
        ("hunt", "list") => {
            let spec = Spec {
                values: &["state", "program", "batch"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--state STATE] [--program PROGRAM] [--batch BATCH] [--json]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_hunt(
                store,
                "list",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                vec![],
                None,
                None,
                parsed.get("state"),
                parsed.get("program"),
                parsed.get("batch"),
                parsed.flag("json"),
            ))
        }
        ("finding", "new") => {
            let spec = Spec {
                values: &["title", "hunt", "state", "asset"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "path --title TITLE [--hunt HUNT] [--state STATE] [--asset ASSET]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["path"])?;
            let _ = req_opt(&parsed, "title")?;
            zb(cmd_finding(
                store,
                "new",
                FindingParams {
                    path_arg: Some(parsed.pos[0].clone()),
                    title: parsed.get("title"),
                    hunt: parsed.get("hunt"),
                    state: parsed.get("state"),
                    asset: parsed.get("asset"),
                    ..Default::default()
                },
            ))
        }
        ("finding", "show") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "ref", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_finding(
                store,
                "show",
                FindingParams {
                    reference: Some(parsed.pos[0].clone()),
                    ..Default::default()
                },
            ))
        }
        ("finding", "artifact") => {
            if sub_rest.is_empty() {
                return Err(ParseErr::Error(
                    "the following arguments are required: subcommand".to_string(),
                ));
            }
            if sub_rest[0] == "-h" || sub_rest[0] == "--help" {
                return Err(ParseErr::Help(leaf_help(
                    "finding artifact",
                    "{list,show} ...",
                    "  list <ref> [--kind all|form|notes|video-review|critic] [--json]\n  show <ref> <path>\n\n  Read finding markdown artifacts scoped to the finding directory.\n",
                )));
            }
            let artifact_sub = sub_rest[0].as_str();
            let artifact_rest = &sub_rest[1..];
            match artifact_sub {
                "list" => {
                    let spec = Spec {
                        values: &["kind"],
                        bools: &["json"],
                        multis: &[],
                    };
                    let parsed = parse_leaf(
                        artifact_rest,
                        spec,
                        leaf_help(
                            "finding artifact list",
                            "<ref> [--kind all|form|notes|video-review|critic] [--json]",
                            "  --kind KIND           artifact kind: all, form, notes, video-review, critic (default: all)\n  --json                print entries as a JSON array of {kind, round, path, bytes}\n",
                        ),
                    )?;
                    check_pos_count(&parsed, 1, Some(1), &["ref"])?;
                    let kind = parsed.get("kind").unwrap_or_else(|| "all".to_string());
                    zb(crate::artifact::cmd_finding_artifact_list(
                        store,
                        &parsed.pos[0],
                        &kind,
                        parsed.flag("json"),
                    ))
                }
                "show" => {
                    let parsed = parse_leaf(
                        artifact_rest,
                        EMPTY_SPEC,
                        leaf_help(
                            "finding artifact show",
                            "<ref> <path>",
                            "  Read one finding markdown artifact verbatim. <path> is finding-relative with forward slashes and must be FORM.md, NOTES.md, or .scratch/**/*.md.\n",
                        ),
                    )?;
                    check_pos_count(&parsed, 2, Some(2), &["ref", "path"])?;
                    zb(crate::artifact::cmd_finding_artifact_show(
                        store,
                        &parsed.pos[0],
                        &parsed.pos[1],
                    ))
                }
                _ => Err(ParseErr::Error(format!(
                    "argument artifact_command: invalid choice: {}",
                    echo_mask(artifact_sub)
                ))),
            }
        }
        ("finding", "git-init") => {
            let parsed = parse_leaf(
                &sub_rest,
                Spec {
                    values: &[],
                    bools: &[],
                    multis: &[],
                },
                leaf_help(
                    &cmd_path,
                    "ref",
                    "git repo tracking FORM.md, NOTES.md and POC.mp4\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_finding(
                store,
                "git-init",
                FindingParams {
                    reference: Some(parsed.pos[0].clone()),
                    ..Default::default()
                },
            ))
        }
        ("finding", "commit") => {
            let spec = Spec {
                values: &["kind", "round", "title", "note"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref --kind KIND [--round N] [--title TITLE] [--note NOTE]",
                    "commit whitelisted finding changes with code-generated title/body provenance\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            let kind = req_opt(&parsed, "kind")?;
            let round: Option<i64> = match parsed.get("round") {
                Some(v) => match v.parse::<i64>() {
                    Ok(n) => Some(n),
                    Err(_) => {
                        return Err(ParseErr::Error(format!(
                            "argument --round: invalid int value: {}",
                            echo_mask(&v)
                        )))
                    }
                },
                None => None,
            };
            zb(cmd_finding_commit(
                store,
                &parsed.pos[0],
                &kind,
                round,
                parsed.get("title"),
                parsed.get("note"),
            ))
        }
        ("finding", "remote") => {
            let spec = Spec {
                values: &["url"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref [--url URL]",
                    "print the zb serve git URL for a finding (git remote add consumes it)\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_finding_remote(store, &parsed.pos[0], parsed.get("url")))
        }
        ("finding", "set") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(&cmd_path, "ref kv [kv ...]", ""),
            )?;
            check_pos_count(&parsed, 2, None, &["ref", "kv"])?;
            let reference = parsed.pos[0].clone();
            let kv = parsed.pos[1..].to_vec();
            zb(cmd_finding(
                store,
                "set",
                FindingParams {
                    reference: Some(reference),
                    kv,
                    ..Default::default()
                },
            ))
        }
        ("finding", "attach") => {
            let spec = Spec {
                values: &[],
                bools: &["own-files", "in-finding"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--own-files] [--in-finding] ref file [file ...]",
                    "link files into attachments/ as relative symlinks\n\
                     --own-files refuses a file that resolves outside the finding directory\n\
                     --in-finding also reads a relative file from the finding directory\n",
                ),
            )?;
            check_pos_count(&parsed, 2, None, &["ref", "file"])?;
            let reference = parsed.pos[0].clone();
            let files = parsed.pos[1..].to_vec();
            zb(cmd_finding(
                store,
                "attach",
                FindingParams {
                    reference: Some(reference),
                    files,
                    own_files: parsed.flag("own-files"),
                    in_finding: parsed.flag("in-finding"),
                    ..Default::default()
                },
            ))
        }
        ("finding", "list") => {
            let spec = Spec {
                values: &["program", "state", "severity", "asset", "sort"],
                bools: &[
                    "json",
                    "with-report-id",
                    "without-report-id",
                    "ready",
                    "with-price",
                ],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--program PROGRAM] [--state STATE] [--severity LEVEL] [--asset TEXT] [--sort ref|severity|state|program] [--ready] [--with-price] [--with-report-id] [--without-report-id] [--json]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            if parsed.flag("with-report-id") && parsed.flag("without-report-id") {
                return Err(ParseErr::Error(
                    "argument --without-report-id: not allowed with argument --with-report-id"
                        .to_string(),
                ));
            }
            zb(cmd_finding(
                store,
                "list",
                FindingParams {
                    program_filter: parsed.get("program"),
                    state_filter: parsed.get("state"),
                    severity_filter: parsed.get("severity"),
                    asset_filter: parsed.get("asset"),
                    sort: parsed.get("sort"),
                    ready: parsed.flag("ready"),
                    with_price: parsed.flag("with-price"),
                    as_json: parsed.flag("json"),
                    with_report_id: parsed.flag("with-report-id"),
                    without_report_id: parsed.flag("without-report-id"),
                    ..Default::default()
                },
            ))
        }
        ("finding", "review") => {
            let spec = Spec {
                values: &["query", "limit"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--query QUERY] [--limit N] [--json]",
                    "  --query QUERY        space-separated tokens matched against id, title, program, state and severity label\n  --limit N            maximum candidates to show (1-20, default 6)\n  --json               print the candidate set as JSON\n\nread-only candidate list for picking a finding to review\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let limit = parse_i64_opt(&parsed, "limit")?;
            zb(cmd_finding_review(
                store,
                parsed.get("query"),
                limit,
                parsed.flag("json"),
            ))
        }
        ("finding", "stats") => {
            let spec = Spec {
                values: &["group-by"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--group-by severity|state|program|program,severity] [--json]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_finding(
                store,
                "stats",
                FindingParams {
                    group_by: parsed.get("group-by"),
                    as_json: parsed.flag("json"),
                    ..Default::default()
                },
            ))
        }
        ("finding", "search") => {
            let spec = Spec {
                values: &["in", "max-hits"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "text [--in meta|reports] [--max-hits N] [--json]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["text"])?;
            let max_hits = parse_i64_opt(&parsed, "max-hits")?;
            zb(cmd_finding(
                store,
                "search",
                FindingParams {
                    search_text: Some(parsed.pos[0].clone()),
                    in_scope: parsed.get("in"),
                    max_hits,
                    as_json: parsed.flag("json"),
                    ..Default::default()
                },
            ))
        }
        ("finding", "migrate") => {
            let parsed = parse_leaf(
                &sub_rest,
                Spec {
                    values: &[],
                    bools: &["dry-run", "apply"],
                    multis: &[],
                },
                leaf_help(
                    &cmd_path,
                    "[--dry-run] [--apply]",
                    "dry-run is the default; --apply writes the plan after backing up the store root\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            if parsed.flag("dry-run") && parsed.flag("apply") {
                return Err(ParseErr::Error(
                    "argument --apply: not allowed with argument --dry-run".to_string(),
                ));
            }
            zb(cmd_finding(
                store,
                "migrate",
                FindingParams {
                    apply: parsed.flag("apply"),
                    ..Default::default()
                },
            ))
        }
        ("finding", "price") => {
            let spec = Spec {
                values: &[],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref [ref ...] [--json]",
                    "  Resolve each finding to its bounty price: scope-row match (exact, wildcard, org),\n  the severity cap and the program payout band. Unknowns stay unresolved with a reason.\n",
                ),
            )?;
            check_pos_count(&parsed, 1, None, &["ref"])?;
            zb(cmd_finding_price(store, &parsed.pos, parsed.flag("json")))
        }
        ("ledger", "add") => {
            let spec = Spec {
                values: &[
                    "target",
                    "verdict",
                    "component",
                    "entry",
                    "sink",
                    "root-cause",
                    "cwe",
                    "impact",
                    "prereqs",
                    "reason",
                    "program",
                    "finding",
                    "hunt",
                    "source",
                    "json",
                ],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "--target TARGET --verdict VERDICT [--json JSON]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let _ = req_opt(&parsed, "target")?;
            let _ = req_opt(&parsed, "verdict")?;
            let mut optional: BTreeMap<String, String> = BTreeMap::new();
            for (field, opt) in [
                ("component", "component"),
                ("entry", "entry"),
                ("sink", "sink"),
                ("root_cause", "root-cause"),
                ("cwe", "cwe"),
                ("impact", "impact"),
                ("prereqs", "prereqs"),
                ("reason", "reason"),
                ("program", "program"),
                ("finding", "finding"),
                ("hunt", "hunt"),
                ("source", "source"),
            ] {
                if let Some(v) = parsed.get(opt) {
                    optional.insert(field.to_string(), v);
                }
            }
            zb(cmd_ledger(
                store,
                "add",
                parsed.get("target"),
                parsed.get("verdict"),
                &optional,
                parsed.get("json"),
                None,
                None,
                false,
                false,
            ))
        }
        ("ledger", "search") => {
            let spec = Spec {
                values: &["field"],
                bools: &["json", "findings"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "text [--field FIELD] [--findings] [--json]", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["text"])?;
            zb(cmd_ledger(
                store,
                "search",
                None,
                None,
                &BTreeMap::new(),
                None,
                Some(parsed.pos[0].clone()),
                parsed.get("field"),
                parsed.flag("findings"),
                parsed.flag("json"),
            ))
        }
        ("policy", "show") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "program", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["program"])?;
            zb(cmd_policy(store, "show", parsed.pos[0].clone(), None))
        }
        ("policy", "fetch") => {
            let spec = Spec {
                values: &["url"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "program [--url URL]", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["program"])?;
            zb(cmd_policy(
                store,
                "fetch",
                parsed.pos[0].clone(),
                parsed.get("url"),
            ))
        }
        ("snapshot", "save") => {
            let spec = Spec {
                values: &[
                    "program", "platform", "kind", "name", "source", "text", "html",
                ],
                bools: &["payload-stdin", "not-stated", "login-wall"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--program REF | --platform ID] --kind KIND --name NAME --source URL [--text TEXT --html HTML | --payload-stdin | --not-stated | --login-wall]",
                    "saves one version of a page snapshot; normal saves require non-empty visible text (HTML alone, title-only and noscript-only pages are refused; whitespace and invisible-only text counts as empty); --payload-stdin reads {text, html} JSON from stdin; --not-stated records that the page was checked and does not state this kind; --login-wall marks the latest saved version as a login wall without changing its content\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let kind = req_opt(&parsed, "kind")?;
            let name = req_opt(&parsed, "name")?;
            let source = req_opt(&parsed, "source")?;
            zb(cmd_snapshot_save(
                store,
                parsed.get("program"),
                parsed.get("platform"),
                kind,
                name,
                source,
                parsed.get("text"),
                parsed.get("html"),
                parsed.flag("payload-stdin"),
                parsed.flag("not-stated"),
                parsed.flag("login-wall"),
            ))
        }
        ("snapshot", "fetch") => {
            let spec = Spec {
                values: &["program", "platform", "kind", "name", "url"],
                bools: &["login"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--program REF | --platform ID] --kind KIND --name NAME [--url URL] [--login]",
                    "fetches a public page over HTTP and saves its visible text and HTML snapshot; a page with no visible text (for example a script-only, title-only or noscript-only page) fails closed; --url may be omitted for a platform route (yeswehack disclosure fetches the public VDP content JSON); --login renders the page in the server's login browser over CDP (allowlisted hosts only, refuses login walls: password input, username-first form or login redirect)\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let kind = req_opt(&parsed, "kind")?;
            let name = req_opt(&parsed, "name")?;
            let url = parsed.get("url");
            zb(cmd_snapshot_fetch(
                store,
                parsed.get("program"),
                parsed.get("platform"),
                kind,
                name,
                url,
                parsed.flag("login"),
            ))
        }
        ("snapshot", "gaps") => {
            let spec = Spec {
                values: &[],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--json]",
                    "lists programs missing required page snapshots or platform rules\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_snapshot_gaps(&store, parsed.flag("json")))
        }
        ("snapshot", "list") => {
            let spec = Spec {
                values: &["program", "platform"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "[--program REF | --platform ID] [--json]", ""),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_snapshot_list(
                store,
                parsed.get("program"),
                parsed.get("platform"),
                parsed.flag("json"),
            ))
        }
        ("snapshot", "show") => {
            let spec = Spec {
                values: &["program", "platform", "kind", "name", "version", "form"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--program REF | --platform ID] --kind KIND --name NAME [--version N] [--form text|html]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let kind = req_opt(&parsed, "kind")?;
            let name = req_opt(&parsed, "name")?;
            zb(cmd_snapshot_show(
                store,
                parsed.get("program"),
                parsed.get("platform"),
                kind,
                name,
                parse_i64_opt(&parsed, "version")?,
                parsed.get("form"),
            ))
        }
        ("gate", "check") => {
            let (rest, asset_from) = extract_asset_from(&sub_rest)?;
            let spec = Spec {
                values: &["asset", "max-age-days"],
                bools: &["json", "live"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "program [--json] [--asset ASSET] [--asset-from finding|hunt <ref>] [--max-age-days N] [--live]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["program"])?;
            let max_age: i64 = match parsed.get("max-age-days") {
                Some(v) => match v.parse::<i64>() {
                    Result::Ok(n) => n,
                    Err(_) => {
                        return Err(ParseErr::Error(format!(
                            "argument --max-age-days: invalid int value: {}",
                            echo_mask(&v)
                        )))
                    }
                },
                None => 30,
            };
            zb(cmd_gate(
                store,
                parsed.pos[0].clone(),
                parsed.flag("json"),
                parsed.get("asset"),
                asset_from,
                max_age,
                parsed.flag("live"),
            ))
        }
        ("check", "finding") => {
            let spec = Spec {
                values: &["read-db"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref",
                    "lint FORM.md for a finding (warnings B1/B2/B5-B9 plus stage drift B12/B13/B14/B18; justified in NOTES.md)\n  --read-db PATH        read records from this database, read-only (zb serve)\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            let read = parsed
                .get("read-db")
                .map(|db| Store::reading(store.root.clone(), db.into()));
            zb(cmd_check_finding(
                read.as_ref().unwrap_or(store),
                parsed.pos[0].clone(),
            ))
        }
        ("compliance", "set") => {
            let spec = Spec {
                values: &[
                    "n",
                    "status",
                    "evidence",
                    "checked-at",
                    "verdict",
                    "version",
                ],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref [--n N --status STATUS --evidence EVIDENCE] [--checked-at DATE] [--verdict VERDICT] [--version N]",
                    "stored compliance statuses: PASS, PASS_NOTE, FLAG, NA\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_compliance_set(
                store,
                ComplianceSetParams {
                    reference: parsed.pos[0].clone(),
                    version: parse_i64_opt(&parsed, "version")?,
                    n: parse_i64_opt(&parsed, "n")?,
                    status: parsed.get("status"),
                    evidence: parsed.get("evidence"),
                    checked_at: parsed.get("checked-at"),
                    verdict: parsed.get("verdict"),
                },
            ))
        }
        ("report", "set") => {
            let spec = Spec {
                values: &[
                    "target",
                    "component",
                    "entry-point",
                    "sink",
                    "root-cause",
                    "cwe",
                    "impact",
                    "prerequisites",
                    "affected-version",
                    "classification",
                    "duplicate-search",
                    "remediation",
                    "negative-controls",
                    "limitations",
                ],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref [--target T --component C --entry-point E --sink S --root-cause R --cwe CWE --impact I --prerequisites P] [--affected-version V] [--classification C] [--duplicate-search D] [--remediation R] [--negative-controls N]",
                    "first report set requires the complete 8-field fingerprint\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_report_set(
                store,
                ReportSetParams {
                    reference: parsed.pos[0].clone(),
                    target: parsed.get("target"),
                    component: parsed.get("component"),
                    entry_point: parsed.get("entry-point"),
                    sink: parsed.get("sink"),
                    root_cause: parsed.get("root-cause"),
                    cwe: parsed.get("cwe"),
                    impact: parsed.get("impact"),
                    prerequisites: parsed.get("prerequisites"),
                    affected_version: parsed.get("affected-version"),
                    classification: parsed.get("classification"),
                    duplicate_search: parsed.get("duplicate-search"),
                    remediation: parsed.get("remediation"),
                    negative_controls: parsed.get("negative-controls"),
                    limitations: parsed.get("limitations"),
                },
            ))
        }
        ("poc", "set") => {
            let spec = Spec {
                values: &[
                    "tier",
                    "verdict",
                    "version-digest",
                    "sections-file",
                    "checklist-file",
                    "sections-json",
                    "checklist-json",
                ],
                bools: &["in-finding"],
                multis: &["evidence", "deviation"],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref --tier TIER --verdict VERDICT --version-digest V (--sections-file F | --sections-json JSON) (--checklist-file F | --checklist-json JSON) [--evidence PATH] [--deviation TEXT] [--in-finding]",
                    "first poc set creates the complete block; sections are a JSON object with the 9 section texts, the checklist a JSON array of 7 items\n\
                     --in-finding reads every file from the finding directory and refuses one outside it\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_poc_set(
                store,
                PocSetParams {
                    reference: parsed.pos[0].clone(),
                    tier: parsed.get("tier"),
                    verdict: parsed.get("verdict"),
                    version_digest: parsed.get("version-digest"),
                    sections_file: parsed.get("sections-file"),
                    checklist_file: parsed.get("checklist-file"),
                    sections_json: parsed.get("sections-json"),
                    checklist_json: parsed.get("checklist-json"),
                    evidence: parsed.all("evidence"),
                    deviations: parsed.all("deviation"),
                    in_finding: parsed.flag("in-finding"),
                },
            ))
        }
        ("poc", "section") => {
            let spec = Spec {
                values: &["section", "text", "file"],
                bools: &["in-finding"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref --section NAME (--text TEXT | --file PATH) [--in-finding]",
                    "--in-finding reads the file from the finding directory and refuses one outside it\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            let section = req_opt(&parsed, "section")?;
            zb(cmd_poc_section(
                store,
                PocSectionParams {
                    reference: parsed.pos[0].clone(),
                    section,
                    text: parsed.get("text"),
                    file: parsed.get("file"),
                    in_finding: parsed.flag("in-finding"),
                },
            ))
        }
        ("poc", "checklist") => {
            let spec = Spec {
                values: &["n", "status", "evidence"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref --n N --status STATUS [--evidence EVIDENCE]",
                    "checklist statuses: pass, NA, fail\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            let n_raw = req_opt(&parsed, "n")?;
            let n: i64 = match n_raw.parse::<i64>() {
                Ok(v) => v,
                Err(_) => {
                    return Err(ParseErr::Error(format!(
                        "argument --n: invalid int value: {}",
                        echo_mask(&n_raw)
                    )))
                }
            };
            let status = req_opt(&parsed, "status")?;
            zb(cmd_poc_checklist(
                store,
                PocChecklistParams {
                    reference: parsed.pos[0].clone(),
                    n,
                    status,
                    evidence: parsed.get("evidence"),
                },
            ))
        }
        ("poc", "verdict") => {
            let spec = Spec {
                values: &["verdict", "tier", "version-digest"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref --verdict VERDICT [--tier TIER] [--version-digest V]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            let verdict = req_opt(&parsed, "verdict")?;
            zb(cmd_poc_verdict(
                store,
                PocVerdictParams {
                    reference: parsed.pos[0].clone(),
                    verdict,
                    tier: parsed.get("tier"),
                    version_digest: parsed.get("version-digest"),
                },
            ))
        }
        ("receipt", "set") => {
            let spec = Spec {
                values: &["guideline-score"],
                bools: &[],
                multis: &["deviation", "flag"],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref [--guideline-score PASSED/TOTAL] [--deviation TEXT] [--flag TEXT]",
                    "snapshots the FORM pin (commit when committed+clean, else sha256)\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_receipt_set(
                store,
                ReceiptSetParams {
                    reference: parsed.pos[0].clone(),
                    guideline_score: parsed.get("guideline-score"),
                    deviations: parsed.all("deviation"),
                    flags: parsed.all("flag"),
                },
            ))
        }
        ("stages", "generate") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(
                    &cmd_path,
                    "ref",
                    "re-render generated stage views and update view_sha256 fields\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_stages_generate(store, parsed.pos[0].clone()))
        }
        ("finding", "video-check") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "ref", "assert the recorded video spec (B20) with ffprobe/ffmpeg; POC.mp4 must link to .scratch/video/final.mp4\n"))?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_finding_video_check(store, parsed.pos[0].clone()))
        }
        ("video", "set") => {
            let spec = Spec {
                values: &["from-file", "script-json", "duration-s", "frame-count"],
                bools: &["in-finding"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref [--from-file FILE|- | --script-json JSON] [--duration-s N] [--frame-count N] [--in-finding]",
                    "creates/replaces the video block from JSON (form_pin is captured at write time), or updates receipt duration/frame count on an existing block; FORM commands are validated against FORM.md steps\n\
                     --in-finding reads the file from the finding directory and refuses one outside it\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_video_set(
                store,
                VideoSetParams {
                    reference: parsed.pos[0].clone(),
                    from_file: parsed.get("from-file"),
                    script_json: parsed.get("script-json"),
                    in_finding: parsed.flag("in-finding"),
                    duration_s: parse_i64_opt(&parsed, "duration-s")?,
                    frame_count: parse_i64_opt(&parsed, "frame-count")?,
                },
            ))
        }
        ("video", "record") => {
            let spec = Spec {
                values: &["display", "pre", "post", "timeout", "max", "tail"],
                bools: &["check", "dry-run", "keep"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--check|--dry-run] [--display :N] [--pre S] [--post S] [--timeout S] [--max S] [--tail S] [--keep] <plan.txt> [<out-dir>]",
                    "drive an isolated X display from a generated video-commands plan: --check parses and prints panes, coverage and steps and fails on a typed line wider than its pane; --dry-run runs every step without recording and saves still-start.png and still-end.png; the default records raw.mp4, trims it to final.mp4, verifies it and only then deletes raw.mp4, writing capture.log and one takes.log line; a failed run step, or a run-fail step that exits 0, stops the take\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(2), &["plan.txt"])?;
            if parsed.flag("check") && parsed.flag("dry-run") {
                return Err(ParseErr::Error(
                    "--check and --dry-run are mutually exclusive".to_string(),
                ));
            }
            zb(crate::video::cmd_video_record(crate::video::RecordParams {
                plan: parsed.pos[0].clone(),
                out_dir: parsed.pos.get(1).cloned(),
                check: parsed.flag("check"),
                dry_run: parsed.flag("dry-run"),
                display: parsed.get("display"),
                pre: parsed.get("pre"),
                post: parsed.get("post"),
                timeout: parsed.get("timeout"),
                max: parsed.get("max"),
                tail: parsed.get("tail"),
                keep: parsed.flag("keep"),
            }))
        }
        ("video", "frames") => {
            let spec = Spec {
                values: &["sheet"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "<video> <out-dir> [--sheet N] [<seconds>...]",
                    "write f_<seconds>.png for each timestamp and sheet.png with N frames spaced evenly over the video (default 6, 0 for none); sheet.txt lists each tile's time\n",
                ),
            )?;
            check_pos_count(&parsed, 2, None, &["video", "out-dir"])?;
            zb(crate::video::cmd_video_frames(crate::video::FramesParams {
                video: parsed.pos[0].clone(),
                out_dir: parsed.pos[1].clone(),
                sheet: parsed.get("sheet"),
                timestamps: parsed.pos[2..].to_vec(),
            }))
        }
        ("video", "scan") => {
            let spec = Spec {
                values: &["patterns", "every", "scale"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "<video> <out-dir> [--patterns <file>] [--every S] [--scale F]",
                    "check the file name, container and stream metadata and the OCR text of one frame every S seconds (default 2) against forbidden patterns: built-ins (home paths, session IDs, tailnet and LAN addresses, hostname, user name) plus one extended regex per line of <file>; OCR frames are upscaled F times (default 2, 1 = native resolution); writes ocr/<n>.png, ocr/<n>.txt and hits.txt; resumable (finished frames are kept) and locked per out-dir; exit 0 clean, 1 hits, 2 OCR skipped (tesseract missing), 3 error\n",
                ),
            )?;
            check_pos_count(&parsed, 2, Some(2), &["video", "out-dir"])?;
            zb(crate::video::cmd_video_scan(crate::video::ScanParams {
                video: parsed.pos[0].clone(),
                out_dir: parsed.pos[1].clone(),
                patterns: parsed.get("patterns"),
                every: parsed.get("every"),
                scale: parsed.get("scale"),
            }))
        }
        ("video", "fillcheck") => {
            let spec = Spec {
                values: &["samples", "color", "tolerance"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "<video-or-image> <out-dir> [--samples N] [--color RRGGBB] [--tolerance T]",
                    "sample N frames (default 5) and fail when any full-height column or full-width row, or any 4 px edge strip, is mostly the root colour (default 000000, per-channel tolerance 6): the root window is painted pure black and the panes are not, so an uncovered area shows as a black strip; writes fill_<n>.png and fillcheck.txt; exit 0 pass, 1 fail, 2 error\n",
                ),
            )?;
            check_pos_count(&parsed, 2, Some(2), &["video-or-image", "out-dir"])?;
            zb(crate::video::cmd_video_fillcheck(
                crate::video::FillcheckParams {
                    input: parsed.pos[0].clone(),
                    out_dir: parsed.pos[1].clone(),
                    samples: parsed.get("samples"),
                    color: parsed.get("color"),
                    tolerance: parsed.get("tolerance"),
                },
            ))
        }
        ("finding", "notify-check") => {
            let spec = Spec {
                values: &["round"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "ref [--round N]",
                    &format!(
                        "read-only notify eligibility gate (state verified, PoC PASS, latest video-review PASS, no prior notify for the round); sequence: check -> send via plugin -> use the MCP tool {} after a successful send\n",
                        server_guard::tool_for(&["finding", "notify-record"])
                    ),
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_finding_notify_check(
                store,
                parsed.pos[0].clone(),
                parse_i64_opt(&parsed, "round")?,
            ))
        }
        ("finding", "notify-record") => {
            let spec = Spec {
                values: &["round"],
                bools: &["sent"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "ref [--round N] [--sent]", "re-run the notify eligibility gate and append one dedup notify event on pass; --sent records a notification that was already sent (skips the gate, a duplicate round still refuses)\n"),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["ref"])?;
            zb(cmd_finding_notify_record(
                store,
                parsed.pos[0].clone(),
                parse_i64_opt(&parsed, "round")?,
                parsed.flag("sent"),
            ))
        }
        ("import", "policies") => {
            let spec = Spec {
                values: &["platform"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "dir [--platform PLATFORM]", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["dir"])?;
            zb(cmd_import_policies(
                store,
                parsed.pos[0].clone(),
                parsed
                    .get("platform")
                    .unwrap_or_else(|| "hackerone".to_string()),
            ))
        }
        ("import", "records") => {
            let spec = Spec {
                values: &["src-root"],
                bools: &["dry-run", "update", "force", "json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "file [--dry-run] [--update] [--force] [--src-root PATH] [--json]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["file"])?;
            zb(cmd_import_records(
                store,
                parsed.pos[0].clone(),
                parsed.flag("dry-run"),
                parsed.flag("update"),
                parsed.flag("force"),
                parsed.get("src-root"),
                parsed.flag("json"),
            ))
        }
        ("gc", "plan") => {
            let spec = Spec {
                values: &["retention-days", "min-bytes", "finding", "hunt"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "[--min-bytes N] [--retention-days N] [--finding REF] [--hunt REF] [--json]", "  --min-bytes N         dedup counting floor in bytes (default 5000000)\n  --retention-days N    override gc.retention_days for this run\n  --finding REF         scope sweep candidates to one finding\n  --hunt REF            scope sweep candidates to one hunt\n  --json                print the plan as JSON\n"),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let min_bytes = parse_i64_opt(&parsed, "min-bytes")?;
            let min_bytes = match min_bytes {
                Some(n) if n >= 0 => Some(n as u64),
                Some(_) => {
                    return Err(ParseErr::Error(
                        "argument --min-bytes: must be a non-negative integer".to_string(),
                    ))
                }
                None => None,
            };
            zb(cmd_gc_plan(
                store,
                min_bytes,
                parse_i64_opt(&parsed, "retention-days")?,
                parsed.get("finding"),
                parsed.get("hunt"),
                parsed.flag("json"),
            ))
        }
        ("gc", "dedup") => {
            let spec = Spec {
                values: &["min-bytes"],
                bools: &["json", "dry-run"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "[--min-bytes N] [--dry-run] [--json]", "  --min-bytes N         dedup floor in bytes (default 5000000)\n  --dry-run             report groups without hardlinking\n  --json                print the dedup report as JSON\n"),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let min_bytes = parse_i64_opt(&parsed, "min-bytes")?;
            let min_bytes = match min_bytes {
                Some(n) if n >= 0 => Some(n as u64),
                Some(_) => {
                    return Err(ParseErr::Error(
                        "argument --min-bytes: must be a non-negative integer".to_string(),
                    ))
                }
                None => None,
            };
            zb(cmd_gc_dedup(
                store,
                min_bytes,
                parsed.flag("dry-run"),
                parsed.flag("json"),
            ))
        }
        ("gc", "sweep") => {
            let spec = Spec {
                values: &["retention-days", "finding", "hunt"],
                bools: &["json", "approved-only", "dry-run"],
                multis: &["category"],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "[--category NAME] [--approved-only] [--dry-run] [--retention-days N] [--finding REF] [--hunt REF] [--json]", "  --category NAME       sweep category (repeatable or comma-list; required unless --approved-only)\n  --approved-only       sweep only gc.sweep_categories from config\n  --dry-run             print paths and bytes, delete nothing\n  --retention-days N    override gc.retention_days for this run\n  --finding REF         scope the sweep to one finding\n  --hunt REF            scope the sweep to one hunt\n  --json                print the sweep report as JSON\n"),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_gc_sweep(
                store,
                parsed.all("category"),
                parsed.flag("approved-only"),
                parsed.flag("dry-run"),
                parse_i64_opt(&parsed, "retention-days")?,
                parsed.get("finding"),
                parsed.get("hunt"),
                parsed.flag("json"),
            ))
        }
        ("gc", "register") => {
            let spec = Spec {
                values: &[
                    "path",
                    "kind",
                    "remote",
                    "head",
                    "owner-hunt",
                    "owner-program",
                    "pin-reason",
                ],
                bools: &["pin", "unpin", "json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "--path REL --kind mirror|worktree --remote URL [--head SHA] [--owner-hunt REF] [--owner-program REF] [--pin] [--unpin] [--pin-reason TEXT] [--json]", "  --path REL            cache-relative clone path (required)\n  --kind KIND           mirror or worktree (required)\n  --remote URL          clone remote URL (required); stored as given, hashed normalized\n  --head SHA            commit at registration/fetch; derived from the clone when omitted\n  --owner-hunt REF      owning hunt ref for a worktree\n  --owner-program REF   owning program ref\n  --pin                 never sweep this entry (preserved on re-register)\n  --unpin               clear an existing pin\n  --pin-reason TEXT     why pinned (requires --pin)\n  --json                print the registry entry as JSON\n"),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_gc_register(
                RegisterOpts {
                    path: req_opt(&parsed, "path")?,
                    kind: req_opt(&parsed, "kind")?,
                    remote: req_opt(&parsed, "remote")?,
                    head: parsed.get("head"),
                    owner_hunt: parsed.get("owner-hunt"),
                    owner_program: parsed.get("owner-program"),
                    pin: parsed.flag("pin"),
                    unpin: parsed.flag("unpin"),
                    pin_reason: parsed.get("pin-reason"),
                },
                parsed.flag("json"),
            ))
        }
        ("gc", "registry") => {
            if sub_rest.is_empty() {
                return Err(ParseErr::Error(
                    "the following arguments are required: subcommand".to_string(),
                ));
            }
            if sub_rest[0] == "-h" || sub_rest[0] == "--help" {
                return Err(ParseErr::Help(leaf_help(
                    "gc registry list",
                    "[--json]",
                    "  --json                print the cache registry as JSON\n",
                )));
            }
            if sub_rest[0] != "list" {
                return Err(ParseErr::Error(format!(
                    "argument registry_command: invalid choice: {}",
                    echo_mask(&sub_rest[0])
                )));
            }
            let spec = Spec {
                values: &[],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest[1..],
                spec,
                leaf_help(
                    "gc registry list",
                    "[--json]",
                    "  --json                print the cache registry as JSON\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_gc_registry_list(parsed.flag("json")))
        }
        ("agent", "status") => {
            let spec = Spec {
                values: &["agent", "machine", "session", "project", "state"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "--agent NAME [--machine M] [--session S] [--project P] [--state busy|idle|paused] [--json]",
                    "  --agent NAME          agent id this presence belongs to (required)\n  --machine M           machine running the agent (default: this host's name when the agent has no stored machine)\n  --session S           harness session id\n  --project P           project the agent works in\n  --state S             busy, idle or paused\n  --json                print the stored record as JSON\n\nOmitted fields keep their stored value; last_seen is stamped now and first_seen kept.\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let agent = req_opt(&parsed, "agent")?;
            zb(cmd_agent_status(
                store,
                agent,
                parsed.get("machine"),
                parsed.get("session"),
                parsed.get("project"),
                parsed.get("state"),
                parsed.flag("json"),
            ))
        }
        ("agent", "events") => {
            let spec = Spec {
                values: &["agent", "cursor", "ack", "limit"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "--agent NAME [--cursor N] [--ack N] [--limit N] [--json]",
                    "  --agent NAME          agent the events are addressed to (required)
  --cursor N            only events with seq > N (default 0)
  --ack N               acknowledge every event up to seq N before polling
  --limit N             page size, 1-1000 (default 100)
  --json                print the full page as JSON

Unacked events are redelivered; acked ones are not. Events are retained for 7 days and an older cursor is an
error.
",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let agent = req_opt(&parsed, "agent")?;
            zb(cmd_agent_events(
                store,
                AgentEventsOpts {
                    agent,
                    cursor: parse_i64_opt(&parsed, "cursor")?,
                    ack: parse_i64_opt(&parsed, "ack")?,
                    limit: parse_i64_opt(&parsed, "limit")?,
                    as_json: parsed.flag("json"),
                },
            ))
        }
        ("evidence", "package") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "finding", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["finding"])?;
            zb(cmd_evidence_package(store, &parsed.pos[0]))
        }
        ("evidence", "check") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "finding", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["finding"])?;
            zb(cmd_evidence_check(store, &parsed.pos[0]))
        }
        ("cvss", "score") => {
            let spec = Spec {
                values: &["vector", "version"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "(VECTOR | --vector VECTOR) [--version VERSION]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(1), &["vector"])?;
            let vector = match parsed.pos.first() {
                Some(_) if parsed.get("vector").is_some() => {
                    return Err(ParseErr::Error(
                        "argument VECTOR: not allowed with argument --vector".to_string(),
                    ));
                }
                Some(vector) => vector.clone(),
                None => req_opt(&parsed, "vector")?,
            };
            zb(cmd_cvss(vector, parsed.get("version")))
        }
        ("config", "show") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_config(store, "show", vec![]))
        }
        ("config", "set") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(&cmd_path, "kv [kv ...]", ""),
            )?;
            check_pos_count(&parsed, 1, None, &["kv"])?;
            zb(cmd_config(store, "set", parsed.pos.clone()))
        }
        ("auth", "login") => {
            let spec = Spec {
                values: &["url", "token-file"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "--url URL [--token-file PATH]",
                    "  --url URL            server origin (http:// or https://), for example http://127.0.0.1:8765\n  --token-file PATH    read the bearer token from a 0600 file instead of stdin\n",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            let url = req_opt(&parsed, "url")?;
            zb(crate::auth::cmd_login(
                &url,
                parsed.get("token-file").as_deref(),
            ))
        }
        ("auth", "status") => {
            let spec = Spec {
                values: &["url"],
                bools: &["json"],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "[--url URL] [--json]", ""),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::auth::cmd_status(
                parsed.get("url").as_deref(),
                parsed.flag("json"),
            ))
        }
        ("auth", "logout") => {
            let spec = Spec {
                values: &["url"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "[--url URL]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::auth::cmd_logout(parsed.get("url").as_deref()))
        }
        ("account", "reset-password") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(
                    &cmd_path,
                    "<name>",
                    "  Read the new password from the terminal prompt or stdin, never from argv; ends every session of that account. Run on the server. For admin it also updates the rollback credential copy.\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["name"])?;
            let name = parsed.pos[0].clone();
            let password = zb(crate::auth::read_password_stdin())?;
            zb(crate::auth::cmd_account_reset_password(
                store, &name, &password,
            ))
        }
        ("auth", "git-credential") => {
            let parsed = parse_leaf(
                &sub_rest,
                EMPTY_SPEC,
                leaf_help(
                    &cmd_path,
                    "get|store|erase",
                    "  git credential helper: read protocol/host on stdin; get prints username and the saved token as password, store and erase are no-ops\n",
                ),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["action"])?;
            zb(crate::auth::cmd_git_credential(&parsed.pos[0]))
        }
        ("workspace", "show") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_workspace(store, "show", None, None))
        }
        ("workspace", "check") => {
            let spec = Spec {
                values: &["repo"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "[--repo PATH]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(cmd_workspace(store, "check", parsed.get("repo"), None))
        }
        ("workspace", "move") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "dir", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["dir"])?;
            zb(cmd_workspace(
                store,
                "move",
                None,
                Some(parsed.pos[0].clone()),
            ))
        }
        ("fleet", "list-machines") => {
            let spec = Spec {
                values: &["limit", "offset"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "[--limit N] [--offset N]", ""),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::fleet::cmd_list_machines(
                store,
                parse_i64_opt(&parsed, "limit")?,
                parse_i64_opt(&parsed, "offset")?,
            ))
        }
        ("fleet", "update-machine") => {
            let spec = Spec {
                values: &["model", "auto-accept", "excluded", "resume"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "<name> [--model JSON] [--auto-accept true|false] [--excluded true|false] [--resume true|false]", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["name"])?;
            zb(crate::fleet::cmd_update_machine(
                store,
                parsed.pos[0].clone(),
                parsed.get("model"),
                parsed.get("auto-accept"),
                parsed.get("excluded"),
                parsed.get("resume"),
            ))
        }
        ("fleet", "get-budgets") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::fleet::cmd_get_budgets(store))
        }
        ("fleet", "set-budgets") => {
            let spec = Spec {
                values: &["budgets"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "--budgets JSON", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::fleet::cmd_set_budgets(
                store,
                req_opt(&parsed, "budgets")?,
            ))
        }
        ("fleet", "list-campaigns") => {
            let spec = Spec {
                values: &["limit", "offset"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "[--limit N] [--offset N]", ""),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::fleet::cmd_list_campaigns(
                store,
                parse_i64_opt(&parsed, "limit")?,
                parse_i64_opt(&parsed, "offset")?,
            ))
        }
        ("fleet", "get-campaign") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "<id>", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            zb(crate::fleet::cmd_get_campaign(store, parsed.pos[0].clone()))
        }
        ("fleet", "create-campaign") => {
            let spec = Spec {
                values: &[
                    "instruction",
                    "coordinator-machine",
                    "permission-timeout-minutes",
                ],
                bools: &[],
                multis: &["programs", "targets"],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "--instruction TEXT [--programs P ...] [--targets T ...] [--coordinator-machine M] [--permission-timeout-minutes N]", ""))?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::fleet::cmd_create_campaign(
                store,
                req_opt(&parsed, "instruction")?,
                parsed.all("programs"),
                parsed.all("targets"),
                parsed.get("coordinator-machine"),
                parse_i64_opt(&parsed, "permission-timeout-minutes")?,
            ))
        }
        ("fleet", "start-campaign") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "<id>", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            zb(crate::fleet::cmd_start_campaign(
                store,
                parsed.pos[0].clone(),
            ))
        }
        ("fleet", "stop-campaign") => {
            let spec = Spec {
                values: &["mode"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(&cmd_path, "<id> [--mode warn|soft|force]", ""),
            )?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            zb(crate::fleet::cmd_stop_campaign(
                store,
                parsed.pos[0].clone(),
                parsed.get("mode"),
            ))
        }
        ("fleet", "resume-campaign") => {
            let parsed = parse_leaf(&sub_rest, EMPTY_SPEC, leaf_help(&cmd_path, "<id>", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            zb(crate::fleet::cmd_resume_campaign(
                store,
                parsed.pos[0].clone(),
            ))
        }
        ("fleet", "list-requests") => {
            let spec = Spec {
                values: &["status", "limit", "offset"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(
                &sub_rest,
                spec,
                leaf_help(
                    &cmd_path,
                    "[--status pending|decided|expired|withdrawn|stale] [--limit N] [--offset N]",
                    "",
                ),
            )?;
            check_pos_count(&parsed, 0, Some(0), &[])?;
            zb(crate::fleet::cmd_list_requests(
                store,
                parsed.get("status"),
                parse_i64_opt(&parsed, "limit")?,
                parse_i64_opt(&parsed, "offset")?,
            ))
        }
        ("fleet", "decide-request") => {
            let spec = Spec {
                values: &["decision", "message", "answers"],
                bools: &[],
                multis: &[],
            };
            let parsed = parse_leaf(&sub_rest, spec, leaf_help(&cmd_path, "<id> --decision approve_once|approve_campaign|refuse|done|answer [--message M] [--answers JSON]", ""))?;
            check_pos_count(&parsed, 1, Some(1), &["id"])?;
            zb(crate::fleet::cmd_decide_request(
                store,
                parsed.pos[0].clone(),
                req_opt(&parsed, "decision")?,
                parsed.get("message"),
                parsed.get("answers"),
            ))
        }
        _ => Err(ParseErr::Error(format!(
            "unrecognized arguments: {}",
            echo_mask(&sub)
        ))),
    }
}

pub fn run() -> i32 {
    server_guard::take_internal_marker();
    stages::set_form_hooks(check::form_scan_outcome, check::form_step_commands);
    store::set_event_dispatch_hook(hooks::dispatch_hooks);
    install_broken_pipe_hook();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    real_main(&argv)
}

/// Resolves serve bind/port/token-file from argv overrides or the
/// store config, exactly as the old in-server resolution did.
fn resolve_serve_config(
    store: &store::Store,
    bind: Option<String>,
    port: Option<i64>,
    token_file: Option<String>,
    admin_token_file: Option<String>,
) -> Res<zb_server::serve::ServeConfig> {
    let config = load_config(store)?;
    let server = config.get("server");
    let bind_text = match bind {
        Some(bind) => bind,
        None => server
            .and_then(|s| s.get("bind"))
            .and_then(|v| v.as_str())
            .unwrap_or("127.0.0.1")
            .to_string(),
    };
    let bind_addr: std::net::IpAddr = bind_text.parse().map_err(|_| {
        format!(
            "invalid bind address: {} (expected an IP address such as 127.0.0.1)",
            name_text_str(&bind_text)
        )
    })?;
    let port_value = match port {
        Some(port) => port,
        None => server
            .and_then(|s| s.get("port"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
    };
    if !(0..=65535).contains(&port_value) {
        return zb_err("port must be between 0 and 65535");
    }
    let token_path = match token_file {
        Some(path) => path,
        None => match std::env::var("ZUBUG_SERVE_TOKEN_FILE")
            .ok()
            .filter(|v| !v.trim().is_empty())
        {
            Some(path) => path,
            None => server
                .and_then(|s| s.get("token_file"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| {
                    "zb serve requires a token file: pass --token-file or set server.token_file or ZUBUG_SERVE_TOKEN_FILE"
                        .to_string()
                })?,
        },
    };
    let admin_token_path = match admin_token_file {
        Some(path) => path,
        None => match std::env::var("ZUBUG_ADMIN_TOKEN_FILE")
            .ok()
            .filter(|v| !v.trim().is_empty())
        {
            Some(path) => path,
            None => server
                .and_then(|s| s.get("admin_token_file"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| {
                    "zb serve requires an admin token file: pass --admin-token-file or set server.admin_token_file or ZUBUG_ADMIN_TOKEN_FILE"
                        .to_string()
                })?,
        },
    };
    let trim_path = |value: String| -> Option<String> {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    let webhook_file = server
        .and_then(|s| s.get("webhook_file"))
        .and_then(|v| v.as_str())
        .map(|v| v.to_string())
        .and_then(trim_path)
        .map(|path| expanduser_str(&path))
        .or_else(|| {
            std::env::var("ZUBUG_SERVE_WEBHOOK_FILE")
                .ok()
                .and_then(trim_path)
                .map(|path| expanduser_str(&path))
        })
        .or_else(|| {
            std::env::var("DISCORD_NOTIFY_SECRETS_FILE")
                .ok()
                .and_then(trim_path)
                .map(std::path::PathBuf::from)
        })
        .or_else(|| {
            let default = zb_core::dirs::config_dir()
                .join("secrets")
                .join("discord")
                .join("notify.key");
            default.is_file().then_some(default)
        });
    let public_url = server
        .and_then(|s| s.get("origin"))
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .map(str::to_string);
    Ok(zb_server::serve::ServeConfig {
        bind_addr,
        port: port_value as u16,
        token_path: expanduser_str(&token_path),
        admin_token_path: expanduser_str(&admin_token_path),
        webhook_file,
        public_url,
    })
}

/// Spawns the current zb binary with the tool argv (the executor zb-mcp
/// dispatch calls). Error strings match the messages the inlined spawn
/// used to print.
struct CurrentExeExecutor;

impl zb_mcp::ToolExecutor for CurrentExeExecutor {
    fn run(&self, tool_name: &str, argv: &[String]) -> Result<zb_mcp::ToolOutcome, String> {
        self.run_with_input(tool_name, argv, None)
    }

    fn run_with_input(
        &self,
        tool_name: &str,
        argv: &[String],
        input: Option<&[u8]>,
    ) -> Result<zb_mcp::ToolOutcome, String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("zb mcp: cannot locate current executable: {}", e))?;
        let mut cmd = std::process::Command::new(exe);
        cmd.env(server_guard::INTERNAL_ENV, "1");
        cmd.args(argv)
            .stdin(if input.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("zb mcp: failed to run zb {}: {}", tool_name, e))?;
        if let Some(bytes) = input {
            use std::io::Write;
            if let Some(mut stdin) = child.stdin.take() {
                if let Err(e) = stdin.write_all(bytes) {
                    if e.kind() != std::io::ErrorKind::BrokenPipe {
                        return Err(format!(
                            "zb mcp: failed to send stdin to zb {}: {}",
                            tool_name, e
                        ));
                    }
                }
            }
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("zb mcp: failed to run zb {}: {}", tool_name, e))?;
        Ok(zb_mcp::ToolOutcome {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Rust ignores SIGPIPE, so a reader that closes the pipe (`zb ... | head`)
/// makes std's print macros panic on the EPIPE. Exit with the shell's SIGPIPE
/// status instead of printing that panic. The signal stays ignored, so writes
/// to child stdin and sockets keep seeing EPIPE as a normal error, and spawned
/// children are unaffected because std resets SIGPIPE to SIG_DFL in them.
/// Exiting from the hook skips unwinding, destructors and the stdout flush,
/// and preempts serve's catch_unwind: a broken-pipe print in a serve request
/// handler kills the server instead of returning -32603. That is acceptable
/// because the reader is gone: the OS releases locks and SQLite is crash-safe.
fn install_broken_pipe_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if is_broken_pipe_panic(info) {
            std::process::exit(141);
        }
        default_hook(info);
    }));
}

fn is_broken_pipe_panic(info: &std::panic::PanicHookInfo<'_>) -> bool {
    let Some(message) = info.payload().downcast_ref::<String>() else {
        return false;
    };
    let Some(location) = info.location() else {
        return false;
    };
    is_broken_pipe_message(message, location.file())
}

/// The rendered message alone is not enough: a caller panic with the same
/// text must keep its normal panic report, so the location must be std's
/// print path.
fn is_broken_pipe_message(message: &str, file: &str) -> bool {
    if !file
        .replace('\\', "/")
        .ends_with("library/std/src/io/stdio.rs")
    {
        return false;
    }
    let Some(stream) = message.strip_prefix("failed printing to ") else {
        return false;
    };
    stream.starts_with("stdout: Broken pipe") || stream.starts_with("stderr: Broken pipe")
}

fn real_main(argv: &[String]) -> i32 {
    match run_inner(argv) {
        Result::Ok(code) => code,
        Err(ParseErr::Help(text)) => {
            println!("{}", text.trim_end_matches('\n'));
            0
        }
        Err(ParseErr::Error(msg)) => {
            if let Some(rest) = msg.strip_prefix("__ZBERR__\u{1}") {
                eprintln!("zb: {}", redact(rest));
                1
            } else {
                eprintln!("usage: zb [-h] {{command}} ...\nzb: error: {}", msg);
                2
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;

    use zb_core::store::Store;

    use super::is_broken_pipe_message;
    use super::resolve_serve_config;

    static ENV_LOCK: Mutex<()> = Mutex::new(());
    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/zb-tests/cli-serve-config")
                .join(format!(
                    "{}-{}",
                    std::process::id(),
                    TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
                ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            TempRoot(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct EnvVars {
        saved: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvVars {
        fn new(keys: &[&'static str]) -> Self {
            EnvVars {
                saved: keys
                    .iter()
                    .map(|key| (*key, std::env::var_os(key)))
                    .collect(),
            }
        }

        fn set(&self, key: &str, value: Option<&str>) {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }

    impl Drop for EnvVars {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    #[test]
    fn serve_webhook_file_trims_sources_and_matches_the_plugins_tilde_rule() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let tmp = TempRoot::new();
        let home = tmp.0.join("home");
        let config_dir = tmp.0.join("config");
        std::fs::create_dir_all(&home).unwrap();
        let _env = EnvVars::new(&[
            "HOME",
            "XDG_CONFIG_HOME",
            "ZUBUG_CONFIG_DIR",
            "ZUBUG_SERVE_WEBHOOK_FILE",
            "DISCORD_NOTIFY_SECRETS_FILE",
        ]);
        _env.set("HOME", Some(&home.display().to_string()));
        _env.set("XDG_CONFIG_HOME", Some(&config_dir.display().to_string()));
        _env.set("ZUBUG_CONFIG_DIR", None);
        _env.set("ZUBUG_SERVE_WEBHOOK_FILE", None);
        _env.set("DISCORD_NOTIFY_SECRETS_FILE", None);
        let root = tmp.0.join("store");
        std::fs::create_dir_all(&root).unwrap();
        let store = Store::new(root.clone());

        let resolve = || {
            resolve_serve_config(
                &store,
                Some("127.0.0.1".to_string()),
                Some(0),
                Some("serve-token".to_string()),
                Some("admin-token".to_string()),
            )
            .unwrap()
        };

        std::fs::write(
            root.join("config.json"),
            r#"{"server":{"webhook_file":"  ~/from-config  "}}"#,
        )
        .unwrap();
        assert_eq!(resolve().webhook_file, Some(home.join("from-config")));

        std::fs::write(
            root.join("config.json"),
            r#"{"server":{"webhook_file":"   "}}"#,
        )
        .unwrap();
        _env.set("ZUBUG_SERVE_WEBHOOK_FILE", Some("  ~/from-zubug  "));
        assert_eq!(resolve().webhook_file, Some(home.join("from-zubug")));

        std::fs::write(root.join("config.json"), "{}").unwrap();
        _env.set("ZUBUG_SERVE_WEBHOOK_FILE", None);
        _env.set("DISCORD_NOTIFY_SECRETS_FILE", Some("  ~/from-discord  "));
        assert_eq!(
            resolve().webhook_file,
            Some(PathBuf::from("~/from-discord")),
            "DISCORD_NOTIFY_SECRETS_FILE is trimmed but not tilde-expanded, like discord-notify"
        );

        _env.set("DISCORD_NOTIFY_SECRETS_FILE", Some("   "));
        let default = config_dir
            .join("zubug")
            .join("secrets")
            .join("discord")
            .join("notify.key");
        std::fs::create_dir_all(default.parent().unwrap()).unwrap();
        std::fs::write(
            &default,
            "https://example.invalid/hook
",
        )
        .unwrap();
        assert_eq!(resolve().webhook_file, Some(default));
    }

    #[test]
    fn broken_pipe_message_is_recognized_only_from_std_print_path() {
        let message = "failed printing to stdout: Broken pipe (os error 32)";
        assert!(is_broken_pipe_message(
            message,
            "/rustc/abc/library/std/src/io/stdio.rs"
        ));
        assert!(!is_broken_pipe_message(message, "crates/cli/src/lib.rs"));
    }

    #[test]
    fn std_print_path_panics_other_than_broken_pipe_keep_their_report() {
        let file = "library/std/src/io/stdio.rs";
        assert!(is_broken_pipe_message(
            "failed printing to stderr: Broken pipe (os error 32)",
            file
        ));
        assert!(!is_broken_pipe_message("some other panic", file));
        assert!(!is_broken_pipe_message(
            "failed printing to stdout: Bad file descriptor (os error 9)",
            file
        ));
    }
}
