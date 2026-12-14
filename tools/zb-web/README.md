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
cd tools/zb-web/web && npm ci && npm run dev
```

On the machine where this was built, `zb serve` binds its Tailscale address
rather than 127.0.0.1, so the API is launched with `ZUBUG_SERVE_URL` set to
that bind (substitute yours; the code default assumes loopback port 7700).
`zb serve` prints its listen address at startup: copy that bind into
`ZUBUG_SERVE_URL` (append `/mcp`).

Builds: `cargo build` in `api/`, `npm run build` in `web/` (type-checks and
bundles). Open http://127.0.0.1:5173/ (Board is the home view).

## Tests

Property tests (tear) over the severity normalizer and limit clamp (Rust)
and the lane grouping / expiry / findings-filter helpers (TypeScript):

```bash
# Rust: severity + clamp properties, in the api crate's test suite
cargo test --manifest-path tools/zb-web/api/Cargo.toml

# TypeScript: bun adapter suite (needs bun on PATH)
cd tools/zb-web/web && npm run test:tear
```

Failures are saved under `.tear-failures/` (gitignored) with replay commands.

## API env vars

| Var | Default | Purpose |
|---|---|---|
| `ZUBUG_STORE` | `~/.local/share/zubug/store.db` | Live store, opened read-only |
| `ZUBUG_SERVE_URL` | `http://127.0.0.1:7700/mcp` | `zb serve` MCP endpoint for `/api/lanes` |
| `ZUBUG_SERVE_TOKEN_FILE` | `~/.config/zubug/serve-token` | Bearer token file, read server-side only |
| `ZUBUG_SERVE_PLAINTEXT_ACK` | unset | Set to `1` to allow sending the serve bearer token over plaintext HTTP to a non-loopback `ZUBUG_SERVE_URL`; without it `/api/lanes` returns 503. `https` serve URLs are refused at startup (no TLS in this build) |
| `ZUBUG_SNAPSHOT` | `ZUBUG_WEB_DATA_DIR/snapshot.db`, else `./data/snapshot.db` | Snapshot file path, used if read-only open fails |
| `ZUBUG_WEB_DATA_DIR` | unset | Directory holding `snapshot.db` when `ZUBUG_SNAPSHOT` is unset |
| `ZUBUG_FORCE_SNAPSHOT=1` | off | Always snapshot at startup (tests the snapshot path) |
| `ZUBUG_WEB_API_PORT` | `3100` | API listen port on 127.0.0.1 |

If `zb serve` binds a non-loopback address on your machine, start the API with
`ZUBUG_SERVE_URL` pointing at that bind (for example the Tailscale address)
and `ZUBUG_SERVE_PLAINTEXT_ACK=1` to acknowledge plaintext token transport;
without the acknowledgement `/api/lanes` returns 503. The default above
assumes serve on loopback port 7700. `HOME` must be set unless both
`ZUBUG_STORE` and `ZUBUG_SERVE_TOKEN_FILE` are given explicitly; startup
fails fast otherwise instead of guessing cwd-relative paths.

## Architecture

- **Direct SQLite reads (RO).** The API opens the store read-only per request.
  If that fails at startup (WAL restrictions), it takes a backup-API snapshot
  (temp file created `0600` in the snapshot directory, required tables
  validated, then atomically renamed into place; stale `-wal`/`-shm`
  sidecars removed) and serves from it instead. The snapshot path resolves
  from `ZUBUG_SNAPSHOT`, else `ZUBUG_WEB_DATA_DIR/snapshot.db`, else
  `./data/snapshot.db` relative to the working directory. `/api/health`
  probes the store on every request (required tables present) and reports
  `store_mode`: `live_ro`, `snapshot` (plus `snapshot_mtime`), or
  `unavailable`; `ok` follows the probe, not the startup path. The live
  store is never written and never opened read-write; the snapshot source
  is read-only too, so a failed snapshot fails visibly through health
  instead of silently falling back.
