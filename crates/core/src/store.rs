use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OpenFlags;
use rusqlite::OptionalExtension;
use serde_json::Map;
use serde_json::Value;

use crate::record_files::require_record_dir;
use crate::secrets::refuse_secrets;
use crate::util::*;

/// Post-append event dispatch seam: the CLI binary registers its hook
/// dispatcher (hooks::dispatch_hooks) at startup. Core store writes must
/// not know about hooks, so the call goes through this registry instead of
/// a direct module edge. Unregistered (library/tests) means no dispatch.
static EVENT_DISPATCH_HOOK: std::sync::OnceLock<fn(&Store, &str, &Value)> =
    std::sync::OnceLock::new();

pub fn set_event_dispatch_hook(hook: fn(&Store, &str, &Value)) {
    let _ = EVENT_DISPATCH_HOOK.set(hook);
}

pub const MARKER: &str = ".zubug";
pub const WORKSPACE_ROLE: &str = "workspace";

/// One SQLite database per store, WAL mode, under the store root.
pub const DB_NAME: &str = "store.db";
/// Bump together with a migration step in `MIGRATIONS`.
pub const SCHEMA_VERSION: i64 = 10;

const EVENT_REACH_VIEW: &str = "CREATE VIEW IF NOT EXISTS event_reach AS
SELECT program,
       CASE WHEN instr(raw, '/') > 0 THEN raw ELSE program || '/' || raw END AS finding,
       state_to AS state,
       seq,
       ts
FROM (
  SELECT program,
         seq,
         CASE WHEN valid THEN
           CASE WHEN json_type(data, '$.finding') = 'text' THEN json_extract(data, '$.finding')
                WHEN json_type(data, '$.data.finding') = 'text' THEN json_extract(data, '$.data.finding')
           END
         END AS raw,
         CASE WHEN valid THEN
           CASE WHEN json_type(data, '$.data.state_to') = 'text' THEN json_extract(data, '$.data.state_to') END
         END AS state_to,
         CASE WHEN valid THEN
           CASE WHEN json_type(data, '$.ts') = 'text' THEN json_extract(data, '$.ts') END
         END AS ts
  FROM (
    SELECT program,
           seq,
           data,
           CASE WHEN json_valid(data) THEN json_extract(data, '$.event') = 'finding_set' ELSE 0 END AS valid
    FROM events
  )
)
WHERE raw IS NOT NULL
  AND state_to IS NOT NULL
  AND (instr(raw, '/') > 0 OR program <> '')";

const FINDING_REACH_INSERT_TRIGGER: &str = "CREATE TRIGGER IF NOT EXISTS events_finding_reach_insert AFTER INSERT ON events
BEGIN
  INSERT INTO finding_reach (program, finding, state, seq, ts)
  SELECT program, finding, state, seq, ts FROM event_reach WHERE seq = NEW.seq
  ON CONFLICT(program, finding, state) DO UPDATE SET seq = excluded.seq, ts = excluded.ts
  WHERE excluded.seq < finding_reach.seq;
END";

const FINDING_REACH_DELETE_TRIGGER: &str = "CREATE TRIGGER IF NOT EXISTS events_finding_reach_delete AFTER DELETE ON events
BEGIN
  DELETE FROM finding_reach WHERE program = OLD.program;
  INSERT INTO finding_reach (program, finding, state, seq, ts)
  SELECT program, finding, state, seq, ts FROM event_reach WHERE program = OLD.program
  ON CONFLICT(program, finding, state) DO UPDATE SET seq = excluded.seq, ts = excluded.ts
  WHERE excluded.seq < finding_reach.seq;
END";

const FINDING_REACH_UPDATE_TRIGGER: &str = "CREATE TRIGGER IF NOT EXISTS events_finding_reach_update AFTER UPDATE ON events
BEGIN
  DELETE FROM finding_reach WHERE program = OLD.program;
  INSERT INTO finding_reach (program, finding, state, seq, ts)
  SELECT program, finding, state, seq, ts FROM event_reach WHERE program = OLD.program
  ON CONFLICT(program, finding, state) DO UPDATE SET seq = excluded.seq, ts = excluded.ts
  WHERE excluded.seq < finding_reach.seq;
  DELETE FROM finding_reach WHERE program = NEW.program AND NEW.program <> OLD.program;
  INSERT INTO finding_reach (program, finding, state, seq, ts)
  SELECT program, finding, state, seq, ts FROM event_reach WHERE program = NEW.program AND NEW.program <> OLD.program
  ON CONFLICT(program, finding, state) DO UPDATE SET seq = excluded.seq, ts = excluded.ts
  WHERE excluded.seq < finding_reach.seq;
END";

const FINDING_REACH_BACKFILL: &str = "INSERT INTO finding_reach (program, finding, state, seq, ts)
SELECT program, finding, state, seq, ts FROM event_reach WHERE true
ON CONFLICT(program, finding, state) DO UPDATE SET seq = excluded.seq, ts = excluded.ts
WHERE excluded.seq < finding_reach.seq";

const FINDINGS_UPDATED_AT_INSERT_TRIGGER: &str =
    "CREATE TRIGGER IF NOT EXISTS findings_updated_at_insert AFTER INSERT ON findings
WHEN NEW.updated_at IS NULL OR NEW.updated_at = ''
BEGIN
  UPDATE findings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
  WHERE platform = NEW.platform AND handle = NEW.handle AND slug = NEW.slug
    AND (updated_at IS NULL OR updated_at <> strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));
END";

const FINDINGS_UPDATED_AT_UPDATE_TRIGGER: &str =
    "CREATE TRIGGER IF NOT EXISTS findings_updated_at_update AFTER UPDATE ON findings
WHEN NEW.updated_at IS OLD.updated_at
BEGIN
  UPDATE findings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
  WHERE platform = NEW.platform AND handle = NEW.handle AND slug = NEW.slug
    AND updated_at IS NOT strftime('%Y-%m-%dT%H:%M:%fZ', 'now');
END";

/// Ordered schema upgrades: (target version, SQL). `bootstrap_schema` runs
/// the step for `current + 1` until the store reaches SCHEMA_VERSION, and
/// errors when a version in between has no step here. Fresh stores start at
/// SCHEMA_VERSION, so v1 is the initial SCHEMA below and needs no step. The
/// whole upgrade is one transaction and rolls back on error, so a step may
/// retry after a failure. Steps are append-only: never renumber or rewrite
/// one a released store may already have run.
const MIGRATIONS: &[(i64, &str)] = &[
    (
        2,
        "CREATE TABLE IF NOT EXISTS agent_presence (agent TEXT PRIMARY KEY, data TEXT NOT NULL)",
    ),
    (
        3,
        "CREATE TABLE IF NOT EXISTS agent_events (seq INTEGER PRIMARY KEY AUTOINCREMENT, agent TEXT NOT NULL, kind TEXT NOT NULL, dedupe_key TEXT, payload TEXT NOT NULL, created_at TEXT NOT NULL, acked_at TEXT);
         CREATE UNIQUE INDEX IF NOT EXISTS agent_events_dedupe ON agent_events (agent, dedupe_key) WHERE dedupe_key IS NOT NULL;
         CREATE INDEX IF NOT EXISTS agent_events_agent_seq ON agent_events (agent, seq);
         CREATE INDEX IF NOT EXISTS agent_events_created ON agent_events (created_at);
         CREATE TABLE IF NOT EXISTS agent_event_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    ),
    (
        4,
        "CREATE TABLE IF NOT EXISTS agent_control_audit (seq INTEGER PRIMARY KEY AUTOINCREMENT, agent TEXT NOT NULL, command_id TEXT NOT NULL, action TEXT NOT NULL, actor TEXT NOT NULL, payload TEXT NOT NULL, event_seq INTEGER NOT NULL, created_at TEXT NOT NULL);
         CREATE UNIQUE INDEX IF NOT EXISTS agent_control_audit_once ON agent_control_audit (agent, command_id);",
    ),
    (
        5,
        "CREATE TABLE IF NOT EXISTS campaign_budget_settings (id INTEGER PRIMARY KEY CHECK (id = 1), data TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS campaigns (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, status TEXT NOT NULL, data TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS campaigns_status ON campaigns (status);
         CREATE TABLE IF NOT EXISTS campaign_machine_joins (campaign TEXT NOT NULL, machine TEXT NOT NULL, joined_at TEXT NOT NULL, PRIMARY KEY (campaign, machine));
         CREATE TABLE IF NOT EXISTS campaign_machines (name TEXT PRIMARY KEY, data TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS campaign_sessions (campaign TEXT NOT NULL, machine TEXT NOT NULL, session TEXT NOT NULL, data TEXT NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY (campaign, machine, session));
         CREATE TABLE IF NOT EXISTS campaign_reported_findings (campaign TEXT NOT NULL, machine TEXT NOT NULL, ref TEXT NOT NULL, first_reported_at TEXT NOT NULL, PRIMARY KEY (campaign, machine, ref));
         CREATE TABLE IF NOT EXISTS campaign_stops (campaign TEXT NOT NULL, scope TEXT NOT NULL, machine TEXT NOT NULL DEFAULT '', budget TEXT NOT NULL DEFAULT '', cause TEXT NOT NULL, mode TEXT NOT NULL, since TEXT NOT NULL, PRIMARY KEY (campaign, scope, machine, budget, cause));
         CREATE TABLE IF NOT EXISTS campaign_slots (slot TEXT PRIMARY KEY, campaign TEXT NOT NULL, machine TEXT NOT NULL, session TEXT NOT NULL, granted_at TEXT NOT NULL, expires_at TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS campaign_slots_campaign ON campaign_slots (campaign, machine);",
    ),
    (
        6,
        "CREATE TABLE IF NOT EXISTS campaign_requests (
           seq INTEGER PRIMARY KEY AUTOINCREMENT,
           id TEXT NOT NULL UNIQUE,
           campaign TEXT NOT NULL,
           machine TEXT NOT NULL,
           session TEXT NOT NULL,
           boot_id TEXT NOT NULL DEFAULT '',
           kind TEXT NOT NULL,
           status TEXT NOT NULL,
           outcome TEXT,
           deadline TEXT,
           applied INTEGER NOT NULL DEFAULT 0,
           created_at TEXT NOT NULL,
           tool TEXT NOT NULL DEFAULT '',
           target_hash TEXT NOT NULL DEFAULT '',
           data TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS campaign_requests_machine ON campaign_requests (machine, status, applied);
         CREATE INDEX IF NOT EXISTS campaign_requests_campaign ON campaign_requests (campaign, status);
         CREATE INDEX IF NOT EXISTS campaign_requests_deadline ON campaign_requests (status, deadline);
         CREATE TABLE IF NOT EXISTS campaign_grants (
           seq INTEGER PRIMARY KEY AUTOINCREMENT,
           id TEXT NOT NULL UNIQUE,
           campaign TEXT NOT NULL,
           tool TEXT NOT NULL,
           target_hash TEXT NOT NULL,
           target TEXT NOT NULL,
           created_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS campaign_grants_campaign ON campaign_grants (campaign);
         CREATE UNIQUE INDEX IF NOT EXISTS campaign_grants_match ON campaign_grants (campaign, tool, target_hash);",
    ),
    (
        7,
        "CREATE TABLE IF NOT EXISTS snapshots (
           subject_kind TEXT NOT NULL,
           subject TEXT NOT NULL,
           kind TEXT NOT NULL,
           name TEXT NOT NULL,
           version INTEGER NOT NULL,
           source TEXT NOT NULL,
           fetched_at TEXT NOT NULL,
           sha256 TEXT NOT NULL,
           text TEXT NOT NULL,
           html TEXT NOT NULL,
           text_bytes INTEGER NOT NULL,
           html_bytes INTEGER NOT NULL,
           PRIMARY KEY (subject_kind, subject, kind, name, version)
         );
         CREATE INDEX IF NOT EXISTS snapshots_subject ON snapshots (subject_kind, subject, kind, name);",
    ),
    (
        8,
        "CREATE TABLE snapshots_v8 (
           subject_kind TEXT NOT NULL,
           subject TEXT NOT NULL,
           kind TEXT NOT NULL,
           name TEXT NOT NULL,
           version INTEGER NOT NULL,
           source TEXT NOT NULL,
           fetched_at TEXT NOT NULL,
           sha256 TEXT NOT NULL,
           text TEXT NOT NULL,
           html TEXT NOT NULL,
           text_bytes INTEGER NOT NULL,
           html_bytes INTEGER NOT NULL,
           login_wall INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY (subject_kind, subject, kind, name, version)
         );
         INSERT INTO snapshots_v8 (subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes)
           SELECT subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, text_bytes, html_bytes FROM snapshots;
         DROP TABLE snapshots;
         ALTER TABLE snapshots_v8 RENAME TO snapshots;
         CREATE INDEX IF NOT EXISTS snapshots_subject ON snapshots (subject_kind, subject, kind, name);",
    ),
    (9, FINDING_REACH_BACKFILL),
    (
        10,
        "DROP TRIGGER IF EXISTS findings_updated_at_insert;
         DROP TRIGGER IF EXISTS findings_updated_at_update;
         CREATE TABLE findings_v10 (
           platform TEXT NOT NULL,
           handle TEXT NOT NULL,
           slug TEXT NOT NULL,
           data TEXT NOT NULL,
           updated_at TEXT,
           PRIMARY KEY (platform, handle, slug)
         );
         INSERT INTO findings_v10 (platform, handle, slug, data, updated_at)
           SELECT platform, handle, slug, data, json_extract(data, '$.submitted') FROM findings;
         DROP TABLE findings;
         ALTER TABLE findings_v10 RENAME TO findings;
         CREATE TRIGGER IF NOT EXISTS findings_updated_at_insert AFTER INSERT ON findings
         WHEN NEW.updated_at IS NULL OR NEW.updated_at = ''
         BEGIN
           UPDATE findings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
           WHERE platform = NEW.platform AND handle = NEW.handle AND slug = NEW.slug
             AND (updated_at IS NULL OR updated_at <> strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));
         END;
         CREATE TRIGGER IF NOT EXISTS findings_updated_at_update AFTER UPDATE ON findings
         WHEN NEW.updated_at IS OLD.updated_at
         BEGIN
           UPDATE findings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
           WHERE platform = NEW.platform AND handle = NEW.handle AND slug = NEW.slug
             AND updated_at IS NOT strftime('%Y-%m-%dT%H:%M:%fZ', 'now');
         END;",
    ),
];

const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)",
    "CREATE TABLE IF NOT EXISTS platforms (id TEXT PRIMARY KEY, data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS vendors (id TEXT PRIMARY KEY, data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS programs (platform TEXT NOT NULL, handle TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY (platform, handle))",
    "CREATE TABLE IF NOT EXISTS hunts (name TEXT PRIMARY KEY, data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS findings (platform TEXT NOT NULL, handle TEXT NOT NULL, slug TEXT NOT NULL, data TEXT NOT NULL, updated_at TEXT, PRIMARY KEY (platform, handle, slug))",
    FINDINGS_UPDATED_AT_INSERT_TRIGGER,
    FINDINGS_UPDATED_AT_UPDATE_TRIGGER,
    "CREATE TABLE IF NOT EXISTS events (seq INTEGER PRIMARY KEY AUTOINCREMENT, program TEXT NOT NULL, data TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS events_program_seq ON events (program, seq)",
    "CREATE TABLE IF NOT EXISTS finding_reach (program TEXT NOT NULL, finding TEXT NOT NULL, state TEXT NOT NULL, seq INTEGER NOT NULL, ts TEXT, PRIMARY KEY (program, finding, state))",
    EVENT_REACH_VIEW,
    FINDING_REACH_INSERT_TRIGGER,
    FINDING_REACH_DELETE_TRIGGER,
    FINDING_REACH_UPDATE_TRIGGER,
    "CREATE TABLE IF NOT EXISTS ledger (seq INTEGER PRIMARY KEY AUTOINCREMENT, data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS agent_presence (agent TEXT PRIMARY KEY, data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS agent_events (seq INTEGER PRIMARY KEY AUTOINCREMENT, agent TEXT NOT NULL, kind TEXT NOT NULL, dedupe_key TEXT, payload TEXT NOT NULL, created_at TEXT NOT NULL, acked_at TEXT)",
    "CREATE UNIQUE INDEX IF NOT EXISTS agent_events_dedupe ON agent_events (agent, dedupe_key) WHERE dedupe_key IS NOT NULL",
    "CREATE INDEX IF NOT EXISTS agent_events_agent_seq ON agent_events (agent, seq)",
    "CREATE INDEX IF NOT EXISTS agent_events_created ON agent_events (created_at)",
    "CREATE TABLE IF NOT EXISTS agent_event_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS agent_control_audit (seq INTEGER PRIMARY KEY AUTOINCREMENT, agent TEXT NOT NULL, command_id TEXT NOT NULL, action TEXT NOT NULL, actor TEXT NOT NULL, payload TEXT NOT NULL, event_seq INTEGER NOT NULL, created_at TEXT NOT NULL)",
    "CREATE UNIQUE INDEX IF NOT EXISTS agent_control_audit_once ON agent_control_audit (agent, command_id)",
    "CREATE TABLE IF NOT EXISTS campaign_budget_settings (id INTEGER PRIMARY KEY CHECK (id = 1), data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS campaigns (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, status TEXT NOT NULL, data TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS campaigns_status ON campaigns (status)",
    "CREATE TABLE IF NOT EXISTS campaign_machine_joins (campaign TEXT NOT NULL, machine TEXT NOT NULL, joined_at TEXT NOT NULL, PRIMARY KEY (campaign, machine))",
    "CREATE TABLE IF NOT EXISTS campaign_machines (name TEXT PRIMARY KEY, data TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS campaign_sessions (campaign TEXT NOT NULL, machine TEXT NOT NULL, session TEXT NOT NULL, data TEXT NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY (campaign, machine, session))",
    "CREATE TABLE IF NOT EXISTS campaign_reported_findings (campaign TEXT NOT NULL, machine TEXT NOT NULL, ref TEXT NOT NULL, first_reported_at TEXT NOT NULL, PRIMARY KEY (campaign, machine, ref))",
    "CREATE TABLE IF NOT EXISTS campaign_stops (campaign TEXT NOT NULL, scope TEXT NOT NULL, machine TEXT NOT NULL DEFAULT '', budget TEXT NOT NULL DEFAULT '', cause TEXT NOT NULL, mode TEXT NOT NULL, since TEXT NOT NULL, PRIMARY KEY (campaign, scope, machine, budget, cause))",
    "CREATE TABLE IF NOT EXISTS campaign_slots (slot TEXT PRIMARY KEY, campaign TEXT NOT NULL, machine TEXT NOT NULL, session TEXT NOT NULL, granted_at TEXT NOT NULL, expires_at TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS campaign_slots_campaign ON campaign_slots (campaign, machine)",
    "CREATE TABLE IF NOT EXISTS campaign_requests (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, campaign TEXT NOT NULL, machine TEXT NOT NULL, session TEXT NOT NULL, boot_id TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL, status TEXT NOT NULL, outcome TEXT, deadline TEXT, applied INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, tool TEXT NOT NULL DEFAULT '', target_hash TEXT NOT NULL DEFAULT '', data TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS campaign_requests_machine ON campaign_requests (machine, status, applied)",
    "CREATE INDEX IF NOT EXISTS campaign_requests_campaign ON campaign_requests (campaign, status)",
    "CREATE INDEX IF NOT EXISTS campaign_requests_deadline ON campaign_requests (status, deadline)",
    "CREATE TABLE IF NOT EXISTS campaign_grants (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, campaign TEXT NOT NULL, tool TEXT NOT NULL, target_hash TEXT NOT NULL, target TEXT NOT NULL, created_at TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS campaign_grants_campaign ON campaign_grants (campaign)",
    "CREATE UNIQUE INDEX IF NOT EXISTS campaign_grants_match ON campaign_grants (campaign, tool, target_hash)",
    "CREATE TABLE IF NOT EXISTS snapshots (subject_kind TEXT NOT NULL, subject TEXT NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL, version INTEGER NOT NULL, source TEXT NOT NULL, fetched_at TEXT NOT NULL, sha256 TEXT NOT NULL, text TEXT NOT NULL, html TEXT NOT NULL, text_bytes INTEGER NOT NULL, html_bytes INTEGER NOT NULL, login_wall INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (subject_kind, subject, kind, name, version))",
    "CREATE INDEX IF NOT EXISTS snapshots_subject ON snapshots (subject_kind, subject, kind, name)",
];

