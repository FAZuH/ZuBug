//! The tools a client sees. Each belongs to a toolset, takes one flat argument
//! object and routes it onto one or more CLI operations in [`crate::ops`].

use std::sync::OnceLock;

use serde_json::json;
use serde_json::Map;
use serde_json::Value;
use zb_core::stages::POC_SECTIONS;
use zb_core::store::HUNT_STATES;

use crate::ops::Op;
use crate::ops::{self};
use crate::shape;
use crate::ToolExecutor;
use crate::ToolOutcome;
use crate::Transport;
use crate::UI_RESOURCE_URI;

type Args = Map<String, Value>;

const LIST_LIMIT: i64 = 50;
const SEARCH_LIMIT: i64 = 20;
/// The longest value Linux accepts as one argument of a command.
const MAX_INLINE_BYTES: usize = 128 * 1024 - 1;
/// An inline argument and the one that names a file holding the same thing.
const FILE_FORMS: &[(&str, &str)] = &[
    ("text", "file"),
    ("sections", "sectionsFile"),
    ("checklist", "checklistFile"),
    ("script", "fromFile"),
];
/// Internal marker set after read_snapshot of a capture file succeeded.
const PAYLOAD_READY: &str = "_payload";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toolset {
    Default,
    Stages,
    Wiki,
    Ops,
    Admin,
    Programs,
    Presence,
    Fleet,
}

impl Toolset {
    pub const ALL: [Toolset; 7] = [
        Toolset::Default,
        Toolset::Stages,
        Toolset::Wiki,
        Toolset::Ops,
        Toolset::Admin,
        Toolset::Programs,
        Toolset::Presence,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Toolset::Default => "default",
            Toolset::Stages => "stages",
            Toolset::Wiki => "wiki",
            Toolset::Ops => "ops",
            Toolset::Admin => "admin",
            Toolset::Programs => "programs",
            Toolset::Presence => "presence",
            Toolset::Fleet => "fleet",
        }
    }
}

/// Which tools one connection may see and call.
#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    sets: Vec<Toolset>,
    read_only: bool,
    /// ffmpeg and ffprobe are installed, so a video can be checked here.
    video: bool,
}

fn video_binaries_present() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        ["ffmpeg", "ffprobe"]
            .iter()
            .all(|bin| std::env::split_paths(&path).any(|dir| dir.join(bin).is_file()))
    })
}

impl Default for Scope {
    fn default() -> Self {
        Scope {
            sets: vec![Toolset::Default],
            read_only: false,
            video: video_binaries_present(),
        }
    }
}

impl Scope {
    /// `toolsets` is a comma-separated list of names or `all`; `None` means the
    /// default set. The list is exact: naming sets drops the default one.
    pub fn new(toolsets: Option<&str>, read_only: bool) -> Result<Scope, String> {
        let mut scope = Scope {
            read_only,
            ..Scope::default()
        };
        let Some(list) = toolsets else {
            return Ok(scope);
        };
        let mut sets = vec![];
        for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if name == "all" {
                sets.extend(Toolset::ALL);
                continue;
            }
            let set = Toolset::ALL.into_iter().find(|t| t.name() == name);
            sets.push(set.ok_or_else(|| {
                let known: Vec<&str> = Toolset::ALL.iter().map(|t| t.name()).collect();
                format!(
                    "unknown toolset '{}': use {} or all",
                    name,
                    known.join(", ")
                )
            })?);
        }
        if sets.is_empty() {
            return Err("toolsets is empty".to_string());
        }
        scope.sets = sets;
        Ok(scope)
    }

    /// The admin fleet toolset, served only on `/admin/mcp`.
    pub fn fleet() -> Scope {
        Scope {
            sets: vec![Toolset::Fleet],
            ..Scope::default()
        }
    }

    /// Read `toolsets` and `read_only` from a URL query. Anything else is
    /// refused: a misspelt `read_only` must not quietly grant writes. OpenCode's
    /// own `codemode` parameter is let through.
    pub fn from_query(query: &str) -> Result<Scope, String> {
        let mut toolsets = None;
        let mut read_only = false;
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            match key {
                "toolsets" => toolsets = Some(value.replace("%2C", ",").replace("%2c", ",")),
                "codemode" => {}
                "read_only" => {
                    read_only = match value {
                        "true" | "1" => true,
                        "false" | "0" => false,
                        _ => return Err("read_only must be true or false".to_string()),
                    }
                }
                _ => return Err(format!("unknown query parameter '{}'", key)),
            }
        }
        Scope::new(toolsets.as_deref(), read_only)
    }

    fn allows(&self, tool: &Tool) -> bool {
        tool.sets.iter().any(|set| self.sets.contains(set))
            && (!self.read_only || tool.hints.read_only)
    }

    pub fn has(&self, name: &str) -> bool {
        TOOLS.iter().any(|t| t.name == name && self.allows(t))
    }
}

#[derive(Clone, Copy)]
struct Hints {
    read_only: bool,
    destructive: bool,
    open_world: bool,
    idempotent: bool,
}

const fn hints(read_only: bool, destructive: bool, open_world: bool, idempotent: bool) -> Hints {
    Hints {
        read_only,
        destructive,
        open_world,
        idempotent,
    }
}

const READ: Hints = hints(true, false, false, false);
const READ_OPEN: Hints = hints(true, false, true, false);
const WRITE: Hints = hints(false, false, false, false);
const WRITE_SAME: Hints = hints(false, false, false, true);
const WRITE_OPEN: Hints = hints(false, false, true, false);
const DESTROY: Hints = hints(false, true, false, false);
const DESTROY_OPEN: Hints = hints(false, true, true, false);

#[derive(Clone, Copy)]
enum Ty {
    Str,
    Bool,
    Int,
    List,
    Enum(&'static [&'static str]),
}

