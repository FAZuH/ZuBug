# Video capture and checks: `zb video`

An operator drives an isolated X display from a generated video-commands plan, records and trims a take, extracts frames and contact sheets, scans a clip for forbidden strings, and checks that panes cover the frame. This feature proves the `zb video` subcommands against real media tools and a real Xvfb display.

## Sub-features

- `video-record-check` parses a plan, prints frame, panes, coverage and step counts, and exits 0 on a valid plan and 1 on a bad one (panes that do not tile the frame, a wrapped typed line, or no on-camera step).
- `video-record-dry-run` runs every step without recording and saves `still-start.png` and `still-end.png`; it creates no `raw.mp4` or `final.mp4`.
- `video-record` records `raw.mp4`, trims it to `final.mp4`, verifies the result, deletes `raw.mp4`, and writes `capture.log` and one `takes.log` line; a failed `run` step or a `run-fail` step that exits 0 stops the take.
- `video-frames` writes `f_<seconds>.png` for each timestamp and `sheet.png`/`sheet.txt` for `--sheet N`; exits 1 on a timestamp past the end.
- `video-scan` checks the file name, container/stream metadata and OCR text against built-in patterns plus one regex per line of `--patterns`; exits 0 clean, 1 hits, 2 OCR skipped (tesseract missing), 3 error; resumable per out-dir and locked against a concurrent scan.
- `video-fillcheck` samples frames and fails when a full-height column, full-width row or 4 px edge strip is mostly the root colour; exits 0 pass, 1 fail, 2 error.

## How to get to it (user POV)

- `zb video record --check <plan.txt> [<out-dir>]`
- `zb video record --dry-run <plan.txt> [<out-dir>]`
- `zb video record <plan.txt> [<out-dir>] [--display :N] [--pre S] [--post S] [--timeout S] [--max S] [--tail S] [--keep]`
- `zb video frames <video> <out-dir> [--sheet N] [<seconds>...]`
- `zb video scan <video> <out-dir> [--patterns <file>] [--every S] [--scale F]`
- `zb video fillcheck <video-or-image> <out-dir> [--samples N] [--color RRGGBB] [--tolerance T]`

## Driving it with scripts/control-zb

Preconditions:

- `RUN=$(scripts/control-zb new-run)` and `scripts/control-zb doctor "$RUN"` passes.
- `ffmpeg`, `ffprobe`, `Xvfb`, `xterm`, `xdotool`, `xsetroot` and `tesseract` are on `PATH` (check with `command -v`). If a tool is missing, report the affected sub-feature as unreachable with the missing tool name.
- All fixtures live under `$RUN/instance/video`; the run store is not needed for the media checks.

- **Plan check.** Write `$RUN/instance/video/plan.txt` with `printf 'size 640x360\npane attacker left\npane victim right\nprompt attacker $ \nprompt victim $ \nrun attacker echo hello\n' > "$RUN/instance/video/plan.txt"` (the space after `$` is the literal prompt; `split_word` trims only leading whitespace, `crates/core/src/video.rs:98-103,271`). Run `scripts/control-zb zb "$RUN" -- video record --check "$RUN/instance/video/plan.txt"`. Exit code `0`; stdout has `frame 640x360, font 14px monospace`, `pane attacker 320x360+0+0`, `pane victim 320x360+320+0`, `coverage: 230400 of 230400 px`, `steps: 0 setup, 1 run, 0 send, 0 pause` and `plan ok`. The explicit `prompt ... $ ` lines keep the prompt at 2 columns: the default `attacker@lab:\W$ ` prompt reserves 16 columns for an unknown directory, which alone exceeds a 320px pane's 24 columns and makes every on-camera line wrap.

- **Bad plan.** Write `$RUN/instance/video/bad.txt` with only `pane attacker left` and `run attacker echo hello`. Run `scripts/control-zb zb "$RUN" -- video record --check "$RUN/instance/video/bad.txt"`. Exit code `1`; stderr says the panes must tile the frame exactly. A plan whose typed line is wider than its pane (for example the same plan without the `prompt` lines) also exits `1` with `typed lines wrap`. A plan with only `setup` steps exits `1` with `plan has no on-camera step`. `scripts/control-zb zb "$RUN" -- video record --check --dry-run "$RUN/instance/video/plan.txt"` exits `2` with `--check and --dry-run are mutually exclusive`. A plan with `pane attacker full sh` and `run attacker echo hello` exits `0` and prints `warning: pane attacker uses its own shell command; without 'shared' its account must write <out-dir>/state`.

- **Dry run.** Create the output directory first (`mkdir -p "$RUN/instance/video/dry"`; `video record` refuses a missing out-dir with `output directory not found`). Run `scripts/control-zb zb "$RUN" -- video record --dry-run "$RUN/instance/video/plan.txt" "$RUN/instance/video/dry"`. Exit code `0`; stdout ends `dry run done: .../still-start.png .../still-end.png`; both PNGs exist and neither `raw.mp4` nor `final.mp4` exists.

- **Record.** Create the output directory (`mkdir -p "$RUN/instance/video/take"`). Run `scripts/control-zb zb "$RUN" -- video record --pre 0.2 --post 0.2 --tail 0.5 "$RUN/instance/video/plan.txt" "$RUN/instance/video/take"`. Exit code `0`; stdout starts `take 1:` and contains `raw.mp4 removed`; `final.mp4` exists and is non-empty, `raw.mp4` is absent, `capture.log` has `capture start`, `capture end` and a `trim 0 <dur> take 1 raw.mp4 removed` line, and `takes.log` has one line containing `take 1` and `raw.mp4 removed`.

