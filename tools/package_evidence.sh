#!/usr/bin/env bash
# Build a deterministic evidence ZIP for one hunt lane.
# Usage: package_evidence.sh <lane-dir> [outdir]
set -euo pipefail

lane=${1:?usage: package_evidence.sh <lane-dir> [outdir]}
dir=$(realpath "$lane")
name=$(basename "$dir")
ts=$(date -u +%Y%m%dT%H%M%SZ)
out=${2:-/home/fazuh/Work/BugBounty/hunt/evidence}
staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT

mkdir -p "$out"
out=$(realpath "$out")
cp -a "$dir" "$staging/$name"

# Hash every payload before hashing the archive, so a rebuilt ZIP can be diffed.
( cd "$staging/$name" && find . -type f ! -name SHA256SUMS.txt -print0 \
  | sort -z | xargs -0 sha256sum > SHA256SUMS.txt )

zipfile="$out/${name}-${ts}.zip"
( cd "$staging" && zip -qr -X "$zipfile" "$name" )
sha256sum "$zipfile" | tee "$zipfile.sha256"
wc -c < "$zipfile" | awk '{print "bytes: "$1}'
