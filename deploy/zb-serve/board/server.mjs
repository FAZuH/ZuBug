// The board: the Board API at /board/api, its web page at /board/, a health route at /healthz,
// ZuBug's own board times at /board/api/zubug/settings, and the end of a block.
// It trusts the proxy's x-zubug-role, so it listens on a Unix socket that only the proxy shares.
import { randomUUID } from "node:crypto"
import { existsSync } from "node:fs"
import { chmod, mkdir, open, readFile, rename, rm, writeFile } from "node:fs/promises"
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
// The board times. The person saves them; agents only read them.
const TIMES_FILE = join(DATA, "zubug-settings.json")
const TIMES_PATH = `${API}/zubug/settings`
// The end of each open block, in the server's own file: agents can edit labels, not this file. A due
// end stays in it until the task is marked and the reply posted.
const BLOCKS_FILE = join(DATA, "zubug-blocks.json")
const BLOCKS_PATH = new RegExp(`^${API}/tasks/(\\d+)/block-until/?$`)
const BLOCK_ACTION = new RegExp(`^${API}/tasks/(\\d+)/(block|unblock|reopen)/?$`)
const CHECK_EVERY = 1000 * (Number(process.env.BOARD_BLOCK_CHECK_SECONDS) || 60)
const CLOCK_FILE = process.env.BOARD_CLOCK_FILE || ""
const BLOCK_ENDED = "block-ended"
const HOUR = 3_600_000
const DAY = 24 * HOUR
// Each time's default, least and most.
const TIMES = {
  claimMinutes: [60, 10, 60],
  claimWarnMinutes: [20, 5, 30],
  blockDays: [3, 1, 30],
  blockWarnHours: [24, 1, 72],
}
// In seconds: what the library gives a claim that names no length, and the longest it takes.
const LEASE_DEFAULT = 900
const LEASE_MOST = 3600
// The requests that can start or extend a claim. The library ignores slashes at the end of a path.
const CLAIMS = new RegExp(`^${API}/tasks(/claim|/[^/]+/(?:claim|renew))?/*$`)
// No address setting. Board wants a URL of its own for token audiences and discovery, neither used here.
const OWN = "http://zubug"
const PRINCIPAL = { id: "zubug:user:hunt", kind: "person", handle: "zubug" }
const AGENT_CAN = "*=read,post,react,label"
// manage opens far more than tasks (access grants, renaming channels), so an agent has it only on
// these requests. The most specific pattern wins, so hunts/ lists everything again.
const AGENT_CAN_ON_A_TASK = `${AGENT_CAN};hunts/=read,post,react,label,manage`
const TASK_ACTION = new RegExp(`^${API}/tasks/\\d+/(block|unblock|block-until|reopen|assign|cancel|needs)$`)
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

const allowed = (name, value) => Number.isInteger(value) && value >= TIMES[name][1] && value <= TIMES[name][2]
// A time that is missing or out of range is its default, so no file lifts the claim's hour.
const timesOf = (saved) =>
  Object.fromEntries(Object.entries(TIMES).map(([name, [usual]]) => [name, allowed(name, saved?.[name]) ? saved[name] : usual]))

async function readTimes() {
  try {
    return timesOf(JSON.parse(await readFile(TIMES_FILE, "utf8")))
  } catch (error) {
    if (error.code !== "ENOENT") console.error("board: settings file ignored:", error.code ?? error.name)
    return timesOf()
  }
}

// Written beside, then renamed: a half-written file is never at the settings' name.
async function saveTimes(times) {
  const part = `${TIMES_FILE}.${randomUUID()}.part`
  try {
    await writeFile(part, `${JSON.stringify(times)}\n`, { mode: 0o600, flush: true })
    await rename(part, TIMES_FILE)
  } finally {
    await rm(part, { force: true })
  }
}

