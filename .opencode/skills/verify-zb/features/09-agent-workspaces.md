# Agent workspaces

An agent that needs an isolated `zb` store asks the harness for its own workspace with one command, drives it without touching any other agent's store, and removes only its own workspace when done — with its `evidence/` kept either way. Two agents holding different names can seed and probe in parallel; neither sees the other's data.

## Sub-features

- `ws-create` creates `target/verify-ws/<name>/instance/{store,home,workspace,cache}` plus `evidence/` and prints the workspace path.
- `ws-env` prints eval-safe lines pinning `HOME`, the store (`ZUBUG_DATA`), the cache (`ZUBUG_CACHE`) and `XDG_CONFIG_HOME` to that workspace, plus `OPENCODE_CONFIG_DIR`, `USER`, `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM`, and unsetting the other runtime overrides (`XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_BIN_HOME`, `ZUBUG_CONFIG_DIR`, `ZUBUG_BIN_DIR`, `ZUBUG_WEB_DATA_DIR`, `ZUBUG_SNAPSHOT`, `ZUBUG_SERVE_TOKEN_FILE`, `ZUBUG_PROJECT_CONFIG_DIR`, `DISCORD_NOTIFY_SECRETS_FILE`, `ZB_BUGCROWD_TOKEN_FILE`, `ZB_BUGCROWD_API_TOKEN`, `ZUBUG_INSTALL_REEXEC`).
- `ws-list` prints one `<name>\t<path>` line per live workspace, sorted by name.
- Isolation across workspaces (the `ws-isolation` scenario, not a control-zb subcommand): a program seeded in one workspace is absent from the other.
- `ws-remove` removes only the named workspace's `instance/` (and any stray `.opencode`) and keeps `evidence/`.
- Probe compatibility (the `ws-probe-compat` scenario, not a control-zb subcommand): every existing probe takes a workspace path unchanged: `doctor`, `zb`, `mcp-probe`, `serve-probe` and `gc-probe` accept a `verify-ws/<name>` dir exactly like a run dir.

## How to get to it (user POV)

