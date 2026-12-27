---
name: zubug-workflow
description: >-
  Foreman workflow for a ZuBug hunt: pipeline and stage owners, routing,
  rework caps, receipts and templates, state machines, and the pre-review
  evidence gate. Use when orchestrating a hunt, routing tasks, reading a
  receipt, handling rework, or resuming work.
  Triggers: orchestrate a hunt, route tasks, wave preflight, dead subagent,
  no-text death, checkpoint, pipeline, rework, receipts, finding states,
  resume a hunt.
---

# ZuBug workflow

The foreman loads this skill first. You route, approve and verify. You
never fill a form and never submit.

## Pipeline

`scout -> ENV PREP -> hunter -> poc -> poc-video -> video-review -> drafter -> critic -> USER REVIEW -> user submits`

Two gates run before hunting, both foreman decisions so unattended runs
keep moving. GateTest after scout: the hunt is created with scout's
candidate as its asset (see States); bind the gate to it with
`run_gate(program: <program>, assetFrom: "hunt:<hunt>")` (zb blocks there on
an empty asset; never pass `null`). Scout's
@zubug-scope verdict for that asset passes and
that check returns PASS (the foreman
runs it; it records the event), the scout novelty verdict is `new` or
`variant`, and every required program and platform snapshot exists
(`list_records(kind: "snapshot_gaps")` empty; scout captures them with
`fetch_snapshot`, or `fetch_snapshot` with `login: true` for JavaScript or
login-gated pages; `fetch_policy` fills only the `rules` kind, and a fetch
with no visible text (including script-only, title-only or noscript-only
pages) is refused, so use the login browser). GateMission after ENV PREP: the
environment receipt has no Blocked item the mission needs. The user is asked only for the existing exceptions
(account creation, captcha solves, login walls, sudo/installs, poc
NEEDS_APPROVAL, vendor contact), batched per the delegation rule. A hunt needing vendor
signup/login requests any captcha solve up front, batched
with the other exceptions; never discover it mid-flow. No target is tested
before both gates pass.

Scout may add or update a requested campaign program with `add_program` or
`update_program` when the record is missing or stale. A program is ready only
when its record has source `url`, `policy_url`, `scope[]` covering every
in-scope and out-of-scope asset (out-of-scope rows carry `bounty: false`), all
seven required program snapshots (`scope`, `program`, `rules`, `rewards`,
`excluded`, `safe_harbor`, `testing`), and its platform record has all four
required platform snapshots (`code_of_conduct`, `disclosure`, `severity`,
`excluded`). When not ready, scout reports the missing items (for example a
login-gated page or missing snapshot kinds) in `Needs:`; do not create hunts or
tasks for that program.

| Stage | Owner | Produces |
|---|---|---|
| Scout | scout | Mission brief receipt: program ref, in-scope assets, rule constraints, snapshot readiness, novelty verdict, 1-3 candidates. |
| Prep | environment | Environment receipt: ready items with locations, env var names, blocked items, what only the user can provide. |
| Hunt | hunter | Package in `.scratch/`, top-level `FORM.md` and `NOTES.md` when reportable, `.scratch/handoff.md`. |
| Verify | poc | Generated poc views; verdict `PASS`, `BLOCKED`, `NEEDS_APPROVAL` or `NEGATIVE`. |
| Record | poc-video | `.scratch/video/final.mp4`, `video-commands.txt`, `CAPTURE-NOTES.md`, generated video script/receipt views, top-level `POC.mp4` symlink (@poc-video-production), `attachments/POC.mp4` where the program allows attachments. |
| Video gate | video-review | `.scratch/video/review/<round>/REVIEW.md`: `PASS` or `REWORK`. |
| Packet | drafter | `.scratch/DRAFT.md` and a draft receipt. |
| Review | critic | `.scratch/critic/<round>/CRITIQUE.md`: `VERDICT: READY` or `VERDICT: REWORK <stage>`. |
| Decision | user | Reads `FORM.md`, `NOTES.md`, `POC.mp4`; pastes and submits. |

`NEGATIVE` from the poc closes the hunt as `closed-negative`; the package does
not go to the critic. `BLOCKED` or `NEEDS_APPROVAL` goes to the user with an
approval packet.

Finding directory in the store:

```text
findings/<platform>/<handle>/<slug>/   (the finding record is in store.db)
├── FORM.md
├── NOTES.md
├── POC.mp4 -> .scratch/video/final.mp4
├── attachments/          attach_file / update_finding attach symlinks
├── .gitignore            zb-owned
├── .git/                 finding history
└── .scratch/
```

