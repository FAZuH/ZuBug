# opencode-zubug

OpenCode v2 plugin that binds each session to a ZuBug agent identity, discovers
the ZuBug connection configuration, keeps the plugin state in OpenCode storage,
and reports the agent's presence to the ZuBug server (one row per agent,
aggregated over its sessions). Issue #226 added the
core, #227 the heartbeat, #228 the addressed-event poller, which injects control
notices into the session under a wake budget (at most 10 wakes between two user
prompts, counted apart from the 10 for board notices), #230 the pause gate that refuses a paused agent's mutating tool calls,
#301 the board tools and #382 per-program agent memory.

The package is a directory plugin under `.opencode/plugins/zubug/`: `index.ts`
is the shim OpenCode discovers and `src/server.ts` is the plugin itself. It
imports the SDK for types only (erased at runtime), so it loads and tests with
no `node_modules`.

## Identity

With a server configured, a session is called `<role>-<8 hex of SHA-256 of its
session id>` on the board, in presence, events and pause. The role is
`ZB_AGENT_ID`, else the session's agent, else `agent`.

Without a server, or if the board cannot start, the name is `ZB_AGENT_ID`,
trimmed, else `opencode-<8 hex>`. No name carries path, user or machine text.

The identity is bound once per session and persisted, so later starts of the
same session keep it even if the environment changes.

The project key is the session directory canonicalized through
`git rev-parse --git-common-dir`, so every worktree of one repository shares a
key. A directory git cannot resolve is used as given.

## Configuration

Project files live in the plugin project config dir:
`ZUBUG_PROJECT_CONFIG_DIR` when set and non-empty (absolute, `~` via
`HOME`, or relative to the project directory), otherwise
`<project>/.opencode/zubug/`. There is no default server: unconfigured means
"not configured", never a baked-in host.

Precedence, highest first:

| Setting | 1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Server URL | `ZUBUG_SERVER_URL` env | `plugin.json` `url` | `config.env` `ZUBUG_SERVER_URL` | - |
| Token | `ZUBUG_TOKEN` env | `plugin.json` `token` | `config.env` `ZUBUG_TOKEN` | token file |
| Token file | `ZUBUG_TOKEN_FILE` env | `plugin.json` `tokenFile` | `config.env` `ZUBUG_TOKEN_FILE` | `<plugin project config dir>/token` |
| Campaigns | `ZUBUG_CAMPAIGNS` env | `plugin.json` `campaigns` | `config.env` `ZUBUG_CAMPAIGNS` | off |
| Memory URL | `ZUBUG_MEMORY_URL` env | `plugin.json` `memoryUrl` | `config.env` `ZUBUG_MEMORY_URL` | off |
| Memory agent token | `ZUBUG_MEMORY_TOKEN` env | `plugin.json` `memoryToken` | `config.env` `ZUBUG_MEMORY_TOKEN` | off |
| Memory summarizer token | `ZUBUG_MEMORY_SUMMARIZER_TOKEN` env | `plugin.json` `memorySummarizerToken` | `config.env` `ZUBUG_MEMORY_SUMMARIZER_TOKEN` | summaries off |

`plugin.json` is a JSON object, `config.env` is `KEY=VALUE` lines (comments
ignored, surrounding quotes stripped). The token file is read and trimmed; a
missing, unreadable or blank file means no token. An explicitly named token
file never falls back to the default one. The token file is a secret: keep it
mode 0600 and gitignored (by default it lives under `<project>/.opencode/zubug/`).

Without these settings, `zb`'s own setup counts, so a machine that already
runs `zb mcp proxy` needs no extra file:

- **Server:** the `zb mcp proxy --url ...` entry that `zb mcp connect --http`
  writes to `<project>/.opencode/opencode.json` (`mcp.servers.zb-<hash>`). An
  `http://` or `https://` entry counts on the same rules. It
  counts only if no token or token file is set and a login is saved for it.
  Entries that name two servers, or a disabled entry, count for nothing.
- **Token:** the login of `zb auth login` for exactly the server's scheme, host
  and port, read from where `zb` keeps it (`ZUBUG_CONFIG_DIR`, else
  `XDG_CONFIG_HOME/zubug`, else `~/.config/zubug`, file `credentials.json`,
  mode 0600). Also used for an explicit server URL with no token setting.

A saved login never chooses the server. Anything missing or unreadable means
unconfigured, as before. Requests with a token do not follow redirects, and a saved login ignores
`HTTP_PROXY`, as `zb` does.

**This turns on more than the board:** presence, pause, agent control and
events start on such a machine too.

## Presence heartbeat

