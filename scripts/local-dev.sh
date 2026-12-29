#!/usr/bin/env bash
# One-command local zb stack: build the web UI and the zb binary, seed a
# disposable store under target/local-dev/, then run `zb serve` on loopback.
#
# Usage: scripts/local-dev.sh [--port N] [--seed-scale tiny|small|large]
#                             [--detach] [--stop] [--clean]
#
# Everything the stack writes lives under target/local-dev/ (gitignored):
#   store/   the seeded zb store (ZUBUG_DATA)
#   home/    isolated HOME for the serve process
#   config/  isolated XDG config
#   cache/   isolated XDG cache
#   serve-token, admin-token, serve.pid, serve.log
#
# --stop only signals the PID recorded in serve.pid; --clean removes
# target/local-dev/ and nothing else.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BASE="$REPO_ROOT/target/local-dev"
STORE="$BASE/store"
HOME_DIR="$BASE/home"
CONFIG_DIR="$BASE/config"
CACHE_DIR="$BASE/cache"
TOKEN="$BASE/serve-token"
ADMIN_TOKEN="$BASE/admin-token"
PIDFILE="$BASE/serve.pid"
LOG="$BASE/serve.log"
ZB="$REPO_ROOT/target/debug/zb"

PORT=7700
SEED_SCALE=small
DETACH=0
ACTION=run

usage() {
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"
}

while [ $# -gt 0 ]; do
  case "$1" in
    --port)
      [ $# -ge 2 ] || { echo "--port needs a value" >&2; exit 2; }
      PORT="$2"
      shift 2
      ;;
    --seed-scale)
      [ $# -ge 2 ] || { echo "--seed-scale needs a value" >&2; exit 2; }
      SEED_SCALE="$2"
      shift 2
      ;;
    --detach)
      DETACH=1
      shift
      ;;
    --stop)
      ACTION=stop
      shift
      ;;
    --clean)
      ACTION=clean
      shift
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

case "$PORT" in
  '' | *[!0-9]*) echo "--port must be a number, got '$PORT'" >&2; exit 2 ;;
esac
if [ "$PORT" -lt 1 ] || [ "$PORT" -gt 65535 ]; then
  echo "--port must be between 1 and 65535" >&2
  exit 2
fi
case "$SEED_SCALE" in
  tiny | small | large) ;;
  *) echo "--seed-scale must be tiny, small or large" >&2; exit 2 ;;
esac

port_is_free() {
  python3 - "$PORT" <<'PY'
import socket
import sys

sock = socket.socket()
try:
    sock.bind(("127.0.0.1", int(sys.argv[1])))
except OSError as error:
    print(f"port {sys.argv[1]} is not available: {error}", file=sys.stderr)
    sys.exit(1)
finally:
    sock.close()
PY
}

wait_health() {
  python3 - "$1" <<'PY'
import sys
import time
import urllib.request

url = sys.argv[1]
deadline = time.time() + 20
last = None
while time.time() < deadline:
    try:
        with urllib.request.urlopen(url, timeout=1) as response:
            if response.status == 200:
                sys.exit(0)
    except Exception as error:  # noqa: BLE001 - keep retrying until the deadline
        last = error
    time.sleep(0.2)
print(f"server did not become healthy at {url}: {last}", file=sys.stderr)
sys.exit(1)
PY
}

recorded_pid() {
  [ -f "$PIDFILE" ] && cat "$PIDFILE"
}

stop_server() {
  local pid
  pid="$(recorded_pid)"
  if [ -z "$pid" ]; then
    echo "no recorded zb serve PID ($PIDFILE)"
    return 0
  fi
  if ! kill -0 "$pid" 2>/dev/null; then
    echo "zb serve is not running (stale PID $pid); removing $PIDFILE"
    rm -f "$PIDFILE"
    return 0
  fi
  if [ -r "/proc/$pid/cmdline" ]; then
    local cmdline
    cmdline="$(tr '\0' ' ' <"/proc/$pid/cmdline")"
    case "$cmdline" in
      *serve*) ;;
      *)
        echo "refusing to signal PID $pid: it is not a zb serve process" >&2
        return 1
        ;;
    esac
  fi
  echo "stopping zb serve (PID $pid)"
  kill -TERM "$pid" 2>/dev/null || true
  for _ in $(seq 1 100); do
    if ! kill -0 "$pid" 2>/dev/null; then
      rm -f "$PIDFILE"
      echo "stopped"
      return 0
    fi
    sleep 0.1
  done
  echo "zb serve (PID $pid) did not exit after SIGTERM; leaving it running" >&2
  return 1
}

