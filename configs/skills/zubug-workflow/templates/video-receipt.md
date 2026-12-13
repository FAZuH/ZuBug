# Video receipt template (generated)

The video receipt is a generated view of the structured video block in
the finding record: write the block with `zb video set <ref> --from-file <file>`,
complete it with `--duration-s/--frame-count` after recording, and render
with `zb stages generate <ref>` (`.scratch/stages/40_VIDEO_RECEIPT.md`,
beside `40_VIDEO_SCRIPT.md` and `.scratch/video/video-commands.txt`).
Spec asserts live in `zb finding video-check`; `zb check finding` warns
B21 on drift. Capture-time facts (take count, cleanup checks) stay in
`CAPTURE-NOTES.md`, written by hand.
