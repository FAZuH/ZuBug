---
name: zubug-data
description: >-
  The ZuBug data store and how agents reach it: the zb MCP tools first, the
  `zb` CLI only for leaves without a twin and for shell pipelines. Use to
  look up a program's policy, scope and gate state, resume a hunt, and record
  hunts, findings and ledger entries. Triggers: program policy, scope, gate
  check, ledger, prior findings, hunt record, finding record, resume work.
---

# ZuBug data

Hunt data lives outside git in the store root (`--root` > `$ZUBUG_DATA` > nearest `.zubug` marker > `$XDG_DATA_HOME/zubug` > `~/.local/share/zubug`).
Records, events and the ledger are rows in `store.db` (SQLite, WAL);
finding and hunt directories hold artifacts (reports, `FORM.md`,
`NOTES.md`, evidence, git repos). `zb` is the only writer of record rows;
agents read records through the zb MCP tools (or `sqlite3`), finding markdown
artifacts through `finding_artifact_list` / `finding_artifact_show`, and
other artifacts with `rg` and `jq`. The workspace (`AGENTS.md`, agent and skill files) is installed
by the operator with `./install.sh` and `zb init`; never edit the
installed copies.

## MCP first

An agent reaches zb through its MCP tools, not the shell. Every CLI leaf
except the CLI-only ones has an MCP twin, named by its leaf path with
underscores: `finding_list`, `program_show`, `gate_check`, ...
Call the tool by that bare name. The OpenCode client namespaces it as
`zb.<tool>`; a permission rule's action is `zb_<tool>`.

Keep the CLI only for:

- a leaf with no MCP twin: `gc dedup`, `gc sweep`, `finding migrate`,
  `finding remote`, `serve`, `mcp proxy`, `auth login`, `auth logout`,
  `auth git-credential`, `video record`, `video frames`, `video scan`,
  `video fillcheck`;
- a shell pipeline whose point is the pipe: `| jq`, `| rg`, redirects,
  `$(...)` capture.

Calls below use `tool(field: value)`; a kv field takes the same
`key=value` strings as the CLI. `tools/list` carries every tool's full
schema.

## Resume and overview

- `status`: open and blocked hunts, findings by state, gate attention.
- `status(since: "2000-01-01")`: the same window as JSON.
- `config_show`: the stored config.

## Read

- `path(program: "example")`: absolute program dir (an error if it
  is missing). Also `path(finding: <slug>)`, `path(hunt: <slug>)`,
  `path(platform: <id>)`, `path(vendor: <id>)` and `path(ledger: true)`
  (the last three point at `store.db`, rows not files).
- `program_show(ref: "example")`: the program record (state, offers,
  gate, scope, payout).
- `gate_check(program: "example", assetFrom: "finding:<slug>")`: bound to
  the finding's asset in code; an empty asset BLOCKS first; records PASS,
  BLOCKED or RULED_OUT.
- `ledger_search(text: "cache poisoning")`: prior work, all fields.
- `hunt_list(state: "open", program: "example")`.
- `finding_list(program: "example")`, `finding_show(ref: <slug>)`.
- `finding_artifact_list(ref: <slug>, kind: "all|form|notes|video-review|critic")`:
  read-only JSON array of `{kind, round, path, bytes}` for finding markdown
  artifacts (`FORM.md`, `NOTES.md`, `.scratch/video/review/<round>/REVIEW.md`,
  `.scratch/critic/<round>/CRITIQUE.md`); numeric non-symlink round dirs only,
  missing items omitted, deterministic order (form, notes, video-review, critic;
  rounds ascending).
- `finding_artifact_show(ref: <slug>, path: "NOTES.md")`: one listed artifact
  verbatim; path is finding-relative with forward slashes and must match
  `FORM.md`, `NOTES.md`, or `.scratch/**/*.md`. Traversal, symlinks and
  symlink escapes, non-regular files, >2 MiB and non-UTF-8 are refused.

Never guess a record path: use `finding_artifact_list` / `finding_artifact_show`
for finding markdown artifacts, ask `path` first for other files, and the
`*_show` tool for records. `rg` is fine for text; use `jq` for JSON.

Pipelines that need the CLI stay shell:

