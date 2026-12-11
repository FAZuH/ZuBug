---
description: Write the Report and Program stats block into a finding's NOTES
---

Write the report summary for a finding, with real numbers only.

Finding: $1 (if empty, ask which one).

Gather:
- Program: vendor and platform from the program record ("<vendor> on <platform>").
- CVSS and severity: the FORM.md front matter; the alternate score from NOTES.md when it gives one (for example, scope unchanged).
- Estimated band: the payout band in NOTES.md, with the program's published table when the store has one. An average only when a table or the program's public page gives it; never compute one from a guess. When the store has neither, write "not recorded locally" — never present a missing local field as the program publishing no band.
- Program stats: first response target, triage target, time to bounty, total paid and submission mix from the program record or policy snapshot; fetch the program's public page when the store lacks them.

Shape:

```markdown
## Report
- Program: <vendor> on <platform>
- CVSS: <version> score <n> (<vector>); <alt> if <condition>
- Severity: <rating>
- Estimated band: <band> <low> to <high>, average <n>. Downside if triaged <rating>: <low> to <high>, average <n>
## Program stats
- First response target: ...
- Triage target: ...
- Time to bounty: ...
- Program stats: $<total> total bounties paid. Submission mix is <n>% <rating> and <n>% <rating>
```

Mark any field the sources do not have as "unknown" - never fill it with a guess. Write the block into NOTES.md under "## Report" (replace an earlier copy), keep the rest of NOTES intact, commit it as "notes: report stats", and print it.
