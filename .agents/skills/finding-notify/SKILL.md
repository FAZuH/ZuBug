---
name: finding-notify
description: >-
  Discord notification format for a fully verified bug-bounty finding. Use only
  when the finding is critic READY and above the payout gate. Triggers: finding
  notification, discord notify, notify the user of a counted finding,
  notification format.
---

# Finding notify

One counted finding, one message, five required fields plus optional Next. Send
with the `discord-notify` tool (`summary`, `title`, `message`, `color`).

Send only after the full pipeline passes: PoC PASS, draft complete, critic READY
with zero blocking defects, and the payout band above the gate. Nothing earlier
is notified.

## Template

Summary line (the notification text):

```
<score> <label> | counted <n>/10 | <short finding>
```

Embed title:

```
<W8-id>: <short finding>
```

Embed body:

```
- **Severity**: <score> <label> (CVSS 3.1)
- **Band**: <payout band>
- **Finding**: <one-line defect and consequence>
- **Program**: <platform> `<slug>` (<open/paid state>)
- **Evidence**: `<repo-relative package path>`
- **Next**: <optional; only when the user must act>
```

## Field rules

- **Severity**: score, label, CVSS version. `7.1 High (CVSS 3.1)`. Never a bare
  score. Drop "estimated" once measured.
- **Band**: payout band, not a repeat of severity. `High; $5,000-$15,000`. A
  finding below the gate is not notified, so `Below High+ gate` never appears in
  a sent message.
- **Finding**: one line, no trailing period. Name the defect and the consequence.
  The full technical title goes here; the embed title stays short.
- **Program**: platform, exact program slug in backticks, state.
  `HackerOne \`gitlab\` (open, paid)`.
- **Evidence**: one repo-relative package path in backticks. No absolute paths,
  no session ids, no `.tmp` paths, no secrets.
- **Next**: omit when nothing is pending. When present, name the actor.
  `Your submit decision. No submission has been made.`
  Never phrase "submit" as an instruction to an agent.

## Do not send

- e2e verified but not yet through the pipeline
- PoC pending, failed, or blocked
- draft pending
- critic pending, or defects open
- provisional or below the payout gate
- negative or inconclusive lanes
- blocked on a human step

These stay in `FINDINGS-TALLY.md` and `LANES.md` only. A finding is notified
once, when it becomes counted. Do not send a provisional notification first.

## Color

| Severity | Hex |
|---|---|
| Critical | `0x8B0000` |
| High | `0xE74C3C` |
| Medium | `0xF39C12` |

## Example

### Counted High

Summary: `7.1 High | counted 5/10 | GitLab Runner masked-secret disclosure`

Title: `W8-481: GitLab Runner masked-secret disclosure`

```
- **Severity**: 7.1 High (CVSS 3.1)
- **Band**: High; $5,000-$15,000
- **Finding**: Reverted guard plus one-level expansion leaks a masked CI secret into the service container environment
- **Program**: HackerOne `gitlab` (open, paid)
- **Evidence**: `hunt/h1-wave8/W8-481/`
- **Next**: Your submit decision. No submission has been made.
```

## Hard rules

- Never claim a submission occurred. The user performs every final Submit click.
- Notify only a counted finding: critic READY and above the payout gate.
- No pipeline-progress notifications and no provisional notifications.
- Use measured values. Omit an unknown field; never guess it.
- One notification per counted finding. Do not repeat the same message.
- No em dashes. Use a colon, comma, or parentheses.