#[derive(Clone, Copy)]
enum Dflt {
    S(&'static str),
    I(i64),
}

#[derive(Clone, Copy)]
struct Param {
    name: &'static str,
    ty: Ty,
    required: bool,
    default: Option<Dflt>,
    about: &'static str,
}

const fn param(name: &'static str, ty: Ty) -> Param {
    Param {
        name,
        ty,
        required: false,
        default: None,
        about: "",
    }
}

impl Param {
    const fn req(mut self) -> Param {
        self.required = true;
        self
    }
    const fn or(mut self, default: Dflt) -> Param {
        self.default = Some(default);
        self
    }
    const fn about(mut self, about: &'static str) -> Param {
        self.about = about;
        self
    }
}

const fn s(name: &'static str) -> Param {
    param(name, Ty::Str)
}
const fn b(name: &'static str) -> Param {
    param(name, Ty::Bool)
}
const fn i(name: &'static str) -> Param {
    param(name, Ty::Int)
}
const fn l(name: &'static str) -> Param {
    param(name, Ty::List)
}
const fn e(name: &'static str, values: &'static [&'static str]) -> Param {
    param(name, Ty::Enum(values))
}

const LIMIT: Param = i("limit").or(Dflt::I(LIST_LIMIT));
const OFFSET: Param = i("offset");
const FLEET_LIMIT: Param = i("limit").or(Dflt::I(500));

/// One CLI operation to run. A quiet call's output is left out of the result.
struct Call {
    op: &'static str,
    args: Args,
    quiet: bool,
    /// Sent to the child's stdin; JSON or text depending on the leaf.
    input: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
enum Out {
    /// JSON is stripped and compacted, other text capped.
    Auto,
    /// A JSON array, returned one page at a time.
    List,
    /// A page of search hits with finding and hunt records trimmed.
    Hits,
    /// A long text read from a character offset.
    Window,
    /// The findings review view.
    Review,
    /// Untouched: read by the plugin, not by a model.
    Raw,
    /// One object holding each call's output under these keys.
    Merge(&'static [&'static str]),
}

struct Plan {
    calls: Vec<Call>,
    out: Out,
    offset: usize,
    limit: usize,
    /// The tool takes `offset`, so a long text is windowed instead of cut.
    continues: bool,
    /// A field a merged search keeps hits for.
    field: Option<String>,
}

impl Plan {
    fn new(calls: Vec<Call>, out: Out) -> Plan {
        Plan {
            calls,
            out,
            offset: 0,
            limit: LIST_LIMIT as usize,
            continues: false,
            field: None,
        }
    }

    fn paged(mut self, args: &Args, default_limit: i64) -> Result<Plan, String> {
        let limit = int(args, "limit").unwrap_or(default_limit);
        let offset = int(args, "offset").unwrap_or(0);
        if limit < 1 || offset < 0 {
            return Err("limit must be at least 1 and offset at least 0".to_string());
        }
        self.limit = limit as usize;
        self.offset = offset as usize;
        Ok(self)
    }
}

fn int(args: &Args, name: &str) -> Option<i64> {
    args.get(name).and_then(ops::int_value)
}

fn text<'a>(args: &'a Args, name: &str) -> &'a str {
    args.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// Copy arguments onto an operation. `public=cli` renames one.
fn take(args: &Args, names: &[&str]) -> Args {
    let mut out = Args::new();
    for spec in names {
        let (public, cli) = spec.split_once('=').unwrap_or((spec, spec));
        if let Some(value) = args.get(public) {
            out.insert(cli.to_string(), value.clone());
        }
    }
    out
}

fn call(op: &'static str, args: Args) -> Call {
    Call {
        op,
        args,
        quiet: false,
        input: None,
    }
}

fn call_with_input(op: &'static str, args: Args, input: Vec<u8>) -> Call {
    Call {
        op,
        args,
        quiet: false,
        input: Some(input),
    }
}

fn run(op: &'static str, args: Args) -> Plan {
    Plan::new(vec![call(op, args)], Out::Auto)
}

/// Refuse arguments that do not apply to the chosen mode.
fn reject(args: &Args, names: &[&str], mode: &str) -> Result<(), String> {
    match names.iter().find(|n| args.contains_key(**n)) {
        Some(name) => Err(format!("`{}` does not apply to {}", name, mode)),
        None => Ok(()),
    }
}

fn need(args: &Args, names: &[&str], mode: &str) -> Result<(), String> {
    match names.iter().find(|n| !args.contains_key(**n)) {
        Some(name) => Err(format!("{} needs `{}`", mode, name)),
        None => Ok(()),
    }
}

/// Refuse the same content given inline and as a file.
fn one_of(args: &Args, inline: &str, file: &str) -> Result<(), String> {
    if args.contains_key(inline) && args.contains_key(file) {
        return Err(format!("pass `{}` or `{}`, not both", inline, file));
    }
    Ok(())
}

fn with(mut args: Args, key: &str, value: Value) -> Args {
    args.insert(key.to_string(), value);
    args
}

struct Tool {
    name: &'static str,
    sets: &'static [Toolset],
    hints: Hints,
    description: &'static str,
    params: &'static [Param],
    route: fn(&Args) -> Result<Plan, String>,
}

const fn tool(
    name: &'static str,
    sets: &'static [Toolset],
    hints: Hints,
    description: &'static str,
    params: &'static [Param],
    route: fn(&Args) -> Result<Plan, String>,
) -> Tool {
    Tool {
        name,
        sets,
        hints,
        description,
        params,
        route,
    }
}

const RECORD_KINDS: &[&str] = &[
    "program", "policy", "hunt", "finding", "price", "vendor", "platform", "schema",
];

const SNAPSHOT_KINDS: &[&str] = &[
    "scope",
    "program",
    "rules",
    "rewards",
    "excluded",
    "safe_harbor",
    "testing",
    "announcements",
    "attachments",
    "security",
    "code_of_conduct",
    "disclosure",
    "severity",
];
const SNAPSHOT_KINDS_ABOUT: &str = "program: scope, program, rules, rewards, excluded, safe_harbor, testing, announcements, attachments, security; platform: code_of_conduct, disclosure, severity, excluded";

fn snapshot_subject(a: &Args) -> Result<&'static str, String> {
    match (a.contains_key("program"), a.contains_key("platform")) {
        (true, false) => Ok("program"),
        (false, true) => Ok("platform"),
        (true, true) => Err("pass either `program` or `platform`, not both".to_string()),
        (false, false) => Err("pass either `program` or `platform`".to_string()),
    }
}

fn save_snapshot(a: &Args) -> Result<Plan, String> {
    snapshot_subject(a)?;
    let not_stated = a.get("notStated").and_then(Value::as_bool).unwrap_or(false);
    let login_wall = a.get("loginWall").and_then(Value::as_bool).unwrap_or(false);
    let has_payload = a.contains_key("file") || a.contains_key(PAYLOAD_READY);
    if not_stated && has_payload {
        return Err("pass `file` or `notStated`, not both".to_string());
    }
    if login_wall && (not_stated || has_payload) {
        return Err("pass `loginWall` alone, not with `file` or `notStated`".to_string());
    }
    if !not_stated && !login_wall && !has_payload {
        return Err(
            "save_snapshot needs `file` (JSON {text, html}), `notStated: true` or `loginWall: true`"
                .to_string(),
        );
    }
    let mut args = take(a, &["program", "platform", "kind", "name", "source"]);
    if not_stated {
        args.insert("notStated".to_string(), json!(true));
        return Ok(run("snapshot_save", args));
    }
    if login_wall {
        args.insert("loginWall".to_string(), json!(true));
        return Ok(run("snapshot_save", args));
    }
    args.insert("payloadStdin".to_string(), json!(true));
    Ok(Plan::new(
        vec![call_with_input("snapshot_save", args, Vec::new())],
        Out::Auto,
    ))
}

fn fetch_snapshot(a: &Args) -> Result<Plan, String> {
    snapshot_subject(a)?;
    Ok(run(
        "snapshot_fetch",
        take(a, &["program", "platform", "kind", "name", "url", "login"]),
    ))
}

fn list_snapshots(a: &Args) -> Result<Plan, String> {
    snapshot_subject(a)?;
    Plan::new(
        vec![call("snapshot_list", take(a, &["program", "platform"]))],
        Out::List,
    )
    .paged(a, LIST_LIMIT)
}

fn read_snapshot(a: &Args) -> Result<Plan, String> {
    snapshot_subject(a)?;
    let args = take(
        a,
        &["program", "platform", "kind", "name", "version", "form"],
    );
    Ok(Plan::new(vec![call("snapshot_show", args)], Out::Window))
}

fn get_record(a: &Args) -> Result<Plan, String> {
    let kind = text(a, "kind");
    if kind == "schema" {
        reject(a, &["refs"], "kind=schema")?;
        return Ok(run("schema", take(a, &["ref=recordType"])));
    }
    if kind == "price" {
        let refs = match (a.get("ref"), a.get("refs")) {
            (Some(_), Some(_)) => return Err("pass `ref` or `refs`, not both".to_string()),
            (Some(Value::String(reference)), None) => vec![reference.clone()],
            (None, Some(Value::Array(items))) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            _ => return Err("kind=price needs `ref` or `refs`".to_string()),
        };
        if refs.is_empty() {
            return Err("kind=price needs `ref` or `refs`".to_string());
        }
        let mut args = Args::new();
        args.insert("refs".to_string(), json!(refs));
        return Ok(run("finding_price", args));
    }
    reject(a, &["refs"], &format!("kind={}", kind))?;
    need(a, &["ref"], kind)?;
    let (op, args) = match kind {
        "program" => ("program_show", take(a, &["ref"])),
        "policy" => ("policy_show", take(a, &["ref=program"])),
        "hunt" => ("hunt_show", take(a, &["ref"])),
        "finding" => ("finding_show", take(a, &["ref"])),
        "vendor" => ("vendor_show", take(a, &["ref=id"])),
        _ => ("platform_show", take(a, &["ref=id"])),
    };
    Ok(run(op, args))
}

