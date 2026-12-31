# MCP parity

An MCP client (agent or editor) drives the same store without a shell: it starts `zb --root <run>/instance/store mcp` (with `<run>` the `new-run` directory), negotiates the protocol, lists the tools, pings, and calls `get_path`. The contract: tools are organised by task and each runs real CLI leaves as child processes, so behavior cannot drift. A bare connection lists the `default` toolset, which must contain the required tool names (`get_record`, `list_records`, `list_snapshots`, `read_snapshot`, `list_findings`, `search_records`, `read_artifact`, `check_finding`, `get_path`, `get_status`, `score_cvss`, `check_repo`, `add_ledger_entry`, `run_gate`, `fetch_policy`, `add_hunt`, `update_hunt`, `create_finding`, `update_finding`, `attach_file`, `commit_finding`); `--toolsets LIST` names exactly the sets to expose (`default`, `stages`, `wiki`, `ops`, `admin`, `programs`, `presence`, or `all`), and naming any set drops `default` unless `default` is named (for example `--toolsets stages` lists the 7 stages tools, never the default tools plus 7; `--toolsets programs` lists `add_program`, `update_program`, `save_snapshot` and `fetch_snapshot`) (`docs/zb.md`, Tools).

## Sub-features

- `mcp-initialize` answers protocol `2025-11-25` with server name `zb`.
- `mcp-tools-list` lists the `default` toolset, containing every required tool name (unique, none prefixed `zb_`), each named verb_noun (e.g. `get_record`).
- `mcp-ping` returns an empty result.
- `mcp-call-path` runs `get_path` and returns the pinned store path as text.
- `mcp-notify` sends `notifications/initialized`, which correctly gets no response.
- `mcp-toolsets` exposes exactly the named sets: `--toolsets programs` lists `add_program`, `update_program`, `save_snapshot` and `fetch_snapshot` and no default-only tool such as `get_path`.
- `mcp-connect-keep-http` keeps an existing HTTP URL in the workspace project config when `zb mcp connect --workspace <ws>` runs without `--http`/`--remote`, updating its toolsets (adding `programs` when missing) instead of replacing it with a local entry.

## How to get to it (user POV)

