#!/usr/bin/env bash
# frames.sh: exact frames at given timestamps plus a contact sheet.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: frames.sh <video> <out-dir> [--sheet N] [<seconds>...]

Writes f_<seconds>.png for each timestamp, and sheet.png with N frames
spaced evenly over the video (default 6, 0 for none). sheet.txt lists the
time of each sheet tile, left to right, top to bottom.
USAGE
}

die() { echo "frames.sh: $*" >&2; exit 1; }
SHEET=6
args=()
while [[ $# -gt 0 ]]; do
  case $1 in
    --sheet) SHEET=$2; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    -*) die "unknown option: $1" ;;
    *) args+=("$1"); shift ;;
  esac
done
[[ ${#args[@]} -ge 2 ]] || { usage >&2; exit 2; }
VIDEO=${args[0]} OUT=${args[1]}
[[ -f $VIDEO ]] || die "video not found: $VIDEO"
[[ $SHEET =~ ^[0-9]+$ ]] || die "--sheet takes a whole number"
mkdir -p "$OUT"

DUR=$(ffprobe -v error -show_entries format=duration -of default=nw=1:nk=1 "$VIDEO")
[[ $DUR =~ ^[0-9.]+$ ]] || die "cannot read the duration of $VIDEO"

grab() { ffmpeg -nostdin -loglevel error -y -ss "$1" -i "$VIDEO" -frames:v 1 "$2"; }

for t in "${args[@]:2}"; do
  [[ $t =~ ^[0-9]+([.][0-9]+)?$ ]] || die "not a timestamp: $t"
  awk -v t="$t" -v d="$DUR" 'BEGIN { exit !(t < d) }' || die "timestamp $t is past the end ($DUR s)"
  grab "$t" "$OUT/f_$t.png"
  echo "$OUT/f_$t.png"
done

if [[ $SHEET -gt 0 ]]; then
  cols=3; [[ $SHEET -lt 3 ]] && cols=$SHEET
  rows=$(( (SHEET + cols - 1) / cols ))
  : >"$OUT/sheet.txt"
  for ((i = 0; i < SHEET; i++)); do
    t=$(awk -v d="$DUR" -v i="$i" -v n="$SHEET" 'BEGIN { printf "%.2f", d * (i + 0.5) / n }')
    grab "$t" "$OUT/.sheet_$i.png"
    echo "$i $t" >>"$OUT/sheet.txt"
  done
  ffmpeg -nostdin -loglevel error -y -start_number 0 -i "$OUT/.sheet_%d.png" \
    -vf "scale=640:-2,tile=${cols}x${rows}" -frames:v 1 "$OUT/sheet.png"
  rm -f "$OUT"/.sheet_*.png
  echo "$OUT/sheet.png ($SHEET frames, ${cols}x${rows}; times in sheet.txt)"
fi