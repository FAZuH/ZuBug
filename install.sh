#!/usr/bin/env bash
# Install a ZuBug release into the store, then set up the workspace with zb init.
# Usage: ./install.sh [DIR] [--allow-dirty] [--campaigns] [--no-boot-service]
set -euo pipefail

err() { printf 'error: %s\n' "$*" >&2; }

expand_tilde() {
  case "$1" in
    "~") printf '%s' "${HOME:-}" ;;
    "~/"*) printf '%s/%s' "${HOME:-}" "${1:2}" ;;
    *) printf '%s' "$1" ;;
  esac
}

# Atomically replace dest symlink with one pointing at target (portable:
# os.rename of a temp symlink; GNU mv -Tf is not available on Darwin).
swap_symlink() {
  local target="$1" dest="$2" tmp="$2.tmp-$$-$RELEASE"
  ln -s "$target" "$tmp"
  python3 - "$tmp" "$dest" <<'PYRENAME'
import os, sys
os.rename(sys.argv[1], sys.argv[2])
PYRENAME
}

DIR_ARG=""
ALLOW_DIRTY=0
BOOT_SERVICE=1
CAMPAIGNS=0
while [ $# -gt 0 ]; do
  arg="$1"
  shift
  case "$arg" in
    --allow-dirty) ALLOW_DIRTY=1 ;;
    --campaigns) CAMPAIGNS=1 ;;
    --no-boot-service|--skip-boot-service) BOOT_SERVICE=0 ;;
    --boot-service) printf 'warning: --boot-service is now the default; use --no-boot-service to skip it (campaigns need --campaigns)\n' >&2 ;;
    -h|--help) printf 'usage: install.sh [DIR] [--allow-dirty] [--campaigns] [--no-boot-service]\n'; exit 0 ;;
    --*) err "unknown option: $arg"; exit 2 ;;
    *)
      if [ -n "$DIR_ARG" ]; then err "unexpected extra argument: $arg"; exit 2; fi
      DIR_ARG="$arg"
      ;;
  esac
done

REPO=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

if ! command -v python3 >/dev/null 2>&1; then
  err "python3 is required by install.sh and was not found on PATH"
  exit 1
fi
if ! command -v git >/dev/null 2>&1; then
  err "git is required by install.sh and was not found on PATH"
  exit 1
fi

# 1. Refuse a dirty repo (configs/ or install.sh) unless --allow-dirty.
DIRTY=0
if [ -n "$(git -C "$REPO" status --porcelain -- configs install.sh 2>/dev/null)" ]; then
  DIRTY=1
  if [ "$ALLOW_DIRTY" -ne 1 ]; then
    err "repo has uncommitted changes under configs/ or install.sh; commit them or pass --allow-dirty"
    exit 1
  fi
fi
COMMIT=$(git -C "$REPO" rev-parse HEAD 2>/dev/null) || { err "git rev-parse HEAD failed in $REPO"; exit 1; }
SHORT=$(git -C "$REPO" rev-parse --short HEAD 2>/dev/null) || { err "git rev-parse --short HEAD failed in $REPO"; exit 1; }
STAMP=$(date -u +%Y%m%dT%H%M%S)
RELEASE="$STAMP-$SHORT"
[ "$DIRTY" -eq 1 ] && RELEASE="$RELEASE-dirty"

# Store root: ZUBUG_DATA > XDG_DATA_HOME/zubug > ~/.local/share/zubug.
if [ -n "${ZUBUG_DATA:-}" ]; then
  STORE_RAW="$ZUBUG_DATA"
elif [ -n "${XDG_DATA_HOME:-}" ]; then
  STORE_RAW="$XDG_DATA_HOME/zubug"
else
  STORE_RAW="${HOME:-}/.local/share/zubug"