/// A record kind addressed by its historical store path. Paths stay the
/// public identity (`zb path`, resolution, import/export refs); the bytes
/// live in SQLite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordTarget {
    Platform(String),
    Vendor(String),
    Program {
        platform: String,
        handle: String,
    },
    Hunt(String),
    Finding {
        platform: String,
        handle: String,
        slug: String,
    },
    ProgramEvents {
        program: String,
    },
    Ledger,
}

fn sql_err(context: &str, error: rusqlite::Error) -> String {
    format!("{}: {}", context, error)
}

pub const PROGRAM_STATES: &[&str] = &["open", "paused", "closed", "unknown", "ineligible"];
pub const HUNT_STATES: &[&str] = &[
    "open",
    "blocked",
    "closed-positive",
    "closed-negative",
    "closed-duplicate",
];
pub const FINDING_STATES: &[&str] = &[
    "provisional",
    "poc",
    "poc_verified",
    "verified",
    "draft",
    "reportable",
    "submitted",
    "duplicate",
    "informative",
    "not_applicable",
    "resolved",
    "blocked",
    "stale",
];
pub const LEDGER_VERDICTS: &[&str] = &[
    "finding",
    "rejected",
    "duplicate",
    "provisional",
    "partial",
    "escalated",
    "not_escalated",
];
pub const FINDING_TERMINAL_STATES: &[&str] = &[
    "submitted",
    "duplicate",
    "informative",
    "not_applicable",
    "resolved",
    "stale",
];
pub const HUNT_TERMINAL_STATES: &[&str] =
    &["closed-positive", "closed-negative", "closed-duplicate"];

/// Presence states an agent may report. `offline` is derived on read from
/// `last_seen`, never stored.
pub const PRESENCE_STATES: &[&str] = &["busy", "idle", "paused"];

/// How long a presence report stays trusted: the plugin reports every ~30s,
/// so two minutes is four missed reports.
pub const PRESENCE_OFFLINE_SECONDS: i64 = 120;

/// Event kinds an addressed agent event may carry: a control command (#225).
pub const AGENT_EVENT_KINDS: &[&str] = &["control"];

/// Control actions the web console may queue for an agent (#225). The
/// action rides in the `control` event payload; pause/stop also mark
/// presence.
pub const AGENT_CONTROL_ACTIONS: &[&str] = &["pause", "resume", "stop", "message"];

/// Outcome of one control command: applied, an idempotent replay of a
/// command id already recorded, an agent with no presence row, or a
/// presence row too corrupt to merge into (refused, never overwritten).
pub enum AgentControlOutcome {
    Applied(Value),
    Duplicate(Value),
    UnknownAgent,
    CorruptPresence,
}

/// How long agent events are retained. A cursor older than this is refused
/// instead of silently skipping the pruned events; seven days outlives any
/// plugin outage a hunter would come back from.
pub const AGENT_EVENT_RETENTION_SECONDS: i64 = 7 * 24 * 3600;

/// Page bounds for one agent events poll.
pub const AGENT_EVENTS_DEFAULT_LIMIT: i64 = 100;
pub const AGENT_EVENTS_MAX_LIMIT: i64 = 1000;

/// Drop agent events older than retention and remember, per agent, the
/// highest pruned seq in agent_event_meta. A cursor at or below that mark is
/// refused by the poll: the events it would replay are gone, and skipping
/// them silently would break at-least-once. The delete and the watermark
/// upserts are one IMMEDIATE transaction: a crash between them can neither
/// lose a watermark (a later poll would skip the pruned events) nor keep
/// rows it already describes. Callers hold the connection.
fn prune_agent_events(conn: &mut Connection, now: chrono::DateTime<chrono::Utc>) -> Res<()> {
    let cutoff = fmt_ts(&(now - chrono::Duration::seconds(AGENT_EVENT_RETENTION_SECONDS)));
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| sql_err("agent events", e))?;
    let rows: Vec<(String, i64)> = {
        let mut stmt = tx
            .prepare(
                "SELECT agent, MAX(seq) FROM agent_events WHERE created_at < ?1 GROUP BY agent",
            )
            .map_err(|e| sql_err("agent events", e))?;
        let rows = stmt
            .query_map(params![cutoff], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| sql_err("agent events", e))?
            .collect::<Result<_, _>>()
            .map_err(|e| sql_err("agent events", e))?;
        rows
    };
    if !rows.is_empty() {
        tx.execute(
            "DELETE FROM agent_events WHERE created_at < ?1",
            params![cutoff],
        )
        .map_err(|e| sql_err("agent events", e))?;
        for (agent, seq) in rows {
            tx.execute(
                "INSERT INTO agent_event_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value
                 WHERE CAST(excluded.value AS INTEGER) > CAST(agent_event_meta.value AS INTEGER)",
                params![format!("pruned:{}", agent), seq.to_string()],
            )
            .map_err(|e| sql_err("agent events", e))?;
        }
    }
    tx.commit().map_err(|e| sql_err("agent events", e))
}

/// Highest seq pruned for one agent (0 when nothing was ever pruned).
fn agent_events_pruned_through(conn: &Connection, agent: &str) -> Res<i64> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM agent_event_meta WHERE key = ?1",
            params![format!("pruned:{}", agent)],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| sql_err("agent events", e))?;
    Ok(value.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0))
}

pub fn is_terminal_finding_state(state: &str) -> bool {
    FINDING_TERMINAL_STATES.contains(&state)
}

pub fn is_terminal_hunt_state(state: &str) -> bool {
    HUNT_TERMINAL_STATES.contains(&state)
}

pub fn is_terminal_state(kind: &str, state: &str) -> bool {
    match kind {
        "hunt" => is_terminal_hunt_state(state),
        "finding" => is_terminal_finding_state(state),
        _ => false,
    }
}

/// The state a reader sees for one presence record: the reported state while
/// the last report is within `offline_after_seconds` of `now`, else
/// `offline`. Pure, so tests pin the clock and the timeout instead of
/// sleeping; an unreadable timestamp is offline, never a fake online, and a
/// `last_seen` in the future (clock skew) is clamped to `now` so it cannot
/// read online forever.
pub fn presence_effective_state(record: &Value, now: &str, offline_after_seconds: i64) -> String {
    let reported = get_str(record, "state").unwrap_or_else(|| "idle".to_string());
    let Some(last_seen) = get_str(record, "last_seen") else {
        return "offline".to_string();
    };
    let (Ok(now), Ok(seen)) = (parse_ts(now), parse_ts(&last_seen)) else {
        return "offline".to_string();
    };
    let elapsed = now.signed_duration_since(seen).num_seconds().max(0);
    if elapsed <= offline_after_seconds {
        reported
    } else {
        "offline".to_string()
    }
}

pub fn terminal_date(record: &Value, kind: &str) -> Option<chrono::NaiveDate> {
    let state = get_str(record, "state")?;
    if !is_terminal_state(kind, &state) {
        return None;
    }
    let closed = get_str(record, "closed")?;
    let first10: String = closed.chars().take(10).collect();
    parse_date_strict(&first10).ok()
}

pub fn apply_terminal_stamp(
    record: &mut Value,
    kind: &str,
    old_state: Option<&str>,
    explicit_closed: bool,
) -> Res<()> {
    if explicit_closed {
        return Ok(());
    }
    let new_state = get_str(record, "state").unwrap_or_default();
    let was_terminal = old_state
        .map(|s| is_terminal_state(kind, s))
        .unwrap_or(false);
    let now_terminal = is_terminal_state(kind, &new_state);
    if now_terminal && !was_terminal {
        obj_mut(record)?.insert("closed".to_string(), Value::String(utc_today()));
    } else if !now_terminal && was_terminal {
        obj_mut(record)?.insert("closed".to_string(), Value::Null);
    }
    Ok(())
}

pub fn retention_eligible_after(
    terminal: chrono::NaiveDate,
    retention_days: i64,
) -> Option<chrono::NaiveDate> {
    terminal.checked_add_signed(chrono::Duration::days(retention_days))
}

pub fn retention_elapsed(
    today: chrono::NaiveDate,
    terminal: chrono::NaiveDate,
    retention_days: i64,
) -> bool {
    retention_eligible_after(terminal, retention_days)
        .map(|after| today >= after)
        .unwrap_or(false)
}
pub const SCOPE_MAX_SEVERITIES: &[&str] =
    &["critical", "high", "informational", "low", "medium", "none"];
pub const FLAG_MAX_CHARS: usize = 160;
pub const FLAGS_MAX_TOTAL_CHARS: usize = 2000;
pub const SCAN_EXEMPT_KEYS: &[&str] = &["path", "sha256", "reason"];
pub const RISK_LEVELS: &[&str] = &["low", "medium", "high"];
pub const RISK_KEYS: &[&str] = &["level", "reasons", "note"];
/// Documented default vocabulary for finding risk reasons. Not enforced:
/// agents may add slugs, and doctor reports unknown codes as info.
pub const DEFAULT_RISK_CODES: &[&str] = &[
    "duplicate-likely",
    "out-of-scope-likely",
    "archived-repo",
    "misconfig-precondition",
    "intended-behavior",
    "severity-inflated",
    "complex-chain",
    "needs-live-target",
    "public-novelty-unknown",
];

pub fn store_marker() -> Value {
    let mut m = Map::new();
    m.insert("version".to_string(), Value::from(1));
    m.insert("role".to_string(), Value::String("store".to_string()));
    Value::Object(m)
}

/// Loaded records must be JSON objects before any caller mutates them.
/// The error names the path and kind only, never file contents.
pub fn ensure_object(value: &Value, path: &Path, kind: &str) -> Res<()> {
    if value.is_object() {
        Ok(())
    } else {
        zb_err(format!(
            "{}: {} record must be a JSON object",
            path.display(),
            kind
        ))
    }
}

pub fn marker_data(path: &Path) -> Value {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.is_object() => v,
            _ => Value::Object(Map::new()),
        },
        Err(_) => Value::Object(Map::new()),
    }
}

pub fn resolve_root(root_arg: Option<&str>) -> PathBuf {
    crate::dirs::store_root(root_arg)
}

pub fn check_component(kind: &str, value: &str) -> Res<String> {
    let ok = !value.is_empty()
        && value
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !ok {
        return zb_err(format!(
            "invalid {}: {} (allowed: letters, digits, '.', '_', '-')",
            kind,
            mask_value_str(value)
        ));
    }
    Ok(value.to_string())
}

pub fn check_component_value(kind: &str, value: &Value) -> Res<String> {
    match value {
        Value::String(s) => check_component(kind, s),
        other => zb_err(format!(
            "invalid {}: {} (allowed: letters, digits, '.', '_', '-')",
            kind,
            mask_value(other)
        )),
    }
}

pub fn split_program_ref(reference: &str) -> Res<(String, String)> {
    let parts: Vec<&str> = reference.split('/').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty()) {
        return zb_err(format!(
            "invalid program ref: {} (expected platform/handle)",
            mask_value_str(reference)
        ));
    }
    Ok((
        check_component("platform", parts[0])?,
        check_component("handle", parts[1])?,
    ))
}

pub fn check_hunt_ref(reference: &str) -> Res<String> {
    if reference.is_empty() || reference.contains('/') {
        return zb_err(format!(
            "invalid hunt ref: {} (expected <date>-<slug> or a unique slug)",
            mask_value_str(reference)
        ));
    }
    check_component("hunt", reference)
}

pub fn split_finding_path(reference: &str) -> Res<(String, String, String)> {
    let parts: Vec<&str> = reference.split('/').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return zb_err(format!(
            "invalid finding ref: {} (expected platform/handle/slug)",
            mask_value_str(reference)
        ));
    }
    Ok((
        check_component("platform", parts[0])?,
        check_component("handle", parts[1])?,
        check_component("slug", parts[2])?,
    ))
}

fn is_string(v: &Value) -> bool {
    v.is_string()
}
fn is_opt_string(v: &Value) -> bool {
    v.is_null() || v.is_string()
}
fn is_bool_or_null(v: &Value) -> bool {
    v.is_null() || v.is_boolean()
}
fn is_number_or_null(v: &Value) -> bool {
    v.is_null() || (v.is_number() && !v.is_boolean())
}
fn is_list(v: &Value) -> bool {
    v.is_array()
}
fn is_dict(v: &Value) -> bool {
    v.is_object()
}
fn is_dict_or_null(v: &Value) -> bool {
    v.is_null() || v.is_object()
}
fn is_string_list(v: &Value) -> bool {
    v.as_array()
        .map(|a| a.iter().all(|i| i.is_string()))
        .unwrap_or(false)
}
fn is_date_string(v: &Value) -> bool {
    v.as_str().map(is_valid_date).unwrap_or(false)
}
fn is_date_or_datetime_or_null(v: &Value) -> bool {
    if v.is_null() {
        return true;
    }
    let Some(s) = v.as_str() else { return false };
    let text = s.trim();
    if text.is_empty() {
        return false;
    }
    if is_valid_date(text) {
        return true;
    }
    parse_ts(text).is_ok()
}

const LEGACY_KEYS: &[&str] = &["path", "state", "date_source", "batch", "notes"];
const LEGACY_DATE_SOURCES: &[&str] = &["written", "mtime", "wave"];

pub fn validate_legacy(kind: &str, legacy: &Value) -> Res<()> {
    let obj = legacy
        .as_object()
        .ok_or_else(|| format!("{}: record must be a JSON object", kind))?;
    let mut unknown: Vec<String> = obj
        .keys()
        .filter(|k| !LEGACY_KEYS.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
        return zb_err(format!(
            "{}: unknown legacy key(s): {}",
            kind,
            names.join(", ")
        ));
    }
    match obj.get("path") {
        Some(Value::String(s)) if !s.is_empty() => {}
        _ => return zb_err(format!("{}: legacy.path must be a non-empty string", kind)),
    }
    for key in ["state", "batch", "notes"] {
        if let Some(v) = obj.get(key) {
            if !is_opt_string(v) {
                return zb_err(format!("{}: legacy.{} must be a string or null", kind, key));
            }
        }
    }
    if let Some(source) = obj.get("date_source") {
        if !source.is_null() {
            let ok = source
                .as_str()
                .map(|s| LEGACY_DATE_SOURCES.contains(&s))
                .unwrap_or(false);
            if !ok {
                return zb_err(format!(
                    "{}: bad legacy.date_source: {} (allowed: mtime, wave, written)",
                    kind,
                    mask_value(source)
                ));
            }
        }
    }
    Ok(())
}

fn required_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "platform" => &["id", "name"],
        "vendor" => &["id", "name"],
        "program" => &["platform", "handle", "state"],
        "hunt" => &["id", "date", "state"],
        "finding" => &["id", "program", "title", "state"],
        _ => &[],
    }
}

