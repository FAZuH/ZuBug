// Block ending on the board server: the block-until call, the labels and the minute check.
// The clock is a file the test rewrites, and the check runs often, so no test waits a minute.
import assert from "node:assert/strict"
import { spawn } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync, unlinkSync, writeFileSync } from "node:fs"
import { request } from "node:http"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { test } from "node:test"
import { fileURLToPath } from "node:url"

const SERVER = fileURLToPath(new URL("server.mjs", import.meta.url))
const HOUR = 3_600_000
const DAY = 24 * HOUR
const T0 = Date.parse("2026-12-25T12:00:00.000Z")
const BLOCKS = "zubug-blocks.json"
const SETTINGS = "zubug-settings.json"
const DEFAULTS = { claimMinutes: 60, claimWarnMinutes: 20, blockDays: 3, blockWarnHours: 24 }
const iso = (ms) => new Date(ms).toISOString()
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

const stops = new WeakMap()
const cleanups = new WeakMap()

function stopChild(child) {
  let stopped = stops.get(child)
  if (!stopped) {
    stopped = new Promise((resolve, reject) => {
      if (child.exitCode !== null || child.signalCode !== null) return resolve()
      child.once("exit", resolve)
      try {
        child.kill("SIGKILL")
      } catch (error) {
        reject(error)
      }
    })
    stops.set(child, stopped)
  }
  return stopped
}

function cleanupFor(t) {
  let cleanup = cleanups.get(t)
  if (!cleanup) {
    cleanup = { children: new Set(), dirs: new Set() }
    cleanups.set(t, cleanup)
    t.after(async () => {
      const errors = []
      for (const child of cleanup.children) {
        try {
          await stopChild(child)
        } catch (error) {
          errors.push(error)
        }
      }
      for (const dir of cleanup.dirs) {
        try {
          rmSync(dir, { recursive: true, force: true })
        } catch (error) {
          errors.push(error)
        }
      }
      if (errors.length === 1) throw errors[0]
      if (errors.length > 1) throw new AggregateError(errors, "board server cleanup failed")
    })
  }
  return cleanup
}

async function until(what, check, ms = 15000) {
  const end = performance.now() + ms
  for (;;) {
    const value = await check()
    if (value) return value
    if (performance.now() > end) throw new Error(`timed out waiting for ${what}`)
    await sleep(25)
  }
}

async function start(t, { dir = mkdtempSync(join(tmpdir(), "bb-")), clock = T0, settings, blocks, every = "0.05", preload } = {}) {
  if (settings !== undefined) writeFileSync(join(dir, SETTINGS), JSON.stringify(settings))
  if (blocks !== undefined) writeFileSync(join(dir, BLOCKS), blocks)
  const clockFile = join(dir, "clock")
  writeFileSync(clockFile, iso(clock))
  const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", ...(preload ? ["--import", preload] : []), SERVER], {
    cwd: dir,
    env: {
      PATH: process.env.PATH,
      BOARD_DATA: dir,
      BOARD_SOCKET: "b.sock",
      BOARD_CLOCK_FILE: clockFile,
      BOARD_BLOCK_CHECK_SECONDS: every,
    },
    stdio: ["ignore", "pipe", "pipe"],
  })
  const cleanup = cleanupFor(t)
  cleanup.children.add(child)
  cleanup.dirs.add(dir)
  const output = []
  child.stderr.on("data", (chunk) => output.push(String(chunk)))
  await new Promise((resolve, reject) => {
    child.stdout.on("data", (chunk) => String(chunk).includes("listening") && resolve())
    child.once("exit", () => reject(new Error(`the board did not start: ${output.join("")}`)))
  })
  const stop = () => stopChild(child)

  // Renamed into place: a check that read a half-written clock would take the real time instead.
  const setClock = (ms) => {
    writeFileSync(`${clockFile}.part`, iso(ms))
    renameSync(`${clockFile}.part`, clockFile)
  }
  const send = (role, method, path, body, headers = {}) =>
    new Promise((resolve, reject) => {
      const sent = { host: "zubug.test", ...headers }
      for (const [name, value] of Object.entries(sent)) if (value === null) delete sent[name]
      if (role) sent["x-zubug-role"] = role
      if (role === "agent" && !("x-board-profile" in headers)) sent["x-board-profile"] = "agent-a"
      const text = body === undefined || typeof body === "string" ? body : JSON.stringify(body)
      if (text !== undefined && !Object.keys(sent).some((name) => name.toLowerCase() === "content-type")) {
        sent["content-type"] = "application/json"
      }
      if (text !== undefined) sent["content-length"] = Buffer.byteLength(text)
      const req = request({ socketPath: join(dir, "b.sock"), method, path, headers: sent }, (res) => {
        const chunks = []
        res.on("data", (chunk) => chunks.push(chunk))
        res.on("end", () => {
          const raw = Buffer.concat(chunks).toString()
          const json = res.headers["content-type"]?.startsWith("application/json") ? JSON.parse(raw) : undefined
          resolve({ status: res.statusCode, body: json, raw })
        })
      })
      req.on("error", reject)
      req.end(text)
    })
  return { dir, send, setClock, stop, output }
}

