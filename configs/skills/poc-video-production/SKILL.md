---
name: poc-video-production
description: >-
  How a ZuBug PoC video is made and checked: the record contract, the visual
  style, the capture recipe on an isolated X display, the shared checklist,
  and the reusable scripts (record, frames, scan, fill check). Load before
  recording, re-recording or reviewing a PoC video. Used by poc-video and
  video-review.
  Triggers: record the PoC video, re-record, video rework, review the video,
  capture layout, panes, contact sheet, frame scan.
---

# PoC video production

One way to make the video, used by the agent that records it and the agent
that reviews it. The recording agent owns the delivery; this skill owns how.

## Steps

1. **Contract.** Copy `templates/record-contract.md` to
   `.scratch/video/CONTRACT.md` and fill it before any capture: FORM pin,
   panes and roles, cases, what each case must show, disclosures. Done when
   no field is empty.
2. **Plan.** Write `.scratch/video/plan.txt` for `scripts/record.sh` from the
   contract. `record.sh --check` must pass.
3. **Dry run.** `record.sh --dry-run` runs every step on the isolated display
   without recording and saves two stills. Read both. In a user review round,
   return the end still for approval before step 4.
4. **Record.** `record.sh` records, trims and writes `final.mp4`,
   `capture.log` and one line in `takes.log` at the `.scratch/video/`
   root, beside the round dirs.
5. **Verify.** Run `references/checklist.md` with the scripts. Any failure:
   discard the take, fix the plan, record again. No cuts, no speed-up.

## Files

| File | Holds |
|---|---|
| `references/style.md` | What the video looks like: panes, roles, prompts, case headers, pacing, readability, frame 0, budget. |
| `references/capture-recipe.md` | How to record: lab roles, display, plan format, choreography, encoding, preflight and cleanup. |
| `references/checklist.md` | Pre-record, post-record, content and delivery checks. Both agents use this one list. |
| `templates/record-contract.md` | The contract filled before capture. |
| `scripts/record.sh` | Display, panes, off-camera setup, scripted steps, capture, trim. |
| `scripts/frames.sh` | Exact frames at timestamps and a contact sheet. |
| `scripts/scan.sh` | OCR and forbidden-string scan of frames, file name and metadata. |
| `scripts/fillcheck.sh` | Fails when the panes leave part of the frame uncovered. |

Run a script in place:
`bash .agents/skills/poc-video-production/scripts/<name>.sh --help`.
Every script writes only to the output directory it is given.