The top level holds only those entries. Attachments are relative symlinks
from `attach_file` (poc-video, drafter; files inside the finding only) or
`update_finding` `attach` (never copies; doctor checks the links). Where the
program allows attachments the video is required: poc-video attaches it, the
drafter fills a gap. `.scratch/` holds every agent
artifact: builds, logs, captures, `DRAFT.md`, `handoff.md`, `evidence/`,
`stages/` generated views (report, compliance, poc, video, drafter receipt),
`video/`, `critic/`. Every PoC rig, generator, payload and video working
file lives under `.scratch/` (`evidence/`, `video/`, or a named working
folder); nothing finding-related is created in the ZuBug repo's scratch or
anywhere outside the finding. The human reviewer opens only `FORM.md`,
`NOTES.md` and `POC.mp4`.

Keep parallel tasks disk-light through the zb gc tools, never by hand. The
foreman owns cleanup: no agent deletes store paths with `rm`, an
editor or `git` (the one deletion exception is @zubug-data: `gc`
and `zb video record`'s raw rule). At a stage finish the foreman runs
`plan_gc(finding: <finding>)` (or `plan_gc(hunt: <hunt>)`) scoped
to that record; candidates become deletable only at a terminal transition
plus retention (see Recording stage state). Nine parallel hunts once filled
`/home` to 100% mid-run.

### Finding history

The finding directory in the store is a git repo. `commit_finding` records
`FORM.md`, `NOTES.md`, `.gitignore` and the `POC.mp4` symlink
(git stores the link, not the video). `.scratch/` and `attachments/` are not
tracked, unless the server's store has `history.track=documents`: then the
server commits them on its own.

In a server workspace (@zubug-data "Server workspace") the server copy is
canonical: move files with `zb file pull` and `zb file push`, never
`sync-setup`. The working copy has no `.git/`, so the `git -C "$d"` commands
apply to a local store only.

In a local store the hunting-host copy is canonical: another machine syncs
tracked files over the authenticated `/git/` endpoint:
`zb finding sync-setup <ref>` (optional `--url`, defaults to
`server.origin`, then `server.bind`/`server.port`; http(s) only) clones or
adds the remote, fetches, and installs the repo-local git credential helper
for the saved `zb auth login --url <origin>` credential. Day-to-day sync is
plain git fetch/pull/push (divergence shows as ahead/behind and normal merge
conflicts). Untracked blobs (video target, `.scratch/evidence/`, evidence
zips) are not synced. The record itself is not in the repo
(`zb` keeps it only as a `store.db` row; a leftover pre-SQLite
`finding.json` there is never read): reviewers and clones read it from the shared store (the same
store directory, or the `zb serve` / MCP endpoint), and no exported
record mirror exists.

- `create_finding` creates the repo and commits the starting files. That
  commit does not count for `check_finding` B16. A finding without `.git/`
  gets it from `commit_finding`, or in a local store from
  `zb finding git-init <ref>` (safe to rerun).
- Commit per completed change, by the agent that closes it: whenever a
  change to `FORM.md`, `NOTES.md` or `POC.mp4` is finished and reported
  (the foreman after a stage, review-desk during a user review round),
  commit it then with
  `commit_finding(ref: <ref>, kind: "form|notes|video")` (server workspace:
  `zb file push` first).
  `--kind` only
  labels the commit message: staging is always the whitelist, so it does
  not scope what is committed. Title/body provenance is code-generated;
  `--title` owns intent after the enforced prefix, `--note` adds one
  `note:` line. Not mid-edit, and not batched to the end of a round.

- Never `FORM.vN.md` or other backup copies (`check_finding` B16 warns;
  `git -C "$d" log -p FORM.md` is the history).
- **FORM pin**: recorded by `set_video` / `set_receipt` through the
  shared pin helper (commit when the form is committed+clean, else its
  sha256); `check_finding` warns B18/B21 when the current pin drifts.
- **Re-draft after a FORM edit.** Any `FORM.md` edit after the drafter
  receipt invalidates that receipt (it predates the form). Re-draft and
  re-receipt before the packet goes to the critic; never send a receipt
  older than the form.

## Delegation

- Every `subagent` call passes `background: true`. If you need the result
  before continuing, end the turn and handle the notification.
- Never sleep, poll or wait for a background job in the same turn.
- Every handoff is `.scratch/handoff.md` from the template: a context packet
  for a fresh agent, with the content list the template names. No word limit.
  For another machine, post that content in the task thread. In a server
  workspace push it: the next agent pulls the finding.
- A hunter or video job starts from a task (@zubug-data "Work board"): claim
  it before starting the subagent and name its number in the brief. The
  subagent renews or releases it and asks for another; only the parent
  completes, fails or blocks it.
- Every return is a receipt: `STATE`, one line, evidence paths, and what only
  the user can provide. No raw logs, no transcript dumps. A draft receipt
  quotes the literal `run_gate` output it relied on, never fields
  copied from the program record: the shared `.gate` record is overwritten by
  other agents within a minute, so only the check output at receipt time is
  stable evidence.
- Batch gate requests into one user prompt with approval packets, not one
  interrupt at a time.
- `scout` runs first, before any hunter. The foreman takes GateTest
  from its receipt.
- `environment` is one session reused for the whole bounty: address it by
  `sessionID`, never spawn a second one.
- A hunter environment request goes to the foreman, which forwards it to
  the environment session; the hunter never addresses environment directly.
- PoC environments are not kept for recording. When `poc-video` reports one
  missing, have the `environment` session build it again, then send the
  recording back.
- The user's finding review runs in `review-desk` (primary), not here: it ranks
  and explains findings; the user decides and submits.

## Waves

A wave is a batch of hunters launched together. The free tier has a hard usage
limit and kills every agent of an over-subscribed wave at once (`Free usage
limit reached`), so launch deliberately:

- **Preflight.** Before a wave: count claimed tasks (`zboard_tasks`,
  `state: "claimed"`; the program record names the vendor) against the caps
  (3 vendors, 10 hunting tasks per vendor across both machines), read
  `get_status()` for blocked items, and
  check the previous wave's outcome. A wave that ended in a quota error is
  not relaunched until the user says quota is back: release its tasks and
  report. The last wave's outcome is the only capacity signal; when it is
  unknown, start small.
- **Graduated launch.** Start 3 hunters, wait for one receipt, then expand. On
  the first quota error stop launching immediately: release, with the error in
  the note, every claimed task whose hunter did not get going, leave running
  ones alone, and report the count. Never retry-loop a wave.
- **Capacity is a user-visible fact.** When agents die for quota, say so
  (`released: N tasks, free-tier limit`) instead of silently refilling.

## Multi-machine load

There is no central scheduler, so balancing happens when tasks are created and
claimed:

- A machine's load is its claimed tasks (label `machine`; `zboard_tasks` counts
  them). Prefer the machine with fewer and never push one past its cap (the
  hunt shape's task caps, and one heavy video/GPU task per machine).
- Affinity: a task whose inputs or program already live on a machine
  belongs there - no re-download, same cache.
- Fairness: never steal a live claim, and release a task you cannot work
  with a note instead of letting its claim run out.

## Repo-based hunts

Before a hunter is spawned on a repository, run
`check_repo(repo: <owner/repo or GitHub URL>, program: <platform/handle>)`
(or `zb program repo-check` in a shell):

- `eligible` - a scope row covers the repo and, online, GitHub reports it
  public and live. Spawn.
- `ineligible` - the printed blockers name the cause (archived scope row or
  repo, `excluded_assets`, `submission: false`, a matched row without
  `bounty: true`, private/disabled/missing repo). Do not spawn the hunter.
- `unknown` - no scope row matches (program scope may be product-level) or
  GitHub was unreachable. Read the printed policy mentions and decide from
  the user's rules; never treat unknown as eligible.

The poc verifier is not the place to discover that a repo is archived or out
of scope - it burns the whole hunt.

## Session health

A subagent that completes without text and without artifacts is dead, never a
success:

- A receipt carries `STATE`, one line, and evidence paths. No text means no
  receipt: never record stage state from it, and never count its work as
  finished.
- The session that started it releases its task at once with the note
  `no-text death (attempt N)` and retries once in a fresh session with the same
  handoff. After a second death, block the task with that note and tell the
  user.
- A claim that ran out sends the task's creator a notice (for a claim tied to
  a subagent, the parent hears when it expires; the warning stays with the
  child). Release the task if its agent is dead; leave it if the agent still
  works, as it can finish late. Never count it as running.

