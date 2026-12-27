# zb verification map

This directory is the maintained source for verifying the user-facing behavior of `zb`. Read the index before driving `zb`, then use the matching feature file as the recipe. Every journey drives the real binary through `scripts/control-zb`, the harness in this skill (see `../SKILL.md` for launch, doctor, evidence and cleanup).

## Baseline preconditions

- Build once with `scripts/control-zb build` and create a fresh run with `RUN=$(scripts/control-zb new-run)`.
- Run `scripts/control-zb doctor "$RUN"` and require every check to PASS before driving a journey.
- Commands assume this skill's directory (`.opencode/skills/verify-zb/`) as the working directory, so the harness is `scripts/control-zb`; from the repo root, prefix it as `.opencode/skills/verify-zb/scripts/control-zb`. Treat every command as literal; keep quoted names, flags and JSON values unchanged.
- Run CLI actions through `scripts/control-zb zb "$RUN" -- <args...>` and MCP tool calls through `scripts/control-zb mcp "$RUN" -- <tool> [json]`. Both pin `--root <run>/instance/store`, scrub inherited `XDG_*`/`ZUBUG_*` overrides plus test-only env such as `ZB_BUGCROWD_TOKEN_FILE`/`ZB_BUGCROWD_API_TOKEN`, pin `HOME` to the run home, empty `ZUBUG_DATA` and `ZUBUG_CACHE`, and record stdout, stderr and exit code in `<run>/evidence/`. Record writes and reads go through MCP tools; CLI commands that stay are `init`, `doctor`, `gc`, `config set`, `import`, `video`, `file`, `mcp`, `serve`, `auth`, `account`, `workspace`, `finding remote` and `finding migrate`.
- Never drive a store that was not created by this verification run. Never point the harness at a real store.
- `GET /` serves the SPA only when `crates/cli/web-dist/` is built (`cd web && npm ci && npm run build`); it is gitignored, so a fresh worktree returns `404` on the shell while the API/MCP routes work. Without that build, skip static-shell checks with the `web-dist absent` note rather than reporting a 404 as a failure (feature 07).
- Feature 14's `web-probe` builds `web` (`npm ci` and `npm run build`) and the server itself from the checkout under test, so it does not need `crates/cli/web-dist/` to exist beforehand; the `web-dist absent` skip above still applies to `serve-probe` and other static-shell checks on a fresh worktree.
- Feature 05 (install and workspace) and feature 02's stubbed `policy fetch` token-env precedence steps are exceptions to the baseline passthrough; each file states its own explicit isolated environment and preconditions.

## Driving conventions

- Start every recipe from the baseline state unless its preconditions say otherwise.
- A journey's `Preconditions:` line names state earlier journeys create (for example the `acme` seed from feature 02). If that state is missing, run the earlier journey in the same `RUN` first; if it still cannot be established, report the journey as failed with the goal and the reason in its `Gotchas`; never weaken the journey to make it pass.
- `zb` exits 0 on help and successful commands, 1 on command failures (including `doctor` with errors), 2 on parse errors and gate `BLOCKED`, and 3 on gate `RULED_OUT`. MCP tool calls exit 0 when the tool returns a result, including gate verdicts (`run_gate` `BLOCKED`/`RULED_OUT` ride in the JSON result) and `check_finding` verdicts; a tool error exits 1 with the message on stderr. Assert the exit code or result the journey names.
- After a mutation, confirm the result from a second user-facing view (MCP `get_record`/`list_records`, `doctor --json`, `workspace check`). A success message alone is not proof.
- Restore nothing in the run store: each run is disposable. Cleanup removes `<run>/instance/` only and must never remove proof artifacts.

## Proof and skip reporting

- CLI proof includes the command, stdout, stderr and exit code. The harness `zb-NNN.log` files in `<run>/evidence/` are that proof.
- MCP proof includes the full JSON-RPC transcript plus the assertion lines (`mcp-transcript.jsonl`, `mcp-assertions.txt`); single tool calls through `scripts/control-zb mcp` also land in `zb-NNN.log`.
- Record the feature file and entry point used with every artifact set.
- Report an unreachable path with the attempted command and the unmet precondition.
- Do not report a skipped entry point as verified through a different path.
- After `scripts/control-zb cleanup "$RUN"`, confirm `<run>/evidence/` still exists and lists the transcripts and exit codes.

## Feature entry contract

Each feature file starts with an H1 title and one paragraph describing the user-visible behavior. It then uses exactly four H2 sections in this order.

1. `Sub-features` lists short IDs with one line for each behavior.
2. `How to get to it (user POV)` lists every user entry point.
3. `Driving it with scripts/control-zb` starts with `Preconditions:` and uses labeled bullets that pair each user action with an exact command and observable result.
4. `Gotchas` lists traps that can waste or invalidate a verification run.

