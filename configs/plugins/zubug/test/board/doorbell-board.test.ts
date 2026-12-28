// The doorbell against the real board and proxy: a post wakes the watcher
// before the poll, a failing /events still delivers on the poll, and the held
// request aborts when the last session leaves or the plugin is disposed.
import { afterEach, describe, expect, test } from "bun:test"
import { cleanupAll } from "../harness.ts"
import { boardTimeout, startBoard, startPlugin, startProxy, until } from "./world.ts"

boardTimeout()

afterEach(cleanupAll)

const seams = { waitMs: 1000, gapMs: 100, retryMs: 100, maxRetryMs: 400 }

describe("doorbell on the board", () => {
  test("a post wakes the watcher before the 5 s poll", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const plugin = await startPlugin(proxy, { pollMs: 5000, doorbell: seams })
    const worker = await plugin.nameOf("ses_worker")
    await until("the doorbell holds /events", () => proxy.requests.some((one) => one.path.startsWith("/events")))

    const started = performance.now()
    const id = await plugin.create("ses_creator", { for: worker })
    const notice = await plugin.notice("ses_worker", /task assigned to you/)
    const elapsed = performance.now() - started

    expect(notice.text).toContain(`#${id}`)
    expect(elapsed).toBeLessThan(2000)
  }, 30_000)

  test("held /events failing still delivers on the poll", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    proxy.mode.failing = /GET \/board\/api\/events$/
    const plugin = await startPlugin(proxy, { pollMs: 500, doorbell: seams })
    const worker = await plugin.nameOf("ses_worker")
    await until("the first poll", () => proxy.requests.some((one) => one.profile === worker && one.path.startsWith("/me/inbox")))
    await until("a failed /events", () => proxy.requests.some((one) => one.path.startsWith("/events")))

    const started = performance.now()
    const id = await plugin.create("ses_creator", { for: worker })
    const notice = await plugin.notice("ses_worker", /task assigned to you/)
    const elapsed = performance.now() - started

    expect(notice.text).toContain(`#${id}`)
    expect(elapsed).toBeGreaterThanOrEqual(300)
    expect(elapsed).toBeLessThan(3000)
  }, 30_000)

  test("the last session leaving aborts the held request", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const skew = { ms: 0 }
    const plugin = await startPlugin(proxy, { pollMs: 500, skew, doorbell: seams })
    await plugin.nameOf("ses_worker")
    await until("the doorbell holds /events", () => proxy.requests.some((one) => one.path.startsWith("/events")))

    skew.ms = 2 * 60 * 60_000

    await until("the held request aborted", () => proxy.aborted.some((path) => path.startsWith("/events")))
  }, 30_000)

  test("dispose aborts the held request", async () => {
    const board = await startBoard()
    const proxy = startProxy(board)
    const plugin = await startPlugin(proxy, { pollMs: 5000, doorbell: seams })
    await plugin.nameOf("ses_worker")
    await until("the doorbell holds /events", () => proxy.requests.some((one) => one.path.startsWith("/events")))

    await plugin.stop()

    await until("the held request aborted", () => proxy.aborted.some((path) => path.startsWith("/events")))
  }, 30_000)
})
