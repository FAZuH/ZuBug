// The board as it ships (deploy/zb-serve/board/server.mjs), behind a stand-in for
// the proxy and `zb serve`: it checks the token, sends the role header, and
// answers /mcp. Needs `npm ci` in deploy/zb-serve/board.
import { setDefaultTimeout } from "bun:test"
import { spawn, type ChildProcess } from "node:child_process"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { fakeMcp, registerCleanup, scratchDir, scratchRepo, setupPlugin, ToolError, type FakeMcp, type HarnessOptions } from "../harness.ts"

// Each board case starts a real Node board (SQLite and snapshot) and polls it: a loaded
// runner can stretch that past Bun's 5 s default for the whole case, not just one wait.
// Bun's setDefaultTimeout applies only to the test file being loaded, and a cached
// import runs once in the first file, so every board-backed file calls this itself.
export function boardTimeout() {
  setDefaultTimeout(20_000)
}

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

export interface Times {
  claimMinutes: number
  claimWarnMinutes: number
  blockDays: number
  blockWarnHours: number
}

export async function until<T>(what: string, check: () => T | Promise<T>, ms = 10_000): Promise<NonNullable<T>> {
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
    child.once("error", (error) => reject(new Error(`the board did not start: ${error.message}${output.join("")}`)))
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
  const mode = {
    board: "up" as "up" | "none" | "down",
    failing: undefined as RegExp | undefined,
    before: undefined as ((method: string, path: string, profile: string) => Promise<void>) | undefined,
    /** Answer GET /zubug/settings with these four times; undefined forwards to the old server. */
    times: undefined as Times | undefined,
    /** Answer POST /tasks/:id/block-until as the step-5 server does, writing the labels. */
    blocks: false,
    /** Answer 404 for the ZuBug routes a server before step 5 did not have. */
    old: false,
    blockCalls: [] as Array<{ id: string; body: Record<string, unknown> }>,
    /** Answers /plugin/*, as a `zb serve` with campaigns does. */
    campaigns: undefined as ((request: globalThis.Request) => Promise<Response>) | undefined,
  }
  const aborted: string[] = []
  const server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    // The doorbell holds /events for up to 25 s; Bun's default idle timeout is 10 s.
    idleTimeout: 60,
    async fetch(request) {
      const url = new URL(request.url)
      request.signal.addEventListener("abort", () => aborted.push(url.pathname.replace("/board/api", "") + url.search), { once: true })
      if (url.pathname.startsWith("/plugin/"))
        return mode.campaigns ? mode.campaigns(request) : Response.json({ error: "not found" }, { status: 404 })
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
      if (mode.old && (url.pathname === "/board/api/zubug/settings" || /^\/board\/api\/tasks\/\d+\/block-until$/.test(url.pathname))) {
        return Response.json({ error: { code: "not_found", message: "no route" } }, { status: 404 })
      }
      if (url.pathname === "/board/api/zubug/settings" && mode.times !== undefined) return Response.json(mode.times)
      const block = mode.blocks ? /^\/board\/api\/tasks\/(\d+)\/block-until$/.exec(url.pathname) : null
      if (block) {
        if (request.method !== "POST") return Response.json({ error: { code: "method_not_allowed" } }, { status: 405 })
        const raw = await request.text()
        let body: Record<string, unknown> = {}
        try {
          if (raw.trim()) body = JSON.parse(raw) as Record<string, unknown>
        } catch {
          return Response.json({ error: { code: "invalid_request", message: "not JSON" } }, { status: 400 })
        }
        const id = block[1]!
        mode.blockCalls.push({ id, body })
        const hours = typeof body.hours === "number" ? body.hours : (mode.times?.blockDays ?? 3) * 24
        if (!Number.isInteger(hours) || hours < 1 || hours > 720)
          return Response.json({ error: { code: "invalid_request", message: "hours: 1 to 720" } }, { status: 400 })
        const start = Date.now()
        const until = new Date(start + hours * 3600_000).toISOString()
        const written = await fetch(`http://board/board/api/messages/${id}/labels`, {
          method: "POST",
          headers: { "content-type": "application/json", "x-zubug-role": "agent", "x-board-profile": "zubug-server" },
          body: JSON.stringify({ set: { "block-until": until, "blocked-at": new Date(start).toISOString() } }),
          unix: board.unix,
        } as RequestInit)
        if (!written.ok) return written
        await written.text()
        return Response.json({ until })
      }
      const headers = new Headers(request.headers)
      headers.delete("authorization")
      headers.set("x-zubug-role", "agent")
      const forwarded = await fetch(request.url, {
        method: request.method,
        headers,
        body: request.method === "GET" ? undefined : await request.arrayBuffer(),
        unix: board.unix,
      } as RequestInit)
      const blocked = mode.old && request.method === "POST" ? /^\/board\/api\/tasks\/(\d+)\/block$/.exec(url.pathname) : null
      if (blocked && forwarded.ok) {
        // An old server had no block end: it wrote neither block label when it blocked a task.
        const cleared = await fetch(`http://board/board/api/messages/${blocked[1]}/labels`, {
          method: "POST",
          headers: { "content-type": "application/json", "x-zubug-role": "agent", "x-board-profile": "zubug-server" },
          body: JSON.stringify({ unset: ["block-until", "blocked-at"] }),
          unix: board.unix,
        } as RequestInit)
        await cleared.text()
        if (!cleared.ok) return cleared
      }
      return forwarded
    },
  })
  registerCleanup(() => server.stop(true))
  const origin = `http://127.0.0.1:${server.port}`
  return { origin, requests, aborted, mode, zb }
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
  /** Pending permissions and question forms OpenCode already holds. */
  permissions?: HarnessOptions["permissions"]
  /** The machine takes campaign work; these are the plugin's `_campaign` seams. */
  campaign?: Record<string, unknown>
  /** The plugin's `_memory` test seams. */
  memory?: Record<string, unknown>
  /** Extra OpenCode context members, such as the agent domain. */
  context?: Record<string, unknown>
  /** Runs inside session.get, to see or delay a lookup. */
  onSessionGet?: HarnessOptions["onSessionGet"]
  /** The watcher's poll interval; 20 ms by default. */
  pollMs?: number
  /** The doorbell's test seams. */
  doorbell?: Record<string, unknown>
}

