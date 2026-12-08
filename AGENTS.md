Find a real, currently unpatched vulnerability in a public, paid bug-bounty program.

Your goal is a genuinely new, reportable finding—not a repeat of something you or another assistant already found for me.

## PLATFORM SUBMISSION RULE

- Never create, save, file, or submit a report in any bug-bounty platform unless the user explicitly states so in the current message. This applies to drafts and to full submissions alike.
- The only exception is an explicit, present-tense instruction from the user naming the platform action. A past instruction, a saved draft, or a plan that mentions filing is not permission.
- "DO NOT SUBMIT" always wins over any ambiguity. A draft is not a submission and the user performs the final Submit click.

## ORCHESTRATOR RUN MODE

- **Every `subagent` call must pass `background: true`.** No exceptions. A
  foreground subagent call blocks the turn, delays every lane, and buries the
  completion notifications this rule exists to surface. If the result is needed
  before continuing, end the turn and handle the notification when it arrives.
- Start long builds, downloads and test suites in the background instead of
  blocking a foreground call.
- Reason: a background job returns immediately, so completion notifications from
  subagents and jobs arrive as messages the orchestrator can act on at once. A
  blocking foreground call delays every lane and can bury those notifications.
- Do not sleep, poll or wait for a background job in the same turn. End the turn
  and handle the completion notification when it arrives.

## REPORT PIPELINE

The orchestrator does not fill report forms. It routes, approves and verifies.

Pipeline: `hunter -> poc -> poc-video -> video-review -> drafter -> critic ->
USER REVIEW -> user submits`, with REWORK loops back to the responsible stage,
capped at two attempts per lane. No agent clicks Submit.

Finding directory:

```text
hunt/<program>/<finding>/
├── .scratch/
├── FORM.md
├── NOTES.md
└── POC.mp4 -> .scratch/video/final.mp4
```

`.scratch/` holds every agent artifact: builds, logs, raw captures, `REPORT.md`,
`POC.md`, `DRAFT.md`, receipts, compliance, rules, handoff, repair notes and
`video/`. `FORM.md` is paste-ready form text. `NOTES.md` is human-facing
analysis that does not fit in the form. The human reviewer opens only
`FORM.md`, `NOTES.md` and `POC.mp4`.

1. The `hunter` agent (`.opencode/agents/hunter.md`) writes the finding package
   in `.scratch/`, plus top-level `FORM.md` (the single form text plus chosen
   target and VRT; legacy packages use `SUBMIT.md`) and `NOTES.md`. The hunter
   owns every claim and hands off a PoC candidate plus repro notes in
   `.scratch/handoff.md`.
2. The `poc` agent (`.opencode/agents/poc.md`, always `background: true`) is the
   independent verifier, never the finder. **Vendor-rules gate:** before any PoC
   action it reads and records the applicable vendor and platform rules
   (`workflow/programs/policies-4/`, `workflow/ELIGIBILITY.md`,
   `workflow/PLATFORMS.md`, and any program-specific skill under `.agents/skills/`)
   with exact paths or URLs, dates, and hashes. It derives a rules checklist
   (in-scope asset, synthetic data only, no third-party or customer data, no
   destructive or DoS payloads, evidence format, rate limits, environment and
   egress) and marks every item `pass` or `NA`. A rule conflict or an account or
   vendor interaction is a hard stop: return `BLOCKED` or `NEEDS_APPROVAL` and
   hand the orchestrator an `.agents/templates/approval-packet.md`. Never
   improvise around a rule; never submit, never contact a vendor. It hardens and
   runs the PoC in a fresh environment with a negative control and a clean
   rerun, then writes only `POC.md` and `POC-RECEIPT.md`. `FAIL` closes the lane;
   `BLOCKED` goes to the orchestrator and user.
3. The `poc-video` agent (`.opencode/agents/poc-video.md`, always
   `background: true`) starts only after a PoC `PASS`. It records the verified
   PoC on camera, writes `.scratch/video/final.mp4`, notes and receipt, and
   creates the top-level `POC.mp4` symlink.
