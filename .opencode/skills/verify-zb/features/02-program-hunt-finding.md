# Program, hunt and finding

A user seeds a bug-bounty program, records that it pays bounties and what asset is in scope, opens a hunt against that asset, and files a finding under the hunt. This journey is the offline seed every later feature builds on; it needs no network and no policy fetch.

## Sub-features

- `program-add` registers the fictional `hackerone/acme` program.
- `program-set` records `offers_bounties=true` and a bounty scope row for `api.acme.com`.
- `hunt-add` opens hunt `lane1` against the program and asset.
- `finding-new` creates finding `cache-poison` linked to the hunt.
- `read-back` confirms every record from a second user-facing view (`show`, `path`, `doctor --json`).
- `policy-fetch-stubbed` covers `zb policy fetch` against a fake `curl` on `PATH` only (official env-token, token-file, brief fallback, generic fallback); never live network.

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
- **Read hunt and finding back.** Run `scripts/control-zb zb "$RUN" -- hunt show lane1` and `scripts/control-zb zb "$RUN" -- finding show cache-poison`. Exit code `0` each; the hunt names program `hackerone/acme` (full form, not the bare `acme` input) and asset `api.acme.com`, and the finding names program `hackerone/acme`, title `Cache poisoning` and hunt `<YYYY-MM-DD>-lane1` (the dated directory form, e.g. `2026-12-13-lane1` on a 2026-12-13 run, not the bare `lane1` input).
- **Paths resolve.** Run `scripts/control-zb zb "$RUN" -- path --program acme`, `scripts/control-zb zb "$RUN" -- path --hunt lane1` and `scripts/control-zb zb "$RUN" -- path --finding cache-poison`. Exit code `0` each; each prints a directory under `<run>/instance/store`.
- **Doctor still clean.** Run `scripts/control-zb zb "$RUN" -- doctor --json`. Exit code `0`; `errors` is `[]`. Expected warnings on this seed are `no workspace configured` (this store has no workspace pointer), the missing `policy.md`, the unrecorded payout band, the missing required program snapshots (`programs/hackerone/acme: missing program snapshots: scope, program, rules, rewards, excluded, safe_harbor, testing`) and the missing platform rules (`programs/hackerone/acme: platform rules missing for hackerone: platform record not found`).
- **Proof.** The `zb-NNN.log` evidence files show every seed command with exit code `0`, plus the read-back commands and their JSON.

### Stubbed policy fetch (never live network)

The offline seed above stays pure-CLI. `zb policy fetch` is covered only here, against a fake `curl` first on `PATH`: the stub answers every host the fetch can reach (the `ZB_BUGCROWD_API_BASE` API host, `bugcrowd.com` page and `brief.json`, and the generic `policy_url`), logs argv and any `-K -` stdin header config to `$STUB_LOG`, branches on `$STUB_MODE`, and suffixes every body with the `\n__ZB_HTTP_CODE__:<code>` marker line the client's `-w` argument asks real curl to append (the stub ignores `-w` and always appends the literal marker; exit code stays `0`, the HTTP code rides in the marker). Both official brief and public `brief.json` responses carry the same policy description (223 characters, above the short-text warning threshold) so the derived policy text is non-empty and the saved policy snapshot matches across (a), (b) and (c). An empty or whitespace-only derived policy fails the fetch closed with a message to check the page and save it as not stated, leaving any existing `policy.md` and snapshot unchanged. Never run this journey against live network: no real Bugcrowd host is ever contacted, and an unexpected URL falls through to a `404` marker the expectations below then fail on. The `scripts/control-zb zb` passthrough scrubs inherited `ZB_BUGCROWD_TOKEN_FILE` and `ZB_BUGCROWD_API_TOKEN` (along with `XDG_*`/`ZUBUG_*` overrides and the test-only env list in `crates/cli/tests/common.rs`), so it cannot carry a token env or token-file override. The policy fetch bullets below therefore drive the local binary directly from `<repo-root>` inside an explicit `env -i` isolated environment matching the harness pins, instead of relying on the passthrough. Seed and read-back commands still use `scripts/control-zb zb`.

