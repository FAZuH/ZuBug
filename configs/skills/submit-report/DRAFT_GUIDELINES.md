# Draft guidelines: submission text

Binding for the `hunter` who writes `FORM.md` and the `drafter` who validates
it. The triager reads only the form text and the attachments. Anything else
does not exist for them.

## 0. Hard stop

- The user always clicks Submit. No agent clicks it, ever, even when a task
  says to. The drafter returns `Refused: the user performs the final submit.`
- The drafter never edits the package. Defects go back to the hunter.

## 1. Introduce every test before referring to it

Never write "in this test", "the test", "our harness", "the PoC", or "the
payload" before the reader has been told what the test was. The first mention
carries:

- artifact and version, with hash;
- environment (OS/runtime, local or hosted, synthetic or real);
- what was configured;
- exact input;
- observed output;
- the negative control and its output.

In `FORM.md` the Summary's `Affected version` line and the Steps to
reproduce are that introduction (setup first, then the input); step shape
is linted by `check_finding` (B7). No separate test section. After the
steps, "in that run" is allowed.

If the vendor brief forbids disclosing the setup, give the minimum that makes
the sentence intelligible ("a local harness against `<artifact>` `<version>`
with a synthetic input") and omit the rest. If even that is forbidden, delete
the reference and state the limitation. Never allude to a test the reader
cannot see.

This is not "remove all hunt details". Keep what the reader needs to
understand or reproduce, sanitized. Remove what only identifies your lab.

## 2. The form text is self-contained

- Every claim is supported by text in the description, a command in the
  reproduction section, or an attachment.
- No "see the package", no `REPORT.md`, no store paths, no internal IDs.
- The triager cannot run your tree. Inline the commands and the trimmed output,
  or attach a minimal bundle.

## 3. Evidence over argument

- The Impact section is demonstrated by the run in the report, not argued from
  reading the code.
- Mark each link of a chain: demonstrated, documented, or assumed. A chain that
  needs an undemonstrated link cannot carry the Impact section. Demonstrate it,
  or lower the claim to what the run showed. Exception: a challenged
  stand-in-only demonstration follows the challenged-stand-in rule below
  (attempt the real chain first; lower the claim only under its conditions).
- Name synthetic inputs and doubles ("in-process `track()` double"). Never claim
  the server-side effect a double did not exercise.
- **Stand-in cap.** When a harness-defined double (a synthetic class, stub
  service, or seeded state sitting where the real component would) is what
  triggers the effect, the run proves only that the sink reaches what the
  harness loaded. Claim only that demonstrated reach, labelled as such. An
  execution or impact claim needs the real component exercised, or a
  documented public chain whose version applicability the run verified.
- **Challenged stand-in.** When a disproof pass or the user challenges a
  stand-in-only demonstration, attempt the real chain first. Disclose-only /
  lower-the-claim is acceptable only after a genuine reproduction attempt
  fails, or when the user explicitly accepts disclosure-only. The receipt
  (`DRAFT-RECEIPT.md` or the video receipt) states which path was taken and
  what the attempt showed. This does not force reproduction of genuinely
  unavailable components: the documented-chain rule above stands.
- **Bypass conditions.** When a condition selects a safe alternate path (an
  optional component present, a configuration branch, an alternate handler),
  the Description states the condition, which configuration the run used, and
  the `file:line` evidence.
- **Limits paragraph.** It states only what constrains a claim: what was not
  run, a prerequisite not shown, a condition that changes the result, a
  privilege not claimed. Omit it when nothing constrains a claim (local-
  reproduction boilerplate is linted as B2). Naming a synthetic input
  or double where the steps use one is still mandatory, above.
- **Pin the sanitized copy.** When a verified driver is inlined after
  sanitizing internal markers (task numbers, agent names, logger names), pin and hash the
  sanitized copy as pasted, and verify against that copy. Sanitizing after
  the pin breaks every hash; re-pin first, then re-verify once.

**Failure mode: argued text.** A real code path plus an argued impact is a
false positive. If the Impact section needs "documented but not demonstrated",
the submission is not ready.

## 4. No private lab details

Forbidden in the form text and every attachment member:

- absolute paths (`/home/...`, `~/...`), repo paths (`hunt/...`,
  `findings/...`, `hunts/...`, `.scratch/...`), store paths
  (`$ZUBUG_DATA`, `{{ZUBUG_WORKSPACE}}`);
- machine hostnames, container names, private/VPN IPs (e.g. tailnet/CGNAT);
- tenant subdomains you own, except the program-issued test account;
- session ids (`ses_...`), internal report ids, internal URLs;
- tokens, cookies, keys, personal email addresses.

Use placeholders: `<artifact>`, `<host>`, `<account>`, `<path>`.
`check_finding` scans the form and attachments for the categories
above (B8); fix every hit before saving.

## 5. Test account

Only the program-issued alias. Never a personal mailbox, never a plus-address
of one, never a pre-existing account.

## 6. Target, VRT, severity

- These are front-matter keys in `FORM.md` (`target`, `weakness`, `cwe`,
  `severity`), never body sections.
- `target` is the scope row that covers the tested asset (@zubug-scope), as the
  program writes it.
- VRT (Bugcrowd only): the narrowest honest node. A parent is allowed
  when no leaf fits; state the mismatch. Never pick a node to raise or lower
  the badge.
- Score with `score_cvss(vector: <vector>)` (prints the canonical
  vector, score and band); CVSS 3.x uses the FIRST round-up (8.708 is
  8.8, not 8.7). Never hand-compute: a CVSS finding stores
  `severity_type` + `cvss_vector`, and `check_finding` compares the
  FORM severity line against the derived score/band (B1).
- A program asset-tier cap is expressed as environmental requirements
  (CR/IR/AR) on the matched asset in the vector, never by lowering the base
  score in the front matter.
- A user screenshot of the platform calculator or form is the source of
  truth for version, vector and score; accompanying garbled dictation is
  ignored. `score_cvss` output must match the screenshot; a mismatch is
  flagged, not smoothed over.
- Never lower the severity to match a program maximum or payout band. The
  computed severity goes in the front matter; the cap and the expected band
  are recorded in `NOTES.md` (the `report-stats` command owns that block).

## 7. Shape

Start from `templates/FORM.min.md`. It is a floor, not a schema:

- Front-matter keys: `target`, `asset`, `weakness`, `cwe`, `severity` and
  `title` are required; `platform` is optional.
- Shape mechanics are linted by `check_finding`: front-matter keys
  and placeholders, title rules, section order and banned sections, step
  shape, diagram placement and the Impact bullet cap (B5/B6/B7). Start
  from `templates/FORM.min.md` as a floor, run the check, and justify any
  warning with one `- B<n>: <reason>` bullet under `## Lint justifications`
  in `NOTES.md` (an extra section's reason lives there too, never in
  `FORM.md`). The front matter is never pasted.
- One vulnerability. Short: no AI filler, no restated scope, no marketing.
- The `title` still names the artifact and the concrete effect in
  judgment (never the version; the affected version goes in the Summary
  `Affected version` line and in the Description).
- Plain capability wording: on first use, replace internal topology or jargon
  nouns with what the actor can do, or define the term in the same sentence.
  Made-up pair: "write access to the build namespace" becomes "can write the
  build's queue data". Test: a reader who knows the product but not the lab
  can paraphrase who acts, on what, with whose rights.
- At most one diagram in the body, inside Summary after the roles paragraph,
  and no second diagram elsewhere in the form. The NOTES.md Attack story
  keeps its own diagram; the no-duplicate rule is inside `FORM.md`.

### Summary roles

The Summary makes the roles unambiguous without a separate block:

- Name each role once: the attacker, the victim system, and the operator or
  service when it is a separate party.
- Attacker: what it is authenticated as, what permission it already has
  (name the role the project ships when one grants it), and what it
  controls.
- Victim system: which component is privileged, what it does for the
  attacker, and with whose rights.
- Direction: say whether the attacker can reach the privileged component
  directly or not.
- Result: where the attacker reads the output.

Example (made up): "An attacker with the project's built-in `editor` role
can set the import URL on one object. The attacker cannot reach the internal
network. The sync service reads that URL, fetches it with its own network
access and file permissions, and stores the response on the object. The
attacker reads the response back from the object."

### Not in the form

- No severity section in the body. The value is the `severity` front-matter
  key; the CVSS rationale goes to `NOTES.md`.
- No test or evidence matrix. The evidence zip and the `# expected:` /
  `# actual:` lines carry it.
- No video section. `POC.mp4` is an attachment: `attachments/POC.mp4` is
  required where the program allows attachments.
- No duplicates paragraph. The duplicate search stays in the generated
  report view; the closest-match argument goes to `NOTES.md`.

## 8. Pre-save checklist

- [ ] `check_finding(ref: <ref>)` clean, or every warning justified by a
      `NOTES.md` bullet (the lint owns front matter, section shape, step
      shape, private-detail scan and severity consistency).
- [ ] Summary names the attacker, the victim system and the result.
- [ ] The limits paragraph (if any) states only claim-constraining caveats.
- [ ] No severity, test matrix, video or duplicates section in the body
      (B6 bans them; judgment still decides what belongs instead).
- [ ] Every test is introduced before it is referenced.
- [ ] Every impact sentence is demonstrated here or labeled.
- [ ] Repro commands and their output are inline or attached.
- [ ] `attachments/POC.mp4` is present, or the program forbids attachments.
- [ ] No private paths, hosts, tenants, sessions, secrets, or personal email.
- [ ] Target matches the scope; on Bugcrowd, VRT is the honest node.
- [ ] One vulnerability; within the platform length.
- [ ] Read once start to finish as a triager who cannot see your tree.
- [ ] Submit was not clicked; the user submits.
