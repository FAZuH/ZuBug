---
name: hackerone-report-format
description: >-
  HackerOne-specific submission package: how FORM.md front matter and body
  map to the HackerOne fields, steps to reproduce, evidence zip, severity,
  and the private filing checklist. Use for HackerOne reports. Generic draft,
  approval, and compliance process: @submit-report; form-text rules:
  DRAFT_GUIDELINES.md; the separate compliance file is
  `.scratch/COMPLIANCE.md`.
  Triggers: HackerOne report format, HackerOne submission package, HackerOne
  Description/Impact fields, paste-ready HackerOne report, evidence bundle.
---

# HackerOne report format

One finding, one package, two pasted HackerOne fields. `FORM.md` is canonical:
its front matter holds the values for the other fields, and its body sections
map to the Description and Impact fields. Everything else the filer needs is
in the receipt and `.scratch/` and is never pasted.

## Package layout

```
<finding>/
  FORM.md                       front matter (field values) + paste-ready body
  NOTES.md                      human reviewer notes
  POC.mp4 -> .scratch/video/final.mp4
  attachments/                    submission files as relative symlinks (zb finding attach)
  .scratch/
    REPORT.md                   internal engineering record, never submitted
    COMPLIANCE.md               vendor/platform checklist, never pasted
    POC.md, POC-RECEIPT.md       independent verification
    DRAFT.md, DRAFT-RECEIPT.md  local packet
    evidence/                   raw transcripts, outputs, searches
    <slug>-evidence.zip         attachment bundle
    <slug>-evidence.zip.sha256
```

There is no legacy per-field layout and no second form copy. `FORM.md` is the
only form file.

## What goes where

| File | Holds | Does not hold |
|---|---|---|
| `FORM.md` front matter | asset, weakness, CWE, severity, title | anything pasted |
| `FORM.md` Description field | Summary, Description (limits as its last paragraph), Steps to reproduce, Suggested fix | severity section, test matrix, video section, duplicates paragraph, policy-clause tables, anything the filer must decide |
| `FORM.md` Impact field | the Impact section: what the attacker concretely reads, writes, executes, or deletes | restated root cause, restated caveats |
| `NOTES.md` | the `Attack story`, payout band with downside, severity justification, CWE alternatives, closest duplicates and why they differ, counterarguments, reasons for any extra form section, review notes | hashes, receipts, tool output |
| `.scratch/COMPLIANCE.md` | one row per vendor and platform clause | anything pasted |
| `.scratch/REPORT.md` | the full internal record | submission text |

The test for the split: a triager who opens only the Description and Impact must
be able to reproduce and judge the finding. A paragraph that only helps the
filer belongs in `REPORT.md`.

## Form shape

`FORM.md` starts from @submit-report `templates/FORM.min.md`;
`DRAFT_GUIDELINES.md` §7 owns the sections, the Summary roles and what never
goes in the form. HackerOne mapping:

| `FORM.md` | HackerOne field |
|---|---|
| `asset` | Asset dropdown (a selectable scope row) |
| `weakness`, `cwe` | Weakness picker |
| `severity` | Severity calculator (record the CVSS version it shows) |
| `title` | Title (150 characters max) |
| Summary, Description, Steps to reproduce, Suggested fix | Description |
| Impact | Impact |

HackerOne specifics:

- `Affected version` for a package: `<package>@<version> (<dist-tag>)`, plus
  the commit when it matters.
- Steps are action-only: one command block per step, ending in `# expected:`
  and `# actual:` with the literal output. The negative control is its own
  step. Analysis goes in the Description.
- Suggested fix names the function and the check. Optional for the
  program, worth a bonus at most.

## Impact shape

Up to four bullets, each an outcome:

- what the victim loses (execution, data, key, deletion);
- the configuration that makes it real.

No bullet may claim more than the PoC showed. If a chain needs a step that was
not run, that step is a limitation in the Description, not an impact bullet. So is a
ruled-out alternative ("an authenticated session was not attempted").

## Writing rules

`DRAFT_GUIDELINES.md` in @submit-report owns them: introduce every test,
self-contained text, evidence over argument, no private lab details (store
paths included), target/VRT/severity honesty, shape, pre-save checklist.
HackerOne-specific additions:

- No hostnames, real usernames, private lab paths, or internal session IDs in
  the pasted fields. Use `<path>`, `$HOME`, `127.0.0.1`, and role names
  (`victim`, `worker-2`).
- Every quoted output must come from a run you can repeat. Paraphrased output is
  a defect.
- State the version you tested and the version the program calls stable. Canary
  or RC results need the supersession rule checked first.
- One root cause per report. Two sinks of the same defect are one report.

## Severity

- The `severity` front-matter key holds the value; the metric
  justification goes to `NOTES.md`. No severity section in the body.
