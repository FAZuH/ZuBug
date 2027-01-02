---
name: zubug-scope
description: >-
  Single scope-eligibility rule for ZuBug: exact -> narrowest wildcard / bare
  owner -> org row, full-policy 30k + verbatim exclusion quote check,
  HuntDeck-vs-run_gate authority, and submission-day live recheck.
---

# ZuBug scope

This is the only statement of the scope rule. Other skills and agents point here.

## Matching Rule

- Match the exact tested asset case-insensitively in order:
  1. Exact asset string.
  2. Narrowest wildcard (`*.example.com`, or bare `github.com/<owner>` meaning `github.com/<owner>/*`).
  3. Org-level row (`*` or empty).
- For `github.com`, scheme, `www.`, `:443`, `git@`/`ssh://`, trailing `/`, and `.git` do not matter.
- Matched row (and any tying row) must have `bounty: true` and must not have `submission: false`. No implicit parent-to-child inheritance.
- Absence, `excluded_assets`, or `exclude_archived: true` (when archived) means **BLOCKED**. Catch-all/broader-row exclusions still apply. Read `run_gate` `warnings` even on `PASS`.

## Full-Policy & Authority Rules

- **Full policy (up to 30,000 chars) + asset notes:** read the whole policy before hunting, escalating, writing, or gating — never truncate to 12 rules or 2,500 chars.
- **Verbatim exclusion quotes:** any exclusion line quoted to block or hold a finding must appear **verbatim** in the stored policy.
- **Authority:** **ZuBug's `run_gate` is the authoritative scope gate.** HuntDeck supplies discovery, 30d diffs, and HuntScore only. Proxy-level enforcement (`scope_proxy.py` and `browse` MCP `allowedOrigins`) backs up `run_gate` during active testing.

## Submission-Day Live Recheck

1. Run `run_gate(program: <program>, assetFrom: "finding:<ref>", live: true)`.
2. Live scope wins over saved snapshots. Stale/hash-mismatched snapshots block until refetched.
3. On `BY_HAND`, record what the user must verify by hand in `DRAFT.md` (not a pass).
4. Record source, date, exact tested asset, covering row, bounty flag, and row instruction in `DRAFT.md`.

## Stage Ownership

| Stage | Duty |
|---|---|
| `scout` | Initial eligibility + HuntDeck sync + full policy (≤30k) into `zb`. |
| `worker` | Quote covering scope row; enforce allowlist in `scope_proxy.py` and `browse` MCP. |
| `escalator` | Verify tested asset before any PoC action. |
| `strategist` | Flag out-of-scope or excluded premises during watch / Pass 1.6 / `/invalidate-finding`. |
| `writer` | Submission-day live recheck (`live: true`); record evidence in `DRAFT.md`. |
| `triage-gate` | Mandatory out-of-scope counterargument + verbatim quote check. |
| `review-desk` | Readiness requires a passed, current live recheck. |
| `planner` | Consumes verdicts; never lets parent rows inherit implicitly. |
