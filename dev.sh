#!/usr/bin/env bash

# Development helper script
# Usage: ./dev.sh [command1] [command2] ...
#   commands: format | lint | test | docs | all | help
#   CI slices: ci | ci-version-guard | ci-cargo-test | ci-tear-model |
#              ci-web | ci-docker-smoke
#   plus any commands provided by modules (scripts/dev-*.sh, dev/*.sh, dev-*.sh)
#   Multiple commands can be specified and will execute left to right

set -e

# Resolve script directory so module discovery works from any CWD
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# Function to print colored output
inf() {
    echo -e "${BLUE}[INFO]${NC} $1"
}

scs() {
    echo -e "${GREEN}[SUCCESS]${NC} $1"
}

err() {
    echo -e "${RED}[ERROR]${NC} $1"
}

wrn() {
    echo -e "${YELLOW}[WARNING]${NC} $1"
}

require_tools() {
    local missing=()
    local tool
    for tool in "$@"; do
        if ! command -v "$tool" &>/dev/null; then
            missing+=("$tool")
        fi
    done
    if [ ${#missing[@]} -gt 0 ]; then
        err "Missing required tools: ${missing[*]}"
        return 1
    fi
}

# --- Module registry ---
# Modules define cmd_<name>() functions (hyphens in the command name map to
# underscores) and register a one-line help description via dev_desc.

declare -A CMD_DESCS
declare -a CMD_ORDER

dev_desc() {
    local cmd="$1"
    local desc="$2"
    if [[ -z "${CMD_DESCS[$cmd]+x}" ]]; then
        CMD_ORDER+=("$cmd")
    fi
    CMD_DESCS[$cmd]="$desc"
}

# --- Core commands ---

cmd_format() {
    inf "Formatting code..."
    cargo +nightly fmt --all
    scs "Formatting completed"
}
dev_desc format "Format code with \"cargo +nightly fmt --all\""

cmd_lint() {
    inf "Linting code..."
    cargo clippy --workspace --all-targets --all-features --no-deps --locked
    scs "Linting completed"
}
dev_desc lint "Run linter with \"cargo clippy --workspace --all-targets --all-features --no-deps --locked\""

cmd_test() {
    inf "Running tests..."
    CARGO_TARGET_DIR="$SCRIPT_DIR/target" cargo test --workspace --locked --manifest-path "$SCRIPT_DIR/Cargo.toml"
    scs "Tests completed"
}
dev_desc test "Run tests with \"CARGO_TARGET_DIR=target cargo test --workspace --locked --manifest-path Cargo.toml\""

cmd_docs() {
    inf "Compiling Mermaid diagrams..."

    # Check if mmdc (Mermaid CLI) is installed
    if ! command -v mmdc &> /dev/null; then
        wrn "Mermaid CLI not found. Installing..."
        npm install -g @mermaid-js/mermaid-cli
    fi

    # mermaid-cli 12 uses puppeteer, whose bundled chrome-headless-shell is
    # often missing or the wrong version; prefer an installed system browser.
    local browser candidate
    for candidate in chromium chromium-browser google-chrome google-chrome-stable; do
        if command -v "$candidate" &> /dev/null; then
            browser="$(command -v "$candidate")"
            break
        fi
    done
    if [ -n "$browser" ]; then
        export PUPPETEER_EXECUTABLE_PATH="$browser"
    fi

    # Create output directory
    mkdir -p docs/diagrams

    # Compile each .mmd file to PNG
    inf "Processing .mmd diagram files..."

    for file in docs/diagrams/*.mmd; do
        if [ -f "$file" ]; then
            filename=$(basename "$file" .mmd)
            inf "Compiling $filename.mmd..."
            mmdc -i "$file" -o "docs/diagrams/${filename}.png" -b transparent -s 1 --size 3840
        fi
    done

    scs "Mermaid diagrams compiled to docs/diagrams/"
}
dev_desc docs "Compile Mermaid diagrams to images"

cmd_all() {
    inf "Running all tasks..."
    cmd_format
    cmd_lint
    cmd_test
    scs "All tasks completed"
}
dev_desc all "Run format, lint, and test in sequence"

# --- CI slices ---
# Each slice mirrors the check steps of the matching job in
# .github/workflows/ci.yml. The workflow keeps runner setup (checkout,
# toolchains, caches, pinned installs) and calls the slice for the checks.

cmd_ci_version_guard() {
    inf "Running version guard (CI slice)..."
    inf "ci-version-guard requires: python3"
    require_tools python3
    (
        cd "$SCRIPT_DIR"
        python3 scripts/version.py --self-test
        python3 scripts/version.py check --base "${BASE:-}"
    )
    scs "Version guard completed"
}
dev_desc ci-version-guard "Run the version-guard CI slice (version.py self-test and check)"

cmd_ci_cargo_test() {
    inf "Running cargo test (CI slice)..."
    inf "ci-cargo-test requires: cargo, git"
    require_tools cargo git
    (
        cd "$SCRIPT_DIR"
        CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$SCRIPT_DIR/target}" \
            cargo test --workspace --locked --manifest-path Cargo.toml
        git diff --exit-code -- Cargo.lock crates/cli/tear-model/Cargo.lock
    )
    scs "Cargo tests completed"
}
dev_desc ci-cargo-test "Run the cargo-test CI slice (workspace tests and lock diff check)"

cmd_ci_tear_model() {
    inf "Running tear model (CI slice)..."
    inf "ci-tear-model requires: cargo, tear, git"
    export PATH="$HOME/.cargo/bin:$PATH"
    require_tools cargo tear git
    (
        cd "$SCRIPT_DIR"
        tear --version
        case "$(tear --version)" in
            *"0.3.1"*) ;;
            *) err "unexpected tear version (expected 0.3.1)"; exit 1 ;;
        esac
        CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$SCRIPT_DIR/target}" \
            cargo build --bin zb --locked --manifest-path Cargo.toml
        cargo metadata --locked --manifest-path crates/cli/tear-model/Cargo.toml --format-version 1 >/dev/null
        # The tear-model crate is a tear-host binary (serve_tests), not a cargo
        # test target: running it requires the real tear driver above.
        ZB_BINARY_PATH="${CARGO_TARGET_DIR:-$SCRIPT_DIR/target}/debug/zb" \
            tear test crates/cli/tear-model/Cargo.toml
        git diff --exit-code -- Cargo.lock crates/cli/tear-model/Cargo.lock
    )
    scs "Tear model tests completed"
}
dev_desc ci-tear-model "Run the tear-model CI slice (build zb, tear test and lock diff check)"

cmd_ci_web() {
    inf "Running web build+test (CI slice)..."
    inf "ci-web requires: python3, node, npm, bun"
    require_tools python3 node npm bun
    (
        cd "$SCRIPT_DIR"
        python3 scripts/board-lib.py check
        # The plugin's board tests run server.mjs as it ships, so its packages go
        # beside it. Nothing is installed under configs/: all of it ships.
        (
            cd deploy/zb-serve/board
            npm ci
            node --test
        )
        (
            cd deploy/zb-serve/egress-proxy
            node --test
        )
        (
            cd deploy/zb-serve/huntbrowser-relay
            npm ci
            node --test
        )
        # The ZuBug plugin has no dependencies: bun alone runs its suites.
        (
            cd configs/plugins/zubug
            bun test
        )
        (
            cd web
            npm ci
            npm run build
            bun test src
        )
    )
    scs "Web build and tests completed"
}
dev_desc ci-web "Run the web-build+test CI slice (board lib, server and plugin tests, web build)"

cmd_ci_docker_smoke() {
    inf "Running docker build+smoke (CI slice)..."
    inf "ci-docker-smoke requires: cargo, docker, git, curl, openssl, python3"
    require_tools cargo docker git curl openssl python3
    (
        cd "$SCRIPT_DIR"
        CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$SCRIPT_DIR/target}" \
            cargo build --bin zb --locked --manifest-path Cargo.toml
        deploy/zb-serve/test-compose-render.sh
        docker build -f deploy/zb-serve/Dockerfile -t zb-serve:ci .
        (
            set -euo pipefail
            ZB_BIN="${CARGO_TARGET_DIR:-$PWD/target}/debug/zb"
            SMOKE_DIR="${RUNNER_TEMP:-$PWD/target}/zb-smoke-$$"
            SEED_DIR="$SMOKE_DIR/seed"
            STORE_DIR="$SMOKE_DIR/store"
            CLIENT_HOME="$SMOKE_DIR/home"
            VOLUME_NAME="zb-smoke-vol-$$"
            CONTAINER_NAME="zb-smoke-$$"
            mkdir -p "$SEED_DIR" "$CLIENT_HOME"
            chmod 700 "$CLIENT_HOME"
            cleanup() {
                docker rm -f "$CONTAINER_NAME" >/dev/null 2>&1 || true
                docker volume rm "$VOLUME_NAME" >/dev/null 2>&1 || true
                rm -rf "$SMOKE_DIR"
            }
            trap cleanup EXIT
            # Seed a throwaway store with the host binary, then copy store.db
            # and fresh 0600 serve/admin tokens into a throwaway volume (deploy README).
            "$ZB_BIN" --root "$STORE_DIR" init >/dev/null
            "$ZB_BIN" --root "$STORE_DIR" doctor
            openssl rand -hex 32 > "$SEED_DIR/serve-token"
            openssl rand -hex 32 > "$SEED_DIR/admin-token"
            chmod 600 "$SEED_DIR/serve-token" "$SEED_DIR/admin-token"
            cp "$STORE_DIR/store.db" "$SEED_DIR/store.db"
            docker volume create "$VOLUME_NAME" >/dev/null
            docker run --rm -v "$VOLUME_NAME:/data" -v "$SEED_DIR:/seed:ro" \
                --user root --entrypoint sh zb-serve:ci -c \
                'cp /seed/store.db /data/store.db && cp /seed/serve-token /data/serve-token && cp /seed/admin-token /data/admin-token && chmod 600 /data/serve-token /data/admin-token && chown -R 10001:10001 /data'
            docker run -d --name "$CONTAINER_NAME" -v "$VOLUME_NAME:/data" -p 127.0.0.1::7700 zb-serve:ci >/dev/null
            PORT=""
            for _ in $(seq 1 50); do
                PORT="$(docker port "$CONTAINER_NAME" 7700/tcp 2>/dev/null | sed -n 's/127.0.0.1:\([0-9][0-9]*\)/\1/p' | head -1)"
                [ -n "$PORT" ] && break
                sleep 0.2
            done
            [ -n "$PORT" ] || { echo "could not resolve published port"; docker logs "$CONTAINER_NAME" || true; exit 1; }
            API_VERSION="$("$ZB_BIN" --version | sed -n 's/.*(api \([^,)]*\), protocol.*/\1/p')"
            [ -n "$API_VERSION" ] || { echo "could not parse api version from zb --version"; exit 1; }
            BASE="http://127.0.0.1:$PORT"
            CODE=""
            for _ in $(seq 1 60); do
                CODE="$(curl -s -o /dev/null -w '%{http_code}' "$BASE/" || true)"
                [ "$CODE" = "200" ] && break
                sleep 0.5
            done
            [ "$CODE" = "200" ] || { echo "GET / returned $CODE"; docker logs "$CONTAINER_NAME" || true; exit 1; }
            echo "GET / -> 200 on ephemeral loopback port $PORT"
            # Execute the healthcheck rendered from deploy/zb-serve/compose.yaml
            # against the running smoke container so a broken compose probe
            # cannot pass CI on a substring check alone.
            COMPOSE_JSON="$SMOKE_DIR/compose.json"
            env -i PATH="$PATH" HOME="${HOME:-/dev/null}" ZB_SERVE_IMAGE_TAG=ci \
                docker compose --env-file /dev/null -f deploy/zb-serve/compose.yaml config --format json > "$COMPOSE_JSON"
            HEALTHCHECK_SCRIPT="$(python3 - "$COMPOSE_JSON" <<'PYEOF'
import json
import sys

cfg = json.load(open(sys.argv[1]))
test = cfg["services"]["zb-serve"].get("healthcheck", {}).get("test") or []
if not isinstance(test, list) or not test:
    raise SystemExit("missing rendered compose healthcheck test")
if test[0] in ("CMD-SHELL", "CMD"):
    script = "\n".join(test[1:])
else:
    script = "\n".join(test)
if not script.strip():
    raise SystemExit("empty rendered compose healthcheck test")
sys.stdout.write(script.replace("$$", "$"))
PYEOF
            )"
            if ! docker exec "$CONTAINER_NAME" sh -c "$HEALTHCHECK_SCRIPT"; then
                echo "::error::rendered compose healthcheck failed"
                docker logs "$CONTAINER_NAME" || true
                exit 1
            fi
            echo "rendered compose healthcheck passed"
            # The video check of a finding runs both on the server.
            docker exec "$CONTAINER_NAME" sh -c 'ffmpeg -version >/dev/null && ffprobe -version >/dev/null'
            # Save the smoke credential under an isolated HOME; the proxy
            # reads it from there. The probe goes through the zb proxy, never
            # a raw initialize: the proxy supplies its own zb_api client
            # capabilities on initialize (the batch below also carries them,
            # which pre-versioning servers ignore). No direct /mcp curl.
            HOME="$CLIENT_HOME" XDG_CONFIG_HOME="$CLIENT_HOME/.config" \
                "$ZB_BIN" auth login --url "$BASE" --token-file "$SEED_DIR/serve-token"
            PROBE_OUT="$SMOKE_DIR/probe.jsonl"
            {
                printf '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{"zb_api":{"protocol":1,"api":"%s","min_protocol":1,"max_protocol":1}},"clientInfo":{"name":"zb-ci-smoke","version":"0"}}}\n' "$API_VERSION"
                printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/initialized"}'
                printf '%s\n' '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
                printf '%s\n' '{"jsonrpc":"2.0","id":3,"method":"ping","params":{}}'
            } | HOME="$CLIENT_HOME" XDG_CONFIG_HOME="$CLIENT_HOME/.config" \
                "$ZB_BIN" mcp proxy --url "$BASE/mcp" > "$PROBE_OUT"
            python3 .github/scripts/assert-mcp-probe.py "$PROBE_OUT"
            echo "smoke passed"
        )
        docker build -t zb-board:ci deploy/zb-serve/board
        docker build -t zb-proxy:ci deploy/zb-serve/proxy
        docker build -t zb-huntbrowser:ci deploy/zb-serve/huntbrowser
        docker build -t zb-huntbrowser-relay:ci deploy/zb-serve/huntbrowser-relay
        docker build -t zb-egress-proxy:ci deploy/zb-serve/egress-proxy
        docker build -t zb-login-browser:ci deploy/zb-serve/login-browser
        ZB_SERVE_IMAGE_TAG=ci deploy/zb-serve/test-compose-up.sh
    )
    scs "Docker build and smoke tests completed"
}
dev_desc ci-docker-smoke "Run the docker build+smoke CI slice (images, smoke and compose up test)"

