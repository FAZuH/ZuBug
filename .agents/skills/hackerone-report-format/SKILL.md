---
name: hackerone-report-format
description: >-
  HackerOne-specific submission package: Description and Impact fields, steps to
  reproduce, evidence zip, severity, and the private filing checklist. Use for
  HackerOne reports. Generic draft, approval, and compliance process:
  @submit-report; the separate compliance file is `COMPLIANCE.md`.
  Triggers: HackerOne report format, HackerOne submission package, HackerOne
  Description/Impact fields, paste-ready HackerOne report, evidence bundle.
---

# HackerOne report format

One finding, one package, two pasted HackerOne fields. Everything a triager
needs is in `1_DESCRIPTION.md` and `2_IMPACT.md`; everything the filer needs is
in `README.md` and never pasted.

## Package layout

```
findings/<bucket>/<nn>-<slug>/
  REPORT.md                     internal engineering record, never submitted
  REPRO.md                      PoC runbook for the maintainer of this repo
  COMPLIANCE.md                 separate vendor/platform checklist; not pasted
  evidence/                     raw transcripts, outputs, searches
  submission-evidence/          files that go into the attachment
  <target>-submission-evidence-<date>.zip
  submission/
    1_DESCRIPTION.md            paste into Description
    2_IMPACT.md                 paste into Impact
    README.md                   fields, duplicates, hashes; not pasted
```

Use this for new HackerOne submissions. If an HackerOne package still has
`FORM.md`, do not create a second copy; split it when the report is actively
filed. Two copies drift.

## What goes where

| File | Holds | Does not hold |
|---|---|---|
| `1_DESCRIPTION.md` | tested line, Summary, PoC contents, Steps to reproduce, Scope/limits/duplicates, Remediation | policy-clause tables, screenshots of the form, anything the filer must decide |
| `2_IMPACT.md` | what the attacker concretely reads, writes, executes, or deletes | restated root cause, restated caveats |
| `submission/README.md` | title, weakness, severity, asset, affected version, Step 5 values, before-pasting steps, scope checks, duplicate search, hashes | the compliance table (separate `COMPLIANCE.md`); anything pasted into the report |

The test for the split: a triager who opens only the Description and Impact must
be able to reproduce and judge the finding. A paragraph that only helps the
filer belongs in the README.

## Description shape

1. **Tested line.** `<date> on <package>@<version> (npm latest|tag), <runtime>,
   <platform>`.
2. **Summary.** Mechanism in the first two sentences, then impact, then the
   delivery path or precondition, then affected code with line ranges and a
   GitHub permalink.
3. **PoC contents.** Table of fixture files and roles, plus the few lines of code
   that matter. State that secrets are synthetic and how they were generated.
4. **Steps to reproduce.** Numbered, one command block per step, each followed by
   `Printed:` and the literal output. Include the negative control as its own
   step. Steps are action-only; analysis goes in Scope/limits.
5. **Scope, limits, duplicates.** One paragraph on why the defect is the
   target's, one on what is not affected, one listing the closest public
   reports and why each is different.
6. **Remediation.** Three or four numbered fixes, each naming the function and
   the check. Optional for the program, worth a bonus at most.

## Impact shape

Three to four bullets, each an outcome:

- what the victim loses (execution, data, key, deletion);
- the configuration that makes it real;
- one sentence on the ruled-out alternative (for example, "an authenticated
  session was not attempted because the host runs no sshd").

No bullet may claim more than the PoC showed. If a chain needs a step that was
not run, that step is a limitation in the Description, not an impact bullet.

## Writing rules

- Plain declarative prose. No em dashes, no marketing adjectives, no "it is
  important to note".
- No hostnames, real usernames, private lab paths, or internal session IDs in
  the pasted files. Use `/tmp/...`, `$HOME`, `127.0.0.1`, and role names
  (`victim`, `worker-2`).
- Synthetic secrets only: generate a throwaway key or token for the PoC and say
  so. Never paste a credential that can authenticate anywhere.
- Every quoted output must come from a run you can repeat. Paraphrased output is
  a defect.
- State the version you tested and the version the program calls stable. Canary
  or RC results need the supersession rule checked first.
- One root cause per report. Two sinks of the same defect are one report.

## Severity

- One vector, one score, both formats when they differ: give CVSS 4.0 (what most
  programs now score) and the 3.1 equivalent.
- Justify every non-obvious metric in one line each, and never round up. An
  overstated vector invites a downgrade that costs more than the inflation
  gained.
- Pick the CWE by mechanism, not effect. Link following is CWE-59 even when the
  outcome is a write outside the tree (CWE-22): the fix follows the mechanism.

## Evidence bundle

- One outer zip containing the PoC zip(s) plus an index that states what each
  archive proves and the exact commands.
- `sha256sum` every entry; record the outer zip's size and hash in the README and
  in the ledger.
- Zip the PoC, never the `node_modules` or the browser binary.
- Verify the bundle after any edit. A stale hash in the report is worse than no
  hash.

## Pre-submit gates

1. Duplicate search, signed in: H1 reports for the asset, GitHub advisories,
   issues, PRs, NVD, OSV. Record what you searched, not only what you found.
2. Current release check: `npm view <pkg> version` (or the release page), plus
   the `main` file you are citing. Say which commit you checked and when.
3. Patch check: if a fix exists on `main` but not in the release, the finding is
   likely ineligible; confirm the tag.
4. Compliance: write or verify the separate `COMPLIANCE.md` from @submit-report;
   one row per vendor/platform clause. This file does not duplicate that table.
5. Scope and bounty status re-read live, not from memory. Team-level
   `offers_bounties` is stale on several programs.

## Anti-patterns

| Pattern | Why it fails |
|---|---|
| Policy essay inside the Description | Triagers read the claim, not the defence; it reads as one. |
| "Impact: RCE" with no execution transcript | Unverified claim, the report lands in Needs More Info. |
| Payload variants of one root cause filed separately | Duplicate by root cause; the second is closed with no payout. |
| Steps with prose narration between commands | Cannot be pasted into a shell; reviewers skip them. |
| Screenshot-only evidence for a CLI finding | Not reproducible, not accepted as a PoC artifact. |
| A hash that no longer matches the zip | Kills trust in the whole package. |
