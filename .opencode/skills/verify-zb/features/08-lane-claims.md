# Lane claims, parts, media transfer and stats

A hunt lane is claimed exclusively by one agent, split into independently claimable parts that roll up to a done parent, moved between machines with hash-verified materialize/submit, and summarized from its event log with stats.

## Sub-features

- `lane-open-parts`: `lane open --parts N` creates a parent plus N part records (`<kind>#i/N`, stored as `<kind>-p<i>-<n>.json`).
- `lane-part-claims`: each part is claimed independently by a different agent; the parent refuses claims while parts exist.
- `lane-parent-rollup`: releasing one part done shows parent progress; releasing the last part rolls the parent up to done.
- `lane-media-roundtrip`: materialize copies the input manifest out hash-verified, submit writes the edited outputs back and records their hashes.
- `lane-media-refusals`: a stale nonce, a changed store file (materialize) and a changed local output (submit) are refused with nothing written.
- `lane-stats`: `lane stats` aggregates claims, completions, blocked, expired and working time from `lanes/events.jsonl`, grouped and windowed.
- `lane-doctor-clean`: `doctor` reports no lane problems on the resulting store.

## How to get to it (user POV)

- Shell on the store host: `zb lane open|claim|release|materialize|submit|stats`, `zb lane show|list`.
- MCP clients use `open_lane`, `claim_lane`, `heartbeat_lane`, `release_lane`, `copy_lane_files`, `list_lanes` and `get_record kind=lane` (feature 04).

## Driving it with scripts/control-zb

Preconditions: the baseline run from `features/README.md` plus the `acme` seed from feature 02:

```bash
RUN=$(scripts/control-zb new-run)
scripts/control-zb doctor "$RUN"
scripts/control-zb zb "$RUN" -- init
scripts/control-zb zb "$RUN" -- program add hackerone/acme --name Acme --state open
scripts/control-zb zb "$RUN" -- hunt add lane1 --program acme
scripts/control-zb zb "$RUN" -- finding new hackerone/acme/cache-poison --title "Cache poisoning" --hunt lane1
HUNT=$(basename "$(scripts/control-zb zb "$RUN" -- path --hunt lane1)")
STORE="$RUN/instance/store"
WORK="$RUN/instance/work"
printf 'form v1\n' >"$STORE/findings/hackerone/acme/cache-poison/FORM.md"
printf 'poc bytes v1' >"$STORE/findings/hackerone/acme/cache-poison/POC.mp4"
```

- **Open with parts and a manifest.**
  ```bash
  scripts/control-zb zb "$RUN" -- lane open lane1 --kind video --parts 2 \
    --input findings/hackerone/acme/cache-poison/FORM.md \
    --input findings/hackerone/acme/cache-poison/POC.mp4 \
    --output findings/hackerone/acme/cache-poison/FORM.md \
    --output findings/hackerone/acme/cache-poison/.scratch/video/final.mp4
  ```
  Prints three store-root-prefixed paths: `$STORE/lanes/$HUNT/video.json`, `$STORE/lanes/$HUNT/video-p1-2.json`, `$STORE/lanes/$HUNT/video-p2-2.json`. `lane show "$HUNT/video" --json` has `"parts": {"done": 0, "total": 2}`; each part record has `"part": {"index": i, "total": 2}` and `"parent": "$HUNT/video"`.
- **Claim parts independently.**
  ```bash
  N1=$(scripts/control-zb zb "$RUN" -- lane claim "$HUNT/video#1/2" --agent a/video --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["nonce"])')
  N2=$(scripts/control-zb zb "$RUN" -- lane claim "$HUNT/video#2/2" --agent b/video --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["nonce"])')
  scripts/control-zb zb "$RUN" -- lane claim "$HUNT/video" --agent c/video; echo "exit=$?"
  ```
  The two claims succeed with different agents; the parent claim exits `1` with `split into 2 parts`.
