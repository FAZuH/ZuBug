# Evidence and report checklist

Use the PoC section from the `poc` stage; use the rest once the finding reaches
`reportable` (`WORKFLOW.md`). Every item must be true before asking the user to
submit.

## Finding
- [ ] Concise title.
- [ ] Program and exact in-scope asset (from ledger/SCOPE.md).
- [ ] Affected version, commit, or image digest.
- [ ] Root cause with `file:line` and the trust boundary that fails.
- [ ] Prerequisites (role, account, configuration).
- [ ] Demonstrated impact, stated conservatively.

## Reproduction
- [ ] Harmless, deterministic PoC on a fresh instance.
- [ ] Exact commands, payloads, and versions recorded.
- [ ] Actual vs expected output captured.
- [ ] Negative control: same steps without the precondition fail.
- [ ] Regression harness for the proposed fix, when practical.
- [ ] Re-run from a fresh container or fresh extraction.

## Proof of concept (independent verification)
- [ ] An independent `poc` verifier ran it; the finder did not verify their own PoC.
- [ ] Applicable vendor and platform rules read and recorded with exact paths or URLs, dates, and sha256.
- [ ] Rules checklist derived and every item `pass` or `NA`: in-scope asset, synthetic data only, no third-party or customer data, no destructive/persistent/DoS payloads, evidence format, rate limits, environment and egress.
- [ ] No rule conflict and no account or vendor interaction; any conflict returned `BLOCKED` or `NEEDS_APPROVAL` and went through an approval packet.
- [ ] Deterministic PoC hardened from the hunter's repro notes and run in a fresh environment (container, local checkout, or dedicated test tenant).
- [ ] Negative control: a fixed build, patched version, or alternate tenant shows no fault.
- [ ] Re-run from a clean state with identical output.
- [ ] Tier A (commands, pinned version/digest, crash or sanitizer signature, control, fresh rerun, hashes) or tier B (request sequence, auth state, expected vs observed, control, fresh rerun); otherwise `needs_validation`.
- [ ] `POC.md` and `POC-RECEIPT.md` written into `.scratch/`; receipt verdict `PASS`.
- [ ] Nothing submitted, no platform draft, no vendor contact.

## Video (after PoC PASS)
- [ ] Real screen capture, not a render or edited composite.
- [ ] Plain screen: no title card, no overlaid description.
- [ ] All panes open before frame one; container entry or session setup typed on camera.
- [ ] Attacker and victim roles named; attacker commands pasted; payload and job named.
- [ ] Payload and command identical to `FORM.md`.
- [ ] No internal IDs, lane names, private IPs, home paths, session IDs, or credentials.
- [ ] Scripted keystrokes disclosed in `.scratch/video/NOTES.md`.
- [ ] `video-review` returned `PASS` in `.scratch/video/REVIEW.md`.
- [ ] `.scratch/video/final.mp4`, receipt, and top-level `POC.mp4` symlink present; symlink resolves.

## Eligibility
- [ ] Not fixed on the project's development branches.
- [ ] No exact match in git log, changelog, GitHub issues, CVE, or disclosed
      reports. This search cannot clear a private report.
- [ ] Component history checked: repeated same-shape gaps in one component mean
      a new gap is assumed claimed until its boundary or impact differs.
- [ ] In scope for the exact asset and vulnerability class.
- [ ] No out-of-scope element (DoS, brute force, boolean-only SSRF, CLI,
      third-party plugin, privileged-role-by-design).

## Review
- [ ] `critic` returned READY and the verdict is in `CRITIQUE.md`.
- [ ] No global negative ("no issue covers this") without naming what was searched.

## Package
- [ ] Private evidence ZIP under `.scratch/evidence/` with logs, commands, screenshots.
- [ ] `sha256sum` recorded next to the ZIP.
- [ ] `FORM.md` at the finding top level, paste-ready, no comments or internal notes.
- [ ] `NOTES.md` at the finding top level: band estimate with downside, severity justification, CWE category and alternatives, counterarguments, review notes. No hashes, receipts, or tool output.
- [ ] Report draft in plain English, no exaggeration.
- [ ] Proposed CWE and conservative CVSS.
- [ ] Realistic payout range from the program page.
- [ ] Distinctness statement against prior findings (ledger).
- [ ] Remediation guidance.
- [ ] Submission status line: `NOT SUBMITTED`.

## Commands
```
zip -r evidence/<slug>.zip <files>
sha256sum evidence/<slug>.zip | tee evidence/<slug>.sha256
```
