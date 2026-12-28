# zb web

Local web UI over the zb store. Programs, findings, hunts and stats
are read straight from the store SQLite database; work is read from the board
at /board/api. The only finding files it writes are the ones saved on the
review page; the review page can also rebuild the evidence zip.

The standalone axum API binary from an earlier layout is retired. One
zb serve process now serves everything on one address: MCP (/mcp), git
routes (/git/*), the web API (/api/*, handlers in
crates/server/src/web.rs), and this frontend, embedded into the zb binary
from crates/cli/web-dist/.

## Run

Prerequisites: a Rust toolchain (cargo), Node.js and npm, an initialised zb
store (zb init once), and a zb serve token file (mode 0600).

    # Build the frontend into crates/cli/web-dist (embedded by rust-embed)
    cd web && npm ci && npm run build

    # One process: web UI + API + MCP + git
    zb serve --bind 127.0.0.1 --port 7700 --token-file ~/.config/zubug/serve-token

Open http://127.0.0.1:7700/ (Overview is the home view; reviewers land on My
findings). First run asks you to set the admin password (stored as an argon2id
account in auth.db under the web state dir, default <store-root> and
relocatable with ZUBUG_WEB_DATA_DIR); later visits ask for a name and password,
where an empty name means `admin`. Reviewers sign in with their own name. Data
endpoints require the session cookie; /api/health and the static shell are
public.

To develop the frontend with Vite hot reload instead, run zb serve as
above and start the dev server: it proxies /api to zb serve (loopback 7700
by default, override with ZUBUG_SERVE_PROXY_TARGET).

    cd web && npm run dev   # http://127.0.0.1:5173

The production build above is still required before cargo build if you
want zb serve to embed the UI; without it zb serve serves the API/MCP
normally and 404s static routes.

## Tests

    # Rust: serve black-box tests (auth flow, token reset, data gating) plus the
    # severity/overview/events unit tests ported from the retired API crate
    CARGO_TARGET_DIR=$PWD/target cargo test --workspace --manifest-path Cargo.toml

    # TypeScript: every web test, tear property tests included (needs bun on PATH)
    cd web && npm run test:tear   # bun test src

Failures are saved under .tear-failures/ (gitignored) with replay commands.

## Serve env vars (web store reads)

| Var | Default | Purpose |
|---|---|---|
| ZUBUG_FORCE_SNAPSHOT=1 | off | Always snapshot the store at serve startup (tests the snapshot path) |
| ZUBUG_SNAPSHOT | store root/web-snapshot.db | Snapshot file path, used if read-only open fails; when unset the resolver is ZUBUG_SNAPSHOT > ZUBUG_WEB_DATA_DIR/snapshot.db > <store>/web-snapshot.db |
| ZUBUG_WEB_DATA_DIR | unset (store root) | Web state dir holding auth.db and the snapshot fallback (snapshot.db under it when ZUBUG_SNAPSHOT is unset and this override is set) |

## Architecture

- Direct SQLite reads (RO). The web handlers in zb serve open the store
  read-only per request. Besides saving a finding's files (the review page, above),
  the write path is agent control: it goes
  through the Store (never the read-only web connection) and only appends
  an agent event, an audit row and a presence mark. If that fails at startup (WAL restrictions), serve
  takes a backup-API snapshot (temp file 0600, required tables validated,
  atomically renamed) and serves from it instead. /api/health probes the
  store on every request (required tables present) and reports store_mode:
  live_ro, snapshot (plus snapshot_mtime), or unavailable. Web reads never
  write the live store; only control commands do, and they write to the
  live store even in snapshot mode, where the panel read may lag.
- Auth and accounts. Web login uses a separate auth.db in the web state dir (default <root>, relocatable via ZUBUG_WEB_DATA_DIR): account rows with
  argon2id password hashes, SHA-256-hashed session tokens (7-day zb_session
  cookie, HttpOnly, SameSite=Lax), and finding assignments. Setup runs
  exactly once and creates the single `admin` account. Login takes a name and
  password (an empty name is `admin`). Reviewers see only "My findings", the
  finding and review pages of assigned findings, and Settings (own password
  and logout). The admin manages reviewers in Settings → Accounts and assigns
  them on a finding's page. State-changing API posts require a present Origin
  to match the Host. The MCP bearer token is separate and unchanged in
  transport; the Settings page can reset it (the serve process rewrites the
  token file atomically and swaps the accepted hash in memory, so the old
  token fails immediately).
- Projections, normalized severity. List endpoints return projections, not
  raw store blobs. Finding severity also carries severity_normalized
  {label, bucket} from a tolerant reader-side parser: buckets are
  critical|high|medium|low|info|unknown. Strings are scanned for a severity
  word (aliases: crit, moderate, informational/info, none/negligible);
  bare numbers, numeric strings and object score values bucket by
  tenths-rounded score bands (zb semantics: 3.95 is medium; 0.0 is zb
  none, shown as bucket info); CVSS vectors in typed severity objects and
  legacy severity_type/cvss_vector records are scored with zb's equations
  (unsupported versions bucket unknown). Objects use one precedence chain
  for label and bucket: score > level > label > value > severity > type.
  Detail responses keep the stored severity_raw untouched; when severity
  is null/missing, normalization falls back to the legacy CVSS pair, then
  to stored severity_raw.

## Endpoints

| Route | Auth | Notes |
|---|---|---|
| GET /api/health | public | Per-request store probe: ok and store_mode only (no store path), plus snapshot_mtime in snapshot mode; 503 when the probe fails |
| GET /api/auth/me | public | {authenticated, credential_exists, needs_setup} for the SPA gate, plus name and role when an accounts server answers an authenticated session |
| POST /api/auth/setup | only when no credential exists, else 409 | First-run password creation for the admin account; sets the session cookie |
| POST /api/auth/login | name (empty is admin) + password | Sets the session cookie; generic 401 on failure |
| POST /api/auth/logout | session | Deletes the session row and clears the cookie |
| POST /api/auth/password | session | Change own password {current_password, new_password}; wrong current is 403, short is 400; other sessions end and a fresh session cookie keeps this browser signed in |
| GET /api/accounts | admin | Account list {accounts[{name, role, disabled, created_at}]} |
| POST /api/accounts | admin | Create a reviewer {name, password}; 400 bad name or short password, 409 taken |
| POST /api/accounts/{name} | admin | Disable or enable {disabled: true\|false}; admin 400, unknown 404 |
| POST /api/accounts/{name}/password | admin | Set a reviewer's new password {password}; ends their sessions |
| GET /api/findings/{platform}/{handle}/{slug}/assignments | admin | Assignment history {assignments[{name, assigned_by, assigned_at, removed_by, removed_at}]} |
| POST /api/findings/{platform}/{handle}/{slug}/assignments | admin | Assign {name}; 404 unknown account, 409 disabled, 400 admin |
| POST /api/findings/{platform}/{handle}/{slug}/assignments/{name}/remove | admin | Take back an assignment; 404 when not assigned |
| GET /api/stats | session | Row counts per table (findings, programs, hunts, events, ledger, platforms) |
| GET /api/programs?state=&platform=&bounties=&tag=&q=&limit=&offset= | session | Projected list with total matching count; without limit all matches are returned |
| GET /api/programs/{platform}/{handle} | session | Full detail |
| GET /api/findings?state=&severity=&program=&limit=&offset= | session | Projected list; severity matches the normalized bucket (400 {error} for an unrecognized severity filter) |
| GET /api/findings/{platform}/{handle}/{slug} | session | Full detail + normalized severity |
| GET /api/findings/by-id/{id} | session | Detail by stored id |
| GET /api/findings/{platform}/{handle}/{slug}/review | session | Review verdicts and check results: {verdicts[{name, result, at}], checks[{code, level, message}]}; `checks` includes `CRITIC` and `EVIDENCE` warnings |
| GET /api/files/finding/{platform}/{handle}/{slug} | session | The finding's files and evidence zip state: {files[{path, size, kind, write, target, outside}], evidence_zip{path, stale} or null}; with ?path= the bytes of one file |
| PUT /api/files/finding/{platform}/{handle}/{slug}?path= | session, same Origin | Save one file the list marks `write` with If-Match, or create the next video brief `.scratch/video/feedback/<NN>.md` with If-None-Match: *; {sha256, committed, commit_error?}; 412 if it changed or the round is taken, 503 if another writer holds the finding |
| POST /api/findings/{platform}/{handle}/{slug}/evidence-zip | session, same Origin | Rebuild `.scratch/<slug>-evidence.zip` and its `.sha256`; {path, size, sha256}; 404 without an evidence folder, 409 for a link, 413 over 256 MiB, 503 when the finding is busy |
| GET /api/hunts?state=&program=&q=&limit=&offset= | session | Projected list + by_state counts; state=(none) matches hunts with no stored state |
| GET /api/agents | session | Agent presence registry: {count, agents[{agent, machine, session, project, state, first_seen, last_seen}]}; state is projected offline when last_seen is older than the 120 s timeout, and a corrupt row is reported as {_raw, state: offline} instead of failing the list |
| POST /api/agents/{name}/control | session | Queue one operator command for an agent: {action: pause\|resume\|stop\|message, command_id, text?}. Writes one `control` agent event, one audit row and a presence mark, exactly once per command_id; pause/stop never release a claim |
| GET /api/overview | session | Store aggregate: table totals, findings by state and normalized severity bucket, hunts by state, 8 most recent findings and hunts, plus 30-day daily series |
| GET /api/events?program=&event=&actor=&limit=&offset= | session | Event log newest-first with the filtered total; projects {seq, ts, event, actor, program, finding, data} |
| POST /api/settings/mcp-token | session | Creates/resets the MCP bearer token; returns the new token once (Cache-Control: no-store) |
| GET /api/campaigns | admin | Campaign list newest first {count, total, campaigns} |
| POST /api/campaigns | admin | Create the prepared campaign (201) |
| GET /api/campaigns/{id} | admin | Campaign with usage, limits, stops, counted findings and grants |
| POST /api/campaigns/{id} | admin | Change instruction, targets and timeout; while prepared also programs and coordinator |
| DELETE /api/campaigns/{id} | admin | Discard a prepared campaign; 409 otherwise |
| POST /api/campaigns/{id}/start | admin | Start the prepared campaign |
| POST /api/campaigns/{id}/stop | admin | Stop at once {mode: "force"} |
| POST /api/campaigns/{id}/resume | admin | Remove the admin stop and budget stops now under their limit; 409 with the reason when one remains |
| POST /api/campaigns/{id}/grants/{grant}/revoke | admin | Revoke an allow-for-campaign grant |
| GET /api/budgets | admin | Standing fleet and per-machine budgets plus warn grace |
| POST /api/budgets | admin | Replace the whole budget settings object |
| GET /api/machines | admin | Machine health, check-in, version, assigned work, warnings, auto accept, excluded, subagent cap, work blocked, model, current model, reported models and stop |
| POST /api/machines/{name} | admin | Set auto accept {auto_accept: true\|false}, excluded {excluded: true\|false}, model {model: {providerID, id, variant?}\|null} and/or resume {resume: true} |
| GET /api/requests?status=pending\|stale&limit=&offset= | admin | Pending permissions, questions and needs-you requests, with the waiting total for Overview; stale requests newest first |
| POST /api/requests/{id}/decision | admin | Decide one (approve_once, approve_campaign, answer, done, refuse with an optional message); 409 with the reason when late |

The web app is Vite + React + TypeScript with shadcn/ui components (in
src/components/ui, copied in per the shadcn model) on Tailwind v4, and no
router library; views are Overview, Active, Permissions, Campaigns, Machines,
Agents, Programs, Findings, Hunts, Events and Settings. Overview opens at / and
/overview. Overview, Active, Agents, Permissions, Campaigns, Machines, Review
and Settings live in src/views/; the other views in src/App.tsx.

Active shows each agent in one state of a state machine (idle, busy, working,
holding, paused, offline), derived in the browser from /api/agents and the
work (src/lib/agent-machine.ts). The sidebar, Active and Agents share one poller
(src/lib/live.ts); claim history is in src/lib/history.ts.

/findings/{platform}/{handle}/{slug}/review (src/views/review/) is a
review of one finding. All its calls are in src/lib/review-api.ts;
a server without /api/files/finding/ or .../review gets a plain message.
Files the server marks `write` can be edited (CodeMirror, loaded on first
use). A save is `PUT` with `If-Match`; line endings and a BOM are kept
(src/lib/line-endings.ts); unsaved text is kept in localStorage until it is
saved, cancelled or logged out (src/lib/drafts.ts), in any tab. An expired
session keeps it. Drafts are tied to the browser and the page's origin, not to a
particular store behind it.
Video comments are added at the current time, kept in that same draft until
saved as the next feedback brief with `If-None-Match: *` (on 412 the next
round), and cleared on save or logout.
The Ask panel (desktop right column, phone Ask tab) asks the review assistant.
It POSTs a `review-ask` task to `/board/api/tasks` on channel `hunts/review`,
reads the thread (asking for `latest=true`), polls while the question is open,
and can cancel or ask again. When the question asked for an edit (`edit:true`),
one `zb-suggest` block in an assistant reply becomes edit cards (Accept /
Reject); unsafe control, bidi or zero-width text cannot be accepted, and
`Open in editor with N changes` applies accepted edits to the draft for the
normal Save with `If-Match`. When the text to replace is gone, the card says
it may already be applied if the new text is in the file, else that it no
longer fits; it never claims the change was applied.
Documents come from the target: src/components/safe-markdown.tsx renders them
with raw HTML as text, no markdown images, and only http, https and mailto
links. Code fences are highlighted with rehype-highlight (common languages
plus http, dockerfile and nginx). Mermaid fences load the renderer only on
demand in one hidden frame whose own CSP allows only the bundled script,
inline styles, data: images and bundled fonts, so a diagram cannot fetch
URLs; a sanitised data:image/svg+xml image whose alt text is the source
reaches the page, and a loading, broken, refused or timed out diagram shows
plain source. GitHub callouts render, and heading and footnote links scroll
inside the document with md- prefixed ids.

Work is the tasks of the board at /board/api (channel hunts/). src/lib/work.ts
says what a task means; src/lib/board.ts makes the board's requests. While the
board fails, the views keep the last work and say why. On a server without a
board they say so and show no work counts. A task keeps only its
newest claim, so the timeline shows no earlier ones.

Settings has a Board times box for the claim and block lengths and warnings.
It reads and saves /board/api/zubug/settings; a server without that route has
no box.

Campaigns (/campaigns, /campaigns/new, /campaigns/{id}, /campaigns/budgets) and
Machines (/machines) are admin only. The campaign list, every campaign detail
and the machine list refresh about every ten seconds while visible. The campaign
form holds only the fields the admin changed, so a refresh updates the others
and never overwrites typed text. After an action its buttons stay disabled
until the new state is on screen. Budgets are saved whole: every listed machine
is sent until Remove, and a value the form does not offer is sent back as it
was. Each machine card shows its name, badges (including a warning badge for
woken without work or gave up), check-in line, a one-line stop reason and
**Configure**. The dialog has the model picker (the models it
reported plus **Machine default**), the model in use when it differs from the
chosen one, **Auto accept** (which asks to confirm when turned on), **Excluded**
(which takes effect at once), the full switch, stop and warning text, and
**Resume** when stopped; each switch sends only its own field. Pure parsing,
budget and campaign form round trips, and button rules live
in src/lib/campaigns.ts and src/lib/machines.ts.

Permissions (/permissions) is admin only, with the waiting count on its nav
item and in the Overview strip; reviewers never call the route. Cards keep
their place and typed text across the ten-second refresh; a decision disables
the card until the new list answers, and a 409 shows the server's error on that
card. Stale requests follow pending ones, marked stale with no actions; only
the newest 20 are fetched and they never count as waiting. Request text is
shown as plain text through src/lib/visible.ts, which
spells out control, bidi, zero-width, tab and look-alike characters where a
command or path is decided on. Rules live in src/lib/requests.ts.

## Fonts

The rule: the pixel font, [Departure Mono](https://departuremono.com/)
(`--font-pixel`, class `font-pixel`), draws page titles (`PAGE_TITLE_CLASS`),
the pixel elements of Overview and Active (labels, counts, section headings,
agent names, work rows, timeline), pixel-button counts, the Board times legend
and the phone Menu title; all other text uses
[IBM Plex Mono](https://github.com/IBM/plex). In CSS `--font-text` is IBM Plex
Mono and `--font-sans` and `--font-mono` both point at it, so the default text
and `font-mono` are Plex. A page title wraps between words; only a word wider
than the line breaks.

Both fonts are bundled from their @fontsource packages in `src/index.css` (no
CDN): Departure Mono Latin 400, IBM Plex Mono Latin 400 and 600 only. Plex is
wider and heavier than the system font, so `text-sm` is 13px and `font-medium`
is 400. Both are SIL Open Font License 1.1 and fall back to the system
monospace stack for non-Latin scripts. Departure Mono's licence is in the font's
own metadata; IBM Plex Mono's is `public/ibm-plex-mono-LICENSE.txt`.
