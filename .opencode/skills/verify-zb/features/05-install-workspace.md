# Install and workspace

The heavy path: `./install.sh <workspace>` renders a release from `configs/` into the store (rendered placeholders, a read-only release dir, a copied `zb` binary, a `configs/current` symlink), then runs the release's `zb init <workspace>` to wire workspace links and marker files. After that, agents work from the workspace while `zb` keeps writing to the store. Bare `zb init` with no DIR argument and no workspace pointer recorded is store-only and never creates this workspace; with a pointer recorded it re-runs workspace setup from the installed release. Here `<workspace>` is the workspace directory passed to `./install.sh` (absent or empty on first install), and `<workspace2>` is a second workspace directory for `zb workspace move`.

## Sub-features

- `install-release` renders a release from `configs/`, swaps `configs/current`, and records the release in `config.json`.
- `workspace-init` creates the workspace marker and links (`AGENTS.md`, `.opencode/agents|commands|plugins`, `.agents/skills`) pointing at `configs/current`.
- `workspace-check` verifies pointer, links and marker (plus rendered text and commit-vs-HEAD when a repo is found), prints its summary line on a completed check, and exits 0 when there are no errors (warnings still exit 0).
- `store-only-init` is the contrast: bare `zb init` (no DIR argument, no pointer recorded) creates store layout only; with a pointer recorded it instead re-runs workspace setup from the installed release.

## How to get to it (user POV)

- Run `./install.sh <workspace>` from the repo root the first time (target absent or empty); run `./install.sh` again later to publish a new release.
- Run `zb init <workspace>` to set up or repair workspace links from the installed release.
- Run `zb workspace check` to verify the workspace; run `zb workspace move <workspace2>` to repoint it.

## Driving it with scripts/control-zb

Preconditions:

- `scripts/control-zb build` has run, so a local binary exists at `<repo-root>/target/debug/zb`.
- No FAZuH/agent checkout or global agent config is required. `install.sh` ignores `FAZUH_AGENT_HOME` even when set, and the command below points `HOME` at the run, so `$HOME/.local/share/fazuh-agent` does not exist: the run proves `install.sh` succeeds without an agent install. To prove the explicit env path too, run the same install in a fresh run with `FAZUH_AGENT_HOME` pointing at any nonexistent path; it must succeed the same way.
- `git` and `python3` are on `PATH` (`install.sh` requires both; `curl` is needed only by its download branch at `install.sh:269-276` and is not used on this offline `ZB_BINARY_PATH` path), and the repo has no uncommitted changes under `configs/` or `install.sh` (or pass `--allow-dirty`). The real `systemctl` and `loginctl` are used only for the read-only host before/after checks; steps 5, 6 and 10 run against run-local fakes on `PATH` so nothing reaches the host.
- `RUN` comes from `RUN=$(scripts/control-zb new-run)`; its `instance/workspace` target does not exist yet. This journey deliberately does not use the harness `zb` passthrough for the install step: `install.sh` is the user entry point under test, driven directly with an isolated environment.

- **Fake tools for steps 5, 6 and 10.** Create `$RUN/instance/fakebin` and `$RUN/instance/fakelog` with the four fakes below (all `chmod +x`). `opencode` records its argv to `$FAKE_LOG/opencode.argv` and, for `mcp list`, prints `<server> connected` for every key under `mcp.servers` in `$PWD/.opencode/opencode.json`. `git` records its argv to `$FAKE_LOG/git.argv`, handles `-C` paths under `$WIKI_CACHE` (clone creates the target dir with `.git` and `README.md`; `rev-parse --show-toplevel` prints the `-C` path; `rev-parse HEAD`/`--short HEAD` print fixed hashes; `remote get-url origin` prints the upstream URL; `status --porcelain` prints nothing) and delegates every other call to `$REAL_GIT`. `systemctl` records its argv to `$FAKE_LOG/systemctl.argv` and answers `--user is-active --quiet zubug-campaign.service` with exit `3`, `--user list-units --type=service --state=running --no-legend --no-pager` with exit `0` and empty stdout, and `--user daemon-reload` / `--user enable --now zubug-campaign.service` with exit `0`. `loginctl` records its argv to `$FAKE_LOG/loginctl.argv` and exits `0`.

