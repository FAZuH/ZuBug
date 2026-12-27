# Layout

| Path | Purpose |
|---|---|
| `configs/AGENTS.md` | Installed agent rules: hard rules, agent map, skill map. |
| `configs/agents/` | The ten subagents: scout (discovery, scope, novelty), environment (environment prep), hunter, poc, poc-video, video-review, drafter, critic, research-synthesis (read-only research for invalidating a finding's axes) and memory (writes one program's memory summaries, started by the plugin). Separately, `foreman`, `review-desk`, `review-assistant` and `coordinator` are primary agents (`mode: primary`): foreman is the main hunting session (routes hunts, approves gates, verifies receipts, records stage state), the user talks to review-desk directly to review findings before submitting, review-assistant answers the review page's `review-ask` questions about one finding from the saved store copy (read-only), and coordinator runs scout for a campaign's requested programs then creates hunts and labelled board tasks without hunting. |
| `configs/skills/` | zubug-workflow, triage-findings, zubug-hunting, zubug-scope, zubug-data, zubug-environment, submit-report, hackerone-report-format, poc-video-production. |
| `configs/commands/` | Slash commands for the workspace: best-finding, check-scope, invalidate-finding, report-stats. |
| `configs/plugins/` | discord-notify (`discord-notify.ts`) and the zubug OpenCode plugin (`zubug/`), hot-loaded from the workspace `.opencode/plugins/`. |
| `configs/systemd/` | Templates for `zb-gc.service`/`zb-gc.timer` and the `zubug-campaign-location.py` helper that `install.sh` (default boot service) uses to load a workspace into `opencode serve --service`. |
| `crates/cli/` | Store CLI: a Rust crate (binary `zb`) in the root workspace. Build and test with `cargo test --workspace --manifest-path Cargo.toml`. |
| `install.sh` | Installer: downloads (or takes `ZB_BINARY_PATH`) the `zb` binary, renders a release into the store, then runs `zb init`. |
| `package_evidence`/`check_finding` (in `crates/cli/`) | Deterministic stored-entry evidence ZIP + sidecar for one finding. |
| `docs/` | Human docs. |
| `AGENTS.md` | Dev rules for working on this repo (never installed). |

```text
ZuBug/                    repo: process only
├── configs/              what ships
│   ├── AGENTS.md         -> <ws>/AGENTS.md
│   ├── agents/*.md       -> <ws>/.opencode/agents/
│   ├── commands/*.md     -> <ws>/.opencode/commands/
│   ├── plugins/*.ts      -> <ws>/.opencode/plugins/
│   └── skills/<name>/    -> <ws>/.agents/skills/
├── crates/cli/           zb CLI, tests, evidence packaging
└── docs/                 human docs

$ZUBUG_DATA/              store: hunt data
├── store.db              SQLite (WAL): records, events, ledger
├── programs/<platform>/<handle>/   policy.md and notes (records in store.db)
├── hunts/<date>-<slug>/            hunt artifacts (record in store.db)
├── findings/<platform>/<handle>/<slug>/   reports, FORM.md, NOTES.md, evidence, git
├── configs/              installed releases, current -> release
└── .locks/               record write locks, empty when nothing writes

$ZUBUG_CACHE/work/        server workspace: working copies of record files (`zb file`)
├── findings/ hunts/ programs/      laid out like the store
│   └── .../.zb-manifest.json       in each record copy: server URL and hashes
├── .conflicts/                     server copies set aside by a conflict
└── .locks/                         one command at a time per record

<workspace>                 workspace: where agents run
├── .zubug                pointer to the store
├── AGENTS.md             -> <store>/configs/current/AGENTS.md
├── .opencode/agents      -> <store>/configs/current/agents
├── .opencode/commands    -> <store>/configs/current/commands
├── .opencode/plugins     -> <store>/configs/current/plugins
└── .agents/skills        -> <store>/configs/current/skills
```

- Store root (`--root` > `$ZUBUG_DATA` > nearest `.zubug` marker > `$XDG_DATA_HOME/zubug` > `~/.local/share/zubug`). Only `zb` writes it.
- A repo edit takes effect after the next `./install.sh`.

Never copy hunt data back into this repo.
