import { afterEach, expect, jest, test } from "bun:test"
import { cleanupAll, fakeMcp, flush, scratchDir, setupPlugin } from "./harness.ts"
import { boardName } from "../src/board/names.ts"

afterEach(async () => {
  await cleanupAll()
  jest.useRealTimers()
})

const SERVER_ENV = {
  ZB_AGENT_ID: "hunter/one",
  ZUBUG_SERVER_URL: "http://127.0.0.1:1",
  ZUBUG_TOKEN: "test-token",
  HOSTNAME: "test-machine",
}
const NAME = boardName(SERVER_ENV, undefined, "ses_test_a")

test("a prompt reports busy immediately, then again on the 30s cadence", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  expect(mcp.toolArgs()).toEqual([
    { agent: NAME, machine: "test-machine", session: "ses_test_a", state: "busy" },
  ])

  jest.advanceTimersByTime(30_000)
  await flush()
  expect(mcp.toolArgs().length).toBe(2)

  jest.advanceTimersByTime(30_000)
  await flush()
  expect(mcp.toolArgs().length).toBe(3)
})

test("the idle hook reports idle and a context hook reports busy again", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  await harness.idle("ses_test_a")
  await flush()
  await harness.context("ses_test_a")
  await flush()
  expect(mcp.toolArgs().map((args) => args.state)).toEqual(["busy", "idle", "busy"])
})

test("an unconfigured server is never called", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  // A fresh directory: nothing ambient can configure a server for it.
  const harness = await setupPlugin({
    sessionDirectory: scratchDir("home"),
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  jest.advanceTimersByTime(120_000)
  await flush()
  expect(mcp.calls).toEqual([])
})

// Sessions share a name only while the board is off, here because it cannot start.
test("without a board, parent and subagent sessions share one presence row and never flap it", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    failingTransform: 2,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_parent")
  await flush()
  await harness.prompt("ses_child")
  await flush()
  // One shared agent: the child aggregates into the parent's row, one call.
  expect(mcp.toolArgs()).toEqual([
    { agent: "hunter/one", machine: "test-machine", session: "ses_parent", state: "busy" },
  ])

  await harness.idle("ses_parent")
  await flush()
  // The child is still busy: the row stays busy and the session field does not flap.
  expect(mcp.toolArgs().length).toBe(1)
  jest.advanceTimersByTime(30_000)
  await flush()
  expect(mcp.toolArgs().at(-1)).toMatchObject({ session: "ses_parent", state: "busy" })

  await harness.idle("ses_child")
  await flush()
  expect(mcp.toolArgs().at(-1)).toMatchObject({ session: "ses_parent", state: "idle" })
})

test("execution events map to busy and idle", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  const emit = async (type: string): Promise<void> => {
    harness.emit(type, "ses_test_a")
    await flush()
  }

  await emit("session.execution.started") // already busy: no duplicate beat
  await emit("session.execution.succeeded")
  await emit("session.execution.started")
  await emit("session.execution.failed")
  await emit("session.execution.started")
  await emit("session.idle")
  expect(mcp.toolArgs().map((args) => args.state)).toEqual([
    "busy",
    "idle",
    "busy",
    "idle",
    "busy",
    "idle",
  ])
})

test("events outside the subscribed idle set never flip the state", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  harness.emit("session.status", "ses_test_a")
  await flush()
  expect(mcp.toolArgs().map((args) => args.state)).toEqual(["busy"])
})

test("cleanup ends the event subscription", async () => {
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: fakeMcp().fetch, _log: () => {} },
  })
  expect(harness.eventReturns()).toBe(0)
  await harness.stop()
  // The plugin's own subscription, the board watcher's, and the board's
  // subagent tie subscription.
  expect(harness.eventReturns()).toBe(3)
})

test("an interrupted turn returns to idle", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  expect(mcp.toolArgs().at(-1)?.state).toBe("busy")
  // The idle hook does not run after an interruption; the execution event does.
  harness.emit("session.execution.interrupted", "ses_test_a")
  await flush()
  expect(mcp.toolArgs().at(-1)?.state).toBe("idle")
  expect(harness.sessionCalls).toEqual([])
})

test("a down server backs off and recovers without failing the agent", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  mcp.down(true)
  await harness.prompt("ses_test_a")
  await flush()
  expect(mcp.calls.length).toBe(1) // one failed initialize

  jest.advanceTimersByTime(30_000)
  await flush()
  expect(mcp.calls.length).toBe(1) // still backing off (the retry is at 60s)

  jest.advanceTimersByTime(30_000)
  await flush()
  expect(mcp.calls.length).toBe(2) // second attempt

  mcp.down(false)
  jest.advanceTimersByTime(120_000)
  await flush()
  expect(mcp.toolArgs().length).toBe(1) // recovered with a real beat

  jest.advanceTimersByTime(30_000)
  await flush()
  expect(mcp.toolArgs().length).toBe(2) // back on the normal cadence
})

test("no beat ever wakes or prompts the session", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await harness.context("ses_test_a")
  await harness.idle("ses_test_a")
  jest.advanceTimersByTime(120_000)
  await flush()
  expect(harness.sessionCalls).toEqual([])
})

test("cleanup stops the heartbeat", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({
    env: SERVER_ENV,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  await harness.stop()
  const calls = mcp.calls.length
  jest.advanceTimersByTime(600_000)
  await flush()
  expect(mcp.calls.length).toBe(calls)
})
