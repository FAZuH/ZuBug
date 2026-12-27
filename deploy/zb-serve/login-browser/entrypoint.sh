#!/bin/bash
set -euo pipefail

password_file="${LOGIN_BROWSER_VNC_PASSWORD_FILE:-/config/vnc-password}"
if [ ! -f "$password_file" ]; then
  echo "login-browser: missing VNC password file $password_file" >&2
  exit 1
fi
mode=$(stat -c '%a' "$password_file")
if [ "$mode" != "600" ]; then
  echo "login-browser: VNC password file $password_file must be mode 0600 (is $mode)" >&2
  exit 1
fi
password=$(head -n 1 "$password_file")
if [ -z "$password" ] || [ "$password" = "secret" ]; then
  echo "login-browser: VNC password file $password_file is empty or uses the default password" >&2
  exit 1
fi

display="${LOGIN_BROWSER_DISPLAY:-:99}"
cdp_port="${LOGIN_BROWSER_CDP_PORT:-9222}"
cdp_forward_port="${LOGIN_BROWSER_CDP_FORWARD_PORT:-9223}"
vnc_port="${LOGIN_BROWSER_VNC_PORT:-6080}"

chromium_pid=""
shutdown() {
  trap '' TERM INT
  if [ -n "$chromium_pid" ]; then
    python3 /usr/local/bin/login-browser-close.py 2>/dev/null || true
    (
      sleep 5
      kill -TERM "$chromium_pid" 2>/dev/null || true
      sleep 5
      kill -KILL "$chromium_pid" 2>/dev/null || true
    ) &
    watchdog=$!
    wait "$chromium_pid" 2>/dev/null || true
    kill "$watchdog" 2>/dev/null || true
  fi
  kill $(jobs -p) 2>/dev/null || true
  exit 0
}
trap shutdown TERM INT

Xvfb "$display" -screen 0 1280x800x24 -nolisten tcp -ac >/tmp/xvfb.log 2>&1 &
for _ in $(seq 1 100); do
  if [ -S "/tmp/.X11-unix/X${display#:}" ]; then
    break
  fi
  sleep 0.1
done
if [ ! -S "/tmp/.X11-unix/X${display#:}" ]; then
  echo "login-browser: Xvfb did not start" >&2
  cat /tmp/xvfb.log >&2 || true
  exit 1
fi

x11vnc -display "$display" -forever -shared -localhost -rfbport 5900 \
  -passwdfile "$password_file" -nosetclipboard -noclipboard >/tmp/x11vnc.log 2>&1 &

DISPLAY="$display" chromium \
  --user-data-dir=/config \
  --remote-debugging-port="$cdp_port" \
  --remote-debugging-address=127.0.0.1 \
  --no-sandbox \
  --disable-dev-shm-usage \
  --disable-quic \
  --proxy-server=http://egress-proxy:3128 \
  --proxy-bypass-list="<-loopback>" \
  --no-first-run \
  --no-default-browser-check \
  --disable-background-networking \
  --disable-sync \
  --disable-translate \
  --window-size=1280,800 \
  about:blank >/tmp/chromium.log 2>&1 &
chromium_pid=$!

find_peer_ip() {
  local host="$1"
  local peer_ip iface ip
  for _ in $(seq 1 60); do
    for peer_ip in $(getent ahostsv4 "$host" 2>/dev/null | awk '{print $1}' | sort -u || true); do
      iface=$(ip -o route get "$peer_ip" 2>/dev/null | sed -n 's/.* dev \([^ ]*\).*/\1/p' || true)
      if [ -n "$iface" ]; then
        ip=$(ip -o -4 addr show dev "$iface" 2>/dev/null | sed -n 's/.* inet \([^/]*\)\/.*/\1/p' || true)
        if [ -n "$ip" ]; then
          printf '%s\n' "$ip"
          return 0
        fi
      fi
    done
    sleep 0.5
  done
  return 1
}

cdp_bind_ip=$(find_peer_ip zb-serve || true)
if [ -z "$cdp_bind_ip" ]; then
  echo "login-browser: cannot find the login-cdp address for zb-serve" >&2
  exit 1
fi
socat TCP-LISTEN:"$cdp_forward_port",fork,reuseaddr,bind="$cdp_bind_ip" TCP:127.0.0.1:"$cdp_port" >/tmp/socat.log 2>&1 &

view_bind_ip=$(find_peer_ip proxy || true)
if [ -z "$view_bind_ip" ]; then
  echo "login-browser: cannot find the login-view address for proxy" >&2
  exit 1
fi
printf '%s\n' "$view_bind_ip" >/tmp/view-ip
websockify --web /usr/share/novnc "$view_bind_ip:$vnc_port" 127.0.0.1:5900 >/tmp/websockify.log 2>&1 &

wait -n
