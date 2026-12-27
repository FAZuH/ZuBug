---
name: triage-findings
description: >-
  Rank a ZuBug findings list for submission by expected value: shortlist with
  the query surface, resolve each price from the program payout table, weigh
  submission odds, and avoid the traps that distort the order. Use when
  deciding what to submit next, explaining a ranking, or re-ranking after a
  program reply. Triggers: triage findings, rank findings, what to submit
  next, expected value, payout band, duplicate risk.
---

# Triage findings

Triage answers one question: which finding is worth submitting next, and why.
It is not report writing (@submit-report), a new hunt (@zubug-hunting) or a
scope decision (@zubug-scope). The command reference is
[docs/zb.md](../../../docs/zb.md) in the ZuBug repo (it is not installed in
the workspace); the MCP tools answer `tools/list`, and the remaining CLI
commands answer `zb --help` and `zb <command> --help`. This skill gives the
workflow and the judgment on top of it.

## When to use

- The user asks what to submit next, or you are the review desk with a list.
- A hunt batch closed and several findings compete for one slot.
- A program reply changes a severity, a scope row or a payout band: re-rank.

## 1. Shape the list

```
get_finding_stats(groupBy: "state")
get_finding_stats(groupBy: "severity")
get_finding_stats(groupBy: "program,severity")
list_findings(ready: true)                  # reportable|verified|poc_verified, no report_id
list_findings(severity: "high", sort: "severity")
list_findings(state: "submitted")           # what already went out
```

Each list is one page: follow `next_offset` until it is gone before ranking.

`ready: true` gives the shortlist, not the ranking. `draft`, `blocked`,
`stale` and anything with a `report_id` is not a candidate; `submitted`,
`duplicate` and `resolved` are history. `stats` counts every finding into
exactly one bucket, so the totals are the honest picture of the pipeline.

State is the foreman's claim, not proof the artifacts exist. For the
winner, confirm the package on disk: `get_path(finding: <ref>)` (server
workspace: `zb file pull --finding <ref>`),
`read_artifact(ref: <ref>)` (lists `FORM.md` and `NOTES.md`; pass `path` to
quote one), and `POC.mp4`.

## 2. Resolve the price

```
list_findings(ready: true, withPrice: true)    # price nested under each record
get_record(kind: "price", refs: [<ref>, ...])            # the same resolver for several refs
get_record(kind: "finding", ref: <ref>)                     # severity_derived + the record
get_record(kind: "schema", ref: "price-resolution")        # exact object shape for jq
get_record(kind: "schema", ref: "finding")                 # record fields, including payout
```

Read the resolution, not just its number:

- `status` / `source`: `resolved` is the only status with a table number
  (`source: program-table`). `unresolved` is unknown, not zero.
  `not-eligible` means no payable row; `source` says why (`out-of-scope`,
  `no-program` or `not-eligible`), whatever the severity.
- `band.low` / `band.high`: the payout for `effective_severity`. A
  `use_range` row keeps a real range; a number band has `low == high`.
- `effective_severity` and `cap`: what actually prices, after the scope
  row's cap.
- `tier` and `confidence`: the payout row name, and how sure the asset
  match is (`high` exact, `medium` wildcard/org, `low` unresolved, `none`
  not eligible).
- `signals`: `offers_bounties` and `paid_90d`. Signals only - `paid_90d`
  is never a price.
- `warnings[]`: read every one. Capped, missing tier, no table, no scope
  row, unknown severity.

## 3. Expected value

`EV = band x odds`.

- **Band** comes from the resolution. Rank on `band.low` - the conservative
  number - everywhere: the rule, the example, the table and the jq sort.
  The midpoint or `band.high` is only a sensitivity check to report, never
  the ranking basis. `unresolved` has no band: rank it below resolved
  findings unless the odds or the signals are exceptional, and fix the data
  first (Pitfalls).
- **Odds** are the chance the report is accepted and paid in that band - not
  merely "looks real". Duplicate, informative, intended-behavior and
  out-of-scope outcomes all pay 0. Start from `risk.level` (low ~0.8,
  medium ~0.5, high ~0.2 - anchors to state, not measurements), then move for
  each reason in `risk.reasons`: `duplicate-likely`, `out-of-scope-likely`,
  `intended-behavior` and `severity-inflated` pull down hard;
  `archived-repo`, `misconfig-precondition`, `complex-chain`,
  `needs-live-target` and `public-novelty-unknown` pull down less. Missing
  reasons are not evidence of safety. State the final odds and the one-line
  why.
