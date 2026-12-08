---
name: finding-notify
description: >-
  Discord notification format for a fully verified bug-bounty finding. Use only
  when the finding is critic READY and above the configured payout gate.
  Triggers: finding notification, discord notify, notify the user of a verified
  finding, notification format.
---

# Finding notify

One verified finding, one message, five required fields plus optional Next. Send
with the `discord-notify` tool (`summary`, `title`, `message`, `color`).

Send only after the full pipeline passes: PoC PASS, video review PASS, drafter
packet complete, critic READY with zero blocking defects, and the payout band
above `payout_gate` from `zb config show`. Nothing earlier is notified.

## Template

Summary line (the notification text):

```
<score> <label> | <short finding>
```

Embed title:

```
<short finding>
```

Embed body:

```
- **Severity**: <score> <label> (CVSS <version>)
- **Band**: <payout band>
- **Finding**: <one-line defect and consequence>
- **Program**: <platform> `<slug>` (<open/paid state>)
- **Evidence**: `zb path --finding <ref>`
- **Next**: <optional; only when the user must act>
```

## Field rules

- **Severity**: score, label, and the CVSS version(s) recorded in the finding.
  Print both when the report has both: `7.1 High (CVSS 4.0; 3.1: 7.5)`. Never a
  bare score. Drop "estimated" once measured.
- **Band**: payout band, not a repeat of severity. `High; $5,000-$15,000`. A
  finding below the gate is not notified, so a below-gate label never appears
  in a sent message.
- **Finding**: one line, no trailing period. Name the defect and the consequence.
  The full technical title goes here; the embed title stays short.
- **Program**: platform, exact program slug in backticks, state.
  `HackerOne \`example-program\` (open, paid)`.
- **Evidence**: the `zb path --finding <ref>` command. No absolute paths, no
  session ids, no `.tmp` paths, no secrets.
- **Next**: omit when nothing is pending. When present, name the actor.
  `Your submit decision. No submission has been made.`
  Never phrase "submit" as an instruction to an agent.

## Do not send

- e2e verified but not yet through the pipeline
- PoC pending, failed, or blocked
- draft pending
- critic pending, or defects open
- provisional or below the payout gate
- negative or inconclusive hunts
- blocked on a human step

These stay in the store as hunt or finding state. A finding is notified once,
when it becomes ready. Do not send a provisional notification first.

## Color

| Severity | Hex |
|---|---|
| Critical | `0x8B0000` |
| High | `0xE74C3C` |
| Medium | `0xF39C12` |
| Low | `0x3498DB` |
| None | `0x95A5A6` |

## Example (synthetic)

### High

Summary: `7.1 High | path traversal in example-lib`

Title: `example-lib archive extraction escapes the target directory`

```
- **Severity**: 7.1 High (CVSS 4.0)
- **Band**: High; $5,000-$15,000
- **Finding**: Archive member names with ".." write outside the extraction root
- **Program**: HackerOne `example-program` (open, paid)
- **Evidence**: `zb path --finding example-program/example-finding`
- **Next**: Your submit decision. No submission has been made.
```

## Hard rules

- Never claim a submission occurred. The user performs every final Submit click.
- Notify only a critic READY finding above the gate.
- No pipeline-progress notifications and no provisional notifications.
- Use measured values. Omit an unknown field; never guess it.
- One notification per finding. Do not repeat the same message.
- No em dashes. Use a colon, comma, or parentheses.