```bash
mkdir -p "$RUN/instance/fakebin" "$RUN/instance/fakelog"
cat > "$RUN/instance/fakebin/opencode" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_LOG/opencode.argv"
if [ "${1:-}" = "mcp" ] && [ "${2:-}" = "list" ]; then
  python3 - "$PWD/.opencode/opencode.json" <<'PY'
import json, sys
try:
    data = json.load(open(sys.argv[1]))
except Exception:
    sys.exit(0)
for name in (data.get("mcp") or {}).get("servers") or {}:
    print(f"{name} connected")
PY
fi
exit 0
EOF
cat > "$RUN/instance/fakebin/git" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_LOG/git.argv"
repo=""
args=("$@")
i=0
while [ $i -lt ${#args[@]} ]; do
  if [ "${args[$i]}" = "-C" ]; then
    repo="${args[$((i+1))]:-}"
    i=$((i+2))
    continue
  fi
  break
done
case "$repo" in
  "$WIKI_CACHE"|"$WIKI_CACHE"/*)
    sub="${args[$i]:-}"
    case "$sub" in
      clone)
        tmp="${args[$((i+2))]:-}"
        mkdir -p "$repo/$tmp/.git"
        printf '# Wiki\n' > "$repo/$tmp/README.md"
        exit 0
        ;;
      rev-parse)
        if [ "${args[$((i+1))]:-}" = "--show-toplevel" ]; then
          printf '%s\n' "$repo"
        elif [ "${args[$((i+1))]:-}" = "--short" ]; then
          printf '0000000\n'
        else
          printf '0000000000000000000000000000000000000000\n'
        fi
        exit 0
        ;;
      remote)
        printf 'https://github.com/daffainfo/AllAboutBugBounty.git\n'
        exit 0
        ;;
      status)
        exit 0
        ;;
      *)
        exit 0
        ;;
    esac
    ;;
esac
exec "$REAL_GIT" "$@"
EOF
cat > "$RUN/instance/fakebin/systemctl" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_LOG/systemctl.argv"
case "$*" in
  "--user is-active --quiet zubug-campaign.service") exit 3 ;;
  "--user list-units --type=service --state=running --no-legend --no-pager") exit 0 ;;
  "--user daemon-reload") exit 0 ;;
  "--user enable --now zubug-campaign.service") exit 0 ;;
  *) exit 0 ;;
esac
EOF
cat > "$RUN/instance/fakebin/loginctl" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_LOG/loginctl.argv"
exit 0
EOF
chmod +x "$RUN/instance/fakebin/opencode" "$RUN/instance/fakebin/git" "$RUN/instance/fakebin/systemctl" "$RUN/instance/fakebin/loginctl"
```

- **Preflight.** Under the exact `env -i` prefix used for the install (with `ZB_BINARY_PATH` pointing at the repo-root binary), `command -v opencode`, `command -v git`, `command -v systemctl` and `command -v loginctl` must each print a path under `$RUN/instance/fakebin`; abort the journey if any does not. Run:

```bash
env -i PATH="$RUN/instance/fakebin:$PATH" HOME="$RUN/instance/home" XDG_CONFIG_HOME="$RUN/instance/home/.config" XDG_STATE_HOME="$RUN/instance/home/.local/state" XDG_RUNTIME_DIR="$RUN/instance/home/.run" OPENCODE_CONFIG_DIR="$RUN/instance/home/.config/opencode" USER=tester GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null ZB_BINARY_PATH="$(cd ../../.. && pwd)/target/debug/zb" ZUBUG_DATA="$RUN/instance/store" ZUBUG_CACHE="$RUN/instance/cache" FAKE_LOG="$RUN/instance/fakelog" REAL_GIT="$(command -v git)" WIKI_CACHE="$RUN/instance/cache/wiki" FAKEBIN="$RUN/instance/fakebin" bash -c 'for t in opencode git systemctl loginctl; do p=$(command -v "$t"); case "$p" in "$FAKEBIN"/*) ;; *) printf "preflight: %s resolves to %s, not %s\n" "$t" "$p" "$FAKEBIN" >&2; exit 1;; esac; done'
```

- **Host state before.** Record the real host's read-only state into `$RUN/evidence/host-before.txt`:

```bash
{
  out=$(systemctl --user is-enabled zubug-campaign.service 2>&1); rc=$?
  printf 'is-enabled rc=%s out=%s\n' "$rc" "$out"
  out=$(loginctl show-user "$USER" -p Linger 2>&1); rc=$?
  printf 'linger rc=%s out=%s\n' "$rc" "$out"
} > "$RUN/evidence/host-before.txt"
```

