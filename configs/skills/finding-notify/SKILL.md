---
name: finding-notify
description: >-
  Discord notification for a bug-bounty finding through the discord-notify
  plugin tool. Call only when a finding has satisfied the full pipeline up to
  the PoC video: PoC PASS and video-review PASS, ready for the drafter/user
  decision. Pass one finding object; never hand-build the message format,
  colors or mentions.
  Triggers: finding notification, discord notify, notify the user of a verified
  finding, notification format.
---

# Finding notify

Call the `discord-notify` tool with ONE argument, `finding`, an object with
the fields below. The plugin builds the message: a plain-text line
`<score> <Severity> (CVSS <ver>) | <band payout range> | <Platform>/<handle> (<state>)`
(the plain line carries the payout range only; the plugin strips a leading
band label such as `High;` there to avoid duplicating the severity),
an embed with severity color (critical dark red, high red, medium yellow, low
green), fields Severity/Band/Finding/Program/Evidence/Next (Next only
when `next_step` is passed), footer
"OpenCode Agent", username "ZuBug", and no mentions or pings.

Never hand-build the format, colors, username or mentions. Pass plain values
in the `finding` object only; omit an unknown optional field, never guess it.

## Trigger rule (load-bearing)

Call `discord-notify` ONLY when a finding has satisfied the full pipeline up
to the PoC video: PoC PASS and video-review PASS (ready for the drafter/user
decision).

- Once per finding at that point. Never re-send for the same finding+round.
- Never for provisional, PoC-only or draft findings, and never for any
  earlier-stage finding (PoC pending/failed/blocked, video pending/failed,
  draft-only, or other pipeline-progress state).

## The finding object

| Field | Required | Value |
|---|---|---|
| `title` | required | The finding title: one line naming the defect and the consequence. |
| `summary` | required | Measured impact in one line: what the defect lets an attacker do, as measured in the run. No trailing period. |
| `severity` | required | One of `critical`, `high`, `medium`, `low`, `info`. The plugin derives the embed color from this value (critical dark red, high red, medium yellow, low green). |
| `id` | optional | Finding slug/ref for this finding. |
| `score` | optional | CVSS score as a number, e.g. `7.1`. Omit when not measured. |
| `cvss_version` | optional | CVSS version the score used, e.g. `4.0` or `3.1`. Record which version was used. |
| `vector` | optional | CVSS vector string for the score, when recorded. |
| `band` | optional | Payout band, not a repeat of severity, e.g. `High; $5,000-$15,000`. |
| `platform` | optional | Platform name, e.g. `HackerOne`. Plain value, no markdown decoration (link built by plugin). |
| `handle` | optional | Exact program handle/slug. Plain value, no backticks. |
| `program_state` | optional | Program state, e.g. `open, paid`. |
| `evidence` | optional | The `zb path --finding <ref>` command. No absolute paths, no session ids, no temporary paths, no secrets. |
| `next_step` | optional | Include ONLY for a specific, non-obvious action the user must take before submitting (e.g. a required verification step, missing evidence to attach, an ambiguous scope/eligibility call, a deadline or policy exception to acknowledge). OMIT when the next step is obvious (e.g. generic "review before submitting" / "your submit decision"); if in doubt, omit. Never phrase "submit" as an instruction to an agent. |

Field guidance that still applies, adapted to the object:

- **Severity**: pass `severity` plus measured `score`, `cvss_version` and
  `vector` when recorded. Never a bare score implying a severity the record
  does not support. Drop "estimated" once measured.
- **Band**: the payout band from the record, not a repeat of severity.
- **Finding**: `summary` packs the measured impact into one line; `title`
  names the defect and consequence. Keep both free of filler.
- **Program**: `platform`, `handle` and `program_state` as plain values.
  The plugin linkifies the platform to the actual program URL in the
  embed Program field only, when the platform has a known pattern
  (HackerOne: `hackerone.com/<handle>`, Bugcrowd: `bugcrowd.com/<handle>`),
  rendering `[<Platform>](<program url>) <handle> (<state>)` there. The
  plain-text line stays unlinked plain text (it is what phone
  notifications show); other platforms render plain everywhere.
- **Evidence**: the `zb path --finding <ref>` command only.
- **Next**: omit-if-obvious, include-only-if-unusual-action-required.
  Omit `next_step` for the obvious case (generic "review before
  submitting" / "your submit decision"); the plugin then renders no Next
  field. Include it only when a specific, non-obvious action is required
  of the user first, e.g. "Verify the test-account email change before
  submitting." or "Acknowledge the program's policy exception deadline
  before submitting." If in doubt, omit.

## Example (synthetic)

Pass this one object as the `finding` argument (`vector` omitted: not
recorded; `next_step` omitted: the next step is the obvious submit decision):

```json
{
  "title": "example-lib archive extraction escapes the target directory",
  "id": "example-finding",
  "severity": "high",
  "score": 7.1,
  "cvss_version": "4.0",
  "band": "High; $5,000-$15,000",
  "platform": "HackerOne",
  "handle": "example-program",
  "program_state": "open, paid",
  "summary": "Archive member names with \"..\" write outside the extraction root",
  "evidence": "zb path --finding example-program/example-finding"
}
```

The plugin renders this as the plain-text line `7.1 High (CVSS 4.0) |
$5,000-$15,000 | HackerOne/example-program (open, paid)` plus the embed (its Program field linkifies HackerOne)
(Severity/Band/Finding/Program/Evidence, no Next field because `next_step`
is omitted, footer "OpenCode Agent",
username "ZuBug", no mentions or pings).

## Hard rules

- Never claim a submission occurred. The user performs every final Submit click.
- One call per finding at the trigger point above; never re-send for the same
  finding+round.
- No pipeline-progress notifications and no provisional notifications.
- Use measured values. Omit an unknown field; never guess it.
- `next_step`: omit if obvious, include only if a specific, non-obvious
  user action is required (see **Next** above).
- Never hand-format the message: no custom color, username, mentions or
  plain-text line from the agent. The plugin derives color from `severity`,
  posts as "ZuBug", and sends no pings.
- No em dashes. Use a colon, comma, or parentheses.
