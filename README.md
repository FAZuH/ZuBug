# ZuBug

Bug bounty workflow: process docs, program policies, agent definitions, skills,
templates, and tools. Hunt data (lanes, findings, ledger, targets, evidence)
stays in the hunt workspace.

Directory map:

| Path | Purpose |
|---|---|
| `workflow/` | Process docs, program gate records, eligibility and platform rules, state diagrams, program policies (`programs/policies-4/`), state diagram renders (`viz/`). |
| `.agents/` | Agent templates and skills. |
| `.opencode/` | Agent definitions. |
| `docs/` | Architecture and workflow diagrams. |
| `tools/` | Local scripts: finding index and evidence packaging. |
| `.scratch/` | Local scratch, gitignored. Never `/tmp`. |

Rules:

- The workflow is separate from hunt data. Do not copy lanes, findings,
  ledger entries, or target sources into this repo.
- Never submit, never contact a vendor. The user performs the final Submit
  click.
- Never write to `/tmp`.
