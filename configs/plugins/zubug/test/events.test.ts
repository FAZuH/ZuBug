import { afterEach, expect, jest, test } from "bun:test"
import { cleanupAll, fakeAgentEvents, fakeMcp, flush, memoryStorage, setupPlugin, ToolError } from "./harness.ts"
import { STATE_KEY } from "../src/state.ts"
import { formatNotice, processEventPage } from "../src/events.ts"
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

const POLL_MS = 5_000

async function setup(options: { failingTransform?: number } = {}) {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const channel = fakeAgentEvents()
  mcp.onTool("poll_events", channel.handler)
  const harness = await setupPlugin({
    ...options,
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
  channel.append("control", { action: "message", text: "Tighten the proof" })
  const second = channel.append("control", { action: "stop" })
  await sweep()

  expect(harness.syntheticCalls.length).toBe(2)
  const message = harness.syntheticCalls[0]
  expect(message.resume).toBe(true)
  expect(message.text).toBe(['<zubug event="control" action="message">', "Tighten the proof", "</zubug>"].join("\n"))
  expect(message.metadata).toMatchObject({ source: "zubug", kind: "control", seq: 1, action: "message" })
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
  // Messages are not operator controls, so they spend the wake budget.
  Array.from({ length: 12 }, (_, i) =>
    channel.append("control", { action: "message", message: `notice ${i}` }),
  )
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

test("an operator control runs past a blocked notice without acking it", async () => {
  const injected: string[] = []
  const result = await processEventPage({
    state: { cursor: null, wakes: 10, notified: [] },
    page: {
      events: [
        { seq: 1, kind: "control", payload: { action: "message", text: "later" } },
        { seq: 2, kind: "control", payload: { action: "resume" } },
      ],
      nextCursor: 2,
    },
    inject: async (notice) => void injected.push(String(notice.metadata.action)),
  })
  expect(injected).toEqual(["resume"])
  expect(result.blocked).toBe(true)
  expect(result.handled).toBe(0)
})

test("malformed events are skipped and acked, never injected", async () => {
  const { harness, channel } = await setup()
  channel.append("mystery", {}) // unknown kind
  channel.append("control", {}) // no action
  channel.append("control", "not-an-object") // payload is not an object
  channel.append("control", { action: "message" }) // no text
  const valid = channel.append("control", { action: "message", message: "Carry on" })
  await sweep()

  expect(harness.syntheticCalls.length).toBe(1)
  expect(String(harness.syntheticCalls[0].text)).toContain("Carry on")
  expect(channel.acks()).toEqual([valid])
})

test("a web message control reaches the agent from the payload the server stores", async () => {
  const { harness, channel } = await setup()
  // The exact payload of the `control` event zb serve writes for
  // POST /api/agents/{name}/control {action: "message", command_id, text}
  // (crates/server/src/web.rs): the message lives in `text`, not `message`.
  const seq = channel.append("control", {
    text: "tighten the PoC",
    action: "message",
    command_id: "cmd-msg",
    actor: "web",
    queued_at: "2026-12-17T12:00:00Z",
  })
  await sweep()

  expect(harness.syntheticCalls.length).toBe(1)
  expect(String(harness.syntheticCalls[0].text)).toContain("tighten the PoC")
  expect(channel.acks()).toEqual([seq])
})

test("a failing poll backs off exponentially and returns to the poll interval", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  let polls = 0
  let failing = true
  mcp.onTool("poll_events", () => {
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
  expect(mcp.toolArgs("report_presence").at(-1)).toMatchObject({ state: "paused" })

  channel.append("control", { action: "resume" })
  await sweep()
  expect(mcp.toolArgs("report_presence").at(-1)).toMatchObject({ state: "busy" })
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

test("the ack carries the cursor so a pruned history cannot fail it", async () => {
  const { channel } = await setup()
  channel.append("control", { action: "stop" })
  await sweep()
  expect(channel.ackCalls()[0]).toMatchObject({ agent: boardName(SERVER_ENV, undefined, "ses_test_a"), ack: 1, cursor: 1 })
})

test("a pruned cursor resumes from latest_cursor instead of erroring forever", async () => {
  jest.useFakeTimers()
  const mcp = fakeMcp()
  const polls: Array<Record<string, unknown>> = []
  mcp.onTool("poll_events", (args) => {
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

// Sessions share a name only while the board is off, here because it cannot start.
const SHARED = { failingTransform: 2 }

test("the newest session of an agent receives its notices", async () => {
  const { harness, channel } = await setup(SHARED)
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
  const { harness, channel } = await setup(SHARED) // ses_test_a bound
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

test("lane events are acked without a notice, a wake or a log line", async () => {
  const logged: string[] = []
  const state = { cursor: null, wakes: 0, notified: [] as number[] }
  const injected: string[] = []

  const result = await processEventPage({
    state,
    page: {
      events: [
        { seq: 1, kind: "claim_expiring", payload: { lane: "hunt/video", expires_in_seconds: 60 } },
        { seq: 2, kind: "assignment", payload: { lane: "hunt/video", expires_in_seconds: 60 } },
        { seq: 3, kind: "control", payload: { action: "focus_lane", lane: "hunt/video" } },
      ],
      nextCursor: 3,
    },
    inject: async (notice) => void injected.push(notice.text),
    log: (message) => logged.push(message),
  })

  expect(injected).toEqual([])
  expect(logged).toEqual([])
  expect(state.wakes).toBe(0)
  expect(result.handled).toBe(3)
})
