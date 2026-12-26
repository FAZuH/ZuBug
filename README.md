<div align="center">

<img src="docs/logo/mark/zubug-mark.svg" width="128" alt="ZuBug">

# ZuBug

**Bug-bounty workflow for OpenCode.**

</div>

<hr>

<div align="center">
● <a href="#installation">Installation</a> ﻿ ● <a href="#usage">Usage</a> ﻿ ● <a href="#docs">Docs</a> ﻿ ● <a href="#license">License</a>
</div>

## Installation

Requires [OpenCode](https://opencode.ai), `git`, `curl`, and `python3`.

```bash
./install.sh <workspace>
```

Releases publish `zb-linux-x86_64` for Linux x86_64 and it downloads without
auth; `install.sh` fetches it automatically. Other OS/arch combinations (or a
missing asset) need a local binary via `ZB_BINARY_PATH`; build `zb` and pass it
in:

```bash
cargo build --release --manifest-path Cargo.toml
ZB_BINARY_PATH=target/release/zb ./install.sh <workspace>
```

Run `./install.sh` again from the repo checkout to install a new release. `zb init --rollback` restores the previous one; `zb workspace check` reports broken links and pointer mismatches.

## Usage

For hunting in OpenCode by hand, pick the `foreman` agent: it reads the workspace `AGENTS.md` and skills and delegates to the shipped agents.

Open `<workspace>` in OpenCode, then check the install:

```bash
zb workspace check
zb doctor
```

## Docs

- [zb CLI and store](docs/zb.md): layout, records, commands, MCP and HTTP endpoints.
- [Layout](docs/layout.md): repo paths, store and workspace layout, and hunt-data rules.
- [Agent workflow](configs/skills/zubug-workflow/SKILL.md): waves, tasks, claims, review.
- [Workflow diagrams](docs/diagrams/bounty-workflow.mmd): bounty workflow flowchart, scout discovery to submission.
- [Campaign diagrams](docs/diagrams/campaign-components.mmd): planned design (#381): [components](docs/diagrams/campaign-components.mmd), [sequence](docs/diagrams/campaign-sequence.mmd), [structure](docs/diagrams/campaign-structure.mmd), [fleet status](docs/diagrams/campaign-fleet-status.mmd), [permissions](docs/diagrams/campaign-permissions.mmd), [build order](docs/diagrams/campaign-build-order.mmd).
- [Memory diagram](docs/diagrams/memory.mmd): planned design (#382): program memory added to each model call by the plugin, stored in optmem.
- [Draft guidelines](configs/skills/submit-report/DRAFT_GUIDELINES.md): rules for writing and validating submission text (`FORM.md`).
- [Changelog guide](docs/dev/commit-changelog.md): commit message format and automated changelog generation.

## License

MIT. See [LICENSE](LICENSE).
