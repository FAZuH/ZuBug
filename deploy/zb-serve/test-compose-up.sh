#!/usr/bin/env bash
# Start the whole compose.yaml under its own project name, port and volumes, and
# check the board and the clean browser behind the proxy. Removes what it
# started.
#
# With ZB_SERVE_IMAGE_TAG set, zb-serve:<tag>, zb-board:<tag>, zb-proxy:<tag>,
# zb-huntbrowser:<tag>, zb-huntbrowser-relay:<tag>, zb-egress-proxy:<tag> and
# zb-login-browser:<tag> are used as they are (CI builds them first); without
# it all are built as :test.
set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
WORK="${RUNNER_TEMP:-$SCRIPT_DIR/../../target}/zb-compose-up-$$"
BUILD=()
TAG=${ZB_SERVE_IMAGE_TAG:-}
if [ -z "$TAG" ]; then
  TAG="test"
  BUILD=(--build)
fi
PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
BASE="http://127.0.0.1:$PORT"
# Markers that must never show up in a log.
TASK_TEXT="task-text-marker-$$"
PASSWORD="compose-test-password-$$"
VNC_PASSWORD="compose-vnc-password-$$"
PROJECT="zb-up-test-$$"

compose() {
  env -i "PATH=$PATH" "HOME=${HOME:-/dev/null}" ${DOCKER_HOST:+"DOCKER_HOST=$DOCKER_HOST"} \
    "ZB_SERVE_IMAGE_TAG=$TAG" "ZB_SERVE_PORT=$PORT" \
    "ZB_SERVE_HUNTBROWSER_ALLOWED_HOST=127.0.0.1:$PORT" \
    "ZB_SERVE_LOGIN_BROWSER_HOSTS=203.0.113.10" \
    docker compose --env-file /dev/null -p "$PROJECT" -f "$SCRIPT_DIR/compose.yaml" "$@"
}

PUB_NET=""
PUB6_NET=""
PRIV_NET=""
ORIGIN=""
ORIGIN6=""
PRIVC=""
cleanup() {
  status=$?
  if [ "$status" != 0 ]; then
    compose --profile login-browser ps -a || true
    compose --profile login-browser logs --tail 50 || true
  fi
  compose --profile login-browser down -v --remove-orphans >/dev/null 2>&1 || true
  [ -z "$ORIGIN" ] || docker rm -f "$ORIGIN" >/dev/null 2>&1 || true
  [ -z "$ORIGIN6" ] || docker rm -f "$ORIGIN6" >/dev/null 2>&1 || true
  [ -z "$PRIVC" ] || docker rm -f "$PRIVC" >/dev/null 2>&1 || true
  [ -z "$PUB_NET" ] || docker network rm "$PUB_NET" >/dev/null 2>&1 || true
  [ -z "$PUB6_NET" ] || docker network rm "$PUB6_NET" >/dev/null 2>&1 || true
  [ -z "$PRIV_NET" ] || docker network rm "$PRIV_NET" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

expect() { # <what> <expected> <actual>
  if [ "$2" != "$3" ]; then
    echo "FAIL $1: expected $2, got $3" >&2
    exit 1
  fi
  echo "PASS $1: $3"
}

status() { curl -s -o /dev/null -w '%{http_code}' --max-time 20 "$@" || true; }
# Run by an agent (token) or the operator (login cookie). Secrets stay in files.
agent() { # <name> <curl args...>
  local name=$1
  shift
  curl -s --max-time 20 -H "@$WORK/bearer" -H "x-board-profile: $name" -H 'Content-Type: application/json' "$@"
}
agent_status() {
  local name=$1
  shift
  agent "$name" -o /dev/null -w '%{http_code}' "$@" || true
}
json() { python3 -c 'import json, sys; d = json.load(sys.stdin); print(eval(sys.argv[1], {}, {"d": d}))' "$1"; }
new_task() { # <channel> <text>
  agent agent-a -d "{\"channel\":\"$1\",\"text\":\"$2\"}" "$BASE/board/api/tasks" | json 'd["task"]["id"]'
}
task_state() { agent agent-a "$BASE/board/api/messages/$1" | json 'd["message"]["task"]["state"]'; }
# Runs compose quietly, showing its output when it fails.
compose_quiet() {
  local out
  if ! out=$(compose "$@" 2>&1); then
    echo "$out" >&2
    return 1
  fi
}
# After a stop or kill, `compose start` can fail while the container is still
# transitioning. Retry until compose reports the board running.
start_board() {
  local out
  for _ in $(seq 1 30); do
    out=$(compose up -d board 2>&1) && return 0
    sleep 0.5
  done
  echo "$out" >&2
  expect "board start" 0 1
}
# After a restart. `up --wait` would sit out the first health check interval.
wait_board() {
  local state
  for _ in $(seq 1 60); do
    [ "$(agent_status agent-a "$BASE/board/api/me")" != 200 ] || return 0
    state=$(docker inspect -f '{{.State.Status}}' "$(compose ps -a -q board)" 2>/dev/null || true)
    case "$state" in
      exited | dead)
        compose logs --tail 20 board >&2 || true
        expect "board back" 200 "container $state"
        ;;
    esac
    sleep 0.5
  done
  expect "board back" 200 "$(agent_status agent-a "$BASE/board/api/me")"
}
wait_login_browser() {
  for _ in $(seq 1 60); do
    compose --profile login-browser exec -T login-browser \
      curl -fsS http://127.0.0.1:9222/json/version >/dev/null 2>&1 && return 0
    sleep 0.5
  done
  expect "login-browser back" 0 1
}

mkdir -p "$WORK"
chmod 700 "$WORK"
export -f compose
export TAG PORT SCRIPT_DIR PROJECT
cat >"$WORK/zb-mcp" <<'EOF'
#!/usr/bin/env bash
compose exec -T -e ZB_LOGIN_BROWSER_CAP_MS=20000 zb-serve zb "$@"
EOF
chmod +x "$WORK/zb-mcp"
mcp() { # <tool> <json args>
  python3 "$SCRIPT_DIR/../../scripts/zb_mcp.py" --zb "$WORK/zb-mcp" "$1" "$2"
}
(
  umask 077
  openssl rand -hex 32 >"$WORK/serve-token"
  openssl rand -hex 32 >"$WORK/admin-token"
  printf 'Authorization: Bearer %s\n' "$(cat "$WORK/serve-token")" >"$WORK/bearer"
)

