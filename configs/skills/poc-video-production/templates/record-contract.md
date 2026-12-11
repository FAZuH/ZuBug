# Record contract: <finding>

Fill every field before capture. `record.sh` reads the plan, not this file;
the plan must match it.

- Finding:
- FORM pin (`<commit>`, or `<sha256>` when uncommitted):
- Video take (next line number in `takes.log`):
- Plan file: `.scratch/video/plan.txt`

## Panes

| Pane | Role | Account | Position | Shows |
|---|---|---|---|---|
| attacker | attacker | attacker | left | |
| victim | victim | victim | right | |

## Cases

| Case | Capability shown | On-screen events | Readback |
|---|---|---|---|
| 1 | | | |

## Off-camera setup

- <what runs before recording; disclosed in CAPTURE-NOTES.md>

## On-camera role boundary

- <container entry, service start as the victim>

## Props

- <helper process, mock server, and where it runs; or none>

## Disclosures

- Scripted input (record.sh).
- <harness, synthetic values, addresses>

## Acceptance

- Every case's readback visible for 3 s or more.
- Checklist (`references/checklist.md`) passes.