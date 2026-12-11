# Checklist

One list for both agents. `poc-video` runs it before delivery and records the
results in `CAPTURE-NOTES.md`; `video-review` runs it again and marks each item
pass, fail or NA with evidence (a timestamp or a frame path). Any fail blocks
`PASS`. NA needs a reason.

Run each script from the workspace, with the path written out: a shell
variable in its place does not match the permission rule. `<v>` is the
finding's `.scratch/video` directory as an absolute path.

## Pre-record

- [ ] `CONTRACT.md` filled; every case names the on-screen event it must
      show and ends in a readback.
- [ ] FORM pin recorded in the contract (@zubug-workflow "Finding history").
- [ ] `bash .agents/skills/poc-video-production/scripts/record.sh --check <v>/plan.txt` passes; panes and roles match
      the contract.
- [ ] Dry run done; both stills read (frame 0 and the end).
- [ ] In a user review round: the user accepted the dry-run still.
- [ ] Synthetic values only; neutral job and file names.

## Post-record

- [ ] `ffprobe`: 1920x1080, 15 fps, H.264, yuv420p, no audio, 20-60 s,
      under 10 MB; frame count = duration x 15.
- [ ] Full decode: `ffmpeg -v error -i <v>/final.mp4 -f null -` prints
      nothing.
- [ ] `bash .agents/skills/poc-video-production/scripts/frames.sh <v>/final.mp4 <out> --sheet 6 <t>...`: the contact
      sheet and an exact frame at each case readback, each one read.
- [ ] `bash .agents/skills/poc-video-production/scripts/scan.sh <v>/final.mp4 <out> --patterns <file>`:
      no hit. On `OCR: skipped`, mark NA with that reason, never pass, and
      read the sheet and readback frames for identifiers.
- [ ] `bash .agents/skills/poc-video-production/scripts/fillcheck.sh <v>/final.mp4 <out>`: pass.
- [ ] Duration and frame count match the receipt; trim matches
      `capture.log`.
- [ ] Thumbnail: the frame that shows the whole chain.
- [ ] Cleanup checks recorded (capture-recipe "Cleanup").

## Content

- [ ] Real screen capture, not a render.
- [ ] All panes present and clean at frame 0, each with its role prompt.
- [ ] The role-boundary step is on camera; other setup is disclosed.
- [ ] Every command runs in the pane of the role that runs it.
- [ ] No pane without a role; prompt labels match the roles.
- [ ] Plain screen: no title card, overlay or caption.
- [ ] File output ends on its own line; the next prompt is not glued to it.
- [ ] Long commands are readable `\` continuations, not wrapped lines.
- [ ] Commands and payloads match `FORM.md` at the pinned version.
- [ ] No internal ID, lane name, hostname, home path, session ID or
      credential in frames, file name or metadata.

## Delivery

- [ ] `final.mp4`, `CAPTURE-NOTES.md` (disclosures: harness, scripted input,
      off-camera setup, addresses), `RECEIPT.md`.
- [ ] `POC.mp4 -> .scratch/video/final.mp4`, relative, resolves.

## When FORM.md changed after the pin

Diff `FORM.md` against the pin. Rework only when a command, payload or
output shown in the video changed. A wording-only change keeps the video;
record the new pin in the review.