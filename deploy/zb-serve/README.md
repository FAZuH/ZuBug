# zb-serve deployment

One container runs one command, `zb serve`, serving the web UI (`/`), the
web API (`/api/*`), MCP (`/mcp`), and git smart-HTTP routes (`/git/*`) on a
single listener. The defaults keep the historical single-volume layout under
`/data`, and every runtime path is environment-driven so a deployment can
relocate roots (in Compose `.env` or the service environment) without
editing the Dockerfile or `compose.yaml`.

The image entrypoint is equivalent to:

    zb serve --root "${ZUBUG_DATA:-/data}" \
      --bind "${ZUBUG_SERVE_BIND:-0.0.0.0}" \
      --port "${ZUBUG_SERVE_PORT:-7700}" \
      --token-file "${ZUBUG_SERVE_TOKEN_FILE:-${ZUBUG_DATA:-/data}/serve-token}"

## Runtime paths

| Path | Resolution (highest first) | Image / Compose default |
|---|---|---|
| Store root | `--root` > `ZUBUG_DATA` > marker > `XDG_DATA_HOME/zubug` > `HOME/.local/share/zubug` | `/data` (`--root "$ZUBUG_DATA"`) |
| Config dir (credentials, Discord secrets) | `ZUBUG_CONFIG_DIR` > `XDG_CONFIG_HOME/zubug` > `HOME/.config/zubug` | `/data/.config/zubug` (`HOME=/data`) |
| Cache root | `ZUBUG_CACHE` > `XDG_CACHE_HOME/zubug` > `HOME/.cache/zubug` | `/data/.cache/zubug` (`HOME=/data`) |
| Web auth database | `<web state dir>/auth.db`; web state dir is `ZUBUG_WEB_DATA_DIR` > store root | `/data/auth.db` |
| Web snapshot fallback | `ZUBUG_SNAPSHOT` > `ZUBUG_WEB_DATA_DIR/snapshot.db` > `<store>/web-snapshot.db` | `/data/web-snapshot.db` |
| MCP serve token file | `--token-file` > `ZUBUG_SERVE_TOKEN_FILE` > `server.token_file` | `/data/serve-token` (entrypoint passes `--token-file`) |
| Install bin dir (not used by this image) | `ZUBUG_BIN_DIR` > `XDG_BIN_HOME` > `HOME/.local/bin` | n/a |

`ZUBUG_SERVE_BIND` (default `0.0.0.0`) and `ZUBUG_SERVE_PORT` (default `7700`)
drive the container listener. The image sets `HOME=/data`, so relocating
`ZUBUG_DATA` alone does not move config/cache; set
`ZUBUG_CONFIG_DIR`/`XDG_CONFIG_HOME` and `ZUBUG_CACHE`/`XDG_CACHE_HOME` too (or
use the Compose variables below). Empty values fall back to the next source.
In the Rust resolver a whitespace-only value also counts as unset, while a
non-empty value is kept untrimmed (no surrounding-whitespace trim); the
TypeScript plugin helpers trim values before testing. The shell entrypoint and
healthcheck check only for zero-length values. `ZUBUG_DATA` should be an
absolute path (the entrypoint passes it to the resolver, which resolves
relative values against the working directory `/data`).

`compose.yaml` reads only compose-scoped `ZB_SERVE_*` host variables (from the
shell or `.env`) and writes the resolved runtime variables into the container.
Ambient host `XDG_*` and `ZUBUG_*` variables are never forwarded, so a default
`docker compose config` or `up` keeps config and cache under `/data`
regardless of the host shell:

| Host variable (shell / `.env`) | Container env | Default |
|---|---|---|
| `ZB_SERVE_IMAGE_TAG` | n/a (selects image tag) | `dev` (`zb-serve:dev`) |
| `ZB_SERVE_DATA` | `ZUBUG_DATA` | `/data` |
| `ZB_SERVE_CONFIG_DIR` | `ZUBUG_CONFIG_DIR` | empty (falls back to `XDG_CONFIG_HOME/zubug` > `HOME/.config/zubug`) |
| `ZB_SERVE_XDG_CONFIG_HOME` | `XDG_CONFIG_HOME` | empty (`HOME=/data` gives `/data/.config/zubug`) |
| `ZB_SERVE_CACHE` | `ZUBUG_CACHE` | empty (falls back to `XDG_CACHE_HOME/zubug` > `HOME/.cache/zubug`) |
| `ZB_SERVE_XDG_CACHE_HOME` | `XDG_CACHE_HOME` | empty (`HOME=/data` gives `/data/.cache/zubug`) |
| `ZB_SERVE_WEB_DATA_DIR` | `ZUBUG_WEB_DATA_DIR` | empty (store root `/data`) |
| `ZB_SERVE_SNAPSHOT` | `ZUBUG_SNAPSHOT` | empty (`/data/web-snapshot.db` via the store root default; `<web state dir>/snapshot.db` when `ZB_SERVE_WEB_DATA_DIR` is set) |
| `ZB_SERVE_TOKEN_FILE` | `ZUBUG_SERVE_TOKEN_FILE` | empty (`${ZUBUG_DATA}/serve-token` via the entrypoint) |
| `ZB_SERVE_PORT` | `ZUBUG_SERVE_PORT` | `7700` (published and container port) |
| `ZB_SERVE_CONTAINER_BIND` | `ZUBUG_SERVE_BIND` | `0.0.0.0` (container listener bind) |

