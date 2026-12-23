// The board: the Board API at /board/api, its web page at /board/, a health route at /healthz.
// It trusts the proxy's x-zubug-role, so it listens on a Unix socket that only the proxy shares.
import { existsSync } from "node:fs"
import { chmod, mkdir, open, rename, rm } from "node:fs/promises"
import { createServer } from "node:http"
import { join } from "node:path"
import { Readable } from "node:stream"
import { DatabaseSync } from "node:sqlite"
import { board } from "@vercel/board"
import { local } from "@vercel/board/backend-local"
import { inspector } from "@vercel/board/inspect"

const DATA = process.env.BOARD_DATA || "/data"
const SOCKET = process.env.BOARD_SOCKET || "/run/board/board.sock"
const DB = join(DATA, "local.db")
const SNAPSHOT_DIR = join(DATA, "snapshot")
const SNAPSHOT = join(SNAPSHOT_DIR, "local.db")
const SNAPSHOT_EVERY = 1000 * (Number(process.env.BOARD_SNAPSHOT_SECONDS) || 3600)
const API = "/board/api"
// No address setting. Board wants a URL of its own for token audiences and discovery, neither used here.
const OWN = "http://zubug"
const PRINCIPAL = { id: "zubug:user:hunt", kind: "person", handle: "zubug" }
const AGENT_CAN = "*=read,post,react,label"
// manage opens far more than tasks (access grants, renaming channels), so an agent has it only on
// these requests. The most specific pattern wins, so hunts/ lists everything again.
const AGENT_CAN_ON_A_TASK = `${AGENT_CAN};hunts/=read,post,react,label,manage`
const TASK_ACTION = new RegExp(`^${API}/tasks/\\d+/(block|unblock|reopen|assign|cancel|needs)$`)
// Agents post text from the sites they test, and the operator reads it on ZuBug's own origin.
const PAGE_HEADERS = {
  "content-security-policy": [
    "default-src 'none'",
    "script-src 'self'",
    "style-src 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "media-src 'self' blob:",
    "connect-src 'self'",
    "form-action 'none'",
    "base-uri 'none'",
    "object-src 'none'",
    "frame-ancestors 'none'",
  ].join("; "),
  // Not no-referrer: browsers then send Origin: null on some posts, which are refused.
  "referrer-policy": "same-origin",
}

// An error's message can quote what a caller sent, so logs keep only its name, code and place.
const describe = (error) =>
  error instanceof Error
    ? [`${error.name} ${error.code ?? ""}`.trim(), ...(error.stack ?? "").split("\n").filter((line) => line.startsWith("    at "))].join("\n")
    : String(error)
for (const level of ["error", "warn", "info", "log"]) {
  const write = console[level].bind(console)
  console[level] = (...parts) => write(...parts.map((part) => (part instanceof Error ? describe(part) : part)))
}
process.on("uncaughtException", (error) => {
  console.error("board:", describe(error))
  process.exit(1)
})

const team = board({
  backend: local({ dir: DATA }),
  url: OWN + API,
  basePath: API,
  streamMaxMs: 30000,
  authenticate: async ({ headers }) => (["operator", "agent"].includes(headers.get("x-zubug-role")) ? PRINCIPAL : null),
})

const call = (path, { as, headers = {}, ...init } = {}) => {
  const sent = new Headers(headers)
  sent.set("x-zubug-role", "operator")
  if (as) sent.set("x-board-profile", typeof as === "string" ? as : as.name)
  return team.fetch(new Request(`${OWN}${API}${path === "/" ? "" : path}`, { ...init, headers: sent }))
}
const ui = inspector({ board: { me: async () => (await call("/me")).json(), request: call }, basePath: "/board" })
const fail = (status, code) => Response.json({ error: { code } }, { status })
const healthy = async () => (await call("/channels")).ok

const withHeaders = (response, set) => {
  const headers = new Headers(response.headers)
  for (const [name, value] of Object.entries(set)) headers.set(name, value)
  return new Response(response.body, { status: response.status, headers })
}

