#!/usr/bin/env bash
# Install a ZuBug release into the store, then set up the workspace with zb init.
# Usage: ./install.sh [DIR] [--allow-dirty] [--profile NAME]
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
PROFILE_ARG=""
PROFILE_SEEN=0
while [ $# -gt 0 ]; do
  arg="$1"
  shift
  case "$arg" in
    --allow-dirty) ALLOW_DIRTY=1 ;;
    --profile)
      if [ "$PROFILE_SEEN" -eq 1 ]; then err "--profile given twice"; exit 2; fi
      PROFILE_SEEN=1
      if [ $# -lt 1 ]; then err "--profile needs a profile name"; exit 2; fi
      PROFILE_ARG="$1"
      shift
      ;;
    --profile=*)
      if [ "$PROFILE_SEEN" -eq 1 ]; then err "--profile given twice"; exit 2; fi
      PROFILE_SEEN=1
      PROFILE_ARG="${arg#--profile=}"
      ;;
    -h|--help) printf 'usage: install.sh [DIR] [--allow-dirty] [--profile NAME]\n'; exit 0 ;;
    --*) err "unknown option: $arg"; exit 2 ;;
    *)
      if [ -n "$DIR_ARG" ]; then err "unexpected extra argument: $arg"; exit 2; fi
      DIR_ARG="$arg"
      ;;
  esac
done

REPO=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

PROFILE="${PROFILE_ARG:-${ZB_PROFILE:-}}"
if [ "$PROFILE_SEEN" -eq 1 ] && [ -z "$PROFILE_ARG" ]; then
  err "--profile needs a profile name"
  exit 2