fn enum_field(kind: &str) -> Option<(&'static str, &'static [&'static str])> {
    match kind {
        "program" => Some(("state", PROGRAM_STATES)),
        "hunt" => Some(("state", HUNT_STATES)),
        "finding" => Some(("state", FINDING_STATES)),
        _ => None,
    }
}

fn field_type(kind: &str, field: &str) -> Option<(fn(&Value) -> bool, &'static str)> {
    match (kind, field) {
        ("platform", "url") => Some((is_opt_string, "a string or null")),
        ("platform", "notes") => Some((is_opt_string, "a string or null")),
        ("vendor", "domains") => Some((is_string_list, "a list of strings")),
        ("vendor", "programs") => Some((is_string_list, "a list of strings")),
        ("program", "platform") => Some((is_string, "a string")),
        ("program", "handle") => Some((is_string, "a string")),
        ("program", "name") => Some((is_opt_string, "a string or null")),
        ("program", "vendor") => Some((is_opt_string, "a string or null")),
        ("program", "url") => Some((is_opt_string, "a string or null")),
        ("program", "policy_url") => Some((is_opt_string, "a string or null")),
        ("program", "offers_bounties") => Some((is_bool_or_null, "a boolean or null")),
        ("program", "idv_required") => Some((is_bool_or_null, "a boolean or null")),
        ("program", "paid_90d") => Some((is_number_or_null, "a number or null")),
        ("program", "scope") => Some((is_list, "a list")),
        ("program", "payout") => Some((is_dict, "an object")),
        ("program", "gate") => Some((is_dict, "an object")),
        ("program", "policy") => Some((is_dict_or_null, "an object or null")),
        ("program", "tags") => Some((is_string_list, "a list of strings")),
        ("program", "legacy") => Some((is_dict_or_null, "an object or null")),
        ("hunt", "id") => Some((is_string, "a string")),
        ("hunt", "date") => Some((is_date_string, "a YYYY-MM-DD date")),
        ("hunt", "program") => Some((is_opt_string, "a string or null")),
        ("hunt", "asset") => Some((is_opt_string, "a string or null")),
        ("hunt", "pin") => Some((is_opt_string, "a string or null")),
        ("hunt", "batch") => Some((is_opt_string, "a string or null")),
        ("hunt", "started") => Some((is_date_or_datetime_or_null, "an ISO date, datetime or null")),
        ("hunt", "closed") => Some((is_date_or_datetime_or_null, "an ISO date, datetime or null")),
        ("hunt", "findings") => Some((is_string_list, "a list of strings")),
        ("hunt", "summary") => Some((is_opt_string, "a string or null")),
        ("hunt", "legacy") => Some((is_dict_or_null, "an object or null")),
        ("finding", "id") => Some((is_string, "a string")),
        ("finding", "program") => Some((is_string, "a string")),
        ("finding", "title") => Some((is_string, "a string")),
        ("finding", "hunt") => Some((is_opt_string, "a string or null")),
        ("finding", "asset") => Some((is_opt_string, "a string or null")),
        ("finding", "severity_raw") => Some((is_opt_string, "a string or null")),
        ("finding", "severity") => Some((is_severity_field, "an object, a legacy string or null")),
        ("finding", "severity_type") => Some((is_opt_string, "a string or null")),
        ("finding", "cvss_vector") => Some((is_opt_string, "a string or null")),
        ("finding", "risk") => Some((is_dict_or_null, "an object or null")),
        ("finding", "flags") => Some((is_list, "a list")),
        ("finding", "legacy") => Some((is_dict_or_null, "an object or null")),
        ("finding", "compliance") => Some((is_dict_or_null, "an object or null")),
        ("finding", "report") => Some((is_dict_or_null, "an object or null")),
        ("finding", "poc") => Some((is_dict_or_null, "an object or null")),
        ("finding", "draft_receipt") => Some((is_dict_or_null, "an object or null")),
        ("finding", "video") => Some((is_dict_or_null, "an object or null")),
        ("finding", "closed") => {
            Some((is_date_or_datetime_or_null, "an ISO date, datetime or null"))
        }
        ("finding", "price_resolution") => Some((is_dict_or_null, "an object or null")),
        _ => None,
    }
}

const FIELD_ORDER: &[(&str, &[&str])] = &[
    ("platform", &["url", "notes"]),
    ("vendor", &["domains", "programs"]),
    (
        "program",
        &[
            "platform",
            "handle",
            "name",
            "vendor",
            "url",
            "policy_url",
            "offers_bounties",
            "idv_required",
            "paid_90d",
            "scope",
            "payout",
            "gate",
            "policy",
            "tags",
            "legacy",
        ],
    ),
    (
        "hunt",
        &[
            "id", "date", "program", "asset", "pin", "batch", "started", "closed", "findings",
            "summary", "legacy",
        ],
    ),
    (
        "finding",
        &[
            "id",
            "program",
            "title",
            "hunt",
            "asset",
            "severity",
            "severity_raw",
            "severity_type",
            "cvss_vector",
            "risk",
            "flags",
            "legacy",
            "compliance",
            "report",
            "poc",
            "draft_receipt",
            "video",
            "closed",
            "price_resolution",
        ],
    ),
];

pub fn validate_finding_flags(entries: &Value) -> Res<()> {
    let Some(arr) = entries.as_array() else {
        return zb_err("finding: flags must be a list");
    };
    let mut total: usize = 0;
    for (index, entry) in arr.iter().enumerate() {
        let Some(entry_s) = entry.as_str() else {
            return zb_err(format!("finding: flags[{}] must be a string", index));
        };
        if entry_s.chars().count() > FLAG_MAX_CHARS {
            return zb_err(format!(
                "finding: flags[{}] exceeds {} characters",
                index, FLAG_MAX_CHARS
            ));
        }
        total += entry_s.chars().count();
    }
    if total > FLAGS_MAX_TOTAL_CHARS {
        return zb_err(format!(
            "finding: flags exceed {} characters in total",
            FLAGS_MAX_TOTAL_CHARS
        ));
    }
    Ok(())
}

pub fn validate_scan_exempt(entries: &Value) -> Res<()> {
    let Some(arr) = entries.as_array() else {
        return zb_err("finding: scan_exempt must be a list");
    };
    let mut seen: Vec<String> = vec![];
    for (index, entry) in arr.iter().enumerate() {
        let name = format!("finding: scan_exempt[{}]", index);
        let Some(obj) = entry.as_object() else {
            return zb_err(format!(
                "{} must be an object with exactly {}",
                name,
                SCAN_EXEMPT_KEYS.join(", ")
            ));
        };
        let keys_ok = obj.len() == SCAN_EXEMPT_KEYS.len()
            && SCAN_EXEMPT_KEYS.iter().all(|k| obj.contains_key(*k));
        if !keys_ok {
            return zb_err(format!(
                "{} must be an object with exactly {}",
                name,
                SCAN_EXEMPT_KEYS.join(", ")
            ));
        }
        for key in SCAN_EXEMPT_KEYS {
            match obj.get(*key) {
                Some(Value::String(s)) if !s.trim().is_empty() => {}
                _ => {
                    return zb_err(format!(
                        "{}: {} must be non-empty strings",
                        name,
                        SCAN_EXEMPT_KEYS.join(", ")
                    ))
                }
            }
        }
        let Some(path_s) = obj.get("path").and_then(|v| v.as_str()) else {
            return zb_err(format!(
                "{}.path must be a normalized file path under .scratch/",
                name
            ));
        };
        if !is_normalized_scratch_path(path_s) {
            return zb_err(format!(
                "{}.path must be a normalized file path under .scratch/",
                name
            ));
        }
        let Some(sha) = obj.get("sha256").and_then(|v| v.as_str()) else {
            return zb_err(format!(
                "{}.sha256 must be 64 lowercase hex characters",
                name
            ));
        };
        if !is_sha256_hex(sha) {
            return zb_err(format!(
                "{}.sha256 must be 64 lowercase hex characters",
                name
            ));
        }
        if seen.iter().any(|p| p == path_s) {
            return zb_err(format!("{}.path is listed twice", name));
        }
        seen.push(path_s.to_string());
    }
    Ok(())
}

pub fn is_normalized_scratch_path(p: &str) -> bool {
    let parts: Vec<&str> = p.split('/').collect();
    if parts.len() < 2 {
        return false;
    }
    if parts[0] != ".scratch" {
        return false;
    }
    if parts
        .iter()
        .any(|x| x.is_empty() || *x == "." || *x == "..")
    {
        return false;
    }
    parts.join("/") == p
}

pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub fn validate_record(kind: &str, data: &Value) -> Res<()> {
    let Some(obj) = data.as_object() else {
        return zb_err(format!("{}: record must be a JSON object", kind));
    };
    for key in required_keys(kind) {
        match obj.get(*key) {
            None | Some(Value::Null) => {
                return zb_err(format!("{}: missing required key '{}'", kind, key))
            }
            Some(Value::String(s)) if s.is_empty() => {
                return zb_err(format!("{}: missing required key '{}'", kind, key))
            }
            _ => {}
        }
    }
    if let Some((field, allowed)) = enum_field(kind) {
        if let Some(value) = obj.get(field) {
            if !value.is_null() {
                let ok = value
                    .as_str()
                    .map(|s| allowed.contains(&s))
                    .unwrap_or(false);
                if !ok {
                    let mut sorted: Vec<&str> = allowed.to_vec();
                    sorted.sort();
                    return zb_err(format!(
                        "{}: bad enum for {}: {} (allowed: {})",
                        kind,
                        field,
                        mask_value(value),
                        sorted.join(", ")
                    ));
                }
            }
        }
    }
    if let Some((_, fields)) = FIELD_ORDER.iter().find(|(k, _)| *k == kind) {
        for field in *fields {
            if let Some(value) = obj.get(*field) {
                if let Some((check, expected)) = field_type(kind, field) {
                    if !check(value) {
                        return zb_err(format!("{}: field '{}' must be {}", kind, field, expected));
                    }
                }
            }
        }
    }
    if matches!(kind, "program" | "hunt" | "finding") {
        if let Some(legacy) = obj.get("legacy") {
            if legacy.is_object() {
                validate_legacy(kind, legacy)?;
            }
        }
    }
    if kind == "finding" {
        if let Some(entries) = obj.get("scan_exempt") {
            validate_scan_exempt(entries)?;
        }
        if let Some(flags) = obj.get("flags") {
            validate_finding_flags(flags)?;
        }
        validate_finding_severity(obj)?;
        validate_finding_risk(obj)?;
        validate_stage_blocks(data, obj)?;
    }
    if kind == "program" {
        if let Some(Value::Array(rows)) = obj.get("scope") {
            for (index, row) in rows.iter().enumerate() {
                let Some(row_obj) = row.as_object() else {
                    return zb_err(format!("program: scope[{}] must be an object", index));
                };
                match row_obj.get("asset") {
                    Some(Value::String(s)) if !s.is_empty() => {}
                    _ => {
                        return zb_err(format!(
                            "program: scope[{}] missing required key 'asset'",
                            index
                        ))
                    }
                }
                if let Some(bounty) = row_obj.get("bounty") {
                    if !bounty.is_null() && !bounty.is_boolean() {
                        return zb_err(format!(
                            "program: scope[{}].bounty must be a boolean or null",
                            index
                        ));
                    }
                }
                if let Some(submission) = row_obj.get("submission") {
                    if !submission.is_null() && !submission.is_boolean() {
                        return zb_err(format!(
                            "program: scope[{}].submission must be a boolean or null",
                            index
                        ));
                    }
                }
                if let Some(max_severity) = row_obj.get("max_severity") {
                    let ok = max_severity
                        .as_str()
                        .map(|s| SCOPE_MAX_SEVERITIES.contains(&s))
                        .unwrap_or(false);
                    if !max_severity.is_null() && !ok {
                        return zb_err(format!(
                            "program: scope[{}].max_severity must be one of ['critical', 'high', 'informational', 'low', 'medium', 'none'] or null",
                            index
                        ));
                    }
                }
                if let Some(payout_row) = row_obj.get("payout_row") {
                    if !payout_row.is_null() && !payout_row.is_string() {
                        return zb_err(format!(
                            "program: scope[{}].payout_row must be a string or null",
                            index
                        ));
                    }
                }
                for flag in ["archived", "exclude_archived"] {
                    if let Some(v) = row_obj.get(flag) {
                        if !v.is_null() && !v.is_boolean() {
                            return zb_err(format!(
                                "program: scope[{}].{} must be a boolean or null",
                                index, flag
                            ));
                        }
                    }
                }
                if let Some(excluded) = row_obj.get("excluded_assets") {
                    let ok = excluded.is_null()
                        || excluded
                            .as_array()
                            .map(|items| {
                                items.iter().all(|item| {
                                    item.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false)
                                })
                            })
                            .unwrap_or(false);
                    if !ok {
                        return zb_err(format!(
                            "program: scope[{}].excluded_assets must be a list of non-empty strings or null",
                            index
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn stage_strict_keys(obj: &Map<String, Value>, allowed: &[&str], name: &str) -> Res<()> {
    let mut unknown: Vec<String> = obj
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
        return zb_err(format!(
            "finding: {} has unknown key(s): {}",
            name,
            names.join(", ")
        ));
    }
    Ok(())
}

fn stage_req_string(obj: &Map<String, Value>, key: &str, name: &str) -> Res<String> {
    match obj.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => zb_err(format!("finding: {}.{} must be a string", name, key)),
    }
}

fn stage_req_nonempty_string(obj: &Map<String, Value>, key: &str, name: &str) -> Res<String> {
    let s = stage_req_string(obj, key, name)?;
    if s.trim().is_empty() {
        return zb_err(format!(
            "finding: {}.{} must be a non-empty string",
            name, key
        ));
    }
    Ok(s)
}

fn stage_valid_date(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && (is_valid_date(t) || parse_ts(t).is_ok())
}

fn stage_check_view_hash(
    _record: &Value,
    block: &Value,
    name: &str,
    rendered: &[String],
) -> Res<()> {
    match block.get("view_sha256") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) => {
            if !is_sha256_hex(s) {
                return zb_err(format!(
                    "finding: {}.view_sha256 must be 64 lowercase hex characters",
                    name
                ));
            }
            let expected = sha256_hex(rendered[0].as_bytes());
            if !rendered.iter().any(|r| sha256_hex(r.as_bytes()) == *s) {
                return zb_err(format!(
                    "finding: {}.view_sha256 is a derived read-only field (expected: sha256 of the generated view, {})",
                    name, expected
                ));
            }
            Ok(())
        }
        Some(other) => zb_err(format!(
            "finding: {}.view_sha256 must be a string: {}",
            name,
            mask_value(other)
        )),
    }
}

fn validate_stage_blocks(record: &Value, obj: &Map<String, Value>) -> Res<()> {
    if let Some(block) = obj.get("compliance").filter(|v| !v.is_null()) {
        validate_compliance_block(record, block)?;
    }
    if let Some(block) = obj.get("report").filter(|v| !v.is_null()) {
        validate_report_block(record, block)?;
    }
    if let Some(block) = obj.get("poc").filter(|v| !v.is_null()) {
        validate_poc_block(record, obj, block)?;
    }
    if let Some(block) = obj.get("draft_receipt").filter(|v| !v.is_null()) {
        validate_draft_receipt_block(record, block)?;
    }
    if let Some(block) = obj.get("video").filter(|v| !v.is_null()) {
        validate_video_block(record, block)?;
    }
    Ok(())
}

fn validate_compliance_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: compliance must be an object");
    };
    stage_strict_keys(
        bobj,
        &["version", "rows", "verdict", "view_sha256"],
        "compliance",
    )?;
    let version = match bobj.get("version") {
        Some(v) if v.is_number() => v
            .as_i64()
            .ok_or_else(|| "finding: compliance.version must be an integer".to_string())?,
        _ => return zb_err("finding: compliance.version must be an integer"),
    };
    let Some(rules) = crate::stages::compliance_rules(version) else {
        return zb_err(format!(
            "finding: compliance.version {} does not exist in the registry (allowed: 1)",
            version
        ));
    };
    let _verdict = stage_req_string(bobj, "verdict", "compliance")?;
    let Some(rows) = bobj.get("rows").and_then(|v| v.as_array()) else {
        return zb_err("finding: compliance.rows must be a list");
    };
    if rows.len() != rules.len() {
        return zb_err(format!(
            "finding: compliance.rows must contain exactly {} rows for version {} (got {})",
            rules.len(),
            version,
            rows.len()
        ));
    }
    for (index, row) in rows.iter().enumerate() {
        let name = format!("compliance.rows[{}]", index);
        let Some(robj) = row.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(robj, &["n", "status", "evidence", "checked_at"], &name)?;
        let n = robj.get("n").and_then(|v| v.as_i64()).unwrap_or(-1);
        if n != (index + 1) as i64 {
            return zb_err(format!(
                "finding: {}.n must be {} (rows are exactly the registry rules in order)",
                name,
                index + 1
            ));
        }
        let status = stage_req_string(robj, "status", &name)?;
        if !crate::stages::COMPLIANCE_STATUSES.contains(&status.as_str()) {
            return zb_err(format!(
                "finding: {}.status is a bad enum: {} (allowed: FLAG, NA, PASS, PASS_NOTE; stored tokens)",
                name,
                mask_value_str(&status)
            ));
        }
        let evidence = stage_req_string(robj, "evidence", &name)?;
        if status != "NA" && evidence.trim().is_empty() {
            return zb_err(format!(
                "finding: {}.evidence is required for status {}",
                name, status
            ));
        }
        let checked = stage_req_string(robj, "checked_at", &name)?;
        if !stage_valid_date(&checked) {
            return zb_err(format!(
                "finding: {}.checked_at must be a valid YYYY-MM-DD date: {}",
                name,
                mask_value_str(&checked)
            ));
        }
    }
    stage_check_view_hash(
        record,
        block,
        "compliance",
        &[crate::stages::saved_compliance_view(record)],
    )
}

fn validate_report_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: report must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "fingerprint",
            "affected_version",
            "classification",
            "duplicate_search",
            "remediation",
            "negative_controls",
            "limitations",
            "view_sha256",
        ],
        "report",
    )?;
    let Some(fobj) = bobj.get("fingerprint").and_then(|v| v.as_object()) else {
        return zb_err("finding: report.fingerprint must be an object with a complete fingerprint");
    };
    stage_strict_keys(
        fobj,
        crate::stages::FINGERPRINT_FIELDS,
        "report.fingerprint",
    )?;
    for field in crate::stages::FINGERPRINT_FIELDS {
        let value = match fobj.get(*field) {
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            _ => {
                return zb_err(format!(
                    "finding: report.fingerprint.{} must be a non-empty string (complete fingerprint required when the report block is present)",
                    field
                ))
            }
        };
        let _ = value;
    }
    for key in [
        "affected_version",
        "classification",
        "duplicate_search",
        "remediation",
        "negative_controls",
    ] {
        stage_req_string(bobj, key, "report")?;
    }
    if let Some(limitations) = bobj.get("limitations") {
        if !limitations.is_string() {
            return zb_err("finding: report.limitations must be a string");
        }
    }
    // D8 exception: the report view renders live finding-dir facts (FORM
    // steps, evidence hashes), so report.view_sha256 cannot be recomputed
    // from the record alone here. It is enforced dir-aware instead: doctor
    // errors on mismatch, generic finding set rejects an explicit forged
    // hash once the directory is known, and zb check finding warns B14.
    let _ = record;
    Ok(())
}