// Tests point the clock at a file and rewrite it: the server reads it whenever it needs the time.
async function now() {
  if (CLOCK_FILE) {
    try {
      const at = Date.parse((await readFile(CLOCK_FILE, "utf8")).trim())
      if (Number.isFinite(at)) return at
    } catch {
      // The real clock answers when the file cannot be read.
    }
  }
  return Date.now()
}

const isoAt = (ms) => new Date(ms).toISOString()
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value)

let blocksQueue = Promise.resolve()
// Changes to the block file run one at a time: a check, a block and an unblock never overwrite each
// other's read of it.
function withBlocks(work) {
  const run = blocksQueue.then(work, work)
  blocksQueue = run.then(() => {}, () => {})
  return run
}

async function readBlocks() {
  try {
    const saved = JSON.parse(await readFile(BLOCKS_FILE, "utf8"))
    if (!isObject(saved)) return {}
    const blocks = {}
    for (const [id, entry] of Object.entries(saved)) {
      if (!isObject(entry) || !Number.isFinite(Date.parse(entry.until))) continue
      const until = isoAt(Date.parse(entry.until))
      const started = Date.parse(entry.blockedAt)
      blocks[id] = {
        until,
        blockedAt: Number.isFinite(started) ? isoAt(started) : until,
        blockedBy: typeof entry.blockedBy === "string" ? entry.blockedBy : "",
      }
      // A due end under way: its reply's post ID, the task's count of claims, and whether it is lifted.
      if (typeof entry.ending === "string") {
        Object.assign(blocks[id], { ending: entry.ending, epoch: entry.epoch, lifted: entry.lifted === true })
      }
    }
    return blocks
  } catch (error) {
    if (error.code !== "ENOENT") console.error("board: blocks file ignored:", error.code ?? error.name)
    return {}
  }
}

async function saveBlocks(blocks) {
  const part = `${BLOCKS_FILE}.${randomUUID()}.part`
  try {
    await writeFile(part, `${JSON.stringify(blocks)}\n`, { mode: 0o600, flush: true })
    await rename(part, BLOCKS_FILE)
  } finally {
    await rm(part, { force: true })
  }
}

const requesterOf = (request) =>
  request.headers.get("x-board-profile") || (request.headers.get("x-zubug-role") === "operator" ? PRINCIPAL.handle : "agent")

const shortActor = (id) => {
  if (!id) return undefined
  if (id === PRINCIPAL.id) return PRINCIPAL.handle
  if (id.startsWith(`${PRINCIPAL.id}+`)) return id.slice(PRINCIPAL.id.length + 1)
  return id
}

async function actorName(id) {
  if (!id) return undefined
  try {
    const response = await call(`/actors?id=${encodeURIComponent(id)}`, { internal: true })
    if (response.ok) {
      const body = await response.json()
      const found = body.actors?.find((actor) => actor.id === id) ?? body.actors?.[0]
      if (found?.name) return found.name
      if (found?.handle) return found.handle
    }
    await response.text().catch(() => {})
  } catch {
    // The actor's name from its ID is enough.
  }
  return shortActor(id)
}

async function updateLabels(id, change) {
  const body = {}
  if (change.set && Object.keys(change.set).length) body.set = change.set
  if (change.unset?.length) body.unset = change.unset
  if (!body.set && !body.unset) return true
  const response = await call(`/messages/${id}/labels`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    internal: true,
  })
  if (!response.ok) console.error("board: labels not updated:", response.status)
  await response.text().catch(() => {})
  return response.ok
}

// These run inside withBlocks, so a block request's own update cannot cross a check reading the file.
async function putBlockNow(id, { untilMs, blockedAtMs, blockedBy }) {
  const blocks = await readBlocks()
  const entry = {
    until: isoAt(untilMs),
    blockedAt: isoAt(blockedAtMs),
    // A new block over an end still under way has its own blocker.
    blockedBy: (!blocks[id]?.ending && blocks[id]?.blockedBy) || blockedBy || PRINCIPAL.handle,
  }
  blocks[id] = entry
  await saveBlocks(blocks)
  return entry
}

