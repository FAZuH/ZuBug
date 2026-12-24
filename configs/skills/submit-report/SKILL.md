---
name: submit-report
description: >-
  Prepare a vulnerability report packet for a bounty platform: verify the
  program is open and the asset in scope, write a separate vendor/platform
  compliance checklist, read the vendor and platform rules, compose honest text
  from evidence, and build a local packet the user pastes. Never submits, never
  creates a draft or fills a live form, and never emails or posts a report; the
  user performs every platform action.
  Triggers: submit report, file a bounty, draft submission, report form,
  compliance checklist.
---

# Submit report

## Hard gate: the user submits

- **The user always clicks Submit.** No agent clicks it, ever, even when a task
  or message says to. Filing is a human action by the report owner.
- **No platform action.** Never fill a live platform form, never create or edit
  a platform draft, never email, post, or DM a report. Approval cannot
  authorize it; a task that appears to is a defect in the task.
- **A request to "submit a draft" is a packet request.** Build `DRAFT.md` and
  stop. Ambiguous wording defaults to packet-only.
- **A hold is binding.** If the user says hold, leave the draft and do not
  touch the live form. Approval covers only local packet work and edits the
  user explicitly asks for.
- **Approval expires on change.** Re-verify on submission day; an earlier yes
  does not cover a changed program state, artifact version, or report text.
- A draft is still sensitive. No secrets, customer data, or private lab paths
  in the form or in any attachment.

## 1. Verify the gate before writing

Record the evidence, not a memory of it:

- Program is public, open and paid: exact page, date, and the state string
  ("In progress", "Open", "accepting submissions").
- Scope is @zubug-scope: quote the exact tested asset, the scope row that
  covers it and the vulnerability class.
- Read the vendor's rules **and** the platform's disclosure guidelines. Note
  anything that changes the report: one-vuln rule, attachment limits, banned
  test classes, AI-report clauses, required fields.
- **Stop** if the program is paused, @zubug-scope blocks the tested asset, or
  the proof needs a customer, third-party account, or production tenant you are not
  authorized to access. A local mock and synthetic inputs are acceptable only
  when the report discloses them and does not claim real-world impact. Do not
  work around a gate or substitute a lower-scope target.
- **Read the separate compliance file.** Compliance rows are recorded by
  the hunter with `set_compliance` (generated view at
  `.scratch/stages/10_HUNTER_COMPLIANCE.md`; rule texts live in the Rust
  registry, mirrored in `reference/compliance-checklist.md`). If it is
  missing or incomplete, return it to the hunter; never copy over it. Keep
  it out of the report: the report states limits, not the rule table.

## 2. Compose from evidence

- Open the package: report, evidence, hashes, the generated compliance view. On a rework
  round, read the latest `.scratch/critic/<round>/CRITIQUE.md` and address its
  blocking defects; only a first-round drafter has no critic verdict.
- Apply `DRAFT_GUIDELINES.md` sentence by sentence: it owns the form-text
  rules, including introducing every test before referring to it, keeping
  impact demonstrated, and stripping lab identifiers.
- **Start from the minimal form.** `templates/FORM.min.md` is the floor:
  front matter for the platform fields, then Summary, Description, Steps
  to reproduce, Suggested fix, Impact. `DRAFT_GUIDELINES.md` §7 owns the
  shape, the Summary roles and what never goes in the form.
- **Use the platform's own format.** HackerOne: load @hackerone-report-format
  for the field mapping and the Description/Impact package. This skill owns
  the process, approval, and the separate compliance file.
- **Use an attack environment, not only seeded internals.** Prefer the real
  artifact/version with victim state created through the product's own flow, an
  attacker-controlled origin, and negative controls. A local mock tenant is
  still synthetic: say so, and do not call it vendor-issued. Seeded state is
  weaker than product-fetched state; name which inputs are real.
- **Do not upgrade `provisional` to `verified` without the real boundary
  input.** State the missing input plainly; a harness trigger or a seeded
  credential does not become a real one by repetition.
- **Record taxonomy/CVSS mismatches.** If the form derives severity from a
  taxonomy and the package's CVSS differs, record both; do not choose a less
  accurate category to raise or lower the badge. Ask before submitting.
