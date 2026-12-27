// Issue #325: board times read by the plugin, block end and extension, block
// warnings, keeping the blocking session watched, and tasks whose block ended.
import { afterEach, describe, expect, test } from "bun:test"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { cleanupAll, scratchRepo, setupPlugin } from "../harness.ts"
import {
  boardTimeout,
  setLabels,
  startBoard,
  startPlugin,
  startProxy,
  taskOf,
  until,
  webBlock,
  type AgentOptions,
  type Plugin,
  type Proxy,
} from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const MINUTE = 60_000
const HOUR = 60 * MINUTE

async function world(options: AgentOptions = {}, setup: (proxy: Proxy) => void = () => {}) {
  const board = await startBoard()
  const proxy = startProxy(board)
  setup(proxy)
  const plugin = await startPlugin(proxy, options)
  return { board, proxy, plugin }
}

async function rounds(plugin: Plugin, proxy: Proxy, sessionID: string, count = 3) {
  const name = await plugin.nameOf(sessionID)
  const polls = () => proxy.requests.filter((one) => one.profile === name && one.path.startsWith("/me/inbox/events")).length
  const start = polls()
  await until(`${count} polls of ${name}`, () => polls() >= start + count)
}

const blockWarnings = (plugin: Plugin, sessionID: string) =>
  plugin.told(sessionID).filter((one) => /Block on #.*is about to end/.test(one.description))

describe("board times read from the server", () => {
  test("a custom claim length sets the default lease and its warning", async () => {
    const skew = { ms: 0 }
    const { board, proxy, plugin } = await world({ skew }, (proxy) => {
      proxy.mode.times = { claimMinutes: 30, claimWarnMinutes: 5, blockDays: 1, blockWarnHours: 2 }
    })
    const id = await plugin.create("ses_maker")

    const answer = await plugin.task("ses_worker", { action: "claim", id })

    const until = (await taskOf(board, id)).message.task.claim.until as string
    const secs = (Date.parse(until) - Date.now()) / 1000
    expect(answer).toContain(`You hold task #${id}`)
    expect(secs).toBeGreaterThan(29 * 60)
    expect(secs).toBeLessThanOrEqual(30 * 60 + 2)
    // The last third of a 30-minute claim is 10 minutes, so the 5-minute setting is the lead.
    skew.ms = 24 * MINUTE
    await rounds(plugin, proxy, "ses_worker")
    await Bun.sleep(80)
    expect(plugin.told("ses_worker").filter((one) => /is about to end/.test(one.description))).toHaveLength(0)
    skew.ms = 26 * MINUTE

    const warning = await plugin.notice("ses_worker", /is about to end/)

    expect(warning.resume).toBe(true)
    expect(warning.description).toContain(`Claim on #${id}`)
  })

  test("settings are read again after five minutes", async () => {
    const skew = { ms: 0 }
    const { board, proxy, plugin } = await world({ skew }, (proxy) => {
      proxy.mode.times = { claimMinutes: 20, claimWarnMinutes: 20, blockDays: 3, blockWarnHours: 24 }
    })
    const id = await plugin.create("ses_maker")
    await plugin.nameOf("ses_watch")
    proxy.mode.times = { claimMinutes: 30, claimWarnMinutes: 20, blockDays: 3, blockWarnHours: 24 }
    skew.ms = 5 * MINUTE + 1000

    await until(
      "a second settings read",
      () => proxy.requests.filter((one) => one.method === "GET" && one.path === "/zubug/settings").length >= 2,
    )
    const answer = await plugin.task("ses_worker", { action: "claim", id })

    const claimUntil = (await taskOf(board, id)).message.task.claim.until as string
    const secs = (Date.parse(claimUntil) - Date.now()) / 1000
    expect(answer).toContain(`You hold task #${id}`)
    expect(secs).toBeGreaterThan(29 * 60)
    expect(secs).toBeLessThanOrEqual(30 * 60 + 2)
  })

  test("an old server (404) keeps today's claim default and block with hours", async () => {
    const { board, proxy, plugin } = await world({}, (proxy) => {
      proxy.mode.old = true
    })
    const id = await plugin.create("ses_maker")

    await plugin.task("ses_worker", { action: "claim", id })
    const claim = (await taskOf(board, id)).message.task.claim
    const secs = (Date.parse(claim.until) - Date.now()) / 1000
    expect(secs).toBeGreaterThan(59 * 60)
    expect(secs).toBeLessThanOrEqual(60 * 60 + 2)

    const answer = await plugin.task("ses_worker", { action: "block", id, hours: 1, note: "waiting" })

    expect(answer).toContain(`Blocked #${id}`)
    expect((await taskOf(board, id)).message.task.state).toBe("blocked")
    expect((await taskOf(board, id)).message.labels["block-until"]).toBeUndefined()
    await expect(plugin.task("ses_worker", { action: "renew", id })).rejects.toThrow(/does not hold task/)
    expect(proxy.requests.some((one) => one.method === "GET" && one.path === "/zubug/settings")).toBe(true)
    expect(proxy.requests.some((one) => one.method === "POST" && one.path === `/tasks/${id}/block-until`)).toBe(true)
  })

  test("an unreachable server at start leaves the board up with the defaults", async () => {
    const project = scratchRepo()
    mkdirSync(join(project, ".opencode/zubug"), { recursive: true })
    writeFileSync(
      join(project, ".opencode/zubug/plugin.json"),
      JSON.stringify({ url: "http://127.0.0.1:1/mcp", token: "made-up-token" }),
    )

    const plugin = await setupPlugin({
      sessionDirectory: project,
      options: { _board: { pollMs: 20, retryMs: 0 }, _log: () => {} },
    })

    expect(plugin.tools.has("zboard_task")).toBe(true)
    await plugin.stop()
  })
})

describe("blocking with an end", () => {
  test("block with hours sets its end, and an extension moves it and shows in the thread", async () => {
    const { board, proxy, plugin } = await world({}, (proxy) => {
      proxy.mode.blocks = true
    })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_worker", { action: "claim", id })
    const worker = await plugin.nameOf("ses_worker")

    const answer = await plugin.task("ses_worker", { action: "block", id, hours: 1, note: "waiting" })

    expect(answer).toContain(`Blocked #${id}`)
    expect(answer).toContain("until")
    const first = (await taskOf(board, id)).message.labels
    const until1 = first["block-until"] as string
    expect(first["blocked-by"]).toBe(worker)
    expect(first["blocked-at"]).toBeTruthy()
    const secs = (Date.parse(until1) - Date.now()) / 1000
    expect(secs).toBeGreaterThan(59 * 60)
    expect(secs).toBeLessThanOrEqual(60 * 60 + 5)
    expect(proxy.mode.blockCalls.at(-1)).toEqual({ id, body: { hours: 1 } })

    const extended = await plugin.task("ses_worker", { action: "renew", id, hours: 3, note: "more time" })

    expect(extended).toContain(`#${id}`)
    expect(extended).toContain("until")
    const second = (await taskOf(board, id)).message.labels
    const until2 = second["block-until"] as string
    expect(Date.parse(until2) - Date.parse(until1)).toBeGreaterThan(2 * HOUR - 5000)
    expect(Date.parse(until2) - Date.parse(until1)).toBeLessThan(2 * HOUR + 5000)
    expect(second["blocked-by"]).toBe(worker)
    expect(proxy.mode.blockCalls.at(-1)).toEqual({ id, body: { hours: 3 } })
    const replies = ((await taskOf(board, id)).replies as Array<{ text: string }>).map((one) => one.text).join("\n")
    expect(replies).toContain("Block extended until")
    expect(replies).toContain("more time")

    await plugin.task("ses_worker", { action: "renew", id })

    expect(proxy.mode.blockCalls.at(-1)).toEqual({ id, body: {} })
    const third = (await taskOf(board, id)).message.labels
    const secs3 = (Date.parse(third["block-until"]) - Date.now()) / 1000
    expect(secs3).toBeGreaterThan(72 * 3600 - 10)
    expect(secs3).toBeLessThanOrEqual(72 * 3600 + 10)
    const shown = ((await taskOf(board, id)).replies as Array<{ text: string }>).filter((one) =>
      one.text.includes("Block extended until"),
    )
    expect(shown).toHaveLength(2)
  })

  test("a block with no hours uses the board's block length", async () => {
    const { board, proxy, plugin } = await world({}, (proxy) => {
      proxy.mode.blocks = true
      proxy.mode.times = { claimMinutes: 60, claimWarnMinutes: 20, blockDays: 2, blockWarnHours: 24 }
    })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_worker", { action: "claim", id })

    await plugin.task("ses_worker", { action: "block", id, note: "wait" })

    expect(proxy.mode.blockCalls.at(-1)).toEqual({ id, body: {} })
    const labels = (await taskOf(board, id)).message.labels
    const secs = (Date.parse(labels["block-until"]) - Date.now()) / 1000
    expect(secs).toBeGreaterThan(48 * 3600 - 10)
    expect(secs).toBeLessThanOrEqual(48 * 3600 + 10)
  })
})

describe("block warning", () => {
  test("is sent once near the end, wakes the blocker, and names the end", async () => {
    const skew = { ms: 0 }
    const { board, proxy, plugin } = await world({ skew }, (proxy) => {
      proxy.mode.blocks = true
      proxy.mode.times = { claimMinutes: 60, claimWarnMinutes: 20, blockDays: 3, blockWarnHours: 24 }
    })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_worker", { action: "claim", id })
    await plugin.task("ses_worker", { action: "block", id, hours: 1, note: "wait" })
    const until = (await taskOf(board, id)).message.labels["block-until"] as string
    // 21 minutes left is more than the 20-minute last-third lead.
    skew.ms = 39 * MINUTE
    await rounds(plugin, proxy, "ses_worker")
    await Bun.sleep(80)
    expect(blockWarnings(plugin, "ses_worker")).toHaveLength(0)
    skew.ms = 41 * MINUTE

    const warning = await plugin.notice("ses_worker", /Block on #.*is about to end/)

    expect(warning.resume).toBe(true)
    expect(warning.text).toContain(until.slice(0, 16).replace("T", " "))
    expect(warning.text).toContain("renew")
    expect(warning.text).toContain("unblock")
    await rounds(plugin, proxy, "ses_worker", 5)
    await Bun.sleep(80)
    expect(blockWarnings(plugin, "ses_worker")).toHaveLength(1)
  })

  test("a block made on the web warns the task's creator", async () => {
    const skew = { ms: 0 }
    const { board, plugin } = await world({ skew })
    const id = await plugin.create("ses_maker")
    await webBlock(board, id, "waiting for account")
    const now = Date.now()
    await setLabels(board, id, {
      set: { "block-until": new Date(now + HOUR).toISOString(), "blocked-at": new Date(now).toISOString() },
    })
    skew.ms = 41 * MINUTE

    const warning = await plugin.notice("ses_maker", /Block on #.*is about to end/)

    expect(warning.resume).toBe(true)
    expect((await taskOf(board, id)).message.labels["blocked-by"]).toBeUndefined()
  })

  test("the session that blocked stays watched while its block is open", async () => {
    const skew = { ms: 0 }
    const { proxy, plugin } = await world({ skew }, (proxy) => {
      proxy.mode.blocks = true
      proxy.mode.times = { claimMinutes: 60, claimWarnMinutes: 20, blockDays: 3, blockWarnHours: 1 }
    })
    const id = await plugin.create("ses_maker")
    await plugin.task("ses_worker", { action: "claim", id })
    await plugin.task("ses_worker", { action: "block", id, hours: 3, note: "wait" })
    const worker = await plugin.nameOf("ses_worker")
    const polls = () => proxy.requests.filter((one) => one.profile === worker && one.path.startsWith("/me/inbox/events")).length

    // Past the hour an idle session that only blocked a task used to be dropped after.
    skew.ms = 2 * HOUR
    await Bun.sleep(250)
    const before = polls()
    await Bun.sleep(250)
    expect(polls()).toBeGreaterThan(before)

    // 59 minutes left is inside the last third (1 hour of a 3-hour block).
    skew.ms = 2 * HOUR + MINUTE
    const warning = await plugin.notice("ses_worker", /Block on #.*is about to end/)

    expect(warning.resume).toBe(true)
  })
})

describe("a block that ended", () => {
  test("is not handed out by kind or wake, and claim or release clears its mark", async () => {
    const { board, proxy, plugin } = await world()
    const id = await plugin.create("ses_maker", { kind: "audit" })
    await plugin.task("ses_worker", { action: "block", id, note: "wait" })
    await plugin.task("ses_new", { action: "unblock", id })
    await setLabels(board, id, { set: { "block-ended": "1" } })

    const answer = await plugin.task("ses_two", { action: "claim", kind: "audit" })

    expect(answer).toContain("No audit task is left to claim")
    expect(answer).toContain(`#${id}`)
    expect(answer).not.toContain("You hold task")

    await plugin.call("ses_waiter", "zboard_tasks", { kind: "audit", wake: true })
    const waiter = await plugin.nameOf("ses_waiter")
    const polls = () => proxy.requests.filter((one) => one.profile === waiter && one.path.startsWith("/me/inbox/events")).length
    const start = polls()
    await until("waiter polls", () => polls() >= start + 4)
    expect(plugin.told("ses_waiter").some((one) => /new ready task/.test(one.description))).toBe(false)

    const got = await plugin.task("ses_two", { action: "claim", id })

    expect(got).toContain(`You hold task #${id}`)
    expect((await taskOf(board, id)).message.labels["block-ended"]).toBeUndefined()

    await setLabels(board, id, { set: { "block-ended": "1" } })
    await plugin.task("ses_two", { action: "release", id, note: "back" })

    expect((await taskOf(board, id)).message.labels["block-ended"]).toBeUndefined()
  })
})