async function dropBlockNow(id) {
  const blocks = await readBlocks()
  if (blocks[id] === undefined) return
  delete blocks[id]
  await saveBlocks(blocks)
}

async function setBlockEndNow(id, hours, blockedBy) {
  const at = await now()
  const entry = await putBlockNow(id, { untilMs: at + hours * HOUR, blockedAtMs: at, blockedBy })
  await updateLabels(id, {
    set: { "block-until": entry.until, "blocked-at": entry.blockedAt },
    unset: [BLOCK_ENDED],
  })
  return entry
}

const clearBlockLabels = (id) => updateLabels(id, { unset: ["block-until", "blocked-at"] })

async function taskMessage(id) {
  const response = await call(`/messages/${id}`, { internal: true })
  const body = await response.json().catch(() => null)
  if (!response.ok) return { message: null, missing: response.status === 404 }
  const message = body?.message?.task ? body.message : null
  return { message, missing: message === null }
}

async function listBlocked() {
  const messages = []
  let after
  for (;;) {
    const query = `state=blocked&limit=500${after ? `&after=${encodeURIComponent(after)}` : ""}`
    const response = await call(`/tasks?${query}`, { internal: true })
    const body = await response.json().catch(() => null)
    if (!response.ok) throw new Error(`list tasks: ${response.status}`)
    const tasks = body?.tasks ?? []
    messages.push(...tasks.map((one) => one.message).filter((message) => message?.task))
    if (tasks.length < 500 || !body.cursor || body.cursor === after) break
    after = body.cursor
  }
  return messages
}

// A post with an ID already used answers with that post, so a retry adds no second reply.
async function postReply(id, text, key) {
  const posted = await call("/messages", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ re: id, text, id: key }),
    internal: true,
  })
  if (!posted.ok) console.error("board: block end reply failed:", posted.status)
  await posted.text().catch(() => {})
  return posted.ok
}

// Lifts the hold of a block whose time has come. The file says the end has begun before the unblock,
// so a crash or a failed write after it still ends in the mark and the reply.
async function endBlock(blocks, id, message) {
  const entry = blocks[id]
  entry.ending ??= `zubug-block-ended:${randomUUID()}`
  entry.epoch = message.task.epoch
  await saveBlocks(blocks)
  const unblocked = await call(`/tasks/${id}/unblock`, { method: "POST", internal: true })
  await unblocked.text().catch(() => {})
  if (!unblocked.ok) {
    console.error("board: block end unblock failed:", unblocked.status)
    await clearBlockLabels(id)
    if (unblocked.status === 409) delete blocks[id]
    else {
      delete entry.ending
      delete entry.epoch
    }
    await saveBlocks(blocks)
    return
  }
  entry.lifted = true
  await saveBlocks(blocks)
  await finishEnd(blocks, id)
}

// Marks a task whose hold was lifted, then posts the reply. The entry stays until both are in place,
// so each check tries again.
async function finishEnd(blocks, id) {
  const entry = blocks[id]
  const { message, missing } = await taskMessage(id)
  if (!message) {
    if (!missing) return
    console.error("board: block end dropped, message missing:", id)
    delete blocks[id]
    return saveBlocks(blocks)
  }
  entry.lifted = true
  const { task } = message
  if (task.state === "canceled") {
    if (!(await clearBlockLabels(id))) return saveBlocks(blocks)
  } else {
    // A claim since the unblock takes the mark off, and claimed-by is then the new holder's.
    const marked = await updateLabels(
      id,
      task.epoch === entry.epoch
        ? { set: { [BLOCK_ENDED]: "1" }, unset: ["block-until", "blocked-at", "claimed-by"] }
        : { unset: ["block-until", "blocked-at"] },
    )
    if (!marked) return saveBlocks(blocks)
    const creator = message.author?.name ?? message.author?.handle ?? shortActor(task.by) ?? "unknown"
    const assignee = (await actorName(task.for)) ?? "nobody"
    const blocker =
      entry.blockedBy || (typeof message.labels?.["blocked-by"] === "string" ? message.labels["blocked-by"] : "") || PRINCIPAL.handle
    const reply = `Block ended. Created by ${creator}, assigned to ${assignee}, blocked by ${blocker}. ${
      task.state === "waiting" ? "It is waiting for the tasks it needs." : "It is ready again."
    }`
    if (!(await postReply(id, reply, entry.ending))) return saveBlocks(blocks)
  }
  delete blocks[id]
  await saveBlocks(blocks)
}