[ "${#BUILD[@]}" = 0 ] || compose --profile login-browser build
compose run --rm --no-deps -T --entrypoint zb zb-serve init >/dev/null
compose run --rm --no-deps -T --entrypoint sh zb-serve -c 'umask 077; cat >/data/serve-token' <"$WORK/serve-token"
compose run --rm --no-deps -T --entrypoint sh zb-serve -c 'umask 077; cat >/data/admin-token' <"$WORK/admin-token"
compose up -d --wait --wait-timeout 120
printf '{"password":"%s"}' "$PASSWORD" |
  expect "login setup" 200 "$(status -c "$WORK/cookies" -H 'Content-Type: application/json' --data-binary @- "$BASE/api/auth/setup")"

# The proxy passes /plugin/* through with the bearer token and the server
# refuses a browser Origin on those routes.
API_VERSION=$(curl -s --max-time 20 "$BASE/api/version" |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["api_version"])')
printf '{"api":1,"machine":"proxy-test-box","boot_id":"b-1","zb_version":"%s","ready":{"workspace":true,"model":true,"context_watch":true},"campaign":null,"sessions":[],"slots":[],"findings":[],"quota_wait_until":null,"warnings":[],"applied":[]}' "$API_VERSION" >"$WORK/checkin.json"
checkin() { status -H 'Content-Type: application/json' --data-binary @"$WORK/checkin.json" "$@"; }
expect "plugin check-in without token" 401 "$(checkin "$BASE/plugin/check-in")"
expect "plugin check-in with login cookie" 401 "$(checkin -b "$WORK/cookies" "$BASE/plugin/check-in")"
expect "plugin check-in through proxy" 200 "$(checkin -H "@$WORK/bearer" "$BASE/plugin/check-in")"
expect "plugin check-in foreign origin" 403 "$(checkin -H "@$WORK/bearer" -H 'Origin: http://elsewhere.example' "$BASE/plugin/check-in")"
expect "plugin slot without token" 401 "$(status -X PUT -H 'Content-Type: application/json' -d '{"campaign":"c-1","machine":"proxy-test-box","session":"ses_a1"}' "$BASE/plugin/slots/s-1")"
expect "plugin machine visible" "proxy-test-box" "$(curl -s --max-time 20 -b "$WORK/cookies" "$BASE/api/machines" | json 'd["machines"][0]["name"]')"

# Without a login or token nothing under /board/ answers, and a page leads to the login.
expect "api without login" 401 "$(status "$BASE/board/api/tasks")"
expect "post without login" 401 "$(status -X POST "$BASE/board/api/tasks")"
expect "page without login" "302 $BASE/" "$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' -H 'Accept: text/html' "$BASE/board/c/general")"
expect "forged role" 401 "$(status -H 'X-ZuBug-Role: operator' "$BASE/board/api/tasks")"
expect "wrong token" 401 "$(status -H 'Authorization: Bearer wrong' "$BASE/board/api/tasks")"
expect "foreign origin" 403 "$(agent_status agent-a -H 'Origin: http://elsewhere.example' "$BASE/board/api/tasks")"
expect "page with login" 200 "$(status -b "$WORK/cookies" -H 'Accept: text/html' "$BASE/board/")"
expect "page with the token" 403 "$(agent_status agent-a "$BASE/board/")"
# The page is empty without its script, which it loads from under /board/.
expect "script without login" 401 "$(status "$BASE/board/app.js")"
expect "script with login" "200 text/javascript; charset=utf-8" "$(curl -s -o /dev/null -w '%{http_code} %{content_type}' --max-time 20 -b "$WORK/cookies" "$BASE/board/app.js" || true)"
expect "script with the token" 403 "$(agent_status agent-a "$BASE/board/app.js")"
expect "bare /board" "308 $BASE/board/" "$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' "$BASE/board")"

# The board times: the person saves them, an agent only reads them, and a longer claim is cut to them.
times='{"claimMinutes":10,"claimWarnMinutes":5,"blockDays":14,"blockWarnHours":48}'
times_out='"%s %s %s %s" % (d["claimMinutes"], d["claimWarnMinutes"], d["blockDays"], d["blockWarnHours"])'
settings_of() { agent agent-a "$BASE/board/api/zubug/settings" | json "$times_out"; }
expect "settings default" "60 20 3 24" "$(settings_of)"
expect "agent saves settings" 403 "$(agent_status agent-a -X PUT -d "$times" "$BASE/board/api/zubug/settings")"
expect "save settings" 200 "$(status -b "$WORK/cookies" -X PUT -H 'Content-Type: application/json' -d "$times" "$BASE/board/api/zubug/settings")"
expect "settings saved" "10 5 14 48" "$(settings_of)"
expect "settings out of range" 400 "$(status -b "$WORK/cookies" -X PUT -H 'Content-Type: application/json' -d '{"claimMinutes":61,"claimWarnMinutes":5,"blockDays":14,"blockWarnHours":48}' "$BASE/board/api/zubug/settings")"
capped=$(new_task hunts/x "task-text-marker-$$ capped")
left=$(agent agent-a -d '{"lease":3600}' "$BASE/board/api/tasks/$capped/claim" |
  python3 -c 'import datetime, json, sys; d = json.load(sys.stdin); print(int((datetime.datetime.fromisoformat(d["claim"]["until"].replace("Z", "+00:00")) - datetime.datetime.now(datetime.timezone.utc)).total_seconds()))')
expect "claim cut to the setting" 1 "$(python3 -c 'import sys; print(1 if 540 <= int(sys.argv[1]) <= 620 else 0)' "$left")"

