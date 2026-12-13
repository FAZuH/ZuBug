#!/usr/bin/env bash
# record.sh: record a PoC video on an isolated X display from a plan file.
# The plan format is in references/capture-recipe.md ("Plan file").
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: record.sh [--check | --dry-run] [options] <plan.txt> [<out-dir>]

Starts an isolated Xvfb display, opens one xterm per pane, runs the setup
lines off camera, then runs the run/send/pause steps on camera.

Modes:
  --check        parse the plan, print panes, coverage and steps; no display
  --dry-run      run every step without recording; save still-start.png
                 (frame 0) and still-end.png in <out-dir>
  (default)      record raw.mp4, trim it to final.mp4, verify final.mp4,
                 delete raw.mp4 only after encode and verify pass,
                 write capture.log, append one line to takes.log

Options:
  --display :N   use an existing display; it is not started or stopped
  --pre S        pause before Enter (default 1.2)
  --post S       pause after the prompt returns (default 1.5)
  --timeout S    longest wait for a prompt, whole seconds (default 60)
  --max S        capture window in seconds (default 120)
  --tail S       seconds kept after the last step (default 2)
  --keep         leave the display and panes running at exit

<out-dir> defaults to the plan's directory. Nothing is written elsewhere,
except the prompt sentinels and rc files in the plan's `shared` directory.
USAGE
}

die() { echo "record.sh: $*" >&2; exit 1; }
num_re='^[0-9]+([.][0-9]+)?$'
safe_re='^[A-Za-z0-9._/+-]+$'

MODE=record DISP='' PRE=1.2 POST=1.5 TIMEOUT=60 MAX=120 TAIL=2 KEEP=0
args=()
while [[ $# -gt 0 ]]; do
  case $1 in
    --check) MODE=check; shift ;;
    --dry-run) MODE=dry; shift ;;
    --display) DISP=$2; shift 2 ;;
    --pre) PRE=$2; shift 2 ;;
    --post) POST=$2; shift 2 ;;
    --timeout) TIMEOUT=$2; shift 2 ;;
    --max) MAX=$2; shift 2 ;;
    --tail) TAIL=$2; shift 2 ;;
    --keep) KEEP=1; shift ;;
    -h|--help) usage; exit 0 ;;
    -*) die "unknown option: $1" ;;
    *) args+=("$1"); shift ;;
  esac