const agent = (board, profile, method, path, body) =>
  board.send("agent", method, path, body, { "x-board-profile": profile })

async function newTask(board, { as = "agent-a", text = "made-up task", extra = {} } = {}) {
  const made = await agent(board, as, "POST", "/board/api/tasks", { channel: "hunts/x", text, ...extra })
  assert.equal(made.status, 201, made.raw)
  return made.body.task.id
}

const block = (board, id, { as = "agent-a", reason = "waiting on account", kind } = {}) =>
  agent(board, as, "POST", `/board/api/tasks/${id}/block`, { reason, ...(kind ? { kind } : {}) })

const blockUntil = (board, id, body, as = "agent-b") =>
  agent(board, as, "POST", `/board/api/tasks/${id}/block-until`, body)

const readTask = async (board, id) => {
  const answer = await agent(board, "observer", "GET", `/board/api/messages/${id}`)
  assert.equal(answer.status, 200, answer.raw)
  return answer.body
}

const labelsOf = async (board, id) => (await readTask(board, id)).message.labels
const stateOf = async (board, id) => (await readTask(board, id)).message.task.state
const repliesOf = async (board, id) => (await readTask(board, id)).replies

const endedReplies = async (board, id) =>
  (await repliesOf(board, id)).filter((one) => one.text.includes("Block ended"))

const readBlocks = (board) => JSON.parse(readFileSync(join(board.dir, BLOCKS), "utf8"))
const blocksFileExists = (board) => existsSync(join(board.dir, BLOCKS))

const setLabels = (board, id, change) =>
  board.send("operator", "POST", `/board/api/messages/${id}/labels`, change)

test("a block request pass writes the default end and the labels itself", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  assert.equal((await block(board, id)).status, 200)
  const labels = await labelsOf(board, id)
  assert.equal(labels["block-until"], iso(T0 + 3 * DAY))
  assert.equal(labels["blocked-at"], iso(T0))
  assert.equal(labels["block-ended"], undefined)
  assert.deepEqual(readBlocks(board)[id].until, iso(T0 + 3 * DAY))
  assert.equal(statSync(join(board.dir, BLOCKS)).mode & 0o777, 0o600)
})

test("block-until returns the saved length without hours and writes both labels", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  await block(board, id)
  const answer = await blockUntil(board, id, {})
  assert.equal(answer.status, 200, answer.raw)
  assert.deepEqual(answer.body, { until: iso(T0 + 3 * DAY) })
  const labels = await labelsOf(board, id)
  assert.equal(labels["block-until"], iso(T0 + 3 * DAY))
  assert.equal(labels["blocked-at"], iso(T0))
  assert.equal(readBlocks(board)[id].until, iso(T0 + 3 * DAY))
  const noProfile = await board.send("agent", "POST", `/board/api/tasks/${id}/block-until`, { hours: 2 }, { "x-board-profile": null })
  assert.equal(noProfile.status, 400, noProfile.raw)
  assert.equal(noProfile.body.error.code, "profile_required")
  assert.equal((await agent(board, "agent-b", "GET", `/board/api/tasks/${id}/block-until`)).status, 405)
})

test("block-until with hours starts the block then and restarts it on an extension", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  await block(board, id)
  assert.equal((await blockUntil(board, id, { hours: 1 })).body.until, iso(T0 + HOUR))
  board.setClock(T0 + 30 * 60_000)
  const answer = await blockUntil(board, id, { hours: 24, extra: "ignored" }, "agent-c")
  assert.equal(answer.status, 200, answer.raw)
  assert.deepEqual(answer.body, { until: iso(T0 + 30 * 60_000 + DAY) })
  const labels = await labelsOf(board, id)
  assert.equal(labels["block-until"], iso(T0 + 30 * 60_000 + DAY))
  assert.equal(labels["blocked-at"], iso(T0 + 30 * 60_000))
  assert.equal(readBlocks(board)[id].until, iso(T0 + 30 * 60_000 + DAY))
  assert.equal(readBlocks(board)[id].blockedBy, "agent-a")
})

