<div align="center">

# ZuBug

**Bug bounty workflow for OpenCode agents: process docs, program policies, agent definitions, skills, and templates.**

</div>

<hr>

<div align="center">
● <a href="#usage">Usage</a> ﻿ ● <a href="#layout">Layout</a> ﻿ ● <a href="#docs">Docs</a>
</div>

## Usage

This repo is the workflow half of a bug-bounty setup. Hunt data stays in the hunt workspace.

- Agents read `AGENTS.md`, `workflow/`, `.agents/`, and `.opencode/agents/` from here.
- Deploy this workflow into a hunt workspace. Never copy hunt data back into this repo.
- Never submit or contact a vendor. The user performs the final Submit click.
- Never write to `/tmp`. Use `.scratch/`.

## Layout

| Path | Purpose |
|---|---|
| `workflow/` | Process docs, eligibility and platform rules, program policies, gate records, state diagrams. |
| `.agents/` | Agent templates and skills. |
| `.opencode/` | Agent definitions: hunter, poc, poc-video, video-review, drafter, critic. |
| `docs/` | Workflow diagrams. |
| `tools/` | Finding index and evidence packaging. |
| `.scratch/` | Local scratch, gitignored. |

## Docs

- [Workflow and state](workflow/WORKFLOW.md): finding, lane, and program states.
- [Eligibility](workflow/ELIGIBILITY.md): program and asset gates.
- [Platforms](workflow/PLATFORMS.md): submission platforms and their rules.
- [Evidence checklist](workflow/EVIDENCE-CHECKLIST.md): what a package needs before submission.
- [Compliance](workflow/COMPLIANCE.md): vendor and platform compliance notes.
- [Report template](workflow/REPORT-TEMPLATE.md): report structure.
