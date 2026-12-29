//! The CLI operations behind the public tools: argv shape and argument guards
//! for one `zb` leaf each. Nothing here is advertised to a client.

use serde_json::Map;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Str,
    Bool,
    StrArray,
    Int,
}

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Positional,
    PositionalMulti,
    Option(&'static str),
    Flag(&'static str),
    BoolValue(&'static str),
    Multi(&'static str),
    Kv,
}

pub(crate) struct Field {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
    pub(crate) required: bool,
    pub(crate) mode: Mode,
}

const fn str_pos(name: &'static str, required: bool) -> Field {
    Field {
        name,
        kind: Kind::Str,
        required,
        mode: Mode::Positional,
    }
}

const fn str_multi_pos(name: &'static str, required: bool) -> Field {
    Field {
        name,
        kind: Kind::StrArray,
        required,
        mode: Mode::PositionalMulti,
    }
}

const fn str_opt(name: &'static str, flag: &'static str, required: bool) -> Field {
    Field {
        name,
        kind: Kind::Str,
        required,
        mode: Mode::Option(flag),
    }
}

const fn bool_flag(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Bool,
        required: false,
        mode: Mode::Flag(flag),
    }
}

const fn bool_value(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Bool,
        required: false,
        mode: Mode::BoolValue(flag),
    }
}

/// Set by the server for a client that cannot name its folders.
pub(crate) const IN_FINDING: &str = "inFinding";
const IN_FINDING_FLAG: Field = bool_flag(IN_FINDING, "--in-finding");

const fn str_multi(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::StrArray,
        required: false,
        mode: Mode::Multi(flag),
    }
}

const fn kv_field(name: &'static str, required: bool) -> Field {
    Field {
        name,
        kind: Kind::StrArray,
        required,
        mode: Mode::Kv,
    }
}

const fn int_opt(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Int,
        required: false,
        mode: Mode::Option(flag),
    }
}

const fn int_req(name: &'static str, flag: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Int,
        required: true,
        mode: Mode::Option(flag),
    }
}

pub(crate) struct Op {
    pub(crate) name: &'static str,
    pub(crate) prefix: &'static [&'static str],
    pub(crate) fields: &'static [Field],
    pub(crate) force_json: bool,
}

impl Op {
    /// Whether an argument of this operation names a file of a finding.
    pub(crate) fn takes_files(&self) -> bool {
        self.fields.iter().any(|f| f.name == IN_FINDING)
    }
}

const fn op(
    name: &'static str,
    prefix: &'static [&'static str],
    fields: &'static [Field],
    force_json: bool,
) -> Op {
    Op {
        name,
        prefix,
        fields,
        force_json,
    }
}

