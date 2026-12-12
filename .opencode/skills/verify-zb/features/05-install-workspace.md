# Install and workspace

> **UNVERIFIED (code-read only):** this feature has not been executed end to end. Every step below was written from `install.sh` and `tools/zb/src/install_init.rs` reading, with preconditions listed in Driving. Treat a first execution as discovery: if a step fails, report the exact step and output back into this file instead of improvising around it, and only drop this banner after a clean literal replay.

The heavy path: `./install.sh <workspace>` renders a release from `configs/` into the store (rendered placeholders, a read-only release dir, a copied `zb` binary, a `configs/current` symlink), then runs the release's `zb init <workspace>` to wire workspace links and marker files. After that, agents work from the workspace while `zb` keeps writing to the store. Bare `zb init` with no DIR argument and no workspace pointer recorded is store-only and never creates this workspace; with a pointer recorded it re-runs workspace setup from the installed release. Here `<workspace>` is the workspace directory passed to `./install.sh` (absent or empty on first install), and `<workspace2>` is a second workspace directory for `zb workspace move`.

## Sub-features

- `install-release` renders a release from `configs/`, swaps `configs/current`, and records the release in `config.json`.
- `workspace-init` creates the workspace marker and links (`AGENTS.md`, `.opencode/agents|commands|plugins`, `.agents/skills`) pointing at `configs/current`.
- `workspace-check` verifies pointer, links, marker and rendered text with exit 0.
- `store-only-init` is the contrast: bare `zb init` (no DIR argument, no pointer recorded) creates store layout only; with a pointer recorded it instead re-runs workspace setup from the installed release.

## How to get to it (user POV)

- Run `./install.sh <workspace>` from the repo root the first time (target absent or empty); run `./install.sh` again later to publish a new release.
- Run `zb init <workspace>` to set up or repair workspace links from the installed release.
- Run `zb workspace check` to verify the workspace; run `zb workspace move <workspace2>` to repoint it.

## Driving it with scripts/control-zb

Preconditions:

- `scripts/control-zb build` has run, so a local binary exists at `<repo-root>/target/debug/zb`.
- An agent checkout is available. Run these three lines literally, in order: `[ -n "${FAZUH_AGENT_HOME:-}" ] || : "${HOME:?HOME must be set, or set FAZUH_AGENT_HOME explicitly}"`; `AGENT_HOME=${FAZUH_AGENT_HOME:-$HOME/.local/share/fazuh-agent}`; `case "$AGENT_HOME" in /*) ;; *) echo "refusing non-absolute AGENT_HOME: $AGENT_HOME (set an absolute FAZUH_AGENT_HOME)" >&2; exit 1 ;; esac`. Then confirm `$AGENT_HOME/config/instructions/global-instruction.md` exists; that single marker file is all `install.sh` checks. This recipe is deliberately stricter than `install.sh:44`: install.sh expands a leading `~` in FAZUH_AGENT_HOME (`expand_tilde`, install.sh:10-11) and tolerates an unset HOME, while this recipe requires an absolute path (a `~` or relative value is refused by the case guard) and a set HOME when FAZUH_AGENT_HOME is unset or empty. For absolute values the outcome is identical. Its error message names the FAZuH/agent project as the source to install that checkout from; this repo does not ship one. The install command below passes `FAZUH_AGENT_HOME="$AGENT_HOME"`.
- `git` and `python3` are on `PATH` (`install.sh` requires both; `curl` is needed only by its download branch at `install.sh:258` and is not used on this offline `ZB_BINARY_PATH` path), and the repo has no uncommitted changes under `configs/` or `install.sh` (or pass `--allow-dirty`).
- `RUN` comes from `RUN=$(scripts/control-zb new-run)`; its `instance/workspace` target does not exist yet. This journey deliberately does not use the harness `zb` passthrough for the install step: `install.sh` is the user entry point under test, driven directly with an isolated environment.

- **Install into the run store.** Working directory for this bullet only is the repo root; every other bullet assumes the skill directory (the baseline). Run these commands in order, literally: `cd <repo-root>`, then `ZB_BINARY_PATH="$PWD/target/debug/zb" ZUBUG_DATA="$RUN/instance/store" ZUBUG_CACHE="$RUN/instance/cache" HOME="$RUN/instance/home" FAZUH_AGENT_HOME="$AGENT_HOME" ./install.sh "$RUN/instance/workspace" > "$RUN/evidence/install.log" 2>&1`, then check the exit code (`echo $?` while not under `set -e`, or guard the line), then `cd .opencode/skills/verify-zb` (relative to `<repo-root>`) to return to the baseline skill directory for the remaining bullets. Exit code `0`; the log ends with the workspace setup from the release's `zb init`. Passing `ZB_BINARY_PATH` keeps the binary step offline; here `ZUBUG_DATA`/`ZUBUG_CACHE` are set deliberately because `install.sh` resolves its store and cache from them (unlike harness `zb` calls, which pin `--root` and empty both variables).
- **Workspace links exist.** List `$RUN/instance/workspace`. It contains `.zubug` with `role: workspace` and a `store` field naming the run store, plus `AGENTS.md`, `.opencode/agents`, `.opencode/commands`, `.opencode/plugins` and `.agents/skills` symlinks into the run store's `configs/current`, and `$RUN/instance/home/.local/bin/zb` (the `zb` link `zb init` writes under the pinned run `HOME`).
- **Workspace check passes.** Run `scripts/control-zb zb "$RUN" -- workspace check`. Exit code `0` and no problems reported. (The harness pins `--root` to the run store, whose `config.json` holds the workspace pointer the install recorded.)
- **Store-only contrast.** In a second run (`RUN2=$(scripts/control-zb new-run)`), run `scripts/control-zb zb "$RUN2" -- init` and then `scripts/control-zb zb "$RUN2" -- doctor --json`. Exit code `0` with `errors: []`, and the store has no `configs/current` and no workspace pointer: bare `init` with no DIR argument and no pointer never invents a workspace. Giving `zb init` a workspace dir here fails with `no installed release ... run install.sh first`.
- **Proof.** Keep `install.log` (under `<run>/evidence/`), the `workspace check` evidence log, and the workspace listing. This journey's install step is heavy; if it cannot run (missing agent marker, dirty `configs/`, no `python3`), report it failed with that precondition unmet rather than substituting a bare-init store. Until a clean literal replay is recorded in this file, this feature stays UNVERIFIED (see the banner).

## Gotchas

- `install.sh` copies `configs/` only: never `.opencode/skills/verify-zb/` or any other repo path. This verification skill is dev tooling on the checkout; an installed workspace will not contain it, and that is correct.
- Without `ZB_BINARY_PATH`, `install.sh` downloads the prebuilt `zb` binary from the latest GitHub release: that is a network path (excluded offline) and fails outright while release assets are unpublished. The offline path is a locally built binary via `ZB_BINARY_PATH`, exactly as above.
- `install.sh` refuses a repo with uncommitted changes under `configs/` or `install.sh` unless `--allow-dirty` is given (the release id then gains a `-dirty` suffix), and refuses a first-install workspace that exists and is non-empty or that overlaps the store.
- Release directories are made read-only and `configs/current` is swapped atomically; a writable release is a `doctor` error. `zb init --rollback` repoints `current` to the previous release and re-renders it.
- The install links `zb` into `$HOME/.local/bin`; with the run home pinned that lands inside the run. Do not run this journey with the real `HOME`; it would mutate the developer's real agent setup.
- Cleanup removes the whole run `instance/` (store, home, workspace, cache) and keeps `evidence/`, including `install.log`. The read-only release tree removes fine with it; no binary or server process is left running.
