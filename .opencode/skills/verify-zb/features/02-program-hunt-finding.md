# Program, hunt and finding

A user seeds a bug-bounty program, records that it pays bounties and what asset is in scope, opens a hunt against that asset, and files a finding under the hunt. This journey is the offline seed every later feature builds on; it needs no network and no policy fetch.

## Sub-features

- `program-add` registers the fictional `hackerone/acme` program.
- `program-set` records `offers_bounties=true` and a bounty scope row for `api.acme.com`.
- `hunt-add` opens hunt `lane1` against the program and asset.
- `finding-new` creates finding `cache-poison` linked to the hunt.
- `read-back` confirms every record from a second user-facing view (`show`, `path`, `doctor --json`).

## How to get to it (user POV)

- Run `zb program add hackerone/acme --name Acme --state open` in a terminal.
- Run `zb program set acme offers_bounties=true 'scope=[{"asset":"api.acme.com","bounty":true}]'`.
- Run `zb hunt add lane1 --program acme --asset api.acme.com`.
- Run `zb finding new hackerone/acme/cache-poison --title "Cache poisoning" --hunt lane1`.
- Run `zb program show acme`, `zb hunt show lane1`, `zb finding show cache-poison`, and `zb path --program acme` to read the records back.

## Driving it with scripts/control-zb

Preconditions:

- `RUN` comes from `RUN=$(scripts/control-zb new-run)`.
- `scripts/control-zb doctor "$RUN"` passes (which also initialises the run store).
- No program `acme`, hunt `lane1` or finding `cache-poison` exists in the run store yet.

- **Init.** Run `scripts/control-zb zb "$RUN" -- init`. Exit code `0`; stdout is the run store path (safe to rerun after `doctor`).
- **Add program.** Run `scripts/control-zb zb "$RUN" -- program add hackerone/acme --name Acme --state open`. Exit code `0`.
- **Set bounty and scope.** Run `scripts/control-zb zb "$RUN" -- program set acme offers_bounties=true 'scope=[{"asset":"api.acme.com","bounty":true}]'`. Exit code `0`. Keep the single quotes: the value is JSON and must reach `zb` intact.
- **Add hunt.** Run `scripts/control-zb zb "$RUN" -- hunt add lane1 --program acme --asset api.acme.com`. Exit code `0`.
- **New finding.** Run `scripts/control-zb zb "$RUN" -- finding new hackerone/acme/cache-poison --title "Cache poisoning" --hunt lane1`. Exit code `0`.
- **Read the program back.** Run `scripts/control-zb zb "$RUN" -- program show acme`. Exit code `0`; JSON shows platform `hackerone`, handle `acme`, state `open`, `offers_bounties: true`, and a `scope` row with asset `api.acme.com` and `bounty: true`.
- **Read hunt and finding back.** Run `scripts/control-zb zb "$RUN" -- hunt show lane1` and `scripts/control-zb zb "$RUN" -- finding show cache-poison`. Exit code `0` each; the hunt names program `acme` and asset `api.acme.com`, and the finding names program `hackerone/acme`, title `Cache poisoning` and hunt `lane1`.
- **Paths resolve.** Run `scripts/control-zb zb "$RUN" -- path --program acme`, `scripts/control-zb zb "$RUN" -- path --hunt lane1` and `scripts/control-zb zb "$RUN" -- path --finding cache-poison`. Exit code `0` each; each prints a directory under `<run>/instance/store`.
- **Doctor still clean.** Run `scripts/control-zb zb "$RUN" -- doctor --json`. Exit code `0`; `errors` is `[]`. Warnings about the missing `policy.md` and the unrecorded payout band are expected on this seed.
- **Proof.** The `zb-NNN.log` evidence files show every seed command with exit code `0`, plus the read-back commands and their JSON.

## Gotchas

- This seed has no policy snapshot and no payout band, by design: it is the pure-CLI state. `gate check` on it returns `BLOCKED` exit 2 (feature 03), and `doctor` warns about the missing `policy.md`. Neither is a failure of this journey; do not add a `policy fetch` (network) to make them go away.
- Bare handles (`acme`, `lane1`, `cache-poison`) resolve only when unique. In a store with two programs sharing a handle, bare refs are an error listing candidates; use the full `platform/handle` ref. This run store starts empty, so bare refs are safe here.
- `finding new` also initialises a git repo inside the finding directory (whitelist `.gitignore`) and needs `git` on `PATH`; without git it warns and still creates the finding. `zb` never commits.
- The `scope=[...]` value is parsed as JSON because it is valid JSON; an unquoted or re-wrapped variant changes the record. Replay the command literally.
- `program set` appends a timestamped event to the program's `events.jsonl` on every call, so two runs of the same seed do not produce byte-identical stores. Assert fields, not whole files.
