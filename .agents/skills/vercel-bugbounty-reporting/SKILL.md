---
name: vercel-bugbounty-reporting
description: >-
  File a report on the HackerOne Vercel program: form fields, affected URL
  permalink, affected version, CVSS 4.0 severity and the edit-reason field,
  evidence zip, compliance checklist, and duplicate search. Triggers: submit to
  vercel, fill the vercel report form, affected URL field, CVSS 4.0 for Vercel,
  report moved to Needs More Info. Program facts: @vercel-bugbounty.
---

# Vercel report filing

Use @submit-report for the draft/filing process and the separate compliance
checklist. This file is the Vercel form itself; package the finding with
`submission/1_DESCRIPTION.md` and `submission/2_IMPACT.md`.

## Form order

| # | Field | Value |
|---|---|---|
| 1 | Title | `<product> <what breaks>, letting <attacker input> <impact>`; no "critical", no product marketing |
| 2 | Weakness | CWE by mechanism; the picker splits common CWEs into sub-buckets (see below) |
| 3 | Severity | tick "Submit report with severity", then fill the CVSS 4.0 calculator |
| 4 | Asset | the exact structured scope, for example `https://github.com/sveltejs/svelte` |
| 5 | Affected URL | GitHub permalink to file and line (open source) or reproduction URL (platform) |
| 6 | Affected Version(s) | published version string, for example `svelte@5.57.3` |
| 7 | Description | `submission/1_DESCRIPTION.md` |
| 8 | Impact | `submission/2_IMPACT.md` |
| 9 | Attachment | the evidence zip |

Field 5 takes a permalink, not a live URL: `.../blob/<commit>/<path>#L<a>-L<b>`.
Field 6 takes only the version, not the commit and not the hash. Put the commit,
the tarball hash, and the `main` comparison in the Description.

## Page mechanics

Observed on the live form, 2026-11-03.

- **Asset** is a searchable list; rows read `URL / Critical / Eligible for
  bounty`. A selection shows `Currently selected` plus the URL and a Deselect
  control.
- **Weakness** searches CWE and CAPEC and splits common CWEs into sub-buckets.
  CWE-79 is four rows: DOM, Generic, Reflected, Stored. A serializer or
  encoding defect maps to Generic. The help text allows one best match, or a
  separate report per distinct weakness.
- **Title** cap is 150 characters. Trim the title, never the substance.
- **Description and Impact** are markdown editors with a preview. The
  Description opens prefilled with the HackerOne template, so replace it rather
  than appending to it.
- **Attachment** accepts multiple files up to 250 MB each, one row per file. A
  processed attachment survives a page reload server-side; the text fields do
  not.
- **Signal gate**: the page shows a banner when the account is below the
  program floor (Vercel requires Signal 1.0). Submitting below it consumes a
  trial report. Read the banner before pasting.

## Severity

Vercel scores CVSS 4.0 with adjustments: asset tier, real-world exploitability in
a default deployment, customer impact, attack complexity, default versus
non-default configuration, and a reduction for beta or preview features.

- CVSS 4.0 is the only calculator on the form; there is no 3.1 selector and no
  low/medium/high dropdown.
- Tick "Submit report with severity" first, then fill the 11 metric groups. A
  report filed with the box cleared carries no severity at all, which was the
  Skills report's omission and needed an edit with a reason.
- Add the 3.1 vector only as a footnote in the Description; the form scores 4.0.
- Editing severity later opens a "reason" field. State the vector, then one line
  per metric. Keep it factual: an audit entry is visible to triage.

Realistic metric traps for OSS: `AT:P` when the attacker must control the
repository or the props the app spreads; `UI:A` only when a victim action beyond
running the documented command is required; `S:U` unless the impact crosses into
another security authority.

## Evidence zip

The form wants a zip with working PoC code for open source findings, and
screenshots or video only as support. A missing artifact moves the report to
Needs More Info automatically.

- Outer zip: PoC archive(s), plus an index that states what each archive proves
  and the commands to run.
- No `node_modules`, no browser binary, no build output.
- Record the outer zip's size and SHA-256 in the packaging README and paste both
  into the report when they help.
- The alias on the account must be visible in the PoC account context.

## Clause table

Produce one row per clause a triager could reach for, each with why it does not
apply. The clause list is the exclusion section in @vercel-bugbounty; the two
that decide most OSS reports:

- **"untrusted user content without sanitization ... not explicitly sanitized by
  the framework"** — name the sanitizer the framework does run on that path, and
  show the defect is elsewhere.
- **"vulnerable application code"** — show the code is the framework's own
  package, and that the repro uses the published release.

Two more that kill otherwise good reports: "attacks with pre-privileged
attackers" and "issues that can only be exploited when the underlying platform
is compromised". Answer both before filing, not after a downgrade.

## Duplicate search

1. HackerOne, signed in: asset name plus the defect noun (`symlink`, `attribute
   casing`, `webhook signature`). Private reports are invisible otherwise.
2. GitHub advisories for the repo, then issues and PRs by defect noun.
3. NVD and OSV by package keyword.
4. The `main` branch of the cited file: an unfixed `main` is the eligibility
   claim; a fixed one means the report is likely out of scope.

Record the queries and the result in `submission/README.md`, not just "searched".

## After filing

- Record the report ID and URL in `ledger/LEDGER.md` and the finding's
  `README.md`.
- Keep the PoC fixture private. If it lives in a public or shared repo, delete
  it once triage has the archive.
- No public issue, PR, advisory, or maintainer contact while the report is open.
- If the report is closed as a duplicate, record the duplicate ID and the exact
  wording of the reason. Do not refile the same root cause.

## Worked packages

- `findings/01-duplicate/04-vercel-skills-symlink-escape/submission/` — High, symlink escape,
  filed and closed as duplicate #4161614.
- `findings/01-duplicate/05-svelte-ssr-attribute-case-duplicate/submission/` — Medium,
  serializer precedence, ready to file.

Both use the same Description/Impact/README split. Copy the shape, not the
content.
