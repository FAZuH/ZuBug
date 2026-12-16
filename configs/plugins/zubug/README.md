# opencode-zubug

OpenCode v2 plugin that binds each session to a ZuBug agent identity, discovers
the ZuBug connection configuration, and keeps the plugin state in OpenCode
storage. This is the first slice (issue #226): it adds no server calls and no
notice injection yet.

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

## State

`ctx.storage` key `zubug.state.v1`:

```json
{ "sessions": { "<session id>": { "agent": "...", "project": "...", "cursor": null, "wakes": 0 } } }
```

`cursor` is the event cursor (unused until polling lands) and `wakes` is the
wake budget since the last user prompt: a prompt resets it to 0 and the cursor
survives. Malformed stored entries are dropped on load, and a failing storage
leaves the plugin working in memory.

## Tools

- `zubug_whoami` - shows the session's agent, project, server URL with its
  source, and whether a token is configured. The token is never shown.

## Tests

`bun test` in this directory. Fixtures are created under the repository
`.scratch/` (gitignored) and removed after each test.