/** One OpenCode process's worth of the plugin, against `proxy`. */
export async function startPlugin(proxy: Proxy, options: AgentOptions = {}) {
  const project = options.project ?? scratchRepo()
  mkdirSync(join(project, ".opencode/zubug"), { recursive: true })
  writeFileSync(
    join(project, ".opencode/zubug/plugin.json"),
    JSON.stringify({
      url: `${proxy.origin}/mcp`,
      token: options.token ?? TOKEN,
      ...(options.campaign ? { campaigns: true } : {}),
    }),
  )
  if (options.campaign) writeFileSync(join(project, ".zubug"), JSON.stringify({ role: "workspace" }))
  const sessions = options.sessions ?? new Map<string, { agent?: string; parentID?: string }>()
  const errors: string[] = []
  const plugin = await setupPlugin({
    sessionDirectory: project,
    sessions,
    storage: options.storage,
    events: options.events,
    failingTransform: options.failingTransform,
    sessionGetFails: options.sessionGetFails,
    ...(options.onSessionGet ? { onSessionGet: options.onSessionGet } : {}),
    ...(options.permissions ? { permissions: options.permissions } : {}),
    context: options.context,
    env: { HOSTNAME: "box-a", ...options.env },
    ...(options.campaign ? { locationDirectory: project } : {}),
    options: {
      ...(options.campaign ? { _campaign: options.campaign } : {}),
      ...(options.memory ? { _memory: options.memory } : {}),
      _board: {
        pollMs: options.pollMs ?? 20,
        retryMs: 0,
        now: () => Date.now() + (options.skew?.ms ?? 0),
        ...(options.doorbell ? { doorbell: options.doorbell } : {}),
      },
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
  /** Parent claims `id`, then starts `childID` on it, as the subagent tool does. */
  const startChild = async (
    parentID: string,
    childID: string,
    id: string,
    callID = `call_${childID}`,
    lease?: number,
  ): Promise<void> => {
    await task(parentID, { action: "claim", id, ...(lease ? { lease } : {}) })
    const input = { agent: "hunter", prompt: `Take #${id}` }
    await plugin.executeBefore({ sessionID: parentID, tool: "subagent", input, id: callID })
    await plugin.executeAfter({
      sessionID: parentID,
      tool: "subagent",
      id: callID,
      input,
      status: "completed",
      result: { output: { sessionID: childID } },
    })
  }
  return { ...plugin, project, sessions, errors, call, told, notice, nameOf, task, create, startChild }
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

/** Writes labels as another agent, the way the server does. */
export async function setLabels(board: BoardServer, id: string, change: object): Promise<void> {
  const response = await fetch(`http://board/board/api/messages/${id}/labels`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-zubug-role": "agent", "x-board-profile": "zubug-server" },
    body: JSON.stringify(change),
    unix: board.unix,
  } as RequestInit)
  if (!response.ok) throw new Error(`labels ${response.status}: ${await response.text()}`)
  await response.text()
}

/** Blocks a task as the person on the web does: no `blocked-by` label. */
export async function webBlock(board: BoardServer, id: string, reason: string): Promise<void> {
  const response = await fetch(`http://board/board/api/tasks/${id}/block`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-zubug-role": "operator" },
    body: JSON.stringify({ reason }),
    unix: board.unix,
  } as RequestInit)
  if (!response.ok) throw new Error(`block ${response.status}: ${await response.text()}`)
  await response.text()
}