fn list_records(a: &Args) -> Result<Plan, String> {
    let kind = text(a, "kind");
    let (op, filters): (_, &[&str]) = match kind {
        "program" => ("program_list", &["platform", "state"]),
        "hunt" => ("hunt_list", &["program", "state", "batch"]),
        "platform" => ("platform_list", &[]),
        "vendor" => ("vendor_list", &[]),
        "snapshot_gaps" => ("snapshot_gaps", &[]),
        _ => ("gc_registry_list", &[]),
    };
    let foreign: Vec<&str> = ["program", "platform", "state", "batch"]
        .into_iter()
        .filter(|f| !filters.contains(f))
        .collect();
    reject(a, &foreign, &format!("kind={}", kind))?;
    Plan::new(vec![call(op, take(a, filters))], Out::List).paged(a, LIST_LIMIT)
}

fn list_findings(a: &Args) -> Result<Plan, String> {
    let filters = take(
        a,
        &[
            "program",
            "state",
            "severity",
            "asset",
            "sort",
            "ready",
            "withPrice",
            "withReportId",
            "withoutReportId",
        ],
    );
    Plan::new(vec![call("finding_list", filters)], Out::List).paged(a, LIST_LIMIT)
}

fn search_records(a: &Args) -> Result<Plan, String> {
    let scope = match text(a, "scope") {
        "" => "prior",
        scope => scope,
    };
    let ledger = |findings: bool| {
        let args = take(a, &["query=text", "field"]);
        call("ledger_search", with(args, "findings", json!(findings)))
    };
    let findings = |within: &str| {
        let mut args = take(a, &["query=text"]);
        args.insert("in".to_string(), json!(within));
        args.insert("json".to_string(), json!(true));
        // The CLI would stop at 100 hits; paging happens here instead.
        args.insert("maxHits".to_string(), json!(1_000_000));
        call("finding_search", args)
    };
    let calls = match scope {
        // The ledger search matches findings on title and fingerprint only.
        "prior" => vec![ledger(true), findings("meta")],
        "ledger" => vec![ledger(false)],
        _ => {
            reject(a, &["field"], &format!("scope={}", scope))?;
            vec![findings(if scope == "reports" {
                "reports"
            } else {
                "meta"
            })]
        }
    };
    let mut plan = Plan::new(calls, Out::Hits).paged(a, SEARCH_LIMIT)?;
    plan.field = a.get("field").and_then(Value::as_str).map(str::to_string);
    Ok(plan)
}

fn read_artifact(a: &Args) -> Result<Plan, String> {
    if a.contains_key("path") {
        reject(a, &["kind"], "reading one file")?;
        let plan = Plan::new(
            vec![call("finding_artifact_show", take(a, &["ref", "path"]))],
            Out::Window,
        );
        return Ok(plan);
    }
    Ok(run("finding_artifact_list", take(a, &["ref", "kind"])))
}

fn check_finding(a: &Args) -> Result<Plan, String> {
    let check = match text(a, "check") {
        "" => "form",
        check => check,
    };
    if check != "notify" {
        reject(a, &["round"], &format!("check={}", check))?;
    }
    let op = match check {
        "form" => "check_finding",
        "evidence" => "evidence_check",
        "video" => "finding_video_check",
        _ => "finding_notify_check",
    };
    Ok(run(op, take(a, &["ref", "round"])))
}

fn update_hunt(a: &Args) -> Result<Plan, String> {
    let mut calls = vec![];
    if a.contains_key("set") {
        calls.push(call("hunt_set", take(a, &["ref", "set=kv"])));
    }
    if a.contains_key("finding") {
        calls.push(call("hunt_link", take(a, &["ref=hunt", "finding"])));
    }
    if calls.is_empty() {
        return Err("pass `set`, `finding` or both".to_string());
    }
    Ok(Plan::new(calls, Out::Auto))
}

fn update_finding(a: &Args) -> Result<Plan, String> {
    let mut calls = vec![];
    if a.contains_key("set") {
        calls.push(call("finding_set", take(a, &["ref", "set=kv"])));
    }
    if a.contains_key("attach") {
        calls.push(call(
            "finding_attach",
            take(a, &["ref", "attach=files", "ownFiles", "inFinding"]),
        ));
    } else if a.contains_key("ownFiles") || a.contains_key("inFinding") {
        return Err("pass `attach` to use `ownFiles` or `inFinding`".to_string());
    }
    if calls.is_empty() {
        return Err("pass `set`, `attach` or both".to_string());
    }
    Ok(Plan::new(calls, Out::Auto))
}

fn attach_file(a: &Args) -> Result<Plan, String> {
    let args = take(a, &["ref", "files", "ownFiles", "inFinding"]);
    let args = if args.contains_key("ownFiles") {
        args
    } else {
        with(args, "ownFiles", json!(true))
    };
    Ok(run("finding_attach", args))
}

fn commit_finding(a: &Args) -> Result<Plan, String> {
    let mut init = call("finding_git_init", take(a, &["ref"]));
    init.quiet = true;
    let commit = call(
        "finding_commit",
        take(a, &["ref", "kind", "round", "title", "note"]),
    );
    Ok(Plan::new(vec![init, commit], Out::Auto))
}

const POC_PARTS: &[&str] = &["record", "section", "checklist", "verdict"];

const POC_SECTION_NAMES: [&str; POC_SECTIONS.len()] = {
    let mut names = [""; POC_SECTIONS.len()];
    let mut index = 0;
    while index < POC_SECTIONS.len() {
        names[index] = POC_SECTIONS[index].0;
        index += 1;
    }
    names
};

fn set_poc(a: &Args) -> Result<Plan, String> {
    let part = text(a, "part");
    let (op, names): (_, &[&str]) = match part {
        "record" => (
            "poc_set",
            &[
                "tier",
                "verdict",
                "versionDigest",
                "sectionsFile",
                "checklistFile",
                "sections",
                "checklist",
                "evidence",
                "deviations",
                "inFinding",
            ],
        ),
        "section" => ("poc_section", &["section", "text", "file", "inFinding"]),
        "checklist" => (
            "poc_checklist",
            &["item=n", "status", "itemEvidence=evidence"],
        ),
        _ => ("poc_verdict", &["verdict", "tier", "versionDigest"]),
    };
    let own: Vec<&str> = names
        .iter()
        .map(|n| n.split_once('=').map(|(public, _)| public).unwrap_or(n))
        .collect();
    let foreign: Vec<&str> = [
        "tier",
        "verdict",
        "versionDigest",
        "sectionsFile",
        "checklistFile",
        "sections",
        "checklist",
        "evidence",
        "deviations",
        "section",
        "text",
        "file",
        "item",
        "status",
        "itemEvidence",
        "inFinding",
    ]
    .into_iter()
    .filter(|n| !own.contains(n))
    .collect();
    let mode = format!("part={}", part);
    reject(a, &foreign, &mode)?;
    one_of(a, "sections", "sectionsFile")?;
    one_of(a, "checklist", "checklistFile")?;
    match part {
        "section" => need(a, &["section"], &mode)?,
        "checklist" => need(a, &["item", "status"], &mode)?,
        "verdict" => need(a, &["verdict"], &mode)?,
        _ => {}
    }
    let mut args = take(a, &["ref"]);
    args.extend(take(a, names));
    Ok(run(op, args))
}

fn set_video(a: &Args) -> Result<Plan, String> {
    // The server runs the command without stdin, so '-' would read nothing.
    if text(a, "fromFile") == "-" {
        return Err("fromFile must name a file on the server; stdin is not available".to_string());
    }
    one_of(a, "script", "fromFile")?;
    Ok(run(
        "video_set",
        take(
            a,
            &[
                "ref",
                "fromFile",
                "script",
                "durationS",
                "frameCount",
                "inFinding",
            ],
        ),
    ))
}

fn read_wiki(a: &Args) -> Result<Plan, String> {
    let chosen: Vec<&str> = ["page", "query", "note"]
        .into_iter()
        .filter(|n| a.contains_key(*n))
        .collect();
    if chosen.len() > 1 {
        return Err("pass at most one of `page`, `query` and `note`".to_string());
    }
    let plan = match chosen.first().copied() {
        Some("page") => Plan::new(
            vec![call("wiki_show", take(a, &["page=target"]))],
            Out::Window,
        ),
        Some("note") => Plan::new(
            vec![call("wiki_note_show", take(a, &["note=slug"]))],
            Out::Window,
        ),
        Some(_) => run("wiki_search", take(a, &["query"])),
        None => Plan::new(
            vec![
                call("wiki_status", Args::new()),
                call("wiki_list", Args::new()),
                call("wiki_note_list", Args::new()),
            ],
            Out::Merge(&["clone", "pages", "notes"]),
        ),
    };
    Ok(plan)
}