- **Agent estimate** (`finding.payout`) is not the band. It is subjective,
  may be stale, and never shadows the resolved price: show it labelled
  "estimate", and use it only as odds input.
- **Cap** is already applied: the band is the capped band. Do not discount
  again for the headline severity.
- **Uncertain severity**: `severity_derived.min_score`/`max_score` (from
  the `uncertain` metrics) widen the plausible level. A wide range is lower
  odds, not a higher score.

Worked example: finding A has band 2000-5000, `risk.level: medium` (0.5)
with `duplicate-likely` (to 0.3): `EV = 2000 x 0.3 = 600`. Finding B has band
1000 and clean risk (0.8): `EV = 800`. B ranks first. Sensitivity check: at
the midpoint A is `3500 x 0.3 = 1050` and would win, so A only beats B if its
band lands high - say that rather than silently ranking on the midpoint.

`sort` has no price key, so call `list_findings(ready: true, withPrice: true)`
and sort the rows by the conservative band in `jq` (odds are your judgment,
applied after). Follow `next_offset` and combine the pages before sorting:

```bash
jq '[.items[] | {ref: (.program + "/" + .id), sev: .price.effective_severity,
        band: .price.band, status: .price.status,
        warn: .price.warnings}] | sort_by(-(.band.low // 0))'
```

Rank by EV descending, then by price `confidence`, then by how ready the
package is - a finding needing three days of rework is not equal to one that
can go out today.

## 4. When to read the full report

Only after a finding survives step 3, and only to answer a question the
records cannot:

- Is the impact as strong as the severity claims? (a "high XSS" that reads as
  self-XSS is a low)
- Is the asset the exact scope row, or only a loose wildcard match?
- Does it show an attacker-controlled path, or a precondition a triager will
  call a misconfiguration?
- Are the needed artifacts present (`POC.mp4`, attachments, evidence)?

`search_records(query: <text>, scope: "reports", limit: N)` greps
`NOTES.md` and the generated report across findings; use it to find the one
report you need instead of opening forty.

## 5. Pitfalls

### The severity cap

`effective_severity = min(derived severity level, scope row max_severity)`.
A critical on a row capped at medium pays medium, with a warning. Rank on the
price resolution's severity, never on the headline CVSS. The cap is the
program's own statement of what it will pay for that asset: do not spend
effort arguing a higher severity than the row allows.

### Several findings from one repository collapse on submission

One repository and commit often yields several findings that a triager
merges into one report - same root cause, same sink, same fix. Before
ranking, group findings by `program` + `asset` and compare the fingerprints
(`TARGET | COMPONENT | ENTRY POINT | SINK | ROOT CAUSE | CWE | IMPACT |
PREREQUISITES`, @zubug-hunting) and `duplicate_of`. Within a group keep the
one with the best severity x clarity x evidence; submitting two invites a
duplicate close on the second. If they are genuinely separate root causes,
say in one line each what separates them. If not, merge the evidence into
the survivor.

### Unresolved tiers

`status: unresolved` with a warning is a data gap, not a low price. Check
`get_record(kind: "program", ref: <handle>)` for `payout.rows`, the matched scope row's
`payout_row` and `max_severity`. A missing table or tier is fixed in the
store by a policy refresh (`fetch_policy(program: <program>)`), never by inventing
a number. Until it resolves, rank on severity plus the signals
(`offers_bounties`, `paid_90d`) and say the price is unknown. Never write
`paid_90d` into a band.

### Agent estimate vs resolved price

Two numbers exist and they are different things: `finding.payout` is the
agent's subjective estimate (`band_low`, `band_high`, `currency`,
`source`, `note`); the price resolution comes from the program table. Show
the resolved band as the price and the estimate as a labelled secondary.
When they disagree, explain it: stale estimate, severity cap, tier mismatch,
or severity inflation. `finding.price_resolution` is the submission-time
snapshot - audit history, not the current price.

## 6. Output

One table, best first, then one line per dropped finding:

```text
EV         REF                    EFF.SEV  BAND       ODDS  WHY
800        acme/api/idor          medium   1000       0.8   wildcard row, clean risk; FORM needs a rewrite
600        acme/web/ssrf-internal high     2000-5000  0.3   exact row, no cap, video PASS; duplicate-likely, midpoint is 1050
unresolved acme/web/xss-stored   low      ?          0.6   payout tier missing; fix with fetch_policy
0          acme/web/self-xss     low      0          0.1   not eligible: scope row bounty=false
```

Rules: never a bare number (write `band x odds`), mark unresolved
explicitly, and keep the report reading for the winner only.
