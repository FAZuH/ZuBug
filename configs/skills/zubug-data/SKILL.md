---
name: zubug-data
description: >-
  The ZuBug data store and how agents reach it: the zb MCP tools first, the
  `zb` CLI only where no tool exists and for shell pipelines. Use to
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
artifacts through `read_artifact`, and
other artifacts with `rg` and `jq`. The workspace (`AGENTS.md`, agent and skill files) is installed
by the operator with `./install.sh` and `zb init`; never edit the
installed copies.

## MCP first

An agent reaches zb through its MCP tools, not the shell. Each tool does one
task, and `tools/list` carries every schema. `zb mcp connect` registers the
`default`, `stages`, `wiki` and `ops` toolsets under a server named `zb-<id>`:
in Code Mode call `tools["zb-<id>"].<tool>`. A permission rule's action is
`zb-<id>_<tool>`, so rules are written `zb*_<tool>`.

Keep the CLI only for:

- what has no MCP tool: `gc dedup`, `gc sweep`, `finding migrate`,
  `finding remote`, `finding git-init`, `finding sync-setup`, `init`, `import`,
  `workspace move`, `serve`, `mcp connect`, `mcp proxy`, `watch events`,
  `auth login`, `auth logout`, `auth git-credential`, `video record`,
  `video frames`, `video scan`, `video fillcheck`;
- admin operations, which `connect` does not register: adding or setting a
  program, vendor or platform, `config`, `doctor`, `workspace show`/`check`,
  `auth status`, `wiki init`/`pull`/`note remove`;
- a shell pipeline whose point is the pipe: `| jq`, `| rg`, redirects,
  `$(...)` capture.

Calls below use `tool(field: value)`. Record references are `ref`, free text is
`query`, a `set` field takes the same `key=value` strings as the CLI, and long
lists page with `limit` and `offset`.

## Resume and overview

- `get_status()`: open and blocked hunts, findings by state, gate attention.
- `get_status(since: "2000-01-01")`: the same, with changes since that date.
- `zb config show`: the stored config.

## Read

- `get_path(program: "example")`: absolute program dir (an error if it
  is missing). Also `get_path(finding: <slug>)`, `get_path(hunt: <slug>)`,
  `get_path(platform: <id>)`, `get_path(vendor: <id>)` and `get_path(ledger: true)`
  (the last three point at `store.db`, rows not files).
- `get_record(kind: "program", ref: "example")`: the program record (state, offers,
  gate, scope, payout).
- `run_gate(program: "example", assetFrom: "finding:<slug>")`: bound to
  the finding's asset in code; an empty asset BLOCKS first; records PASS,
  BLOCKED or RULED_OUT.
- `search_records(query: "cache poisoning")`: prior work (ledger, finding
  metadata, hunt summaries). Lists and searches return one page: follow
  `next_offset`. A long record continues from `offset`.
- `list_records(kind: "hunt", state: "open", program: "example")`.
- `list_findings(program: "example")`, `get_record(kind: "finding", ref: <slug>)`.
- `read_artifact(ref: <slug>, kind: "all|form|notes|video-review|critic")`:
  read-only JSON array of `{kind, round, path, bytes}` for finding markdown
  artifacts (`FORM.md`, `NOTES.md`, `.scratch/video/review/<round>/REVIEW.md`,
  `.scratch/critic/<round>/CRITIQUE.md`); numeric non-symlink round dirs only,
  missing items omitted, deterministic order (form, notes, video-review, critic;
  rounds ascending).
- `read_artifact(ref: <slug>, path: "NOTES.md")`: one listed artifact
  verbatim; path is finding-relative with forward slashes and must match
  `FORM.md`, `NOTES.md`, or `.scratch/**/*.md`. Traversal, symlinks and
  symlink escapes, non-regular files, >2 MiB and non-UTF-8 are refused.