// Every look at the blocked tasks: adopts a block whose end is unknown (one that was there at
// upgrade, or a lost file) for a full period, drops entries of tasks that are no longer blocked,
// ends the blocks whose time has come and finishes the ends still under way.
async function checkBlocks() {
  await withBlocks(async () => {
    const times = await readTimes()
    const at = await now()
    const blocks = await readBlocks()
    const blocked = await listBlocked()
    const seen = new Set()
    let changed = false
    for (const message of blocked) {
      const id = message.id
      const labels = message.labels ?? {}
      seen.add(id)
      // Held again after its end lifted it: what was left of that end no longer applies.
      if (blocks[id]?.lifted) {
        delete blocks[id]
        changed = true
      }
      if (message.task.blocked?.kind === "edited") {
        if (blocks[id] !== undefined) {
          delete blocks[id]
          changed = true
        }
        if (labels["block-until"] !== undefined || labels["blocked-at"] !== undefined) await clearBlockLabels(id)
        continue
      }
      let entry = blocks[id]
      if (!entry) {
        const blocker = typeof labels["blocked-by"] === "string" && labels["blocked-by"] ? labels["blocked-by"] : PRINCIPAL.handle
        entry = { until: isoAt(at + times.blockDays * DAY), blockedAt: isoAt(at), blockedBy: blocker }
        blocks[id] = entry
        changed = true
      }
      if (labels["block-until"] !== entry.until || labels["blocked-at"] !== entry.blockedAt) {
        await updateLabels(id, {
          set: { "block-until": entry.until, "blocked-at": entry.blockedAt },
          unset: [BLOCK_ENDED],
        })
      }
      if (Date.parse(entry.until) <= at) {
        await endBlock(blocks, id, message)
        changed = false
      }
    }
    for (const id of Object.keys(blocks)) {
      if (seen.has(id)) continue
      if (blocks[id].ending) {
        await finishEnd(blocks, id)
        continue
      }
      delete blocks[id]
      changed = true
      await clearBlockLabels(id)
    }
    if (changed) await saveBlocks(blocks)
  })
}

let blockCheckRunning = false
async function runBlocks() {
  if (blockCheckRunning) return
  blockCheckRunning = true
  try {
    await checkBlocks()
  } catch (error) {
    console.error("board: block check failed:", describe(error))
  } finally {
    blockCheckRunning = false
  }
}