# A block's end lives in the server's own file: the route sets it and the labels follow.
blocked=$(new_task hunts/x "task-text-marker-$$ blocked")
expect "block a task" 200 "$(agent_status agent-b -d '{"reason":"waiting on account"}' "$BASE/board/api/tasks/$blocked/block")"
until=$(agent agent-b -d '{"hours":24}' "$BASE/board/api/tasks/$blocked/block-until" | json 'd["until"]')
expect "block-until 24 hours" 1 "$(python3 -c 'import datetime, sys; secs = (datetime.datetime.fromisoformat(sys.argv[1].replace("Z", "+00:00")) - datetime.datetime.now(datetime.timezone.utc)).total_seconds(); print(1 if 23 * 3600 <= secs <= 24 * 3600 + 600 else 0)' "$until")"
expect "block labels" "$until True" "$(agent observer "$BASE/board/api/messages/$blocked" | json '"%s %s" % (d["message"]["labels"].get("block-until"), bool(d["message"]["labels"].get("blocked-at")))')"
expect "block-until on an unblocked task" 409 "$(agent_status agent-b -d '{"hours":1}' "$BASE/board/api/tasks/$capped/block-until")"
expect "block-until outside range" 400 "$(agent_status agent-b -d '{"hours":721}' "$BASE/board/api/tasks/$blocked/block-until")"
expect "unblock by hand" 200 "$(agent_status agent-b -X POST "$BASE/board/api/tasks/$blocked/unblock")"
expect "labels cleared on unblock" "None None None" "$(agent observer "$BASE/board/api/messages/$blocked" | json '"%s %s %s" % (d["message"]["labels"].get("block-until"), d["message"]["labels"].get("blocked-at"), d["message"]["labels"].get("block-ended"))')"

# Agents hand over work; manage holds in hunts/ only and nothing a caller sends widens it.
id=$(new_task hunts/x "$TASK_TEXT")
claim=$(agent agent-a -d '{"lease":600}' "$BASE/board/api/tasks/$id/claim")
epoch=$(json 'd["claim"]["epoch"]' <<<"$claim")
token=$(json 'd["claim"]["token"]' <<<"$claim")
expect "complete" 200 "$(agent_status agent-a -d "{\"epoch\":$epoch,\"token\":\"$token\",\"result\":\"done\"}" "$BASE/board/api/tasks/$id/complete")"
expect "completed state" completed "$(task_state "$id")"
hunt=$(new_task hunts/x "$TASK_TEXT in a hunt")
general=$(new_task general "$TASK_TEXT in general")
# Odd paths to a task action reach the board with the narrow rights, if at all.
n=${hunt%?}
encoded_id="$n%3${hunt#"$n"}"
for path in "tasks/$encoded_id/cancel" "tasks/$hunt/%63ancel" "tasks/$hunt/cancel/" "%74asks/$hunt/cancel" "/tasks/$hunt/cancel" \
  "tasks//$hunt/cancel" "tasks/$hunt//cancel" "tasks%2F$hunt%2Fcancel" "tasks/$hunt%2Fcancel"; do
  code=$(agent_status agent-b --path-as-is -d '{"reason":"dropped"}' "$BASE/board/api/$path")
  case "$code" in
    403 | 404) echo "PASS odd path $path: $code" ;;
    *) expect "odd path $path" "403 or 404" "$code" ;;
  esac
done
expect "task after the odd paths" ready "$(task_state "$hunt")"
expect "agent B cancels in hunts/x" 200 "$(agent_status agent-b -d '{"reason":"dropped"}' "$BASE/board/api/tasks/$hunt/cancel")"
expect "agent B cancels in general" 403 "$(agent_status agent-b -H 'x-board-can: *=all' -d '{"reason":"dropped"}' "$BASE/board/api/tasks/$general/cancel")"
expect "agent writes a grant" 403 "$(agent_status agent-a -d '{"principals":[{"kind":"all-users"}],"can":{"hunts/x":[]},"lockMeOut":true}' "$BASE/board/api/grants")"
expect "agent renames a channel" 403 "$(agent_status agent-a -d '{"from":"hunts/x","to":"hunts/y"}' "$BASE/board/api/channels/rename")"
expect "agent without a name" 400 "$(status -H "@$WORK/bearer" "$BASE/board/api/tasks")"

# Only the proxy reaches the board: it has no network, and its socket is in no other container.
board=$(compose ps -q board)
expect "board network mode" none "$(docker inspect -f '{{.HostConfig.NetworkMode}}' "$board")"
expect "board networks" none "$(docker inspect -f '{{range $name, $_ := .NetworkSettings.Networks}}{{$name}}{{end}}' "$board")"
expect "board interfaces" lo "$(compose exec -T board ls /sys/class/net | tr '\n' ' ' | sed 's/ $//')"
expect "socket in proxy" yes "$(compose exec -T proxy sh -c '[ -S /run/board/board.sock ] && echo yes || echo no')"
expect "socket in zb-serve" no "$(compose exec -T zb-serve sh -c '[ -e /run/board/board.sock ] && echo yes || echo no')"

# A task and a claim survive a restart and a kill -9.
held=$(new_task hunts/x "$TASK_TEXT held")
expect "claim" 200 "$(agent_status agent-a -d '{"lease":600}' "$BASE/board/api/tasks/$held/claim")"
compose_quiet restart board
wait_board
expect "claim after restart" claimed "$(task_state "$held")"
compose_quiet kill -s KILL board
expect "board down" 502 "$(agent_status agent-a "$BASE/board/api/tasks")"
start_board
wait_board
expect "claim after kill -9" claimed "$(task_state "$held")"

# Backup and restore, by the steps in README.md.
blocked_backup=$(new_task hunts/x "$TASK_TEXT blocked before backup")
expect "block before backup" 200 "$(agent_status agent-b -d '{"reason":"waiting on account"}' "$BASE/board/api/tasks/$blocked_backup/block")"
backup_until=$(agent agent-b -d '{"hours":30}' "$BASE/board/api/tasks/$blocked_backup/block-until" | json 'd["until"]')
compose exec -T board rm -f /data/snapshot/local.db
compose_quiet restart board
wait_board
compose exec -T board sh -c \
  'cd /data && mkdir -p local &&
   set -- local &&
   if [ -f zubug-settings.json ]; then set -- "$@" zubug-settings.json; fi &&
   if [ -f zubug-blocks.json ]; then set -- "$@" zubug-blocks.json; fi &&
   tar -cf - "$@" snapshot/local.db' >"$WORK/board-backup.tar"
