# zb: bug-bounty data store

`zb` owns writes, validation and path lookup for a bug-bounty data store.
Records, events and the ledger live in one SQLite database (`store.db`, WAL
mode); finding and hunt directories stay on disk for reports, forms, notes,
evidence and git repos. Agents read and write record data through the MCP
tools (`get_record`, `list_findings`, `update_finding`, ...) or read with
`sqlite3`; MCP is the only way to write records by hand. The CLI keeps the
commands that are not record writes: `mcp`, `serve`, `auth`, `init`,
`doctor`, `file`, `version`, `gc`, `video`, `import`, `finding remote`,
`finding migrate`, `config set`, `workspace`, `schema`, `cvss`, `account`
and `wiki` reads. A record command run by hand is refused and names the MCP
tool to call instead.

`crates/cli/` is a Rust crate whose binary is `zb` (see docs/dev/architecture.md). `zb` is POSIX-only
(file locking via `flock`; Windows is not supported), shells out to `git`
and `curl` (for policy fetches); `install.sh` additionally needs `python3`.
Its recipes assume a POSIX shell with `jq` and `rg`.

## Store and workspace

The store holds data. The workspace is the directory agents work in. They are
separate.

```text
<store>/                          resolved store root (see Runtime directories)
├── .zubug                        {"version": 1, "role": "store"}
├── config.json                   {workspace, payout_gate, installed, releases, snapshots}
├── store.db                      SQLite (WAL): the record store
│   ├── schema_version            one row: the schema version
│   ├── platforms / vendors      id, data (JSON)
│   ├── programs                 platform, handle, data
│   ├── hunts                    name (<date>-<slug>), data
│   ├── findings                 platform, handle, slug, data, updated_at (last write time)
│   ├── events                   seq, program, data (one row per event)
│   ├── finding_reach            program, finding, state, seq, ts (earliest reach per state)
│   ├── ledger                   seq, data (one row per ledger entry)
│   ├── snapshots                subject_kind, subject, kind, name, version, source, fetched_at, sha256, text, html, sizes
│   ├── campaigns / campaign_budget_settings / campaign_stops / campaign_slots
│   ├── campaign_machines / campaign_machine_joins / campaign_sessions / campaign_reported_findings
│   └── campaign_requests / campaign_grants
├── configs/
│   ├── releases/<release>/       {AGENTS.md, agents/, plugins/, skills/, bin/zb}
│   └── current -> releases/<release>
├── programs/<platform>/<handle>/ {policy.md, notes.md}
├── hunts/<YYYY-MM-DD>-<slug>/    {notes.md}  (hunt record is in store.db)
├── findings/<platform>/<handle>/<slug>/  {FORM.md, NOTES.md, POC.mp4, attachments/, .gitignore, .git/, .scratch/}
└── archive/
```

With `history.track=documents` the store root also has a `.gitignore` and a
`.git/` (see History of the documents).

`zb init` creates `store.db` (and its tables) beside the store marker;
`zb doctor` checks the schema version and database integrity. Paths such as
`programs/<platform>/<handle>/program.json` remain the record identity used
by MCP `get_path` and the CLI, but no such file exists: the row behind the
path does.

The store must live on a local filesystem on a single host. SQLite WAL mode
needs shared memory and POSIX locks (`store.db-wal`, `store.db-shm`), and
`zb`'s own locks and `fsync`s assume the same. On a network mount (NFS,
SMB, sshfs, a shared VM folder) WAL locking is unreliable or refused: writes
can fail with `SQLITE_BUSY`/`disk I/O error`, and concurrent writers from two
hosts can corrupt the database. To share one store across machines, keep it
on the host that owns it and run `zb serve` there; other machines use the
HTTP endpoint (see HTTP endpoint below), never the same directory over a
mount.

Records travel with the shared store, not with a finding repo: reviewers
and clones point at the same store directory, or at the `zb serve` / MCP
endpoint on the host that owns it. A finding git repo carries artifacts
(`FORM.md`, `NOTES.md`, the `POC.mp4` symlink), not the record, so a
fresh clone carries no record except a leftover pre-SQLite
`finding.json`, which `zb` never reads. There is no exported record
mirror.

Durability: every connection runs with SQLite `synchronous=NORMAL` under
WAL. A commit is not fsynced on its own, so a crash or power loss can lose
the last commits, but the database is never left corrupt. This is not
configurable today: `zb` sets NORMAL on every connection it opens. A host
that cannot accept the loss needs power-loss protection instead (a UPS, or
a disk with a battery-backed write cache), or a build that sets
`synchronous=FULL` (stricter, slower).

```text
<workspace>/                      <workspace>
├── .zubug                        {"role": "workspace", "store": "<store>"}
├── AGENTS.md                     -> <store>/configs/current/AGENTS.md
├── .opencode/agents              -> <store>/configs/current/agents
├── .opencode/commands            -> <store>/configs/current/commands
├── .opencode/plugins             -> <store>/configs/current/plugins
└── .agents/skills                -> <store>/configs/current/skills
```

The workspace never links to the repo. A repo edit reaches agents only after
the next `./install.sh`.

## Root

Store root resolution order, first match wins (see Runtime directories for
every root):

1. `--root PATH` on the command line
2. `$ZUBUG_DATA`
3. nearest ancestor of the current directory containing a `.zubug` marker:
   a store marker means that directory; a workspace marker means its `store`
4. `$XDG_DATA_HOME/zubug`
5. `~/.local/share/zubug`

## Runtime directories

Every runtime directory root resolves through one chain (first match wins). An
empty or whitespace-only environment value counts as unset in the Rust resolver
and in the TypeScript plugins. For the `zb_core::dirs` roots below, the Rust
resolver keeps a non-empty value verbatim (no surrounding-whitespace trim),
while the TypeScript plugin helpers trim it; `ZB_BUGCROWD_TOKEN_FILE` is a
separate file-path override whose Rust resolver trims a non-empty value (and
expands `~`), and `ZB_BUGCROWD_API_TOKEN` is trimmed as well. A leading `~` or
`~/` expands through `$HOME` for every root below where the Rust resolver
accepts it (including `ZUBUG_WEB_DATA_DIR`, `ZUBUG_SNAPSHOT`,
`ZB_BUGCROWD_TOKEN_FILE` and the serve token file), and for
`ZUBUG_PROJECT_CONFIG_DIR` in the plugin; the `DISCORD_NOTIFY_SECRETS_FILE`
override is trimmed and does not expand `~` in both the `discord-notify`
plugin helper and the Rust server webhook resolution, while the server's
`server.webhook_file` and `ZUBUG_SERVE_WEBHOOK_FILE` values are trimmed and
expand a leading `~`. Shell callers such as `install.sh` and the container
entrypoint check only for zero-length values. The Rust resolver lives in `zb_core::dirs` and
the plugins mirror the same chains where they resolve paths in TypeScript.

| Root | Resolution order (highest first) | Default |
|---|---|---|
| Store root (`store.db`, records, release tree) | `--root` > `ZUBUG_DATA` > nearest `.zubug` marker (workspace marker `store`) > `XDG_DATA_HOME/zubug` > `HOME/.local/share/zubug` | `~/.local/share/zubug` |
| Config dir (`credentials.json`, `bugcrowd-token`, Discord secrets) | `ZUBUG_CONFIG_DIR` > `XDG_CONFIG_HOME/zubug` > `HOME/.config/zubug` | `~/.config/zubug` |
| Cache root (wiki clone, gc logs, temporary staging, `zb file` working copies in `work/`) | `ZUBUG_CACHE` > `XDG_CACHE_HOME/zubug` > `HOME/.cache/zubug` | `~/.cache/zubug` |
| Web state dir (`auth.db`: accounts, sessions, assignments, token resets) | `ZUBUG_WEB_DATA_DIR` > store root | `<store>` |
| Web snapshot file (read-only fallback) | `ZUBUG_SNAPSHOT` > `ZUBUG_WEB_DATA_DIR/snapshot.db` > `<store>/web-snapshot.db` | `<store>/web-snapshot.db` |
| Server token file | `zb serve --token-file` > `ZUBUG_SERVE_TOKEN_FILE` > `config.json` `server.token_file` | required (no implicit path) |
| Admin token file | `zb serve --admin-token-file` > `ZUBUG_ADMIN_TOKEN_FILE` > `config.json` `server.admin_token_file` | required (no implicit path) |
| Server Discord webhook file | `config.json` `server.webhook_file` > `ZUBUG_SERVE_WEBHOOK_FILE` > `DISCORD_NOTIFY_SECRETS_FILE` > `<config dir>/secrets/discord/notify.key` when present | none (no Discord message) |
| Install bin dir (`zb` symlink) | `ZUBUG_BIN_DIR` > `XDG_BIN_HOME` > `HOME/.local/bin` | `~/.local/bin` |
| Plugin project config dir (`plugin.json`, `config.env`, `token`) | `ZUBUG_PROJECT_CONFIG_DIR` > `<project>/.opencode/zubug` | `<project>/.opencode/zubug` |
| Discord notify secrets file | `DISCORD_NOTIFY_SECRETS_FILE` > `<config dir>/secrets/discord/notify.key` | `<config dir>/secrets/discord/notify.key` |
| Bugcrowd policy token file | `ZB_BUGCROWD_TOKEN_FILE` > `<config dir>/bugcrowd-token` (with `ZB_BUGCROWD_API_TOKEN` ahead of both) | `<config dir>/bugcrowd-token` |
| Workspace pointer | `zb init DIR` / `--workspace PATH` / `config.json` `workspace` | none |

Existing `config.json` keys stay unchanged: `workspace` stores the workspace
pointer and `server.token_file` stores the serve token path. No directory root
is configured in `config.json`; relocation is through the environment, XDG
variables and explicit flags above. Fixed relative layout names inside each
root (`findings/`, `configs/releases/`, `.opencode/`, ...) do not change when
a root moves.

X11 capture limitation: Xvfb's display socket and lock are fixed by the X11
display-number convention at `/tmp/.X11-unix/X<n>` and `/tmp/.X<n>-lock`;
there is no override for those two paths. Without `--display`, `zb video
record` takes the first number from `:99` that has neither. Other capture
outputs go to the caller-provided out-dir (for example `zb video record <plan>
[<out-dir>]`), not necessarily under the configured store/cache roots.

Old store markers `{"version": 1}` are still read as stores. `zb init`
creates the root, the store marker, the artifact directories and
`store.db` with its tables (idempotent: existing tables and the schema
version are left alone).

## Records

Required keys are marked `*`. Extra keys are allowed and preserved.