- One vector, one score, both formats when they differ: give CVSS 4.0 (the version
  HackerOne's form currently shows; record which you used) and the 3.1 equivalent.
- Justify every non-obvious metric in one line each, and never round up. An
  overstated vector invites a downgrade that costs more than the inflation
  gained.
- Pick the CWE by mechanism, not effect. Link following is CWE-59 even when the
  outcome is a write outside the tree (CWE-22): the fix follows the mechanism.

## Evidence bundle

- Evidence ZIP at `.scratch/<slug>-evidence.zip` plus
  `<slug>-evidence.zip.sha256`, built from `.scratch/evidence/` by
  `zb evidence package <finding>` (stored entries only, deterministic).
  `zb evidence check <finding>` verifies the sidecar hash, `SHA256SUMS`
  against the evidence directory, and rebuilt zip bytes — it does not read
  `REPORT.md`. Legacy deflate bundles fail check; remedy: repackage.
- One outer zip containing the PoC zip(s) plus an index that states what each
  archive proves and the exact commands. (Manual step: `zb` builds and
  verifies only the evidence zip, not the outer bundle.)
- `sha256sum` every entry; record the outer zip's size and hash in
  `REPORT.md`. (Manual record; `zb evidence check` verifies the sidecar,
  not `REPORT.md` text — copy the sidecar hash/size into `REPORT.md`.)
- Zip the PoC, never `node_modules` or the browser binary.
- Build and verify the evidence zip with `zb evidence package <finding>`
  and `zb evidence check <finding>`.
- Verify the bundle after any edit. A stale hash in the report is worse than no
  hash.

## Platform mechanics

- **Severity calculator.** Use the CVSS version the form shows and record it.
  Get the number from `zb cvss score --vector <vector>` (submit-report
  DRAFT_GUIDELINES section 6); do not hand-round a score.
  Editing severity after the fact opens a reason field: state the vector, then
  one line per metric. The audit entry is visible to triage.
- **Weakness picker.** It searches CWE and CAPEC and splits common CWEs into
  sub-buckets (DOM / Generic / Reflected / Stored for CWE-79 are examples). Pick
  by mechanism, one best match; a serializer or encoding defect usually maps to
  Generic.
- **Title.** Capped at 150 characters, with no version in it: the version
  belongs in the Summary affected-version line and the Description. Trim the
  title, never the substance.
- **Attachments.** A processed attachment survives a page reload server-side;
  the text fields do not. Keep the pasted text somewhere safe.
- **Signal banner.** If your account/program shows a Signal floor, the report
  page shows a banner when the account is below it. Submitting below it
  consumes a trial report. An uncalculated Signal does not meet even a `-1.0`
  floor.
- **Payment.** A team-level `offers_bounties` flag is unreliable; read the
  scope rows (HackerOne API: `eligible_for_bounty`).

### Scope source

Eligibility rule: @zubug-scope. HackerOne mechanics only:

- `structured_scopes` (saved as `scope[]` in `program.json`) is the scope
  source; do not use the policy page's CSV export, which can be incomplete
  or stale.
- The live `policy_scopes` page is the submission-day source for the
  @zubug-scope live recheck.
- The submission asset dropdown shows only selectable rows, so absence from
  the dropdown is itself evidence of ineligibility.
- **Archived assets.** An archived repo can still be an eligible scope row. A
  finding there is in scope, but expect it to be closed as unmaintained.

### Bugcrowd

Bugcrowd's scope table renders client-side. A server-side fetch of the brief
page returns the shell, not the targets, so enumerate scope from an
authenticated browser session. There is no published account-level Signal gate;
each engagement's policy gates submission.

## Pre-submit gates

1. Duplicate search, signed in: H1 reports for the asset, GitHub advisories,
   issues, PRs, NVD, OSV. Record what you searched, not only what you found,
   in `.scratch/REPORT.md`; never in `FORM.md`.
2. Current release check: `npm view <pkg> version` (or the release page), plus
   the `main` file you are citing. Say which commit you checked and when.
3. Patch check: if a fix exists on `main` but not in the release, the finding is
   likely ineligible; confirm the tag.
4. Compliance: write or verify the separate `.scratch/COMPLIANCE.md` from
   @submit-report; one row per vendor/platform clause. This file does not
   duplicate that table.
5. Scope and bounty status re-read live, not from memory (see Platform
   mechanics).

## Anti-patterns

| Pattern | Why it fails |
|---|---|
| Policy essay inside the Description | Triagers read the claim, not the defence; it reads as one. |
| "Impact: RCE" with no execution transcript | Unverified claim, the report lands in Needs More Info. |
| Payload variants of one root cause filed separately | Duplicate by root cause; the second is closed with no payout. |
| Steps with prose narration between commands | Cannot be pasted into a shell; reviewers skip them. |
| Screenshot-only evidence for a CLI finding | Not reproducible, not accepted as a PoC artifact. |
| A hash that no longer matches the zip | Kills trust in the whole package. |
