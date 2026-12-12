# Gate check

Before investing in a proof of concept, a user asks `zb gate check` whether a program is open, pays bounties, covers the target asset, and has a fresh policy snapshot. The gate answers `PASS` (exit 0), `BLOCKED` (exit 2) or `RULED_OUT` (exit 3), and records the verdict on the program either way.

## Sub-features

- `gate-blocked-pure-cli` returns `BLOCKED` exit 2 with reason `no policy snapshot` on the offline CLI seed.
- `gate-records-verdict` writes the verdict (`gate.state`, `gate.checked_at`, a `gate_check` event) even when blocked.
- `gate-pass-seeded` returns `PASS` exit 0 once a policy snapshot and matching `policy` metadata are seeded.

## How to get to it (user POV)

- Run `zb gate check acme --asset api.acme.com` in a terminal (add `--json` for machine-readable output).
- Read the verdict back with `zb program show acme` (`gate.state`, `gate.checked_at`) and the program's `events.jsonl`.

## Driving it with scripts/control-zb

Preconditions:

- The feature 02 seed completed in the same `RUN`: program `acme` is `open` with `offers_bounties=true` and a bounty scope row for `api.acme.com`. If that seed is missing, this journey fails at the first bullet; run feature 02 first; do not weaken the journey.

- **Blocked on the pure-CLI seed.** Run `scripts/control-zb zb "$RUN" -- gate check acme --asset api.acme.com --json`. Exit code is `2` and stdout JSON has `result: "BLOCKED"` with a reason containing `no policy snapshot`. Exit 2 here is the expected proof, not a harness failure; note the shell may stop under `set -e`, so run it standalone.
- **Verdict recorded.** Run `scripts/control-zb zb "$RUN" -- program show acme`. Exit code `0`; the record now has `gate.state: "blocked"` and a `gate.checked_at` timestamp. The last `gate_check` event in `programs/hackerone/acme/events.jsonl` carries `data.result: "BLOCKED"`.
- **Seed a policy snapshot.** Write the snapshot file inside the run store: `printf '# Policy\n' > "$RUN/instance/store/programs/hackerone/acme/policy.md"`. Compute its recorded hash the way `zb` normalizes the body (CRLF folds to LF and one trailing newline is stripped, so the hash is over `# Policy`): `SHA_CMD=$(command -v sha256sum >/dev/null 2>&1 && echo sha256sum || echo 'shasum -a 256')`, then `SHA=$(printf '# Policy' | $SHA_CMD | cut -d' ' -f1)` (unquoted `$SHA_CMD` is intentional: it carries the `shasum -a 256` flags; the hashed input is exactly the bytes `# Policy`, matching the file after `zb` strips its one trailing newline), and `FETCHED=$(date -u +%Y-%m-%dT%H:%M:%SZ)`.
- **Record the snapshot metadata.** Run `scripts/control-zb zb "$RUN" -- program set acme "policy={\"fetched_at\":\"$FETCHED\",\"source\":\"seed\",\"sha256\":\"$SHA\"}"`. Exit code `0`.
- **Pass.** Run `scripts/control-zb zb "$RUN" -- gate check acme --asset api.acme.com --json`. Exit code `0` and stdout JSON has `result: "PASS"` with no blocking reasons. `program show acme` now reports `gate.state: "pass"`.
- **Proof.** The evidence logs show the exit-2 `BLOCKED` call, its JSON, the recorded verdict read-back, and the exit-0 `PASS` call. Both exits are evidence; only the missing first one or a wrong verdict fails this journey.

## Gotchas

- A pure-CLI seed can never `PASS`: the gate requires both `policy.md` under the program dir and `policy` metadata (`fetched_at` and `sha256`; `source` recorded only, see the next bullet) on the record. `policy fetch` is the network path that creates real snapshots and is excluded offline; seeding the two files by hand, as above, is the offline stand-in, and the snapshot shape matches what `tests/part1.rs` seeds.
- The recorded `sha256` must match the snapshot body after normalization (frontmatter `sha256:` lines, when present, must match too). A hash over the file bytes including the trailing newline mismatches and blocks with a hash reason, not a pass. `policy.source` is never read by the gate (recorded metadata only); `fetched_at` and `sha256` are the load-bearing fields.
- A snapshot older than the max age (30 days by default) blocks. Use a fresh `FETCHED` timestamp in the seeded journey.
- Despite the name, `gate check` mutates the program record and appends a `gate_check` event on every call, including `BLOCKED` calls. Assert the recorded state; do not expect the store to be unchanged.
- An `ineligible` program short-circuits to `RULED_OUT` exit 3 with its recorded `--reason`, without checking policy or scope. That path needs its own seeded ineligible program; it is not part of the `acme` journey above.
- Gate the asset that matters: with `--asset`, a scope row for that exact asset with `bounty: true` is required. The finding-bound recipe in `docs/zb.md` derives the asset from the finding so an empty asset blocks first.
