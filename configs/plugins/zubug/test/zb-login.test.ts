// With no settings of its own the plugin uses the workspace's `zb mcp proxy`
// entry and `zb auth login`. Both files are shaped as zb writes them.
import { afterEach, expect, test } from "bun:test"
import { chmodSync, mkdirSync, symlinkSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { discoverConnection } from "../src/config.ts"
import { cleanupAll, run, scratchDir, setupPlugin } from "./harness.ts"

const servers: Array<{ stop: (force: boolean) => unknown }> = []
afterEach(async () => {
  await cleanupAll()
  for (const server of servers.splice(0)) server.stop(true)
})

const ORIGIN = "http://zb.example.test:18780"
const HTTPS_ORIGIN = "https://zb.example.test:18780"
const SAVED = { [ORIGIN]: "saved-token" }

function proxyEntry(url: string, more: Record<string, unknown> = {}) {
  return {
    type: "local",
    command: ["/opt/zb/bin/zb", "mcp", "proxy", "--url", url],
    timeout: { execution: 180000 },
    ...more,
  }
}

function write(path: string, text: string, mode = 0o600): void {
  mkdirSync(dirname(path), { recursive: true })
  writeFileSync(path, text)
  chmodSync(path, mode)
}

function credentials(tokens: Record<string, string>): string {
  const entries = Object.entries(tokens).map(([url, token]) => [url, { token, saved_at: "2026-12-20T00:00:00Z" }])
  return JSON.stringify({ version: 1, servers: Object.fromEntries(entries) })
}

interface Setup {
  entries?: Record<string, unknown> | string
  saved?: Record<string, string> | string
  mode?: number
}

/** A workspace and a HOME. */
function machine({ entries = { "zb-0123abcd": proxyEntry(`${ORIGIN}/mcp?toolsets=default`) }, saved = SAVED, mode }: Setup = {}) {
  const dir = scratchDir("zb-login")
  const home = join(dir, "home")
  const file = join(home, ".config/zubug/credentials.json")
  write(
    join(dir, ".opencode/opencode.json"),
    typeof entries === "string" ? entries : JSON.stringify({ mcp: { servers: entries } }),
  )
  write(file, typeof saved === "string" ? saved : credentials(saved), mode)
  const find = (env: Record<string, string> = {}) => discoverConnection({ projectDir: dir, env: { HOME: home, ...env } })
  return { dir, home, file, find }
}

test("the proxy entry and the saved login configure the plugin", () => {
  const { file, find } = machine()
  expect(find()).toEqual({
    url: `${ORIGIN}/mcp`,
    urlSource: "zb proxy entry",
    token: "saved-token",
    tokenSource: "zb login",
    tokenFile: file,
  })
})

test("of several saved logins, only the one for the entry's origin is used", () => {
  const { find } = machine({
    saved: {
      "http://other.example.test:18780": "other-host",
      "http://zb.example.test:80": "other-port",
      "https://zb.example.test:18780": "other-scheme",
      ...SAVED,
    },
  })
  expect(find().token).toBe("saved-token")
})

test.each([
  ["another host", { "http://other.example.test:18780": "t" }],
  ["another port", { "http://zb.example.test:80": "t" }],
  ["another scheme", { "https://zb.example.test:18780": "t" }],
  ["nothing", {}],
])("a login saved for %s gives nothing", (_name, saved) => {
  expect(machine({ saved }).find()).toEqual({})
})

test("an origin is normalised as zb does it", () => {
  const entries = { zb: proxyEntry("HTTP://ZB.Example.Test/mcp") }
  const config = machine({ entries, saved: { "http://zb.example.test:80": "default-port" } }).find()
  expect(config).toMatchObject({ url: "http://zb.example.test/mcp", token: "default-port" })
  const six = { zb: proxyEntry("http://[::1]:9") }
  expect(machine({ entries: six, saved: { "http://[::1]:9": "v6" } }).find()).toMatchObject({
    url: "http://[::1]:9/mcp",
    token: "v6",
  })
})

test("an https proxy entry and its saved https login configure the plugin", () => {
  const { file, find } = machine({
    entries: { "zb-0123abcd": proxyEntry(`${HTTPS_ORIGIN}/mcp?toolsets=default`) },
    saved: { [HTTPS_ORIGIN]: "https-token", [ORIGIN]: "http-token" },
  })
  expect(find()).toEqual({
    url: `${HTTPS_ORIGIN}/mcp`,
    urlSource: "zb proxy entry",
    token: "https-token",
    tokenSource: "zb login",
    tokenFile: file,
  })
})

test("an https proxy entry does not use the http login for the same host and port", () => {
  const { find } = machine({
    entries: { "zb-0123abcd": proxyEntry(`${HTTPS_ORIGIN}/mcp`) },
    saved: { [ORIGIN]: "http-token" },
  })
  expect(find()).toEqual({})
})

test("an https origin is normalised as zb does it", () => {
  const entries = { zb: proxyEntry("HTTPS://ZB.Example.Test/mcp") }
  const config = machine({
    entries,
    saved: { "https://zb.example.test:443": "https-default" },
  }).find()
  expect(config).toMatchObject({
    url: "https://zb.example.test/mcp",
    token: "https-default",
  })
})

test.each([
  "http://user@zb.example.test:18780/mcp",
  "http://zb.example.test:18780\\@evil.example.test/mcp",
  "http://zb.example.test\\evil:18780/mcp",
  "ftp://zb.example.test:18780",
  "not a url",
])("an entry with the address %s is not used", (url) => {
  expect(machine({ entries: { zb: proxyEntry(url) } }).find()).toEqual({})
})

test.each([
  ["no zb entry", {}],
  ["a local zb entry", { "zb-0123abcd": { type: "local", command: ["/opt/zb/bin/zb", "mcp"] } }],
  ["somebody else's server", { notes: proxyEntry(`${ORIGIN}/mcp`) }],
  ["a disabled entry", { zb: proxyEntry(`${ORIGIN}/mcp`, { disabled: true }) }],
  ["two servers", { zb: proxyEntry(`${ORIGIN}/mcp`), "zb-0123abcd": proxyEntry("http://two.example.test:1/mcp") }],
])("%s leaves the plugin unconfigured", (_name, entries) => {
  expect(machine({ entries, saved: { ...SAVED, "http://two.example.test:1": "two" } }).find()).toEqual({})
})

test.each([
  ["a broken opencode.json", { entries: "{" }],
  ["a list for opencode.json", { entries: "[]" }],
  ["a broken credentials file", { saved: "{" }],
  ["another credentials version", { saved: JSON.stringify({ version: 2, servers: { [ORIGIN]: { token: "t" } } }) }],
  ["an entry without a token", { saved: JSON.stringify({ version: 1, servers: { [ORIGIN]: {} } }) }],
  ["a token with a line break", { saved: { [ORIGIN]: "a\nb" } }],
  ["credentials others can read", { mode: 0o644 }],
])("%s leaves the plugin unconfigured", (_name, setup: Setup) => {
  expect(machine(setup).find()).toEqual({})
})

test("a symlinked credentials file is not read", () => {
  const { home, find } = machine()
  const real = join(home, "real.json")
  write(real, credentials(SAVED))
  const link = join(home, "linked/zubug/credentials.json")
  mkdirSync(dirname(link), { recursive: true })
  symlinkSync(real, link)
  expect(find({ XDG_CONFIG_HOME: join(home, "linked") })).toEqual({})
})

test("the credentials are looked for where zb looks", () => {
  const { home, find } = machine()
  write(join(home, "xdg/zubug/credentials.json"), credentials({ [ORIGIN]: "xdg" }))
  write(join(home, "own/credentials.json"), credentials({ [ORIGIN]: "own" }))
  expect(find({ XDG_CONFIG_HOME: join(home, "xdg") }).token).toBe("xdg")
  expect(find({ XDG_CONFIG_HOME: join(home, "xdg"), ZUBUG_CONFIG_DIR: "~/own" }).token).toBe("own")
  expect(find({ XDG_CONFIG_HOME: "  " }).token).toBe("saved-token")
})

test("an explicit server wins, and gets the login saved for it only", () => {
  const { find } = machine({ saved: { ...SAVED, "https://set.example.test:443": "set-login" } })
  expect(find({ ZUBUG_SERVER_URL: "https://set.example.test/mcp" })).toMatchObject({
    url: "https://set.example.test/mcp",
    urlSource: "env",
    token: "set-login",
    tokenSource: "zb login",
  })
  expect(find({ ZUBUG_SERVER_URL: "https://unknown.example.test" })).toEqual({
    url: "https://unknown.example.test",
    urlSource: "env",
  })
})

test("explicit settings win over the login", () => {
  const { find } = machine()
  expect(find({ ZUBUG_SERVER_URL: ORIGIN, ZUBUG_TOKEN: "mine" })).toMatchObject({ token: "mine", tokenSource: "env" })
})

test.each([
  ["ZUBUG_TOKEN", (_dir: string) => ({ ZUBUG_TOKEN: "mine" })],
  ["ZUBUG_TOKEN_FILE that is missing", (dir: string) => ({ ZUBUG_TOKEN_FILE: join(dir, "nope") })],
  [
    "a token file in the project",
    (dir: string) => {
      write(join(dir, ".opencode/zubug/token"), "mine\n")
      return {}
    },
  ],
])("%s is never paired with a discovered server", (_name, set) => {
  const { dir, find } = machine()
  const config = find(set(dir) as Record<string, string>)
  expect(config.url).toBeUndefined()
  expect(config.token).not.toBe("saved-token")
})

test("an explicit token file that is missing does not fall back to the login", () => {
  const { dir, find } = machine()
  const config = find({ ZUBUG_SERVER_URL: ORIGIN, ZUBUG_TOKEN_FILE: join(dir, "nope") })
  expect(config.token).toBeUndefined()
})

// ---- the token stays at its origin

function serve(handle: (request: Request) => Response) {
  const server = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch: handle })
  servers.push(server)
  return `http://127.0.0.1:${server.port}`
}

