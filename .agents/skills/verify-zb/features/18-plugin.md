# OpenCode plugin: tests

`configs/plugins/zubug` is the OpenCode v2 plugin that binds sessions to ZuBug agent identities and runs the board tools. It has no dependencies of its own; its suite runs on Bun against a fake OpenCode host and a fake MCP endpoint, and its board suite runs the real `deploy/zb-serve/board/server.mjs`. This feature proves the plugin's suite passes on the Node version CI uses (22).

## Sub-features

- `plugin-bun`: `bun` is on `PATH`; its version is recorded in the evidence.
- `plugin-node`: Node 22 is selected the same way as `board-probe` (`$BOARD_NODE`, a v22 `node` on `PATH`, or the newest `22.x` under `mise`); a missing Node 22 fails the probe.
- `plugin-deps`: `npm ci` runs in `deploy/zb-serve/board` from the worktree's pinned `package-lock.json`, with `HOME` and the npm cache under the run and `TMPDIR` under the run.
- `plugin-tests`: `bun test` runs in `configs/plugins/zubug` with the scrubbed environment, Node 22 first on `PATH`, `HOME` and `TMPDIR` under the run; the summary must report `pass > 0`, `fail 0` and a `Ran N tests across M files` line with `N > 0` and `M > 0`. A missing `test/` directory, a non-zero exit, a zero-test run or any failure fails the probe.

## How to get to it (user POV)

- In `configs/plugins/zubug`, `bun test` runs the plugin suite; CI runs it in the `web` job after `npm ci` in `deploy/zb-serve/board`.
- The plugin tests use `test/harness.ts` (a fake OpenCode context and fake MCP endpoint); the board suite spawns the real board server.

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)`; a fresh run is fine, and the `zb` binary is not needed (`doctor` is not required).
- `bun` is on `PATH`; Node 22 is available on `PATH`, installed under `mise`, or named by `BOARD_NODE`; `npm ci` needs the pinned board package from the npm registry or the npm cache.
- The probe creates `instance/tmp` and `instance/npm-cache` under the run; it never uses a real store or live server.

- **Plugin probe.** Run `.agents/skills/verify-zb/scripts/control-zb plugin-probe "$RUN"`. Exit code `0`; printed assertions are `bun=<path>`, `bun_version=<version>`, `node22=ok`, `board_npm_ci=ok`, `tests=ok`, `tests_passed=<n>` with `n > 0`, `tests_failed=0`, `tests_ran=<n>` and `tests_files=<n>`.
- **Dependency proof.** `<run>/evidence/plugin-npm-ci.log` holds the `npm ci` output; dependencies install only in `deploy/zb-serve/board` of this worktree.
- **Test proof.** `<run>/evidence/plugin-tests.log` holds the Bun test output; list the summary (`pass > 0`, `fail 0`, `Ran N tests across M files`), not just the exit code.
- **Cleanup.** `scripts/control-zb cleanup "$RUN"` removes `instance/` and keeps `plugin-*` evidence.

## Gotchas

- The plugin suite is the only check for the plugin client: it runs against a fake OpenCode host (`test/harness.ts`) and fake MCP endpoint, not a live OpenCode host or a real `zb serve`.
- The suite takes several minutes (about 4-5 minutes on a laptop); the board suite spawns the real board server and needs `npm ci` in `deploy/zb-serve/board` first.
- The plugin tests write fixtures under the repository `.scratch/zubug-plugin-tests` (gitignored) and remove them after each test; a crashed run can leave them behind. They never write to the system temp dir.
- CI runs the plugin suite on Bun 1.4.3 and Node 22; the probe requires Node 22 (same as `board-probe`) and records the Bun version rather than pinning it.
- `npm ci` deletes and recreates `deploy/zb-serve/board/node_modules` inside the worktree. Run the probe in a throwaway worktree and never commit `node_modules`.
- Tests that call `plugin.task()` directly bypass the host's schema check: the `zboard_task` action enum is validated before execute, so test a new action through the host-style validator (`schemaErrors`/`callAsHost` in `test/board/tie.test.ts`). A subagent call's reservation is released only in the `execute.after` finally, after the tie store attempt.
- A fixed-timeout wait for a tie can still lose a slow child call: wait on a gate or the reservation release before asserting the child's call settles (the tie race tests in `test/board/tie.test.ts`).
- The doorbell resets its cursor only on an HTTP 400 with `invalid_cursor`/`cursor_expired` (`src/board/doorbell.ts`); a board that signals a stale cursor with 410 or another status is backed off as a failure. Its `schedule(0)` retry after a non-blocking answer can spin against a board that ignores `wait`; check both in doorbell PRs.
- A one-off timeout in `plugin-probe` can be an environment flake: rerun the test isolated and the full suite before calling it a PR failure.
- Plugin fixture PRs: run `plugin-probe` and `python3 scripts/version.py --self-test`; in a clone with a stale `origin/main`, diff the PR against the commit parent.
- Subagent board ACL: check the `tools.ts` read/post tie checks and the program channel mapping (`programChannel`, `PROGRAMS` prefix), then run `plugin-probe`.
- `./dev.sh ci-web` runs `bun test` on whatever `bun` is on `PATH`, not the CI Bun 1.4.3; a local pass there does not replace `plugin-probe`.