fi
STORE=$(expand_tilde "$STORE_RAW")
case "$STORE" in
  /*) ;;
  *) STORE="$PWD/$STORE" ;;
esac
# Cache root: ZUBUG_CACHE > XDG_CACHE_HOME/zubug > ~/.cache/zubug.
if [ -n "${ZUBUG_CACHE:-}" ]; then
  CACHE_RAW="$ZUBUG_CACHE"
elif [ -n "${XDG_CACHE_HOME:-}" ]; then
  CACHE_RAW="$XDG_CACHE_HOME/zubug"
else
  CACHE_RAW="${HOME:-}/.cache/zubug"
fi
CACHE=$(expand_tilde "$CACHE_RAW")
case "$CACHE" in
  /*) ;;
  *) CACHE="$PWD/$CACHE" ;;
esac

# 2. Resolve the workspace for rendering and initialize the store layout.
WORKSPACE=$(STORE="$STORE" DIR_ARG="$DIR_ARG" python3 - <<'PYEOF'
import json, os, sys
from pathlib import Path

store = Path(os.environ["STORE"])
dir_arg = os.environ.get("DIR_ARG", "")

def resolve(p):
    p = Path(p).expanduser()
    return (p if p.is_absolute() else Path.cwd() / p).resolve()

config_path = store / "config.json"
pointer = None
config_data = {}
if config_path.is_file():
    try:
        config_data = json.loads(config_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        print(f"{config_path}: invalid JSON: {exc}", file=sys.stderr)
        sys.exit(1)
    if not isinstance(config_data, dict):
        print(f"{config_path}: config must be a JSON object", file=sys.stderr)
        sys.exit(1)
    pointer = config_data.get("workspace") or None

if dir_arg:
    workspace = resolve(dir_arg)
    if pointer and workspace != resolve(pointer):
        print(f"workspace is already {pointer}; to change it run: zb workspace move {dir_arg}", file=sys.stderr)
        sys.exit(1)
    if workspace.exists() and not workspace.is_dir():
        print(f"workspace path is not a directory: {workspace}", file=sys.stderr); sys.exit(1)
    if not pointer and workspace.is_dir() and any(workspace.iterdir()):
        print(f"workspace directory must be empty: {workspace}", file=sys.stderr); sys.exit(1)
elif pointer:
    workspace = resolve(pointer)
    if workspace.exists() and not workspace.is_dir():
        print(f"workspace is not a directory: {workspace}", file=sys.stderr); sys.exit(1)
else:
    print("first install needs a workspace directory: ./install.sh DIR", file=sys.stderr); sys.exit(1)

store_resolved = store.resolve()
if workspace == store_resolved or store_resolved in workspace.parents or workspace in store_resolved.parents:
    print(f"workspace {workspace} overlaps the store {store_resolved}", file=sys.stderr); sys.exit(1)

for relative in ("AGENTS.md", ".opencode/agents", ".opencode/commands", ".opencode/plugins", ".agents/skills"):
    link = workspace / relative
    if link.is_symlink() or not link.exists():
        continue
    print(f"refusing to replace {link}: exists and is not a symlink", file=sys.stderr); sys.exit(1)
marker = workspace / ".zubug"
if marker.exists():
    if not marker.is_file():
        print(f"refusing to replace {marker}: it is not a file", file=sys.stderr); sys.exit(1)
    try:
        mdata = json.loads(marker.read_text(encoding="utf-8"))
    except Exception:
        mdata = {}
    if not isinstance(mdata, dict) or mdata.get("role") != "workspace":
        print(f"refusing to overwrite {marker}: it is not a workspace marker", file=sys.stderr); sys.exit(1)
    store_field = mdata.get("store")
    if store_field and resolve(str(store_field)) != store_resolved:
        print(f"{workspace} is a workspace for {store_field}, not {store_resolved}", file=sys.stderr); sys.exit(1)

if not dir_arg and pointer:
    if workspace.is_dir() and any(workspace.iterdir()):
        wm = workspace / ".zubug"
        wdata = {}
        if wm.is_file():
            try:
                wdata = json.loads(wm.read_text(encoding="utf-8"))
            except Exception:
                wdata = {}
        if not isinstance(wdata, dict) or wdata.get("role") != "workspace":
            print(f"{workspace} is not empty and has no workspace marker; pass it as DIR to adopt it or run zb workspace move", file=sys.stderr)
            sys.exit(1)

store_marker = store / ".zubug"
if store_marker.is_file():
    try:
        existing = json.loads(store_marker.read_text(encoding="utf-8"))
    except Exception:
        existing = {}
    if isinstance(existing, dict) and existing.get("role") == "workspace":
        print(f"{store_resolved} is a workspace, not a store", file=sys.stderr); sys.exit(1)

print(workspace)
PYEOF
) || { err "workspace setup failed (see above)"; exit 1; }

FINAL="$STORE/configs/releases/$RELEASE"
if [ -e "$FINAL" ]; then
  err "release already exists: $RELEASE"
  exit 1
fi

# Preflight passed; initialize the store layout.
STORE="$STORE" python3 - <<'PYEOF'
import json, os
from pathlib import Path
store = Path(os.environ["STORE"])
store.mkdir(parents=True, exist_ok=True)
marker_path = store / ".zubug"
if not marker_path.exists():
    marker_path.write_text(json.dumps({"version": 1, "role": "store"}, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
for name in ("programs", "hunts", "findings", "archive"):
    (store / name).mkdir(exist_ok=True)
PYEOF
mkdir -p "$STORE/configs/releases"

# 3. Binary: ZB_BINARY_PATH override, else download the release asset.
BIN_TMP=""
SWAPPED=0
FINAL_CREATED=0
PREV_CURRENT=""
CONFIG_BACKUP=""
CONFIG_EXISTED=0
cleanup() {
  local rc=$?
  if [ "$rc" -ne 0 ] && [ "${SWAPPED:-0}" -eq 1 ]; then
    if [ -n "${PREV_CURRENT:-}" ]; then
      swap_symlink "$PREV_CURRENT" "$CURRENT" || true
    else
      rm -f "$CURRENT" || true
    fi
    if [ "${CONFIG_EXISTED:-0}" -eq 1 ] && [ -n "${CONFIG_BACKUP:-}" ] && [ -f "${CONFIG_BACKUP:-}" ]; then
      cp "${CONFIG_BACKUP}" "$STORE/config.json" || true
    else
      rm -f "$STORE/config.json" || true
    fi
    if [ "${FINAL_CREATED:-0}" -eq 1 ] && [ -n "${FINAL:-}" ] && [ -d "${FINAL:-}" ]; then
      chmod -R u+w "$FINAL" 2>/dev/null || true
      rm -rf "$FINAL" || true
    fi
  fi
  if [ -n "${STAGING:-}" ] && [ -d "${STAGING:-}" ]; then rm -rf "$STAGING" || true; fi
  if [ -n "${BIN_TMP:-}" ]; then rm -f "${BIN_TMP:-}" || true; fi
  if [ -n "${CONFIG_BACKUP:-}" ]; then rm -f "${CONFIG_BACKUP:-}" || true; fi
  exit "$rc"
}
trap cleanup EXIT

if [ -n "${ZB_BINARY_PATH:-}" ]; then
  BIN_SRC=$(expand_tilde "$ZB_BINARY_PATH")
  case "$BIN_SRC" in
    /*) ;;
    *) BIN_SRC="$PWD/$BIN_SRC" ;;
  esac
  if [ ! -f "$BIN_SRC" ]; then
    err "ZB_BINARY_PATH is not a file: $ZB_BINARY_PATH"
    exit 1
  fi
else
  OS_RAW=$(uname -s)
  case "$OS_RAW" in
    Linux) OS=linux ;;
    Darwin) OS=darwin ;;
    *) err "unsupported OS for binary download: $OS_RAW (set ZB_BINARY_PATH to a local zb binary)"; exit 1 ;;
  esac
  case "$(uname -m)" in
    x86_64) ARCH=x86_64 ;;
    aarch64|arm64) ARCH=aarch64 ;;
    *) err "unsupported architecture for binary download: $(uname -m) (set ZB_BINARY_PATH to a local zb binary)"; exit 1 ;;
  esac
  ASSET="zb-$OS-$ARCH"
  URL="https://github.com/FAZuH/ZuBug/releases/latest/download/$ASSET"
  BIN_TMP="$STORE/configs/.zb-download-$RELEASE-$$"
  if ! command -v curl >/dev/null 2>&1; then
    err "curl is required to download $ASSET and was not found on PATH (or set ZB_BINARY_PATH)"
    exit 1
  fi
  if ! curl -fsSL --max-time 300 -o "$BIN_TMP" "$URL"; then
    err "failed to download zb binary from $URL (missing release asset $ASSET?); set ZB_BINARY_PATH to a local zb binary (build it locally if needed)"
    exit 1
  fi
  chmod 755 "$BIN_TMP"
  BIN_SRC="$BIN_TMP"
fi

if [ -e "$STORE/configs/.staging-$RELEASE" ]; then
  err "staging directory already exists: $STORE/configs/.staging-$RELEASE (remove it first)"
  exit 1
fi
STAGING="$STORE/configs/.staging-$RELEASE"
mkdir "$STAGING"
FILES=$(SRC="$REPO/configs" DST="$STAGING" BIN_SRC="$BIN_SRC" STORE="$STORE" CACHE="$CACHE" WORKSPACE="$WORKSPACE" python3 - <<'PYEOF'
import os, shutil
from pathlib import Path

source = Path(os.environ["SRC"])
target = Path(os.environ["DST"])
values = {
    "ZUBUG_DATA": os.environ["STORE"],
    "ZUBUG_CACHE": os.environ["CACHE"],
    "ZUBUG_WORKSPACE": os.environ["WORKSPACE"],
}
count = 0
for path in sorted(source.rglob("*")):
    destination = target / path.relative_to(source)
    if path.is_dir():
        destination.mkdir(parents=True, exist_ok=True)
    elif path.is_file():
        destination.parent.mkdir(parents=True, exist_ok=True)
        data = path.read_bytes()
        try:
            text = data.decode("utf-8")
            for key, value in values.items():
                text = text.replace("{{" + key + "}}", value)
            rendered = text.encode("utf-8")
        except UnicodeDecodeError:
            rendered = data
        destination.write_bytes(rendered)
        shutil.copymode(path, destination)
        count += 1
bin_dir = target / "bin"
bin_dir.mkdir(exist_ok=True)
shutil.copyfile(os.environ["BIN_SRC"], bin_dir / "zb")
(bin_dir / "zb").chmod(0o755)
count += 1
print(count)
PYEOF
) || { err "failed to stage release $RELEASE"; exit 1; }

if [ -e "$FINAL" ]; then
  err "release already exists: $RELEASE"
  exit 1
fi
mv "$STAGING" "$FINAL"
STAGING=""
FINAL_CREATED=1
python3 - "$FINAL" <<'PYEOF'
import os, sys
from pathlib import Path
root = Path(sys.argv[1])
for path in [root, *root.rglob("*")]:
    try:
        mode = path.lstat().st_mode
    except OSError:
        continue
    os.chmod(path, mode & ~0o222)
PYEOF

CURRENT="$STORE/configs/current"
if [ -e "$CURRENT" ] && [ ! -L "$CURRENT" ]; then
  err "$CURRENT exists and is not a symlink"
  exit 1
fi
if [ -L "$CURRENT" ]; then
  PREV_CURRENT=$(readlink "$CURRENT")
fi
CONFIG_BACKUP="$STORE/configs/.config-backup-$RELEASE-$$"
if [ -f "$STORE/config.json" ]; then
  cp "$STORE/config.json" "$CONFIG_BACKUP"
  CONFIG_EXISTED=1
fi
swap_symlink "releases/$RELEASE" "$CURRENT"
SWAPPED=1

RELEASE="$RELEASE" COMMIT="$COMMIT" DIRTY_FLAG="$DIRTY" AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)" STORE="$STORE" WORKSPACE="$WORKSPACE" python3 - <<'PYEOF'
import json, os
from pathlib import Path
store = Path(os.environ["STORE"])
path = store / "config.json"
config = {"workspace": None, "payout_gate": None, "installed": None, "releases": []}
if path.is_file():
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        print(f"{path}: invalid JSON: {exc}", file=sys.stderr)
        sys.exit(1)
    if not isinstance(data, dict):
        print(f"{path}: config must be a JSON object", file=sys.stderr)
        sys.exit(1)
    config.update(data)
entry = {
    "release": os.environ["RELEASE"],
    "commit": os.environ["COMMIT"],
    "dirty": os.environ["DIRTY_FLAG"] == "1",
    "at": os.environ["AT"],
    "workspace": os.environ["WORKSPACE"],
}
config["installed"] = entry
config["releases"] = [item for item in (config.get("releases") or []) if not (isinstance(item, dict) and item.get("release") == entry["release"])] + [entry]
tmp = path.with_name(f".zb-tmp-config-{os.getpid()}")
tmp.write_text(json.dumps(config, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
os.replace(tmp, path)
PYEOF

printf 'release:   %s\n' "$RELEASE"
printf 'commit:    %s%s\n' "$COMMIT" "$([ "$DIRTY" -eq 1 ] && printf ' (dirty)')"
printf 'workspace: %s\n' "$WORKSPACE"
printf 'files:     %s\n' "$FILES"

# 4. Set up (or repair) the workspace with the installed binary.
export ZUBUG_DATA="$STORE"
export ZUBUG_CACHE="$CACHE"
CURRENT_BIN="$STORE/configs/current/bin/zb"
if [ -n "$DIR_ARG" ]; then
  "$CURRENT_BIN" init "$DIR_ARG"
else
  "$CURRENT_BIN" init
fi

# 5. Best-effort: register this zb binary in the workspace's project
# OpenCode config (.opencode/opencode.json) so hunt sessions can call
# zb MCP tools right away. Same code path as the standalone
# "zb mcp connect --workspace <ws>" command; a missing opencode binary
# or a helper failure warns but never fails the install.
# Opt out with ZB_SKIP_MCP_CONNECT=1.
if [ "${ZB_SKIP_MCP_CONNECT:-}" != "1" ]; then
  if ! "$CURRENT_BIN" mcp connect --workspace "$WORKSPACE"; then
    printf 'warning: zb mcp connect failed; OpenCode MCP registration skipped (rerun: zb mcp connect --workspace %s)\n' "$WORKSPACE" >&2
  fi
fi

# 6. Best-effort: clone the vulnerability-class wiki into the cache so
# hunt sessions can read class references right away. Same warn-not-fail
# posture as step 5: a network-less install still succeeds. Opt out
# with ZB_SKIP_WIKI_INIT=1.
if [ "${ZB_SKIP_WIKI_INIT:-}" != "1" ]; then
  if ! "$CURRENT_BIN" wiki init; then
    printf 'warning: zb wiki init failed; wiki clone skipped (rerun: zb wiki init)\n' >&2
  fi
fi

# 7. Scaffold the Discord notification secrets directory with a README so a
# missing webhook is a documented setup step instead of a silent dead
# channel. Never overwrites an existing file, never creates a key. Opt out
# with ZB_SKIP_DISCORD_SECRETS=1.
if [ "${ZB_SKIP_DISCORD_SECRETS:-}" != "1" ]; then
  # Config dir: ZUBUG_CONFIG_DIR > XDG_CONFIG_HOME/zubug > ~/.config/zubug.
  if [ -n "${ZUBUG_CONFIG_DIR:-}" ]; then
    CONFIG_DIR=$(expand_tilde "$ZUBUG_CONFIG_DIR")
  elif [ -n "${XDG_CONFIG_HOME:-}" ]; then
    CONFIG_DIR="$(expand_tilde "$XDG_CONFIG_HOME")/zubug"
  elif [ -n "${HOME:-}" ]; then
    CONFIG_DIR="$HOME/.config/zubug"
  else
    CONFIG_DIR=""
  fi
  if [ -z "$CONFIG_DIR" ]; then
    printf 'warning: HOME, XDG_CONFIG_HOME and ZUBUG_CONFIG_DIR are unset; Discord secrets scaffold skipped\n' >&2
  else
    SECRETS_DIR="$CONFIG_DIR/secrets/discord"
    if [ ! -d "$SECRETS_DIR" ]; then
      (umask 077 && mkdir -p "$SECRETS_DIR")
    fi
    if [ ! -e "$SECRETS_DIR/README.md" ]; then
      cat > "$SECRETS_DIR/README.md" <<'DISCORD_README'
# Discord notifications

discord-notify reads its webhook from this directory. Agents call it for
user-requested pings (account, tool, sudo, vault needs).

Create notify.key here (mode 0600) with two lines:

1. the Discord webhook URL (https://discord.com/api/webhooks/...)
2. the numeric Discord user ID to mention

    touch notify.key && chmod 600 notify.key
    $EDITOR notify.key

Never commit the key, print it, or paste it into a transcript.
DISCORD_NOTIFY_SECRETS_FILE overrides the location; ZUBUG_CONFIG_DIR or
XDG_CONFIG_HOME relocates this config directory. Without the file,
notifications fail, and the plugin error names this directory.
DISCORD_README
    fi
  fi
fi

# 8. A running OpenCode caches the plugin's resolved path, so after a release
# swap it drops the plugin without logging until it restarts.
if [ -n "$PREV_CURRENT" ]; then
  printf '\nupgraded: restart OpenCode to load the new plugin (background service: opencode service restart; restart any other OpenCode server yourself)\n'
fi

# 9. Optional campaign enrolment: only --campaigns writes the setting, so a
# re-run never turns a machine's campaigns setting off or on by itself.
if [ "$CAMPAIGNS" -eq 1 ]; then
  CAMPAIGN_PLUGIN=$(env WORKSPACE="$WORKSPACE" python3 - <<'PYCAMPAIGNS'
import json, os, subprocess, sys
from pathlib import Path

workspace = Path(os.environ["WORKSPACE"])

def canonical_project(directory):
    try:
        common = subprocess.run(
            ["git", "-C", str(directory), "rev-parse", "--git-common-dir"],
            check=True, capture_output=True, text=True, timeout=2,
        ).stdout.strip()
    except Exception:
        return directory
    if not common:
        return directory
    git_dir = Path(common) if Path(common).is_absolute() else directory / common
    git_dir = Path(os.path.normpath(str(git_dir)))
    return git_dir.parent if git_dir.name == ".git" else git_dir

project = canonical_project(workspace)
plugin_dir = project / ".opencode" / "zubug"
plugin_path = plugin_dir / "plugin.json"
plugin = {}
if plugin_path.is_file():
    try:
        plugin = json.loads(plugin_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        print(f"{plugin_path}: invalid JSON: {exc}", file=sys.stderr)
        sys.exit(1)
    if not isinstance(plugin, dict):
        print(f"{plugin_path}: plugin.json must be a JSON object", file=sys.stderr)
        sys.exit(1)
plugin["campaigns"] = True
plugin_dir.mkdir(parents=True, exist_ok=True)
plugin_mode = plugin_path.stat().st_mode & 0o777 if plugin_path.is_file() else 0o600
plugin_tmp = plugin_path.with_name(f".plugin.json.tmp-{os.getpid()}")
plugin_tmp.write_text(json.dumps(plugin, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
os.chmod(plugin_tmp, plugin_mode)
os.replace(plugin_tmp, plugin_path)
print(plugin_path)
PYCAMPAIGNS
  ) || { err "--campaigns: could not update plugin.json"; exit 1; }
  printf 'campaigns: enrolled in %s\n' "$CAMPAIGN_PLUGIN"
fi

enable_linger() {
  local user="${USER:-}"
  if [ -z "$user" ]; then user=$(id -un 2>/dev/null || true); fi
  if [ -z "$user" ]; then
    printf 'warning: boot service needs lingering to start at boot without a login; run: loginctl enable-linger <user>\n' >&2
    return 0
  fi
  if command -v loginctl >/dev/null 2>&1 && loginctl enable-linger "$user" >/dev/null 2>&1; then
    printf 'boot:      lingering enabled for %s\n' "$user"
  else
    printf 'warning: boot service needs lingering to start at boot without a login; run: loginctl enable-linger %s\n' "$user" >&2
  fi
}

# 10. Boot service: set up and enabled by default on Linux with systemd. Skip
# with --no-boot-service; warn, never fail, without systemd. An OpenCode service
# that is already running (ours or another) is never doubled or broken.
if [ "${ZB_SKIP_BOOT_SERVICE:-}" = "1" ]; then
  printf 'boot:      skipped (ZB_SKIP_BOOT_SERVICE=1)\n'
elif [ "$BOOT_SERVICE" -eq 1 ]; then
  if [ "$(uname -s)" != "Linux" ]; then
    printf 'warning: boot service skipped: systemd is not available on this system\n' >&2
  elif ! command -v systemctl >/dev/null 2>&1; then
    printf 'warning: boot service skipped: systemctl not found (no systemd)\n' >&2
  else
    OPENCODE_BIN=$(command -v opencode 2>/dev/null || true)
    PYTHON_BIN=$(command -v python3 2>/dev/null || true)
    if [ -z "$OPENCODE_BIN" ]; then
      printf 'warning: boot service skipped: opencode not found on PATH\n' >&2
    elif [ -z "$PYTHON_BIN" ]; then
      printf 'warning: boot service skipped: python3 not found on PATH\n' >&2
    else
      case "$OPENCODE_BIN" in
        /*) ;;
        *) OPENCODE_BIN="$PWD/$OPENCODE_BIN" ;;
      esac
      case "$PYTHON_BIN" in
        /*) ;;
        *) PYTHON_BIN="$PWD/$PYTHON_BIN" ;;
      esac
      BOOT_SCRIPT="$CURRENT/systemd/zubug-campaign-location.py"
      if [ ! -f "$BOOT_SCRIPT" ]; then
        printf 'warning: boot service skipped: the release has no campaign location helper at %s\n' "$BOOT_SCRIPT" >&2
      else
        if ! BOOT_OUT=$(env OPENCODE_BIN="$OPENCODE_BIN" PYTHON_BIN="$PYTHON_BIN" BOOT_SCRIPT="$BOOT_SCRIPT" WORKSPACE="$WORKSPACE" STORE="$STORE" CACHE="$CACHE" python3 - <<'PYBOOT'
import json, os, subprocess, sys
from pathlib import Path

home = Path(os.environ.get("HOME") or "~").expanduser()
def xdg(name, fallback):
    value = os.environ.get(name)
    return Path(value).expanduser() if value else home / fallback
config_home = xdg("XDG_CONFIG_HOME", ".config")
state_home = xdg("XDG_STATE_HOME", ".local/state")
data_home = xdg("XDG_DATA_HOME", ".local/share")
cache_home = xdg("XDG_CACHE_HOME", ".cache")
workspace = Path(os.environ["WORKSPACE"])
store = Path(os.environ["STORE"])
cache = Path(os.environ["CACHE"])
opencode_bin = os.environ["OPENCODE_BIN"]
python_bin = os.environ["PYTHON_BIN"]
boot_script = Path(os.environ["BOOT_SCRIPT"])

def skip(reason):
    print(f"warning: boot service skipped: {reason}", file=sys.stderr)
    print("SKIP")
    raise SystemExit(0)

def systemctl_user(*args):
    try:
        return subprocess.run(
            ["systemctl", "--user", *args],
            capture_output=True,
            text=True,
            timeout=15,
        )
    except Exception:
        return None

def pid_alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except PermissionError:
        return True
    except OSError:
        return False

our_active = False
status = systemctl_user("is-active", "--quiet", "zubug-campaign.service")
if status is not None and status.returncode == 0:
    our_active = True

foreign_reason = None
if not our_active:
    service_file = state_home / "opencode" / "service.json"
    try:
        info = json.loads(service_file.read_text(encoding="utf-8"))
        pid = info.get("pid")
        if isinstance(pid, int) and pid > 1 and pid_alive(pid):
            foreign_reason = f"an OpenCode service is already running (pid {pid}); existing service left untouched"
    except (OSError, ValueError):
        pass
if not our_active and foreign_reason is None:
    units = systemctl_user("list-units", "--type=service", "--state=running", "--no-legend", "--no-pager")
    if units is not None and units.returncode == 0:
        for line in units.stdout.splitlines():
            parts = line.split()
            if not parts:
                continue
            name = parts[0]
            if name != "zubug-campaign.service" and "opencode" in name.lower():
                foreign_reason = f"another OpenCode service ({name}) is already running; existing service left untouched"
                break
if foreign_reason is not None:
    skip(foreign_reason)

def install_bin_dir():
    for name in ("ZUBUG_BIN_DIR", "XDG_BIN_HOME"):
        value = os.environ.get(name, "").strip()
        if value:
            return Path(value).expanduser()
    return home / ".local" / "bin"

path_dirs = []
for entry in [
    install_bin_dir(),
    store / "configs" / "current" / "bin",
    Path(opencode_bin).parent,
    Path(python_bin).parent,
    Path("/usr/local/bin"), Path("/usr/bin"), Path("/bin"),
]:
    text = str(entry)
    if text and text not in path_dirs:
        path_dirs.append(text)
unit_env = {
    "HOME": str(home),
    "XDG_CONFIG_HOME": str(config_home),
    "XDG_STATE_HOME": str(state_home),
    "XDG_DATA_HOME": str(data_home),
    "XDG_CACHE_HOME": str(cache_home),
    "PATH": ":".join(path_dirs),
    "ZUBUG_DATA": str(store),
    "ZUBUG_CACHE": str(cache),
    "ZUBUG_WORKSPACE": str(workspace),
}
config_dir_override = os.environ.get("ZUBUG_CONFIG_DIR", "").strip()
if config_dir_override:
    override = Path(config_dir_override).expanduser()
    if not override.is_absolute():
        override = workspace / override
    unit_env["ZUBUG_CONFIG_DIR"] = str(Path(os.path.normpath(str(override))))

config_dir = config_home / "opencode"
config_path = config_dir / "opencode.json"
jsonc = config_dir / "opencode.jsonc"
if jsonc.exists():
    skip(f"{jsonc} exists; set experimental.location_idle_timeout to false there instead")
data = {}
if config_path.is_file():
    try:
        data = json.loads(config_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        skip(f"{config_path}: invalid JSON: {exc}")
    except OSError as exc:
        skip(f"could not read {config_path}: {exc}")
    if not isinstance(data, dict):
        skip(f"{config_path}: config must be a JSON object")
experimental = data.get("experimental")
if experimental is None:
    experimental = {}
elif not isinstance(experimental, dict):
    skip(f"{config_path}: experimental must be a JSON object")
experimental["location_idle_timeout"] = False
data["experimental"] = experimental
tmp = config_path.with_name(f".opencode.json.tmp-{os.getpid()}")
try:
    config_dir.mkdir(parents=True, exist_ok=True)
    mode = config_path.stat().st_mode & 0o777 if config_path.is_file() else 0o600
    tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    os.chmod(tmp, mode)
    os.replace(tmp, config_path)
except OSError as exc:
    try:
        tmp.unlink()
    except OSError:
        pass
    skip(f"could not write {config_path}: {exc}")

def esc(value):
    return '"' + str(value).replace("%", "%%").replace("\\", "\\\\").replace('"', '\\"') + '"'

unit_dir = config_home / "systemd" / "user"
unit_path = unit_dir / "zubug-campaign.service"
service_file = state_home / "opencode" / "service.json"
lines = [
    "[Unit]",
    "Description=ZuBug campaign work: OpenCode service",
    "Wants=network-online.target",
    "After=network-online.target",
    "",
    "[Service]",
    "Type=simple",
    f"WorkingDirectory={esc(workspace)}",
    *[
        f"Environment=\"{key}={str(value).replace('%', '%%').replace(chr(92), chr(92) * 2).replace(chr(34), chr(92) + chr(34))}\""
        for key, value in unit_env.items()
    ],
    f"ExecStart={esc(opencode_bin)} serve --service",
    f"ExecStartPost={esc(python_bin)} {esc(boot_script)} {esc(service_file)} {esc(workspace)}",
    "TimeoutStartSec=90",
    "Restart=on-failure",
    "RestartSec=5",
    "",
    "[Install]",
    "WantedBy=default.target",
    "",
]
try:
    unit_dir.mkdir(parents=True, exist_ok=True)
    unit_path.write_text("\n".join(lines), encoding="utf-8")
except OSError as exc:
    skip(f"could not write {unit_path}: {exc}")
print("ACTIVE" if our_active else "NEW")
print(unit_path)
print(config_path)
PYBOOT
        ); then
          printf 'warning: boot service skipped: the setup helper failed\n' >&2
          BOOT_OUT="SKIP"
        fi
        STATUS=$(printf '%s\n' "$BOOT_OUT" | sed -n '1p')
        UNIT_PATH=$(printf '%s\n' "$BOOT_OUT" | sed -n '2p')
        CONFIG_PATH=$(printf '%s\n' "$BOOT_OUT" | sed -n '3p')
        if [ "$STATUS" = "SKIP" ]; then
          :
        elif [ "$STATUS" = "ACTIVE" ]; then
          printf 'boot:      %s already running (idle unload off in %s)\n' "$UNIT_PATH" "$CONFIG_PATH"
          if ! systemctl --user daemon-reload; then
            printf 'warning: systemctl --user daemon-reload failed; the running service was left as is\n' >&2
            if [ "$CAMPAIGNS" -eq 1 ]; then
              printf 'warning: campaigns enrolment changed; restart the service yourself: systemctl --user restart zubug-campaign.service\n' >&2
            fi
          elif ! systemctl --user enable zubug-campaign.service; then
            printf 'warning: systemctl --user enable zubug-campaign.service failed; enable it yourself\n' >&2
            if [ "$CAMPAIGNS" -eq 1 ]; then
              printf 'warning: campaigns enrolment changed; restart the service yourself: systemctl --user restart zubug-campaign.service\n' >&2
            fi
          else
            printf 'boot:      kept zubug-campaign.service running and enabled\n'
            if [ "$CAMPAIGNS" -eq 1 ]; then
              if systemctl --user restart zubug-campaign.service; then
                printf 'campaigns: restarted zubug-campaign.service to load campaign enrolment\n'
              else
                printf 'warning: campaigns enrolment changed; restart the service yourself: systemctl --user restart zubug-campaign.service\n' >&2
              fi
            fi
          fi
        else
          printf 'boot:      %s (idle unload off in %s)\n' "$UNIT_PATH" "$CONFIG_PATH"
          if ! systemctl --user daemon-reload; then
            printf 'warning: systemctl --user daemon-reload failed; enable the unit yourself: systemctl --user enable --now zubug-campaign.service\n' >&2
          elif ! systemctl --user enable --now zubug-campaign.service; then
            printf 'warning: systemctl --user enable --now zubug-campaign.service failed; enable it yourself\n' >&2
          else
            printf 'boot:      enabled and started zubug-campaign.service\n'
          fi
        fi
        if [ "$STATUS" != "SKIP" ]; then
          enable_linger
        fi
      fi
    fi
  fi
fi
