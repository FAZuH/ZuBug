# Architecture

Rust workspace rooted at the repo `Cargo.toml` (virtual workspace:
members only, resolver 2). The `zb` binary is the `zb-cli` package in
`crates/cli`; there is no root `src/`.

## Map

| Path | What |
| --- | --- |
| `crates/cli/` | Package `zb-cli`: library plus `[[bin]] zb`. CLI leaves live here, plus the wiring into the other crates (mcp executor, serve config resolution, hook registration in `run()`). |
| `crates/core/` | Package `zb-core`: domain modules with no CLI/MCP/HTTP knowledge (util, cvss, severity, git, secrets, video, store, stages, evidence, price). |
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
cli -> server, cli -> mcp, cli -> core
server -> mcp, server -> core
mcp -> serde_json only
core -> external crates only
```

Two seams keep edges pointing down: core store dispatches post-append
events through a hook that cli registers at startup, and stages'
form-scan helpers stay in cli's check module behind registered fn
pointers. `cmd_serve` takes a resolved `ServeConfig` plus the mcp
`ToolExecutor` from cli.

No cycles; `cargo tree -p zb-cli` is the proof. Integration tests stay
in `crates/cli/tests` (they spawn the binary); the MCP/CLI parity test
lives in `zb-mcp` beside the `CLI_LEAVES` registry it checks.

## Tests

- Unit tests inside modules in `crates/cli/src/`, `crates/core/src/`,
  `crates/mcp/src/` (including the `CLI_LEAVES` parity test), and
  `crates/server/src/`.
- Black-box integration tests in `crates/cli/tests/` (they spawn the `zb`
  binary): `part*.rs` suites, `mcp.rs`, `hygiene.rs`, `serve_web.rs`.
- Property/model tests: `crates/cli/tear-model/` (own `Cargo.toml`, not a
  workspace member). Run with `tear test crates/cli/tear-model/Cargo.toml`.
- Frontend: `bun test src/lib/lanes.test.ts` in `web/` (adapter suite).