fn review_findings(a: &Args) -> Result<Plan, String> {
    Ok(Plan::new(
        vec![call("finding_review", take(a, &["query", "limit"]))],
        Out::Review,
    ))
}

fn get_workspace(a: &Args) -> Result<Plan, String> {
    if text(a, "view") == "check" {
        return Ok(run("workspace_check", take(a, &["repo"])));
    }
    reject(a, &["repo"], "view=show")?;
    Ok(run("workspace_show", Args::new()))
}

fn pull_wiki(_: &Args) -> Result<Plan, String> {
    let mut init = call("wiki_init", Args::new());
    init.quiet = true;
    Ok(Plan::new(
        vec![init, call("wiki_pull", Args::new())],
        Out::Auto,
    ))
}

fn raw(op: &'static str, args: Args) -> Result<Plan, String> {
    Ok(Plan::new(vec![call(op, args)], Out::Raw))
}

const CORE: &[Toolset] = &[Toolset::Default];
const STAGES: &[Toolset] = &[Toolset::Stages];
const WIKI: &[Toolset] = &[Toolset::Wiki];
const OPS: &[Toolset] = &[Toolset::Ops];
const ADMIN: &[Toolset] = &[Toolset::Admin];
const PROGRAMS: &[Toolset] = &[Toolset::Programs];
const PRESENCE: &[Toolset] = &[Toolset::Presence];
const FLEET: &[Toolset] = &[Toolset::Fleet];
const ADMIN_PROGRAMS: &[Toolset] = &[Toolset::Admin, Toolset::Programs];