test("block-until refuses hours that are not a whole number from 1 to 720", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  await block(board, id)
  await blockUntil(board, id, { hours: 2 })
  for (const body of [{ hours: 0 }, { hours: 721 }, { hours: 1.5 }, { hours: "2" }, { hours: null }, { hours: true }, [], "null", "not json"]) {
    const refused = await blockUntil(board, id, body)
    assert.equal(refused.status, 400, JSON.stringify(body))
    assert.equal(refused.body.error.code, "invalid_request")
    assert.equal(typeof refused.body.error.message, "string")
  }
  assert.equal((await labelsOf(board, id))["block-until"], iso(T0 + 2 * HOUR))
})

test("block-until refuses a task that is not blocked, and takes no body as the saved length", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  const refused = await blockUntil(board, id, {})
  assert.equal(refused.status, 409)
  assert.equal(refused.body.error.code, "task_not_blocked")
  assert.equal(typeof refused.body.error.message, "string")
  assert.equal(blocksFileExists(board), false)
  await block(board, id)
  const answer = await blockUntil(board, id, undefined)
  assert.equal(answer.status, 200, answer.raw)
  assert.equal(answer.body.until, iso(T0 + 3 * DAY))
})

test("a missing task is not found", async (t) => {
  const board = await start(t)
  const refused = await blockUntil(board, 999, {})
  assert.equal(refused.status, 404)
  assert.equal(typeof refused.body.error.code, "string")
})

test("an edited hold refuses block-until, drops stale labels and is never ended by the clock", async (t) => {
  const board = await start(t)
  // agent-b writes the root; agent-a makes it a task, so agent-b may edit it but does not own it.
  const root = await agent(board, "agent-b", "POST", "/board/api/messages", { channel: "hunts/x", text: "a plain root" })
  assert.equal(root.status, 201, root.raw)
  const id = root.body.message.id
  const made = await agent(board, "agent-a", "POST", "/board/api/tasks", { re: id })
  assert.equal(made.status, 201, made.raw)
  await setLabels(board, id, {
    set: { "block-until": iso(T0 + HOUR), "blocked-at": iso(T0) },
  })
  const edited = await agent(board, "agent-b", "POST", `/board/api/messages/${id}/edit`, { text: "changed text" })
  assert.equal(edited.status, 200, edited.raw)
  const refused = await blockUntil(board, id, { hours: 1 })
  assert.equal(refused.status, 409)
  assert.equal(refused.body.error.code, "task_edited")
  assert.equal(typeof refused.body.error.message, "string")
  await until("stale labels gone", async () => {
    const labels = await labelsOf(board, id)
    return labels["block-until"] === undefined && labels["blocked-at"] === undefined
  })
  await board.stop()
  writeFileSync(
    join(board.dir, BLOCKS),
    JSON.stringify({ [id]: { until: iso(T0), blockedAt: iso(T0 - 6 * HOUR), blockedBy: "agent-a" } }),
  )
  const later = await start(t, { dir: board.dir, clock: T0 + 100 * DAY })
  await sleep(300)
  assert.equal((await later.send(undefined, "GET", "/healthz")).status, 200)
  const task = await readTask(later, id)
  assert.equal(task.message.task.state, "blocked")
  assert.equal(task.message.task.blocked.kind, "edited")
  assert.equal((await endedReplies(later, id)).length, 0)
  assert.equal((await labelsOf(later, id))["block-until"], undefined)
  assert.equal(readBlocks(later)[id], undefined)
})

