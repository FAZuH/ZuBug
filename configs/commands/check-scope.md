---
description: Check a finding's asset against its program's scope and exclusions
subagent: true
---

Double-check that a finding is in scope for its program.

Finding: $1 (if empty, ask which one).

Read FORM.md front matter (target, asset) and compare it with the program's scope record: the row that covers the asset (@zubug-scope), its type and bounty flag, the row instruction, and the program's ineligible-issues list. Never guess a row: quote it.

Verdict for the asset and for the target: in scope / out of scope / ambiguous, with the exact row or clause, and one line on the strongest exclusion argument and the best answer to it.