- Configure an MCP client with command `zb` and args `--root <run>/instance/store mcp` (absolute binary path if `zb` is not on the client's `PATH`).
- Send, one JSON object per line on stdio: `initialize` (id 1), `notifications/initialized`, `tools/list` (id `list-2`), `ping` (id 3), `tools/call` with name `get_path` (id 4).
- Read one JSON-RPC response per line on stdout; logs, if any, go to stderr.

## Driving it with scripts/control-zb

Preconditions:

- `RUN` (the `<run>` directory below) comes from `RUN=$(scripts/control-zb new-run)`.
- `scripts/control-zb doctor "$RUN"` passes, so the run store is initialised and the binary resolves.

- **Probe.** Run `scripts/control-zb mcp-probe "$RUN"`. Exit code `0`; `mcp-assertions.txt` prints `server_exit=0`, `protocol=2025-11-25`, `tools=<count>`, `tools_names=ok`, `tools_required=ok`, `ping=ok`, `path=ok` and `responses=4`.
- **Transcript shape.** Read `<run>/evidence/mcp-transcript.jsonl`. It holds exactly 4 response lines for the 5 request lines (the initialized notification is silent by design), with ids `1`, `"list-2"`, `3`, `4` in order. The `tools/list` response contains tool objects including every required default tool name; no name starts with `zb_` (the client adds the server name).
- **Call result.** In response id `4`, `result.isError` is `false` and `result.content[0].text` contains `<run>/instance/store`, the same path `get_path` returns in feature 01. That is the parity proof between the MCP and CLI entry points.
- **Doctor reuse.** `scripts/control-zb doctor "$RUN"` runs the same probe as its `mcp` check and rewrites these evidence files; a `doctor` PASS therefore also covers this feature's initialize/list surface.
- **Programs toolset.** Pipe a two-line batch (`initialize` id 1, then `tools/list` id 2) into `scripts/control-zb zb "$RUN" -- mcp --toolsets programs`. Exit code `0`; the `tools/list` result contains `add_program`, `update_program`, `save_snapshot` and `fetch_snapshot`, and does not contain `get_path` (naming a set drops `default`).
- **Connect keeps an existing HTTP URL.** Create the workspace dir (`mkdir -p "$RUN/instance/workspace"`), then run `scripts/control-zb zb "$RUN" -- mcp connect --workspace "$RUN/instance/workspace" --http http://127.0.0.1:8765 --json`. Exit code `0`; the JSON has `"registration": "direct-merge"` and `"url": "http://127.0.0.1:8765/mcp?toolsets=default,stages,wiki,ops,programs"`. Run `scripts/control-zb zb "$RUN" -- mcp connect --workspace "$RUN/instance/workspace" --json` again without `--http`: exit code `0`, the JSON still has that `url` and a `command` running `mcp proxy --url`, and the project file still holds the HTTP proxy entry (not a local `mcp` entry). `opencode mcp list` may warn that the server is not connected (it can take about 2 minutes when the URL is unreachable); the config is written and the exit code stays `0`.
- **Proof.** Keep `mcp-transcript.jsonl`, `mcp-stderr.log` (expected empty; stdout must stay protocol-only) and `mcp-assertions.txt` from the probe run, plus the `zb-NNN.log` evidence for the programs toolset and connect bullets.

## Gotchas

- 4 responses to 5 requests is correct, not a dropped message: notifications never respond. A probe that waits for a fifth response hangs or fails spuriously.
- The tool set is asserted by required names, not an exact count: `tools_required=ok` checks every name in the required list is present while allowing extra tools, and `tools_names=ok` checks unique names with no `zb_` prefix. The required list lives at the top of `scripts/control-zb`; when a default tool is renamed or removed, update it. The exact `TOOLS` table in `crates/mcp/src/tools.rs` and the Rust test `operations_and_cli_only_leaves_cover_the_cli_exactly` pin the operations behind the tools plus the CLI-only list to `CLI_LEAVES`; when the default set changes, update that pin and the tear model's tool count together. Doctor, `mcp-probe` and `serve-probe` all use the required-name check.
- `run_gate` writes despite reading like a check: it records the verdict and appends a `gate_check` event. Its `PASS`/`BLOCKED`/`RULED_OUT`/`BY_HAND` verdicts are successful tool results (`isError: false`, `crates/mcp/src/tools.rs:1192`), not tool errors; `live: true` also reads the live scope. Never treat it as a read-only probe.
- `check_repo`, `run_gate`, `fetch_policy`, `fetch_snapshot` and `pull_wiki` are the only tools with `openWorldHint: true` (they reach the network; `crates/mcp/src/tools.rs:843,851,854,913,938`). Offline verification never calls them; calling them here would fail for network reasons unrelated to parity.
- Unknown tools and malformed `tools/call` params are JSON-RPC errors (`-32602`), unknown methods `-32601`; ordinary CLI failures (exit 1 or 2) come back as tool results with `isError: true` and the CLI's stderr as text. Do not assert JSON-RPC errors for a blocked gate.
- There is no MCP server process to clean up: each probe spawns `zb mcp`, closes stdin and the process exits 0. Never kill by process name.
- Schema-text PRs must keep each tool description matched to its handler and under 250 characters (`every_tool_is_named_described_and_annotated` in `crates/mcp/src/tools_tests.rs`), and an invalid argument must return `-32602` with no backend call (`unknown_arguments_never_reach_the_backend`). Run the `zb-mcp` tests, `mcp-probe` and a live `tools/list`.
- Making a CLI argument optional for a tool means clearing `required` on its `ops.rs` field definition (for example `str_opt(name, flag, false)`), not only editing the tool schema and docs; `missing_required` checks the op definition before any CLI call runs.