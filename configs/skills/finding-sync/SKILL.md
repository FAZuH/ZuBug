---
name: finding-sync
description: >-
  Copy one ZuBug finding from the hunting host to this machine over ssh and
  rsync for review, then send FORM.md and NOTES.md edits back. Triggers:
  review a finding on another machine, pull a finding from the hunting host,
  push review edits back, check whether a local finding copy is stale.
---

# finding-sync

A finding lives in the store on the hunting host. The reviewer works on a
local copy made by `scripts/finding-sync.sh` in this skill's directory. The
host copy stays canonical; the local copy is a review mirror.

## Before the first pull

- ssh key access to the host works without a password prompt
  (`ssh -o BatchMode=yes <host> true`). The script runs ssh in batch mode.
- `rsync` exists on both machines.
- The host name is an argument or an `~/.ssh/config` alias. It never goes
  into this repo.
- If the store is readable only through sudo (its home is mode 0700 and the
  ssh user is not its owner), add `--remote-sudo`: remote commands run as the
  finding directory's owner through passwordless sudo. The state file records
  it, so `status` and `push` reuse it without the flag.
- Pick a destination outside every git work tree, for example a review
  directory in `$ZUBUG_REVIEW`. The script refuses a destination inside a
  repo, including this one: finding data never enters ZuBug.

## Steps

1. **Pull.**

   ```bash
   .agents/skills/finding-sync/scripts/finding-sync.sh pull <host> <finding-ref> --dest <dir>
   ```

   `<finding-ref>` is what `zb path --finding` takes on the host
   (`<platform>/<handle>/<slug>` or a unique slug). When `zb` on the host
   cannot find the store over ssh, add `--remote-data <store>`, or pass the
   directory itself with `--remote-dir <dir>` (preferred with
   `--remote-sudo`, since `zb` must then be on root's PATH). Done when the script prints
   `ok` for `FORM.md`, `NOTES.md` and `POC.mp4`.
2. **Review** the local `FORM.md`, `NOTES.md` and `POC.mp4`.
   `git log -p FORM.md` shows the round history when the finding is a git
   repo.
3. **Push edits back**, only when the reviewer changed `FORM.md` or
   `NOTES.md`:

   ```bash
   .agents/skills/finding-sync/scripts/finding-sync.sh push <dir> --commit "form: <change>"
   ```

   Done when the script prints `pushed` and, with `--commit`, the new commit
   line from the host.
4. **Check staleness** any time with `finding-sync.sh status <dir>`. It
   compares the local and host `FORM.md` and `NOTES.md` against the last
   sync.

## What a pull copies

| Set | Contents |
|---|---|
| Review (default) | `finding.json`, `FORM.md`, `NOTES.md`, `.gitignore`, the `POC.mp4` symlink and the one video it points to, `.scratch/*-evidence.zip` and its `.sha256`, Markdown up to four levels under `.scratch/` (reports, receipts, reviews, critiques) |
| `--full` | the whole finding directory |

`attachments/` is never copied in either mode: its symlinks stay on the host
and are never materialized as copies on the local copy.

The finding's `.git/` is mirrored exactly in both modes. When the host
finding has no repo, the local copy gets one with the finding whitelist
(`FORM.md`, `NOTES.md`, `POC.mp4`, `.gitignore`) and an initial commit, so
review edits are tracked. If the host finding later gets a repo, the next
pull replaces that local history with the host mirror. Raw captures, other
video takes and `.scratch/work/` stay on the host unless `--full` is used.

## Conflict rules

- **Local edits not pushed:** `pull` refuses. Push them, or rerun `pull`
  with `--force` to take the host version.
- **Host changed since the last sync (diverged `FORM.md`/`NOTES.md`):**
  `push` refuses, and `pull` with local edits refuses the same way. Stop and
  reconcile instead of overwriting either side: show the diff both ways
  (local against host), merge line-level keeping both sides' non-conflicting
  changes, then commit the merged result in the finding repo (`push
  --commit`). The script still needs `--force` to transport a push whose
  host hash diverged; after a reconcile that preserves both sides that is a
  merged push, not a blind overwrite. Discarding one side entirely
  (`pull --force` or `push --force` as an overwrite) is allowed only on an
  explicit user say-so in that moment, never as a standing flag in state.
- **Commits** happen on the host, through `push --commit`. The local `.git/`
  is a mirror that the next pull replaces, so a commit made locally is
  lost.

## Boundaries

- `push` sends only `FORM.md` and `NOTES.md`. Videos, receipts and evidence
  are produced on the host by the hunt agents.
- `finding.json` belongs to `zb` on the host; the pulled copy is read-only
  context.
- Submitting stays manual: the user pastes `FORM.md` into the platform.