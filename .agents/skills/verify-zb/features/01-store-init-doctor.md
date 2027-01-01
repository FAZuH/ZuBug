# Store init and doctor

A user creates a fresh `zb` store with a bare `zb init`, asks the MCP tool `get_path` where the store root is, and confirms a brand-new store is healthy with `zb doctor`. This is the smallest journey that proves launch-from-empty works.

## Sub-features

- `store-init` creates the store marker and the data layout in an empty store directory (`new-run` creates the directory; it has no marker yet).
- `store-path` prints the pinned store root.
- `store-doctor` reports zero errors (exit 0) on a fresh store; warnings are allowed.

## How to get to it (user POV)

- Run `zb --root <run>/instance/store init` in a terminal where that store does not exist yet (`<run>` is the `new-run` directory; placeholders are defined in SKILL.md).
- Call the MCP tool `get_path` to print the resolved store root.
- Run `zb doctor` (or `zb doctor --json`) to check store health.

## Driving it with scripts/control-zb

Preconditions:

- `RUN` comes from `RUN=$(scripts/control-zb new-run)` and its store has not been initialised.
- `scripts/control-zb doctor "$RUN"` has not been run yet in this run, so the init below is the first write.

- **Doctor initialises and passes.** Run `scripts/control-zb doctor "$RUN"`. Every check prints `PASS`: the resolved binary path, `--help` exit 0 mentioning `mcp`, `init` exit 0 against the empty store, `doctor: 0 errors, ...` with exit 0, and the MCP probe. `<run>/evidence/doctor.log` holds the captured output.
- **Init explicitly.** Run `scripts/control-zb zb "$RUN" -- init`. Exit code `0` and stdout is the run store path. Rerunning it is safe.
- **Path confirms the pin.** Run `scripts/control-zb mcp "$RUN" -- get_path`. Exit code `0` and stdout is exactly `<run>/instance/store`.
- **Layout side effect.** List `<run>/instance/store`. After init it contains only `.zubug` (the store marker), `programs/`, `hunts/`, `findings/`, `archive/` and `store.db` — init does not create `platforms/`, `vendors/` or `ledger.jsonl`.
- **Doctor clean from a second view.** Run `scripts/control-zb zb "$RUN" -- doctor --json`. Exit code `0` and the JSON `errors` array is empty (`warnings` may include `no workspace configured`).
- **Proof.** The `zb-NNN.log` evidence files show the `init`, `get_path` and `doctor --json` calls with exit code `0` each.

## Gotchas

- Bare `zb init` (no DIR argument) on a store with no workspace pointer creates no workspace, no `config.json` workspace pointer and no `configs/current` release symlink; it only writes the store layout. (With a pointer recorded, bare `init` instead re-runs workspace setup from the installed release.) Doctor on such a store-only install therefore warns `no workspace configured` instead of erroring; warnings are not failures, but do not "fix" them by pointing the run at a real workspace.
- Per-invocation `--root` wins first in store resolution (then a non-empty `$ZUBUG_DATA`, then the nearest `.zubug` ancestor walk, then `$XDG_DATA_HOME/zubug`, then `~/.local/share/zubug`; `ZUBUG_CACHE` plays no part in root resolution at all). The gotcha is only that later unflagged commands rely on the pinned environment: without scrubbing inherited `XDG_*`/`ZUBUG_*` overrides, pinning `HOME` and emptying `ZUBUG_DATA`, an unflagged call can pick a host override, walk up to a `.zubug` ancestor or fall back to the real `~/.local/share/zubug`. Drive only through `scripts/control-zb zb` and `scripts/control-zb mcp`, which scrub and pin all of it on every call.
- `doctor` (the harness check) initialises the run store when it is uninitialised, so the first `doctor` run is also the feature's init proof. The explicit `init` bullet reruns idempotently; assert its exit 0 and printed store path, not a "created" message.
- Bare `zb init` rejects only a workspace-role marker: a `.zubug` marker saying `role: workspace` fails with `... is a workspace, not a store`. A non-empty directory without that marker is not rejected on this path; bare `init` adds the store marker and layout to it in place. The non-empty adoption rejection (`workspace directory must be empty`, or `... is not empty and has no workspace marker; pass it as DIR to adopt it or run zb workspace move`) lives on the workspace path only (a `DIR` argument or a recorded workspace pointer), never on bare store init. This journey still starts from the empty dir `new-run` made, so its layout assertions stay exact.
- Payout-warning coverage: `doctor` warns `payout band not recorded` only when `state=open` && `offers_bounties=true` && `payout.rows` is not a non-empty array && `payout.fetched_at` is falsy. A band-less fetched payout (`rows: []` plus a truthy `fetched_at`) counts as recorded and does not warn; non-open states and `offers_bounties` not true are exempt.
- Ineligible-exemption coverage: a program with `state=ineligible` is exempt from the `no policy.md` warning and from the missing program snapshots and platform rules warnings (`doctor` skips all three for ineligible programs); every other state without `policy.md` warns. Do not seed an `ineligible` program in this fresh-store journey to chase the warning away.
- The schema 11 migration archives the store before dropping removed-feature tables: it writes `store.db.archive-v<old>-<YYYYMMDDTHHMMSSZ>.db` beside `store.db` (mode 0600, never overwritten, a counter suffix if the name is taken), archives nothing on a fresh or empty store, rolls back and drops nothing if the archive fails, and a schema 11 store never archives again. A schema 10 binary cannot initialise or migrate a migrated store (`store schema version 11 is newer than this zb supports (10); update zb`); rolling back needs every `zb` stopped, `store.db-wal` and `store.db-shm` removed, then the archive or a backup restored, which loses anything written after the migration.