- **Materialize, edit, submit.**
  ```bash
  scripts/control-zb zb "$RUN" -- lane materialize "$HUNT/video#2/2" --nonce "$N2" --to "$WORK"
  cat "$WORK/findings/hackerone/acme/cache-poison/FORM.md"          # form v1
  printf 'form v2\n' >"$WORK/findings/hackerone/acme/cache-poison/FORM.md"
  mkdir -p "$WORK/findings/hackerone/acme/cache-poison/.scratch/video"
  printf 'video bytes' >"$WORK/findings/hackerone/acme/cache-poison/.scratch/video/final.mp4"
  scripts/control-zb zb "$RUN" -- lane submit "$HUNT/video#2/2" --nonce "$N2" --from "$WORK"
  cat "$STORE/findings/hackerone/acme/cache-poison/FORM.md"         # form v2
  scripts/control-zb zb "$RUN" -- lane show "$HUNT/video#2/2" --json   # outputs carry sha256
  ```
- **Refusals.**
  ```bash
  scripts/control-zb zb "$RUN" -- lane materialize "$HUNT/video#2/2" --nonce "$N2" --to "$WORK"   # exit 1: hash mismatch
  scripts/control-zb zb "$RUN" -- lane materialize "$HUNT/video#1/2" --nonce deadbeef --to "$WORK" # exit 1: claim lost (fenced)
  printf 'form v3\n' >"$WORK/findings/hackerone/acme/cache-poison/FORM.md"
  scripts/control-zb zb "$RUN" -- lane submit "$HUNT/video#2/2" --nonce "$N2" --from "$WORK"      # exit 1: hash mismatch
  cat "$STORE/findings/hackerone/acme/cache-poison/FORM.md"         # still form v2
  ```
- **Rollup.**
  ```bash
  scripts/control-zb zb "$RUN" -- lane release "$HUNT/video#1/2" --nonce "$N1" --outcome done
  scripts/control-zb zb "$RUN" -- lane show "$HUNT/video" --json    # state open, parts done 1
  scripts/control-zb zb "$RUN" -- lane release "$HUNT/video#2/2" --nonce "$N2" --outcome done
  scripts/control-zb zb "$RUN" -- lane show "$HUNT/video" --json    # state done, result.note "all 2 parts done"
  ```
- **Stats.**
  ```bash
  scripts/control-zb zb "$RUN" -- lane stats --json
  scripts/control-zb zb "$RUN" -- lane stats --group-by agent --json
  scripts/control-zb zb "$RUN" -- lane stats --since 10m
  ```
  The total row has `claims 2`, `completions 2`, `blocked 0`, `expired 0`; the agent grouping has one row per claimant, each with one completion; the text table prints a header plus rows.
- **Doctor.** `scripts/control-zb zb "$RUN" -- doctor --json` exits `0`: no errors, and no warning mentions `parent lane`.

## Gotchas

- Lane ids in commands are `<hunt>/<kind>#<i>/<n>`; a unique hunt slug such as `lane1` is canonicalized to the dated directory name from `zb path --hunt`, so `lane1/video` and `<dated>/video` name the same lane.
- `lane open --parts N` prints one store-root-prefixed path per created lane (parent first). `--parts 1` collapses to a single non-part record (no parent/part split). A second open of the same kind is refused with `lane already exists` and creates nothing.
- `materialize` and `submit` require the current claim nonce and a live lease; releasing the claim first makes the nonce stale.
- Submit pins the recorded output hash, and it persists across new claims: a new claim clears only `result`/`progress`, never the recorded output hash, so a submit with different bytes stays refused even after reclaiming. Done parts are not claimable, so a completed part cannot be reopened to change its outputs either. Re-materializing after a submit also fails in this recipe, not as a general rule: `materialize` verifies input hashes, and it fails here because the submitted `FORM.md` (form v2) overwrote an input file, so the store file no longer matches the input manifest.
- `--input` paths are store-relative and hashed at open time; edit the store file only after a fresh open.
- Shared-`RUN` caveat for `lane stats`: counts include same-agent claims from feature 07-lane-watch in the same store. A shared run observed `claims: 3` where the isolated journey above expects `claims 2`, `completions 2` (2/2 in isolation); run this stats journey in a fresh run, or read the shared-run total as including the lane-watch claim.