test("a block dies on time and not before, and posts one reply naming the three people", async (t) => {
  const board = await start(t)
  const id = await newTask(board, { as: "agent-a" })
  const assigned = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/assign`, {
    for: "zubug:user:hunt+agent-b",
  })
  assert.equal(assigned.status, 200, assigned.raw)
  assert.equal((await block(board, id, { as: "agent-c" })).status, 200)
  assert.equal((await blockUntil(board, id, { hours: 1 }, "agent-c")).status, 200)
  await setLabels(board, id, { set: { "claimed-by": "agent-b" } })

  board.setClock(T0 + HOUR - 60_000)
  await sleep(250)
  assert.equal(await stateOf(board, id), "blocked")
  assert.equal((await endedReplies(board, id)).length, 0)

  board.setClock(T0 + HOUR)
  const task = await until("the block ends", async () => {
    const thread = await readTask(board, id)
    return thread.message.task.state === "ready" && thread.replies.length > 0 ? thread : undefined
  })
  assert.equal(task.message.task.state, "ready")
  const reply = task.replies.find((one) => one.text.includes("Block ended"))
  assert.ok(reply, task.replies.map((one) => one.text).join("\n"))
  assert.match(reply.text, /agent-a/)
  assert.match(reply.text, /agent-b/)
  assert.match(reply.text, /agent-c/)
  const labels = task.message.labels
  assert.equal(labels["block-until"], undefined)
  assert.equal(labels["blocked-at"], undefined)
  assert.equal(labels["claimed-by"], undefined)
  assert.ok(labels["block-ended"])
  await until("the entry is dropped", () => readBlocks(board)[id] === undefined)

  await sleep(300)
  assert.equal((await endedReplies(board, id)).length, 1)
  const dir = board.dir
  await board.stop()
  const again = await start(t, { dir, clock: T0 + HOUR })
  await sleep(250)
  assert.equal((await endedReplies(again, id)).length, 1)
  assert.equal(await stateOf(again, id), "ready")
})

test("after it ends, a task that still needs another goes to waiting", async (t) => {
  const board = await start(t)
  const need = await newTask(board, { text: "the other one" })
  const id = await newTask(board, { text: "the one that waits", extra: { needs: [need] } })
  assert.equal(await stateOf(board, id), "waiting")
  assert.equal((await block(board, id)).status, 200)
  assert.equal((await blockUntil(board, id, { hours: 1 })).status, 200)
  board.setClock(T0 + HOUR)
  await until("the block is marked ended", async () => (await labelsOf(board, id))["block-ended"])
  assert.equal(await stateOf(board, id), "waiting")
  assert.equal((await labelsOf(board, id))["block-until"], undefined)
})

test("a restart keeps the ends already saved", async (t) => {
  const first = await start(t)
  const id = await newTask(first)
  await block(first, id)
  await blockUntil(first, id, { hours: 1 })
  const dir = first.dir
  await first.stop()

  const second = await start(t, { dir, clock: T0 + 30 * 60_000 })
  assert.equal(await stateOf(second, id), "blocked")
  assert.equal((await labelsOf(second, id))["block-until"], iso(T0 + HOUR))
  assert.equal(readBlocks(second)[id].until, iso(T0 + HOUR))
  second.setClock(T0 + HOUR - 60_000)
  await sleep(250)
  assert.equal(await stateOf(second, id), "blocked")
  second.setClock(T0 + HOUR)
  await until("the saved end arrives", async () => (await endedReplies(second, id)).length === 1)
  assert.equal(await stateOf(second, id), "ready")
})

test("blocks that already exist at upgrade get a full saved period from the upgrade", async (t) => {
  const first = await start(t, { settings: { ...DEFAULTS, blockDays: 2 } })
  const id = await newTask(first)
  await block(first, id)
  await setLabels(first, id, { unset: ["block-until", "blocked-at"] })
  unlinkSync(join(first.dir, BLOCKS))
  const dir = first.dir
  await first.stop()

  const at = T0 + 10 * HOUR
  const second = await start(t, { dir, clock: at, settings: { ...DEFAULTS, blockDays: 2 } })
  assert.equal((await labelsOf(second, id))["block-until"], iso(at + 2 * DAY))
  assert.equal((await labelsOf(second, id))["blocked-at"], iso(at))
  assert.equal(readBlocks(second)[id].until, iso(at + 2 * DAY))
  second.setClock(at + 2 * DAY)
  await until("the upgrade period ends", async () => (await stateOf(second, id)) === "ready")
})

for (const [name, breakFile] of [
  ["not JSON", (board) => writeFileSync(join(board.dir, BLOCKS), "{")],
  ["missing", (board) => unlinkSync(join(board.dir, BLOCKS))],
]) {
  test(`a blocks file that is ${name} leaves the board up and does not unblock the task`, async (t) => {
    const first = await start(t)
    const id = await newTask(first)
    await block(first, id)
    await blockUntil(first, id, { hours: 1 })
    await first.stop()
    breakFile(first)
    const board = await start(t, { dir: first.dir, clock: T0 + 2 * HOUR })
    assert.equal(readBlocks(board)[id]?.until, iso(T0 + 2 * HOUR + 3 * DAY))
    assert.equal((await board.send(undefined, "GET", "/healthz")).status, 200)
    assert.equal(await stateOf(board, id), "blocked")
    assert.equal((await endedReplies(board, id)).length, 0)
  })
}

test("a folder at the blocks file leaves the board up and the task blocked", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "bb-"))
  const first = await start(t, { dir })
  const id = await newTask(first)
  await block(first, id)
  await blockUntil(first, id, { hours: 1 })
  await first.stop()
  unlinkSync(join(dir, BLOCKS))
  mkdirSync(join(dir, BLOCKS))
  const second = await start(t, { dir, clock: T0 + 2 * HOUR })
  await sleep(200)
  assert.equal((await second.send(undefined, "GET", "/healthz")).status, 200)
  assert.equal(await stateOf(second, id), "blocked")
  assert.equal((await endedReplies(second, id)).length, 0)
})

test("an agent may set a block end where it may act on the task, and is refused elsewhere", async (t) => {
  const board = await start(t)
  const hunts = await newTask(board)
  await block(board, hunts, { as: "agent-a" })
  const allowed = await blockUntil(board, hunts, { hours: 1 }, "agent-b")
  assert.equal(allowed.status, 200, allowed.raw)
  assert.equal(allowed.body.until, iso(T0 + HOUR))

  const general = await newTask(board, { text: "in general", extra: { channel: "general" } })
  const blocked = await board.send("operator", "POST", `/board/api/tasks/${general}/block`, { reason: "waiting" })
  assert.equal(blocked.status, 200, blocked.raw)
  const before = (await labelsOf(board, general))["block-until"]
  const refused = await blockUntil(board, general, { hours: 1 }, "agent-b")
  assert.equal(refused.status, 403)
  assert.equal(refused.body.error.code, "task_not_owned")
  assert.equal((await labelsOf(board, general))["block-until"], before)
  const own = await blockUntil(board, general, { hours: 1 }, "agent-a")
  assert.equal(own.status, 200, own.raw)
  assert.equal(own.body.until, iso(T0 + HOUR))

  const cancelled = await agent(board, "agent-b", "POST", `/board/api/tasks/${general}/cancel`, { reason: "dropped" })
  assert.equal(cancelled.status, 403)
  const saved = await board.send("agent", "PUT", "/board/api/zubug/settings", DEFAULTS, { "x-board-profile": "agent-b" })
  assert.equal(saved.status, 403)
  assert.equal(saved.body.error.code, "operator_only")
})

test("reopen clears the end labels and does not mark the block ended", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  const claimed = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/claim`, { lease: 600 })
  assert.equal(claimed.status, 200, claimed.raw)
  const { epoch, token } = claimed.body.claim
  const failed = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/fail`, { epoch, token, reason: "could not" })
  assert.equal(failed.status, 200, failed.raw)
  await setLabels(board, id, { set: { "block-until": iso(T0 + HOUR), "blocked-at": iso(T0) } })
  const reopened = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/reopen`)
  assert.equal(reopened.status, 200, reopened.raw)
  assert.equal(await stateOf(board, id), "ready")
  const labels = await labelsOf(board, id)
  assert.equal(labels["block-until"], undefined)
  assert.equal(labels["blocked-at"], undefined)
  assert.equal(labels["block-ended"], undefined)
})

