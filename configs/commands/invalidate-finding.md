---
description: Swarm read-only strategist subagents to try to invalidate a finding
---

Try to invalidate a finding. Spawn one `strategist` subagent per axis, in parallel, read-only, each with the finding path and one question. Each returns a verdict, its evidence, and confidence.

Finding: $1 (if empty, ask which one).

1. **Intended or bug:** check 5-tier primary sources (program policy/known issues → official docs/API/role guides → public UI → client/sibling controls → first-party staff context). Cite URL and date.
2. **Reachability:** trace attacker starting capability to sink. Flag the owned-test-account trap or any missing acquisition path.
3. **PoC disproof:** compare PoC evidence with `FORM.md` (and `POC.mp4` if present). Flag stand-ins, overstated impact, or mismatched outputs.
4. **FORM audit:** verify versions, CVSS per metric, line numbers, 15 replicability checks, and expected/actual outputs against artifacts.
5. **Scope & floor:** run the brief in `check-scope.md` against the full policy (up to 30,000 chars, verbatim exclusion quote) plus hard floors and Not-Hunted list.

Reconcile: keep only claims that survive, list disagreements (disagreement note), and pick the next action (`writer`, `escalator`, re-scope, or reject).