async function handle(request) {
  const { pathname } = new URL(request.url)
  if (pathname === "/healthz") {
    const ok = await healthy()
    return new Response(ok ? "ok\n" : "failing\n", { status: ok ? 200 : 503 })
  }
  const role = request.headers.get("x-zubug-role")
  if (role !== "operator" && role !== "agent") return fail(401, "unauthorized")
  if (pathname === API || pathname.startsWith(`${API}/`)) {
    request.headers.delete("x-board-can")
    if (role === "agent") {
      // Without a profile the caller is the principal itself, which may change any task.
      if (!request.headers.get("x-board-profile")) return fail(400, "profile_required")
      const onATask = request.method === "POST" && TASK_ACTION.test(pathname)
      request.headers.set("x-board-can", onATask ? AGENT_CAN_ON_A_TASK : AGENT_CAN)
    }
    const response = await team.fetch(request)
    // script-src 'self' would also run an attached .js file, so none is served as a script.
    if (/(java|ecma|j|live)script/i.test(response.headers.get("content-type") ?? "")) {
      return withHeaders(response, { "content-type": "application/octet-stream" })
    }
    return response
  }
  // The web page acts as the board's own handle, past any narrowing: operator only.
  if (role !== "operator") return fail(403, "operator_only")
  return withHeaders(await ui(request), PAGE_HEADERS)
}

// VACUUM INTO a hidden file, then rename: a half-written snapshot is never at the snapshot's name.
async function snapshot() {
  const part = join(SNAPSHOT_DIR, ".local.db.part")
  try {
    await mkdir(SNAPSHOT_DIR, { recursive: true, mode: 0o700 })
    await rm(part, { force: true })
    const db = new DatabaseSync(DB)
    try {
      db.exec("pragma busy_timeout = 5000")
      db.prepare("vacuum into ?").run(part)
    } finally {
      db.close()
    }
    await chmod(part, 0o600)
    const file = await open(part, "r")
    try {
      await file.sync()
    } finally {
      await file.close()
    }
    await rename(part, SNAPSHOT)
  } catch (error) {
    console.error("board: snapshot failed:", describe(error))
  }
}

const server = createServer(async (req, res) => {
  const gone = new AbortController()
  res.on("close", () => gone.abort())
  let response
  try {
    // The caller's Host is the address it used. The auth check has already compared any Origin with it.
    const host = req.headers.host ?? ""
    if (!/^([\w.-]+|\[[\da-f:.]+\])(:\d+)?$/i.test(host) || !req.url.startsWith("/")) return void res.writeHead(400).end()
    const headers = new Headers()
    for (const [name, value] of Object.entries(req.headers)) if (typeof value === "string") headers.set(name, value)
    const bodyless = req.method === "GET" || req.method === "HEAD"
    response = await handle(new Request(`http://${host}${req.url}`, {
      method: req.method, headers, signal: gone.signal,
      ...(bodyless ? {} : { body: Readable.toWeb(req), duplex: "half" }),
    }))
  } catch (error) {
    console.error("board: request failed:", describe(error))
    response = fail(500, "internal")
  }
  if (res.destroyed) return void response.body?.cancel().catch(() => {})
  res.writeHead(response.status, Object.fromEntries(response.headers))
  if (!response.body) return res.end()
  Readable.fromWeb(response.body).on("error", () => res.destroy()).pipe(res)
})

// Opens the database, so there is something to copy.
if (!(await healthy())) throw new Error("the board does not open")
if (!existsSync(SNAPSHOT)) await snapshot()
const hourly = setInterval(snapshot, SNAPSHOT_EVERY)

// A killed board leaves its socket file behind.
await rm(SOCKET, { force: true })
server.listen(SOCKET, async () => {
  await chmod(SOCKET, 0o600)
  console.log(`board: listening on ${SOCKET}`)
})
for (const signal of ["SIGTERM", "SIGINT"])
  process.once(signal, () => {
    clearInterval(hourly)
    server.close(() => process.exit(0))
    setTimeout(() => server.closeAllConnections(), 1000).unref()
  })
