//! A workspace whose zb MCP entry reaches a server keeps its records there, so
//! record commands are refused instead of using the local store. `--root` is
//! the way to target a local store on purpose.

use crate::mcp_connect::workspace_server;
use crate::mcp_connect::WorkspaceServer;
use crate::mcp_connect::REGISTERED_TOOLSETS;
use crate::store::Store;
use crate::util::*;
use crate::CLI_LEAVES;

/// The top-level commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    Init,
    Path,
    Platform,
    Vendor,
    Program,
    Hunt,
    Finding,
    Report,
    Compliance,
    Poc,
    Video,
    Receipt,
    Stages,
    Ledger,
    Policy,
    Gate,
    Evidence,
    Check,
    Import,
    Doctor,
    Schema,
    Config,
    Status,
    Workspace,
    Cvss,
    Wiki,
    Mcp,
    Serve,
    Auth,
    Agent,
    Lane,
    Gc,
    Watch,
    File,
}

/// What a command does with the records of the local store.
#[derive(Debug, PartialEq, Eq)]
enum Access {
    /// Nothing, or only moves files: runs in any workspace.
    Allowed,
    /// Reads or writes them; holds the MCP tool that does the same on a server.
    Records(Option<&'static str>),
    /// Works on a local record folder; holds what does that with a server.
    Replaced(&'static str),
}

impl Verb {
    const ALL: [Verb; 34] = [
        Verb::Init,
        Verb::Path,
        Verb::Platform,
        Verb::Vendor,
        Verb::Program,
        Verb::Hunt,
        Verb::Finding,
        Verb::Report,
        Verb::Compliance,
        Verb::Poc,
        Verb::Video,
        Verb::Receipt,
        Verb::Stages,
        Verb::Ledger,
        Verb::Policy,
        Verb::Gate,
        Verb::Evidence,
        Verb::Check,
        Verb::Import,
        Verb::Doctor,
        Verb::Schema,
        Verb::Config,
        Verb::Status,
        Verb::Workspace,
        Verb::Cvss,
        Verb::Wiki,
        Verb::Mcp,
        Verb::Serve,
        Verb::Auth,
        Verb::Agent,
        Verb::Lane,
        Verb::Gc,
        Verb::Watch,
        Verb::File,
    ];

    fn name(self) -> &'static str {
        match self {
            Verb::Init => "init",
            Verb::Path => "path",
            Verb::Platform => "platform",
            Verb::Vendor => "vendor",
            Verb::Program => "program",
            Verb::Hunt => "hunt",
            Verb::Finding => "finding",
            Verb::Report => "report",
            Verb::Compliance => "compliance",
            Verb::Poc => "poc",
            Verb::Video => "video",
            Verb::Receipt => "receipt",
            Verb::Stages => "stages",
            Verb::Ledger => "ledger",
            Verb::Policy => "policy",
            Verb::Gate => "gate",
            Verb::Evidence => "evidence",
            Verb::Check => "check",
            Verb::Import => "import",
            Verb::Doctor => "doctor",
            Verb::Schema => "schema",
            Verb::Config => "config",
            Verb::Status => "status",
            Verb::Workspace => "workspace",
            Verb::Cvss => "cvss",
            Verb::Wiki => "wiki",
            Verb::Mcp => "mcp",
            Verb::Serve => "serve",
            Verb::Auth => "auth",
            Verb::Agent => "agent",
            Verb::Lane => "lane",
            Verb::Gc => "gc",
            Verb::Watch => "watch",
            Verb::File => "file",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Verb> {
        Verb::ALL.into_iter().find(|verb| verb.name() == name)
    }

    /// `sub` and `third` are the words after the command, empty when absent. A
    /// subcommand not named here gets its group's answer, which is the refusing
    /// one wherever a group has both.
    fn access(self, sub: &str, third: &str) -> Access {
        use Access::Allowed;
        use Access::Records;
        use Access::Replaced;
        match self {
            Verb::Init
            | Verb::Workspace
            | Verb::Mcp
            | Verb::Serve
            | Verb::Auth
            | Verb::Gc
            | Verb::Schema
            | Verb::Config
            | Verb::Cvss
            | Verb::File => Allowed,
            Verb::Video => match sub {
                "record" | "frames" | "scan" | "fillcheck" => Allowed,
                "set" => Records(Some("set_video")),
                _ => Records(None),
            },
            Verb::Wiki => match (sub, third) {
                ("note", "add") => Records(Some("add_wiki_note")),
                ("note", "list" | "show") => Records(Some("read_wiki")),
                ("note", "remove") => Records(Some("delete_wiki_note")),
                ("note", _) => Records(None),
                _ => Allowed,
            },
            Verb::Finding => Records(match sub {
                "sync-setup" | "remote" => return Replaced("zb file pull and zb file push"),
                "git-init" | "commit" => Some("commit_finding"),
                "new" => Some("create_finding"),
                "show" | "price" => Some("get_record"),
                "artifact" => Some("read_artifact"),
                "set" => Some("update_finding"),
                "attach" => Some("attach_file"),
                "list" => Some("list_findings"),
                "review" => Some("review_findings"),
                "stats" => Some("get_finding_stats"),
                "search" => Some("search_records"),
                "video-check" | "notify-check" => Some("check_finding"),
                "notify-record" => Some("record_notify"),
                _ => None,
            }),
            Verb::Platform => Records(match sub {
                "add" => Some("add_platform"),
                "show" => Some("get_record"),
                "list" => Some("list_records"),
                _ => None,
            }),
            Verb::Vendor => Records(match sub {
                "add" => Some("add_vendor"),
                "set" => Some("update_vendor"),
                "show" => Some("get_record"),
                "list" => Some("list_records"),
                _ => None,
            }),
            Verb::Program => Records(match sub {
                "add" => Some("add_program"),
                "set" => Some("update_program"),
                "show" => Some("get_record"),
                "list" => Some("list_records"),
                "repo-check" => Some("check_repo"),
                _ => None,
            }),
            Verb::Hunt => Records(match sub {
                "add" => Some("add_hunt"),
                "set" | "link" => Some("update_hunt"),
                "show" => Some("get_record"),
                "list" => Some("list_records"),
                _ => None,
            }),
            Verb::Ledger => Records(match sub {
                "add" => Some("add_ledger_entry"),
                "search" => Some("search_records"),
                _ => None,
            }),
            Verb::Policy => Records(match sub {
                "show" => Some("get_record"),
                "fetch" => Some("fetch_policy"),
                _ => None,
            }),
            Verb::Evidence => Records(match sub {
                "package" => Some("package_evidence"),
                "check" => Some("check_finding"),
                _ => None,
            }),
            Verb::Lane => Records(match sub {
                "open" => Some("open_lane"),
                "list" | "show" => Some("list_lanes"),
                "load" | "stats" => Some("get_lane_stats"),
                "claim" => Some("claim_lane"),
                "heartbeat" => Some("heartbeat_lane"),
                "release" => Some("release_lane"),
                "materialize" | "submit" => Some("copy_lane_files"),
                _ => None,
            }),
            Verb::Path => Records(Some("get_path")),
            Verb::Report => Records(Some("set_report")),
            Verb::Compliance => Records(Some("set_compliance")),
            Verb::Poc => Records(Some("set_poc")),
            Verb::Receipt => Records(Some("set_receipt")),
            Verb::Stages => Records(Some("render_stages")),
            Verb::Gate => Records(Some("run_gate")),
            Verb::Check => Records(Some("check_finding")),
            Verb::Doctor => Records(Some("run_doctor")),
            Verb::Status => Records(Some("get_status")),
            Verb::Import | Verb::Agent | Verb::Watch => Records(None),
        }
    }
}

/// `-h` or `--help` that no option can take as its value, so the command only
/// prints usage.
fn asks_for_help(args: &[String]) -> bool {
    let mut previous = "";
    for arg in args.iter().take_while(|arg| *arg != "--") {
        if matches!(arg.as_str(), "-h" | "--help") && !previous.starts_with("--") {
            return true;
        }
        previous = arg;
    }
    false
}

/// The server of the workspace this command belongs to: the one the current
/// directory is in, or the one the store names (so that a command run from the
/// cache folder counts too).
pub(crate) fn server_of(store: &Store) -> Res<Option<WorkspaceServer>> {
    if let Some(workspace) = crate::dirs::enclosing_workspace() {
        if let Some(server) = workspace_server(&workspace)? {
            return Ok(Some(server));
        }
    }
    let config = crate::misc::load_config(store)?;
    match get_str(&config, "workspace").filter(|path| !path.is_empty()) {
        Some(path) => workspace_server(&expanduser_str(&path)),
        None => Ok(None),
    }
}

/// Refuse a record command in a server workspace. `words` is the command line
/// without `--root`, which the caller has found absent.
pub(crate) fn check(store: &Store, verb: Verb, words: &[String]) -> Res<()> {
    // Anything that is not a known command is left to the parser to reject.
    let Some(leaf) = CLI_LEAVES.iter().find(|leaf| {
        words.len() >= leaf.len() && leaf.iter().zip(words).all(|(name, word)| name == word)
    }) else {
        return Ok(());
    };
    let word = |i: usize| leaf.get(i).copied().unwrap_or("");
    let access = verb.access(word(1), word(2));
    if access == Access::Allowed {
        return Ok(());
    }
    if asks_for_help(words) {
        return Ok(());
    }
    let server = server_of(store).map_err(|e| {
        format!("cannot tell whether this workspace uses a server: {e}\nRepair the file, or pass --root DIR to target a local store on purpose.")
    })?;
    let Some(server) = server else {
        return Ok(());
    };
    let advice = match access {
        Access::Records(Some(tool)) if is_registered(tool) => format!("Use the MCP tool {tool}."),
        Access::Records(Some(tool)) => format!("Use the MCP tool {tool} (admin toolset)."),
        Access::Replaced(commands) => format!("Use {commands}."),
        _ => "No MCP tool does this: run it on the server.".to_string(),
    };
    zb_err(format!(
        "this workspace uses the server at {server}; \"{}\" would use the local store.\n{advice} --root DIR targets a local store on purpose.",
        leaf.join(" ")
    ))
}

/// Whether `zb mcp connect` offers the tool.
fn is_registered(tool: &str) -> bool {
    zb_mcp::Scope::new(Some(REGISTERED_TOOLSETS), false).is_ok_and(|scope| scope.has(tool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbs_are_exactly_the_top_level_commands() {
        let mut verbs: Vec<&str> = Verb::ALL.into_iter().map(Verb::name).collect();
        verbs.sort_unstable();
        let mut commands: Vec<&str> = CLI_LEAVES.iter().map(|leaf| leaf[0]).collect();
        commands.sort_unstable();
        commands.dedup();
        assert_eq!(verbs, commands);
    }

    #[test]
    fn every_advised_tool_exists() {
        let all = zb_mcp::Scope::new(Some("all"), false).unwrap();
        let unknown: Vec<&str> = CLI_LEAVES
            .iter()
            .filter_map(|leaf| {
                let verb = Verb::parse(leaf[0])?;
                match verb.access(
                    leaf.get(1).copied().unwrap_or(""),
                    leaf.get(2).copied().unwrap_or(""),
                ) {
                    Access::Records(Some(tool)) => Some(tool),
                    _ => None,
                }
            })
            .filter(|tool| !all.has(tool))
            .collect();
        assert_eq!(unknown, Vec::<&str>::new());
    }
}
