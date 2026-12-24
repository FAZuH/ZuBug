// The board as it ships (deploy/zb-serve/board/server.mjs), behind a stand-in for
// the proxy and `zb serve`: it checks the token, sends the role header, and
// answers /mcp. Needs `npm ci` in deploy/zb-serve/board.
import { spawn, type ChildProcess } from "node:child_process"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { fakeMcp, registerCleanup, scratchDir, scratchRepo, setupPlugin, ToolError, type FakeMcp, type HarnessOptions } from "../harness.ts"

export const TOKEN = "board-token-000111222"
const SERVER = join(import.meta.dir, "../../../../../deploy/zb-serve/board/server.mjs")

export const HUNT = "2026-12-20-Web.test"
export const CHANNEL = "hunts/2026-12-20-web-test"

export interface Request {
  method: string
  path: string
  profile: string
  authorization: string
}

export async function until<T>(what: string, check: () => T | Promise<T>, ms = 4000): Promise<NonNullable<T>> {
  const end = performance.now() + ms
  for (;;) {
    const value = await check()
    if (value) return value as NonNullable<T>
    if (performance.now() > end) throw new Error(`timed out waiting for ${what}`)
    await Bun.sleep(10)
  }
}

export async function startBoard() {
  const dir = scratchDir("board")
  // The socket path is relative: a Unix socket path has about 100 characters.
  const child: ChildProcess = spawn("node", [SERVER], {
    cwd: dir,
    env: { PATH: process.env.PATH!, BOARD_DATA: dir, BOARD_SOCKET: "b.sock" },
    stdio: ["ignore", "pipe", "pipe"],
  })
  const output: string[] = []
  child.stderr!.on("data", (chunk) => output.push(String(chunk)))
  await new Promise<void>((resolve, reject) => {
    child.stdout!.on("data", (chunk) => String(chunk).includes("listening") && resolve())
    child.once("exit", () => reject(new Error(`the board did not start: ${output.join("")}`)))
  })
  registerCleanup(
    () =>
      new Promise<void>((resolve) => {
        if (child.exitCode !== null) return resolve()
        child.once("exit", () => resolve())
        child.kill("SIGKILL")
      }),
  )
  const socket = `${dir}/b.sock`
  const short = process.cwd()
  const unix = socket.startsWith(`${short}/`) ? socket.slice(short.length + 1) : socket
  return { unix }
}

export type BoardServer = Awaited<ReturnType<typeof startBoard>>

export function fakeZb(): FakeMcp {
  const zb = fakeMcp()
  zb.onTool("get_record", ({ kind, ref }) => {
    if (kind !== "hunt" || !HUNT.endsWith(String(ref))) throw new ToolError(`hunt not found: ${ref}`)
    return { id: "Web.test", date: "2026-12-20", program: "example/acme" }
  })
  return zb
}

/** One `zb serve` address: its own URL, so a plugin on it has its own state. */
export function startProxy(board: BoardServer, zb: FakeMcp = fakeZb()) {
  const requests: Request[] = []
  const mode = { board: "up" as "up" | "none" | "down", failing: undefined as RegExp | undefined, before: undefined as ((method: string, path: string, profile: string) => Promise<void>) | undefined }
  const server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    async fetch(request) {
      const url = new URL(request.url)
      if (url.pathname === "/mcp") {
        const headers = Object.fromEntries(request.headers)
        return zb.fetch(request.url, { method: "POST", headers, body: await request.text() }) as Promise<Response>
      }
      requests.push({ method: request.method, path: url.pathname.replace("/board/api", "") + url.search, profile: request.headers.get("x-board-profile") ?? "", authorization: request.headers.get("authorization") ?? "" })
      // A `zb serve` without a board answers with the web app's page.
      if (mode.board === "none") return new Response("<!doctype html><title>ZuBug</title>", { headers: { "content-type": "text/html" } })
      if (mode.failing?.test(`${request.method} ${url.pathname}`)) return Response.json({ error: { code: "internal", message: "made to fail" } }, { status: 500 })
      if (mode.board === "down") return new Response("<html>bad gateway</html>", { status: 502 })
      if (request.headers.get("authorization") !== `Bearer ${TOKEN}`) return Response.json({ error: { code: "unauthorized" } }, { status: 401 })
      await mode.before?.(request.method, url.pathname.replace("/board/api", ""), request.headers.get("x-board-profile") ?? "")
      const headers = new Headers(request.headers)
      headers.delete("authorization")
      headers.set("x-zubug-role", "agent")
      return fetch(request.url, {
        method: request.method,
        headers,
        body: request.method === "GET" ? undefined : await request.arrayBuffer(),
        unix: board.unix,
      } as RequestInit)
    },
  })
  registerCleanup(() => server.stop(true))
  const origin = `http://127.0.0.1:${server.port}`
  return { origin, requests, mode, zb }
}

