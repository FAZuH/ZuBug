# BugBounty workspace

Directory map:

| Path | Purpose |
|---|---|
| `workflow/` | Process docs, program gate records, eligibility and platform rules, state diagrams, program shortlist (`programs/`), state diagrams render (`viz/`). |
| `hunt/` | Active lanes only: `LANES.md`, `paid-lanes/`, `okta-lanes/`. Closed lanes move to `archive/old-lanes/`. |
| `findings/` | Finding packages grouped by status (`01-duplicate`, `02-verified`, `03-provisional`, `04-blocked`). |
| `sources/` | Third-party clones and release binaries. Renamed from `targets/`. |
| `archive/` | Closed lanes (`old-lanes/`), session logs, budgets, research and evidence. |
| `ledger/` | Findings ledger plus scope and plan. |
| `tools/` | Local scripts: finding index and evidence packaging. |
| `.agents/` | Agent templates and skills. |
| `.opencode/` | Agent definitions. |
| `.tmp/` | Local scratch, gitignored. Never under `/tmp`. |

Rule: `hunt/` holds active lanes only. Closed or finished lanes go to `archive/`.
