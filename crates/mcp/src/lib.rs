use serde_json::{json, Map, Value};

pub const CLI_LEAVES: &[&[&str]] = &[
    &["init"],
    &["path"],
    &["platform", "add"],
    &["platform", "show"],
    &["platform", "list"],
    &["vendor", "add"],
    &["vendor", "show"],
    &["vendor", "set"],
    &["vendor", "list"],
    &["program", "add"],
    &["program", "show"],
    &["program", "set"],
    &["program", "list"],
    &["program", "repo-check"],
    &["hunt", "add"],
    &["hunt", "show"],
    &["hunt", "set"],
    &["hunt", "link"],
    &["hunt", "list"],
    &["finding", "new"],
    &["finding", "show"],
    &["finding", "artifact", "list"],
    &["finding", "artifact", "show"],
    &["finding", "git-init"],
    &["finding", "commit"],
    &["finding", "sync-setup"],
    &["finding", "remote"],
    &["finding", "set"],
    &["finding", "attach"],
    &["finding", "video-check"],
    &["finding", "notify-check"],
    &["finding", "notify-record"],
    &["video", "set"],
    &["video", "record"],
    &["video", "frames"],
    &["video", "scan"],
    &["video", "fillcheck"],
    &["finding", "list"],
    &["finding", "review"],
    &["finding", "stats"],
    &["finding", "search"],
    &["finding", "migrate"],
    &["finding", "price"],
    &["ledger", "add"],
    &["ledger", "search"],
    &["policy", "show"],
    &["policy", "fetch"],
    &["gate", "check"],
    &["evidence", "package"],
    &["evidence", "check"],
    &["check", "finding"],
    &["compliance", "set"],
    &["report", "set"],
    &["poc", "set"],
    &["poc", "section"],
    &["poc", "checklist"],
    &["poc", "verdict"],
    &["receipt", "set"],
    &["stages", "generate"],
    &["import", "policies"],
    &["import", "records"],
    &["doctor"],
    &["schema"],
    &["config", "show"],
    &["config", "set"],
    &["status"],
    &["workspace", "show"],
    &["workspace", "check"],
    &["workspace", "move"],
    &["cvss", "score"],
    &["wiki", "status"],
    &["wiki", "init"],
    &["wiki", "pull"],
    &["wiki", "list"],
    &["wiki", "show"],
    &["wiki", "search"],
    &["wiki", "note", "add"],
    &["wiki", "note", "list"],
    &["wiki", "note", "show"],
    &["wiki", "note", "remove"],
    &["mcp", "connect"],
    &["mcp", "proxy"],
    &["serve"],
    &["auth", "login"],
    &["auth", "status"],
    &["auth", "logout"],
    &["auth", "git-credential"],
    &["gc", "plan"],
    &["gc", "dedup"],
    &["gc", "sweep"],
    &["gc", "register"],
    &["gc", "registry", "list"],
    &["agent", "status"],
    &["agent", "events"],
    &["lane", "open"],
    &["lane", "list"],
    &["lane", "load"],
    &["lane", "show"],
    &["lane", "claim"],
    &["lane", "heartbeat"],
    &["lane", "release"],
    &["lane", "materialize"],
    &["lane", "submit"],
    &["lane", "stats"],
    &["watch", "lane"],
    &["watch", "events"],
];

const MCP_PROTOCOL_VERSION: &str = "2025-11-25";
const UI_RESOURCE_URI: &str = "ui://zubug/finding-review.html";
const UI_RESOURCE_MIME: &str = "text/html;profile=mcp-app";
const UI_TEMPLATE: &str = include_str!("../ui/finding-review.html");
const UI_BRIDGE: &str = include_str!("../ui/bridge.js");

fn ui_resource_text() -> String {
    UI_TEMPLATE.replace("{{BRIDGE}}", UI_BRIDGE)
}

pub fn zb_api_capabilities() -> Value {
    json!({
        "protocol": zb_core::PROTOCOL_VERSION,
        "api": zb_core::API_VERSION,
        "min_protocol": zb_core::MIN_SUPPORTED_PROTOCOL,
        "max_protocol": zb_core::MAX_SUPPORTED_PROTOCOL,
    })
}

