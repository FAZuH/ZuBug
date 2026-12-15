# Gate check

Before investing in a proof of concept, a user asks `zb gate check` whether a program is open, pays bounties, covers the target asset, and has a fresh policy snapshot. The gate answers `PASS` (exit 0), `BLOCKED` (exit 2) or `RULED_OUT` (exit 3), and, once bound-asset resolution succeeds, records the verdict on the program either way (bound-mode refusals record nothing; see Gotchas).

## Sub-features

- `gate-blocked-pure-cli` returns `BLOCKED` exit 2 with reason `no policy snapshot` on the offline CLI seed.
- `gate-records-verdict` writes the verdict (`gate.state`, `gate.checked_at`, a `gate_check` event) even when blocked, after bound-asset resolution succeeds.
- `gate-pass-seeded` returns `PASS` exit 0 once a policy snapshot and matching `policy` metadata are seeded.

## How to get to it (user POV)

- Run `zb gate check acme --asset api.acme.com` in a terminal (add `--json` for machine-readable output).
- Read the verdict back with `zb program show acme` (`gate.state`, `gate.checked_at`); the `gate_check` event itself is appended to the SQLite `events` table in `store.db`.

## Driving it with scripts/control-zb

Preconditions:

- The feature 02 seed completed in the same `RUN`: program `acme` is `open` with `offers_bounties=true` and a bounty scope row for `api.acme.com`. If that seed is missing, this journey fails at the first bullet; run feature 02 first; do not weaken the journey.

- **Blocked on the pure-CLI seed.** Run `scripts/control-zb zb "$RUN" -- gate check acme --asset api.acme.com --json`. Exit code is `2` and stdout JSON has `result: "BLOCKED"` with a reason containing `no policy snapshot`. Exit 2 here is the expected proof, not a harness failure; note the shell may stop under `set -e`, so run it standalone.
- **Verdict recorded.** Run `scripts/control-zb zb "$RUN" -- program show acme`. Exit code `0`; the record now has `gate.state: "blocked"` and a `gate.checked_at` timestamp. The latest `gate_check` event in the SQLite `events` table in `store.db` (program `hackerone/acme`) carries `data.result: "BLOCKED"`.
- **Seed a policy snapshot.** Write the snapshot file inside the run store: `printf '# Policy\n' > "$RUN/instance/store/programs/hackerone/acme/policy.md"`. Compute its recorded hash the way `zb` normalizes the body (CRLF folds to LF and one trailing newline is stripped, so the hash is over `# Policy`): `SHA_CMD=$(command -v sha256sum >/dev/null 2>&1 && echo sha256sum || echo 'shasum -a 256')`, then `SHA=$(printf '# Policy' | $SHA_CMD | cut -d' ' -f1)` (unquoted `$SHA_CMD` is intentional: it carries the `shasum -a 256` flags; the hashed input is exactly the bytes `# Policy`, matching the file after `zb` strips its one trailing newline), and `FETCHED=$(date -u +%Y-%m-%dT%H:%M:%SZ)`.
- **Record the snapshot metadata.** Run `scripts/control-zb zb "$RUN" -- program set acme "policy={\"fetched_at\":\"$FETCHED\",\"source\":\"seed\",\"sha256\":\"$SHA\"}"`. Exit code `0`.
- **Pass.** Run `scripts/control-zb zb "$RUN" -- gate check acme --asset api.acme.com --json`. Exit code `0` and stdout JSON has `result: "PASS"` with no blocking reasons. `program show acme` now reports `gate.state: "pass"`.
- **Proof.** The evidence logs show the exit-2 `BLOCKED` call, its JSON, the recorded verdict read-back, and the exit-0 `PASS` call. Both exits are evidence; only the missing first one or a wrong verdict fails this journey.

## Gotchas

