#!/usr/bin/env bash
set -euo pipefail

# Render deploy/zb-serve/compose.yaml and assert that host XDG_*/ZUBUG_*
# variables never leak into the container, and that ZB_SERVE_* overrides
# still relocate paths and listener settings.
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
COMPOSE="$SCRIPT_DIR/compose.yaml"
COMPOSE_ARGS=(docker compose --env-file /dev/null -f "$COMPOSE")
CLEAN_ENV=(env -i "PATH=$PATH" "HOME=${HOME:-/dev/null}")

HOSTILE_ENV=(
  "XDG_CONFIG_HOME=/host/.config"
  "XDG_CACHE_HOME=/host/.cache"
  "XDG_DATA_HOME=/host/.local/share"
  "XDG_BIN_HOME=/host/.local/bin"
  "ZUBUG_DATA=/host/data"
  "ZUBUG_CONFIG_DIR=/host/config"
  "ZUBUG_CACHE=/host/cache"
  "ZUBUG_BIN_DIR=/host/bin"
  "ZUBUG_WEB_DATA_DIR=/host/web-data"
  "ZUBUG_SNAPSHOT=/host/snapshot.db"
  "ZUBUG_WEB_SECURE_COOKIE=1"
  "ZUBUG_SERVE_TOKEN_FILE=/host/serve-token"
  "ZUBUG_ADMIN_TOKEN_FILE=/host/admin-token"
  "ZUBUG_SERVE_PORT=9999"
  "ZUBUG_SERVE_BIND=10.9.9.9"
  "ZUBUG_PROJECT_CONFIG_DIR=/host/project-config"
  "ZUBUG_WORKSPACE=/host/workspace"
  "ZUBUG_MEMORY_URL=/host/memory"
  "ZUBUG_MEMORY_TOKEN=/host/memory-token"
  "ZUBUG_MEMORY_SUMMARIZER_TOKEN=/host/memory-summarizer-token"
  "HUNTBROWSER_ALLOWED_HOST=/host/browser"
  "HUNTBROWSER_RELAY_IDLE_MS=1"
  "HUNTBROWSER_RELAY_MAX_CONTEXTS=1"
  "HUNTBROWSER_RELAY_CALL_TIMEOUT_MS=1"
  "ZB_LOGIN_BROWSER_CDP_URL=http://host:9222"
  "ZB_LOGIN_BROWSER_HOSTS=host.example.test"
  "LOGIN_BROWSER_VNC_PASSWORD_FILE=/host/vnc-password"
)

RELOCATED_ENV=(
  "ZB_SERVE_IMAGE_TAG=relocated"
  "ZB_SERVE_DATA=/srv/zb-data"
  "ZB_SERVE_CONFIG_DIR=/srv/config"
  "ZB_SERVE_XDG_CONFIG_HOME=/srv/xdg-config"
  "ZB_SERVE_CACHE=/srv/cache"
  "ZB_SERVE_XDG_CACHE_HOME=/srv/xdg-cache"
  "ZB_SERVE_WEB_DATA_DIR=/srv/web-data"
  "ZB_SERVE_SNAPSHOT=/srv/snapshot.db"
  "ZB_SERVE_SECURE_COOKIE=1"
  "ZB_SERVE_TOKEN_FILE=/srv/serve-token"
  "ZB_SERVE_ADMIN_TOKEN_FILE=/srv/admin-token"
  "ZB_SERVE_PORT=7800"
  "ZB_SERVE_BIND=10.1.2.3"
  "ZB_SERVE_CONTAINER_BIND=127.0.0.1"
  "ZB_SERVE_OPTMEM_VERSION=v9.9.9"
  "ZB_SERVE_OPTMEM_SHA256=9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
  "ZB_SERVE_OPTMEM_ALLOWED_HOST=memory.example.test"
  "ZB_SERVE_OPTMEM_UPSTREAM=optmem:9000"
  "ZB_SERVE_HUNTBROWSER_ALLOWED_HOST=browser.example.test"
  "ZB_SERVE_HUNTBROWSER_RELAY_IDLE_MS=60000"
  "ZB_SERVE_HUNTBROWSER_RELAY_MAX_CONTEXTS=4"
  "ZB_SERVE_HUNTBROWSER_RELAY_CALL_TIMEOUT_MS=120000"
  "ZB_SERVE_LOGIN_BROWSER_CDP_URL=http://login-browser:9999"
  "ZB_SERVE_LOGIN_BROWSER_HOSTS=login.example.test"
)