// The library has no setting for a shorter longest claim, so a longer request is cut here. That
// holds for every client, old ones too. What the library refuses is passed on as it came.
async function capped(request) {
  const claim = request.method === "POST" && CLAIMS.exec(new URL(request.url).pathname)
  if (!claim) return request
  const text = await request.text()
  const headers = new Headers(request.headers)
  headers.delete("content-length")
  const passed = (body) => new Request(request.url, { method: "POST", headers, body, signal: request.signal })
  let body
  try {
    body = text.trim() ? JSON.parse(text) : {}
  } catch {
    return passed(text)
  }
  // POST /tasks makes a task, and claims it only when asked to.
  if (!body || typeof body !== "object" || Array.isArray(body) || (!claim[1] && body.claim !== true)) return passed(text)
  const most = (await readTimes()).claimMinutes * 60
  const lease = body.lease === undefined ? LEASE_DEFAULT : body.lease
  if (typeof lease !== "number" || lease <= most || lease > LEASE_MOST) return passed(text)
  return passed(JSON.stringify({ ...body, lease: most }))
}
// A block or an unblock that the library let through changes the end in the block file and the
// labels at once. The check every minute catches anything this missed.
async function afterBlockAction(request, id, action, response) {
  if (action === "unblock" || action === "reopen") {
    // With an end under way the hold is lifted already: this changed nothing, and the end is still owed.
    if ((await readBlocks())[id]?.ending) return
    await dropBlockNow(id)
    await clearBlockLabels(id)
    return
  }
  let body
  try {
    body = await response.clone().json()
  } catch {
    return
  }
  const task = body?.task?.task
  if (task?.blocked?.kind === "edited") {
    await dropBlockNow(id)
    await clearBlockLabels(id)
    return
  }
  if (!task || task.state !== "blocked") return
  await setBlockEndNow(id, (await readTimes()).blockDays * 24, requesterOf(request))
}

const serve = async (request, { internal = false } = {}) => {
  const pathname = new URL(request.url).pathname
  const action = !internal && request.method === "POST" ? BLOCK_ACTION.exec(pathname) : null
  if (!action) return team.fetch(await capped(request))
  // The library changes the task inside this lock, and the block file follows in the same turn,
  // so a check never sees a block the hook is still about to write.
  return withBlocks(async () => {
    const response = await team.fetch(await capped(request))
    if (response.ok) {
      try {
        await afterBlockAction(request, action[1], action[2], response)
      } catch (error) {
        console.error("board: block update failed:", describe(error))
      }
    }
    return response
  })
}

const call = (path, { as, headers = {}, internal = false, ...init } = {}) => {
  const sent = new Headers(headers)
  sent.set("x-zubug-role", "operator")
  if (as) sent.set("x-board-profile", typeof as === "string" ? as : as.name)
  return serve(new Request(`${OWN}${API}${path === "/" ? "" : path}`, { ...init, headers: sent }), { internal })
}
const ui = inspector({ board: { me: async () => (await call("/me")).json(), request: call }, basePath: "/board" })
const fail = (status, code, message) => Response.json({ error: { code, message } }, { status })
const healthy = async () => (await call("/channels")).ok

const withHeaders = (response, set) => {
  const headers = new Headers(response.headers)
  for (const [name, value] of Object.entries(set)) headers.set(name, value)
  return new Response(response.body, { status: response.status, headers })
}

// An agent may set a block's end where it may change the task: its own, or with manage in the
// channel. The board checks that on an assign whose valid body its ownActor refuses after the
// ownership check and before any write: a 400 invalid_request means the caller may change the task.
async function mayActOnTask(request, id) {
  if (request.headers.get("x-zubug-role") !== "agent") return null
  const headers = new Headers()
  headers.set("x-zubug-role", "agent")
  headers.set("content-type", "application/json")
  for (const name of ["x-board-profile", "x-board-can"]) {
    const value = request.headers.get(name)
    if (value) headers.set(name, value)
  }
  const response = await serve(
    new Request(`${OWN}${API}/tasks/${id}/assign`, {
      method: "POST",
      headers,
      body: JSON.stringify({ for: "block-until-probe" }),
      signal: request.signal,
    }),
    { internal: true },
  )
  const body = await response.json().catch(() => null)
  if (response.status === 400 && body?.error?.code === "invalid_request") return null
  return fail(response.status, body?.error?.code ?? "forbidden", body?.error?.message ?? `#${id} cannot be changed by this agent`)
}

