#!/usr/bin/env bash
# End-to-end smoke test for a seeded zb serve: seed a disposable store,
# start `zb serve` on a free port, wait for /api/health, check the UI shell,
# set up and log in to the web session, assert data counts and list filters,
# compare the MCP tool surface over HTTP and stdio, then SIGTERM the server
# and require a clean exit.
#
# Prerequisites (built once by scripts/local-dev.sh): target/debug/zb and a
# built frontend in crates/cli/web-dist/. Evidence is written under
# target/local-dev/ (smoke.log, smoke-evidence/, smoke/serve.log).

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BASE="$REPO_ROOT/target/local-dev"
RUN="$BASE/smoke"
STORE="$RUN/store"
HOME_DIR="$RUN/home"
CONFIG_DIR="$RUN/config"
CACHE_DIR="$RUN/cache"
TOKEN="$RUN/serve-token"
ADMIN_TOKEN="$RUN/admin-token"
SERVE_LOG="$RUN/serve.log"
EVIDENCE="$BASE/smoke-evidence"
SMOKE_LOG="$BASE/smoke.log"
ZB="$REPO_ROOT/target/debug/zb"
WEB_DIST="$REPO_ROOT/crates/cli/web-dist/index.html"
PASSWORD="smoke-test-password"
COOKIE="$EVIDENCE/cookies.txt"

mkdir -p "$BASE"
if [ ! -x "$ZB" ]; then
  echo "smoke: $ZB is missing; run scripts/local-dev.sh once to build it" >&2
  exit 2
fi
if [ ! -f "$WEB_DIST" ]; then
  echo "smoke: the web UI is not built ($WEB_DIST); run scripts/local-dev.sh once" >&2
  exit 2
fi

rm -rf "$RUN" "$EVIDENCE"
mkdir -p "$RUN" "$HOME_DIR" "$CONFIG_DIR" "$CACHE_DIR" "$EVIDENCE"
: >"$SMOKE_LOG"

note() { printf '%s\n' "$*" | tee -a "$SMOKE_LOG"; }
pass() { printf 'PASS: %s\n' "$*" | tee -a "$SMOKE_LOG"; }
fail() {
  printf 'FAIL: %s\n' "$*" | tee -a "$SMOKE_LOG" >&2
  exit 1
}

export HOME="$HOME_DIR"
export XDG_CONFIG_HOME="$CONFIG_DIR"
export XDG_CACHE_HOME="$CACHE_DIR"
export ZUBUG_CACHE="$CACHE_DIR/zubug"
export ZUBUG_CONFIG_DIR="$CONFIG_DIR/zubug"
export ZUBUG_DATA="$STORE"
export ZUBUG_WEB_DATA_DIR="$STORE"

"$ZB" init >/dev/null
ZB_BIN="$ZB" python3 "$REPO_ROOT/scripts/seed-store.py" --root "$STORE" --scale small \
  >"$RUN/seed.log" 2>&1 || {
  cat "$RUN/seed.log" >&2
  fail "seed-store.py failed"
}
note "seeded store: $(grep -m1 '^platforms:' "$RUN/seed.log")"

(
  umask 077
  python3 -c 'import secrets; print(secrets.token_hex(32))' >"$TOKEN"
  python3 -c 'import secrets; print(secrets.token_hex(32))' >"$ADMIN_TOKEN"
)
chmod 600 "$TOKEN" "$ADMIN_TOKEN"
TOKEN_VALUE="$(cat "$TOKEN")"

"$ZB" serve --bind 127.0.0.1 --port 0 --token-file "$TOKEN" --admin-token-file "$ADMIN_TOKEN" >"$SERVE_LOG" 2>&1 &
SERVE_PID=$!

cleanup() {
  kill -TERM "$SERVE_PID" 2>/dev/null || true
  wait "$SERVE_PID" 2>/dev/null || true
}
trap cleanup EXIT

PORT=""
for _ in $(seq 1 200); do
  PORT="$(grep -o 'http://127.0.0.1:[0-9]*' "$SERVE_LOG" | head -n 1 | cut -d: -f3 || true)"
  [ -n "$PORT" ] && break
  if ! kill -0 "$SERVE_PID" 2>/dev/null; then
    cat "$SERVE_LOG" >&2
    fail "zb serve exited during startup"
  fi
  sleep 0.1
done
[ -n "$PORT" ] || {
  cat "$SERVE_LOG" >&2
  fail "zb serve never printed a listening address"
}
URL="http://127.0.0.1:$PORT"
pass "zb serve listening on $URL (PID $SERVE_PID)"

python3 - "$URL/api/health" <<'PY' || fail "/api/health did not become ready"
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
    except Exception as error:  # noqa: BLE001 - retry until the deadline
        last = error
    time.sleep(0.2)
print(f"health check failed: {last}", file=sys.stderr)
sys.exit(1)
PY
curl -sS "$URL/api/health" -o "$EVIDENCE/health.json"
pass "/api/health ready ($(cat "$EVIDENCE/health.json"))"

