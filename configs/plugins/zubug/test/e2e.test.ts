import { afterEach, expect, jest, test } from "bun:test"
import { cleanupAll, fakeAgentEvents, fakeMcp, flush, setupPlugin } from "./harness.ts"
import { boardName } from "../src/board/names.ts"

afterEach(async () => {
  await cleanupAll()
  jest.useRealTimers()
})

const SERVER_ENV = {
  ZB_AGENT_ID: "hunter/one",
  ZUBUG_SERVER_URL: "http://zubug.example.test:8787",
  ZUBUG_TOKEN: "test-token",
  HOSTNAME: "test-machine",
}

const NAME = boardName(SERVER_ENV, undefined, "ses_test_a")

const POLL_MS = 5_000

// Advance the faked clock and let the poller's and heartbeat's promise chains
// settle: every await in both paths is a microtask, so one macrotask flush is
// enough.
async function sweep(ms = POLL_MS): Promise<void> {
  jest.advanceTimersByTime(ms)
  await flush()
}

// One hunter session end to end, both channels at once: the heartbeat pushes
// presence through report_presence while the poller pulls addressed events and
// injects them as notices - through the same fake MCP transport.
test("one scenario drives status push and notice injection together", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("poll_events", channel.handler)
  const harness = await setupPlugin({
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })

  // A user prompt binds the session and reports busy before any event exists.
  await harness.prompt("ses_test_a")
  await flush()
  expect(mcp.toolArgs("report_presence")).toEqual([
    { agent: NAME, machine: "test-machine", session: "ses_test_a", state: "busy" },
  ])

  // An operator message is enqueued: the poller injects one fenced notice
  // into the session and acks it.
  channel.append("control", { action: "message", text: "Tighten the proof" })
  await sweep()
  expect(harness.syntheticCalls.length).toBe(1)
  expect(harness.syntheticCalls[0]).toMatchObject({ sessionID: "ses_test_a", resume: true })
  expect(String(harness.syntheticCalls[0].text)).toBe(
    ['<zubug event="control" action="message">', "Tighten the proof", "</zubug>"].join("\n"),
  )
  expect(channel.acks()).toEqual([1])

  // A pause control both injects its notice and turns the presence row paused.
  channel.append("control", { action: "pause" })
  await sweep()
  expect(String(harness.syntheticCalls[1].text)).toContain("ZuBug control: pause.")
  expect(mcp.toolArgs("report_presence").at(-1)).toMatchObject({ state: "paused" })

  // Resume clears the pause: the aggregate returns to busy (the turn runs on).
  channel.append("control", { action: "resume" })
  await sweep()
  expect(String(harness.syntheticCalls[2].text)).toContain("ZuBug control: resume.")
  expect(mcp.toolArgs("report_presence").at(-1)).toMatchObject({ state: "busy" })

  // The wake budget (10 per prompt) stands at 3: seven of the next ten
  // messages are injected and acked, three stay deferred. Messages are not
  // operator controls, so they spend the budget.
  for (let i = 0; i < 10; i += 1) channel.append("control", { action: "message", message: `note ${i}` })
  await sweep()
  expect(harness.syntheticCalls.length).toBe(10)
  expect(channel.acks()).toEqual([1, 2, 3, 10])
  expect(channel.pending().length).toBe(3)

  // The budget is spent: the poll injects nothing, acks nothing and leaves
  // the three events pending.
  await sweep()
  expect(harness.syntheticCalls.length).toBe(10)
  expect(channel.acks()).toEqual([1, 2, 3, 10])

  // The next user prompt re-arms the budget; the deferred events follow.
  await harness.prompt("ses_test_a")
  await sweep()
  expect(harness.syntheticCalls.length).toBe(13)
  expect(channel.acks()).toEqual([1, 2, 3, 10, 13])

  // A drained channel: an empty page injects nothing and acks nothing.
  await sweep()
  expect(harness.syntheticCalls.length).toBe(13)
  expect(channel.acks()).toEqual([1, 2, 3, 10, 13])
})

test("the presence toolset is asked for in the URL", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const harness = await setupPlugin({ env: SERVER_ENV, options: { _mcpFetch: mcp.fetch, _log: () => {} } })
  await harness.prompt("ses_url")
  await flush()

  expect(mcp.toolCalls("report_presence").length).toBeGreaterThan(0)
  expect(new Set(mcp.urls())).toEqual(new Set(["http://zubug.example.test:8787/?toolsets=presence"]))
})

test("a server from before the toolsets is called by the old tool names", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.lacks("report_presence", "poll_events")
  mcp.onTool("agent_events", channel.handler)
  const harness = await setupPlugin({
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_old")
  await flush()
  channel.append("control", { action: "pause" })
  jest.advanceTimersByTime(5_000)
  await flush()

  expect(mcp.toolCalls("agent_status").length).toBeGreaterThan(0)
  await expect(harness.executeBefore({ sessionID: "ses_old", tool: "edit" })).rejects.toThrow(/paused/)
  expect(channel.acks().length).toBeGreaterThan(0)
})
