# Import: `zb import`

An operator migrates an old workspace into a `zb` store: `zb import policies` maps saved platform team JSON files into program records and `policy.md`, and `zb import records` replays a JSONL export of every record kind with its files and events. Both are idempotent and validate before writing.

## Sub-features

- `import-policies` reads every `*.json` file directly in a directory, maps each `team` object into a program record (state, name, offers_bounties, idv_required, paid_90d, scope, payout, policy) and writes `policy.md`; prints `<file>: created|updated|unchanged` or `<file>: error: ...`; exits 1 if any file failed.
- `import-records` validates every JSONL line first, writes nothing on any error, creates/updates records, copies allowed files, appends program events and links findings into hunts; prints per-kind, file and event counts.
- `import-records-idempotent` reports an identical rerun as unchanged and writes nothing.
- `import-records-dry-run` does full validation and prints the summary with `dry run: nothing written`.
- `import-records-conflict` aborts on a changed record or file without `--update`; `--update` refuses to clobber newer local writes unless `--force` is also given.
- `import-records-json` prints the summary as one JSON object with `dry_run`, `kinds`, `files`, `events`, `conflicts` and `warnings`.

## How to get to it (user POV)

- `zb import policies <dir> [--platform PLATFORM]` (default platform `hackerone`).
- `zb import records <file.jsonl> [--dry-run] [--update] [--force] [--src-root DIR] [--json]`.

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)` and `scripts/control-zb doctor "$RUN"` passes.
- All fixtures live under `$RUN/instance/import`; the run store starts empty.
- The policies bullets and the records bullets each start from a fresh run: the policies bullets create `hackerone/acme`, so running the records fixture in the same store would report a program conflict instead of `program: 1 created`. Use a second `RUN=$(scripts/control-zb new-run)` (and `doctor`) for the records bullets.

- **Policies create.** Write `$RUN/instance/import/policies/acme.json`:

```json
{"team":{"handle":"acme","name":"Acme","submission_state":"open","offers_bounties":true,"policy":"Only test accounts you own."}}
```

Run `scripts/control-zb zb "$RUN" -- import policies "$RUN/instance/import/policies" --platform hackerone`. Exit code `0`; stdout is `acme.json: created`. Read back with `scripts/control-zb mcp "$RUN" -- get_record '{"kind":"program","ref":"hackerone/acme"}'`: state `open`, name `Acme`, `offers_bounties: true`, `policy.source` is `import:acme.json`, and `programs/hackerone/acme/policy.md` exists with the policy text.

- **Policies idempotent and update.** Rerun the same command: exit `0`, stdout `acme.json: unchanged`. Change `name` to `Acme Two` and rerun: exit `0`, stdout `acme.json: updated`; `get_record` reads `Acme Two`.

- **Policies error.** In a separate directory `$RUN/instance/import/bad`, write `bad.json` with `{"data":{"team":null}}`. Run `scripts/control-zb zb "$RUN" -- import policies "$RUN/instance/import/bad"`. Exit code `1`; stdout has `bad.json: error:` and `no team object in data`. A directory with no `*.json` exits `1` with `no *.json files`.

- **Policies secret text.** In a fresh run, write `$RUN/instance/import/secret/acme.json` with `{"team":{"handle":"acme","name":"Acme","policy":"token ghp_FAKEfakeFAKE1234"}}`. Run `scripts/control-zb zb "$RUN" -- import policies "$RUN/instance/import/secret"`. Exit code `0`; stdout `acme.json: created`; `programs/hackerone/acme/policy.md` contains `ghp_FAKEfakeFAKE1234`; `scripts/control-zb zb "$RUN" -- doctor --json` exits `0` with `errors: []` (the policy file is skipped by the markdown scan).

- **Records fixture.** Create `$RUN/instance/import/src/acme/` with `policy.md` (`# Acme policy`), `FORM.md` (`form text`), `NOTES.md` (`# Notes`), `poc.txt` (`poc output`) and `old-report.md` (`old report`). Write `$RUN/instance/import/records.jsonl` with one JSON object per line:

```json
{"kind":"platform","record":{"id":"hackerone","name":"HackerOne"}}
{"kind":"vendor","record":{"id":"acme","name":"Acme","domains":["acme.com"],"programs":["hackerone/acme"]}}
{"kind":"program","record":{"platform":"hackerone","handle":"acme","name":"Acme","vendor":"acme","state":"open"},"events":[{"ts":"2025-01-01T00:00:00Z","event":"import"}],"files":{"policy.md":"acme/policy.md"}}
{"kind":"hunt","record":{"id":"lane1","date":"2025-01-02","program":"hackerone/acme","state":"open"}}
{"kind":"finding","record":{"id":"cache-poison","program":"hackerone/acme","title":"Cache poisoning","state":"verified","hunt":"lane1"},"files":{"FORM.md":"acme/FORM.md","NOTES.md":"acme/NOTES.md",".scratch/poc.txt":"acme/poc.txt"}}
{"kind":"ledger","record":{"ts":"2025-01-04T00:00:00Z","target":"acme/api","verdict":"finding","fingerprint":"TGT|COMP","ref":"hackerone/acme/cache-poison"}}
{"kind":"archive","files":{"old/report.md":"acme/old-report.md"}}
```

