# Hunter workspace example

A minimal ZuBug plugin setup for a hunter workspace. Copy the
`.opencode/zubug/` directory into the workspace, then finish the two steps
below.

## Where things go

```text
<workspace>/
├── .opencode/
│   ├── plugins/
│   │   └── zubug/          # this package; ./install.sh links it from
│   │                      # <store>/configs/current/plugins/zubug
│   └── zubug/
│       ├── .gitignore     # ignores the token
│       ├── config.env     # server URL (and optionally the token)
│       └── token          # 0600, never committed: the bearer token
└── ...
```

OpenCode v2 discovers directory plugins by path: every directory under
`.opencode/plugins/` is loaded, so `zubug/` needs no `opencode.json` entry.
`./install.sh` already links the whole plugins directory from the store
release; a standalone workspace copies this package to
`.opencode/plugins/zubug/` instead.

The plugin reads `.opencode/zubug/` from the project root: the session
directory canonicalized through `git rev-parse --git-common-dir` (for a
non-git workspace, the directory itself). A config in a subdirectory of the
workspace is not read. Set `ZUBUG_PROJECT_CONFIG_DIR` to override the project
config directory (absolute, `~` via `HOME`, or relative to the project
directory).

## Identity

With a server configured a session is called `<role>-<8 hex>`. To set the role:

```bash
export ZB_AGENT_ID=hunter
```

Set it in the shell or agent environment that starts OpenCode. Without it the
role is the session's agent.

## Connection

A machine with a `zb mcp proxy` entry and `zb auth login` needs nothing here
(see the [plugin README](../../README.md#configuration)). To set the server
yourself:

`.opencode/zubug/config.env`:

```bash
ZUBUG_SERVER_URL=http://zubug.example.test:8787/mcp
```

`ZUBUG_SERVER_URL` and `ZUBUG_TOKEN` also come from the environment
(highest precedence), `plugin.json` (`url`, `token`, `tokenFile`) or
`config.env`; the token file is the last fallback. The full precedence table
is in the [plugin README](../../README.md).

For the token, prefer the file:

```bash
cp .opencode/zubug/token.example .opencode/zubug/token
# put the real token in it, then:
chmod 600 .opencode/zubug/token
```

or export `ZUBUG_TOKEN`. Replace the `example.test` host and the placeholder
token with real values; never commit either.

## Check it

Call the `zubug_whoami` tool in a session: it shows the bound agent, the
project key, the server URL with its source and whether a token is configured
(never the token). Then send a prompt: the server's agent list should show the
agent busy, and a claim warning should arrive as a `<zubug ...>` notice.
