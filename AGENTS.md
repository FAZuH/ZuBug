# Working on ZuBug

This repo is the process only: rules, agent definitions, skills, templates and
the `zb` CLI. It is not the data store and it is not installed.
`docs/` is for humans; `configs/` is for agents.

## Rules

- Never add platform, program, vendor, hunt or finding data to this repo, and
  never a real name, handle, host, report ID or payout. Data lives in the store
  (`$ZUBUG_DATA`) and is written through `zb`.
- `configs/` is exactly what ships. An edit reaches running agents only when
  the user runs `./install.sh` (which then runs `zb init`). Never install, link or
  copy into the store or
  workspace yourself.
- Diagrams are Mermaid source (`.mmd`) for agents. `configs/` is
  Mermaid-only, and no PNG, SVG or other images belong anywhere else.
  Rendered PNGs under `docs/` generated from their `.mmd` sources are
  exempt (`docs/` is human-facing; `configs/` stays Mermaid-only).
- Keep `docs/diagrams/*.mmd` current when what they show changes, and
  re-render their PNGs with `./dev.sh docs` after any edit.
- `configs/` ships as-is: skills in `configs/skills/` link to
  `<ws>/.agents/skills/`, slash commands in `configs/commands/` to
  `<ws>/.opencode/commands/`.
- Never write to `/tmp`. Scratch under `.scratch/<topic>/`.
- Placeholders in `configs/` text files are rendered at install time:
  `{{ZUBUG_DATA}}`, `{{ZUBUG_CACHE}}`, `{{ZUBUG_WORKSPACE}}`. Keep them
  literal.
- Web UI text must earn its place: add a heading, description or hint only
  when the screen cannot be used without it, and give that reason in the PR.
  Default to none.

## Process

- Issue titles are plain descriptions: no conventional-commit type or
  scope prefix. Type and area live in GitHub labels (`enhancement`, `bug`,
  `plugin`, ...); commits keep conventional commits.
- Spec first: write the spec in `.scratch/<topic>/spec.md` and get approval
  before editing `configs/`. Obvious corrections (direct contradictions of a
  stated user rule, mechanical fixes) are edited directly; non-obvious
  choices are asked, not guessed.

## Checks

Run the full CI check suite locally with the same slices as
`.github/workflows/ci.yml`:

```bash
./dev.sh ci
```

Individual slices: `./dev.sh ci-version-guard`, `./dev.sh ci-cargo-test`,
`./dev.sh ci-tear-model`, `./dev.sh ci-web`, `./dev.sh ci-docker-smoke`.

The equivalent commands the slices run:

```bash
python3 scripts/version.py --self-test
python3 scripts/version.py check
CARGO_TARGET_DIR=$PWD/target cargo test --workspace --locked --manifest-path Cargo.toml
cargo metadata --locked --manifest-path crates/cli/tear-model/Cargo.toml --format-version 1 >/dev/null
CARGO_TARGET_DIR=$PWD/target tear test crates/cli/tear-model/Cargo.toml
```
