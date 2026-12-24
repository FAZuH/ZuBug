# Record contract template (generated)

The contract is no longer hand-filled. `set_video` records panes,
cases, off-camera setup, boundary step, props, disclosures and scripted
exceptions in the finding record (FORM pin captured at write time);
it renders the human script
`.scratch/stages/40_VIDEO_SCRIPT.md` and the machine plan
`.scratch/video/video-commands.txt`, which `zb video record` executes
unchanged. Run `zb video record --check` on the generated plan before
capture.
A case's on-camera events are `run`, `run-fail` (a command that must fail),
`send` or `pause` lines (capture-recipe "Plan file").
The shapes live in the Rust renderers (`crates/core/src/stages.rs`).
