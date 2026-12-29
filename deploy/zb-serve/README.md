# zb-serve deployment

`compose.yaml` runs six containers by default:

- `zb-serve` runs `zb serve`.
- `board` runs the Agent Board (`board/`, `@vercel/board`) at `/board/`.
- `huntbrowser` runs Playwright MCP with Chromium (`huntbrowser/`).
- `huntbrowser-relay` (`huntbrowser-relay/`) gives each OpenCode session its
  own Playwright MCP session and browser context at `/huntbrowser/`.
- `egress-proxy` runs the filtering forward proxy (`egress-proxy/`) that is
  `huntbrowser`'s and `login-browser`'s only way out.
- `proxy` (`proxy/`, Caddy with its `Caddyfile` inside) holds the only published
  port.

Two optional services are off unless their profile is enabled: `optmem`
(`docker compose --profile optmem up -d`) serves per-program agent memory at
`/memory/` through the same proxy, see
[OptMem memory service](#optmem-memory-service); `login-browser`
(`docker compose --profile login-browser up -d`) is the operator's headed
Chromium for `fetch_snapshot` with `login: true` and the remote view at
`/login-browser/`, see [The login browser](#the-login-browser).

The `zb-serve` image alone still works without the others. It then has no
board, no clean browser, and nothing serves `/memory/` unless the proxy is
running; with the proxy but no optmem, the proxy answers `/memory/` with `502`.
With the proxy but no `huntbrowser-relay`, `/huntbrowser/` answers `502`. With
the relay up but no `huntbrowser`, `/huntbrowser/` answers `404` (the relay
serves only `/mcp` and `/healthz`) and MCP calls fail with `fetch failed`; with
the proxy but no `login-browser`, `/login-browser/` answers `502`.

The `zb-serve` container runs one command, `zb serve`, serving the web UI (`/`), the
web API (`/api/*`), MCP (`/mcp`), admin MCP (`/admin/mcp`), record files (`/files/*`), plugin routes
(`/plugin/*`) and git smart-HTTP routes (`/git/*`) on a single listener. The
image has `ffmpeg` for the video check. The defaults keep the historical single-volume layout under
`/data`, and every runtime path is environment-driven so a deployment can
relocate roots (in Compose `.env` or the service environment) without
editing the Dockerfile or `compose.yaml`.

The image entrypoint is equivalent to:

    zb serve --root "${ZUBUG_DATA:-/data}" \
      --bind "${ZUBUG_SERVE_BIND:-0.0.0.0}" \
      --port "${ZUBUG_SERVE_PORT:-7700}" \
      --token-file "${ZUBUG_SERVE_TOKEN_FILE:-${ZUBUG_DATA:-/data}/serve-token}" \
      --admin-token-file "${ZUBUG_ADMIN_TOKEN_FILE:-${ZUBUG_DATA:-/data}/admin-token}"

## Runtime paths

| Path | Resolution (highest first) | Image / Compose default |
|---|---|---|
| Store root | `--root` > `ZUBUG_DATA` > marker > `XDG_DATA_HOME/zubug` > `HOME/.local/share/zubug` | `/data` (`--root "$ZUBUG_DATA"`) |
| Config dir (credentials, Discord secrets) | `ZUBUG_CONFIG_DIR` > `XDG_CONFIG_HOME/zubug` > `HOME/.config/zubug` | `/data/.config/zubug` (`HOME=/data`) |
| Cache root | `ZUBUG_CACHE` > `XDG_CACHE_HOME/zubug` > `HOME/.cache/zubug` | `/data/.cache/zubug` (`HOME=/data`) |
| Web auth database | `<web state dir>/auth.db` (accounts, sessions, assignments); web state dir is `ZUBUG_WEB_DATA_DIR` > store root | `/data/auth.db` |
| Web snapshot fallback | `ZUBUG_SNAPSHOT` > `ZUBUG_WEB_DATA_DIR/snapshot.db` > `<store>/web-snapshot.db` | `/data/web-snapshot.db` |
| MCP serve token file | `--token-file` > `ZUBUG_SERVE_TOKEN_FILE` > `server.token_file` | `/data/serve-token` (entrypoint passes `--token-file`) |
| Admin MCP token file | `--admin-token-file` > `ZUBUG_ADMIN_TOKEN_FILE` > `server.admin_token_file` | `/data/admin-token` (entrypoint passes `--admin-token-file`) |
| Server Discord webhook file | `server.webhook_file` > `ZUBUG_SERVE_WEBHOOK_FILE` > `DISCORD_NOTIFY_SECRETS_FILE` > `<config dir>/secrets/discord/notify.key` when present | none when absent (`/data/.config/zubug/secrets/discord/notify.key` when present) |
| Install bin dir (not used by this image) | `ZUBUG_BIN_DIR` > `XDG_BIN_HOME` > `HOME/.local/bin` | n/a |

`ZUBUG_SERVE_BIND` (default `0.0.0.0`) and `ZUBUG_SERVE_PORT` (default `7700`)
drive the container listener. The image sets `HOME=/data`, so relocating
`ZUBUG_DATA` alone does not move config/cache; set
`ZUBUG_CONFIG_DIR`/`XDG_CONFIG_HOME` and `ZUBUG_CACHE`/`XDG_CACHE_HOME` too (or
use the Compose variables below). Empty values fall back to the next source.
In the Rust resolver a whitespace-only value also counts as unset. For the
`zb_core::dirs` roots above and the serve and admin token files, a non-empty value is kept
untrimmed (no surrounding-whitespace trim); the TypeScript plugin helpers trim
values before testing. The server Discord webhook sources are trimmed before
use: `server.webhook_file` and `ZUBUG_SERVE_WEBHOOK_FILE` expand a leading `~`,
while `DISCORD_NOTIFY_SECRETS_FILE` does not (matching the `discord-notify`
plugin). The shell entrypoint and healthcheck check only for zero-length
values. `ZUBUG_DATA` should be an absolute path (the entrypoint passes it to
the resolver, which resolves relative values against the working directory
`/data`).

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
| `ZB_SERVE_SECURE_COOKIE` | `ZUBUG_WEB_SECURE_COOKIE` | empty; `1` marks the web login cookie `Secure` |
| `ZB_SERVE_TOKEN_FILE` | `ZUBUG_SERVE_TOKEN_FILE` | empty (`${ZUBUG_DATA}/serve-token` via the entrypoint) |
| `ZB_SERVE_ADMIN_TOKEN_FILE` | `ZUBUG_ADMIN_TOKEN_FILE` | empty (`${ZUBUG_DATA}/admin-token` via the entrypoint) |
| `ZB_SERVE_PORT` | `ZUBUG_SERVE_PORT` | `7700` (published port, and the port `proxy` and `zb-serve` listen on) |
| `ZB_SERVE_CONTAINER_BIND` | `ZUBUG_SERVE_BIND` | `0.0.0.0` (container listener bind) |
| `ZB_SERVE_OPTMEM_VERSION` | n/a (optmem build arg) | `v0.1.1` |
| `ZB_SERVE_OPTMEM_SHA256` | n/a (optmem build arg) | `212f309aab2afab58efc4a4f6cbf10c64d35765bd344dbcb355835dab3e8c722` (v0.1.1 binary) |
| `ZB_SERVE_OPTMEM_ALLOWED_HOST` | `OPTMEM_ALLOWED_HOST` (optmem) | empty (add the public Host behind the proxy) |
| `ZB_SERVE_OPTMEM_UPSTREAM` | `ZB_OPTMEM_UPSTREAM` (proxy) | `optmem:8787` |
| `ZB_SERVE_HUNTBROWSER_ALLOWED_HOST` | `HUNTBROWSER_ALLOWED_HOST` (huntbrowser) | empty (optional extra allowed Host; the relay connects as `huntbrowser:8931`) |
| `ZB_SERVE_HUNTBROWSER_RELAY_IDLE_MS` | `HUNTBROWSER_RELAY_IDLE_MS` (huntbrowser-relay) | `900000` (15 minutes) |
| `ZB_SERVE_HUNTBROWSER_RELAY_MAX_CONTEXTS` | `HUNTBROWSER_RELAY_MAX_CONTEXTS` (huntbrowser-relay) | `8` |
| `ZB_SERVE_HUNTBROWSER_RELAY_CALL_TIMEOUT_MS` | `HUNTBROWSER_RELAY_CALL_TIMEOUT_MS` (huntbrowser-relay) | `180000` (3 minutes) |
| `ZB_SERVE_LOGIN_BROWSER_CDP_URL` | `ZB_LOGIN_BROWSER_CDP_URL` (zb-serve) | `http://login-browser:9223` |
| `ZB_SERVE_LOGIN_BROWSER_HOSTS` | `ZB_LOGIN_BROWSER_HOSTS` (zb-serve) | empty (comma-separated allowlist; empty refuses every login capture) |

Discord notifications use `server.origin` as the public link origin and a
`0600` webhook file (`server.webhook_file`, `ZUBUG_SERVE_WEBHOOK_FILE`,
`DISCORD_NOTIFY_SECRETS_FILE`, or the default
`<config dir>/secrets/discord/notify.key` when present); Compose does not
forward a host variable for the webhook file. Delivery is best effort, with at
most four sends in flight and drops logged without the URL. Unset means no
message.

`ZB_SERVE_IMAGE_TAG` (default `dev`) selects the Compose image tags
`zb-serve:<tag>`, `zb-board:<tag>`, `zb-proxy:<tag>`, `zb-huntbrowser:<tag>`,
`zb-huntbrowser-relay:<tag>`, `zb-egress-proxy:<tag>` and
`zb-login-browser:<tag>` and is not passed into the containers.
`ZB_SERVE_BIND` (default `127.0.0.1`) selects only the host publish address;
the published host port is `${ZB_SERVE_BIND:-127.0.0.1}:${ZB_SERVE_PORT:-7700}`.
The named volume `data` is mounted at `ZUBUG_DATA`
(`${ZB_SERVE_DATA:-/data}`). The healthcheck computes the token path and port
from `ZUBUG_SERVE_TOKEN_FILE`, `ZUBUG_DATA` and `ZUBUG_SERVE_PORT`, so overrides
work without editing the healthcheck; the admin token path is passed the same way. If `ZB_SERVE_DATA` is moved to a path
outside `/data`, pre-create that directory (or seed the volume there) owned by
the container user `10001:10001`; the image only creates and chowns `/data`.
`ZB_SERVE_CONTAINER_BIND` has to stay `0.0.0.0`: on loopback the proxy cannot
reach `zb-serve`.
`deploy/zb-serve/test-compose-render.sh` asserts the default,
host-env-polluted, and relocated renders.
`deploy/zb-serve/test-compose-up.sh` starts the containers under its own
project name, port and volumes, checks the board and the clean browser, and
removes them again. It needs Docker, `curl`, `openssl` and `python3`.

## Build and run

Build context is the repo root (the Dockerfile builds the frontend, then
the Rust binary with the frontend embedded):

    docker build -f deploy/zb-serve/Dockerfile -t zb-serve:${ZB_SERVE_IMAGE_TAG:-dev} .

Or through Compose (from this directory):

    docker compose up -d --build

`compose.yaml` publishes the port on `${ZB_SERVE_BIND:-127.0.0.1}`. Point
`ZB_SERVE_BIND` at the host bridge address your ingress/TLS terminator
proxies to; do not publish beyond that. Nothing here does TLS: plain HTTP
on a private network only, or behind a TLS terminator. A TLS proxy in front
must pass the original `Host` header on. Otherwise posts from the web app and
the board's page get `403`.
Behind a TLS terminator, set `ZB_SERVE_SECURE_COOKIE=1` and send HSTS from the
terminator.

Optional hard gate: set `ZB_BIN_SHA256` (in the environment Compose reads,
or as a `--build-arg`) to the sha256 of the expected binary. When set, the
build fails unless the built `zb` hashes to exactly that value, binding
the shipped binary to the checked build. Bit-reproducibility across
builders is not assumed; the gate compares against the binary produced by
this build.

## Your own compose file

A release publishes seven images. Always run all seven at the same version:

- `ghcr.io/fazuh/zubug-serve`
- `ghcr.io/fazuh/zubug-board`
- `ghcr.io/fazuh/zubug-proxy`
- `ghcr.io/fazuh/zubug-huntbrowser`
- `ghcr.io/fazuh/zubug-huntbrowser-relay`
- `ghcr.io/fazuh/zubug-egress-proxy`
- `ghcr.io/fazuh/zubug-login-browser`

| Container | Settings | Volumes | Network and port |
|---|---|---|---|
| `zb-serve` | as described above | `data` at `/data` | no published port; listens on `0.0.0.0` |
| `board` | none | `board-data` at `/data`, `board-socket` at `/run/board` | `network_mode: none` |
| `huntbrowser` | `HUNTBROWSER_ALLOWED_HOST` (optional extra allowed Host) | none | `huntbrowser-relay` and `huntbrowser-egress` only; no published port |
| `huntbrowser-relay` | `HUNTBROWSER_URL`, `HUNTBROWSER_RELAY_PORT`, `HUNTBROWSER_RELAY_IDLE_MS`, `HUNTBROWSER_RELAY_MAX_CONTEXTS`, `HUNTBROWSER_RELAY_CALL_TIMEOUT_MS` | none | `huntbrowser-proxy` and `huntbrowser-relay` only; no published port |
| `egress-proxy` | none | none | `huntbrowser-egress`, `login-egress` and `egress`; no published port |
| `login-browser` | `ZB_LOGIN_BROWSER_HOSTS` on `zb-serve` (the allowlist) | `login-profile` at `/config` | `login-cdp`, `login-view` and `login-egress` only; no published port |
| `proxy` | `PROXY_PORT` (default `7700`), `ZB_UPSTREAM` (default `zb-serve:7700`) | `board-socket` at `/run/board` | the only published port; on a network with `zb-serve`, `huntbrowser-relay` and `login-browser` |

A backup has to include the new volume `board-data`, `login-profile` when the
optional login browser is enabled, and `optmem-data` when the optional OptMem
service is enabled, see below. `huntbrowser`, `huntbrowser-relay` and
`egress-proxy` keep no data.

Add these services to a file that has `zb-serve`, remove the `ports` of
`zb-serve`, and set `ZUBUG_VERSION` to the release. `ZUBUG_HOST` is optional:
it adds an extra allowed `Host` for `huntbrowser`; the relay connects as
`huntbrowser:8931`, which is always allowed. The snippet covers the default
services; when you enable the
login browser, also add `login-browser` with the `login-cdp`, `login-view` and
`login-egress` networks and the `login-profile` volume (see
[The login browser](#the-login-browser)):

```yaml
services:
  board:
    image: ghcr.io/fazuh/zubug-board:${ZUBUG_VERSION:?set the release version}
    restart: unless-stopped
    network_mode: none
    read_only: true
    tmpfs:
      - /tmp
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    volumes:
      - board-data:/data
      - board-socket:/run/board
    healthcheck:
      test:
        - CMD
        - node
        - -e
        - |
          require("http")
            .get({ socketPath: "/run/board/board.sock", path: "/healthz" }, (r) => process.exit(r.statusCode === 200 ? 0 : 1))
            .on("error", () => process.exit(1))

  huntbrowser:
    image: ghcr.io/fazuh/zubug-huntbrowser:${ZUBUG_VERSION:?set the release version}
    restart: unless-stopped
    read_only: true
    tmpfs:
      - /tmp
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    environment:
      HUNTBROWSER_ALLOWED_HOST: ${ZUBUG_HOST:-}
    networks:
      - huntbrowser-relay
      - huntbrowser-egress
    mem_limit: 3g
    pids_limit: 512
    shm_size: 512m
    healthcheck:
      test:
        - CMD
        - node
        - -e
        - |
          require("net")
            .connect(8931, "127.0.0.1")
            .on("connect", () => process.exit(0))
            .on("error", () => process.exit(1))

  huntbrowser-relay:
    image: ghcr.io/fazuh/zubug-huntbrowser-relay:${ZUBUG_VERSION:?set the release version}
    restart: unless-stopped
    read_only: true
    tmpfs:
      - /tmp
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    environment:
      HUNTBROWSER_URL: http://huntbrowser:8931/mcp
      HUNTBROWSER_RELAY_PORT: "8932"
      HUNTBROWSER_RELAY_IDLE_MS: "900000"
      HUNTBROWSER_RELAY_MAX_CONTEXTS: "8"
      HUNTBROWSER_RELAY_CALL_TIMEOUT_MS: "180000"
    networks:
      - huntbrowser-proxy
      - huntbrowser-relay
    mem_limit: 128m
    pids_limit: 128
    healthcheck:
      test: ["CMD-SHELL", "wget -q -O /dev/null http://127.0.0.1:8932/healthz"]

  egress-proxy:
    image: ghcr.io/fazuh/zubug-egress-proxy:${ZUBUG_VERSION:?set the release version}
    restart: unless-stopped
    read_only: true
    tmpfs:
      - /tmp
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    networks:
      - huntbrowser-egress
      - egress
    mem_limit: 128m
    pids_limit: 128
    healthcheck:
      test:
        - CMD
        - node
        - -e
        - |
          require("http")
            .get("http://127.0.0.1:3128/healthz", (r) => process.exit(r.statusCode === 200 ? 0 : 1))
            .on("error", () => process.exit(1))

  proxy:
    image: ghcr.io/fazuh/zubug-proxy:${ZUBUG_VERSION:?set the release version}
    restart: unless-stopped
    read_only: true
    tmpfs:
      - /config:uid=10001,gid=10001
      - /data:uid=10001,gid=10001
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    networks:
      - default
      - huntbrowser-proxy
    ports:
      - "127.0.0.1:7700:7700"
    volumes:
      - board-socket:/run/board:ro
    depends_on:
      - zb-serve
    healthcheck:
      test: ["CMD-SHELL", "wget -q -O /dev/null http://127.0.0.1:$${PROXY_PORT}/api/health"]

networks:
  huntbrowser-proxy:
    internal: true
    driver_opts:
      com.docker.network.bridge.gateway_mode_ipv4: isolated
      com.docker.network.bridge.gateway_mode_ipv6: isolated
  huntbrowser-relay:
    internal: true
    driver_opts:
      com.docker.network.bridge.gateway_mode_ipv4: isolated
      com.docker.network.bridge.gateway_mode_ipv6: isolated
  huntbrowser-egress:
    internal: true
    driver_opts:
      com.docker.network.bridge.gateway_mode_ipv4: isolated
      com.docker.network.bridge.gateway_mode_ipv6: isolated
  egress:

volumes:
  board-data:
  board-socket:
```

The internal networks need Docker Engine 28.0 or newer (`gateway_mode_*:
isolated`). The browser's only egress is `egress-proxy` over
`huntbrowser-egress`: it reaches the internet only through that filtering
proxy, and has no direct route to the internet, private networks, the host,
`zb-serve`, `board` or `proxy`. Only `huntbrowser-relay` reaches `huntbrowser`
over `huntbrowser-relay`; the relay reaches `proxy` (Caddy) on
`huntbrowser-proxy` and has no direct route to `zb-serve`, `board`, the host or
the internet.

To enable optional agent memory, also copy the `optmem` service and
`optmem-data` volume from `compose.yaml`, build `zb-optmem` locally from
`deploy/zb-serve/optmem`, and set `ZB_SERVE_IMAGE_TAG` and `ZB_SERVE_OPTMEM_*` as
described in [OptMem memory service](#optmem-memory-service).

## Seed the volume (first start)

The paths below use the defaults (`ZUBUG_DATA=/data`, serve token at
`/data/serve-token`, admin token at `/data/admin-token`). If you set
`ZB_SERVE_*` relocation variables in Compose, create/seed the corresponding
paths instead and make sure the token files passed via
`ZUBUG_SERVE_TOKEN_FILE` / `ZUBUG_ADMIN_TOKEN_FILE` (or
`${ZUBUG_DATA}/serve-token` and `${ZUBUG_DATA}/admin-token` by default) exist.

Stop the previous writer first: only one process may own the store (SQLite
WAL needs local filesystem semantics). Then copy an initialised store and
both token files into the volume before first start:

1. Initialise a store somewhere (`zb init`, import your records), or copy
   an existing store root. The volume root must contain `store.db`.
2. Create both token files with 32 random bytes hex-encoded, mode 0600:

       openssl rand -hex 32 > serve-token && chmod 600 serve-token
       openssl rand -hex 32 > admin-token && chmod 600 admin-token

3. Create the volume and copy the store and both token files in, owned by
   the container user (uid 10001), with a throwaway container:

       docker volume create zb-serve_data
       docker run --rm -v zb-serve_data:/data -v "$PWD/seed":/seed:ro \
         --user root --entrypoint sh zb-serve:${ZB_SERVE_IMAGE_TAG:-dev} -c \
         'cp /seed/store.db /data/store.db && cp /seed/serve-token /data/serve-token && cp /seed/admin-token /data/admin-token && chmod 600 /data/serve-token /data/admin-token && chown -R 10001:10001 /data'

   For a relocated `ZUBUG_DATA`, mount the volume at that target (Compose
   does this automatically via `data:${ZB_SERVE_DATA:-/data}`) and adjust the
   destination path and ownership in the copy step; the directory must be
   writable by uid 10001.

4. `docker compose up -d`. Open the web UI, complete first-run setup (set
   the `admin` password), and verify the MCP healthcheck turns healthy
   (`docker compose ps`). Later token rotation is done from the web
   Settings page; it rewrites the token file in place (`/data/serve-token`
   by default, or `ZUBUG_SERVE_TOKEN_FILE`). Reviewer accounts and finding
   assignments are managed in the web UI: **Settings → Accounts** and the
   **Reviewers** box on a finding's page (see
   [Web accounts and reviewers in docs/zb.md](../../docs/zb.md#web-accounts-and-reviewers)).
   The same actions are these HTTP routes: `POST /api/accounts` creates a reviewer, `POST
   /api/accounts/<name>` disables or enables one, `POST
   /api/accounts/<name>/password` resets a reviewer and ends their sessions,
   `POST /api/auth/password` changes the caller's own password (new session
   cookie, other sessions end), and `/api/findings/<p>/<h>/<s>/assignments`
   lists, assigns and takes back assignments. An unassigned finding answers
   `404` to a reviewer, and a reviewer can save only `FORM.md` and `NOTES.md`
   of an assigned finding; see `docs/zb.md`. A lost admin password is reset
   on the server with `zb account reset-password admin` (the new password is
   read from a prompt or stdin, never argv).

The volume persists across container recreation: store.db, auth.db (accounts,
password hashes, sessions and assignments, in `ZUBUG_WEB_DATA_DIR` or the store
root), the web snapshot (if taken), a rotated serve-token and the admin token
all survive.

## Web accounts

Open the web UI after first start and sign in. On the first visit the page
sets the admin password (at least 8 characters) with **Set password**; after
that the login form takes **Name** and **Password**, and an empty **Name**
signs in as `admin`, the only admin account. The admin creates reviewers,
disables or enables them and sets their passwords in **Settings → Accounts**. On a finding's page, the **Reviewers**
box assigns an enabled reviewer and takes the finding back with **Take back**.
Each account changes its own password under **Settings → Your password**. A
reviewer's browser has only **My findings** and **Settings**, shows only
assigned findings, and allows editing only `FORM.md` and `NOTES.md`.

The full walk-through, with each screen's labels, is
[Web accounts and reviewers in docs/zb.md](../../docs/zb.md#web-accounts-and-reviewers).

## Add a platform or program

On the hunting machine, `zb platform add` and `zb program add` are always
refused. Register the admin toolset and use the `add_platform` and
`add_program` tools from a session:

```bash
zb mcp connect --http 'http://HOST:PORT/mcp?toolsets=default,stages,wiki,ops,admin'
```

Run `zb mcp connect --http http://HOST:PORT` afterwards to drop the admin tools.
See "Server workspaces" in [docs/zb.md](../../docs/zb.md).

## Record files

A hunting machine that uses this server moves record files with
`zb file pull` and `zb file push`. Upgrade the server before the hunting
machines.

To move the files of an old local store, for each record:

```bash
zb file push --finding <ref> --from <store>/findings/<platform>/<handle>/<slug>
```

`--hunt` and `--program` take their folders the same way. New files go up, a file
that differs on the server is listed for you to settle, and nothing is deleted.
To settle one, `zb file pull --finding <ref> <path>`, merge the old store's file
into the working copy, and `zb file push --finding <ref> <path>`.
See "Record files" in [docs/zb.md](../../docs/zb.md).

## History of the documents

By default git keeps only `FORM.md`, `NOTES.md` and `POC.mp4` of each finding,
when it is created and on `commit_finding`. To have the server keep every document in git, back up the
`data` volume, then:

    docker compose exec zb-serve zb config set history.track=documents
    docker compose exec zb-serve zb init

From then on the server commits after each upload and each write. Evidence and
videos go into plain git, so the volume grows with every take, and deleting a
file does not erase it. The token, the databases and the config and cache
folders under `/data` stay out of every history. Records are not in git: back
up `store.db` too. See "History of the documents" in
[docs/zb.md](../../docs/zb.md).

## OptMem memory service

Optional per-program memory for agents (#382) can run beside `zb serve` from
this `compose.yaml`. It is off unless started with the `optmem` profile, and
the default compose render has no `optmem` service. It builds an optmem image
from the published `optmem-mcp-linux-x64` `v0.1.1` release binary, checked
against the pinned SHA-256 in `deploy/zb-serve/optmem/Dockerfile` (override
with `ZB_SERVE_OPTMEM_VERSION` and `ZB_SERVE_OPTMEM_SHA256` together), into
`zb-optmem:<tag>`; nothing is published to the host. `proxy` exposes it at
`/memory/` with TLS at the ingress and strips that prefix before the upstream,
so optmem sees its `/view/...`, `/note/...`, `/recall/...`, `/due/...` and
`/summary/...` routes. Set
`ZB_SERVE_OPTMEM_ALLOWED_HOST` to the public `Host` value clients and the proxy
send (for example `zubug.example.test`) or optmem answers `403`.

Its data is in the named volume `optmem-data` at `/data`:

- `optmem-mcp-token` (mode `0600`) has three lines, `<role> <token>`, roles
  `agent`, `summarizer` and `admin` (each token at least 16 printable ASCII
  bytes; generated with `openssl rand -hex 32`). The hunting machines use the
  `agent` token for notes, recall and views and the `summarizer` token for the
  memory subagent's `/due` and `/summary`; the `admin` token is for note edits
  via optmem's own `/edit` route or the `memo` CLI. The plugin never takes the
  admin token.
- `memory/optmem.db` (and its `-wal`/`-shm` while running): one optmem store
  per program, named `<platform>/<handle>`. The container runs
  `optmem-mcp --init`, so a fresh empty volume starts with an empty database.

Setup, with the defaults from this directory (build the image and seed the
volume before the first start; the seed runs as the image's `optmem` user,
which owns `/data`; keep the temporary token file secret and remove it
afterwards):

    (umask 077; printf 'agent %s\nsummarizer %s\nadmin %s\n' \
      "$(openssl rand -hex 32)" "$(openssl rand -hex 32)" "$(openssl rand -hex 32)" > optmem-mcp-token)
    docker compose --profile optmem build optmem
    docker compose --profile optmem run --rm --no-deps -T --entrypoint sh optmem -c \
      'set -e; rm -f /data/optmem-mcp-token; umask 077; cat > /data/optmem-mcp-token' \
      < optmem-mcp-token
    rm -f optmem-mcp-token

Put `ZB_SERVE_OPTMEM_ALLOWED_HOST=<public-host>` in `.env` (or the environment),
then:

    docker compose --profile optmem up -d --build

Check it through the proxy:

    curl -fsS https://<public-host>/memory/healthz

On a hunting machine, configure the plugin with `ZUBUG_MEMORY_URL` (the
`https://<public-host>/memory` base, without a route suffix),
`ZUBUG_MEMORY_TOKEN` (the `agent` token) and optionally
`ZUBUG_MEMORY_SUMMARIZER_TOKEN` (the `summarizer` token). The plugin settings
are in [configs/plugins/zubug/README.md](../../configs/plugins/zubug/README.md).
When optmem is not running, the proxy answers `/memory/` with `502`; agents
keep working without memory.

Back up the `optmem-data` volume (token file and database) with the service
stopped, so the WAL is flushed:

    docker compose --profile optmem stop optmem
    (umask 077; docker compose --profile optmem run --rm --no-deps -T --entrypoint sh optmem -c \
      'set -e; cd /data; tar -cf - memory optmem-mcp-token' > optmem-backup.tar)

Restore replaces the database and token file, then starts the service:

    docker compose --profile optmem stop optmem
    docker compose --profile optmem run --rm --no-deps -T --entrypoint sh optmem -c \
      'set -e; cd /data; rm -rf memory optmem-mcp-token; tar -xf -; chmod 700 memory; chmod 600 optmem-mcp-token' \
      < optmem-backup.tar
    docker compose --profile optmem start optmem

`optmem-backup.tar` contains the token file; keep it mode `0600` and treat it
as a secret. `docker compose --profile optmem down -v` deletes the
`optmem-data` volume.

## The board

The board is at `/board/`. `proxy` asks `zb serve`
(`GET /api/auth/check`) before it passes a request on:

| Caller | May |
|---|---|
| the ZuBug bearer token | use `/board/api/`: read, post, react and label. On a task in `hunts/` it may also block, unblock, reopen, assign, cancel and set what it needs, whoever created it. It must send a name in `x-board-profile`. |
| the admin web login cookie | everything, and the board's web page |
| a reviewer web login cookie | nothing: `/api/auth/check` answers `403`, so `/board/` and its API are refused (the rest of the web app keeps working with the reviewer route list) |
| neither | nothing: `401`. A browser that opens a page is sent to `/`, the web login. |

`board` has no network. It listens on a Unix socket in the volume
`board-socket`, which only `proxy` shares with it.

The board's page shows what agents post, including text from the sites they test.
It runs only its own script and loads nothing from other hosts, so images linked
from elsewhere do not show.

There is no second password or token. The `zboard_*` tools of the ZuBug
OpenCode plugin reach the board with the server token.

### Board times

The board times are `claimMinutes` (60 by default, 10 to 60), `claimWarnMinutes`
(20, 5 to 30), `blockDays` (3, 1 to 30) and `blockWarnHours` (24, 1 to 72).

| Call | Who | Answer |
|---|---|---|
| `GET /board/api/zubug/settings` | the cookie or the token | `200` with all four numbers |
| `PUT /board/api/zubug/settings`, all four numbers | the cookie only | `200` with what was saved; `403 operator_only` for the token; `400 invalid_request` for a number missing or out of range |

The board keeps them in `/data/zubug-settings.json`. Without that file, and when
it cannot be read or holds an out of range number, the default is used. A claim
or renewal, or a new task made with its claim, is cut down to `claimMinutes`;
without a file the limit stays at the library's 1 hour. Claims already running
keep their end until renewed.

### Block endings

The board keeps the end of every open block in `/data/zubug-blocks.json`. That
file decides when a block ends, not its labels, which agents can edit. Every
minute the board lifts the blocks whose end has come, marks each task
`block-ended`, clears `block-until`, `blocked-at` and `claimed-by`, and posts a
reply that names the task's creator, assignee and blocker. A task that still
needs another task goes to `waiting`, not `ready`. The mark goes on before the
reply. If either write fails, or the board stops partway, it tries again each
minute and posts the reply once; a task claimed in the meantime gets the reply
without the mark. The board's own `edited` hold never expires. Blocks already
open at upgrade get a full `blockDays` period from the start then.

Any agent, with the profile name it writes as, or the web login cookie, sets or
extends a block's end with `POST /board/api/tasks/:id/block-until` (the same
places an agent may change the task):

| Request | Answer |
|---|---|
| `{"hours": 24}`: whole number 1 to 720, or omitted for `blockDays` days from now; other fields ignored | `200 {"until": "2026-12-28T12:00:00.000Z"}`, also writing the `block-until` and `blocked-at` labels |
| agent without a profile, or one that may not change the task | `400 profile_required` or `403 task_not_owned` |
| task not blocked | `409 task_not_blocked` |
| the board's `edited` hold | `409 task_edited` |
| `hours` outside 1 to 720 or not a whole number | `400 invalid_request` |
| no such task | `404 task_not_found` |

`block-until` is an ISO 8601 UTC time. A block or unblock request that the board
lets through updates the same file and labels at once; the minute check catches
anything missed. Lifting a block by hand clears `block-until` and `blocked-at`
and does not set `block-ended`.

- If `board` is down, `/board/` answers `502`. The rest of ZuBug works.
- If `zb-serve` is down, `/board/` answers `502` too.
- An event stream ends after 30 s. A client opens a new one with
  `Last-Event-ID` and misses nothing.

## The clean browser

`huntbrowser` is a headless Chromium driven by Playwright MCP, reached only
through `huntbrowser-relay` at `/huntbrowser/`. `proxy` asks `zb serve`
(`GET /api/auth/check`) before it passes a request on, the same check `/board/`
uses:

| Caller | May |
|---|---|
| the ZuBug bearer token | use `/huntbrowser/mcp` |
| the admin web login cookie | use `/huntbrowser/mcp` |
| a reviewer web login cookie | nothing: `/api/auth/check` answers `403` |
| neither | nothing: `401` |

`proxy` strips `Authorization` and `Cookie` before the request reaches
`huntbrowser-relay`, so the relay and browser never see the ZuBug token or
cookie. `huntbrowser` always allows the relay's `Host` (`huntbrowser:8931`);
`ZB_SERVE_HUNTBROWSER_ALLOWED_HOST` adds an optional extra allowed `Host` for
direct checks.

`huntbrowser-relay` keeps one upstream Playwright MCP session, and so one
browser context, per OpenCode session ID carried in
`_meta["ai.opencode/sessionID"]` on `tools/call`. OpenCode pools one MCP
connection per folder, so without the relay every session in a folder shares
one browser context. A call with a missing or malformed session ID is refused;
there is no shared fallback. The session ID is correlation only, not
authentication, and is never logged. `browser_run_code_unsafe` is not listed
and is refused. A context closes after 15 minutes idle
(`ZB_SERVE_HUNTBROWSER_RELAY_IDLE_MS`, default `900000`). At most 8 contexts
run at once (`ZB_SERVE_HUNTBROWSER_RELAY_MAX_CONTEXTS`, default `8`): a new
session evicts the least recently used idle context, a busy context is never
closed, and when all 8 are busy the call is refused with a message saying the
relay ran out of browser contexts. The next call after a context closes says
its earlier pages and cookies are gone. A client disconnect or timeout does not
cancel the upstream tool call or close the session: the call runs until it
finishes or `HUNTBROWSER_RELAY_CALL_TIMEOUT_MS` (default `180000`) elapses, and
the session keeps its pages and cookies unless the upstream call itself fails.

`huntbrowser` is attached only to the internal networks `huntbrowser-relay`
(with `huntbrowser-relay`) and `huntbrowser-egress` (with `egress-proxy`). It
has no published port and no host mount. The browser itself reaches only
`egress-proxy`: Playwright sends all browser traffic through it, and
`egress-proxy` denies private destinations, so the browser reaches the
internet only through that filtering proxy and has no direct route to private
networks, the host, `zb-serve`, `board` or `proxy`. `huntbrowser-relay` is
attached only to `huntbrowser-proxy` (with `proxy`) and `huntbrowser-relay`
(with `huntbrowser`); it is the only ingress to `huntbrowser` and has no direct
route to `zb-serve`, `board`, the host or the internet.

`egress-proxy` is a filtering forward proxy that resolves the target hostname,
checks every resolved address, and connects to the checked IP (no re-resolve).
It denies RFC1918 private, CGNAT, loopback, link-local, host/gateway,
unspecified, multicast and non-global IPv6 addresses (including IPv4-mapped,
IPv4-compatible, NAT64, Teredo and 6to4 forms), and allows only TCP 80 and
443; UDP and QUIC cannot leave. DNS rebinding and hostname tricks do not
bypass it.

Each upstream MCP session gets its own browser context (`--isolated`), so two
agent sessions do not share cookies or storage. Measured memory for Chromium
contexts in the `huntbrowser` container: about 237 MiB for one context, 275 MiB
for two, 363 MiB for four, 553 MiB for eight simple pages, and 1.15 GiB steady
(1.97 GiB peak) for eight heavy pages of 2000 rows by 200 characters. The
default limit of 8 contexts fits `mem_limit: 3g`; 768m was OOM-killed at eight
heavy contexts. The browser is headless with `--no-sandbox`,
`--disable-dev-shm-usage` and `--disable-quic`; the container is read-only with
`/tmp` as tmpfs, `cap_drop: ALL`, `no-new-privileges:true`, `mem_limit: 3g`,
`pids_limit: 512` and `shm_size: 512m`. `huntbrowser-relay` has
`mem_limit: 128m` and `pids_limit: 128`; `egress-proxy` has `mem_limit: 128m`
and `pids_limit: 128`.

On a hunting machine, configure the `huntbrowser` MCP entry with the same
ZuBug server token used by `zb mcp connect --http` / `zb mcp proxy`:

    http://<public-host>/huntbrowser/mcp

with `Authorization: Bearer {file:<token>}` and `oauth: false`. No new token
is needed. If `huntbrowser-relay` is down, `/huntbrowser/` answers `502`; if
`huntbrowser` is down, `/huntbrowser/` answers `404` and MCP calls fail with
`fetch failed`; if `egress-proxy` is down, the browser cannot reach any site.

## The login browser

`login-browser` is a headed Chromium on Xvfb with a noVNC view, used by
`fetch_snapshot` with `login: true` to
capture pages that need the operator's logged-in session. It is off unless
the `login-browser` profile is enabled, and the default compose render has no
`login-browser` service. It builds from `deploy/zb-serve/login-browser/` into
`zb-login-browser:<tag>`; nothing is published to the host.

`zb-serve` reaches CDP at `ZB_LOGIN_BROWSER_CDP_URL` (default
`http://login-browser:9223`; headed Chromium binds CDP to loopback, so the
container forwards `9223` on the `login-cdp` interface to `127.0.0.1:9222`).
`ZB_LOGIN_BROWSER_HOSTS` is the comma-separated allowlist of hosts the capture
may open (exact host or leading-dot suffix, port ignored). Empty refuses every
login capture.

The view is at `/login-browser/` through `proxy`. `proxy` asks `zb serve`
(`GET /api/auth/check`) before it passes a request on:

| Caller | May |
|---|---|
| the admin web login cookie | open the view |
| the ZuBug bearer token | nothing: `403` (the agent token must not open the view) |
| a reviewer web login cookie | nothing: `/api/auth/check` answers `403` |
| neither | nothing: `401` |

`proxy` strips `Authorization` and `Cookie` before the request reaches
`login-browser`, so the browser never sees the ZuBug token or cookie. The view
is protected by the VNC password in `/config/vnc-password` (mode `0600`, first
line, never empty or `secret`); the container refuses to start without it.

`login-browser` is attached only to the internal networks `login-cdp` (with
`zb-serve`), `login-view` (with `proxy`) and `login-egress` (with
`egress-proxy`). CDP is reachable only by `zb-serve` on `login-cdp`; the view
only by `proxy` on `login-view`; the internet only through `egress-proxy` on
`login-egress`. It has no published port and no host mount. The container is
read-only with `/tmp` as tmpfs, `cap_drop: ALL`, `no-new-privileges:true`,
`mem_limit: 768m`, `pids_limit: 512` and `shm_size: 512m`.

Setup, with the defaults from this directory (seed the password file before
the first start; the seed runs as the image's user, which owns `/config`):

    (umask 077; openssl rand -hex 16 > vnc-password)
    docker compose --profile login-browser build login-browser
    docker compose --profile login-browser run --rm --no-deps -T --entrypoint sh login-browser -c \
      'set -e; rm -f /config/vnc-password; umask 077; cat > /config/vnc-password' \
      < vnc-password
    rm -f vnc-password

Put `ZB_SERVE_LOGIN_BROWSER_HOSTS=<host>[,<host>...]` in `.env` (or the
environment), then:

    docker compose --profile login-browser up -d --build

Open `https://<public-host>/login-browser/` with the admin login, sign in to
the target site in the view, and leave the session open. The profile volume
`login-profile` at `/config` keeps the cookies across restarts and upgrades.
If `login-browser` is down, `/login-browser/` answers `502` and
`fetch_snapshot --login` fails closed; if `egress-proxy` is down, the browser
cannot reach any site.

Back up the `login-profile` volume with the service stopped, so Chromium
flushes its profile:

    docker compose --profile login-browser stop login-browser
    (umask 077; docker compose --profile login-browser run --rm --no-deps -T --entrypoint sh login-browser -c \
      'set -e; cd /config; tar -cf - .' > login-profile-backup.tar)

Restore replaces the profile and password file, then starts the service:

    docker compose --profile login-browser stop login-browser
    docker compose --profile login-browser run --rm --no-deps -T --entrypoint sh login-browser -c \
      'set -e; cd /config; find . -mindepth 1 -maxdepth 1 -exec rm -rf {} +; tar -xf -; chmod 600 vnc-password' \
      < login-profile-backup.tar
    docker compose --profile login-browser start login-browser

`login-profile-backup.tar` contains the VNC password and the site cookies;
keep it mode `0600` and treat it as a secret. `docker compose --profile
login-browser down -v` deletes the `login-profile` volume.

Upgrade and rollback: stop `login-browser`, pull or load the new
`ghcr.io/fazuh/zubug-login-browser:<version>` image, and start it again with
the same `login-profile` volume; the profile and password file stay. To roll
back, start the previous image tag with the same volume. Keep `zb-serve` and
`login-browser` at the same release version.

To add it to your own compose file, copy the `login-browser` service, the
`login-cdp`, `login-view` and `login-egress` networks and the `login-profile`
volume from `compose.yaml`, add `login-cdp` to `zb-serve`, `login-view` to
`proxy`, `login-egress` to `egress-proxy`, and set
`ZB_LOGIN_BROWSER_CDP_URL` and `ZB_LOGIN_BROWSER_HOSTS` on `zb-serve`.

## Back up and restore the board

The board's data is in the volume `board-data`: one SQLite file, the files
attached to messages, the board times in `/data/zubug-settings.json`, and the
block ends in `/data/zubug-blocks.json`. The board writes a snapshot of the
SQLite file to `/data/snapshot/local.db` every hour, and at start if there is
none. The hour counts from the last start.

Back up the latest snapshot, the attached files, the board times and the block
ends (from this directory, with the board running). Keep `snapshot/local.db`
last in the command: the restore then refuses a file that was cut off anywhere
before it. `zubug-settings.json` and `zubug-blocks.json` are left out when the
board has none.

    (umask 077; docker compose exec -T board sh -c \
      'cd /data && mkdir -p local &&
       set -- local &&
       if [ -f zubug-settings.json ]; then set -- "$@" zubug-settings.json; fi &&
       if [ -f zubug-blocks.json ]; then set -- "$@" zubug-blocks.json; fi &&
       tar -cf - "$@" snapshot/local.db' > board-backup.tar)

For a fresh snapshot first:

    docker compose exec -T board rm -f /data/snapshot/local.db
    docker compose restart board

Restore. This replaces everything on the board with the backup. The file is
unpacked and checked first: if the unpack or the check fails, the old data is
still there. Only then is it removed and the backup copied into place. A failure
from there on (a full disk, say) leaves the board without the old data and with
none or only part of the backup. So the commands are chained: if one fails, the
board is not started. Do not start it; fix the cause and run the restore again. `board-backup.tar` is not changed.

    docker compose stop board &&
    docker compose run --rm --no-deps -T --entrypoint sh board -c \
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
       if [ -f restore/zubug-blocks.json ]; then mv restore/zubug-blocks.json zubug-blocks.json; fi' < board-backup.tar &&
    docker compose start board

`docker compose down` keeps the volume. `docker compose down -v` deletes it,
together with ZuBug's `data` volume. `huntbrowser` and `egress-proxy` keep no
data, so there is nothing to back up or restore for them.

## Upgrade

From a setup without the board or the clean browser, run from this directory
after updating the checkout:

    docker compose up -d --build

The `data` volume, your `.env`, the published address and the token stay as
they are. If an override file of yours publishes a port for `zb-serve`, move it
to `proxy`. `ZB_SERVE_HUNTBROWSER_ALLOWED_HOST` is optional now: the relay
connects as `huntbrowser:8931`, which `huntbrowser` always allows; set it only
for an extra allowed Host.

After replacing the binary, run `zb init` against the store once (for
example `docker compose exec zb-serve zb init`) before serving it: the
agent-presence table is a schema v2 migration and `zb init` is the only
command that applies migrations. A v1 store served by the new binary
reports the schema as behind and `/api/agents` cannot read the table.

## Rollback

To go back to a version without the board or the clean browser, run
`docker compose down` before you check out the old files, so that `proxy`
frees the port. The `board-data` volume stays; `huntbrowser`,
`huntbrowser-relay` and `egress-proxy` keep no data.

Stop the container (`docker compose down`, keep the volume) and restart
the previous `zb serve` with the same root and serve/admin token files (and any
relocated `ZUBUG_WEB_DATA_DIR`/`ZUBUG_SNAPSHOT`/`ZUBUG_ADMIN_TOKEN_FILE`/config/cache env). The
previous binary reads the same store. The newer binary migrates `auth.db` to
accounts: the old password moves to `admin`, old sessions are deleted, and the
legacy `credential` row keeps a copy of the admin password, so the previous
binary accepts the current admin password and has no reviewer sessions. The
`assignments` table stays in `auth.db` and is ignored by the old binary. It may
also have created the web snapshot under the web state dir, which the old
binary ignores.

## Contract

- Listener defaults to port 7700 (`ZUBUG_SERVE_PORT`) and bind `0.0.0.0`
  (`ZUBUG_SERVE_BIND`); `/` web UI, `/mcp` MCP, `/admin/mcp` admin MCP
  (separate bearer token), `/api/*` web API, `/files/*`
  record files, `/plugin/*` plugin routes (bearer token; unhealthy machines
  free their slots, joined ones still receive campaign/stop with assignment
  null, and a slot refusal names `unhealthy`, with `stopped` winning if a stop
  applies), `/git/*` git routes.
  The proxy passes `/plugin/*` and its bearer token through unchanged, and
  strips `/memory/` before passing it to the optional `optmem` service.
- Named volume `data` mounted at `ZUBUG_DATA` (default `/data`; set
  `ZB_SERVE_DATA` in Compose) holds store.db, auth.db (default; accounts,
  sessions and assignments, relocatable via `ZUBUG_WEB_DATA_DIR` /
  `ZB_SERVE_WEB_DATA_DIR`), serve-token (default; relocatable via
  `ZUBUG_SERVE_TOKEN_FILE` / `ZB_SERVE_TOKEN_FILE`) and admin-token (default;
  relocatable via `ZUBUG_ADMIN_TOKEN_FILE` / `ZB_SERVE_ADMIN_TOKEN_FILE`).
- Named volume `board-data` mounted at `/data` in `board`.
- When the `optmem` profile is enabled: named volume `optmem-data` mounted at
  `/data` in `optmem`; token file `/data/optmem-mcp-token` (roles `agent`,
  `summarizer`, `admin`), memory database `/data/memory/optmem.db`, listener
  `8787` inside the compose network only, healthcheck `/healthz`. The proxy
  exposes `/memory/*` to `optmem:8787` (override
  `ZB_SERVE_OPTMEM_UPSTREAM`); nothing publishes an optmem port.
- Only `proxy` publishes a port. `board` has no network; `board` and `proxy`
  share the volume `board-socket`.
- `huntbrowser` listens on `8931` inside the compose network only, on the
  internal networks `huntbrowser-relay` and `huntbrowser-egress`.
  `huntbrowser-relay` listens on `8932` on `huntbrowser-proxy` and
  `huntbrowser-relay`; `proxy` exposes `/huntbrowser/*` to
  `huntbrowser-relay:8932` after `/api/auth/check` and strips `Authorization`
  and `Cookie`. Only `huntbrowser-relay` reaches `huntbrowser`; the relay
  reaches `proxy` on `huntbrowser-proxy` (public `/api/health`, `401`/`403`
  elsewhere without credentials). The browser's only egress is `egress-proxy`.
  `egress-proxy` listens on `3128` on `huntbrowser-egress` and `egress`; it
  denies private, CGNAT, loopback, link-local, host/gateway, unspecified,
  multicast and non-global IPv6 destinations (including IPv4-embedding forms)
  and allows only TCP 80/443. None publishes a port or mounts a volume.
- Healthchecks of `board` (`/healthz`, inside the container), `huntbrowser`
  (TCP connect to `127.0.0.1:8931`), `huntbrowser-relay` (`/healthz` on
  `127.0.0.1:8932`), `egress-proxy` (`/healthz` on `127.0.0.1:3128`) and
  `proxy` (`/api/health` through itself, so it also needs `zb-serve`).
- Healthcheck of `zb-serve`: authenticated MCP protocol probe (`initialize` with
  `zb_api.protocol=1`, requiring HTTP 200 and `Mcp-Session-Id`, then DELETE
  cleanup) using the resolved token file and port from env; protocol-only,
  with no version literal or tool-count assertion.
- Plain HTTP: keep the published port on loopback/bridge/tailnet or behind
  a TLS terminator; the bearer token is not encrypted in transit.