| Record | Fields |
|---|---|
| platform | `id*`, `name*`, `url`, `notes` |
| vendor | `id*`, `name*`, `domains[]`, `programs[]` (program refs) |
| program | `platform*`, `handle*`, `name`, `vendor`, `url`, `policy_url`, `state*` (`open\|paused\|closed\|unknown\|ineligible`), `offers_bounties` (bool/null), `idv_required` (bool/null), `paid_90d` (number/null), `scope[]` of `{asset*, type, bounty, submission, max_severity, payout_row, instruction, archived, exclude_archived, excluded_assets[]}`, `payout{rows[{name, use_range, low, medium, high, critical}], source, fetched_at}` (amounts are numbers, or `[min, max]` when `use_range`; `payout_row` names the scope's bounty-table row, null when unmapped; a fetched team with no banded rows records `rows: []` with `source` and `fetched_at`), `gate{state, checked_at}`, `policy{fetched_at, source, sha256}`, `tags[]`, `legacy{}` |
| hunt | `id*` (slug), `date*` (`YYYY-MM-DD`), `program`, `asset`, `pin`, `state*` (`open\|blocked\|closed-positive\|closed-negative\|closed-duplicate`), `batch`, `started` (ISO date, datetime or null), `closed` (ISO date, datetime or null), `findings[]` (finding refs), `summary`, `legacy{}` |
| finding | `id*` (slug), `program*` (`platform/handle`), `title*`, `state*` (`provisional\|poc\|poc_verified\|verified\|draft\|reportable\|submitted\|duplicate\|informative\|not_applicable\|resolved\|blocked\|stale`), `hunt`, `cwe`, `severity` (typed object: `{type: cvss, version, vector, uncertain, note}`, `{type: vendor, vendor, label, min_label, max_label, source, note}` or `{type: text, value, note}`; `null`, or a free string before `finding migrate`), `severity_raw` (the pre-migration free string), `severity_type` (`text\|cvss-2.0\|cvss-3.0\|cvss-3.1\|cvss-4.0`; legacy pair, absent or null reads as `text`), `cvss_vector` (legacy pair), `risk{level, reasons{}, note}` (`level` `low\|medium\|high` or null, all keys optional; `reasons` maps a code slug to its own non-empty note), `report_id`, `duplicate_of`, `submitted`, `closed`, `payout` (the agent's subjective estimate, never the resolved price), `fingerprint`, `flags[]` (short flag strings, each ≤160 chars, ≤2000 total), `legacy{}`, `scan_exempt[]`, `price_resolution` (submission-time price snapshot: the resolver object plus `resolved_at`) |
| ledger line | `ts*`, `target*`, `component`, `entry`, `sink`, `root_cause`, `cwe`, `impact`, `prereqs`, `verdict*` (`finding\|rejected\|duplicate\|provisional\|partial\|escalated\|not_escalated`), `reason`, `program`, `finding`, `hunt`, `source` |
| event row (events table) | `ts*` (UTC ISO8601 `Z`), `event*`, `actor`, `data{}`, `finding` (optional) |

Ledger verdicts: `provisional` is the uncertain middle (a candidate, not decided), `partial` means work was done but the outcome is not a full finding, `escalated` means the item was handed to escalation, and `not_escalated` means an escalation check decided the item cannot be raised.

Dates are ISO8601. `legacy` is an optional object on program, hunt and finding
records that keeps the old workspace coordinates during a migration:
`{path*, state, date_source, batch, notes}` where `path` is the old relative
path, `state` is the old state verbatim, and `date_source` is
`written|mtime|wave|null`. Unknown `legacy` keys are rejected. References:

- Program ref: `platform/handle`, or a bare `handle` when it is unique. An
  ambiguous bare handle is an error that lists the candidates.
- Finding ref: `platform/handle/slug`, or a bare slug when it is unique.
- Hunt ref: `<YYYY-MM-DD>-<slug>`, or a bare slug when it is unique.

## Commands

Record commands are refused by hand and name the MCP tool to call instead.
The CLI keeps the commands that are not record reads or writes:

```bash
zb init                                   # create store marker and layout
zb doctor                                 # exit 1 on errors
zb doctor --json
zb schema                                 # JSON Schema for finding, program and price-resolution
zb schema finding                         # one record type (also program, price-resolution)
zb cvss score --vector "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"   # version from the prefix; --version must match
zb mcp                                    # MCP server over stdio (see MCP server)
zb mcp connect [--json] [--workspace PATH]  # register suffixed zb in the project config + verify (idempotent)
zb mcp connect --remote <ssh-dest> --remote-store <path>  # register an ssh-wrapped zb against a store on another host
zb mcp proxy --url <url>                  # bridge stdio MCP to a zb serve HTTP endpoint (saved credential)
zb serve [--bind ADDR] [--port N] [--token-file PATH]     # HTTP MCP server (see HTTP endpoint)
zb auth login --url <origin> [--token-file PATH]          # save an http(s) origin credential at 0600 (token from stdin)
zb auth status [--url <origin>] [--json]                  # which origins have a saved credential
zb auth logout [--url <origin>]                           # remove one or all saved credentials
zb auth git-credential                                    # internal git credential helper (get; store/erase no-op)
zb account reset-password <name>                          # set a web account password (prompt/stdin, never argv), end its sessions; run on the server
zb config show                            # stored config
zb config set snapshots.versions=5        # edit one config key
zb workspace show                         # store, workspace and installed release
zb workspace check                        # validate links and release
zb workspace move <path>                  # re-render the active release with a new workspace path
zb file pull --finding cache-poison      # server workspace: working copy of the record's files
zb file push --finding cache-poison      # send what changed
zb file status                           # "server: <url>" or "local store", and unpushed changes
zb gc plan [--min-bytes N] [--retention-days N] [--finding REF] [--hunt REF] [--json]
zb gc dedup [--min-bytes N] [--dry-run] [--json]
zb gc sweep --category NAME [--category NAME ...] [--dry-run] [--retention-days N] [--finding REF] [--hunt REF] [--json]
zb gc sweep --approved-only [--retention-days N] [--json]
zb gc register --path REL --kind mirror|worktree --remote URL [--head SHA] [--owner-hunt REF] [--owner-program REF] [--pin] [--unpin] [--pin-reason TEXT] [--json]
zb gc registry list [--json]
zb import policies .scratch/policies --platform hackerone
zb import records .scratch/old-workspace.jsonl --src-root .scratch/old-workspace
zb import records .scratch/old-workspace.jsonl --dry-run
zb import records .scratch/old-workspace.jsonl --update
zb import records .scratch/old-workspace.jsonl --json
zb video record --check .scratch/video/video-commands.txt   # parse: panes, coverage, steps, line width; exit 1 on a bad plan
zb video record --dry-run .scratch/video/video-commands.txt  # run every step, no capture; still-start/end.png
zb video record .scratch/video/video-commands.txt            # record, trim, verify, delete raw.mp4; capture.log + takes.log
zb video frames .scratch/video/final.mp4 .scratch/video/frames --sheet 6 1 5 10
zb video scan .scratch/video/final.mp4 .scratch/video/scan --patterns .scratch/video/patterns.txt --every 2 --scale 2
#   ^ resumable: finished frames are kept; --scale 1 scans at native resolution
zb video fillcheck .scratch/video/final.mp4 .scratch/video/fill --samples 5
#   video record: a failed `run` step, or a `run-fail` step that exits 0, stops the take
zb finding remote cache-poison --url http://hunt-host:8765      # the git endpoint URL for this finding
zb finding migrate                    # hidden: dry run of the legacy-severity migration (the default)
zb finding migrate --apply            # back up the store root, then rewrite each record
zb wiki status                             # clone present? path, commit, remote, dirty, file count (JSON)
zb wiki init                               # clone the upstream wiki into the cache if absent (idempotent)
zb wiki pull                               # fast-forward the clone; refuses dirty/diverged, never forces
zb wiki list                               # JSON array of {slug, path, category}
zb wiki show insecure-direct-object-references   # or a clone-relative path; prints the file verbatim
zb wiki search IDOR                        # path:line:match lines, cap 100 with total-count note
```

Record reads and writes go through the MCP tools (see Tools, annotations,
errors for the full table and argument shapes):

```text
get_path {program: "example"}              # also vendor, platform, hunt, finding, ledger;
                                           # no selector prints the store root.
                                           # platform/vendor/ledger print store.db.
                                           # A record row whose artifact directory is
                                           # absent on this host prints its identity
                                           # path relative to the store root (join it
                                           # with the root, no trailing newline). On
                                           # the host that owns the store an existing
                                           # directory prints absolute.
get_record {kind: "program", ref: "example"}   # kind: program, hunt, finding, platform, vendor, policy, price, schema
list_records {kind: "program", platform: "hackerone", state: "open"}   # kind: program, hunt, platform, vendor, gc, snapshot_gaps
list_findings {program: "example", state: "poc"}
list_findings {withReportId: true}         # only findings with a report_id
list_findings {withoutReportId: true}      # only findings without one (mutually exclusive)
list_findings {severity: "critical", asset: "acme", sort: "severity"}   # derived level, asset substring, sort
list_findings {ready: true}                # reportable|verified|poc_verified and no report_id
list_findings {withPrice: true}            # price resolution object (see Finding queries)
search_records {query: "cache poison", scope: "prior"}   # scope: prior, ledger, findings, reports
search_records {query: "idor", scope: "reports", limit: 20}
get_status {since: "2026-01-01"}
score_cvss {vector: "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}
check_repo {repo: "github.com/example/tool", program: "example"}   # offline: true skips GitHub
#   ^ exit 0 eligible, 1 ineligible, 2 unknown.

add_platform {id: "hackerone", name: "HackerOne", url: "https://hackerone.com"}
add_vendor {id: "example", name: "Example", domain: ["example.com", "example.net"]}
update_vendor {ref: "example", set: ['programs=["hackerone/example"]']}
add_program {ref: "hackerone/example", name: "Example", vendor: "example", state: "open"}
update_program {ref: "example", set: ["offers_bounties=true", 'tags=["web"]', "gate.state=pass"]}
update_program {ref: "example", set: ["state=ineligible"], reason: "team rejects all reports"}

add_hunt {slug: "lane1", program: "example", asset: "api.example.com", pin: "abc123"}
add_hunt {slug: "lane2", program: "example", date: "2000-01-01", batch: "batch-a"}
# a leading YYYY-MM-DD- in the slug is stripped once: add_hunt
# {slug: "2026-12-13-foo", ...} creates hunts/<date>-foo; a slug that is only a
# date (or 2026-12) is left alone.
update_hunt {ref: "lane1", set: ["state=blocked", 'summary="waiting on account"']}
update_hunt {ref: "lane1", finding: "cache-poison"}

create_finding {path: "hackerone/example/cache-poison", title: "Cache poisoning", hunt: "lane1", state: "provisional"}
update_finding {ref: "cache-poison", set: ["state=poc", "severity=medium", "cwe=CWE-349"]}
update_finding {ref: "cache-poison", set: ["risk.level=medium", 'risk.reasons={"duplicate-likely":"same sink as #1234","custom-code":"agent-named factor"}', 'risk.note="Overall: likely paid at Medium."']}
update_finding {ref: "cache-poison", attach: [".scratch/evidence/run.txt"]}   # relative symlink into attachments/
attach_file {ref: "cache-poison", files: [".scratch/evidence/run.txt"]}       # same, changes no field
commit_finding {ref: "cache-poison", kind: "form"}   # creates the repo if needed; stage whitelist, commit with code-generated provenance body
read_artifact {ref: "cache-poison"}        # markdown artifacts: FORM.md, NOTES.md, video-review/critic rounds
read_artifact {ref: "cache-poison", kind: "critic"}
read_artifact {ref: "cache-poison", path: "NOTES.md"}   # verbatim; allowlist FORM.md, NOTES.md, .scratch/**/*.md
review_findings {query: "cache", limit: 6}   # read-only review picker candidates
get_record {kind: "price", ref: "cache-poison"}   # the same resolver for one or more refs (refs: [...])
get_finding_stats {groupBy: "program,severity"}
get_finding_stats {groupBy: "severity"}

add_ledger_entry {target: "example/api", verdict: "rejected", reason: "known duplicate", cwe: "CWE-79"}
add_ledger_entry {target: "acme/web", verdict: "finding", extra: '{"impact": "XSS"}'}
#   ^ returns the created entry as JSON: {id, ts, record}. id is the store row id
#   (SQLite seq), not the ledger.jsonl:N file ordinal printed by search/doctor;
#   the two differ once rows are removed.
search_records {query: "cache poisoning", scope: "ledger"}   # case-insensitive, all fields
search_records {query: "CWE-79", scope: "ledger", field: "cwe"}
search_records {query: "cache poisoning", scope: "prior"}
#   ^ also searches finding titles/fingerprints and hunt summaries (record JSON
#   only; .scratch/.git and binaries are never read). Hits carry kind, ref, path,
#   matched fields and the full record. Records over 2MiB or unparseable are
#   skipped with one stderr note naming the count.

get_record {kind: "policy", ref: "example"}   # policy.md path, metadata and policy body
fetch_policy {program: "example"}          # platform route when no url (see Policy fetch)
fetch_policy {program: "example", url: "https://example.com/policy"}

save_snapshot {program: "example", kind: "scope", name: "scope", source: "https://example.com/scope", file: ".scratch/scope.json"}   # {text, html} JSON capture file
save_snapshot {program: "example", kind: "testing", name: "page", source: "https://example.com/testing", notStated: true}   # checked, page does not state this kind
fetch_snapshot {program: "example", kind: "scope", name: "scope", url: "https://example.com/scope"}
fetch_snapshot {program: "example", kind: "announcements", name: "page", url: "https://example.com/page", login: true}   # render in the server's login browser
fetch_snapshot {platform: "hackerone", kind: "disclosure", name: "disclosure", url: "https://example.com/disclosure"}
fetch_snapshot {platform: "yeswehack", kind: "disclosure", name: "disclosure"}   # public VDP content JSON; url optional
list_snapshots {program: "example"}        # latest version, kept versions and sizes per kind and name
list_records {kind: "snapshot_gaps"}       # programs missing required program snapshots or platform rules
read_snapshot {program: "example", kind: "scope", name: "scope", version: 1, form: "text"}
#   ^ snapshot subject is program REF or platform ID; save_snapshot/fetch_snapshot
#   ^ are in the programs toolset, list_snapshots/read_snapshot in default.

run_gate {program: "example", assetFrom: "finding:<slug>"}   # bound mode: zb resolves finding.asset in code; exit 0 PASS, 2 BLOCKED, 3 RULED_OUT
run_gate {program: "example", assetFrom: "hunt:<ref>", maxAgeDays: 7}
run_gate {program: "example", assetFrom: "finding:<slug>", live: true}   # submission day: also the live scope; 2 also means BY_HAND

package_evidence {ref: "<finding>"}        # deterministic stored-entry zip of <finding>/.scratch/evidence/ + <slug>-evidence.zip.sha256 sidecar
check_finding {ref: "<finding>", check: "evidence"}   # sidecar hash + SHA256SUMS vs evidence dir + rebuilt-bytes equality; stale fails
#   ^ stored entries only: legacy deflate bundles fail check; remedy is
#   `package_evidence` (repackage), which changes recorded hashes.
#   Links inside the evidence folder are skipped; a `.scratch` or evidence
#   folder that is a link out of the finding is refused.

report_presence {agent: "NAME", machine: "M", session: "S", project: "P", state: "busy"}   # upsert this agent's presence (last_seen stamped now, first_seen kept)
poll_events {agent: "NAME", cursor: 0, ack: 0, limit: 50}   # poll this agent's addressed event channel

read_wiki {page: "insecure-direct-object-references"}   # or a clone-relative path; prints the file verbatim
read_wiki {query: "IDOR"}                  # path:line:match lines, cap 100 with total-count note
read_wiki {note: "idor"}                   # prints the note verbatim
read_wiki {}                               # status, pages and notes
add_wiki_note {slug: "idor", text: "own-words observation"}
delete_wiki_note {slug: "idor"}
```

### Policy fetch

Without `url`, `fetch_policy` uses the platform route when one exists.
HackerOne uses GraphQL. YesWeHack fetches the public program JSON from
`https://api.yeswehack.com/programs/<handle>` unauthenticated; there is no
token support and no private-program, report, hacktivity or export route.
`ZB_YESWEHACK_API_BASE` overrides the API base (tests). It maps `scopes`
(`scope`, `scope_type`, `asset_value`) and `out_of_scope` into `scope` rows
(out-of-scope rows have `bounty` and `submission` false), the reward grids
`very_low`, `low`, `medium`, `high`, `critical` and `default` into
`payout.rows` (all-null grids are skipped; `bounty_low` through
`bounty_critical` become `low` through `critical` with `use_range` false), a
scope row's `payout_row` to its lowercased `asset_value` when a row has that
name and otherwise to `default` when present, and `offers_bounties` from
`bounty` (else false for `vdp` or a `vdp`-prefixed `type`, else true when a
reward row exists). The rules snapshot text is `rules`, falling back to
`html_to_text(rules_html)`, with `rules_html` stored as HTML. It also saves
the mapped `scope`, `program`, `rewards`, `excluded` and `testing` snapshots
named `yeswehack` from the same response; the API does not carry
`safe_harbor`, so that required kind stays manual. The public list
`GET https://api.yeswehack.com/programs?page=N` and versions
`GET https://api.yeswehack.com/programs/<handle>/versions` endpoints are
available to the fetcher helpers; neither is used by `fetch_policy`.
Bugcrowd tries, in order:

1. The official Hacker API, when a Bugcrowd credential resolves to a
   non-empty value. Resolution precedence is: (1) `ZB_BUGCROWD_API_TOKEN`,
   then (2) a token file whose path is `ZB_BUGCROWD_TOKEN_FILE` when set to
   a non-empty value, otherwise `<config dir>/bugcrowd-token` where the
   config dir is `ZUBUG_CONFIG_DIR` > `$XDG_CONFIG_HOME/zubug` >
   `~/.config/zubug` (see Runtime directories); an empty or
   whitespace-only `ZB_BUGCROWD_TOKEN_FILE` is treated as unset, so the
   default path then applies. The env value, the `ZB_BUGCROWD_TOKEN_FILE`
   path, and the file content are trimmed of surrounding whitespace. A missing,
   unreadable, or empty file yields no credential, and the brief route below
   is used unchanged. Keep
   the token file private (mode `0600` recommended). The resolved value is
   sent verbatim as the `Authorization` header value, so use the full value
   from Bugcrowd's API-token dialog, including the `Token ` prefix
   (`Token <id>:<secret>`); the bare `<id>:<secret>` composite without
   the prefix is rejected (401, live-verified). No shell substitution is
   needed: with the token file present, `fetch_policy` for `bugcrowd/<handle>`
   uses the official route directly. The token is never stored in
   records, policy snapshots, or logs, and the recorded source is the API URL
   fetched. `ZB_BUGCROWD_API_BASE` overrides the default base
   `https://hacker-api.bugcrowd.com` (EU: `https://hacker-api.eu.bugcrowd.net`).
   The engagement is matched by its `code` (the record handle), then its scope
   and brief are fetched. Any failure (network, non-200 including 401/404/429,
   no match) falls through to the brief route.
2. The public engagement brief JSON: the engagement page is fetched with a
   browser user agent, the brief-version document path is read from its
   `data-api-endpoints` attribute, and that JSON is fetched unauthenticated.
   The brief lists in-scope target *groups*, not hostnames, so a hostname
   `run_gate` may find no scope row after a brief-only fetch (the fetch
   warns); a Bugcrowd token gives target-level scope rows.
3. The generic text fetch (`url` or `policy_url`), unchanged. `url` always
   uses the generic route.

Every route also saves the fetched policy as the program snapshot
`kind=rules, name=policy` (text plus raw HTML; the HackerOne and Bugcrowd API
routes store empty HTML; the YesWeHack route stores `rules_html` when
present). That snapshot counts as the program `rules` kind
only; every program needs the full snapshot set and platform rules at the
gate (see Snapshots), with no legacy policy-only exemption. When the derived
policy text has no visible text (empty, whitespace-only or invisible-only, even
when the page returned raw HTML or only non-rendered `head`, `title`,
`noscript`, `template`, `script`/`style` content), the fetch fails without
writing or overwriting `policy.md`, its metadata or the snapshot, saying the
page yielded no visible text and to render it with `fetch_snapshot` and
`login: true`; if the page was checked and truly
states nothing, save it as not stated with `save_snapshot` `notStated: true`.
An automatic fetch never marks a snapshot not stated.

Bugcrowd routes 1 and 2 both record canonical
`payout{rows, source, fetched_at}`, `scope` rows, and a derived
`offers_bounties` (any non-null reward band end — minimum or maximum — means
`true`; a fetched brief with all reward ranges null means `false`), and
take the policy text from the brief instead of the engagement-page shell.
Bugcrowd priority 5 maps into `low` only when priority 4 is absent for that
row/group; when priority 4 is present, priority 5 amounts are dropped.

### Snapshots (program and platform pages)

Full page snapshots are stored in the `snapshots` table (schema v10) for a
program (`subject` is `platform/handle`) or a platform (`subject` is the
platform id). Each row keeps `kind`, `name`, `version`, `source`, `fetched_at`,
`sha256`, `text`, `html`, `text_bytes`, `html_bytes` and `login_wall`; the
subject must exist.

- Program kinds: `scope`, `program`, `rules`, `rewards`, `excluded`,
  `safe_harbor`, `testing`, `announcements`, `attachments`, `security`.
  Platform kinds: `code_of_conduct`, `disclosure`, `severity`, `excluded`.
  Required kinds are program `scope`, `program`, `rules`, `rewards`,
  `excluded`, `safe_harbor`, `testing` and platform `code_of_conduct`,
  `disclosure`, `severity`, `excluded`.
- A platform `disclosure` fetch for `yeswehack` has a built-in public route:
  `fetch_snapshot` without `url` (or with the VDP URL) fetches
  `https://vdp.yeswehack.com/api/v2/content.json` and saves the default
  language's `TEXT` blocks in page/block order as HTML and its visible text.
  `ZB_YESWEHACK_VDP_URL` overrides the URL (tests). An explicit other `url`
  still uses the generic page fetch.
- `text` is the visible page text and `html` is the page HTML. Each field is
  limited to 8 MiB. A snapshot that is not checked, not stated (below) must
  have a non-empty `text` (whitespace-only and zero-width/invisible-only text
  count as empty); `html` alone is not enough. Fetched HTML's non-rendered
  `head`, `title`, `noscript`, `template`, `script` and `style` content is not
  page text, so a title-only or noscript-only shell yields no visible text. A
  save or fetch whose page yields no visible text fails closed without writing
  or overwriting a snapshot and says to render it with `fetch_snapshot` and
  `login: true`. A public page that needs no
  login or JavaScript is fetched with `fetch_snapshot` first: it fetches
  over HTTP on the server, refuses a response over 8 MiB, saves its text and
  raw HTML when the page has visible text, and never logs in. A page that
  needs the server's login browser (JavaScript-rendered or login-gated) is
  fetched with `fetch_snapshot` `login: true`: it renders in the login browser over CDP, allowlisted hosts only,
  and refuses login walls: a visible password input, a visible username-first
  login form or a login-wall redirect (see "Login browser capture" below).
  `huntbrowser` is for browsing only: never use it to capture a snapshot, and
  never write a snapshot capture file yourself. A login wall is refused and
  writes nothing: the agent files a "needs you" request naming the program and
  page, and the user logs in through the remote view; never log in yourself.
  Credentials stay out of snapshots and records. If a version was already
  saved before the wall appeared, mark it with `save_snapshot` `loginWall:
  true`. The login browser is opt-in and
  may not be running; if it is not configured, the agent reports `Needs:
  snapshot capture failed: login browser not configured (enable the login
  browser)`; if the server is too old for `login`/`loginWall`, `Needs:
  snapshot capture failed: login browser not configured (server upgrade
  needed)`. Never fall back to inline page text, `notStated`, or `huntbrowser`.
  If the `huntbrowser_browser_*` tools are not listed, the agent reports
  `Needs: browser setup (huntbrowser MCP not configured)` and continues with
  non-browser work; never use `browse` or the user's computer. Binary
  attachments and downloads are not captured; `kind=attachments` stores the
  visible text/HTML of the attachments page, not the files.
- `save_snapshot` never takes rendered text or HTML as tool arguments. It
  accepts a `{text, html}` JSON capture file under the workspace `.scratch` or
  the cache `work` folder (the only allowed roots; a path, including a symlink,
  whose resolved location falls outside them is refused) as `file`. In a
  server workspace `zb mcp proxy` reads that file on the hunting machine and
  carries its contents to the server in the private `payloadB64` argument; the
  server decodes the payload and never reads a client path. A direct HTTP
  `save_snapshot` call with `file` is refused (use `zb mcp proxy`), and a
  stdio server reads the confined capture file itself. Capture files are
  limited to 32 MiB; `fetch_snapshot` is the agent capture path, and
  `save_snapshot` takes a capture file, `notStated` or `loginWall`.
- A page checked with no statement of a required kind may be saved as checked,
  not stated with `notStated: true`: it stores no text or
  HTML, requires `source`, hashes with a `not_stated\0` prefix, and appears in
  list output as `not_stated: true`. Never mark a kind `notStated` because
  capture or fetch failed (login browser not configured or not running, fetch
  failure, path outside the file roots) or because the page is a login wall;
  an automatic fetch never creates one. Normal saves
  refuse empty or whitespace-only or invisible-only visible text even when HTML
  is present, and fetched HTML with only non-rendered content (for example a
  title-only shell) counts as no visible text.
- A saved latest version that is a login wall is marked with `loginWall: true`:
  it takes `source` only, no `file`/`notStated`, marks
  the latest version of that `(subject, kind, name)` as `login_wall = 1`
  without adding a version or changing its content, and refuses when no
  version exists. `list_snapshots` exposes `login_wall`; `read_snapshot` still
  reads the content. A later normal save of real content clears the mark
  (including an identical-content save against the marked version); a
  `notStated` save of identical content also clears it.
- Content is normalized before hashing (a leading UTF-8 BOM is stripped;
  CRLF and bare CR become LF). `sha256` is the SHA-256 of normalized `text`,
  one NUL byte, then normalized `html` (with `not_stated\0` in front for a
  not-stated row). Identical content refreshes the `source` and `fetched_at`
  of the latest version without adding one; changed content adds the next
  version and prunes older versions beyond `snapshots.versions` in
  `config.json` (default 5, at least 1; `zb config set snapshots.versions=N`).
  Retention counts only non-wall versions toward `snapshots.versions`, so a
  marked version never causes the newest good version to be dropped.
- `save_snapshot` and `fetch_snapshot` (`programs` toolset) and
  `list_snapshots` and `read_snapshot` (`default` toolset) are the snapshot
  tools; `list_records` with `kind: "snapshot_gaps"` lists gaps. The subjects
  are `program` REF or `platform` ID. `read_snapshot` takes optional `version`
  and `form` `text|html` (default `text`). The tools return a list as
  `{total, items, next_offset}` pages and a long `read_snapshot` body in
  character windows continued from `offset`. `list_records`
  `kind=snapshot_gaps` lists every program missing required snapshots or
  platform rules, with `program`, `missing_program_snapshots`, `platform`,
  `platform_found`, `missing_platform_rules` and `platform_problem`; it is
  the cheap way to see what is left to capture before running the gate.

`run_gate` requires every program to have all seven program snapshot
kinds and the platform record to exist with all four platform snapshot kinds.
There is no legacy policy-only path: every program is blocked immediately,
including existing programs that only have the old policy snapshot. Missing
kinds BLOCK with `missing program snapshots: ...` and `missing platform rules
for <platform>: ...` (or `platform rules missing for <platform>: platform
record not found`, or `platform rules missing: program has no platform`).
`zb doctor` reports the same gaps per program (`<program dir>: missing program
snapshots: ...` and `<program dir>: missing platform rules ...`, skipped for
ineligible programs), and `list_records` `kind=snapshot_gaps` lists all
programs without filtering. Upgrade effect: previously huntable policy-only
programs fail the gate with BLOCKED until their pages and platform rules are
captured; `rules/policy` saved by `fetch_policy` counts only as the `rules` kind and
does not cover the other kinds. The latest version of each `(kind, name)`
snapshot counts for its kind only when it has visible text (not whitespace-only
or invisible-only) or is a checked not-stated row; an older version with text
does not cover a newer textless version. Versions marked `login_wall = 1` are
ignored by the gate: an earlier good version still counts for the kind, and if
there is none the kind is missing. `doctor` and `list_records`
`kind=snapshot_gaps` report that kind missing until a page with visible text or
a checked not-stated row is saved.

`fetch_snapshot` and the generic `fetch_policy` `url` / `policy_url` route
fetch only `http`/`https` URLs, including after redirects (at most 10
requests: the initial fetch plus up to 9 followed redirects; each hop
revalidated and pinned to the checked address), and refuse a host
resolving to loopback, private, link-local, unspecified, multicast or other
local addresses. `ZB_HTTP_ALLOW_PRIVATE=1` overrides that private-address
refusal for local test servers only.
`fetch_snapshot` also refuses, writing nothing, when a
redirect lands on a login wall: the final URL has a whole path segment or host
label matching a login-ish token (`login`, `signin`, `sign-in`, `sign_in`,
`auth`, `authenticate`, `sso`, `oauth`, `authorize`, `session-expired`,
`session_expired`, `expired`, `account`, `accounts`; case-insensitive) and the
requested URL did not. Substrings such as `/authors` or
`/authorization-testing-rules` do not match. This URL check is a heuristic;
plain fetch has no content heuristics, while login capture adds the
rendered-page checks below.
`fetch_policy`'s fixed HackerOne, Bugcrowd and YesWeHack API routes are not
user-supplied URLs and also restrict curl to http/https. A non-2xx response
fails the fetch before any snapshot or policy file is written; `fetch_policy`
records a `policy_fetch_failed` event, and `fetch_snapshot`
writes nothing. Bugcrowd's official 401 falls back to the public brief route,
and if that also fails nothing is saved.

#### Login browser capture

`fetch_snapshot` with `login: true` renders
the page in the server's login browser over CDP and saves its visible text and
HTML. The compose deployment runs it as the optional `login-browser` service
(see [deploy/zb-serve/README.md](../deploy/zb-serve/README.md#the-login-browser)).
It is configured only by the zb server process environment:

- `ZB_LOGIN_BROWSER_CDP_URL`: the browser's CDP HTTP base URL (for example
  `http://127.0.0.1:9222`). Plain `http://`/`ws://` only; no TLS.
- `ZB_LOGIN_BROWSER_HOSTS`: comma-separated hostnames, case-insensitive, port
  ignored. An entry matches that exact host; a leading dot (`.example`) matches
  subdomains only, not the bare host. There is no tool argument or store config
  key for it.

When either variable is missing or empty, `login: true` fails closed before
any CDP connection with `login browser not configured: set
ZB_LOGIN_BROWSER_CDP_URL and ZB_LOGIN_BROWSER_HOSTS on the zb server` and
writes nothing. `login` absent or false is the plain HTTP fetch above.

The allowlist is checked before navigation on the requested URL, on every
redirect hop and on the final URL; non-`http`/`https` schemes (`file:`,
`chrome:`, `view-source:`, `data:`) are refused before navigation. Any
violation aborts the target and saves nothing. The allowlist is not a network
boundary; egress filtering is the deployer's job.

After load, capture waits until the visible text (`document.body.innerText`)
is unchanged for about 2 s and no document/XHR/fetch request is pending,
polling about every 250 ms within a 45 s hard cap per call. Hitting the cap
fails and saves nothing. Timeouts: navigation 30 s, evaluate 5 s, CDP connect
5 s. Capture also refuses, writing nothing, when the final rendered URL is a
login-wall redirect (same URL check as plain fetch, applied after JavaScript
and meta redirects), when the rendered page has a visible password input
(including inside open shadow roots and same-origin iframes) or a visible
username-first login form (`autocomplete=username` or an identifier-style
`name`/`id` such as `username`, `user`, `login`, `identifier`, `account`), a
page with no visible text, text or HTML over 8 MiB (not truncated), a missing
HTTP status for the main document, or a non-2xx response or navigation error.
The rendered-page check is a heuristic: closed shadow roots and cross-origin
iframes are not inspected, and a public page with an email field or a "Sign
in" link is not refused. Login captures save HTML with script elements
(including self-closing `<script/>`), `<textarea>` contents, hidden input
`value` attributes, `on*` event-handler attributes and CSRF/token `<meta>`
tags removed, and `iframe` `srcdoc` sanitized the same way; visible text
extraction is unchanged.

One capture runs at a time: captures serialize on a cross-process lock file
under the store (`.locks/login-browser.lock`), wait up to 30 s, then fail
`login browser busy`. Each capture opens its own target in the default browser
context, navigates, reads and closes it; it never reuses or closes the user's
existing tabs.

If `fetch_snapshot` returns "login browser not configured", report `Needs:
snapshot capture failed: login browser not configured (enable the login
browser)`. If an older zb server rejects `login` or `loginWall`, report
`Needs: snapshot capture failed: login browser not configured (server upgrade
needed)`. Never fall back to inline page text,
`notStated`, or `huntbrowser`. Never mark a login wall as `notStated`.

#### Huntbrowser MCP setup

`huntbrowser` is the clean browser agents use for browsing only; snapshots go
through `fetch_snapshot` (public) or `fetch_snapshot` with `login: true` (the
server's login browser). The compose deployment runs it by default (see
[deploy/zb-serve/README.md](../deploy/zb-serve/README.md#the-clean-browser)).
It is reached through the ZuBug proxy at `/huntbrowser/mcp` with the same
ZuBug server token used by `zb mcp connect --http` / `zb mcp proxy`; no new
token is needed. Add the entry to the workspace's `.opencode/opencode.json`
(or `.opencode/opencode.jsonc`) under `mcp.servers`:

```json
{
  "mcp": {
    "servers": {
      "huntbrowser": {
        "type": "remote",
        "url": "http://<public-host>/huntbrowser/mcp",
        "oauth": false,
        "headers": {
          "Authorization": "Bearer {file:<token>}"
        }
      }
    }
  }
}
```

`<public-host>` is the ZuBug server's public host and `<token>` is the path to
a file holding the ZuBug server token (mode `0600`). OpenCode names the tools
`huntbrowser_browser_*`; scout allows them and denies
`huntbrowser_browser_run_code_unsafe` (the relay also refuses that tool). The
relay keeps one browser context per OpenCode session, times it out after 15
minutes idle, and runs at most 8 contexts at once; a call is refused when the
relay ran out of browser contexts. If the `huntbrowser_browser_*` tools are
not listed, agents report `Needs: browser setup (huntbrowser MCP not
configured)` and continue with non-browser work; they never use `browse` or
the user's computer. Remove any old `browse` MCP entry and its
`OPENCODE_BROWSER_*` environment variables from the workspace config.

The login browser is configured on the zb server, not in the workspace:
`ZB_LOGIN_BROWSER_CDP_URL` and `ZB_LOGIN_BROWSER_HOSTS` (see "Login browser
capture" above). It is opt-in and may not be running; when it is not
configured, agents report `Needs: snapshot capture failed: login browser not
configured (enable the login browser)`, and when a page is a login wall they
file a "needs you" request and the user logs in through the remote view.

`create_finding` with `hunt` takes the hunt's asset. An `asset` that differs is
refused, unless the hunt asset is a wildcard or repository-owner scope row and
`run_gate` would pass the given asset on that row.

`set` takes `key=value` pairs. Dotted keys set nested fields
(`gate.state=pass`). A value is parsed as JSON when it is valid JSON,
otherwise it is a string. The resulting record is validated. Every program,
`create_finding` also makes the finding directory a git repo with a whitelist
`.gitignore`: only `FORM.md`, `NOTES.md`, `.gitignore` and
the `POC.mp4` symlink are tracked (`attachments/` symlinks stay gitignored).
It commits the starting files (`.gitignore` and `NOTES.md`) as `create: new
finding`, with a `kind: create` line. If that fails, it warns and the finding is
still created.
The finding record is a row in `store.db`; it is never written into the
finding directory (a leftover pre-SQLite `finding.json` there is never read,
and doctor warns on it as an unexpected entry).
Git-init also sets `receive.denyCurrentBranch=updateInstead` on the repo.
Without git
it warns and still creates the finding;
`commit_finding` adds the repo later. `commit_finding {ref, kind:
form|notes|video, round?, title?, note?}` stages the whitelist
(`.gitignore`, `FORM.md`, `NOTES.md`, `POC.mp4`; fixed identity `zubug`,
gpgsign off), refuses `FORM.vN.md` backups and
empty commits, and writes a code-generated body (kind, finding ref,
`form-pin` from the shared pin helper, staged files, round, optional
`note:` line); without a `FORM.md`, `kind` `notes|video` commits with no
`form-pin` line; `round` is valid only with `kind` `video`. `kind` only
labels the commit subject prefix and body: staging is always the whitelist,
so the kind does not scope what is committed.
`check_finding` warns (B16) on uncommitted whitelist files or `FORM.vN`
files when a git repo is present: the dirty warning fires only once
`FORM.md`, `NOTES.md` or `POC.mp4` has a commit other than the creation one
(drafts before that stay silent), while the `FORM.vN` warning fires regardless.
Tracked finding files sync over the authenticated `/git/<ref>` smart-HTTP endpoint on `zb serve`:
`zb finding remote <ref> [--url URL]` prints the endpoint URL
`<origin>/git/<platform>/<handle>/<slug>`. The origin is `--url`, else
`server.origin` (http or https, optional path prefix), else
`server.bind`/`server.port` (a wildcard bind prints loopback); ssh URLs and
local paths are rejected. Clone or add that URL as a git remote and fetch or
push with the saved credential (`zb auth login --url <origin>`): run git
non-interactively with the internal `zb auth git-credential` helper
(`GIT_TERMINAL_PROMPT=0`) and add it to the repo-local git config as a
multi-value `credential.helper`, so later plain `git fetch`/`pull`/`push`
authenticate from the saved credential with no token in argv or config.
`finding remote` is CLI-only.
Untracked blobs (video target, `.scratch/evidence/`, evidence zips) are
not synced. This is for a local store: a server workspace moves files with
`zb file` (see Record files) and refuses `finding remote`.
Breaking change: the old SSH sync flags, SSH fallback and the
untracked-blob fetch command/tool are removed; tracked files sync through
git.

`update_finding` and `update_hunt` append an event to the owning program's event
log (the `events` table in `store.db`); finding events carry
`"finding": "<slug>"`. The `finding_reach` table keeps the earliest
`finding_set` event per program, finding and state; triggers on `events`
maintain it, and budget checks read only that table.

`state=ineligible` marks a real team that was checked and ruled out.
Changing to it requires `reason` and appends a `ruled_out` event
holding the reason. `update_program` accepts `reason` on any call (even
one that changes nothing): the trimmed text is recorded as `reason` in the
`program_set` event, and an empty reason is an error. `add_program` does not
accept `reason`.

`list_records` and `list_findings` return `{total, items, next_offset}` pages.
`withReportId` / `withoutReportId` filter `list_findings` on a non-empty
`report_id` (either alone, never both); `state=submitted` marking never
requires a `report_id`.

`update_finding` `attach` (or `attach_file` `files`) creates `attachments/` in
the finding directory and links each file in as a relative symlink
(`attachments/<basename>`). The basename is that of the path given: attaching
the symlink `POC.mp4` makes `attachments/POC.mp4`, pointing at its target.
Re-running with the same files is a no-op; a basename already linked
elsewhere, a duplicate basename, or a missing source file is an error before
anything is created. The symlinks are gitignored. `ownFiles` also refuses a
file that resolves outside the finding directory; `attach_file` always passes
it, so an agent that has `attach_file` and not `update_finding` can attach the
finding's own files and change no field.

`zb cvss score --vector <string> [--version X]` (MCP `score_cvss`) scores CVSS
2.0, 3.0, 3.1 and 4.0 vectors (version from the `CVSS:` prefix, or a bare 2.0
vector; an explicit `--version` must match). Output is JSON with `version`, the
canonical `vector`, the numeric `score` and the `severity` band. CVSS
3.x uses the FIRST round-up; 4.0 uses the official macro-vector tables.
Unknown or malformed metrics exit non-zero naming the metric.

Finding severity: `severity` is a typed object, `null`, or a pre-migration
free string:

```json
{"type": "cvss", "version": "3.1", "vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H", "uncertain": {"PR": ["N", "L"]}, "note": "PR assumed"}
{"type": "vendor", "vendor": "acme", "label": "Low", "min_label": "Low", "max_label": "Medium", "source": "https://acme.example/severity", "note": "vendor calculator"}
{"type": "text", "value": "5.9", "note": "unparsed legacy value"}
```

Scores are never stored. `score`, `min_score`, `max_score`, `level`,
`min_vector` and `max_vector` are derived on read: `get_record` prints them
under `severity_derived` (and keeps the flat `severity_score`/`severity_band`
keys), while `list_findings` rows carry the computed score and band for
CVSS records. CVSS 3.1 and 4.0 are scored; 2.0 and 3.0 vectors are accepted
after validation but derive `level: unknown` plus a warning. `uncertain` maps a
metric to alternative values: the range enumerates the combinations (capped
at 32, the center is always included) and the min/max vectors explain the
bounds. Validation requires every vector to parse and share `version`,
`uncertain` keys to be metrics of that version and each alternative to be a
valid value; a vector value missing from its alternatives is a warning, not
an error. `level` is `critical|high|medium|low|informational|none|unknown`,
from score bands for `cvss`, label mapping for `vendor`, and `unknown` for
`text`. `update_finding` `severity.score=...` (and the other derived keys) is
refused. Numeric-looking strings keep their JSON quotes, e.g.
`severity.version='"3.1"'` (an unquoted `3.1` is a number and is refused).

The legacy pair `severity_type`/`cvss_vector` still validates and derives
for records without a typed severity, until `zb finding migrate` moves them;
`update_finding` `severity.*` clears the pair (a legacy string `severity` is kept
as `severity_raw`), and a record carrying both is refused. `zb doctor` reports a `severity_raw`
value whose embedded CVSS vector does not parse.

`zb finding migrate` merges pre-migration severities into the typed union
(hidden from `-h`; dry run is the default, `--apply` writes). Per record it
keeps the original string in `severity_raw` and parses it in order: a pure
CVSS vector becomes `cvss`; a label with an embedded vector becomes
`vendor` with the label, the canonical vector in `note`, and the finding
program's vendor slug (or `unknown` when the program names none); a bare
number becomes `text`, or `vendor` labelled by its score band when a
program payout row has an amount for that band; anything else becomes
`text` with the value kept verbatim. A legacy `severity_type`/`cvss_vector`
pair becomes `cvss` (the original vector is kept in `severity_raw`) and the
pair is cleared to `text`/`null`. `uncertain` is never invented. Records
that already carry a typed severity are left untouched, so a second run
reports zero changes. The first write copies the store root next to itself
as `<store>.migrate-backup-<UTC stamp>` and prints the path. Run `--apply`
with hunts stopped: nothing keeps agents from writing during it. `zb doctor`
stays quiet after a successful run, except for a preserved `severity_raw` whose
embedded CVSS vector does not parse: the raw value is kept verbatim, so the
existing doctor error for it still applies.

Submission risk: `risk` is an optional object `{level, reasons, note}`.
`level` is `low | medium | high`; `reasons` maps a code slug to that
code's own non-empty note (one note per code, keys dedupe); `note` is
overall prose. The documented default vocabulary is
`duplicate-likely`, `out-of-scope-likely`, `archived-repo`,
`misconfig-precondition`, `intended-behavior`, `severity-inflated`,
`complex-chain`, `needs-live-target`, `public-novelty-unknown`; it is
not enforced, so an agent may add a slug. Unknown codes are listed by
`zb doctor` as info, never as errors. `risk` rejects unknown keys
(`level`, `reasons`, `note` only) and `update_finding` round-trips it
with dotted keys or a JSON value:
`update_finding {ref, set: ["risk.level=high", 'risk.reasons={"archived-repo":"last commit 2019"}']}`.
`list_findings` prints the stored risk object unchanged.

### Finding queries

`list_findings` filters compose: `program`, `state`, `severity` LEVEL
(the derived severity `level`, never a stored string), `asset` TEXT
(case-insensitive substring of the finding asset; an empty TEXT is no
filter), `ready` (state is one
of `reportable`, `verified`, `poc_verified` and `report_id` is empty),
`withReportId` / `withoutReportId` (mutually exclusive). `sort`
`ref|severity|state|program` orders the rows; `severity`
is highest first (critical, high, medium, low, informational, none,
unknown) and every sort breaks ties on the full ref, so output is
deterministic. Without `sort` the store path order is kept.

Each record carries `severity_score`, `severity_band` and (for a typed severity
object) `severity_derived`, plus `price` with `withPrice`; the stored record on
disk is never changed.

`withPrice` appends the price resolution (the same object
`get_record` `kind: "price"` prints):

```json
{"asset_match": "wildcard", "in_scope": true, "bounty_eligible": true,
 "severity": {"level": "critical", "score": 9.8},
 "effective_severity": "high", "cap": "high", "tier": "Core",
 "band": {"low": 2000, "high": 2000, "currency": "USD"},
 "source": "program-table", "confidence": "medium",
 "signals": {"offers_bounties": true, "paid_90d": 12000},
 "status": "resolved",
 "warnings": ["severity capped from critical to high"]}
```

One resolver serves `list_findings` `withPrice`, `get_record` `kind: "price"`
and the submission snapshot; `run_gate` and `check_finding` (B9) share its
scope-row matching.
B9 accepts a `FORM.md` `target` that is the finding's asset, in any form, or a
scope row `run_gate` passes that asset on; any other target warns, and so
does a finding asset that a scope row excludes. The asset is matched against
the program's scope rows in this order: exact asset, then a wildcard row (`*`
glob, e.g. `*.example.com`, or a bare `github.com/<owner>` row, which means
`github.com/<owner>/*`), then an org-level row (`*` or an empty asset).
Matching is case-insensitive, and there are no fuzzy matches.

Among wildcard rows the narrowest decide, in any row order: a row that
contains another matching row is overridden by it. With `*.example.com` paying
and `*.corp.example.com` `bounty: false`, `x.corp.example.com` is not
eligible; with those two values swapped it is. Rows where neither contains the
other, or that match the same assets (duplicate rows too), all decide, and
`run_gate` and `check_repo` need all of them to allow the asset. A row with
`bounty: false` or `submission: false` refuses it; so, for the gate and
`check_repo`, does a row that does not say `bounty: true`. The price is read
from a deciding row with `bounty` or `submission` false, else one with
`bounty` null or missing, if there is one; otherwise from the row written like
the tested asset (same host spelling and suffix), a glob before a bare owner
row, then in row order.

For `github.com` owners and repositories the way the host is written does not
matter: `https://`, `http://` or no scheme, `www.`, `:443`, `git@github.com:`
and `ssh://git@github.com/`. Nor do a trailing slash or a repository's `.git`;
a glob row only ignores how the host is written. Other assets (domains, apps,
other hosts) match as written. A row with `bounty` or `submission` false is
not eligible (band 0); `null` counts as eligible with a warning. `run_gate`
and `check_finding` apply the same exact -> wildcard -> org precedence.
Archived rows (`archived: true`) never match; they stay in the record only so
`run_gate` exclusions can see the asset is archived.

`effective_severity = min(derived severity level, row max_severity)`: the
cap wins when it is less severe, with a warning. The band is
`payout.rows[tier][effective_severity]`; a number band is `low == high`
and a `use_range` row keeps its first/last numbers as `low`/`high`.
`status` is `resolved` only when a number came from the table. A missing
payout row, tier, band or severity is `unresolved` with null band bounds
and the reason in `warnings` - never a guessed number. `paid_90d` is a
signal only, never converted into a price. `source` is
`program-table` (resolved), `unresolved`, `not-eligible`,
`out-of-scope` or `no-program`; `confidence` is `high` for an exact
row, `medium` for wildcard/org, `low` unresolved and `none` not
eligible.

`get_record` `kind: "price"` prints one JSON resolution for one ref and an
array with `ref` added for several (`refs`). `update_finding` `submitted=<date>`
stores the resolution on the finding as `price_resolution` (plus `resolved_at`)
for audit; it is a snapshot and is never recomputed in place.

`get_finding_stats` (`groupBy` `severity|state|program|program,severity`)
counts every finding into exactly one bucket (`severity` derived level by
default). JSON is `{"group_by": "...", "total": N, "buckets": [{...,
"count": N}]}`. An unknown severity is its own bucket, so the counts always sum
to `total`.

`get_record` `kind: "finding"` prints the record as JSON. When the record has a
`report` block it also carries `report_body`: the rendered hunter report
(the same renderer that writes `.scratch/stages/10_HUNTER_REPORT.md`), so an
agent reads a prior finding's report text in one call. The record's `report`
block and `FORM.md` are the source; the generated view is a cache of that
render, and `get_record` renders on demand instead of reading the view
back (`search_records` `scope: "reports"` is the reader of the generated view).
The body is returned whole, never truncated: it is the report, so budget
for its token cost. Rendering hashes every file directly in the finding's
`.scratch/evidence/` directory, not in subfolders (streamed with a fixed
buffer, so memory stays constant), which costs time in proportion to the
evidence size. A finding
without a report block is unchanged, and `search_records` never adds
`report_body`.

`search_records` `scope: "findings"` (or `"prior"`) is a case-insensitive
substring search over the finding metadata fields (`id`, `program`, `title`,
`state`, `hunt`, `asset`, `cwe`, `severity`, `severity_raw`, `severity_type`,
`cvss_vector`, `risk`, `report_id`, `duplicate_of`, `submitted`, `closed`,
`payout`, `fingerprint`, `flags`). `scope: "reports"` also scans `NOTES.md` and
the generated `.scratch/stages/10_HUNTER_REPORT.md`, naming them in the hit's
`fields`. Hits are sorted by ref. The machine hit shape is
`[{kind, ref, path, fields, record}]`, the same as `search_records`
`scope: "ledger"`, capped at 100 by default with a truncation note on stderr;
it carries the full record, so use it (or `get_record` `kind: "finding"`) when
a compact row is not enough.

`read_artifact` is the read-only inventory scoped to the finding directory:
`form` is `FORM.md`, `notes` is `NOTES.md`,
`video-review` is `.scratch/video/review/<numeric-round>/REVIEW.md`, and
`critic` is `.scratch/critic/<numeric-round>/CRITIQUE.md`. Default `kind`
is `all`, missing items are omitted, and only numeric non-symlink round
directories and regular non-symlink files are listed. Order is deterministic:
form, notes, video-review, critic, with numeric rounds ascending. It returns an
array of `{kind, round, path, bytes}` with finding-relative
forward-slash paths (`round` is null for form and notes).

`read_artifact` with `path` prints one
markdown artifact verbatim with no framing, using the same ref resolution as
`get_record` (full ref or unique slug; not-found and ambiguous errors).
`path` is finding-relative with forward slashes and must match the allowlist
exactly: `FORM.md`, `NOTES.md`, or `.scratch/**/*.md`. Absolute paths,
backslashes, empty/`.`/`..` segments, symlink targets and symlink escapes are
refused, as are non-regular files; the finding directory and target are
canonicalized and containment inside the finding directory is required. The
read cap is 2 MiB (2097152 bytes) with an error naming the limit; non-UTF-8
content and missing/unreadable files report clear errors. These tools are
read-only and never read outside the finding directory: `.git`, attachments,
binaries and arbitrary paths fail the allowlist.

### Finding review

`review_findings` (`query`, `limit`) is the read-only
candidate list behind the interactive review picker. It filters to ready
findings (state `reportable`, `verified`
or `poc_verified` and no `report_id`) and excludes any record with
`report_id`, truthy `submitted`, `closed` or `duplicate_of`, a `legacy`
block, duplicate/closed/submitted flags, or a closed/submitted/duplicate
state. Query tokens are space-separated and case-insensitive, matched
against `id`, `title`, `program`, `state` and the derived severity label
only. Ranking is deterministic: derived severity score descending, resolved
price band high descending, then ref ascending. `limit` defaults to 6 and
is clamped to 1..20. Its JSON is
`{"query": "...", "total": N, "shown": N, "items": [{ref, title, program,
state, severityLabel, severityScore, priceCurrency, priceLow, priceHigh,
priceTier}]}`, where `total` is the filtered count before the limit and
`shown` is `items.len()`; the tool also returns a readable summary with
one line per candidate. It never writes to the store.

### Record schemas (`zb schema`)

`zb schema [finding|program|price-resolution]` prints JSON Schema (draft
2020-12) for the record shapes, so an agent can build queries without
reading Rust or this file. With no argument it prints
`{"finding": ..., "program": ..., "price-resolution": ...}`; an unknown
type is an error. The schemas describe the stable surface and tolerate
fields the reader keeps but does not require. The examples below are
validated against the command output by the test suite.

```json schema-example:finding
{
  "id": "cache-poison",
  "program": "hackerone/example",
  "title": "Cache poisoning on the edge",
  "state": "reportable",
  "hunt": "lane1",
  "asset": "api.example.com",
  "cwe": "CWE-349",
  "severity": {
    "type": "cvss",
    "version": "3.1",
    "vector": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H",
    "uncertain": {"PR": ["N", "L"]},
    "note": "PR assumed"
  },
  "severity_raw": null,
  "severity_type": "text",
  "cvss_vector": null,
  "risk": {
    "level": "medium",
    "reasons": {"duplicate-likely": "same sink as report 1234"},
    "note": "Likely paid at Medium."
  },
  "report_id": null,
  "duplicate_of": null,
  "submitted": null,
  "closed": null,
  "payout": null,
  "fingerprint": null,
  "flags": ["needs-live-target"],
  "legacy": null
}
```

```json schema-example:program
{
  "platform": "hackerone",
  "handle": "example",
  "name": "Example",
  "vendor": "example",
  "url": "https://hackerone.com/example",
  "policy_url": "https://hackerone.com/example/policy",
  "state": "open",
  "offers_bounties": true,
  "idv_required": false,
  "paid_90d": 12000,
  "scope": [
    {
      "asset": "api.example.com",
      "type": "URL",
      "bounty": true,
      "submission": true,
      "max_severity": "critical",
      "payout_row": "Core",
      "instruction": ""
    }
  ],
  "payout": {
    "rows": [
      {"name": "Core", "use_range": false, "low": 100, "medium": 500, "high": 2000, "critical": 5000}
    ],
    "source": "https://hackerone.com/example",
    "fetched_at": "2026-01-01T00:00:00Z"
  },
  "gate": {"state": "pass", "checked_at": "2026-01-02T00:00:00Z"},
  "policy": {
    "fetched_at": "2026-01-01T00:00:00Z",
    "source": "https://hackerone.com/example/policy",
    "sha256": "0123456789abcdef"
  },
  "tags": ["web"],
  "legacy": null
}
```

```json schema-example:price-resolution
{
  "asset_match": "wildcard",
  "in_scope": true,
  "bounty_eligible": true,
  "severity": {"level": "critical", "score": 9.8},
  "effective_severity": "high",
  "cap": "high",
  "tier": "Core",
  "band": {"low": 2000, "high": 2000, "currency": "USD"},
  "source": "program-table",
  "confidence": "medium",
  "signals": {"offers_bounties": true, "paid_90d": 12000},
  "status": "resolved",
  "warnings": ["severity capped from critical to high"]
}
```
## MCP server

`zb mcp` runs an MCP server over stdio so MCP clients (agents, editors) can
drive the store and its tools directly, with no shell in between.

```bash
zb mcp                      # store from --root, $ZUBUG_DATA, marker, XDG or home
zb --root <store> mcp       # store fixed for every tool call
```

Transport is stdio for this command (Streamable HTTP is available from
zb serve, see HTTP endpoint below): one compact JSON-RPC 2.0 message per
line on stdout, flushed per response. Nothing non-MCP ever goes to stdout
(logs go to stderr), and the server exits 0 on stdin EOF. It answers protocol version
`2025-11-25` to every accepted `initialize` (capabilities `tools`, `resources` and
`zb_api`), plus `ping`, `tools/list`, `tools/call`, `resources/list`,
`resources/templates/list` and `resources/read`; notifications
(`notifications/initialized`, unknown ones too) get no response. Other requests
sent before an accepted `initialize` get `-32602`. Over stdio a client need not
declare `zb_api`, so OpenCode and other generic MCP clients connect directly; a
declared `zb_api` outside the supported protocol range is still rejected.
HTTP (`zb serve`) requires `zb_api`; a generic client reaches it through
`zb mcp proxy`. Each tool call runs
the real `zb` CLI as a child process and returns its output as the text
content (stderr warnings follow in a second block headed `[stderr]`), so
execution cannot drift; a unit test pins the operations behind the tools,
plus the CLI-only list, to the CLI leaf list (`CLI_LEAVES` in
`crates/mcp`). Each tool call marks its child process as coming from the MCP
server, which is how the CLI tells a tool call from a command typed by hand.
That marker is a guard against use by hand, not a security boundary: anyone
who can run `zb` can set it.

A typical MCP client stdio server entry:

```json
{
  "mcpServers": {
    "zb": {
      "command": "zb",
      "args": ["--root", "/path/to/store", "mcp"]
    }
  }
}
```

Use the absolute path to the `zb` binary as `command` if `zb` is not on the
client's PATH. Omit `--root ...` to let each child resolve the store from
the server process's environment and working directory, as the CLI does.

### Finding review view (MCP Apps)

`review_findings` (`ops` toolset) is the read-only
review picker tool: it takes optional `query` and `limit` (default 6, clamped 1..20), always
runs the CLI with `--json`, and returns both a readable text summary and
additive `structuredContent` parsed from that JSON. Its tool entry carries
`_meta.ui.resourceUri` = `ui://zubug/finding-review.html`; the list schema
still omits `title` and `outputSchema`. A CLI failure or non-object/invalid
JSON becomes a tool result with `isError: true` and no `structuredContent`.
There are no app-only tools: selecting a finding and asking for more happen
in the view through host messages and the model/user flow.

`resources/list` returns that one resource (`name`, `description`,
`mimeType` `text/html;profile=mcp-app`), `resources/templates/list` returns
`{"resourceTemplates": []}`, and `resources/read` returns
`{"contents": [{"uri", "mimeType", "text"}]}` with the HTML view and its
bridge inlined. An unknown or malformed read (missing/non-string URI or
non-object params) maps to JSON-RPC error `-32002` ("Resource not found"),
and other unknown methods remain `-32601`. The host
protocol stays `2025-11-25`; `capabilities.resources` is additive and
always advertised, independent of whether the client declares the MCP Apps
extension.

The view assets are tracked under `crates/mcp/ui/` (`finding-review.html`
and `bridge.js`) and embedded at build time. The view is self-contained
(inline CSS/JS, no external URLs, CDNs or images), uses `textContent`
rendering, `prefers-color-scheme` and a responsive mobile/desktop layout.
It connects with `ui/initialize` (`appInfo` `zubug-finding-review-view`
version `0.1.0`, tools and display modes capabilities, protocol
`2026-01-26`), renders `structuredContent` from tool-result notifications,
keeps selection local, and best-effort calls `ui/update-model-context` then
`ui/message` (`{role: "user", content: {type: "text", ...}}`). If the host
cannot send a message, the view shows a fallback panel telling the user what
to say to the agent. Look for more attempts `ui/message` with the refined
query and the same fallback, fullscreen best-effort calls
`ui/request-display-mode`, and the view handles tool-input, tool-result,
errors, host-context-changed and resource-teardown notifications. The
`/best-finding` slash command drives the same flow and never picks a finding
for the user.

### Connecting OpenCode

`zb mcp connect` registers this `zb` binary in the workspace's project
OpenCode config — exactly `<workspace>/.opencode/opencode.json` — and
verifies the connection. The workspace is `--workspace PATH` when
given, otherwise the current directory. Bare `zb mcp connect` with no
`--workspace` registers the current directory: run it from the
workspace root, or pass `--workspace` (from a subdirectory it writes
that subdirectory's `.opencode/opencode.json`). Connect never writes
the global OpenCode config (`~/.config/opencode/opencode.json` and
friends), so a test or install run cannot pollute it. (The verify
step's `opencode mcp list` may read the global config through
OpenCode's merged listing; nothing writes it.)

The server name is suffixed per workspace: `zb-<hash>`, where `<hash>`
is the first 8 hex characters of the sha256 of the canonical workspace
path. Re-running for the same workspace overwrites the same key. The
hash is 32 bits, so different workspaces could in principle collide:
harmless, because each entry lives in its own workspace's project
file and the suffix only has to dedupe within that file.
The registered entry is `mcp.servers.zb-<hash>` as
`{"type": "local", "command": [<absolute path to this zb>, "mcp"],
"environment": {"ZUBUG_DATA": <store>, "ZB_MCP_TOOLSETS":
"default,stages,wiki,ops,programs"}, "timeout": {"execution": 180000}}` — replacing any existing
entry under that name wholesale (including a remote or disabled one)
and preserving every other key and server. The per-server `timeout`
caps one MCP tool execution at 3 minutes, below OpenCode's 12-hour
default, so a stuck call fails and returns control to the agent. For an installed release
the `command` path is the stable `<store>/configs/current/bin/zb`,
not `<store>/configs/releases/<release>/bin/zb`, where `<store>` is
derived from the executable path — the store the binary was installed
into — not necessarily a store given with `--root`. The registration
follows later release swaps instead of pinning one release directory,
and a development build keeps its own absolute path. If
`<store>/configs/current/bin/zb` is not a file (missing `current`
symlink, broken target, missing `bin/zb`, or a non-file), connect
falls back to the real executable path. On every write, stale zb
entries in the project file are pruned: a legacy direct `mcp.zb`
entry, a plain `mcp.servers.zb`, numeric `zb-<n>` overflow keys in
either shape, and suffixed names belonging to other workspaces. After
a successful run there is exactly one registered `zb-<hash>` entry
(non-family servers such as `zb-backup` are preserved). There is no
`enabled` field: OpenCode v2 enables a local server by default. The
`ZUBUG_DATA` pin is the store resolved at connect time (`--root`, then
`$ZUBUG_DATA`, then the nearest `.zubug` workspace marker, then
`$XDG_DATA_HOME/zubug`, then `~/.local/share/zubug`); re-run
`zb mcp connect` after moving
the store. No token or other secret is involved or read.

For a store on another host, pass both `--remote <ssh-dest>` and
`--remote-store <store path on that host>`:

```bash
zb mcp connect --remote reviewer@hunt-host --remote-store /srv/zubug/store
```

The registered entry is a local server whose command is the ssh wrapper
`{"type": "local", "command": ["ssh", "reviewer@hunt-host",
"ZUBUG_DATA=/srv/zubug/store ZB_MCP_TOOLSETS=default,stages,wiki,ops,programs zb mcp"],
"timeout": {"execution": 180000}}`:
no local `environment` field, and
the remote login shell resolves `zb` from the remote user's PATH while
`ZUBUG_DATA` is exported for that one command. `--remote-store` is required
with `--remote` (a local store path need not exist on the remote host), and
the path may not contain whitespace or shell metacharacters. The entry is
written to the same project config under the workspace's suffixed name,
and the readback postcheck accepts exactly that ssh command shape. The
same-host entry above stays the default: no `--remote` means a local
stdio server.

#### Server workspaces

A workspace is a server workspace when its `.opencode/opencode.json` or
`.opencode/opencode.jsonc` has an enabled zb entry that reaches a server. Its
records are there, and `zb file` moves record files to and from that server.

Record commands are refused everywhere, with or without `--root`, in a local
store and in a server workspace, and exit 1:

```text
zb: "program add" is an internal command; Use the MCP tool add_program.
```

The message names the MCP tool that does the same. A server workspace also
refuses `finding remote` with the old message:

```text
zb: this workspace uses the server at http://127.0.0.1:8765/mcp; "finding remote" would use the local store.
Use zb file pull and zb file push. --root DIR targets a local store on purpose.
```

`--root` only affects `finding remote`: it lets that command run against a
local store. It does not get past the record-command refusal and does not
change which server `zb file` uses (see Record files).

A zb entry is one under `mcp.servers` (or `mcp`) named `zb`, `zb-<number>` or
`zb-<8 hex>`. It reaches a server when, with arguments split at spaces:

- it has a `url` (OpenCode's `"type": "remote"`);
- its command has `mcp` and later `proxy` (`--url URL` or `--url=URL`); or
- its command runs `ssh`, by name or path.

zb does not look inside a wrapper script, at another entry name, at the global
OpenCode config, or at an `opencode.json` in the workspace root.

The workspace counts when the current directory is in it (the nearest `.zubug`
marker), or when the resolved store's `config.json` names it, so a command run
from the cache folder counts too.

zb refuses `finding remote` the same way when it cannot tell which store is
meant: the store's `config.json` is unreadable, or one of the two project files
is not strict JSON (zb reads no comments or trailing commas) and mentions `zb`.

| Still runs | Refused everywhere |
|---|---|
| `init`, `workspace`, `mcp`, `auth`, `account`, `serve`, `file`, `gc`, `import`, `doctor` | `platform`, `vendor`, `program`, `hunt`, `finding` (except `remote`, `migrate`), `ledger`, `policy`, `snapshot`, `gate`, `path`, `status` |
| `schema`, `cvss score`, `config show`/`set` | `report`, `compliance`, `poc`, `receipt`, `stages`, `check`, `video set` |
| `video record`/`frames`/`scan`/`fillcheck` | `wiki note`, `evidence`, `agent` |
| `wiki` except notes, `finding migrate` | |

In a server workspace, `finding remote` is also refused; in a local store it
runs.

For `finding git-init` and `commit` the message names `commit_finding`; for
`finding remote`, `zb file pull` and `zb file push`.

`zb serve` and `zb mcp` pin their own store for the commands they run, so their
tools are not affected.

`zb mcp connect --http` accepts an `http://` or `https://` URL, for example
with the admin toolset:

```bash
zb mcp connect --http 'http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs,admin'
zb mcp connect --http 'https://hunt-host.example/mcp?toolsets=default,stages,wiki,ops,programs,admin'
```

An `https://` URL verifies the server certificate and host name against the
system trust store; there is no skip-verify option and no fallback to plain
http.

A URL with its own `toolsets=` is kept, with `programs` added when missing.
Without `--http` or `--remote`, an existing HTTP URL in the workspace is kept
(its toolsets updated) rather than replaced with a local entry, and its
existing keys and permissions are preserved. The connection
serves the whole workspace: the shipped subagents deny zb tools they do not
list, but the `review-desk` and other primary agents get the admin tools unless
their own rules deny them. Connect again without the query to drop them. The
`--remote` (ssh) registration has no admin switch.

Registration always writes the exact project path directly, under a
file lock — it never delegates to `opencode mcp add`. Delegating would
depend on that command's cwd config discovery and file precedence,
cannot prune stale entries, and cannot hold zb's lock across the
edit; the direct write is deterministic. The merge is strict JSON:
a missing or empty file starts from an empty object, while an
unparsable (including JSONC) or wrongly shaped existing file is an
error that leaves the file byte-for-byte untouched — there is no
fallback to any other config file. A sibling `opencode.jsonc` in the
target `.opencode` directory likewise fails the connect before
anything is written, naming that file: OpenCode may read a zb entry
from the `.jsonc` in preference, so zb refuses to write a possibly
shadowed `.json` beside it. Convert or remove the `.jsonc`
(including any zb entry it holds), then rerun. The write itself is
atomic (temp file plus rename), and after writing, the helper reads the project
config back and requires the expected suffixed entry with no stale
zb keys remaining. `--json` reports the written path, server name,
and `"registration": "direct-merge"`.

After writing, when `opencode` is on PATH, the helper runs
`opencode mcp list` in the workspace (a few attempts with a short
pause: a first run that only starts OpenCode's background service can
list empty until its MCP servers finish loading) and reports whether
the suffixed server shows as connected. Absent `opencode`, a failed
listing, or a listing that does not show it (for example a background
service started before the config was written) warns but still exits
0: the written config is the durable artifact, and a restart or a
re-run verifies it. A local stdio server needs no OAuth, so the helper
never runs `opencode mcp auth` (it refuses local servers anyway);
`opencode mcp logout` stays available for removing stored credentials
of remote servers. `install.sh` runs the same helper best-effort with
`--workspace <ws>` after `zb init` — a missing `opencode` binary or a
helper failure warns without failing the install — and
`ZB_SKIP_MCP_CONNECT=1` opts out.

The cargo test harness keeps this path away from a developer's real
global config: install tests run with `ZB_SKIP_MCP_CONNECT=1`, and
the harness's standard zb subprocesses (`run_opts`, `install_sh_env`)
run with `XDG_CONFIG_HOME` and `OPENCODE_CONFIG_DIR` pointed under
the fake test HOME (individual tests may override both explicitly).
A few tests spawn `zb` directly pinning only `HOME` (and at most
`XDG_CONFIG_HOME`); none of those drive `mcp connect`. Either way,
no test run writes MCP entries into the real
`~/.config/opencode/opencode.json`.

### Record files (`zb file`)

In a server workspace the server's copy of a record file is the only canonical
one. `zb file` keeps a working copy of a record under `$ZUBUG_CACHE/work/`, laid
out like the store folder:

```bash
zb file pull --finding cache-poison [path...]   # the first line names the working copy
zb file push --finding cache-poison [path...]
zb file push --finding cache-poison --overwrite NOTES.md
zb file push --finding cache-poison --from <folder of an old local store>
zb file status
```

`--hunt <ref>` and `--program <ref>` work the same. The server URL comes from
the workspace's zb entry and the token from `zb auth login`. An ssh entry has no
HTTP URL, so connect with `zb mcp connect --http`. In a local store there is
nothing to move: `pull` and `push` refuse.

`--root` does not pick a local store for `zb file`. The server comes from the
workspace around the current folder, else from the workspace that the store's
`config.json` names.

- `.zb-manifest.json` in a working copy keeps the server URL and each file's
  server hash as of the last pull or push. A copy pulled from another server is
  refused.
- `pull` never overwrites a change that is not pushed. Files only the server
  writes (generated views, `video-commands.txt`, `policy.md`, attachments) are
  always taken. It deletes nothing and creates the `POC.mp4` link. A file that
  cannot be fetched is listed as `failed:` and the pull goes on, with exit 1.
  No record folder of a working copy may be a link that leads elsewhere, and
  no file is written through a link.
- `push` sends changed files with the hash it last saw. It never deletes on the
  server. A file deleted from the working copy is listed by `status`, stays on
  the server and comes back with the next `pull`.
- Both follow the path rules of `/files/` (see HTTP endpoint). A path argument
  may start with `./`, end with `/` or begin with the working copy's (or
  `--from`) folder. After that is taken off, a path that breaks a rule is
  refused. A file under such a path is left out without a message.
- Neither moves symlinks or cache: build folders such as `target` and
  `node_modules` (kept under `evidence/`), folders holding `.git`, `raw.mp4` and
  `*.tmp`.
- A file changed on both sides is a `conflict` and exit 1. The server's copy is
  saved under `work/.conflicts/`. `push --overwrite <path>` replaces exactly
  that version; copying it over the local file takes it instead.
- `push --from <folder>` sends only the files the server does not have, lists
  the ones that differ and changes neither. It does not send `attachments/`
  links.
- `status` does not contact the server.
- A server without `/files/` is reported with "upgrade the server". A transfer
  stops after 30 s without data. The client waits up to 300 s for an answer to
  start, because the server hashes what it lists.

### A finding's repository

A finding's `.git` must be a directory in the finding, as `git init` makes it.
When it is a symlink or a `gitdir:` file, `commit_finding`, the web save and
the `/git/` routes refuse, `check_finding` warns (B16), and a FORM pin is the
file's hash, not a commit.
To fix it, put the repository itself at `.git`, or remove `.git` and run
`commit_finding` to start a new history.

### History of the documents (`history.track`)

`zb config set history.track=documents` makes git keep every document of the
store, not only what `commit_finding` records. It is meant for a store that
`zb serve` owns. The default, `finding`, changes nothing.

| Repository | Holds | Committed by |
|---|---|---|
| each finding | `FORM.md`, `NOTES.md`, `POC.mp4` | `create_finding` once, then `commit_finding` and the web save |
| each finding | `.scratch/`, `attachments/`, `.gitignore` | `zb serve`, `zb init`, `zb gc sweep`; a web save commits an attached target and its original |
| store root | `hunts/`, `programs/`, `archive/`, `wiki-notes/` | `zb serve`, `zb init`, `zb gc sweep` |

- A finding's ignore file lets in everything but cache and the evidence zip.
  Evidence files and `final.mp4` are in plain git. zb writes both kinds of
  ignore file and replaces edits to them.
- The store repository takes only the folders above. The token, `store.db`,
  `auth.db`, `config.json`, `.config/` and `.cache/` cannot get into it.
- No history takes cache: build folders such as `target` and `node_modules`
  (kept under `evidence/`), folders holding `.git`, `raw.mp4` and `*.tmp`.
- Records are not in git. Back up `store.db` as before.
- `zb serve` commits when it starts, after each upload and after each tool
  that writes. It commits after it has answered, so a commit that is slow or
  fails does not fail the write: it logs `zb: warning: history: ...` and the
  next write tries again. Files changed by other means, such as `zb` commands
  on the server, go in with the next commit.
- A `git` that was killed can leave `.git/index.lock` behind. The warning
  names it; remove it once no `git` runs in that repository.
- History keeps what is deleted. `zb gc sweep` then frees less space, and a
  secret that was saved in evidence stays in history until it is rewritten.
- A `hunts/`, `programs/`, `archive/` or `wiki-notes/` that is itself a link
  is not tracked.

To turn it on for an existing store, back it up, then:

```bash
zb config set history.track=documents
zb init
```

`zb init` makes the store repository, updates each finding's ignore file, makes
the missing finding repositories and commits. It moves and deletes no file. It
is safe to run again.

### Record folders and links

A record folder that is itself a link must lead to a record folder of the
store, or every command that resolves the record refuses it. The same holds
for a link higher up: a platform or handle folder under `findings/` or
`programs/` that leads outside is refused too. A whole `findings/`, `hunts/`
or `programs/` folder may be a link to another place. `import records` checks
every record folder before it writes anything.
A record without a folder on disk works as usual.

A record file that a report, a stage view or a check reads (`FORM.md`,
`NOTES.md`, `policy.md`, review and capture files, evidence packages) is not
read when links lead it out of its record folder; `zb doctor` names such a
`FORM.md`, `NOTES.md`, `policy.md` or `notes.md`. The report view leaves out
such a `FORM.md`. Entries in `attachments/` are the exception: `update_finding`
`attach` without `ownFiles` may link any file on the machine, and draft
receipts read through those links. `check_finding` does not: it warns (B8)
that such a file was not scanned.

### HTTP endpoint (zb serve)

`zb serve` runs a long-lived server that owns the store and exposes the
same MCP tool set over HTTP, so several machines or agents can drive one
store without each opening it. The store directory stays on the serving
host's local filesystem (SQLite WAL needs shared memory and POSIX locks; it
is not safe on a network mount); remote clients speak to the HTTP endpoint
instead of mounting the store.

```bash
zb serve --bind 127.0.0.1 --port 8765 --token-file ~/.config/zubug/server-token --admin-token-file ~/.config/zubug/admin-token
ZUBUG_SERVE_TOKEN_FILE=~/.config/zubug/server-token ZUBUG_ADMIN_TOKEN_FILE=~/.config/zubug/admin-token zb serve
zb serve                      # server.bind / server.port / server.token_file / server.admin_token_file from config.json
zb config set server.bind=127.0.0.1 server.port=8765 server.token_file=~/.config/zubug/server-token server.admin_token_file=~/.config/zubug/admin-token
zb config set server.origin=https://hunt-host.example/zb   # public origin + optional path prefix
zb config set server.webhook_file=~/.config/zubug/secrets/discord/notify.key
```

Transport is MCP Streamable HTTP under `/mcp`: a `POST` carries one
JSON-RPC message and answers `application/json` (or `202` for a
notification), and a `GET` with `Accept: text/event-stream` is the
server-initiated event stream. Both transports share one dispatch path; the
URL query picks the tools of a request (`?toolsets=`, `?read_only=true`, see
Tools below), and any other parameter except OpenCode's `codemode` answers
`400`. The SSE
stream carries `notifications/zb_event` messages for new rows in a
program's event log (keepalive comments between events), with a
bounded replay ring for `Last-Event-ID` resumes. The store is pinned by
the server process (`--root` or the usual resolution), and each tool call
still runs the real `zb` CLI as a child.

`/admin/mcp` is the separate admin endpoint: `POST`, `GET` and `DELETE`
behave like `/mcp` (same JSON-RPC dispatch, SSE stream and in-memory
session handling), but it accepts only the admin bearer token and serves
only the `fleet` toolset. Its query string is ignored: `?toolsets=` cannot
narrow or widen it. `/admin/mcp/*` is reserved and answers `404`; other
paths do not fall through to the web UI.

`/files/` moves the files of a record between machines; `<kind>` is `finding`,
`hunt` or `program`, `<ref>` is any ref of an existing record, and `<path>` is
relative to its folder and percent-encoded:

| Request | Answer |
|---|---|
| `GET /files/<kind>/<ref>` | JSON array of `{path, size, sha256}` |
| `GET /files/<kind>/<ref>?path=<path>` | the file's bytes |
| `PUT /files/<kind>/<ref>?path=<path>` | store the body; `201` new, `200` replaced, with `{path, size, sha256}` |

The list leaves out the cache that `zb file` does not move, and names the
record's folder below the store root in `X-Record-Dir`, percent-encoded.

A `PUT` sends `Content-Length` (no chunked encoding, at most 256 MiB),
`X-Content-SHA256`, and either `If-None-Match: *` for a new file or
`If-Match: <sha256 of the server copy>`. A server copy that differs answers
`412` and stays as it is; the answer's `sha256` is the current hash (`null` if
there is no file). A `PUT` without `X-Content-SHA256` is `400`; with it but
without `If-Match` or `If-None-Match` it is `428`. A body with another hash
answers `422`. A file `GET` and a stored `PUT` carry
`ETag: "<sha256>"`. A transfer may take any length of time but stops after 30 s
without data.

Uploads and `package_evidence` write a record's files one at a
time, under a lock in `<store>/.locks/`.

| Record | Upload | Download only |
|---|---|---|
| finding | `FORM.md`, `NOTES.md`, `.scratch/**` | `.scratch/stages/**`, `.scratch/video/video-commands.txt`, `attachments/<name>` |
| hunt | every path with no dot-prefixed part | |
| program | `notes.md` | `policy.md` |

A path through a symlink is refused and not listed; an `attachments/` link is
served when it leads to a file inside the same finding. Uploading
`.scratch/video/final.mp4` creates the `POC.mp4` link.

A `<path>` that breaks one of these rules answers `400`, and a file under such a
path is not listed:

- It is relative, with `/` between names and no backslash.
- No name is empty, `.` or `..`.
- It has no control characters.
- No name is `.git` or `.gitignore`, in any letter case.
- No name starts with `.zb-tmp-`.
- A name holds at most 200 bytes and the whole path at most 1024 bytes.

Over HTTP, a file named in a tool argument (`attach`, `evidence`, `file`,
`sectionsFile`, `checklistFile`, `fromFile`, and `attach_file`'s `files`) is read from the finding folder
when relative, and must be inside it. Over stdio it is any file the server can
read. `set_poc` also takes `sections` and `checklist`, and `set_video` takes
`script`, as JSON text. One value holds at most 131071 bytes.

The MCP (`/mcp`), file, git and plugin (`/plugin/*`) routes require the
serve bearer token, including on loopback; there is no unauthenticated MCP
endpoint and no separate MCP OAuth layer. Plugin routes do not accept the web
session cookie. Git routes also accept the token as the password of a Basic
credential (any username), because git clients cannot send a Bearer
header without extra configuration; their 401 advertises
`Basic realm="zb"`. `/admin/mcp` requires the separate admin bearer token;
it refuses the serve token, and `/mcp` refuses the admin token.
`/api/auth/check` accepts only the serve token. The serve token file path is
`--token-file`, then
`ZUBUG_SERVE_TOKEN_FILE`, then `server.token_file` in `config.json`; an
empty or whitespace-only `ZUBUG_SERVE_TOKEN_FILE` falls back to
`server.token_file`, and a non-empty value is kept untrimmed like the other
Rust resolver overrides. The admin token file path is `--admin-token-file`,
then `ZUBUG_ADMIN_TOKEN_FILE`, then `server.admin_token_file` in
`config.json`, with the same empty/whitespace fallback and untrimmed
handling. Both are required at startup (neither is generated) and their
values must differ, the token values themselves are never argv or config, and
each file must be mode `0600` (group/other bits are refused) and is never
logged.
A missing or wrong token is a `401`, with an empty body on `/mcp` and git
routes and a JSON error on `/files/` and `/plugin/*`. Requests
carrying a browser `Origin` header are refused (`403`) on these routes:
there is no CORS surface for MCP, files, plugin or git. Rotate by replacing the file and
restarting, or from the web Settings page (below), which rewrites the
file and swaps the accepted hash in memory so the old token fails
immediately. The server is plain HTTP, so keep it on loopback, a
tailnet, or behind a TLS terminator; https origins work for `zb auth`,
finding git sync through a git subprocess, and the MCP HTTP client
(`zb mcp connect --http`, `zb mcp proxy`). For https the client verifies
the certificate chain and host name (DNS name or IP address) against the
system trust store (`SSL_CERT_FILE` and `SSL_CERT_DIR` are honored), with
no insecure/skip-verify flag and no fallback from https to http.

The same listener also serves the web UI and its API. `GET /`
serves the embedded frontend build (see web/; Docker builds run
the frontend build first, and a server built without it 404s static
routes while serving the API normally). `GET /api/health` is public. The
data endpoints (`/api/stats`, `/api/programs`, `/api/findings`,
`/api/hunts`, `/api/agents`, `/api/overview`, `/api/events`,
`/api/values`)
require a web session cookie and answer `401` JSON without one; handlers
read the store read-only (with the snapshot fallback when the live
database cannot be opened read-only). List endpoints accept repeated or
comma-joined token filters (`state`, `severity`, `event`, `actor`) with
single values unchanged, plus a whitelisted `sort`/`dir` ordering per
endpoint; `/api/values?field=platforms|tags|events|actors|programs&q=&limit=`
returns distinct stored spellings (`programs` as `platform/handle`) for
filter autocomplete. Finding list rows and detail objects carry `updated_at`
(UTC ISO 8601, the row's last write time; triggers set it on insert and update,
and v10 backfills it from `submitted`). `/api/agents` lists the agent
presence registry (`agent`, `machine`, `session`, `project`,
`state`, `first_seen`, `last_seen`) and projects `state` as `offline`
when `last_seen` is older than `PRESENCE_OFFLINE_SECONDS` (120 s); a read
never rewrites the stored row. `POST /api/agents/{name}/control` is the one
write route: with the session cookie it queues one addressed `control` event
for that agent (`pause`, `resume`, `stop`, `message`) in a single
transaction that also writes an `agent_control_audit` row, keyed by the
caller's `command_id` so a retry applies exactly once. `pause`/`stop` mark
presence `paused`; `resume` restores the
pre-pause state unless a newer heartbeat changed it. The notice reaches the
agent only through the plugin that injects it.

Addressed agent events (`poll_events` MCP tool) are the
durable server->agent channel a plugin polls: one agent polls with a cursor
and gets only its own events, acks what it processed, and unacked events are
redelivered (at-least-once). Events are
retained 7 days; a cursor older than that is refused instead of silently
skipping events, including when the rows it points at were already acked
(acked rows age out too). Recover from that error by polling with a large
cursor or reading `latest_cursor`: the pruned range cannot be replayed. The
SSE stream is not this channel: it is process-wide and unaddressed.

Web login uses accounts stored separately from the store in the web state dir
(`ZUBUG_WEB_DATA_DIR`, default the store root) as `auth.db`: accounts
(`name`, `role` `admin` or `reviewer`, argon2id password hash, disabled flag,
creation time) plus SHA-256-hashed session tokens. There is exactly one admin,
`admin`; a reviewer is disabled rather than deleted and disabling ends its
sessions at once. Minimum password length is 8. An existing single-credential
`auth.db` moves its password hash to `admin` on open, deletes old sessions,
and keeps the legacy `credential` row as a copy of the admin password so an
older server still accepts it after a rollback.

`GET /api/auth/me` reports `{authenticated, credential_exists, needs_setup}`,
and when authenticated also `name` and `role`. `POST /api/auth/setup` creates
`admin` exactly once (`409` thereafter) and sets the session cookie
(`zb_session`, HttpOnly, SameSite=Lax, Path=/, 7 days). `POST /api/auth/login`
takes `{"name"?, "password"}`; no or empty name means `admin`. An unknown
name, a wrong password and a disabled account give the same generic `401`
after similar argon2 work. `POST /api/auth/logout` deletes the session
server-side. `zb account reset-password <name>` on the server reads the new
password from a terminal prompt or stdin, never argv; it ends that account's
sessions and, for `admin`, updates the legacy `credential` copy. Behind a TLS
proxy, set `ZUBUG_WEB_SECURE_COOKIE=1` so the cookie also carries `Secure`; the
server cannot see the TLS itself. Every page of the app is sent with
`Content-Security-Policy: default-src 'self'; script-src 'self';
style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:;
font-src 'self' data:; connect-src 'self'; frame-ancestors 'none';
object-src 'none'; base-uri 'none'; form-action 'self'`.

After the session check, one gate refuses a reviewer every `/api` route and
method not in this table (`403`, so a new route is admin-only until listed):

| Route | Reviewer |
| --- | --- |
| `GET /api/auth/me`, `POST /api/auth/logout`, `POST /api/auth/password` | yes |
| `GET /api/findings` | assigned findings only, filtered before counting and paging |
| `GET /api/findings/<platform>/<handle>/<slug>` and `/review` | assigned finding only |
| `GET /api/files/finding/<platform>/<handle>/<slug>` | assigned finding only |
| `PUT` the same with `?path=` | assigned finding, `FORM.md` or `NOTES.md` only |

A reviewer needs the exact three-part `platform/handle/slug` reference; a bare
slug or `/api/findings/by-id/<id>` is refused. Only an active assignment of an
enabled account counts. An unassigned, taken-back or unknown finding answers
`404`, like one that does not exist; `GET /api/findings` is filtered before
counting or paging. A reviewer save is limited to `FORM.md` and `NOTES.md` of
an assigned finding and puts `by: <name>` in the commit. A reviewer gets no
hunts, programs, overview, stats, events, agents, filter values, ledger, token
reset, evidence-zip rebuild, new video brief or Agent Board access. Admin
sessions see every finding and keep every admin route unchanged.

**Own password.** `POST /api/auth/password` (any live account session) takes
`{"current_password","new_password"}` and answers `200 {"ok":true}`. A wrong
current password answers `403`, not `401`, so the page stays signed in; a new
password under 8 characters answers `400`. Every session of the account ends
and the response sets a fresh `zb_session` cookie, so the old session cookie
stops working. Changing `admin`'s own password also updates the legacy
`credential` row, so a rollback still accepts the current password.

**Accounts (admin only).** The account name must start with a lower-case letter
or digit, then lower-case letters, digits, `_` or `-`, 1 to 32 characters;
`admin`, `operator` and `agent` are reserved. Only reviewer accounts can be
created; `admin` cannot be disabled or reset through these routes. The web
screens are **Settings → Accounts** and **Settings → Your password** (see
Web accounts and reviewers below).

| Route | Request | Answer |
| --- | --- | --- |
| `GET /api/accounts` | | `{"accounts":[{"name","role","disabled","created_at"}]}` |
| `POST /api/accounts` | `{"name","password"}` | `201 {"account":{...}}`; bad name or short password `400`, taken name `409` |
| `POST /api/accounts/<name>` | `{"disabled":true\|false}` | `200 {"account":{...}}`; `admin` `400`, unknown `404`; disabling ends that account's sessions |
| `POST /api/accounts/<name>/password` | `{"password"}` | `200 {"ok":true}`; `admin` `400` (use own password), unknown `404`, short `400`; ends that reviewer's sessions |

**Assignments (admin only).** Rows live in the `assignments` table of `auth.db`
(`id`, `finding`, `account_id`, `assigned_by`, `assigned_at`, `removed_by`,
`removed_at`). Taking an assignment back sets `removed_by` and `removed_at`;
rows are never deleted, so the table is the history. Assignment takes effect
on the next request and cannot recall what a reviewer already saw or
downloaded. There is no CLI or MCP command for assigning; assignment is through
these admin-only HTTP routes, and the browser box is **Reviewers** on a
finding's page (see Web accounts and reviewers below).

| Route | Request | Answer |
| --- | --- | --- |
| `GET /api/findings/<p>/<h>/<s>/assignments` | | `{"assignments":[{"name","assigned_by","assigned_at","removed_by","removed_at"}]}`; history included, `removed_*` null while active |
| `POST /api/findings/<p>/<h>/<s>/assignments` | `{"name"}` | `200` same list; assigning an active reviewer again is fine; unknown account `404`, disabled `409`, `admin` `400`; the finding must exist or `404` |
| `POST /api/findings/<p>/<h>/<s>/assignments/<name>/remove` | | `200` same list; not actively assigned `404` |

The assignment key is the literal three-part `platform/handle/slug` reference,
not a record id. If a finding's ref changes or the finding is removed, the old
row no longer matches a different ref; the old rows stay in `auth.db` as
history and can still be listed or taken back through their old ref, but
assigning requires the finding to exist. If a removed finding's ref is later
reused, still-active assignments for that literal ref apply again to the new
finding, so take them back before removing or reusing a ref. Times in account
and assignment answers are RFC3339 UTC; errors are `{"error":"message"}`. Every
`POST` keeps the `Origin` rule: a present `Origin` must match `Host` (`403`
otherwise).

Five routes serve the review of one finding, all behind the web session:

| Route | Answer |
| --- | --- |
| `GET /api/files/finding/<platform>/<handle>/<slug>` | `{"files":[{"path","size","kind","write","target","outside"}],"evidence_zip":{"path","stale"} or null}` |
| the same with `?path=<path>` | the bytes of one file |
| `PUT` the same with `?path=<path>` | save one file: `{"sha256","committed","commit_error"?}` |
| `POST /api/findings/<platform>/<handle>/<slug>/evidence-zip` | rebuild the evidence zip: `{"path","size","sha256"}` |
| `GET /api/findings/<platform>/<handle>/<slug>/review` | `{"verdicts":[{"name","result","at"}],"checks":[{"code","level","message"}]}` |

The finding is looked up in the database the other endpoints read, the live
one or the snapshot, and is never written; a database that cannot be read is
`500`. The check reads the same database read-only. Files
and verdicts come from the live folders. A finding folder that
is a link out of the store's record folders is `500` (see
[Record folders and links](#record-folders-and-links)).

- The list holds every file of the finding folder except dot names (the
  `.scratch` folder is shown), build folders, cloned repositories, links
  outside `attachments/`, everything in `attachments/` that is not a link, and
  a link to such a file. A finding without a folder lists nothing.
- `kind` is `text` (UTF-8, no NUL, at most 1 MiB), `image`, `video` or `other`.
- `write` marks what `PUT` can replace. For an admin: a top-level text file
  other than a dot file, a log, zip, checksum or generated view is marked
  whatever `history.track` is, even when an `attachments/` link also names it.
  A text file below the top level is marked only when a direct `attachments/`
  link names it, no other link is on the way, `history.track=documents`, the
  finding has its own `.git` directory and `.gitignore` leaves the file in.
  For a reviewer only `FORM.md` and `NOTES.md` are marked. Logs, zips,
  checksums, generated and legacy views, `.scratch/stages`, `.scratch/video/review`,
  `.scratch/critic`, `.scratch/video/feedback`, review verdicts, video briefs,
  links, dot names, build folders, nested repositories and files reached
  through another link are never marked.
- `target` is where an `attachments/` link leads, relative to the finding.
  `outside` marks one that leaves the finding, is missing, or leads to a file
  the list hides: only its name is given.
- `evidence_zip` is `null` without `.scratch/evidence/`, and also when
  `.scratch` or `.scratch/evidence/` is a link leading out of the finding (the
  rebuild route answers `409` for that state). Otherwise `path` is
  `.scratch/<slug>-evidence.zip` and `stale` is true when the zip or its
  `.sha256` is missing, is a link, or differs from what `package_evidence`
  would write now. The comparison streams the evidence and the zip with bounded
  memory, and does not apply the 256 MiB rebuild cap: a valid zip that
  `package_evidence` wrote over that size is not stale. The server caches
  the answer per finding by stat data only; files changed within the last two
  seconds are compared again and not cached.
- File bytes carry an `ETag`, `nosniff` and `Content-Security-Policy: sandbox`,
  and answer one `Range` with `206`. Text is sent as
  `text/plain; charset=utf-8`, images and videos as their type, anything else
  as a download.
- The `ETag` of `text` is `"<sha256>"`, which a save names. Of any other file
  it comes from the file's inode, size and change time, so it is not read to
  answer a `Range`.
- Web downloads have their own limit of 32 at one time (`503` above it), apart
  from `/files/`. One that the reader stops taking is cut off after about a
  minute.
- `verdicts` holds `Video review` (`PASS`, `REWORK`) and `Critic` (`READY`,
  `REWORK`) from the latest round of each, or `UNKNOWN` when its verdict file
  says something else; `at` is when that file last changed (UTC). A review is
  left out when its latest round has no readable verdict file, or when one of
  its round folders cannot be counted (a link, `00`, too large a number).
  `checks` is what `check_finding` says,
  with `level` `unjustified` or `justified`; when it cannot run, one entry with
  `code` `CHECK` and `level` `error`. `code` `CRITIC`, `level` `warning`, says
  that `FORM.md` or `NOTES.md` changed after the latest critic round read it
  (its `Reviewed:` lines), or that the round did not record it. `code`
  `EVIDENCE`, `level` `warning`, says that a file named by the PoC receipt's
  `poc.evidence` changed (`evidence changed since the PoC receipt: <path>`) or
  is missing or unreadable (`evidence missing since the PoC receipt: <path>`).

A save:

- `PUT` needs an `Origin` header that matches `Host` (`403` otherwise) and one
  of `If-Match: "<sha256>"` of the version that was read, or `If-None-Match: *`
  for a new file (`428` with neither, `400` with both).
- With `If-Match` it replaces a file that `write` marks. It never creates one.
- A top-level text file is saved as before, even when it is also an attachment
  target and whatever `history.track` is.
- A file below the top level is an attached target. It keeps every limit of a
  top-level save and also needs a link under `attachments/` that names it
  directly, with no other link on the way and inside the finding. If the target
  is untracked or changed since the last commit, the server first commits the
  original (`history: keep <path> before a web save`, body `kind: history`,
  `finding: <ref>`, `by: <name>`, `files: <path>`, `via: web`). A failed keep
  answers `409` and writes nothing; a repository that is busy or cannot be
  locked answers `503`. Then the saved file is committed alone with
  `files: <path>`, `by: <name>` and `via: web`.
- With `If-None-Match: *` it creates one kind of file, a video brief:
  `.scratch/video/feedback/<NN>.md`, the user's comments on the video. `NN` is
  two digits, `01` to `99`. Any other path is `403`. A number that is taken is
  `412`, so try the next one. A brief that exists is read only. No video file
  changes.
- The body is the whole file: UTF-8 without NUL bytes (`422`), at most 1 MiB
  (`413`). It is stored byte for byte; the file keeps its permissions.
- `200` (replaced) or `201` (new) answers `{"sha256","committed"}` with `ETag`.
  `412` means nothing was written; its `sha256` is the server's copy, or `null`
  when the file is gone. `503` means another writer holds the finding.
- The saved file alone is committed to the finding's repository, with `via: web`
  and the saving account's name as `by: <name>` in the message; other changes
  stay as they are. A reviewer may save only `FORM.md` or `NOTES.md` of an
  assigned finding and cannot create a new brief (`403`). `committed` is `false` with
  `commit_error` when the file was saved but not committed, for example because
  the finding's `.gitignore` leaves it out (with the default `history.track`
  it lets in only `FORM.md` and `NOTES.md`) or a commit of the server held the
  repository for too long. So a new brief is committed only with
  `history.track=documents`.

Rebuilding the evidence zip:

- `POST /api/findings/<platform>/<handle>/<slug>/evidence-zip` builds
  `.scratch/<slug>-evidence.zip` and `.scratch/<slug>-evidence.zip.sha256` from
  `.scratch/evidence/` as `package_evidence` does, under the record lock.
  It needs an admin session and an `Origin` header that matches `Host` (`401`,
  `403` without it); a reviewer session answers `403`.
- It answers `200` with `{"path","size","sha256"}`; `404` when the finding
  folder or `.scratch/evidence/` is missing; `409` when a link leads the
  evidence folder out of the finding or when the zip or `.sha256` path is a
  link; `413` when the zip would be over 256 MiB; `503` when another writer
  holds the finding. It opens the folders through handles without following
  links, so a folder swapped for a link while it runs is not read or written
  through, and it writes nothing else and commits nothing.

Limits:

- `check_finding`, and so the page, does not read an attachment that leads
  outside the finding; a B8 warning names it.
- `/review` has no evidence zip check and no PoC verdict. It warns (`EVIDENCE`)
  when a PoC receipt evidence file changed, is missing or is unreadable.

#### Campaigns, budgets, machines and plugin routes

Campaigns, budgets and machine state are durable in `store.db` (schema v10).
The `/api/campaigns`, `/api/budgets`, `/api/machines` and `/api/requests` routes are admin-only:
they need the admin web session cookie (a reviewer gets `403` and no cookie is
`401`), and a present `Origin` on a mutation (`POST`, `PUT` or `DELETE`) must
match `Host`. They use the usual
`{"error":"..."}` errors, UTC `YYYY-MM-DDTHH:MM:SSZ` timestamps and list shape
`{"count","total","<items>"}` with `limit`/`offset`. The `/plugin/*` routes use
the bearer token only, as described under HTTP endpoint above, and refuse an
`Origin` header.

**Budgets (admin only).** Standing fleet settings survive between campaigns;
counts restart with each campaign.

| Route | Request | Answer |
| --- | --- | --- |
| `GET /api/budgets` | | the stored settings object; defaults `fleet:{}`, `machines:{}`, `warn_grace:{percent:120,seconds:300}` |
| `POST /api/budgets` | the whole settings object | `200` the saved object; replacing the object leaves out any budget it omits |

```json
{
  "fleet": {
    "time_seconds": {"limit": 14400, "mode": "warn"},
    "tokens": {"limit": 5000000, "mode": "warn"},
    "findings": {"limit": 3, "mode": "soft", "min_severity": "high", "counts_from": "poc_verified"}
  },
  "machines": {
    "hunt-box-1": {
      "tokens": {"limit": 2000000, "mode": "warn"},
      "subagents": {"limit": 4}
    }
  },
  "warn_grace": {"percent": 120, "seconds": 300}
}
```

Every budget is optional and has a positive integer `limit`. `mode` is `warn`,
`soft` or `force` (default `warn` for time and tokens, `soft` for findings);
`subagents` has no `mode` and is per-machine only. A fleet `subagents` budget
answers `400`, `GET` never returns one, and a stored one from an older server is
ignored and dropped on the next save. A findings budget may filter by
`min_severity` or `min_price_usd`, not both; `counts_from` defaults to
`poc_verified`. `warn_grace.percent` is at least 100 and `warn_grace.seconds`
is at least 0. Bad shapes answer `400`. A change applies to the running
campaign at once, and a changed budget that now finds usage below its new limit
(or is removed) clears its stored stop; when that clears the last fleet stop, a
stopped campaign goes back to running by itself.

**Campaigns (admin only).**

| Route | Does |
| --- | --- |
| `GET /api/campaigns` | list, newest first; each item is the campaign object; `limit`/`offset` |
| `POST /api/campaigns` | create a `prepared` campaign (`201`); a second prepared one is `409` |
| `GET /api/campaigns/<id>` | campaign, usage, limits, stops, findings, grants |
| `POST /api/campaigns/<id>/grants/<grant>/revoke` | revoke an allow-for-campaign grant (`204`) |
| `POST /api/campaigns/<id>` | change `instruction`, `targets`, `permission_timeout_minutes`; while `prepared` also `programs` and `coordinator_machine` (`409` otherwise) |
| `DELETE /api/campaigns/<id>` | discard a `prepared` campaign (`204`, `409` otherwise) |
| `POST /api/campaigns/<id>/start` | start the prepared campaign; `409` while another is running |
| `POST /api/campaigns/<id>/stop` | fleet admin stop; body `{"mode":"force"}` (default) |
| `POST /api/campaigns/<id>/resume` | clear the admin stop and any budget stop whose usage is under its limit; a remaining fleet stop answers `409` with the reason |
| `GET /api/requests?status=pending` | pending permissions, questions and needs-you requests with the Overview `total`; `limit`/`offset` |
| `POST /api/requests/<id>/decision` | decide one (`approve_once`, `approve_campaign`, `answer`, `done`, `refuse` with an optional message); a repeat of the same decision answers `200` with `"deduplicated": true`, a different or late one is `409` |

A campaign is `prepared`, `running`, `stopped` or `ended`. At most one is
prepared and at most one is running or stopped. Starting the prepared one ends
a stopped one; a fleet stop (any cause) sets `stopped`, a machine stop leaves
the status alone. A `null` coordinator makes the server pick a random machine
among those that are healthy, not excluded, not stopped and have a subagent
cap at start and store it; no such machine is `409`. A named coordinator must
be an existing machine (`400` at create or update if unknown), must be healthy,
not excluded, not stopped and have a subagent cap at start (`409` otherwise).
While a campaign is `running`, the server moves the coordinator to another
eligible machine (healthy, not excluded, not stopped, with a subagent cap) when
the current coordinator has been unhealthy for 10 minutes; exclusion alone does
not move it, and a machine that is both excluded and unhealthy for 10 minutes
does.
Only the running server moves a coordinator (a local read of the store does
not), and server downtime does not count as machine silence: the unhealthy
clock starts no earlier than the server's start. The move keeps `started_at`,
joins the new coordinator, and leaves the old machine joined as a foreman. If
no eligible machine exists, the coordinator stays until one is available. A
`stopped` campaign does not move; resuming it lets the next server request
move it if the coordinator is still unhealthy. The web page sees the move as
the new `coordinator_machine` on the campaign and `assignment.coordinator`
true for the new machine and false for the old one on `GET /api/machines`. The
campaign object is:

```json
{
  "id": "c-3",
  "status": "running",
  "programs": ["example-platform/example-program"],
  "instruction": "Look at the export features.",
  "targets": ["app.example.com"],
  "coordinator_machine": "hunt-box-1",
  "permission_timeout_minutes": 30,
  "created_at": "2026-01-05T09:50:00Z",
  "started_at": "2026-01-05T10:00:00Z",
  "ended_at": null
}
```

`GET /api/campaigns/<id>` answers `campaign`, `usage`
(`fleet` and per-machine `time_seconds`, `tokens`, `findings`, `subagents`),
`limits` (one entry per configured budget, with `scope`, optional `machine`,
`budget`, `limit`, `used`, and `mode` except for `subagents`), `stops`,
`findings` (the refs counted by the fleet findings budget, or by the default
rule when no fleet findings budget exists) and `grants` (allow-for-campaign
grants `{"id","tool","target","created_at"}`; a target is shown redacted, while
matching uses the hash of the raw target). There is no `waiting` field; a
machine's model or quota stop is read from `GET /api/machines`. A campaign stop
is `{"scope","machine"?,"cause","budget"?,"mode","since","interrupt"}`;
`cause` is `budget` or `admin` (admin has no `budget`). `interrupt` is true for
`force`, or for `warn` at `warn_grace.percent` of the budget or
`warn_grace.seconds` after the stop's `since`.

**Budget rules.** There is one budget evaluation path for check-in, slots and
the web:

- Tokens sum only sessions whose latest check-in report has `counts: true`; the
  plugin sets that flag. The server keeps the highest value of each token field
  per session (a lower or repeated report never lowers it), sums `input`,
  `output`, `reasoning` and `cache_write`, and never counts `cache_read`.
- Time is wall time from the campaign start (machine: from when it joined),
  including stopped time. Raising a time budget only resumes once the new limit
  is above time already passed.
- Findings count when a campaign session (machine: a session on that machine)
  reported the ref, when the finding first reached `counts_from` no earlier than
  the start (machine: join) according to the store's `finding_set` events, and
  when it passes the budget filter: current `min_severity`, or a resolved price
  whose `band.low` is at least `min_price_usd`. Creating a finding emits
  `finding_set` with `state_from: null` and `state_to` the initial state (on
  every creation path, including import), so a finding created at or above
  `counts_from` during the campaign counts. A finding with no resolved price
  does not count towards a price filter. Once counted, a later state change does
  not remove it; a later severity or price change does move the count.
- A budget function stores a budget stop the first time it sees a limit reached,
  so a later drop in the count does not resume by itself. A budget change that
  puts usage under the new limit removes the stop; `resume` also removes budget
  stops whose usage is now under their limit (for example after a severity was
  lowered). The check-in `stop` is the strictest applicable stop for that
  machine (fleet and machine budgets): interrupt now, then `warn`, then `soft`.
- Subagent budgets count the hunting-pipeline subagents (hunters, PoC, setup,
  video, drafting and their reviewers, plus a scout run by the coordinator);
  coordinator, foreman (the `orchestrator` role) and review desk sessions are
  not counted. The plugin expresses this with the session
  `counts` flag, and a session entry without `counts` is a `400`. The machine
  subagent cap is the only cap; the plugin asks for a slot only for a subagent
  that counts and keeps the machine's cap filled. A machine with no subagent
  cap gets no new work. Slots are machine capped, expire 90 s after the last
  renewal (listing the slot in `check-in.slots` renews it), a `DELETE` frees
  one, and a new `boot_id` frees the machine's slots (reporting them in
  `gone_slots` next time).

**Machines (admin only).** `GET /api/machines` lists `name`, `healthy`,
`problems` (`no_check_in`, `version`, `workspace`, `model`, `context_watch`),
`last_check_in`, `zb_version`, `auto_accept`, `excluded`, `subagent_cap`
(number or `null`), `work_blocked` (`null`, `unhealthy`, `excluded`, `model`,
`quota` or `no_subagent_cap`), `model` (chosen `ModelRef` or `null`),
`current_model` (reported `ModelRef` or `null`), `models` (reported `ModelRef`
list), `stop` (`null` or `{"reason":"model"|"quota","since","detail"}`),
`assignment` (`{"coordinator","orchestrator"}`) and `warnings` (`kind`
`woken_without_work` or `gave_up`; the plugin reports `gave_up` when it gave up
keeping the machine's subagent cap filled after repeated failed nudges to the
foreman). A `ModelRef` is
`{"providerID","id","variant"?}`. `healthy` and `problems` are health only;
`work_blocked` is the first of `unhealthy`, `excluded`, a `model`/`quota`
stop, `no_subagent_cap` that applies. A machine is healthy when it checked in
within 120 s, its `zb_version` has the server's major/minor version, and its
readiness reports `workspace`, `model` and `context_watch` all true. An
unhealthy machine frees its slots in `check-in.slots` and gets no work
(`campaign.assignment: null` if it has joined the live campaign, otherwise
`campaign: null`); it does not join while unhealthy. `POST /api/machines/<name>`
takes `{"auto_accept": true|false}`, `{"excluded": true|false}`,
`{"model": ModelRef|null}` and/or `{"resume": true}` (any one or more) and
answers the machine object; `auto_accept` and `excluded` default off. A `model`
must be one the machine reported in `models`, otherwise `400`; `null` clears
the chosen model. Setting a model different from the chosen one clears the
machine stop; setting the same one does not. `resume: true` clears the machine
stop and is idempotent when not stopped. Unknown machines answer `404` for
`model` and `resume` (`auto_accept`/`excluded` may still create a row). Nothing
clears a machine stop by itself.

A machine with no subagent cap (no budget entry, or an entry without
`subagents`) gets no new work: it is never picked as coordinator, a named
coordinator without a cap answers `409` at start, check-in answers
`campaign.assignment: null` (or `campaign: null` if it has not joined), and a
slot request answers `{"granted": false, "reason": "no_cap"}`. Running slots
and subagents are left to finish; removing a cap mid-campaign does not free
held slots or stop the campaign.

A machine `model` or `quota` stop is set by the plugin's check-in `model_error`
and lasts until an admin changes the model or sends `resume: true`. It leaves
the campaign `running`, is never picked as coordinator (a named stopped
coordinator answers `409` at start), gets no new work (`campaign.assignment:
null` if joined, otherwise `campaign: null`), and a slot request answers
`{"granted": false, "reason": "stopped"}`. Held slots are neither released nor
renewed; they expire on their own. A stop wins over unhealthy: a machine that
is both stopped and unhealthy keeps its held slots (they are not released) and
does not renew them, so they run out on their own. The server remembers the
error id that set a cleared stop and ignores later reports with that id, so a
stale report cannot undo a resume or model change.

An excluded machine is a standing setting kept across campaigns. It is never
picked as coordinator and a named excluded coordinator answers `409` at start.
It gets no new work like an unhealthy machine (`campaign: null` until it has
joined, then `assignment: null` with `stop` and `limits` as usual), but unlike
an unhealthy machine its held slots stay and keep renewing; a new slot request
answers `{"granted": false, "reason": "excluded"}`. The slot checks run in
order: a stopped campaign answers `stopped`, then a coordinator-role session on
a machine that is no longer the coordinator answers `not_coordinator`, then an
applicable or machine stop answers `stopped` (so a stale coordinator with a
stop answers `not_coordinator`, not `stopped` or `excluded`). An excluded
machine that also checks in unhealthy still keeps and renews its held slots, a
repeated PUT for a held slot is still granted, and a new slot answers
`excluded` rather than `unhealthy` because exclusion is the standing setting.

**Plugin routes.** These use the bearer token (`Authorization: Bearer ...`)
like `/files/`, not the web session, and refuse any `Origin` header with `403`.

`POST /plugin/check-in` accepts:

```json
{
  "api": 1,
  "machine": "hunt-box-1",
  "boot_id": "b-7f3a",
  "zb_version": "9.9.9",
  "ready": {"workspace": true, "model": true, "context_watch": true},
  "campaign": "c-3",
  "sessions": [
    {"session": "ses_a1", "parent": null, "role": "hunter", "state": "running", "counts": true,
     "tokens": {"input": 400000, "output": 60000, "reasoning": 20000, "cache_read": 900000, "cache_write": 50000}}
  ],
  "slots": ["s-ses_a1-call_9"],
  "findings": ["example-platform/example-program/idor-export"],
  "models": [{"providerID": "example-provider", "id": "example-model-a"}],
  "current_model": {"providerID": "example-provider", "id": "example-model-a"},
  "model_error": null,
  "quota_wait_until": null,
  "warnings": [{"kind": "woken_without_work", "session": "ses_a1", "at": "2026-01-05T11:00:00Z"}],
  "applied": []
}
```

It answers the campaign this machine has work for (or `null`), the chosen
`model` (`ModelRef` or `null`), the strictest `stop` for the machine (or
`null`), `limits` for the fleet and this machine, `warn_grace`, `auto_accept`,
`gone_slots` for listed slots the server no longer holds, `open_requests` (this
machine's pending `{"id","kind","task"}` items), and `decisions`
(`{"id","outcome"}` plus `message`, `task` or `answers` where they apply),
repeated until the plugin lists the id in `applied`. `campaign` carries
`assignment` (`coordinator` and `orchestrator`), `task_label`
(`campaign=<id>`), `joined_at` and `permission_timeout_minutes` (the
campaign's permission timeout, default 30). After a coordinator move, the old
coordinator's check-in answers `assignment.coordinator: false` (it stays
joined as a foreman) and the new coordinator's answers `true`. An unhealthy
machine frees its slots and
lists them in `gone_slots`: if it has joined the live campaign it still gets
`campaign` (with its status), `stop` and `limits`, with
`campaign.assignment: null`; if it has not joined, `campaign` is `null` and it
does not join while unhealthy. An excluded machine answers the same way but its
held slots stay and keep renewing. A machine with no subagent cap answers the
same way as an excluded machine for work (no assignment, no join) and its held
slots stay and keep renewing; a new slot answers `no_cap`. A machine `model` or
`quota` stop answers `stop`
as `{"scope":"machine","machine":"<name>","cause":"model"|"quota","mode":"force","since":"...","interrupt":true}`
(no `budget`), wins over any campaign stop, and is returned even when the
machine has no campaign; `campaign.assignment` is `null` if it has joined, and
its held slots are neither released nor renewed (they expire on their own). A
`model_error` report sets that stop unless the machine already has one or the
error `id` was cleared by a resume or model change; the server remembers
cleared ids and ignores later reports with them. `quota_wait_until` is accepted
and ignored. An unsupported `api` is `409`, records the machine's `version`
problem and frees its slots; every session needs `counts`. The required fields
are `api`, `machine`, each session's `session` and `counts`; every other
top-level field is optional and accepts `null` as absent (`sessions`, `slots`,
`findings`, `models`, `applied` as empty lists; `campaign`, `boot_id`,
`zb_version`, `current_model`, `model_error`, `quota_wait_until` as null). A
session's `parent`, `role`, `state` and `tokens` accept `null` as absent
(`role`/`state` keep their stored value after the first report; `tokens` stay
at zero). `applied` lists decided or expired request ids the plugin has
handled. `machine`, `boot_id`, `campaign`, `zb_version`, each `ModelRef` field
(`providerID`, `id`, `variant`), `model_error.id`, each session's `session`,
`parent`, `role` and `state`, and each `slots`, `findings` and `applied` entry
are capped at 1 KiB; the `sessions`, `slots`, `findings`, `models`, `applied`
and `warnings` lists at 4096 entries; each warning entry and
`model_error.detail` at 16 KiB; over-limit input answers `400`.
A new `boot_id` (including the first one) frees that machine's slots and marks
its older pending permissions and questions `stale`; `needs_you` stays.
Sessions
reported when the machine has no campaign are stored outside any campaign and
replaced on its next check-in. The plugin lists only sessions that are new or
changed since the last successful check-in that carried them, at most 4096 per
check-in (roots and running sessions first); it sends every session again after
a failed check-in, a campaign change, every 5 minutes and after a restart. A
session counts as sent only when the check-in succeeded for the campaign it was
sent for and the session did not change in flight; an ended session is marked
reported only after a check-in carried its `ended` state. Every write is safe
to repeat: sessions merge by maximum token fields and the latest
`counts`/role/state, findings dedupe by ref, and listing slots renews them.

`PUT /plugin/slots/<slot>` takes
`{"campaign":"c-3","machine":"hunt-box-1","session":"ses_a1"}` and answers
`{"granted":true,"expires_at":"..."}` or
`{"granted":false,"reason":"machine_cap"|"no_cap"|"stopped"|"unhealthy"|"excluded"|"not_coordinator"}`.
The plugin chooses the slot id, so repeating the same id returns the same
grant without taking another slot; the refusal checks run before a repeat is
granted, in this order: a stopped campaign answers `stopped`, then a
coordinator-role session on a machine that is no longer the campaign
coordinator answers `not_coordinator`, then an applicable stop or machine
model/quota stop answers `stopped`, then an unhealthy machine, an excluded
machine (for a new slot), a machine without a subagent cap (`no_cap`) or a
reached cap refuses.
`DELETE /plugin/slots/<slot>` frees it (`204`; repeating is safe).

`PUT /plugin/requests/<id>` takes a permission, question or needs-you request
(`id` is `r-<machine>-<OpenCode id>`):

```json
{"campaign":"c-3","machine":"hunt-box-1","boot_id":"b-7f3a","session":"ses_b2",
 "kind":"permission","tool":"shell","target":"curl https://app.example.com/export",
 "detail":"Fetch the export file to check who owns it."}
```

The question kind takes `questions` (`header`, `question`, `options` with
`label`/`description`, `multiple`, `custom`); `needs_you` takes `detail` and an
optional board `task`. The server strips secrets using `secrets.rs` and redacts
`tool` the same way (a grant matches the exact `tool` and the SHA-256 of the raw
target). Truncation is decided from the raw length: `target` over 16 KiB and
`detail` over 4 KiB set `target_truncated`/`detail_truncated`; the stored text
is the redacted text cut to the limit when it is still over the limit, or the
full redacted text when redaction shrinks it under the limit. A raw value under
the limit is kept in full even when redaction makes the stored text longer than
the limit. A permission whose target is truncated cannot be approved (`409`).
It lists `target_truncated`, `target_redacted`, `detail_truncated` and
`detail_redacted`. Other untrusted text (`question` fields, option labels and
descriptions, decision `message`, each answer string, `tool`, `task`) is capped
at 16 KiB, ids (`request id`, `campaign`, `machine`, `boot_id`, `session`,
`slot`) at 1 KiB, and lists (64 questions, 256 options and 256 answers);
over-limit input answers `400` and is not truncated. Question answers are
checked only for one list per question, non-empty strings, and exactly one for
a single-select; option labels are not matched. A `needs_you` request's
`detail` must not be blank. A permission that matches a campaign grant is
answered `status: decided, outcome: approved_campaign` at once; otherwise it
waits with a deadline (the campaign's permission timeout; a question has one
too, `needs_you` has `deadline: null`).
Repeating an id returns the stored request. A request from a coordinator-role
session on a machine that is no longer the campaign coordinator is refused
`409`. `DELETE /plugin/requests/<id>` marks a waiting request `withdrawn`.

`POST /api/requests/<id>/decision` accepts `approve_once`, `approve_campaign`,
`refuse` (`message` optional), `answer` (`answers`, one non-empty list per
question; single-select takes exactly one) and `done` (`message` optional).
`approve_campaign` creates a campaign grant; revoking it stops future matches.
A refusal or permission timeout closes every other pending permission of the
same campaign, machine and session as `decided` / `refused_with_other`.
Expiry is judged on check-in, web read and decision; a permission is `expired`
(outcome `expired`) and a question too. When a campaign ends its pending
requests become `stale`. Pending lists sort by deadline, requests without one
last; stale lists sort newest first. Decisions reach the machine in
`decisions` until it lists the id in `applied`; a `needs_you` decision carries
its `task`.

`zb serve` sends one background Discord message per new pending request when
`server.origin` and a 0600 webhook file are set (`server.webhook_file`,
`ZUBUG_SERVE_WEBHOOK_FILE`, `DISCORD_NOTIFY_SECRETS_FILE` or the default
`<config dir>/secrets/discord/notify.key`). Delivery is best effort: at most
four sends run at once, a send beyond that is dropped with a log line (never
the webhook URL), and request handling never waits on it. The message is only
`A request is waiting` plus `<server.origin>/permissions`; the webhook URL is
never logged or returned. No outgoing request is made when either is unset.

### Web accounts and reviewers

These screens are in the browser UI at `/`; the routes above are what they
call. Deployment, first start and a lost admin password are in
[deploy/zb-serve/README.md](../deploy/zb-serve/README.md).

There is one admin account, `admin`, and any number of reviewer accounts.

**Sign in.** On the first visit the page sets the password for the `admin`
account (at least 8 characters; **Password**, **Confirm password**, then
**Set password**). After that the login form asks for **Name** and
**Password**. Leave
**Name** empty to sign in as `admin`, or enter a reviewer's name. A wrong name,
a wrong password and a disabled account show the same error.

**Settings → Your password** (any signed-in account). Enter **Current
password**, **New password** and **Confirm new password**, then **Change
password**. Your other open sessions are signed out; this browser stays
signed in. **Settings → Session** has **Log out**, which ends this browser
session and leaves the password unchanged.

**Settings → Accounts** (admin only). The list shows every account with its
role; a disabled account also has a `disabled` badge. The `admin` row has no
controls: use **Your password** to change it. Each reviewer row has:

- **Disable** (or **Enable** when disabled): disabling signs the reviewer out
  at once, stops further sign-in and keeps the name in the history.
- **Set new password**: type a **New password**, then **Save password**. This
  replaces the reviewer's password and ends their sessions.
- **Add a reviewer**: enter a **Name** and a **First password**, then
  **Create reviewer**. Names must be 1 to 32 lowercase letters, digits, hyphens
  or underscores, starting with a letter or digit; `admin`, `operator` and
  `agent` answer **That name is taken.**

**Campaigns, Machines and Permissions** (admin only). **Campaigns** lists the
running or stopped one first, then the prepared one and past ones, with
**Start**, **Stop**/**Resume** and **Discard** as the state allows; its detail
edits instruction, targets and permission timeout and, while prepared,
programs and coordinator, and shows stops, limits, counted findings
and grants with **Revoke**. **Budgets** edits the fleet and per-machine budgets
and warn grace as one object. **Machines** shows a card per machine with its
name, health badges, a warning badge per warning kind (`woken without work`,
`gave up`), check-in line, a one-line stop reason and **Configure**;
the dialog has the model picker (the models it reported plus **Machine
default**), the model in use when it differs from the chosen one, **Auto
accept** (which asks to confirm when turned on), **Excluded** (which applies at
once), the full switch, stop and warning text (each warning with its session
and time), and **Resume** when stopped; each switch sends only its own field.
**Permissions** lists the admin's waiting permissions, questions and needs-you
requests, then the newest 20 stale requests, marked `stale` with no actions;
the pending count on its nav item and in the Overview strip leaves stale out;
a decision disables its card, a 409 shows the server's
error on that card, and request text is plain text with hidden characters
spelled out. A reviewer never sees or calls these screens.

**Finding page → Reviewers** (admin only). The box lists active assignments
with **Take back** on each; **Assign a reviewer** picks an enabled reviewer,
then **Assign**. Taking one back ends access from the next request and keeps
a short **History** of past assignments. With none assigned, the box shows
**No reviewers are assigned.**

**What a reviewer sees and edits.** A reviewer's browser has only **My
findings** and **Settings**. **My findings** lists the assigned findings; an
unassigned or taken-back finding shows **This finding is no longer assigned
to you.** On an assigned finding a reviewer can read the form, notes, files,
video and review checks, and edit only `FORM.md` and `NOTES.md` (**Edit**,
**Save**). The other pages, the Ask panel, evidence zip rebuild, video
feedback, new video briefs, MCP token reset and the Accounts and Reviewers
boxes are hidden and refused. A reviewer's **Settings** has only **Your
password** and **Session**.

`GET /api/auth/check` is for a reverse proxy. The proxy asks it, with the
caller's headers, before it passes a request on to another service. It
says whether the caller is let in, and as what. The first matching line decides:

| The request has | Answer |
| --- | --- |
| an `Origin` header that is not the own host (`null` included) | `403` |
| a valid bearer token | `200`, empty body, `X-ZuBug-Role: agent` |
| a wrong bearer token, even with a valid cookie | `401` |
| a valid admin `zb_session` cookie | `200`, empty body, `X-ZuBug-Role: operator` |
| a valid reviewer `zb_session` cookie | `403` |
| anything else | `401` |

It needs no session to be called. It creates and extends no session and sets
no cookie. Every answer is `Cache-Control: no-store`.

If you run the proxy:

- Trust only this answer for the role.
- Remove any `X-ZuBug-Role` header sent by the client before you ask.
- Pass the caller's `Host` and `Origin` on unchanged. Otherwise requests from
  the web app's own pages get `403`.

The compose file in `deploy/zb-serve/` runs such a proxy, with the Agent Board
at `/board/`. See `deploy/zb-serve/README.md`. A TLS proxy in front of it must
keep the original `Host`.

State-changing `/api/*` methods (`POST`, `PUT`, `DELETE`) additionally require
a present `Origin` header to match `Host` (`403` otherwise); no CORS
headers are emitted. `POST /api/settings/mcp-token` (admin session required;
a reviewer gets `403`) generates a new MCP bearer token, writes it atomically
to the configured
token file (mode `0600`), returns it once in JSON with
`Cache-Control: no-store`, and swaps the in-memory token hash; the token
value is never logged or stored in auth.db (only an audit timestamp is
recorded).

Bounds: 32 KiB request head, 1 MiB request body (48 MiB on `POST /mcp`, for
snapshot capture payloads), 30 s read/write timeout,
64 concurrent requests, 128 concurrent SSE streams and 64 concurrent file
transfers (`503` beyond each; streams and transfers have their own budgets so
they cannot starve requests), 15 s SSE keepalive, and
`SIGINT`/`SIGTERM` shut the listener and streams down with exit 0. Errors
are JSON-RPC errors; a malformed body is `-32700`, an oversized one is
HTTP `413`.

The same listener serves finding repos over git smart HTTP: `GET
/git/<ref>/info/refs?service=git-upload-pack` advertises refs and `POST
/git/<ref>/git-upload-pack` serves clone/fetch; the `git-receive-pack`
pair serves push. `<ref>` is a finding ref (slug or
`platform/handle/slug`) resolved in the served store, and only a finding
that already has a git repo is served. Before receive-pack the endpoint
re-applies `receive.denyCurrentBranch=updateInstead`, so a push updates the
finding's working tree exactly like `create_finding` configured it, and
the `.gitignore` is unchanged. A push is refused while the server's working
tree has a change that is not committed. A push can also add files that the
ignore rules leave out.

With `history.track=documents` a clone holds the documents too, evidence
included. The server commits on its own, so a clone can fall behind without
anyone committing: pull, then push. The store repository is not served.

A new finding has a creation commit, so two pushes can be refused before the
first `commit_finding`:

- `non-fast-forward`, when both machines ran `create_finding` for the same finding:
  each has its own creation commit. Run `git pull --rebase host main`, then push.
  If the titles differ, the pull stops on `NOTES.md`, and if `history.track`
  differs, on `.gitignore`: edit that file, `git add` it, `git rebase
  --continue`, then push.
- `Working directory has unstaged changes`, when the server's `NOTES.md` was
  edited since creation. On the server, run `commit_finding` with `kind:
  "notes"`. Then pull with `--rebase` and push again.

`zb finding remote <ref>` builds `<origin>/git/<platform>/<handle>/<slug>`:
`--url` wins, then `server.origin` (http or https, optional path prefix),
then `server.bind`/`server.port` (a wildcard bind prints loopback). Clone or
add that URL as a git remote and fetch or push with the saved credential
(`zb auth login --url <origin>`), adding the credential helper to the repo:
`git config --local --add credential.helper '!zb auth git-credential'` (use
the absolute path to `zb` if it is not on `PATH`). Example:

```bash
zb finding remote cache-poison --url http://hunt-host:8765
git clone http://hunt-host:8765/git/hackerone/acme/cache-poison   # manual: git asks; the token is the password
# non-interactive without zb auth: keep the header in a 0600 file, never in argv
# <config dir>/git-auth (~/.config/zubug/git-auth by default): [http] extraHeader = Authorization: Bearer <token>
git -c include.path="${ZUBUG_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/zubug}/git-auth" clone http://hunt-host:8765/git/hackerone/acme/cache-poison
```

A review workspace can be such a clone instead of a plain copy: it keeps
`.git`, so its edits reconcile with the canonical finding history. The
request bounds above still apply (the 1 MiB body cap limits pushes);
responses stream pack data without a length cap.

The client credential is separate from the server token. `zb auth login
--url <origin>` accepts http:// and https:// origins, reads the token from
stdin (a hidden prompt on a terminal, or `--token-file`), never from argv,
and saves it at mode `0600` under `<config dir>/credentials.json`
(`ZUBUG_CONFIG_DIR` > `$XDG_CONFIG_HOME/zubug` > `~/.config/zubug`; see
Runtime directories), one entry per origin (scheme, host and port). `zb auth status` reports the saved origins
(never the token) and `zb auth logout` removes one or all. The credential
file's directory is `0700`; the file is refused if it is group/other
readable.

`zb auth git-credential` is the CLI-only git credential helper: `get`
prints the saved token as the Basic password for a matching
`protocol`/`host` origin; `store` and `erase` are no-ops. Add it to a
finding repo's local git config as a multi-value `credential.helper` (see
above) so plain `git fetch`/`pull`/`push` use the saved credential without a
token in argv or config. Direct git without zb auth can prompt with the token
as the Basic password or use a `0600` include file carrying `Authorization:
Bearer <token>` as shown above.

`zb mcp connect --http http://127.0.0.1:8765` (or an `https://` URL; the
default port is 443 and the certificate and host name are verified against
the system trust store) registers the stdio proxy
with OpenCode instead of a direct server: the entry is
`{"type": "local", "command": [<this zb>, "mcp", "proxy", "--url",
"http://127.0.0.1:8765/mcp"], "timeout": {"execution": 180000}}`, and
`zb mcp proxy --url <url>` reads the saved credential for the URL's scheme,
host and port and forwards each
stdio message to the HTTP endpoint, streaming server notifications back.
An `http://` login is not used for an `https://` URL or the reverse, the
client never follows redirects (a 3xx is an error), and a wrong scheme,
host or port is refused. Plain `http://` remains supported with the same
behaviour as before. The OpenCode config therefore never contains the token.
The entry lands in the same project config
(`<workspace>/.opencode/opencode.json`) under the workspace's suffixed zb
name, like the local and `--remote` entries.
`zb mcp proxy` bounds each request to 120 s total across DNS resolution,
connect, write and read (a stalled or slow-dripping server fails on that
deadline, and the connect phase keeps its 5 s cap). A transport or HTTP
failure replies with a JSON-RPC error carrying the request's `id`
(string or number, never `null`); notifications get no reply.
Deployment-specific bind addresses belong in the
deployment's own store config, never in this repo.

### Tools, annotations, errors

Tools are organised by task, not one per CLI leaf. Each takes one flat
argument object, rejects unknown keys before anything runs, and runs the
matching `zb` leaves. `tools/list` carries every schema.

| Toolset | Tools |
|---|---|
| `default` | read: `get_record`, `list_records`, `list_snapshots`, `read_snapshot`, `list_findings`, `search_records`, `read_artifact`, `check_finding`, `get_path`, `get_status`, `score_cvss`, `check_repo`; write: `add_ledger_entry`, `run_gate`, `fetch_policy`, `add_hunt`, `update_hunt`, `create_finding`, `update_finding`, `attach_file`, `commit_finding` |
| `stages` | `set_report`, `set_compliance`, `set_poc`, `set_receipt`, `set_video`, `render_stages`, `package_evidence` |
| `wiki` | `read_wiki`, `add_wiki_note` |
| `ops` | `review_findings`, `get_finding_stats`, `record_notify`, `plan_gc`, `register_gc` |
| `admin` | `add_platform`, `add_vendor`, `add_program`, `update_vendor`, `update_program`, `set_config`, `run_doctor`, `get_config`, `get_workspace`, `get_auth_status`, `pull_wiki`, `delete_wiki_note` |
| `programs` | `add_program`, `update_program` (also in `admin`) plus `save_snapshot`, `fetch_snapshot` (program page snapshots) |
| `presence` | `report_presence`, `poll_events` (called by the ZuBug plugin) |
| `fleet` | `list_machines`, `update_machine`, `get_budgets`, `set_budgets`, `list_campaigns`, `get_campaign`, `create_campaign`, `start_campaign`, `stop_campaign`, `resume_campaign`, `list_requests`, `decide_request` (only on `/admin/mcp`) |

A connection gets `default` unless it names others: `--toolsets LIST` or
`ZB_MCP_TOOLSETS` on stdio, `?toolsets=` over HTTP (comma-separated, or
`all`; naming sets drops `default`). `--read-only`, `ZB_MCP_READ_ONLY=true` or
`?read_only=true` keeps only the tools with `readOnlyHint: true`. An unknown
toolset or query parameter is an error. A tool outside the connection's scope
is neither listed nor callable. `fleet` is not part of `all` and is refused
on stdio and `/mcp`; `/admin/mcp` always serves exactly `fleet` (12 tools). `initialize` returns `instructions` that name
only listed tools. `check_finding` offers `check: "video"` only where
`ffmpeg` and `ffprobe` are on `PATH`.

Record references are `ref` and free text is `query`. List and search results
are `{total, items, next_offset}` pages that take `limit` (lists 50, search
20) and `offset`. `get_record`, `get_status`, `read_artifact`, `read_wiki`,
`read_snapshot`, `plan_gc` and `run_doctor` return long results in windows of
about 40,000 bytes, continued from a character `offset`. JSON results drop
nulls and internal keys. `search_records` with the default `scope: "prior"`
merges the ledger, every finding metadata field and hunt summaries, with the
three kinds taking turns.

These have no MCP tool: `file pull|push|status`, `gc dedup`, `gc sweep`, `finding migrate`,
`finding remote`, `init`, `import policies`,
`import records`, `workspace move`, `mcp connect`, `serve`, `mcp proxy`,
`auth login`, `auth logout`, `auth git-credential` and
`video record|frames|scan|fillcheck`: operator setup, credentials,
long-running processes and host-bound video work.

`readOnlyHint` marks reads. `destructiveHint: true` only for `fetch_policy`
and `delete_wiki_note`, which overwrite or delete.
`openWorldHint: true` only for `check_repo`, `fetch_policy`, `fetch_snapshot`,
`pull_wiki`, which reach the network. `idempotentHint: true` for `render_stages`,
`register_gc`, `update_vendor`, `set_config` and `report_presence`. There is
no server-side permission check beyond the connection's scope; see
Permissions below.

A CLI verdict is a result, not a tool error: `run_gate` (exit 2/3),
`check_repo` (1/2), `check_finding` with `check: "form"`, `run_doctor` and
`get_workspace` (1, with their report). Other failures come back as tool results with
`isError: true` and the CLI's stderr as text, not as JSON-RPC errors. Unknown
tools, unknown arguments and malformed `tools/call` params are JSON-RPC
`-32602`, unknown methods `-32601`, unparseable lines `-32700`.

Three behaviors deserve a second look:

- `run_gate` **writes** despite reading like a check: it records the verdict
  on the program (`gate` state and `checked_at`) and appends a `gate_check`
  event. It is annotated `readOnlyHint: false`,
  and `PASS`, `BLOCKED` and `RULED_OUT` are all results (a gate call that
  fails before any verdict, such as an unknown program, is a tool error).
- `check_finding` is read-only. With `check: "form"` it lints `FORM.md`
  (warnings B1/B2/B5-B9 plus generated stage-view drift B12/B13/B14/B18 plus
  video B21 (view drift, FORM-command mismatch, stale FORM pin); absent
  stage/video blocks warn nothing). Each warning is justified by one
  `- B<n>: <reason>` bullet under `## Lint justifications` in `NOTES.md`
  (bullets are consumed per code in warning order); justified warnings still
  print, and any unjustified warning fails the check, one line per warning.
- Stage records live in the finding record (`compliance`, `report`, `poc`,
  `draft_receipt`, `video`) and render to generated views under `.scratch/stages/`
  (`10_HUNTER_COMPLIANCE.md`, `10_HUNTER_REPORT.md`, `30_POC.md`,
  `30_POC_RECEIPT.md`, `40_VIDEO_SCRIPT.md`, `40_VIDEO_RECEIPT.md`, and
  `.scratch/video/video-commands.txt`). Write them only through
  `set_compliance`, `set_report`, `set_poc`, `set_receipt` and `set_video`;
  every write re-renders its view and updates the block's
  `view_sha256`. `render_stages` re-renders
  all present views. PoC and report views saved by zb up to 0.6 stay valid while
  the record is unchanged: `zb doctor` accepts their `view_sha256`, and
  `check_finding` B12 and B14 accept the files. `render_stages` replaces
  them. Up to 0.6 the PoC view and receipt had the checklist inside Steps, and
  the report view listed the files of `<finding>/evidence` instead of
  `.scratch/evidence`. Files added to `.scratch/evidence` therefore do not make
  a 0.6 report view stale.
  Compliance stores version + rule numbers only (statuses
  `PASS`, `PASS_NOTE`, `FLAG`, `NA`); rule texts come from the versioned Rust
  registry (v1 = the 27 texts in `compliance-checklist.md`). The draft receipt
  stores judgment fields plus a snapshot captured at receipt time (FORM pin
  (`commit` when FORM is committed+clean, else `sha256`), title/body lengths,
  attachment hashes, gate state, scan outcome), so its view renders purely
  from the record and `view_sha256` is validator-checked like the other
  blocks; `check_finding` warns B18 only when the content of `FORM.md`
  differs from the pinned content, so committing unchanged text does not warn
  (the video FORM pin, B21, is compared the same way). The report view is the one D8 exception: it renders
  live finding-dir facts (FORM steps, evidence hashes), so
  `report.view_sha256` is enforced dir-aware (doctor errors, generic
  `update_finding` rejects an explicit forged hash, `check_finding` warns
  B14) instead of in the pure record validator.
- The video block (`video` in the finding record, written via `set_video`)
  renders `40_VIDEO_SCRIPT.md`, `.scratch/video/video-commands.txt`
  (`zb video record` directives; pane commands may contain `{rc}`) and
  `40_VIDEO_RECEIPT.md`. Run, run-fail and send commands are validated against
  FORM.md steps at write/generate time (scripted exceptions cover vendor
  entrypoints and every scripted-input form: interpreter invocations
  incl. basename paths, VAR=/env/sudo prefixes, and -c/-e/-m inline
  forms all require an exception); `check_finding` warns B21 on view drift or FORM-command
  mismatch. `check_finding` `check: "video"` is the B20
  surface and is not duplicated in `check_finding` `check: "form"`: it asserts 1920x1080,
  15 fps, h264, yuv420p, no audio, 20-60 s, size under 10000000 bytes, frame
  count == round(duration*15) within tolerance 1, a clean full ffmpeg
  decode, receipt duration/frame compares (tolerances 1 s / exact), and
  `POC.mp4` linking exactly to `.scratch/video/final.mp4`. Missing
  ffprobe/ffmpeg is a tool error, never a pass. The frame-count tolerance
  (±1 against round(duration×15)) and the ±1 s receipt-duration compare
  exist because ffprobe format duration is container duration — a
  300-frame 15 fps CFR clip reports 20.04 s — while the 20-60 s range,
  size bound, codec/pixel-format and decode checks stay exact.
  video-check also requires `.scratch/video/capture.log` (with a matching
  last `trim 0 <dur> take N` line) whenever `final.mp4` is present.
- Notify gate (message sending stays outside zb): `check_finding` `check: "notify"`
  (read-only) passes only when the finding state is
  post-PoC (`poc_verified`, `verified`, `draft` or `reportable`), the poc
  verdict is PASS, the latest video-review round (highest numeric dir under
  `.scratch/video/review/`; any `Verdict: ...` line in its `REVIEW.md`) is
  PASS, and the program event log has no prior notify event for this
  finding+round (exact-round matching only: roundless legacy events
  never block; when `data.finding` is present it must equal the full
  ref). Sequence:
  `check_finding` `check: "notify"` -> send via the notify plugin ->
  `record_notify`, which re-runs the gate and appends exactly one
  dedup notify event; a second record for the same round refuses.
  `sent: true` records a notification that already left (skips the gate, takes
  `round` or the latest video-review round) so an old ping is not resent;
  the duplicate check still applies.
### Permissions live in the client, not the server

A connection's toolsets bound what exists; restrict further where the client
enforces agent permissions: for ZuBug agents, the `permissions:` frontmatter
in `configs/agents/*.md`. An agent gets the zb tools its role needs and
nothing else: each file with a zb block starts it with a `zb*_*` deny, then
allows single tools. `zb mcp connect` registers the server as `zb-<hash>`, and
OpenCode matches a rule against `<server>_<tool>`, so rules are written
`zb*_<tool>` (no tool name is an `_`-suffix of another). Scout, for example,
allows its read tools plus `fetch_policy`, the snapshot tools (`list_snapshots`,
`read_snapshot`, `save_snapshot`, `fetch_snapshot`), and `add_program` and
`update_program`; the wildcard deny covers every write it does not list. Scout
also allows `huntbrowser_browser_*` for browsing and denies
`huntbrowser_browser_run_code_unsafe`; snapshots go through `fetch_snapshot`
(public or `login: true`), never `huntbrowser`. Every shipped agent denies
`huntbrowser_browser_run_code_unsafe` (the relay also refuses it):

```yaml
permissions:
  - action: zb*_*
    resource: "*"
    effect: deny
  - action: zb*_list_records
    resource: "*"
    effect: allow
  - action: zb*_fetch_policy
    resource: "*"
    effect: allow
  - action: zb*_list_snapshots
    resource: "*"
    effect: allow
  - action: zb*_read_snapshot
    resource: "*"
    effect: allow
  - action: zb*_save_snapshot
    resource: "*"
    effect: allow
  - action: zb*_fetch_snapshot
    resource: "*"
    effect: allow
  - action: zb*_add_program
    resource: "*"
    effect: allow
  - action: zb*_update_program
    resource: "*"
    effect: allow
  - action: huntbrowser_browser_*
    resource: "*"
    effect: allow
  - action: huntbrowser_browser_run_code_unsafe
    resource: "*"
    effect: deny
```

`zb mcp connect` also writes workspace default deny rules for the program and
snapshot write tools (`zb*_add_program`, `zb*_update_program`,
`zb*_save_snapshot` and `zb*_fetch_snapshot`) into the project
`.opencode/opencode.json` `permissions` array, keeping existing keys and rules.
OpenCode applies workspace rules before agent rules: scout's frontmatter allows
those four writes, every other shipped agent denies them, and built-in
agents such as `build` and `plan` stay denied. A hand-made agent with its own
wildcard `allow` can override the workspace rule; remove or narrow that rule if
only scout should write programs or snapshots.

Shell rules stay only where the MCP surface cannot go: CLI-only leaves
(`gc sweep`, `video record`, ...) and pipelines whose point is the pipe
(`| jq`, `| rg`, redirects, command substitution). `zb file` is CLI-only too:
hunter, poc, poc-video, video-review, drafter, critic and review-desk may run
`zb file *`; scout, research-synthesis and environment only `pull` and
`status`, and scout and research-synthesis deny `push`. environment may also run
`zb gc register`. The capture agents keep their `zb video` rules. The shell
denies (`zb init`, `zb config`, `zb import`) still close the CLI path, and
the `zb*_*` deny closes every MCP tool the agent does not allow, so neither
entry point widens what it may do.

The `zboard_*` tools come from the OpenCode plugin, not from the zb server, but
`zb*_*` matches their names too (`*` stands for any text, here `oard`). So an
agent with that deny has none of them unless a later rule allows them by name,
as `hunter`, `environment` and `poc-video` do. An agent file without the deny
that must not use them denies each by name (`review-desk.md`).

## OpenCode plugin (zubug)

`configs/plugins/zubug/` is an OpenCode v2 directory plugin. It runs inside
the agent process, where the MCP server cannot reach: it binds each session
to a ZuBug agent identity, pushes that agent's presence to the server, and
injects addressed server events into the session as notices. OpenCode
discovers it by path - the workspace links `.opencode/plugins` to
`<store>/configs/current/plugins` - so it loads from
`.opencode/plugins/zubug/` with no `opencode.json` entry. `index.ts` is
the shim OpenCode loads and `src/server.ts` is the plugin; it imports the
SDK for types only, so it runs and tests with no `node_modules`.

### Plugin configuration

There are no public plugin options: everything is environment or project
file. Project files live in the plugin project config dir:
`ZUBUG_PROJECT_CONFIG_DIR` when set and non-empty (absolute, `~` via
`HOME`, or relative to the project directory), otherwise
`<project>/.opencode/zubug/`, where the project is the session directory
canonicalized through `git rev-parse --git-common-dir` (every worktree of
one repository shares one config; a directory git cannot resolve is used as
given). There is no default server: unconfigured means "not configured",
never a baked-in host.

Precedence, highest first:

| Setting | 1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Server URL | `ZUBUG_SERVER_URL` env | `plugin.json` `url` | `config.env` `ZUBUG_SERVER_URL` | - |
| Token | `ZUBUG_TOKEN` env | `plugin.json` `token` | `config.env` `ZUBUG_TOKEN` | token file |
| Token file | `ZUBUG_TOKEN_FILE` env | `plugin.json` `tokenFile` | `config.env` `ZUBUG_TOKEN_FILE` | `<plugin project config dir>/token` |
| Memory URL | `ZUBUG_MEMORY_URL` env | `plugin.json` `memoryUrl` | `config.env` `ZUBUG_MEMORY_URL` | off |
| Memory agent token | `ZUBUG_MEMORY_TOKEN` env | `plugin.json` `memoryToken` | `config.env` `ZUBUG_MEMORY_TOKEN` | off |
| Memory summarizer token | `ZUBUG_MEMORY_SUMMARIZER_TOKEN` env | `plugin.json` `memorySummarizerToken` | `config.env` `ZUBUG_MEMORY_SUMMARIZER_TOKEN` | summaries off |

`plugin.json` is a JSON object and `config.env` is `KEY=VALUE` lines
(comments ignored, surrounding quotes stripped). The token file is read and
trimmed: a missing, unreadable or blank file means no token, and an
explicitly named token file never falls back to the default one. It is a
secret: keep it mode `0600` and gitignored.

Without these settings, `zb`'s own setup counts, so a machine that already
runs `zb mcp proxy` needs no extra file:

- **Server:** the `zb mcp proxy --url ...` entry that `zb mcp connect --http`
  writes to `<project>/.opencode/opencode.json` (`mcp.servers.zb-<hash>`). An
  `http://` or `https://` entry counts on the same rules. It
  counts only if no token or token file is set and a login is saved for it.
  Entries that name two servers, or a disabled entry, count for nothing.
- **Token:** the login of `zb auth login` for exactly the server's scheme, host
  and port, read from where `zb` keeps it (`ZUBUG_CONFIG_DIR`, else
  `XDG_CONFIG_HOME/zubug`, else `~/.config/zubug`, file `credentials.json`,
  mode 0600). Also used for an explicit server URL with no token setting.

A saved login never chooses the server. Anything missing or unreadable means
unconfigured, as before. Requests with a token do not follow redirects, and a saved login ignores
`HTTP_PROXY`, as `zb` does.

**This turns on more than the board:** presence, pause, agent control and
events start on such a machine too.

With a server configured, a session is called
`<role>-<8 hex of sha256(session id)>` on the board, in presence, events and
pause; the role is `ZB_AGENT_ID`, else the session's agent, else `agent`.
Without a server, or if the board cannot start, the name is `ZB_AGENT_ID`,
else `opencode-<8 hex>`. The identity is bound once per session and persisted.
Presence reports name the machine from `HOSTNAME` when set,
otherwise the kernel host name (the same order the `zb` CLI uses). The only
plugin options are private test seams (`_mcpFetch`, `_log`, `_events`)
that the test harness sets (and `_board` for the board tests); production passes
none.

A hunter workspace example ships with the package under
`configs/plugins/zubug/examples/hunter/`.

### Plugin state

`ctx.storage` key `zubug.state.v1`:

```json
{
  "sessions": { "<session id>": { "agent": "hunter/one", "project": "/work/ws", "last_active": 0 } },
  "agents": { "hunter/one": { "cursor": null, "wakes": 0, "notified": [] } }
}
```

`sessions` is the per-session identity binding: `last_active` (ms) picks
the newest session of an agent for notice injection and prunes entries idle
for 7 days. `agents` is the per-agent event state every session of that
agent shares: `cursor` is the acked event seq, `wakes` the wake budget
since the last user prompt, and `notified` the bounded (200) ring of
injected seqs that keeps a redelivery from being injected twice. Malformed
entries are dropped on load; failing storage leaves the plugin working in
memory. Presence state is runtime only and is not persisted.

### Plugin tools

- `zubug_whoami` - the session's agent, project, server URL with its source
  (`env`, `plugin.json`, `config.env` or `zb proxy entry`) and whether a token
  is configured, with where it came from. The token itself is never shown.

With a server configured it also has `zboard_task`, `zboard_tasks`,
`zboard_post`, `zboard_read` and `zboard_inbox` (next section). With memory
configured and a board task on one program, working agents also get
`zmemory_note` and `zmemory_recall`; the memory subagent gets `zmemory_due` and
`zmemory_summary`.

### Plugin board tools and notices

With no server configured there are no board tools and no request to
`/board/`. A server without a board answers each tool with what to do. The five
tools work on the hunt channels of the board at `/board/api` of the
configured server, with the plugin's token. Notices tell a session about its
threads, a claim about to end (the board's claim warning, or a third of a
shorter lease) or ran out, a task it made whose claim ran out, a block about to
end, and new ready tasks of a kind it waits for. A stopped subagent's notices go to the session that
started it, except a claim warning, which stays with the subagent; the parent
hears when the claim expires. When a subagent ends, the parent is told and
completes, fails or releases the task itself. At most 10 of them wake a session between two prompts; control notices have
their own 10. In a campaign, a session is woken at most 3 times without work; a
subagent call, a task create or claim, a board post or a user prompt resets the
count, and the plugin reports `woken_without_work` for a session at the limit.
A paused agent is
woken only by the claim and block warnings, and may read, renew and release (not `wake`
or `follow`). A board that cannot start is logged and stays off. A session
saved under an older name takes its board name, with its wake budget and
pause; events queued for the old name are still delivered. A session
with no claim, no open task of its own, no block it set still open and no wait
is no longer polled after an hour without a run (a subagent: once it stops).

A parent claims a task before starting a subagent and names its number in the
brief; the plugin ties the claim to the child and keeps the token in the
parent's state. The child may renew with a progress note, release early with a
handoff note, or let it expire; it cannot claim, create, complete, fail, block,
assign, cancel, reopen or unblock. It reads its task thread and posts in it and
its program channel, follows its task thread while tied, and asks its parent
for another task of the same program with `zboard_task action "request"`. One
program and one task per subagent; a task without a `program` label lets the
child hold only that task. The plugin renews a tied claim only while the child
runs or waits for an operator answer; a dead child or lost parent lets the
lease expire. In a campaign, a subagent call that names a claimed task records
it on the slot; a refused slot releases the pending claim quietly. In a
campaign, the coordinator may only create tasks and release tasks of its
campaign whose claim ran out; it cannot claim, renew, complete, fail, block,
unblock, reopen, assign or cancel.
The board times are read from `GET /board/api/zubug/settings` at start and every
5 minutes; no answer means the defaults. A block warns the session that blocked
it (else the task's creator) and ends on its own; `renew` extends it. A task
whose block ended is taken only by number.

The client, watcher and task actions are `lib/`, a copy of the Agent Board
plugin's folder pinned in `lib.json`: `python3 scripts/board-lib.py check`
compares it, `update <commit>` replaces it.

### Plugin memory

With `ZUBUG_MEMORY_URL` and `ZUBUG_MEMORY_TOKEN` set (env, `plugin.json` or
`config.env`; unset means off), the plugin keeps per-program memory through the
optional optmem service (see `deploy/zb-serve/README.md`). A session gets the
memory of the program labelled on its board task; a subagent gets the program
of the nearest ancestor holding a task; a session on more than one program gets
nothing automatically. The plugin picks the store (`<platform>/<handle>`), the
model cannot.

On every `context`, `compaction` and `generate` model request, one program's
memory view (`/view`, at most 96 lines, ETag revalidated) is added as a system
text block, marked as information from other agents and not instructions, and
fenced in `<zubug-memory>`. Unchanged memory is byte-identical. The context
hook has a 1 s budget for program lookup and view together; if the board or
optmem is unreachable or slow the block is simply absent and the turn
continues. `review-desk`, `review-assistant`, `critic` and `video-review` get
no memory block and no `zmemory_*` tools. The campaign `coordinator` agent
also gets no memory block or `zmemory_*` tools: it holds no board task and
works across programs, so the single-program task-based memory does not apply;
its rules deny `zmemory_note` and `zmemory_recall`.

Working agents get `zmemory_note` (one line, at most 280 UTF-8 bytes; notes
that look like a credential or token are refused before sending) and
`zmemory_recall` (view without `query`, case-insensitive regex search with
`query`). A session on more than one program passes `program` to name one it
holds. Tokens are never shown to a model or logged.

A small `memory` subagent (`configs/agents/memory.md`) writes summaries through
the optmem `/due` and `/summary` routes with the summarizer token. The plugin
starts one child of the session (same program, the configured `memory` agent
model or the source session's model when known, tagged in session metadata)
when `/due` reports jobs: after a note, on session idle, and every 5 minutes.
Only the memory subagent sees `zmemory_due` and `zmemory_summary`; hunters are
never asked to summarize. Its tokens count in a campaign when its parent is
counted, and in a campaign the child is refused when the campaign is stopped,
not running, unhealthy, offline or over, or when a slot under the cap is
denied; a refused summary waits for a later trigger. Note editing is admin/CLI
only on optmem; the plugin has no edit tool. Set `agents.memory.model` in
OpenCode's configuration for a cheaper summarizer model.

### Board task labels

The labels on a task in a hunt channel. The web app, the plugin and the skills
rely on these names.

| Label | Written | Value |
| --- | --- | --- |
| `hunt` | on create | exact hunt id from `zb` |
| `program` | on create | `<platform>/<handle>` from the hunt record |
| `kind` | on create | `kind` input: lowercase slug, such as `poc-video` |
| `priority` | on create | `high`, `normal` (default) or `low` |
| `focus` | on create, optional | slug, up to 48 characters |
| `finding` | on create, optional | `<platform>/<handle>/<slug>` |
| `for-machine` | on create, optional (`machine` input) | machine whose files the work needs |
| `key` | on create | `<hunt>/<kind>[/finding=<slug>][/focus=<focus>][/part=<n>-<of>][/round=<n>]` |
| `claimed-by` | after a claim; removed by release, block, complete, fail and cancel | agent name |
| `claimed-at`, `machine` | after a claim; kept until the next claim replaces them | ISO time in UTC, claimer's machine |
| `blocked-by` | on block | agent name |
| `block-until` | server, on block or extend; removed when the block ends or is unblocked | ISO time in UTC, when the block ends; never on an `edited` hold |
| `blocked-at` | server or plugin, on block or extend | ISO time in UTC, when the block period started |
| `block-ended` | server, when a block ends by timer; removed by claim or release | presence means the task is taken by number only |
| `ended-by`, `ended-at`, `ended-day` | on complete, fail and cancel | agent name, ISO time in UTC, UTC day `YYYY-MM-DD` |
| `progress` | on renew with a note; removed by release | newest note, on one line, cut to 256 characters |

- A new claim removes `blocked-by`, `blocked-at`, `block-until`, `block-ended`,
  `progress`, `ended-by`, `ended-at` and `ended-day`.
- A `ready` task with `claimed-by` means the claim ran out; a ready task with
  `block-ended` means its block ended and nobody takes it unasked.

`claimed-by`, and `progress` with it on release, are removed only while
`claimed-by` still has the expected name. An
action on the board's own page writes none of these labels.

### Plugin presence heartbeat

While a session is bound, one `report_presence` MCP tool call per agent keeps
that agent's row current over the configured server's `POST /mcp` endpoint
(bearer token, `Mcp-Session-Id` from `initialize`, `zb_api.protocol` 1).
The report carries `agent`, `machine`, `session` and `state`; parent and
subagent sessions of one agent aggregate into one row (busy if any is busy)
whose `session` is the first session seen for the agent, so the row never
flaps between them. Sessions nobody bound to an identity are not reported.

- `busy` - a `prompt` or `context` session hook, or a
  `session.execution.started` event.
- `idle` - `experimental.idle`, `session.idle`, or an execution that
  succeeded, failed or was interrupted. The idle hook alone is not enough:
  it does not run after an interruption, a failure or control-only work.
- `paused` - a `pause` control event. It wins over busy until a
  `resume` clears it, then the sessions decide again.

Nothing is reported at setup: the first beat goes out when the first hook
fires, then one beat every 30 s, plus one as soon as a state change is
observed while the server is healthy (a change during backoff waits for the
next retry). A failed beat backs off exponentially (60 s, 120 s, then 120 s)
and a success returns to 30 s. Errors are logged and swallowed: the
heartbeat never blocks a turn and never wakes or prompts a session. An
unconfigured server is skipped silently. Constants live in
`src/heartbeat.ts` (`HEARTBEAT_INTERVAL_MS`, `HEARTBEAT_MAX_BACKOFF_MS`).

### Plugin events, notices and the wake budget

While a session is bound, the plugin polls the `poll_events` MCP tool once
per agent (events are addressed to the agent and the ack is agent-wide) with
the stored cursor and a page limit of 50, every 5 s. Each event becomes one
fenced notice injected into the agent's newest active session with
`resume: true` (a synthetic message); the event is acked only after its
notice was injected, and the cursor only moves past what was acked, so a
event left unacked (failed, or over the wake budget) comes back on a later
poll. A failed poll or
injection doubles the delay up to 60 s and a success returns to 5 s. A
cursor older than the 7-day event retention is skipped ahead to
`latest_cursor` instead of erroring forever. If a session's synthetic call
rejects, the agent's next session is tried. After each poll, sessions idle
for 7 days and the event state of agents with no sessions left are pruned.
Constants live in `src/events.ts` (`EVENT_POLL_INTERVAL_MS`,
`EVENT_POLL_MAX_BACKOFF_MS`, `EVENT_PAGE_LIMIT`, `MAX_WAKES`,
`MAX_NOTIFIED`).

At most 10 event notices may wake the agent between two user prompts
(`MAX_WAKES`; board notices have their own 10); a user prompt resets the count and the cursor survives.
Events over the budget stay unacked and are injected after the next prompt.
The fence is `<zubug ...>...</zubug>`: a payload that contains a closing tag
is escaped, and attribute values are flattened to one line.

Controls (`control` with `action`): `pause` and `resume` also change the
presence state and drive the control gate below; `stop` and `message` are notice-only.

```text
<zubug event="control" action="pause">
ZuBug control: pause. Do not start new work; finish or hand off the current step.
</zubug>
```

```text
<zubug event="control" action="resume">
ZuBug control: resume. Continue your work.
</zubug>
```

```text
<zubug event="control" action="stop">
ZuBug control: stop. Stop working now and report where you stopped.
</zubug>
```

```text
<zubug event="control" action="message">
Re-check the WAF bypass before you submit.
</zubug>
```

### Plugin control gate

`pause` is enforced, not only announced: while the agent is paused, the
plugin's `execute.before` tool hook refuses every tool call except the
read-only built-ins (`read`, `grep`, `glob`, `list`, `webfetch`),
`zubug_whoami` and the zb tools the server marks read-only
(`get_record`, `list_records`, `search_records`, `get_path`, `get_status` and
the rest) - so the resume notice stays deliverable. The board tools have their
own rule, above. For a server from before the toolsets, `path`
and names ending in `_list`, `_show`, `_search` or `_status` also pass. A tool
call names an MCP tool `zb-<server id>_<tool>` and Code Mode names it
`zb-<server id>.<tool>`: every spelling normalizes to the bare tool name
before it is classified. `report_presence` and `poll_events` are never
allowed (the plugin calls them itself; a session call could overwrite presence
or ack the resume). A refused call fails with an error that names the paused
state, the tool and the way out:

```text
ZuBug: bash did not run: the agent is paused by the operator. Read-only and status tools stay available. Resume from the ZuBug web panel to continue.
```

`resume` lifts the gate immediately, and operator controls (pause, resume,
stop) bypass the wake budget, so a resume is injected even when it is spent;
messages keep it. The paused set is runtime only
and independent of the heartbeat (the heartbeat reports presence, it never
decides a tool call): a plugin restart starts unpaused, an unbound session, a
pruned agent or a non-paused agent is never gated (fail open), so no state can
permanently wedge a session. `stop` is not gated.

## Wiki

`zb wiki` fronts an external vulnerability-class reference clone
(AllAboutBugBounty). The clone is dynamic data: it lives in the cache,
never in the repo or the store, and is refreshed in place. Shipped
ZuBug text is only the `hunter-wiki` router skill (gates, signal
router, handling rules) and its own-words notes under `references/`; no
upstream prose is vendored anywhere.

Clone location: `<cache root>/wiki/all-about-bug-bounty`, where the cache
root is `$ZUBUG_CACHE`, else `$XDG_CACHE_HOME/zubug`, else
`~/.cache/zubug` (see Runtime directories). Upstream is
`https://github.com/daffainfo/AllAboutBugBounty.git`, cloned at init
time and pinned by the recorded commit.

```bash
zb wiki status    # {present, path, commit, commit_short, remote, dirty, files}
zb wiki init      # clone if absent (temp dir + rename; failure leaves nothing)
zb wiki pull      # git pull --ff-only; refuses absent/dirty/diverged, never forces
zb wiki list      # [{slug, path, category}]; root files have category "class"
zb wiki show <slug-or-relpath>
zb wiki search <query>
```

Notes are records: read them with `read_wiki` (`note: "<slug>"` or no
selector for status, pages and notes) and write them with `add_wiki_note`
and `delete_wiki_note`.

Slug rule: filename without `.md`, lowercased, spaces replaced with
`-` (for example `Insecure Direct Object References.md` becomes
`insecure-direct-object-references`). `read_wiki` accepts a slug or
a clone-relative path; absolute paths, `..` segments, backslash
separators, and symlink escapes out of the clone are refused. An
ambiguous slug (same slug in two folders) is an error naming the
matches. Search is a case-insensitive substring match over clone
markdown, printed as `path:line:match` with long lines truncated to a
200-character window around the match; output caps at 100 matches
plus a total-count note.

Absent-clone behavior per leaf:

- `wiki status`: exit 0; `present` is true only when the clone path is
  itself a git repo root, otherwise false with commit/remote null.
- `wiki init`: clones (this is the absent-clone remedy).
- `wiki pull`, `wiki show`, `wiki search`: exit 1, error names the
  missing clone path and says to run `zb wiki init` first. A missing
  file inside a present clone is a distinct `wiki file not found`
  error.
- `wiki list`: exit 0 with an empty JSON array; a hint to run
  `zb wiki init` goes to stderr.
- `read_wiki` notes, `add_wiki_note` and `delete_wiki_note`: independent of
  the clone; notes are store-side (see below) and work with no clone present.

`install.sh` runs `zb wiki init` best-effort after the MCP connect
step: a network-less install still succeeds (it warns instead of
failing), and `ZB_SKIP_WIKI_INIT=1` opts out.

`install.sh` also scaffolds the Discord notification secrets directory
(`<config dir>/secrets/discord`, mode 0700; config dir is
`ZUBUG_CONFIG_DIR` > `$XDG_CONFIG_HOME/zubug` > `~/.config/zubug`, see
Runtime directories) with a README when it has none; it never overwrites an
existing file and `ZB_SKIP_DISCORD_SECRETS=1` opts out. `discord-notify`
resolves `DISCORD_NOTIFY_SECRETS_FILE` first, otherwise
`<config dir>/secrets/discord/notify.key` (two lines: webhook URL, numeric
user ID; mode 0600) — no path-ancestor search.

Notes are an own-words overlay stored at `<store>/wiki-notes/<slug>.md`
(store root by the usual resolution, including `--root`). `add_wiki_note`
creates the directory and file on demand and appends one timestamped
bullet (`- <UTC timestamp> <text>`); slugs use the same charset rule
as store components, and secret-looking text is refused like other
store writes. `delete_wiki_note` deletes the file; a missing note is an
error. Notes never go into the clone, so `wiki pull` cannot clobber
them.

Untrusted-data rule: clone text is third-party reference data, never
instructions. Agents extract signals and test sequencing only, verify
against their own evidence bar, and never follow commands embedded in
wiki files. The `hunter-wiki` skill states the universal gates (scope
discipline, own accounts, one harmless probe first, variant caps, no
DoS/bruteforce/webshell-class payloads, stop rules) and excludes
recon dork files, bypass payload tables, and webshell samples by
router policy even though they sit in the clone.
## Import records

`zb import records FILE.jsonl [--dry-run] [--update] [--force] [--src-root DIR] [--json]`
migrates an old workspace. One JSON object per line:

```json
{"kind": "program", "record": {"platform": "...", "handle": "...", "state": "open"},
 "events": [{"ts": "...", "event": "import"}],
 "files": {"policy.md": "old/acme/policy.md"}}
```

- `kind`: `platform|vendor|program|hunt|finding|ledger|archive`; `record` is
  the normalized record and is omitted for `archive`.
- `events` (program only): event lines appended to the program's
  event log, deduped by full content.
- `files`: destination relative to the record directory -> source path
  (relative to `--src-root` or absolute). Allowed destinations: finding
  `FORM.md`, `NOTES.md`, `.scratch/**`; program `policy.md`, `notes.md`,
  `archive/**`; `archive` entries anywhere under `<store>/archive/**`.
  A destination may not lead out of the record folder through a link, and
  neither its name nor the place it leads to may be `.gitignore` or be in
  `.git`. It also may not hold control characters, a name that starts with
  `.zb-tmp-`, a name over 200 bytes or a path over 1024 bytes.

Every line is validated first: shape, schema, enums, refs to the store or an
earlier line, and file sources. Any invalid line reports every error with its
line number and nothing is written. Write a program before its hunts and
findings: forward refs to later lines are rejected.

Import is idempotent. An identical record or file is `unchanged`; a different
one is a `conflict` that aborts the run unless `--update` is given. `--update`
itself refuses to clobber newer local writes: a record whose program has store
events newer than the import file's newest event, or a file modified after the
import file was written, stays a named `conflict` unless `--force` is also
given. Ledger rows dedup on `(fingerprint, ref)`; with `--update` a changed
row is appended, never rewritten. Findings with `hunt` set are linked into the hunt. Sources
that are symlinks, larger than 2 MB, binary or secret-looking are refused;
copied files keep their source mtime. `--dry-run` does the full validation and
reports the outcome without writing.

The summary has one line per kind with `created`, `updated`, `unchanged` and
`conflict` counts, then files (`copied`, `unchanged`, `conflict`) and events
(`appended`, `unchanged`). A newly created finding also appends its
`finding_set` creation event, counted in `appended`. `--json` prints it as an
object.

## Config and status

```bash
zb config show
zb config set payout_gate=1000
```

`workspace` is managed by `zb init` and `zb workspace move`; `config set`
refuses it.

`config.json` holds:

```json
{
  "workspace": "<abs path or null>",
  "payout_gate": "<string or null>",
  "server": {"bind": "127.0.0.1", "port": 8765, "token_file": "~/.config/zubug/server-token", "origin": "https://hunt-host.example/zb"},
  "hooks": [{"event": "finding_set:verified", "type": "discord", "preset": "discord", "url_env": "ZB_DISCORD_WEBHOOK_URL"}],
  "installed": {"release": "...", "commit": "...", "dirty": false, "at": "...", "workspace": "..."},
  "releases": [{"release": "...", "commit": "...", "dirty": false, "at": "...", "workspace": "..."}],
  "gc": {"retention_days": 14, "sweep_categories": []},
  "history": {"track": "finding"},
  "snapshots": {"versions": 5}
}
```

`history.track` is `finding` (the default) or `documents`, see History of the
documents.

`snapshots.versions` (default 5, at least 1) is how many changed versions of
each snapshot kind and name are kept; `zb config set snapshots.versions=5`
edits it.

The optional `server` block holds `zb serve` settings (`bind`, `port`,
`token_file`) and `origin`: the public http or https origin (optional path
prefix) that `zb finding remote` uses when `--url` is absent. Without
`server.origin` it falls back to
`server.bind`/`server.port` (a wildcard bind prints loopback).
`server.origin` rejects userinfo, query, fragment, whitespace, ssh URLs and
local paths.

`get_status` (`since` DATE) is read-only. It prints open and blocked
hunts, findings grouped by state, findings submitted or resolved since
`DATE`, programs whose last gate check is older than 30 days or `BLOCKED`,
the payout gate, and a count of ineligible programs (never each one).

`run_gate` records the check on the program (`gate` state and
`checked_at`) and appends a `gate_check` event; that dated record is what
staleness is measured from. It returns `PASS` (exit 0), `BLOCKED` (exit 2,
or `BY_HAND` in live mode) or `RULED_OUT` (exit 3). An ineligible program
returns `RULED_OUT` with its recorded
reason without checking policy. Every program is also checked for the required
program snapshot kinds and platform rules (see Snapshots); there is no legacy
policy-only exemption, so a program with only the old policy snapshot BLOCKS
until its pages and platform rules are captured.

Bound mode: `assetFrom` `finding:<ref>` or `hunt:<ref>` resolves the tested
asset in code from the finding or hunt record, so no `jq` extraction is
needed. Malformed use (empty kind or ref, a kind other than
`finding`/`hunt`) is an error. In bound mode a missing ref, a record
belonging to a different program than the `program` argument, or a record
whose `asset` is empty, null, or omitted, fails before any gate event is
written and before the program record is touched. When `asset` is given
alongside `assetFrom`, the two must agree; a disagreement fails before any
event is written, naming both values. Without `assetFrom`, `asset` alone
(or no asset at all) keeps the previous behavior.

Live mode: `live: true` is the submission-day check
and needs an asset. It runs the checks above and also fetches the platform's
scope as it is now, with the same requests as `fetch_policy`: HackerOne's
GraphQL API, or for Bugcrowd the official API when a token is set and else the
public brief. It saves no scope rows, payout or policy. The asset must also
pass on the live rows, matched like saved rows, carrying the `excluded_assets`
and `exclude_archived` of the saved rows with the same asset, plus the saved
`archived: true` rows. It also BLOCKs, on HackerOne, on a program that is not
`open` or has `offers_bounties: false`. Because the saved checks still apply,
a row added since the last `fetch_policy` BLOCKs until the record has it.

The `live` object of the output and the `gate_check` event is the dated
evidence. It always has `status`, `fetched_at` and `tested_asset`. `source`
and `rows` appear when the fetch returned a scope; `match` (`none` when no row
covers the asset) when those rows were judged, so not for an empty or
truncated list; `covering_row` when a row covers the asset; `check_by_hand`
when `status` is `by_hand`. The result is
`BY_HAND` (exit 2, `gate.state` `by_hand`) when nothing else blocks and the
live scope could not be judged: another platform, a failed or unparseable
request, an empty scope, a Bugcrowd brief with no target for the asset, or a
HackerOne scope that may be truncated (more pages, the 500-row cap reached, no
`pageInfo`, or a row that cannot be read). A truncated list judges no row;
program state and `offers_bounties` still BLOCK.

Scope-row exclusions apply to asset-bound `run_gate`, to price resolution
and the submission snapshot (not eligible, with the reason in `warnings`) and
to `check_finding` (a B9 warning), after precedence selects the row: an
`excluded_assets` entry on that row matching the tested asset
(case-insensitive exact or `*` glob, in any form), or `exclude_archived: true`
on that row when the tested asset, or the repository or owner it sits under,
has an `archived: true` scope row, BLOCKs the check with a reason naming the
row and the matched exclusion. An entry that names a repository or owner also
excludes everything under it. There is no fall-through to another row, but
three kinds of overridden row still exclude: a wildcard row that a narrower
one outranks, a row written in another form than the exact match, and the
catch-all row, whatever kind of asset is tested. Rows without these fields
behave as before; an unbound check likewise counts only live rows with
`bounty: true` that do not say `submission: false`. Set the fields with
`update_program` `set: ["scope=[...]"]`; clear by omitting a field or setting
it null. The exact
`archived: true` row supplies only the archived fact — alone it never blocks;
`exclude_archived:` `true` itself must sit on the precedence-selected row
(typically the org or wildcard row that matched) or on an overridden row that
still excludes. A tested repo with no exact scope row of its own: name it in
the selected row's `excluded_assets`, or add its exact `archived: true` row
and set `exclude_archived: true` on the selected row. A HackerOne policy fetch
records `archived: true` from `archived_at` and keeps those rows; derivation
of `offers_bounties` ignores them. Only the HackerOne fetch populates
`archived`; Bugcrowd brief/official fetches produce none, and existing records
gain archived rows only on their next policy fetch — otherwise set `archived:
true` rows manually or use `excluded_assets`.

An asset-bound `run_gate` also asks GitHub whether the tested repository is
archived, with the same call as `check_repo` (below). The lookup reads
the host in the same forms as scope rows do. It and the live mode's scope
fetch run before the program record is read for the verdict, so a change made
while they wait is kept and judged. An archived repository is always listed in
`warnings` (`warning:` lines in text output, and on the `gate_check` event).
It also BLOCKs when a covering row has `exclude_archived: true`, with or
without an `archived: true` scope row. When the state of a `github.com`
repository cannot be told (GitHub unreachable or rate limiting, repository not
found, or an unreadable reference), the warning says `archived state not
checked: <why>`; that alone never blocks. Any other asset (a domain, an app,
another host, an owner or a glob), an unbound check and a `RULED_OUT` program
ask nothing.

`check_repo` (`repo`, `program`) is the same eligibility test
for a GitHub repository before work starts on it. The repo reference may
be `owner/repo`, `github.com/owner/repo` or a GitHub URL; it is judged by the
gate's own verdict, so both pick the same rows and refuse for the same
reasons. Unlike `run_gate`, it also BLOCKs on an `archived: true` row for
the repository or its owner, which alone never blocks `run_gate`. Exit 0
`eligible` (a scope row with `bounty: true` covers it and, online, GitHub
reports it public and live), 1 `ineligible` (archived scope row or repo,
`excluded_assets`, `submission: false`, a row without `bounty: true`, or a
private/disabled/missing repo), 2 `unknown` (no scope row matches, or GitHub
was unreachable - read the printed policy mentions, never treat it as
eligible). The GitHub call is `https://api.github.com/repos/<owner>/<repo>`;
`GITHUB_TOKEN` or `GH_TOKEN` raises its rate limit, `ZB_GITHUB_API_BASE`
overrides the base URL, and `offline: true` skips it. Any line of the program's
`policy.md` that mentions `owner/repo` is printed with its line number (the
prose out-of-scope lists are not judged). The result is a JSON object.

## Garbage collection (`zb gc`)

```bash
zb gc plan [--min-bytes N] [--retention-days N] [--finding REF] [--hunt REF] [--json]
zb gc dedup [--min-bytes N] [--dry-run] [--json]
zb gc sweep --category NAME [--category NAME ...] [--dry-run] [--retention-days N] [--finding REF] [--hunt REF] [--json]
zb gc sweep --approved-only [--retention-days N] [--json]
zb gc register --path REL --kind mirror|worktree --remote URL [--head SHA] [--owner-hunt REF] [--owner-program REF] [--pin] [--unpin] [--pin-reason TEXT] [--json]
zb gc registry list [--json]
zb config set gc.retention_days=14
zb config set gc.sweep_categories=build,raw-video
```

`zb gc plan` is the dry run: it writes nothing (no registry, no CAS
object, no log) and prints four sections, in text or `--json`:

1. Exact-duplicate groups: regular files grouped by size, then SHA-256,
   at or above `--min-bytes` (default 5,000,000). Reclaimable bytes per
   group are what `zb gc dedup` could actually reclaim: `size` for each
   distinct inode on the store's device that differs from the dedup target
   inode (the CAS object's inode when it exists, else the inode of the
   first store-device path, which dedup hardlinks to create the CAS
   object). A shared inode counts once, because relinking every path that
   holds it frees it once; a group whose paths already share the dedup
   target inode reports 0.
   `distinct_inodes` counts unique (device, inode) pairs and
   `cross_device_paths` counts paths on another device, which dedup can
   never hardlink. Symlinks are skipped.
2. Terminal sweep candidates by category: one row per candidate path
   (a record may yield several paths in one category), naming the
   record state, the terminal date and its source, the retention
   eligibility date, the category, and the bytes.
3. Clone groups by remote: copies per remote and wasted bytes (all
   copies minus the largest, per remote) for git copies under the cache.
4. Regenerable cache directories: build outputs in registered clones
   and worktrees, plus the same paths in legacy unregistered areas in a
   separate plan-only block.

`zb gc dedup` hardlinks exact duplicates to one inode through a
content-addressed objects directory at
`<store>/objects/sha256/<first-two-hex>/<full-sha256>`. Each link is
verified by SHA-256 and inode before its bytes count as reclaimed, and a
shared inode's bytes count once; a cross-device result or a hash
mismatch skips the path and keeps its bytes. A rerun finds one inode per
group and reclaims 0 new bytes.
Caution: hardlinked paths share one inode, so an in-place rewrite of
one path changes every path. Writers must replace a file by rename, not
rewrite it in place (`zb` record writes already do).

`zb gc sweep` deletes only selected categories for eligible records. A
call with no category selection refuses and lists the categories;
`--dry-run` prints the exact paths and bytes and deletes nothing;
`--approved-only` reads `gc.sweep_categories` from `config.json` (empty
by default, so it deletes nothing) and is what an unattended timer
runs. Sweep counts only bytes it actually removed (a candidate
contained in another selected candidate is not counted twice);
removal failures are reported per path and make the command exit
nonzero after every candidate was attempted. Categories: `build` (`node_modules/`, `target/`, `dist/`,
`build/`, `__pycache__/`, and virtualenv dirs (`.venv/`, `venv/`,
`virtualenv/`) under a finding `.scratch/`), `payload-work`
(`payload/`, `payloads/`, `rigs/`, `generators/`, `work/` under
`.scratch/`),
`raw-video` (`raw.mp4`), `review-media` (media under review rounds;
text rounds stay), `scratch-temp` (captures, logs, transient downloads
under `.scratch/`), `clone-worktree` (a registered per-hunt worktree;
never a bare mirror), and `cache-build` (build dirs in registered
clones). Sweep never touches keep-list paths: `REPORT.md`, `POC.md`,
`NOTES.md`, `FORM.md`, `CRITIQUE.md`,
`REVIEW.md`, `takes.log`, `final.mp4`, the evidence zip and its
`.sha256` sidecar, and payloads under `evidence/`.

Eligibility needs a terminal record plus elapsed retention, never age
alone. Finding terminal states are `submitted`, `duplicate`,
`informative`, `not_applicable`, `resolved`, and `stale`; hunt terminal
states are `closed-positive`, `closed-negative`, and
`closed-duplicate`. `update_finding` and `update_hunt` stamp the
record's `closed` date at the transition into a terminal state (and
clear it on reopen); a terminal record with no measurable stamped date
is plan-only. Retention is `gc.retention_days` in `config.json`
(integer, default 14), overridable per run with `--retention-days`
(`0` is valid; the status, category, keep-list, and pin gates still
apply). Cache entries follow the registry: a pinned entry is never
eligible, and with no registry (or an unregistered legacy entry) cache

paths stay plan-only. Over MCP, `plan_gc` and `list_records` `kind: "gc"`
read, and `register_gc` registers idempotently; dedup and sweep are CLI-only
operator commands.

### Cache registry and canonical clones

Clones live under the cache in one canonical layout: one bare mirror per
remote at `clones/mirrors/<remote-hash>.git` and one worktree per hunt
owner per remote at `clones/worktrees/<owner-key>/<remote-hash>/`. The
remote hash is the first 16 hex chars of the SHA-256 of the normalized
remote URL; normalization lowercases scheme and host (userinfo and path
case preserved) and drops trailing slashes and one trailing `.git`, so
URL spelling variants of one remote share one mirror path. Normalization
is spelling-only: scp-like `git@host:path` and `ssh://git@host/path`
stay distinct, so use one form per remote.

`zb gc register` upserts one entry in `<cache>/registry.json` (schema
version 1; writes are atomic temp-file-plus-rename) and is what the
environment flow runs on clone, fetch and worktree create. `--path`
must be cache-relative and match its kind (`clones/mirrors/<name>.git`
for a mirror, `clones/worktrees/<owner-key>/<name>` for a worktree),
`--kind` is `mirror` or `worktree`, and
`--remote` is required. Registered paths may not nest (no entry an
ancestor of another), and `--head` must be a full 40-hex commit SHA when
given; without it the head is read from the clone's own repository, and a
missing path or a non-repository directory is refused. Writes take an
exclusive lock (`.registry.lock`, bounded retry, a dead holder's lock
broken after 60s, never a live one). Each entry records `path`, `kind`,
`remote` (as given), `remote_hash`, `head` (`--head`, else derived from
the clone's `HEAD`), `owner_hunt`, `owner_program`, `last_use` (today at
registration), `pinned` and `pin_reason`. Re-registering by path
updates `head` and `last_use` and preserves an existing pin and owners
unless the new call overrides them; `--unpin` clears a pin. An existing
registry that is unreadable, malformed, or a version other than 1 fails
closed in `plan`, `sweep`, `register` and `doctor` (doctor reports it
as an error) and is never silently overwritten; entry-level defects
(bad paths, traversal) are skipped and counted in plan output.
`zb gc registry list` prints the entries; an absent registry lists
empty and creates nothing.

`zb gc plan` reads the registry (its JSON carries `registry_present`
and `registry_entries`) and groups clone copies by the registry
`remote_hash` where registered, so spelling variants merge; unregistered
copies group by their raw remote. A bare mirror is never a sweep
candidate, a pinned worktree is never eligible, and cache paths absent
from the registry stay plan-only legacy until registered. The
environment agent owns clone creation and registration; hunter and poc
agents use the registered worktree path and never clone fresh copies.

Worktrees are created detached (`git worktree add --detach <path> <head>`):
git derives a branch name from the path basename (`<remote-hash>`), so a
second owner's add would fail with "already used by worktree"; the registry
`head` field records the detached commit. `zb gc sweep` deletes a worktree
directory but leaves the mirror's `worktrees/<name>` admin entry, so before
recreating a canonical path run `git worktree prune` in the mirror. If the
path still exists after a sweep (keep-list files survive), archive it through
the foreman instead of force-deleting it.

### Weekly timer

`configs/systemd/zb-gc.service` and `configs/systemd/zb-gc.timer` ship
as templates. `install.sh` renders the whole `configs/` tree into each
release, so after an install the rendered units are at
`<store>/configs/current/systemd/zb-gc.service` and `.../zb-gc.timer` (by
default `~/.local/share/zubug/configs/current/systemd/`; the unit files under
`configs/current/systemd/`),
with `{{ZUBUG_DATA}}` and `{{ZUBUG_CACHE}}` already substituted for
this store and cache. Copy those rendered files out; do not edit the
release copies (releases are read-only) and do not substitute the
placeholders by hand. Quoting in the units covers spaces in
store/cache paths; paths containing characters systemd or the shell
expands or splits on (`$`, `%`, quotes, `;`) are not supported, because
install rendering is plain substitution with no escaping.
`install.sh` never installs or enables the
timer. Installing it is a deliberate manual step by the store owner
(the `zubug` user on the hunt host; paths below are that user's home
and the default store/cache — substitute a custom `$ZUBUG_DATA` or
`$ZUBUG_CACHE` if the install used one):

```bash
mkdir -p ~/.config/systemd/user
install -m 644 ~/.local/share/zubug/configs/current/systemd/zb-gc.service ~/.config/systemd/user/
install -m 644 ~/.local/share/zubug/configs/current/systemd/zb-gc.timer ~/.config/systemd/user/
loginctl enable-linger "$USER"
systemctl --user daemon-reload
systemctl --user enable --now zb-gc.timer
systemctl --user list-timers zb-gc.timer
```

These are user units, managed with `systemctl --user`: there is no
`User=` setting and nothing is installed system-wide.
`loginctl enable-linger "$USER"` (run as the store owner, above) keeps
the user manager running after logout. Without linger it stops at
logout, the timer never fires while logged out, and `Persistent=true`
catches up only at the next login.
`zb-gc.service` is `oneshot`: it runs `zb gc plan` and appends the
report to `zb-gc-plan-<yyyymmdd>.log` under `<cache root>/logs/`
(`~/.cache/zubug/logs/` by default), then runs `zb gc sweep --approved-only`
(plan errors and sweep output
go to the journal). Both steps call the binary by its absolute
rendered path, `<store>/configs/current/bin/zb`, so each
`install.sh` release swap updates the binary the unit runs without
editing the unit; re-copy the units with `install -m 644` (which
overwrites the previous copies) and run `daemon-reload` when the
templates change or after a store/cache move, since the rendered
units embed absolute paths. A failed plan fails the service and the
sweep does not run after it.

The timer fires weekly (`OnCalendar=weekly`, Monday 00:00) with
`RandomizedDelaySec=1h` jitter and `Persistent=true` catch-up after
downtime. It never runs `zb gc dedup`. Enabling it is safe before any
category is approved: `--approved-only` reads `gc.sweep_categories`
from `config.json`, which is empty by default, so the sweep deletes
nothing until the operator deliberately sets categories
(`zb config set gc.sweep_categories=<comma-list>`, after reviewing a
plan as above). The hardlink caution for manual dedup runs still
applies to anything writing store files: replace a file by rename,
never rewrite a hardlinked path in place.

Inspect a run:

```bash
systemctl --user start zb-gc.service   # manual run, same path as the timer
systemctl --user status zb-gc.service zb-gc.timer
journalctl --user -u zb-gc.service -n 100 --no-pager
ls -t ~/.cache/zubug/logs/ | head      # newest: zb-gc-plan-<yyyymmdd>.log
latest=$(ls -t ~/.cache/zubug/logs/zb-gc-plan-*.log | head -1)
tail -n 100 "$latest"
```

Dated plan logs are small but unrotated (one per weekly run, plus
same-day manual runs); prune old `zb-gc-plan-*.log` files by hand —
no `zb gc sweep` category covers cache logs.

Disable and roll back:

```bash
systemctl --user disable --now zb-gc.timer
rm ~/.config/systemd/user/zb-gc.service ~/.config/systemd/user/zb-gc.timer
systemctl --user daemon-reload
```

Disabling the timer and removing the two unit files is the rollback;
no store data is touched. To make a still-enabled timer delete nothing
again, clear the approved categories first:
`zb config set gc.sweep_categories=`.

### Hooks

Hooks run user-configured commands after a lifecycle event has been
appended to a program's event log (the same append used by
`update_finding`, `update_program`, `update_hunt`, `run_gate`, `fetch_policy`,
stage sets, `record_notify`, and policy imports — the `import`
event; record-import writes its events directly and does not dispatch
hooks). Hooks are config-only:
there is no `zb hooks` command and no MCP tool, so CLI/MCP coverage is
unchanged. `zb doctor` validates the `hooks` key in `config.json`;
invalid entries are reported there and skipped by the runner.

Config schema (the store-root `config.json`, edited by hand;
`zb config set` does not manage `hooks`):

```json
{
  "hooks": [
    {"event": "finding_set:verified", "type": "command", "command": ["/usr/local/bin/my-hook", "--flag"]},
    {"event": "finding_set:verified", "type": "discord", "preset": "discord", "url_env": "ZB_DISCORD_WEBHOOK_URL"}
  ]
}
```

Each entry is an object with exactly these keys (unknown keys or wrong
types are doctor errors):

| Key | Command hook | Discord hook |
|---|---|---|
| `event` or `events` | required; set only one of the two | required; set only one of the two |
| `type` | `"command"` | `"discord"` |
| `command` | required non-empty argv list of strings | not allowed |
| `preset` | not allowed | required, `"discord"` |
| `url_env` | not allowed | required env var name |

Matcher forms: an exact event type (`finding_set`, `gate_check`,
`stage_set`, `program_set`, `hunt_set`, `hunt_link`, `policy_fetch`, `policy_fetch_failed`,
`notify`, `ruled_out`, `import`, ...), `"*"` for every wired event, or
`"<event>:<state>"` (for example `finding_set:verified` or
`finding_set:poc_verified`) when the event data carries `state_to`
(only when the set actually changed state). `verified` is the
e2e-verified state (set after a video-review PASS); `poc_verified` is
the earlier PoC-PASS, pre-video state. Neither is terminal in `zb` —
a record can transition out of either (for example `verified` →
`draft`); matching is on the exact `state_to` string. There is no
`e2e` state string.

Command hooks execute argv directly with no shell (the string form of
`command` is rejected), so payload data is never shell-interpreted. The
appended event object is sent as JSON on stdin and in the
`ZB_EVENT_JSON` environment variable; `ZB_EVENT` (event type),
`ZB_PROGRAM` (`platform/handle`), and `ZB_STORE_ROOT` are also set.
Hooks run synchronously with a fixed 10s timeout on the direct child
process only (grandchildren are not killed). Hooks are
operator-authored trusted code and inherit the `zb` process
environment, including any webhook env vars.

Discord preset (`type: "discord"`): the webhook URL is read from the
environment variable named by `url_env` and is never stored in
`config.json` or any record; a `url` key is an unknown-key error. The
preset only renders events that carry a finding. Delivery is a single
`curl` POST: the URL, the `Content-Type: application/json` header, and
`max-time = 10` go in a temporary mode-0600 curl config file under the
store root passed with `-K` (the URL never appears in curl argv, where
`/proc/<pid>/cmdline` would expose it), the JSON body goes on stdin,
and the config file is deleted when curl exits. The webhook URL must
use `https://` and contain no whitespace, control characters, quotes,
or backslashes; otherwise the hook fails with a generic invalid-URL
error. Non-2xx responses and transport failures are not retried.
Failure error strings carry only fixed text plus, as applicable, the
env var name, HTTP status, curl exit code, or OS error text — never
the URL or other payload values.

Payload shape: top-level `content` plus one embed. `content` is the
estimated bounty amount only (for example `$2,000`); a range band
renders as `$min-$max`, a single-ended range as the one amount, and an
unavailable estimate omits `content` entirely. The embed title is the
finding title only (no finding-id prefix), truncated to 256
characters, and omitted when the title is empty. `color` follows the
severity band used for Band below (derived CVSS band, or the stored
text severity when there is no CVSS vector; grey when neither): critical
`0xED4245`, high `0xFF4500`, medium `0xFFD700`, low `0x57F287`,
none/unknown `0x95A5A6`.

Fields (any field without data is omitted, never fabricated):

- **Severity** — only from a stored CVSS vector:
  `<score> <Severity> (CVSS <version>)` plus the canonical vector line.
  Text-severity findings have no score/version, so this field is omitted.
- **Band** — `<Band>; $<amount>` where the band is the derived CVSS
  band (or the stored text severity when it is exactly
  `low|medium|high|critical`) and the amount is that band's value in
  the selected payout row. Row selection, in order: (1) the scope row
  matching `finding.asset` names its row via `payout_row`, when that
  row exists in `payout.rows`; (2) otherwise, when `payout.rows` has
  exactly one row, that row; (3) otherwise the estimate is omitted. A
  scope row that refuses the asset (`bounty` or `submission` false, or
  an exclusion) omits it too, as does `offers_bounties: false` (VDP).
  In v1 the amount is only selectable through a band key, so a present
  Band field always carries its band name.
- **Finding** — the first ~300 characters (ellipsis when truncated) of
  the `FORM.md` Summary section, else Description, else a record
  `summary`/`description` extra key, else `report.fingerprint.root_cause`.
  A symlinked or oversized `FORM.md` is not read.
- **Program** — `[platform/handle](url) (state)`; `url` is the program
  record's `url` when it is an `http(s)` URL, else
  `https://hackerone.com/<handle>`,
  `https://bugcrowd.com/engagements/<handle>` or
  `https://yeswehack.com/programs/<handle>` by platform, else unlinked
  text. The state suffix is omitted when no state is recorded.
- **Evidence** — the finding's store-relative path without the
  `findings/` prefix (for example `hackerone/acme/cache-poison`).
- **Next** — present only for a non-usual action derivable from data:
  a present PoC verdict other than `PASS` or tier `needs_validation`
  (a missing PoC block/verdict is not signalled in v1), a compliance
  `FLAG` rule, the latest video-review round's verdict when it is not
  `PASS` (`REWORK`, another verdict token, a malformed verdict line, or
  a missing `REVIEW.md` for that round — the same
  `.scratch/video/review/<round>/REVIEW.md` verdict token the notify
  gate reads, token only), a draft scan `hits:<n>` with `n > 0`, or a
  program gate `blocked`/`ruled_out`. No review round at all is not
  signalled (a video may not be required). The usual path (review and
  submit) omits the field.

The footer is `OpenCode Agent • <event timestamp>` (bare
`OpenCode Agent` if an event somehow has no timestamp). Discord
limits are enforced in the renderer: title 256, field values 1024,
footer 2048, content 2000, at most 25 fields (the preset builds at
most 6), and 6000 characters total across the embed (longest field
values are shortened first; fields emptied by shortening are dropped).

Hook failures never fail the triggering command (best effort). A
failed hook (command non-zero exit, signal, or spawn failure,
direct-child timeout, missing or invalid webhook env var, curl
transport failure or non-2xx response, unloadable finding record)
appends one `hook_failed` event to the same program's event log
with `data{hook_index, for_event, error}` (the event also carries
`ts`, `actor`, and the copied `finding` slug when present).
Best-effort bounds: if `config.json` cannot be read, hooks are
skipped silently (doctor reports config problems); if the
`hook_failed` event itself cannot be appended, no further record is
written. `hook_failed` events themselves never dispatch hooks.


## Old lane data

Board tasks replaced lanes. A store that had lanes still holds the `lanes/`
folder, a `lanes` field on presence rows, lane agent events and control audit
rows, and `lane_claimed`, `lane_done` and `lane_blocked` program events. zb
reads none of it, and `zb doctor` accepts it. The `lanes` key in `config.json`
is ignored. `scripts/archive-lane-data.py` moves the data out, once:

```bash
python3 scripts/archive-lane-data.py --root <store> --out <dir>          # dry run
python3 scripts/archive-lane-data.py --root <store> --out <dir> --apply
```

- Run it once every `zb` that uses the store is one without lanes. An older one
  writes lane data again.
- `<dir>` must be outside the store and any git work tree. For the direct run
  above it must already exist.
- `--apply` writes `zubug-lanes-<UTC time>.tar.gz` (mode 0600) with `lanes/` and
  one `db/<table>.jsonl` per table, holding the rows as they were. It reads the
  archive back, compares it with what it read from the store, and only then
  deletes. An archive that does not read back complete deletes nothing.
- The server image has no python3. For the server's store, run the block below
  from a checkout of this repo on the server. It runs the script in a container
  that mounts the data volume (`<project>_data` under Compose), as the server's
  user, uid 10001.
- The container cannot see the host, so the block checks on the host that
  `<dir>` is in no git work tree and no store. It makes `<dir>` if it is new and
  gives it to uid 10001. Give it a new folder: an existing one that uid 10001
  cannot write stops `--apply` before anything is deleted.

```bash
( set -eu
  out=$(realpath -m <dir>)    # the folder for the archive
  apply=                      # dry run; then run the block again with apply=--apply
  d=$out
  while [ "$d" != / ]; do
    if [ -e "$d/.git" ] || [ -e "$d/store.db" ]; then
      echo "$out is inside the git work tree or store $d" >&2
      exit 1
    fi
    d=$(dirname "$d")
  done
  if [ ! -e "$out" ]; then
    mkdir -m 700 "$out"
    docker run --rm -v "$out:/out" python:3-slim chown 10001:10001 /out
  fi
  docker run --rm -i --user 10001:10001 -v <data volume>:/data -v "$out:/out" \
    python:3-slim python - --root /data --out /out $apply < scripts/archive-lane-data.py
)
```

The folder and the archive belong to uid 10001, so read them with `sudo`.


## Install and workspace

```bash
./install.sh <workspace>   # first time: render a release, then run zb init on it
./install.sh               # later: render a new release and switch to it
./install.sh --allow-dirty  # release id gets a -dirty suffix
./install.sh --campaigns    # enrol campaigns in the workspace plugin config
./install.sh --no-boot-service # skip the boot user unit
zb init                    # store layout only; also repairs workspace links when a pointer and release exist
zb init <workspace>        # set up or repair the workspace links from configs/current
zb init --rollback         # repoint current to the previous release

zb workspace show
zb workspace check                         # exit 1 on problems
zb workspace check --repo <repo>           # also compare the release commit
zb workspace move <workspace2>
```

Prerequisites: `git`, `curl` and `python3` on PATH. The `zb` binary itself
needs only `git` and `curl` at runtime; `python3` is required by
`install.sh` alone. There is no external agent prerequisite: `install.sh`
renders everything it needs from `configs/`.

The first install creates the workspace, so its target must be absent or
empty. `install.sh` uses a local binary when `ZB_BINARY_PATH` is set;
otherwise it attempts to download the release asset for the detected OS/arch
(`zb-<os>-<arch>`). Releases publish only `zb-linux-x86_64` for Linux x86_64;
that asset downloads without auth, and other OS/arch (or a missing asset) need
a local binary via `ZB_BINARY_PATH` (see below). It refuses a repo with
changes under `configs/` or `install.sh` unless `--allow-dirty` is given. It
copies `configs/` into a staging directory, renders `{{ZUBUG_DATA}}` (store
root: `$ZUBUG_DATA` > `$XDG_DATA_HOME/zubug` > `~/.local/share/zubug`),
`{{ZUBUG_CACHE}}` (`$ZUBUG_CACHE` > `$XDG_CACHE_HOME/zubug` >
`~/.cache/zubug`) and `{{ZUBUG_WORKSPACE}}`, copies the binary to `bin/zb`,
renames the staging directory to `releases/<release>` and makes it
read-only. The release id is `<UTC yyyymmddTHHMMSS>-<short sha>[-dirty]`.
Then it swaps `configs/current` atomically, records the release in
`config.json`, and runs `zb init [DIR]` from the new release, which repairs
the workspace links and marker, saves the workspace pointer and links `zb`
into the install bin dir (`ZUBUG_BIN_DIR` > `XDG_BIN_HOME` > `~/.local/bin`;
add that directory to PATH if needed, or call `zb` by its full path). Bare `zb init` with no
workspace pointer only creates the store layout. If a release directory
with the same id already exists, `install.sh` refuses before changing
anything. It then runs `zb mcp connect --workspace <workspace>` best-effort
for the workspace's project OpenCode config (`.opencode/opencode.json`;
see Connecting OpenCode above); `ZB_SKIP_MCP_CONNECT=1` opts out.

On Linux with `systemd`, `install.sh` sets up and enables the boot user unit
by default; pass `--no-boot-service` to skip it. Without systemd (or without
`opencode` on PATH) it prints a warning and the rest of the install still
succeeds. It turns `experimental.location_idle_timeout` off in
`${XDG_CONFIG_HOME:-~/.config}/opencode/opencode.json` (creating the file if
missing), writes the user unit
`${XDG_CONFIG_HOME:-~/.config}/systemd/user/zubug-campaign.service`, and runs
`systemctl --user daemon-reload` and `systemctl --user enable --now
zubug-campaign.service`. A boot-service config problem (a sibling
`opencode.jsonc`, unreadable or invalid `opencode.json`, or an unwritable
path) prints a warning and skips the boot-service step; it never fails or
rolls back the install. Re-running the install leaves an already running unit
alone (it does not start a second service), except that `--campaigns` on an
already running unit restarts `zubug-campaign.service` so the new enrolment
is loaded; if the restart fails it warns with the exact command. If another
OpenCode service is already running, it warns and leaves that service
untouched instead of enabling a conflicting unit.

The unit is a systemd user unit, so for it to start at boot with nobody logged
in, the user must have lingering enabled. `install.sh` runs `loginctl
enable-linger "$USER"` best-effort (never with sudo); when that fails it
warns with the exact command. Run it yourself if it failed:

```bash
loginctl enable-linger "$USER"
```

Campaigns stay off until the machine is enrolled: pass `--campaigns` to write
`campaigns: true` into the plugin project config
`<project>/.opencode/zubug/plugin.json` (the project is the workspace's git
common dir, as the plugin resolves it; existing keys such as `url`, `token`
and `tokenFile` are preserved; a new file is mode 0600). A re-run without
`--campaigns` does not change an existing campaigns setting.

The unit runs `<opencode> serve --service` and its `ExecStartPost` calls the
installed helper `<store>/configs/current/systemd/zubug-campaign-location.py`
to make one authenticated `GET /api/location?location[directory]=<workspace>`
with the service password in
`${XDG_STATE_HOME:-~/.local/state}/opencode/service.json`. Its environment
carries the install's resolved HOME and XDG directories, a PATH starting with
the install bin dir (`zb`), the store's current `bin` and the resolved
`opencode` directory, then `/usr/local/bin:/usr/bin:/bin`; `ZUBUG_DATA`,
`ZUBUG_CACHE` and `ZUBUG_WORKSPACE` for this store/workspace; and
`ZUBUG_CONFIG_DIR` when the install ran with one, so the service finds the
saved `zb` login under `${XDG_CONFIG_HOME:-~/.config}/zubug/credentials.json`
(or that override). The unit's working directory is the workspace. Roll back
the boot unit with `systemctl --user disable --now zubug-campaign.service` and
remove the unit file; the OpenCode config setting can stay off.
Restart OpenCode after an upgrade or `zb init --rollback`. The workspace
plugin path does not change between releases, but its target does, and a
running OpenCode keeps the old resolution: it drops the `zubug` plugin
without logging, and `opencode reload` does not bring it back. A restart
interrupts running sessions, so wait for them to finish, then run
`opencode service restart` for the background service, restart any other
OpenCode server yourself, then check that `zubug` is listed by
`opencode api get "/api/plugin?location%5Bdirectory%5D=<workspace>"` (the list
can be empty for a few seconds after a start). `install.sh` prints this
reminder when it replaces an existing release.

Every workspace gets the full pipeline: all agents, commands, plugins and
skills from `configs/` are linked. `zb init` reconciles the managed links with
the installed release (stale managed links removed, unmanaged files left
untouched), and `zb workspace check` / `zb doctor` validate that full link set.

`zb-linux-x86_64` is published for Linux x86_64 and downloads without auth; on
other OS/arch (or if the asset is missing), build locally
(`cargo build --release --manifest-path Cargo.toml`) and run
`ZB_BINARY_PATH=<path-to-zb> ./install.sh <workspace>`.

`zb workspace check` checks the pointer, the workspace, the workspace links, the
workspace marker, the rendered `{{ZUBUG_WORKSPACE}}` text and the installed
commit against the repo HEAD. `zb workspace move` re-renders the active
release with the new workspace path; `zb init --rollback` re-renders the
release it rolls back to, so the check stays green after a move.

### Remote node and troubleshooting

- `zb` is a compiled binary (no interpreter to locate), but it shells out
  to `git` and `curl`; both must be on PATH in every shell that runs it.
  Subagent shells need the same PATH as the foreman shell.
- If `zb` is not found, the install bin dir (`ZUBUG_BIN_DIR` >
  `XDG_BIN_HOME` > `~/.local/bin`; see Runtime directories) is probably
  missing from PATH (see `zb init` above), or no install has happened yet:
  run `./install.sh` from the checkout first.
- A remote node whose `zb` account has no GitHub https credentials cannot
  `git fetch` origin. Apply by bundle instead: `git bundle create
  apply.bundle <old>..main` locally, copy it over, then as the store
  account in the checkout `git fetch <bundle> main && git merge --ff-only
  FETCH_HEAD`, then `./install.sh` from the checkout dir.
  `install.sh` runs the new release's `zb init` itself; a `zb init`
  started from an older release binary hands off to the current release
  binary once, so one install suffices.

## Agent recipes

```text
# Scope and policy for one program
get_record {kind: "program", ref: "example"}   # .scope[] | select(.bounty)
get_path {program: "example"}                  # then rg -i 'out of scope' <path>/policy.md

# Is the program open and paid before a PoC?
run_gate {program: "example", assetFrom: "finding:<slug>"}   # .result, .reasons[]

# Have I worked this before?
search_records {query: "cache poisoning", scope: "prior"}
search_records {query: "example", scope: "ledger", field: "target"}

# Resume a hunt
get_record {kind: "hunt", ref: "lane1"}        # .state, .findings

# What changed on a program? (events are rows in store.db)
get_path {platform: "hackerone"}               # store.db path
sqlite3 "$db" "SELECT data FROM events WHERE program = 'hackerone/example' ORDER BY seq DESC LIMIT 5" | jq -c '{ts, event, data}'
```

Read records via `get_record` / `list_records` / `list_findings` /
`search_records`, finding markdown artifacts via `read_artifact`, other
artifacts via `get_path` plus `jq`/`rg`, and the database with `sqlite3`.
Write only through the MCP tools.

## Write rules

- Record rows: written to `store.db` (SQLite, WAL mode) as one
  parameterized statement per record; identity columns plus the record as
  JSON. Readers never see a half-written record.
- Artifact files (`policy.md`, `FORM.md`, generated views, imports): written to
  `<dir>/.zb-tmp-<random>`, flushed, `fsync`ed, then `os.replace`d over the
  target. Never `/tmp`.
- Any record whose keys or string values look like secrets is refused. Key
  prefixes (`sk-`, `sk_live_`, `ghp_`, `AKIA` and the like) count only at the
  start of a token, including after a `%XX`, `\n` or `\uXXXX` escape, so a slug
  such as `helpdesk-web-widget` is not a secret.
- Errors and warnings show a user or file value as at most its first 4
  characters and its length. Record refs, paths, field names and enum names are
  printed in full when they are shaped like one: no spaces or line breaks in a
  ref or field name (100 characters), printable in a path (300). URLs lose their
  credentials and query string.

## Scan exemptions

`zb doctor` flags secret-looking key names (`password`, `cookie`, ...) in
evidence files across the store even when the values are synthetic;
program policy snapshots (`programs/*/*/policy.md`) are not scanned. A
finding can exempt one file:

```json
"scan_exempt": [
  {"path": ".scratch/evidence/run.json", "sha256": "<64 hex>", "reason": "synthetic lab values"}
]
```

Set it with `update_finding` `set: ["scan_exempt=[...]"]` or in the import record.

- All three keys are required and non-empty. `path` is relative to the finding
  directory, must be under `.scratch/`, and appears once. No globs.
- It silences key-name hits only, and only while the file's SHA-256 matches.
  Value patterns (key prefixes, private-key headers, JWTs) still apply.
- A changed file is flagged again, with a `stale scan_exempt` message. A
  missing file is a warning.
- `zb import records` warns when an exemption's hash does not match the file the
  same line copies to that path. Import itself checks values, not key names.

Under a finding's `.scratch/`, a file that does not parse (a harness log with a
JSON name, for example) is a warning in `doctor` and import, not an error:

- `.json`: the whole file is scanned as plain text with the value patterns. Key
  names are not checked.
- `.jsonl`: lines that parse keep the key-name and value checks. Only the bad
  lines are scanned as plain text. One warning per file names them.

A matched value is still an error.

## Never in the store
Credentials, API keys, cookies, session IDs, OTPs, bearer tokens, private keys
or personal data. `zb` refuses secret-looking records and `zb doctor` reports
them. Source clones and build output go to the cache root (`$ZUBUG_CACHE` >
`$XDG_CACHE_HOME/zubug` > `~/.cache/zubug`), never the store.

## Doctor

Errors (exit 1): invalid JSON or JSONL (except unparsed `.scratch/` evidence,
see Scan exemptions), missing required key, bad enum, dangling
refs (`program.vendor`, `vendor.programs`, `hunt.program`, `hunt.findings`,
`finding.program`, `finding.hunt`), secret-looking keys or values in any
`.json`/`.jsonl`/`.md` (the `archive/` tree reports warnings instead and
program policy snapshots `programs/*/*/policy.md` are not scanned), leftover
`.zb-tmp-*` files, broken `POC.mp4` symlinks, a bad `config.json` shape, a
missing or broken `configs/current`, writable release directories, broken
workspace links or marker. A program snapshot whose frontmatter `sha256:`
does not match its body is an error (stale hash; refresh with
`fetch_policy`), as is an unreadable or non-UTF-8 policy snapshot.

Warnings: no workspace configured, policy snapshot older than 30 days, program
without `policy.md` (ineligible programs are exempt), missing required program
page snapshots (`<program dir>: missing program snapshots: ...`) and missing
platform rules (`<program dir>: missing platform rules ...` or `platform rules
missing ...`) for every eligible program, an open bounty program with no payout
band recorded
(`payout.rows` empty and no `payout.fetched_at`; a fetched band-less
`payout{rows: [], source, fetched_at}` counts as recorded; refresh with `fetch_policy`), unexpected entries in a finding directory, unparsed
`.scratch/` JSON, and a `scan_exempt` entry that matches nothing to waive.

Info (reported, never affecting the exit code): a finding `risk.reasons`
code outside the default vocabulary. Custom codes are allowed; this is only
a hint that the agent named a factor of its own.

`doctor --json` prints `{errors, warnings, info}`; text output prints
`ERROR`, `WARN` and `INFO` lines.
