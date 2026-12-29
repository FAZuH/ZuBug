---
name: verify-zb
description: "Verify zb, the bug-bounty data store, through its real CLI and MCP surface (stdio and HTTP) using the repo-local control-zb harness (CLI, MCP, HTTP and headless-browser lanes), and the Agent Board server on its Unix socket under deploy/zb-serve/board. Use when proving zb behavior end to end, seeding a program, hunt or finding in an isolated store, running the payout gate, checking MCP tool parity, running the board server tests and socket API on Node 22, running the ZuBug plugin suite on Node 22, verifying the budgets, campaigns, machines, plugin, requests, grants, excluded-machine and Discord HTTP routes, driving the campaign, budgets, machines and permissions web pages in headless Chromium, or capturing and checking video, importing policies and records, and packaging and checking evidence. Repo-local dev tooling only; never installed."
---

# Verify zb

`zb` is a Rust CLI that owns writes, validation and path lookup for a
plain-file bug-bounty data store, plus an MCP server over stdio (`zb mcp`)
whose task tools run CLI leaves (a `default` toolset verified by required tool names, more behind
`--toolsets`; see `docs/zb.md`, Tools). There is no TUI and no daemon; the one long-lived `zb` process is
`zb serve`, the HTTP MCP and web server that `serve-probe`,
`campaigns-probe`, `campaign-requests-probe` and `web-probe` start and stop
inside a run. `web-probe` builds `web` and the server from the checkout under
test and drives the embedded campaign, budgets, machines and permissions pages
in headless Chromium over Chrome DevTools Protocol (no Playwright dependency).
Separately, `board-probe`
starts the repo-local Agent Board server
(`deploy/zb-serve/board/server.mjs`, Node 22) on a run-local Unix socket.
Otherwise verification means building the real binary once and
driving short-lived `zb` processes against a disposable store. The control
surface is `scripts/control-zb` in this directory (pstack is the
playbook set this skill was generated under; a lane is its control surface
for one app shape: the CLI+MCP lane is the default, and `web-probe` adds the
headless-browser lane over the embedded web UI). Commands below and in `features/` run from this
skill's directory
(`.opencode/skills/verify-zb/`), so the harness is spelled
`scripts/control-zb`; from the repo root the same helper is
`.opencode/skills/verify-zb/scripts/control-zb`. The helper resolves the
repo root from its own location either way, so `build` and `new-run` work
from any cwd when invoked by path.

Placeholders used below are bound at the top, here (command-signature notation such as `<args...>` in usage lines is the exception: it is defined by position in the signature itself): `<repo-root>` is the checkout
or worktree root containing `crates/cli/` and this skill tree; `<run>` is
the directory printed by `scripts/control-zb new-run`
(`<repo-root>/target/verify-runs/<id>/`, where `<id>` is a
timestamp-plus-pid unique per run); recipes write that directory as the
shell variable `"$RUN"`.

Read `features/README.md` first, then the feature file for the behavior
under proof. Replay its journey literally; never weaken a journey to make
it pass: a missing precondition is reported with the observed failure and
recorded in that feature's `Gotchas`.

## Launch

Build the binary once:

```bash
scripts/control-zb build
```

The helper resolves the repo root from its own location (`scripts/` sits
four directories below the root), so this runs
`CARGO_TARGET_DIR=<repo-root>/target cargo build --manifest-path
<repo-root>/Cargo.toml` anchored at `<repo-root>`, never at the
current directory, and prints the binary path
`<repo-root>/target/debug/zb`.