- **Install into the run store.** Working directory for this bullet only is the repo root; every other bullet assumes the skill directory (the baseline). Run these commands in order, literally: `cd <repo-root>`, then `env -i PATH="$RUN/instance/fakebin:$PATH" HOME="$RUN/instance/home" XDG_CONFIG_HOME="$RUN/instance/home/.config" XDG_STATE_HOME="$RUN/instance/home/.local/state" XDG_RUNTIME_DIR="$RUN/instance/home/.run" OPENCODE_CONFIG_DIR="$RUN/instance/home/.config/opencode" USER=tester GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null ZB_BINARY_PATH="$PWD/target/debug/zb" ZUBUG_DATA="$RUN/instance/store" ZUBUG_CACHE="$RUN/instance/cache" FAKE_LOG="$RUN/instance/fakelog" REAL_GIT="$(command -v git)" WIKI_CACHE="$RUN/instance/cache/wiki" ./install.sh "$RUN/instance/workspace" > "$RUN/evidence/install.log" 2>&1`, then check the exit code (`echo $?` while not under `set -e`, or guard the line), then `cd .opencode/skills/verify-zb` (relative to `<repo-root>`) to return to the baseline skill directory for the remaining bullets. Exit code `0`; the log shows the release header, the workspace setup from the release's `zb init`, `zb MCP server registered in <workspace>/.opencode/opencode.json`, `opencode mcp list: zb-<hash> connected`, the wiki JSON with `"present": true` and `"path": "<cache>/wiki/all-about-bug-bounty"`, `boot:      <unit path> (idle unload off in <config path>)`, `boot:      enabled and started zubug-campaign.service` and `boot:      lingering enabled for tester`, with no `warning:` lines for steps 5, 6, 7 or 10. `env -i` scrubs every inherited `ZUBUG_*`, `XDG_*`, token and skip variable, so nothing from the host leaks in. Passing `ZB_BINARY_PATH` keeps the binary step offline; here `ZUBUG_DATA`/`ZUBUG_CACHE` are set deliberately because `install.sh` resolves its store and cache from them (unlike harness `zb` calls, which pin `--root` and empty both variables). Steps 5–7 write only under the run (`$WORKSPACE/.opencode/opencode.json`, `$ZUBUG_CACHE/wiki/...`, `$XDG_CONFIG_HOME/zubug/secrets/discord/README.md`); step 10 writes only under `$XDG_CONFIG_HOME` and calls only the fake `systemctl`/`loginctl`.

- **Step 5, 6, 7 and 10 results.** Assert the run-local files and fake argv logs: `$RUN/instance/workspace/.opencode/opencode.json` exists with `mcp.servers.zb-<hash>` whose `command` is `[<store>/configs/current/bin/zb, "mcp"]`; `$RUN/instance/cache/wiki/all-about-bug-bounty/README.md` exists; `$RUN/instance/home/.config/zubug/secrets/discord/README.md` exists; `$RUN/instance/home/.config/systemd/user/zubug-campaign.service` exists; `$RUN/instance/home/.config/opencode/opencode.json` exists with `experimental.location_idle_timeout: false`. `$RUN/instance/fakelog/opencode.argv` contains `mcp list`; `$RUN/instance/fakelog/git.argv` contains `clone https://github.com/daffainfo/AllAboutBugBounty.git`; `$RUN/instance/fakelog/systemctl.argv` contains `--user is-active --quiet zubug-campaign.service`, `--user list-units --type=service --state=running --no-legend --no-pager`, `--user daemon-reload` and `--user enable --now zubug-campaign.service`; `$RUN/instance/fakelog/loginctl.argv` contains `enable-linger tester`.

