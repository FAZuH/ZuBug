# Local development stack

One command builds the web UI and the `zb` binary, seeds a disposable store
with synthetic data, and serves the whole stack on loopback.

Canonical serve port: **7700** (the `zb serve` default used by the web UI and
the deploy docs). The Vite hot-reload dev server stays on 5173 and proxies to
7700. Older docs said 8765; that port is not used.

## Quick start

```bash
scripts/local-dev.sh                 # build, seed (small), serve on 127.0.0.1:7700
scripts/local-dev.sh --detach        # same, in the background
scripts/local-dev.sh --stop          # stop the recorded serve PID
scripts/local-dev.sh --clean         # stop and remove target/local-dev/
```

Requirements: Rust toolchain, Node.js/npm, `python3`, and network access for
the first `npm ci`. Everything the stack writes lives under
`target/local-dev/` (gitignored):

```text
target/local-dev/
├── store/         seeded zb store (ZUBUG_DATA, auth.db)
├── home/          isolated HOME for the serve process
├── config/        isolated XDG config
├── cache/         isolated XDG cache
├── serve-token    0600 bearer token for /mcp
├── serve.pid      PID recorded by the last run
└── serve.log      detached serve output
```

Flags: `--port N` (default 7700), `--seed-scale tiny|small|large` (default
small), `--detach`, `--stop`, `--clean`.

`--stop` only signals the PID recorded in `serve.pid`, after checking its
`/proc/<pid>/cmdline` mentions `serve`; it never searches by port or process
name. `--clean` refuses to remove anything but `target/local-dev/` itself.

## Web password and token

- First run: open `http://127.0.0.1:7700/` and set the admin web password.
  It is stored as an argon2id credential in
  `target/local-dev/store/auth.db`.
- Later runs: log in with that password. `--clean` (or deleting `auth.db`)
  resets it to first-run setup.
- MCP and git routes use the bearer token in `target/local-dev/serve-token`
  (mode 0600), not the web password.

## Environment

`scripts/local-dev.sh` exports an isolated environment before starting the
server; run it rather than exporting these by hand:

| Variable | Value |
|---|---|
| `ZUBUG_DATA` | `target/local-dev/store` |
| `ZUBUG_WEB_DATA_DIR` | `target/local-dev/store` (holds `auth.db`) |
| `ZUBUG_CONFIG_DIR` | `target/local-dev/config/zubug` |
| `ZUBUG_CACHE` | `target/local-dev/cache/zubug` |
| `HOME` / `XDG_CONFIG_HOME` / `XDG_CACHE_HOME` | `target/local-dev/{home,config,cache}` |

`zb serve` also reads `ZUBUG_SERVE_TOKEN_FILE`, `ZUBUG_ADMIN_TOKEN_FILE`,
`ZUBUG_SNAPSHOT` and `ZUBUG_FORCE_SNAPSHOT`; the full resolution order for every
root is in [`docs/zb.md`](../zb.md#runtime-directories). The tokens are passed
with `--token-file` and `--admin-token-file`, which win over the environment.

## Seeding

`scripts/seed-store.py --root <dir> --scale tiny|small|large` writes a
deterministic fictional dataset through the `zb` CLI only: platforms,
vendors, programs in every state, hunts in every state, findings in every
state with CVSS/vendor/text/null severities, ledger verdicts and agent
presence. Dates span about 90 days and every list
filter has both matching and non-matching rows.

The root must be disposable: under this checkout's `target/` or `.scratch/`,
or an initialized store with a `.zubug` marker. The real store
(`~/.local/share/zubug`) is always refused. The script prints record counts
grouped by state/severity/verdict, checks them against the `zb` list
commands, and finishes with `zb doctor` (0 errors; the "no workspace
configured" warning is expected in a dev store).

Seeding an existing store is refused; use a fresh root or
`scripts/local-dev.sh --clean`.

## Smoke test

```bash
scripts/smoke-local.sh
```

Seeds `target/local-dev/smoke/store`, starts `zb serve` on a free port,
checks `/api/health`, `GET /`, first-run setup plus logout/login, non-zero
counts for overview/programs/findings/hunts/agents, matching and empty
results for the list filters, MCP `tools/list` parity between HTTP and stdio,
and a clean exit on SIGTERM. Evidence lands in `target/local-dev/smoke.log`
and `target/local-dev/smoke-evidence/`.

It needs `target/debug/zb` and a built frontend; run `scripts/local-dev.sh`
once first.

## Login browser capture tests

The fake-CDP tests in `crates/cli/tests/program_snapshots.rs` run without a
browser. They shorten the capture timings with test-only environment
overrides: `ZB_LOGIN_BROWSER_CAP_MS` (hard cap, default 45000),
`ZB_LOGIN_BROWSER_SETTLE_MS` (settle window, default 2000) and
`ZB_LOGIN_BROWSER_LOCK_WAIT_MS` (lock wait, default 30000).

The real-browser test is `#[ignore]` and gated on `ZB_TEST_CHROMIUM_CDP_URL`.
Start a headless Chromium with an isolated profile and pass its CDP endpoint:

```bash
chromium --headless=new --no-sandbox --remote-debugging-port=0 \
  --user-data-dir=.scratch/chromium-profile about:blank &
# read the port from .scratch/chromium-profile/DevToolsActivePort
ZB_TEST_CHROMIUM_CDP_URL=http://127.0.0.1:<port> \
  cargo test -p zb-cli --test program_snapshots \
  chromium_login_capture_renders_a_local_page -- --ignored
```

## Other dev commands

`./dev.sh help` lists the repo helper commands: `format` (writes), `lint`
(non-mutating clippy), `test` (locked, same command as `AGENTS.md`), `docs`
(Mermaid diagrams), and the CI slices. `./dev.sh ci` runs every slice in order:
`ci-version-guard`, `ci-cargo-test`, `ci-tear-model`, `ci-web` and
`ci-docker-smoke`, mirroring the check steps of `.github/workflows/ci.yml`.
CI runs hourly on `main` (and on `workflow_dispatch`) via
`.github/workflows/ci-scheduled.yml`, which skips the run when `main`'s head
matches the last completed run of that workflow, calls `.github/workflows/ci.yml`
via `workflow_call`, and posts a failure to Discord through
`DISCORD_RELEASE_WEBHOOK_URL` (there are no PR or push triggers); the release
workflow also calls `ci.yml` via `workflow_call`. Run `./dev.sh ci` locally
before opening or reviewing a PR. Each slice prints the
tools it needs and fails clearly when one is missing: cargo/rust, python3,
node/npm, bun, tear and docker (plus git, curl and openssl for the docker
smoke). Use `scripts/local-dev.sh` for the local stack.