fi
if [ -n "$PROFILE" ] && [ "$PROFILE" != "full" ]; then
  case "$PROFILE" in
    *[!A-Za-z0-9._-]*|.*)
      err "invalid profile name: $PROFILE (use letters, digits, '-', '_' or '.', not starting with '.')"
      exit 2
      ;;
  esac
  if [ ! -f "$REPO/configs/profiles/$PROFILE.json" ]; then
    AVAILABLE=""
    for profile_file in "$REPO"/configs/profiles/*.json; do
      [ -e "$profile_file" ] || continue
      profile_base=$(basename "$profile_file" .json)
      AVAILABLE="${AVAILABLE:+$AVAILABLE }$profile_base"
    done
    err "unknown profile: $PROFILE (available: ${AVAILABLE:-none})"
    exit 2
  fi
  if ! PROFILE_FILE="$REPO/configs/profiles/$PROFILE.json" PROFILE_NAME="$PROFILE" python3 - <<'PYVALIDATE'
import json, os, sys
from pathlib import Path

path = Path(os.environ["PROFILE_FILE"])
name = os.environ["PROFILE_NAME"]
try:
    data = json.loads(path.read_text(encoding="utf-8"))
except (OSError, json.JSONDecodeError) as exc:
    print(f"{path}: invalid profile JSON: {exc}", file=sys.stderr)
    sys.exit(1)
if not isinstance(data, dict):
    print(f"{path}: profile must be a JSON object", file=sys.stderr)
    sys.exit(1)
unknown = sorted(set(data) - {"name", "files", "agents", "commands", "plugins", "skills"})
if unknown:
    print(f"{path}: unknown key(s): {', '.join(unknown)}", file=sys.stderr)
    sys.exit(1)
if "name" in data and data["name"] != name:
    print(f"{path}: name does not match the profile file name", file=sys.stderr)
    sys.exit(1)
for field in ("files", "agents", "commands", "plugins", "skills"):
    value = data.get(field, [])
    if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
        print(f"{path}: {field} must be an array of strings", file=sys.stderr)
        sys.exit(1)
    if len(value) != len(set(value)):
        print(f"{path}: {field} lists an entry twice", file=sys.stderr)
        sys.exit(1)
    for entry in value:
        if not entry or entry.startswith("/") or ".." in Path(entry).parts or chr(92) in entry:
            print(f"{path}: {field} entry must be a relative path without '..': {entry}", file=sys.stderr)
            sys.exit(1)
PYVALIDATE
  then
    err "invalid profile: $PROFILE"
    exit 2
  fi
fi

# 1. FAZuH/agent must be installed locally.
AGENT_HOME=$(expand_tilde "${FAZUH_AGENT_HOME:-${HOME:-}/.local/share/fazuh-agent}")
if [ ! -f "$AGENT_HOME/config/instructions/global-instruction.md" ]; then
  err "FAZuH/agent is not installed at $AGENT_HOME (missing config/instructions/global-instruction.md)"
  err "install it first (https://github.com/FAZuH/agent) or set FAZUH_AGENT_HOME to its checkout"
  exit 1
fi

if ! command -v python3 >/dev/null 2>&1; then
  err "python3 is required by install.sh and was not found on PATH"
  exit 1
fi
if ! command -v git >/dev/null 2>&1; then
  err "git is required by install.sh and was not found on PATH"
  exit 1
fi

# 2. Refuse a dirty repo (configs/ or install.sh) unless --allow-dirty.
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

# Store root: ZUBUG_DATA, default ~/.local/share/zubug.
STORE=$(expand_tilde "${ZUBUG_DATA:-${HOME:-}/.local/share/zubug}")
case "$STORE" in
  /*) ;;
  *) STORE="$PWD/$STORE" ;;
esac
CACHE=$(expand_tilde "${ZUBUG_CACHE:-${HOME:-}/.cache/zubug}")
case "$CACHE" in
  /*) ;;
  *) CACHE="$PWD/$CACHE" ;;
esac

# 3. Resolve the workspace for rendering and initialize the store layout.
WORKSPACE=$(STORE="$STORE" DIR_ARG="$DIR_ARG" PROFILE="$PROFILE" python3 - <<'PYEOF'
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

profile = os.environ.get("PROFILE", "")
marker_profile = ""
marker_candidate = workspace / ".zubug"
if marker_candidate.is_file():
    try:
        marker_data = json.loads(marker_candidate.read_text(encoding="utf-8"))
    except Exception:
        marker_data = {}
    if isinstance(marker_data, dict) and isinstance(marker_data.get("profile"), str):
        marker_profile = marker_data["profile"]
for relative in ("AGENTS.md", ".opencode/agents", ".opencode/commands", ".opencode/plugins", ".agents/skills"):
    link = workspace / relative
    if link.is_symlink() or not link.exists():
        continue
    if relative != "AGENTS.md" and link.is_dir():
        if profile and profile != "full":
            continue
        if marker_profile:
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
for name in ("platforms", "vendors", "programs", "hunts", "findings", "archive"):
    (store / name).mkdir(exist_ok=True)
ledger = store / "ledger.jsonl"
if not ledger.exists():
    ledger.touch()
PYEOF
mkdir -p "$STORE/configs/releases"

# 4. Binary: ZB_BINARY_PATH override, else download the release asset.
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
    err "failed to download zb binary from $URL (missing release asset $ASSET?)"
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
if [ -n "$PROFILE" ] && [ "$PROFILE" != "full" ]; then
  printf 'profile:   %s\n' "$PROFILE"
fi
printf 'commit:    %s%s\n' "$COMMIT" "$([ "$DIRTY" -eq 1 ] && printf ' (dirty)')"
printf 'workspace: %s\n' "$WORKSPACE"
printf 'files:     %s\n' "$FILES"

# 5. Set up (or repair) the workspace with the installed binary.
export ZUBUG_DATA="$STORE"
CURRENT_BIN="$STORE/configs/current/bin/zb"
if [ -n "$PROFILE" ]; then
  if [ -n "$DIR_ARG" ]; then
    "$CURRENT_BIN" init --profile "$PROFILE" "$DIR_ARG"
  else
    "$CURRENT_BIN" init --profile "$PROFILE"
  fi
elif [ -n "$DIR_ARG" ]; then
  "$CURRENT_BIN" init "$DIR_ARG"
else
  "$CURRENT_BIN" init
fi

# 6. Best-effort: register this zb binary with the installing user's
# OpenCode config so hunt sessions can call zb MCP tools right away.
# Same code path as the standalone "zb mcp connect" command; a missing
# opencode binary or a helper failure warns but never fails the install.
# Opt out with ZB_SKIP_MCP_CONNECT=1.
if [ "${ZB_SKIP_MCP_CONNECT:-}" != "1" ]; then
  if ! "$CURRENT_BIN" mcp connect; then
    printf 'warning: zb mcp connect failed; OpenCode MCP registration skipped (rerun: zb mcp connect)\n' >&2
  fi
fi

# 7. Best-effort: clone the vulnerability-class wiki into the cache so
# hunt sessions can read class references right away. Same warn-not-fail
# posture as step 6: a network-less install still succeeds. Opt out
# with ZB_SKIP_WIKI_INIT=1.
if [ "${ZB_SKIP_WIKI_INIT:-}" != "1" ]; then
  if ! "$CURRENT_BIN" wiki init; then
    printf 'warning: zb wiki init failed; wiki clone skipped (rerun: zb wiki init)\n' >&2
  fi
fi