fn validate_poc_block(record: &Value, finding: &Map<String, Value>, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: poc must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "tier",
            "verdict",
            "asset",
            "version_digest",
            "checklist",
            "sections",
            "evidence",
            "deviations",
            "view_sha256",
        ],
        "poc",
    )?;
    let tier = stage_req_string(bobj, "tier", "poc")?;
    if !crate::stages::POC_TIERS.contains(&tier.as_str()) {
        return zb_err(format!(
            "finding: poc.tier is a bad enum: {} (allowed: A, B, needs_validation)",
            mask_value_str(&tier)
        ));
    }
    let verdict = stage_req_string(bobj, "verdict", "poc")?;
    if !crate::stages::POC_VERDICTS.contains(&verdict.as_str()) {
        return zb_err(format!(
            "finding: poc.verdict is a bad enum: {} (allowed: BLOCKED, NEEDS_APPROVAL, NEGATIVE, PASS)",
            mask_value_str(&verdict)
        ));
    }
    let asset = stage_req_nonempty_string(bobj, "asset", "poc")?;
    let finding_asset = finding
        .get("asset")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty());
    match finding_asset {
        Some(expected) if expected == asset => {}
        Some(expected) => {
            return zb_err(format!(
                "finding: poc.asset {} must equal finding.asset {}",
                mask_value_str(&asset),
                mask_value_str(expected)
            ))
        }
        None => {
            return zb_err(
                "finding: poc.asset must equal finding.asset (finding asset is missing)"
                    .to_string(),
            )
        }
    }
    stage_req_string(bobj, "version_digest", "poc")?;
    let Some(checklist) = bobj.get("checklist").and_then(|v| v.as_array()) else {
        return zb_err("finding: poc.checklist must be a list");
    };
    if checklist.len() != 7 {
        return zb_err(format!(
            "finding: poc.checklist must contain exactly 7 items (got {})",
            checklist.len()
        ));
    }
    let mut any_fail = false;
    for (index, item) in checklist.iter().enumerate() {
        let name = format!("poc.checklist[{}]", index);
        let Some(iobj) = item.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(iobj, &["n", "status", "evidence"], &name)?;
        let n = iobj.get("n").and_then(|v| v.as_i64()).unwrap_or(-1);
        if n != (index + 1) as i64 {
            return zb_err(format!("finding: {}.n must be {}", name, index + 1));
        }
        let status = stage_req_string(iobj, "status", &name)?;
        if !crate::stages::POC_CHECKLIST_STATUSES.contains(&status.as_str()) {
            return zb_err(format!(
                "finding: {}.status is a bad enum: {} (allowed: NA, fail, pass)",
                name,
                mask_value_str(&status)
            ));
        }
        if status == "fail" {
            any_fail = true;
        }
        let evidence = stage_req_string(iobj, "evidence", &name)?;
        if status != "NA" && evidence.trim().is_empty() {
            return zb_err(format!(
                "finding: {}.evidence is required for status {}",
                name, status
            ));
        }
    }
    let Some(sections) = bobj.get("sections").and_then(|v| v.as_object()) else {
        return zb_err("finding: poc.sections must be an object with the 9 section texts");
    };
    let section_names: Vec<&str> = crate::stages::POC_SECTIONS
        .iter()
        .map(|(n, _)| *n)
        .collect();
    stage_strict_keys(sections, &section_names, "poc.sections")?;
    for name in &section_names {
        match sections.get(*name) {
            Some(Value::String(s)) if !s.trim().is_empty() => {}
            _ => {
                return zb_err(format!(
                    "finding: poc.sections.{} must be a non-empty string (all 9 section texts are required when the poc block is present)",
                    name
                ))
            }
        }
    }
    let Some(evidence) = bobj.get("evidence").and_then(|v| v.as_array()) else {
        return zb_err("finding: poc.evidence must be a list");
    };
    let mut seen_paths: Vec<String> = Vec::new();
    for (index, item) in evidence.iter().enumerate() {
        let name = format!("poc.evidence[{}]", index);
        let Some(eobj) = item.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(eobj, &["path", "sha256"], &name)?;
        let path = stage_req_nonempty_string(eobj, "path", &name)?;
        let bad_path = path.starts_with('/') || path.split('/').any(|p| p == ".." || p.is_empty());
        if bad_path {
            return zb_err(format!(
                "finding: {}.path must be relative to the finding directory, without '..': {}",
                name,
                path_text_str(&path)
            ));
        }
        if seen_paths.iter().any(|p| p == &path) {
            return zb_err(format!("finding: {}.path is listed twice", name));
        }
        seen_paths.push(path);
        let sha = stage_req_string(eobj, "sha256", &name)?;
        if !is_sha256_hex(&sha) {
            return zb_err(format!(
                "finding: {}.sha256 must be 64 lowercase hex characters",
                name
            ));
        }
    }
    let Some(deviations) = bobj.get("deviations").and_then(|v| v.as_array()) else {
        return zb_err("finding: poc.deviations must be a list");
    };
    for (index, item) in deviations.iter().enumerate() {
        if !item.is_string() {
            return zb_err(format!(
                "finding: poc.deviations[{}] must be a string",
                index
            ));
        }
    }
    if verdict == "PASS" && any_fail {
        return zb_err(
            "finding: poc.verdict PASS is forbidden when a checklist item is fail".to_string(),
        );
    }
    if verdict == "PASS" && tier == "needs_validation" {
        return zb_err(
            "finding: poc.verdict PASS is forbidden when poc.tier is needs_validation".to_string(),
        );
    }
    stage_check_view_hash(
        record,
        block,
        "poc",
        &[crate::stages::saved_poc_view(record)],
    )
}

fn video_resolve_geometry(position: &str) -> Option<(u64, u64, u64, u64)> {
    match position {
        "left" => return Some((960, 1080, 0, 0)),
        "right" => return Some((960, 1080, 960, 0)),
        "full" => return Some((1920, 1080, 0, 0)),
        _ => {}
    }
    let (wh, xy) = position.split_once('+')?;
    let (w, h) = wh.split_once('x')?;
    let (x, y) = xy.split_once('+')?;
    let parse = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<u64>().ok()
    };
    let (w, h, x, y) = (parse(w)?, parse(h)?, parse(x)?, parse(y)?);
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h, x, y))
}

fn video_valid_geometry(position: &str) -> bool {
    match video_resolve_geometry(position) {
        Some((w, h, x, y)) => {
            x.checked_add(w).map(|s| s <= 1920).unwrap_or(false)
                && y.checked_add(h).map(|s| s <= 1080).unwrap_or(false)
        }
        None => false,
    }
}

fn video_valid_pane_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn video_event_has_raw_newline(text: &str) -> bool {
    if text.contains('\r') {
        return true;
    }
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if c == '\n' && prev != Some('\\') {
            return true;
        }
        prev = Some(c);
    }
    false
}

fn validate_video_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: video must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "form_pin",
            "panes",
            "cases",
            "off_camera_setup",
            "boundary_step",
            "props",
            "scripted_exceptions",
            "disclosures",
            "duration_s",
            "frame_count",
            "view_sha256",
        ],
        "video",
    )?;
    let Some(pobj) = bobj.get("form_pin").and_then(|v| v.as_object()) else {
        return zb_err("finding: video.form_pin must be an object with kind and value");
    };
    stage_strict_keys(pobj, &["kind", "value"], "video.form_pin")?;
    let pin_kind = stage_req_string(pobj, "kind", "video.form_pin")?;
    let pin_value = stage_req_string(pobj, "value", "video.form_pin")?;
    match pin_kind.as_str() {
        "sha256" => {
            if !is_sha256_hex(&pin_value) {
                return zb_err(
                    "finding: video.form_pin.value must be 64 lowercase hex characters for kind sha256"
                        .to_string(),
                );
            }
        }
        "commit" => {
            let ok = (7..=40).contains(&pin_value.len())
                && pin_value
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
            if !ok {
                return zb_err(
                    "finding: video.form_pin.value must be a short/full lowercase hex commit for kind commit"
                        .to_string(),
                );
            }
        }
        _ => {
            return zb_err(format!(
                "finding: video.form_pin.kind is a bad enum: {} (allowed: commit, sha256)",
                mask_value_str(&pin_kind)
            ))
        }
    }
    let Some(panes) = bobj.get("panes").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.panes must be a list");
    };
    if panes.is_empty() {
        return zb_err("finding: video.panes must be a non-empty list");
    }
    let mut pane_names: Vec<String> = Vec::new();
    let mut pane_rects: Vec<(String, (u64, u64, u64, u64))> = Vec::new();
    for (index, pane) in panes.iter().enumerate() {
        let name = format!("video.panes[{}]", index);
        let Some(pane_obj) = pane.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(
            pane_obj,
            &["name", "role", "account", "position", "shows", "command"],
            &name,
        )?;
        let pane_name = stage_req_nonempty_string(pane_obj, "name", &name)?;
        if !video_valid_pane_name(&pane_name) {
            return zb_err(format!(
                "finding: {}.name must match ^[a-z][a-z0-9-]*$ (zb video pane names): {}",
                name,
                mask_value_str(&pane_name)
            ));
        }
        if pane_names.iter().any(|n| n == &pane_name) {
            return zb_err(format!(
                "finding: {}.name is listed twice: {}",
                name,
                mask_value_str(&pane_name)
            ));
        }
        pane_names.push(pane_name);
        stage_req_nonempty_string(pane_obj, "role", &name)?;
        stage_req_string(pane_obj, "account", &name)?;
        let position = stage_req_nonempty_string(pane_obj, "position", &name)?;
        if !video_valid_geometry(&position) {
            return zb_err(format!(
                "finding: {}.position must be left, right, full or WxH+X+Y: {}",
                name,
                mask_value_str(&position)
            ));
        }
        stage_req_string(pane_obj, "shows", &name)?;
        match pane_obj.get("command") {
            None | Some(Value::String(_)) => {
                if let Some(Value::String(cmd)) = pane_obj.get("command") {
                    if cmd.contains('\n') || cmd.contains('\r') {
                        return zb_err(format!(
                            "finding: {}.command must be a single line (no newline)",
                            name
                        ));
                    }
                }
            }
            Some(other) => {
                return zb_err(format!(
                    "finding: {}.command must be a string: {}",
                    name,
                    mask_value(other)
                ))
            }
        }
        if let Some(rect) = video_resolve_geometry(&position) {
            pane_rects.push((pane_names.last().cloned().unwrap_or_default(), rect));
        }
    }
    for i in 0..pane_rects.len() {
        for j in (i + 1)..pane_rects.len() {
            let (aw, ah, ax, ay) = pane_rects[i].1;
            let (bw, bh, bx, by) = pane_rects[j].1;
            if ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah {
                return zb_err(format!(
                    "finding: video.panes geometry overlaps: {} and {} overlap inside the 1920x1080 frame",
                    pane_rects[i].0, pane_rects[j].0
                ));
            }
        }
    }
    let Some(cases) = bobj.get("cases").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.cases must be a list");
    };
    if cases.is_empty() {
        return zb_err("finding: video.cases must be a non-empty list");
    }
    let mut first_event: Option<String> = None;
    for (index, case) in cases.iter().enumerate() {
        let name = format!("video.cases[{}]", index);
        let Some(case_obj) = case.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(
            case_obj,
            &["name", "capability", "on_camera_events", "readback"],
            &name,
        )?;
        stage_req_nonempty_string(case_obj, "name", &name)?;
        stage_req_nonempty_string(case_obj, "capability", &name)?;
        stage_req_nonempty_string(case_obj, "readback", &name)?;
        let Some(events) = case_obj.get("on_camera_events").and_then(|v| v.as_array()) else {
            return zb_err(format!("finding: {}.on_camera_events must be a list", name));
        };
        if events.is_empty() {
            return zb_err(format!(
                "finding: {}.on_camera_events must be a non-empty list",
                name
            ));
        }
        for (ev_index, event) in events.iter().enumerate() {
            let ev_name = format!("{}.on_camera_events[{}]", name, ev_index);
            let Some(event_s) = event.as_str().filter(|s| !s.trim().is_empty()) else {
                return zb_err(format!("finding: {} must be a non-empty string", ev_name));
            };
            if video_event_has_raw_newline(event_s) {
                return zb_err(format!(
                    "finding: {} must be a single-line directive (no newline except backslash continuations)",
                    ev_name
                ));
            }
            let Some(parsed) = crate::stages::parse_video_event(event_s) else {
                return zb_err(format!(
                    "finding: {} must be a run/run-fail/send/pause directive: {}",
                    ev_name,
                    mask_value_str(event_s)
                ));
            };
            if parsed.is_typed() {
                if !pane_names.iter().any(|n| n == &parsed.pane) {
                    return zb_err(format!(
                        "finding: {} references unknown pane {} (known panes: {})",
                        ev_name,
                        mask_value_str(&parsed.pane),
                        pane_names.join(", ")
                    ));
                }
            }
            if index == 0 && ev_index == 0 {
                first_event = Some(event_s.to_string());
            }
        }
    }
    let boundary = stage_req_nonempty_string(bobj, "boundary_step", "video")?;
    if video_event_has_raw_newline(&boundary) {
        return zb_err(
            "finding: video.boundary_step must be a single-line directive (no newline except backslash continuations)"
                .to_string(),
        );
    }
    let first = first_event.unwrap_or_default();
    let first_is_run_send = crate::stages::parse_video_event(&first)
        .map(|p| p.is_typed())
        .unwrap_or(false);
    if !first_is_run_send {
        return zb_err(format!(
            "finding: video.boundary_step must be a run/run-fail/send event; the first on-camera event is: {}",
            mask_value_str(&first)
        ));
    }
    if boundary != first {
        return zb_err(format!(
            "finding: video.boundary_step must equal cases[0].on_camera_events[0] (the first on-camera event): boundary_step is not the first on-camera event"
        ));
    }
    let Some(setup) = bobj.get("off_camera_setup").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.off_camera_setup must be a list");
    };
    for (index, entry) in setup.iter().enumerate() {
        let name = format!("video.off_camera_setup[{}]", index);
        let Some(entry_obj) = entry.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(entry_obj, &["pane", "command"], &name)?;
        let pane = stage_req_nonempty_string(entry_obj, "pane", &name)?;
        if !pane_names.iter().any(|n| n == &pane) {
            return zb_err(format!(
                "finding: {}.pane references unknown pane {} (known panes: {})",
                name,
                mask_value_str(&pane),
                pane_names.join(", ")
            ));
        }
        let setup_cmd = stage_req_nonempty_string(entry_obj, "command", &name)?;
        if setup_cmd.contains('\n') || setup_cmd.contains('\r') {
            return zb_err(format!(
                "finding: {}.command must be a single line (no newline)",
                name
            ));
        }
    }
    for key in ["props", "disclosures"] {
        let Some(items) = bobj.get(key).and_then(|v| v.as_array()) else {
            return zb_err(format!("finding: video.{} must be a list", key));
        };
        for (index, item) in items.iter().enumerate() {
            if !item.is_string() {
                return zb_err(format!(
                    "finding: video.{}[{}] must be a string",
                    key, index
                ));
            }
        }
    }
    let Some(exceptions) = bobj.get("scripted_exceptions").and_then(|v| v.as_array()) else {
        return zb_err("finding: video.scripted_exceptions must be a list");
    };
    for (index, entry) in exceptions.iter().enumerate() {
        let name = format!("video.scripted_exceptions[{}]", index);
        let Some(entry_obj) = entry.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(entry_obj, &["command", "reason"], &name)?;
        stage_req_nonempty_string(entry_obj, "command", &name)?;
        match entry_obj.get("reason") {
            Some(Value::String(s)) if !s.trim().is_empty() => {}
            _ => {
                return zb_err(format!(
                    "finding: {}.reason must be a non-empty string",
                    name
                ))
            }
        }
    }
    for key in ["duration_s", "frame_count"] {
        match bobj.get(key) {
            Some(Value::Null) => {}
            Some(v) if v.as_i64().map(|n| n >= 0).unwrap_or(false) => {}
            _ => {
                return zb_err(format!(
                    "finding: video.{} must be a non-negative integer or null",
                    key
                ))
            }
        }
    }
    stage_check_view_hash(
        record,
        block,
        "video",
        &[
            crate::stages::video_views_combined(record),
            crate::stages::video_views_combined_legacy(record),
        ],
    )
}
fn validate_draft_receipt_block(record: &Value, block: &Value) -> Res<()> {
    let Some(bobj) = block.as_object() else {
        return zb_err("finding: draft_receipt must be an object");
    };
    stage_strict_keys(
        bobj,
        &[
            "pin",
            "guideline_score",
            "deviations",
            "flags",
            "form_title_chars",
            "form_body_chars",
            "attachment_count",
            "attachments",
            "gate_state",
            "scan_outcome",
            "view_sha256",
        ],
        "draft_receipt",
    )?;
    let Some(pobj) = bobj.get("pin").and_then(|v| v.as_object()) else {
        return zb_err("finding: draft_receipt.pin must be an object with kind and value");
    };
    stage_strict_keys(pobj, &["kind", "value"], "draft_receipt.pin")?;
    let kind = stage_req_string(pobj, "kind", "draft_receipt.pin")?;
    let value = stage_req_string(pobj, "value", "draft_receipt.pin")?;
    match kind.as_str() {
        "sha256" => {
            if !is_sha256_hex(&value) {
                return zb_err(
                    "finding: draft_receipt.pin.value must be 64 lowercase hex characters for kind sha256"
                        .to_string(),
                );
            }
        }
        "commit" => {
            let ok = (7..=40).contains(&value.len())
                && value
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
            if !ok {
                return zb_err(
                    "finding: draft_receipt.pin.value must be a short/full lowercase hex commit for kind commit"
                        .to_string(),
                );
            }
        }
        _ => {
            return zb_err(format!(
                "finding: draft_receipt.pin.kind is a bad enum: {} (allowed: commit, sha256)",
                mask_value_str(&kind)
            ))
        }
    }
    let score = stage_req_string(bobj, "guideline_score", "draft_receipt")?;
    let score_ok = {
        let parts: Vec<&str> = score.split('/').collect();
        parts.len() == 2
            && parts[0].trim().parse::<u64>().is_ok()
            && parts[1]
                .trim()
                .parse::<u64>()
                .map(|d| d > 0)
                .unwrap_or(false)
    };
    if !score_ok {
        return zb_err(format!(
            "finding: draft_receipt.guideline_score must look like '<passed>/<total>': {}",
            mask_value_str(&score)
        ));
    }
    for key in ["form_title_chars", "form_body_chars", "attachment_count"] {
        let ok = bobj
            .get(key)
            .and_then(|v| v.as_i64())
            .map(|n| n >= 0)
            .unwrap_or(false);
        if !ok {
            return zb_err(format!(
                "finding: draft_receipt.{} must be a non-negative integer",
                key
            ));
        }
    }
    let Some(attachments) = bobj.get("attachments").and_then(|v| v.as_array()) else {
        return zb_err("finding: draft_receipt.attachments must be a list");
    };
    for (index, item) in attachments.iter().enumerate() {
        let name = format!("draft_receipt.attachments[{}]", index);
        let Some(aobj) = item.as_object() else {
            return zb_err(format!("finding: {} must be an object", name));
        };
        stage_strict_keys(aobj, &["name", "sha256"], &name)?;
        let aname = stage_req_nonempty_string(aobj, "name", &name)?;
        if aname.contains('/') || aname.contains('\\') || aname == "." || aname == ".." {
            return zb_err(format!(
                "finding: {}.name must be a single file name: {}",
                name,
                mask_value_str(&aname)
            ));
        }
        let sha = stage_req_string(aobj, "sha256", &name)?;
        if !is_sha256_hex(&sha) {
            return zb_err(format!(
                "finding: {}.sha256 must be 64 lowercase hex characters",
                name
            ));
        }
    }
    let declared_count = bobj
        .get("attachment_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1);
    if declared_count != attachments.len() as i64 {
        return zb_err(format!(
            "finding: draft_receipt.attachment_count {} must equal attachments length {}",
            declared_count,
            attachments.len()
        ));
    }
    stage_req_nonempty_string(bobj, "gate_state", "draft_receipt")?;
    let scan = stage_req_string(bobj, "scan_outcome", "draft_receipt")?;
    let scan_ok = scan == "clean"
        || scan
            .strip_prefix("hits:")
            .and_then(|n| n.trim().parse::<u64>().ok())
            .map(|n| n > 0)
            .unwrap_or(false);
    if !scan_ok {
        return zb_err(format!(
            "finding: draft_receipt.scan_outcome must be 'clean' or 'hits:<n>': {}",
            mask_value_str(&scan)
        ));
    }
    for key in ["deviations", "flags"] {
        let Some(items) = bobj.get(key).and_then(|v| v.as_array()) else {
            return zb_err(format!("finding: draft_receipt.{} must be a list", key));
        };
        for (index, item) in items.iter().enumerate() {
            if !item.is_string() {
                return zb_err(format!(
                    "finding: draft_receipt.{}[{}] must be a string",
                    key, index
                ));
            }
        }
    }
    stage_check_view_hash(
        record,
        block,
        "draft_receipt",
        &[crate::stages::saved_draft_receipt_view(record)],
    )
}
fn is_severity_field(value: &Value) -> bool {
    value.is_null() || value.is_string() || value.is_object()
}

fn validate_finding_severity(obj: &Map<String, Value>) -> Res<()> {
    if let Some(raw) = obj.get("severity_raw") {
        if !raw.is_null() && !raw.is_string() {
            return zb_err("finding: severity_raw must be a string or null");
        }
    }
    match obj.get("severity") {
        None | Some(Value::Null) => {}
        // Pre-migration free string, moved to severity_raw by `finding migrate`.
        Some(Value::String(_)) => {}
        Some(value @ Value::Object(_)) => {
            crate::severity::validate(value)?;
        }
        Some(other) => {
            return zb_err(format!(
                "finding: severity must be an object, a legacy string or null, got {}",
                mask_value(other)
            ))
        }
    }
    for derived_key in ["severity_score", "severity_band"] {
        if obj.contains_key(derived_key) {
            return zb_err(format!(
                "finding: {} is a derived read-only field (expected: absent; score and band are derived from cvss_vector)",
                derived_key
            ));
        }
    }
    let severity_type = match obj.get("severity_type") {
        None | Some(Value::Null) => "text",
        Some(Value::String(s)) => s.as_str(),
        Some(other) => {
            return zb_err(format!(
                "finding: severity_type must be a string or null (expected one of: text, cvss-2.0, cvss-3.0, cvss-3.1, cvss-4.0), got {}",
                mask_value(other)
            ));
        }
    };
    const SEVERITY_TYPES: &[&str] = &["text", "cvss-2.0", "cvss-3.0", "cvss-3.1", "cvss-4.0"];
    if !SEVERITY_TYPES.contains(&severity_type) {
        let mut sorted: Vec<&str> = SEVERITY_TYPES.to_vec();
        sorted.sort();
        return zb_err(format!(
            "finding: bad enum for severity_type: {} (allowed: {})",
            mask_value_str(severity_type),
            sorted.join(", ")
        ));
    }
    let vector = obj.get("cvss_vector");
    if severity_type == "text" {
        if let Some(v) = vector {
            if !v.is_null() {
                return zb_err(
                    "finding: cvss_vector is set but severity_type is text (expected cvss_vector null, or severity_type cvss-<version>)",
                );
            }
        }
        return Ok(());
    }
    if let Some(severity) = obj.get("severity") {
        if !severity.is_null() {
            return zb_err(format!(
                "finding: severity is set but severity_type is {} (expected severity null; clear the typed severity or the legacy severity_type/cvss_vector pair - the score is derived)",
                severity_type
            ));
        }
    }
    let version = &severity_type["cvss-".len()..];
    match vector {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            crate::cvss::canonical_for_version(s, version)?;
        }
        _ => {
            return zb_err(format!(
                "finding: cvss_vector is required for severity_type {} (expected a CVSS {} vector string)",
                severity_type, version
            ));
        }
    }
    Ok(())
}

