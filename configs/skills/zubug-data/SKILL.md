---
name: zubug-data
description: >-
  The ZuBug data store (zb MCP tools, CLI exceptions, snapshots, work board
  zboard_*) and HuntDeck read-only integration. Use for any store read/write,
  program snapshot capture, HuntDeck scope diff query, or task-board call.
---

# ZuBug data

Store root is `{{ZUBUG_DATA}}` (`store.db`, SQLite WAL); build/proxy/browser cache is `{{ZUBUG_CACHE}}`. Never edit `store.db` directly or hardcode store paths.

## MCP First

Use `zb` MCP tools (`tools/list` has every schema). `zb mcp connect` registers `default`, `stages`, `wiki`, `ops`, and `programs`. Only `scout` may allow `add_program`, `update_program`, `save_snapshot`, and `fetch_snapshot`; every other shipped agent denies them.

CLI stays only for operations with no MCP tool: `file pull`/`push`/`status`, `gc dedup`/`sweep` (and `gc register` in server mode), `finding migrate`/`remote`, `init`, `import`, `workspace move`, `serve`, `mcp connect`/`proxy`, `auth login`/`logout`/`git-credential`, `video record`/`frames`/`scan`/`fillcheck`, `config`, `doctor`, `wiki init`/`pull`, and shell pipes (`| jq`, `| rg`). Record commands on the CLI are refused.

## Core Read & Write Calls

- Overview: `get_status()`, `list_records(kind: "program" | "platform" | "hunt" | "snapshot_gaps" | "gc")`, `list_findings(program, state, ready, withPrice)`. Always follow `next_offset`.
- Read one: `get_record(kind: "program" | "finding" | "price", ref)`, `get_path(program | finding | hunt)`, `read_artifact(ref, kind/path)` (allowlist: `FORM.md`, `NOTES.md`, `.scratch/**/*.md`, ≤2 MiB).
- Prior work: `search_records(query)` (ledger hits are full entries; never pass `ledger.jsonl:N` to `get_record`).
- Gate: `run_gate(program, assetFrom: "finding:<ref>" | "hunt:<ref>", live?)`.
- Write: `add_program`, `update_program` (`scout` only), `add_hunt`, `update_hunt`, `create_finding`, `update_finding` (always full `<platform>/<handle>/<slug>` ref for `state=...`), `add_ledger_entry`, `set_report`, `set_compliance`, `set_poc`, `set_video`, `set_receipt`, `attach_file`, `package_evidence`, `commit_finding`, `render_stages`, `plan_gc`.
- Finding states have no `closed-negative` — close negatives on the hunt (`update_hunt(..., set: ["state=closed-negative"])`).

## Program Snapshots & Login Walls

`run_gate` requires 7 program snapshots (`scope`, `program`, `rules`, `rewards`, `excluded`, `safe_harbor`, `testing`) and 4 platform snapshots (`code_of_conduct`, `disclosure`, `severity`, `excluded`). `fetch_policy` fills only `rules` (pass `url` for a custom public URL).

- Public non-JS page: `fetch_snapshot(program|platform, kind, name, url)` first (empty visible text is refused).
- JS or login-gated page: `fetch_snapshot` with `login: true` (owner-connected browser, allowlisted hosts only).
- Page honestly omits a kind: `save_snapshot(..., notStated: true, source: "<url>")` (never for failed captures).
- Login wall: refused without writing; report to the owner to log in by hand. Mark an earlier walled version with `save_snapshot(..., source: "<url>", loginWall: true)`.
- Missing browser: report `Needs: snapshot capture failed: login browser not configured (owner must connect the browser by hand)`.
- Old server rejecting `login` / `loginWall`: report `Needs: snapshot capture failed: login browser not configured (server upgrade needed)`.

## HuntDeck Read-Only Integration

When HuntDeck runs locally (`http://127.0.0.1:8080`, no auth by design), treat it strictly **read-only**:

- Fresh 30d in-scope changes: `GET /api/v1/changes?since=30d&kind=scope_added,scope_updated&field=in_scope` (always skip `new_value=false` — `scope_added` also carries out-of-scope additions!).
- Program ranking / HuntScore: `GET /api/v1/programs?sort=huntscore&limit=20`
- Bulk scope match: `GET /api/v1/match?host=<host>` or piped `POST /api/v1/match?format=txt`.
- Own reports & dupe stats: `GET /api/v1/reports?status=open|you|stale|duplicate`.
- Test creds (read-only only): always append `?ask=0` (`GET /api/v1/programs/{platform}/{handle}/credentials?ask=0`). Never auto-accept invites or claim pools without user approval.
- Authority: **`zb` `run_gate` remains the authoritative scope gate**; HuntDeck supplies discovery, diffs, HuntScore, and report stats.

## Work Board (`zboard_*`)

Hunt tasks live on `zboard_*` (`board_*` is for cross-session/chief notes; `papercuts` is for friction).

- `planner` lists `zboard_tasks`, sets a unique `focus` slug, claims the task, and passes its number to `worker` (or optional `poc-video`). `scout` and `environment` run without a task.
- Subagents only renew (with progress notes) or release their claimed task; only `planner` completes, fails, or blocks it. Ask for another task via `zboard_task({"action": "request", "note": "..."})`.
- Share dead ends, rate-limit signals, and reusable primitives on the program channel (`zboard_post({"program": "<p>/<h>", "text": "..."})`). Never post secrets or raw target responses. Read the channel by its `#N` thread ID.

## Server Workspace (appendix)

Only when `zb file status` prints `server: <url>`: run `zb file pull --finding|--hunt|--program <ref>` before reading/editing under `{{ZUBUG_CACHE}}/work/`, run `zb file push` before server tools (`check_finding`, `set_*`, `attach_file`, `commit_finding`), and register local clones with `zb gc register`.

## Never in the Store

No passwords, API keys, cookies, tokens, OTPs, private keys, or personal data. Secrets stay in `deadbolt`. Clones, builds, proxy flows, and browser profiles stay in `{{ZUBUG_CACHE}}`.
