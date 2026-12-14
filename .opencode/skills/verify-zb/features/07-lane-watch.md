# Lane watch and events

`zb watch lane` blocks until a claimable lane appears (and can claim it atomically), and `zb watch events` tails the lane event log from a byte cursor, so agents on different machines can wait for work instead of polling by hand.

## Sub-features

- `watch-lane-wake`: a watcher started before a lane exists wakes when the lane is opened and prints its record.
- `watch-lane-claim-race`: two watchers with `--claim` contend for one lane; exactly one wins, the loser keeps watching and times out.
- `watch-lane-timeout`: with no claimable lane the watcher exits 8 (distinct from 1/2) and claims nothing.
- `watch-lane-polling`: the polling fallback (forced with `ZB_WATCH_FORCE_POLL=1`, interval `lanes.watch_poll_seconds`) still wakes.
- `watch-events-cursor`: `--since OFFSET --count N` reads exactly the requested log lines; the default cursor is the end; a mid-line offset is refused.
- `watch-events-follow`: `--follow --count 1` streams the next appended event and exits.

## How to get to it (user POV)

- Shell on the store host: `zb watch lane [--kind K] [--hunt R] [--claim --agent ID [--ttl T]] [--timeout 10m] [--json]`.
- Shell on the store host: `zb watch events [--since OFFSET] [--count N] [--follow] [--json]`.
- MCP clients get the same two leaves as `watch_lane` and `watch_events` (feature 04).

## Driving it with scripts/control-zb

Preconditions: the baseline run from `README.md` plus the `acme` seed from feature 02:

```bash
RUN=$(scripts/control-zb new-run)
scripts/control-zb doctor "$RUN"
scripts/control-zb zb "$RUN" -- init
scripts/control-zb zb "$RUN" -- program add hackerone/acme --name Acme --state open
scripts/control-zb zb "$RUN" -- hunt add lane1 --program acme
```

- **Wake.** Start a watcher in the background, open a lane, and wait for it:
  ```bash
  scripts/control-zb zb "$RUN" -- watch lane --json --timeout 30s >"$RUN/evidence/watch-wake.json" 2>"$RUN/evidence/watch-wake.err" &
  WATCH=$!
  sleep 1
  scripts/control-zb zb "$RUN" -- lane open lane1 --kind video
  wait "$WATCH"; echo "exit=$?"
  ```
  Exit code `0`; `watch-wake.json` is the lane record with `"kind": "video"`, `"state": "open"` and `"claim": null`.
- **Claim race.** Start two claim watchers before any lane exists, then open one:
  ```bash
  scripts/control-zb zb "$RUN" -- watch lane --kind poc --claim --agent a/video --timeout 5s --json >"$RUN/evidence/watch-a.json" 2>&1 &
  A=$!
  scripts/control-zb zb "$RUN" -- watch lane --kind poc --claim --agent b/video --timeout 5s --json >"$RUN/evidence/watch-b.json" 2>&1 &
  B=$!
  sleep 1
  scripts/control-zb zb "$RUN" -- lane open lane1 --kind poc
  wait "$A"; echo "a=$?"
  wait "$B"; echo "b=$?"
  ```
  Exactly one of `a`/`b` is `0` and the other `8`; `zb lane show lane1/poc --json` reports one claim whose agent matches the winner.
- **Timeout.** With the lane now held: `scripts/control-zb zb "$RUN" -- watch lane --kind poc --timeout 1s; echo "exit=$?"` prints the timeout note on stderr, nothing on stdout, and exits `8`.
- **Polling fallback.** Poll every second and force polling:
  ```bash
  python3 - "$RUN/instance/store/config.json" <<'PY'
  import json, sys
  path = sys.argv[1]
  try:
      data = json.load(open(path))
  except FileNotFoundError:
      data = {}
  data.setdefault("lanes", {})["watch_poll_seconds"] = 1
  json.dump(data, open(path, "w"))
  PY
  ZB_WATCH_FORCE_POLL=1 scripts/control-zb zb "$RUN" -- watch lane --kind review --timeout 30s >"$RUN/evidence/watch-poll.json" 2>"$RUN/evidence/watch-poll.err" &
  WATCH=$!
  sleep 1
  scripts/control-zb zb "$RUN" -- lane open lane1 --kind review
  wait "$WATCH"; echo "exit=$?"
  ```
  Exit `0` and `watch-poll.err` contains `polling every 1s`.
- **Events cursor.** After the opens/claims above:
  ```bash
  scripts/control-zb zb "$RUN" -- watch events --since 0 --count 2
  scripts/control-zb zb "$RUN" -- watch events            # nothing new: empty output
  scripts/control-zb zb "$RUN" -- watch events --since 3   # exit 1: not a line boundary
  ```
  The first prints exactly two JSON event lines (the first two in `lanes/events.jsonl`), the second prints nothing, the third fails with `not at a line boundary`.
- **Events follow.** `scripts/control-zb zb "$RUN" -- watch events --follow --count 1` in the background, then one `lane open`; the watcher prints exactly that one new event line and exits `0`.

## Gotchas

- `watch lane` and `watch events --follow` block: always pass `--timeout`/`--count` or run them in the background with a `wait`, or the recipe hangs.
- Exit `8` is the watchdog timeout, not a harness failure; assert it explicitly. Exit `1` is a command error and `2` a parse error.
- Concurrent `control-zb` invocations share `evidence/zb-counter.txt` without locking, so their `zb-NNN.log` files can collide; the per-watcher redirected files in `evidence/` are the proof for parallel watchers.
- Polling fallback triggers only on forced polling (`ZB_WATCH_FORCE_POLL=1`), inotify-init failure, watch-add failure, or nothing-to-watch; there is no filesystem detection, so a network mount alone does not trigger it. The run store under `target/` is local and qualifies for inotify, and forced polling says `polling every Ns` on stderr.
- `--since` is a byte offset and must sit at a line boundary; get it from the previous output or from the length of complete lines, never by guessing. The follow cursor parks after the last newline: a partial trailing line is held until it is completed, never emitted half-written.
- MCP leaves are bounded wrappers, not the CLI verbatim: `watch_lane` injects `--timeout 60s` only when no `--timeout` is supplied, and `watch_events` rejects `--follow` without an explicit `count`.
