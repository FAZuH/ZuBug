# MCP parity

An MCP client (agent or editor) drives the same store without a shell: it starts `zb --root <run>/instance/store mcp` (with `<run>` the `new-run` directory), negotiates the protocol, lists the tools, pings, and calls `path`. Parity is the contract: every CLI leaf is an MCP tool (the leaf path with underscores, e.g. `program_set`), 93 tools in all, with a few CLI-only exceptions (`zb gc dedup` and `zb gc sweep` are operator commands, `zb finding migrate` is a hidden operator migration that rewrites the whole store, `zb finding remote` only prints the git endpoint URL for git clients, `zb serve` and `zb mcp proxy` are long-running processes, `zb auth login`/`zb auth logout` handle the client credential and `zb auth git-credential` is the internal git credential helper, and `zb video record` drives an X display while `zb video frames`/`scan`/`fillcheck` are file utilities around ffmpeg/ffprobe/tesseract outside the store; `gc_plan`, `gc_register`, `gc_registry_list` and `auth_status` cover the agent-facing side), and each call runs the real CLI as a child process so behavior cannot drift.

## Sub-features

- `mcp-initialize` answers protocol `2025-11-25` with server name `zb`.
- `mcp-tools-list` lists exactly 93 tools, each named after its leaf path (e.g. `program_set`).
- `mcp-ping` returns an empty result.
- `mcp-call-path` runs `path` and returns the pinned store path as text.
- `mcp-notify` sends `notifications/initialized`, which correctly gets no response.

## How to get to it (user POV)

- Configure an MCP client with command `zb` and args `--root <run>/instance/store mcp` (absolute binary path if `zb` is not on the client's `PATH`).
- Send, one JSON object per line on stdio: `initialize` (id 1), `notifications/initialized`, `tools/list` (id `list-2`), `ping` (id 3), `tools/call` with name `path` (id 4).
- Read one JSON-RPC response per line on stdout; logs, if any, go to stderr.

## Driving it with scripts/control-zb

Preconditions:

- `RUN` (the `<run>` directory below) comes from `RUN=$(scripts/control-zb new-run)`.
- `scripts/control-zb doctor "$RUN"` passes, so the run store is initialised and the binary resolves.

- **Probe.** Run `scripts/control-zb mcp-probe "$RUN"`. Exit code `0`; printed assertions report `protocolVersion` `2025-11-25`, `tools=93`, `ping=ok` and `path=ok`, plus the server exit code `0`.
- **Transcript shape.** Read `<run>/evidence/mcp-transcript.jsonl`. It holds exactly 4 response lines for the 5 request lines (the initialized notification is silent by design), with ids `1`, `"list-2"`, `3`, `4` in order. The `tools/list` response contains 93 tool objects; no name starts with `zb_` (the client namespaces them as `zb.<tool>`).
- **Call result.** In response id `4`, `result.isError` is `false` and `result.content[0].text` contains `<run>/instance/store`, the same path `zb path` prints in feature 01. That is the parity proof between the MCP and CLI entry points.
- **Doctor reuse.** `scripts/control-zb doctor "$RUN"` runs the same probe as its `mcp` check and rewrites these evidence files; a `doctor` PASS therefore also covers this feature's initialize/list surface.
- **Proof.** Keep `mcp-transcript.jsonl`, `mcp-stderr.log` (expected empty; stdout must stay protocol-only) and `mcp-assertions.txt` from the probe run.

## Gotchas

- 4 responses to 5 requests is correct, not a dropped message: notifications never respond. A probe that waits for a fifth response hangs or fails spuriously.
- The tool count is asserted exactly, by construction: the pin is 93 because the hand-written `TOOLS` table in `crates/mcp/src/lib.rs` mirrors `CLI_LEAVES` in the same file (106 leaves) except the CLI-only `gc dedup`, `gc sweep`, `finding migrate`, `finding remote`, `serve`, `mcp proxy`, `auth login`, `auth logout`, `auth git-credential`, `video record`, `video frames`, `video scan` and `video fillcheck` leaves, and the Rust test `tool_table_matches_cli_leaf_registry` asserts the sorted MCP prefixes match the CLI leaves minus those thirteen and `cli_paths.len() == 106` with 93 tools. When leaves change, recount there first, then update this pin, the harness assertion (`tools=93`), and the `PASS` messages together, or `doctor` fails on the count alone.
- `gate_check` is mutating despite its name: it records the verdict and appends a `gate_check` event like the CLI `gate check`. Its `PASS`/`BLOCKED`/`RULED_OUT` verdicts are successful tool results, not tool errors. Never treat it as a read-only probe.
- `policy_fetch`, `wiki_init` and `wiki_pull` are the only tools with `openWorldHint: true` (the network reaches). Offline verification never calls them; calling them here would fail for network reasons unrelated to parity.
- Unknown tools and malformed `tools/call` params are JSON-RPC errors (`-32602`), unknown methods `-32601`; ordinary CLI failures (exit 1 or 2) come back as tool results with `isError: true` and the CLI's stderr as text. Do not assert JSON-RPC errors for a blocked gate.
- There is no MCP server process to clean up: each probe spawns `zb mcp`, closes stdin and the process exits 0. Never kill by process name.