export type Proxy = ReturnType<typeof startProxy>

export interface AgentOptions {
  sessions?: HarnessOptions["sessions"]
  env?: Record<string, string | undefined>
  token?: string
  events?: boolean
  /** Added to the plugin's clock, in ms. */
  skew?: { ms: number }
  storage?: HarnessOptions["storage"]
  project?: string
  failingTransform?: number
  sessionGetFails?: boolean
}

/** One OpenCode process's worth of the plugin, against `proxy`. */
export async function startPlugin(proxy: Proxy, options: AgentOptions = {}) {
  const project = options.project ?? scratchRepo()
  mkdirSync(join(project, ".opencode/zubug"), { recursive: true })
  writeFileSync(
    join(project, ".opencode/zubug/plugin.json"),
    JSON.stringify({ url: `${proxy.origin}/mcp`, token: options.token ?? TOKEN }),
  )
  const sessions = options.sessions ?? new Map<string, { agent?: string; parentID?: string }>()
  const errors: string[] = []
  const plugin = await setupPlugin({
    sessionDirectory: project,
    sessions,
    storage: options.storage,
    events: options.events,
    failingTransform: options.failingTransform,
    sessionGetFails: options.sessionGetFails,
    env: { ZUBUG_BOARD: "1", HOSTNAME: "box-a", ...options.env },
    options: {
      _board: { pollMs: 20, retryMs: 0, now: () => Date.now() + (options.skew?.ms ?? 0) },
      _log: (error: unknown) => errors.push(String(error)),
    },
  })

  const call = async (sessionID: string, name: string, input: Record<string, unknown>): Promise<string> => {
    const tool = plugin.tools.get(name)
    if (!tool) throw new Error(`no tool ${name}`)
    return (await tool.execute(input, { sessionID })).content!
  }
  /** Notices a session got, as one string each. */
  const told = (sessionID: string) =>
    plugin.syntheticCalls
      .filter((call) => call.sessionID === sessionID)
      .map((call) => ({ description: String(call.description), text: String(call.text), resume: call.resume as boolean }))
  const notice = (sessionID: string, pattern: RegExp) =>
    until(`a notice ${pattern} to ${sessionID}`, () => told(sessionID).find((one) => pattern.test(`${one.description}\n${one.text}`)))
  /** The board name of a session: what its first tool call gave it. */
  const nameOf = async (sessionID: string): Promise<string> => {
    await call(sessionID, "zboard_inbox", {})
    return (await plugin.callTool("zubug_whoami", sessionID)).metadata!.agent as string
  }
  const task = (sessionID: string, input: Record<string, unknown>) => call(sessionID, "zboard_task", input)
  const create = async (sessionID: string, input: Record<string, unknown> = {}): Promise<string> => {
    const answer = await task(sessionID, { action: "create", hunt: HUNT, kind: "poc-video", text: "Record the proof\n\nDetails.", ...input })
    return /#(\d+)/.exec(answer)![1]!
  }
  return { ...plugin, project, sessions, errors, call, told, notice, nameOf, task, create }
}

export type Plugin = Awaited<ReturnType<typeof startPlugin>>

/** What the board holds, read the way another agent would. */
export async function onBoard(board: BoardServer, path: string, as = "observer") {
  const response = await fetch(`http://board/board/api${path}`, {
    headers: { "x-zubug-role": "agent", "x-board-profile": as },
    unix: board.unix,
  } as RequestInit)
  return (await response.json()) as any
}

export const taskOf = async (board: BoardServer, id: string) => (await onBoard(board, `/messages/${id}?limit=100`))
