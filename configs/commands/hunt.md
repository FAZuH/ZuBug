---
description: "Run a single-machine BBHunt + mdpsec web/API hunt (3-5 related hosts per hunt). Optional argument: program, vendor, or asset."
---

Target scope: $ARGUMENTS (empty = pick top fresh targets from HuntDeck / `zb`).

Run the reworked workflow (`@zubug-workflow`, `@zubug-hunting`):

1. **Discover & gate (`scout` + `planner`):** `scout` checks HuntDeck (`http://127.0.0.1:8080`, read-only `?ask=0`, filter `kind=scope_added,scope_updated&field=in_scope` skipping `new_value=false`) for fresh 30d diffs, HuntScore, and low dupe lag, syncs the chosen program into `zb`, reads the **full policy (up to 30,000 chars)**, and splits wildcards into **3–5 related hosts** (cap 5/task, domains separate). `planner` runs `run_gate(program: <program>, assetFrom: "hunt:<hunt>")`.
2. **Prep (`environment`):** one reused session per hunt. Set up A & B test accounts via `zele` (email OTP/links) and `deadbolt` (secrets), build the 7-category resource graph, and start `scope_proxy.py` + `hunt_browser.py` (or use `browse` MCP with `allowedOrigins`). Auto-decline money, ID/KYC, or DNS changes.
3. **Hunt (`planner` frontier loop):** run `worker` across the 8 high/crit classes via `frontier.jsonl` + `approaches.jsonl` (P02 matrix, bidirectional A↔B IDOR, disruptive tail, Stage C chaining, P04b browser walk uploads-first, P05b critical hunt). `strategist` watches read-only and votes on exhaustion (pause only after 2 exhausted verdicts in a row).
4. **Verify & gate:** P03 closeout → P06 triage → `escalator` (Pass 1.5, cold-start repro, ≤3 cross-entity, prereq ledger, counterevidence) → `strategist` (Pass 1.6, read-only disagreement note) → `writer` (Pass 2, 15 replicability checks, ≤1,500w, live scope recheck) → `triage-gate` (Pass 2.5, `should-i-submit` + P09/P10). `poc-video` is **optional** (only when requested or mandated by program rules).

Rules: follow program-required headers/rate limits **only when the program requires them**; never submit; 30-minute timeout on unanswered human questions (then pivot to next ready item); keep task tracking on `zboard_*`, cross-session notes on `board_*`, and workflow friction in `papercuts`. Report verified findings once per round after `check_finding(ref: <ref>, check: "notify")` + `record_notify`.
