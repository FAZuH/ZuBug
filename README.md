<div align="center">

<img src="docs/logo/mark/zubug-mark.svg" width="128" alt="ZuBug">

# ZuBug

**Bug-bounty process for OpenCode agents: agents, skills, rules, and the `zb` store CLI.**

</div>

<hr>

<div align="center">
● <a href="#installation">Installation</a> ﻿ ● <a href="#usage">Usage</a> ﻿ ● <a href="#docs">Docs</a> ﻿ ● <a href="#license">License</a>
</div>

## Installation

Requires `git`, `curl`, `python3`, and [FAZuH/agent](https://github.com/FAZuH/agent) installed locally.

```bash
./install.sh <workspace>
```

No release assets are published yet. Build `zb` and pass it in until they are:

```bash
cargo build --release --manifest-path tools/zb/Cargo.toml
ZB_BINARY_PATH=target/release/zb ./install.sh <workspace>
```

Run `./install.sh` again from the repo checkout to install a new release. `zb init --rollback` restores the previous one; `zb workspace check` reports broken links and pointer mismatches.

## Usage

The main OpenCode session runs the orchestrator from [FAZuH/agent](https://github.com/FAZuH/agent). ZuBug ships the agents and rules it routes to.

Open `<workspace>` in OpenCode, then check the install:

```bash
zb workspace check
zb doctor
```

## Docs

- [zb CLI and store](docs/zb.md): layout, records, commands, MCP and HTTP endpoints.
- [Layout](docs/layout.md): repo paths, store and workspace layout, and hunt-data rules.
- [Agent workflow](configs/skills/zubug-workflow/SKILL.md): waves, lanes, claims, review.
- [Workflow diagrams](docs/diagrams/bounty-workflow.mmd): bounty workflow flowchart, scout discovery to submission.
- [Draft guidelines](configs/skills/submit-report/DRAFT_GUIDELINES.md): rules for writing and validating submission text (`FORM.md`).
- [Changelog guide](docs/dev/commit-changelog.md): commit message format and automated changelog generation.

## License

MIT. See [LICENSE](LICENSE).