jget() { # jget <json-file> <dotted.path>
  python3 - "$1" "$2" <<'PY'
import json
import sys

with open(sys.argv[1]) as handle:
    value = json.load(handle)
for key in sys.argv[2].split("."):
    if isinstance(value, list):
        value = value[int(key)]
    elif isinstance(value, dict):
        value = value.get(key)
    else:
        value = None
    if value is None:
        break
if value is None:
    print("")
elif isinstance(value, (int, float, str)):
    print(value)
else:
    print(json.dumps(value))
PY
}

assert_gt0() { # assert_gt0 <json-file> <path> <label>
  local value
  value="$(jget "$1" "$2")"
  case "$value" in
    '' | 0 | null | '[]' | '{}') fail "$3: $2 is '$value', want > 0" ;;
  esac
  pass "$3 ($2=$value)"
}

assert_zero() { # assert_zero <json-file> <path> <label>
  local value
  value="$(jget "$1" "$2")"
  case "$value" in
    0 | '' | null | '[]') pass "$3 ($2 is empty)" ;;
    *) fail "$3: $2 is '$value', want empty" ;;
  esac
}

assert_eq() { # assert_eq <expected> <actual> <label>
  [ "$1" = "$2" ] || fail "$3: expected '$1', got '$2'"
  pass "$3 ($2)"
}

get_json() { # get_json <name> <path> [cookie]
  local name="$1" path="$2" cookie="${3:-}" code out
  out="$EVIDENCE/$name.json"
  if [ -n "$cookie" ]; then
    code="$(curl -sS -b "$cookie" -o "$out" -w '%{http_code}' "$URL$path")"
  else
    code="$(curl -sS -o "$out" -w '%{http_code}' "$URL$path")"
  fi
  [ "$code" = 200 ] || fail "GET $path -> $code ($(head -c 400 "$out"))"
  echo "$out"
}

post_json() { # post_json <name> <path> <body> [cookie] [expect]
  local name="$1" path="$2" body="$3" cookie="${4:-}" expect="${5:-200}" code out
  out="$EVIDENCE/$name.json"
  if [ -n "$cookie" ]; then
    code="$(curl -sS -b "$cookie" -c "$cookie" -o "$out" -w '%{http_code}' \
      -X POST -H 'Content-Type: application/json' -H "Origin: $URL" -d "$body" "$URL$path")"
  else
    code="$(curl -sS -c "$COOKIE" -o "$out" -w '%{http_code}' \
      -X POST -H 'Content-Type: application/json' -H "Origin: $URL" -d "$body" "$URL$path")"
  fi
  [ "$code" = "$expect" ] || fail "POST $path -> $code, want $expect ($(head -c 400 "$out"))"
  echo "$out"
}

# ---- static shell ----
CODE="$(curl -sS -o "$EVIDENCE/root.html" -w '%{http_code}' "$URL/")"
[ "$CODE" = 200 ] || fail "GET / -> $CODE"
grep -q 'id="root"' "$EVIDENCE/root.html" || fail "GET / is not the SPA shell"
pass "GET / -> 200 (SPA shell)"

# ---- web auth: first-run setup, logout, login ----
me="$(get_json auth-me-setup /api/auth/me)"
[ "$(jget "$me" needs_setup)" = "True" ] || fail "/api/auth/me does not ask for setup"
post_json auth-setup /api/auth/setup "{\"password\":\"$PASSWORD\"}" >/dev/null
me="$(get_json auth-me-in /api/auth/me "$COOKIE")"
assert_eq "True" "$(jget "$me" authenticated)" "setup session authenticates"
post_json auth-logout /api/auth/logout '{}' "$COOKIE" >/dev/null
me="$(get_json auth-me-out /api/auth/me "$COOKIE")"
assert_eq "False" "$(jget "$me" authenticated)" "logout revokes the session"
post_json auth-login /api/auth/login "{\"password\":\"$PASSWORD\"}" >/dev/null
me="$(get_json auth-me-login /api/auth/me "$COOKIE")"
assert_eq "True" "$(jget "$me" authenticated)" "login with the web password"

# ---- data counts ----
overview="$(get_json overview /api/overview "$COOKIE")"
for key in programs findings hunts events ledger platforms; do
  assert_gt0 "$overview" "totals.$key" "overview has $key"
done
programs="$(get_json programs /api/programs "$COOKIE")"
assert_gt0 "$programs" count "programs list"
findings="$(get_json findings /api/findings "$COOKIE")"
assert_gt0 "$findings" total "findings list"
hunts="$(get_json hunts /api/hunts "$COOKIE")"
assert_gt0 "$hunts" total "hunts list"
agents="$(get_json agents /api/agents "$COOKIE")"
assert_gt0 "$agents" count "agents presence"