pub(crate) static OPS: &[Op] = &[
    op(
        "path",
        &["path"],
        &[
            str_opt("program", "--program", false),
            str_opt("vendor", "--vendor", false),
            str_opt("platform", "--platform", false),
            str_opt("hunt", "--hunt", false),
            str_opt("finding", "--finding", false),
            bool_flag("ledger", "--ledger"),
        ],
        false,
    ),
    op(
        "platform_show",
        &["platform", "show"],
        &[str_pos("id", true)],
        false,
    ),
    op("platform_list", &["platform", "list"], &[], true),
    op(
        "vendor_show",
        &["vendor", "show"],
        &[str_pos("id", true)],
        false,
    ),
    op("vendor_list", &["vendor", "list"], &[], true),
    op(
        "program_show",
        &["program", "show"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "program_list",
        &["program", "list"],
        &[
            str_opt("platform", "--platform", false),
            str_opt("state", "--state", false),
        ],
        true,
    ),
    op(
        "hunt_show",
        &["hunt", "show"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "hunt_list",
        &["hunt", "list"],
        &[
            str_opt("state", "--state", false),
            str_opt("program", "--program", false),
            str_opt("batch", "--batch", false),
        ],
        true,
    ),
    op(
        "finding_show",
        &["finding", "show"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "finding_artifact_list",
        &["finding", "artifact", "list"],
        &[str_pos("ref", true), str_opt("kind", "--kind", false)],
        true,
    ),
    op(
        "finding_artifact_show",
        &["finding", "artifact", "show"],
        &[str_pos("ref", true), str_pos("path", true)],
        false,
    ),
    op(
        "finding_list",
        &["finding", "list"],
        &[
            str_opt("program", "--program", false),
            str_opt("state", "--state", false),
            str_opt("severity", "--severity", false),
            str_opt("asset", "--asset", false),
            str_opt("sort", "--sort", false),
            bool_flag("ready", "--ready"),
            bool_flag("withPrice", "--with-price"),
            bool_flag("withReportId", "--with-report-id"),
            bool_flag("withoutReportId", "--without-report-id"),
        ],
        true,
    ),
    op(
        "finding_review",
        &["finding", "review"],
        &[
            str_opt("query", "--query", false),
            int_opt("limit", "--limit"),
        ],
        true,
    ),
    op(
        "finding_stats",
        &["finding", "stats"],
        &[str_opt("groupBy", "--group-by", false)],
        true,
    ),
    op(
        "finding_search",
        &["finding", "search"],
        &[
            str_pos("text", true),
            str_opt("in", "--in", false),
            int_opt("maxHits", "--max-hits"),
            bool_flag("json", "--json"),
        ],
        false,
    ),
    op(
        "finding_price",
        &["finding", "price"],
        &[str_multi_pos("refs", true)],
        true,
    ),
    op(
        "ledger_search",
        &["ledger", "search"],
        &[
            str_pos("text", true),
            str_opt("field", "--field", false),
            bool_flag("findings", "--findings"),
        ],
        true,
    ),
    op(
        "policy_show",
        &["policy", "show"],
        &[str_pos("program", true)],
        false,
    ),
    op(
        "snapshot_save",
        &["snapshot", "save"],
        &[
            str_opt("program", "--program", false),
            str_opt("platform", "--platform", false),
            str_opt("kind", "--kind", true),
            str_opt("name", "--name", true),
            str_opt("source", "--source", true),
            str_opt("text", "--text", false),
            str_opt("html", "--html", false),
            bool_flag("payloadStdin", "--payload-stdin"),
            bool_flag("notStated", "--not-stated"),
            bool_flag("loginWall", "--login-wall"),
        ],
        false,
    ),
    op("snapshot_gaps", &["snapshot", "gaps"], &[], true),
    op(
        "snapshot_fetch",
        &["snapshot", "fetch"],
        &[
            str_opt("program", "--program", false),
            str_opt("platform", "--platform", false),
            str_opt("kind", "--kind", true),
            str_opt("name", "--name", true),
            str_opt("url", "--url", false),
            bool_flag("login", "--login"),
        ],
        false,
    ),
    op(
        "snapshot_list",
        &["snapshot", "list"],
        &[
            str_opt("program", "--program", false),
            str_opt("platform", "--platform", false),
        ],
        true,
    ),
    op(
        "snapshot_show",
        &["snapshot", "show"],
        &[
            str_opt("program", "--program", false),
            str_opt("platform", "--platform", false),
            str_opt("kind", "--kind", true),
            str_opt("name", "--name", true),
            int_opt("version", "--version"),
            str_opt("form", "--form", false),
        ],
        false,
    ),
    op("doctor", &["doctor"], &[], true),
    op(
        "schema",
        &["schema"],
        &[str_pos("recordType", false)],
        false,
    ),
    op(
        "status",
        &["status"],
        &[str_opt("since", "--since", false)],
        true,
    ),
    op(
        "agent_status",
        &["agent", "status"],
        &[
            str_opt("agent", "--agent", true),
            str_opt("machine", "--machine", true),
            str_opt("session", "--session", false),
            str_opt("project", "--project", false),
            str_opt("state", "--state", false),
        ],
        true,
    ),
    op(
        "agent_events",
        &["agent", "events"],
        &[
            str_opt("agent", "--agent", true),
            int_opt("cursor", "--cursor"),
            int_opt("ack", "--ack"),
            int_opt("limit", "--limit"),
        ],
        true,
    ),
    op(
        "gc_plan",
        &["gc", "plan"],
        &[
            int_opt("minBytes", "--min-bytes"),
            int_opt("retentionDays", "--retention-days"),
            str_opt("finding", "--finding", false),
            str_opt("hunt", "--hunt", false),
        ],
        true,
    ),
    op(
        "gc_register",
        &["gc", "register"],
        &[
            str_opt("path", "--path", true),
            str_opt("kind", "--kind", true),
            str_opt("remote", "--remote", true),
            str_opt("head", "--head", false),
            str_opt("ownerHunt", "--owner-hunt", false),
            str_opt("ownerProgram", "--owner-program", false),
            bool_flag("pin", "--pin"),
            bool_flag("unpin", "--unpin"),
            str_opt("pinReason", "--pin-reason", false),
        ],
        true,
    ),
    op("gc_registry_list", &["gc", "registry", "list"], &[], true),
    op(
        "cvss_score",
        &["cvss", "score"],
        &[
            str_opt("vector", "--vector", true),
            str_opt("version", "--version", false),
        ],
        false,
    ),
    op("config_show", &["config", "show"], &[], false),
    op("workspace_show", &["workspace", "show"], &[], false),
    op(
        "workspace_check",
        &["workspace", "check"],
        &[str_opt("repo", "--repo", false)],
        false,
    ),
    op(
        "platform_add",
        &["platform", "add"],
        &[
            str_pos("id", true),
            str_opt("name", "--name", true),
            str_opt("url", "--url", false),
        ],
        false,
    ),
    op(
        "vendor_add",
        &["vendor", "add"],
        &[
            str_pos("id", true),
            str_opt("name", "--name", true),
            str_multi("domain", "--domain"),
        ],
        false,
    ),
    op(
        "vendor_set",
        &["vendor", "set"],
        &[str_pos("id", true), kv_field("kv", true)],
        false,
    ),
    op(
        "program_add",
        &["program", "add"],
        &[
            str_pos("ref", true),
            str_opt("name", "--name", false),
            str_opt("vendor", "--vendor", false),
            str_opt("url", "--url", false),
            str_opt("policyUrl", "--policy-url", false),
            str_opt("state", "--state", false),
        ],
        false,
    ),
    op(
        "program_set",
        &["program", "set"],
        &[
            str_pos("ref", true),
            kv_field("kv", true),
            str_opt("reason", "--reason", false),
        ],
        false,
    ),
    op(
        "program_repo_check",
        &["program", "repo-check"],
        &[
            str_pos("repo", true),
            str_opt("program", "--program", true),
            bool_flag("offline", "--offline"),
            bool_flag("json", "--json"),
        ],
        false,
    ),
    op(
        "hunt_add",
        &["hunt", "add"],
        &[
            str_pos("slug", true),
            str_opt("program", "--program", true),
            str_opt("date", "--date", false),
            str_opt("batch", "--batch", false),
            str_opt("asset", "--asset", false),
            str_opt("pin", "--pin", false),
            str_opt("state", "--state", false),
        ],
        false,
    ),
    op(
        "hunt_set",
        &["hunt", "set"],
        &[str_pos("ref", true), kv_field("kv", true)],
        false,
    ),
    op(
        "hunt_link",
        &["hunt", "link"],
        &[str_pos("hunt", true), str_pos("finding", true)],
        false,
    ),
    op(
        "finding_new",
        &["finding", "new"],
        &[
            str_pos("path", true),
            str_opt("title", "--title", true),
            str_opt("hunt", "--hunt", false),
            str_opt("state", "--state", false),
            str_opt("asset", "--asset", false),
        ],
        false,
    ),
    op(
        "finding_git_init",
        &["finding", "git-init"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "finding_commit",
        &["finding", "commit"],
        &[
            str_pos("ref", true),
            str_opt("kind", "--kind", true),
            int_opt("round", "--round"),
            str_opt("title", "--title", false),
            str_opt("note", "--note", false),
        ],
        false,
    ),
    op(
        "finding_attach",
        &["finding", "attach"],
        &[
            str_pos("ref", true),
            kv_field("files", true),
            bool_flag("ownFiles", "--own-files"),
            IN_FINDING_FLAG,
        ],
        false,
    ),
    op(
        "finding_set",
        &["finding", "set"],
        &[str_pos("ref", true), kv_field("kv", true)],
        false,
    ),
    op(
        "ledger_add",
        &["ledger", "add"],
        &[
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
            str_opt("extra", "--json", false),
        ],
        false,
    ),
    op(
        "policy_fetch",
        &["policy", "fetch"],
        &[str_pos("program", true), str_opt("url", "--url", false)],
        false,
    ),
    op(
        "gate_check",
        &["gate", "check"],
        &[
            str_pos("program", true),
            str_opt("asset", "--asset", false),
            str_opt("assetFrom", "--asset-from", false),
            int_opt("maxAgeDays", "--max-age-days"),
            bool_flag("live", "--live"),
        ],
        true,
    ),
    op(
        "check_finding",
        &["check", "finding"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "compliance_set",
        &["compliance", "set"],
        &[
            str_pos("ref", true),
            int_opt("n", "--n"),
            str_opt("status", "--status", false),
            str_opt("evidence", "--evidence", false),
            str_opt("checkedAt", "--checked-at", false),
            str_opt("verdict", "--verdict", false),
            int_opt("version", "--version"),
        ],
        false,
    ),
    op(
        "report_set",
        &["report", "set"],
        &[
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
        ],
        false,
    ),
    op(
        "poc_set",
        &["poc", "set"],
        &[
            str_pos("ref", true),
            str_opt("tier", "--tier", false),
            str_opt("verdict", "--verdict", false),
            str_opt("versionDigest", "--version-digest", false),
            str_opt("sectionsFile", "--sections-file", false),
            str_opt("checklistFile", "--checklist-file", false),
            str_opt("sections", "--sections-json", false),
            str_opt("checklist", "--checklist-json", false),
            str_multi("evidence", "--evidence"),
            str_multi("deviations", "--deviation"),
            IN_FINDING_FLAG,
        ],
        false,
    ),
    op(
        "poc_section",
        &["poc", "section"],
        &[
            str_pos("ref", true),
            str_opt("section", "--section", true),
            str_opt("text", "--text", false),
            str_opt("file", "--file", false),
            IN_FINDING_FLAG,
        ],
        false,
    ),
    op(
        "poc_checklist",
        &["poc", "checklist"],
        &[
            str_pos("ref", true),
            int_req("n", "--n"),
            str_opt("status", "--status", true),
            str_opt("evidence", "--evidence", false),
        ],
        false,
    ),
    op(
        "poc_verdict",
        &["poc", "verdict"],
        &[
            str_pos("ref", true),
            str_opt("verdict", "--verdict", true),
            str_opt("tier", "--tier", false),
            str_opt("versionDigest", "--version-digest", false),
        ],
        false,
    ),
    op(
        "receipt_set",
        &["receipt", "set"],
        &[
            str_pos("ref", true),
            str_opt("guidelineScore", "--guideline-score", false),
            str_multi("deviations", "--deviation"),
            str_multi("flags", "--flag"),
        ],
        false,
    ),
    op(
        "stages_generate",
        &["stages", "generate"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "evidence_package",
        &["evidence", "package"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "evidence_check",
        &["evidence", "check"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "video_set",
        &["video", "set"],
        &[
            str_pos("ref", true),
            str_opt("fromFile", "--from-file", false),
            str_opt("script", "--script-json", false),
            int_opt("durationS", "--duration-s"),
            int_opt("frameCount", "--frame-count"),
            IN_FINDING_FLAG,
        ],
        false,
    ),
    op(
        "finding_video_check",
        &["finding", "video-check"],
        &[str_pos("ref", true)],
        false,
    ),
    op(
        "finding_notify_check",
        &["finding", "notify-check"],
        &[str_pos("ref", true), int_opt("round", "--round")],
        false,
    ),
    op(
        "finding_notify_record",
        &["finding", "notify-record"],
        &[
            str_pos("ref", true),
            int_opt("round", "--round"),
            bool_flag("sent", "--sent"),
        ],
        false,
    ),
    op(
        "config_set",
        &["config", "set"],
        &[kv_field("kv", true)],
        false,
    ),
    op("wiki_status", &["wiki", "status"], &[], true),
    op("wiki_init", &["wiki", "init"], &[], true),
    op("wiki_pull", &["wiki", "pull"], &[], true),
    op("wiki_list", &["wiki", "list"], &[], true),
    op(
        "wiki_show",
        &["wiki", "show"],
        &[str_pos("target", true)],
        false,
    ),
    op(
        "wiki_search",
        &["wiki", "search"],
        &[str_pos("query", true)],
        false,
    ),
    op(
        "wiki_note_add",
        &["wiki", "note", "add"],
        &[str_pos("slug", true), str_opt("text", "--text", true)],
        true,
    ),
    op("wiki_note_list", &["wiki", "note", "list"], &[], true),
    op(
        "wiki_note_show",
        &["wiki", "note", "show"],
        &[str_pos("slug", true)],
        false,
    ),
    op(
        "wiki_note_remove",
        &["wiki", "note", "remove"],
        &[str_pos("slug", true)],
        true,
    ),
    op(
        "auth_status",
        &["auth", "status"],
        &[str_opt("url", "--url", false)],
        true,
    ),
    op(
        "list_machines",
        &["fleet", "list-machines"],
        &[int_opt("limit", "--limit"), int_opt("offset", "--offset")],
        false,
    ),
    op(
        "update_machine",
        &["fleet", "update-machine"],
        &[
            str_pos("name", true),
            str_opt("model", "--model", false),
            bool_value("auto_accept", "--auto-accept"),
            bool_value("excluded", "--excluded"),
            bool_value("resume", "--resume"),
        ],
        false,
    ),
    op("get_budgets", &["fleet", "get-budgets"], &[], false),
    op(
        "set_budgets",
        &["fleet", "set-budgets"],
        &[str_opt("budgets", "--budgets", true)],
        false,
    ),
    op(
        "list_campaigns",
        &["fleet", "list-campaigns"],
        &[int_opt("limit", "--limit"), int_opt("offset", "--offset")],
        false,
    ),
    op(
        "get_campaign",
        &["fleet", "get-campaign"],
        &[str_pos("id", true)],
        false,
    ),
    op(
        "create_campaign",
        &["fleet", "create-campaign"],
        &[
            str_multi("programs", "--programs"),
            str_opt("instruction", "--instruction", true),
            str_multi("targets", "--targets"),
            str_opt("coordinator_machine", "--coordinator-machine", false),
            int_opt("permission_timeout_minutes", "--permission-timeout-minutes"),
        ],
        false,
    ),
    op(
        "start_campaign",
        &["fleet", "start-campaign"],
        &[str_pos("id", true)],
        false,
    ),
    op(
        "stop_campaign",
        &["fleet", "stop-campaign"],
        &[str_pos("id", true), str_opt("mode", "--mode", false)],
        false,
    ),
    op(
        "resume_campaign",
        &["fleet", "resume-campaign"],
        &[str_pos("id", true)],
        false,
    ),
    op(
        "list_requests",
        &["fleet", "list-requests"],
        &[
            str_opt("status", "--status", false),
            int_opt("limit", "--limit"),
            int_opt("offset", "--offset"),
        ],
        false,
    ),
    op(
        "decide_request",
        &["fleet", "decide-request"],
        &[
            str_pos("id", true),
            str_opt("decision", "--decision", true),
            str_opt("message", "--message", false),
            str_opt("answers", "--answers", false),
        ],
        false,
    ),
];

pub(crate) fn int_value(v: &Value) -> Option<i64> {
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

pub(crate) fn validate_args(op: &Op, args: &Map<String, Value>) -> Result<(), ()> {
    for (key, value) in args {
        if value.is_null() {
            continue;
        }
        let Some(field) = op.fields.iter().find(|f| f.name == key.as_str()) else {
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
        let positional_slot = matches!(
            field.mode,
            Mode::Positional | Mode::PositionalMulti | Mode::Kv
        );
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
        Mode::Option(flag) | Mode::Flag(flag) | Mode::BoolValue(flag) | Mode::Multi(flag) => {
            flag.to_string()
        }
        Mode::Positional | Mode::PositionalMulti | Mode::Kv => field.name.to_string(),
    }
}

/// Required fields the call omitted. The CLI enforces the same flags, but
/// the MCP server validates first so a tool whose schema marks a field
/// required never reaches the CLI with it missing.
pub(crate) fn missing_required(op: &Op, args: &Map<String, Value>) -> Vec<String> {
    op.fields
        .iter()
        .filter(|field| field.required)
        .filter(|field| {
            let missing = args.get(field.name).map(Value::is_null).unwrap_or(true);
            missing
                || (field.kind == Kind::StrArray
                    && args
                        .get(field.name)
                        .and_then(Value::as_array)
                        .map(|items| items.is_empty())
                        .unwrap_or(false))
        })
        .map(field_label)
        .collect()
}

fn scalar_string(field: &Field, value: &Value) -> String {
    match field.kind {
        Kind::Int => int_value(value).map(|n| n.to_string()).unwrap_or_default(),
        _ => value.as_str().unwrap_or_default().to_string(),
    }
}

pub(crate) fn build_argv(op: &Op, args: &Map<String, Value>, root: Option<&str>) -> Vec<String> {
    let mut argv: Vec<String> = vec![];
    for token in op.prefix {
        argv.push(token.to_string());
    }
    for field in op.fields {
        let Some(value) = args.get(field.name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        match field.mode {
            Mode::Positional => argv.push(scalar_string(field, value)),
            Mode::PositionalMulti => {
                if let Some(items) = value.as_array() {
                    for item in items {
                        argv.push(item.as_str().unwrap_or_default().to_string());
                    }
                }
            }
            Mode::Option(flag) => {
                argv.push(flag.to_string());
                argv.push(scalar_string(field, value));
            }
            Mode::Flag(flag) => {
                if value.as_bool().unwrap_or(false) {
                    argv.push(flag.to_string());
                }
            }
            Mode::BoolValue(flag) => {
                argv.push(flag.to_string());
                argv.push(value.as_bool().unwrap_or(false).to_string());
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
        }
    }
    if op.force_json {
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

/// Nonzero exit codes that carry a verdict on stdout rather than a failure.
pub(crate) fn verdict_codes(op: &str) -> &'static [i32] {
    match op {
        "gate_check" => &[2, 3],
        "program_repo_check" => &[1, 2],
        "check_finding" | "doctor" | "workspace_check" => &[1],
        _ => &[],
    }
}
