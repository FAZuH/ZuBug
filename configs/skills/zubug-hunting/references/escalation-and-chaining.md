# Escalation, Independent Verification & Chaining (P07 / P08 / P08a & `/chain`)

Adapted from `mdpsec/bug-bounty-hunting-prompts` + BBHunt (MIT). Used by `escalator`, `strategist`, and `/chain`.

## 1. Settle `CANDIDATE-` Prerequisites First

No escalation brainstorming or `FORM.md` polish until the named prerequisite is resolved:
1. Primitive proven live with concrete evidence.
2. Specific bounded attacker-delivery question.
3. Plausible Medium+ conditional impact.
4. Untested target-discoverable path remains (or vendor-only validation constraint).
5. Not already disproved.

- **Owned-test-account trap:** owning A and B proves (1) authz is broken, NOT (2) an attacker can obtain B's ID/email/token. Reading B's identifier directly is zero evidence for #2.
- **Credential-validation gate:** `Credential liveness: CONFIRMED | INVALID | BLOCKED` + negative control first, then escalate authority in order: (a) no-payload probes (wildcard/namespace/TTL/introspection/denied-op controls), (b) owned objects, (c) ≤3 bounded cross-entity confirmations.

## 2. Cold-Start Live Verification (Pass 1.5 — `escalator`)

- Always re-prove from stated attacker starting capability (never replay copied victim values).
- **Bounded non-destructive standard:** prove on owned objects first → **≤3 cross-entity confirmations** (smallest proving request, reversible values, restore originals, log touched IDs) → characterize enumerability without bulk collection.
- **Unmasked proof:** show full server-returned values for ≤3 representative records (counts for wider scale).
- **Negative control + fresh rerun** required before `PASS`.
- **Mandatory Prerequisite Reachability Ledger:**
  `prerequisite | attacker starting capability | exact in-scope acquisition step | live evidence | REACHABLE / NOT REACHABLE / BLOCKED`
  Every row must be `REACHABLE` for `PASS`.
- **Mandatory `## Counterevidence`:** strongest benign/intended explanation, exact control/alternate path checked, result, and one concrete fact that would raise or lower severity.

## 3. Pass 1.6 Read-Only Strategist Check (`P08a` — `strategist`)

- Verify `sha256sum` of `FORM.md` before and after; never edit files; never read sibling escalation branches.
- Look for removable prerequisites, alternate API versions/clients, read-to-write chains, tenant/role boundary crossings, and sibling in-scope assets.
- **Severity raise rule:** never propose a raise without **fresh live traffic proof + per-metric CVSS justification**.
- **Disagreement note:** flag every claim from Pass 1.5 that fails scrutiny — cross-model disagreement catches bad claims far more often than raises.

## 4. `/chain` Workflow

1. Pull `provisional`, `poc_verified`, low/medium, and reusable-primitive entries from `zb`.
2. Drop anything hitting the Not-Hunted list, broken premises, or hard floors.
3. Combine primitives via Stage C (`references/sweep-matrix.md`), run `escalator` (Pass 1.5), then `strategist` (Pass 1.6).
4. Promote surviving Medium+ (≥ CVSS 5.0) chains to `writer` → `triage-gate`.
