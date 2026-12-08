# Finding report template

Every field below is required by AGENTS.md. A field without evidence is a gap,
not a placeholder: say "not verified" and why.

## Title

One line, the defect and the boundary it crosses.

## Program and asset

- Program, platform, public URL.
- Exact in-scope asset row, quoted.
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
- Prior-findings ledger check and result.

## Remediation

The minimal correct fix, and a regression test that fails before and passes after.

## Payout expectation

Range with the program page cited.

## Evidence package

- ZIP path, SHA-256, byte size.
- Manifest of payloads inside.

## Private report draft

Ready to paste. Plain text, no markdown inside the platform fields.

## Submission status

`Nothing submitted; no report IDs.` or the exact state.