pub fn validate_finding_risk(obj: &Map<String, Value>) -> Res<()> {
    let Some(risk) = obj.get("risk").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let Some(robj) = risk.as_object() else {
        return zb_err("finding: risk must be an object or null");
    };
    let mut unknown: Vec<String> = robj
        .keys()
        .filter(|k| !RISK_KEYS.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let names: Vec<String> = unknown.iter().map(|k| name_text_str(k)).collect();
        return zb_err(format!(
            "finding: risk has unknown key(s): {} (allowed: {})",
            names.join(", "),
            RISK_KEYS.join(", ")
        ));
    }
    if let Some(level) = robj.get("level") {
        if !level.is_null() {
            let ok = level
                .as_str()
                .map(|s| RISK_LEVELS.contains(&s))
                .unwrap_or(false);
            if !ok {
                let mut sorted: Vec<&str> = RISK_LEVELS.to_vec();
                sorted.sort();
                return zb_err(format!(
                    "finding: bad enum for risk.level: {} (allowed: {})",
                    mask_value(level),
                    sorted.join(", ")
                ));
            }
        }
    }
    if let Some(reasons) = robj.get("reasons") {
        if !reasons.is_null() {
            let Some(rmap) = reasons.as_object() else {
                return zb_err("finding: risk.reasons must be an object of code -> note");
            };
            for (code, note) in rmap {
                if code.trim().is_empty() {
                    return zb_err("finding: risk.reasons keys must be non-empty slugs");
                }
                match note.as_str() {
                    Some(text) if !text.trim().is_empty() => {}
                    _ => {
                        return zb_err(format!(
                            "finding: risk.reasons[{}] must be a non-empty string",
                            name_text_str(code)
                        ))
                    }
                }
            }
        }
    }
    if let Some(note) = robj.get("note") {
        if !is_opt_string(note) {
            return zb_err("finding: risk.note must be a string or null");
        }
    }
    Ok(())
}

pub fn validate_ledger(record: &Value) -> Res<()> {
    for key in ["ts", "target", "verdict"] {
        if !value_is_truthy(obj_get(record, key)) {
            return zb_err(format!("ledger: missing required key '{}'", key));
        }
    }
    let verdict = obj_get(record, "verdict").cloned().unwrap_or(Value::Null);
    let ok = verdict
        .as_str()
        .map(|s| LEDGER_VERDICTS.contains(&s))
        .unwrap_or(false);
    if !ok {
        let mut allowed = LEDGER_VERDICTS.to_vec();
        allowed.sort_unstable();
        return zb_err(format!(
            "ledger: bad enum for verdict: {} (allowed: {})",
            mask_value(&verdict),
            allowed.join(", ")
        ));
    }
    Ok(())
}

