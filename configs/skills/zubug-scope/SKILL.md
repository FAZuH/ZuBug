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

- The tested asset is matched against scope rows in this order: the
  exact asset string, then a wildcard row (`*` glob, e.g.
  `*.example.com`, or a bare `github.com/<owner>` row, which means
  `github.com/<owner>/*`), then the org-level row (`*` or an empty
  asset). The first matching level decides; matching is
  case-insensitive, and nothing else is a match. For `github.com`
  owners and repositories the URL scheme, `www.`, `:443`, the `git@`
  and `ssh://` clone forms, a trailing slash and `.git` do not matter.
- Among wildcard rows the narrowest decides, in any row order: with
  `*.example.com` paying and `*.corp.example.com` `bounty: false`,
  `x.corp.example.com` is BLOCKED; with the values swapped it passes. Where
  neither row contains the other, or both match the same assets (duplicate
  rows too), each decides.
- The matched row must have `bounty: true`; where several rows decide,
  each must. A row with `bounty: false` or `submission: false`, or no
  matching row at all, means BLOCKED: not a candidate, not reportable.
- There is no implicit inheritance: a listed parent (`example.com`) never
  covers an unlisted child (`sub.example.com`) on its own. Only an explicit
  wildcard row, the org-level row or, for repositories, a bare
  `github.com/<owner>` row covers it, and the exact row wins first.
- Absence from the structured or live scope list means BLOCKED: not a
  candidate, not reportable.
- The matched row can exclude the tested asset, which `run_gate`
  blocks on: an `excluded_assets` entry on the matched row matching it
  (or the repository or owner it sits under), or `exclude_archived:
  true` on the matched row (typically the org/wildcard row) when the
  tested asset, or the repository or owner it sits under, has a row
  with `archived: true` in any form, or GitHub reports the repository
  archived. The archived row supplies the archived fact only — alone
  it never blocks. The catch-all row's `excluded_assets` and
  `exclude_archived` apply to every asset, of every kind, even when a
  better row covers it: a domain, app or repository named there is
  excluded. A broader wildcard row that a narrower one outranks still
  excludes. Exclusion BLOCKs with the reason recorded on the event,
  with no fall-through to another row. Translate a row instruction
  that excludes assets into these fields with
  `update_program(ref: <ref>, set: ["scope=[...]"])` instead of relying on
  reading the instruction at gate time.

- Read the `warnings` of `run_gate`, also on PASS. It always names an
  archived GitHub repository. `archived state not checked` means unknown,
  never "not archived".

## Live source wins

- The live scope list wins over any saved snapshot.
- A stale snapshot (too old, or its recorded hash mismatching the snapshot
  hash in its frontmatter) is BLOCKED by `run_gate` and forces a live
  recheck. It does not merely warn. Two hash checks apply: the recorded hash
  must match the snapshot's frontmatter hash, and the snapshot body must
  match that frontmatter hash (or, with no frontmatter hash, the recorded hash).
  Age is checked either way. No recorded (well-formed) hash also BLOCKS —
  refetch the online policy to record one. Judging a snapshot against the
  live list remains the agent's recheck duty.
- Bind every gate check to a recorded asset, never to a placeholder: run
  `run_gate(program: <program>, assetFrom: "finding:<ref>")` once a finding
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
- the covering row, as written;
- the row's bounty value;
- the row instruction, if any.

## Submission-day live recheck

On submission day, before the packet is called ready:

1. Run the live gate: `run_gate(program: <program>,
   assetFrom: "finding:<ref>", live: true)`. For HackerOne and Bugcrowd it
   fetches the live scope, leaves the saved rows alone and applies their
   `excluded_assets`, `exclude_archived` and `archived: true` rows.
   `BY_HAND` is not a pass (another
   platform, or the live scope could not be read): the user then checks the
   live scope list from the platform-defined source by steps 2 and 3.
2. Find the row that covers the exact tested-asset string by the rule above:
   its exact row, else the narrowest wildcard or bare owner rows, else the
   org-level row.
3. Require the covering row to be live with `bounty: true`, without
   `submission: false`, and no row that applies to the asset to
   exclude it (the covering row, a row it overrides or the org-level
   row); on HackerOne the program must also be open and offer
   bounties. No covering row, no bounty, no submission, an exclusion
   or such a program means BLOCKED; stop and report, do not substitute
   another asset.
4. Record the dated evidence (source, date, exact tested asset, covering row,
   bounty value, row instruction if any) in the finding's `DRAFT.md`, from the
   gate's `live` field or the user's check. On `BY_HAND`, record what to check
   and that the recheck is pending.

## Stage ownership

| Stage | Duty |
|---|---|
| scout | Initial candidate eligibility (primary owner): a candidate only when the tested asset matches a bounty row (exact, wildcard, org). Refreshes the program snapshot on demand (`fetch_policy(program: <ref>)`) when payout/scope/policy is missing or stale (older than 30 days). |
| hunter | Quote the matched scope row (exact, wildcard or org) for the tested asset in the package. |
| poc | Verify the tested asset against the matched row before any PoC action. |
| critic | Mandatory out-of-scope counterargument on the tested asset itself. |
| drafter | Submission-day live recheck; record the evidence in `DRAFT.md`. |
| review-desk | Readiness includes a passed, current live recheck; no payout band or submit-link answer for a finding until then. |
| foreman | GateTest and GateMission consume these verdicts; a parent row never inherits, only an explicit wildcard, bare repository owner or org row matches. |