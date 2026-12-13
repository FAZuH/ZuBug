# Finding report template (generated)

`REPORT.md` is no longer agent-filled. The hunter records it with
`zb report set <ref> ...` (a complete 8-field fingerprint is required on
first write) and `zb stages generate <ref>` renders
`.scratch/stages/10_HUNTER_REPORT.md` from the finding record plus the report
block. The view shape lives in the Rust renderers (`tools/zb/src/stages.rs`);
`zb check finding` warns B14 on drift. Judgment stays with the hunter:
what the fingerprint claims, which prior work is really closest, and what
the evidence actually shows.