test("an unblock by hand clears the end and labels and does not mark the block ended", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  await block(board, id)
  await blockUntil(board, id, { hours: 1 })
  const unblocked = await agent(board, "agent-b", "POST", `/board/api/tasks/${id}/unblock`)
  assert.equal(unblocked.status, 200, unblocked.raw)
  const labels = await labelsOf(board, id)
  assert.equal(labels["block-until"], undefined)
  assert.equal(labels["blocked-at"], undefined)
  assert.equal(labels["block-ended"], undefined)
  assert.equal(readBlocks(board)[id], undefined)
  assert.equal((await repliesOf(board, id)).length, 0)
})

// Makes the board's own store refuse one kind of write until the returned function is called.
const failWrites = (board, name, payload) => {
  const run = (sql) => {
    const db = new DatabaseSync(join(board.dir, "local.db"))
    try {
      db.exec(`pragma busy_timeout = 5000; ${sql}`)
    } finally {
      db.close()
    }
  }
  run(`create trigger ${name} before insert on a2_events when new.payload like '%${payload}%' begin select raise(abort, 'test'); end`)
  return () => run(`drop trigger ${name}`)
}
const failMark = (board) => failWrites(board, "fail_mark", '"block-ended":"1"')

const eventCount = (board) => {
  const db = new DatabaseSync(join(board.dir, "local.db"))
  try {
    return db.prepare("select count(*) as n from a2_events").get().n
  } finally {
    db.close()
  }
}
const failReply = (board) => failWrites(board, "fail_reply", '"text":"Block ended.')

async function blockedForAnHour(t, options) {
  const board = await start(t, options)
  const id = await newTask(board)
  await block(board, id)
  assert.equal((await blockUntil(board, id, { hours: 1 })).status, 200)
  return { board, id }
}

