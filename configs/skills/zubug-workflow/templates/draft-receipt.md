# Draft packet receipt template (generated)

The draft receipt is a structured sub-object in the finding record, written
with `zb receipt set <ref> --guideline-score <passed>/<total>` (plus any
deviations/flags); `zb stages generate <ref>` renders
`.scratch/stages/60_DRAFTER_RECEIPT.md`. Computed fields (FORM pin
snapshot, lengths, attachment hashes, scan outcome) are captured at
receipt-write time, never hand-copied. `zb check finding` warns B18 on
drift or a stale pin; re-run `zb receipt set` to recapture.