cmd_ci() {
    inf "Running all CI slices in order..."
    inf "Required tools: cargo/rust, python3, node, npm, bun, docker, tear, git, curl, openssl"
    require_tools cargo python3 node npm bun docker tear git curl openssl
    cmd_ci_version_guard
    cmd_ci_cargo_test
    cmd_ci_tear_model
    cmd_ci_web
    cmd_ci_docker_smoke
    scs "All CI slices completed"
}
dev_desc ci "Run all CI slices matching .github/workflows/ci.yml"

# --- Module discovery ---
# Source order is precedence: last-loaded wins. The synced baseline
# (scripts/dev-*.sh) loads first, so project-local modules (dev/*.sh,
# dev-*.sh) can override it.

discover_modules() {
    local pat f
    for pat in "scripts/dev-*.sh" "dev/*.sh" "dev-*.sh"; do
        shopt -s nullglob
        for f in ${SCRIPT_DIR}/${pat}; do
            [ -f "$f" ] || continue
            inf "Loading module: $(basename "$f")"
            # A module that fails to load must not take dev.sh down with it:
            # the remaining modules and every built-in command still work, and
            # the missing name is the only thing the agent has to act on.
            # A module that calls `exit` at load time still ends the script -
            # that is the shell, not this guard, so a module must not exit
            # outside its own command function.
            if ! source "$f"; then
                wrn "module failed to load, skipping: $f"
            fi
        done
        shopt -u nullglob
    done
}