# ---- filter spot-checks: a matching value and an empty value each ----
platform="$(jget "$programs" "programs.0.platform")"
handle="$(jget "$programs" "programs.0.handle")"
finding_program="$(jget "$findings" "findings.0.program")"
hunt_program="$(jget "$hunts" "hunts.0.program")"

assert_gt0 "$(get_json programs-open "/api/programs?state=open" "$COOKIE")" count "programs state=open"
assert_gt0 "$(get_json programs-platform "/api/programs?platform=$platform" "$COOKIE")" count "programs platform=$platform"
assert_gt0 "$(get_json programs-bounties '/api/programs?bounties=true' "$COOKIE")" count "programs bounties=true"
assert_gt0 "$(get_json programs-tag '/api/programs?tag=web' "$COOKIE")" count "programs tag=web"
assert_gt0 "$(get_json programs-q "/api/programs?q=$handle" "$COOKIE")" count "programs q=$handle"
assert_zero "$(get_json programs-q-empty '/api/programs?q=zz-no-match' "$COOKIE")" count "programs q=zz-no-match"
assert_gt0 "$(get_json findings-state '/api/findings?state=provisional' "$COOKIE")" total "findings state=provisional"
assert_gt0 "$(get_json findings-sev-high '/api/findings?severity=high' "$COOKIE")" total "findings severity=high"
assert_gt0 "$(get_json findings-sev-critical '/api/findings?severity=critical' "$COOKIE")" total "findings severity=critical"
assert_gt0 "$(get_json findings-program "/api/findings?program=$finding_program" "$COOKIE")" total "findings program=$finding_program"
assert_zero "$(get_json findings-program-empty '/api/findings?program=zz-no-program' "$COOKIE")" total "findings program=zz-no-program"
assert_gt0 "$(get_json hunts-state '/api/hunts?state=open' "$COOKIE")" total "hunts state=open"
assert_gt0 "$(get_json hunts-program "/api/hunts?program=$hunt_program" "$COOKIE")" total "hunts program=$hunt_program"
assert_gt0 "$(get_json hunts-q '/api/hunts?q=wave' "$COOKIE")" total "hunts q=wave"
assert_zero "$(get_json hunts-q-empty '/api/hunts?q=zz-no-match' "$COOKIE")" total "hunts q=zz-no-match"

# ---- MCP: initialize + tools/list over HTTP, same count over stdio ----
mcp_call() { # mcp_call <name> <method> [session]
  local name="$1" method="$2" session="${3:-}" payload
  if [ "$method" = initialize ]; then
    payload='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{"zb_api":{"protocol":1,"min_protocol":1,"max_protocol":1}},"clientInfo":{"name":"smoke","version":"0"}}}'
  else
    payload='{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
  fi
  local args=(-sS -D "$EVIDENCE/$name.headers" -o "$EVIDENCE/$name.json" -X POST "$URL/mcp"
    -H 'Content-Type: application/json' -H "Authorization: Bearer $TOKEN_VALUE" -d "$payload")
  if [ -n "$session" ]; then
    args+=(-H "Mcp-Session-Id: $session")
  fi
  curl "${args[@]}"
}

mcp_call mcp-init initialize
SESSION="$(awk 'tolower($1) == "mcp-session-id:" { print $2 }' "$EVIDENCE/mcp-init.headers" | tr -d '\r' | head -n 1)"
[ -n "$SESSION" ] || fail "MCP initialize returned no Mcp-Session-Id"
mcp_call mcp-tools tools/list "$SESSION"
HTTP_TOOLS="$(python3 -c 'import json, sys; print(len(json.load(open(sys.argv[1]))["result"]["tools"]))' "$EVIDENCE/mcp-tools.json")"
STDIO_TOOLS="$(python3 - "$ZB" <<'PY'
import json
import subprocess
import sys

proc = subprocess.Popen(
    [sys.argv[1], "mcp"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.DEVNULL,
    text=True,
)


def rpc(message):
    proc.stdin.write(json.dumps(message) + "\n")
    proc.stdin.flush()
    return json.loads(proc.stdout.readline())


rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
    "protocolVersion": "2025-06-18",
    "capabilities": {"zb_api": {"protocol": 1, "min_protocol": 1, "max_protocol": 1}},
    "clientInfo": {"name": "smoke", "version": "0"},
}})
tools = rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
print(len(tools["result"]["tools"]))
proc.stdin.close()
proc.wait(timeout=10)
PY
)"
assert_eq "$STDIO_TOOLS" "$HTTP_TOOLS" "MCP tools/list count matches stdio"

# ---- SIGTERM: clean exit ----
kill -TERM "$SERVE_PID"
STATUS=0
wait "$SERVE_PID" || STATUS=$?
[ "$STATUS" = 0 ] || fail "zb serve exited $STATUS after SIGTERM, want 0"
trap - EXIT
if grep -qi 'panic' "$SERVE_LOG"; then
  fail "zb serve log contains a panic"
fi
pass "SIGTERM clean exit"

note "smoke: PASS (evidence in $EVIDENCE, server log $SERVE_LOG)"
