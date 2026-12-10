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

Template:

```
Setup: <artifact> <version> (<hash>) on <environment>; <configuration>.
Input: <exact synthetic payload>.
Observed: <exact output or state change>.
Control: <same run without the payload> produced <output>.
```

After that, "in that run" is allowed.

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
  or lower the claim to what the run showed.
- Name synthetic inputs and doubles ("in-process `track()` double"). Never claim
  the server-side effect a double did not exercise.
- Local-only reproduction goes in Limits, plainly.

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
rg -n "/home/|~/|hunt/|findings/|hunts/|\.scratch/|ZUBUG_DATA|{{ZUBUG_WORKSPACE}}|ses_|10\.|100\.64\.|172\.(1[6-9]|2[0-9]|3[01])\.|192\.168\.|$USER" FORM.md
```

## 5. Test account

Only the program-issued alias. Never a personal mailbox, never a plus-address
of one, never a pre-existing account.

## 6. Target, VRT, severity

- Target label matches the scope string exactly.
- VRT: the narrowest honest node. A parent is allowed when no leaf fits; state
  the mismatch. Never pick a node to raise or lower the badge.
- Severity follows the platform calculator on the version the form uses.

## 7. Shape

- One vulnerability.
- The platform template sections, in order.
- Short. No AI filler, no restated scope, no marketing.
- Caption names the artifact, the version, and the concrete effect.

## 8. Pre-save checklist

- [ ] Every test is introduced before it is referenced.
- [ ] Every impact sentence is demonstrated here or labeled.
- [ ] Repro commands and their output are inline or attached.
- [ ] No private paths, hosts, tenants, sessions, secrets, or personal email.
- [ ] Target matches the scope; VRT is the honest node.
- [ ] One vulnerability; within the platform length.
- [ ] Read once start to finish as a triager who cannot see your tree.
- [ ] Submit was not clicked; the user submits.