done
[[ ${#args[@]} -ge 1 && ${#args[@]} -le 2 ]] || { usage >&2; exit 2; }
PLAN=${args[0]}
[[ -f $PLAN ]] || die "plan not found: $PLAN"
OUT=${args[1]:-$(dirname "$PLAN")}
for v in "$PRE" "$POST" "$MAX" "$TAIL"; do [[ $v =~ $num_re ]] || die "not a number: $v"; done
[[ $TIMEOUT =~ ^[0-9]+$ ]] || die "--timeout takes whole seconds"
[[ -z $DISP || $DISP =~ ^:[0-9]+$ ]] || die "--display takes :N"

W=1920 H=1080 FONT_PX=14 FONT_FACE=monospace SHARED=''
BG='#0b0e14' FG='#c0caf5'
DEFAULT_CMD='bash --noprofile --rcfile {rc} -i'
PANES=()
declare -A GEOM CMD COLOR PROMPT WIN
STEPS=()
SEP=$'\x1f'

split_word() { HEAD=${1%%[[:space:]]*}; TAIL_TEXT=${1#"$HEAD"}; TAIL_TEXT=${TAIL_TEXT#"${TAIL_TEXT%%[![:space:]]*}"}; }
has_pane() { [[ -n ${GEOM[$1]+x} ]]; }

directive() {
  local text=$1 n=$2 word name
  split_word "$text"; word=$HEAD
  local rest=$TAIL_TEXT
  case $word in
    size)
      [[ $rest =~ ^([0-9]+)x([0-9]+)$ ]] || die "line $n: size WxH"
      W=${BASH_REMATCH[1]} H=${BASH_REMATCH[2]} ;;
    font)
      [[ $rest =~ ^([0-9]+)[[:space:]]+(.+)$ ]] || die "line $n: font <px> <face>"
      FONT_PX=${BASH_REMATCH[1]} FONT_FACE=${BASH_REMATCH[2]} ;;
    shared)
      [[ $rest =~ $safe_re && $rest == /* ]] || die "line $n: shared needs an absolute path"
      SHARED=$rest ;;
    pane)
      split_word "$rest"; name=$HEAD
      [[ $name =~ ^[a-z][a-z0-9-]*$ ]] || die "line $n: pane name must be lowercase letters, digits, dashes"
      if has_pane "$name"; then die "line $n: pane $name declared twice"; fi
      split_word "$TAIL_TEXT"
      [[ -n $HEAD ]] || die "line $n: pane $name needs a geometry"
      GEOM[$name]=$HEAD
      CMD[$name]=${TAIL_TEXT:-$DEFAULT_CMD}
      PANES+=("$name") ;;
    color)
      split_word "$rest"
      has_pane "$HEAD" || die "line $n: unknown pane $HEAD"
      [[ $TAIL_TEXT =~ ^#[0-9A-Fa-f]{6}$ ]] || die "line $n: color #RRGGBB"
      COLOR[$HEAD]=$TAIL_TEXT ;;
    prompt)
      split_word "$rest"
      has_pane "$HEAD" || die "line $n: unknown pane $HEAD"
      PROMPT[$HEAD]=$TAIL_TEXT ;;
    setup|run|send)
      split_word "$rest"
      has_pane "$HEAD" || die "line $n: unknown pane $HEAD (declare panes first)"
      [[ -n $TAIL_TEXT ]] || die "line $n: $word needs a command"
      STEPS+=("$word$SEP$HEAD$SEP$TAIL_TEXT") ;;
    pause)
      [[ $rest =~ $num_re ]] || die "line $n: pause <seconds>"
      STEPS+=("pause$SEP-$SEP$rest") ;;
    *) die "line $n: unknown directive: $word" ;;
  esac
}

parse_plan() {
  local line buf='' n=0 start=0 cont_re='\\$'
  while IFS= read -r line || [[ -n $line ]]; do
    n=$((n + 1))
    if [[ -z $buf ]]; then
      if [[ $line =~ ^[[:space:]]*(#|$) ]]; then continue; fi
      buf=$line start=$n
    else
      buf+=$'\n'$line
    fi
    if [[ $buf =~ $cont_re ]]; then continue; fi
    directive "$buf" "$start"
    buf=''
  done <"$PLAN"
  [[ -z $buf ]] || die "plan ends inside a continuation line"
  [[ ${#PANES[@]} -gt 0 ]] || die "plan has no pane"
}

resolve_geometry() {
  local name g half=$((W / 2)) area=0
  for name in "${PANES[@]}"; do
    g=${GEOM[$name]}
    case $g in
      left) g="${half}x${H}+0+0" ;;
      right) g="$((W - half))x${H}+${half}+0" ;;
      full) g="${W}x${H}+0+0" ;;
    esac
    [[ $g =~ ^([0-9]+)x([0-9]+)\+([0-9]+)\+([0-9]+)$ ]] || die "pane $name: bad geometry ${GEOM[$name]}"
    local w=${BASH_REMATCH[1]} h=${BASH_REMATCH[2]} x=${BASH_REMATCH[3]} y=${BASH_REMATCH[4]}
    ((x + w <= W && y + h <= H)) || die "pane $name: $g leaves the ${W}x${H} frame"
    GEOM[$name]=$g
    area=$((area + w * h))
  done
  COVER=$area
  # Equal area with an overlap would hide a gap.
  local i j ax ay aw ah bx by bw bh
  for ((i = 0; i < ${#PANES[@]}; i++)); do
    IFS='x+' read -r aw ah ax ay <<<"${GEOM[${PANES[i]}]}"
    for ((j = i + 1; j < ${#PANES[@]}; j++)); do
      IFS='x+' read -r bw bh bx by <<<"${GEOM[${PANES[j]}]}"
      if ((ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah)); then
        die "panes ${PANES[i]} and ${PANES[j]} overlap"
      fi
    done
  done
}

default_color() {
  case $1 in
    attacker) echo '#f7768e' ;;
    victim) echo '#9ece6a' ;;
    operator) echo '#7aa2f7' ;;
    *) echo '#e0af68' ;;
  esac
}

print_check() {
  local name s kind pane text
  echo "frame ${W}x${H}, font ${FONT_PX}px ${FONT_FACE}"
  for name in "${PANES[@]}"; do
    echo "pane $name ${GEOM[$name]} prompt '${PROMPT[$name]:-$name@lab:\W\$ }' color ${COLOR[$name]:-$(default_color "$name")}"
    echo "  shell: ${CMD[$name]}"
  done
  echo "coverage: $COVER of $((W * H)) px"
  [[ $COVER -eq $((W * H)) ]] || die "panes cover $COVER of $((W * H)) px; they must tile the frame exactly"
  declare -A counts=([setup]=0 [run]=0 [send]=0 [pause]=0)
  for s in "${STEPS[@]}"; do
    IFS=$SEP read -r -d '' kind pane text <<<"$s" || true
    counts[$kind]=$((counts[$kind] + 1))
  done
  echo "steps: ${counts[setup]} setup, ${counts[run]} run, ${counts[send]} send, ${counts[pause]} pause"
  [[ $((counts[run] + counts[send])) -gt 0 ]] || die "plan has no on-camera step"
  if [[ -z $SHARED ]]; then
    for name in "${PANES[@]}"; do
      if [[ ${CMD[$name]} == "$DEFAULT_CMD" ]]; then continue; fi
      echo "warning: pane $name uses its own shell command; without 'shared' its account must write $OUT/state"
    done
  fi
}

parse_plan
resolve_geometry
if [[ $MODE == check ]]; then
  print_check
  LOAD1=$(awk '{print $1}' /proc/loadavg 2>/dev/null || echo 0)
  CPUS=$(nproc 2>/dev/null || echo 4)
  if awk -v l="$LOAD1" -v c="$CPUS" 'BEGIN { exit !(l > c) }'; then
    echo "warning: host load $LOAD1 > $CPUS CPUs; take wall time tracks load, record when load settles" >&2
  fi
  echo "plan ok"
  exit 0
fi
print_check >/dev/null

[[ -d $OUT ]] || die "output directory not found: $OUT"
OUT=$(cd "$OUT" && pwd)
missing=()
for c in Xvfb xterm xdotool xsetroot ffmpeg ffprobe; do
  command -v "$c" >/dev/null || missing+=("$c")
done
[[ ${#missing[@]} -eq 0 ]] || die "missing tools: ${missing[*]}"

RUN_ID=$(date +%s)-$$
if [[ -n $SHARED ]]; then
  [[ -d $SHARED && -w $SHARED ]] || die "shared directory missing or not writable: $SHARED"
  STATE=$SHARED
else
  STATE=$OUT/state
  mkdir -p "$STATE"
fi
LOG=$OUT/capture.log
if [[ $MODE == record ]]; then : >"$LOG"; fi
log() { if [[ $MODE == record ]]; then printf '%s %s\n' "$(date +%s.%N)" "$*" >>"$LOG"; fi; }

PIDS=() XVFB_PID='' FF_PID=''
cleanup() {
  if [[ -n $FF_PID ]]; then kill -INT "$FF_PID" 2>/dev/null || true; fi
  if [[ $KEEP -eq 1 ]]; then return 0; fi
  local p
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  if [[ -n $XVFB_PID ]]; then kill "$XVFB_PID" 2>/dev/null || true; fi
}
trap cleanup EXIT

if [[ -z $DISP ]]; then
  for n in $(seq 99 199); do
    if [[ ! -e /tmp/.X11-unix/X$n && ! -e /tmp/.X$n-lock ]]; then DISP=:$n; break; fi
  done
  [[ -n $DISP ]] || die "no free display number in :99-:199"
  Xvfb "$DISP" -screen 0 "${W}x${H}x24" -nolisten tcp >"$OUT/xvfb.log" 2>&1 &
  XVFB_PID=$!
  for _ in $(seq 50); do
    if [[ -e /tmp/.X11-unix/X${DISP#:} ]]; then break; fi
    sleep 0.1
  done
  [[ -e /tmp/.X11-unix/X${DISP#:} ]] || die "Xvfb did not start; see $OUT/xvfb.log"
fi
export DISPLAY=$DISP
xsetroot -solid '#000000'

write_rc() {
  local name=$1 rc=$2 color prompt
  color=${COLOR[$1]:-$(default_color "$1")}
  prompt=${PROMPT[$1]:-"$1@lab:\W\$ "}
  local r=$((16#${color:1:2})) g=$((16#${color:3:2})) b=$((16#${color:5:2}))
  local q=${prompt//\'/\'\\\'\'}
  cat >"$rc" <<RC
PS1='\[\e[1;38;2;${r};${g};${b}m\]${q}\[\e[0m\]'
PS2='> '
HISTFILE=/dev/null
PROMPT_COMMAND='date +%s.%N > "\$ZB_SENTINEL"'
RC
  printf 'ZB_SENTINEL=%q\n' "$STATE/.zb-$RUN_ID-$name.prompt" >>"$rc"
  chmod 644 "$rc"
}

sentinel() { cat "$STATE/.zb-$RUN_ID-$1.prompt" 2>/dev/null || true; }

wait_prompt() {
  local name=$1 before=$2 i now
  for ((i = 0; i < TIMEOUT * 10; i++)); do
    now=$(sentinel "$name")
    if [[ -n $now && $now != "$before" ]]; then return 0; fi
    sleep 0.1
  done
  die "pane $name: no prompt within ${TIMEOUT}s"
}

geometry_of() {
  xdotool getwindowgeometry --shell "$1" |
    awk -F= '/^X=/{x=$2} /^Y=/{y=$2} /^WIDTH=/{w=$2} /^HEIGHT=/{h=$2} END {print w "x" h "+" x "+" y}'
}

open_pane() {
  local name=$1 rc cmd win='' got='' i
  rc="$STATE/.zb-$RUN_ID-$1.rc"
  write_rc "$name" "$rc"
  local rcq
  rcq=$(printf '%q' "$rc")
  cmd=${CMD[$name]//\{rc\}/"$rcq"}
  xterm -class "zbpane-$name" -T "$name" +sb -bw 0 -b 4 -fa "$FONT_FACE" -fs "$FONT_PX" \
    -bg "$BG" -fg "$FG" -geometry 80x24+0+0 -e sh -c "$cmd" &
  PIDS+=($!)
  for _ in $(seq 100); do
    win=$(xdotool search --onlyvisible --class "^zbpane-$name\$" 2>/dev/null | head -1 || true)
    if [[ -n $win ]]; then break; fi
    sleep 0.1
  done
  [[ -n $win ]] || die "pane $name: xterm window did not appear"
  [[ ${GEOM[$name]} =~ ^([0-9]+)x([0-9]+)\+([0-9]+)\+([0-9]+)$ ]]
  for _ in 1 2 3; do
    xdotool windowsize "$win" "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}"
    xdotool windowmove "$win" "${BASH_REMATCH[3]}" "${BASH_REMATCH[4]}"
    sleep 0.3
    got=$(geometry_of "$win")
    if [[ $got == "${GEOM[$name]}" ]]; then break; fi
  done
  [[ $got == "${GEOM[$name]}" ]] || die "pane $name: geometry $got, wanted ${GEOM[$name]}"
  WIN[$name]=$win
  for ((i = 0; i < TIMEOUT * 10; i++)); do
    if [[ -n $(sentinel "$name") ]]; then break; fi
    sleep 0.1
  done
  [[ -n $(sentinel "$name") ]] || die "pane $name: shell did not start (prompt sentinel missing)"
}

type_text() {
  xdotool windowfocus --sync "${WIN[$1]}"
  xdotool type --clearmodifiers --delay 1 -- "$2"
}

step() {
  local kind=$1 name=$2 text=$3 before
  if [[ $kind == pause ]]; then log "pause $text"; sleep "$text"; return 0; fi
  before=$(sentinel "$name")
  type_text "$name" "$text"
  if [[ $kind != setup ]]; then sleep "$PRE"; fi
  log "$kind $name enter"
  xdotool key --clearmodifiers Return
  if [[ $kind == send ]]; then
    sleep "$POST"
  else
    wait_prompt "$name" "$before"
    log "$kind $name prompt"
    if [[ $kind != setup ]]; then sleep "$POST"; fi
  fi
}

still() { ffmpeg -nostdin -loglevel error -y -f x11grab -video_size "${W}x${H}" -i "$DISP" -frames:v 1 "$OUT/$1"; }

for name in "${PANES[@]}"; do open_pane "$name"; done
xdotool mousemove "$((W - 1))" "$((H - 1))"

for s in "${STEPS[@]}"; do
  IFS=$SEP read -r -d '' kind pane text <<<"$s" || true
  text=${text%$'\n'}
  if [[ $kind == setup ]]; then step setup "$pane" "$text"; fi
done
for name in "${PANES[@]}"; do step setup "$name" clear; done

if [[ $MODE == dry ]]; then
  still still-start.png
else
  ffmpeg -nostdin -loglevel error -y -f x11grab -draw_mouse 0 -video_size "${W}x${H}" \
    -framerate 15 -i "$DISP" -t "$MAX" -c:v libx264 -preset ultrafast -crf 18 -threads 2 \
    -pix_fmt yuv420p -r 15 -fps_mode cfr -movflags +faststart "$OUT/raw.mp4" &
  FF_PID=$!
  START=$(date +%s.%N)
  log "capture start display $DISP"
  sleep 1
fi

for s in "${STEPS[@]}"; do
  IFS=$SEP read -r -d '' kind pane text <<<"$s" || true
  text=${text%$'\n'}
  if [[ $kind == setup ]]; then continue; fi
  if [[ -n $FF_PID ]] && ! kill -0 "$FF_PID" 2>/dev/null; then
    die "capture ended before the steps; raise --max"
  fi
  step "$kind" "$pane" "$text"
done
sleep "$TAIL"

if [[ $MODE == dry ]]; then
  still still-end.png
  echo "dry run done: $OUT/still-start.png $OUT/still-end.png"
  exit 0
fi

END=$(date +%s.%N)
log "capture end"
kill -INT "$FF_PID" 2>/dev/null || true
wait "$FF_PID" || true
FF_PID=''
DUR=$(awk -v a="$START" -v b="$END" 'BEGIN { printf "%.2f", b - a }')
if ! ffmpeg -nostdin -loglevel error -y -i "$OUT/raw.mp4" -t "$DUR" -map_metadata -1 -an \
  -c:v libx264 -preset medium -crf 23 -pix_fmt yuv420p -r 15 -fps_mode cfr \
  -movflags +faststart "$OUT/final.mp4"; then
  die "encode failed: keeping raw capture at $OUT/raw.mp4"
fi
[[ -s $OUT/final.mp4 ]] || die "final verify failed: $OUT/final.mp4 is empty; keeping raw capture at $OUT/raw.mp4"
FINAL_DUR=$(ffprobe -v error -show_entries format=duration -of default=noprint_wrappers=1:nokey=1 "$OUT/final.mp4" 2>/dev/null) || die "final verify failed: ffprobe could not read $OUT/final.mp4; keeping raw capture at $OUT/raw.mp4"
[[ $FINAL_DUR =~ $num_re ]] && awk -v d="$FINAL_DUR" 'BEGIN { exit !(d > 0) }' || die "final verify failed: $OUT/final.mp4 has no positive duration; keeping raw capture at $OUT/raw.mp4"
rm -f "$OUT/raw.mp4" || die "removing raw capture failed: $OUT/raw.mp4"
[[ ! -e $OUT/raw.mp4 ]] || die "removing raw capture failed: $OUT/raw.mp4"
LOGDIR=$OUT
case $(basename "$OUT") in round-*) LOGDIR=$(dirname "$OUT") ;; esac
TAKE=1
if [[ -f $LOGDIR/takes.log ]]; then TAKE=$(($(wc -l <"$LOGDIR/takes.log") + 1)); fi
printf '%s take %d duration %ss raw.mp4 removed\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$TAKE" "$DUR" >>"$LOGDIR/takes.log"
log "trim 0 $DUR take $TAKE raw.mp4 removed"
echo "take $TAKE: $OUT/final.mp4 (${DUR}s); raw.mp4 removed; log $LOG"