const lifted = (board, id) => until("the hold is lifted", async () => (await stateOf(board, id)) === "ready")
const endIsComplete = async (board, id) => {
  await until("the mark and the reply", async () => (await labelsOf(board, id))["block-ended"] && (await endedReplies(board, id)).length === 1)
  await until("the entry is dropped", () => readBlocks(board)[id] === undefined)
}

test("a crash right after the unblock still ends in the mark and one reply", async (t) => {
  const { board, id } = await blockedForAnHour(t)
  const mendMark = failMark(board)
  const mendReply = failReply(board)
  board.setClock(T0 + HOUR)
  await lifted(board, id)
  await board.stop()
  mendMark()
  mendReply()
  const again = await start(t, { dir: board.dir, clock: T0 + HOUR })
  await endIsComplete(again, id)
  assert.equal(await stateOf(again, id), "ready")
})

test("a failed mark write is retried, and the reply waits for the mark", async (t) => {
  const { board, id } = await blockedForAnHour(t)
  const mend = failMark(board)
  board.setClock(T0 + HOUR)
  await lifted(board, id)
  await sleep(250)
  assert.equal((await labelsOf(board, id))["block-ended"], undefined)
  assert.equal((await endedReplies(board, id)).length, 0)
  mend()
  await endIsComplete(board, id)
})

test("a failed reply write is retried until the reply is posted once", async (t) => {
  const { board, id } = await blockedForAnHour(t)
  const mend = failReply(board)
  board.setClock(T0 + HOUR)
  await until("the mark", async () => (await labelsOf(board, id))["block-ended"])
  await sleep(250)
  assert.equal((await endedReplies(board, id)).length, 0)
  mend()
  await endIsComplete(board, id)
  await sleep(250)
  assert.equal((await endedReplies(board, id)).length, 1)
})

// The end is done, but the board is killed before the file learns of it.
async function endedButNotSaved(t, meanwhile = async () => {}) {
  const { board, id } = await blockedForAnHour(t)
  const mend = failReply(board)
  board.setClock(T0 + HOUR)
  await until("the mark", async () => (await labelsOf(board, id))["block-ended"])
  const owed = readFileSync(join(board.dir, BLOCKS), "utf8")
  mend()
  await endIsComplete(board, id)
  await meanwhile(board, id)
  await board.stop()
  const again = await start(t, { dir: board.dir, clock: T0 + HOUR, blocks: owed })
  return { board: again, id }
}

test("a repeated end never posts the reply twice", async (t) => {
  const { board, id } = await endedButNotSaved(t)
  await until("the entry is dropped", () => readBlocks(board)[id] === undefined)
  assert.equal((await endedReplies(board, id)).length, 1)
})

test("a repeated end leaves a task claimed since then to its holder", async (t) => {
  const { board, id } = await endedButNotSaved(t, async (first, taken) => {
    assert.equal((await agent(first, "agent-b", "POST", `/board/api/tasks/${taken}/claim`, { lease: 600 })).status, 200)
    await setLabels(first, taken, { set: { "claimed-by": "agent-b" }, unset: ["block-ended"] })
  })
  await until("the entry is dropped", () => readBlocks(board)[id] === undefined)
  const labels = await labelsOf(board, id)
  assert.equal(labels["claimed-by"], "agent-b")
  assert.equal(labels["block-ended"], undefined)
})

test("a task blocked again while its file still says ending is not unblocked", async (t) => {
  const { board, id } = await blockedForAnHour(t)
  const mend = failReply(board)
  board.setClock(T0 + HOUR)
  await until("the mark", async () => (await labelsOf(board, id))["block-ended"])
  const owed = readFileSync(join(board.dir, BLOCKS), "utf8")
  mend()
  await endIsComplete(board, id)
  assert.equal((await block(board, id)).status, 200)
  await board.stop()
  const again = await start(t, { dir: board.dir, clock: T0 + HOUR, blocks: owed })
  await sleep(250)
  assert.equal(await stateOf(again, id), "blocked")
  assert.equal(readBlocks(again)[id].until, iso(T0 + HOUR + 3 * DAY))
})

