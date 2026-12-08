#!/usr/bin/env bash
# Build a deterministic evidence ZIP for one finding.
# Usage: package_evidence.sh <finding-dir>
set -euo pipefail

finding=${1:?usage: package_evidence.sh <finding-dir>}
finding=$(realpath "$finding")
evidence="$finding/.scratch/evidence"
[ -d "$evidence" ] || { echo "error: no evidence directory: $evidence" >&2; exit 1; }

slug=$(basename "$finding")
scratch="$finding/.scratch"
staging="$scratch/evidence-staging"
zipfile="$scratch/${slug}-evidence.zip"
trap 'rm -rf "$staging"' EXIT

rm -rf "$staging"
mkdir -p "$staging/evidence"

# Sorted file list: the archive order never depends on readdir.
( cd "$evidence" && find . -type f | LC_ALL=C sort ) > "$staging/files.txt"

while IFS= read -r f; do
  mkdir -p "$staging/evidence/$(dirname "$f")"
  cp "$evidence/$f" "$staging/evidence/$f"
done < "$staging/files.txt"

# Hash every payload before hashing the archive, so a rebuilt ZIP can be diffed.
( cd "$staging/evidence" && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum ) > "$staging/SHA256SUMS.txt"

# Fixed mtimes make the archive byte-identical across runs.
find "$staging" -exec touch -d 1980-01-01 {} +

{
  echo SHA256SUMS.txt
  sed 's|^\./|evidence/|' "$staging/files.txt"
} | ( cd "$staging" && zip -q -X "$zipfile" -@ )

sha256sum "$zipfile" > "$zipfile.sha256"
cat "$zipfile.sha256"
wc -c < "$zipfile" | awk '{print "bytes: "$1}'
