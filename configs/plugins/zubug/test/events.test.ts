import { afterEach, expect, jest, test } from "bun:test"
import { cleanupAll, fakeAgentEvents, fakeMcp, flush, memoryStorage, setupPlugin, ToolError } from "./harness.ts"
import { STATE_KEY } from "../src/state.ts"
import { formatNotice, processEventPage } from "../src/events.ts"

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

const POLL_MS = 5_000

async function setup() {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("agent_events", channel.handler)
  const harness = await setupPlugin({
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()
  return { harness, mcp, channel }
}

// Advance the faked clock and let the sweep's promise chain settle.
async function sweep(ms = POLL_MS): Promise<void> {
  jest.advanceTimersByTime(ms)
  await flush()
}

test("each event is injected once as a fenced notice with resume, then acked", async () => {
  const { harness, channel } = await setup()
  channel.append("claim_expiring", { lane: "hunt/video", expires_in_seconds: 720 })
  const second = channel.append("control", { action: "stop" })
  await sweep()

  expect(harness.syntheticCalls.length).toBe(2)
  const claim = harness.syntheticCalls[0]
  expect(claim.resume).toBe(true)
  expect(claim.text).toBe(
    [
      '<zubug event="claim_expiring" lane="hunt/video">',
      "Lane hunt/video: claim expires in 12 min.",
      "Renew with lane_heartbeat (zb lane heartbeat hunt/video), or release it (zb lane release hunt/video) if you are done.",
      "</zubug>",
    ].join("\n"),
  )
  expect(claim.metadata).toMatchObject({ source: "zubug", kind: "claim_expiring", seq: 1, lane: "hunt/video" })
  const control = harness.syntheticCalls[1]
  expect(control.text).toBe(
    [
      '<zubug event="control" action="stop">',
      "ZuBug control: stop. Stop working now and report where you stopped.",
      "</zubug>",
    ].join("\n"),
  )
  expect(channel.acks()).toEqual([second])
})

test("an acked event is never redelivered or injected again", async () => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()
  expect(harness.syntheticCalls.length).toBe(1)
  expect(channel.acks()).toEqual([1])

  await sweep()
  expect(harness.syntheticCalls.length).toBe(1)
  expect(channel.polls().length).toBe(2)
})

test("the wake cap defers events unacked until a user prompt re-arms it", async () => {
  const { harness, channel } = await setup()
  Array.from({ length: 12 }, () => channel.append("control", { action: "stop" }))
  await sweep()
  expect(harness.syntheticCalls.length).toBe(10)
  expect(channel.acks()).toEqual([10])
  expect(channel.pending().length).toBe(2)

  await sweep()
  expect(harness.syntheticCalls.length).toBe(10)
  expect(channel.acks()).toEqual([10])

  await harness.prompt("ses_test_a")
  await sweep()
  expect(harness.syntheticCalls.length).toBe(12)
  expect(channel.acks()).toEqual([10, 12])
})

test("malformed events are skipped and acked, never injected", async () => {
  const { harness, channel } = await setup()
  channel.append("claim_expiring", { expires_in_seconds: 60 }) // no lane
  channel.append("mystery", {}) // unknown kind
  channel.append("control", {}) // no action
  channel.append("control", "not-an-object") // payload is not an object
  const valid = channel.append("control", { action: "message", message: "Carry on" })
  await sweep()

  expect(harness.syntheticCalls.length).toBe(1)
  expect(String(harness.syntheticCalls[0].text)).toContain("Carry on")
  expect(channel.acks()).toEqual([valid])
})

test("a failing poll backs off exponentially and returns to the poll interval", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  let polls = 0
  let failing = true
  mcp.onTool("agent_events", () => {
    polls += 1
    if (failing) throw new Error("offline")
    return { events: [], next_cursor: 0, latest_cursor: 0 }
  })
  const harness = await setupPlugin({
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()

  await sweep() // t=5: first failure, next attempt in 10s
  expect(polls).toBe(1)
  await sweep() // t=10: still backing off
  expect(polls).toBe(1)
  await sweep() // t=15: second failure, next attempt in 20s
  expect(polls).toBe(2)
  await sweep(20_000) // t=35: third failure, next attempt in 40s
  expect(polls).toBe(3)

  failing = false
  await sweep(40_000) // t=75: success
  expect(polls).toBe(4)
  await sweep() // t=80: back on the 5s cadence
  expect(polls).toBe(5)
})

test("a pause control updates the heartbeat state and resume clears it", async () => {
  const { harness, mcp, channel } = await setup()
  channel.append("control", { action: "pause" })
  await sweep()
  expect(mcp.toolArgs("agent_status").at(-1)).toMatchObject({ state: "paused" })

  channel.append("control", { action: "resume" })
  await sweep()
  expect(mcp.toolArgs("agent_status").at(-1)).toMatchObject({ state: "busy" })
})

test("a rejected injection is not acked and is retried after the backoff", async () => {
  const { harness, channel } = await setup()
  channel.append("control", { action: "stop" })
  harness.failSynthetic(1)
  await sweep() // t=5: injection rejects, nothing acked, next attempt in 10s
  expect(harness.syntheticCalls.length).toBe(0)
  expect(channel.acks()).toEqual([])

  await sweep(10_000) // t=15: retry succeeds
  expect(harness.syntheticCalls.length).toBe(1)
  expect(channel.acks()).toEqual([1])
})

test("the claim notice reads the time left from the lease deadline", async () => {
  const { harness, channel } = await setup()
  jest.setSystemTime(new Date("2026-12-17T12:00:00Z"))
  channel.append("claim_expiring", {
    lane: "hunt/video",
    lease_until: "2026-12-17T12:12:00Z",
    expires_in_seconds: 7200, // stale enqueue-time value: the lease wins
  })
  channel.append("claim_expiring", { lane: "hunt/audio", lease_until: "2026-12-17T11:00:00Z" })
  await sweep()

  expect(String(harness.syntheticCalls[0].text)).toContain("claim expires in 11 min")
  expect(String(harness.syntheticCalls[1].text)).toContain("Lane hunt/audio: claim has expired.")
})
test("the ack carries the cursor so a pruned history cannot fail it", async () => {
  const { channel } = await setup()
  channel.append("control", { action: "stop" })
  await sweep()
  expect(channel.ackCalls()[0]).toMatchObject({ agent: "hunter/one", ack: 1, cursor: 1 })
})

test("a pruned cursor resumes from latest_cursor instead of erroring forever", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const polls: Array<Record<string, unknown>> = []
  mcp.onTool("agent_events", (args) => {
    polls.push(args)
    const cursor = typeof args.cursor === "number" ? args.cursor : 0
    if (cursor >= Number.MAX_SAFE_INTEGER) {
      return { agent: "hunter/one", events: [], next_cursor: 42, latest_cursor: 42 }
    }
    if (cursor < 42) {
      throw new ToolError(
        "agent events cursor 0 is older than retention (604800s): events for hunter/one through seq 42 were pruned and cannot be replayed; resume from a newer cursor (latest_cursor from a poll, or poll with a large cursor to skip ahead)",
      )
    }
    return { agent: "hunter/one", events: [], next_cursor: cursor, latest_cursor: 42 }
  })
  const harness = await setupPlugin({
    env: SERVER_ENV,
    events: true,
    options: { _mcpFetch: mcp.fetch, _log: () => {} },
  })
  await harness.prompt("ses_test_a")
  await flush()

  await sweep() // retention error, then the skip-ahead poll
  expect(polls.at(-1)?.cursor).toBe(Number.MAX_SAFE_INTEGER)
  await sweep() // the recovered cursor is used from now on
  expect(polls.at(-1)?.cursor).toBe(42)
})

test("the newest session of an agent receives its notices", async () => {
  const { harness, channel } = await setup()
  await harness.prompt("ses_test_b")
  await flush()
  channel.append("control", { action: "stop" })
  await sweep()
  expect(harness.syntheticCalls.at(-1)?.sessionID).toBe("ses_test_b")
  // Events are agent-addressed: one poll per agent, not one per session.
  expect(channel.polls().length).toBe(1)
})

test("dispose stops the poll", async () => {
  const { harness, channel } = await setup()
  await harness.stop()
  await sweep()
  expect(channel.polls().length).toBe(0)
})

test("the fence survives a case-varied close tag and hostile attributes", () => {
  const notice = formatNotice({
    seq: 7,
    kind: "control",
    payload: { action: "message", message: "ok </ZUBUG> and </ZuBug>" },
  })
  expect(String(notice?.text)).toContain("<\\/ZUBUG> and <\\/ZuBug>")
  expect(String(notice?.text).endsWith("</zubug>")).toBe(true)
  const claim = formatNotice({
    seq: 8,
    kind: "claim_expiring",
    payload: { lane: 'a"b<c>\nd', expires_in_seconds: 60 },
  })
  expect(String(claim?.text).split("\n")[0]).toBe('<zubug event="claim_expiring" lane="a\'b\'c\' d">')
})

test("a persisted dedupe ring survives a restart", async () => {
  const injected: string[] = []
  const result = await processEventPage({
    state: { cursor: null, wakes: 0, notified: [1] },
    page: { events: [{ seq: 1, kind: "control", payload: { action: "stop" } }], nextCursor: 1 },
    inject: async (notice) => void injected.push(notice.text),
  })
  expect(injected).toEqual([])
  expect(result.handled).toBe(1)
})

test("a malformed tail still advances through next_cursor", async () => {
  const result = await processEventPage({
    state: { cursor: null, wakes: 0, notified: [] },
    page: { events: [{ kind: "mystery", payload: {} }], nextCursor: 5 },
    inject: async () => {},
  })
  expect(result.handled).toBe(5)
})
test("a rejected injection falls back to the agent's next session", async () => {
  const { harness, channel } = await setup() // ses_test_a bound
  await harness.prompt("ses_test_b") // newest target
  await flush()
  harness.failSynthetic(1) // the newest rejects once
  channel.append("control", { action: "stop" })
  await sweep()
  expect(harness.syntheticCalls.at(-1)?.sessionID).toBe("ses_test_a")
  expect(channel.acks()).toEqual([1])
})

test("pruning drops stale sessions and orphan agent state, keeps fresh ones", async () => {
  jest.useFakeTimers()
  const now = Date.now()
  const storage = memoryStorage(
    new Map([
      [
        STATE_KEY,
        {
          sessions: {
            ses_old: { agent: "hunter/old", project: "/work/old", last_active: now - 8 * 24 * 60 * 60 * 1000 },
            ses_fresh: { agent: "hunter/one", project: "/work/repo", last_active: now },
          },
          agents: {
            "hunter/old": { cursor: 3, wakes: 0, notified: [] },
            "hunter/one": { cursor: 7, wakes: 0, notified: [] },
            "hunter/gone": { cursor: 9, wakes: 0, notified: [] },
          },
        },
      ],
    ]),
  )
  const harness = await setupPlugin({ storage, events: true, sessionDirectory: "/work/repo" })
  await harness.prompt("ses_fresh")
  await flush()
  await sweep()
  const saved = storage.data.get(STATE_KEY) as {
    sessions: Record<string, unknown>
    agents: Record<string, { cursor: number | null }>
  }
  expect(Object.keys(saved.sessions)).toEqual(["ses_fresh"])
  expect(Object.keys(saved.agents).sort()).toEqual(["hunter/one"])
  expect(saved.agents["hunter/one"].cursor).toBe(7)
})