Never guess a record path: use `read_artifact`
for finding markdown artifacts, ask `get_path` first for other files, and
`get_record` for records. `rg` is fine for text; use `jq` for JSON.

Pipelines that need the CLI stay shell:

```bash
p=$(zb path --program example)      # shell capture
rg -i 'out of scope' "$p/policy.md"
```

A program in state `ineligible` was already checked and ruled out.
`run_gate` records the check and reports `RULED_OUT` with the reason: do
not re-check the team.

## Write

Only through the zb tools (or the CLI where no tool exists). Never
create, edit or delete store files with an editor, a shell redirect or
`git`. Two exceptions: agents write finding artifacts
(`FORM.md`, `NOTES.md`, `.scratch/*`) directly, and the finding history
commit in @zubug-workflow uses `git` inside the finding directory.

The one deletion exception: store paths are deleted only through
`zb gc sweep` (plan first with `plan_gc(finding: <finding>)` or
`plan_gc(hunt: <hunt>)`; categories and the keep-list are in
@zubug-workflow) and by `zb video record` deleting its own `raw.mp4` after
encode and final verify pass. No agent hand-deletes store paths.

- `zb program set example state=open`
- `zb program set example 'scope=[{"asset": "api.example.com", "bounty": true}]'`
- `add_hunt(slug: "lane1", program: "example", asset: "api.example.com")`
- `add_hunt(slug: "lane2", program: "example", batch: "batch-a", date: "2000-01-01")`
- `update_hunt(ref: "lane1", set: ["state=blocked", "summary=waiting on account"])`
- `create_finding(path: "hackerone/example/cache-poison", title: "Cache poisoning", hunt: "lane1")`
- `update_finding(ref: "cache-poison", set: ["state=poc"])`
- `update_hunt(ref: "lane1", finding: "cache-poison")`
- `add_ledger_entry(target: "example/api", verdict: "rejected", reason: "duplicate")`
- `fetch_policy(program: "example")`
- `zb doctor`

Finding states have no `closed-negative`: that is a hunt state only.
A negative finding closes through its hunt (`update_hunt(ref: <hunt>,
set: ["state=closed-negative"])`), and the package does not go to the critic.
When the platform later closes the finding with no pay, set `informative`
(or `not_applicable` when out of scope); a duplicate close is `duplicate`.
`zb` refuses a bad enum before any write.

Hunt refs are `<YYYY-MM-DD>-<slug>` or a bare slug when it is unique. `set`
takes `key=value`; dotted keys set nested fields; values that are valid JSON
are stored as JSON. Every program, finding and hunt `set` appends an event to
the program's event log in `store.db`, which is append-only.

`zb import` is operator-only: agents never run it.

## Work board

Lane cards (`open_lane`, `list_lanes`, `claim_lane`, `heartbeat_lane`,
`release_lane`) are the shared task board across agents and machines on one
store. A card is claimed by one holder at a time; the claim, not the board
snapshot, is the truth.

- Read the board by program before posting or claiming:
  `list_lanes(program: "example")`. The text board is 14 fixed tab-separated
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
- Stopping mid-card: `release_lane(lane: <lane>, nonce: N, note: "...")` with no outcome.
  The card returns to open with a handoff note; the next holder's first
  progress heartbeat clears it. The note is also projected to
  `lanes/<hunt>/<kind>/handoff.md` in the lane dir (and removed when
  cleared), so the next holder can read it as a file or with `get_record(kind: "lane", ref: <lane>)`.

## Never in the store

No credentials, API keys, cookies, session IDs, OTPs, tokens, private keys or
personal data. No source clones or build output: those go to the cache root
(`$ZUBUG_CACHE` > `$XDG_CACHE_HOME/zubug` > `~/.cache/zubug`). `zb` refuses
secret-looking records and `zb doctor` reports them.

Run `zb --help` or `zb <command> --help` for the CLI reference, or list the
MCP tools for the tool schemas.
