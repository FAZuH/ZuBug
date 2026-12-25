---
name: zubug-hunting
description: >-
  Hunting and critic standards for a ZuBug finding: the mandatory
  prior-finding check, fingerprint format, novelty gate, program and
  authorization checks, the verification standard, and research strategy. Use
  when hunting a candidate or reviewing one.
  Triggers: hunt a candidate, prior-finding check, fingerprint, novelty gate,
  is it in scope, verification standard, research strategy.
---

# ZuBug hunting

The standard a candidate meets before anyone calls it a finding. The hunter
applies it; the critic checks it.

## 1. Prior-finding check (mandatory)

Before spending real time on a candidate, search prior work:

- `search_records(query: <text>)` for the target, component and defect nouns,
  every `next_offset` page;
- in a local store, `rg` over `{{ZUBUG_DATA}}/findings/` and
  `{{ZUBUG_DATA}}/hunts/` (a server workspace has `search_records` only);
- public issues, pull requests, advisories, CVEs, disclosed bounty reports and
  changelogs.

Give every candidate a fingerprint:

```text
TARGET | COMPONENT | ENTRY POINT | SINK | ROOT CAUSE | CWE | IMPACT | PREREQUISITES
```

Compare it with the ledger before continuing. Record every fingerprint,
including rejected ones:

```
add_ledger_entry(target: "example/api", verdict: "rejected", reason: "known duplicate")
```

## 2. Novelty gate

Reject and move on when the candidate is:

- the same vulnerability in another version;
- the same root cause through a trivially equivalent input;
- an already-submitted report;
- a known CVE without a demonstrated incomplete fix or meaningful new bypass;
- another symptom of an existing finding;
- covered by an existing public or private-looking report;
- too speculative to reproduce.

A variant continues only with a meaningfully separate boundary, code path,
sink, impact or remediation. Say why it is distinct. After a failure, cool the
target down and pivot: do not re-search the same repo, product or class.

## 3. Program and authorization

- Scope eligibility is @zubug-scope. Hunter duty: quote the covering row for
  the tested asset (and the exact vulnerability class) in the package.
- Read the rules before testing: `get_record(kind: "program", ref: <ref>)` and
  `get_path(program: <ref>)` (`policy.md`, `notes.md`; server workspace:
  `zb file pull --program <ref>`), then the bound gate check:
  `run_gate(program: <program>, assetFrom: "finding:<finding>")` (zb blocks
  first on an empty asset; never pass `null` yourself). `RULED_OUT` (exit 3) means
  the team was already ruled out: stop, do not re-check.
- Prefer local source, released packages, official containers, test tenants or
  other explicitly authorized targets.
- Never customer data, production secrets, unrelated systems or third-party
  accounts.
- No destructive, persistent or harmful payloads.
- Never submit, never fill a live platform form, never send a report: the
  user performs every platform action. Public disclosure, a maintainer
  contact, a public issue or a branch needs the user's explicit approval.

## 4. Verification standard

Do not stop at suspicious code or a theoretical claim. All ten:

1. Identify the precise vulnerable code and the trust-boundary failure.
2. Verify against an exact current release, image digest or commit.
3. Build a harmless deterministic PoC with synthetic data.
4. Reproduce the security impact end to end.
5. Add negative controls that remove innocent explanations.
6. When practical, test a proposed fix with the same harness.
7. Rerun from a fresh environment or fresh extraction.
8. Record exact commands, versions, hashes, outputs and limits.
9. Search thoroughly for public duplicates.
10. Separate confirmed facts from assumptions.

Malicious untrusted content alone is not a vulnerability. Demonstrate a
failure in the target's own security boundary.

## 5. Research strategy

Prefer high-value classes:

- authorization and authentication bypass;
- incomplete fixes and current-version regressions;
- cross-tenant data access;
- sandbox and filesystem-boundary escapes;
- parser differentials and request smuggling;
- archive, symlink and path confusion;
- OAuth/OIDC state and account-linking flaws;
- CI/CD and supply-chain trust failures;
- races with persistent impact;
- unsafe deserialization, command and argument injection;
- secret disclosure caused by the product, not by ordinary malicious
  instructions.

Prefer under-audited paths and recently changed security-sensitive features.
Vary targets and classes.

## 6. Deliverable

When a finding is genuinely verified:

- The report record via `set_report(ref: <ref>, ...)`; generated view at
  `.scratch/stages/10_HUNTER_REPORT.md`;
- top-level `FORM.md`: front matter with the form field values, then the
  paste-ready body, from @submit-report `templates/FORM.min.md` and
  following `DRAFT_GUIDELINES.md` and @hackerone-report-format where
  relevant;
- top-level `NOTES.md`: the `Attack story` (plain English, a Mermaid
  sequence diagram, the attacker's authentication and permission), payout
  band with downside, severity justification, CWE alternatives,
  counterarguments, the reason for any extra form section;
- an evidence ZIP in `.scratch/` with its SHA-256;
- every other working file the package needed (PoC rigs, generators,
  payloads, video working files) under `.scratch/` (`evidence/`, `video/`,
  or a named working folder), never in the ZuBug repo's `.scratch/` or
  `/tmp`;
- an explicit submission status: `NOT SUBMITTED` or the exact state.

Never fabricate success. If nothing qualifies, record the rejected candidates
with `add_ledger_entry` and pivot.
