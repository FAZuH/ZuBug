# Draft packet receipt template (generated)

The draft receipt is a structured sub-object in the finding record, written
with `set_receipt(ref: <ref>, guidelineScore: "<passed>/<total>")` (plus any
deviations/flags); `render_stages(ref: <ref>)` renders
`.scratch/stages/60_DRAFTER_RECEIPT.md`. Computed fields (FORM pin
snapshot, lengths, attachment hashes, scan outcome) are captured at
receipt-write time, never hand-copied. `check_finding` warns B18 on
drift or a stale pin; re-run `set_receipt` to recapture.
