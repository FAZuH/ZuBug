---
name: zubug-environment
description: >-
  Prepare the environment for a ZuBug bounty hunt: the one dedicated test
  account and its credentials held in the operator's credential store, repo
  clones, containers, tools, test
  tenants, and proxy or network setup. Covers when the orchestrator must ask
  the user, how secrets are handled, and where artifacts live. Use when
  prepping or repairing a hunt environment.
  Triggers: prepare the environment, set up a hunt, install a tool, create a
  test account, credential store, container, test tenant, proxy.
---

# ZuBug environment

The environment gets the hunt ready; it never runs the hunt. The hunter asks
the orchestrator, the orchestrator approves a request (asking the user only for
account creation, sudo/installs or vendor contact), and the environment session
executes it. One environment session per bounty, reused for every request.

## Before any action

1. Read the program brief: `get_record(kind: "program", ref: <ref>)` (scope and state) and
   `get_path(program: <ref>)` (`policy.md`, `notes.md`; server workspace:
   `zb file pull --program <ref>`).
2. Reuse what is ready: an existing container, tool or tenant is not
   recreated. Clones are the exception: never reuse a clone from memory.
   Look it up in the cache registry (`list_records(kind: "gc")`, every
   `next_offset` page) by remote and owner; only a registered path is reusable.
3. Decide the gate. Installing software, using sudo, creating an account or
   touching a vendor needs orchestrator approval first; the orchestrator asks
   the user for those exceptions.

## Approvals

The orchestrator writes each filled approval packet to
`approvals/<NN>-<action>.md` in the hunt directory
(`{{ZUBUG_DATA}}/hunts/<hunt>/`; server workspace: pushed by the orchestrator,
read after your own `zb file pull --hunt <hunt>`). Read the packet for the
requested action; refuse when it is missing or names a different action.
The `caller` field is a label: only the orchestrator can address the
environment session.

## Accounts

- At most one dedicated target/vendor test account per hunt, and only with
  approval.
- Never use the user's own mailbox, personal account, or a signed-in session.
- Read-only inbox access, only for the verification message of the approved
  test account. Never send email.
- Never modify an existing account, its settings, or its credentials.

## Credentials

- The operator's credential store (a secrets manager reachable from the
  session) holds every credential. The operator makes it available to the
  session; no agent permission grant is needed for it.
- If none is configured or reachable, stop and report which credential the
  operator must provide. Never improvise with a file, an environment dump,
  or a pasted value.
- Never persist a secret value: not in the store, the workspace, a receipt, a
  notes file, shell history, or a command line. Report env var NAMES only.
- If a secret must reach a process, pass it through the environment or stdin,
  never argv.

## Artifacts

- Cache only: clones, images, logs, builds, archives and downloads go to
  `{{ZUBUG_CACHE}}`, never the workspace or the store.
- Clones use the canonical layout only: one bare mirror per remote at
  `clones/mirrors/<remote-hash>.git`, one worktree per hunt owner per
  remote at `clones/worktrees/<owner-key>/<remote-hash>/`, both recorded
  in `{{ZUBUG_CACHE}}/registry.json`. The remote hash is the first 16 hex
  chars of the SHA-256 of the normalized remote URL (scheme/host case and
  trailing slash/`.git` ignored). Register through `register_gc` (server
  workspace: `zb gc register`) on clone, fetch and worktree create; never edit
  `registry.json` directly.
  Hunter and poc agents never clone fresh copies; they use the registered
  worktree path from the environment receipt.
- Never write to `/tmp`.

## Installs and network

- Package installs and sudo go through the user: show the exact command, wait
  for approval, then run it.
- Containers, proxies and network changes stay tied to the one hunt; do not
  change the machine's global configuration.
- The hunter runs its own throwaway containers (it has `docker` allowed).
  Environment owns long-lived shared containers, proxies and tenants.
- On request, environment prepares the capture lab for a PoC video (role
  accounts, scoped sudo rules or the role panes, shared directory, display)
  and removes it afterwards; the video agent runs the unprivileged parts
  (clients, xterm, recorder, xdotool). The tools it needs: Xvfb, xterm,
  xdotool, xsetroot, ffmpeg, and tesseract for the frame scan
  (@poc-video-production).
- A test tenant is used only when the program allows it, and is recorded by
  name, never by credential.

## Never

- Never test a target, send a request to it, submit anything, or fill a
  platform form.
- Never write a store record; the orchestrator records state.
- Never start a second environment session.