fn client_zb_api(params: Option<&Value>) -> (u32, String) {
    let api = params
        .and_then(|p| p.get("capabilities"))
        .and_then(|c| c.get("zb_api"));
    let protocol = api
        .and_then(|a| a.get("protocol"))
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    let api_version = api
        .and_then(|a| a.get("api"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    (protocol, api_version)
}

fn check_client_zb_api(params: Option<&Value>) -> Result<(), String> {
    let (protocol, api) = client_zb_api(params);
    if (zb_core::MIN_SUPPORTED_PROTOCOL..=zb_core::MAX_SUPPORTED_PROTOCOL).contains(&protocol) {
        return Ok(());
    }
    Err(format!(
        "zb api version mismatch: client protocol {}, api {}; server protocol {}, api {}; required protocol range [{}, {}]; upgrade the client (pre-versioning builds report protocol 0)",
        protocol,
        if api.is_empty() { "<absent>" } else { &api },
        zb_core::PROTOCOL_VERSION,
        zb_core::API_VERSION,
        zb_core::MIN_SUPPORTED_PROTOCOL,
        zb_core::MAX_SUPPORTED_PROTOCOL
    ))
}

/// Outcome of one executor run: exit code plus captured streams.
pub struct ToolOutcome {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs one tool argv as a child process. Implemented by the cli binary
/// (spawn current_exe); zb-mcp owns argv building and the gate-verdict
/// exit mapping (0/2/3) around it.
pub trait ToolExecutor: Send + Sync {
    fn run(&self, tool_name: &str, argv: &[String]) -> Result<ToolOutcome, String>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Str,
    Bool,
    StrArray,
    Int,
    JsonObject,
}

#[derive(Clone, Copy)]
enum Mode {
    Positional,
    Option(&'static str),
    Flag(&'static str),
    Multi(&'static str),
    Kv,
    JsonOption(&'static str),
}

#[derive(Clone, Copy)]
enum Def {
    S(&'static str),
    I(i64),
}

struct Field {
    name: &'static str,
    kind: Kind,
    required: bool,
    mode: Mode,
    default: Option<Def>,
}

const fn str_pos(name: &'static str, required: bool) -> Field {
    Field {
        name,
        kind: Kind::Str,
        required,
        mode: Mode::Positional,
        default: None,
    }
}

const fn str_opt(name: &'static str, flag: &'static str, required: bool) -> Field {
    Field {
        name,
        kind: Kind::Str,
        required,
        mode: Mode::Option(flag),
        default: None,
    }
}

const fn str_opt_default(name: &'static str, flag: &'static str, default: Def) -> Field {
    Field {
        name,
        kind: Kind::Str,
        required: false,
        mode: Mode::Option(flag),
        default: Some(default),
    }
}

const fn bool_flag(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Bool,
        required: false,
        mode: Mode::Flag(flag),
        default: None,
    }
}

const fn str_multi(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::StrArray,
        required: false,
        mode: Mode::Multi(flag),
        default: None,
    }
}

const fn kv_field(name: &'static str, required: bool) -> Field {
    Field {
        name,
        kind: Kind::StrArray,
        required,
        mode: Mode::Kv,
        default: None,
    }
}

const fn int_opt_nodefault(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Int,
        required: false,
        mode: Mode::Option(flag),
        default: None,
    }
}

const fn int_req(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Int,
        required: true,
        mode: Mode::Option(flag),
        default: None,
    }
}

const fn int_opt(name: &'static str, flag: &'static str, default: Def) -> Field {
    Field {
        name,
        kind: Kind::Int,
        required: false,
        mode: Mode::Option(flag),
        default: Some(default),
    }
}

const fn json_field(name: &'static str) -> Field {
    Field {
        name,
        kind: Kind::JsonObject,
        required: false,
        mode: Mode::JsonOption("--json"),
        default: None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ann {
    Read,
    Write,
    WriteIdempotent,
    OpenWorldWrite,
    DestructiveWrite,
}

struct Tool {
    name: &'static str,
    description: &'static str,
    prefix: &'static [&'static str],
    fields: &'static [Field],
    annotations: Ann,
    force_json: bool,
    is_gate: bool,
    ui_resource_uri: Option<&'static str>,
    structured_output: bool,
}

const fn tool(
    name: &'static str,
    description: &'static str,
    prefix: &'static [&'static str],
    fields: &'static [Field],
    annotations: Ann,
    force_json: bool,
) -> Tool {
    Tool {
        name,
        description,
        prefix,
        fields,
        annotations,
        force_json,
        is_gate: false,
        ui_resource_uri: None,
        structured_output: false,
    }
}

const fn ui_structured_tool(
    name: &'static str,
    description: &'static str,
    prefix: &'static [&'static str],
    fields: &'static [Field],
    annotations: Ann,
    force_json: bool,
    ui_resource_uri: &'static str,
) -> Tool {
    Tool {
        name,
        description,
        prefix,
        fields,
        annotations,
        force_json,
        is_gate: false,
        ui_resource_uri: Some(ui_resource_uri),
        structured_output: true,
    }
}

const fn gate_tool(
    name: &'static str,
    description: &'static str,
    prefix: &'static [&'static str],
    fields: &'static [Field],
) -> Tool {
    Tool {
        name,
        description,
        prefix,
        fields,
        annotations: Ann::Write,
        force_json: true,
        is_gate: true,
        ui_resource_uri: None,
        structured_output: false,
    }
}

static TOOLS: &[Tool] = &[
    tool("path", "zb path: print the store root, or the directory of one record. Set at most one of program, vendor, platform, hunt, finding, or ledger=true; omit all for the store root. platform, vendor and ledger print the store database (their records are rows in it). A record directory absent on this host prints relative to the store root.", &["path"], &[
        str_opt("program", "--program", false),
        str_opt("vendor", "--vendor", false),
        str_opt("platform", "--platform", false),
        str_opt("hunt", "--hunt", false),
        str_opt("finding", "--finding", false),
        bool_flag("ledger", "--ledger"),
    ], Ann::Read, false),
    tool("platform_show", "zb platform show: print one platform record as JSON.", &["platform", "show"], &[
        str_pos("id", true),
    ], Ann::Read, false),
    tool("platform_list", "zb platform list: list platform records as a JSON array.", &["platform", "list"], &[], Ann::Read, true),
    tool("vendor_show", "zb vendor show: print one vendor record as JSON.", &["vendor", "show"], &[
        str_pos("id", true),
    ], Ann::Read, false),
    tool("vendor_list", "zb vendor list: list vendor records as a JSON array.", &["vendor", "list"], &[], Ann::Read, true),
    tool("program_show", "zb program show: print one program record as JSON.", &["program", "show"], &[
        str_pos("ref", true),
    ], Ann::Read, false),
    tool("program_list", "zb program list: list program records as a JSON array, optionally filtered by platform or state.", &["program", "list"], &[
        str_opt("platform", "--platform", false),
        str_opt("state", "--state", false),
    ], Ann::Read, true),
    tool("hunt_show", "zb hunt show: print one hunt record as JSON.", &["hunt", "show"], &[
        str_pos("ref", true),
    ], Ann::Read, false),
    tool("hunt_list", "zb hunt list: list hunt records as a JSON array, optionally filtered by state, program or batch.", &["hunt", "list"], &[
        str_opt("state", "--state", false),
        str_opt("program", "--program", false),
        str_opt("batch", "--batch", false),
    ], Ann::Read, true),
    tool("finding_show", "zb finding show: print one finding record as JSON, with derived severity score/band/level for CVSS findings (typed severity, or the legacy severity_type/cvss_vector pair). A finding with a report block also carries report_body, the rendered hunter report (the same renderer as the generated 10_HUNTER_REPORT.md).", &["finding", "show"], &[
        str_pos("ref", true),
    ], Ann::Read, false),
    tool("finding_artifact_list", "zb finding artifact list: read-only list of finding markdown artifacts scoped to the finding directory. Kinds: form (FORM.md), notes (NOTES.md), video-review (.scratch/video/review/<round>/REVIEW.md), critic (.scratch/critic/<round>/CRITIQUE.md); kind filters all|form|notes|video-review|critic (default all). Only numeric non-symlink round directories, regular non-symlink files; missing items are omitted; deterministic order (form, notes, video-review, critic; numeric rounds ascending). Returns a JSON array of {kind, round, path, bytes} with finding-relative forward-slash paths; never reads outside the finding directory. finding_artifact_show reads one artifact verbatim.", &["finding", "artifact", "list"], &[
        str_pos("ref", true),
        str_opt("kind", "--kind", false),
    ], Ann::Read, true),
    tool("finding_artifact_show", "zb finding artifact show: read one finding markdown artifact verbatim (UTF-8, no framing). ref resolves like finding_show (full ref or unique slug, with not-found/ambiguous errors). path is finding-relative with forward slashes and must match the allowlist exactly: FORM.md, NOTES.md, or .scratch/**/*.md. Absolute paths, backslashes, empty/./.. segments, symlinks, symlink escapes and non-regular files are refused; the finding directory and target are canonicalized and containment is required. Files over the 2 MiB (2097152-byte) limit and non-UTF-8 content are errors; missing/unreadable files report clear errors. Read-only; never reads client-side or outside the finding directory.", &["finding", "artifact", "show"], &[
        str_pos("ref", true),
        str_pos("path", true),
    ], Ann::Read, false),
    tool("finding_list", "zb finding list: list finding records as a JSON array, optionally filtered by program, state, derived severity level or asset substring (an empty asset is no filter), sorted by ref/severity/state/program, or restricted to ready findings (reportable, verified or poc_verified with no report_id). withPrice adds a minimal scope-row price object; withReportId and withoutReportId are mutually exclusive. Each record carries derived severity_score/severity_band/severity_derived.", &["finding", "list"], &[
        str_opt("program", "--program", false),
        str_opt("state", "--state", false),
        str_opt("severity", "--severity", false),
        str_opt("asset", "--asset", false),
        str_opt("sort", "--sort", false),
        bool_flag("ready", "--ready"),
        bool_flag("withPrice", "--with-price"),
        bool_flag("withReportId", "--with-report-id"),
        bool_flag("withoutReportId", "--without-report-id"),
    ], Ann::Read, true),
    ui_structured_tool("finding_review", "zb finding review: read-only candidate list for picking a finding to review. Lists unsubmitted ready findings ranked by derived severity score (desc), payout band high (desc), then ref (asc); query tokens match id, title, program, state and severity label. Default limit 6, clamped 1..20. Opens the interactive finding review view and never picks a finding for the user.", &["finding", "review"], &[
        str_opt("query", "--query", false),
        int_opt("limit", "--limit", Def::I(6)),
    ], Ann::Read, true, UI_RESOURCE_URI),
    tool("finding_stats", "zb finding stats: aggregate findings into count buckets grouped by severity (derived level), state, program, or program,severity. Every record lands in exactly one bucket; an unknown severity is its own bucket. Returns JSON {group_by,total,buckets}.", &["finding", "stats"], &[
        str_opt("groupBy", "--group-by", false),
    ], Ann::Read, true),
    tool("finding_search", "zb finding search: case-insensitive substring search over finding metadata (id, program, title, state, hunt, asset, cwe, severity, risk, report_id, flags, ...). in=reports also scans NOTES.md and the generated 10_HUNTER_REPORT.md. Hits are deterministic (sorted by ref). Default output is compact text rows ref<TAB>state<TAB>title, capped at 10 with a 'showing <n> of <total>' stats line when truncated; maxHits overrides the cap. json=true returns the full hit records (kind, ref, path, fields, record) as a JSON array, capped at 100 by default. finding_show reads one record.", &["finding", "search"], &[
        str_pos("text", true),
        str_opt("in", "--in", false),
        int_opt_nodefault("maxHits", "--max-hits"),
        bool_flag("json", "--json"),
    ], Ann::Read, false),
    tool("finding_price", "zb finding price: resolve one finding to its bounty price with the same resolver as finding list --with-price: match the asset to a scope row (exact, then wildcard, then org-level), apply the row's max severity cap and look the effective severity up in the program payout table. Unknowns stay unresolved with a reason; paid_90d is a signal only, never a price. Returns the resolution as JSON.", &["finding", "price"], &[
        str_pos("ref", true),
    ], Ann::Read, true),
    tool("ledger_search", "zb ledger search: case-insensitive substring search of the ledger; returns matches as a JSON array. With findings=true, also searches finding titles/fingerprints and hunt summaries (record files only, never .scratch or .git), returning hits with kind, ref, path, fields and record.", &["ledger", "search"], &[
        str_pos("text", true),
        str_opt("field", "--field", false),
        bool_flag("findings", "--findings"),
    ], Ann::Read, true),
    tool("policy_show", "zb policy show: print the policy snapshot path, metadata and policy body for a program.", &["policy", "show"], &[
        str_pos("program", true),
    ], Ann::Read, false),
    tool("doctor", "zb doctor: validate the store and print a JSON {errors, warnings, info} report. Unknown finding risk codes are info only. A store with errors is a tool error whose text is that report.", &["doctor"], &[], Ann::Read, true),
    tool("schema", "zb schema: print JSON Schema for finding, program or price-resolution records (all three when recordType is omitted) so a client can build queries without reading Rust or docs.", &["schema"], &[
        str_pos("recordType", false),
    ], Ann::Read, false),
    tool("status", "zb status: open and blocked hunts, findings by state, recent submissions, stale gates and the payout gate, as JSON.", &["status"], &[
        str_opt("since", "--since", false),
    ], Ann::Read, true),
    tool("agent_status", "zb agent status: upsert the caller's presence - agent name, machine, session, project, the lanes it holds and its state (busy/idle/paused) - stamping last_seen now and keeping first_seen across reports. machine is required here: the MCP server may run on another host than the agent, so the caller must name its machine. Fields omitted from a report keep their stored value. Returns the stored record as JSON. Readers (/api/agents) flip an entry to offline once last_seen is older than the offline timeout, so a plugin reports this every ~30s and on state change.", &["agent", "status"], &[
        str_opt("agent", "--agent", true),
        str_opt("machine", "--machine", true),
        str_opt("session", "--session", false),
        str_opt("project", "--project", false),
        str_multi("lane", "--lane"),
        str_opt("state", "--state", false),
    ], Ann::WriteIdempotent, true),
    tool("agent_events", "zb agent events: poll the addressed event channel for one agent and ack what it has processed. agent names the caller (like agent_status: one MCP server may host several agents) and only that agent's events are returned. Returns JSON {agent, cursor, acked_through, events, next_cursor, latest_cursor}; each event is {seq, kind, payload, created_at, acked_at}. cursor is the last seq already seen (default 0): events at or below it, or already acked, are not returned, and unacked events are redelivered until ack=N acknowledges everything up to seq N. Every poll also scans lane claims and enqueues exactly one claim_expiring event per claim warning window min(ttl/4, 900s), so the poller is the producer and a restart loses nothing. A successful lane claim also enqueues one assignment event for the claiming agent, deduped by claim identity. Events are retained 7 days; a cursor older than retention is an error, not a silent skip.", &["agent", "events"], &[
        str_opt("agent", "--agent", true),
        int_opt_nodefault("cursor", "--cursor"),
        int_opt_nodefault("ack", "--ack"),
        int_opt_nodefault("limit", "--limit"),
    ], Ann::WriteIdempotent, true),
    tool("gc_plan", "zb gc plan: read-only garbage-collection plan (duplicate groups, terminal sweep candidates, clone groups, regenerable cache dirs) as JSON; writes nothing. gc dedup and gc sweep are CLI-only operator commands with no MCP twin.", &["gc", "plan"], &[
        int_opt_nodefault("minBytes", "--min-bytes"),
        int_opt_nodefault("retentionDays", "--retention-days"),
        str_opt("finding", "--finding", false),
        str_opt("hunt", "--hunt", false),
    ], Ann::Read, true),
    tool("gc_register", "zb gc register: upsert one cache-clone registry entry (mirror/worktree) in <cache>/registry.json (schema v1, atomic write); stores the remote as given plus its normalized remote_hash, head, owners, last_use=today, pinned/pin_reason. Re-registering by path updates head/last_use and preserves an existing pin unless unpin=true. Invalid registry files fail closed and are never overwritten.", &["gc", "register"], &[
        str_opt("path", "--path", true),
        str_opt("kind", "--kind", true),
        str_opt("remote", "--remote", true),
        str_opt("head", "--head", false),
        str_opt("ownerHunt", "--owner-hunt", false),
        str_opt("ownerProgram", "--owner-program", false),
        bool_flag("pin", "--pin"),
        bool_flag("unpin", "--unpin"),
        str_opt("pinReason", "--pin-reason", false),
    ], Ann::WriteIdempotent, true),
    tool("gc_registry_list", "zb gc registry list: list cache-clone registry entries (path, kind, remote, remote_hash, head, owners, last_use, pinned) as JSON from <cache>/registry.json; an absent registry lists empty. Read-only.", &["gc", "registry", "list"], &[], Ann::Read, true),
    tool("lane_open", "zb lane open: create an open lane <hunt>/<kind> under <store>/lanes/<hunt>/<kind>.json (schema v1, atomic write). Kind is [a-z0-9-]+. focus is a board area slug ([a-z0-9][a-z0-9-]*, max 48, normalised); title is a one-line card title (immutable in the MVP). parts splits the lane into N part lanes (<kind>#i/N) sharing one parent; each part claims independently and the parent rolls up to done when every part is done. sourceEvent is an event name or a JSON object {event, finding, ts}. requires names lanes this one depends on (repeatable, canonicalized to the hunt dir). input records a store-relative file with its sha256 for materialize; output names a store-relative file submit writes back (both repeatable). Prints the record path(s).", &["lane", "open"], &[
        str_pos("hunt", true),
        str_opt("kind", "--kind", true),
        str_opt("focus", "--focus", false),
        str_opt("title", "--title", false),
        int_opt_nodefault("parts", "--parts"),
        str_opt("sourceEvent", "--source-event", false),
        str_opt("priority", "--priority", false),
        str_multi("requires", "--requires"),
        str_multi("input", "--input"),
        str_multi("output", "--output"),
    ], Ann::Write, false),
    tool("lane_list", "zb lane list: the work board, as a JSON array of lane records plus derived fields (program from the hunt, display_state, available, record-derived last_activity_at, expires_in_seconds/expiring for claimed lanes, focus_overlap, parts rollup) and stored focus/title/handoff. All filters compose with AND: kind, hunt, state (stored), agent (claim names the agent, even an expired claim), program (the hunt's program), focus (normalised exact match), available (claimable now), mine (claimed by $ZB_AGENT_ID). Rows sort claimable first (priority high/normal/low, then lane id), the rest by lane id. The text form is 14 fixed tab-separated columns.", &["lane", "list"], &[
        str_opt("kind", "--kind", false),
        str_opt("hunt", "--hunt", false),
        str_opt("state", "--state", false),
        str_opt("agent", "--agent", false),
        str_opt("program", "--program", false),
        str_opt("focus", "--focus", false),
        bool_flag("available", "--available"),
        bool_flag("mine", "--mine"),
    ], Ann::Read, true),
    tool("lane_show", "zb lane show: print one lane record; json=true prints the full record with expires_in_seconds/expiring when claimed. The text form adds program/focus/title/handoff lines when present.", &["lane", "show"], &[
        str_pos("lane", true),
        bool_flag("json", "--json"),
    ], Ann::Read, false),
    tool("lane_load", "zb lane load: per-machine live lane load as rows of {machine, live, working, claimed, expired}. Live claims are split by display state; expired claims are counted apart because their lane is claimable again. A leftover claim on a done/blocked lane is not load. The text form is a header plus one tab-separated row per machine.", &["lane", "load"], &[
        bool_flag("json", "--json"),
    ], Ann::Read, false),
    tool("lane_claim", "zb lane claim: take an exclusive leased claim on a lane for agent (nonce + increasing attempt). A free lane in state open/parked or a lane whose lease expired is claimable; an expired holder is fenced out. focus overwrites the stored board focus ([a-z0-9][a-z0-9-]*, max 48). The claim preserves a handoff note and clears progress/result. ttl is a duration like 2h/30m/90s (default from config lanes.default_ttl_seconds). Prints the claim, as JSON with json=true.", &["lane", "claim"], &[
        str_pos("lane", true),
        str_opt("agent", "--agent", true),
        str_opt("focus", "--focus", false),
        str_opt("ttl", "--ttl", false),
        str_opt("session", "--session", false),
        bool_flag("json", "--json"),
    ], Ann::Write, false),
    tool("lane_heartbeat", "zb lane heartbeat: renew the claim lease for nonce (stale nonce is refused with claim lost (fenced)), optionally recording progress phase/percent/note and correcting the board focus. The first progress heartbeat clears a handoff note; focus-only and lease-only heartbeats leave it. Prints expires_in_seconds and expiring; inside the warning window min(ttl/4, 900s) it warns and appends one expiring event per attempt.", &["lane", "heartbeat"], &[
        str_pos("lane", true),
        str_opt("nonce", "--nonce", true),
        str_opt("focus", "--focus", false),
        str_opt("ttl", "--ttl", false),
        str_opt("phase", "--phase", false),
        int_opt_nodefault("percent", "--percent"),
        str_opt("note", "--note", false),
    ], Ann::Write, false),
    tool("lane_release", "zb lane release: end the claim identified by nonce (stale nonce is refused with claim lost (fenced)) and set the lane outcome done/parked/blocked, or back to open when outcome is omitted. With an outcome the note is stored with the result and any handoff is cleared; without one, progress/result are cleared and a note becomes the card's handoff {note, by, at} for the next holder (no note clears it). The handoff is also projected to lanes/<hunt>/<kind>/handoff.md in the lane dir and removed when cleared; the record stays authoritative.", &["lane", "release"], &[
        str_pos("lane", true),
        str_opt("nonce", "--nonce", true),
        str_opt("outcome", "--outcome", false),
        str_opt("note", "--note", false),
    ], Ann::Write, false),
    tool("lane_materialize", "zb lane materialize: copy the lane's input manifest (store-relative path + sha256) out of the store into to, verifying every hash before writing anything and after each copy. Requires the claim nonce: a stale nonce or an expired lease is refused. Paths must be store-relative and resolve within the store.", &["lane", "materialize"], &[
        str_pos("lane", true),
        str_opt("nonce", "--nonce", true),
        str_opt("to", "--to", true),
    ], Ann::Write, false),
    tool("lane_submit", "zb lane submit: verify the lane's expected outputs from the from directory by hash and write them back into the store atomically under the lane lock, recording each output sha256 in the lane record. Requires the claim nonce: a stale nonce, a hash mismatch, a symlink target or a path outside the store is refused with nothing written.", &["lane", "submit"], &[
        str_pos("lane", true),
        str_opt("nonce", "--nonce", true),
        str_opt("from", "--from", true),
    ], Ann::Write, false),
    tool("lane_stats", "zb lane stats: aggregate lanes/events.jsonl into claims, completions (release outcome done), blocked (release outcome blocked), expired (expire events) and working time (release - claim), optionally grouped by agent, machine, kind or day and filtered to the last since duration (e.g. 7d). Returns a JSON array: this tool always passes --json, so the CLI's table form never appears here.", &["lane", "stats"], &[
        str_opt("since", "--since", false),
        str_opt("groupBy", "--group-by", false),
    ], Ann::Read, true),
    tool("watch_lane", "zb watch lane: block until a claimable lane appears - a lane in state open/parked with no claim, or one whose claim lease expired - then print its record (JSON). kind and hunt filter candidates. Without claim it only reads and waits; claim=true takes the claim atomically on wake with the same nonce/attempt fencing as zb lane claim (agent required, ttl optional), so the call is annotated as a write even though the claim is optional; losing the race to another watcher keeps watching. timeout is a duration; the CLI defaults to 10m but this MCP tool defaults to 60s so a synchronous server is not blocked for long - pass a larger timeout explicitly to wait longer. On timeout it exits with status 8 and no claim.", &["watch", "lane"], &[
        str_opt("kind", "--kind", false),
        str_opt("hunt", "--hunt", false),
        bool_flag("claim", "--claim"),
        str_opt("agent", "--agent", false),
        str_opt("ttl", "--ttl", false),
        str_opt_default("timeout", "--timeout", Def::S("60s")),
    ], Ann::Write, true),
    tool("watch_events", "zb watch events: read lanes/events.jsonl from a byte offset. Without since the offset starts at the end of the log; since must be a line boundary. count stops after N events (0 prints none). follow keeps streaming new events; it requires count here because the MCP server is synchronous and a never-returning call would stall every other call. json prints a JSON array of events when not following; while following the output is the raw JSONL lines.", &["watch", "events"], &[
        int_opt_nodefault("since", "--since"),
        int_opt_nodefault("count", "--count"),
        bool_flag("follow", "--follow"),
    ], Ann::Read, true),
    tool("cvss_score", "zb cvss score: score a CVSS 2.0/3.0/3.1/4.0 vector and print JSON {version, vector, score, severity}; version comes from the vector prefix unless --version is given (it must match).", &["cvss", "score"], &[
        str_opt("vector", "--vector", true),
        str_opt("version", "--version", false),
    ], Ann::Read, false),
    tool("config_show", "zb config show: print the stored config.json as JSON.", &["config", "show"], &[], Ann::Read, false),
    tool("workspace_show", "zb workspace show: print the workspace pointer, store root and installed release.", &["workspace", "show"], &[], Ann::Read, false),
    tool("workspace_check", "zb workspace check: validate workspace links, marker and installed release against the repo. Read-only; problems are reported in the text.", &["workspace", "check"], &[
        str_opt("repo", "--repo", false),
    ], Ann::Read, false),
    tool("init", "zb init: create or repair the store layout and workspace links. Managed links are re-rendered and stale managed links removed; unmanaged files are left alone. Replaces workspace symlinks and overwrites the workspace marker; rollback=true repoints configs/current at the previous release, removes stale workspace links and rewrites rendered files.", &["init"], &[
        str_pos("dir", false),
        bool_flag("rollback", "--rollback"),
    ], Ann::DestructiveWrite, false),
    tool("platform_add", "zb platform add: create a platform record.", &["platform", "add"], &[
        str_pos("id", true),
        str_opt("name", "--name", true),
        str_opt("url", "--url", false),
    ], Ann::Write, false),
    tool("vendor_add", "zb vendor add: create a vendor record; each domain entry repeats --domain.", &["vendor", "add"], &[
        str_pos("id", true),
        str_opt("name", "--name", true),
        str_multi("domain", "--domain"),
    ], Ann::Write, false),
    tool("vendor_set", "zb vendor set: set key=value fields on a vendor record.", &["vendor", "set"], &[
        str_pos("id", true),
        kv_field("kv", true),
    ], Ann::WriteIdempotent, false),
    tool("program_add", "zb program add: create a program record from a platform/handle ref.", &["program", "add"], &[
        str_pos("ref", true),
        str_opt("name", "--name", false),
        str_opt("vendor", "--vendor", false),
        str_opt("url", "--url", false),
        str_opt("policyUrl", "--policy-url", false),
        str_opt("state", "--state", false),
    ], Ann::Write, false),
    tool("program_set", "zb program set: set key=value fields on a program record. An optional --reason is recorded in the event; changing to state=ineligible requires one.", &["program", "set"], &[
        str_pos("ref", true),
        kv_field("kv", true),
        str_opt("reason", "--reason", false),
    ], Ann::Write, false),
    tool("program_repo_check", "zb program repo-check: pre-lane repository eligibility from the program's machine-readable scope rows (archived, excluded_assets, submission=false) plus the live GitHub archived/disabled/private flags. Read-only network call to api.github.com unless offline=true. Exit 0 eligible, 1 ineligible, 2 unknown.", &["program", "repo-check"], &[
        str_pos("repo", true),
        str_opt("program", "--program", true),
        bool_flag("offline", "--offline"),
        bool_flag("json", "--json"),
    ], Ann::Read, false),
    tool("hunt_add", "zb hunt add: create a hunt for a program. A leading YYYY-MM-DD- in the slug is stripped once before the hunt date is prefixed.", &["hunt", "add"], &[
        str_pos("slug", true),
        str_opt("program", "--program", true),
        str_opt("date", "--date", false),
        str_opt("batch", "--batch", false),
        str_opt("asset", "--asset", false),
        str_opt("pin", "--pin", false),
        str_opt("state", "--state", false),
    ], Ann::Write, false),
    tool("hunt_set", "zb hunt set: set key=value fields on a hunt record.", &["hunt", "set"], &[
        str_pos("ref", true),
        kv_field("kv", true),
    ], Ann::Write, false),
    tool("hunt_link", "zb hunt link: link a finding into a hunt.", &["hunt", "link"], &[
        str_pos("hunt", true),
        str_pos("finding", true),
    ], Ann::Write, false),
    tool("finding_new", "zb finding new: create a finding at a platform/handle/slug path.", &["finding", "new"], &[
        str_pos("path", true),
        str_opt("title", "--title", true),
        str_opt("hunt", "--hunt", false),
        str_opt("state", "--state", false),
        str_opt("asset", "--asset", false),
    ], Ann::Write, false),
    tool("finding_git_init", "zb finding git-init: create or repair the finding git repo tracking FORM.md, NOTES.md and POC.mp4; safe to rerun.", &["finding", "git-init"], &[
        str_pos("ref", true),
    ], Ann::Write, false),
    tool("finding_commit", "zb finding commit: stage the finding git whitelist and commit with fixed identity; title defaults from kind (--title overrides text after the enforced prefix), body is code-generated provenance (kind, finding ref, form-pin, staged files, round) plus optional note line.", &["finding", "commit"], &[
        str_pos("ref", true),
        str_opt("kind", "--kind", true),
        int_opt_nodefault("round", "--round"),
        str_opt("title", "--title", false),
        str_opt("note", "--note", false),
    ], Ann::Write, false),
    tool("finding_sync_setup", "zb finding sync-setup: clone or add the authenticated /git/ endpoint remote for a finding (origin from --url, server.origin, or server.bind/port), verify reachability via ls-remote, fetch, persist the zb credential helper in the finding repo, and print ahead/behind counts. Requires a saved credential for the origin (zb auth login).", &["finding", "sync-setup"], &[
        str_pos("ref", true),
        str_opt("url", "--url", false),
        str_opt("remoteName", "--remote-name", false),
    ], Ann::Write, false),
    tool("finding_attach", "zb finding attach: link files into the finding attachments/ directory as relative symlinks (gitignored); idempotent, never repoints an existing link.", &["finding", "attach"], &[
        str_pos("ref", true),
        kv_field("files", true),
    ], Ann::WriteIdempotent, false),
    tool("finding_set", "zb finding set: set key=value fields on a finding record. For CVSS findings set severity.type=cvss with severity.version and severity.vector (validated and canonicalized; score and level are derived, never hand-set), or the legacy severity_type=cvss-<version> with cvss_vector=<vector>.", &["finding", "set"], &[
        str_pos("ref", true),
        kv_field("kv", true),
    ], Ann::Write, false),
    tool("ledger_add", "zb ledger add: append a ledger entry for a target and verdict (verdict: finding, rejected, duplicate, provisional, partial, escalated, not_escalated). json is a JSON object merged into the ledger record. Returns the created entry as JSON: {id, ts, record}; id is the store row id (SQLite seq) for the store read API, ts is the record timestamp, record is the stored record. The ledger.jsonl:N refs printed by search and doctor are file ordinals and can differ from id once rows are removed.", &["ledger", "add"], &[
        str_opt("target", "--target", true),
        str_opt("verdict", "--verdict", true),
        str_opt("component", "--component", false),
        str_opt("entry", "--entry", false),
        str_opt("sink", "--sink", false),
        str_opt("rootCause", "--root-cause", false),
        str_opt("cwe", "--cwe", false),
        str_opt("impact", "--impact", false),
        str_opt("prereqs", "--prereqs", false),
        str_opt("reason", "--reason", false),
        str_opt("program", "--program", false),
        str_opt("finding", "--finding", false),
        str_opt("hunt", "--hunt", false),
        str_opt("source", "--source", false),
        json_field("json"),
    ], Ann::Write, false),
    tool("policy_fetch", "zb policy fetch: fetch a program policy snapshot over the network and update the program record.", &["policy", "fetch"], &[
        str_pos("program", true),
        str_opt("url", "--url", false),
    ], Ann::OpenWorldWrite, false),
    gate_tool("gate_check", "zb gate check: check a program, optionally bound to one asset, and record the verdict on the program (gate state and checked_at) plus a gate_check event, so this mutates despite the name. PASS, BLOCKED and RULED_OUT are successful tool results. maxAgeDays defaults to 30. assetFrom binds the check to the asset recorded on a finding or hunt, as 'finding:<ref>' or 'hunt:<ref>'; zb resolves it in code and fails before recording anything when the ref is missing, its asset is empty or null, or asset disagrees with it.", &["gate", "check"], &[
        str_pos("program", true),
        str_opt("asset", "--asset", false),
        str_opt("assetFrom", "--asset-from", false),
        int_opt("maxAgeDays", "--max-age-days", Def::I(30)),
    ]),
    tool("check_finding", "zb check finding: lint a finding FORM.md (B1/B2/B5-B9 plus stage-view drift B12/B13/B14/B18 and video B21 warnings; a warning is justified by a '- B<n>: <reason>' bullet under '## Lint justifications' in NOTES.md). Clean or fully justified is a successful result; any unjustified warning is a tool error listing the warnings.", &["check", "finding"], &[
        str_pos("ref", true),
    ], Ann::Read, false),
    tool("compliance_set", "zb compliance set: write one compliance row and/or the verdict (statuses PASS, PASS_NOTE, FLAG, NA; stored PASS_NOTE is the checklist PASS (note)). First write scaffolds version 1 with all 27 rows; re-renders 10_HUNTER_COMPLIANCE.md and updates compliance.view_sha256 in the same operation.", &["compliance", "set"], &[
        str_pos("ref", true),
        int_opt_nodefault("n", "--n"),
        str_opt("status", "--status", false),
        str_opt("evidence", "--evidence", false),
        str_opt("checkedAt", "--checked-at", false),
        str_opt("verdict", "--verdict", false),
        int_opt_nodefault("version", "--version"),
    ], Ann::Write, false),
    tool("report_set", "zb report set: write hunter report record fields; first write requires the complete 8-field fingerprint (target, component, entryPoint, sink, rootCause, cwe, impact, prerequisites). Re-renders 10_HUNTER_REPORT.md and updates report.view_sha256.", &["report", "set"], &[
        str_pos("ref", true),
        str_opt("target", "--target", false),
        str_opt("component", "--component", false),
        str_opt("entryPoint", "--entry-point", false),
        str_opt("sink", "--sink", false),
        str_opt("rootCause", "--root-cause", false),
        str_opt("cwe", "--cwe", false),
        str_opt("impact", "--impact", false),
        str_opt("prerequisites", "--prerequisites", false),
        str_opt("affectedVersion", "--affected-version", false),
        str_opt("classification", "--classification", false),
        str_opt("duplicateSearch", "--duplicate-search", false),
        str_opt("remediation", "--remediation", false),
        str_opt("negativeControls", "--negative-controls", false),
        str_opt("limitations", "--limitations", false),
    ], Ann::Write, false),
    tool("poc_set", "zb poc set: create or update the poc block. First write requires tier, verdict, versionDigest, sectionsFile (JSON object with the 9 section texts) and checklistFile (JSON array of 7 items). Asset is taken from the finding. Re-renders 30_POC.md/30_POC_RECEIPT.md and updates poc.view_sha256.", &["poc", "set"], &[
        str_pos("ref", true),
        str_opt("tier", "--tier", false),
        str_opt("verdict", "--verdict", false),
        str_opt("versionDigest", "--version-digest", false),
        str_opt("sectionsFile", "--sections-file", false),
        str_opt("checklistFile", "--checklist-file", false),
        str_multi("evidence", "--evidence"),
        str_multi("deviations", "--deviation"),
    ], Ann::Write, false),
    tool("poc_section", "zb poc section: replace one poc section text (--section NAME with exactly one of --text or --file). Requires an existing poc block. Re-renders the poc views and updates poc.view_sha256.", &["poc", "section"], &[
        str_pos("ref", true),
        str_opt("section", "--section", true),
        str_opt("text", "--text", false),
        str_opt("file", "--file", false),
    ], Ann::Write, false),
    tool("poc_checklist", "zb poc checklist: set one poc checklist item (--n 1-7, --status pass|NA|fail, optional --evidence). Re-renders the poc views and updates poc.view_sha256; PASS verdicts with a fail item are rejected.", &["poc", "checklist"], &[
        str_pos("ref", true),
        int_req("n", "--n"),
        str_opt("status", "--status", true),
        str_opt("evidence", "--evidence", false),
    ], Ann::Write, false),
    tool("poc_verdict", "zb poc verdict: set the poc verdict (and optionally tier/versionDigest). PASS is rejected with a fail checklist item or tier needs_validation. Re-renders the poc views and updates poc.view_sha256.", &["poc", "verdict"], &[
        str_pos("ref", true),
        str_opt("verdict", "--verdict", true),
        str_opt("tier", "--tier", false),
        str_opt("versionDigest", "--version-digest", false),
    ], Ann::Write, false),
    tool("receipt_set", "zb receipt set: write the draft receipt judgment fields (guidelineScore like 18/18, deviations, flags) and snapshot the FORM pin (commit when FORM is committed+clean, else sha256). Re-renders 60_DRAFTER_RECEIPT.md and updates draft_receipt.view_sha256.", &["receipt", "set"], &[
        str_pos("ref", true),
        str_opt("guidelineScore", "--guideline-score", false),
        str_multi("deviations", "--deviation"),
        str_multi("flags", "--flag"),
    ], Ann::Write, false),
    tool("stages_generate", "zb stages generate: re-render every generated stage view present on a finding (.scratch/stages/, plus .scratch/video/video-commands.txt for video) and update the stored view_sha256 fields. Does not refresh the draft receipt pin snapshot; re-run zb receipt set for that.", &["stages", "generate"], &[
        str_pos("ref", true),
    ], Ann::WriteIdempotent, false),
    tool("evidence_package", "zb evidence package: build the deterministic evidence zip for a finding from its .scratch/evidence directory (sorted entries, SHA256SUMS.txt, fixed 1980 mtimes, stored entries) plus a .sha256 sidecar.", &["evidence", "package"], &[
        str_pos("ref", true),
    ], Ann::Write, false),
    tool("evidence_check", "zb evidence check: recompute the evidence zip hash against its sidecar and SHA256SUMS against the evidence directory; stale or mismatched bundles are tool errors naming the artifact.", &["evidence", "check"], &[
        str_pos("ref", true),
    ], Ann::Read, false),
    tool("video_set", "zb video set: create or replace the structured video block from a JSON file (fromFile, or '-' for stdin; form_pin is captured at write time) and/or update receipt duration/frame count on an existing block. Run/send commands are validated against FORM.md steps (scripted_exceptions cover vendor entrypoints, interpreter and -c/-e/-m inline forms, and env/sudo-prefixed script runs). Re-renders 40_VIDEO_SCRIPT.md, .scratch/video/video-commands.txt and 40_VIDEO_RECEIPT.md and updates video.view_sha256.", &["video", "set"], &[
        str_pos("ref", true),
        str_opt("fromFile", "--from-file", false),
        int_opt_nodefault("durationS", "--duration-s"),
        int_opt_nodefault("frameCount", "--frame-count"),
    ], Ann::Write, false),
    tool("finding_video_check", "zb finding video-check: assert the recorded take at .scratch/video/final.mp4 (1920x1080, 15 fps, h264, yuv420p, no audio, 20-60s, under 10000000 bytes, frames == round(duration*15) tolerance 1, full ffmpeg decode clean, POC.mp4 symlink exactly .scratch/video/final.mp4) and compare duration/frame count to the video block when set. Missing ffprobe/ffmpeg is a tool error, never a pass.", &["finding", "video-check"], &[
        str_pos("ref", true),
    ], Ann::Read, false),
    tool("finding_notify_check", "zb finding notify-check: read-only notify eligibility gate. Passes only when the finding state is a post-PoC one (poc_verified, verified, draft, reportable), the poc block verdict is PASS (case-insensitive), the latest video-review round (highest numeric dir under .scratch/video/review/, any 'Verdict: ...' line in REVIEW.md) is PASS, and the program event log has no prior notify event for this finding+round (exact-round matching only; roundless legacy events never block). Prints PASS with the round; blockers are named. Optional round must equal the latest round.", &["finding", "notify-check"], &[
        str_pos("ref", true),
        int_opt_nodefault("round", "--round"),
    ], Ann::Read, false),
    tool("finding_notify_record", "zb finding notify-record: re-runs the same eligibility gate as finding_notify_check and, on pass, appends exactly one dedup notify event (data carries finding ref + round) to the program event log. Sequence: notify-check, send via the notify plugin (outside zb), then notify-record; a prior notify for the same round refuses and appends nothing. --sent records a notification that was already sent: it skips the eligibility gate but still refuses a duplicate round.", &["finding", "notify-record"], &[
        str_pos("ref", true),
        int_opt_nodefault("round", "--round"),
        bool_flag("sent", "--sent"),
    ], Ann::Write, false),
    tool("import_policies", "zb import policies: create or update program records from a directory of policy JSON files; platform defaults to hackerone.", &["import", "policies"], &[
        str_pos("dir", true),
        str_opt_default("platform", "--platform", Def::S("hackerone")),
    ], Ann::Write, false),
    tool("import_records", "zb import records: migrate records from a JSONL file. Annotated destructive even for dryRun=true (annotations are static); conflicts abort the run unless update=true. With update, a record whose program has local events newer than the import file's newest event, or a file modified after the import file was written, is a conflict unless force=true.", &["import", "records"], &[
        str_pos("file", true),
        str_opt("srcRoot", "--src-root", false),
        bool_flag("update", "--update"),
        bool_flag("force", "--force"),
        bool_flag("dryRun", "--dry-run"),
    ], Ann::DestructiveWrite, true),
    tool("config_set", "zb config set: set editable config keys from key=value pairs (workspace is managed by zb init and zb workspace move).", &["config", "set"], &[
        kv_field("kv", true),
    ], Ann::WriteIdempotent, false),
    tool("workspace_move", "zb workspace move: re-render the installed release for a new workspace directory.", &["workspace", "move"], &[
        str_pos("dir", true),
    ], Ann::Write, false),
    tool("wiki_status", "zb wiki status: report the external wiki clone (present, absolute path, commit, remote, dirty, markdown file count) as JSON. An absent clone reports present=false and succeeds; run wiki_init to clone.", &["wiki", "status"], &[], Ann::Read, true),
    tool("wiki_init", "zb wiki init: clone the upstream vulnerability-class wiki into the cache if absent (network); idempotent — an existing clone only reports status. A failed clone leaves no partial directory.", &["wiki", "init"], &[], Ann::OpenWorldWrite, true),
    tool("wiki_pull", "zb wiki pull: fast-forward the wiki clone (git pull --ff-only over the network); refuses when the clone is absent or dirty, never forces.", &["wiki", "pull"], &[], Ann::OpenWorldWrite, true),
    tool("wiki_list", "zb wiki list: list clone markdown files as a JSON array of {slug, path, category} (root files have category class). An absent clone returns an empty array with a stderr hint to run wiki_init.", &["wiki", "list"], &[], Ann::Read, true),
    tool("wiki_show", "zb wiki show: print one wiki file verbatim, addressed by slug (filename without .md, lowercased, spaces as '-') or by clone-relative path. Absolute paths, '..' segments and symlink escapes are refused.", &["wiki", "show"], &[
        str_pos("target", true),
    ], Ann::Read, false),
    tool("wiki_search", "zb wiki search: case-insensitive substring search over clone markdown; prints path:line:match lines (long lines truncated), capped at 100 matches with a total-count note.", &["wiki", "search"], &[
        str_pos("query", true),
    ], Ann::Read, false),
    tool("wiki_note_add", "zb wiki note add: append a timestamped own-words bullet to <store>/wiki-notes/<slug>.md (created on demand).", &["wiki", "note", "add"], &[
        str_pos("slug", true),
        str_opt("text", "--text", true),
    ], Ann::Write, true),
    tool("wiki_note_list", "zb wiki note list: list own-words wiki notes as a JSON array of {slug, path}.", &["wiki", "note", "list"], &[], Ann::Read, true),
    tool("wiki_note_show", "zb wiki note show: print one own-words wiki note verbatim.", &["wiki", "note", "show"], &[
        str_pos("slug", true),
    ], Ann::Read, false),
    tool("wiki_note_remove", "zb wiki note remove: delete one own-words wiki note file; a missing note is an error.", &["wiki", "note", "remove"], &[
        str_pos("slug", true),
    ], Ann::DestructiveWrite, true),
    tool("mcp_connect", "zb mcp connect: register this zb binary as a suffixed zb-<hash> local MCP server under mcp.servers in the workspace project OpenCode config (<workspace>/.opencode/opencode.json; set workspace to override the server process working directory; locked direct idempotent write preserving other keys and non-zb servers and pruning stale zb entries; the global OpenCode config is never written; pins ZUBUG_DATA to the resolved store), then verify with opencode mcp list in the workspace when opencode is on PATH. Set remote (ssh destination) and remoteStore (store path on that host, both required together) to register an ssh-wrapped command against a store on another host instead. Set http (http://host:port of a zb serve endpoint) to register a stdio proxy instead: the entry runs zb mcp proxy --url <url>, reads the credential saved by zb auth login, and forwards to the HTTP MCP endpoint, so no token is written to the OpenCode config. Returns JSON {config, server, command, store or url, verified, verify}.", &["mcp", "connect"], &[
        str_opt("remote", "--remote", false),
        str_opt("remoteStore", "--remote-store", false),
        str_opt("http", "--http", false),
        str_opt("workspace", "--workspace", false),
    ], Ann::WriteIdempotent, true),
    tool("auth_status", "zb auth status: report saved client credentials per server origin (never the token itself) as JSON {credentials_file, servers[{url, saved, saved_at}]}, optionally filtered to one --url. The credential lives at 0600 under the user config dir; zb auth login/logout and auth git-credential are CLI-only commands with no MCP twin.", &["auth", "status"], &[
        str_opt("url", "--url", false),
    ], Ann::Read, true),
];

fn annotations_json(ann: Ann) -> Value {
    match ann {
        Ann::Read => {
            json!({"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false})
        }
        Ann::Write => {
            json!({"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false})
        }
        Ann::WriteIdempotent => {
            json!({"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false, "idempotentHint": true})
        }
        Ann::OpenWorldWrite => {
            json!({"readOnlyHint": false, "destructiveHint": false, "openWorldHint": true})
        }
        Ann::DestructiveWrite => {
            json!({"readOnlyHint": false, "destructiveHint": true, "openWorldHint": false})
        }
    }
}

fn property_json(field: &Field) -> Value {
    let mut obj = Map::new();
    match field.kind {
        Kind::Str => {
            obj.insert("type".to_string(), json!("string"));
        }
        Kind::Bool => {
            obj.insert("type".to_string(), json!("boolean"));
        }
        Kind::StrArray => {
            obj.insert("type".to_string(), json!("array"));
            obj.insert("items".to_string(), json!({"type": "string"}));
        }
        Kind::Int => {
            obj.insert("type".to_string(), json!("integer"));
        }
        Kind::JsonObject => {
            obj.insert("type".to_string(), json!("object"));
            obj.insert(
                "description".to_string(),
                json!("JSON object merged into the record"),
            );
        }
    }
    match field.default {
        Some(Def::S(s)) => {
            obj.insert("default".to_string(), json!(s));
        }
        Some(Def::I(n)) => {
            obj.insert("default".to_string(), json!(n));
        }
        None => {}
    }
    Value::Object(obj)
}

fn schema_json(tool: &Tool) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_string(), json!("object"));
    if !tool.fields.is_empty() {
        let mut properties = Map::new();
        for field in tool.fields {
            properties.insert(field.name.to_string(), property_json(field));
        }
        schema.insert("properties".to_string(), Value::Object(properties));
        let required: Vec<Value> = tool
            .fields
            .iter()
            .filter(|f| f.required)
            .map(|f| json!(f.name))
            .collect();
        if !required.is_empty() {
            schema.insert("required".to_string(), Value::Array(required));
        }
    }
    schema.insert("additionalProperties".to_string(), json!(false));
    Value::Object(schema)
}

fn tools_json() -> Value {
    Value::Array(
        TOOLS
            .iter()
            .map(|tool| {
                let mut obj = Map::new();
                obj.insert("name".to_string(), json!(tool.name));
                obj.insert("description".to_string(), json!(tool.description));
                obj.insert("inputSchema".to_string(), schema_json(tool));
                obj.insert("annotations".to_string(), annotations_json(tool.annotations));
                if let Some(uri) = tool.ui_resource_uri {
                    obj.insert(
                        "_meta".to_string(),
                        json!({"ui": {"resourceUri": uri}}),
                    );
                }
                Value::Object(obj)
            })
            .collect(),
    )
}

fn int_value(v: &Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    if let Some(u) = v.as_u64() {
        return i64::try_from(u).ok();
    }
    let f = v.as_f64()?;
    if f.fract() == 0.0 && f >= i64::MIN as f64 && f <= i64::MAX as f64 {
        Some(f as i64)
    } else {
        None
    }
}

fn validate_args(tool: &Tool, args: &Map<String, Value>) -> Result<(), ()> {
    for (key, value) in args {
        if value.is_null() {
            continue;
        }
        let Some(field) = tool.fields.iter().find(|f| f.name == key.as_str()) else {
            return Err(());
        };
        let ok = match field.kind {
            Kind::Str => value.is_string(),
            Kind::Bool => value.is_boolean(),
            Kind::StrArray => value
                .as_array()
                .map(|items| items.iter().all(|item| item.is_string()))
                .unwrap_or(false),
            Kind::Int => int_value(value).is_some(),
            Kind::JsonObject => value.is_object(),
        };
        if !ok {
            return Err(());
        }
        // The child pre-scans all argv for --root (later occurrence wins),
        // and its leaf parser treats leading-dash positionals as flags.
        // Reject both shapes in emitted tokens. Option values are consumed
        // verbatim by the leaf parser, so they are only checked for --root.
        let tokens: Vec<&str> = match field.kind {
            Kind::Str => vec![value.as_str().unwrap_or_default()],
            Kind::StrArray => value
                .as_array()
                .map(|items| items.iter().filter_map(|item| item.as_str()).collect())
                .unwrap_or_default(),
            _ => vec![],
        };
        let positional_slot = matches!(field.mode, Mode::Positional | Mode::Kv);
        for token in tokens {
            if token == "--root" || token.starts_with("--root=") {
                return Err(());
            }
            if positional_slot && token.starts_with('-') {
                return Err(());
            }
        }
    }
    Ok(())
}

/// The CLI token a caller must supply for a field: the flag, or the
/// positional name.
fn field_label(field: &Field) -> String {
    match field.mode {
        Mode::Option(flag) | Mode::Flag(flag) | Mode::Multi(flag) | Mode::JsonOption(flag) => {
            flag.to_string()
        }
        Mode::Positional | Mode::Kv => field.name.to_string(),
    }
}

/// Required fields the call omitted. The CLI enforces the same flags, but
/// the MCP server validates first so a tool whose schema marks a field
/// required never reaches the CLI with it missing.
fn missing_required(tool: &Tool, args: &Map<String, Value>) -> Vec<String> {
    tool.fields
        .iter()
        .filter(|field| field.required)
        .filter(|field| args.get(field.name).map(Value::is_null).unwrap_or(true))
        .map(field_label)
        .collect()
}

fn scalar_string(field: &Field, value: &Value) -> String {
    match field.kind {
        Kind::Int => int_value(value).map(|n| n.to_string()).unwrap_or_default(),
        _ => value.as_str().unwrap_or_default().to_string(),
    }
}

fn build_argv(tool: &Tool, args: &Map<String, Value>, root: Option<&str>) -> Vec<String> {
    let mut argv: Vec<String> = vec![];
    for token in tool.prefix {
        argv.push(token.to_string());
    }
    for field in tool.fields {
        let Some(value) = args.get(field.name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        match field.mode {
            Mode::Positional => argv.push(scalar_string(field, value)),
            Mode::Option(flag) => {
                argv.push(flag.to_string());
                argv.push(scalar_string(field, value));
            }
            Mode::Flag(flag) => {
                if value.as_bool().unwrap_or(false) {
                    argv.push(flag.to_string());
                }
            }
            Mode::Multi(flag) => {
                if let Some(items) = value.as_array() {
                    for item in items {
                        argv.push(flag.to_string());
                        argv.push(item.as_str().unwrap_or_default().to_string());
                    }
                }
            }
            Mode::Kv => {
                if let Some(items) = value.as_array() {
                    for item in items {
                        argv.push(item.as_str().unwrap_or_default().to_string());
                    }
                }
            }
            Mode::JsonOption(flag) => {
                argv.push(flag.to_string());
                argv.push(serde_json::to_string(value).unwrap_or_default());
            }
        }
    }
    if tool.force_json {
        argv.push("--json".to_string());
    }
    // Appended last: the child's --root pre-scan lets the later value win,
    // so the operator-pinned store beats any tool argument token.
    if let Some(root) = root {
        if !root.is_empty() {
            argv.push("--root".to_string());
            argv.push(root.to_string());
        }
    }
    argv
}

fn resources_list_result() -> Value {
    json!({
        "resources": [{
            "uri": UI_RESOURCE_URI,
            "name": "ZuBug findings review",
            "description": "Interactive findings candidate list with Choose & review and Look for more actions backed by the finding_review tool.",
            "mimeType": UI_RESOURCE_MIME,
        }]
    })
}

fn handle_resources_read(params: Option<&Value>) -> Result<Value, (i64, String)> {
    let raw_uri = params
        .and_then(|p| p.as_object())
        .and_then(|p| p.get("uri"));
    let uri = match raw_uri {
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
        None => "undefined".to_string(),
    };
    if uri != UI_RESOURCE_URI {
        return Err((-32002, format!("Resource not found: {}", uri)));
    }
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": UI_RESOURCE_MIME,
            "text": ui_resource_text(),
        }]
    }))
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn result_response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn json_text_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(|v| v.as_str()).unwrap_or("")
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
    let band = if lo.as_f64() == hi.as_f64() {
        format!("{}{}", currency, lo)
    } else {
        format!("{}{}–{}", currency, lo, hi)
    };
    format!("{}{}", band, tier)
}

fn review_summary_text(payload: &Value) -> String {
    let query = payload.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let total = payload.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
    let shown = payload.get("shown").and_then(|v| v.as_u64()).unwrap_or(0);
    let items = payload
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut lines: Vec<String> = vec![];
    if items.is_empty() {
        lines.push(if query.is_empty() {
            format!("No ZuBug findings candidates ({} ready).", total)
        } else {
            format!(
                "No ZuBug findings candidates match \"{}\" ({} ready).",
                query, total
            )
        });
        return lines.join("\n");
    }
    lines.push(format!(
        "ZuBug findings candidates{}: showing {} of {}.",
        if query.is_empty() {
            String::new()
        } else {
            format!(" for \"{}\"", query)
        },
        shown,
        total
    ));
    for (index, item) in items.iter().enumerate() {
        let severity = match item.get("severityScore").filter(|v| v.is_number()) {
            Some(score) => format!("{} {}", json_text_field(item, "severityLabel"), score),
            None => json_text_field(item, "severityLabel").to_string(),
        };
        lines.push(format!(
            "{}. [{}] {} — {} · {} · severity {} · payout {}",
            index + 1,
            json_text_field(item, "ref"),
            json_text_field(item, "title"),
            json_text_field(item, "program"),
            json_text_field(item, "state"),
            severity,
            review_band_text(item)
        ));
    }
    lines.join("\n")
}

fn call_tool(
    tool: &Tool,
    args: &Map<String, Value>,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
) -> Result<Value, (i64, String)> {
    let missing = missing_required(tool, args);
    if !missing.is_empty() {
        return Ok(json!({
            "content": [{"type": "text", "text": format!("the following arguments are required: {}", missing.join(", "))}],
            "isError": true
        }));
    }
    let mut argv = build_argv(tool, args, root);
    bound_blocking_argv(tool, &mut argv);
    let output = executor.run(tool.name, &argv).map_err(|msg| {
        if !msg.is_empty() {
            eprintln!("{}", msg);
        }
        (-32603_i64, "Internal error".to_string())
    })?;
    let code = output.code;
    let stdout_text = output.stdout;
    let stderr_text = output.stderr;
    let is_error =
        if tool.is_gate && (code == 0 || code == 2 || code == 3) && !stdout_text.is_empty() {
            false
        } else {
            code != 0
        };
    let text = if !is_error {
        if stderr_text.is_empty() {
            stdout_text.clone()
        } else if stdout_text.is_empty() {
            format!("[stderr]\n{}", stderr_text)
        } else {
            format!("{}[stderr]\n{}", stdout_text, stderr_text)
        }
    } else if !stderr_text.is_empty() && !stdout_text.is_empty() {
        format!("{}[stdout]\n{}", stderr_text, stdout_text)
    } else if !stderr_text.is_empty() {
        stderr_text.clone()
    } else {
        stdout_text.clone()
    };
    if tool.structured_output {
        if is_error {
            return Ok(json!({"content": [{"type": "text", "text": text}], "isError": true}));
        }
        let parsed = match serde_json::from_str::<Value>(&stdout_text) {
            Ok(value) if value.is_object() => value,
            Ok(_) => {
                return Ok(json!({
                    "content": [{"type": "text", "text": "finding review returned a non-object JSON value"}],
                    "isError": true
                }))
            }
            Err(e) => {
                let message = if stderr_text.is_empty() {
                    format!("finding review returned invalid JSON: {}", e)
                } else {
                    format!(
                        "finding review returned invalid JSON: {}\n[stderr]\n{}",
                        e, stderr_text
                    )
                };
                return Ok(json!({
                    "content": [{"type": "text", "text": message}],
                    "isError": true
                }));
            }
        };
        let summary = review_summary_text(&parsed);
        return Ok(json!({
            "content": [{"type": "text", "text": summary}],
            "structuredContent": parsed,
            "isError": false
        }));
    }
    Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
}

fn handle_tools_call(
    params: Option<&Value>,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
) -> Result<Value, (i64, String)> {
    let Some(params) = params.and_then(|p| p.as_object()) else {
        return Err((-32602, "Invalid params".to_string()));
    };
    let Some(name) = params.get("name").and_then(|n| n.as_str()) else {
        return Err((-32602, "Invalid params".to_string()));
    };
    let empty = Map::new();
    let args = match params.get("arguments") {
        None => &empty,
        Some(Value::Object(obj)) => obj,
        Some(_) => return Err((-32602, "Invalid params".to_string())),
    };
    let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
        return Err((-32602, format!("Unknown tool: {}", name)));
    };
    if validate_args(tool, args).is_err() {
        return Err((-32602, "Invalid params".to_string()));
    }
    bound_blocking_args(tool, args)?;
    call_tool(tool, args, root, executor)
}

/// The MCP server is synchronous: a tool that never returns stalls every
/// other call. The watch twins are the only blocking tools, so bound them:
/// following the event log needs a count, and the lane watcher gets a short
/// default timeout instead of the CLI's ten minutes.
fn bound_blocking_args(tool: &Tool, args: &Map<String, Value>) -> Result<(), (i64, String)> {
    let following = args
        .get("follow")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let unbounded = args.get("count").map(|v| v.is_null()).unwrap_or(true);
    if tool.name == "watch_events" && following && unbounded {
        return Err((
            -32602,
            "Invalid params: watch_events follow=true needs count (the MCP server is synchronous)"
                .to_string(),
        ));
    }
    Ok(())
}

fn bound_blocking_argv(tool: &Tool, argv: &mut Vec<String>) {
    if tool.name == "watch_lane" && !argv.iter().any(|token| token == "--timeout") {
        argv.push("--timeout".to_string());
        argv.push("60s".to_string());
    }
}

fn valid_request_id(value: Option<&Value>) -> Option<Value> {
    match value {
        Some(v @ Value::String(_)) => Some(v.clone()),
        Some(v @ Value::Number(_)) if v.is_i64() || v.is_u64() => Some(v.clone()),
        _ => None,
    }
}

pub fn handle_value(value: Value, root: Option<&str>, executor: &dyn ToolExecutor) -> Option<Value> {
    let Some(obj) = value.as_object() else {
        return Some(error_response(Value::Null, -32600, "Invalid Request"));
    };
    let method = obj.get("method").and_then(|m| m.as_str());
    if obj.get("jsonrpc") != Some(&json!("2.0")) || method.is_none() {
        let id = valid_request_id(obj.get("id")).unwrap_or(Value::Null);
        return Some(error_response(id, -32600, "Invalid Request"));
    }
    let method = method.unwrap();
    if method.starts_with("notifications/") {
        return None;
    }
    // Only notification methods may omit id. A request method without a
    // string/integer id is invalid and must not execute.
    let Some(id) = valid_request_id(obj.get("id")) else {
        return Some(error_response(Value::Null, -32600, "Invalid Request"));
    };
    match method {
        "initialize" => match check_client_zb_api(obj.get("params")) {
            Ok(()) => Some(result_response(
                id,
                json!({"protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {"tools": {}, "resources": {}, "zb_api": zb_api_capabilities()}, "serverInfo": {"name": "zb", "version": zb_core::API_VERSION}}),
            )),
            Err(message) => Some(error_response(id, -32602, &message)),
        },
        "ping" => Some(result_response(id, json!({}))),
        "tools/list" => Some(result_response(id, json!({"tools": tools_json()}))),
        "tools/call" => match handle_tools_call(obj.get("params"), root, executor) {
            Ok(result) => Some(result_response(id, result)),
            Err((code, message)) => Some(error_response(id, code, &message)),
        },
        "resources/list" => Some(result_response(id, resources_list_result())),
        "resources/templates/list" => Some(result_response(id, json!({"resourceTemplates": []}))),
        "resources/read" => match handle_resources_read(obj.get("params")) {
            Ok(result) => Some(result_response(id, result)),
            Err((code, message)) => Some(error_response(id, code, &message)),
        },
        _ => Some(error_response(id, -32601, "Method not found")),
    }
}

fn handle_line(line: &str, root: Option<&str>, executor: &dyn ToolExecutor) -> Option<Value> {
    match serde_json::from_str::<Value>(line) {
        Err(_) => Some(error_response(Value::Null, -32700, "Parse error")),
        Ok(value) => handle_value(value, root, executor),
    }
}

pub fn run_server(root: Option<&str>, executor: &dyn ToolExecutor) -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    run_server_io(stdin.lock(), stdout.lock(), root, executor)
}

fn run_server_io<R: std::io::BufRead, W: std::io::Write>(
    mut input: R,
    mut output: W,
    root: Option<&str>,
    executor: &dyn ToolExecutor,
) -> i32 {
    let mut version_rejected = false;
    let mut initialized = false;
    loop {
        let mut buf: Vec<u8> = vec![];
        match input.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let line = match String::from_utf8(buf) {
            Ok(s) => s,
            Err(_) => {
                let response = error_response(Value::Null, -32700, "Parse error");
                let text = serde_json::to_string(&response).unwrap_or_default();
                if writeln!(output, "{}", text).is_err() || output.flush().is_err() {
                    break;
                }
                continue;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let trimmed = line.trim_end_matches(['\n', '\r']);
        let parsed: Option<Value> = serde_json::from_str(trimmed).ok();
        let method = parsed
            .as_ref()
            .and_then(|v| v.get("method"))
            .and_then(|m| m.as_str())
            .map(|s| s.to_string());
        if version_rejected {
            match method.as_deref() {
                Some("initialize") | None => {}
                Some(m) if m.starts_with("notifications/") => continue,
                Some(_) => {
                    let rid = parsed
                        .as_ref()
                        .and_then(|v| valid_request_id(v.get("id")))
                        .unwrap_or(Value::Null);
                    let response = error_response(
                        rid,
                        -32602,
                        "zb api version negotiation failed; upgrade required",
                    );
                    let text = serde_json::to_string(&response).unwrap_or_default();
                    if writeln!(output, "{}", text).is_err() || output.flush().is_err() {
                        break;
                    }
                    continue;
                }
            }
        } else if !initialized
            && parsed.as_ref().and_then(|v| v.get("jsonrpc")) == Some(&json!("2.0"))
            && parsed
                .as_ref()
                .and_then(|v| valid_request_id(v.get("id")))
                .map(|_| true)
                .unwrap_or(false)
        {
            match method.as_deref() {
                Some("initialize") | None => {}
                Some(m) if m.starts_with("notifications/") => continue,
                Some(m) => {
                    let rid = parsed
                        .as_ref()
                        .and_then(|v| valid_request_id(v.get("id")))
                        .unwrap_or(Value::Null);
                    let response = error_response(
                        rid,
                        -32602,
                        &format!(
                            "zb api version negotiation required: send a version-accepted initialize request before {}; required protocol range [{}, {}], server protocol {}, api {}",
                            m,
                            zb_core::MIN_SUPPORTED_PROTOCOL,
                            zb_core::MAX_SUPPORTED_PROTOCOL,
                            zb_core::PROTOCOL_VERSION,
                            zb_core::API_VERSION
                        ),
                    );
                    let text = serde_json::to_string(&response).unwrap_or_default();
                    if writeln!(output, "{}", text).is_err() || output.flush().is_err() {
                        break;
                    }
                    continue;
                }
            }
        }
        let Some(response) = handle_line(trimmed, root, executor) else {
            continue;
        };
        if method.as_deref() == Some("initialize") {
            version_rejected = response.get("error").is_some();
            initialized = !version_rejected;
        }
        let text = serde_json::to_string(&response).unwrap_or_default();
        if writeln!(output, "{}", text).is_err() {
            break;
        }
        if output.flush().is_err() {
            break;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubExecutor;

    impl ToolExecutor for StubExecutor {
        fn run(&self, _tool_name: &str, _argv: &[String]) -> Result<ToolOutcome, String> {
            Ok(ToolOutcome {
                code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    fn init_with(params: Value) -> Value {
        handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params}),
            None,
            &StubExecutor,
        )
        .expect("initialize response")
    }

    #[test]
    fn initialize_matching_zb_api_succeeds() {
        let resp = init_with(json!({"capabilities": {"zb_api": zb_api_capabilities()}}));
        assert!(resp.get("error").is_none(), "{}", resp);
        assert_eq!(resp["result"]["serverInfo"]["version"], json!(zb_core::API_VERSION));
        assert_eq!(
            resp["result"]["capabilities"]["zb_api"]["protocol"],
            json!(1)
        );
        assert_eq!(resp["result"]["capabilities"]["zb_api"]["api"], json!(zb_core::API_VERSION));
        assert_eq!(
            resp["result"]["capabilities"]["zb_api"]["min_protocol"],
            json!(1)
        );
        assert_eq!(
            resp["result"]["capabilities"]["zb_api"]["max_protocol"],
            json!(1)
        );
        assert_eq!(
            resp["result"]["capabilities"]["resources"],
            json!({}),
            "resources capability is additive and always advertised"
        );
        assert_eq!(resp["result"]["protocolVersion"], json!("2025-11-25"));
    }

    #[test]
    fn initialize_absent_zb_api_is_rejected_as_protocol_zero() {
        let resp = init_with(json!({}));
        let msg = resp["error"]["message"].as_str().expect("error message");
        assert!(msg.contains("client protocol 0"), "{}", msg);
        assert!(msg.contains("server protocol 1"), "{}", msg);
        assert!(msg.contains(&format!("api {}", zb_core::API_VERSION)), "{}", msg);
        assert!(msg.contains("[1, 1]"), "{}", msg);
    }

    #[test]
    fn initialize_protocol_zero_is_rejected() {
        let resp = init_with(json!({"capabilities": {"zb_api": {"protocol": 0, "api": "0.1.0"}}}));
        let msg = resp["error"]["message"].as_str().expect("error message");
        assert!(msg.contains("client protocol 0"), "{}", msg);
        assert!(msg.contains("api 0.1.0"), "{}", msg);
        assert!(msg.contains("[1, 1]"), "{}", msg);
    }

    #[test]
    fn initialize_protocol_99_is_rejected() {
        let resp = init_with(json!({"capabilities": {"zb_api": {"protocol": 99, "api": "9.9.9"}}}));
        let msg = resp["error"]["message"].as_str().expect("error message");
        assert!(msg.contains("client protocol 99"), "{}", msg);
        assert!(msg.contains("api 9.9.9"), "{}", msg);
        assert!(msg.contains("server protocol 1"), "{}", msg);
        assert!(msg.contains("[1, 1]"), "{}", msg);
    }

    fn run_stdio(lines: &[String]) -> Vec<Value> {
        let input = std::io::Cursor::new(lines.join("\n") + "\n");
        let mut out: Vec<u8> = Vec::new();
        run_server_io(input, &mut out, None, &StubExecutor);
        String::from_utf8(out)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("response line is JSON"))
            .collect()
    }

    fn matching_init_line(id: u32) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {"capabilities": {"zb_api": zb_api_capabilities()}}}).to_string()
    }

    #[test]
    fn stdio_first_line_tools_list_before_initialize_is_rejected() {
        let responses = run_stdio(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}).to_string(),
            matching_init_line(2),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}}).to_string(),
        ]);
        assert_eq!(responses.len(), 3, "{responses:?}");
        assert_eq!(responses[0]["error"]["code"], json!(-32602), "{}", responses[0]);
        let msg = responses[0]["error"]["message"].as_str().expect("error message");
        assert!(msg.contains("negotiation required"), "{}", msg);
        assert!(msg.contains("[1, 1]"), "{}", msg);
        assert!(responses[1].get("error").is_none(), "{}", responses[1]);
        assert!(responses[2]["result"]["tools"].is_array(), "{}", responses[2]);
    }

    #[test]
    fn stdio_notifications_before_initialize_are_dropped() {
        let responses = run_stdio(&[
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            matching_init_line(1),
            json!({"jsonrpc": "2.0", "id": 2, "method": "ping", "params": {}}).to_string(),
        ]);
        assert_eq!(responses.len(), 2, "{responses:?}");
        assert!(responses[0].get("error").is_none(), "{}", responses[0]);
        assert!(responses[1].get("error").is_none(), "{}", responses[1]);
    }

    #[test]
    fn stdio_rejected_initialize_poisons_until_successful_retry() {
        let responses = run_stdio(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}).to_string(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}).to_string(),
            matching_init_line(3),
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {}}).to_string(),
        ]);
        assert_eq!(responses.len(), 4, "{responses:?}");
        let rejected = responses[0]["error"]["message"].as_str().expect("mismatch message");
        assert!(rejected.contains("client protocol 0"), "{}", rejected);
        assert_eq!(responses[1]["error"]["code"], json!(-32602), "{}", responses[1]);
        let poisoned = responses[1]["error"]["message"].as_str().expect("poison message");
        assert!(poisoned.contains("negotiation failed"), "{}", poisoned);
        assert!(responses[2].get("error").is_none(), "{}", responses[2]);
        assert!(responses[3]["result"]["tools"].is_array(), "{}", responses[3]);
    }
    #[test]
    fn tool_table_matches_cli_leaf_registry() {
        let mut mcp_paths: Vec<Vec<String>> = TOOLS
            .iter()
            .map(|tool| tool.prefix.iter().map(|s| s.to_string()).collect())
            .collect();
        let mut cli_paths: Vec<Vec<String>> = crate::CLI_LEAVES
            .iter()
            .map(|leaf| leaf.iter().map(|s| s.to_string()).collect())
            .collect();
        mcp_paths.sort();
        cli_paths.sort();
        // CLI-only leaves, each with a reason:
        // - gc dedup/sweep: operator commands that reclaim space.
        // - finding migrate: hidden operator migration that rewrites the whole
        //   shared store; it is dry-run by default and backs up the store root.
        // - serve: a long-running server; a tool call would never return.
        // - mcp proxy: a long-running stdio bridge; a tool call would never return.
        // - auth login/logout: credential lifecycle reads a secret from a tty or
        //   stdin and rewrites the invoking user's credential file; auth status
        //   is twinned as auth_status so agents can see what is saved.
        // - auth git-credential: git credential helper subprocess helper that
        //   prints the saved token on stdout for git, never through an MCP tool.
        // - finding remote: prints the git URL for the serve endpoint; git
        //   clients consume it outside MCP, and the endpoint is not a tool.
        // - video record: drives an X display and can capture for minutes; a
        //   request/response tool call would not return in time.
        // - video frames/scan/fillcheck: file utilities that shell out to
        //   ffmpeg/ffprobe/tesseract and write frames into a caller-given
        //   directory, outside the store.
        let cli_only: Vec<Vec<String>> = vec![
            vec!["gc".to_string(), "dedup".to_string()],
            vec!["gc".to_string(), "sweep".to_string()],
            vec!["finding".to_string(), "migrate".to_string()],
            vec!["finding".to_string(), "remote".to_string()],
            vec!["serve".to_string()],
            vec!["mcp".to_string(), "proxy".to_string()],
            vec!["auth".to_string(), "login".to_string()],
            vec!["auth".to_string(), "logout".to_string()],
            vec!["auth".to_string(), "git-credential".to_string()],
            vec!["video".to_string(), "record".to_string()],
            vec!["video".to_string(), "frames".to_string()],
            vec!["video".to_string(), "scan".to_string()],
            vec!["video".to_string(), "fillcheck".to_string()],
        ];
        let expected_mcp: Vec<Vec<String>> = cli_paths
            .iter()
            .filter(|p| !cli_only.contains(p))
            .cloned()
            .collect();
        assert_eq!(
            mcp_paths, expected_mcp,
            "MCP tool prefixes must match CLI_LEAVES except the CLI-only leaves (gc dedup, gc sweep, finding migrate, finding remote, serve, mcp proxy, auth login, auth logout, auth git-credential, video record/frames/scan/fillcheck)"
        );
        assert_eq!(cli_paths.len(), 106);
        assert_eq!(mcp_paths.len(), 93);
        for tool in TOOLS {
            let expected = tool.prefix.join("_").replace('-', "_");
            assert_eq!(tool.name, expected);
            assert!(
                !tool.name.starts_with("zb_"),
                "MCP clients namespace tools by server (zb.<tool>), so a tool name carries no zb_ prefix: {}",
                tool.name
            );
        }
    }

    #[test]
    fn blocking_watch_tools_are_bounded() {
        let lane = TOOLS.iter().find(|tool| tool.name == "watch_lane").unwrap();
        let mut argv = build_argv(lane, &Map::new(), None);
        bound_blocking_argv(lane, &mut argv);
        assert!(
            argv.windows(2).any(|pair| pair == ["--timeout", "60s"]),
            "the MCP lane watcher defaults to a 60s timeout: {:?}",
            argv
        );
        let mut args = Map::new();
        args.insert("timeout".to_string(), json!("5m"));
        let mut argv = build_argv(lane, &args, None);
        bound_blocking_argv(lane, &mut argv);
        assert_eq!(
            argv.iter().filter(|token| *token == "--timeout").count(),
            1,
            "an explicit timeout is not overridden: {:?}",
            argv
        );
        assert!(argv.windows(2).any(|pair| pair == ["--timeout", "5m"]));
        let events = TOOLS
            .iter()
            .find(|tool| tool.name == "watch_events")
            .unwrap();
        let mut args = Map::new();
        args.insert("follow".to_string(), json!(true));
        assert!(
            bound_blocking_args(events, &args).is_err(),
            "following without a count would never return"
        );
        args.insert("count".to_string(), json!(1));
        assert!(bound_blocking_args(events, &args).is_ok());
        assert!(bound_blocking_args(lane, &Map::new()).is_ok());
    }

    struct JsonExecutor {
        code: i32,
        stdout: &'static str,
        stderr: &'static str,
    }

    impl ToolExecutor for JsonExecutor {
        fn run(&self, _tool_name: &str, _argv: &[String]) -> Result<ToolOutcome, String> {
            Ok(ToolOutcome {
                code: self.code,
                stdout: self.stdout.to_string(),
                stderr: self.stderr.to_string(),
            })
        }
    }

    fn tool_call_with(executor: &dyn ToolExecutor, name: &str, arguments: Value) -> Value {
        let response = handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
            None,
            executor,
        )
        .expect("tool response");
        response["result"].clone()
    }

    #[test]
    fn resources_dispatch_lists_and_reads_the_view() {
        let list = handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list", "params": {}}),
            None,
            &StubExecutor,
        )
        .expect("resources/list response");
        assert!(list.get("error").is_none(), "{}", list);
        let resources = list["result"]["resources"].as_array().expect("resources");
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0]["uri"], json!(UI_RESOURCE_URI));
        assert_eq!(resources[0]["mimeType"], json!(UI_RESOURCE_MIME));
        assert!(!resources[0]["name"].as_str().unwrap_or("").is_empty());
        assert!(!resources[0]["description"].as_str().unwrap_or("").is_empty());

        let templates = handle_value(
            json!({"jsonrpc": "2.0", "id": 2, "method": "resources/templates/list", "params": {}}),
            None,
            &StubExecutor,
        )
        .expect("resources/templates/list response");
        assert_eq!(
            templates["result"],
            json!({"resourceTemplates": []}),
            "{}",
            templates
        );

        let read = handle_value(
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/read", "params": {"uri": UI_RESOURCE_URI}}),
            None,
            &StubExecutor,
        )
        .expect("resources/read response");
        assert!(read.get("error").is_none(), "{}", read);
        let contents = read["result"]["contents"].as_array().expect("contents");
        assert_eq!(contents.len(), 1);
        assert_eq!(contents[0]["uri"], json!(UI_RESOURCE_URI));
        assert_eq!(contents[0]["mimeType"], json!(UI_RESOURCE_MIME));
        let text = contents[0]["text"].as_str().expect("view text");
        assert!(text.contains("ui/initialize"), "bridge must be inlined");
        assert!(!text.contains("{{BRIDGE}}"));
    }

    #[test]
    fn resources_dispatch_reports_unknown_malformed_and_unknown_method() {
        let unknown = handle_value(
            json!({"jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": {"uri": "ui://zubug/other.html"}}),
            None,
            &StubExecutor,
        )
        .expect("unknown resource response");
        assert_eq!(unknown["error"]["code"], json!(-32002), "{}", unknown);

        for params in [json!({}), json!({"uri": 5}), json!(null), json!([])] {
            let malformed = handle_value(
                json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": params}),
                None,
                &StubExecutor,
            )
            .expect("malformed params response");
            assert_eq!(
                malformed["error"]["code"],
                json!(-32002),
                "params {}: {}",
                params,
                malformed
            );
            assert!(
                malformed["error"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .starts_with("Resource not found"),
                "params {}: {}",
                params,
                malformed
            );
        }

        let method = handle_value(
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/subscribe", "params": {}}),
            None,
            &StubExecutor,
        )
        .expect("unknown method response");
        assert_eq!(method["error"]["code"], json!(-32601), "{}", method);
    }

    #[test]
    fn finding_review_tool_json_has_ui_meta_and_allowed_schema_keys() {
        let tools = tools_json();
        let tools = tools.as_array().expect("tools array");
        let review = tools
            .iter()
            .find(|tool| tool["name"] == json!("finding_review"))
            .expect("finding_review tool");
        assert_eq!(
            review["_meta"]["ui"]["resourceUri"],
            json!(UI_RESOURCE_URI)
        );
        assert_eq!(review["annotations"]["readOnlyHint"], json!(true));
        assert!(review.get("title").is_none());
        assert!(review.get("outputSchema").is_none());
        let properties = review["inputSchema"]["properties"]
            .as_object()
            .expect("inputSchema properties");
        assert!(properties.contains_key("query"));
        assert_eq!(properties["limit"]["type"], json!("integer"));
        assert_eq!(properties["limit"]["default"], json!(6));

        let allowed = ["name", "description", "inputSchema", "annotations", "_meta"];
        for tool in tools {
            let name = tool["name"].as_str().expect("tool name");
            for key in tool.as_object().expect("tool object").keys() {
                assert!(
                    allowed.contains(&key.as_str()),
                    "{} carries unexpected tool key {}",
                    name,
                    key
                );
            }
            assert!(tool.get("title").is_none(), "{} must omit title", name);
            assert!(
                tool.get("outputSchema").is_none(),
                "{} must omit outputSchema",
                name
            );
        }
    }

    #[test]
    fn finding_review_returns_structured_content_and_readable_text() {
        let executor = JsonExecutor {
            code: 0,
            stdout: r#"{"query":"x","total":2,"shown":1,"items":[{"ref":"r1","title":"Title","program":"p/q","state":"reportable","severityLabel":"high","severityScore":7.5,"priceCurrency":"USD","priceLow":100,"priceHigh":200,"priceTier":"Core"}]}"#,
            stderr: "",
        };
        let result = tool_call_with(&executor, "finding_review", json!({"query": "x", "limit": 1}));
        assert_eq!(result["isError"], json!(false), "{}", result);
        let structured = &result["structuredContent"];
        assert_eq!(structured["query"], json!("x"));
        assert_eq!(structured["total"], json!(2));
        assert_eq!(structured["shown"], json!(1));
        let items = structured["items"].as_array().expect("items");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["ref"], json!("r1"));
        let text = result["content"][0]["text"].as_str().expect("text content");
        assert!(text.contains("[r1]"), "{}", text);
        assert!(text.contains("Title"), "{}", text);
        assert!(text.contains("showing 1 of 2"), "{}", text);
        assert!(text.contains("USD 100–200 (Core)"), "{}", text);
    }

    #[test]
    fn finding_review_cli_error_and_invalid_json_omit_structured_content() {
        let failing = JsonExecutor {
            code: 1,
            stdout: "",
            stderr: "boom",
        };
        let result = tool_call_with(&failing, "finding_review", json!({}));
        assert_eq!(result["isError"], json!(true), "{}", result);
        assert!(
            result.get("structuredContent").is_none(),
            "{}",
            result
        );
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("boom"));

        for stdout in ["not json", "[]", "null"] {
            let invalid = JsonExecutor {
                code: 0,
                stdout,
                stderr: "",
            };
            let result = tool_call_with(&invalid, "finding_review", json!({}));
            assert_eq!(
                result["isError"],
                json!(true),
                "stdout {}: {}",
                stdout,
                result
            );
            assert!(
                result.get("structuredContent").is_none(),
                "stdout {}: {}",
                stdout,
                result
            );
        }
    }

    #[test]
    fn finding_review_assets_are_self_contained_and_app_tool_free() {
        let html = ui_resource_text();
        let combined = format!("{}\n{}", UI_BRIDGE, html).to_lowercase();
        assert!(html.contains("ui/initialize"));
        assert!(html.contains("2026-01-26"));
        assert!(html.contains("zubug-finding-review-view"));
        assert!(html.contains("prefers-color-scheme"));
        for banned in ["http://", "https://", "://", "<img", "src=", "@import", "url("] {
            assert!(!combined.contains(banned), "asset contains {}", banned);
        }
        for banned in [
            "select_finding",
            "request_more",
            "tools/call",
            "innerhtml",
            "cwe",
            "asset",
        ] {
            assert!(!combined.contains(banned), "asset contains {}", banned);
        }
        assert!(combined.contains("textcontent"));
    }
}