- **Seed the stub target.** Run `scripts/control-zb zb "$RUN" -- program add bugcrowd/acme --state open` and `scripts/control-zb zb "$RUN" -- program set bugcrowd/acme policy_url=http://stub.local/policy`. Exit code `0` each. Always use the full `bugcrowd/acme` ref here: bare `acme` is now ambiguous with the `hackerone/acme` seed above. Write the token file with deliberate surrounding whitespace: `printf '  Token file-stub\n' > "$RUN/token-file"` (resolution trims it).
- **Define the isolated env prefix.** `scripts/control-zb build` has run, so the local binary exists at `<repo-root>/target/debug/zb`. From the baseline skill directory run `ISOLATED=(env -i PATH="$RUN/bin:$PATH" HOME="$RUN/instance/home" XDG_CONFIG_HOME="$RUN/instance/home/.config" OPENCODE_CONFIG_DIR="$RUN/instance/home/.config/opencode" ZUBUG_DATA= ZUBUG_CACHE= USER=tester GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null ZB_HTTP_ALLOW_PRIVATE=1)`. `ZB_HTTP_ALLOW_PRIVATE=1` is the documented test-only override that lets variant (d)'s generic fetch reach the fake `http://stub.local/policy` host without resolving it. The policy fetch bullets below run from `<repo-root>` with `"${ISOLATED[@]}"` plus their per-variant `STUB_*` and `ZB_BUGCROWD_*` values, capture stdout/stderr and `exit_code=` under `$RUN/evidence/`, and return to the skill directory.
- **Write the fake curl.** `mkdir -p "$RUN/bin"`, write this script to `"$RUN/bin/curl"`, and `chmod +x "$RUN/bin/curl"`:

```sh
#!/bin/sh
log=$STUB_LOG
printf 'ARGV:' >> "$log"; for a in "$@"; do printf ' [%s]' "$a" >> "$log"; done; printf '\n' >> "$log"
for a in "$@"; do if [ "$a" = "-K" ]; then printf 'STDIN:\n' >> "$log"; cat >> "$log"; printf '\n' >> "$log"; fi; done
url=""; for a in "$@"; do url=$a; done
code=200; body=''
policy='Only test accounts you own. Only test accounts you own. Only test accounts you own. Only test accounts you own. Only test accounts you own. Only test accounts you own. Only test accounts you own. Only test accounts you own.'
case "$url" in
  *stub.local/v1/engagements/1/scope*) body='{"in_scope":[{"value":"api.acme.com","target_group_name":"Core","reward_range":{"p1":{"min_cents":null,"max_cents":null}}}],"out_of_scope":[{"value":"old.acme.com"}]}';;
  *stub.local/v1/engagements/1/brief*) body="{\"reward_range\":{\"program_max_cents\":200000},\"description\":\"$policy\"}";;
  *stub.local/v1/engagements*)
    if [ "$STUB_MODE" = "a" ] || [ "$STUB_MODE" = "b" ]; then body='{"data":[{"id":"1","attributes":{"code":"acme"},"links":{"scope":"http://stub.local/v1/engagements/1/scope","brief":"http://stub.local/v1/engagements/1/brief"}}]}'; else code=401; body='{"errors":[{"status":"401","code":"invalid_token"}]}'; fi;;
  *bugcrowd.com/engagements/acme/brief.json*) body="{\"data\":{\"brief\":{\"description\":\"$policy\"},\"scope\":[{\"name\":\"Core\",\"inScope\":true,\"rewardRange\":{\"p1MaxCents\":10000},\"targets\":[{\"uri\":\"api.acme.com\"}]}]}}";;
  *bugcrowd.com/engagements/acme)
    if [ "$STUB_MODE" = "c" ]; then body='<html><body data-api-endpoints="{&quot;engagementBriefApi&quot;:{&quot;getBriefVersionDocument&quot;:&quot;/engagements/acme/brief&quot;}}"></body></html>'; else body='<html><body>plain</body></html>'; fi;;
  *stub.local/policy) body='<p>Generic policy</p>';;
  *) code=404; body='{}';;
esac
printf '%s\n__ZB_HTTP_CODE__:%s\n' "$body" "$code"
```