- In the skill directory, run `scripts/control-zb ws-create <name>` to get your own workspace.
- Run `eval "$(scripts/control-zb ws-env <name>)"` in your shell to pin `HOME`, `ZUBUG_DATA`, `ZUBUG_CACHE` and `XDG_CONFIG_HOME` to it (plus `OPENCODE_CONFIG_DIR`, `USER`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM` and the other runtime overrides unset), or just pass the workspace path to `scripts/control-zb zb <ws> -- ...` and the probes; the harness pins and scrubs the same environment itself.
- Run `scripts/control-zb ws-list` to see live workspaces.
- Run `scripts/control-zb ws-remove <name>` with your own name only when done.

## Driving it with scripts/control-zb

Preconditions:

- `scripts/control-zb build` has run, so a local binary exists at `<repo-root>/target/debug/zb`.
- No workspace named `alpha` or `beta` exists yet under `target/verify-ws/` (a removed workspace's evidence-only shell still blocks reuse of its name; see Gotchas). Commands below run from the skill directory.

- **Create two workspaces.** Run `ALPHA=$(scripts/control-zb ws-create alpha)` and `BETA=$(scripts/control-zb ws-create beta)`. Exit code `0` each; each prints exactly its path (`<repo-root>/target/verify-ws/alpha`, `.../beta`). `scripts/control-zb ws-list` prints two sorted lines, `alpha\t<alpha path>` then `beta\t<beta path>`. `ls "$ALPHA/instance"` shows `cache  home  store  workspace`, and `$ALPHA/evidence` exists.
- **Env recipe.** Run `( eval "$(scripts/control-zb ws-env alpha)"; printf 'ZUBUG_DATA=%s\nHOME=%s\nZUBUG_CACHE=%s\n' "$ZUBUG_DATA" "$HOME" "$ZUBUG_CACHE" )`. Exit code `0`; it prints `ZUBUG_DATA=<alpha>/instance/store`, `HOME=<alpha>/instance/home` and `ZUBUG_CACHE=<alpha>/instance/cache`. The subshell keeps the eval from leaking into the rest of this journey; in your own shell, evaluate without the subshell to drive the binary directly. The eval also unsets the other runtime overrides and exports `XDG_CONFIG_HOME=<alpha>/instance/home/.config`, `OPENCODE_CONFIG_DIR=<alpha>/instance/home/.config/opencode`, `USER=tester`, `GIT_CONFIG_GLOBAL=/dev/null` and `GIT_CONFIG_SYSTEM=/dev/null`, alongside the three printed above.
- **Seed alpha.** Run `scripts/control-zb doctor "$ALPHA"` (every check `PASS`), then `scripts/control-zb zb "$ALPHA" -- program add hackerone/alphaone --name AlphaOne --state open` and `scripts/control-zb zb "$ALPHA" -- program show alphaone`. Exit code `0` each; the read-back names platform `hackerone`, handle `alphaone`.
- **Seed beta differently.** Run `scripts/control-zb doctor "$BETA"`, then `scripts/control-zb zb "$BETA" -- program add hackerone/betaone --name BetaOne --state open` and `scripts/control-zb zb "$BETA" -- program show betaone`. Exit code `0` each; the read-back names `betaone`.
- **Prove isolation across.** Run `scripts/control-zb zb "$BETA" -- program show alphaone; echo "exit=$?"` and `scripts/control-zb zb "$ALPHA" -- program show betaone; echo "exit=$?"` (standalone, not under `set -e`). Each exits `1`: the other workspace's program does not exist there, even though both seeds succeeded in their own workspace.
- **Remove alpha only.** Run `scripts/control-zb ws-remove alpha`. Exit code `0`; stdout says the instance was removed and `evidence kept at <alpha>/evidence`. `$ALPHA/evidence/doctor.log` still exists (the proof survived), `$ALPHA/instance` is gone, and `scripts/control-zb ws-list` now shows only `beta`.
- **Beta intact and doctorable.** Run `scripts/control-zb zb "$BETA" -- program show betaone` (exit `0`, still `betaone`) and `scripts/control-zb doctor "$BETA"` (every check `PASS`). Removing alpha touched nothing of beta's.
- **Cleanup yours.** When the proof is captured, run `scripts/control-zb ws-remove beta` (your own name only). Both evidence dirs remain at `target/verify-ws/<name>/evidence/` until you delete those shells yourself.
- **Proof.** Keep the `ws-list` output, both `doctor.log` files, the seed and cross-absence `zb-NNN.log` evidence under each workspace's `evidence/`, and the `ws-remove alpha` line naming the kept evidence path.

## Gotchas

- Name rules are strict: `^[a-z][a-z0-9-]{0,62}$` (one leading lowercase letter, then up to 62 lowercase letters, digits or hyphens). Uppercase, dots, underscores, slashes and traversal are refused, as are the reserved names `evidence`, `instance`, `verify-runs` and `verify-ws`. `ws-create` also refuses a name whose target already exists.
- `ws-remove` takes a NAME only, never a path: passing `$BETA`, `../beta` or any slash-containing value is refused, and its canonical containment check must equal `target/verify-ws/<name>`, so no argument can remove another agent's workspace or anything outside `target/verify-ws/`. Clean up only your own name; anyone who knows a name could remove that workspace, so pick a name only your session uses.
- Evidence is kept on remove, by design (the same invariant as `cleanup`): `ws-remove <name>` deletes only that workspace's `instance/` and any stray `<ws>/.opencode`, never `evidence/`. It refuses (exit `1`, nothing removed) when `<ws>/.opencode` is a symlink: remove that symlink yourself first, then rerun. Removal first chmods the `instance/` tree `u+w` without following symlinks (`find` without `-L`), because an installed release under `instance/store/configs/releases/` is read-only and plain `rm -rf` would fail on it. A removed name cannot be recreated with `ws-create` while its evidence-only shell remains — delete `target/verify-ws/<name>` yourself, outside the harness, only after the proof is captured elsewhere.
- Workspace paths work with all probes unchanged: `doctor`, `zb`, `mcp-probe`, `serve-probe` and `gc-probe` accept a `verify-ws/<name>` dir exactly like a `verify-runs/<id>` run dir, because the layout is run-compatible (`instance/{store,home}` plus `evidence/`, with `workspace` and `cache` extra). There are no `ws-` variants of the probes.
- `ws-env` only prints exports and unsets; nothing changes until you `eval` it in your own shell. Driving through `scripts/control-zb zb <ws> -- ...` needs no eval, but the harness does not reuse the eval'd cache: its `pinned_env` scrubs inherited `XDG_*`/`ZUBUG_*` overrides and test-only env (including `XDG_CACHE_HOME`, `XDG_BIN_HOME`, `ZUBUG_BIN_DIR`, `ZB_BUGCROWD_TOKEN_FILE` and `ZB_BUGCROWD_API_TOKEN`), empties `ZUBUG_DATA` and `ZUBUG_CACHE`, pins `HOME` to `<ws>/instance/home` and passes `--root <ws>/instance/store`, so the cache resolves under the workspace `HOME` cache (`<ws>/instance/home/.cache/zubug`), not `<ws>/instance/cache`. Only the `gc` probe pins `<ws>/instance/cache` (as `ZUBUG_CACHE`). Eval'ing one workspace's env in one shell does not affect another agent's shell.
- Passing a workspace by name (`ws-env`, `ws-remove`) refuses an in-place symlinked workspace root or symlinked `instance` components. The probes take a path and canonicalize it (pre-existing semantics, exactly as for run dirs): an external symlink alias that resolves into `target/verify-ws/<name>` is accepted, while symlinked `instance` components in the resolved tree are refused. `ws-list` shows only live workspaces (complete `instance/store`, `instance/home` and `evidence/`); a removed workspace drops off the list even though its evidence remains.
