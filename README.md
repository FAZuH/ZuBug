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

Releases publish `zb-linux-x86_64` for Linux x86_64, but this repository is
private, so the download needs GitHub auth (plain `curl` gets 404). Fetch the
asset with `gh release download <tag> -R FAZuH/ZuBug -p zb-linux-x86_64` and
pass it in:

```bash
ZB_BINARY_PATH=./zb-linux-x86_64 ./install.sh <workspace>
```

Other OS/arch combinations have no release asset yet; build `zb` and pass it
in:

```bash
cargo build --release --manifest-path Cargo.toml
ZB_BINARY_PATH=target/release/zb ./install.sh <workspace>
```

Run `./install.sh` again from the repo checkout to install a new release. `zb init --rollback` restores the previous one; `zb workspace check` reports broken links and pointer mismatches.

## Usage

The main OpenCode session is the orchestrator: it reads the workspace `AGENTS.md` and skills and delegates to the shipped agents.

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
