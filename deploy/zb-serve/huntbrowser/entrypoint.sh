#!/bin/sh
set -eu

set -- \
  --browser chromium \
  --headless \
  --isolated \
  --no-sandbox \
  --port 8931 \
  --host 0.0.0.0 \
  --proxy-server http://egress-proxy:3128 \
  --config /etc/playwright-mcp/config.json

# The relay connects with Host huntbrowser:8931; the public Host stays allowed
# for direct checks.
allowed="huntbrowser:8931"
if [ -n "${HUNTBROWSER_ALLOWED_HOST:-}" ]; then
  allowed="$allowed,$HUNTBROWSER_ALLOWED_HOST"
fi
set -- "$@" --allowed-hosts "$allowed"

exec node /app/node_modules/@playwright/mcp/cli.js "$@"
