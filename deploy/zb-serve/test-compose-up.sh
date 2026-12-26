#!/usr/bin/env bash
# Start the whole compose.yaml under its own project name, port and volumes, and
# check the board behind the proxy. Removes what it started.
#
# With ZB_SERVE_IMAGE_TAG set, zb-serve:<tag>, zb-board:<tag> and zb-proxy:<tag>
# are used as they are (CI builds them first); without it all are built as :test.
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

compose() {
  env -i "PATH=$PATH" "HOME=${HOME:-/dev/null}" ${DOCKER_HOST:+"DOCKER_HOST=$DOCKER_HOST"} \
    "ZB_SERVE_IMAGE_TAG=$TAG" "ZB_SERVE_PORT=$PORT" \
    docker compose --env-file /dev/null -p "zb-up-test-$$" -f "$SCRIPT_DIR/compose.yaml" "$@"
}

cleanup() {
  status=$?
  if [ "$status" != 0 ]; then
    compose ps -a || true
    compose logs --tail 50 || true
  fi
  compose down -v --remove-orphans >/dev/null 2>&1 || true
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
# After a restart. `up --wait` would sit out the first health check interval.
wait_board() {
  for _ in $(seq 1 60); do
    [ "$(agent_status agent-a "$BASE/board/api/me")" != 200 ] || return 0
    sleep 0.5
  done
  expect "board back" 200 "$(agent_status agent-a "$BASE/board/api/me")"
}

mkdir -p "$WORK"
chmod 700 "$WORK"
(
  umask 077
  openssl rand -hex 32 >"$WORK/serve-token"
  printf 'Authorization: Bearer %s\n' "$(cat "$WORK/serve-token")" >"$WORK/bearer"
)

[ "${#BUILD[@]}" = 0 ] || compose build
compose run --rm --no-deps -T --entrypoint zb zb-serve init >/dev/null
compose run --rm --no-deps -T --entrypoint sh zb-serve -c 'umask 077; cat >/data/serve-token' <"$WORK/serve-token"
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
compose restart board >/dev/null 2>&1
wait_board
expect "claim after restart" claimed "$(task_state "$held")"
compose kill -s KILL board >/dev/null 2>&1
expect "board down" 502 "$(agent_status agent-a "$BASE/board/api/tasks")"
compose start board >/dev/null 2>&1
wait_board
expect "claim after kill -9" claimed "$(task_state "$held")"

# Backup and restore, by the steps in README.md.
blocked_backup=$(new_task hunts/x "$TASK_TEXT blocked before backup")
expect "block before backup" 200 "$(agent_status agent-b -d '{"reason":"waiting on account"}' "$BASE/board/api/tasks/$blocked_backup/block")"
backup_until=$(agent agent-b -d '{"hours":30}' "$BASE/board/api/tasks/$blocked_backup/block-until" | json 'd["until"]')
compose exec -T board rm -f /data/snapshot/local.db
compose restart board >/dev/null 2>&1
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
compose stop board >/dev/null 2>&1
# A broken backup changes nothing.
head -c "$(($(wc -c <"$WORK/board-backup.tar") / 2))" "$WORK/board-backup.tar" >"$WORK/cut.tar"
: >"$WORK/empty.tar"
# Cut exactly between two entries, which tar itself does not notice.
head -c "$(python3 -c 'import sys, tarfile; print(tarfile.open(sys.argv[1]).getmember("snapshot/local.db").offset)' "$WORK/board-backup.tar")" \
  "$WORK/board-backup.tar" >"$WORK/boundary.tar"
for broken in cut empty boundary; do
  if restore "$WORK/$broken.tar"; then expect "restore of a $broken file" refused accepted; fi
  compose start board >/dev/null 2>&1
  wait_board
  expect "old data after a $broken backup" 200 "$(agent_status agent-a "$BASE/board/api/messages/$later")"
  compose stop board >/dev/null 2>&1
done
restore "$WORK/board-backup.tar"
compose start board >/dev/null 2>&1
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

# With zb-serve stopped nobody can be checked, so /board/ stays closed.
compose stop zb-serve >/dev/null 2>&1
expect "api without zb-serve" 502 "$(agent_status agent-a "$BASE/board/api/tasks")"
expect "page without zb-serve" 502 "$(status -b "$WORK/cookies" -H 'Accept: text/html' "$BASE/board/")"

compose logs --no-color >"$WORK/logs" 2>&1
grep -q 'board: listening' "$WORK/logs" || expect "board logs its start" present missing
cookie=$(awk '$6 == "zb_session" {print $7}' "$WORK/cookies")
[ -n "$cookie" ] || expect "session cookie" present missing
printf '%s\n' "$(cat "$WORK/serve-token")" "$(cat "$WORK/new-token")" "$cookie" "$PASSWORD" "$TASK_TEXT" "$token" >"$WORK/secrets"
expect "lines with a secret or task text in the logs" 0 "$(grep -c -F -f "$WORK/secrets" "$WORK/logs" || true)"
echo "compose up test passed"
