//! Record commands are refused everywhere, with or without `--root`, and name
//! the MCP tool instead. A workspace whose zb MCP entry reaches a server also
//! refuses `finding remote`; `--root` only affects that command.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use crate::mcp_connect::workspace_server;
use crate::mcp_connect::WorkspaceServer;
use crate::mcp_connect::REGISTERED_TOOLSETS;
use crate::store::Store;
use crate::util::*;
use crate::CLI_LEAVES;

/// Set on the child process an MCP tool call spawns. It is consumed and
/// removed at startup so it never reaches other children of `zb serve` or
/// `zb mcp`.
pub(crate) const INTERNAL_ENV: &str = "ZB_MCP_INTERNAL";
static INTERNAL: AtomicBool = AtomicBool::new(false);

pub(crate) fn take_internal_marker() {
    if std::env::var(INTERNAL_ENV).ok().as_deref() == Some("1") {
        INTERNAL.store(true, Ordering::SeqCst);
    }
    std::env::remove_var(INTERNAL_ENV);
}

fn is_internal() -> bool {
    INTERNAL.load(Ordering::SeqCst)
}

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
    Snapshot,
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
    Account,
    Agent,
    Gc,
    File,
    Fleet,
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
    const ALL: [Verb; 35] = [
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
        Verb::Snapshot,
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
        Verb::Account,
        Verb::Agent,
        Verb::Gc,
        Verb::File,
        Verb::Fleet,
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
            Verb::Snapshot => "snapshot",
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
            Verb::Account => "account",
            Verb::Agent => "agent",
            Verb::Gc => "gc",
            Verb::File => "file",
            Verb::Fleet => "fleet",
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
            | Verb::Account
            | Verb::Gc
            | Verb::Schema
            | Verb::Config
            | Verb::Cvss
            | Verb::File
            | Verb::Import
            | Verb::Doctor => Allowed,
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
            Verb::Finding => match sub {
                "remote" => Replaced("zb file pull and zb file push"),
                "migrate" => Allowed,
                _ => Records(match sub {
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
            },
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
            Verb::Snapshot => Records(match sub {
                "save" => Some("save_snapshot"),
                "fetch" => Some("fetch_snapshot"),
                "list" => Some("list_snapshots"),
                "show" => Some("read_snapshot"),
                "gaps" => Some("list_records"),
                _ => None,
            }),
            Verb::Evidence => Records(match sub {
                "package" => Some("package_evidence"),
                "check" => Some("check_finding"),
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
            Verb::Status => Records(Some("get_status")),
            Verb::Agent => Records(match sub {
                "status" => Some("report_presence"),
                "events" => Some("poll_events"),
                _ => None,
            }),
            Verb::Fleet => Records(match sub {
                "list-machines" => Some("list_machines"),
                "update-machine" => Some("update_machine"),
                "get-budgets" => Some("get_budgets"),
                "set-budgets" => Some("set_budgets"),
                "list-campaigns" => Some("list_campaigns"),
                "get-campaign" => Some("get_campaign"),
                "create-campaign" => Some("create_campaign"),
                "start-campaign" => Some("start_campaign"),
                "stop-campaign" => Some("stop_campaign"),
                "resume-campaign" => Some("resume_campaign"),
                "list-requests" => Some("list_requests"),
                "decide-request" => Some("decide_request"),
                _ => None,
            }),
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

/// Whether a leaf reads or writes records, so it is hidden from help and
/// refused unless an MCP tool call is running it.
pub(crate) fn is_record_leaf(leaf: &[&str]) -> bool {
    let Some(verb) = Verb::parse(leaf[0]) else {
        return false;
    };
    matches!(
        verb.access(
            leaf.get(1).copied().unwrap_or(""),
            leaf.get(2).copied().unwrap_or("")
        ),
        Access::Records(_)
    )
}

fn leading_words(words: &[String]) -> Vec<&str> {
    words
        .iter()
        .take_while(|word| !word.starts_with('-'))
        .map(|word| word.as_str())
        .collect()
}

fn matching_leaf<'a>(leading: &[&str]) -> Option<&'a [&'a str]> {
    CLI_LEAVES.iter().copied().find(|leaf| {
        leading.len() >= leaf.len() && leaf.iter().zip(leading).all(|(name, word)| *name == *word)
    })
}

fn group_prefix(leading: &[&str]) -> Option<Vec<&'static str>> {
    let mut best: Option<Vec<&'static str>> = None;
    for len in 1..=leading.len() {
        let prefix = &leading[..len];
        let found = CLI_LEAVES.iter().find(|leaf| {
            leaf.len() > len && leaf.iter().zip(prefix).all(|(name, word)| *name == *word)
        });
        if let Some(leaf) = found {
            best = Some(leaf[..len].to_vec());
        }
    }
    best
}

fn group_is_record_only(prefix: &[&str]) -> bool {
    let mut any = false;
    for leaf in CLI_LEAVES {
        if leaf.len() > prefix.len() && leaf.iter().zip(prefix).all(|(name, word)| *name == *word) {
            any = true;
            if !is_record_leaf(leaf) {
                return false;
            }
        }
    }
    any
}

fn group_tools(prefix: &[&str]) -> Vec<&'static str> {
    let mut tools = vec![];
    for leaf in CLI_LEAVES {
        if leaf.len() > prefix.len() && leaf.iter().zip(prefix).all(|(name, word)| *name == *word) {
            if let Some(verb) = Verb::parse(leaf[0]) {
                if let Access::Records(Some(tool)) = verb.access(
                    leaf.get(1).copied().unwrap_or(""),
                    leaf.get(2).copied().unwrap_or(""),
                ) {
                    if !tools.contains(&tool) {
                        tools.push(tool);
                    }
                }
            }
        }
    }
    tools
}

/// The MCP tool that replaces a CLI leaf, for messages that point a reader at it.
pub(crate) fn tool_for(leaf: &[&str]) -> &'static str {
    let verb = Verb::parse(leaf[0]).expect("known CLI verb");
    match verb.access(
        leaf.get(1).copied().unwrap_or(""),
        leaf.get(2).copied().unwrap_or(""),
    ) {
        Access::Records(Some(tool)) => tool,
        _ => panic!("{} has no MCP tool", leaf.join(" ")),
    }
}

fn is_fleet(tool: &str) -> bool {
    zb_mcp::Scope::fleet().has(tool)
}

fn tool_advice(tool: &str) -> String {
    if is_registered(tool) {
        format!("Use the MCP tool {tool}.")
    } else if is_fleet(tool) {
        format!("Use the MCP tool {tool} on the admin endpoint (/admin/mcp).")
    } else {
        format!("Use the MCP tool {tool} (admin toolset).")
    }
}

fn tools_advice(tools: &[&str]) -> String {
    let listed: Vec<String> = tools
        .iter()
        .map(|tool| {
            if is_registered(tool) {
                tool.to_string()
            } else if is_fleet(tool) {
                format!("{tool} (admin endpoint /admin/mcp)")
            } else {
                format!("{tool} (admin toolset)")
            }
        })
        .collect();
    if listed.len() == 1 {
        format!("Use the MCP tool {}.", listed[0])
    } else {
        format!("Use the MCP tools {}.", listed.join(", "))
    }
}

fn record_refusal(leaf: &[&str], access: &Access) -> String {
    let advice = match access {
        Access::Records(Some(tool)) => tool_advice(tool),
        Access::Records(None) => "No MCP tool does this.".to_string(),
        _ => unreachable!(),
    };
    format!("\"{}\" is an internal command; {advice}", leaf.join(" "))
}

fn group_refusal(prefix: &[&str]) -> String {
    let tools = group_tools(prefix);
    let advice = if tools.is_empty() {
        "No MCP tool does this.".to_string()
    } else {
        tools_advice(&tools)
    };
    format!("\"{}\" is an internal command; {advice}", prefix.join(" "))
}

/// Refuse a record command unless an MCP tool call is running it, and refuse
/// `finding remote` in a server workspace. `root_override` is true when
/// `--root` was passed; it only affects `finding remote`, which then targets a
/// local store on purpose.
pub(crate) fn check(store: &Store, verb: Verb, words: &[String], root_override: bool) -> Res<()> {
    let leading = leading_words(words);
    if leading.is_empty() {
        return Ok(());
    }
    if let Some(leaf) = matching_leaf(&leading) {
        let word = |i: usize| leaf.get(i).copied().unwrap_or("");
        let access = verb.access(word(1), word(2));
        match access {
            Access::Allowed => return Ok(()),
            Access::Records(_) => {
                if is_internal() {
                    return Ok(());
                }
                return zb_err(record_refusal(leaf, &access));
            }
            Access::Replaced(commands) => {
                if asks_for_help(words) || root_override {
                    return Ok(());
                }
                let server = server_of(store).map_err(|e| {
                    format!("cannot tell whether this workspace uses a server: {e}\nRepair the file, or pass --root DIR to target a local store on purpose.")
                })?;
                let Some(server) = server else {
                    return Ok(());
                };
                return zb_err(format!(
                    "this workspace uses the server at {server}; \"{}\" would use the local store.\nUse {commands}. --root DIR targets a local store on purpose.",
                    leaf.join(" ")
                ));
            }
        }
    }
    if let Some(prefix) = group_prefix(&leading) {
        if group_is_record_only(&prefix) {
            return zb_err(group_refusal(&prefix));
        }
    }
    Ok(())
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
        let fleet = zb_mcp::Scope::fleet();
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
            .filter(|tool| !all.has(tool) && !fleet.has(tool))
            .collect();
        assert_eq!(unknown, Vec::<&str>::new());
    }
}
