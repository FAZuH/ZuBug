#!/usr/bin/env bash
# fillcheck.sh: fail when the panes leave part of the frame uncovered.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: fillcheck.sh <video-or-image> <out-dir> [--samples N] [--color RRGGBB] [--tolerance T]

record.sh paints the root window pure black and the terminals are not, so
an uncovered area shows as a black strip. The check samples N frames
(default 5) and fails when any full-height column or full-width row, or any
4 px edge strip, is mostly the root colour (default 000000, per-channel
tolerance 6). A seam between two panes is a column, so it is caught too.

Writes fill_<n>.png and fillcheck.txt in <out-dir>. Exit 0 pass, 1 fail.
USAGE
}

die() { echo "fillcheck.sh: $*" >&2; exit 2; }
# A tool failure must not look like an uncovered frame (exit 1).
trap 'echo "fillcheck.sh: failed at line $LINENO" >&2; exit 2' ERR
SAMPLES=5 COLOR=000000 TOL=6
args=()
while [[ $# -gt 0 ]]; do
  case $1 in
    --samples) SAMPLES=$2; shift 2 ;;
    --color) COLOR=${2#\#}; shift 2 ;;
    --tolerance) TOL=$2; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    -*) die "unknown option: $1" ;;
    *) args+=("$1"); shift ;;
  esac
done
[[ ${#args[@]} -eq 2 ]] || { usage >&2; exit 2; }
IN=${args[0]} OUT=${args[1]}
[[ -f $IN ]] || die "input not found: $IN"
[[ $SAMPLES =~ ^[1-9][0-9]*$ && $TOL =~ ^[0-9]+$ && $COLOR =~ ^[0-9A-Fa-f]{6}$ ]] || die "bad option value"
mkdir -p "$OUT"

IFS=, read -r W H < <(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$IN")
[[ $W =~ ^[0-9]+$ && $H =~ ^[0-9]+$ ]] || die "cannot read the frame size of $IN"
DUR=$(ffprobe -v error -show_entries format=duration -of default=nw=1:nk=1 "$IN" 2>/dev/null || true)
[[ $DUR =~ ^[0-9.]+$ ]] || { DUR=0; SAMPLES=1; }

: >"$OUT/fillcheck.txt"
status=0
for ((i = 0; i < SAMPLES; i++)); do
  t=$(awk -v d="$DUR" -v i="$i" -v n="$SAMPLES" 'BEGIN { printf "%.2f", d * (i + 0.5) / n }')
  png=$OUT/fill_$i.png
  if [[ $DUR == 0 ]]; then
    ffmpeg -nostdin -loglevel error -y -i "$IN" -frames:v 1 "$png"
  else
    ffmpeg -nostdin -loglevel error -y -ss "$t" -i "$IN" -frames:v 1 "$png"
  fi
  result=$(ffmpeg -nostdin -loglevel error -i "$png" -f rawvideo -pix_fmt rgb24 - |
    python3 -I -c '
import sys
w, h, tol = int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[4])
c = bytes.fromhex(sys.argv[3])
data = sys.stdin.buffer.read()
if len(data) != w * h * 3:
    print(f"error: got {len(data)} bytes for {w}x{h}"); sys.exit(2)
cols = [0] * w
rows = [0] * h
for y in range(h):
    row = data[y * w * 3:(y + 1) * w * 3]
    n = 0
    for x in range(w):
        p = 3 * x
        if abs(row[p] - c[0]) <= tol and abs(row[p + 1] - c[1]) <= tol and abs(row[p + 2] - c[2]) <= tol:
            cols[x] += 1
            n += 1
    rows[y] = n
bad = []
bad_cols = [x for x in range(w) if cols[x] > h // 2]
bad_rows = [y for y in range(h) if rows[y] > w // 2]
if bad_cols:
    bad.append(f"columns {bad_cols[0]}-{bad_cols[-1]} ({len(bad_cols)})")
if bad_rows:
    bad.append(f"rows {bad_rows[0]}-{bad_rows[-1]} ({len(bad_rows)})")
for name, idx, total, size in (("left", range(4), h, cols), ("right", range(w - 4, w), h, cols),
                               ("top", range(4), w, rows), ("bottom", range(h - 4, h), w, rows)):
    if sum(size[i] for i in idx) > total * 4 // 2:
        bad.append(f"{name} edge")
print("fail: uncovered " + ", ".join(bad) if bad else "ok")
' "$W" "$H" "$COLOR" "$TOL")
  echo "t=${t}s $result" | tee -a "$OUT/fillcheck.txt"
  [[ $result == ok ]] || status=1
done
if [[ $status -eq 0 ]]; then echo "PASS: panes cover the frame"; else echo "FAIL: uncovered area (fillcheck.txt)"; fi
exit "$status"