```bash
p=$(zb path --program example)      # shell capture
rg -i 'out of scope' "$p/policy.md"
```

A program in state `ineligible` was already checked and ruled out.
`gate_check` records the check and reports `RULED_OUT` with the reason: do
not re-check the team.

## Write

Only through the zb tools (or the CLI for a leaf without a twin). Never
create, edit or delete store files with an editor, a shell redirect or
`git`. Two exceptions: agents write finding artifacts
(`FORM.md`, `NOTES.md`, `.scratch/*`) directly, and the finding history
commit in @zubug-workflow uses `git` inside the finding directory.

The one deletion exception: store paths are deleted only through
`zb gc sweep` (plan first with `gc_plan(finding: <finding>)` or
`gc_plan(hunt: <hunt>)`; categories and the keep-list are in
@zubug-workflow) and by `zb video record` deleting its own `raw.mp4` after
encode and final verify pass. No agent hand-deletes store paths.

- `program_set(ref: "example", kv: ["state=open"])`
- `program_set(ref: "example", kv: ['scope=[{"asset": "api.example.com", "bounty": true}]'])`
- `hunt_add(slug: "lane1", program: "example", asset: "api.example.com")`
- `hunt_add(slug: "lane2", program: "example", batch: "batch-a", date: "2000-01-01")`
- `hunt_set(ref: "lane1", kv: ["state=blocked", "summary=waiting on account"])`
- `finding_new(path: "hackerone/example/cache-poison", title: "Cache poisoning", hunt: "lane1")`
- `finding_set(ref: "cache-poison", kv: ["state=poc"])`
- `hunt_link(hunt: "lane1", finding: "cache-poison")`
- `ledger_add(target: "example/api", verdict: "rejected", reason: "duplicate")`
- `policy_fetch(program: "example")`
- `doctor`

Finding states have no `closed-negative`: that is a hunt state only.
A negative finding closes through its hunt (`hunt_set(ref: <hunt>,
kv: ["state=closed-negative"])`), and the package does not go to the critic.
When the platform later closes the finding with no pay, set `informative`
(or `not_applicable` when out of scope); a duplicate close is `duplicate`.
`zb` refuses a bad enum before any write.

Hunt refs are `<YYYY-MM-DD>-<slug>` or a bare slug when it is unique. `set`
takes `key=value`; dotted keys set nested fields; values that are valid JSON
are stored as JSON. Every program, finding and hunt `set` appends an event to
the program's event log in `store.db`, which is append-only.

`import_records` is operator-only: agents never run it.

## Work board

Lane cards (`lane_open`, `lane_list`, `lane_claim`, `lane_heartbeat`,
`lane_release`) are the shared task board across agents and machines on one
store. A card is claimed by one holder at a time; the claim, not the board
snapshot, is the truth.

- Read the board by program before posting or claiming:
  `lane_list(program: "example")`. The text board is 14 fixed tab-separated
  fields per card (lane, state, holder, display state, program, focus,
  overlap, priority, title, last activity, available, expires in, expiring,
  note) with claimable cards first.
- Give a card a `focus` slug naming the area (`idor`, `poc-video`). Before
  claiming, pick a focus complementary to the live cards on that program
  instead of duplicating one: `focus_overlap=1` only warns that another
  agent holds the same focus, it never blocks.
- When a verified PoC needs a recording, post a `poc-video` card (title,
  `sourceEvent`, `input`, `output`) without claiming it, and keep hunting on
  your own card: the video worker claims it from the board.
- Stopping mid-card: `lane_release(nonce: N, note: "...")` with no outcome.
  The card returns to open with a handoff note; the next holder's first
  progress heartbeat clears it. The note is also projected to
  `lanes/<hunt>/<kind>/handoff.md` in the lane dir (and removed when
  cleared), so the next holder can read it as a file or with `lane_show`.

## Never in the store

No credentials, API keys, cookies, session IDs, OTPs, tokens, private keys or
personal data. No source clones or build output: those go to the cache root
(`$ZUBUG_CACHE` > `$XDG_CACHE_HOME/zubug` > `~/.cache/zubug`). `zb` refuses
secret-looking records and `zb doctor` reports them.

Run `zb --help` or `zb <command> --help` for the CLI reference, or list the
MCP tools for the tool schemas.