## Checkpointing

A dead agent must lose at most one step:

- After every completed step, append one line to `.scratch/progress.md`
  (`<step> -> <artifact>; next: <step>`), and in a server workspace push it.
  An agent that holds a task also renews it, with the step as the note.
- Resume a retried hunt from `progress.md` and the artifacts it names, not
  from the old session's context.

## Video feedback from the user

- Collect every comment the user makes on a video in one review round into
  one brief: `.scratch/video/feedback/<round>.md`, rounds `01`, `02`, ...
  Never send `poc-video` one take per comment.
- `poc-video` gets the brief and returns `still_ready` with the dry-run
  stills before recording. Show the user the stills; record only after the
  user accepts them. A changed plan means a new still.
- An unattended hunt has no still gate: `video-review` is the gate there.
- The take count is the line count of `.scratch/video/takes.log`; the
  history commit for a new take is `video: v<take> <change>`.

## Rework caps

- Two rework attempts per hunt. A third failure closes or blocks the hunt and
  goes to the user.
- Critic rounds are `.scratch/critic/<round>/CRITIQUE.md`, `01`, `02`, `03`,
  never overwritten. Round `03` with `REWORK` is the cap.
- Video review rounds are `.scratch/video/review/<round>/REVIEW.md`, `01`,
  `02`, `03`, never overwritten. Round `03` with `REWORK` is the cap.
