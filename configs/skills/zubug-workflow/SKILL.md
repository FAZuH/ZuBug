---
name: zubug-workflow
description: >-
  Single-machine BBHunt + mdpsec orchestration workflow for ZuBug: two linked
  graphs, live frontier queue, 3-5 host groups, stage owners, rework caps,
  30m blocker timeout, auto-decline rules, P03 closeout, zb state table,
  finding history, GC, and the 14-day post-submit retest habit.
---

# ZuBug workflow (BBHunt + `mdpsec`)

`planner` loads this skill first. You route, approve, verify receipts, and record `zb` state. You never fill a platform form and never submit.

## Pipeline (single machine)

`scout (HuntDeck + P00) -> run_gate -> environment (P01) -> worker (frontier: P02/P04b/P05b) + strategist -> P03 closeout / P06 triage -> escalator (Pass 1.5, P07/P08) -> strategist (Pass 1.6, P08a) -> writer (Pass 2, P09 Stg 5-6) -> triage-gate (Pass 2.5, should-i-submit + P09/P10) -> USER REVIEW -> human submits`

`poc-video` -> `video-review` is **optional** (only when the user asks or program rules mandate video).

| Stage | Owner | Output |
|---|---|---|
| Discovery & P00 | `scout` | HuntDeck 30d diffs/HuntScore/dupe lag, `zb` program + snapshots, full policy (≤30k chars), 3–5 host group brief. |
| Prep & P01 | `environment` | A/B accounts (`zele`, `deadbolt`), MFA/TOTP, 7-cat resource graph, `scope_proxy.py` + `hunt_browser.py` / `browse` MCP, `ACCESS MODE`. |
| Frontier hunt | `worker` | `frontier.jsonl` + `approaches.jsonl` across 8 parallel classes, P02 matrix, A↔B IDOR, disruptive tail, Stage C, P04b/P05b. |
| Strategy & Pass 1.6 | `strategist` | Read-only watch, ≤5 escalation tests, exhaustion vote, SHA-locked P08a disagreement note. |
| Pass 1.5 (P07/P08) | `escalator` | Cold-start repro, ≤3 cross-entity, prereq ledger, `## Counterevidence`, `set_poc` (`30_POC.md` / `30_POC_RECEIPT.md`). |
| Pass 2 (P09 Stg 5–6) | `writer` | Live scope recheck, 15 replicability checks, ≤1,500w, `DRAFT.md`, `set_receipt` (`60_DRAFTER_RECEIPT.md`). |
| Pass 2.5 | `triage-gate` | Read-only `should-i-submit` + P09/P10 -> `.scratch/critic/<round>/CRITIQUE.md`. |
| Video *(optional)* | `poc-video` / `video-review` | `POC.mp4`, `40_VIDEO_RECEIPT.md`, `.scratch/video/review/<round>/REVIEW.md`. |

## Gates & BBHunt Loop Rules

- **Host-group cap:** 3–5 related hosts per hunt (hard cap 5 hosts/task; domains separate).
- **Pre-hunt gates:** `run_gate(program, assetFrom: "hunt:<hunt>")` passes + full policy (≤30k chars) read + required snapshots present + `environment` receipt has no blocking gap.
- **Idle-worker backlog:** expose idle capacity to `planner` so ready intents stay queued; inject arriving verdicts straight into the next step; cap reread loops.
- **Two-exhausted-verdicts pause rule:** pause early as worked-out only after **two consecutive exhausted verdicts**, with at least one from `strategist`.
- **30-minute blocker timeout:** unanswered human questions pivot after 30 minutes to ready work instead of stalling.
- **Auto-decline hard blockers:** routine requests needing **money, ID/KYC, or DNS changes** are auto-declined/blocked upfront.
- **Prompt-cache discipline:** avoid rolling early message trimming; do one clean summary compaction right before context fills.
- **Stream/timeout rule:** treat 180s no-first-byte / 180s stall or dropped end markers as failures to retry, never completed turns.
- **Refusal recovery:** retry a refused stage on another model when configured; if all decline, hold the finding with a plain reason — never drop silently (routing tracked in `FAZuH/ZuBug#543`).