`ZB_SERVE_IMAGE_TAG` (default `dev`) selects the Compose image tag
`zb-serve:${ZB_SERVE_IMAGE_TAG:-dev}` and is not passed into the container.
`ZB_SERVE_BIND` (default `127.0.0.1`) selects only the host publish address;
the published host port is `${ZB_SERVE_BIND:-127.0.0.1}:${ZB_SERVE_PORT:-7700}`.
The named volume `data` is mounted at `ZUBUG_DATA`
(`${ZB_SERVE_DATA:-/data}`). The healthcheck computes the token path and port
from `ZUBUG_SERVE_TOKEN_FILE`, `ZUBUG_DATA` and `ZUBUG_SERVE_PORT`, so overrides
work without editing the healthcheck. If `ZB_SERVE_DATA` is moved to a path
outside `/data`, pre-create that directory (or seed the volume there) owned by
the container user `10001:10001`; the image only creates and chowns `/data`.
`ZB_SERVE_CONTAINER_BIND` is not used by the healthcheck, which probes
`127.0.0.1`; keep the container bind on loopback/all interfaces as appropriate.
`deploy/zb-serve/test-compose-render.sh` asserts the default,
host-env-polluted, and relocated renders.

## Build and run

Build context is the repo root (the Dockerfile builds the frontend, then
the Rust binary with the frontend embedded):

    docker build -f deploy/zb-serve/Dockerfile -t zb-serve:${ZB_SERVE_IMAGE_TAG:-dev} .

Or through Compose (from this directory):

    docker compose up -d --build

`compose.yaml` publishes the port on `${ZB_SERVE_BIND:-127.0.0.1}`. Point
`ZB_SERVE_BIND` at the host bridge address your ingress/TLS terminator
proxies to; do not publish beyond that. zb itself does no TLS: plain HTTP
on a private network only, or behind a TLS terminator.

Optional hard gate: set `ZB_BIN_SHA256` (in the environment Compose reads,
or as a `--build-arg`) to the sha256 of the expected binary. When set, the
build fails unless the built `zb` hashes to exactly that value, binding
the shipped binary to the checked build. Bit-reproducibility across
builders is not assumed; the gate compares against the binary produced by
this build.

## Seed the volume (first start)

The paths below use the defaults (`ZUBUG_DATA=/data`, token at
`/data/serve-token`). If you set `ZB_SERVE_*` relocation variables in Compose,
create/seed the corresponding paths instead and make sure the token file
passed via `ZUBUG_SERVE_TOKEN_FILE` (or `${ZUBUG_DATA}/serve-token` by default)
exists.

Stop the previous writer first: only one process may own the store (SQLite
WAL needs local filesystem semantics). Then copy an initialised store and
a token file into the volume before first start:

1. Initialise a store somewhere (`zb init`, import your records), or copy
   an existing store root. The volume root must contain `store.db`.
2. Create the token file with 32 random bytes hex-encoded, mode 0600:

       openssl rand -hex 32 > serve-token && chmod 600 serve-token

3. Create the volume and copy both files in, owned by the container
   user (uid 10001), with a throwaway container:

       docker volume create zb-serve_data
       docker run --rm -v zb-serve_data:/data -v "$PWD/seed":/seed:ro \
         --user root --entrypoint sh zb-serve:${ZB_SERVE_IMAGE_TAG:-dev} -c \
         'cp /seed/store.db /data/store.db && cp /seed/serve-token /data/serve-token && chmod 600 /data/serve-token && chown -R 10001:10001 /data'

   For a relocated `ZUBUG_DATA`, mount the volume at that target (Compose
   does this automatically via `data:${ZB_SERVE_DATA:-/data}`) and adjust the
   destination path and ownership in the copy step; the directory must be
   writable by uid 10001.

4. `docker compose up -d`. Open the web UI, complete first-run setup (set
   the web password), and verify the MCP healthcheck turns healthy
   (`docker compose ps`). Later token rotation is done from the web
   Settings page; it rewrites the token file in place (`/data/serve-token`
   by default, or `ZUBUG_SERVE_TOKEN_FILE`).

The volume persists across container recreation: store.db, auth.db (web
password + sessions, in `ZUBUG_WEB_DATA_DIR` or the store root), the web
snapshot (if taken), and a rotated serve-token all survive.

## Upgrade

After replacing the binary, run `zb init` against the store once (for
example `docker compose exec zb-serve zb init`) before serving it: the
agent-presence table is a schema v2 migration and `zb init` is the only
command that applies migrations. A v1 store served by the new binary
reports the schema as behind and `/api/agents` cannot read the table.

## Rollback

Stop the container (`docker compose down`, keep the volume) and restart
the previous `zb serve` with the same root and token file (and any
relocated `ZUBUG_WEB_DATA_DIR`/`ZUBUG_SNAPSHOT`/config/cache env). The
previous binary reads the same store; note the newer binary may have
created `auth.db` and the web snapshot under the web state dir, which the
old binary ignores.

## Contract

- Listener defaults to port 7700 (`ZUBUG_SERVE_PORT`) and bind `0.0.0.0`
  (`ZUBUG_SERVE_BIND`); `/` web UI, `/mcp` MCP, `/api/*` web API, `/git/*`
  git routes.
- Named volume `data` mounted at `ZUBUG_DATA` (default `/data`; set
  `ZB_SERVE_DATA` in Compose) holds store.db, auth.db (default; relocatable
  via `ZUBUG_WEB_DATA_DIR` / `ZB_SERVE_WEB_DATA_DIR`) and serve-token (default;
  relocatable via `ZUBUG_SERVE_TOKEN_FILE` / `ZB_SERVE_TOKEN_FILE`).
- Healthcheck: authenticated MCP protocol probe (`initialize` with
  `zb_api.protocol=1`, requiring HTTP 200 and `Mcp-Session-Id`, then DELETE
  cleanup) using the resolved token file and port from env; protocol-only,
  with no version literal or tool-count assertion.
- Plain HTTP: keep the published port on loopback/bridge/tailnet or behind
  a TLS terminator; the bearer token is not encrypted in transit.