- **(a) Env token wins over token file.** Run `cd <repo-root> && "${ISOLATED[@]}" STUB_LOG="$RUN/evidence/stub-a.log" STUB_MODE=a ZB_BUGCROWD_API_BASE=http://stub.local ZB_BUGCROWD_API_TOKEN='Token env-stub' ZB_BUGCROWD_TOKEN_FILE="$RUN/token-file" "$PWD/target/debug/zb" --root "$RUN/instance/store" policy fetch bugcrowd/acme > "$RUN/evidence/policy-a.log" 2>&1; rc=$?; printf 'exit_code=%s\n' "$rc" >> "$RUN/evidence/policy-a.log"; cd .opencode/skills/verify-zb`. `policy-a.log` has `exit_code=0` and stdout `bugcrowd/acme: policy fetched (changed)`. The curl log holds exactly 3 calls, in order list -> scope -> brief against `http://stub.local/v1/engagements`, `.../1/scope`, `.../1/brief` (no `bugcrowd.com` page, no `brief.json`, no generic `policy_url` fetch), and every call's stdin config carries `header = "Authorization: Token env-stub"`; the file token appears nowhere. Read back with `scripts/control-zb zb "$RUN" -- program show bugcrowd/acme`: `offers_bounties: true` derived from the nested brief `reward_range.program_max_cents` only (the scope `p1` min/max are null, so no band row comes from scope), one payout row named `Bugcrowd rewards` with `critical: 2000` (= 200000 cents / 100) and null lower bands, `payout.source` = the scope URL `http://stub.local/v1/engagements/1/scope` (also `policy.source`), and scope rows `api.acme.com` with `bounty: true`, `submission: true`, `payout_row: null`, plus `old.acme.com` with `bounty: false`, `submission: false`.
- **(b) Token file only.** Run `cd <repo-root> && "${ISOLATED[@]}" STUB_LOG="$RUN/evidence/stub-b.log" STUB_MODE=b ZB_BUGCROWD_API_BASE=http://stub.local ZB_BUGCROWD_TOKEN_FILE="$RUN/token-file" "$PWD/target/debug/zb" --root "$RUN/instance/store" policy fetch bugcrowd/acme > "$RUN/evidence/policy-b.log" 2>&1; rc=$?; printf 'exit_code=%s\n' "$rc" >> "$RUN/evidence/policy-b.log"; cd .opencode/skills/verify-zb` (the `env -i` prefix leaves `ZB_BUGCROWD_API_TOKEN` unset). `policy-b.log` has `exit_code=0` and stdout `bugcrowd/acme: policy fetched (unchanged)` in this a->d sequence (same policy text hash as (a)). Same official route as (a): exactly 3 calls list -> scope -> brief, now each carrying `header = "Authorization: Token file-stub"` (surrounding whitespace trimmed), and the same `offers_bounties`, payout rows, scope rows and `payout.source` scope URL as (a), apart from `fetched_at`.
- **(c) Official 401 falls back to brief page + `brief.json`.** Run `cd <repo-root> && "${ISOLATED[@]}" STUB_LOG="$RUN/evidence/stub-c.log" STUB_MODE=c ZB_BUGCROWD_API_BASE=http://stub.local ZB_BUGCROWD_API_TOKEN='Token env-stub' ZB_BUGCROWD_TOKEN_FILE="$RUN/token-file" "$PWD/target/debug/zb" --root "$RUN/instance/store" policy fetch bugcrowd/acme > "$RUN/evidence/policy-c.log" 2>&1; rc=$?; printf 'exit_code=%s\n' "$rc" >> "$RUN/evidence/policy-c.log"; cd .opencode/skills/verify-zb`. `policy-c.log` has `exit_code=0` and stdout `bugcrowd/acme: policy fetched (unchanged)`; stderr carries the expected public-brief warning plus `warning: scope row changed: api.acme.com (payout_row)` and `warning: scope row removed: old.acme.com` from the brief replacing the official target-level scope. The list call answers marker code `401`, so the official route fails before any scope/brief call; the log then shows the `https://bugcrowd.com/engagements/acme` page fetch (browser user-agent, no auth stdin config) and the `.../brief.json` fetch, 3 calls in all. Read back with `scripts/control-zb zb "$RUN" -- program show bugcrowd/acme`: `offers_bounties: true` from the brief bands, one payout row named `Core` (the group name) with `critical: 100` (= 10000 cents / 100), scope row `api.acme.com` with `bounty: true`, `submission: true`, `payout_row: "Core"`, and `payout.source` = `https://bugcrowd.com/engagements/acme/brief.json` (also `policy.source`).
- **(d) Official and brief both fail: generic fetch records text only.** Run `cd <repo-root> && "${ISOLATED[@]}" STUB_LOG="$RUN/evidence/stub-d.log" STUB_MODE=d ZB_BUGCROWD_API_BASE=http://stub.local ZB_BUGCROWD_API_TOKEN='Token env-stub' ZB_BUGCROWD_TOKEN_FILE="$RUN/token-file" "$PWD/target/debug/zb" --root "$RUN/instance/store" policy fetch bugcrowd/acme > "$RUN/evidence/policy-d.log" 2>&1; rc=$?; printf 'exit_code=%s\n' "$rc" >> "$RUN/evidence/policy-d.log"; cd .opencode/skills/verify-zb`. `policy-d.log` has `exit_code=0` and stdout `bugcrowd/acme: policy fetched (changed)`; stderr carries the expected short-text warning `warning: the fetched policy text is only 14 characters; it may be a login or script-only page`. The page now carries no brief endpoint, so the brief fallback fails too; the stub log shows list (401), page, then `http://stub.local/policy` (the seeded `policy_url`). `policy.md` records only the generic text `Generic policy` with `policy.source` = `http://stub.local/policy`; `offers_bounties`, `payout` (rows, source and `fetched_at` from (c)) and `scope` are unchanged.
- **Proof.** Keep `stub-a.log` through `stub-d.log` (call counts, order, URLs and `Authorization` headers), each `policy-a.log` through `policy-d.log` with their `exit_code=` lines, and a `program show bugcrowd/acme` read-back after (a) and after (d). Variants run in order a -> b -> c -> d on the same program; `fetched_at` values differ per run, so assert counts, structure and fields, never whole files. Running (d) standalone from a fresh seed leaves that seed's offers/payout/scope unchanged instead of (c)'s.

