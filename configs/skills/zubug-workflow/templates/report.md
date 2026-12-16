# Finding report template (generated)

`REPORT.md` is no longer agent-filled. The hunter records it with
`report_set(ref: <ref>, ...)` (a complete 8-field fingerprint is required on
first write) and `stages_generate(ref: <ref>)` renders
`.scratch/stages/10_HUNTER_REPORT.md` from the finding record plus the report
block. The view shape lives in the Rust renderers (`crates/core/src/stages.rs`);
`check_finding` warns B14 on drift. Judgment stays with the hunter:
what the fingerprint claims, which prior work is really closest, and what
the evidence actually shows.