- **Records dry run.** Run `scripts/control-zb zb "$RUN" -- import records "$RUN/instance/import/records.jsonl" --src-root "$RUN/instance/import/src" --dry-run`. Exit code `0`; stdout has `platform: 1 created`, `vendor: 1 created`, `program: 1 created`, `hunt: 1 created`, `finding: 1 created`, `ledger: 1 created`, `files: 5 copied, 0 unchanged, 0 conflict`, `events: 2 appended, 0 unchanged` and `dry run: nothing written`. The store has no `platforms/`, `vendors/`, `hunts/` or `findings/` entries from this run.

- **Records apply.** Run the same command without `--dry-run`. Exit code `0`; the same counts print without the dry-run line. Read back: MCP `get_record` `kind: "platform"`, `ref: "hackerone"` and `kind: "vendor"`, `ref: "acme"` (platforms and vendors live in `store.db`, not JSON files), `programs/hackerone/acme/program.json` and `policy.md`, `hunts/2025-01-02-lane1/hunt.json` with `findings: ["hackerone/acme/cache-poison"]`, `findings/hackerone/acme/cache-poison/` with `FORM.md`, `NOTES.md` and `.scratch/poc.txt`, `archive/old/report.md`, and one ledger row. `zb doctor --json` exits `0` with `errors: []`.

- **Records idempotent.** Rerun the apply command: exit `0`; stdout has `0 created`, `files: 0 copied`, `events: 0 appended, 1 unchanged` (the program's `import` event is unchanged; the finding's creation event is not re-appended).

- **Records conflict and update.** Run `scripts/control-zb mcp "$RUN" -- update_program '{"ref":"acme","set":["name=Changed"]}'`, then rerun the apply command. Exit code `1`; stdout has `1 conflict` and stderr says the record differs from the store and names `--update`; `get_record` still reads `Changed`. Rerun with `--update`: exit `1`; stderr says local writes to `hackerone/acme` are newer and names `--force`; the store is unchanged. Rerun with `--update --force`: exit `0`; stdout has `program: 0 created, 1 updated`; `get_record` reads `Acme`.

- **Records invalid lines.** Write a JSONL file with a program missing `state`, a hunt with `state: "bogus"` and a line with `kind: "nope"`. Run `import records` on it: exit `1`; stderr reports every error with its line number and `nothing written`; the store is unchanged.

- **Records JSON.** Run `scripts/control-zb zb "$RUN" -- import records "$RUN/instance/import/records.jsonl" --src-root "$RUN/instance/import/src" --json`. Exit code `0`; stdout parses as JSON with `dry_run: false`, `kinds` counts, `files` (`copied`, `unchanged`, `conflict`), `events` (`appended`, `unchanged`), `conflicts: []` and `warnings: []`.

- **Proof.** Keep the `zb-NNN.log` files for every command, the fixture JSON/JSONL files, and the read-back `get_record` and `doctor --json` output.

## Gotchas

- `import policies` reads only `*.json` files directly in the directory (not subdirectories), sorted by name. A file may be `{"team": {...}}`, `{"data": {"team": {...}}}` or a bare team object; an empty or missing team object is an error. `--platform` defaults to `hackerone` and is validated as a path component.
- `import policies` maps `submission_state` through the HackerOne state table (`open`, `paused`, `closed`, `ineligible`, ...); an unknown state becomes `unknown`. `structured_scopes` becomes `scope` rows and derives `offers_bounties`; `bounty_table` becomes `payout`; `policy` writes `policy.md` with an `import:<file>` source header. The importer scans only the program record JSON through `store.write_record` (`refuse_secrets`); the `policy` text is written to `policy.md` by `atomic_write` with no secret scan, and `zb doctor` skips `programs/*/*/policy.md` in its markdown scan (`crates/cli/src/doctor.rs:722-726`), so a secret-looking token in the policy text is written and not flagged.
- `import records` validates all lines before writing anything: shape, schema, enums, refs to the store or an earlier line, and file sources. Write a program before its hunts and findings; forward refs to later lines are rejected. Any error reports every line's problem and writes nothing.
- Allowed file destinations are finding `FORM.md`, `NOTES.md`, `.scratch/**`; program `policy.md`, `notes.md`, `archive/**`; and archive entries anywhere under `<store>/archive/**`. A destination may not lead out of the record folder through a link, may not be `.gitignore` or in `.git`, and may not hold control characters, a `.zb-tmp-` name, a name over 200 bytes or a path over 1024 bytes. Sources that are symlinks, larger than 2 MB, binary or secret-looking are refused; copied files keep their source mtime.
- `--update` alone refuses to clobber a program whose store events are newer than the import file's newest event, or a file modified after the import file was written; `--force` is the explicit overwrite. Ledger rows dedup on `(fingerprint, ref)`; with `--update` a changed row is appended, never rewritten.
- A newly created finding appends its `finding_set` creation event, counted in `events.appended`; a finding with `hunt` set is linked into the hunt. `archive` entries are counted only under `files`, not under `kinds`.
- The summary's `files` counts are `copied`, `unchanged`, `conflict`; `events` are `appended`, `unchanged`. `--json` prints one object with the same data plus `conflicts` and `warnings` arrays.