pub struct Store {
    pub root: PathBuf,
    /// Set by [`Store::reading`].
    read_db: Option<PathBuf>,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Store {
            root,
            read_db: None,
        }
    }

    /// The store with its records read from `db` (its database or a snapshot
    /// of it), opened read-only, so that a write fails.
    pub fn reading(root: PathBuf, db: PathBuf) -> Self {
        Store {
            root,
            read_db: Some(db),
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.root.join(DB_NAME)
    }

    /// One connection setting for every open: wait on a peer writer, and
    /// use WAL's NORMAL sync (a crash keeps committed data; only a power
    /// loss can drop the last commit).
    fn configure(conn: &Connection, path: &Path) -> Res<()> {
        let context = path.display().to_string();
        conn.busy_timeout(Duration::from_secs(10))
            .map_err(|e| sql_err(&context, e))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| sql_err(&context, e))?;
        Ok(())
    }

    /// Open the store database read-write. Missing databases are an error:
    /// only `zb init` creates one, so a command never silently starts an
    /// empty store.
    pub(crate) fn open_db(&self) -> Res<Connection> {
        let (path, flags) = match &self.read_db {
            Some(db) => (db.clone(), OpenFlags::SQLITE_OPEN_READ_ONLY),
            None => (self.db_path(), OpenFlags::SQLITE_OPEN_READ_WRITE),
        };
        let conn = Connection::open_with_flags(&path, flags)
            .map_err(|e| format!("{}: {} (run zb init)", path.display(), e))?;
        Self::configure(&conn, &path)?;
        Ok(conn)
    }

    fn open_db_create(&self) -> Res<Connection> {
        let path = self.db_path();
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(|e| sql_err(&path.display().to_string(), e))?;
        Self::configure(&conn, &path)?;
        Ok(conn)
    }

    /// Idempotent bootstrap: create every table when missing and move the
    /// schema version to SCHEMA_VERSION. Runs from `zb init`. The whole
    /// upgrade is one transaction: a failure leaves the previous version.
    pub fn bootstrap_schema(&self) -> Res<()> {
        let mut conn = self.open_db_create()?;
        let mode: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .map_err(|e| sql_err("journal_mode", e))?;
        if mode.to_lowercase() != "wal" {
            return zb_err(format!("store database is not in WAL mode: {}", mode));
        }
        let tx = conn.transaction().map_err(|e| sql_err("schema", e))?;
        for statement in SCHEMA {
            tx.execute(statement, [])
                .map_err(|e| sql_err("schema", e))?;
        }
        // schema_version is a single row: collapse duplicates a hand edit
        // may have left before reading it.
        tx.execute(
            "DELETE FROM schema_version WHERE rowid NOT IN (SELECT MIN(rowid) FROM schema_version)",
            [],
        )
        .map_err(|e| sql_err("schema_version", e))?;
        let current: Option<i64> = tx
            .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
            .optional()
            .map_err(|e| sql_err("schema_version", e))?;
        let mut version = match current {
            // A fresh database is already the current schema: SCHEMA just
            // created it, so there is nothing to migrate.
            None => {
                tx.execute(
                    "INSERT INTO schema_version (version) VALUES (?1)",
                    params![SCHEMA_VERSION],
                )
                .map_err(|e| sql_err("schema_version", e))?;
                SCHEMA_VERSION
            }
            Some(version) => version,
        };
        if version > SCHEMA_VERSION {
            return zb_err(format!(
                "store schema version {} is newer than this zb supports ({}); update zb",
                version, SCHEMA_VERSION
            ));
        }
        while version < SCHEMA_VERSION {
            let next = version + 1;
            let Some((_, sql)) = MIGRATIONS.iter().find(|(target, _)| *target == next) else {
                return zb_err(format!(
                    "store schema version {} has no migration step to {}: this zb cannot upgrade it (restore a backup, or re-init a dev store)",
                    version, next
                ));
            };
            tx.execute_batch(sql)
                .map_err(|e| sql_err(&format!("schema migration to {}", next), e))?;
            tx.execute("UPDATE schema_version SET version = ?1", params![next])
                .map_err(|e| sql_err("schema_version", e))?;
            version = next;
        }
        tx.commit().map_err(|e| sql_err("schema", e))
    }

    /// Fold the WAL back into the database file. Fails when a peer keeps the
    /// checkpoint busy: a caller that copies the DB afterwards must not
    /// proceed on a partially checkpointed file.
    pub fn checkpoint(&self) -> Res<()> {
        let conn = self.open_db()?;
        let (busy, log, checkpointed): (i64, i64, i64) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(|e| sql_err("wal_checkpoint", e))?;
        if busy != 0 {
            return zb_err(format!(
                "wal_checkpoint is blocked: another connection holds the WAL open ({} of {} frames checkpointed); retry when the store is idle",
                checkpointed, log
            ));
        }
        Ok(())
    }

    /// Write a consistent copy of the database to `dest` with `VACUUM INTO`:
    /// it runs in a read transaction, so concurrent writers cannot tear the
    /// copy, and the result is a compact database without a WAL.
    pub fn backup_db_to(&self, dest: &Path) -> Res<()> {
        if dest.exists() {
            return zb_err(format!(
                "backup destination already exists: {}",
                dest.display()
            ));
        }
        let dest_text = dest.to_str().ok_or_else(|| {
            format!(
                "backup destination is not valid UTF-8, cannot name it to SQLite: {}",
                dest.display()
            )
        })?;
        let conn = self.open_db()?;
        conn.execute("VACUUM INTO ?1", params![dest_text])
            .map(|_| ())
            .map_err(|e| sql_err(&format!("VACUUM INTO {}", dest.display()), e))
    }

    /// Schema version and integrity as doctor messages: (errors, info).
    pub fn schema_problems(&self) -> (Vec<String>, Vec<String>) {
        let mut errors = vec![];
        let mut info = vec![];
        let conn = match self.open_db() {
            Ok(c) => c,
            Err(e) => return (vec![e], info),
        };
        let version: Option<i64> = conn
            .query_row("SELECT version FROM schema_version LIMIT 1", [], |row| {
                row.get(0)
            })
            .optional()
            .unwrap_or(None);
        match version {
            None => errors.push("store.db: missing schema_version".to_string()),
            Some(v) if v > SCHEMA_VERSION => errors.push(format!(
                "store.db: schema version {} is newer than this zb supports ({})",
                v, SCHEMA_VERSION
            )),
            Some(v) if v < SCHEMA_VERSION => errors.push(format!(
                "store.db: schema version {} is older than {}; run zb init",
                v, SCHEMA_VERSION
            )),
            Some(v) => info.push(format!("store.db: schema version {}", v)),
        }
        match conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)) {
            Ok(result) if result == "ok" => {}
            Ok(other) => errors.push(format!("store.db: integrity_check: {}", other)),
            Err(e) => errors.push(format!("store.db: integrity_check: {}", e)),
        }
        (errors, info)
    }

    pub fn init(&self) -> Res<PathBuf> {
        std::fs::create_dir_all(&self.root).map_err(|e| os_error_text(&e))?;
        let marker = self.root.join(MARKER);
        if marker.exists()
            && get_str(&marker_data(&marker), "role").as_deref() == Some(WORKSPACE_ROLE)
        {
            return zb_err(format!(
                "{} is a workspace, not a store",
                self.root.display()
            ));
        }
        if !marker.exists() {
            atomic_write(&marker, &json_dumps(&store_marker()))?;
        }
        // Artifact roots that stay on disk: finding/hunt directories hold
        // reports, evidence and git repos; program dirs hold policy.md.
        for name in ["programs", "hunts", "findings", "archive"] {
            std::fs::create_dir_all(self.root.join(name)).map_err(|e| os_error_text(&e))?;
        }
        self.bootstrap_schema()?;
        Ok(self.root.clone())
    }

    pub fn platform_file(&self, platform: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("platforms")
            .join(format!("{}.json", check_component("platform", platform)?)))
    }
    pub fn vendor_file(&self, vendor: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("vendors")
            .join(format!("{}.json", check_component("vendor", vendor)?)))
    }
    pub fn program_dir(&self, platform: &str, handle: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("programs")
            .join(check_component("platform", platform)?)
            .join(check_component("handle", handle)?))
    }
    pub fn program_file(&self, platform: &str, handle: &str) -> Res<PathBuf> {
        Ok(self.program_dir(platform, handle)?.join("program.json"))
    }
    pub fn finding_dir(&self, platform: &str, handle: &str, slug: &str) -> Res<PathBuf> {
        Ok(self
            .root
            .join("findings")
            .join(check_component("platform", platform)?)
            .join(check_component("handle", handle)?)
            .join(check_component("slug", slug)?))
    }
    pub fn ledger_file(&self) -> PathBuf {
        self.root.join("ledger.jsonl")
    }

    /// Map a historical record path to the table that now holds it. The path
    /// is the record identity, not a file location.
    pub fn record_target(&self, path: &Path) -> Option<RecordTarget> {
        let rel = path.strip_prefix(&self.root).ok()?;
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect();
        match parts.as_slice() {
            [a, b] if a == "platforms" => {
                Some(RecordTarget::Platform(b.strip_suffix(".json")?.to_string()))
            }
            [a, b] if a == "vendors" => {
                Some(RecordTarget::Vendor(b.strip_suffix(".json")?.to_string()))
            }
            [a, p, h, f] if a == "programs" && f == "program.json" => Some(RecordTarget::Program {
                platform: p.clone(),
                handle: h.clone(),
            }),
            [a, p, h, f] if a == "programs" && f == "events.jsonl" => {
                Some(RecordTarget::ProgramEvents {
                    program: format!("{}/{}", p, h),
                })
            }
            [a, name, f] if a == "hunts" && f == "hunt.json" => {
                Some(RecordTarget::Hunt(name.clone()))
            }
            [a, p, h, s] if a == "findings" => Some(RecordTarget::Finding {
                platform: p.clone(),
                handle: h.clone(),
                slug: s.clone(),
            }),
            [a] if a == "ledger.jsonl" => Some(RecordTarget::Ledger),
            _ => None,
        }
    }

    /// The path a record of this kind is addressed by.
    pub fn record_path(&self, target: &RecordTarget) -> Res<PathBuf> {
        Ok(match target {
            RecordTarget::Platform(id) => self.platform_file(id)?,
            RecordTarget::Vendor(id) => self.vendor_file(id)?,
            RecordTarget::Program { platform, handle } => self.program_file(platform, handle)?,
            RecordTarget::Hunt(name) => self
                .root
                .join("hunts")
                .join(check_component("hunt", name)?)
                .join("hunt.json"),
            RecordTarget::Finding {
                platform,
                handle,
                slug,
            } => self.finding_dir(platform, handle, slug)?,
            RecordTarget::ProgramEvents { program } => {
                let (p, h) = split_program_ref(program)?;
                self.program_dir(&p, &h)?.join("events.jsonl")
            }
            RecordTarget::Ledger => self.ledger_file(),
        })
    }

    /// Whether the row exists, by identity: a corrupt stored record still
    /// exists (and must be reported, not overwritten as if absent).
    pub fn record_exists(&self, path: &Path) -> bool {
        let Some(target) = self.record_target(path) else {
            return false;
        };
        let Ok(conn) = self.open_db() else {
            return false;
        };
        let found = match &target {
            RecordTarget::Platform(id) => conn
                .query_row("SELECT 1 FROM platforms WHERE id = ?1", params![id], |_| {
                    Ok(())
                })
                .optional(),
            RecordTarget::Vendor(id) => conn
                .query_row("SELECT 1 FROM vendors WHERE id = ?1", params![id], |_| {
                    Ok(())
                })
                .optional(),
            RecordTarget::Program { platform, handle } => conn
                .query_row(
                    "SELECT 1 FROM programs WHERE platform = ?1 AND handle = ?2",
                    params![platform, handle],
                    |_| Ok(()),
                )
                .optional(),
            RecordTarget::Hunt(name) => conn
                .query_row("SELECT 1 FROM hunts WHERE name = ?1", params![name], |_| {
                    Ok(())
                })
                .optional(),
            RecordTarget::Finding {
                platform,
                handle,
                slug,
            } => conn
                .query_row(
                    "SELECT 1 FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3",
                    params![platform, handle, slug],
                    |_| Ok(()),
                )
                .optional(),
            RecordTarget::ProgramEvents { program } => conn
                .query_row(
                    "SELECT 1 FROM events WHERE program = ?1 LIMIT 1",
                    params![program],
                    |_| Ok(()),
                )
                .optional(),
            RecordTarget::Ledger => conn
                .query_row("SELECT 1 FROM ledger LIMIT 1", [], |_| Ok(()))
                .optional(),
        };
        matches!(found, Ok(Some(())))
    }

    pub fn read_record(&self, path: &Path) -> Res<Value> {
        let target = self
            .record_target(path)
            .ok_or_else(|| format!("not a store record path: {}", path.display()))?;
        let conn = self.open_db()?;
        let not_found = || format!("not found: {}", path.display());
        let data: Option<String> = match &target {
            RecordTarget::Platform(id) => conn
                .query_row(
                    "SELECT data FROM platforms WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional(),
            RecordTarget::Vendor(id) => conn
                .query_row(
                    "SELECT data FROM vendors WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional(),
            RecordTarget::Program { platform, handle } => conn
                .query_row(
                    "SELECT data FROM programs WHERE platform = ?1 AND handle = ?2",
                    params![platform, handle],
                    |row| row.get(0),
                )
                .optional(),
            RecordTarget::Hunt(name) => conn
                .query_row(
                    "SELECT data FROM hunts WHERE name = ?1",
                    params![name],
                    |row| row.get(0),
                )
                .optional(),
            RecordTarget::Finding {
                platform,
                handle,
                slug,
            } => conn
                .query_row(
                    "SELECT data FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3",
                    params![platform, handle, slug],
                    |row| row.get(0),
                )
                .optional(),
            RecordTarget::ProgramEvents { .. } | RecordTarget::Ledger => {
                return zb_err(format!(
                    "{}: not a single-record path (read events or ledger rows)",
                    path.display()
                ))
            }
        }
        .map_err(|e| sql_err(&path.display().to_string(), e))?;
        let Some(text) = data else {
            return zb_err(not_found());
        };
        serde_json::from_str(&text).map_err(|e| {
            if e.to_string().contains("recursion limit exceeded") {
                format!("{}: JSON too deeply nested", path.display())
            } else {
                format!("{}: invalid JSON in store: {}", path.display(), e)
            }
        })
    }

    pub fn write_record(&self, path: &Path, data: &Value) -> Res<()> {
        refuse_secrets(data)?;
        if !data.is_object() {
            return zb_err(format!("{}: record must be a JSON object", path.display()));
        }
        let target = self
            .record_target(path)
            .ok_or_else(|| format!("not a store record path: {}", path.display()))?;
        let mut conn = self.open_db()?;
        let text = json_dumps(data);
        let context = path.display().to_string();
        let mut created_event: Option<(String, Value)> = None;
        match &target {
            RecordTarget::Platform(id) => conn
                .execute(
                    "INSERT INTO platforms (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![id, text],
                )
                .map(|_| ())
                .map_err(|e| sql_err(&context, e))?,
            RecordTarget::Vendor(id) => conn
                .execute(
                    "INSERT INTO vendors (id, data) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                    params![id, text],
                )
                .map(|_| ())
                .map_err(|e| sql_err(&context, e))?,
            RecordTarget::Program { platform, handle } => conn
                .execute(
                    "INSERT INTO programs (platform, handle, data) VALUES (?1, ?2, ?3) ON CONFLICT(platform, handle) DO UPDATE SET data = excluded.data",
                    params![platform, handle, text],
                )
                .map(|_| ())
                .map_err(|e| sql_err(&context, e))?,
            RecordTarget::Hunt(name) => conn
                .execute(
                    "INSERT INTO hunts (name, data) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET data = excluded.data",
                    params![name, text],
                )
                .map(|_| ())
                .map_err(|e| sql_err(&context, e))?,
            RecordTarget::Finding {
                platform,
                handle,
                slug,
            } => {
                let tx = conn
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .map_err(|e| sql_err(&context, e))?;
                let existed: i64 = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM findings WHERE platform = ?1 AND handle = ?2 AND slug = ?3)",
                        params![platform, handle, slug],
                        |row| row.get(0),
                    )
                    .map_err(|e| sql_err(&context, e))?;
                tx.execute(
                    "INSERT INTO findings (platform, handle, slug, data) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(platform, handle, slug) DO UPDATE SET data = excluded.data",
                    params![platform, handle, slug, text],
                )
                .map(|_| ())
                .map_err(|e| sql_err(&context, e))?;
                if existed == 0 {
                    if let Some((program, event)) = finding_creation_event(data, slug)? {
                        insert_event_row(&tx, &program, &event)?;
                        created_event = Some((program, event));
                    }
                }
                tx.commit().map_err(|e| sql_err(&context, e))?;
            }
            RecordTarget::ProgramEvents { .. } | RecordTarget::Ledger => {
                return zb_err(format!("{}: not a single-record path", path.display()))
            }
        }
        if let Some((program, event)) = created_event {
            if let Some(hook) = EVENT_DISPATCH_HOOK.get() {
                hook(self, &program, &event);
            }
        }
        Ok(())
    }

    /// Records of a kind as (identity path, raw stored JSON). Kept separate
    /// from parsing so doctor can report one corrupt row and keep checking
    /// the others.
    pub fn records_raw(&self, kind: &str) -> Res<Vec<(PathBuf, String)>> {
        let conn = self.open_db()?;
        let context = format!("{}: records", self.db_path().display());
        let mut out: Vec<(PathBuf, String)> = vec![];
        let push = |out: &mut Vec<(PathBuf, String)>, path: PathBuf, text: String| {
            out.push((path, text));
        };
        match kind {
            "platform" => {
                let mut stmt = conn
                    .prepare("SELECT id, data FROM platforms ORDER BY id")
                    .map_err(|e| sql_err(&context, e))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|e| sql_err(&context, e))?;
                for row in rows {
                    let (id, text) = row.map_err(|e| sql_err(&context, e))?;
                    push(&mut out, self.platform_file(&id)?, text);
                }
            }
            "vendor" => {
                let mut stmt = conn
                    .prepare("SELECT id, data FROM vendors ORDER BY id")
                    .map_err(|e| sql_err(&context, e))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|e| sql_err(&context, e))?;
                for row in rows {
                    let (id, text) = row.map_err(|e| sql_err(&context, e))?;
                    push(&mut out, self.vendor_file(&id)?, text);
                }
            }
            "program" => {
                let mut stmt = conn
                    .prepare(
                        "SELECT platform, handle, data FROM programs ORDER BY platform, handle",
                    )
                    .map_err(|e| sql_err(&context, e))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(|e| sql_err(&context, e))?;
                for row in rows {
                    let (platform, handle, text) = row.map_err(|e| sql_err(&context, e))?;
                    push(&mut out, self.program_file(&platform, &handle)?, text);
                }
            }
            "hunt" => {
                let mut stmt = conn
                    .prepare("SELECT name, data FROM hunts ORDER BY name")
                    .map_err(|e| sql_err(&context, e))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|e| sql_err(&context, e))?;
                for row in rows {
                    let (name, text) = row.map_err(|e| sql_err(&context, e))?;
                    let name = check_component("hunt", &name)?;
                    push(
                        &mut out,
                        self.root.join("hunts").join(&name).join("hunt.json"),
                        text,
                    );
                }
            }
            "finding" => {
                let mut stmt = conn
                    .prepare("SELECT platform, handle, slug, data FROM findings ORDER BY platform, handle, slug")
                    .map_err(|e| sql_err(&context, e))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                        ))
                    })
                    .map_err(|e| sql_err(&context, e))?;
                for row in rows {
                    let (platform, handle, slug, text) = row.map_err(|e| sql_err(&context, e))?;
                    push(&mut out, self.finding_dir(&platform, &handle, &slug)?, text);
                }
            }
            other => return zb_err(format!("unknown record kind: {}", other)),
        }
        Ok(out)
    }

    pub fn records_of(&self, kind: &str) -> Res<Vec<(PathBuf, Value)>> {
        let mut out = vec![];
        for (path, text) in self.records_raw(kind)? {
            let value: Value = serde_json::from_str(&text)
                .map_err(|e| format!("{}: invalid JSON in store: {}", path.display(), e))?;
            out.push((path, value));
        }
        Ok(out)
    }

    pub fn list_records(&self, kind: &str) -> Res<Vec<Value>> {
        Ok(self.records_of(kind)?.into_iter().map(|(_, v)| v).collect())
    }

    /// Identity paths of every record of a kind, without parsing the stored
    /// JSON: callers that must tolerate a corrupt row can read each one.
    pub fn record_paths(&self, kind: &str) -> Res<Vec<PathBuf>> {
        Ok(self
            .records_raw(kind)?
            .into_iter()
            .map(|(path, _)| path)
            .collect())
    }

    /// Every record in the store as (path, kind, value), for doctor and
    /// path-based scans.
    /// Every record as (path, kind, raw JSON): a corrupt row is data doctor
    /// reports, not a reason to hide the rest.
    pub fn all_records_raw(&self) -> Res<Vec<(PathBuf, &'static str, String)>> {
        let mut out = vec![];
        for kind in ["platform", "vendor", "program", "hunt", "finding"] {
            for (path, text) in self.records_raw(kind)? {
                out.push((path, kind, text));
            }
        }
        Ok(out)
    }

    pub fn program_exists(&self, platform: &str, handle: &str) -> bool {
        self.record_exists(&match self.program_file(platform, handle) {
            Ok(path) => path,
            Err(_) => return false,
        })
    }

    pub fn append_event_record(&self, program: &str, record: &Value) -> Res<()> {
        let conn = self.open_db()?;
        insert_event_row(&conn, program, record)
    }

    pub fn read_events(&self, program: &str) -> Res<Vec<Value>> {
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT data FROM events WHERE program = ?1 ORDER BY seq")
            .map_err(|e| sql_err("events", e))?;
        let rows = stmt
            .query_map(params![program], |row| row.get::<_, String>(0))
            .map_err(|e| sql_err("events", e))?;
        let mut out = vec![];
        for row in rows {
            let text = row.map_err(|e| sql_err("events", e))?;
            out.push(
                serde_json::from_str(&text)
                    .map_err(|e| format!("events: invalid JSON in store: {}", e))?,
            );
        }
        Ok(out)
    }

    /// Raw stored event rows as (program, text), for doctor, which reports
    /// corrupt rows with a line number instead of failing the whole read.
    pub fn all_events_raw(&self) -> Res<Vec<(String, String)>> {
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT program, data FROM events ORDER BY seq")
            .map_err(|e| sql_err("events", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| sql_err("events", e))?;
        let mut out = vec![];
        for row in rows {
            out.push(row.map_err(|e| sql_err("events", e))?);
        }
        Ok(out)
    }

    /// Raw stored ledger rows, for doctor.
    pub fn ledger_raw(&self) -> Res<Vec<String>> {
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT data FROM ledger ORDER BY seq")
            .map_err(|e| sql_err("ledger", e))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| sql_err("ledger", e))?;
        let mut out = vec![];
        for row in rows {
            out.push(row.map_err(|e| sql_err("ledger", e))?);
        }
        Ok(out)
    }

    /// Cursor for a program's event log: (last seq, per-program last seqs).
    pub fn event_max_seqs(&self) -> Res<Vec<(String, i64)>> {
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT program, MAX(seq) FROM events GROUP BY program ORDER BY program")
            .map_err(|e| sql_err("events", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| sql_err("events", e))?;
        let mut out = vec![];
        for row in rows {
            out.push(row.map_err(|e| sql_err("events", e))?);
        }
        Ok(out)
    }

    pub fn events_after(&self, program: &str, seq: i64) -> Res<Vec<(i64, Value)>> {
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT seq, data FROM events WHERE program = ?1 AND seq > ?2 ORDER BY seq")
            .map_err(|e| sql_err("events", e))?;
        let rows = stmt
            .query_map(params![program, seq], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| sql_err("events", e))?;
        let mut out = vec![];
        for row in rows {
            let (seq, text) = row.map_err(|e| sql_err("events", e))?;
            out.push((
                seq,
                serde_json::from_str(&text)
                    .map_err(|e| format!("events: invalid JSON in store: {}", e))?,
            ));
        }
        Ok(out)
    }

    /// Append one ledger row and return the created entry: the row id
    /// (`seq`), the record timestamp, and the stored record.
    pub fn append_ledger(&self, record: &Value) -> Res<Value> {
        let conn = self.open_db()?;
        conn.execute(
            "INSERT INTO ledger (data) VALUES (?1)",
            params![compact_json(record)],
        )
        .map_err(|e| sql_err("ledger", e))?;
        Ok(make_obj(vec![
            ("id", Value::from(conn.last_insert_rowid())),
            ("ts", obj_get(record, "ts").cloned().unwrap_or(Value::Null)),
            ("record", record.clone()),
        ]))
    }

    /// One ledger record by row id (`seq`), the read side of append_ledger's id.
    pub fn read_ledger_entry(&self, id: i64) -> Res<Option<Value>> {
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT data FROM ledger WHERE seq = ?1")
            .map_err(|e| sql_err("ledger", e))?;
        let mut rows = stmt.query(params![id]).map_err(|e| sql_err("ledger", e))?;
        let Some(row) = rows.next().map_err(|e| sql_err("ledger", e))? else {
            return Ok(None);
        };
        let text: String = row.get(0).map_err(|e| sql_err("ledger", e))?;
        Ok(Some(serde_json::from_str(&text).map_err(|e| {
            format!("ledger: invalid JSON in store: {}", e)
        })?))
    }

    pub fn read_ledger(&self) -> Res<Vec<Value>> {
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT data FROM ledger ORDER BY seq")
            .map_err(|e| sql_err("ledger", e))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| sql_err("ledger", e))?;
        let mut out = vec![];
        for row in rows {
            let text = row.map_err(|e| sql_err("ledger", e))?;
            out.push(
                serde_json::from_str(&text)
                    .map_err(|e| format!("ledger: invalid JSON in store: {}", e))?,
            );
        }
        Ok(out)
    }

    // ------------------------------------------------------------ presence

    /// Upsert one agent presence row. The record must carry a non-empty
    /// `agent` and a parseable `last_seen`; a `state` it carries must be
    /// known. Fields absent from the report keep their stored value (a
    /// state-only heartbeat does not reset machine or session);
    /// `first_seen` is kept from the previous row, or set from `last_seen`
    /// on the first report. Returns the stored record.
    pub fn presence_upsert(&self, record: &Value) -> Res<Value> {
        let Some(report) = record.as_object() else {
            return zb_err("presence: record must be a JSON object");
        };
        let agent = get_str(record, "agent").unwrap_or_default();
        if agent.trim().is_empty() {
            return zb_err("presence: agent must not be empty");
        }
        if let Some(state) = get_str(record, "state") {
            if !PRESENCE_STATES.contains(&state.as_str()) {
                return zb_err(format!(
                    "presence: bad state: {} (allowed: {})",
                    mask_value_str(&state),
                    PRESENCE_STATES.join(", ")
                ));
            }
        }
        let last_seen = get_str(record, "last_seen").unwrap_or_default();
        parse_ts(&last_seen).map_err(|e| format!("presence: last_seen: {}", e))?;
        let conn = self.open_db()?;
        let previous: Option<String> = conn
            .query_row(
                "SELECT data FROM agent_presence WHERE agent = ?1",
                params![agent],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| sql_err("presence", e))?;
        let previous = previous
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let mut row = previous
            .as_ref()
            .and_then(|old| old.as_object().cloned())
            .unwrap_or_default();
        for (key, value) in report {
            row.insert(key.clone(), value.clone());
        }
        row.insert("agent".to_string(), Value::String(agent.clone()));
        let first_seen = row
            .get("first_seen")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| last_seen.clone());
        row.insert("first_seen".to_string(), Value::String(first_seen));
        if previous.is_none() {
            // Stable shape for readers on the first report; later reports
            // merge over it instead of resetting it.
            row.entry("session".to_string()).or_insert(Value::Null);
            row.entry("project".to_string()).or_insert(Value::Null);
            row.entry("state".to_string())
                .or_insert_with(|| Value::String("idle".to_string()));
        }
        let row = Value::Object(row);
        conn.execute(
            "INSERT INTO agent_presence (agent, data) VALUES (?1, ?2)
             ON CONFLICT(agent) DO UPDATE SET data = excluded.data",
            params![agent, compact_json(&row)],
        )
        .map_err(|e| sql_err("presence", e))?;
        Ok(row)
    }

    pub fn presence_get(&self, agent: &str) -> Res<Option<Value>> {
        let conn = self.open_db()?;
        let text: Option<String> = conn
            .query_row(
                "SELECT data FROM agent_presence WHERE agent = ?1",
                params![agent],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| sql_err("presence", e))?;
        match text {
            Some(text) => {
                Ok(Some(serde_json::from_str(&text).map_err(|e| {
                    format!("presence: invalid JSON in store: {}", e)
                })?))
            }
            None => Ok(None),
        }
    }

    /// Every presence row, ordered by agent. A row whose data is not JSON is
    /// reported as `{"_raw": text}` instead of failing the whole list, the
    /// same tolerance the web readers apply to record blobs.
    pub fn presence_list_conn(conn: &Connection) -> Res<Vec<Value>> {
        let mut stmt = conn
            .prepare("SELECT agent, data FROM agent_presence ORDER BY agent")
            .map_err(|e| sql_err("presence", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| sql_err("presence", e))?;
        let mut out = vec![];
        for row in rows {
            let (agent, text) = row.map_err(|e| sql_err("presence", e))?;
            let mut value = serde_json::from_str(&text)
                .unwrap_or_else(|_| make_obj(vec![("_raw", Value::String(text))]));
            // The primary key names the row even when its blob is corrupt:
            // the panel keys rows by it and refuses to control a corrupt one.
            if let Some(obj) = value.as_object_mut() {
                obj.entry("agent").or_insert(Value::String(agent));
            }
            out.push(value);
        }
        Ok(out)
    }

    // ------------------------------------------------------ agent events

    /// Append one addressed event for `agent`. `dedupe_key` makes the append
    /// idempotent per (agent, key): a second append with the same key is
    /// dropped and returns None. Returns the new seq.
    pub fn agent_event_append(
        &self,
        agent: &str,
        kind: &str,
        payload: &Value,
        dedupe_key: Option<&str>,
    ) -> Res<Option<i64>> {
        let agent = agent.trim();
        if agent.is_empty() {
            return zb_err("agent event: agent must not be empty");
        }
        if !AGENT_EVENT_KINDS.contains(&kind) {
            return zb_err(format!(
                "agent event: bad kind: {} (allowed: {})",
                mask_value_str(kind),
                AGENT_EVENT_KINDS.join(", ")
            ));
        }
        if !payload.is_object() {
            return zb_err("agent event: payload must be a JSON object");
        }
        let dedupe = match dedupe_key {
            Some(key) if key.trim().is_empty() => {
                return zb_err("agent event: dedupe key must not be empty")
            }
            Some(key) => Some(key.trim().to_string()),
            None => None,
        };
        let conn = self.open_db()?;
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO agent_events (agent, kind, dedupe_key, payload, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![agent, kind, dedupe, compact_json(payload), utc_now()],
            )
            .map_err(|e| sql_err("agent event", e))?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(conn.last_insert_rowid()))
    }

    /// One page of addressed events for `agent`, oldest first: seq greater
    /// than `cursor` (default 0) and not acked. The cursor is the caller's
    /// position, so an unacked event is redelivered until it is acked. A
    /// cursor older than retention is an error, never a silent skip. Also
    /// prunes expired events. Returns the page as JSON.
    pub fn agent_events_poll(&self, agent: &str, cursor: Option<i64>, limit: i64) -> Res<Value> {
        let agent = agent.trim();
        if agent.is_empty() {
            return zb_err("agent events: agent must not be empty");
        }
        let cursor = cursor.unwrap_or(0);
        if cursor < 0 {
            return zb_err("agent events: cursor must be >= 0");
        }
        if !(1..=AGENT_EVENTS_MAX_LIMIT).contains(&limit) {
            return zb_err(format!(
                "agent events: limit must be 1-{}",
                AGENT_EVENTS_MAX_LIMIT
            ));
        }
        let mut conn = self.open_db()?;
        prune_agent_events(&mut conn, chrono::Utc::now())?;
        let pruned = agent_events_pruned_through(&conn, agent)?;
        if cursor < pruned {
            return zb_err(format!(
                "agent events cursor {} is older than retention ({}s): events for {} through seq {} were pruned and cannot be replayed; resume from a newer cursor (latest_cursor from a poll, or poll with a large cursor to skip ahead)",
                cursor, AGENT_EVENT_RETENTION_SECONDS, agent, pruned
            ));
        }
        let acked_through: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM agent_events WHERE agent = ?1 AND acked_at IS NOT NULL",
                params![agent],
                |row| row.get(0),
            )
            .map_err(|e| sql_err("agent events", e))?;
        let latest: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM agent_events WHERE agent = ?1",
                params![agent],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| sql_err("agent events", e))?
            .max(pruned);
        let mut stmt = conn
            .prepare(
                "SELECT seq, kind, payload, created_at, acked_at FROM agent_events
                 WHERE agent = ?1 AND seq > ?2 AND acked_at IS NULL
                 ORDER BY seq LIMIT ?3",
            )
            .map_err(|e| sql_err("agent events", e))?;
        let rows = stmt
            .query_map(params![agent, cursor, limit], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(|e| sql_err("agent events", e))?;
        let mut events: Vec<Value> = vec![];
        for row in rows {
            let (seq, kind, payload, created_at, acked_at) =
                row.map_err(|e| sql_err("agent events", e))?;
            // Same tolerance as the presence reader: a corrupt payload is
            // reported as _raw instead of failing the whole page.
            let payload = serde_json::from_str::<Value>(&payload)
                .unwrap_or_else(|_| make_obj(vec![("_raw", Value::String(payload))]));
            events.push(make_obj(vec![
                ("seq", Value::from(seq)),
                ("kind", Value::String(kind)),
                ("payload", payload),
                ("created_at", Value::String(created_at)),
                (
                    "acked_at",
                    acked_at.map(Value::String).unwrap_or(Value::Null),
                ),
            ]));
        }
        let next_cursor = events
            .last()
            .and_then(|event| event.get("seq"))
            .and_then(Value::as_i64)
            .unwrap_or(cursor);
        Ok(make_obj(vec![
            ("agent", Value::String(agent.to_string())),
            ("cursor", Value::from(cursor)),
            ("acked_through", Value::from(acked_through)),
            ("events", Value::Array(events)),
            ("next_cursor", Value::from(next_cursor)),
            ("latest_cursor", Value::from(latest)),
        ]))
    }

    /// Acknowledge every event for `agent` up to `up_to` (inclusive). Acked
    /// events are never redelivered. Returns how many were newly acked.
    pub fn agent_events_ack(&self, agent: &str, up_to: i64) -> Res<i64> {
        let agent = agent.trim();
        if agent.is_empty() {
            return zb_err("agent events: agent must not be empty");
        }
        if up_to < 0 {
            return zb_err("agent events: ack must be >= 0");
        }
        let conn = self.open_db()?;
        let changed = conn
            .execute(
                "UPDATE agent_events SET acked_at = ?1
                 WHERE agent = ?2 AND seq <= ?3 AND acked_at IS NULL",
                params![utc_now(), agent, up_to],
            )
            .map_err(|e| sql_err("agent events", e))?;
        Ok(changed as i64)
    }

    /// Apply one web control command (#225) atomically: queue its `control`
    /// event, append the audit row and update the agent's presence in one
    /// IMMEDIATE transaction. `command_id` is the idempotency key: a replay
    /// returns the original outcome as Duplicate and changes nothing.
    /// pause/stop only mark presence.
    ///
    /// Presence effects: `pause` stores `state: paused` and remembers the
    /// reported state in `paused_from`; `resume` restores it (idle when
    /// unknown) and clears `paused_from`; `stop` pauses like `pause` and
    /// stamps `stopped_at`; `message` only records `last_control`. Every
    /// command stamps `last_control` and leaves `last_seen` alone, so an
    /// offline agent still reads offline.
    pub fn agent_control_apply(
        &self,
        agent: &str,
        action: &str,
        command_id: &str,
        args: &Value,
        actor: &str,
    ) -> Res<AgentControlOutcome> {
        let agent = agent.trim();
        if agent.is_empty() {
            return zb_err("control: agent must not be empty");
        }
        if !AGENT_CONTROL_ACTIONS.contains(&action) {
            return zb_err(format!(
                "control: bad action: {} (allowed: {})",
                mask_value_str(action),
                AGENT_CONTROL_ACTIONS.join(", ")
            ));
        }
        let command_id = command_id.trim();
        if command_id.is_empty() {
            return zb_err("control: command_id must not be empty");
        }
        let actor = actor.trim();
        if actor.is_empty() {
            return zb_err("control: actor must not be empty");
        }
        let Some(args) = args.as_object() else {
            return zb_err("control: args must be a JSON object");
        };
        let mut conn = self.open_db()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| sql_err("control", e))?;
        let presence_text: Option<String> = tx
            .query_row(
                "SELECT data FROM agent_presence WHERE agent = ?1",
                params![agent],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| sql_err("presence", e))?;
        let Some(presence_text) = presence_text else {
            return Ok(AgentControlOutcome::UnknownAgent);
        };
        let previous: Option<(String, i64)> = tx
            .query_row(
                "SELECT action, event_seq FROM agent_control_audit
                 WHERE agent = ?1 AND command_id = ?2",
                params![agent, command_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| sql_err("control audit", e))?;
        if let Some((recorded_action, event_seq)) = previous {
            return Ok(AgentControlOutcome::Duplicate(make_obj(vec![
                ("ok", Value::Bool(true)),
                ("deduplicated", Value::Bool(true)),
                ("agent", Value::String(agent.to_string())),
                ("action", Value::String(recorded_action)),
                ("command_id", Value::String(command_id.to_string())),
                ("event_seq", Value::from(event_seq)),
            ])));
        }
        let now = utc_now();
        let mut payload = args.clone();
        payload.insert("action".to_string(), Value::String(action.to_string()));
        payload.insert(
            "command_id".to_string(),
            Value::String(command_id.to_string()),
        );
        payload.insert("actor".to_string(), Value::String(actor.to_string()));
        payload.insert("queued_at".to_string(), Value::String(now.clone()));
        let payload = Value::Object(payload);
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO agent_events (agent, kind, dedupe_key, payload, created_at)
                 VALUES (?1, 'control', ?2, ?3, ?4)",
                params![agent, command_id, compact_json(&payload), now],
            )
            .map_err(|e| sql_err("agent event", e))?;
        if inserted == 0 {
            // The event already exists without a matching audit row (a
            // defensive path: both are written in this transaction).
            // Rebuild the replay outcome from the queued event instead of
            // failing the request.
            let (event_seq, payload_text): (i64, String) = tx
                .query_row(
                    "SELECT seq, payload FROM agent_events
                     WHERE agent = ?1 AND dedupe_key = ?2",
                    params![agent, command_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| sql_err("agent event", e))?;
            let recorded_action = serde_json::from_str::<Value>(&payload_text)
                .ok()
                .and_then(|payload| {
                    payload
                        .get("action")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| action.to_string());
            return Ok(AgentControlOutcome::Duplicate(make_obj(vec![
                ("ok", Value::Bool(true)),
                ("deduplicated", Value::Bool(true)),
                ("agent", Value::String(agent.to_string())),
                ("action", Value::String(recorded_action)),
                ("command_id", Value::String(command_id.to_string())),
                ("event_seq", Value::from(event_seq)),
            ])));
        }
        let event_seq = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO agent_control_audit
             (agent, command_id, action, actor, payload, event_seq, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                agent,
                command_id,
                action,
                actor,
                compact_json(&payload),
                event_seq,
                now
            ],
        )
        .map_err(|e| sql_err("control audit", e))?;
        // A corrupt presence row is refused like the read path tolerates
        // it: the caller gets a typed outcome (web: 409), and the rollback
        // leaves the row exactly as it was instead of overwriting data the
        // merge cannot understand.
        let Ok(mut record) = serde_json::from_str::<Value>(&presence_text) else {
            return Ok(AgentControlOutcome::CorruptPresence);
        };
        {
            let Some(obj) = record.as_object_mut() else {
                return Ok(AgentControlOutcome::CorruptPresence);
            };
            let reported = obj
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("idle")
                .to_string();
            obj.insert(
                "last_control".to_string(),
                make_obj(vec![
                    ("action", Value::String(action.to_string())),
                    ("command_id", Value::String(command_id.to_string())),
                    ("at", Value::String(now.clone())),
                ]),
            );
            match action {
                "pause" => {
                    if reported != "paused" {
                        obj.insert("paused_from".to_string(), Value::String(reported));
                    }
                    obj.insert("state".to_string(), Value::String("paused".to_string()));
                }
                "resume" => {
                    // Restore only while the paused state this control wrote
                    // is still current: a heartbeat that reported busy/idle
                    // meanwhile wins over the remembered pre-pause state.
                    let current = obj.get("state").and_then(Value::as_str).unwrap_or("idle");
                    if current == "paused" {
                        let restored = obj
                            .get("paused_from")
                            .and_then(Value::as_str)
                            .filter(|state| *state == "busy" || *state == "idle")
                            .unwrap_or("idle")
                            .to_string();
                        obj.insert("state".to_string(), Value::String(restored));
                    }
                    obj.remove("paused_from");
                    obj.remove("stopped_at");
                }
                "stop" => {
                    if reported != "paused" {
                        obj.insert("paused_from".to_string(), Value::String(reported));
                    }
                    obj.insert("state".to_string(), Value::String("paused".to_string()));
                    obj.insert("stopped_at".to_string(), Value::String(now.clone()));
                }
                _ => {}
            }
        }
        tx.execute(
            "UPDATE agent_presence SET data = ?1 WHERE agent = ?2",
            params![compact_json(&record), agent],
        )
        .map_err(|e| sql_err("presence", e))?;
        tx.commit().map_err(|e| sql_err("control", e))?;
        Ok(AgentControlOutcome::Applied(make_obj(vec![
            ("ok", Value::Bool(true)),
            ("deduplicated", Value::Bool(false)),
            ("agent", Value::String(agent.to_string())),
            ("action", Value::String(action.to_string())),
            ("command_id", Value::String(command_id.to_string())),
            ("event_seq", Value::from(event_seq)),
            ("presence", record),
        ])))
    }

    pub fn program_candidates(&self, reference: &str) -> Res<Vec<PathBuf>> {
        if reference.contains('/') {
            let (p, h) = split_program_ref(reference)?;
            let path = self.program_file(&p, &h)?;
            return Ok(if self.record_exists(&path) {
                vec![path]
            } else {
                vec![]
            });
        }
        let handle = check_component("handle", reference)?;
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT platform FROM programs WHERE handle = ?1 ORDER BY platform")
            .map_err(|e| sql_err("programs", e))?;
        let rows = stmt
            .query_map(params![handle], |row| row.get::<_, String>(0))
            .map_err(|e| sql_err("programs", e))?;
        let mut out = vec![];
        for row in rows {
            let platform = row.map_err(|e| sql_err("programs", e))?;
            out.push(self.program_file(&platform, &handle)?);
        }
        Ok(out)
    }

    pub fn resolve_program(&self, reference: &str) -> Res<PathBuf> {
        let candidates = self.program_candidates(reference)?;
        if candidates.is_empty() {
            return zb_err(format!("program not found: {}", name_text_str(reference)));
        }
        if candidates.len() > 1 {
            let names: Vec<String> = candidates
                .iter()
                .map(|p| {
                    let plat = p
                        .parent()
                        .and_then(|d| d.parent())
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let handle = p
                        .parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    format!("{}/{}", plat, handle)
                })
                .collect();
            return zb_err(format!(
                "ambiguous program ref '{}': {}",
                name_text_str(reference),
                names.join(", ")
            ));
        }
        let record = candidates[0].clone();
        if let Some(dir) = record.parent() {
            require_record_dir(self, dir)?;
        }
        Ok(record)
    }

    pub fn load_program(&self, reference: &str) -> Res<(PathBuf, Value)> {
        let path = self.resolve_program(reference)?;
        let value = self.read_record(&path)?;
        ensure_object(&value, &path, "program")?;
        Ok((path.clone(), value))
    }

    pub fn finding_candidates(&self, reference: &str) -> Res<Vec<PathBuf>> {
        if reference.contains('/') {
            let (p, h, s) = split_finding_path(reference)?;
            let path = self.finding_dir(&p, &h, &s)?;
            return Ok(if self.record_exists(&path) {
                vec![path]
            } else {
                vec![]
            });
        }
        let slug = check_component("slug", reference)?;
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare(
                "SELECT platform, handle FROM findings WHERE slug = ?1 ORDER BY platform, handle",
            )
            .map_err(|e| sql_err("findings", e))?;
        let rows = stmt
            .query_map(params![slug], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| sql_err("findings", e))?;
        let mut out = vec![];
        for row in rows {
            let (platform, handle) = row.map_err(|e| sql_err("findings", e))?;
            out.push(self.finding_dir(&platform, &handle, &slug)?);
        }
        Ok(out)
    }

    pub fn resolve_finding(&self, reference: &str) -> Res<PathBuf> {
        let candidates = self.finding_candidates(reference)?;
        if candidates.is_empty() {
            return zb_err(format!("finding not found: {}", name_text_str(reference)));
        }
        if candidates.len() > 1 {
            let names: Vec<String> = candidates
                .iter()
                .map(|p| {
                    // parts[-3:] = platform/handle/slug
                    let dir = p.clone();
                    let parts: Vec<String> = dir
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().to_string())
                        .collect();
                    let n = parts.len();
                    if n >= 3 {
                        parts[n - 3..].join("/")
                    } else {
                        dir.display().to_string()
                    }
                })
                .collect();
            return zb_err(format!(
                "ambiguous finding ref '{}': {}",
                name_text_str(reference),
                names.join(", ")
            ));
        }
        require_record_dir(self, &candidates[0])?;
        Ok(candidates[0].clone())
    }

    pub fn load_finding(&self, reference: &str) -> Res<(PathBuf, Value)> {
        let path = self.resolve_finding(reference)?;
        let value = self.read_record(&path)?;
        ensure_object(&value, &path, "finding")?;
        Ok((path.clone(), value))
    }

    pub fn hunt_candidates(&self, reference: &str) -> Res<Vec<PathBuf>> {
        let text = check_hunt_ref(reference)?;
        let conn = self.open_db()?;
        let mut stmt = conn
            .prepare("SELECT name FROM hunts ORDER BY name")
            .map_err(|e| sql_err("hunts", e))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| sql_err("hunts", e))?;
        let mut matches = vec![];
        for row in rows {
            let dir_name = check_component("hunt", &row.map_err(|e| sql_err("hunts", e))?)?;
            if dir_name == text || hunt_slug_of(&dir_name).as_deref() == Some(text.as_str()) {
                matches.push(self.root.join("hunts").join(&dir_name).join("hunt.json"));
            }
        }
        Ok(matches)
    }

    pub fn resolve_hunt(&self, reference: &str) -> Res<PathBuf> {
        let candidates = self.hunt_candidates(reference)?;
        if candidates.is_empty() {
            return zb_err(format!("hunt not found: {}", name_text_str(reference)));
        }
        if candidates.len() > 1 {
            let names: Vec<String> = candidates
                .iter()
                .map(|p| {
                    p.parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                })
                .collect();
            return zb_err(format!(
                "ambiguous hunt ref '{}': {}",
                name_text_str(reference),
                names.join(", ")
            ));
        }
        let record = candidates[0].clone();
        if let Some(dir) = record.parent() {
            require_record_dir(self, dir)?;
        }
        Ok(record)
    }

    pub fn load_hunt(&self, reference: &str) -> Res<(PathBuf, Value)> {
        let path = self.resolve_hunt(reference)?;
        let value = self.read_record(&path)?;
        ensure_object(&value, &path, "hunt")?;
        Ok((path.clone(), value))
    }
}

