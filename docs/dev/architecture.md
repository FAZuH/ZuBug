# Architecture

Rust workspace rooted at the repo `Cargo.toml` (virtual workspace:
members only, resolver 2). The `zb` binary is the `zb-cli` package in
`crates/cli`; there is no root `src/`.

## Map

| Path | What |
| --- | --- |
| `crates/cli/` | Package `zb-cli`: library plus `[[bin]] zb`. CLI leaves live here, plus the wiring into the other crates (mcp executor, serve config resolution, hook registration in `run()`). |
| `crates/core/` | Package `zb-core`: domain modules with no CLI/MCP/HTTP knowledge (util, cvss, severity, git, github, secrets, video, store, stages, evidence, scope, price). |
| `crates/http/` | Package `zb-http`: the HTTP/1.1 client for calls to a server: URL and origin parsing, verified TLS, deadlines. No MCP, login or token storage. |
| `crates/mcp/` | Package `zb-mcp`: MCP tool table, JSON-RPC dispatch, stdio loop. Dispatch goes through a `ToolExecutor` supplied by cli. |
| `crates/server/` | Package `zb-server`: HTTP transport, `zb serve` routes/handlers, web UI API + embedded assets, web auth. |
| `web/` | Vite/React frontend (package `zb-web`). `npm run build` emits into `crates/cli/web-dist/`, embedded by rust-embed. |
| `deploy/zb-serve/` | Container image for `zb serve` (Dockerfile, dockerignore). |
| `configs/` | Config and skill templates installed by `zb init`. |

## Entry point

`crates/cli/src/main.rs` is a thin main:

```rust
fn main() {
    std::process::exit(zb_cli::run());
}
```

Module wiring and `pub fn run() -> i32` live in `crates/cli/src/lib.rs`.
This is a developer detail; user-facing docs do not repeat it.

## Dependency direction

```
cli -> server, cli -> mcp, cli -> http, cli -> core
server -> mcp, server -> core
mcp -> core, mcp -> serde_json only
http -> core, http -> rustls and rustls-native-certs only
core -> external crates only
```

Two seams keep edges pointing down: core store dispatches post-append
events through a hook that cli registers at startup, and stages'
form-scan helpers stay in cli's check module behind registered fn
pointers. `cmd_serve` takes a resolved `ServeConfig` plus the mcp
`ToolExecutor` from cli.

No cycles; `cargo tree -p zb-cli` is the proof. Integration tests stay
in `crates/cli/tests` (they spawn the binary); the MCP/CLI coverage test
lives in `zb-mcp` beside the `CLI_LEAVES` registry it checks.

## API versioning

zb peers (CLI proxy client, `zb serve`, stdio MCP) negotiate an explicit
api/protocol version at initialize so incompatible builds fail loudly
instead of discovering drift mid-call. Identifiers are single-sourced in
`zb-core` (`crates/core/src/lib.rs`):

| Identifier | Meaning |
| --- | --- |
| `zb_core::API_VERSION` | Unified package version (`env!("CARGO_PKG_VERSION")` from zb-core; workspace version is declared once in the root `Cargo.toml` `[workspace.package]` and inherited by every workspace crate — tear-model is a separate non-workspace crate, keeps its own package version, and reads these constants instead). |
| `zb_core::PROTOCOL_VERSION` | Wire protocol version spoken by this build (currently `1`). |
| `zb_core::MIN_SUPPORTED_PROTOCOL` / `zb_core::MAX_SUPPORTED_PROTOCOL` | Inclusive protocol range this build accepts (currently `[1, 1]`). |

`tear-model` is a separate non-workspace crate with its own
`crates/cli/tear-model/Cargo.lock`. That lock still records the workspace
`zb-core` package because tear-model depends on it by path; the workspace
version bump updates that entry via `scripts/version.py bump`, while
tear-model's own package version stays independent.

Wire fields:

- MCP `initialize` params (client -> server): `capabilities.zb_api`
  carries `{protocol, api, min_protocol, max_protocol}`.
- MCP `initialize` result (server -> client): `capabilities.zb_api`
  carries the same shape, and `serverInfo.version` is
  `zb_core::API_VERSION`. The MCP `protocolVersion` result field is the
  MCP revision date string and is not the zb protocol; the two are never
  conflated.