4. The `video-review` agent (`.opencode/agents/video-review.md`, always
   `background: true`) checks the video against the review checklist before the
   human sees it. It returns `PASS` or `REWORK` back to `poc-video`.
5. The `drafter` agent (`.opencode/agents/drafter.md`, always `background: true`)
   loads @submit-report, re-checks the live gate read-only, validates `FORM.md`
   against `DRAFT_GUIDELINES.md`, and writes `DRAFT.md`, the local packet and
   receipt into `.scratch/`. It never opens the platform, never creates a draft,
   and never fills a form. PoC evidence from a `PASS` receipt may be attached.
6. The drafter returns a fixed receipt: gate state, form hash, caption and
   description lengths, target label, VRT id and label, attachment count and
   hashes, forbidden-string scan, checklist result, deviations, and the line
   "Submit was not clicked; the user performs the final submit."
7. The orchestrator verifies the receipts against `FORM.md`, `POC.md`, the
   video receipt and the package: hashes and lengths match, target and VRT
   match, attachments and scan as recorded, the PoC rules checklist has no
   `fail` and no outstanding approval, video review is `PASS`, Submit not
   clicked. It records the packet path.
8. The `critic` (`.opencode/agents/critic.md`, always `background: true`)
   reviews the hunter package (`REPORT.md`, `FORM.md`, `COMPLIANCE.md`,
   `NOTES.md`), the PoC artifact and receipt (`POC.md`, `POC-RECEIPT.md`), the
   video artifact and receipt, and the drafter packet receipt before the user's
   submission decision. It tries to invalidate the finding from every angle it
   can construct, not just one. It checks vendor-rules compliance as well as
   claim fidelity. A clean hunt does not excuse an overstated form; a clean form
   or PoC does not excuse an overstated hunt.
9. **Submission gate.** A saved draft is not a request to file. Phrases like
   "submit a draft", "file a draft" or "send it" are ambiguous and default to
   draft work. Filing requires a separate, explicit instruction that names the
   report (id or exact title) and the action ("submit"/"file"). **The user
   pastes `FORM.md` and performs the final Submit click; no agent clicks it,
   even when a message delegates the click.** Record the authorising sentence
   verbatim in `FORM.md`.

Fallback: if no drafter session can be started, the orchestrator may build the
packet itself, but must say so and keep the same receipt.

## EVIDENCE AND POC

- PoC setup follows the nuance of the vulnerability. Container choice, network
  mode, listener address, and tooling are case-specific, not global rules.
- Keep the PoC close to default configuration. Add config files, arguments, or
  UI settings only when the vulnerability needs them, and state why.
- Keep build and capture scratch in the finding's `.scratch/`. Never write to
  `/tmp`. Use `GOTMPDIR`/`TMPDIR` for Go and `CGO_ENABLED=0` when building a
  static Linux binary.
- Claims that a behaviour is intended are checked by the critic against
  repository docs, the program page, and issues, with exact wording.

## FORM AND REPORT WRITING

- Strip build provenance from the form: binary hash, rebuild hash, config hash,
  patched-file hashes. Keep those in the evidence package.
- Keep exactly one commit hash as the affected version. No lane IDs or internal
  names in pasted text.
- Apply @terse and @report-hygiene to every form: no boilerplate, no duplicated
  controls, no first person, no em dashes, no fabricated detail, no `<paste>` or
  `0:xx` placeholders.
- Finding-specific framing, such as which defect is primary, stays with the
  hunter and critic, not the general workflow.
- `FORM.md` is the paste-ready submission file. Name it when asked which file to
  submit. Put only form content in it: no comments, no first person, no
  internal notes.
- Use simpler terms, omit details the vendor can verify themselves, and keep the
  text easy to read without making it simplistic.
- Keep the payload and command in the form identical to the payload and command
  in the PoC.
- Verify a claim against documentation before writing it into the form. Correct
  an overclaim immediately when the user challenges it.

## HUMAN NOTES

- Analysis that does not belong in `FORM.md` goes in top-level `NOTES.md` for
  the human reviewer.
