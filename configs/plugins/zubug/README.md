# opencode-zubug

OpenCode v2 plugin that binds each session to a ZuBug agent identity, discovers
the ZuBug connection configuration, keeps the plugin state in OpenCode storage,
and reports each session's presence to the ZuBug server. Issue #226 added the
core; #227 adds the heartbeat; #228 adds the addressed-event poller, which
injects claim-expiry and control notices into the session under a wake budget
(at most 10 wakes between two user prompts).

The package is a directory plugin under `.opencode/plugins/zubug/`: `index.ts`
is the shim OpenCode discovers and `src/server.ts` is the plugin itself. It
imports the SDK for types only (erased at runtime), so it loads and tests with
no `node_modules`.

## Identity

- `ZB_AGENT_ID` (the same agent id the `zb` CLI uses for lane claims), trimmed,
  when set and non-empty.
- Otherwise a session-derived name: `opencode-` plus the first 8 hex characters
  of SHA-256 of the session id. It is deterministic, distinct per session, and
  carries no path, user or machine text.

The identity is bound once per session and persisted, so later starts of the
same session keep it even if the environment changes.

The project key is the session directory canonicalized through
`git rev-parse --git-common-dir`, so every worktree of one repository shares a
key. A directory git cannot resolve is used as given.

## Configuration

Project files live in `<project>/.opencode/zubug/`. There is no default
server: unconfigured means "not configured", never a baked-in host.

Precedence, highest first:

| Setting | 1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Server URL | `ZUBUG_SERVER_URL` env | `plugin.json` `url` | `config.env` `ZUBUG_SERVER_URL` | - |
| Token | `ZUBUG_TOKEN` env | `plugin.json` `token` | `config.env` `ZUBUG_TOKEN` | token file |
| Token file | `ZUBUG_TOKEN_FILE` env | `plugin.json` `tokenFile` | `config.env` `ZUBUG_TOKEN_FILE` | `<project>/.opencode/zubug/token` |

`plugin.json` is a JSON object, `config.env` is `KEY=VALUE` lines (comments
ignored, surrounding quotes stripped). The token file is read and trimmed; a
missing, unreadable or blank file means no token. An explicitly named token
file never falls back to the default one. The token file is a secret: keep it
mode 0600 and gitignored (it lives under `<project>/.opencode/zubug/`).

## Presence heartbeat

While a session is bound, the plugin calls the `agent_status` MCP tool over
the configured server's `POST /mcp` endpoint (bearer token, `Mcp-Session-Id`
from `initialize`, `zb_api.protocol` 1) with `agent`, `machine`, `session` and
`state`. There is one row per agent: parent and subagent sessions of one agent
aggregate (busy if any of them is busy), and `session` is the first session
seen for that agent, so the row never flaps between them. Sessions nobody bound
to an identity are not reported.

- `busy` - a `prompt` or `context` session hook, or a `session.execution.started`
  event, says a turn is running.
- `idle` - `experimental.idle`, `session.idle`, or an execution that succeeded,
  failed or was interrupted says the turn finished. The idle hook alone is not
  enough: it does not run after an interruption, a failure or control-only work.
- `paused` - reserved for the pause command (#228). The heartbeat exposes the
  state seam (`setState`), and a pause holds until it is cleared.

The machine is `HOSTNAME` when set, otherwise the kernel host name - the same
order the `zb` CLI uses. Lanes are omitted: the plugin holds no claim, and the
server keeps stored fields a report leaves out (lane auto-heartbeat is #231).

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
{ "sessions": { "<session id>": { "agent": "...", "project": "...", "cursor": null, "wakes": 0 } } }
```

`cursor` is the event cursor (unused until polling lands) and `wakes` is the
wake budget since the last user prompt: a prompt resets it to 0 and the cursor
survives. Malformed stored entries are dropped on load, and a failing storage
leaves the plugin working in memory. Presence state itself is runtime only and
is not persisted.

## Tools

- `zubug_whoami` - shows the session's agent, project, server URL with its
  source, and whether a token is configured. The token is never shown.

## Tests

`bun test` in this directory. Fixtures are created under the repository
`.scratch/` (gitignored) and removed after each test. Heartbeat tests use
Bun's fake timers and a fake MCP transport, so nothing sleeps and no server is
needed.
