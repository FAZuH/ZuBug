// server.mjs as it ships, asked the way the proxy asks it: over its socket, with a role header.
// Needs `npm ci` here. Run with `node --test`.
import assert from "node:assert/strict"
import { spawn } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs"
import { request } from "node:http"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { test } from "node:test"
import { fileURLToPath } from "node:url"

const SERVER = fileURLToPath(new URL("server.mjs", import.meta.url))
const SETTINGS = "/board/api/zubug/settings"
const FILE = "zubug-settings.json"
const DEFAULTS = { claimMinutes: 60, claimWarnMinutes: 20, blockDays: 3, blockWarnHours: 24 }
const SHORT = { ...DEFAULTS, claimMinutes: 10 }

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

async function start(t, { dir = mkdtempSync(join(tmpdir(), "bt-")), file } = {}) {
  if (file !== undefined) writeFileSync(join(dir, FILE), file)
  // The socket path is relative: a Unix socket path has about 100 characters.
  const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", SERVER], {
    cwd: dir,
    env: { PATH: process.env.PATH, BOARD_DATA: dir, BOARD_SOCKET: "b.sock" },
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

  const send = (role, method, path, body, headers = {}) =>
    new Promise((resolve, reject) => {
      const sent = { host: "zubug.test", ...headers }
      for (const [name, value] of Object.entries(sent)) if (value === null) delete sent[name]
      if (role) sent["x-zubug-role"] = role
      if (role === "agent" && !("x-board-profile" in headers)) sent["x-board-profile"] = "agent-a"
      const text = body === undefined || typeof body === "string" ? body : JSON.stringify(body)
      // Node gives a GET or a PUT no length of its own when it has no body to count.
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
  return { dir, send, stop }
}

async function newTask(board) {
  const made = await board.send("agent", "POST", "/board/api/tasks", { channel: "hunts/x", text: "made-up task" })
  assert.equal(made.status, 201, made.raw)
  return made.body.task.id
}

/** How long a claim or renewal that was just answered lasts, to the nearest 10 seconds. */
const lasts = (answer) => Math.round((Date.parse(answer.body.claim?.until ?? answer.body.until) - Date.now()) / 10000) * 10

const claim = async (board, body, path = (id) => `tasks/${id}/claim`) => {
  const id = await newTask(board)
  return board.send("agent", "POST", `/board/api/${path(id)}`, body)
}

test("nothing saved: the person and an agent read the defaults", async (t) => {
  const board = await start(t)
  for (const [role, headers] of [["operator"], ["agent"], ["agent", { "x-board-profile": "" }], ["agent", { "x-board-profile": null }]]) {
    const read = await board.send(role, "GET", SETTINGS, undefined, headers)
    assert.equal(read.status, 200, role)
    assert.deepEqual(read.body, DEFAULTS)
  }
  assert.equal(existsSync(join(board.dir, FILE)), false)
})

test("what the person saves is read back by both, and stays over a restart", async (t) => {
  const board = await start(t)
  const times = { claimMinutes: 30, claimWarnMinutes: 10, blockDays: 14, blockWarnHours: 48 }
  const saved = await board.send("operator", "PUT", SETTINGS, { ...times, other: "ignored" })
  assert.equal(saved.status, 200, saved.raw)
  assert.deepEqual(saved.body, times)
  assert.deepEqual(JSON.parse(readFileSync(join(board.dir, FILE), "utf8")), times)
  assert.equal(statSync(join(board.dir, FILE)).mode & 0o777, 0o600)
  assert.deepEqual(readdirSync(board.dir).filter((name) => name.endsWith(".part")), [])
  assert.deepEqual((await board.send("agent", "GET", SETTINGS)).body, times)
  await board.stop()
  const again = await start(t, { dir: board.dir })
  assert.deepEqual((await again.send("operator", "GET", SETTINGS)).body, times)
})

for (const [edge, times] of [
  ["least", { claimMinutes: 10, claimWarnMinutes: 5, blockDays: 1, blockWarnHours: 1 }],
  ["most", { claimMinutes: 60, claimWarnMinutes: 30, blockDays: 30, blockWarnHours: 72 }],
]) {
  test(`the ${edge} allowed times can be saved`, async (t) => {
    const board = await start(t)
    const saved = await board.send("operator", "PUT", SETTINGS, times)
    assert.equal(saved.status, 200, saved.raw)
    assert.deepEqual(saved.body, times)
  })
}

test("an agent cannot save, nor a caller without a role", async (t) => {
  const board = await start(t)
  const forged = { "x-board-can": "*=all", "x-board-profile": "" }
  for (const headers of [{}, forged]) {
    const refused = await board.send("agent", "PUT", SETTINGS, SHORT, headers)
    assert.equal(refused.status, 403)
    assert.equal(refused.body.error.code, "operator_only")
    assert.equal(typeof refused.body.error.message, "string")
  }
  assert.equal((await board.send(undefined, "PUT", SETTINGS, SHORT)).status, 401)
  assert.equal((await board.send(undefined, "GET", SETTINGS)).status, 401)
  assert.equal(existsSync(join(board.dir, FILE)), false)
})

test("a save that is not four times in range changes nothing", async (t) => {
  const board = await start(t)
  assert.equal((await board.send("operator", "PUT", SETTINGS, SHORT)).status, 200)
  const { blockWarnHours, ...three } = DEFAULTS
  const bad = [
    ...Object.entries({ claimMinutes: [9, 61], claimWarnMinutes: [4, 31], blockDays: [0, 31], blockWarnHours: [0, 73] })
      .flatMap(([name, values]) => values.map((value) => ({ ...DEFAULTS, [name]: value }))),
    { ...DEFAULTS, claimMinutes: 30.5 },
    { ...DEFAULTS, claimMinutes: "30" },
    { ...DEFAULTS, claimMinutes: null },
    three,
    [],
    "null",
    "not json",
    "",
  ]
  for (const body of bad) {
    const refused = await board.send("operator", "PUT", SETTINGS, body)
    assert.equal(refused.status, 400, JSON.stringify(body))
    assert.equal(refused.body.error.code, "invalid_request")
    assert.ok(refused.body.error.message, JSON.stringify(body))
  }
  assert.deepEqual((await board.send("operator", "GET", SETTINGS)).body, SHORT)
})

test("the route takes GET and PUT only", async (t) => {
  const board = await start(t)
  for (const method of ["POST", "DELETE", "PATCH"]) {
    assert.equal((await board.send("operator", method, SETTINGS, SHORT)).status, 405, method)
  }
  assert.equal(existsSync(join(board.dir, FILE)), false)
})

test("a save that cannot be written answers 500 and the board stays up", async (t) => {
  const board = await start(t)
  mkdirSync(join(board.dir, FILE))
  const failed = await board.send("operator", "PUT", SETTINGS, SHORT)
  assert.equal(failed.status, 500)
  assert.equal((await board.send(undefined, "GET", "/healthz")).status, 200)
  assert.deepEqual(readdirSync(board.dir).filter((name) => name.endsWith(".part")), [])
})

test("nothing saved: a claim lasts as long as it did", async (t) => {
  const board = await start(t)
  assert.equal(lasts(await claim(board, { lease: 3600 })), 3600)
  assert.equal(lasts(await claim(board, {})), 900)
  assert.equal((await claim(board, { lease: 3601 })).status, 400)
})

for (const [name, body, path] of [
  ["a claim by number", { lease: 3600 }],
  ["a claim that names no length", {}],
  ["a claim with no body", undefined],
  ["a claim of the next task", { channel: "hunts/x", lease: 3600 }, () => "tasks/claim"],
  ["a task made with its claim", { channel: "hunts/x", text: "made-up task", claim: true, lease: 3600 }, () => "tasks"],
  ["a task made with its claim and no length", { channel: "hunts/x", text: "made-up task", claim: true }, () => "tasks"],
  ["a claim on a path with a slash at its end", { lease: 3600 }, (id) => `tasks/${id}/claim/`],
]) {
  test(`10 minutes saved: ${name} is cut to it`, async (t) => {
    const board = await start(t, { file: JSON.stringify(SHORT) })
    const answer = await claim(board, body, path)
    assert.ok(answer.status < 300, answer.raw)
    assert.equal(lasts(answer), 600)
  })
}

for (const [name, lease] of [["that asks for more", { lease: 3600 }], ["that names no length", {}]]) {
  test(`10 minutes saved: a renewal ${name} is cut to it`, async (t) => {
    const board = await start(t)
    const id = await newTask(board)
    const held = await board.send("agent", "POST", `/board/api/tasks/${id}/claim`, { lease: 3600 })
    // A running claim keeps its end until it is renewed.
    assert.equal((await board.send("operator", "PUT", SETTINGS, SHORT)).status, 200)
    const { epoch, token } = held.body.claim
    const renewed = await board.send("agent", "POST", `/board/api/tasks/${id}/renew`, { epoch, token, ...lease })
    assert.equal(renewed.status, 200, renewed.raw)
    assert.equal(lasts(renewed), 600)
  })
}

test("a shorter claim is left as asked, and a longer setting gives no longer default", async (t) => {
  const board = await start(t, { file: JSON.stringify(SHORT) })
  assert.equal(lasts(await claim(board, { lease: 60 })), 60)
  assert.equal((await board.send("operator", "PUT", SETTINGS, { ...DEFAULTS, claimMinutes: 30 })).status, 200)
  assert.equal(lasts(await claim(board, {})), 900)
  assert.equal(lasts(await claim(board, { lease: 3600 })), 1800)
})

test("what the board refused before, it still refuses", async (t) => {
  const board = await start(t, { file: JSON.stringify(SHORT) })
  for (const body of [{ lease: 3601 }, { lease: 29 }, { lease: "3600" }, "not json", []]) {
    assert.equal((await claim(board, body)).status, 400, JSON.stringify(body))
  }
  const notClaimed = await claim(board, { channel: "hunts/x", text: "made-up task", lease: 3600 }, () => "tasks")
  assert.equal(notClaimed.status, 400, notClaimed.raw)
})

for (const [name, file] of [
  ["not JSON", "{"],
  ["empty", ""],
  ["null", "null"],
  ["a list", "[10]"],
  ["above the range", JSON.stringify({ ...DEFAULTS, claimMinutes: 600 })],
  ["below the range", JSON.stringify({ ...DEFAULTS, claimMinutes: 1 })],
  ["text for a number", JSON.stringify({ ...DEFAULTS, claimMinutes: "10" })],
  ["a folder", undefined],
]) {
  test(`a settings file that is ${name} leaves the board up and the claim at 1 hour`, async (t) => {
    const dir = mkdtempSync(join(tmpdir(), "bt-"))
    if (file === undefined) mkdirSync(join(dir, FILE))
    const board = await start(t, { dir, file })
    assert.equal((await board.send(undefined, "GET", "/healthz")).status, 200)
    assert.deepEqual((await board.send("agent", "GET", SETTINGS)).body, DEFAULTS)
    assert.equal(lasts(await claim(board, { lease: 3600 })), 3600)
    assert.equal((await claim(board, { lease: 7200 })).status, 400)
  })
}

test("one time out of range does not undo the others", async (t) => {
  const board = await start(t, { file: JSON.stringify({ ...SHORT, blockDays: 99 }) })
  assert.deepEqual((await board.send("operator", "GET", SETTINGS)).body, SHORT)
})