async function blockUntil(request, id) {
  if (request.method !== "POST") return fail(405, "method_not_allowed", "POST to set or extend a block's end")
  let sent
  try {
    const text = await request.text()
    sent = text.trim() ? JSON.parse(text) : {}
  } catch {
    return fail(400, "invalid_request", "body is not valid JSON")
  }
  if (!isObject(sent)) return fail(400, "invalid_request", "body must be a JSON object")
  if (sent.hours !== undefined && !(Number.isInteger(sent.hours) && sent.hours >= 1 && sent.hours <= 720)) {
    return fail(400, "invalid_request", "hours: a whole number from 1 to 720")
  }
  // One turn with the checks: the task read here is still so when its end is written.
  return withBlocks(async () => {
    const { message } = await taskMessage(id)
    if (!message) return fail(404, "task_not_found", `#${id} isn't a task`)
    const denied = await mayActOnTask(request, id)
    if (denied) return denied
    if (message.task.state !== "blocked") return fail(409, "task_not_blocked", `#${id} is ${message.task.state}, not blocked`)
    if (message.task.blocked?.kind === "edited") {
      await dropBlockNow(id)
      await clearBlockLabels(id)
      return fail(409, "task_edited", `#${id} is held by the board because its text was edited`)
    }
    const hours = sent.hours ?? (await readTimes()).blockDays * 24
    const labels = message.labels ?? {}
    const blockedBy =
      typeof labels["blocked-by"] === "string" && labels["blocked-by"] ? labels["blocked-by"] : requesterOf(request)
    try {
      return Response.json({ until: (await setBlockEndNow(id, hours, blockedBy)).until })
    } catch (error) {
      console.error("board: block end not saved:", describe(error))
      return fail(500, "internal")
    }
  })
}

async function settings(request, role) {
  if (request.method === "GET") return Response.json(await readTimes())
  if (request.method !== "PUT") return fail(405, "method_not_allowed", "GET or PUT the board times")
  if (role !== "operator") return fail(403, "operator_only", "only the logged-in person can save the board times")
  const sent = await request.json().catch(() => null)
  const wrong = Object.keys(TIMES).find((name) => !allowed(name, sent?.[name]))
  if (wrong) return fail(400, "invalid_request", `${wrong}: a whole number from ${TIMES[wrong][1]} to ${TIMES[wrong][2]}`)
  const times = timesOf(sent)
  await saveTimes(times)
  return Response.json(times)
}

async function handle(request) {
  const { pathname } = new URL(request.url)
  if (pathname === "/healthz") {
    const ok = await healthy()
    return new Response(ok ? "ok\n" : "failing\n", { status: ok ? 200 : 503 })
  }
  const role = request.headers.get("x-zubug-role")
  if (role !== "operator" && role !== "agent") return fail(401, "unauthorized")
  if (pathname === TIMES_PATH) return settings(request, role)
  if (pathname === API || pathname.startsWith(`${API}/`)) {
    request.headers.delete("x-board-can")
    if (role === "agent") {
      // Without a profile the caller is the principal itself, which may change any task.
      if (!request.headers.get("x-board-profile")) return fail(400, "profile_required")
      const onATask = request.method === "POST" && TASK_ACTION.test(pathname)
      request.headers.set("x-board-can", onATask ? AGENT_CAN_ON_A_TASK : AGENT_CAN)
    }
    const until = BLOCKS_PATH.exec(pathname)
    if (until) return blockUntil(request, until[1])
    const response = await serve(request)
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
await runBlocks()
const hourly = setInterval(snapshot, SNAPSHOT_EVERY)
const expiryTimer = setInterval(runBlocks, CHECK_EVERY)

// A killed board leaves its socket file behind.
await rm(SOCKET, { force: true })
server.listen(SOCKET, async () => {
  await chmod(SOCKET, 0o600)
  console.log(`board: listening on ${SOCKET}`)
})
for (const signal of ["SIGTERM", "SIGINT"])
  process.once(signal, () => {
    clearInterval(hourly)
    clearInterval(expiryTimer)
    server.close(() => process.exit(0))
    setTimeout(() => server.closeAllConnections(), 1000).unref()
  })
