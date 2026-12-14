---
name: zubug-scope
description: >-
  The single scope-eligibility rule for a ZuBug hunt: the tested asset must
  match a bounty scope row, exact first, then a wildcard row, then the
  org-level row, with no fuzzy matches. Use whenever deciding whether an
  asset may be tested or reported. Triggers: is it in scope, scope row,
  tested asset, bounty eligibility, live recheck.
---

# ZuBug scope

This skill is the only statement of the scope rule. Other skills and agents
reference it with a one-line duty of their own; the rule itself is stated
only here. The platform skill defines where the live scope list comes from
for that platform.

## The rule

- The tested asset is matched against scope rows in this order: the exact
  asset string, then a wildcard row (`*` glob, e.g. `*.example.com`), then
  the org-level row (`*` or an empty asset). The first matching row decides;
  matching is case-insensitive, and nothing else is a match.
- The matched row must have `bounty: true`. A row with `bounty: false`, or
  no matching row at all, means BLOCKED: not a candidate, not reportable.
- There is no implicit inheritance: a listed parent (`example.com`) never
  covers an unlisted child (`sub.example.com`) on its own. Only an explicit
  wildcard row or the org-level row covers it, and the exact row wins first.
- Absence from the structured or live scope list means BLOCKED: not a
  candidate, not reportable.
- The matched row can exclude the tested asset, in `gate_check`
  only: an `excluded_assets` entry on the matched row matching it,
  or `exclude_archived: true` on the matched row (typically the
  org/wildcard row) when the tested asset's own exact row is
  `archived: true`. The exact archived row supplies the archived
  fact only — alone it never blocks. Exclusion BLOCKs with the
  reason recorded on the event, with no fall-through to another
  row. Translate a row instruction that excludes assets into these
  fields with `program_set` (`scope=[...]`) instead of relying on
  reading the instruction at gate time.

## Live source wins

- The live scope list wins over any saved snapshot.
- A stale snapshot (too old, or its recorded hash mismatching the snapshot
  hash in its frontmatter) is BLOCKED by `gate_check` and forces a live
  recheck. It does not merely warn. Two hash checks apply: the recorded hash
  must match the snapshot's frontmatter hash, and the snapshot body must
  match that frontmatter hash (or, with no frontmatter hash, the recorded hash).
  Age is checked either way. No recorded (well-formed) hash also BLOCKS —
  refetch the online policy to record one. Judging a snapshot against the
  live list remains the agent's recheck duty.
- Bind every gate check to a recorded asset, never to a placeholder: run
  `gate_check(program: <program>, assetFrom: "finding:<ref>")` once a finding
  exists, or `assetFrom: "hunt:<ref>"` before one does. zb resolves the
  asset in code and fails before writing any gate event when the ref is
  missing or its asset is empty, null, or omitted. PASS still requires the
  open/paid/policy checks plus a matched row with `bounty: true` (exact,
  then wildcard, then org); a different row being bounty does not pass an
  asset check.

## Evidence to record

For every scope decision, record:

- the source fetched (the live scope list or the saved snapshot, with path or
  URL);
- the date consulted;
- the exact tested-asset string;
- the row's bounty value;
- the row instruction, if any.

## Submission-day live recheck

On submission day, before the packet is called ready (intentionally stricter
than `gate_check`, which also matches a wildcard or org-level row):

1. Fetch the live scope list from the platform-defined source.
2. Search it for the exact tested-asset string.
3. Require that exact row to be present with `bounty: true`, even when the
   gate passed via a wildcard or org-level row. Absent or not bounty means
   BLOCKED; stop and report, do not substitute another asset.
4. Record the dated evidence (source, date, exact tested asset, bounty
   value, row instruction if any) in the finding's `DRAFT.md`.

## Stage ownership

| Stage | Duty |
|---|---|
| scout | Initial candidate eligibility (primary owner): a candidate only when the tested asset matches a bounty row (exact, wildcard, org). Refreshes the program snapshot on demand (`policy_fetch(program: <ref>)`) when payout/scope/policy is missing or stale (older than 30 days). |
| hunter | Quote the matched scope row (exact, wildcard or org) for the tested asset in the package. |
| poc | Verify the tested asset against the matched row before any PoC action. |
| critic | Mandatory out-of-scope counterargument on the tested asset itself. |
| drafter | Submission-day live recheck; record the evidence in `DRAFT.md`. |
| review-desk | Readiness includes a passed, current live recheck; no payout band or submit-link answer for a finding until then. |
| orchestrator | GateTest and GateMission consume these verdicts; a parent row never inherits, only an explicit wildcard or org row matches. |