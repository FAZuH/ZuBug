# PoC receipt template (generated)

`POC.md` and `POC-RECEIPT.md` are generated views of the structured poc
block in the finding record. Write the block with `zb poc set`, then refine it
with `zb poc section|checklist|verdict`; `zb stages generate <ref>` renders
`.scratch/stages/30_POC.md` and `.scratch/stages/30_POC_RECEIPT.md`. The
view shape lives in the Rust renderers; `zb check finding` warns B12 on
drift. The poc agent still returns its own STATE receipt line to the
orchestrator.