#[rustfmt::skip]
static TOOLS: &[Tool] = &[
    // Default: reads.
    tool("get_record", CORE, READ, "Read one record by ref. kind=price resolves a finding's bounty; kind=policy takes a program ref; kind=schema takes a record type. A long record continues from offset, in characters.",
        &[e("kind", RECORD_KINDS).req(), s("ref"), l("refs").about("several refs for kind=price"), OFFSET], get_record),
    tool("list_snapshots", CORE, READ, "List a program's or platform's saved snapshots: kind, name, source, fetched_at, hash, sizes and kept versions. Returns one page.",
        &[s("program"), s("platform"), LIMIT, OFFSET], list_snapshots),
    tool("read_snapshot", CORE, READ, "Read a saved snapshot's text or HTML by kind and name, optionally one older version. Long bodies continue from offset, in characters.",
        &[s("program"), s("platform"), e("kind", SNAPSHOT_KINDS).req().about(SNAPSHOT_KINDS_ABOUT), s("name").req(), e("form", &["text", "html"]).or(Dflt::S("text")), i("version"), OFFSET], read_snapshot),
    tool("list_records", CORE, READ, "List programs, hunts, platforms, vendors, cache clones (kind=gc) or programs missing required snapshots or platform rules (kind=snapshot_gaps). Filters: hunts=program/state/batch, programs=platform/state, others=none. Findings use list_findings.",
        &[e("kind", &["program", "hunt", "platform", "vendor", "gc", "snapshot_gaps"]).req(), s("program").about("kind=hunt only"), s("platform").about("kind=program only"), s("state").about("kind=program or kind=hunt only"), s("batch").about("kind=hunt only"), LIMIT, OFFSET], list_records),
    tool("list_findings", CORE, READ, "List findings filtered by fields. ready=true keeps reportable, verified or poc_verified ones with no report_id. Use search_records for free text.",
        &[s("program"), s("state"), s("severity"), s("asset"), s("sort"), b("ready"), b("withPrice"), b("withReportId"), b("withoutReportId"), LIMIT, OFFSET], list_findings),
    tool("search_records", CORE, READ, "Free-text search. scope=prior (novelty check): ledger, all finding metadata and hunt summaries. ledger: ledger only. findings: finding metadata. reports: also NOTES and reports.",
        &[s("query").req(), e("scope", &["prior", "ledger", "findings", "reports"]).or(Dflt::S("prior")), s("field"), i("limit").or(Dflt::I(SEARCH_LIMIT)), OFFSET], search_records),
    tool("read_artifact", CORE, READ, "List a finding's markdown artifacts (FORM, NOTES, video reviews, critiques), or read one by passing its path. Long files page with offset, in characters.",
        &[s("ref").req(), s("path"), e("kind", &["all", "form", "notes", "video-review", "critic"]), OFFSET], read_artifact),
    tool("check_finding", CORE, READ, "Check one finding. form: lint FORM.md. evidence: verify the evidence zip. video: assert the recorded take. notify: may it be announced. Writes nothing.",
        &[s("ref").req(), e("check", &["form", "evidence", "video", "notify"]).or(Dflt::S("form")), i("round")], check_finding),
    tool("get_path", CORE, READ, "Directory of one record on the server, or the store root with no selector. platform, vendor and ledger resolve to the database file.",
        &[s("program"), s("vendor"), s("platform"), s("hunt"), s("finding"), b("ledger")],
        |a| Ok(run("path", a.clone()))),
    tool("get_status", CORE, READ, "Overview: open and blocked hunts, findings by state, recent submissions, stale gates and the payout gate. Long output continues from offset.",
        &[s("since"), OFFSET], |a| Ok(run("status", take(a, &["since"])))),
    tool("score_cvss", CORE, READ, "Score a CVSS 2.0, 3.x or 4.0 vector without saving it. update_finding validates and stores one on a finding.",
        &[s("vector").req(), s("version")], |a| Ok(run("cvss_score", a.clone()))),
    tool("check_repo", CORE, READ_OPEN, "Is a GitHub repo eligible for a program: scope rows plus live archived/private flags. offline=true skips GitHub. run_gate gives the program-level verdict.",
        &[s("repo").req(), s("program").req(), b("offline")],
        |a| Ok(run("program_repo_check", with(a.clone(), "json", json!(true))))),

    // Default: writes.
    tool("add_ledger_entry", CORE, WRITE, "Append a prior-work ledger entry so nobody repeats it. Search first with search_records.",
        &[s("target").req(), e("verdict", &["finding", "rejected", "duplicate", "provisional", "partial", "escalated", "not_escalated"]).req(), s("component"), s("entry"), s("sink"), s("rootCause"), s("cwe"), s("impact"), s("prereqs"), s("reason"), s("program"), s("finding"), s("hunt"), s("source"), s("extra").about("raw extra fields as a JSON object")],
        |a| Ok(run("ledger_add", a.clone()))),
    tool("run_gate", CORE, WRITE_OPEN, "Check a program (or one asset) is workable; writes the verdict. PASS, BLOCKED, RULED_OUT, BY_HAND are results; only PASS passes. Asks GitHub if a repo is archived: read warnings. live=true also reads live scope (submission day).",
        &[s("program").req(), s("asset"), s("assetFrom").about("finding:<ref> or hunt:<ref>"), i("maxAgeDays").or(Dflt::I(30)), b("live")],
        |a| Ok(run("gate_check", a.clone()))),
    tool("fetch_policy", CORE, DESTROY_OPEN, "Download a program's policy and overwrite its stored snapshot. Read the stored one with get_record kind=policy.",
        &[s("program").req(), s("url")], |a| Ok(run("policy_fetch", a.clone()))),
    tool("add_hunt", CORE, WRITE, "Create a hunt for a program. The date prefix is added to slug for you.",
        &[s("slug").req(), s("program").req(), s("date"), s("batch"), s("asset"), s("pin"), e("state", HUNT_STATES)],
        |a| Ok(run("hunt_add", a.clone()))),
    tool("update_hunt", CORE, WRITE, "Change a hunt's fields (set) or link a finding to it (finding).",
        &[s("ref").req(), l("set").about("key=value"), s("finding")], update_hunt),
    tool("create_finding", CORE, WRITE, "Create a finding at platform/handle/slug. Change it later with update_finding.",
        &[s("path").req(), s("title").req(), s("hunt"), s("state"), s("asset")],
        |a| Ok(run("finding_new", a.clone()))),
    tool("update_finding", CORE, WRITE, "Set finding fields (set) or link evidence files into attachments/ (attach). For CVSS set severity.type=cvss, severity.version and severity.vector; the score is derived.",
        &[s("ref").req(), l("set").about("key=value"), l("attach").about("file paths; over HTTP they must be in the finding folder, and a relative one is read from it"), b("ownFiles").about("attach only: refuse a file outside the finding directory"), b("inFinding").about("attach only: read a relative file from the finding directory")], update_finding),
    tool("attach_file", CORE, WRITE_SAME, "Link files that are already inside the finding directory into its attachments/. Changes no finding field.",
        &[s("ref").req(), l("files").req().about("absolute paths on the server; over HTTP a relative one is read from the finding folder"), b("ownFiles").about("refuse a file outside the finding directory (default true)"), b("inFinding").about("read a relative file from the finding directory")], attach_file),
    tool("commit_finding", CORE, WRITE, "Commit the finding's FORM.md, NOTES.md and POC.mp4 to its local git history, creating the repo if needed.",
        &[s("ref").req(), e("kind", &["form", "notes", "video"]).req(), i("round").about("video only"), s("title"), s("note")], commit_finding),

    // Stage records.
    tool("set_report", STAGES, WRITE, "Write hunter report fields. The first write needs target, component, entryPoint, sink, rootCause, cwe, impact and prerequisites.",
        &[s("ref").req(), s("target"), s("component"), s("entryPoint"), s("sink"), s("rootCause"), s("cwe"), s("impact"), s("prerequisites"), s("affectedVersion"), s("classification"), s("duplicateSearch"), s("remediation"), s("negativeControls"), s("limitations")],
        |a| Ok(run("report_set", a.clone()))),
    tool("set_compliance", STAGES, WRITE, "Write one compliance row (n, status, evidence) and/or the overall verdict.",
        &[s("ref").req(), i("n"), e("status", &["PASS", "PASS_NOTE", "FLAG", "NA"]), s("evidence"), s("checkedAt"), s("verdict"), i("version")],
        |a| Ok(run("compliance_set", a.clone()))),
    tool("set_poc", STAGES, WRITE, "Write the PoC record. part=record (first write: tier, verdict, versionDigest, sections or sectionsFile, checklist or checklistFile), section (text or file), checklist (item, status) or verdict.",
        &[s("ref").req(), e("part", POC_PARTS).req(), e("tier", &["A", "B", "needs_validation"]), e("verdict", &["PASS", "BLOCKED", "NEEDS_APPROVAL", "NEGATIVE"]), s("versionDigest"), s("sectionsFile").about("JSON object with one non-empty string for every name listed under section"), s("checklistFile").about("JSON array of 7 objects {n: 1-7 in order, status: pass|NA|fail, evidence: string, may be empty only for NA}"), s("sections").about("the JSON of sectionsFile, as text"), s("checklist").about("the JSON of checklistFile, as text"), l("evidence"), l("deviations"), e("section", &POC_SECTION_NAMES), s("text"), s("file"), i("item").about("1-7"), e("status", &["pass", "NA", "fail"]), s("itemEvidence"), b("inFinding").about("record and section only: read files from the finding directory and refuse one outside it")], set_poc),
    tool("set_receipt", STAGES, WRITE, "Write the draft receipt judgment and pin the current FORM version.",
        &[s("ref").req(), s("guidelineScore").about("like 18/18"), l("deviations"), l("flags")],
        |a| Ok(run("receipt_set", a.clone()))),
    tool("set_video", STAGES, WRITE, "Set the video script from JSON text or a JSON file on the server, or the recorded duration and frame count.",
        &[s("ref").req(), s("script").about("the JSON of fromFile, as text"), s("fromFile"), i("durationS"), i("frameCount"), b("inFinding").about("read fromFile from the finding directory and refuse one outside it")], set_video),
    tool("render_stages", STAGES, WRITE_SAME, "Re-render stage views after editing FORM.md or rebuilding evidence. The set_ tools already render.",
        &[s("ref").req()], |a| Ok(run("stages_generate", a.clone()))),
    tool("package_evidence", STAGES, WRITE, "Build the evidence zip and checksum from the finding's .scratch/evidence. Verify it with check_finding check=evidence.",
        &[s("ref").req()], |a| Ok(run("evidence_package", a.clone()))),

    // Wiki.
    tool("read_wiki", WIKI, READ, "Vulnerability-class wiki and own notes. No argument lists both; query searches the wiki; page reads a wiki page; note reads a note.",
        &[s("page"), s("query"), s("note"), OFFSET], read_wiki),
    tool("add_wiki_note", WIKI, WRITE, "Append an own-words note under a wiki slug.",
        &[s("slug").req(), s("text").req()], |a| Ok(run("wiki_note_add", a.clone()))),

    // Orchestration.
    tool("review_findings", OPS, READ, "Ranked candidates among unsubmitted ready findings, shown in an interactive view for the user to choose from. Never picks one.",
        &[s("query"), i("limit").or(Dflt::I(6))], review_findings),
    tool("get_finding_stats", OPS, READ, "Count findings in buckets.",
        &[e("groupBy", &["severity", "state", "program", "program,severity"])], |a| Ok(run("finding_stats", a.clone()))),
    tool("record_notify", OPS, WRITE, "Record that a finding round was announced, refusing duplicates. sent=true records one already sent and skips eligibility.",
        &[s("ref").req(), i("round"), b("sent")], |a| Ok(run("finding_notify_record", a.clone()))),
    tool("plan_gc", OPS, READ, "Dry plan of duplicate and stale data that could be reclaimed. Writes nothing.",
        &[i("minBytes"), i("retentionDays"), s("finding"), s("hunt"), OFFSET],
        |a| Ok(run("gc_plan", take(a, &["minBytes", "retentionDays", "finding", "hunt"])))),
    tool("register_gc", OPS, WRITE_SAME, "Register or update a cache clone so cleanup knows its owner and can keep it (pin).",
        &[s("path").req(), s("kind").req(), s("remote").req(), s("head"), s("ownerHunt"), s("ownerProgram"), b("pin"), b("unpin"), s("pinReason")],
        |a| Ok(run("gc_register", a.clone()))),

    // Program snapshots (scout-only writes).
    tool("save_snapshot", PROGRAMS, WRITE, "Save a page snapshot from a browser-written {text, html} capture file, mark a checked kind notStated, or mark the latest version loginWall. Visible text required; HTML alone is refused. Over HTTP pass the file via zb mcp proxy, not a server path.",
        &[s("program"), s("platform"), e("kind", SNAPSHOT_KINDS).req().about(SNAPSHOT_KINDS_ABOUT), s("name").req(), s("source").req(), s("file").about("JSON capture file {text, html} under the workspace .scratch or cache work folder; the browser writes it with files.write and save_snapshot reads it on the hunting machine"), b("notStated").about("the page was checked and does not state this kind; stores no text or html"), b("loginWall").about("mark the latest saved version as a login wall without changing its content")], save_snapshot),
    tool("fetch_snapshot", PROGRAMS, WRITE_OPEN, "Fetch a page and save text and HTML. Without login it fetches over HTTP (refuses login-wall redirects and textless pages). With login=true it renders in the login browser (allowlisted hosts; refuses login walls: password, username-first, redirect).",
        &[s("program"), s("platform"), e("kind", SNAPSHOT_KINDS).req().about(SNAPSHOT_KINDS_ABOUT), s("name").req(), s("url").req(), b("login").about("render the page in the server's login browser over CDP instead of a plain HTTP fetch")], fetch_snapshot),

    // Operator administration.
    tool("add_platform", ADMIN, WRITE, "Create a platform record.",
        &[s("id").req(), s("name").req(), s("url")], |a| Ok(run("platform_add", a.clone()))),
    tool("add_vendor", ADMIN, WRITE, "Create a vendor record.",
        &[s("id").req(), s("name").req(), l("domain")], |a| Ok(run("vendor_add", a.clone()))),
    tool("add_program", ADMIN_PROGRAMS, WRITE, "Create a program record; ref is platform/handle.",
        &[s("ref").req(), s("name"), s("vendor"), s("url"), s("policyUrl"), s("state")],
        |a| Ok(run("program_add", a.clone()))),
    tool("update_vendor", ADMIN, WRITE_SAME, "Set vendor fields.",
        &[s("ref").req(), l("set").req().about("key=value")], |a| Ok(run("vendor_set", take(a, &["ref=id", "set=kv"])))),
    tool("update_program", ADMIN_PROGRAMS, WRITE, "Set program fields. state=ineligible requires reason.",
        &[s("ref").req(), l("set").req().about("key=value"), s("reason")], |a| Ok(run("program_set", take(a, &["ref", "set=kv", "reason"])))),
    tool("set_config", ADMIN, WRITE_SAME, "Set editable store config keys.",
        &[l("set").req().about("key=value")], |a| Ok(run("config_set", take(a, &["set=kv"])))),
    tool("run_doctor", ADMIN, READ, "Validate the store and report errors, warnings and info. Long output continues from offset.",
        &[OFFSET], |_| Ok(run("doctor", Args::new()))),
    tool("get_config", ADMIN, READ, "Show the stored config.",
        &[], |_| Ok(run("config_show", Args::new()))),
    tool("get_workspace", ADMIN, READ, "view=show: store, workspace and installed release. view=check: validate links and release.",
        &[e("view", &["show", "check"]).or(Dflt::S("show")), s("repo")], get_workspace),
    tool("get_auth_status", ADMIN, READ, "Which server origins have a saved credential. Never returns a token.",
        &[s("url")], |a| Ok(run("auth_status", a.clone()))),
    tool("pull_wiki", ADMIN, WRITE_OPEN, "Clone the wiki if missing, then fast-forward it.",
        &[], pull_wiki),
    tool("delete_wiki_note", ADMIN, DESTROY, "Delete one own wiki note file.",
        &[s("slug").req()], |a| Ok(run("wiki_note_remove", a.clone()))),

    // Fleet administration (admin endpoint only).
    tool("list_machines", FLEET, READ, "List campaign machines with presence, budgets, auto-accept, exclusion and reported models. Returns one page.",
        &[FLEET_LIMIT, OFFSET], |a| Ok(run("list_machines", take(a, &["limit", "offset"])))),
    tool("update_machine", FLEET, WRITE_SAME, "Set a machine's auto-accept, exclusion, chosen model or resume flag. Model is a JSON object with providerID and id.",
        &[s("name").req(), s("model").about("JSON object {providerID, id, variant?}"), b("auto_accept"), b("excluded"), b("resume")],
        |a| Ok(run("update_machine", take(a, &["name", "model", "auto_accept", "excluded", "resume"])))),
    tool("get_budgets", FLEET, READ, "Read fleet and per-machine campaign budget settings.",
        &[], |_| Ok(run("get_budgets", Args::new()))),
    tool("set_budgets", FLEET, WRITE_SAME, "Replace campaign budget settings from a JSON object. Fleet budgets: time_seconds, tokens, findings; machines add subagents.",
        &[s("budgets").req().about("JSON object of budget settings")],
        |a| Ok(run("set_budgets", take(a, &["budgets"])))),
    tool("list_campaigns", FLEET, READ, "List campaigns newest first, with status and budgets. Returns one page.",
        &[FLEET_LIMIT, OFFSET], |a| Ok(run("list_campaigns", take(a, &["limit", "offset"])))),
    tool("get_campaign", FLEET, READ, "Read one campaign by id: status, budget state, stops, machines and coordinator.",
        &[s("id").req()], |a| Ok(run("get_campaign", take(a, &["id"])))),
    tool("create_campaign", FLEET, WRITE, "Create a prepared campaign with an instruction and optional programs, targets, coordinator machine and permission timeout minutes.",
        &[s("instruction").req(), l("programs"), l("targets"), s("coordinator_machine"), i("permission_timeout_minutes")],
        |a| Ok(run("create_campaign", take(a, &["instruction", "programs", "targets", "coordinator_machine", "permission_timeout_minutes"])))),
    tool("start_campaign", FLEET, WRITE, "Start a prepared campaign by id.",
        &[s("id").req()], |a| Ok(run("start_campaign", take(a, &["id"])))),
    tool("stop_campaign", FLEET, WRITE, "Stop a running or stopped campaign by id. mode=warn, soft or force (default force).",
        &[s("id").req(), e("mode", &["warn", "soft", "force"]).or(Dflt::S("force"))],
        |a| Ok(run("stop_campaign", take(a, &["id", "mode"])))),
    tool("resume_campaign", FLEET, WRITE, "Resume a stopped campaign by id.",
        &[s("id").req()], |a| Ok(run("resume_campaign", take(a, &["id"])))),
    tool("list_requests", FLEET, READ, "List campaign requests by status: pending, decided, expired, withdrawn or stale (default pending). Returns one page.",
        &[e("status", &["pending", "decided", "expired", "withdrawn", "stale"]).or(Dflt::S("pending")), FLEET_LIMIT, OFFSET],
        |a| Ok(run("list_requests", take(a, &["status", "limit", "offset"])))),
    tool("decide_request", FLEET, WRITE, "Decide a pending request: approve_once, approve_campaign, refuse, done or answer; optional message and answers JSON array.",
        &[s("id").req(), e("decision", &["approve_once", "approve_campaign", "refuse", "done", "answer"]).req(), s("message"), s("answers").about("JSON array of answer arrays, for decision=answer")],
        |a| Ok(run("decide_request", take(a, &["id", "decision", "message", "answers"])))),

    // Called by the ZuBug plugin, not by a model.
    tool("report_presence", PRESENCE, WRITE_SAME, "Plugin use: report one agent's presence. Omitted fields keep their stored value.",
        &[s("agent").req(), s("machine").req(), s("session"), s("project"), s("state")],
        |a| raw("agent_status", a.clone())),
    tool("poll_events", PRESENCE, WRITE, "Plugin use: read one agent's events and acknowledge up to ack.",
        &[s("agent").req(), i("cursor"), i("ack"), i("limit")],
        |a| raw("agent_events", a.clone())),
];