test("an unblock that changes nothing does not drop an end still owed", async (t) => {
  const { board, id } = await blockedForAnHour(t)
  const mend = failMark(board)
  board.setClock(T0 + HOUR)
  await lifted(board, id)
  assert.equal((await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/unblock`)).status, 200)
  mend()
  await endIsComplete(board, id)
})

const readDelayPreload = `data:text/javascript,${encodeURIComponent(`
    import { writeFileSync } from "node:fs"
    import { join } from "node:path"
    const json = Response.prototype.json
    Response.prototype.json = async function (...args) {
      const value = await json.apply(this, args)
      if (value?.message?.task) {
        writeFileSync(join(process.env.BOARD_DATA, "read-signal"), "1")
        await new Promise((resolve) => setTimeout(resolve, 300))
      }
      return value
    }
  `)}`

async function strangerCase(t, prepare) {
  // No minute check after the start, so only the request under test can write.
  const board = await start(t, { every: "3600" })
  const root = await agent(board, "agent-b", "POST", "/board/api/messages", { channel: "general", text: "a plain root" })
  const id = root.body.message.id
  assert.equal((await agent(board, "agent-a", "POST", "/board/api/tasks", { re: id })).status, 201)
  await prepare(board, id)
  return { board, id }
}

test("block-until on a task that is not blocked refuses a stranger as not theirs", async (t) => {
  const { board, id } = await strangerCase(t, async () => {})
  const refused = await blockUntil(board, id, { hours: 1 }, "agent-c")
  assert.equal(refused.status, 403, refused.raw)
  assert.equal(refused.body.error.code, "task_not_owned")
  assert.equal(await stateOf(board, id), "ready")
})

test("block-until on an edited hold refuses a stranger and writes nothing", async (t) => {
  const { board, id } = await strangerCase(t, async (made, task) => {
    await setLabels(made, task, { set: { "block-until": iso(T0 + HOUR), "blocked-at": iso(T0) } })
    assert.equal((await agent(made, "agent-b", "POST", `/board/api/messages/${task}/edit`, { text: "changed text" })).status, 200)
  })
  const refused = await blockUntil(board, id, { hours: 1 }, "agent-c")
  assert.equal(refused.status, 403, refused.raw)
  assert.equal(refused.body.error.code, "task_not_owned")
  assert.equal((await labelsOf(board, id))["block-until"], iso(T0 + HOUR))
})

test("block-until on a failed task does not reopen it", async (t) => {
  const board = await start(t)
  const id = await newTask(board)
  const { epoch, token } = (await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/claim`, { lease: 600 })).body.claim
  await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/fail`, { epoch, token, reason: "could not" })
  const refused = await blockUntil(board, id, {}, "agent-a")
  assert.equal(refused.status, 409, refused.raw)
  assert.equal(await stateOf(board, id), "failed")
})

test("block-until does not reopen a claimed task that its holder fails while block-until reads it", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "bb-"))
  const board = await start(t, { dir, preload: readDelayPreload })
  const id = await newTask(board)
  const claimed = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/claim`, { lease: 600 })
  assert.equal(claimed.status, 200, claimed.raw)
  const { epoch, token } = claimed.body.claim
  const pending = blockUntil(board, id, { hours: 1 }, "agent-b")
  await until("block-until reads the task", () => existsSync(join(dir, "read-signal")), 5000)
  const failed = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/fail`, { epoch, token, reason: "could not" })
  assert.equal(failed.status, 200, failed.raw)
  const refused = await pending
  assert.equal(refused.status, 409, refused.raw)
  assert.equal(await stateOf(board, id), "failed")
})

test("block-until does not undo a reassignment made while block-until reads the task", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "bb-"))
  const board = await start(t, { dir, preload: readDelayPreload })
  const id = await newTask(board)
  const first = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/assign`, { for: "zubug:user:hunt+agent-b" })
  assert.equal(first.status, 200, first.raw)
  const pending = blockUntil(board, id, { hours: 1 }, "agent-b")
  await until("block-until reads the task", () => existsSync(join(dir, "read-signal")), 5000)
  const second = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/assign`, { for: "zubug:user:hunt+agent-c" })
  assert.equal(second.status, 200, second.raw)
  const refused = await pending
  assert.equal(refused.status, 409, refused.raw)
  assert.equal(refused.body.error.code, "task_not_blocked")
  assert.equal((await readTask(board, id)).message.task.for, "zubug:user:hunt+agent-c")
})

test("a pending end on a canceled task clears the block labels", async (t) => {
  const { board, id } = await blockedForAnHour(t)
  const mend = failMark(board)
  board.setClock(T0 + HOUR)
  await until("the end is pending", () => readBlocks(board)[id]?.ending)
  await lifted(board, id)
  const canceled = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/cancel`, { reason: "dropped" })
  assert.equal(canceled.status, 200, canceled.raw)
  await until("the entry is dropped", () => readBlocks(board)[id] === undefined)
  const labels = await labelsOf(board, id)
  assert.equal(labels["block-until"], undefined)
  assert.equal(labels["blocked-at"], undefined)
  mend()
})

