---
description: "Chain and escalate past findings via Stage C + escalator (P07/P08) + strategist (P08a). Optional argument: finding ref(s)."
---

Past finding ref(s): $ARGUMENTS (empty = pull `provisional`, `poc_verified`, low/medium, and reusable-primitive entries from `zb`).

Run the escalation & chaining path (`@zubug-hunting` `references/escalation-and-chaining.md`):

1. Load target findings and `zb` ledger (`search_records`, `get_record`, `read_artifact`). Read the **full policy (up to 30,000 chars)** and verify scope with `run_gate`.
2. Pair primitives using Stage C rules (auth bypass + IDOR, upload XSS + CORS, SSRF + redirect, info leak + IDOR, secret + API, stacked OAuth, logic + missing cap, second-order). Check the Not-Hunted list and hard floors first — drop broken premises immediately.
3. Dispatch `escalator` (Pass 1.5, bounded ≤3 cross-entity, prereq ledger, counterevidence, restore reversible writes) and then `strategist` (Pass 1.6, read-only SHA-locked check; severity raises require fresh live traffic proof + per-metric CVSS reason).
4. Route surviving Medium+ chains (≥ CVSS 5.0) to `writer` → `triage-gate`. `poc-video` is optional.

Rules: use `zele` + `deadbolt` for test accounts, follow program headers/rate limits only when mandated, 30-minute timeout on unanswered human questions, auto-decline money/ID/KYC/DNS, never submit, log friction in `papercuts`, track tasks on `zboard_*` and cross-session notes on `board_*`.