discover_modules

# --- Help function ---

show_help() {
    cat << EOF
Development Helper Script

Usage: ./dev.sh [command1] [command2] ...

Commands:
EOF
    local cmd
    for cmd in "${CMD_ORDER[@]}"; do
        printf '  %-16s - %s\n' "$cmd" "${CMD_DESCS[$cmd]}"
    done
    cat << EOF

Multiple commands can be specified and will execute sequentially from left to right.

Examples:
  ./dev.sh format                  # Format code
  ./dev.sh lint                    # Run linter
  ./dev.sh test                    # Run tests
  ./dev.sh docs                    # Compile Mermaid diagrams
  ./dev.sh format lint             # Format then lint
  ./dev.sh all                     # Run format, lint, and test
  ./dev.sh ci                      # Run all CI slices locally
  ./dev.sh ci-version-guard        # Run one CI slice

EOF
}

# Execute a single command
execute_command() {
    local command="$1"
    local fn="cmd_${command//-/_}"

    case "$command" in
        help)
            show_help
            ;;
        all)
            cmd_all
            ;;
        *)
            if declare -F "$fn" &>/dev/null; then
                "$fn"
            else
                err "Unknown command: $command"
                show_help
                exit 1
            fi
            ;;
    esac
}

# Main execution
if [ $# -eq 0 ]; then
    show_help
    exit 0
fi

# Execute each command sequentially
for command in "$@"; do
    execute_command "$command"
done
