---
name: zubug-data
description: >-
  The ZuBug data store and its only writer, the `zb` CLI. Use to look up a
  program's policy, scope and gate state, resume a hunt, and record hunts,
  findings and ledger entries. Triggers: program policy, scope, gate check,
  ledger, prior findings, hunt record, finding record, resume work.
---

# ZuBug data

Hunt data lives outside git in `$ZUBUG_DATA` (default `~/.local/share/zubug`).
Records, events and the ledger are rows in `store.db` (SQLite, WAL);
finding and hunt directories hold artifacts (reports, `FORM.md`,
`NOTES.md`, evidence, git repos). `zb` is the only writer of record rows;
agents read records through `zb` (or `sqlite3`) and artifacts with `rg`
and `jq`. The workspace (`AGENTS.md`, agent and skill files) is installed
by the operator with `./install.sh` and `zb init`; never edit the
installed copies.

## Resume and overview

```bash
zb status                          # open/blocked hunts, findings by state, gate attention
zb status --since 2000-01-01 --json
zb config show
```

## Read

```bash
p=$(zb path --program example)      # absolute program dir, exits 1 if missing
zb program show example | jq '.state, .offers_bounties'
zb program show example | jq '.scope[] | select(.bounty) | .asset'
rg -i 'out of scope' "$p/policy.md"
zb program show example              # pretty JSON through the CLI
zb gate check example --asset-from finding <slug> --json   # bound to the finding's asset in code; empty asset BLOCKS first; records PASS (0), BLOCKED (2), RULED_OUT (3)
zb ledger search 'cache poisoning'  # prior work, all fields
zb path --finding <slug>            # also --hunt; --platform, --vendor and
                                    # --ledger print store.db (rows, not files)
zb hunt list --state open --program example
```

Never guess a record path: ask `zb path` first for artifacts, and
`zb <kind> show` for records. `rg` is fine for text; use `jq` for JSON.

A program in state `ineligible` was already checked and ruled out. `zb gate
check` records the check and reports `RULED_OUT` (exit 3) with the reason: do
not re-check the team.

## Write

Only through `zb`. Never create, edit or delete store files with an editor, a
shell redirect or `git`. Two exceptions: agents write finding artifacts
(`FORM.md`, `NOTES.md`, `.scratch/*`) directly, and the finding history
commit in @zubug-workflow uses `git` inside the finding directory.

The one deletion exception: store paths are deleted only through
`zb gc sweep` (plan first with `zb gc plan --finding <finding>` or
`zb gc plan --hunt <hunt>`; categories and the keep-list are in
@zubug-workflow) and by `zb video record` deleting its own `raw.mp4` after
encode and final verify pass. No agent hand-deletes store paths.

```bash
zb program set example state=open
zb program set example 'scope=[{"asset": "api.example.com", "bounty": true}]'
zb hunt add lane1 --program example --asset api.example.com
zb hunt add lane2 --program example --batch batch-a --date 2000-01-01
zb hunt set lane1 state=blocked summary='waiting on account'
zb finding new hackerone/example/cache-poison --title 'Cache poisoning' --hunt lane1
zb finding set cache-poison state=poc
zb hunt link lane1 cache-poison
zb ledger add --target example/api --verdict rejected --reason 'duplicate'
zb policy fetch example
zb doctor
```

Finding states have no `closed-negative`: that is a hunt state only.
A negative finding closes through its hunt (`zb hunt set <hunt>
state=closed-negative`), and the package does not go to the critic. When
the platform later closes the finding with no pay, set `informative` (or
`not_applicable` when out of scope); a duplicate close is `duplicate`.
`zb` refuses a bad enum before any write.

Hunt refs are `<YYYY-MM-DD>-<slug>` or a bare slug when it is unique. `set`
takes `key=value`; dotted keys set nested fields; values that are valid JSON
are stored as JSON. Every program, finding and hunt `set` appends an event to
the program's event log in `store.db`, which is append-only.

`zb import records` is operator-only: agents never run it.

## Never in the store

No credentials, API keys, cookies, session IDs, OTPs, tokens, private keys or
personal data. No source clones or build output: those go to `$ZUBUG_CACHE`
(default `~/.cache/zubug`). `zb` refuses secret-looking records and `zb doctor`
reports them.

Run `zb --help` or `zb <command> --help` for the full CLI reference.
