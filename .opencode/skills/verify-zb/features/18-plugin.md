# OpenCode plugin: tests

`configs/plugins/zubug` is the OpenCode v2 plugin that binds sessions to ZuBug agent identities, reports presence, runs the campaign rules (slots, check-ins, stops, refill) and the board tools. It has no dependencies of its own; its suite runs on Bun against a fake OpenCode host and a fake `/plugin/*` server, and its board and memory suites run the real `deploy/zb-serve/board/server.mjs`. This feature proves the plugin's suite passes on the Node version CI uses (22).

## Sub-features

- `plugin-bun`: `bun` is on `PATH`; its version is recorded in the evidence.
- `plugin-node`: Node 22 is selected the same way as `board-probe` (`$BOARD_NODE`, a v22 `node` on `PATH`, or the newest `22.x` under `mise`); a missing Node 22 fails the probe.
- `plugin-deps`: `npm ci` runs in `deploy/zb-serve/board` from the worktree's pinned `package-lock.json`, with `HOME` and the npm cache under the run and `TMPDIR` under the run.
- `plugin-tests`: `bun test` runs in `configs/plugins/zubug` with the scrubbed environment, Node 22 first on `PATH`, `HOME` and `TMPDIR` under the run; the summary must report `pass > 0`, `fail 0` and a `Ran N tests across M files` line with `N > 0` and `M > 0`. A missing `test/` directory, a non-zero exit, a zero-test run or any failure fails the probe.

## How to get to it (user POV)

- In `configs/plugins/zubug`, `bun test` runs the plugin suite; CI runs it in the `web` job after `npm ci` in `deploy/zb-serve/board`.
- The plugin tests use `test/harness.ts` (a fake OpenCode context and fake MCP endpoint) and `test/campaign/fake.ts` (a fake `/plugin/*` HTTP server); the board and memory suites spawn the real board server.

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)`; a fresh run is fine, and the `zb` binary is not needed (`doctor` is not required).
- `bun` is on `PATH`; Node 22 is available on `PATH`, installed under `mise`, or named by `BOARD_NODE`; `npm ci` needs the pinned board package from the npm registry or the npm cache.
- The probe creates `instance/tmp` and `instance/npm-cache` under the run; it never uses a real store or live server.

- **Plugin probe.** Run `.opencode/skills/verify-zb/scripts/control-zb plugin-probe "$RUN"`. Exit code `0`; printed assertions are `bun=<path>`, `bun_version=<version>`, `node22=ok`, `board_npm_ci=ok`, `tests=ok`, `tests_passed=<n>` with `n > 0`, `tests_failed=0`, `tests_ran=<n>` and `tests_files=<n>`.
- **Dependency proof.** `<run>/evidence/plugin-npm-ci.log` holds the `npm ci` output; dependencies install only in `deploy/zb-serve/board` of this worktree.
- **Test proof.** `<run>/evidence/plugin-tests.log` holds the Bun test output; list the summary (`pass > 0`, `fail 0`, `Ran N tests across M files`), not just the exit code.
- **Cleanup.** `scripts/control-zb cleanup "$RUN"` removes `instance/` and keeps `plugin-*` evidence.

## Gotchas

- The plugin suite is the only check for the plugin client: it runs against a fake OpenCode host (`test/harness.ts`) and a fake `/plugin/*` server (`test/campaign/fake.ts`), not a live OpenCode host or a real `zb serve`. Server-side `/plugin/*` behavior is feature 12 (`campaigns-probe`); contract drift between the fake and the real server is not caught by this probe alone.
- The suite takes several minutes (about 4-5 minutes on a laptop); the board and memory suites spawn the real board server and need `npm ci` in `deploy/zb-serve/board` first.
- The plugin tests write fixtures under the repository `.scratch/zubug-plugin-tests` (gitignored) and remove them after each test; a crashed run can leave them behind. They never write to the system temp dir.
- CI runs the plugin suite on Bun 1.4.3 and Node 22; the probe requires Node 22 (same as `board-probe`) and records the Bun version rather than pinning it.
- `npm ci` deletes and recreates `deploy/zb-serve/board/node_modules` inside the worktree. Run the probe in a throwaway worktree and never commit `node_modules`.