Keep implementation details out of the map. Name only user paths, stable handles, required state, commands, and observable proof.

## Features

- [Store init and doctor](./01-store-init-doctor.md) covers bare store initialization, MCP `get_path`, and a clean `doctor` on a fresh store.
- [Program, hunt and finding](./02-program-hunt-finding.md) covers the offline seed: MCP `add_program`, `update_program`, `add_hunt`, `create_finding`, and reading every record back.
- [Gate check](./03-gate-check.md) covers the honest bare-seed `BLOCKED` outcome and the seeded-snapshot `PASS`.
- [MCP parity](./04-mcp-parity.md) covers the stdio MCP surface: initialize, tools/list (required default tools present), ping, and a `get_path` call.
- [Serve: HTTP MCP endpoint](./07-serve-http-mcp.md) covers `zb serve` over loopback in three auth realms: public shell/health/setup/login with no credential, Bearer-auth MCP and parseable git routes, and `zb_session` cookie-auth `/api` data (MCP over HTTP with the same required default tools, MCP token rotation, the SSE event stream, clean SIGTERM, and the client credential commands).
- [GC plan, dedup, and sweep](./06-gc.md) covers `zb gc plan` no-write proof, `zb gc dedup` inode/hash checks, and `zb gc sweep` dry-run vs approved-only keep-list behavior via `gc-probe`.
- [Install and workspace](./05-install-workspace.md) covers the heavy path: `./install.sh` rendering a release and `zb init <workspace>` wiring workspace links. (Verified by literal replay.)
- [Agent workspaces](./09-agent-workspaces.md) covers one-command isolated workspaces for parallel agents: `ws-create`/`ws-env`/`ws-list`/`ws-remove`, cross-workspace isolation proof, and evidence kept on remove.
- [Record files](./10-record-files.md) covers `zb file pull`/`push`/`status` from a client workspace against `zb serve`: a round trip, a conflict settled with `--overwrite`, and the local-store refusal.
- [Board server](./11-board-server.md) covers `deploy/zb-serve/board/server.mjs`: pinned `npm ci`, explicit `node --test` runs for `server.test.mjs` and `block-expiry.test.mjs` on Node 22 with positive per-file TAP counts, and the server itself answering `/healthz`, `/board/api/zubug/settings` and `POST /board/api/tasks` over a run-local Unix socket.
- [Campaigns, budgets, machines and plugin routes](./12-campaigns-server.md) covers `zb serve`'s admin-only `/api/budgets`, `/api/campaigns*` and `/api/machines*` routes, the bearer `/plugin/check-in` and `/plugin/slots/{slot}` routes, and the `/api/auth/check` role contract used by the board proxy (via `campaigns-probe`; skips builds below store schema 5, runs on schema 5 or higher).
- [Campaign requests, decisions, grants, excluded machines and Discord](./13-campaign-requests.md) covers `/api/requests`, request decisions, grant revoke, `excluded` machines, `PUT`/`DELETE /plugin/requests/{id}`, check-in `open_requests`/`decisions`/`applied`, slot reason `excluded`, and a local fake Discord webhook (via `campaign-requests-probe`; skips builds below store schema 6, runs on schema 6 or higher).
- [Web pages: campaigns, budgets, machines and permissions](./14-web-campaigns.md) covers the admin web pages at desktop 1280x800 and phone 390x844 in headless Chromium: campaign lifecycle, budgets save, machine switches, each permission decision, refusal cascade, grant revoke, waiting counts, no page errors and the reviewer redirect (via `web-probe`; builds web and server from the head under test, skips when the page files or a usable browser are absent).
- [Video capture and checks](./15-video.md) covers `zb video record` (`--check`, `--dry-run`, real record with `raw.mp4` removal and `takes.log`, failed-step stop), `zb video frames`, `zb video scan` (clean, hit, resume, lock, bad regex) and `zb video fillcheck` (pass, fail, tool error).
- [Import](./16-import.md) covers `zb import policies` (create, unchanged, update, error) and `zb import records` (dry run, apply, idempotent rerun, conflict/update/force, invalid lines, `--json`).
- [Evidence packages](./17-evidence.md) covers MCP `package_evidence` (deterministic zip and sidecar, missing evidence dir) and `check_finding` `check: "evidence"` (OK, tampered evidence, stale sidecar, missing zip, legacy deflate remedy).
- [OpenCode plugin: tests](./18-plugin.md) covers `configs/plugins/zubug`: `npm ci` in `deploy/zb-serve/board` and `bun test` on Node 22 with a positive pass count and zero failures (via `plugin-probe`; the suite uses a fake OpenCode host and fake `/plugin/*` server).