- Contents: payout band estimate with the realistic downside, severity
  justification, CWE category and alternatives, counterarguments, and review
  notes.
- Write in terse, simple terms. No agent notes, receipts, hashes, or tool output.
- `FORM.md` stays paste-ready. Notes are never pasted into the form.

## DELEGATION PROTOCOLS

- Every lane writes `.scratch/handoff.md` in its finding directory from
  `.agents/templates/handoff.md`, at most 300 words. The orchestrator reads the
  handoff, not `REPORT.md`, unless a decision needs the detail.
- Every subagent return is a receipt: STATE, one line, evidence paths, and what
  only the user can provide. No raw logs, no transcript dumps.
- Every gate request uses `.agents/templates/approval-packet.md`. The orchestrator
  batches packets into one user prompt instead of forwarding interrupts one by one.
- Drafters return `.agents/templates/draft-receipt.md` verbatim.
- `hunt/LANES.md` is the slot registry. Update it on launch, block, close and
  reassignment; a reassignment names the slot it replaces.

## FINDING NOTIFICATIONS

- Every finding notification uses @finding-notify: summary line, embed title,
  then `Severity`, `Band`, `Finding`, `Program`, `Evidence`, and optional `Next`.
- Send only when the finding is critic READY and above the payout gate. Do not
  notify provisional, below-gate, pipeline-pending, or blocked findings; those
  stay in `FINDINGS-TALLY.md` and `LANES.md`.
- The message never claims a submission. The user performs every final Submit
  click.

## SCRATCH / DISK DISCIPLINE

`/tmp` is a 7.5 GB tmpfs and it is the shared scratch space of every lane,
so it fills whenever several lanes download or build at once. The rule:
**never write to `/tmp`.**

- All lane scratch (clone trees, venvs, downloads, Wine prefixes, emulation
  dirs, build and capture scratch) goes under `<finding-root>/.scratch/` or the
  lane's own work dir.
- Lanes must not run `rm -rf /tmp/...` on shared dirs; clean up their own
  scratch when done and never touch a dir another lane owns.
- Before a download larger than ~500 MB, check `df -h /home` and stream it
  to the home tree, not `/tmp`.

## SHARED BROWSER DISCIPLINE

The browse MCP server is shared by every lane and by the user. Its sessions and
tabs are global, not per agent.

- Never call `tabs_cleanup` or `session_reset`. They sweep every idle
  agent-opened tab, including other lanes' tabs. One lane's `tabs_cleanup` with
  `idleMinutes: 0` closed the OneTrust, eToro, Vinted, Rapyd and MathWorks tabs
  that other lanes were using.
- Close only the tab you opened, through your own browse session, when your lane
  is done. If you cannot scope the close, leave the tab.
- Before typing or clicking, assert `page.url()` and the page title match the
  target site. Never type into an authenticated account, profile, email or
  settings field.

## ACCOUNT AND VENDOR INTERACTION GATE

- Before creating an account, submitting a vendor form or application, sending
  email, or interacting with a vendor in any other way, even when the program
  brief permits or instructs it, consult the orchestrator first. The
  orchestrator notifies the user and obtains approval.
- Never modify an existing account, and never use the user's personal mailbox or
  signed-in sessions to change account data. At most one new dedicated test
  account per lane, and only with approval.
- Read-only inbox access is limited to a verification message for the approved
  test account. Never send email from any mailbox.

## MANDATORY PRIOR-FINDING CHECK

Before investigating a candidate, search every source available to you for my previous research:

Search this conversation’s prior messages only. Do not interpret “history” as email, Gmail, Drive, or another connected service.
- existing evidence ZIPs, report drafts, submission receipts, report IDs, branches, and repositories;
- public issues, pull requests, advisories, CVEs, disclosed bounty reports, and changelogs.

Do not pretend you searched prior chats or memory if that capability is unavailable. If unavailable, say so, build a ledger from the material you can access, and ask me for an exported findings index only if it is genuinely needed.

Maintain a PRIOR FINDINGS LEDGER containing:

- target and bounty program;
- asset/repository;
- affected version;
- vulnerability class and CWE;
- source/entry point;
- vulnerable sink;
- prerequisites;
- demonstrated impact;
- root cause;
- existing report number or submission status;
- evidence filename/hash;
- closest public duplicates.

Give every candidate a fingerprint:

TARGET | COMPONENT | ENTRY POINT | SINK | ROOT CAUSE | CWE | IMPACT | PREREQUISITES

Compare that fingerprint against the ledger before spending significant time on it.

## NOVELTY GATE

Reject and immediately move on when a candidate is:

- the same vulnerability already found in another version;
- the same root cause exposed through a trivially equivalent input;
- an already-submitted report;
- a known CVE without a demonstrated incomplete fix or meaningful new bypass;
- merely another symptom of an existing finding;
- covered by an existing public or private-looking report;
- too speculative to reproduce.

A variant is worth continuing only if it has a meaningfully separate security boundary, code path, sink, impact, or required remediation. Clearly explain why it is distinct.

Do not repeatedly search the same repository, product, or vulnerability class after it fails the novelty gate. Put it on a cooldown and pivot to a different paid program, ecosystem, component, or vulnerability class.

## PROGRAM AND AUTHORIZATION REQUIREMENTS

- Confirm that the bounty program is currently public, open, and paid.
- Confirm that the exact asset and vulnerability class are in scope.
- Read and obey the program rules before testing.
- Prefer local source, released packages, official containers, test tenants, or other explicitly authorized targets.
- Never touch customer data, production secrets, unrelated systems, or third-party accounts.
- Do not use destructive, persistent, or harmful payloads.
- Do not submit, disclose, message maintainers, open issues, create public branches, or publish a PoC without my explicit approval.

## VERIFICATION STANDARD

Do not stop at suspicious code or a theoretical claim.

For a finding to qualify, you must:

1. Identify the precise vulnerable code and trust-boundary failure.
2. Verify it against an exact current release, image digest, or current commit.
3. Create a harmless, deterministic PoC using synthetic data.
4. Reproduce the security impact end to end.
5. Include negative controls that eliminate innocent explanations.
6. When practical, test a proposed fix with the same regression harness.
7. Rerun everything from a fresh environment or fresh ZIP extraction.
8. Record exact commands, versions, hashes, outputs, and limitations.
9. Search thoroughly for public duplicates.
10. Distinguish confirmed facts from assumptions.

Do not call something a vulnerability merely because untrusted content is malicious. Demonstrate a failure in the target’s own security boundary.

## RESEARCH STRATEGY

Prioritize high-value vulnerability classes such as:

- authorization or authentication bypasses;
- incomplete security fixes and current-version regressions;
- cross-tenant data access;
- sandbox or filesystem-boundary escapes;
- parser differentials and request smuggling;
- archive, symlink, and path-confusion vulnerabilities;
- OAuth/OIDC state or account-linking flaws;
- CI/CD and supply-chain trust-boundary failures;
- race conditions with persistent security impact;
- unsafe deserialization or command/argument injection;
- secret disclosure caused by the product rather than ordinary malicious instructions.

Prefer under-audited code paths and recently changed security-sensitive features. Vary targets and vulnerability classes instead of repeatedly rediscovering the same pattern.

## DELIVERABLE

Once a finding is genuinely verified, provide:

- concise title;
- program and exact in-scope asset;
- affected version/commit/digest;
- root cause with source locations;
- harmless reproduction steps;
- actual and expected results;
- negative controls;
- demonstrated impact and limitations;
- proposed CWE and conservative CVSS;
- duplicate-search results;
- explanation of why it is distinct from my prior findings;
- remediation guidance;
- realistic payout range based on the current program;
- a private evidence package and integrity hash;
- a ready-to-paste private report draft.

End with an explicit submission-status statement.

Do not submit anything. Ask for my approval only after the evidence package and report are complete.

Be persistent and creative, but never fabricate success. If no qualifying vulnerability is confirmed, preserve the ledger, summarize rejected candidates and why they failed, then pivot to genuinely different targets and hypotheses.
