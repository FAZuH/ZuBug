# Board server: tests and socket API

`deploy/zb-serve/board/server.mjs` runs Vercel Board behind ZuBug's proxy: it listens on a Unix socket, answers `/healthz`, serves the board API at `/board/api` and the page at `/board/`, and owns the board's settings and block ends. This feature proves the board server's pinned dependencies install, its test suite passes, and the server itself starts and answers over a run-local socket on the Node version CI uses (22).

## Sub-features

- `board-node` selects Node 22 (the CI `setup-node` `node-version`): `$BOARD_NODE` if set, else a `node` already on `PATH` that is v22, else the newest `22.x` installed under `mise`. A missing Node 22 fails the probe instead of falling back to another major.
- `board-deps` runs `npm ci` in `deploy/zb-serve/board` from the worktree's pinned `package-lock.json` (`@vercel/board` 0.87.1), with `HOME` and the npm cache under the run and `TMPDIR` a short symlink to `instance/tmp`.
- `board-tests` requires both `server.test.mjs` and `block-expiry.test.mjs` in `deploy/zb-serve/board`, then runs each explicitly with `node --test --test-reporter=tap <file>` on Node 22, requiring every run to report a TAP summary with `pass > 0` and `fail 0` (zero tests, a skipped file, or a missing file is a failure).
- `board-server` starts `server.mjs` on a run-local `BOARD_DATA` and relative `BOARD_SOCKET`, waits for `board: listening`, then checks `GET /healthz` `200` with body `ok\n` (the probe's command substitution strips the trailing newline), `GET /board/api/zubug/settings` as an agent `200` whose JSON equals the four default times, and `POST /board/api/tasks` on `hunts/x` `201` with a task carrying the sent channel/text and state `ready`. It stops the process with `SIGTERM`.
- All board child processes unset inherited `BOARD_*` runtime/test knobs (`BOARD_DATA`, `BOARD_SOCKET`, `BOARD_CLOCK_FILE`, `BOARD_SNAPSHOT_SECONDS`, `BOARD_BLOCK_CHECK_SECONDS`) and `NODE_OPTIONS`; the server gets only the probe's own `BOARD_DATA` and `BOARD_SOCKET`.

## How to get to it (user POV)

- In the deployment, `board` runs `node --disable-warning=ExperimentalWarning server.mjs` with `BOARD_DATA=/data` and `BOARD_SOCKET=/run/board/board.sock`; `proxy` reaches the socket.
- Locally: `cd deploy/zb-serve/board`, `npm ci`, `node --test`, then start `server.mjs` with `BOARD_DATA` and `BOARD_SOCKET` set. A request goes to the socket with `curl --unix-socket <dir>/b.sock http://zubug/...`, passing `x-zubug-role: agent` and a `x-board-profile` for agent calls.
- A test that needs the clock reads `BOARD_CLOCK_FILE`; only tests set it.

## Driving it with scripts/control-zb

Preconditions:

- `RUN` comes from `RUN=$(scripts/control-zb new-run)`; a fresh run is fine, and the `zb` binary is not needed (`doctor` is not required).
- Node 22 is available on `PATH`, installed under `mise`, or named by `BOARD_NODE`; `npm ci` needs the pinned package from the npm registry or the npm cache.
- The probe creates `instance/board`, `instance/tmp` and `instance/npm-cache` under the run, plus a short `TMPDIR` symlink under `${TMPDIR:-/tmp}` pointing at `instance/tmp`; it never uses a real store or live server.

- **Board probe.** Run `.agents/skills/verify-zb/scripts/control-zb board-probe "$RUN"`. Exit code `0`; printed assertions are `node=ok`, `npm_ci=ok`, `tests=ok`, `tests_passed=<n>` with `n > 0`, `server_health=ok`, `server_settings=ok` and `server_task=ok`.
- **Environment proof.** `<run>/evidence/board-env.txt` names the resolved Node binary and its version (`v22.x`), the short `TMPDIR` symlink under `${TMPDIR:-/tmp}` pointing into `instance/tmp`, and the board directory.
- **Dependency proof.** `<run>/evidence/board-npm-ci.log` holds the `npm ci` output; dependencies install only in `deploy/zb-serve/board` of this worktree.
- **Test proof.** `<run>/evidence/board-tests.log` holds TAP output for each explicit `node --test server.test.mjs` and `node --test block-expiry.test.mjs` run on Node 22; list the TAP summary for both (`pass > 0`, `fail 0`), not just the exit code.
- **Server proof.** `<run>/evidence/board-server.out` holds `board: listening on b.sock`; `board-http-health.txt` holds `ok` followed by a newline (`ok\n`), `board-http-settings.json` equals the four default board times, and `board-http-task.json` holds the created task with the sent channel/text. `<run>/evidence/board-server.log` is the server stderr.
- **Cleanup.** `scripts/control-zb cleanup "$RUN"` removes `instance/` (including the board data dir and socket) and keeps `board-*` evidence.

## Gotchas

- CI's board server job uses `node-version: "22"`; the board Dockerfile's `node:24-alpine` is the image runtime, not the test version. The probe refuses another major rather than guessing; set `BOARD_NODE` to a Node 22 binary to override.
- `npm ci` deletes and recreates `deploy/zb-serve/board/node_modules` inside the worktree. Run the probe in a throwaway worktree and never commit `node_modules`; `package-lock.json` is the source of pins.
- The tests spawn `process.execPath`, so running `"$node" --test` keeps the spawned servers on Node 22. Their `mkdtemp` directories go under `TMPDIR`, which the probe points at a short symlink (`${TMPDIR:-/tmp}/vzb-<pid>-<random>`) into `instance/tmp`; the temp dir path becomes the Unix socket's directory, and a long run path would exceed the socket path limit. This symlink under `${TMPDIR:-/tmp}` is an accepted deviation from the repo rule against writing to `/tmp`, removed by an EXIT trap on normal exit and SIGTERM (SIGKILL leaves it); a `TMPDIR` too long for the socket fails the probe before creating it.
- The probe unsets inherited `BOARD_*` knobs (`BOARD_DATA`, `BOARD_SOCKET`, `BOARD_CLOCK_FILE`, `BOARD_SNAPSHOT_SECONDS`, `BOARD_BLOCK_CHECK_SECONDS`) and `NODE_OPTIONS` for `npm ci`, the tests and the server (`BOARD_NODE` is read before the children start and is not passed on). Never point the server at a real `BOARD_DATA` or `BOARD_SOCKET`; the probe supplies its own under the run.
- A Unix socket path has a short length limit; the server is started with `cwd` at `instance/board` and `BOARD_SOCKET=b.sock`, then reached at `instance/board/b.sock`. Do not pass the long absolute run path as `BOARD_SOCKET`.
- The probe drives the server directly on its Unix socket. It does not start Docker, Compose, the proxy or a `zb serve` store, and does not open `/board/` in a browser; those surfaces are not verified by this probe.
- The tests are checked by name as `server.test.mjs` and `block-expiry.test.mjs` and run in separate explicit `node --test` calls, each required to report at least one pass. Node 22 can exit 0 with zero tests (and ignores a missing side argument when other files run), so exit code alone is not proof; a missing file, a renamed test file or an empty suite fails the probe.
- `BOARD_CLOCK_FILE` is a test-only hook; inherited values are unset for the probe's children, so the server uses the real clock.
- `./dev.sh ci-web` runs the board tests on the `PATH` Node, not the pinned Node 22; a local pass there does not replace `board-probe` on Node 22.
- `board-probe` and `plugin-probe` both run `npm ci` in the same `deploy/zb-serve/board`, deleting and recreating `node_modules`; do not run them at the same time in one worktree.
