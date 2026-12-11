#!/usr/bin/env bash
# scan.sh: forbidden-string scan over a video's file name, metadata and frame text.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: scan.sh <video> <out-dir> [--patterns <file>] [--every S]

Checks the file name, the container and stream metadata, and the OCR text of
one frame every S seconds (default 2) against forbidden patterns: one
extended regex per line in <file>, plus built-in ones (home paths, session
IDs, tailnet and LAN addresses, this machine's hostname and user name).
Put lane names, internal IDs and anything else the finding must not show in
<file>.

Writes ocr/<n>.png, ocr/<n>.txt and hits.txt in <out-dir>.
Exit: 0 clean, 1 hits, 2 OCR skipped (tesseract missing) with no other hit.
USAGE
}

die() { echo "scan.sh: $*" >&2; exit 3; }
# A tool failure must not look like "1 hits".
trap 'echo "scan.sh: failed at line $LINENO" >&2; exit 3' ERR
PATTERNS='' EVERY=2
args=()
while [[ $# -gt 0 ]]; do
  case $1 in
    --patterns) PATTERNS=$2; shift 2 ;;
    --every) EVERY=$2; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    -*) die "unknown option: $1" ;;
    *) args+=("$1"); shift ;;
  esac
done
[[ ${#args[@]} -eq 2 ]] || { usage >&2; exit 3; }
VIDEO=${args[0]} OUT=${args[1]}
[[ -f $VIDEO ]] || die "video not found: $VIDEO"
[[ -z $PATTERNS || -f $PATTERNS ]] || die "patterns file not found: $PATTERNS"
[[ $EVERY =~ ^[0-9]+([.][0-9]+)?$ ]] || die "--every takes seconds"
mkdir -p "$OUT/ocr"

esc() { printf '%s' "$1" | sed 's/[][\.*^$|+?(){}]/\\&/g'; }
PAT=$(mktemp -p "$OUT" .patterns.XXXXXX)
trap 'rm -f "$PAT"' EXIT
{
  echo '/home/[A-Za-z0-9._-]+'
  echo '/root/'
  echo 'ses_[A-Za-z0-9]{6,}'
  echo '(^|[^0-9])100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.[0-9]+\.[0-9]+'
  echo '(^|[^0-9])192\.168\.[0-9]+\.[0-9]+'
  host=$(hostname 2>/dev/null || cat /etc/hostname 2>/dev/null || true)
  [[ ${#host} -ge 3 ]] && esc "$host" && echo
  user=${USER:-$(id -un 2>/dev/null || true)}
  [[ ${#user} -ge 3 ]] && esc "$user" && echo
  [[ -n $PATTERNS ]] && grep -v -e '^[[:space:]]*$' -e '^#' "$PATTERNS"
} >"$PAT" || true

# grep exits 2 on a bad regex, which would otherwise read as "no hit".
rc=0
grep -q -E -f "$PAT" </dev/null || rc=$?
[[ $rc -le 1 ]] || die "invalid regex in the patterns"

: >"$OUT/hits.txt"
hit() { echo "$1" | tee -a "$OUT/hits.txt"; }
check() {
  local source=$1 text=$2 line
  while IFS= read -r line; do
    hit "$source: $line"
  done < <(printf '%s\n' "$text" | grep -n -i -E -f "$PAT" || true)
}

check "file name" "$(basename "$VIDEO")"
check "metadata" "$(ffprobe -v error -show_entries format_tags:stream_tags -of default=nw=1 "$VIDEO")"

OCR=ran
if command -v tesseract >/dev/null; then
  rm -f "$OUT"/ocr/*.png "$OUT"/ocr/*.txt
  ffmpeg -nostdin -loglevel error -y -i "$VIDEO" -vf "fps=1/$EVERY,scale=iw*2:ih*2" "$OUT/ocr/%04d.png"
  for png in "$OUT"/ocr/*.png; do
    base=${png%.png}
    tesseract "$png" "$base" >/dev/null 2>&1 || die "tesseract failed on $png"
    n=${base##*/}
    t=$(awk -v n="$n" -v e="$EVERY" 'BEGIN { printf "%.1f", (n - 1) * e }')
    check "frame ~${t}s (ocr/$n.txt)" "$(cat "$base.txt")"
  done
  echo "OCR: $(find "$OUT/ocr" -name '*.txt' | wc -l) frames"
else
  OCR=skipped
  echo "OCR: skipped (tesseract not found)"
fi

if [[ -s $OUT/hits.txt ]]; then
  echo "FAIL: $(wc -l <"$OUT/hits.txt") hits (hits.txt)"
  exit 1
fi
if [[ $OCR == skipped ]]; then
  echo "INCOMPLETE: no hit in file name or metadata; frame text not scanned"
  exit 2
fi
echo "PASS: no forbidden string"