# Workflow and state

Three state machines, recorded in docs and not enforced by code. Diagrams:
`STATE-FINDING.mmd`, `STATE-LANE.mmd`.

## Finding

| State | Bucket | Requires |
|---|---|---|
| `provisional` | `03-provisional/` | Partial proof. Not citable as a vulnerability. |
| `poc` | `03-provisional/` | Rules sources recorded with dates and hashes; rules checklist derived; hunter's PoC candidate and repro notes in hand. No directory bucket of its own. |
| `poc_verified` | `03-provisional/` | Deterministic PoC run in a fresh environment with negative control and clean rerun; tier A or B evidence; `POC.md` and `POC-RECEIPT.md` written; every rules item `pass` or `NA`; no approval outstanding. No directory bucket of its own. |
| `poc_video` | `03-provisional/` | PoC `PASS`; real screen capture recorded, `.scratch/video/final.mp4`, notes and receipt written, `POC.mp4` symlink created. |
| `video_review` | `03-provisional/` | Video checked against the checklist with evidence. `PASS` advances; `REWORK` returns to `poc_video`, capped at two attempts per lane. |
| `verified` | `02-verified/` | Repro on the exact version, negative controls, artifact hashes. |
| `reportable` | `02-verified/` | Verified, plus `critic` READY, a recorded duplicate sweep, and a packet check. |
| `draft` | `02-verified/` | Local packet built (`DRAFT.md`); no platform draft is required. A platform draft id or report id, if the user creates one, is recorded in `README.md` frontmatter. |
| `submitted` | `02-verified/` | Report ID and the filed `FORM.md` hash. |
| `duplicate` | `01-duplicate/` | Duplicate-of ID recorded. Do not resubmit the root cause. |
| `informative` / `won't fix` | `01-duplicate/` | Program outcome text. |
| `not applicable` | `01-duplicate/` | Program closed it without pay (false positive or insufficient PoC). Do not resubmit. |
| `resolved` (paid) | `00-paid/` | Payout recorded. Create the bucket the first time. |
| `blocked` | `04-blocked/` | Either verified and packaged but the program cannot accept it now (paused, Signal/trial quota, invite-only, no open form), or a PoC hit a rule conflict or failed to reproduce. Re-check the gate or obtain the approval before advancing. |
| `stale` | `02-verified/` | A release fixes it. Demote or drop. |

`01-duplicate/` is the closed bucket: anything the program closed without
paying. The number order still reads as pipeline order, `03 → 02 → 01`.

`04-blocked/` is a side bucket, not a pipeline stage: a package waits there
while the program gate is shut (paused program, Signal/trial quota). When the
gate opens it returns to `02-verified/` for filing; if the program never opens,
it stays there and is never resubmitted elsewhere. A finding blocked at `poc`
waits on a rule conflict or non-reproduction and returns to `poc` once the
orchestrator obtains approval.

Bucket names encode proof and retention, not program status. Submission and
triage never move a package; only the closing outcome does.

`provisional → poc → poc_verified → poc_video → video_review → verified` is
the proof chain. `poc → blocked` on a rule conflict or non-reproduction;
`blocked → poc` when the orchestrator obtains the approval the receipt asked
for. `poc`, `poc_verified`, `poc_video` and `video_review` are index states
whose artifacts live in `.scratch/`; none adds a directory bucket.

## Pipeline and finding directory

```text
hunter -> poc -> poc-video -> video-review -> drafter -> critic -> USER REVIEW -> user submits
   ^          |          ^              ^            ^              ^
   +- REWORK -+----------+-- REWORK ----+            +-- REWORK ----+
```

`FAIL` at `poc` closes the lane. `BLOCKED` goes to the orchestrator and the
user. Rework is capped at two attempts per lane. No agent clicks Submit.

```text
hunt/<program>/<finding>/
├── .scratch/
├── FORM.md
├── NOTES.md
└── POC.mp4 -> .scratch/video/final.mp4
```

- `.scratch/` holds agent artifacts: builds, logs, raw captures, `REPORT.md`,
  `POC.md`, `DRAFT.md`, receipts, compliance, rules, handoff, repair notes and
  `video/`.
- `FORM.md` contains only paste-ready form text.
- `NOTES.md` contains human-facing analysis that does not fit in the form:
  band estimate with downside, severity justification, CWE category and
  alternatives, counterarguments, review notes.
- `POC.mp4` is a relative symlink so the directory can move between machines.
- The human reviewer opens only `FORM.md`, `NOTES.md` and `POC.mp4`.

Single index: the Contents table in `../findings/README.md`. Its `State` column is
the one to update first. The per-finding `Status:` line and the ledger row
mirror it.

`verified → reportable` is the gate that exists because a package skipped it:
the Kubernetes report was reproduced correctly, filed, and closed as a
duplicate of private report #3668415.

## Lane

States: `open`, `blocked`, `closed-positive`, `closed-duplicate`,
`closed-negative`. One row per lane in `SESSIONS.md`, one `State` column.

A lane is `closed-positive` when it produced a package, whatever the program
later did with it. The finding's state is separate and lives in the finding
index.

## Program gate

| State | Meaning |
|---|---|
| `discovered` | A public program exists. |
| `eligible` | Public, open, paid (`offers_bounties` plus policy text), and the asset is in scope. |
| `fileable` | IDV clear and the Signal threshold met. |
| `trial only` | Signal below threshold and a trial report available. Every filing spends it. |
| `ineligible` | Paused, unpaid, out of scope, or no program. |

A team-level `offers_bounties` flag is not evidence of payment. Require policy
text plus at least one structured scope with `eligible_for_bounty: true`.
Nextcloud and Discourse passed the team flag while paying nothing.

## Rules

- One vulnerability per report.
- Nothing is filed until `critic` returns READY and the verdict is in that
  finding's `CRITIQUE.md`.
- Nothing is submitted, disclosed, or sent to a maintainer without the user's
  approval.
- One canonical evidence bundle per finding, named in its
  `submission/README.md`. `hunt/evidence/` is rebuild history, not a citation.
- Local instances only. Never a cloud or customer system. Lab hosts are the
  local machine or an approved lab host; the retired second host is never
  reused.
- Every candidate gets a fingerprint, including the rejected ones, in
  `../ledger/LEDGER.md`.
- Brief a lane with the exact repo URL from the scope. A bare name resolved to
  an archived fork twice (`bat-client`, `vault-updater`) and both lanes had to
  pivot after wasting their first step.

## Known costs

- A state change renames a directory, so every path reference and manifest
  follows. Accepted: the bucket is the state a reader sees first.
- Finding state is written twice (index and ledger). Accepted: the ledger is
  the cross-program view, and a one-word mirror is cheaper than a lookup.
