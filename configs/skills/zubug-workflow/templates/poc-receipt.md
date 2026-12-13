# PoC receipt template (generated)

`POC.md` and `POC-RECEIPT.md` are generated views of the structured poc
block in the finding record. Write the block with `poc_set`, then refine it
with `poc_section`, `poc_checklist` or `poc_verdict`; `stages_generate(ref: <ref>)` renders
`.scratch/stages/30_POC.md` and `.scratch/stages/30_POC_RECEIPT.md`. The
view shape lives in the Rust renderers; `check_finding` warns B12 on
drift. The poc agent still returns its own STATE receipt line to the
orchestrator.
