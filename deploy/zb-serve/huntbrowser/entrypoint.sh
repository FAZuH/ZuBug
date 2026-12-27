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

if [ -n "${HUNTBROWSER_ALLOWED_HOST:-}" ]; then
  set -- "$@" --allowed-hosts "$HUNTBROWSER_ALLOWED_HOST"
fi

exec node /app/node_modules/@playwright/mcp/cli.js "$@"
