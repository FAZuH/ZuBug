# Finding report: <finding>

Template for the finding's `.scratch/REPORT.md`, the internal engineering record.
It is never pasted. `FORM.md` is the submission text; `NOTES.md` is for the human
reviewer, and the payout band and severity discussion live there.

Every field below is required. A field without evidence is a gap, not a
placeholder: say "not verified" and why.

## Title

One line, the defect and the boundary it crosses.

## Fingerprint

`TARGET | COMPONENT | ENTRY POINT | SINK | ROOT CAUSE | CWE | IMPACT | PREREQUISITES`

Closest prior match: <ledger row or "none">.

## Program and asset

- Program, platform, public URL.
- Tested-asset scope row per @zubug-scope, quoted.
- Rule that authorizes local or self-hosted testing, quoted.
- Payout band for this severity, quoted.

## Affected version

- Release tag, commit, image digest or package hash.
- Whether latest release and main branch are affected.

## Root cause

- File:line for the sink and for the missing or wrong check.
- Data flow from entry point to sink.
- Trust boundary that fails.

## Reproduction

Numbered commands a second person can run on a fresh instance.
Synthetic data only.

## Actual vs expected

Observed response or state, expected response or state.

## Negative controls

Each control, with its observed result, and which innocent explanation it removes.

## Impact and limitations

- Demonstrated impact, not the theoretical maximum.
- What was not tested and why.
- Confirmed facts versus assumptions.

## Classification

- CWE, and a conservative CVSS vector with the score rationale.

## Duplicate search

- Issues, PRs, advisories, CVE, changelog, branch fixes.
- Closest public duplicate and why this is distinct.
- Prior-findings check (`zb ledger search` and `rg` over the store) and result.

## Remediation

The minimal correct fix, and a regression test that fails before and passes after.

## Evidence package

- ZIP path, SHA-256, byte size.
- Manifest of payloads inside.

## Submission status

`NOT SUBMITTED` or the exact state.
