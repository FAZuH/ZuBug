---
name: zubug-scope
description: >-
  The single scope-eligibility rule for a ZuBug hunt: the tested asset itself
  must equal a bounty scope row, with no inheritance from a parent row. Use
  whenever deciding whether an asset may be tested or reported. Triggers: is
  it in scope, scope row, tested asset, bounty eligibility, live recheck.
---

# ZuBug scope

This skill is the only statement of the scope rule. Other skills and agents
reference it with a one-line duty of their own; the rule itself is stated
only here. The platform skill defines where the live scope list comes from
for that platform.

## The rule

- The tested asset string must equal a scope row's asset with `bounty: true`.
  Equality is on the tested asset itself, character for character.
- A parent, group or organization row does not confer eligibility on an
  unlisted child asset. There is no inheritance: a listed parent never
  covers its unlisted children, and an exclusion listed on another row
  never creates eligibility either.
- Absence from the structured or live scope list means BLOCKED: not a
  candidate, not reportable.

## Live source wins

- The live scope list wins over any saved snapshot.
- A stale snapshot — too old, or its recorded hash mismatching the snapshot
  hash in its frontmatter — is BLOCKED by `zb gate check` and forces a live
  recheck. It does not merely warn. Two hash checks apply: the recorded hash
  must match the snapshot's frontmatter hash, and the snapshot body must
  match that frontmatter hash (or, with no frontmatter hash, the recorded hash).
  Age is checked either way. No recorded (well-formed) hash also BLOCKS —
  refetch the online policy to record one. Judging a snapshot against the
  live list remains the agent's recheck duty.
- Bind every gate check to a recorded asset, never to a placeholder:
  before a finding exists (GateTest) bind pre-finding from hunt.json,
  `asset=$(jq -r '.asset // empty' "<hunt>/hunt.json")`; after a finding
  exists bind from finding.json everywhere,
  `asset=$(jq -r '.asset // empty' "<finding>/finding.json")`. An empty or
  null `asset` BLOCKS before the gate runs — never pass the string `null`.
  `zb gate check <program> --asset "$asset"` enforces the rule against the
  saved program record: PASS requires the open/paid/policy checks plus a
  row whose asset equals the tested asset with `bounty: true`. A different
  row being bounty does not pass an asset check.

## Evidence to record

For every scope decision, record:

- the source fetched (the live scope list or the saved snapshot, with path or
  URL);
- the date consulted;
- the exact tested-asset string;
- the row's bounty value;
- the row instruction, if any.

## Submission-day live recheck

On submission day, before the packet is called ready:

1. Fetch the live scope list from the platform-defined source.
2. Search it for the exact tested-asset string.
3. Require the row to be present with `bounty: true`. Absent or not bounty
   means BLOCKED; stop and report, do not substitute another asset.
4. Record the dated evidence (source, date, exact tested asset, bounty
   value, row instruction if any) in the finding's `DRAFT.md`.

## Stage ownership

| Stage | Duty |
|---|---|
| scout | Initial candidate eligibility (primary owner): a candidate only when the tested asset equals a bounty row. Refreshes the program snapshot on demand (`zb policy fetch`) when payout/scope/policy is missing or stale (older than 30 days). |
| hunter | Quote the exact row for the tested asset in the package. |
| poc | Verify the exact tested asset against the row before any PoC action. |
| critic | Mandatory out-of-scope counterargument on the tested asset itself. |
| drafter | Submission-day live recheck; record the evidence in `DRAFT.md`. |
| review-desk | Readiness includes a passed, current live recheck; no payout band or submit-link answer for a finding until then. |
| orchestrator | GateTest and GateMission consume these verdicts; no gate passes on a parent row alone. |