- HTTP: `GET /api/version` (public, like `/api/health`) returns
  `{api_version, protocol_version, min_protocol, max_protocol}`.
  `/api/health` carries the same four fields additively; its existing
  fields are unchanged.
- `zb --version` prints the api version and protocol version.

Behaviour:

- Server: a client `zb_api` that is outside `[min, max]`, or present but
  unreadable (read as protocol `0`), is rejected at `initialize` with a
  JSON-RPC error naming the client protocol+api, the server protocol+api,
  and the required range. An `initialize` with no `zb_api` at all is
  rejected the same way over HTTP and accepted on stdio, where the client
  spawned this server itself and may be a generic MCP client such as
  OpenCode. Initialize is a dispatch precondition on both
  transports: no non-notification request dispatches before a
  successful (version-accepted) initialize in that session. On stdio a
  failed initialize poisons the session until a successful retry
  initialize clears the poison. On HTTP a version-accepted initialize
  issues an `Mcp-Session-Id`; later non-initialize requests must
  present a valid session id or they get a `-32602` naming the
  requirement (notifications are exempt — they never dispatch;
  id-less requests get `-32600` from request validation), and a
  rejected initialize issues no session. Sessions live in memory for
  the life of the server process (restart invalidates them) unless
  ended early by `DELETE /mcp` (or `DELETE /admin/mcp`) presenting the
  session id. `/admin/mcp` has the same session and SSE behavior as
  `/mcp`, but authenticates with its own admin bearer token and serves
  only the `fleet` toolset.
- Client (`zb mcp proxy`): injects its own `zb_api` into the initialize
  request, then checks the server's `zb_api` in the initialize result.
  Absent/out-of-range refuses with an explicit stderr error naming the
  server and own protocol+api and the required range, exits nonzero, and
  never forwards a `tools/list` or tool call after rejection. It tracks
  the `Mcp-Session-Id` issued at initialize and presents it on later
  requests (a re-initialize replaces it). A malformed initialize
  response with no verdict also fails closed the same way. Each
  request has one 120 s total deadline across DNS resolve, connect,
  write and read; every transport or HTTP failure answers with a
  JSON-RPC error echoing the request id (string or number, never null),
  and notifications get no reply.

  When the server no longer knows the session (a restart), the proxy replays
  the accepted initialize, checks the version again and resends the refused
  request once; the refusal comes before dispatch, so nothing runs twice. A
  server that refuses the new initialize gets its reason passed on, and the
  proxy exits nonzero.

Compatibility matrix:

| Client | Server | Result |
| --- | --- | --- |
| protocol 1 (this build) | protocol 1 | compatible |
| pre-versioning build (no `zb_api`, read as 0) over HTTP | protocol 1 | rejected explicitly, both directions; must upgrade |
| protocol outside `[1, 1]` | protocol 1 | rejected explicitly; must upgrade |
| generic non-zb MCP client on stdio (`zb mcp`) | protocol 1 | compatible |
| generic non-zb MCP client over HTTP | protocol 1 | unsupported by design; connect through `zb mcp proxy` |

Pre-versioning builds are the workspace builds before this handshake
landed; they report no `zb_api` and are therefore rejected over HTTP
rather than silently served.

Rollout order (server first, so no live client is stranded):

1. Land this change.
2. Publish the server image at the new version.
3. Deploy the new server.
4. Upgrade clients (hunt VM, workstation, review host).
5. Verify per client: successful initialize, tool list parity, and
   `GET /api/version`.

## Tests

- Unit tests inside modules in `crates/cli/src/`, `crates/core/src/`,
  `crates/http/src/`, `crates/mcp/src/` (including the `CLI_LEAVES` coverage
  test), and `crates/server/src/`.
- Black-box integration tests in `crates/cli/tests/` (they spawn the `zb`
  binary): `part*.rs` suites, `mcp.rs`, `hygiene.rs`, `serve_web.rs`.
- Property/model tests: `crates/cli/tear-model/` (own `Cargo.toml`, not a
  workspace member). Run with `tear test crates/cli/tear-model/Cargo.toml`.
- Frontend: `bun test src/lib` in `web/` (adapter suites).
