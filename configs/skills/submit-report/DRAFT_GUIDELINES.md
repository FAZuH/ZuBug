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
reproduce are that introduction: setup steps first, then the input, each
command block ending in `# expected:` and `# actual:` lines, and the
negative control as its own step. No separate test section. After the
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
  privilege not claimed. Omit it when nothing constrains a claim. Do not state
  that the reproduction is local or uses synthetic data when the steps already
  show the setup; that sentence is compliance noise. Naming a synthetic input
  or double where the steps use one is still mandatory, above.
- **Pin the sanitized copy.** When a verified driver is inlined after
  sanitizing internal markers (lane labels, logger names), pin and hash the
  sanitized copy as pasted, and verify against that copy. Sanitizing after
  the pin breaks every hash; re-pin first, then re-verify once.
- **Code at column 0.** Steps to reproduce put commands and heredocs at
  column 0 inside fenced blocks (no numbered-list indent), so a raw copy
  pastes and runs as-is.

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

Scan before saving:

```
rg -n "/home/|~/|hunt/|findings/|hunts/|\.scratch/|ZUBUG_DATA|{{ZUBUG_WORKSPACE}}|ses_|10\.[0-9]+\.[0-9]+\.[0-9]+|100\.(6[4-9]|7[0-9]|8[0-9]|9[0-9]|1[01][0-9]|12[0-7])\.[0-9]+\.[0-9]+|172\.(1[6-9]|2[0-9]|3[01])\.[0-9]+\.[0-9]+|192\.168\.[0-9]+\.[0-9]+|$USER" FORM.md
```

## 5. Test account

Only the program-issued alias. Never a personal mailbox, never a plus-address
of one, never a pre-existing account.

## 6. Target, VRT, severity

- These are front-matter keys in `FORM.md` (`target`, `weakness`, `cwe`,
  `severity`), never body sections.
- Target label matches the scope string exactly.
- VRT: the narrowest honest node. A parent is allowed when no leaf fits; state
  the mismatch. Never pick a node to raise or lower the badge.
- Score with `zb cvss score --vector <vector>` (CVSS 2.0, 3.0, 3.1, 4.0;
  version from the vector prefix, an explicit `--version` must match). It
  prints the canonical vector, numeric score and severity band as JSON.
  Never compute the score by nearest-rounding or by hand.
- CVSS 3.x uses the FIRST round-up, not nearest rounding: a raw score of
  8.708 is 8.8, not 8.7.
- A CVSS finding stores `severity_type` + `cvss_vector` in the finding
  record (`zb finding set <ref> severity_type=cvss-<version>
  cvss_vector=<vector>`); the FORM severity line is copied from
  `zb finding show` derived `severity_score`/`severity_band`, never
  hand-computed.
- A program asset-tier cap is expressed as environmental requirements
  (CR/IR/AR) on the matched asset in the vector, never by lowering the base
  score in the front matter.
- A user screenshot of the platform calculator or form is the source of
  truth for version, vector and score; accompanying garbled dictation is
  ignored. `zb cvss` output must match the screenshot; a mismatch is
  flagged, not smoothed over.
- Never lower the severity to match a program maximum or payout band. The
  computed severity goes in the front matter; the cap and the expected band
  are recorded in `NOTES.md` (the `report-stats` command owns that block).

## 7. Shape

Start from `templates/FORM.min.md`. It is a floor, not a schema:

- YAML front matter holds the platform's form fields (`target`, `asset`,
  `weakness`, `cwe`, `severity`, `title`). Drop a key the platform does
  not have; quote a value that contains `: `. The front matter is a
  reference for filling the fields and is never pasted.
- The body below the front matter is the pasted text, in this order:
  Summary, Description, Steps to reproduce, Suggested fix, Impact.
  Suggested fix is optional.
- Fit the content into those sections; do not rename them. A section is
  never called `How it works`: that content is the Description.
- An extra section only when no core section can carry the content. Write
  one line in `NOTES.md` saying why; never explain it in `FORM.md`.
- The body is paste-ready: no comments outside command blocks, no first
  person, no internal notes, no unreplaced placeholders.
- One vulnerability. Short: no AI filler, no restated scope, no marketing.
- The `title` names the artifact and the concrete effect, never the version.
  The affected version goes in the Summary `Affected version` line and in the
  Description.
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
- No video section. `POC.mp4` is an attachment.
- No duplicates paragraph. The duplicate search stays in
  `.scratch/REPORT.md`; the closest-match argument goes to `NOTES.md`.

## 8. Pre-save checklist

- [ ] Front matter filled; body sections from `FORM.min.md`, in order; any
      extra section has its reason in `NOTES.md`.
- [ ] Summary names the attacker, the victim system and the result.
- [ ] Title has no version; the limits paragraph (if any) states only
      claim-constraining caveats.
- [ ] No severity, test matrix, video or duplicates section in the body.
- [ ] Every test is introduced before it is referenced.
- [ ] Every impact sentence is demonstrated here or labeled.
- [ ] Repro commands and their output are inline or attached.
- [ ] No private paths, hosts, tenants, sessions, secrets, or personal email.
- [ ] Target matches the scope; VRT is the honest node.
- [ ] One vulnerability; within the platform length.
- [ ] Read once start to finish as a triager who cannot see your tree.
- [ ] Submit was not clicked; the user submits.