test("a pending end whose task is missing is logged and dropped", async (t) => {
  const blocks = JSON.stringify({
    999: { until: iso(T0), blockedAt: iso(T0), blockedBy: "agent-a", ending: "zubug-block-ended:missing", epoch: 0, lifted: true },
  })
  const board = await start(t, { blocks })
  await until("the entry is dropped", () => readBlocks(board)[999] === undefined, 2000)
  assert.match(board.output.join(""), /block end dropped/)
})

const states = [
  ["ready", async () => {}, 409, "task_not_blocked"],
  [
    "blocked",
    async (board, id) => {
      assert.equal((await board.send("operator", "POST", `/board/api/tasks/${id}/block`, { reason: "waiting" })).status, 200)
    },
    200,
    undefined,
  ],
  [
    "claimed",
    async (board, id) => {
      assert.equal((await agent(board, "agent-b", "POST", `/board/api/tasks/${id}/claim`, { lease: 600 })).status, 200)
    },
    409,
    "task_not_blocked",
  ],
  [
    "waiting",
    async (board, id) => {
      const need = await agent(board, "agent-a", "POST", "/board/api/tasks", { channel: "general", text: "the need" })
      assert.equal(need.status, 201, need.raw)
      const set = await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/needs`, { needs: [need.body.task.id] })
      assert.equal(set.status, 200, set.raw)
    },
    409,
    "task_not_blocked",
  ],
  [
    "failed",
    async (board, id) => {
      const claimed = await agent(board, "agent-b", "POST", `/board/api/tasks/${id}/claim`, { lease: 600 })
      assert.equal(claimed.status, 200, claimed.raw)
      const { epoch, token } = claimed.body.claim
      const failed = await agent(board, "agent-b", "POST", `/board/api/tasks/${id}/fail`, { epoch, token, reason: "could not" })
      assert.equal(failed.status, 200, failed.raw)
    },
    409,
    "task_not_blocked",
  ],
  [
    "completed",
    async (board, id) => {
      const claimed = await agent(board, "agent-b", "POST", `/board/api/tasks/${id}/claim`, { lease: 600 })
      assert.equal(claimed.status, 200, claimed.raw)
      const { epoch, token } = claimed.body.claim
      const completed = await agent(board, "agent-b", "POST", `/board/api/tasks/${id}/complete`, { epoch, token })
      assert.equal(completed.status, 200, completed.raw)
    },
    409,
    "task_not_blocked",
  ],
  [
    "canceled",
    async (board, id) => {
      assert.equal((await agent(board, "agent-a", "POST", `/board/api/tasks/${id}/cancel`, { reason: "dropped" })).status, 200)
    },
    409,
    "task_not_blocked",
  ],
  [
    "edited",
    async (board, id) => {
      await setLabels(board, id, { set: { "block-until": iso(T0 + HOUR), "blocked-at": iso(T0) } })
      assert.equal((await agent(board, "agent-b", "POST", `/board/api/messages/${id}/edit`, { text: "changed text" })).status, 200)
    },
    409,
    "task_edited",
  ],
]

for (const [state, prepare, status, code] of states) {
  test(`block-until refuses a stranger and lets the owner through on a ${state} task`, async (t) => {
    const { board, id } = await strangerCase(t, prepare)
    const before = (await readTask(board, id)).message.task
    const beforeRefusal = eventCount(board)
    const refused = await blockUntil(board, id, { hours: 1 }, "agent-c")
    assert.equal(refused.status, 403, refused.raw)
    assert.equal(refused.body.error.code, "task_not_owned")
    assert.equal(eventCount(board), beforeRefusal)
    const afterRefusal = (await readTask(board, id)).message.task
    assert.equal(afterRefusal.state, before.state)
    assert.equal(afterRefusal.for, before.for)
    const beforeAllowed = eventCount(board)
    const allowed = await blockUntil(board, id, { hours: 1 }, "agent-a")
    assert.equal(allowed.status, status, allowed.raw)
    if (code) assert.equal(allowed.body.error.code, code)
    if (code === "task_not_blocked") assert.equal(eventCount(board), beforeAllowed)
    const afterAllowed = (await readTask(board, id)).message.task
    assert.equal(afterAllowed.state, before.state)
    assert.equal(afterAllowed.for, before.for)
  })
}

test("block-until refuses the claimant of a task it does not own", async (t) => {
  const { board, id } = await strangerCase(t, async (made, task) => {
    assert.equal((await agent(made, "agent-b", "POST", `/board/api/tasks/${task}/claim`, { lease: 600 })).status, 200)
  })
  const refused = await blockUntil(board, id, { hours: 1 }, "agent-b")
  assert.equal(refused.status, 403, refused.raw)
  assert.equal(refused.body.error.code, "task_not_owned")
})
