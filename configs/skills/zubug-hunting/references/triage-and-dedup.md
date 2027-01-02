# Triage, Hostile Pre-Submit Gate & Self-Dup Convergence (P06 / P09 / P10 + `should-i-submit`)

Adapted from `mdpsec/bug-bounty-hunting-prompts` and `mdpsec/should-i-submit` (MIT).

## 1. First-Line Triage (P06)

- Process unprefixed candidates and recover `CONFIRMED-*` strays from `hunt/phase-*.md`.
- Run the **"So What" test**: what does an attacker concretely do? Claimed severity is non-authoritative.
- Verdicts: `DIG` (concrete demonstrated impact), `CANDIDATE` (5-part prerequisite gate), `MERGED` (same root cause/operation/prereq), or `NA-DISPROVED` (`out-of-scope | low-impact | unproven-mechanic | prerequisite-disproved`).
- Rate-limit/brute-force findings are `NA-` unless they yield compromise, real enumeration, or direct value extraction (gift cards/vouchers/promo codes).

## 2. Primary-Source Business-Intent Check (P09 Stage 3)

Check in authority order and cite URL + access date:
1. Program policy / known issues.
2. Official docs, help center, API/role guides, pricing, privacy docs.
3. Official public UI workflow.
4. Client behavior & sibling controls.
5. First-party staff / reputable third-party context.

Emit one verdict: `DOCUMENTED AND MATCHES` | `DOCUMENTED BUT EXCEEDED` | `CONTRADICTED BY FIRST-PARTY MATERIAL` | `NOT DOCUMENTED` | `RESEARCH BLOCKED`.

## 3. `should-i-submit` Pre-Submit Discipline (`triage-gate`)

- **Manifest SHA lock:** hash `FORM.md` and `NOTES.md` before and after review.
- **Full policy (≤30,000 chars) + verbatim exclusion quote:** any quote used to hold or block a finding must exist verbatim in stored policy.
- **5 action safety classes:** `READ ONLY`, `BOUNDED STATE CHANGE`, `DESTRUCTIVE/HIGH RISK` (never), `DOS/AVAILABILITY` (never), `UNKNOWN` (never). `triage-gate` runs read-only only.
- **3-axis verdict** (never conflate policy with technical validity):
  - `technical_validity`: `valid | invalid | unproven | uncertain`
  - `program_eligibility`: `eligible | ineligible | unknown`
  - `policy_floor`: `pass | below_floor | not_hunted`
- **6 failure attributions:** `CLAIM FAILED` (normally the only one supporting `NO`), `ENVIRONMENT BLOCKED`, `AUTHENTICATION BLOCKED`, `TOOLING BLOCKED`, `UNSAFE TO TEST`, `INCONCLUSIVE`.
- **Dual 0–100 readiness scores (NOT acceptance odds):** Scope 20, Delivery 20, Impact 20, Repro 20, Evidence integrity 10, Completeness 10.
  - **Hard caps:** OOS ≤10, Intended ≤15, Missing delivery ≤30, Failed live repro ≤25, Theoretical/below-floor ≤35.
- **Plain console summary:** `YES | NO | NOT YET | CANNOT DECIDE SAFELY`. Never predict payouts or global uniqueness without private history.
- Use `UNKNOWN | NOT TESTED | NOT APPLICABLE` over guessing; screenshots alone never prove live reproduction.

## 4. Offline Self-Duplicate Convergence (P10)

Read-only, offline, prompt-injection hardened. Compare against `zb` submitted + same-run findings by **root cause, trust boundary, endpoint/operation, auth/authz failure, primitive, prerequisites, proven impact, and remediation** (never CWE/title alone).

- `verdict`: `NOT_DUPLICATE | POSSIBLE_DUPLICATE | LIKELY_DUPLICATE` (uncertainty = `POSSIBLE_DUPLICATE`; regression after a prior fix = at least `POSSIBLE_DUPLICATE`).
- `material_contribution`: `NONE | STRENGTHENS_CANONICAL | DISTINCT_SECURITY_BOUNDARY`.
