<div align="center">

<img src="docs/logo/mark/zubug-mark.svg" width="128" alt="ZuBug">

# ZuBug

**Bug-bounty process for OpenCode agents: rules, agent definitions, skills, and templates.**

</div>

<hr>

<div align="center">
● <a href="#usage">Usage</a>  ● <a href="#install">Install</a>  ● <a href="#layout">Layout</a>  ● <a href="#docs">Docs</a>
</div>

## Usage

ZuBug assumes the main OpenCode session runs the orchestrator from
[FAZuH/agent](https://github.com/FAZuH/agent). ZuBug ships only the agents,
skills and rules that orchestrator routes to.

ZuBug separates the process from the data:

- **Repo** (`<repo>`): this git repository, wherever it is cloned (`zb workspace check --repo <repo>` accepts an explicit repo; otherwise `zb` walks the executable's ancestors for a directory containing both `configs/` and `tools/`). Process only: rules, agents, skills, templates, and the `zb` CLI.
- **`configs/`**: the only thing `./install.sh` ships. Agent rules, agent definitions, and skills.
- **Store** (`$ZUBUG_DATA`, default `~/.local/share/zubug`): platforms, vendors, programs, hunts, findings, and the ledger. Written only through `zb`.
- **Workspace** (`<workspace>`): the OpenCode project where agents run, in any directory you choose (the first install creates it; pass it as the DIR argument). It links to the installed release in the store, never to this repo.

```text
ZuBug/                    repo: process only
├── configs/              what ships
│   ├── AGENTS.md         -> <ws>/AGENTS.md
│   ├── agents/*.md       -> <ws>/.opencode/agents/
│   ├── commands/*.md     -> <ws>/.opencode/commands/
│   ├── plugins/*.ts      -> <ws>/.opencode/plugins/
│   └── skills/<name>/    -> <ws>/.agents/skills/
├── tools/                zb CLI, tests, evidence packaging
└── docs/                 human docs

$ZUBUG_DATA/              store: hunt data
├── store.db              SQLite (WAL): records, events, ledger
├── programs/<platform>/<handle>/   policy.md and notes (records in store.db)
├── hunts/<date>-<slug>/            hunt artifacts (record in store.db)
├── findings/<platform>/<handle>/<slug>/   reports, FORM.md, NOTES.md, evidence, git
└── configs/              installed releases, current -> release

<workspace>                 workspace: where agents run
├── .zubug                pointer to the store
├── AGENTS.md             -> <store>/configs/current/AGENTS.md
├── .opencode/agents      -> <store>/configs/current/agents
├── .opencode/commands    -> <store>/configs/current/commands
├── .opencode/plugins     -> <store>/configs/current/plugins
└── .agents/skills        -> <store>/configs/current/skills
```

Never copy hunt data back into this repo.

### MCP server

MCP clients can drive the store directly over stdio with `zb mcp` (add `"--root", "<store>"` before `mcp` to pin a store). Every `zb` command is listed as a tool: 87 tools, no server-side write gate; permissions belong in the client's agent configuration (see the [MCP server section](docs/zb.md#mcp-server) for a client config example and read-only deny guidance). Note `gate_check` writes the gate verdict to the program record despite the name.

## Install

Prerequisites: `git`, `curl` and `python3` on PATH. The `zb` binary itself
needs only `git` and `curl` at runtime; `python3` is required by
`install.sh` alone. "FAZuH/agent installed" means the agent setup deployed
on this machine: `$FAZUH_AGENT_HOME` (default `~/.local/share/fazuh-agent`)
contains `config/instructions/global-instruction.md`. `install.sh` checks
only that marker file exists; deploying the agent itself follows
[FAZuH/agent](https://github.com/FAZuH/agent)'s own instructions.

First time, from the repo (creates a release in the store, then sets up the workspace):

```bash
./install.sh <workspace>
```

`install.sh` requires [FAZuH/agent](https://github.com/FAZuH/agent) installed
locally, downloads the prebuilt `zb` binary for your OS/arch from the latest
GitHub release (override with `ZB_BINARY_PATH=<path>`), renders a read-only
release in the store, then runs `zb init <workspace>` from that release. The
first-install workspace directory must be absent or empty: a non-empty
directory without a workspace marker is refused. `zb init` links `zb` into
`~/.local/bin/zb`, so every later command uses `zb` from PATH (add that
directory to PATH if needed, or call `zb` by its full path).

Release binaries are not published yet: until the maintainer uploads
`zb-<os>-<arch>` assets to GitHub releases, the download step fails on a
fresh clone. Interim path: build the binary yourself
(`cargo build --release --manifest-path tools/zb/Cargo.toml`) and run
`ZB_BINARY_PATH=<path-to-zb> ./install.sh <workspace>`.

Later, when the store already knows the workspace:

```bash
./install.sh                # render a new release and switch to it (from the repo checkout)
zb init --rollback          # repoint current at the previous release
zb workspace check          # dangling links, pointer mismatch, release vs HEAD
```

The workspace never links to the repo, so a repo edit is live only after the next `./install.sh`. Agents get no write permission on the store's `configs/`.

## Layout

| Path | Purpose |
|---|---|
| `configs/AGENTS.md` | Installed agent rules: hard rules, agent map, skill map. |
| `configs/agents/` | The eight subagents: scout (discovery, scope, novelty), environment (environment prep), hunter, poc, poc-video, video-review, drafter, critic. Separately, review-desk is a primary agent (`mode: primary`): the user talks to it directly to review findings before submitting. The orchestrator is the main session, not an agent file. |
| `configs/skills/` | zubug-workflow, triage-findings, zubug-hunting, zubug-scope, zubug-data, zubug-environment, submit-report, hackerone-report-format, poc-video-production. |
| `configs/commands/` | Slash commands for the workspace: best-finding, check-scope, invalidate-finding, report-stats. |
| `configs/plugins/` | discord-notify plugin (`discord-notify.ts`), hot-loaded from the workspace `.opencode/plugins/`. |
| `tools/zb/` | Store CLI: a Rust crate (binary `zb`). Build and test with `cargo test --manifest-path tools/zb/Cargo.toml`. |
| `install.sh` | Installer: downloads (or takes `ZB_BINARY_PATH`) the `zb` binary, renders a release into the store, then runs `zb init`. |
| `zb evidence package`/`check` (in `tools/zb/`) | Deterministic stored-entry evidence ZIP + sidecar for one finding. |
| `docs/` | Human docs. |
| `AGENTS.md` | Dev rules for working on this repo (never installed). |

## Docs

- [zb CLI and store](docs/zb.md): layout, records, commands.
- Agent workflow: `configs/skills/zubug-workflow/SKILL.md`.
- Diagrams: `configs/skills/zubug-workflow/references/{pipeline,finding,hunt}.mmd`.
- Draft guidelines: `configs/skills/submit-report/DRAFT_GUIDELINES.md`.
