#!/bin/sh
set -eu

bind="${OPTMEM_BIND:-0.0.0.0:8787}"
token_file="${OPTMEM_TOKEN_FILE:-/data/optmem-mcp-token}"
memory_dir="${OPTMEM_MEMORY_DIR:-/data/memory}"

set -- --transport http --bind "$bind" --token-file "$token_file" --memory-dir "$memory_dir" --init
if [ -n "${OPTMEM_ALLOWED_HOST:-}" ]; then
  set -- "$@" --allowed-host "$OPTMEM_ALLOWED_HOST"
fi

exec optmem-mcp "$@"