fn allowed_values(
    tool: &Tool,
    param: &Param,
    values: &[&'static str],
    scope: &Scope,
) -> Vec<&'static str> {
    values
        .iter()
        .copied()
        .filter(|v| {
            scope.video || !(tool.name == "check_finding" && param.name == "check" && *v == "video")
        })
        .collect()
}

fn property_json(tool: &Tool, param: &Param, scope: &Scope) -> Value {
    let mut out = Map::new();
    let ty = match param.ty {
        Ty::Str | Ty::Enum(_) => "string",
        Ty::Bool => "boolean",
        Ty::Int => "integer",
        Ty::List => "array",
    };
    out.insert("type".to_string(), json!(ty));
    match param.ty {
        Ty::List => {
            out.insert("items".to_string(), json!({"type": "string"}));
        }
        Ty::Enum(values) => {
            out.insert(
                "enum".to_string(),
                json!(allowed_values(tool, param, values, scope)),
            );
        }
        _ => {}
    }
    match param.default {
        Some(Dflt::S(value)) => {
            out.insert("default".to_string(), json!(value));
        }
        Some(Dflt::I(value)) => {
            out.insert("default".to_string(), json!(value));
        }
        None => {}
    }
    if !param.about.is_empty() {
        out.insert("description".to_string(), json!(param.about));
    }
    Value::Object(out)
}

fn schema_json(tool: &Tool, scope: &Scope) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_string(), json!("object"));
    if !tool.params.is_empty() {
        let properties: Map<String, Value> = tool
            .params
            .iter()
            .map(|p| (p.name.to_string(), property_json(tool, p, scope)))
            .collect();
        schema.insert("properties".to_string(), Value::Object(properties));
        let required: Vec<&str> = tool
            .params
            .iter()
            .filter(|p| p.required)
            .map(|p| p.name)
            .collect();
        if !required.is_empty() {
            schema.insert("required".to_string(), json!(required));
        }
    }
    schema.insert("additionalProperties".to_string(), json!(false));
    Value::Object(schema)
}

