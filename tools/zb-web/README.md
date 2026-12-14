# zb web

Local read-only web UI over the zb store. Programs, findings, hunts and stats
are read straight from the store SQLite database; the work Board (lanes) is
never derived here: it comes from `zb serve` via the MCP `lane_list` tool.

## Run

Prerequisites: a Rust toolchain (`cargo`), Node.js and npm, an initialised zb
store (`zb init` once), and `zb serve` running with its token file in place.
`/api/lanes` returns 502 until serve is reachable; the other views read the
store directly and work without it.

```bash
# API on http://127.0.0.1:3100
cd tools/zb-web/api && cargo run

# If zb serve binds a non-loopback address, point the API at that bind:
ZUBUG_SERVE_URL=http://<serve-bind>:7700/mcp cargo run --manifest-path tools/zb-web/api/Cargo.toml

# Web on http://127.0.0.1:5173 (separate terminal)
cd tools/zb-web/web && npm install && npm run dev
```

On the machine where this was built, `zb serve` binds its Tailscale address
rather than 127.0.0.1, so the API is launched with `ZUBUG_SERVE_URL` set to
that bind (substitute yours; the code default assumes loopback port 7700).

Builds: `cargo build` in `api/`, `npm run build` in `web/` (type-checks and
bundles). Open http://127.0.0.1:5173/ (Board is the home view).

## API env vars

| Var | Default | Purpose |
|---|---|---|
| `ZUBUG_STORE` | `~/.local/share/zubug/store.db` | Live store, opened read-only |
| `ZUBUG_SERVE_URL` | `http://127.0.0.1:7700/mcp` | `zb serve` MCP endpoint for `/api/lanes` |
| `ZUBUG_SERVE_TOKEN_FILE` | `~/.config/zubug/serve-token` | Bearer token file, read server-side only |
| `ZUBUG_SNAPSHOT` | `tools/zb-web/data/store-snapshot.db` | Snapshot target if read-only open fails |
| `ZUBUG_FORCE_SNAPSHOT=1` | off | Always snapshot at startup (tests the snapshot path) |
| `ZUBUG_WEB_API_PORT` | `3100` | API listen port on 127.0.0.1 |

If `zb serve` binds a non-loopback address on your machine, start the API with
`ZUBUG_SERVE_URL` pointing at that bind (for example the Tailscale address).
The default above assumes serve on loopback port 7700.

## Architecture

- **Direct SQLite reads (RO).** The API opens the store read-only per request.
  If that fails at startup (WAL restrictions), it takes a backup-API snapshot
  into `data/store-snapshot.db` (gitignored) and serves from it instead.
  `/api/health` reports `store_mode`: `live_ro`, `snapshot`, or `unavailable`
  (with `ok: false`) when neither works. The live store is never written and
  never opened read-write; the snapshot source is read-only too, so a failed
  snapshot fails visibly through health instead of silently falling back.
- **Lanes via zb MCP, never reimplemented.** Lane derivation (claimable,
  expiry, focus overlap, priority sort) lives only in zb
  (`lane_list`, tools/zb/src/mcp.rs). `/api/lanes` makes one JSON-RPC
  `tools/call` for `lane_list` to `zb serve` and returns the parsed array.
  Upstream or parse errors become `502 {error}` with a short message. Each
  lane's `claim.nonce` is stripped before the payload leaves the API server.
- **Token server-side only.** The serve token is read from its file by the API
  on each `/api/lanes` call and sent as a Bearer header to `zb serve`. It is
  never sent to the frontend, logged, or included in error responses. No
  `Origin` header is sent (zb serve rejects browser-origin requests).
- **Projections, normalized severity.** List endpoints return projections, not
  raw store blobs. Finding severity also carries `severity_normalized`
  `{label, bucket}` from a tolerant reader-side parser: buckets are
  `critical|high|medium|low|info|unknown`. Strings are scanned for a severity
  word (aliases: crit, moderate, informational/info, none/negligible); bare
  numbers and object `score` values bucket by score bands (9+/7+/4+/>0, else
  `info`; the label stays the number) without deriving scores from CVSS
  vectors; other objects bucket from a label-like field, else `unknown`, with the
  label taken from the CVSS version/vector when present. Detail responses keep
  the raw stored severity alongside the normalized form.

## Endpoints

| Route | Notes |
|---|---|
| `GET /api/health` | `ok`, `store_mode`, `store_path` |
| `GET /api/stats` | Row counts per table |
| `GET /api/programs` | Projected list (platform, handle, name, state, gate, tags, scope_count, offers_bounties) |
| `GET /api/programs/{platform}/{handle}` | Full detail |
| `GET /api/findings?state=&severity=&program=&limit=&offset=` | Projected list; `severity` matches the normalized bucket |
| `GET /api/findings/{platform}/{handle}/{slug}` | Full detail + normalized severity |
| `GET /api/findings/by-id/{id}` | Detail by stored `id` |
| `GET /api/hunts?state=&program=&limit=&offset=` | Projected list + `by_state` counts (program-filtered, full-set) |
| `GET /api/lanes` | Parsed `lane_list` array via zb serve; `502 {error}` on upstream failure |

The API binds `127.0.0.1:3100` (`ZUBUG_WEB_API_PORT` overrides) with CORS
allowing only `http://127.0.0.1:5173`, GET only. The web app is
Vite + React + TypeScript with shadcn/ui components (in `src/components/ui`,
copied in per the shadcn model) on Tailwind v4, and no router library;
views are Board,
Programs, Findings and Hunts.