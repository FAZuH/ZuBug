# Platform comparison 2026-11-04

## Gate

| | HackerOne (this account) | Bugcrowd (no account yet) |
|---|---|---|
| Submission gate | Signal requirement per program; uncalculated Signal fails every one | none published; per-engagement `accessStatus` only |
| Trial analogue | 3 trial reports, shared, spent on 2026-11-03 | none |
| Current state | cannot file (#4171185 `can_submit_draft: false`) | signed out; redirected to `login.hackers.bugcrowd.com` |

## Inventory

HackerOne, this account's directory (GraphQL `opportunities_search` + `team`):

```
listed 447 | paid and open 151 | no signal requirement 0 | at -1.0 5 | at 0.0 64
```

Bugcrowd, public listing (`https://bugcrowd.com/engagements.json?category=bug_bounty&page=N`,
24 per page, 13 pages):

```
engagements 297 | accessStatus open 297 | private 0 | with a reward range 292
```

Every Bugcrowd engagement in the listing is public and open, so a submission is gated by the
engagement's own policy, not by an account-level reputation score.

## Target types

HackerOne exposes `structured_scopes` with `asset_type` (`SOURCE_CODE`,
`DOWNLOADABLE_EXECUTABLES`, `URL`, ...) through the API — that is how the 52 Kubernetes source
repos and the 10 lanes were picked.

Bugcrowd's scope table is rendered client-side on the brief page; a server-side fetch of
`/engagements/<slug>` returns the shell plus a legend (website, api, android, ios, hardware,
network, other) but not the program's targets, and `/engagements/<slug>.json` returns 406.
Enumerating Bugcrowd source/executable targets needs an authenticated browser session or a
scraper behind the JS.

Third-party indexes put Bugcrowd source-code and executable programs in the low hundreds
across all platforms (bbradar `source-code` tag, radar.dimaverov.com counts), so the type does
exist there; it is the per-program enumeration that is missing.

## What blocks a Bugcrowd shift

1. No account session in the workspace. Sign-in is a user step (email verification; KYC only
   at payout).
2. Bugcrowd's report form and VRT differ from HackerOne's template; a package format would
   need writing before the first filing.
3. Targets are different companies: Kubernetes, Crypto.com and 1win are HackerOne-only, so a
   Bugcrowd budget would start target selection from zero.