check_config() {
  local mode=$1 json=$2
  python3 - "$mode" "$json" <<'PY'
import json
import sys

mode = sys.argv[1]
cfg = json.loads(sys.argv[2])
svc = cfg["services"]["zb-serve"]
env = svc["environment"]

if mode == "default":
    assert "optmem" not in cfg["services"], f"{mode}: optional optmem is on by default"
    assert "login-browser" not in cfg["services"], f"{mode}: optional login-browser is on by default"
    expected_env = {
        "ZUBUG_DATA": "/data",
        "ZUBUG_CONFIG_DIR": "",
        "XDG_CONFIG_HOME": "",
        "ZUBUG_CACHE": "",
        "XDG_CACHE_HOME": "",
        "ZUBUG_WEB_DATA_DIR": "",
        "ZUBUG_SNAPSHOT": "",
        "ZUBUG_WEB_SECURE_COOKIE": "",
        "ZUBUG_SERVE_TOKEN_FILE": "",
        "ZUBUG_ADMIN_TOKEN_FILE": "",
        "ZUBUG_SERVE_BIND": "0.0.0.0",
        "ZUBUG_SERVE_PORT": "7700",
        "ZB_LOGIN_BROWSER_CDP_URL": "http://login-browser:9223",
        "ZB_LOGIN_BROWSER_HOSTS": "",
    }
    expected_image = "zb-serve:dev"
    expected_target = "/data"
    expected_port = ("127.0.0.1", "7700", 7700)
    expected_optmem_upstream = "optmem:8787"
    expected_optmem_env = {
        "OPTMEM_BIND": "0.0.0.0:8787",
        "OPTMEM_TOKEN_FILE": "/data/optmem-mcp-token",
        "OPTMEM_MEMORY_DIR": "/data/memory",
        "OPTMEM_ALLOWED_HOST": "",
    }
    expected_huntbrowser_host = ""
    expected_relay_env = {
        "HUNTBROWSER_URL": "http://huntbrowser:8931/mcp",
        "HUNTBROWSER_RELAY_PORT": "8932",
        "HUNTBROWSER_RELAY_IDLE_MS": "900000",
        "HUNTBROWSER_RELAY_MAX_CONTEXTS": "8",
        "HUNTBROWSER_RELAY_CALL_TIMEOUT_MS": "180000",
    }
    expected_login_cdp_url = "http://login-browser:9223"
    expected_login_hosts = ""
elif mode == "relocated":
    expected_env = {
        "ZUBUG_DATA": "/srv/zb-data",
        "ZUBUG_CONFIG_DIR": "/srv/config",
        "XDG_CONFIG_HOME": "/srv/xdg-config",
        "ZUBUG_CACHE": "/srv/cache",
        "XDG_CACHE_HOME": "/srv/xdg-cache",
        "ZUBUG_WEB_DATA_DIR": "/srv/web-data",
        "ZUBUG_SNAPSHOT": "/srv/snapshot.db",
        "ZUBUG_WEB_SECURE_COOKIE": "1",
        "ZUBUG_SERVE_TOKEN_FILE": "/srv/serve-token",
        "ZUBUG_ADMIN_TOKEN_FILE": "/srv/admin-token",
        "ZUBUG_SERVE_BIND": "127.0.0.1",
        "ZUBUG_SERVE_PORT": "7800",
        "ZB_LOGIN_BROWSER_CDP_URL": "http://login-browser:9999",
        "ZB_LOGIN_BROWSER_HOSTS": "login.example.test",
    }
    expected_image = "zb-serve:relocated"
    expected_target = "/srv/zb-data"
    expected_port = ("10.1.2.3", "7800", 7800)
    expected_optmem_upstream = "optmem:9000"
    expected_optmem_env = {
        "OPTMEM_BIND": "0.0.0.0:8787",
        "OPTMEM_TOKEN_FILE": "/data/optmem-mcp-token",
        "OPTMEM_MEMORY_DIR": "/data/memory",
        "OPTMEM_ALLOWED_HOST": "memory.example.test",
    }
    expected_huntbrowser_host = "browser.example.test"
    expected_relay_env = {
        "HUNTBROWSER_URL": "http://huntbrowser:8931/mcp",
        "HUNTBROWSER_RELAY_PORT": "8932",
        "HUNTBROWSER_RELAY_IDLE_MS": "60000",
        "HUNTBROWSER_RELAY_MAX_CONTEXTS": "4",
        "HUNTBROWSER_RELAY_CALL_TIMEOUT_MS": "120000",
    }
    expected_login_cdp_url = "http://login-browser:9999"
    expected_login_hosts = "login.example.test"
else:
    raise SystemExit(f"unknown mode: {mode}")

assert env == expected_env, f"{mode}: unexpected environment {env!r}"
assert svc.get("image") == expected_image, f"{mode}: unexpected image {svc.get('image')!r}"
assert "/host/" not in json.dumps(svc), f"{mode}: host value leaked into {svc!r}"
healthcheck = svc.get("healthcheck") or {}
test = healthcheck.get("test") or []
script = "\n".join(test) if isinstance(test, list) else str(test)
script = script.replace("$$", "$")
assert '"method":"initialize"' in script, f"{mode}: healthcheck is not an initialize probe"
assert '"zb_api":{"protocol":1}' in script, (
    f"{mode}: healthcheck does not send zb_api.protocol 1"
)
assert "Mcp-Session-Id" in script, f"{mode}: healthcheck does not check session id"
assert '[ "$CODE" = "200" ]' in script, f"{mode}: healthcheck does not require HTTP 200"
volumes = svc.get("volumes") or []
assert len(volumes) == 1 and volumes[0].get("target") == expected_target, (
    f"{mode}: unexpected volumes {volumes!r}"
)
assert "ports" not in svc, f"{mode}: zb-serve publishes a port {svc['ports']!r}"
board = cfg["services"]["board"]
proxy = cfg["services"]["proxy"]
assert "ports" not in board, f"{mode}: board publishes a port {board['ports']!r}"
ports = proxy.get("ports") or []
assert len(ports) == 1, f"{mode}: unexpected ports {ports!r}"
port = ports[0]
host_ip, published, target = expected_port
assert port.get("host_ip") == host_ip, f"{mode}: unexpected host_ip {port!r}"
assert str(port.get("published")) == published, f"{mode}: unexpected published {port!r}"
assert port.get("target") == target, f"{mode}: unexpected target {port!r}"
assert proxy["environment"] == {
    "PROXY_PORT": published,
    "ZB_UPSTREAM": f"zb-serve:{published}",
    "ZB_OPTMEM_UPSTREAM": expected_optmem_upstream,
}, f"{mode}: unexpected proxy environment {proxy['environment']!r}"
assert set(proxy.get("networks", {})) == {"default", "huntbrowser-proxy", "login-view"}, (
    f"{mode}: proxy networks {proxy.get('networks')!r}"
)
assert set(svc.get("networks", {})) == {"default", "login-cdp"}, (
    f"{mode}: zb-serve networks {svc.get('networks')!r}"
)

huntbrowser = cfg["services"]["huntbrowser"]
assert huntbrowser.get("image") == f"zb-huntbrowser:{expected_image.split(':', 1)[1]}", (
    f"{mode}: huntbrowser image {huntbrowser.get('image')!r}"
)
assert "profiles" not in huntbrowser, f"{mode}: huntbrowser is optional {huntbrowser.get('profiles')!r}"
assert set(huntbrowser.get("networks", {})) == {"huntbrowser-relay", "huntbrowser-egress"}, (
    f"{mode}: huntbrowser networks {huntbrowser.get('networks')!r}"
)
assert "ports" not in huntbrowser, f"{mode}: huntbrowser publishes a port {huntbrowser['ports']!r}"
assert huntbrowser.get("read_only") is True, f"{mode}: huntbrowser is writable"
assert huntbrowser.get("cap_drop") == ["ALL"], f"{mode}: huntbrowser cap_drop {huntbrowser.get('cap_drop')!r}"
assert huntbrowser.get("security_opt") == ["no-new-privileges:true"], (
    f"{mode}: huntbrowser security_opt {huntbrowser.get('security_opt')!r}"
)
assert huntbrowser.get("mem_limit") == str(3 * 1024 * 1024 * 1024), (
    f"{mode}: huntbrowser mem_limit {huntbrowser.get('mem_limit')!r}"
)
assert huntbrowser.get("pids_limit") == 512, f"{mode}: huntbrowser pids_limit {huntbrowser.get('pids_limit')!r}"
assert huntbrowser.get("shm_size") == str(512 * 1024 * 1024), (
    f"{mode}: huntbrowser shm_size {huntbrowser.get('shm_size')!r}"
)
assert huntbrowser.get("environment") == {"HUNTBROWSER_ALLOWED_HOST": expected_huntbrowser_host}, (
    f"{mode}: huntbrowser environment {huntbrowser.get('environment')!r}"
)
assert "volumes" not in huntbrowser, f"{mode}: huntbrowser mounts {huntbrowser.get('volumes')!r}"

relay = cfg["services"]["huntbrowser-relay"]
assert relay.get("image") == f"zb-huntbrowser-relay:{expected_image.split(':', 1)[1]}", (
    f"{mode}: huntbrowser-relay image {relay.get('image')!r}"
)
assert "profiles" not in relay, f"{mode}: huntbrowser-relay is optional {relay.get('profiles')!r}"
assert set(relay.get("networks", {})) == {"huntbrowser-proxy", "huntbrowser-relay"}, (
    f"{mode}: huntbrowser-relay networks {relay.get('networks')!r}"
)
assert "ports" not in relay, f"{mode}: huntbrowser-relay publishes a port {relay['ports']!r}"
assert relay.get("read_only") is True, f"{mode}: huntbrowser-relay is writable"
assert relay.get("cap_drop") == ["ALL"], f"{mode}: huntbrowser-relay cap_drop {relay.get('cap_drop')!r}"
assert relay.get("security_opt") == ["no-new-privileges:true"], (
    f"{mode}: huntbrowser-relay security_opt {relay.get('security_opt')!r}"
)
assert relay.get("mem_limit") == str(128 * 1024 * 1024), (
    f"{mode}: huntbrowser-relay mem_limit {relay.get('mem_limit')!r}"
)
assert relay.get("pids_limit") == 128, f"{mode}: huntbrowser-relay pids_limit {relay.get('pids_limit')!r}"
assert relay.get("environment") == expected_relay_env, (
    f"{mode}: huntbrowser-relay environment {relay.get('environment')!r}"
)
assert "volumes" not in relay, f"{mode}: huntbrowser-relay mounts {relay.get('volumes')!r}"

egress = cfg["services"]["egress-proxy"]
assert egress.get("image") == f"zb-egress-proxy:{expected_image.split(':', 1)[1]}", (
    f"{mode}: egress-proxy image {egress.get('image')!r}"
)
assert "profiles" not in egress, f"{mode}: egress-proxy is optional {egress.get('profiles')!r}"
assert set(egress.get("networks", {})) == {"huntbrowser-egress", "login-egress", "egress"}, (
    f"{mode}: egress-proxy networks {egress.get('networks')!r}"
)
assert "ports" not in egress, f"{mode}: egress-proxy publishes a port {egress['ports']!r}"
assert egress.get("read_only") is True, f"{mode}: egress-proxy is writable"
assert egress.get("cap_drop") == ["ALL"], f"{mode}: egress-proxy cap_drop {egress.get('cap_drop')!r}"
assert egress.get("security_opt") == ["no-new-privileges:true"], (
    f"{mode}: egress-proxy security_opt {egress.get('security_opt')!r}"
)
assert egress.get("mem_limit") == str(128 * 1024 * 1024), (
    f"{mode}: egress-proxy mem_limit {egress.get('mem_limit')!r}"
)
assert egress.get("pids_limit") == 128, f"{mode}: egress-proxy pids_limit {egress.get('pids_limit')!r}"
assert "volumes" not in egress, f"{mode}: egress-proxy mounts {egress.get('volumes')!r}"

networks = cfg["networks"]
for name in ("huntbrowser-proxy", "huntbrowser-relay", "huntbrowser-egress", "login-cdp", "login-view", "login-egress"):
    network = networks[name]
    assert network.get("internal") is True, f"{mode}: {name} is not internal {network!r}"
    assert network.get("driver_opts") == {
        "com.docker.network.bridge.gateway_mode_ipv4": "isolated",
        "com.docker.network.bridge.gateway_mode_ipv6": "isolated",
    }, f"{mode}: {name} driver_opts {network.get('driver_opts')!r}"
for name in ("default", "egress"):
    assert not networks[name].get("internal"), f"{mode}: {name} is internal {networks[name]!r}"
    assert "driver_opts" not in networks[name], f"{mode}: {name} driver_opts {networks[name].get('driver_opts')!r}"
if mode == "relocated":
    optmem = cfg["services"]["optmem"]
    assert optmem.get("profiles") == ["optmem"], f"{mode}: optmem profile {optmem.get('profiles')!r}"
    assert optmem.get("environment") == expected_optmem_env, f"{mode}: optmem environment {optmem.get('environment')!r}"
    assert optmem.get("image") == "zb-optmem:relocated", f"{mode}: optmem image {optmem.get('image')!r}"
    assert optmem.get("build", {}).get("args") == {
        "OPTMEM_VERSION": "v9.9.9",
        "OPTMEM_MCP_SHA256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
    }, f"{mode}: optmem build args {optmem.get('build')!r}"
    assert "ports" not in optmem, f"{mode}: optmem publishes a port {optmem['ports']!r}"
    optmem_volumes = optmem.get("volumes") or []
    assert len(optmem_volumes) == 1, f"{mode}: optmem volumes {optmem.get('volumes')!r}"
    assert (optmem_volumes[0].get("source"), optmem_volumes[0].get("target")) == ("optmem-data", "/data"), (
        f"{mode}: optmem volumes {optmem.get('volumes')!r}"
    )
    assert "optmem-data" in cfg.get("volumes", {}), f"{mode}: optmem-data volume missing"
    login = cfg["services"]["login-browser"]
    assert login.get("profiles") == ["login-browser"], f"{mode}: login-browser profile {login.get('profiles')!r}"
    assert login.get("image") == "zb-login-browser:relocated", f"{mode}: login-browser image {login.get('image')!r}"
    assert set(login.get("networks", {})) == {"login-cdp", "login-view", "login-egress"}, (
        f"{mode}: login-browser networks {login.get('networks')!r}"
    )
    assert "ports" not in login, f"{mode}: login-browser publishes a port {login['ports']!r}"
    assert login.get("read_only") is True, f"{mode}: login-browser is writable"
    assert login.get("cap_drop") == ["ALL"], f"{mode}: login-browser cap_drop {login.get('cap_drop')!r}"
    assert login.get("security_opt") == ["no-new-privileges:true"], (
        f"{mode}: login-browser security_opt {login.get('security_opt')!r}"
    )
    assert login.get("mem_limit") == str(768 * 1024 * 1024), (
        f"{mode}: login-browser mem_limit {login.get('mem_limit')!r}"
    )
    assert login.get("pids_limit") == 512, f"{mode}: login-browser pids_limit {login.get('pids_limit')!r}"
    assert login.get("shm_size") == str(512 * 1024 * 1024), (
        f"{mode}: login-browser shm_size {login.get('shm_size')!r}"
    )
    login_volumes = login.get("volumes") or []
    assert len(login_volumes) == 1, f"{mode}: login-browser volumes {login.get('volumes')!r}"
    assert (login_volumes[0].get("source"), login_volumes[0].get("target")) == ("login-profile", "/config"), (
        f"{mode}: login-browser volumes {login.get('volumes')!r}"
    )
    assert "login-profile" in cfg.get("volumes", {}), f"{mode}: login-profile volume missing"
    assert "environment" not in login, f"{mode}: login-browser environment {login.get('environment')!r}"
assert board.get("network_mode") == "none", f"{mode}: board has a network {board!r}"
socket = [(name, v) for name, one in cfg["services"].items() for v in one.get("volumes", []) if v["source"] == "board-socket"]
assert sorted(name for name, _ in socket) == ["board", "proxy"], f"{mode}: who mounts the board socket {socket!r}"
for name, one in cfg["services"].items():
    assert one.get("healthcheck", {}).get("test"), f"{mode}: {name} has no health check"
assert "/host/" not in json.dumps(cfg["services"]), f"{mode}: host value leaked"
PY
}

for label in clean polluted relocated; do
  case "$label" in
    clean)
      json=$("${CLEAN_ENV[@]}" "${COMPOSE_ARGS[@]}" config --format json)
      "${CLEAN_ENV[@]}" "${COMPOSE_ARGS[@]}" config -q
      check_config default "$json"
      ;;
    polluted)
      json=$("${CLEAN_ENV[@]}" "${HOSTILE_ENV[@]}" "${COMPOSE_ARGS[@]}" config --format json)
      "${CLEAN_ENV[@]}" "${HOSTILE_ENV[@]}" "${COMPOSE_ARGS[@]}" config -q
      check_config default "$json"
      ;;
    relocated)
      json=$("${CLEAN_ENV[@]}" "${HOSTILE_ENV[@]}" "${RELOCATED_ENV[@]}" "${COMPOSE_ARGS[@]}" --profile optmem --profile login-browser config --format json)
      "${CLEAN_ENV[@]}" "${HOSTILE_ENV[@]}" "${RELOCATED_ENV[@]}" "${COMPOSE_ARGS[@]}" --profile optmem --profile login-browser config -q
      check_config relocated "$json"
      ;;
  esac
  printf 'PASS compose render: %s\n' "$label"
done