fn annotations_json(hints: Hints) -> Value {
    let mut out = json!({
        "readOnlyHint": hints.read_only,
        "destructiveHint": hints.destructive,
        "openWorldHint": hints.open_world,
    });
    if hints.idempotent {
        out["idempotentHint"] = json!(true);
    }
    out
}

pub(crate) fn tools_json(scope: &Scope) -> Value {
    Value::Array(
        TOOLS
            .iter()
            .filter(|t| scope.allows(t))
            .map(|tool| {
                let mut out = json!({
                    "name": tool.name,
                    "description": tool.description,
                    "inputSchema": schema_json(tool, scope),
                    "annotations": annotations_json(tool.hints),
                });
                if tool.name == "review_findings" {
                    out["_meta"] = json!({"ui": {"resourceUri": UI_RESOURCE_URI}});
                }
                out
            })
            .collect(),
    )
}

/// Guidance sent at `initialize`. A line appears only when every tool it names
/// is enabled.
pub(crate) fn instructions(scope: &Scope) -> String {
    const LINES: &[(&[&str], &str)] = &[
        (
            &["search_records", "get_record"],
            "Before new work, search_records for prior work; read one record with get_record.",
        ),
        (
            &["run_gate"],
            "run_gate confirms a program is still workable before you spend time on it.",
        ),
        (
            &["add_ledger_entry"],
            "Record dead ends and results with add_ledger_entry.",
        ),
        (
            &["create_finding", "update_finding", "commit_finding"],
            "Findings: create_finding, update_finding, commit_finding.",
        ),
    ];
    let mut out = vec!["zb is the ZuBug bug bounty store. Record references are `ref`, free text is `query`, lists and searches return one page: follow `next_offset` before treating one as complete.".to_string()];
    for (names, line) in LINES {
        if names.iter().all(|n| scope.has(n)) {
            out.push((*line).to_string());
        }
    }
    if scope.read_only {
        out.push("This connection is read-only.".to_string());
    }
    out.join("\n")
}

/// Check the argument object against the tool before anything runs, and drop
/// explicit nulls.
fn validate(tool: &Tool, args: &Args, scope: &Scope) -> Result<Args, String> {
    let mut out = Args::new();
    for (key, value) in args {
        let Some(param) = tool.params.iter().find(|p| p.name == key.as_str()) else {
            let accepted: Vec<&str> = tool.params.iter().map(|p| p.name).collect();
            return Err(format!(
                "unknown argument `{}` for {}; accepted: {}",
                key,
                tool.name,
                if accepted.is_empty() {
                    "none".to_string()
                } else {
                    accepted.join(", ")
                }
            ));
        };
        if value.is_null() {
            continue;
        }
        let expected = match param.ty {
            Ty::Str => (!value.is_string()).then(|| "a string".to_string()),
            Ty::Bool => (!value.is_boolean()).then(|| "a boolean".to_string()),
            Ty::Int => ops::int_value(value)
                .is_none()
                .then(|| "an integer".to_string()),
            Ty::List => (!value
                .as_array()
                .map(|items| items.iter().all(Value::is_string))
                .unwrap_or(false))
            .then(|| "an array of strings".to_string()),
            Ty::Enum(values) => {
                let allowed = allowed_values(tool, param, values, scope);
                (!value.as_str().is_some_and(|v| allowed.contains(&v)))
                    .then(|| format!("one of {}", allowed.join(", ")))
            }
        };
        if let Some(expected) = expected {
            return Err(format!("`{}` must be {}", key, expected));
        }
        out.insert(key.clone(), value.clone());
    }
    Ok(out)
}

/// The first value too long to reach the command, and what to do instead.
fn too_long(args: &Args) -> Option<String> {
    args.iter().find_map(|(name, value)| {
        let longest = match value {
            Value::Array(items) => items.iter().filter_map(Value::as_str).map(str::len).max(),
            other => other.as_str().map(str::len),
        }?;
        if longest <= MAX_INLINE_BYTES {
            return None;
        }
        let mut message = format!(
            "`{}` holds a value of {} bytes, over the limit of {}",
            name, longest, MAX_INLINE_BYTES
        );
        if let Some((_, file)) = FILE_FORMS.iter().find(|(inline, _)| inline == name) {
            message.push_str(&format!("; push the file and pass its path in `{}`", file));
        }
        Some(message)
    })
}

fn text_block(text: String) -> Value {
    json!({"type": "text", "text": text})
}

fn error_result(text: String) -> Value {
    json!({"content": [text_block(text)], "isError": true})
}

/// Whether a call of this tool can change the store.
pub fn is_write_tool(name: &str) -> bool {
    TOOLS
        .iter()
        .any(|tool| tool.name == name && !tool.hints.read_only)
}

fn find_op(name: &str) -> &'static Op {
    ops::OPS
        .iter()
        .find(|op| op.name == name)
        .unwrap_or_else(|| panic!("no operation named {}", name))
}

fn run_argv(
    op: &Op,
    args: &Args,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
    input: Option<&[u8]>,
) -> Result<ToolOutcome, String> {
    executor.run_with_input(op.name, &ops::build_argv(op, args, root), input)
}

/// Some commands report a verdict through their exit code and print it.
fn succeeded(op: &Op, outcome: &ToolOutcome) -> bool {
    outcome.code == 0
        || (ops::verdict_codes(op.name).contains(&outcome.code) && !outcome.stdout.is_empty())
}

fn failure_text(outcome: &ToolOutcome) -> String {
    shape::cap_text(
        &match (outcome.stderr.is_empty(), outcome.stdout.is_empty()) {
            (false, false) => format!("{}[stdout]\n{}", outcome.stderr, outcome.stdout),
            (false, true) => outcome.stderr.clone(),
            _ => outcome.stdout.clone(),
        },
    )
}

fn parsed(stdout: &str) -> Value {
    let mut value =
        serde_json::from_str(stdout).unwrap_or_else(|_| Value::String(stdout.to_string()));
    shape::strip(&mut value);
    value
}

/// Add a result's text: the window from `offset` when the tool can continue,
/// else the text, already capped.
fn push_text(plan: &Plan, text: String, blocks: &mut Vec<String>) {
    if plan.continues {
        let (chunk, note) = shape::window(&text, plan.offset);
        blocks.push(chunk);
        blocks.extend(note);
    } else {
        blocks.push(text);
    }
}