## Gotchas

- This seed has no policy snapshot, no payout band and no required page snapshots or platform rules, by design: it is the pure-CLI state. `gate check` on it returns `BLOCKED` exit 2 (feature 03) with reasons `no policy snapshot`, `missing program snapshots: scope, program, rules, rewards, excluded, safe_harbor, testing` and `platform rules missing for hackerone: platform record not found`, and `doctor` warns about the missing `policy.md`, the missing program snapshots and the missing platform rules. None of these is a failure of this journey; feature 03 documents how to seed the snapshots, platform record and legacy policy snapshot to reach `PASS`. `policy fetch` coverage is the stubbed journey above (fake `curl`, no live network); never run it against real Bugcrowd hosts from the harness to make warnings go away, and never seed this journey by fetching.
- Bare handles (`acme`, `lane1`, `cache-poison`) resolve only when unique. In a store with two programs sharing a handle, bare refs are an error listing candidates; use the full `platform/handle` ref. This run store starts empty, so bare refs are safe here.
- `finding new` also initialises a git repo inside the finding directory (whitelist `.gitignore`) and needs `git` on `PATH`; without git it warns and still creates the finding. `zb` never commits.
- The `scope=[...]` value is parsed as JSON because it is valid JSON; an unquoted or re-wrapped variant changes the record. Replay the command literally.
- `program set` appends a timestamped event to the SQLite `events` table in `store.db` on every call (the program's `events.jsonl` is a never-read legacy file), so two runs of the same seed do not produce byte-identical stores. Assert fields, not whole files.