pub fn hunt_slug_of(dir_name: &str) -> Option<String> {
    // ^(\d{4}-\d{2}-\d{2})-(.+)$
    let bytes = dir_name.as_bytes();
    if bytes.len() > 11
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'-'
        && bytes[..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
    {
        Some(dir_name[11..].to_string())
    } else {
        None
    }
}

fn insert_event_row(conn: &Connection, program: &str, record: &Value) -> Res<()> {
    conn.execute(
        "INSERT INTO events (program, data) VALUES (?1, ?2)",
        params![program, compact_json(record)],
    )
    .map(|_| ())
    .map_err(|e| sql_err("events", e))
}

fn finding_creation_event(data: &Value, slug: &str) -> Res<Option<(String, Value)>> {
    let Some(program_ref) = get_str(data, "program").filter(|text| !text.trim().is_empty()) else {
        return Ok(None);
    };
    if split_program_ref(&program_ref).is_err() {
        return Ok(None);
    }
    let finding = get_str(data, "id")
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| slug.to_string());
    let state = data.get("state").cloned().unwrap_or(Value::Null);
    let event = make_obj(vec![
        ("ts", Value::String(utc_now())),
        ("event", Value::String("finding_set".to_string())),
        ("actor", Value::String(actor_name())),
        ("finding", Value::String(finding)),
        (
            "data",
            make_obj(vec![("state_from", Value::Null), ("state_to", state)]),
        ),
    ]);
    refuse_secrets(&event)?;
    Ok(Some((program_ref, event)))
}

pub fn actor_name() -> String {
    match std::env::var("USER") {
        Ok(u) if !u.is_empty() => u,
        _ => "zb".to_string(),
    }
}

pub fn append_event(
    store: &Store,
    program: Option<&str>,
    event: &str,
    data: Option<Value>,
    finding: Option<&str>,
) -> Res<()> {
    let Some(program_ref) = program else {
        return Ok(());
    };
    if program_ref.is_empty() {
        return Ok(());
    }
    let (platform, handle) = split_program_ref(program_ref)?;
    if !store.program_exists(&platform, &handle) {
        return Ok(());
    }
    let mut record = make_obj(vec![
        ("ts", Value::String(utc_now())),
        ("event", Value::String(event.to_string())),
        ("actor", Value::String(actor_name())),
        ("data", data.unwrap_or_else(|| Value::Object(Map::new()))),
    ]);
    if let Some(f) = finding {
        obj_mut(&mut record)?.insert("finding".to_string(), Value::String(f.to_string()));
    }
    refuse_secrets(&record)?;
    store.append_event_record(program_ref, &record)?;
    debug_assert!(
        EVENT_DISPATCH_HOOK.get().is_some(),
        "zb-core store append without registered event dispatch hook"
    );
    if let Some(hook) = EVENT_DISPATCH_HOOK.get() {
        hook(store, program_ref, &record);
    }
    Ok(())
}