clean_all() {
  if [ ! -e "$BASE" ]; then
    echo "nothing to clean ($BASE does not exist)"
    return 0
  fi
  if [ -L "$BASE" ]; then
    echo "refusing to clean: $BASE is a symlink" >&2
    return 1
  fi
  if [ "$BASE" != "$REPO_ROOT/target/local-dev" ]; then
    echo "refusing to clean: unexpected path $BASE" >&2
    return 1
  fi
  stop_server || true
  rm -rf -- "$BASE"
  echo "removed $BASE"
}

if [ "$ACTION" = stop ]; then
  stop_server
  exit $?
fi

if [ "$ACTION" = clean ]; then
  clean_all
  exit $?
fi

echo "building web UI (npm ci + build)"
(
  cd "$REPO_ROOT/web"
  npm ci --no-audit --no-fund
  npm run build
)

echo "building zb"
(
  cd "$REPO_ROOT"
  CARGO_TARGET_DIR="$REPO_ROOT/target" cargo build --locked --bin zb
)

if [ ! -x "$ZB" ]; then
  echo "zb build did not produce $ZB" >&2
  exit 1
fi

mkdir -p "$BASE" "$HOME_DIR" "$CONFIG_DIR" "$CACHE_DIR"

export HOME="$HOME_DIR"
export XDG_CONFIG_HOME="$CONFIG_DIR"
export XDG_CACHE_HOME="$CACHE_DIR"
export ZUBUG_CACHE="$CACHE_DIR/zubug"
export ZUBUG_CONFIG_DIR="$CONFIG_DIR/zubug"
export ZUBUG_DATA="$STORE"
export ZUBUG_WEB_DATA_DIR="$STORE"

if [ ! -f "$STORE/store.db" ]; then
  "$ZB" init
  ZB_BIN="$ZB" python3 "$REPO_ROOT/scripts/seed-store.py" --root "$STORE" --scale "$SEED_SCALE"
else
  echo "reusing seeded store at $STORE (use --clean to reseed)"
fi

if [ ! -s "$TOKEN" ]; then
  (
    umask 077
    python3 -c 'import secrets; print(secrets.token_hex(32))' >"$TOKEN"
  )
fi
chmod 600 "$TOKEN"
if [ ! -s "$ADMIN_TOKEN" ]; then
  (
    umask 077
    python3 -c 'import secrets; print(secrets.token_hex(32))' >"$ADMIN_TOKEN"
  )
fi
chmod 600 "$ADMIN_TOKEN"

URL="http://127.0.0.1:$PORT"

if [ -f "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
  echo "stopping the previously recorded zb serve"
  stop_server
fi

if [ "$DETACH" = 1 ]; then
  port_is_free
  nohup "$ZB" serve --bind 127.0.0.1 --port "$PORT" --token-file "$TOKEN" --admin-token-file "$ADMIN_TOKEN" >>"$LOG" 2>&1 &
  echo $! >"$PIDFILE"
  if ! wait_health "$URL/api/health"; then
    tail -n 20 "$LOG" >&2 || true
    exit 1
  fi
  echo "zb serve detached (PID $(cat "$PIDFILE")); log: $LOG"
else
  port_is_free
  "$ZB" serve --bind 127.0.0.1 --port "$PORT" --token-file "$TOKEN" --admin-token-file "$ADMIN_TOKEN" &
  serve_pid=$!
  echo "$serve_pid" >"$PIDFILE"
  cleanup_fg() {
    kill -TERM "$serve_pid" 2>/dev/null || true
    wait "$serve_pid" 2>/dev/null || true
    rm -f "$PIDFILE"
  }
  trap 'cleanup_fg; exit 130' INT TERM
  trap cleanup_fg EXIT
  wait "$serve_pid" || true
  trap - INT TERM EXIT
  rm -f "$PIDFILE"
fi

cat <<EOF
web UI:             $URL
MCP endpoint:       $URL/mcp
Admin MCP endpoint: $URL/admin/mcp
store:              $STORE
token file:         $TOKEN (0600)
admin token file:   $ADMIN_TOKEN (0600)
EOF
if [ "$DETACH" = 1 ]; then
  cat <<EOF
first run: open $URL and set the web password (stored in $STORE/auth.db)
later:     log in with that password; stop with: scripts/local-dev.sh --stop
EOF
fi
