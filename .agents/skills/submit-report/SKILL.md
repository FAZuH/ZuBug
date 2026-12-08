---
name: submit-report
description: >-
  Draft or file a vulnerability report on a bounty platform: verify the program
  is open and the asset in scope, write a separate vendor/platform compliance
  checklist, read the vendor and platform rules, compose honest text from
  evidence, and build a local submission packet the user pastes. Never
  submits, never creates a draft, and never emails or publishes without
  explicit approval for that exact report; the user always performs the final
  submit.
  Triggers: submit report, file a bounty, draft submission, fill the report
  form, compliance checklist.
---

# Submit report

## Hard gate: approval

- **The user always clicks Submit.** No agent clicks it, ever, even when a task
  or message says to. Filing is a human action by the report owner.
- **Packet-only by default.** Never click Submit / Submit Report / Send, and
  never email, post, or DM a report, without explicit user approval naming
  that report. Approval does not carry to another finding, program, or version.
- **A request to "submit a draft" is a packet request.** Build `DRAFT.md` and
  stop. Filing needs a separate instruction that names this report and the
  action; ambiguous wording defaults to packet-only.
- **A saved draft is not approval, and a hold is binding.** If the user says
  hold, leave the draft, do not submit, and do not edit the live form beyond
  what was asked. A general "yes" to a plan that includes building evidence is
  not approval to submit; approval must name the report and the action.
- **Approval expires on change.** Re-verify on submission day; an earlier yes
  does not cover a changed program state, artifact version, or report text.
- A draft is still sensitive. No secrets, customer data, or private lab paths
  in the form or in any attachment.

## 1. Verify the gate before writing

Record the evidence, not a memory of it:

- Program is public, open and paid: exact page, date, and the state string
  ("In progress", "Open", "accepting submissions").
- The exact asset and vulnerability class are in scope: quote the scope line.
- Read the vendor's rules **and** the platform's disclosure guidelines. Note
  anything that changes the report: one-vuln rule, attachment limits, banned
  test classes, AI-report clauses, required fields.
- **Stop** if the program is paused, the asset is out of scope, or the proof
  needs a customer, third-party account, or production tenant you are not
  authorized to access. A local mock and synthetic inputs are acceptable only
  when the report discloses them and does not claim real-world impact. Do not
  work around a gate or substitute a lower-scope target.
- **Write the checklist as a separate file.** Copy
  `reference/compliance-checklist.md` to `<finding>/COMPLIANCE.md`; one row per
  vendor and platform rule with PASS / FLAG / N/A, evidence, and the date
  checked. Keep it out of the report: the report states limits, not the rule
  table.

## 2. Compose from evidence

- Open the package: report, evidence, hashes, `COMPLIANCE.md`, and the critic
  verdict.
- Apply `DRAFT_GUIDELINES.md` sentence by sentence: introduce every test before
  referring to it, keep impact demonstrated, strip lab identifiers.
- **Use the platform's own format.** HackerOne: load @hackerone-report-format
  for the Description/Impact package. Vercel: @vercel-bugbounty-reporting. This
  skill owns the process, approval, and the separate compliance file.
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

- The drafter never opens the platform. The hunter's `FORM.md` (legacy:
  `SUBMIT.md`) is the only form text; the drafter validates it and writes
  `DRAFT.md` with the gate state, form hash, lengths, target, VRT, attachment
  hashes, scan result, and checklist.
- Re-check the gate read-only with `curl`; record the URL and the exact state
  string.
- No browser session, no draft, no form fill. The user pastes `FORM.md` and
  submits.
- If the user later asks for the form to be filled, that is a separate task
  with its own explicit instruction; it still never includes Submit.

## 4. Compliance re-check (separate pass)

When the user asks for a compliance double-check, or immediately before any
submission:

- Re-fetch the live program page and rules on that date. Record the state, the
  exact scope line, the one-vuln/attachment/AI clauses, and the required fields;
  compare them with `<finding>/COMPLIANCE.md`. Any drift stops the submission.
- Update every row in `COMPLIANCE.md` with a status and evidence. A rule without
  a status or a source is a gap, not a pass. Keep the checklist separate from the
  report; the report states limits, not the rule table.
- Re-read the package: artifact/version, repro steps, limits, and the exact text
  about to be sent. If the evidence environment changed after the packet, update
  the local package and propose a `FORM.md` update; never leave stale steps.
- Check `FORM.md` and the packet still contain no identities, secrets, customer
  data, or private paths, and that the text matches the evidence package.
- This pass does not submit and does not edit the form unless the user asked
  for an edit.

## 5. Report back

- Packet state: path, `FORM.md` hash, caption and description lengths, target,
  VRT, attachment hashes, scan result, checklist result, and an explicit
  **"Submit was not clicked; the user performs the final submit."**
- Compliance checklist path (`<finding>/COMPLIANCE.md`) and verdict
  (no violation / flags), with the flags listed.
- Register the reviewer session in the artifact's session registry so the next
  pass resumes instead of respawning.

## Checklist

- [ ] Program open and paid, quoted with date
- [ ] Asset and class in scope, quoted
- [ ] Vendor rules and platform guidelines read and applied
- [ ] Separate `COMPLIANCE.md` written; every rule has a status and evidence
- [ ] Platform format skill used where applicable (HackerOne: @hackerone-report-format)
- [ ] Every claim traced to evidence; limits stated
- [ ] Repro matches the final evidence environment; synthetic inputs named
- [ ] No provisional claim upgraded without the real boundary input
- [ ] No identities, secrets, customer data, or private paths
- [ ] Body within length and one-vulnerability rules
- [ ] Hold respected; approval names this report and action
- [ ] Compliance re-check on submission day (state, scope, rules quoted)
- [ ] Packet written; the user pastes `FORM.md` and submits
- [ ] Submit was not clicked; the user performs the final submit
- [ ] Packet path, form hash, and field labels recorded