- A pure-CLI seed can never `PASS`: the gate requires both `policy.md` under the program dir and `policy` metadata (`fetched_at` and `sha256`; `source` recorded only, see the next bullet) on the record. Live `policy fetch` is excluded offline (the stubbed fake-`curl` journey in feature 02 is its offline stand-in); seeding the two files by hand, as above, is the other offline stand-in, and the snapshot shape matches what `tests/part1.rs` seeds.
- Policy reasons partition: if `policy.md` is missing OR `policy.fetched_at` is falsy, the only policy reason is `no policy snapshot`: no hash or age reasons follow, even when a recorded `sha256` is present or mismatched. Hash reasons appear only after the file is present and `fetched_at` parses. An unparseable `fetched_at` blocks separately with `invalid policy fetched_at: ...` and still no hash reasons. A future `fetched_at` parses and passes the age check (its age is negative, so it never exceeds the max); hash checks still apply.
- The recorded `sha256` must match the snapshot body after normalization (frontmatter `sha256:` lines, when present, must match too). A hash over the file bytes including the trailing newline mismatches and blocks with a hash reason, not a pass. `policy.source` is never read by the gate (recorded metadata only); `fetched_at` and `sha256` are the load-bearing fields.
- A snapshot older than the max age (30 days by default) blocks; the age check runs only in the parses-ok branch above (a future `fetched_at` passes it). Use a fresh `FETCHED` timestamp in the seeded journey.
- Despite the name, `gate check` mutates the program record and appends a `gate_check` event on every call that gets past bound-asset resolution, including `BLOCKED` calls. Bound-mode failures refuse BEFORE load/record: `--asset-from` resolution failures (missing ref, wrong program, empty/null asset, or an explicit `--asset` disagreeing with the bound asset) are command errors with no gate record and no `gate_check` event, not a recorded `BLOCKED`. `On every call` holds only after resolution succeeds. Assert the recorded state; do not expect the store to be unchanged.
- An `ineligible` program short-circuits to `RULED_OUT` exit 3 without checking policy or scope, but only after `--asset-from` resolution (a bound-mode refusal on an ineligible program still errors before any record). The reason text comes from the latest `ruled_out` event in the SQLite `events` table in `store.db` (read newest first), falling back to the literal `(no reason recorded)` when no such event carries a reason; the `ruled_out` gate state and a `gate_check` event are still recorded. That path needs its own seeded ineligible program; it is not part of the `acme` journey above.
- Derivation trap: the gate reads the stored `offers_bounties` directly and requires a `bounty: true` scope row separately: a scope-only seed (`scope=[{"asset":"api.acme.com","bounty":true}]` with `offers_bounties` unset/not true) BLOCKs with `offers_bounties is not true`. Deriving `offers_bounties` from scope happens at fetch/import time; the gate never reads `payout` (rows or source) to infer offers.
- Non-open, non-ineligible states (e.g. `paused`, `closed`) BLOCK with reason `state is '<state>', not 'open'` but still record the verdict (`gate.state: blocked`, `checked_at`, a `gate_check` event) and exit 2. Only `ineligible` takes the `RULED_OUT` shortcut.
- Gate the asset that matters: with `--asset`, a scope row matching that asset with `bounty: true` is required. Scope precedence is the first LIVE row: rows are scanned in order (exact, wildcard, then org-level forms; case-insensitive, no fuzzy matches) and the first live (non-archived) matching row is selected — archived rows never match. A live bounty row can still BLOCK via `excluded_assets`/`exclude_archived` on the selected row. The finding-bound recipe in `docs/zb.md` derives the asset from the finding; a missing ref, wrong program, empty asset, or `--asset` mismatch there refuses before any record (see the recording bullet above), never a recorded `BLOCKED`.
- Shared-`RUN` caveat: after feature 02's stub journey seeds `bugcrowd/acme` in the same store (alongside `hackerone/acme`), bare `acme` is ambiguous and fails with `ambiguous program ref 'acme'` (exit 1). For the `BLOCKED`->`PASS` journey in a shared `RUN`, use the full `hackerone/acme` ref, or run this journey in a fresh run where bare `acme` is unambiguous.
