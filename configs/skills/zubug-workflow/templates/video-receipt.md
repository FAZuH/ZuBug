# Video receipt template (generated)

The video receipt is a generated view of the structured video block in
the finding record: write the block with `set_video(ref: <ref>, fromFile: <file>)`
(`<file>`: in a server workspace a path relative to the finding directory),
complete it with `--duration-s/--frame-count` after recording, and render
with `render_stages(ref: <ref>)` (`.scratch/stages/40_VIDEO_RECEIPT.md`,
beside `40_VIDEO_SCRIPT.md` and `.scratch/video/video-commands.txt`).
Spec asserts live in `check_finding(check: "video")`; `check_finding` warns
B21 on drift. Capture-time facts (take count, cleanup checks) stay in
`CAPTURE-NOTES.md`, written by hand.
