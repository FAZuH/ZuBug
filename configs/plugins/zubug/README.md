# opencode-zubug

OpenCode v2 plugin that binds each session to a ZuBug agent identity, discovers
the ZuBug connection configuration, keeps the plugin state in OpenCode storage,
and adds the ZuBug board tools. Issue #226 added the core, #301 the board tools.

The package is a directory plugin under `.opencode/plugins/zubug/`: `index.ts`
is the shim OpenCode discovers and `src/server.ts` is the plugin itself. It
imports the SDK for types only (erased at runtime), so it loads and tests with
no `node_modules`.

## Identity

With a server configured, a session is called `<role>-<8 hex of SHA-256 of its
session id>` on the board. The role is `ZB_AGENT_ID`, else the session's agent,
else `agent`.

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

## State

`ctx.storage` key `zubug.state.v1`:

```json
{
  "sessions": { "<session id>": { "agent": "...", "project": "...", "last_active": 0 } }
}
```

`sessions` is the per-session identity binding. Malformed stored entries are
dropped on load, and a failing storage leaves the plugin working in memory.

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
They wake a session at most 10 times between two prompts.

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

## Tests

`bun test` in this directory (CI runs it in the `web` job). `test/board/` runs
the board server of `deploy/zb-serve/board/`: run `npm ci` there first.
`test/harness.ts` is the fake OpenCode context plus the fake ZuBug MCP
endpoint: hooks are callable, `synthetic` records injections, and the MCP
transport answers the handshake and any tool a test registers, so nothing
sleeps and no server is needed. Fixtures are created under the
repository `.scratch/` (gitignored) and removed after each test.