- Derive every rework count from those round directories on disk, never from a
  receipt: each attempt overwrites the receipt.
- A reassignment names the stage it replaces.

## Receipts and templates

Installed path: `.agents/skills/zubug-workflow/templates/`.

| Template | Filled by |
|---|---|
| `handoff.md` | every agent |
| `approval-packet.md` | every gate request |
| `poc-receipt.md` | generated by `set_poc` (pointer stub) |
| `video-receipt.md` | generated by `set_video` (pointer stub) |
| `draft-receipt.md` | generated by `set_receipt` (pointer stub) |
| `report.md` | generated by `set_report` (pointer stub) |

Approval packets live in the hunt directory, `approvals/<NN>-<action>.md`
(local store: under `{{ZUBUG_DATA}}/hunts/<hunt>/`): the foreman writes the
filled packet there, and the environment session reads it. In a server
workspace the foreman runs `zb file pull --hunt <hunt>`, writes, then
`zb file push --hunt <hunt>`, and environment pulls before reading. Extra files
under a hunt directory are tolerated by the store.

## Foreman verification

Before the critic or the user decision, verify the receipts against the
artifacts:

- hashes and lengths match `FORM.md`;
- target (and VRT, on Bugcrowd) passes @zubug-scope for the tested asset;
- the gate passes bound to the finding's own asset:
  `run_gate(program: <program>, assetFrom: "finding:<finding>")` (zb blocks
  there on an empty asset; never pass `null`); eligibility is @zubug-scope;
- attachments and scans are as recorded;
- the PoC rules checklist has no `fail` and no outstanding approval;
- video review is `PASS`;
- Submit was not clicked.

Record the packet path. Reject a receipt that does not match the artifact.

## States

- Finding states: `references/finding.mmd`.
- Hunt states and the program gate: `references/hunt.mmd`.
- Pipeline and rework edges: `references/pipeline.mmd`.

Hunts live in `hunts/<YYYY-MM-DD>-<slug>/` (`notes.md` plus artifacts; the
hunt record is in `store.db`, and an optional `batch` field groups related
hunts). The finding and hunt records hold the state; the zb tools are the only
writers. Create each hunt with
`add_hunt(slug: <slug>, program: <ref>, asset: <candidate asset from the scout
receipt>)`: `hunt.asset` is the tested asset, bound pre-finding at
GateTest. Setting a hunt's asset later backfills linked findings that
have no asset yet and never overwrites a different stamped asset;
clearing it is refused.

### Recording stage state

Only the foreman records stage state: stage agents return a receipt and
do not record it. After verifying a receipt, run the matching command:

