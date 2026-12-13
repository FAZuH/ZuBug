---
description: Pick the single best unsubmitted finding to review from the hunting host
---

Pick the single best finding to review from the hunting host's ZuBug store.

Candidates: unsubmitted (no report_id, no submitted date), PoC verified, with a video that passed video review.

Rank by, in order:
1. highest chance the program accepts it;
2. lowest chance it is a duplicate or out of scope;
3. highest estimated bounty.

For each candidate read the finding record (`zb finding show <ref>`), the latest .scratch/video/review/*/REVIEW.md, .scratch/critic/*/CRITIQUE.md and the payout band in NOTES.md. Pull the winner with `zb finding sync-setup <ref> --host <ssh-alias>` (+ `zb finding fetch-blobs <ref> --host <ssh-alias>` for untracked blobs).

Reply with the winner and why, one line per rejected candidate, and the pull path.
