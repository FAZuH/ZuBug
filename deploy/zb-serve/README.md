# zb-serve deployment

One container runs one command, `zb serve`, serving the web UI (`/`), the
web API (`/api/*`), MCP (`/mcp`), and git smart-HTTP routes (`/git/*`) on a
single address, port 7700. The store, the web auth database, and the MCP
token file all live in the `data` volume mounted at `/data`.

    zb serve --root /data --bind 0.0.0.0 --port 7700 --token-file /data/serve-token

## Build and run

Build context is the repo root (the Dockerfile builds the frontend, then
the Rust binary with the frontend embedded):

    docker build -f deploy/zb-serve/Dockerfile -t zb-serve:0.3.0 .

Or through Compose (from this directory):

    docker compose up -d --build

`compose.yaml` publishes port 7700 on `${ZB_SERVE_BIND:-127.0.0.1}`. Point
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
         --user root --entrypoint sh zb-serve:0.3.0 -c \
         'cp /seed/store.db /data/store.db && cp /seed/serve-token /data/serve-token && chmod 600 /data/serve-token && chown -R 10001:10001 /data'

4. `docker compose up -d`. Open the web UI, complete first-run setup (set
   the web password), and verify the MCP healthcheck turns healthy
   (`docker compose ps`). Later token rotation is done from the web
   Settings page; it rewrites `/data/serve-token` in place.

The volume persists across container recreation: store.db, auth.db (web
password + sessions), and a rotated serve-token all survive.

## Upgrade

After replacing the binary, run `zb init` against the store once (for
example `docker compose exec zb-serve zb init`) before serving it: the
agent-presence table is a schema v2 migration and `zb init` is the only
command that applies migrations. A v1 store served by the new binary
reports the schema as behind and `/api/agents` cannot read the table.

## Rollback

Stop the container (`docker compose down`, keep the volume) and restart
the previous `zb serve` with the same root and token file. The previous
binary reads the same store; note the newer binary may have created
`auth.db` and the web snapshot inside the root, which the old binary
ignores.

## Contract

- Port 7700; `/` web UI, `/mcp` MCP, `/api/*` web API, `/git/*` git routes.
- Named volume `data` at `/data` (store.db, auth.db, serve-token).
- Healthcheck: authenticated MCP probe (`initialize`, then `tools/list`
  expecting 90 tools) using the token file in the volume.
- Plain HTTP: keep the published port on loopback/bridge/tailnet or behind
  a TLS terminator; the bearer token is not encrypted in transit.