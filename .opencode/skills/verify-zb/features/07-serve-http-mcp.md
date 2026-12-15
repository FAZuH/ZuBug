# Serve: HTTP MCP endpoint

`zb serve` keeps one store behind a long-lived HTTP MCP server: a client that can reach the bind address drives the same tool set as stdio over Streamable HTTP, authenticated by one bearer token, and `zb auth`, `zb mcp connect --http` and `zb mcp proxy` are the client side. This feature proves that surface end to end on loopback.

## Sub-features

- `serve-start` binds `--bind`/`--port` (default `127.0.0.1` and an ephemeral port), prints the listening URL on stderr, and refuses to start without a token file at mode `0600`.
- `serve-auth` requires `Authorization: Bearer <token>` on every route; a missing or wrong token is a `401` with an empty body. `/git/*` also accepts Basic auth. A request carrying a browser `Origin` header is a `403`, but that check runs only after a valid token — an unauthenticated `Origin` request still gets the `401` first.
- `serve-mcp` answers `initialize`, `tools/list` (the same 89 tools as stdio) and `tools/call` on `POST /mcp`, with JSON-RPC errors for malformed input.
- `serve-sse` streams `notifications/zb_event` on `GET /mcp` with `Accept: text/event-stream` when the SQLite `events` table in `store.db` gains a row, plus keepalive comments. The watcher polls the SQLite events table, not `events.jsonl` growth — appending to that file directly does not stream.
- `serve-shutdown` exits `0` on `SIGTERM` or `SIGINT`.
- `auth-credential` saves (`zb auth login`), lists (`zb auth status`) and removes (`zb auth logout`) the client token at mode `0600`.
- `mcp-connect-http` registers the stdio proxy (`zb mcp proxy --url <url>`) in the workspace project config (`<workspace>/.opencode/opencode.json`, under the suffixed `zb-<hash>` server name) so the token never lands in `opencode.json`.

## How to get to it (user POV)

- Start the server: `zb serve --bind 127.0.0.1 --port 8765 --token-file ~/.config/zubug/server-token`, or preconfigure `server.bind`, `server.port` and `server.token_file` with `zb config set` and run plain `zb serve`.
- Talk MCP over HTTP: POST JSON-RPC messages to `http://127.0.0.1:8765/mcp` with `Authorization: Bearer <token>`, and subscribe to the same URL with `Accept: text/event-stream`.
- Save the client credential: `zb auth login --url http://127.0.0.1:8765` (token on stdin or `--token-file`), inspect it with `zb auth status`, remove it with `zb auth logout`.
- Register the proxy with OpenCode: `zb mcp connect --workspace <workspace> --http http://127.0.0.1:8765`; the client then runs `zb mcp proxy --url http://127.0.0.1:8765`.

## Driving it with scripts/control-zb

Preconditions:

- `RUN` comes from `RUN=$(scripts/control-zb new-run)`.
- `scripts/control-zb doctor "$RUN"` passes, so the run store is initialised and the binary resolves.
- The probe creates its own server token and curl auth-header files under `<run>/instance/`; no token is ever passed on a command line.

- **Serve probe.** Run `scripts/control-zb serve-probe "$RUN"`. Exit code `0`; the printed assertions are `unauth_401=ok`, `badtoken_401=ok`, `initialize=ok`, `tools=ok`, `call_path=ok`, `sse_event=ok` and `shutdown=ok exit=0`.
- **Unauthenticated routes.** `serve-http-unauth.json` and `serve-http-badtoken.json` are the bodies of `401` responses; the first is empty (the 401 carries no body).
- **HTTP MCP.** `serve-http-init.json` answers protocol `2025-11-25`, `serve-http-tools.json` lists 89 tools, none named with a `zb_` prefix, and `serve-http-call.json` has `result.isError` `false` with `<run>/instance/store` in the text (the same path feature 01 prints).
- **SSE stream.** `<run>/evidence/serve-sse.log` holds a `notifications/zb_event` message whose params name `"program":"hackerone/acme"` and `"event":"program_set"`, produced by a CLI `program set` while the stream was open.
- **Token hygiene.** `<run>/evidence/serve.log` never contains the token; the token lives only in `instance/server-token` and the curl header file `instance/auth-header`, both mode `0600`.
- **Credential roundtrip.**
  `scripts/control-zb zb "$RUN" -- auth login --url http://127.0.0.1:8765 --token-file <run>/instance/server-token` exits `0`;
  `... -- auth status --json` lists `http://127.0.0.1:8765` and never the token;
  `... -- auth logout --url http://127.0.0.1:8765` removes it and a second `auth status --json` shows no entry.
  Between the calls, `<run>/instance/home/.config/zubug/credentials.json` is mode `0600` inside a `0700` directory.
- **Registration.**
  `scripts/control-zb zb "$RUN" -- mcp connect --workspace "$RUN/instance/workspace" --http http://127.0.0.1:8765 --json` exits `0` with `"registration": "direct-merge"` and `"server"` naming the suffixed key. Read the project file directly (not `opencode mcp list`, whose merged global+project listing can false-positive a same-named global entry): `<run>/instance/workspace/.opencode/opencode.json` holds exactly one server under `mcp.servers.zb-<8 hex>`, its entry is `{"type":"local","command":[<zb binary>,"mcp","proxy","--url","http://127.0.0.1:8765/mcp"]}`, and the file contains no token. The run home's global config location (`instance/home/.config/opencode/`) gains no `opencode.json` from registration.
- **Proof.** Keep `serve-assertions.txt`, `serve.log`, `serve.out`, `serve-sse.log` and the `serve-http-*.json` responses.

## Gotchas

- The server is plain HTTP with a bearer token: keep it on loopback, a tailnet or behind a TLS terminator. `https` URLs are refused by the client side.
- Every route needs the token, including loopback and MCP; there is no unauthenticated health endpoint. On `/mcp` a `401` is intentionally empty and carries no `WWW-Authenticate`, so clients do not start OAuth discovery; `/git/*` routes also accept Basic auth (and advertise `Basic realm="zb"`) so git can offer the token as a Basic password.
- The token must come from a `0600` file (`--token-file` or `server.token_file`), never argv. The probe passes it to `curl` through a header file for the same reason; do not retype these commands with the token inline.
- `serve-probe` starts the server with an ephemeral port and `exec`s it in the background, so `$!` is the server itself and SIGTERM is handled in-process; a wrapper shell would take the signal, report `143` and orphan the server.
- The stdio-to-HTTP bridge (`zb mcp proxy`) needs a live server plus a saved credential; this harness does not drive the bridge itself, only its two inputs (serve-probe and the credential roundtrip), so do not report it as verified here. Its end-to-end proof is the `mcp_proxy_bridges_stdio_to_the_http_endpoint` integration test in `tools/zb/tests/part24.rs`.
- Registration always writes the workspace project config directly (`"registration": "direct-merge"` in the `--json` report); zb never delegates to `opencode mcp add` and never writes the global config. A sibling `opencode.jsonc` in the workspace `.opencode` directory makes connect fail before writing anything, rather than risk OpenCode reading a shadowed zb entry from it.
- `zb serve` and `zb mcp proxy` are long-running and have no MCP twin; `zb auth login`/`logout` are CLI-only too, while `zb auth status` is the `auth_status` tool (feature 04).