later=$(new_task hunts/x "$TASK_TEXT after the backup")
expect "task after the backup" 200 "$(agent_status agent-a "$BASE/board/api/messages/$later")"
expect "settings changed after the backup" 200 "$(status -b "$WORK/cookies" -X PUT -H 'Content-Type: application/json' -d '{"claimMinutes":30,"claimWarnMinutes":5,"blockDays":14,"blockWarnHours":48}' "$BASE/board/api/zubug/settings")"
expect "block extended after the backup" 200 "$(agent_status agent-b -d '{"hours":60}' "$BASE/board/api/tasks/$blocked_backup/block-until")"
restore() { # <backup file>
  compose run --rm --no-deps -T --entrypoint sh board -c \
    'set -e
     cd /data
     rm -rf restore && mkdir restore
     trap "rm -rf /data/restore" EXIT
     tar -xf - -C restore
     test -f restore/snapshot/local.db
     node --disable-warning=ExperimentalWarning -e "
       const db = new (require(\"node:sqlite\").DatabaseSync)(\"restore/snapshot/local.db\")
       const sound = db.prepare(\"pragma quick_check\").get().quick_check === \"ok\"
       process.exit(sound && db.prepare(\"select 1 from sqlite_master\").get() ? 0 : 1)"
     rm -rf local local.db local.db-wal local.db-shm zubug-settings.json zubug-blocks.json
     cp restore/snapshot/local.db local.db
     if [ -d restore/local ]; then mv restore/local local; fi
     if [ -f restore/zubug-settings.json ]; then mv restore/zubug-settings.json zubug-settings.json; fi
     if [ -f restore/zubug-blocks.json ]; then mv restore/zubug-blocks.json zubug-blocks.json; fi' <"$1" >/dev/null 2>&1
}
compose_quiet stop board
# A broken backup changes nothing.
head -c "$(($(wc -c <"$WORK/board-backup.tar") / 2))" "$WORK/board-backup.tar" >"$WORK/cut.tar"
: >"$WORK/empty.tar"
# Cut exactly between two entries, which tar itself does not notice.
head -c "$(python3 -c 'import sys, tarfile; print(tarfile.open(sys.argv[1]).getmember("snapshot/local.db").offset)' "$WORK/board-backup.tar")" \
  "$WORK/board-backup.tar" >"$WORK/boundary.tar"
for broken in cut empty boundary; do
  if restore "$WORK/$broken.tar"; then expect "restore of a $broken file" refused accepted; fi
  start_board
  wait_board
  expect "old data after a $broken backup" 200 "$(agent_status agent-a "$BASE/board/api/messages/$later")"
  compose_quiet stop board
done
restore "$WORK/board-backup.tar"
start_board
wait_board
expect "restored task" claimed "$(task_state "$held")"
expect "later task is gone" 404 "$(agent_status agent-a "$BASE/board/api/messages/$later")"
expect "restored settings" "10 5 14 48" "$(settings_of)"
expect "restored block" "blocked $backup_until" "$(agent observer "$BASE/board/api/messages/$blocked_backup" | json '"%s %s" % (d["message"]["task"]["state"], d["message"]["labels"].get("block-until"))')"

# A changed token and a logout count from the next request on.
cp "$WORK/bearer" "$WORK/old-bearer"
(
  umask 077
  curl -s --max-time 20 -X POST -b "$WORK/cookies" "$BASE/api/settings/mcp-token" |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["token"])' >"$WORK/new-token"
  printf 'Authorization: Bearer %s\n' "$(cat "$WORK/new-token")" >"$WORK/bearer"
)
expect "old token after a change" 401 "$(status -H "@$WORK/old-bearer" -H 'x-board-profile: agent-a' "$BASE/board/api/me")"
expect "new token after a change" 200 "$(agent_status agent-a "$BASE/board/api/me")"
expect "cookie before logout" 200 "$(status -b "$WORK/cookies" "$BASE/board/api/me")"
expect "logout" 200 "$(status -X POST -b "$WORK/cookies" "$BASE/api/auth/logout")"
expect "old cookie after logout" 401 "$(status -b "$WORK/cookies" "$BASE/board/api/me")"

# The clean browser: /huntbrowser/ needs the ZuBug login, and the browser
# reaches only egress-proxy.
expect "huntbrowser without login" 401 "$(status "$BASE/huntbrowser/mcp")"
expect "bare /huntbrowser" "308 $BASE/huntbrowser/" "$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' "$BASE/huntbrowser")"
expect "bare /huntbrowser query" "308 $BASE/huntbrowser/?a=1" "$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' "$BASE/huntbrowser?a=1")"
expect "huntbrowser with token" 200 "$(status -H "@$WORK/bearer" -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}' "$BASE/huntbrowser/mcp")"

# Public-like origins on test-only networks (IPv4 and IPv6), and a private
# name on another.
PUB_NET="zb-up-test-$$-pub"
PUB6_NET="zb-up-test-$$-pub6"
PRIV_NET="zb-up-test-$$-priv"
ORIGIN="zb-up-test-$$-origin"
ORIGIN6="zb-up-test-$$-origin6"
PRIVC="zb-up-test-$$-privc"
ORIGIN_SCRIPT='const http=require("http");http.createServer((q,s)=>{if(q.url==="/set-cookie"){s.writeHead(200,{"content-type":"text/html","set-cookie":"hb=1; Path=/; Max-Age=3600"});s.end("<title>cookie</title>ok");return}if(q.url==="/cookie"){s.writeHead(200,{"content-type":"text/html"});s.end("<title>cookie</title>"+(q.headers.cookie||"none"));return}if(q.url==="/redirect-private"){s.writeHead(302,{location:"http://10.0.0.1/"});s.end();return}if(q.url==="/redirect-private-name"){s.writeHead(302,{location:"http://private.test/"});s.end();return}s.writeHead(200,{"content-type":"text/html"});s.end("<title>public origin</title>ok")}).listen(80,process.argv[1]||"0.0.0.0")'
docker network create --subnet 203.0.113.0/24 "$PUB_NET" >/dev/null
docker network create --ipv6 --subnet 2606:4700:4700::/64 "$PUB6_NET" >/dev/null
docker network create --subnet 10.0.0.0/24 "$PRIV_NET" >/dev/null
docker run -d --name "$ORIGIN" --network "$PUB_NET" --ip 203.0.113.10 \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
  --entrypoint node "zb-egress-proxy:$TAG" -e "$ORIGIN_SCRIPT" 0.0.0.0 >/dev/null
docker run -d --name "$ORIGIN6" --network "$PUB6_NET" --ip6 2606:4700:4700::10 \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
  --entrypoint node "zb-egress-proxy:$TAG" -e "$ORIGIN_SCRIPT" :: >/dev/null
docker run -d --name "$PRIVC" --network "$PRIV_NET" --network-alias private.test \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
  --entrypoint node "zb-egress-proxy:$TAG" -e "$ORIGIN_SCRIPT" 0.0.0.0 >/dev/null

# The browser is on internal networks only, with no published ports, and only
# the relay reaches it.
hb=$(compose ps -q huntbrowser)
hr=$(compose ps -q huntbrowser-relay)
ep=$(compose ps -q egress-proxy)
networks_of() { docker inspect -f '{{range $name, $_ := .NetworkSettings.Networks}}{{$name}} {{end}}' "$1" | tr ' ' '\n' | grep -v '^$' | sort | paste -sd, -; }
expect "huntbrowser networks" "zb-up-test-$$_huntbrowser-egress,zb-up-test-$$_huntbrowser-relay" "$(networks_of "$hb")"
expect "huntbrowser-relay networks" "zb-up-test-$$_huntbrowser-proxy,zb-up-test-$$_huntbrowser-relay" "$(networks_of "$hr")"
expect "egress-proxy networks" "zb-up-test-$$_egress,zb-up-test-$$_huntbrowser-egress,zb-up-test-$$_login-egress" "$(networks_of "$ep")"
docker network connect "$PUB_NET" "$ep"
docker network connect "$PUB6_NET" "$ep"
docker network connect "$PRIV_NET" "$ep"
expect "huntbrowser published ports" none "$(docker inspect -f '{{json .HostConfig.PortBindings}}' "$hb" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("none" if not d else d)')"
expect "huntbrowser host bindings" none "$(docker inspect -f '{{json .NetworkSettings.Ports}}' "$hb" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("none" if not any(v for v in (d or {}).values()) else d)')"
expect "huntbrowser memory" 3221225472 "$(docker inspect -f '{{.HostConfig.Memory}}' "$hb")"
expect "huntbrowser pids" 512 "$(docker inspect -f '{{.HostConfig.PidsLimit}}' "$hb")"
expect "huntbrowser shm" 536870912 "$(docker inspect -f '{{.HostConfig.ShmSize}}' "$hb")"
expect "huntbrowser-relay published ports" none "$(docker inspect -f '{{json .HostConfig.PortBindings}}' "$hr" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("none" if not d else d)')"
expect "huntbrowser-relay read only" true "$(docker inspect -f '{{.HostConfig.ReadonlyRootfs}}' "$hr")"
expect "huntbrowser-relay cap drop" '["ALL"]' "$(docker inspect -f '{{json .HostConfig.CapDrop}}' "$hr")"
expect "huntbrowser-relay security opt" '["no-new-privileges:true"]' "$(docker inspect -f '{{json .HostConfig.SecurityOpt}}' "$hr")"
expect "huntbrowser-relay memory" 134217728 "$(docker inspect -f '{{.HostConfig.Memory}}' "$hr")"
expect "huntbrowser-relay pids" 128 "$(docker inspect -f '{{.HostConfig.PidsLimit}}' "$hr")"
expect "egress-proxy memory" 134217728 "$(docker inspect -f '{{.HostConfig.Memory}}' "$ep")"
expect "egress-proxy pids" 128 "$(docker inspect -f '{{.HostConfig.PidsLimit}}' "$ep")"
for net in huntbrowser-proxy huntbrowser-relay huntbrowser-egress; do
  net_id=$(docker network ls --filter "label=com.docker.compose.project=zb-up-test-$$" --filter "label=com.docker.compose.network=$net" -q)
  expect "$net internal" true "$(docker network inspect -f '{{.Internal}}' "$net_id")"
  expect "$net gateway mode" "com.docker.network.bridge.gateway_mode_ipv4=isolated com.docker.network.bridge.gateway_mode_ipv6=isolated" \
    "$(docker network inspect -f '{{range $k, $v := .Options}}{{$k}}={{$v}} {{end}}' "$net_id" | tr ' ' '\n' | grep gateway_mode | sort | paste -sd' ' -)"
  expect "$net gateway address" none "$(docker network inspect -f '{{json .IPAM.Config}}' "$net_id" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("none" if not any(c.get("Gateway") for c in d) else d)')"
done

# Private probes from inside huntbrowser are refused by egress-proxy, and a
# public IPv6 origin is allowed.
EGRESS_NET_ID=$(docker network ls --filter "label=com.docker.compose.project=zb-up-test-$$" --filter "label=com.docker.compose.network=egress" -q)
GATEWAY=$(docker network inspect -f '{{range .IPAM.Config}}{{.Gateway}}{{end}}' "$EGRESS_NET_ID")
GATEWAY6=$(docker network inspect -f '{{range .IPAM.Config}}{{.Gateway}} {{end}}' "$PUB6_NET" | tr ' ' '\n' | grep ':' | head -n 1)
compose exec -T huntbrowser node -e '
const http = require("http");
const targets = [
  "10.0.0.1", "172.16.0.1", "192.168.0.1", "100.64.0.1", "127.0.0.1", "169.254.169.254",
  "[::1]", "[::ffff:0:10.0.0.1]", "[64:ff9b:1::10.0.0.1]", "[2001::10.0.0.1]",
  "[2001:db8::1]", "[2002::10.0.0.1]", "[3fff::1]", "[5f00::1]", "[100::1]", process.argv[1],
  `[${process.argv[2]}]`,
];
let failed = false;
function probe(method, path) {
  return new Promise((resolve) => {
    const req = http.request({ host: "egress-proxy", port: 3128, method, path, headers: method === "GET" ? { host: new URL(path).host } : {} }, (res) => {
      res.resume();
      resolve(res.statusCode);
    });
    req.on("connect", (res) => { res.socket.destroy(); resolve(res.statusCode); });
    req.on("error", (e) => resolve(e.code || "ERR"));
    req.end();
  });
}
(async () => {
  for (const target of targets) {
    const get = await probe("GET", `http://${target}/`);
    const connect = await probe("CONNECT", `${target}:443`);
    const ok = get === 403 && connect === 403;
    console.log(`${ok ? "PASS" : "FAIL"} private probe ${target}: GET ${get}, CONNECT ${connect}`);
    if (!ok) failed = true;
  }
  const pub = await probe("GET", "http://[2606:4700:4700::10]/");
  const pubConnect = await probe("CONNECT", "[2606:4700:4700::10]:443");
  const pubOk = pub === 200 && pubConnect === 502;
  console.log(`${pubOk ? "PASS" : "FAIL"} public IPv6 probe: GET ${pub}, CONNECT ${pubConnect}`);
  if (!pubOk) failed = true;
  process.exit(failed ? 1 : 0);
})();
' "$GATEWAY" "$GATEWAY6"

# A direct connection from huntbrowser to the public-like origins has no route.
compose exec -T huntbrowser node -e '
const net = require("net");
const targets = [process.argv[1], process.argv[2]];
let pending = targets.length;
let failed = false;
for (const host of targets) {
  const socket = net.connect({ host, port: 80 });
  const done = () => { clearTimeout(timer); socket.destroy(); if (--pending === 0) process.exit(failed ? 1 : 0); };
  const timer = setTimeout(() => { console.log(`PASS direct connection to ${host} timed out`); done(); }, 3000);
  socket.on("connect", () => { console.log(`FAIL direct connection to ${host} succeeded`); failed = true; done(); });
  socket.on("error", (e) => { console.log(`PASS direct connection to ${host} failed: ${e.code}`); done(); });
}
' 203.0.113.10 2606:4700:4700::10

# The relay can reach proxy on huntbrowser-proxy; huntbrowser cannot. Only the
# relay reaches huntbrowser: proxy has no route to it.
compose exec -T huntbrowser-relay node -e '
const http = require("http");
function get(path) {
  return new Promise((resolve) => {
    http.get({ host: "proxy", port: process.argv[1], path }, (res) => { res.resume(); resolve(res.statusCode); }).on("error", (e) => resolve(e.code || "ERR"));
  });
}
(async () => {
  const health = await get("/api/health");
  const board = await get("/board/api/tasks");
  const ok = health === 200 && board === 401;
  console.log(`${ok ? "PASS" : "FAIL"} relay reaches proxy: /api/health ${health}, /board/api/tasks ${board}`);
  process.exit(ok ? 0 : 1);
})();
' "$PORT"
expect "huntbrowser cannot reach proxy" fail "$(compose exec -T huntbrowser node -e '
const http = require("http");
http.get({ host: "proxy", port: process.argv[1], path: "/api/health" }, (res) => { res.resume(); console.log("ok"); process.exit(0); }).on("error", () => { console.log("fail"); process.exit(0); });
' "$PORT" 2>/dev/null || echo fail)"
expect "relay reaches huntbrowser" ok "$(compose exec -T huntbrowser-relay node -e '
const net = require("net");
const socket = net.connect({ host: "huntbrowser", port: 8931 });
const timer = setTimeout(() => { console.log("fail"); process.exit(0); }, 3000);
socket.on("connect", () => { clearTimeout(timer); console.log("ok"); process.exit(0); });
socket.on("error", () => { clearTimeout(timer); console.log("fail"); process.exit(0); });
' 2>/dev/null || echo fail)"
expect "proxy cannot reach huntbrowser" fail \
  "$(compose exec -T proxy wget -T 3 -q -O - http://huntbrowser:8931/ >/dev/null 2>&1 && echo ok || echo fail)"

# Through the proxy: the public-like origin works, private addresses and
# redirects to them are refused, and two MCP sessions do not share a context.
cat >"$WORK/browser-test.py" <<'PY'
import json
import sys
import urllib.error
import urllib.request

base, token, origin, origin6, private_ip, private_host, proxy_url = sys.argv[1:8]


class Mcp:
    def __init__(self, session_id=None):
        self.session = None
        self.session_id = session_id
        self.next_id = 1

    def _post(self, payload):
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "Authorization": f"Bearer {token}",
        }
        if self.session:
            headers["Mcp-Session-Id"] = self.session
        req = urllib.request.Request(
            base + "/huntbrowser/mcp",
            data=json.dumps(payload).encode(),
            headers=headers,
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=120) as resp:
                body = resp.read().decode()
                sid = resp.headers.get("Mcp-Session-Id")
                if sid:
                    self.session = sid
                return resp.status, body
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode()

    def _parse(self, body):
        messages = []
        for line in body.splitlines():
            if line.startswith("data: "):
                messages.append(json.loads(line[6:]))
        if not messages and body.strip():
            try:
                messages.append(json.loads(body))
            except json.JSONDecodeError:
                pass
        return messages

    def initialize(self):
        status, body = self._post({
            "jsonrpc": "2.0",
            "id": self.next_id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "compose-test", "version": "0"},
            },
        })
        self.next_id += 1
        if status != 200:
            raise RuntimeError(f"initialize {status}: {body}")
        self._post({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def list_tools(self):
        status, body = self._post({
            "jsonrpc": "2.0",
            "id": self.next_id,
            "method": "tools/list",
            "params": {},
        })
        self.next_id += 1
        if status != 200:
            raise RuntimeError(f"tools/list {status}: {body}")
        for message in self._parse(body):
            if "result" in message:
                return message["result"].get("tools", [])
            if "error" in message:
                raise RuntimeError(f"tools/list error: {message['error']}")
        raise RuntimeError(f"tools/list: no result in {body!r}")

    def call(self, name, arguments=None, session_id=None):
        params = {"name": name, "arguments": arguments or {}}
        sid = self.session_id if session_id is None else session_id
        if sid is not None:
            params["_meta"] = {"ai.opencode/sessionID": sid}
        status, body = self._post({
            "jsonrpc": "2.0",
            "id": self.next_id,
            "method": "tools/call",
            "params": params,
        })
        self.next_id += 1
        if status != 200:
            raise RuntimeError(f"{name} {status}: {body}")
        for message in self._parse(body):
            if "result" in message:
                return message["result"]
            if "error" in message:
                raise RuntimeError(f"{name} error: {message['error']}")
        raise RuntimeError(f"{name}: no result in {body!r}")


def text(result):
    return "\n".join(part.get("text", "") for part in result.get("content", []))


def expect(what, ok, detail):
    if not ok:
        print(f"FAIL {what}: {detail}", file=sys.stderr)
        sys.exit(1)
    print(f"PASS {what}: {detail}")


a = Mcp("ses_compose_a")
a.initialize()
b = Mcp("ses_compose_b")
b.initialize()

names = [tool["name"] for tool in a.list_tools()]
expect("blocked tool not listed", "browser_run_code_unsafe" not in names, f"{len(names)} tools")

r = a.call("browser_run_code_unsafe", {"code": "1"})
expect("blocked tool refused", r.get("isError") is True and "not available through this relay" in text(r), text(r))

anon = Mcp()
anon.initialize()
r = anon.call("browser_navigate", {"url": f"http://{origin}/"})
expect("missing session ID refused", r.get("isError") is True and "no valid OpenCode session ID" in text(r), text(r))

bad = Mcp("bad id!")
bad.initialize()
r = bad.call("browser_navigate", {"url": f"http://{origin}/"})
expect("malformed session ID refused", r.get("isError") is True and "no valid OpenCode session ID" in text(r), text(r))

r = text(a.call("browser_navigate", {"url": f"http://{origin}/"}))
expect("browser reaches public origin", "public origin" in r, r.splitlines()[0] if r else "empty")

r = text(a.call("browser_navigate", {"url": f"http://{origin6}/"}))
expect("browser reaches public IPv6 origin", "public origin" in r, r.splitlines()[0] if r else "empty")

r = text(a.call("browser_navigate", {"url": f"http://{origin}/set-cookie"}))
expect("browser loads cookie page", "cookie" in r, r.splitlines()[0] if r else "empty")
r = text(a.call("browser_evaluate", {"function": "() => document.cookie"}))
expect("session A cookie set", '"hb=1"' in r, r.splitlines()[0] if r else "empty")

r = text(b.call("browser_navigate", {"url": f"http://{origin}/"}))
expect("session B reaches public origin", "public origin" in r, r.splitlines()[0] if r else "empty")
r = text(b.call("browser_evaluate", {"function": "() => document.cookie"}))
expect("session B has no session A cookie", '""' in r, r.splitlines()[0] if r else "empty")

for what, url in [
    ("private address denied", f"http://{private_ip}/"),
    ("redirect to private denied", f"http://{origin}/redirect-private"),
    ("redirect to private name denied", f"http://{origin}/redirect-private-name"),
    ("private name denied", f"http://{private_host}/"),
    ("IPv4-translated denied", "http://[::ffff:0:10.0.0.1]/"),
    ("local-use NAT64 denied", "http://[64:ff9b:1::10.0.0.1]/"),
    ("Teredo denied", "http://[2001::10.0.0.1]/"),
    ("documentation IPv6 denied", "http://[2001:db8::1]/"),
    ("6to4 denied", "http://[2002::10.0.0.1]/"),
    ("3fff documentation denied", "http://[3fff::1]/"),
    ("browser cannot reach proxy", proxy_url),
]:
    r = text(a.call("browser_navigate", {"url": url}))
    expect(what, "403 Forbidden" in r, r.splitlines()[0] if r else "empty")
PY
python3 "$WORK/browser-test.py" "$BASE" "$(cat "$WORK/new-token")" 203.0.113.10 "[2606:4700:4700::10]" 10.0.0.1 private.test "http://proxy:$PORT/api/health"

# The login browser is opt-in: the default profile has no such container.
expect "login-browser off by default" "" \
  "$(docker ps -a --filter "label=com.docker.compose.project=zb-up-test-$$" --filter "label=com.docker.compose.service=login-browser" -q)"

# Seed its VNC password file (mode 0600) and start it with the profile.
compose --profile login-browser run --rm --no-deps -T --entrypoint sh login-browser \
  -c 'umask 077; cat > /config/vnc-password' <<<"$VNC_PASSWORD" >/dev/null
compose --profile login-browser up -d --wait --wait-timeout 120 login-browser
lb=$(compose --profile login-browser ps -q login-browser)
expect "login-browser networks" "zb-up-test-$$_login-cdp,zb-up-test-$$_login-egress,zb-up-test-$$_login-view" "$(networks_of "$lb")"
expect "login-browser published ports" none "$(docker inspect -f '{{json .HostConfig.PortBindings}}' "$lb" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("none" if not d else d)')"
expect "login-browser host bindings" none "$(docker inspect -f '{{json .NetworkSettings.Ports}}' "$lb" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("none" if not any(v for v in (d or {}).values()) else d)')"
expect "login-browser memory" 805306368 "$(docker inspect -f '{{.HostConfig.Memory}}' "$lb")"
expect "login-browser pids" 512 "$(docker inspect -f '{{.HostConfig.PidsLimit}}' "$lb")"
expect "login-browser shm" 536870912 "$(docker inspect -f '{{.HostConfig.ShmSize}}' "$lb")"
expect "login-browser read only" true "$(docker inspect -f '{{.HostConfig.ReadonlyRootfs}}' "$lb")"
expect "login-browser cap drop" '["ALL"]' "$(docker inspect -f '{{json .HostConfig.CapDrop}}' "$lb")"
expect "login-browser security opt" '["no-new-privileges:true"]' "$(docker inspect -f '{{json .HostConfig.SecurityOpt}}' "$lb")"
expect "login-browser profile volume" "zb-up-test-$$_login-profile" \
  "$(docker inspect -f '{{range .Mounts}}{{if eq .Destination "/config"}}{{.Name}}{{end}}{{end}}' "$lb")"
expect "login-browser password file" 600 \
  "$(compose --profile login-browser exec -T login-browser stat -c '%a' /config/vnc-password)"
for net in login-cdp login-view login-egress; do
  net_id=$(docker network ls --filter "label=com.docker.compose.project=zb-up-test-$$" --filter "label=com.docker.compose.network=$net" -q)
  expect "$net internal" true "$(docker network inspect -f '{{.Internal}}' "$net_id")"
  expect "$net gateway mode" "com.docker.network.bridge.gateway_mode_ipv4=isolated com.docker.network.bridge.gateway_mode_ipv6=isolated" \
    "$(docker network inspect -f '{{range $k, $v := .Options}}{{$k}}={{$v}} {{end}}' "$net_id" | tr ' ' '\n' | grep gateway_mode | sort | paste -sd' ' -)"
  expect "$net gateway address" none "$(docker network inspect -f '{{json .IPAM.Config}}' "$net_id" | python3 -c 'import json,sys; d=json.load(sys.stdin); print("none" if not any(c.get("Gateway") for c in d) else d)')"
done

# The login view is operator only: the agent token must not open it.
printf '{"password":"%s"}' "$PASSWORD" |
  curl -s --max-time 20 -c "$WORK/op-cookies" -H 'Content-Type: application/json' --data-binary @- "$BASE/api/auth/login" >/dev/null
expect "login-browser without login" 401 "$(status "$BASE/login-browser/vnc.html")"
expect "login-browser with agent token" 403 "$(status -H "@$WORK/bearer" "$BASE/login-browser/vnc.html")"
expect "login-browser root with agent token" 403 "$(status -H "@$WORK/bearer" "$BASE/login-browser/")"
expect "login-browser with operator cookie" 200 "$(status -b "$WORK/op-cookies" "$BASE/login-browser/vnc.html")"
expect "login-browser view path" "login-browser/websockify" \
  "$(curl -s --max-time 20 -b "$WORK/op-cookies" "$BASE/login-browser/app/ui.js" | sed -n "s/.*initSetting('path', '\([^']*\)').*/\1/p" | head -n 1)"
expect "login-browser websocket" 101 \
  "$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 -b "$WORK/op-cookies" \
    -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' \
    -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' "$BASE/login-browser/websockify" || true)"
expect "login-browser websocket without login" 401 \
  "$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 \
    -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' \
    -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' "$BASE/login-browser/websockify" || true)"
expect "bare /login-browser" "308 $BASE/login-browser/" "$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' "$BASE/login-browser")"
expect "bare /login-browser query" "308 $BASE/login-browser/?a=1" "$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' "$BASE/login-browser?a=1")"

# CDP is reachable only by zb-serve on login-cdp.
expect "CDP from zb-serve" 200 \
  "$(compose exec -T zb-serve curl -sS -m 5 -o /dev/null -w '%{http_code}' -H 'Host: 127.0.0.1' http://login-browser:9223/json/version || true)"
expect "CDP not from huntbrowser" fail "$(compose exec -T huntbrowser node -e '
const net = require("net");
const socket = net.connect({ host: "login-browser", port: 9223 });
const timer = setTimeout(() => { console.log("fail"); process.exit(0); }, 3000);
socket.on("connect", () => { clearTimeout(timer); console.log("ok"); process.exit(0); });
socket.on("error", () => { clearTimeout(timer); console.log("fail"); process.exit(0); });
' 2>/dev/null || echo fail)"
expect "CDP not from proxy" fail \
  "$(compose exec -T proxy wget -T 3 -q -O - http://login-browser:9223/json/version >/dev/null 2>&1 && echo ok || echo fail)"
expect "CDP not from egress-proxy" fail "$(compose exec -T egress-proxy node -e '
const net = require("net");
const socket = net.connect({ host: "login-browser", port: 9223 });
const timer = setTimeout(() => { console.log("fail"); process.exit(0); }, 3000);
socket.on("connect", () => { clearTimeout(timer); console.log("ok"); process.exit(0); });
socket.on("error", () => { clearTimeout(timer); console.log("fail"); process.exit(0); });
' 2>/dev/null || echo fail)"

# The login browser reaches the internet only through egress-proxy.
expect "login-browser direct egress" fail \
  "$(compose exec -T login-browser curl -sS -m 3 -o /dev/null http://203.0.113.10/ >/dev/null 2>&1 && echo ok || echo fail)"
expect "login-browser through egress-proxy" 200 \
  "$(compose exec -T login-browser curl -sS -m 5 -x http://egress-proxy:3128 -o /dev/null -w '%{http_code}' http://203.0.113.10/ || true)"

# A real login capture through the composed browser, and the profile survives a restart.
mcp add_platform '{"id":"hackerone","name":"HackerOne"}' >/dev/null
mcp add_program '{"ref":"hackerone/acme","name":"Acme","state":"open"}' >/dev/null
login_fetch() { # <name> <url>
  mcp fetch_snapshot "{\"program\":\"hackerone/acme\",\"kind\":\"announcements\",\"name\":\"$1\",\"url\":\"$2\",\"login\":true}"
}
out=$(login_fetch login-page http://203.0.113.10/ 2>&1) && code=0 || code=$?
[ "$code" = 0 ] || echo "$out" >&2
expect "login snapshot fetch" 0 "$code"
show=$(mcp read_snapshot '{"program":"hackerone/acme","kind":"announcements","name":"login-page"}')
expect "login snapshot text" yes "$(grep -q 'ok' <<<"$show" && echo yes || echo no)"
out=$(login_fetch cookie-set http://203.0.113.10/set-cookie 2>&1) && code=0 || code=$?
[ "$code" = 0 ] || echo "$out" >&2
expect "login cookie set" 0 "$code"
compose --profile login-browser restart login-browser >/dev/null 2>&1
wait_login_browser
profile_cookie() {
  compose --profile login-browser exec -T login-browser python3 -c '
import sqlite3, sys
try:
    con = sqlite3.connect("file:/config/Default/Cookies?mode=ro", uri=True)
    rows = con.execute("select name from cookies where host_key = ?", ("203.0.113.10",)).fetchall()
    sys.exit(0 if any(row[0] == "hb" for row in rows) else 1)
except Exception:
    sys.exit(1)
' >/dev/null 2>&1
}
for _ in $(seq 1 50); do
  profile_cookie && break
  sleep 0.2
done
expect "login profile cookie on disk" yes "$(profile_cookie && echo yes || echo no)"
out=$(login_fetch cookie-check http://203.0.113.10/cookie 2>&1) && code=0 || code=$?
[ "$code" = 0 ] || echo "$out" >&2
expect "login cookie check" 0 "$code"
show=$(mcp read_snapshot '{"program":"hackerone/acme","kind":"announcements","name":"cookie-check"}')
expect "login profile persisted" yes "$(grep -q 'hb=1' <<<"$show" && echo yes || echo no)"

# With zb-serve stopped nobody can be checked, so /board/ stays closed.
compose stop zb-serve >/dev/null 2>&1
expect "api without zb-serve" 502 "$(agent_status agent-a "$BASE/board/api/tasks")"
expect "page without zb-serve" 502 "$(status -b "$WORK/cookies" -H 'Accept: text/html' "$BASE/board/")"

compose --profile login-browser logs --no-color >"$WORK/logs" 2>&1
grep -q 'board: listening' "$WORK/logs" || expect "board logs its start" present missing
cookie=$(awk '$6 == "zb_session" {print $7}' "$WORK/cookies")
[ -n "$cookie" ] || expect "session cookie" present missing
printf '%s\n' "$(cat "$WORK/serve-token")" "$(cat "$WORK/new-token")" "$cookie" "$PASSWORD" "$VNC_PASSWORD" "$TASK_TEXT" "$token" >"$WORK/secrets"
expect "lines with a secret or task text in the logs" 0 "$(grep -c -F -f "$WORK/secrets" "$WORK/logs" || true)"
echo "compose up test passed"