- **Host state after.** Record the same read-only host state into `$RUN/evidence/host-after.txt` and require `diff -u "$RUN/evidence/host-before.txt" "$RUN/evidence/host-after.txt"` to be empty (the fakes kept the host's systemd user units and linger setting untouched).

- **Workspace links exist.** List `$RUN/instance/workspace`. It contains `.zubug` with `role: workspace` and a `store` field naming the run store, plus `AGENTS.md`, `.opencode/agents`, `.opencode/commands`, `.opencode/plugins` and `.agents/skills` symlinks into the run store's `configs/current`, `$RUN/instance/home/.local/bin/zb` (the `zb` link `zb init` writes under the pinned run `HOME`), and `.opencode/opencode.json` written by step 5's `zb mcp connect`.
- **Workspace check passes.** Run `scripts/control-zb zb "$RUN" -- workspace check`. Exit code `0`, no `ERROR` lines, and stdout ends with the summary line `workspace: 0 errors, <N> warnings` (warnings still exit 0). (The harness pins `--root` to the run store, whose `config.json` holds the workspace pointer the install recorded.)
- **Fresh-run workspace show/check.** In a second fresh run (`RUN2=$(scripts/control-zb new-run)`), run in order: `scripts/control-zb zb "$RUN2" -- init`, `scripts/control-zb zb "$RUN2" -- workspace show`, `scripts/control-zb zb "$RUN2" -- workspace check`. `workspace show` exits `0` and prints exactly 3 lines: `workspace: (none)`, `store:     <run2>/instance/store`, `release:   (none)` (an unset workspace pointer and an uninstalled release both render `(none)`; the three keys always print). `workspace check` exits `1`: stdout is `ERROR workspace pointer is not set (run install.sh DIR, then zb init DIR)` followed by the summary line `workspace: 1 errors, 0 warnings`.
- **Store-only contrast.** In a second run (`RUN2=$(scripts/control-zb new-run)`), run `scripts/control-zb zb "$RUN2" -- init` and then `scripts/control-zb zb "$RUN2" -- doctor --json`. Exit code `0` with `errors: []`, and the store has no `configs/current` and no workspace pointer: bare `init` with no DIR argument and no pointer never invents a workspace. Giving `zb init` a workspace dir here fails with `no installed release ... run install.sh first`.
- **Proof.** Keep `install.log` (under `<run>/evidence/`), the `workspace check` evidence log, and the workspace listing. This journey's install step is heavy; if it cannot run (dirty `configs/`, no `python3`), report it failed with that precondition unmet rather than substituting a bare-init store. This feature is verified by literal replay: a clean end-to-end install replay passed.

## Gotchas

- `install.sh` copies `configs/` plus the `zb` binary as `bin/zb` into the staged release: never `.opencode/skills/verify-zb/` or any other repo path. This verification skill is dev tooling on the checkout; an installed workspace will not contain it, and that is correct.
- `ZB_BINARY_PATH` in `install.sh` (not the harness resolver in SKILL.md): only a non-empty value counts: empty or unset takes the download path; a leading `~` or `~/` is tilde-expanded; a relative path resolves against the caller's `$PWD` (the repo root in the install bullet above, because of its `cd`); the only validation is a regular-file test (`-f`): no executable-bit, architecture or version check, so a wrong-arch or non-`zb` regular file is copied as `bin/zb` and fails later instead of up front. Without a non-empty `ZB_BINARY_PATH`, `install.sh` downloads the prebuilt `zb` binary from the latest GitHub release: that is a network path (excluded offline); release assets exist for Linux x86_64 (`zb-linux-x86_64`), which downloads without auth, and other OS/arch (or a missing asset) need a local binary via `ZB_BINARY_PATH`. The offline path is a locally built binary via `ZB_BINARY_PATH`, exactly as above.
- Release id format is `<yyyymmddTHHMMSS>-<short>[-dirty]`: a UTC stamp (`date -u +%Y%m%dT%H%M%S`), `git rev-parse --short HEAD`, and a `-dirty` suffix when built from uncommitted changes. `install.sh` refuses a repo with uncommitted changes under `configs/` or `install.sh` unless `--allow-dirty` is given, and refuses a first-install workspace that exists and is non-empty or that overlaps the store. Same-second reinstall collision: a second install within the same UTC second at the same commit computes the same release id and refuses with `release already exists: <id>` (exit 1) rather than overwriting `configs/releases/<id>`; wait a second (or commit) and rerun.
- Release directories are made read-only and `configs/current` is swapped atomically; a writable release is a `doctor` error. `zb init --rollback` repoints `current` to the previous release and re-renders it.
- The `zb` home link (`$HOME/.local/bin/zb` -> `configs/current/bin/zb`) belongs to `zb init`'s workspace path, not to install.sh's copy step: install.sh runs the release binary's `zb init`, and that step links it. It is skipped on the store-only path (bare `zb init` with no workspace pointer returns before linking). With the run home pinned that lands inside the run. Do not run this journey with the real `HOME`; it would mutate the developer's real agent setup.
- `workspace check` prints its `workspace: <N> errors, <M> warnings` summary line on a completed check, pass or fail, and warnings alone still exit `0`; when it fails before that - an explicit `--repo` without `configs/`, or an unreadable store config - it prints only the error and exits `1`, with no summary line. Its rendered-text and commit-vs-HEAD checks run only when a repo is found: `--repo PATH` always names one, while discovery from the running binary's ancestors needs a directory containing BOTH `configs/` and `tools/` above the executable. This repo has no `tools/`, so even the harness debug binary under `<repo-root>/target/debug/zb` silently skips those two checks; only `--repo` runs them. A `workspace check` PASS without `--repo` is therefore a narrower proof.
- Bundle remote-apply for a node whose `zb` account has no GitHub credentials (code-read; the recipe in `docs/zb.md`): create the bundle locally from an explicit ref range and fetch exactly the ref the bundle advertises, e.g. `git bundle create apply.bundle <old>..main`, copy it over, then in the checkout as the store account `git fetch <bundle> main && git merge --ff-only FETCH_HEAD`, then `./install.sh` (or `<old>..HEAD` plus `git fetch <bundle> HEAD`, the form recent deploys used). The fetch ref must match the bundle's advertised ref: a `..main` bundle advertises only `refs/heads/main`, so a `HEAD` fetch fails, and a `HEAD`-only bundle likewise rejects a `main` fetch.
- Cleanup removes the whole run `instance/` (store, home, workspace, cache) and keeps `evidence/`, including `install.log`. The read-only release tree removes fine with it; no binary or server process is left running.