While a session is bound, the plugin calls the `report_presence` MCP tool over
the configured server's `POST /mcp` endpoint (bearer token, `Mcp-Session-Id`
from `initialize`, `zb_api.protocol` 1) with `agent`, `machine`, `session` and
`state`. It reads events with `poll_events`. Both are in the server's
`presence` toolset, so the plugin sets `?toolsets=presence` on the URL; a
server from before the toolsets is called by the old names, `agent_status` and
`agent_events`. There is one row per agent: parent and subagent sessions of one agent
aggregate (busy if any of them is busy), and `session` is the first session
seen for that agent, so the row never flaps between them. Sessions nobody bound
to an identity are not reported.

- `busy` - a `prompt` or `context` session hook, or a `session.execution.started`
  event, says a turn is running.
- `idle` - `experimental.idle`, `session.idle`, or an execution that succeeded,
  failed or was interrupted says the turn finished. The idle hook alone is not
  enough: it does not run after an interruption, a failure or control-only work.
- `paused` - a `pause` control event. It wins over busy until a `resume`
  clears it, then the sessions decide again.

The machine is `HOSTNAME` when set, otherwise the kernel host name - the same
order the `zb` CLI uses. A report leaves the server's other presence fields as they are.

Timing: nothing is reported at setup. The first beat goes out when the first
hook fires, then one beat every 30 s, plus one as soon as a state change is
observed while the server is healthy (a change during backoff waits for the
next retry). Idle subagent sessions are pruned from the aggregate after each
beat; the per-agent entry itself lives as long as the process, because the
presence registry never prunes rows either (a known #223 limit). Constants are in `src/heartbeat.ts`: `HEARTBEAT_INTERVAL_MS`
(30 s) and `HEARTBEAT_MAX_BACKOFF_MS` (120 s). A failed beat backs off
exponentially (60 s, 120 s, then 120 s) and a success returns to 30 s. Errors
are logged and swallowed: the heartbeat never blocks a turn, and it never wakes
or prompts a session. An unconfigured server is skipped silently.

## State

`ctx.storage` key `zubug.state.v1`:

```json
{
  "sessions": { "<session id>": { "agent": "...", "project": "...", "last_active": 0 } },
  "agents": { "<agent>": { "cursor": null, "wakes": 0, "notified": [] } }
}
```

`sessions` is the per-session identity binding: `last_active` picks the newest
session of an agent for notice injection and prunes entries idle for 7 days.
`agents` is the per-agent event state shared by all of that agent's sessions:
`cursor` is the acked event cursor, `wakes` the wake budget since the last user
prompt (a prompt resets it to 0; the cursor survives), and `notified` the
bounded ring of injected seqs that keeps a redelivery from being injected
twice.
Malformed stored entries are dropped on load, and a failing storage
leaves the plugin working in memory. Presence state itself is runtime only and
is not persisted.

## Control gate

A `pause` control is enforced, not only announced. The plugin registers an
`execute.before` tool hook: while the session's agent is paused it refuses
every tool call except read-only built-ins (`read`, `grep`, `glob`, `list`,
`webfetch`), `zubug_whoami`, `get_path` and the zb tools the
server marks read-only (`ZB_READ_TOOLS` in `src/server.ts`). The host names an
MCP tool `zb-<server id>_<tool>` (`zb-86d53d1e_get_record`), Code Mode
says `zb-<server id>.<tool>` and a permission rule may say `zb_<tool>`: every
spelling normalizes to the same bare tool name before it is classified. The
names a server from before the toolsets offers are classified the same way.
`report_presence` and `poll_events` are never allowed - the plugin makes those
calls itself, and a session call could overwrite presence or ack the resume.

A refused call throws an error naming the paused state, the tool and the
ZuBug web panel as the way to resume; `resume` lifts the gate. Operator
controls (pause, resume, stop) bypass the wake budget, so a resume is injected
even when it is spent; messages keep it. The
paused set is runtime only and independent of the heartbeat (the heartbeat
reports presence, it never decides a tool call): a restart, an unbound
session, a pruned agent or a non-paused agent is never gated (fail open), so
no state can wedge a session. `stop` stays notice-only.

## Tools

- `zubug_whoami` - shows the session's agent, project, server URL with its
  source, and whether a token is configured. The token is never shown.

The plugin does not guard the program and snapshot writes (`add_program`,
`update_program`, `save_snapshot`, `fetch_snapshot`). Their client-side
permissions come from the agent frontmatter and the workspace default deny
rules `zb mcp connect` writes into `.opencode/opencode.json`, so among shipped
agents only scout may allow them. A hand-made agent with a wildcard allow can
allow them too, and in a local-store workspace the `zb` CLI can write them from
the shell.

## Board

With a server configured the session has five tools for hunt work. Without one
they are not there.

- `zboard_task` - create, claim, renew, release, complete, fail, block; unblock,
  reopen, assign, cancel. `block` takes optional `hours` (1 to 720; default the
  board's block length); `renew` extends a block, and a block ends on its own.
- `zboard_tasks` - list tasks; `wake: true` with a `kind` wakes the session for
  new ready ones.
- `zboard_post`, `zboard_read`, `zboard_inbox` - threads.

While a session holds a task of a program, it follows `programs/<platform>/<handle>`
(`src/board/program.ts`). `zboard_post` with `program` posts there, for a holder
only; the plugin adds one line when a task is taken, blocked, done or released,
and when the session files a finding with `create_finding`. A claim answers with
the last 5 posts. This news wakes nobody (a mention or a task notice still does),
is dropped for a stopped subagent, and after 10 posts between two prompts only
their number is told. `review-desk` is left out.

The board is `/board/api` on the configured server, with the same token. A server without a board answers each tool with what to do. After the
server address changes, the board tools need an OpenCode restart. Notices tell a
session about its threads, a claim about to end or ran out, a task it made whose
claim ran out, a block about to end, and new ready tasks of a kind it waits for.
They wake a session at most 10 times between two prompts; control notices have
their own 10. While paused a session may read,
renew and release (not `wake` or `follow`), and gets no board notice but the
claim and block warnings.

The board times are read from `GET /board/api/zubug/settings` at start and every
5 minutes; no answer means 60 and 20 minutes, 3 days and 24 hours. A block warns
the session that blocked it (or the task's creator, when the web blocked it) and
is kept watched until then. A task whose block ended is taken only by number.

News reaches a session within about a second: the process leader holds one
`GET /board/api/events` long-poll while a session is registered and wakes the
watcher when events arrive, at most once a second. The 5 s poll stays as the
fallback; a failing held request backs off from 1 s to 30 s.

`lib/` is a copy of `plugins/opencode-agent-board/lib/` in FAZuH/agent, pinned in
`lib.json`. Never edit it here: change it there, then run
`python3 scripts/board-lib.py update <commit>`. CI runs `board-lib.py check`.

## Memory

Optional per-program memory backed by an optmem v0.1.1 HTTP server (see
`deploy/zb-serve/README.md`). Unset `ZUBUG_MEMORY_URL` or `ZUBUG_MEMORY_TOKEN`
(or their `plugin.json` / `config.env` forms) means memory is off: no memory
context, tools, requests or summary sessions. The summarizer token only enables
summaries; without it notes, recall and context still work and no summary
subagent starts. Tokens are never logged or included in a model-visible result;
errors have them replaced with `[token]`. The admin role is never needed by the
plugin; editing notes stays admin/CLI only.

- **Which program.** The plugin reads the `program` label of the board task(s)
  the session holds (and, for a subagent, the nearest ancestor that holds
  tasks). One program gets its memory added automatically; zero or more than
  one adds nothing. A memory subagent session is tagged with its program in
  session metadata. The store is always `platform/handle` chosen by the plugin;
  a tool may only name a program the session or its parent holds.
- **Context.** Every `context`, `compaction` and `generate` model request gets
  the program memory view (`/view/<program>?lines=96`) as a system text block
  headed `# Program memory for <program>`, marked as information from other
  agents, not instructions, and fenced in `<zubug-memory>`. It sends
  `If-None-Match`; `304` reuses the cached body, so unchanged memory is
  byte-identical. The context budget is 1 s for the whole hook (program
  lookup and view together); tools have 5 s. An unreachable or slow board or
  server adds nothing and never fails the hook. The block is not duplicated if a
  request already has it.
- **Reviewing agents.** `review-desk`, `review-assistant`, `critic` and
  `video-review` get no memory block. Their model requests have every
  `zmemory_*` tool removed, and direct calls are refused.
- **Campaign coordinator.** The `coordinator` agent gets no memory block and no
  `zmemory_*` tools: it holds no board task and works across a campaign's
  programs, so the single-program, task-based memory does not apply. Its agent
  rules deny `zmemory_note` and `zmemory_recall`, and the plugin hides and
  refuses them.
- **Tools for working agents.** `zmemory_note` (one trimmed line, at most 280
  UTF-8 bytes; a note that looks like it carries a credential or token is
  refused before any HTTP request) and `zmemory_recall` (no query: the bounded
  view; with `query`: case-insensitive regex search). Both accept `program`
  when the session works on more than one program.
- **Summaries.** A `memory` subagent (`configs/agents/memory.md`) writes
  summaries. The plugin checks `/due/<program>` with the summarizer token when
  a note succeeds, when a working session goes idle, and every 5 minutes for
  programs seen in this process. When jobs are due and none is active for that
  program it creates one child of the session with agent `memory`, uses the
  `memory` agent's configured model when it has one, else that session's model
  (else the host default), tags its metadata with the program, and prompts it
  to use `zmemory_due` and `zmemory_summary`. Only that agent gets those tools;
  hunters are never asked to summarize. The child is a normal descendant, so
  its tokens count in a campaign when its parent is counted. In a campaign,
  the child is admitted like any subagent: refused when the campaign is
  stopped, not running, unhealthy, offline or over, and taking a subagent slot
  under the cap when it counts; if refused, the summary waits for a later
  trigger.

The memory subagent stays on the source session's model until you give the
`memory` agent its own. Set a cheaper one in OpenCode's configuration, in a
project or global `opencode.jsonc` (for example `.opencode/opencode.jsonc` or
`~/.config/opencode/opencode.jsonc`):

```jsonc
{
  "agents": {
    "memory": { "model": "provider/model" }
  }
}
```

The model is `provider/model` with an optional `#variant` suffix. The shipped
`configs/agents/memory.md` merges under the same `memory` id, so this only
adds `model` to it.

## Campaigns

Off unless the machine is enrolled (`campaigns` above). Only the plugin instance of
the workspace location (`<project>/.zubug` with `"role": "workspace"`) checks in, and
only with a server URL configured; every other location and every unenrolled machine
behaves as above, with no `/plugin/*` request and no campaign hooks.

On a check-in where a running campaign assigns this machine a
`coordinator` or `orchestrator` role, the plugin creates that session once per
campaign and persists it (`roots` in `zubug.campaign.v1:<origin>` in
`ctx.storage`), so a restart creates and briefs none twice. A deleted root
session is cleared from `roots` and a missing persisted root is verified with
`session.get` before the next check-in creates and briefs it again. The
coordinator uses the shipped `coordinator` agent; the hunting session (the
`orchestrator` role) uses the shipped `foreman` agent. If the workspace lacks
either the `foreman` or the `coordinator` agent (an old install), the missing
session is not created under another agent and the check-in reports
`ready.workspace` false. A hunting session later found on a different agent is
switched back to `foreman` with `session.switchAgent`: the `prompt` hook does
it before a user prompt starts a turn, campaign notices do it before they send
a synthetic message, and the `context` hook catches any other resumed turn
(its running request already chose the old agent, so that switch takes effect
on the following turn). If the agent cannot be read or switched, the turn is
refused rather than running under another agent. Sessions opened by hand are
never switched. The first prompt gives each the campaign's
programs, targets, instruction and `task_label`; a prompt that fails is tried
again on later rounds while the campaign runs. A campaign session's descendants
follow through `session.get`, `session.list`, `session.created` and the
`subagent` result. Counted sessions are the descendants of the foreman session
(the `orchestrator` role) and a scout run by the coordinator, except
`review-desk` and `review-assistant`. Every other session is left alone and
never reported.

- `POST /plugin/check-in` every 5 s at first, backing off to 60 s (to 30 s while
  slots are held, capped there until one succeeds), with `api: 1`, machine name,
  a per-process `boot_id`, `zb_version` from `zb --version`, truthful `ready`
  (`workspace`, `model`, `context_watch`), sessions, slots, findings, `models`
  (enabled chat models from `ctx.model.list()` at check-in, deduped, at most
  4096), `current_model` (the last model the plugin applied, else
  `ctx.model.default()`, else null), `model_error` (`null`, or
  `{id, reason, detail}` for a model/quota failure not yet acknowledged by a
  machine stop) and `warnings` (`[]`, or `gave_up` when the refill loop gave
  up). A 404 or non-JSON answer means a server without campaigns: quiet, back
  off. A failed check-in means offline.
- The web app's chosen model arrives as `model` in the check-in answer. Absent
  (an older server) changes nothing; `null` stops applying it; a ref is applied
  with `session.switchModel` to every session in the workspace (campaign and
  hand-started, running included) and to new sessions on `session.created`,
  `prompt`, `context` and campaign root creation. A session is switched only
  when the web setting changes or the session has not had it applied, so a
  model picked by hand stays until the next web change. The chosen model and
  what was applied are persisted, so a restart keeps them. A failed switch
  records `model_error` with reason `model` and refuses campaign turns; a
  provider quota or missing-model failure from `session.step.failed` or
  `session.execution.failed` records reason `quota` or `model` (transient rate
  limits are ignored). The error is sent until a machine stop with cause
  `model` or `quota` arrives, then dropped.
- Tokens are the session's running totals, mapped to `cache_read`/`cache_write`,
  never lowered. Findings are refs from `create_finding`, and `update_finding`
  whose `set` includes a `state=` entry, in campaign sessions. Sessions are
  listed only when new or changed since the last successful check-in that
  carried them, at most 4096 per check-in (roots and running sessions first);
  every session is sent again after a failed check-in, a campaign change, every
  5 minutes and after a restart. Endings and findings are listed until a
  check-in succeeds.
- A counted subagent's `subagent` call takes slot `s-<caller session>-<call id>`
  first (`PUT /plugin/slots/{slot}`); a refusal throws its reason at the model
  (including `no_cap` when the machine has no subagent cap set), an
  unreachable server throws too. A follow-up to a running subagent takes no new
  slot, and resuming a stopped one is refused. A slot is renewed by check-in and
  released when the child ends with nothing left to wake it, when the call fails,
  or after 60 s idle. A slot the server dropped (`gone_slots`) is taken again for a
  child that still runs.
- The plugin keeps the machine's subagent cap filled. When the current
  campaign's slots on this machine are below the machine's `subagents` limit
  (from `limits`), it sends the foreman a synthetic message to start more; an
  idle foreman is woken (`resume: true`) and told to continue, a running one
  gets it after its current step (`resume: false`). It does not nudge while a
  stop applies, the campaign is not running, the machine has no assignment,
  the server is unreachable, or no machine cap is set. The server rejects a
  fleet subagent cap with `400`; a stored one from an older server is ignored
  and dropped on save, and the plugin ignores one if it sees it. A machine with
  no cap set gets no assignment and a new slot answers `no_cap`; running
  subagents finish. It nudges at most once a minute; after 3
  failed nudges (no new subagent started) it gives up and reports
  `{"kind":"gave_up",...}` in check-in `warnings`. A new subagent resets the
  count; reaching the cap clears it.
- While a stop applies (any mode) campaign sessions cannot start subagents or claim
  board tasks; also with no campaign, one that is not running, or an unreachable
  server. Campaign sessions cannot create or prompt sessions, or create, update or
  resume automations. Nothing else is disabled. `warn` sends running counted
  sessions a wrap-up message with `resume: false` every 60 s; `soft` refuses only.
- `interrupt: true` latches every counted session first (the `context` hook throws
  and fails the turn before a model call), then interrupts each, kills their
  background shell process groups (`shell.created` pid, SIGTERM then SIGKILL after
  3 s) and releases their board claims; this repeats each round. A machine stop
  with cause `model` or `quota` latches and interrupts the same way but does not
  release claims: they stay until they expire, and the plugin does not renew
  them. The foreman is never latched or interrupted. A campaign that ended or
  was replaced stops its counted sessions the same way. When the stop is lifted
  the latch goes and the foreman is told to continue (`resume: true`). Board
  notices do not resume a latched session.
- Campaign sessions claim only tasks carrying the campaign's `task_label` (and are
  woken for those only); a task a campaign session creates gets the label added by
  the plugin, and hand-made or old tasks without it are not taken. A coordinator
  session may only create tasks: the plugin refuses claim, renew, release,
  complete, fail, block, unblock, reopen, assign and cancel from it.
- Offline: the last `limits` are kept and time and tokens are checked locally from
  the last successful check-in (a `warn` interrupt follows its grace time);
  `auto_accept` is treated as off. A stop or campaign from the last answer still
  applies. A restart loads the state before the first hook runs.

`ctx.options._campaign` seams used by tests: `manual`, `intervalMs`, `now`,
`zbVersion`, `onStart(api)`.

## Tests

`bun test` in this directory (CI runs it in the `web` job). `test/board/` and
the memory tests' board fixture run the board server of
`deploy/zb-serve/board/`: run `npm ci` there first. `test/memory/fake.ts` is a
stand-in optmem v0.1.1 HTTP server (roles, named stores, ETag, due and summary)
for the plugin memory tests.
`test/harness.ts` is the fake OpenCode context plus the fake ZuBug MCP
endpoint: hooks are callable, `synthetic` records injections, and the MCP
transport answers the handshake and any tool a test registers, so nothing
sleeps and no server is needed. `test/e2e.test.ts` drives both channels in one
scenario (presence push and event injection). `test/campaign/` drives the campaign rules against a
fake `/plugin/*` server (and the board server for label filtering, released claims
and wakes). Fixtures are created under the
repository `.scratch/` (gitignored) and removed after each test; heartbeat and
poller tests use Bun's fake timers.
