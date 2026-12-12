# Store init and doctor

A user creates a fresh `zb` store with a bare `zb init`, asks `zb` where the store root is with `zb path`, and confirms a brand-new store is healthy with `zb doctor`. This is the smallest journey that proves launch-from-empty works.

## Sub-features

- `store-init` creates the store marker, the data layout and the empty ledger in a store that does not exist yet.
- `store-path` prints the pinned store root.
- `store-doctor` reports zero errors (exit 0) on a fresh store; warnings are allowed.

## How to get to it (user POV)

- Run `zb --root <run>/instance/store init` in a terminal where that store does not exist yet (`<run>` is the `new-run` directory; placeholders are defined in SKILL.md).
- Run `zb path` to print the resolved store root.
- Run `zb doctor` (or `zb doctor --json`) to check store health.

## Driving it with scripts/control-zb

Preconditions:

- `RUN` comes from `RUN=$(scripts/control-zb new-run)` and its store has not been initialised.
- `scripts/control-zb doctor "$RUN"` has not been run yet in this run, so the init below is the first write.

- **Doctor initialises and passes.** Run `scripts/control-zb doctor "$RUN"`. Every check prints `PASS`: the resolved binary path, `--help` exit 0 mentioning `mcp`, `init` exit 0 against the empty store, `doctor: 0 errors, ...` with exit 0, and the MCP probe. `<run>/evidence/doctor.log` holds the captured output.
- **Init explicitly.** Run `scripts/control-zb zb "$RUN" -- init`. Exit code `0` and stdout is the run store path. Rerunning it is safe.
- **Path confirms the pin.** Run `scripts/control-zb zb "$RUN" -- path`. Exit code `0` and stdout is exactly `<run>/instance/store`.
- **Layout side effect.** List `<run>/instance/store`. It contains `.zubug` (the store marker), `platforms/`, `vendors/`, `programs/`, `hunts/`, `findings/`, `archive/` and an empty `ledger.jsonl`.
- **Doctor clean from a second view.** Run `scripts/control-zb zb "$RUN" -- doctor --json`. Exit code `0` and the JSON `errors` array is empty (`warnings` may include `no workspace configured`).
- **Proof.** The `zb-NNN.log` evidence files show the `init`, `path` and `doctor --json` commands with exit code `0` each.

## Gotchas

- Bare `zb init` (no DIR argument) on a store with no workspace pointer creates no workspace, no `config.json` workspace pointer and no `configs/current` release symlink; it only writes the store layout. (With a pointer recorded, bare `init` instead re-runs workspace setup from the installed release.) Doctor on such a store-only install therefore warns `no workspace configured` instead of erroring; warnings are not failures, but do not "fix" them by pointing the run at a real workspace.
- `--root` alone does not isolate a run. Without the pinned `HOME` and emptied `ZUBUG_DATA`/`ZUBUG_CACHE`, resolution can walk up to a `.zubug` ancestor or fall back to the real `~/.local/share/zubug`. Drive only through `scripts/control-zb zb`, which sets all of it.
- `doctor` (the harness check) initialises the run store when it is uninitialised, so the first `doctor` run is also the feature's init proof. The explicit `init` bullet reruns idempotently; assert its exit 0 and printed store path, not a "created" message.
- A hand-made store directory with files in it, or a store whose `.zubug` marker says `role: workspace`, is rejected; `init` refuses a workspace as a store. Start from the empty dir `new-run` made.
