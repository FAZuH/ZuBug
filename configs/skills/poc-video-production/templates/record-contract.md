# Record contract template (generated)

The contract is no longer hand-filled. `zb video set` records panes,
cases, off-camera setup, boundary step, props, disclosures and scripted
exceptions in the finding record (FORM pin captured at write time);
`zb stages generate <ref>` renders the human script
`.scratch/stages/40_VIDEO_SCRIPT.md` and the machine plan
`.scratch/video/video-commands.txt`, which `zb video record` executes
unchanged. Run `zb video record --check` on the generated plan before
capture.
The shapes live in the Rust renderers (`tools/zb/src/stages.rs`).
