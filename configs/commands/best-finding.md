---
description: Pick a finding to review from the hunting host with the finding review picker
---

Pick a finding to review from the hunting host's ZuBug store using the `review_findings` MCP tool and its interactive picker.

Query: $ARGUMENTS (optional; omit when empty).

Call `review_findings` with `query: "$ARGUMENTS"` when the query is non-empty (otherwise call it with no query). The tool lists unsubmitted ready findings ranked by severity score descending, payout band high descending, then ref ascending, with query tokens matched against id, title, program, state and severity label only. It is read-only and opens the interactive finding review view.

Never choose a finding for the user yourself and never replace the picker with your own text list. Let the user pick a card with Choose & review or refine with Look for more in the view.

- If the user says "look for more" (in the view or in chat), call `review_findings` again with the refined query they give (or no query to widen the search).
- When the user selects a ref (in the view or in chat), verify and read it with `get_record(kind: "finding", ref: <ref>)` and `read_artifact(ref: <ref>)` plus `read_artifact` for the latest `.scratch/video/review/*/REVIEW.md`, `.scratch/critic/*/CRITIQUE.md` and the payout band in `NOTES.md` as needed.
- In a server workspace (`zb file status` prints `server:`), run `zb file pull --finding <ref>`, work in the folder it names, and skip the next two steps.
- Check the finding directory for `.git` (`get_path` with `finding: <ref>` prints it). If `.git` is missing, run `zb finding git-init <ref>` in a shell.
- Ensure the saved credential exists for the server origin with `zb auth login --url <origin>` when the user has not logged in; then clone or pull with `zb finding sync-setup <ref>` (optional `--url`, defaults to `server.origin`) over the authenticated `/git/` endpoint. Untracked blobs are not synced.

Report the chosen finding and why, the setup/pull path (clone or fetch result), and any missing tools or blockers. Keep the flow read-only until the user selects a finding.