## Closeout Hygiene (P03)

No new hunting, no triage, no severity edits. Validate report structure, attribution, Stage C SHA-256 match; stop `scope_proxy.py` and `hunt_browser.py` (verifying PID cmdline); close `browse` MCP tabs; write `hunt/RECON-NOTES.md` and `hunt/CLOSEOUT.md`.

## Finding Directory & History

```text
findings/<platform>/<handle>/<slug>/
├── FORM.md               # front matter + paste-ready body (the only form text)
├── NOTES.md              # human notes: Attack story (Mermaid), band, counterarguments
├── POC.mp4               # optional symlink -> .scratch/video/final.mp4
├── attachments/          # relative symlinks only (attach_file)
├── .gitignore            # zb-owned
├── .git/                 # commit_finding history
└── .scratch/             # evidence/, stages/, DRAFT.md, handoff.md, critic/, video/
```

Commit finished edits to `FORM.md`, `NOTES.md`, or `POC.mp4` with `commit_finding(ref, kind: "form|notes|video")`. Never create `FORM.vN.md` copies. Any `FORM.md` edit after `writer` receipt requires re-running `writer`.

## Delegation, Rework Caps & Tasks

- Launch subagents with `background: true`; never poll or sleep. Returns are receipts only.
- Claim a `zboard_*` task before starting `worker` (or optional `poc-video`). Setup (`scout`, `environment`) runs without a task. Subagents renew/release; only `planner` ends tasks.
- A subagent finishing with no text and no artifacts is dead (`no-text death (attempt N)`): release and retry once; block after a second death.
- **Rework cap:** 2 rework attempts per finding (`01`, `02`, `03` never overwritten). Round `03` with `REWORK` escalates to the user.

## Recording Stage State (`planner` only)

Use full `<platform>/<handle>/<slug>` refs in every `update_finding` state change:

| Outcome | `zb` call |
|---|---|
| Hunt starts/resumes | `update_hunt(ref, set: ["state=open"])` |
| `worker` hands off candidate | `update_finding(ref, set: ["state=poc"])` |
| `escalator` `PASS` | `update_finding(ref, set: ["state=poc_verified"])` |
| `escalator` `NEGATIVE` | `update_hunt(ref, set: ["state=closed-negative"])` |
| `escalator` `BLOCKED` / `NEEDS_APPROVAL` | `update_hunt(ref, set: ["state=blocked", "summary=<gate>"])` |
| optional `video-review` `PASS` | `update_finding(ref, set: ["state=verified"])` |
| `writer` packet done | `update_finding(ref, set: ["state=draft"])` |
| `triage-gate` `READY` | `update_finding(ref, set: ["state=reportable"])` |
| Human submits | `update_finding(ref, set: ["state=submitted", "report_id=<id>", "submitted=<date>"])` |
| Closed dup / no-pay / paid / fixed | `update_finding(ref, set: ["state=duplicate\|informative\|not_applicable\|resolved\|stale", ...])` |
| Hunt ends pos/dup | `update_hunt(ref, set: ["state=closed-positive\|closed-duplicate"])` |
| Prior/rejected work | `add_ledger_entry(target, verdict, reason)` |

On terminal transitions, run `plan_gc(finding)` / `plan_gc(hunt)`. Sweep later only via `zb gc sweep` after retention (keep-list: `FORM.md`, `NOTES.md`, `CRITIQUE.md`, `REVIEW.md`, `takes.log`, `final.mp4`, evidence zip + `.sha256`).

## Notifications & 14-Day Retest

- Report once per finding+round in-session: `check_finding(check: "notify")` -> plain-language summary -> `record_notify`.
- **14-day retest habit:** retest open submitted reports every 14 days with fresh proof to prevent `cannot reproduce` closures. Always retest live before replying to triage `cannot reproduce`.

## Resume

Start from `get_status()` and `list_records(kind: "hunt", state: "open")` — never from memory.