pub fn new_program(platform: &str, handle: &str, fields: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    let pairs: Vec<(&str, Value)> = vec![
        ("platform", Value::String(platform.to_string())),
        ("handle", Value::String(handle.to_string())),
        ("name", Value::Null),
        ("vendor", Value::Null),
        ("url", Value::Null),
        ("policy_url", Value::Null),
        ("state", Value::String("unknown".to_string())),
        ("offers_bounties", Value::Null),
        ("idv_required", Value::Null),
        ("paid_90d", Value::Null),
        ("scope", Value::Array(vec![])),
        ("payout", Value::Object(Map::new())),
        ("gate", Value::Object(Map::new())),
        ("policy", Value::Null),
        ("tags", Value::Array(vec![])),
    ];
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    for (k, v) in fields {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

pub fn parse_value(text: &str) -> Value {
    serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.to_string()))
}

pub fn parse_assignments(pairs: &[String]) -> Res<Value> {
    let mut result = Map::new();
    for pair in pairs {
        let Some(eq) = pair.find('=') else {
            return zb_err(format!("expected key=value: {}", mask_value_str(pair)));
        };
        let key = &pair[..eq];
        if key.is_empty() {
            return zb_err(format!("expected key=value: {}", mask_value_str(pair)));
        }
        result.insert(key.to_string(), parse_value(&pair[eq + 1..]));
    }
    Ok(Value::Object(result))
}

pub fn apply_assignments(record: &mut Value, assignments: &Value) -> Res<()> {
    if !record.is_object() {
        return zb_err("record must be a JSON object");
    }
    let Some(obj) = assignments.as_object() else {
        return Ok(());
    };
    for (key, value) in obj.iter() {
        let parts: Vec<&str> = key.split('.').collect();
        if parts.iter().any(|p| p.is_empty()) {
            return zb_err(format!("invalid key: {}", mask_value_str(key)));
        }
        apply_dotted(record, &parts, value.clone())?;
    }
    Ok(())
}

fn apply_dotted(current: &mut Value, parts: &[&str], value: Value) -> Res<()> {
    if !current.is_object() {
        *current = Value::Object(Map::new());
    }
    let obj = obj_mut(current)?;
    if parts.len() == 1 {
        obj.insert(parts[0].to_string(), value);
        return Ok(());
    }
    let child = obj
        .entry(parts[0].to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !child.is_object() {
        *child = Value::Object(Map::new());
    }
    apply_dotted(child, &parts[1..], value)
}

pub fn print_records(records: &[Value], as_json: bool, row: impl Fn(&Value) -> String) {
    if as_json {
        print_json(&Value::Array(records.to_vec()));
        return;
    }
    for record in records {
        println!("{}", row(record));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presence(last_seen: &str, state: &str) -> Value {
        make_obj(vec![
            ("agent", Value::String("hunter-a".to_string())),
            ("state", Value::String(state.to_string())),
            ("last_seen", Value::String(last_seen.to_string())),
        ])
    }

    #[test]
    fn presence_effective_state_flips_to_offline_past_the_timeout() {
        let now = "2026-12-17T12:00:00Z";
        let fresh = presence("2026-12-17T11:59:00Z", "busy");
        assert_eq!(
            presence_effective_state(&fresh, now, PRESENCE_OFFLINE_SECONDS),
            "busy"
        );
        // Exactly at the timeout is still online; one second past is not.
        let boundary = presence("2026-12-17T11:58:00Z", "busy");
        assert_eq!(
            presence_effective_state(&boundary, now, PRESENCE_OFFLINE_SECONDS),
            "busy"
        );
        let stale = presence("2026-12-17T11:57:59Z", "busy");
        assert_eq!(
            presence_effective_state(&stale, now, PRESENCE_OFFLINE_SECONDS),
            "offline"
        );
        // A paused agent is paused, not offline, while its report is fresh.
        let paused = presence("2026-12-17T11:59:30Z", "paused");
        assert_eq!(
            presence_effective_state(&paused, now, PRESENCE_OFFLINE_SECONDS),
            "paused"
        );
        // An unreadable timestamp is offline, never a fake online.
        let bad = presence("not-a-time", "busy");
        assert_eq!(
            presence_effective_state(&bad, now, PRESENCE_OFFLINE_SECONDS),
            "offline"
        );
        // A clock-skewed future timestamp is clamped to now: online today,
        // not online forever.
        let future = presence("2027-01-01T00:00:00Z", "busy");
        assert_eq!(
            presence_effective_state(&future, now, PRESENCE_OFFLINE_SECONDS),
            "busy"
        );
        assert_eq!(
            presence_effective_state(&future, "2027-01-01T00:03:00Z", PRESENCE_OFFLINE_SECONDS),
            "offline"
        );
        // The timeout is a parameter, so tests can pin a different one.
        let long = presence("2026-12-17T11:00:00Z", "idle");
        assert_eq!(presence_effective_state(&long, now, 2 * 3600), "idle");
        assert_eq!(presence_effective_state(&long, now, 60), "offline");
    }

    fn test_store() -> Store {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/zb-tests/core-presence")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(dir);
        store.init().unwrap();
        store
    }

    #[test]
    fn presence_upsert_merges_reports_and_keeps_first_seen() {
        let store = test_store();
        let full = make_obj(vec![
            ("agent", Value::String("hunter-a".to_string())),
            ("machine", Value::String("machine-a".to_string())),
            ("session", Value::String("session-a".to_string())),
            ("project", Value::String("project-a".to_string())),
            ("state", Value::String("busy".to_string())),
            (
                "last_seen",
                Value::String("2026-12-17T12:00:00Z".to_string()),
            ),
        ]);
        let first = store.presence_upsert(&full).unwrap();
        assert_eq!(
            get_str(&first, "first_seen").as_deref(),
            Some("2026-12-17T12:00:00Z")
        );

        // A state-only heartbeat at a later time keeps identity fields...
        let heartbeat = make_obj(vec![
            ("agent", Value::String("hunter-a".to_string())),
            ("state", Value::String("idle".to_string())),
            (
                "last_seen",
                Value::String("2026-12-17T12:00:30Z".to_string()),
            ),
        ]);
        let second = store.presence_upsert(&heartbeat).unwrap();
        assert_eq!(get_str(&second, "machine").as_deref(), Some("machine-a"));
        assert_eq!(get_str(&second, "session").as_deref(), Some("session-a"));
        assert_eq!(get_str(&second, "project").as_deref(), Some("project-a"));
        assert_eq!(get_str(&second, "state").as_deref(), Some("idle"));
        assert_eq!(
            get_str(&second, "last_seen").as_deref(),
            Some("2026-12-17T12:00:30Z")
        );
        assert_eq!(
            get_str(&second, "first_seen").as_deref(),
            Some("2026-12-17T12:00:00Z"),
            "first_seen survives later reports"
        );
        assert_eq!(
            store.presence_get("hunter-a").unwrap().as_ref(),
            Some(&second)
        );

        // ...while a field the report does carry replaces the stored one.
        let cleared = make_obj(vec![
            ("agent", Value::String("hunter-a".to_string())),
            ("project", Value::Null),
            (
                "last_seen",
                Value::String("2026-12-17T12:01:00Z".to_string()),
            ),
        ]);
        let third = store.presence_upsert(&cleared).unwrap();
        assert_eq!(third.get("project"), Some(&Value::Null));
        assert_eq!(get_str(&third, "state").as_deref(), Some("idle"));
    }

    #[test]
    fn presence_list_reports_a_corrupt_row_as_raw() {
        let store = test_store();
        let conn = store.open_db().unwrap();
        conn.execute(
            "INSERT INTO agent_presence (agent, data) VALUES ('broken', 'not-json')",
            [],
        )
        .unwrap();
        let rows = Store::presence_list_conn(&conn).unwrap();
        let broken = rows
            .iter()
            .find(|row| row.get("_raw").is_some())
            .expect("corrupt row is reported, not fatal");
        assert_eq!(get_str(broken, "_raw").as_deref(), Some("not-json"));
    }

    fn append_control(store: &Store, agent: &str, action: &str) -> i64 {
        store
            .agent_event_append(
                agent,
                "control",
                &make_obj(vec![("action", Value::String(action.to_string()))]),
                None,
            )
            .unwrap()
            .expect("a fresh event is inserted")
    }

    fn seqs(poll: &Value) -> Vec<i64> {
        poll["events"]
            .as_array()
            .expect("events array")
            .iter()
            .map(|event| event["seq"].as_i64().expect("seq"))
            .collect()
    }

    #[test]
    fn agent_events_replay_from_a_cursor_across_a_store_reopen() {
        let store = test_store();
        let first = append_control(&store, "hunter-a", "pause");
        let second = append_control(&store, "hunter-a", "resume");
        // A new instance on the same root is a restarted process: the events
        // are in SQLite, not in memory.
        let reopened = Store::new(store.root.clone());
        let poll = reopened
            .agent_events_poll("hunter-a", Some(0), 100)
            .unwrap();
        assert_eq!(seqs(&poll), vec![first, second]);
        assert_eq!(poll["next_cursor"], Value::from(second));
        assert_eq!(poll["latest_cursor"], Value::from(second));
        // An explicit cursor replays exactly what the caller has not seen.
        let poll = reopened
            .agent_events_poll("hunter-a", Some(first), 100)
            .unwrap();
        assert_eq!(seqs(&poll), vec![second]);
        // The same cursor polled twice redelivers: at-least-once until acked.
        let again = reopened
            .agent_events_poll("hunter-a", Some(0), 100)
            .unwrap();
        assert_eq!(seqs(&again), vec![first, second]);
    }

    #[test]
    fn agent_events_ack_stops_redelivery() {
        let store = test_store();
        let first = append_control(&store, "hunter-a", "pause");
        let second = append_control(&store, "hunter-a", "resume");
        let poll = store.agent_events_poll("hunter-a", None, 100).unwrap();
        assert_eq!(seqs(&poll), vec![first, second]);
        assert_eq!(poll["acked_through"], Value::from(0));
        assert_eq!(store.agent_events_ack("hunter-a", second).unwrap(), 2);
        // Acked events are never redelivered, not even from an old cursor.
        for cursor in [None, Some(0)] {
            let poll = store.agent_events_poll("hunter-a", cursor, 100).unwrap();
            assert!(seqs(&poll).is_empty(), "cursor {:?}: {}", cursor, poll);
        }
        let poll = store.agent_events_poll("hunter-a", None, 100).unwrap();
        assert_eq!(poll["acked_through"], Value::from(second));
        // Acking again changes nothing.
        assert_eq!(store.agent_events_ack("hunter-a", second).unwrap(), 0);
    }

    #[test]
    fn agent_events_are_addressed_to_one_agent() {
        let store = test_store();
        let a = append_control(&store, "hunter-a", "pause-a");
        let b = append_control(&store, "hunter-b", "pause-b");
        let poll_a = store.agent_events_poll("hunter-a", None, 100).unwrap();
        assert_eq!(seqs(&poll_a), vec![a]);
        assert_eq!(
            poll_a["events"][0]["payload"]["action"],
            Value::from("pause-a")
        );
        let poll_b = store.agent_events_poll("hunter-b", None, 100).unwrap();
        assert_eq!(seqs(&poll_b), vec![b]);
        // An ack is addressed too: acking A leaves B untouched.
        store.agent_events_ack("hunter-a", a).unwrap();
        let poll_b = store.agent_events_poll("hunter-b", None, 100).unwrap();
        assert_eq!(seqs(&poll_b), vec![b]);
    }

    #[test]
    fn agent_event_dedupe_key_inserts_once_per_agent() {
        let store = test_store();
        let key = "command-1";
        let payload = make_obj(vec![("action", Value::String("pause".to_string()))]);
        let first = store
            .agent_event_append("hunter-a", "control", &payload, Some(key))
            .unwrap();
        assert!(first.is_some());
        let again = store
            .agent_event_append("hunter-a", "control", &payload, Some(key))
            .unwrap();
        assert_eq!(again, None, "the same key is enqueued once");
        // The key is scoped to the addressed agent, not global.
        let other = store
            .agent_event_append("hunter-b", "control", &payload, Some(key))
            .unwrap();
        assert!(other.is_some());
        assert_eq!(
            seqs(&store.agent_events_poll("hunter-a", None, 100).unwrap()).len(),
            1
        );
    }

    #[test]
    fn agent_events_cursor_older_than_retention_is_an_expiry_error() {
        let store = test_store();
        let old = append_control(&store, "hunter-a", "pause");
        let fresh = append_control(&store, "hunter-a", "resume");
        // Age the first event past retention and prune at now.
        let mut conn = store.open_db().unwrap();
        conn.execute(
            "UPDATE agent_events SET created_at = '2000-01-01T00:00:00Z' WHERE seq = ?1",
            params![old],
        )
        .unwrap();
        prune_agent_events(&mut conn, chrono::Utc::now()).unwrap();
        let err = store
            .agent_events_poll("hunter-a", Some(0), 100)
            .unwrap_err();
        assert!(err.contains("retention"), "{}", err);
        assert!(err.contains("cursor 0"), "{}", err);
        // The watermark is the resume point: nothing older can be asked for,
        // and the surviving event is still delivered.
        let poll = store.agent_events_poll("hunter-a", Some(old), 100).unwrap();
        assert_eq!(seqs(&poll), vec![fresh]);
    }

    #[test]
    fn prune_rolls_back_the_delete_when_the_watermark_write_fails() {
        let store = test_store();
        let old = append_control(&store, "hunter-a", "pause");
        let mut conn = store.open_db().unwrap();
        conn.execute(
            "UPDATE agent_events SET created_at = '2000-01-01T00:00:00Z' WHERE seq = ?1",
            params![old],
        )
        .unwrap();
        // Force the watermark upsert to fail after the delete ran: with the
        // two statements in one transaction the delete must roll back, so a
        // crash can never prune events without recording their watermark.
        conn.execute_batch("DROP TABLE agent_event_meta").unwrap();
        assert!(prune_agent_events(&mut conn, chrono::Utc::now()).is_err());
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_events WHERE seq = ?1",
                params![old],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 1, "the delete rolled back with the failed watermark");
    }

    #[test]
    fn agent_event_append_validates_agent_kind_and_payload() {
        let store = test_store();
        let payload = make_obj(vec![]);
        let err = store
            .agent_event_append("hunter-a", "not-a-kind", &payload, None)
            .unwrap_err();
        assert!(
            err.contains("bad kind") && err.contains("control"),
            "{}",
            err
        );
        let err = store
            .agent_event_append("  ", "control", &payload, None)
            .unwrap_err();
        assert!(err.contains("agent"), "{}", err);
        let err = store
            .agent_event_append("hunter-a", "control", &Value::String("x".to_string()), None)
            .unwrap_err();
        assert!(err.contains("payload"), "{}", err);
    }

    #[test]
    fn migration_to_v10_adds_finding_updated_at_and_backfills_submitted() {
        let store = test_store();
        let conn = store.open_db().unwrap();
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS findings_updated_at_insert;
             DROP TRIGGER IF EXISTS findings_updated_at_update;
             CREATE TABLE findings_v9 (
               platform TEXT NOT NULL,
               handle TEXT NOT NULL,
               slug TEXT NOT NULL,
               data TEXT NOT NULL,
               PRIMARY KEY (platform, handle, slug)
             );
             INSERT INTO findings_v9 (platform, handle, slug, data) VALUES
               ('hackerone', 'acme', 'with-submitted', '{\"id\":\"with-submitted\",\"submitted\":\"2026-01-02T03:04:05Z\"}'),
               ('hackerone', 'acme', 'without-submitted', '{\"id\":\"without-submitted\"}');
             DROP TABLE findings;
             ALTER TABLE findings_v9 RENAME TO findings;
             UPDATE schema_version SET version = 9;",
        )
        .unwrap();
        drop(conn);

        store.bootstrap_schema().unwrap();

        let conn = store.open_db().unwrap();
        let version: i64 = conn
            .query_row("SELECT version FROM schema_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let backfilled: Option<String> = conn
            .query_row(
                "SELECT updated_at FROM findings WHERE slug = 'with-submitted'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(backfilled.as_deref(), Some("2026-01-02T03:04:05Z"));
        let absent: Option<String> = conn
            .query_row(
                "SELECT updated_at FROM findings WHERE slug = 'without-submitted'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(absent, None);
    }

    #[test]
    fn finding_updated_at_triggers_follow_insert_and_update() {
        let store = test_store();
        let conn = store.open_db().unwrap();
        conn.execute(
            "INSERT INTO findings (platform, handle, slug, data) VALUES ('hackerone', 'acme', 's', '{\"id\":\"s\"}')",
            [],
        )
        .unwrap();
        let inserted: Option<String> = conn
            .query_row(
                "SELECT updated_at FROM findings WHERE slug = 's'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let inserted = inserted.expect("insert sets updated_at");
        assert_eq!(
            inserted.len(),
            24,
            "UTC ISO 8601 with milliseconds: {inserted}"
        );
        assert_eq!(&inserted[10..11], "T", "{inserted}");
        assert!(inserted.ends_with('Z'), "{inserted}");

        // An explicit updated_at is kept on insert and on update.
        conn.execute(
            "INSERT INTO findings (platform, handle, slug, data, updated_at) VALUES ('hackerone', 'acme', 'explicit', '{\"id\":\"explicit\"}', '2025-05-05T05:05:05Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE findings SET updated_at = '2000-01-01T00:00:00Z' WHERE slug = 's'",
            [],
        )
        .unwrap();
        let pinned: String = conn
            .query_row(
                "SELECT updated_at FROM findings WHERE slug = 's'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pinned, "2000-01-01T00:00:00Z");

        // Updating the record data moves updated_at to now.
        conn.execute(
            "UPDATE findings SET data = '{\"id\":\"s\",\"title\":\"changed\"}' WHERE slug = 's'",
            [],
        )
        .unwrap();
        let changed: String = conn
            .query_row(
                "SELECT updated_at FROM findings WHERE slug = 's'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_ne!(changed, "2000-01-01T00:00:00Z");
        assert!(changed.ends_with('Z'), "{changed}");

        // A self-update of updated_at alone must not loop or drop the row.
        conn.execute(
            "UPDATE findings SET updated_at = updated_at WHERE slug = 's'",
            [],
        )
        .unwrap();
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM findings WHERE slug = 's'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
    }
}