test("a redirect to another origin is not followed, so the token stays", async () => {
  const elsewhere: Array<string | null> = []
  const other = serve((request) => {
    elsewhere.push(request.headers.get("authorization"))
    return new Response("{}")
  })
  const asked: Array<string | null> = []
  const server = serve((request) => {
    asked.push(request.headers.get("authorization"))
    return new Response(null, { status: 307, headers: { location: other + new URL(request.url).pathname } })
  })
  const { dir, home } = machine({
    entries: { zb: proxyEntry(`${server}/mcp`) },
    saved: { [server]: "saved-token" },
  })
  // The plugin reads the project of the repository the session is in.
  run("git", ["-C", dir, "init", "-q"])
  const errors: string[] = []
  const plugin = await setupPlugin({
    sessionDirectory: dir,
    env: { HOME: home, XDG_CONFIG_HOME: undefined, ZUBUG_CONFIG_DIR: undefined },
    options: { _board: { retryMs: 0 }, _log: (error: unknown) => errors.push(String(error)) },
  })
  // The board and the zb MCP server.
  await plugin.tools.get("zboard_tasks")!.execute({}, { sessionID: "ses_one" }).catch((error) => errors.push(String(error)))
  await plugin.tools
    .get("zboard_task")!
    .execute({ action: "create", hunt: "h", kind: "k", text: "t" }, { sessionID: "ses_one" })
    .catch((error) => errors.push(String(error)))
  expect(asked).toContain("Bearer saved-token")
  expect(elsewhere).toEqual([])
  expect(errors.join("\n")).not.toContain("saved-token")
})

// Such a proxy is often an intercepting one on a hunting machine. zb uses none.
test("a saved login does not go through an HTTP proxy", async () => {
  const seen: Array<string | null> = []
  const proxy = serve((request) => {
    seen.push(request.headers.get("authorization"))
    return new Response("{}")
  })
  const { dir, home } = machine()
  run("git", ["-C", dir, "init", "-q"])
  const plugin = await setupPlugin({
    sessionDirectory: dir,
    env: { HOME: home, XDG_CONFIG_HOME: undefined, ZUBUG_CONFIG_DIR: undefined, HTTP_PROXY: proxy, NO_PROXY: undefined, no_proxy: undefined },
    options: { _board: { retryMs: 0 }, _log: () => {} },
  })
  await plugin.tools.get("zboard_tasks")!.execute({}, { sessionID: "ses_one" }).catch(() => {})
  await plugin.tools
    .get("zboard_task")!
    .execute({ action: "create", hunt: "h", kind: "k", text: "t" }, { sessionID: "ses_one" })
    .catch(() => {})
  expect(seen).toEqual([])
})