- **Lanes via zb MCP, never reimplemented.** Lane derivation (claimable,
  expiry, focus overlap, priority sort) lives only in zb
  (`lane_list`, tools/zb/src/mcp.rs). `/api/lanes` makes one JSON-RPC
  `tools/call` for `lane_list` to `zb serve` (3s TTL cache, single-flight)
  and returns the parsed array projected to the fields the UI reads
  (`claim` keeps only `agent`; any nested `nonce` is stripped
  recursively), plus a `board_note` computed with zb's fallback chain
  (handoff → progress → result → parts). Configuration failures (token file) become a sanitized
  `500 {error}`; transport/upstream failures become `502 {error}` with a
  generic message (detail stays in the server log).
- **Token server-side only.** The serve token is read from its file by the API
  when the lanes cache refreshes and sent as a Bearer header to `zb serve`. It is
  never sent to the frontend, logged, or included in error responses. No
  `Origin` header is sent (zb serve rejects browser-origin requests).
- **Projections, normalized severity.** List endpoints return projections, not
  raw store blobs. Finding severity also carries `severity_normalized`
  `{label, bucket}` from a tolerant reader-side parser: buckets are
  `critical|high|medium|low|info|unknown`. Strings are scanned for a severity
  word (aliases: crit, moderate, informational/info, none/negligible);
  bare numbers, numeric strings and object `score` values bucket by
  tenths-rounded score bands (zb semantics: 3.95 is `medium`; 0.0 is zb
  `none`, shown as bucket `info`); CVSS vectors in typed severity objects
  and legacy `severity_type`/`cvss_vector` records are scored with zb's
  equations (unsupported versions bucket `unknown`). Objects use one
  precedence chain for label and bucket: score > level > label > value >
  severity > type. Detail responses keep the stored `severity_raw`
  untouched; when `severity` is null/missing, normalization falls back to
  the legacy CVSS pair, then to stored `severity_raw`.

## Endpoints

| Route | Notes |
|---|---|
| `GET /api/health` | Per-request store probe: `ok`, `store_mode`, `store_path`, plus `snapshot_mtime` in snapshot mode; `503` when the probe fails |
| `GET /api/stats` | Row counts per table (findings, programs, hunts, events, ledger, platforms) |
| `GET /api/programs?state=&platform=&bounties=&tag=&q=&limit=&offset=` | Projected list (platform, handle, name, state, scope_count — number for scope arrays, `null` otherwise — offers_bounties) with `total` matching count; filters are trimmed, blank = absent; without `limit` all matches are returned |
| `GET /api/programs/{platform}/{handle}` | Full detail |
| `GET /api/findings?state=&severity=&program=&limit=&offset=` | Projected list; `severity` matches the normalized bucket (`400 {error}` for an unrecognized severity filter); `program` without `/` matches the trailing ref segment |
| `GET /api/findings/{platform}/{handle}/{slug}` | Full detail + normalized severity |
| `GET /api/findings/by-id/{id}` | Detail by stored `id` |
| `GET /api/hunts?state=&program=&q=&limit=&offset=` | Projected list + `by_state` counts (program- and `q`-scoped, state-unfiltered); `state=(none)` matches hunts with no stored state; `q` searches id/name/asset case-insensitively |
| `GET /api/lanes` | Parsed `lane_list` array via zb serve; `502 {error}` on upstream failure |
| `GET /api/overview` | Store aggregate: table totals, findings by state, findings by normalized severity bucket (six fixed buckets, always summing to the findings total), hunts by state, 8 most recent findings and hunts, plus 30-day daily series (`events_per_day` from event timestamps, `findings_submitted_per_day` from submitted dates, `hunts_per_day` from hunt dates; each reports `dated`/`total_records` coverage and zero-filled points over the window ending at the newest dated record) |
| `GET /api/events?program=&event=&actor=&limit=&offset=` | Event log newest-first with the filtered `total`; `program` without `/` matches the trailing ref segment; projects `{seq, ts, event, actor, program, finding, data}` from the stored blob |

The API binds `127.0.0.1:3100` (`ZUBUG_WEB_API_PORT` overrides) with CORS
allowing only `http://127.0.0.1:5173`, GET only. The web app is
Vite + React + TypeScript with shadcn/ui components (in `src/components/ui`,
copied in per the shadcn model) on Tailwind v4, and no router library;
views are Overview, Board, Active, Programs, Findings, Hunts and
Events.