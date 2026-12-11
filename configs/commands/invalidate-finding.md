---
description: Swarm research subagents to try to invalidate a finding
---

Try to invalidate a finding. Spawn one research-synthesis subagent per axis, in parallel, read-only, each with the finding path and one question. Each returns a verdict, its evidence and confidence.

Finding: $1 (if empty, ask which one).

1. Intended or bug: is the behavior deliberate or accepted by the vendor?
2. Reachability: does the attacker really reach the sink as the report claims?
3. PoC disproof: is the demonstration real, or does it rely on a stand-in, an overstated impact, or a mismatch between the video and the FORM?
4. FORM audit: do line numbers, versions, CVSS, steps and expected/actual lines match the artifacts?
5. Scope: the brief in .opencode/commands/check-scope.md, as a subagent.

Then reconcile: keep only the claims that survive, list where the agents disagree, and plan the next action (fix the FORM, re-record, re-scope, or submit).