Binary resolution, first match wins: `$ZB_BINARY_PATH` if set and non-empty (an empty value is treated as unset, matching the helper's `-n` test), else
`<repo-root>/target/debug/zb`, else
`<repo-root>/crates/cli/target/debug/zb`, else `zb` on `PATH`. `doctor` prints
the resolved path.

Create one disposable run per proof:

```bash
RUN=$(scripts/control-zb new-run)
```

`new-run` creates `target/verify-runs/<id>/` holding
`instance/store/` (the isolated store), `instance/home/` (the isolated
`HOME`) and `evidence/` (proof artifacts). Run dirs live under `target/`
so they are gitignored and per-worktree, instead of the system temporary
directory (repo rule: never write there). Launch is complete when `doctor`
passes: the binary resolves, `--help` exits 0 and mentions `mcp`, the run
store initialises and doctors clean, and the MCP probe answers.

### Agent workspaces (parallel agents)

An agent that needs its own isolated store in parallel creates a named
workspace instead of a run (`<name>` is a caller-chosen name matching
`^[a-z][a-z0-9-]{0,62}$`; see features/09-agent-workspaces.md):

```bash
scripts/control-zb build   # once
WS=$(scripts/control-zb ws-create <name>)
eval "$(scripts/control-zb ws-env <name>)"
scripts/control-zb zb "$WS" -- <args...>   # or drive the binary with the eval'd env
scripts/control-zb mcp "$WS" -- <tool> [json]
scripts/control-zb ws-remove <name>        # your own name only, when done
```

`ws-create` makes `target/verify-ws/<name>/instance/{store,home,workspace,cache}`
plus `evidence/` and prints the workspace path. `ws-env` prints eval-safe
lines pinning `HOME`, `ZUBUG_DATA` (the workspace store), `ZUBUG_CACHE`,
`XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_RUNTIME_DIR` to it, plus
`OPENCODE_CONFIG_DIR`, `USER`, `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM`,
and unsets the remaining runtime overrides (`XDG_CACHE_HOME`, `XDG_DATA_HOME`,
`XDG_BIN_HOME`,
`ZUBUG_CONFIG_DIR`, `ZUBUG_BIN_DIR`, `ZUBUG_WEB_DATA_DIR`, `ZUBUG_SNAPSHOT`,
`ZUBUG_SERVE_TOKEN_FILE`, `ZUBUG_ADMIN_TOKEN_FILE`, `ZUBUG_PROJECT_CONFIG_DIR`,
`DISCORD_NOTIFY_SECRETS_FILE`, `ZB_BUGCROWD_TOKEN_FILE`,
`ZB_BUGCROWD_API_TOKEN`, `ZUBUG_INSTALL_REEXEC`). A workspace path works
unchanged wherever a run path
does (`doctor`, `zb`, `mcp-probe`, `serve-probe`, `campaigns-probe`,
`campaign-requests-probe`, `gc-probe`, `web-probe`, `board-probe`), so parallel
agents drive separate workspaces without interfering. `ws-remove <name>`
removes only that name's `instance/` and keeps its `evidence/`, exactly as
`cleanup` does for a run; the run model above is unchanged.

## Doctor

```bash
scripts/control-zb doctor "$RUN"
```

Read-only with respect to everything outside the run (it initialises the
run store only if that store is not initialised yet). It prints one
`PASS`/`FAIL` line per check and exits nonzero on any `FAIL`:

- `binary`: the resolved binary path.
- `help`: the resolved binary's `--help` exits 0 and its output contains `mcp`.
- `init`: the run store was initialised (`zb --root <run>/instance/store init` exit 0),
  or was already initialised.
- `doctor`: `zb doctor` exit code, with its summary line
  (`doctor: N errors, M warnings`). Exit 0 is the pass; warnings on a fresh
  store (for example `no workspace configured`) are expected.
- `mcp`: the probe transcript asserts `protocolVersion` `2025-11-25`,
  that every required default tool name is present (unique, none prefixed
  `zb_`), `ping` and `path` ok, `responses=4` and an empty stderr.

Run `doctor` first whenever anything looks off, and after every build. The
full transcript is saved to `<run>/evidence/doctor.log`.

## Drive

Drive the CLI only through the pinned passthrough, and record writes and reads through the MCP passthrough:

```bash
scripts/control-zb zb "$RUN" -- doctor --json
scripts/control-zb mcp "$RUN" -- get_record '{"kind":"program","ref":"acme"}'
```

Every call runs the resolved binary with `--root <run>/instance/store <args>`,
inherited `XDG_*` and `ZUBUG_*` variables plus the test-only env list
scrubbed, `HOME` pinned to `<run>/instance/home` (with `XDG_CONFIG_HOME`
pinned to `<run>/instance/home/.config` and `OPENCODE_CONFIG_DIR` to
`<run>/instance/home/.config/opencode`; `XDG_STATE_HOME` and
`XDG_RUNTIME_DIR` are re-pinned to `<run>/instance/home/.local/state` and
`<run>/instance/home/.run` only when inherited non-empty, and left unset
otherwise so the child keeps the XDG defaults under HOME), `ZUBUG_DATA=` and
`ZUBUG_CACHE=` emptied (so config/cache resolve under the pinned HOME), the
current directory set to `<run>`, and the same extra isolation the test
fixtures use (`USER=tester`, git config pointed at `/dev/null`,
`ZUBUG_INSTALL_REEXEC` removed; see `crates/cli/tests/common.rs`). The
passthrough propagates the real exit code: 0 for help and successful
commands, 2 for parse errors and gate `BLOCKED`, 1 for command failures,
3 for gate `RULED_OUT`. The scrub also removes `ZB_BUGCROWD_TOKEN_FILE` and
`ZB_BUGCROWD_API_TOKEN` (plus the other test-only names in
`crates/cli/tests/common.rs`), so a journey that needs those overrides to
reach `zb` drives an explicit isolated environment directly instead: feature
02's stubbed `policy fetch` token-env precedence steps and feature 05's
`install.sh` step each spell out that command.

Minimal offline seed (fictional `acme` program; the same sequence the
feature map uses):

```bash
RUN=$(scripts/control-zb new-run)
scripts/control-zb doctor "$RUN"
scripts/control-zb zb "$RUN" -- init
scripts/control-zb mcp "$RUN" -- add_program '{"ref":"hackerone/acme","name":"Acme","state":"open"}'
scripts/control-zb mcp "$RUN" -- update_program '{"ref":"acme","set":["offers_bounties=true","scope=[{\"asset\":\"api.acme.com\",\"bounty\":true}]"]}'
scripts/control-zb mcp "$RUN" -- add_hunt '{"slug":"lane1","program":"acme","asset":"api.acme.com"}'
scripts/control-zb mcp "$RUN" -- create_finding '{"path":"hackerone/acme/cache-poison","title":"Cache poisoning","hunt":"lane1"}'
scripts/control-zb mcp "$RUN" -- run_gate '{"program":"acme","asset":"api.acme.com"}'
```

The last line exits 0 with result `BLOCKED` (`no policy snapshot`,
`missing program snapshots: scope, program, rules, rewards, excluded,
safe_harbor, testing`, `platform rules missing for hackerone: platform
record not found`). On a bare seed that is the honest outcome, not a
failure: capturing the JSON is the proof for feature 03. A `PASS`
needs the legacy policy snapshot plus the seven required program snapshots
and the `hackerone` platform record with its four required rules snapshots
seeded (see features/03-gate-check.md).

Drive MCP through the probe, which sends one verbatim JSON-RPC batch
(`initialize`, `notifications/initialized`, `tools/list`, `ping`,
`tools/call get_path`) to a short-lived `zb mcp` process pinned to the run
store:

```bash
scripts/control-zb mcp-probe "$RUN"
```

`mcp-probe` asserts protocol `2025-11-25`, the required default tools, a
`ping` result, and a `get_path` result containing the run store, then saves the transcript.

Drive `zb serve` through its probe, which starts the server on loopback with
a run-local 0600 token file, drives MCP over HTTP, opens one SSE stream, and
SIGTERMs it:

```bash
scripts/control-zb serve-probe "$RUN"
```

`serve-probe` asserts a 401 with an empty body on `/mcp` for a missing and
a wrong token (the MCP realm only), `initialize`, the required default tools, a `get_path` call,
one `notifications/zb_event`
SSE message for a program change made through MCP `update_program`, and a clean SIGTERM
exit 0; the assertions land in `<run>/evidence/serve-assertions.txt`.

## Evidence

Everything the helper drives lands in `<run>/evidence/`:

- `zb-NNN.log` per passthrough call: the command, the resolved binary, its
  stdout, its stderr and the final `exit_code=` line. A passthrough that
  never spawned because the binary is missing still writes its `zb-NNN.log`
  (the command, a `binary_missing:` line naming `ZB_BINARY_PATH` when
  set-but-invalid, and `exit_code=127`).
- `doctor.log` from `doctor`: each check and the captured `init`/`doctor`
  output.
- `mcp-transcript.jsonl`, `mcp-stderr.log` and `mcp-assertions.txt` from
  `mcp-probe` (and from the `mcp` check inside `doctor`). A probe that
  cannot spawn (binary missing) instead appends `mcp-probe.log` (the run,
  the `binary_missing:` reason and `exit_code=1`).
- `serve-assertions.txt`, `serve.log`, `serve.out`, `serve-sse.log` and the
  `serve-http-*.json` responses from `serve-probe`. The server token and the
  curl auth-header file live at `instance/server-token` and
  `instance/auth-header` (both 0600, removed with `cleanup`).
- `campaigns-assertions.txt`, `campaigns-detail.log`, `campaigns-seed.log`,
  `campaigns-doctor.json`, `campaigns-doctor.err`, `campaigns-serve.log`,
  `campaigns-serve.out`, the `campaigns-http-*.json`/`.headers` responses
  and `campaigns-probe.log` (skip/binary/python errors) from
  `campaigns-probe`. Its token, auth-header and cookie jars live under
  `instance/` (0600, removed with `cleanup`).
- `campaign-requests-assertions.txt`, `campaign-requests-detail.log`,
  `campaign-requests-seed.log`, `campaign-requests-doctor.json`/`.err`,
  `campaign-requests-serve.log`/`.out`, the
  `campaign-requests-http-*.json` responses, `campaign-requests-discord.json`/
  `.log` and `campaign-requests-probe.log` (skip/binary/python errors) from
  `campaign-requests-probe`. Its token, auth-header, cookie and fake-webhook
  files live under `instance/` (0600, removed with `cleanup`).
- `web-assertions.txt`, `web-detail.log`, `web-probe.log` (skip or
  prerequisite errors), `web-browser-check.log`, `web-build.log`,
  `server-build.log`, `web-seed.log`, `web-serve.log`/`.out` and
  `web-driver.log` from `web-probe`. Its token and Chromium profiles live
  under `instance/` (removed with `cleanup`); the shared npm cache lives at
  `<repo-root>/target/web-probe-npm-cache`.
- `board-assertions.txt`, `board-env.txt`, `board-npm-ci.log`,
  `board-tests.log`, `board-server.out`, `board-server.log`,
  `board-http-health.txt`, `board-http-settings.json` and
  `board-http-task.json` from `board-probe`.
- `plugin-assertions.txt`, `plugin-npm-ci.log` and `plugin-tests.log` from
  `plugin-probe`.

Proof standard: capture the action and the resulting state, not just the
final screen. After a mutation, read the record back through a second user
view (MCP `get_record`/`list_records`, `doctor --json`) and
keep both transcripts. Exit codes are part of the evidence. Report an
unreachable path with the attempted command and the unmet precondition;
never report a skipped entry point as verified through a different path.

## Cleanup

```bash
scripts/control-zb cleanup "$RUN"
```

`cleanup` removes only `<run>/instance/` (store, home and any workspace the
run created; the tree is first chmodded `u+w` without following symlinks,
since an installed release under it is read-only) and keeps
`<run>/evidence/` untouched; it refuses a run dir outside
`target/verify-runs/` or a direct child of
`target/verify-ws/`. There is no process to kill: `zb serve` is
stopped by `serve-probe`, `campaigns-probe`, `campaign-requests-probe` and
`web-probe` (SIGTERM, exit 0; `campaign-requests-probe` also stops its local
fake Discord webhook, `web-probe` stops its headless Chromium), `zb mcp proxy` exits on stdin
EOF, and `zb mcp` is a short-lived stdio process. Never kill by process
name. After cleanup, confirm `evidence/` still
exists; a cleanup that eats the proof fails the run.

## Helpers

All subcommands of `scripts/control-zb` (executable bash; `set -u`, quoted
throughout). `--help` prints the same list.

- `scripts/control-zb build`: build `zb` with
  `CARGO_TARGET_DIR=<repo-root>/target` and print the binary path.
- `scripts/control-zb new-run`: create
  `target/verify-runs/<id>/instance/{store,home}` (with `home/.local/state`
  and `home/.run`, mode 700) plus `evidence/`; print the run dir.
- `scripts/control-zb doctor <run>`: the checks above (read-only outside
  the run; initialises a fresh run store); exit 0 only when every check
  passes.
- `scripts/control-zb zb <run> -- <args...>`: pinned passthrough to the
  run store; output and exit code are teed into `evidence/`, and the real
  exit code propagates.
- `scripts/control-zb mcp <run> -- <tool> [json]`: call one MCP tool through
  `scripts/zb_mcp.py` pinned to the run store; output and exit code are teed
  into `evidence/`, and the real exit code propagates.
- `scripts/control-zb mcp-probe <run>`: drive the verbatim MCP batch,
  save the transcript to `evidence/`, assert the required default tools and
  protocol `2025-11-25`; exit nonzero on any failed assertion.
- `scripts/control-zb serve-probe <run>`: start `zb serve` on loopback with
  a run-local 0600 token, assert 401s, initialize, the required default tools, a `get_path`
  call, one SSE program event and a clean SIGTERM exit, saving everything to
  `evidence/serve-*`; exit nonzero on any failed assertion.
- `scripts/control-zb campaigns-probe <run>`: start `zb serve` on loopback with
  a run-local 0600 token and cover the admin-only `/api/budgets`,
  `/api/campaigns*` and `/api/machines*` routes, the bearer
  `/plugin/check-in` and `/plugin/slots/{slot}` routes, and the
  `/api/auth/check` role contract the proxy uses for `/board/*`. On a build
  whose `zb doctor --json` reports a store schema version below 5 it prints
  `SKIP campaigns`, exits 0 and writes no route assertions; schema 5 or
  higher runs them (404 fails), and an unreadable schema version fails;
  evidence lands in `<run>/evidence/campaigns-*` (including
  `campaigns-doctor.json`); exit nonzero on any failed assertion.
- `scripts/control-zb campaign-requests-probe <run>`: start `zb serve` on
  loopback with a run-local 0600 token and a local fake Discord webhook, and
  cover `/api/requests?status=pending`, `POST /api/requests/{id}/decision`,
  `POST /api/campaigns/{id}/grants/{grant}/revoke`, `GET`/`POST
  /api/machines/{name}` `excluded`, `PUT`/`DELETE /plugin/requests/{id}`,
  check-in `open_requests`/`decisions`/`applied` and slot reason `excluded`.
  On a build whose `zb doctor --json` reports a store schema version below 6
  it prints `SKIP campaign-requests`, exits 0, starts no server and writes no
  route assertions; schema 6 or higher runs them (404 fails), and an
  unreadable schema version fails; evidence lands in
  `<run>/evidence/campaign-requests-*`; exit nonzero on any failed assertion.
- `scripts/control-zb web-probe <run>`: build `web` and `zb` from the
  checkout under test (`npm ci --prefer-offline --no-audit --no-fund`,
  `npm run build`, then `cargo build --locked --manifest-path
  <repo-root>/Cargo.toml --bin zb` after touching
  `crates/server/src/web.rs`), start `zb serve` on loopback with a run-local
  0600 token and seed one program plus three healthy check-ins, then drive
  the campaigns, budgets, machines and permissions pages in headless
  Chromium over Chrome DevTools Protocol at 1280x800 and 390x844, including
  campaign lifecycle, budget save, machine switches, every request decision,
  the refusal cascade, grant revoke, waiting counts and reviewer redirect.
  On a head whose page files are absent, or with no usable Chromium or Node
  WebSocket, it prints `SKIP web`, exits 0 and leaves the assertion file
  empty; a full run keeps the wrapper's build, seed and start assertions
  plus the driver lines and `shutdown` (42 lines); evidence lands in
  `<run>/evidence/web-*` and `server-build.log`; exit nonzero on any
  failed assertion or build.
- `scripts/control-zb gc-probe <run>`: seed a synthetic gc fixture in
  the run store (terminal finding with build output, keep-list
  sentinels and duplicate files) and assert `zb gc plan` leaves the
  store unchanged, `zb gc dedup` hardlinks to one inode idempotently,
  `zb gc sweep` dry-run vs `--approved-only` respects the
  keep-list, and `zb gc register`/`registry list` roundtrip one remote
  hash with a pinned worktree never eligible; evidence lands in
  `<run>/evidence/gc-*`.
- `scripts/control-zb board-probe <run>`: select Node 22 (the CI
  version; `BOARD_NODE` overrides), run `npm ci` in
  `deploy/zb-serve/board` of this worktree, run explicit
  `node --test` calls for `server.test.mjs` and `block-expiry.test.mjs`
  on Node 22 and require a positive TAP pass count for each, then start
  `server.mjs` on a run-local `BOARD_DATA` and relative `BOARD_SOCKET`
  and check `/healthz`, exact default `/board/api/zubug/settings` JSON
  and a created `/board/api/tasks` task; evidence lands in
  `<run>/evidence/board-*`.
- `scripts/control-zb plugin-probe <run>`: select Node 22 (same as
  `board-probe`), run `npm ci` in `deploy/zb-serve/board` of this worktree,
  then run `bun test` in `configs/plugins/zubug` with Node 22 first on
  `PATH`, `HOME` and `TMPDIR` under the run, and require a summary with
  `pass > 0`, `fail 0` and a positive `Ran N tests across M files` line;
  evidence lands in `<run>/evidence/plugin-*`.
- `scripts/control-zb cleanup <run>`: remove `<run>/instance/` only;
  keep `evidence/`.
- `scripts/control-zb ws-create <name>`: create
  `target/verify-ws/<name>/instance/{store,home,workspace,cache}` plus
  `evidence/`; print the workspace path.
- `scripts/control-zb ws-list`: list live agent workspaces
  (`<name>\t<path>` per line, sorted).
- `scripts/control-zb ws-env <name>`: print eval-safe lines pinning
  `HOME`, `ZUBUG_DATA`, `ZUBUG_CACHE`, `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME` and `XDG_RUNTIME_DIR` to workspace `<name>` and
  unsetting the other runtime overrides.
- `scripts/control-zb ws-remove <name>`: remove only workspace `<name>`'s
  `instance/` (and any stray `.opencode`); keep `evidence/`.

Dependencies: `cargo` for `build` and `web-probe`, `python3` to parse the MCP probe
transcript, board JSON responses, the campaigns and campaign-requests
probes and the campaign-requests SQLite expiry fixture (the probes fail
loudly if `python3` is missing rather than guessing at the JSON), `curl`
for `serve-probe`, `board-probe`, `campaigns-probe` and
`campaign-requests-probe`, Node 22 with `npm` for `board-probe` and
`plugin-probe` (`BOARD_NODE` names the binary; otherwise `node` on `PATH`
or a `mise`-installed `22.x`), `bun` for `plugin-probe`, and for
`web-probe` Node with global `fetch`
and `WebSocket`, `npm`, `cargo` and a headless Chromium
(`WEB_PROBE_CHROMIUM` names the binary; otherwise `chromium`,
`chromium-browser`, `google-chrome` or `google-chrome-stable` on `PATH`).
`web-probe` adds no npm package (no Playwright); it uses Node's built-in
`fetch` and `WebSocket` over Chrome DevTools Protocol.

## Gotchas

- No TUI and no daemon. `zb mcp` speaks one compact JSON-RPC message per
  line on stdio and exits 0 on EOF; `zb serve` is the one long-lived
  process, and only `serve-probe`, `campaigns-probe` and
  `campaign-requests-probe` start it (loopback, ephemeral port, run-local
  token) and stop it with SIGTERM.
- `--root` pins the store only. Without also scrubbing inherited
  `XDG_*`/`ZUBUG_*` overrides, pinning `HOME` and emptying
  `ZUBUG_DATA`/`ZUBUG_CACHE`, resolution can pick a host XDG or ZUBUG path
  or fall through the `.zubug` ancestor walk to the real
  `~/.local/share/zubug` store. Always drive through the helper (or
  replicate the fixture env in `crates/cli/tests/common.rs` exactly).
  Resolution order is `--root`, then `$ZUBUG_DATA`, then the nearest
  `.zubug` ancestor (a workspace marker redirects to its store), then
  `$XDG_DATA_HOME/zubug`, then `~/.local/share/zubug`.
- Bare `zb init` (no DIR argument) on a store with no workspace pointer
  in `config.json` is store-only: it writes only the `.zubug` store marker,
  `programs/ hunts/ findings/ archive/` and `store.db`, then stops
  (init does not create `platforms/`, `vendors/` or `ledger.jsonl`).
  With a workspace pointer recorded (or
  a DIR argument) it instead takes the workspace-setup path from the
  installed release, and fails with `no installed release ... run
  install.sh first` when there is none (feature 05).
- Gate `PASS` needs the legacy policy snapshot: `policy.md` under the program
  dir plus `policy={fetched_at, source, sha256}` metadata whose hash matches
  the normalized snapshot body (the shape `tests/part1.rs` seeds). It also
  needs all seven required program page snapshots (`scope`, `program`,
  `rules`, `rewards`, `excluded`, `safe_harbor`, `testing`) and a platform
  record with its four required snapshots (`code_of_conduct`, `disclosure`,
  `severity`, `excluded`). A bare seed has none, so `run_gate` honestly
  returns `BLOCKED` with reasons `no policy snapshot`,
  `missing program snapshots: scope, program, rules, rewards, excluded,
  safe_harbor, testing` and `platform rules missing for hackerone: platform
  record not found`. A required snapshot counts only when the latest version of
  its `(kind, name)` has visible text (not whitespace-only or invisible-only)
  or was saved checked `notStated: true`; an older text version does not cover a
  newer textless one, and an automatic fetch with no visible text (including
  title-only/noscript-only HTML) fails and leaves the kind missing. `policy.source` is recorded metadata the gate
  never reads (it gates on `fetched_at` age and the `sha256` match alone;
  seeding `source` matches `tests/part1.rs` but is not load-bearing).
  `run_gate` also mutates the program record (gate
  state, `checked_at`, a `gate_check` event) even when blocked, once
  bound-asset resolution succeeds; a bound-mode refusal errors before any
  record is written (feature 03).
- Live network paths are excluded offline: live MCP `fetch_policy` (its offline
  stand-in is the stubbed fake-`curl` journey in feature 02) and the
  `install.sh` binary download. For install, pass a locally built binary via
  `ZB_BINARY_PATH` (feature 05).
- Run dirs live under `target/verify-runs/` (gitignored, per-worktree)
  instead of the system temporary directory, per the repo rule against
  writing there. Accepted deviation from the repo scratch rule
  (`.scratch/<topic>/`): `.scratch/` holds session specs and tickets,
  while per-run stores belong with build output under `target/` so
  evidence survives cleanup without dirtying the tree.
- This skill is repo-local dev tooling. `install.sh` ships `configs/` plus
  the `zb` binary as `bin/zb` only, so nothing under `.opencode/skills/verify-zb/` is ever installed
  into a store or workspace.
- The SPA shell at `GET /` is embedded from the gitignored
  `crates/cli/web-dist/` build, so a fresh worktree without
  `cd web && npm ci && npm run build` answers `404` on `GET /` while the
  API and MCP routes work normally. Record that as a missing `web-dist`
  precondition and skip the static-shell check; do not attribute it to a
  server change (feature 07). `web-probe` builds `web` itself before
  starting the server.
- `board-probe` runs `npm ci` in the worktree's `deploy/zb-serve/board`
  (leaving untracked `node_modules` there, ignored by the repo
  `.gitignore`) and needs Node 22, the CI `setup-node` version; the board
  Dockerfile's Node 24 is runtime only. Run it in a throwaway worktree;
  it drives the server on its Unix socket and does not start Docker,
  Compose, the proxy or a `zb serve` store. It unsets inherited
  `BOARD_*` knobs (including `BOARD_CLOCK_FILE`, `BOARD_SNAPSHOT_SECONDS`,
  `BOARD_BLOCK_CHECK_SECONDS`) and `NODE_OPTIONS` for `npm ci`, the tests
  and the server. The tests' short `TMPDIR` symlink under
  `${TMPDIR:-/tmp}` is an accepted deviation from the repo rule against
  writing there (the socket path limit); it is removed on normal exit,
  including SIGTERM, but a SIGKILL leaves it, and a `TMPDIR` too long for
  the socket fails the probe before creating it.
- `plugin-probe` runs the plugin suite (`bun test` in
  `configs/plugins/zubug`) against a fake OpenCode host and a fake
  `/plugin/*` server, not a live OpenCode host or a real `zb serve`; the
  board and memory suites spawn the real board server, so it runs `npm ci`
  in `deploy/zb-serve/board` first and needs Node 22 (same as
  `board-probe`). The suite takes several minutes and writes fixtures
  under the repository `.scratch/zubug-plugin-tests` (gitignored, removed
  after each test). Server-side `/plugin/*` behavior is feature 12
  (`campaigns-probe`); contract drift between the fake and the real server
  is not caught by this probe alone.
- `web-probe` builds `web` and `zb` from the checkout it runs in; it
  re-embeds the SPA by touching `crates/server/src/web.rs` before
  `cargo build --locked --manifest-path <repo-root>/Cargo.toml --bin zb`
  and uses only that checkout's
  `target/debug/zb`. A head without `web/src/views/campaigns/campaigns-view.tsx`,
  `budgets-view.tsx`, `machines-view.tsx` or `permissions-view.tsx` prints
  `SKIP web`, exits 0 and writes no assertions; an absent/unusable Chromium
  or Node without global `WebSocket`/`fetch` is also a SKIP, while missing
  `node`/`npm`/`cargo` or a failed build fails. The npm cache is shared at
  `<repo-root>/target/web-probe-npm-cache` (`--prefer-offline`; a cold cache
  still needs network), and Chromium profiles are throwaway under
  `<run>/instance/`. Do not mutate a checkout under test for a failure
  proof; the assertion names are the stable handles (`campaigns_page`,
  `decision_refuse_cascade`, `grant_revoke`, `reviewer_redirect`, ...).
  `web-probe` appends to `web-assertions.txt` and `web-detail.log` after the
  wrapper initializes them; it must never truncate the wrapper's
  `web_build`, `server_build`, `seed` and `server_start` lines, and a
  nonzero driver exit with no failed assertion appends `web_driver=fail`.
