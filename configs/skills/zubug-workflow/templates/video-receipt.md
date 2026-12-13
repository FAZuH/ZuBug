# Video receipt template (generated)

The video receipt is a generated view of the structured video block in
the finding record: write the block with `video_set(ref: <ref>, fromFile: <file>)`,
complete it with `--duration-s/--frame-count` after recording, and render
with `stages_generate(ref: <ref>)` (`.scratch/stages/40_VIDEO_RECEIPT.md`,
beside `40_VIDEO_SCRIPT.md` and `.scratch/video/video-commands.txt`).
Spec asserts live in `finding_video_check`; `check_finding` warns
B21 on drift. Capture-time facts (take count, cleanup checks) stay in
`CAPTURE-NOTES.md`, written by hand.