fn shape_result(plan: &Plan, outcomes: &[(bool, ToolOutcome)]) -> Vec<Value> {
    let shown: Vec<&str> = outcomes
        .iter()
        .filter(|(quiet, _)| !quiet)
        .map(|(_, o)| o.stdout.as_str())
        .collect();
    let first = shown.first().copied().unwrap_or_default();
    let mut blocks: Vec<String> = vec![];
    match plan.out {
        Out::Raw => blocks.push(first.to_string()),
        Out::Auto => {
            let text = shown
                .iter()
                .map(|s| {
                    if plan.continues {
                        shape::whole(s)
                    } else {
                        shape::auto(s)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            push_text(plan, text, &mut blocks);
        }
        Out::Window => {
            let (chunk, note) = shape::window(first, plan.offset);
            blocks.push(chunk);
            blocks.extend(note);
        }
        Out::Hits if shown.len() > 1 => {
            let lists = shown
                .iter()
                .map(|s| serde_json::from_str::<Vec<Value>>(s))
                .collect::<Result<Vec<_>, _>>();
            match lists {
                Ok(lists) => {
                    let mut items = shape::merge_hits(lists, plan.field.as_deref());
                    items.iter_mut().for_each(shape::slim_hit);
                    blocks.push(shape::page(items, plan.offset, plan.limit).to_string());
                }
                Err(_) => blocks.extend(shown.iter().map(|s| shape::auto(s))),
            }
        }
        Out::List | Out::Hits => match serde_json::from_str::<Value>(first) {
            Ok(Value::Array(mut items)) => {
                if matches!(plan.out, Out::Hits) {
                    items.iter_mut().for_each(shape::slim_hit);
                }
                blocks.push(shape::page(items, plan.offset, plan.limit).to_string());
            }
            // `gc registry list` wraps its array in an object.
            Ok(Value::Object(mut map)) => match map.remove("entries") {
                Some(Value::Array(items)) => {
                    blocks.push(shape::page(items, plan.offset, plan.limit).to_string())
                }
                _ => blocks.push(shape::auto(first)),
            },
            _ => blocks.push(shape::auto(first)),
        },
        Out::Merge(keys) => {
            let merged: Map<String, Value> = keys
                .iter()
                .zip(&shown)
                .map(|(key, s)| (key.to_string(), parsed(s)))
                .collect();
            let text = Value::Object(merged).to_string();
            let text = if plan.continues {
                text
            } else {
                shape::auto(&text)
            };
            push_text(plan, text, &mut blocks);
        }
        Out::Review => {}
    }
    let warnings: String = outcomes
        .iter()
        .filter(|(quiet, _)| !quiet)
        .map(|(_, o)| o.stderr.as_str())
        .collect();
    if !warnings.is_empty() {
        // Warnings stay in their own block so the first one still parses.
        if blocks.len() == 1 && blocks[0].is_empty() {
            blocks.clear();
        }
        blocks.push(shape::cap_text(&format!("[stderr]\n{}", warnings)));
    }
    blocks.into_iter().map(text_block).collect()
}

fn review_result(outcome: &ToolOutcome) -> Value {
    let parsed = match serde_json::from_str::<Value>(&outcome.stdout) {
        Ok(value) if value.is_object() => value,
        Ok(_) => {
            return error_result("finding review returned a non-object JSON value".to_string())
        }
        Err(e) => {
            let mut message = format!("finding review returned invalid JSON: {}", e);
            if !outcome.stderr.is_empty() {
                message.push_str(&format!("\n[stderr]\n{}", outcome.stderr));
            }
            return error_result(message);
        }
    };
    json!({
        "content": [text_block(crate::review_summary_text(&parsed))],
        "structuredContent": parsed,
        "isError": false
    })
}

fn invalid(message: impl std::fmt::Display) -> (i64, String) {
    (-32602, format!("Invalid params: {}", message))
}

pub(crate) fn handle_call(
    params: Option<&Value>,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
    scope: &Scope,
    transport: Transport,
) -> Result<Value, (i64, String)> {
    let params = params
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("expected an object"))?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("`name` must be a string"))?;
    let mut args_raw = match params.get("arguments") {
        None => Args::new(),
        Some(Value::Object(args)) => args.clone(),
        Some(_) => return Err(invalid("`arguments` must be an object")),
    };
    let tool = TOOLS
        .iter()
        .find(|t| t.name == name && scope.allows(t))
        .ok_or_else(|| (-32602, format!("Unknown tool: {}", name)))?;
    let mut payload_bytes: Option<Vec<u8>> = None;
    if transport == Transport::Http && name == "save_snapshot" {
        if let Some(value) = args_raw.remove("payloadB64") {
            if args_raw.contains_key("file") {
                return Ok(error_result(
                    "save_snapshot: pass `file` or `payloadB64`, not both".to_string(),
                ));
            }
            let text = value
                .as_str()
                .ok_or_else(|| invalid("`payloadB64` must be a string"))?;
            let max_b64 = (zb_core::snapshots::SNAPSHOT_PAYLOAD_FILE_MAX_BYTES + 2) / 3 * 4 + 4;
            if text.len() > max_b64 {
                return Ok(error_result(format!(
                    "save_snapshot payload exceeds the {} byte capture limit",
                    zb_core::snapshots::SNAPSHOT_PAYLOAD_FILE_MAX_BYTES
                )));
            }
            match zb_core::snapshots::base64_decode(text) {
                Ok(bytes) => payload_bytes = Some(bytes),
                Err(e) => return Ok(error_result(format!("save_snapshot: {}", e))),
            }
        }
    }
    let mut args = validate(tool, &args_raw, scope).map_err(invalid)?;
    let missing: Vec<&str> = tool
        .params
        .iter()
        .filter(|p| p.required && !args.contains_key(p.name))
        .map(|p| p.name)
        .collect();
    if !missing.is_empty() {
        return Ok(error_result(format!(
            "the following arguments are required: {}",
            missing.join(", ")
        )));
    }
    if let Some(message) = too_long(&args) {
        return Ok(error_result(message));
    }
    if name == "save_snapshot" {
        if transport == Transport::Http {
            if args.contains_key("file") && payload_bytes.is_none() {
                return Ok(error_result(
                    "save_snapshot over HTTP cannot read a client path (`file`); call it through `zb mcp proxy`, which reads the file on the hunting machine, or use `notStated: true` or `loginWall: true`".to_string(),
                ));
            }
            if payload_bytes.is_some() {
                args.insert(PAYLOAD_READY.to_string(), json!(true));
            }
        } else if let Some(file) = args.get("file").and_then(Value::as_str).map(str::to_string) {
            if args.get("notStated").and_then(Value::as_bool) == Some(true) {
                return Err(invalid("pass `file` or `notStated`, not both"));
            }
            if args.get("loginWall").and_then(Value::as_bool) == Some(true) {
                return Err(invalid("pass `file` or `loginWall`, not both"));
            }
            let roots = zb_core::snapshots::snapshot_payload_roots(root.map(std::path::Path::new));
            let payload = match zb_core::snapshots::read_snapshot_payload_file(&file, &roots) {
                Ok(payload) => payload,
                Err(e) => return Ok(error_result(format!("save_snapshot: {}", e))),
            };
            let raw = serde_json::to_vec(&json!({"text": payload.text, "html": payload.html}))
                .map_err(|e| (-32603, format!("Internal error: {}", e)))?;
            payload_bytes = Some(raw);
            args.insert(PAYLOAD_READY.to_string(), json!(true));
        }
    }
    let mut plan = (tool.route)(&args).map_err(invalid)?;
    if let Some(bytes) = payload_bytes {
        if let Some(call) = plan.calls.iter_mut().find(|c| c.op == "snapshot_save") {
            call.input = Some(bytes);
        }
    }
    if transport == Transport::Http {
        for call in &mut plan.calls {
            if find_op(call.op).takes_files() {
                call.args.insert(ops::IN_FINDING.to_string(), json!(true));
            }
            if call.op == "finding_attach" {
                call.args.insert("ownFiles".to_string(), json!(true));
            }
        }
    }
    let takes_offset = tool.params.iter().any(|p| p.name == "offset");
    if takes_offset && !matches!(plan.out, Out::List | Out::Hits) {
        plan.offset = int(&args, "offset").unwrap_or(0).max(0) as usize;
        plan.continues = true;
    }
    // Every call is checked before the first one runs.
    for call in &plan.calls {
        ops::validate_args(find_op(call.op), &call.args).map_err(|()| {
            invalid("a value may not be --root, nor start with '-' where a name is expected")
        })?;
        let missing = ops::missing_required(find_op(call.op), &call.args);
        if !missing.is_empty() {
            return Ok(error_result(format!(
                "the following arguments are required: {}",
                missing.join(", ")
            )));
        }
    }
    let mut outcomes: Vec<(bool, ToolOutcome)> = vec![];
    for call in &plan.calls {
        let op = find_op(call.op);
        let outcome =
            run_argv(op, &call.args, root, executor, call.input.as_deref()).map_err(|message| {
                if !message.is_empty() {
                    eprintln!("{}", message);
                }
                (-32603_i64, "Internal error".to_string())
            })?;
        if !succeeded(op, &outcome) {
            let mut text = failure_text(&outcome);
            if outcomes.iter().any(|(quiet, _)| !quiet) {
                text.push_str("\n[earlier changes in this call were applied]");
            }
            return Ok(error_result(text));
        }
        outcomes.push((call.quiet, outcome));
    }
    if matches!(plan.out, Out::Review) {
        return Ok(review_result(&outcomes[0].1));
    }
    Ok(json!({"content": shape_result(&plan, &outcomes), "isError": false}))
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