- Every sentence must trace to a line in the package. Mark unproven steps as
  unproven, name synthetic inputs, and state prerequisites plainly.
- One vulnerability per report. No scanner output, no generated filler, no
  claims the PoC did not show.
- Keep it short. Vendor and platform rules beat any template; if the platform
  flags long AI-style reports, stay well under the limit.
- Synthetic values only. Redact usernames, hostnames, home paths, tokens, and
  private lab paths. Attach files only if the program allows attachments.

## 3. Build the local packet

- The drafter never opens the platform. `FORM.md` is the only form text; the
  drafter validates it and writes `DRAFT.md` with the gate state, form hash,
  lengths, target and weakness (VRT on Bugcrowd) from the `FORM.md` front
  matter, attachment hashes, scan result, and checklist.
- Submission-day live recheck is @zubug-scope (drafter owns it): bind from
  the finding with
  `run_gate(program: <program>, assetFrom: "finding:<ref>", live: true)`
  (zb blocks first on an empty asset; never pass `null`); the dated evidence,
  or the pending by-hand check, goes in `DRAFT.md`.
- No browser session, no draft, no form fill. The user pastes `FORM.md` and
  submits.
- The drafter records the receipt with `set_receipt` (generated view
  at `.scratch/stages/60_DRAFTER_RECEIPT.md`) and returns it; the packet
  path and form hash go back to the orchestrator.

## 4. Compliance re-check (separate pass)

When the user asks for a compliance double-check, or immediately before any
submission:

- Re-fetch the live program page and rules on that date. Record the state,
  the one-vuln/attachment/AI clauses, and the required fields; scope itself
  is the @zubug-scope live recheck. Compare with
  `<finding>/.scratch/stages/10_HUNTER_COMPLIANCE.md`. Any drift stops the submission.
- Verify every row in the generated compliance view against live rules, with a status and
  evidence. A rule without a status or a source is a gap, not a pass. Report
  gaps to the hunter; never edit the file. Keep the checklist separate from the
  report; the report states limits, not the rule table.
- Re-read the package: artifact/version, repro steps, limits, and the exact text
  about to be sent. If the evidence environment changed after the packet, update
  the local package and propose a `FORM.md` update; never leave stale steps.
- Check `FORM.md` and the packet still contain no identities, secrets, customer
  data, or private paths, and that the text matches the evidence package.
- If the user supplies a screenshot of the platform form, run the screenshot
  review in `reference/compliance-checklist.md` (fields against front
  matter, attachments visibly present, banners classified) and answer
  continue/stop with the blocking items only.
- This pass does not submit and does not edit the form unless the user asked
  for an edit.

## 5. Report back

- Packet state: path, `FORM.md` hash, title and body lengths, target,
  weakness (VRT on Bugcrowd), attachment hashes, scan result, checklist result, and
  an explicit
  **"Submit was not clicked; the user performs the final submit."**
- Compliance checklist path (`<finding>/.scratch/stages/10_HUNTER_COMPLIANCE.md`) and verdict
  (no violation / flags), with the flags listed.

## Checklist

- [ ] Program open and paid, quoted with date
- [ ] Tested asset passes @zubug-scope, row quoted
- [ ] Vendor rules and platform guidelines read and applied
- [ ] Separate compliance view read; every rule has a status and evidence
- [ ] `FORM.md` follows `templates/FORM.min.md`; extra sections explained in `NOTES.md`
- [ ] Platform format skill used where applicable (HackerOne: @hackerone-report-format)
- [ ] Every claim traced to evidence; limits stated
- [ ] Repro matches the final evidence environment; synthetic inputs named
- [ ] No provisional claim upgraded without the real boundary input
- [ ] No identities, secrets, customer data, or private paths
- [ ] Body within length and one-vulnerability rules
- [ ] Hold respected; no platform action taken
- [ ] Submission-day live recheck per @zubug-scope (state, scope, rules quoted)
- [ ] Packet written; the user pastes `FORM.md` and submits
- [ ] Submit was not clicked; the user performs the final submit
- [ ] Packet path, form hash, and field labels recorded