| Stage outcome / receipt | Foreman command |
|---|---|
| Hunt starts or resumes | `update_hunt(ref: <hunt>, set: ["state=open"])` |
| hunter hands off a candidate | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=poc"])` |
| poc `PASS` | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=poc_verified"])` |
| poc `NEGATIVE` | `update_hunt(ref: <hunt>, set: ["state=closed-negative"])` |
| poc `BLOCKED` / `NEEDS_APPROVAL` | `update_hunt(ref: <hunt>, set: ["state=blocked", "summary=<gate>"])` |
| video-review `PASS` | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=verified"])` |
| drafter packet written | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=draft"])` |
| critic `READY` | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=reportable"])` |
| user submits | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=submitted", "report_id=<id>", "submitted=<date>"])` |
| platform closes as duplicate | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=duplicate", "duplicate_of=<id>"])` |
| platform closes with no pay | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=informative"])` (or `not_applicable`) |
| platform pays | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=resolved", "payout=<amount>"])` |
| release fixes it | `update_finding(ref: <platform>/<handle>/<slug>, set: ["state=stale"])` |
| hunt ends positive / duplicate | `update_hunt(ref: <hunt>, set: ["state=closed-positive"])` (or `closed-duplicate`) |
| finding attached to its hunt | `update_hunt(ref: <hunt>, finding: <platform>/<handle>/<slug>)` |
| prior work recorded | `add_ledger_entry(target: <target>, verdict: "<finding|rejected|duplicate|provisional|partial|escalated|not_escalated>", reason: "<why>")` |

State values are the `zb` enums; a bad value is refused. Every `set` appends
an event to the program's event log in `store.db`. The finding ref in every
`update_finding` state change is the full `<platform>/<handle>/<slug>`, never a
bare slug; campaign budgets count a state change by that ref.

#### Close-out at a terminal transition

When a `set` above makes a finding terminal (`submitted`, `duplicate`,
`informative`, `not_applicable`, `resolved`, `stale`) or a hunt terminal
(`closed-positive`, `closed-negative`, `closed-duplicate`), the
foreman runs the scoped plan in the same close-out:
`plan_gc(finding: <finding>)` resp. `plan_gc(hunt: <hunt>)`.
`plan_gc` writes nothing; the close-out receipt records the plan's
per-category totals for that record.

Deletion comes later, after retention elapses (`gc.retention_days`,
14 days by default): configured categories are swept by
`zb gc sweep --approved-only`, or one approved batch at a time --
`zb gc sweep --category <category> --finding <finding> --dry-run`
first, then the same command without `--dry-run` after approval
(resp. `--hunt <hunt>`). Categories: `build`, `payload-work`,
`raw-video`, `review-media`, `scratch-temp`, `clone-worktree`,
`cache-build`.

Keep-list, never swept: `REPORT.md`, `POC.md`, `NOTES.md`, the evidence
zip, its `.sha256` sidecar and the payloads under `evidence/`,
`final.mp4`, and the text records and rounds `FORM.md`, `CRITIQUE.md`,
`REVIEW.md`, `takes.log`.

## Form and notes

`FORM.md` is the only form text. Its YAML front matter holds the platform
field values and is never pasted; the body below it is paste-ready,
self-contained, with no internal notes. @submit-report owns the template
(`templates/FORM.min.md`) and the rules (`DRAFT_GUIDELINES.md`);
@hackerone-report-format owns the HackerOne field mapping. `NOTES.md` is human-facing
only: the `Attack story` (written by the hunter), payout band with downside, severity justification, CWE alternatives,
counterarguments, the reason for any extra form section. Notes are never
pasted into the form.

## Before review

The evidence gate is owned by the agents, not restated here:

- hunter package and form: the `hunter` agent;
- PoC and rules: the `poc` agent;
- video: the `video-review` agent;
- adversarial review: the `critic` agent.

No item may be skipped. A missing item is a blocking defect.

## Notifications

Notify once per finding+round, gated by `check_finding(ref: <ref>, check: "notify")`
(post-PoC state, PoC PASS, latest video-review PASS, no prior notify for
the round — it names any blocker). The video-review contract it reads is
`.scratch/video/review/<round>/REVIEW.md` with a `Verdict: PASS` line
(keep it first), written by the video-review agent. Sequence: notify-check
-> call `discord-notify` -> `record_notify(ref: <ref>)`. A ping
that already left without a record is recovered with
`record_notify(ref: <ref>, sent: true, round: <round>)`: it skips
the gate, never double-records, and stops a resend. Never claim a
submission. Include the estimated band when known; when it is not
recorded locally, omit the band segment instead of sending a placeholder.

## Resume

`get_status()` shows open hunts, findings by state, blocked items and gate
checks due; `list_records(kind: "hunt", state: "open")` lists the open hunts. Continue from
the recorded state, not from memory: call `get_status()`, find the record, then
use the table in Recording stage state.
