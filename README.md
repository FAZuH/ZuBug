<div align="center">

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

- **Repo** (`<repo>`): this git repository, wherever it is cloned (`zb` locates the repo as the parent of `tools/` or via `--repo`). Process only: rules, agents, skills, templates, and the `zb` CLI.
- **`configs/`**: the only thing `zb install` ships. Agent rules, agent definitions, and skills.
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
├── programs/<platform>/<handle>/
├── hunts/<date>-<slug>/
├── findings/<platform>/<handle>/<slug>/
├── ledger.jsonl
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

## Install

First time, from the repo (creates a release in the store and the workspace):

```bash
uv run tools/zb.py install <workspace>
```

The first-install workspace directory must be absent or empty: a non-empty
directory without a workspace marker is refused. The command links `zb` into
`~/.local/bin/zb`, so every later command uses `zb` from PATH (add that
directory to PATH if needed, or call `zb` by its full path).

Later, when the store already knows the workspace:

```bash
zb install                  # render a new release and switch to it
zb install --rollback       # repoint current at the previous release
zb workspace check          # dangling links, pointer mismatch, release vs HEAD
```

The workspace never links to the repo, so a repo edit is live only after the next `zb install`. Agents get no write permission on the store's `configs/`.

## Layout

| Path | Purpose |
|---|---|
| `configs/AGENTS.md` | Installed agent rules: hard rules, agent map, skill map. |
| `configs/agents/` | The eight subagents: scout (discovery, scope, novelty), environment (environment prep), hunter, poc, poc-video, video-review, drafter, critic. Separately, review-desk is a primary agent (`mode: primary`): the user talks to it directly to review findings before submitting. The orchestrator is the main session, not an agent file. |
| `configs/skills/` | zubug-workflow, zubug-hunting, zubug-scope, zubug-data, zubug-environment, submit-report, hackerone-report-format, poc-video-production, finding-sync. |
| `configs/commands/` | Slash commands for the workspace: best-finding, check-scope, invalidate-finding, report-stats. |
| `configs/plugins/` | discord-notify plugin (`discord-notify.ts`), hot-loaded from the workspace `.opencode/plugins/`. |
| `tools/zb.py` | Store CLI, standard library only, run with `uv run` or `python3` (>=3.11). |
| `tools/package_evidence.sh` | Deterministic evidence ZIP for one finding. |
| `docs/` | Human docs. |
| `AGENTS.md` | Dev rules for working on this repo (never installed). |

## Docs

- [zb CLI and store](docs/zb.md): layout, records, commands.
- Agent workflow: `configs/skills/zubug-workflow/SKILL.md`.
- Diagrams: `configs/skills/zubug-workflow/references/{pipeline,finding,hunt}.mmd`.
- Draft guidelines: `configs/skills/submit-report/DRAFT_GUIDELINES.md`.