- **Failed step stops the take.** Write `$RUN/instance/video/fail.txt` with `pane attacker full`, `run attacker cat denied`, `run attacker echo after`. Create `$RUN/instance/video/fail` (`mkdir -p`). Run `scripts/control-zb zb "$RUN" -- video record --pre 0.2 --post 0.2 --tail 0.5 "$RUN/instance/video/fail.txt" "$RUN/instance/video/fail"`. Exit code is nonzero; stderr names `cat denied` and `run-fail`; `final.mp4` is absent and `takes.log` is empty or absent. A `run-fail attacker echo hello` plan (expected failure that exits 0) also stops the take with `expected to fail`.

- **Generate a clip.** Run `ffmpeg -y -v error -f lavfi -i color=c=0x808080:size=320x240:rate=10:duration=3 -c:v libx264 -preset ultrafast -pix_fmt yuv420p "$RUN/instance/video/clip.mp4"`. Exit code `0`.

- **Frames.** Run `scripts/control-zb zb "$RUN" -- video frames "$RUN/instance/video/clip.mp4" "$RUN/instance/video/frames" --sheet 2 0.5 1.5`. Exit code `0`; stdout lists `f_0.5.png`, `f_1.5.png` and `sheet.png (2 frames, 2x1; times in sheet.txt)`; `f_0.5.png`, `f_1.5.png`, `sheet.png` and `sheet.txt` exist. A timestamp past the end (`99`) exits `1` with `timestamp 99 is past the end`.

- **Scan clean and resume.** Run `scripts/control-zb zb "$RUN" -- video scan "$RUN/instance/video/clip.mp4" "$RUN/instance/video/scan" --every 1 --scale 1`. Exit code `0`; stdout has `OCR: 3 frames (3 scanned, 0 resumed)` and `PASS: no forbidden string`; `ocr/0001.png`, `ocr/0001.txt` and `hits.txt` exist. Write `SENTINEL` to `ocr/0001.txt` and rerun the same command: exit `0`, stdout reports `resumed`, and `ocr/0001.txt` still reads `SENTINEL`. Rerun with `--every 2 --scale 1`: exit `0`, stale frames are cleared and `ocr/0001.png` is native 320x240.

- **Scan hit.** Copy the clip to `$RUN/instance/video/tester-clip.mp4` (the harness pins `USER=tester`, so the built-in user-name pattern matches the file name). Run `scripts/control-zb zb "$RUN" -- video scan "$RUN/instance/video/tester-clip.mp4" "$RUN/instance/video/scan-hit" --every 1 --scale 1`. Exit code `1`; stdout has `FAIL: 1 hits (hits.txt)` and `hits.txt` names the file-name hit. A patterns file containing `(` exits `3` with `invalid regex in the patterns` and leaves `hits.txt` empty.

- **Scan lock.** Write the current shell PID to `$RUN/instance/video/scan/.scan.lock` and rerun the clean scan. Exit code `3`; stderr says another writer holds it. Remove the lock file afterwards.

- **Fillcheck pass and fail.** Run `scripts/control-zb zb "$RUN" -- video fillcheck "$RUN/instance/video/clip.mp4" "$RUN/instance/video/fill-ok" --samples 2`. Exit code `0`; stdout has `PASS: panes cover the frame` and `fillcheck.txt` exists. Generate a black clip (`color=c=black:size=320x240:rate=10:duration=3`) and run fillcheck on it: exit code `1`; stdout has `FAIL: uncovered area (fillcheck.txt)` and names `columns 0-319` or `rows 0-239`. Run fillcheck on a non-video file: exit code `2` with a tool error on stderr.

- **Proof.** Keep the `zb-NNN.log` files for every command, the plan files, `capture.log`, `takes.log`, `sheet.txt`, `hits.txt` and `fillcheck.txt` under `$RUN/instance/video` and `$RUN/evidence/`.

## Gotchas

- `zb video record` starts its own Xvfb on the first free display from `:99` unless `--display :N` is given. X11 fixes its socket and lock under `/tmp/.X11-unix/X<n>` and `/tmp/.X<n>-lock`; that is the tool's own behavior, not scratch storage. The recorder kills its Xvfb and panes on exit; confirm no `Xvfb` or `xterm` child survives a failed take.
- `--check` and `--dry-run` are mutually exclusive (parse error, exit 2). `--check` needs no X server or media tools; `--dry-run` and a real record need `Xvfb`, `xterm`, `xdotool`, `xsetroot`, `ffmpeg` and `ffprobe`.
- A plan must tile the frame exactly with non-overlapping panes; `left`/`right` split the width in half and `full` covers the frame. A pane with its own shell command and no `shared` directory warns that its account must write `<out-dir>/state`.
- `raw.mp4` is deleted only after the trim encode exits 0 and the final `ffprobe` duration check passes; a failed encode or verify keeps `raw.mp4` and writes no `takes.log` line. `--keep` leaves the Xvfb/xterm children running for inspection; do not use it in a verification run.
- `video scan` exits `2` when `tesseract` is missing (file-name and metadata checks still run, `hits.txt` is written, and stdout says `INCOMPLETE`). The built-in patterns include `/home/<user>`, `/root/`, `ses_<id>`, tailnet `100.64.0.0/10`, `192.168.x.x`, the hostname and `$USER`; the harness pins `USER=tester`, so a fixture named `tester-*` hits by design.
- `video scan` resumes only while the video path, size, mtime, `--every`, `--scale` and OCR mode are unchanged; any change clears `ocr/*.png` and `ocr/*.txt` and rescans. A `.scan.lock` left by a dead process is stale after the lock timeout; remove it only after confirming no scan is running.
- `video fillcheck` defaults to root colour `000000` with per-channel tolerance 6 and 5 samples; a solid non-black frame passes, a solid black frame fails. `--samples` must be a positive whole number.
