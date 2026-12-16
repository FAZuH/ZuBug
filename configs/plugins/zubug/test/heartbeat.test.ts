import { afterEach, expect, jest, test } from "bun:test"
import {
  createHeartbeat,
  HEARTBEAT_INTERVAL_MS,
  HEARTBEAT_MAX_BACKOFF_MS,
  type PresenceReport,
  type PresenceState,
} from "../src/heartbeat.ts"

// The real setImmediate, captured before fake timers replace the globals:
// flushing microtasks must not depend on the faked clock.
const realSetImmediate = globalThis.setImmediate
const flush = (): Promise<void> => new Promise((resolve) => realSetImmediate(resolve))

const AGENT = "hunter/one"

afterEach(() => {
  jest.useRealTimers()
})

test("beats every interval while an agent is tracked", async () => {
  jest.useFakeTimers()
  const reports: PresenceReport[] = []
  const heartbeat = createHeartbeat({ report: async (report) => void reports.push(report) })
  heartbeat.activity(AGENT, "ses_a", "busy")
  await flush()
  expect(reports).toEqual([{ agent: AGENT, session: "ses_a", state: "busy" }])
  jest.advanceTimersByTime(HEARTBEAT_INTERVAL_MS - 1)
  await flush()
  expect(reports.length).toBe(1)
  jest.advanceTimersByTime(1)
  await flush()
  expect(reports.length).toBe(2)
  heartbeat.stop()
})

test("one report per agent: the owner session stays and busy aggregates across its sessions", async () => {
  jest.useFakeTimers()
  const reports: PresenceReport[] = []
  const heartbeat = createHeartbeat({ report: async (report) => void reports.push(report) })
  heartbeat.activity(AGENT, "ses_parent", "busy")
  await flush()
  expect(reports).toEqual([{ agent: AGENT, session: "ses_parent", state: "busy" }])

  // A subagent session joins: the aggregate is still busy, so no new beat...
  heartbeat.activity(AGENT, "ses_child", "busy")
  await flush()
  expect(reports.length).toBe(1)

  // ...and the parent going idle does not clear it while the child runs.
  heartbeat.activity(AGENT, "ses_parent", "idle")
  await flush()
  expect(reports.length).toBe(1)

  heartbeat.activity(AGENT, "ses_child", "idle")
  await flush()
  expect(reports).toEqual([
    { agent: AGENT, session: "ses_parent", state: "busy" },
    { agent: AGENT, session: "ses_parent", state: "idle" },
  ])
  heartbeat.stop()
})

test("an idle non-owner session is pruned after a beat, the owner never is", async () => {
  jest.useFakeTimers()
  const heartbeat = createHeartbeat({ report: async () => {} })
  heartbeat.activity(AGENT, "ses_parent", "busy")
  heartbeat.activity(AGENT, "ses_child", "busy")
  await flush()
  expect(heartbeat.sessionsOf(AGENT)).toEqual(["ses_parent", "ses_child"])

  // The child finishing does not change the aggregate, so the prune runs on
  // the timer beat.
  heartbeat.activity(AGENT, "ses_child", "idle")
  await flush()
  expect(heartbeat.sessionsOf(AGENT)).toEqual(["ses_parent", "ses_child"])
  jest.advanceTimersByTime(HEARTBEAT_INTERVAL_MS)
  await flush()
  expect(heartbeat.sessionsOf(AGENT)).toEqual(["ses_parent"])

  // The owner stays even when idle.
  heartbeat.activity(AGENT, "ses_parent", "idle")
  await flush()
  expect(heartbeat.sessionsOf(AGENT)).toEqual(["ses_parent"])
  heartbeat.stop()
})

test("a down server backs off exponentially up to the cap, then recovers", async () => {
  jest.useFakeTimers()
  let attempts = 0
  let down = true
  const heartbeat = createHeartbeat({
    report: async () => {
      attempts += 1
      if (down) throw new Error("offline")
    },
  })
  heartbeat.activity(AGENT, "ses_a", "idle")
  await flush()
  expect(attempts).toBe(1)

  // first failure: 2x the interval
  jest.advanceTimersByTime(HEARTBEAT_INTERVAL_MS * 2 - 1)
  await flush()
  expect(attempts).toBe(1)
  jest.advanceTimersByTime(1)
  await flush()
  expect(attempts).toBe(2)

  // second failure: 4x the interval
  jest.advanceTimersByTime(HEARTBEAT_INTERVAL_MS * 4 - 1)
  await flush()
  expect(attempts).toBe(2)
  jest.advanceTimersByTime(1)
  await flush()
  expect(attempts).toBe(3)

  // third failure is capped at the maximum
  jest.advanceTimersByTime(HEARTBEAT_MAX_BACKOFF_MS - 1)
  await flush()
  expect(attempts).toBe(3)
  jest.advanceTimersByTime(1)
  await flush()
  expect(attempts).toBe(4)

  // a success returns to the normal cadence
  down = false
  jest.advanceTimersByTime(HEARTBEAT_MAX_BACKOFF_MS)
  await flush()
  expect(attempts).toBe(5)
  jest.advanceTimersByTime(HEARTBEAT_INTERVAL_MS)
  await flush()
  expect(attempts).toBe(6)
  heartbeat.stop()
})

test("a state change during backoff does not retry sooner", async () => {
  jest.useFakeTimers()
  let attempts = 0
  const heartbeat = createHeartbeat({
    report: async () => {
      attempts += 1
      throw new Error("offline")
    },
  })
  heartbeat.activity(AGENT, "ses_a", "idle")
  await flush()
  expect(attempts).toBe(1) // failure: the next attempt is 60s out
  jest.advanceTimersByTime(10_000)
  await flush()

  heartbeat.activity(AGENT, "ses_a", "busy")
  await flush()
  expect(attempts).toBe(1) // no immediate retry
  jest.advanceTimersByTime(HEARTBEAT_INTERVAL_MS * 2 - 10_000 - 1)
  await flush()
  expect(attempts).toBe(1)
  jest.advanceTimersByTime(1)
  await flush()
  expect(attempts).toBe(2) // the original 60s schedule held
  heartbeat.stop()
})

test("a state change during a beat coalesces into one follow-up beat", async () => {
  jest.useFakeTimers()
  const reports: PresenceState[] = []
  let release!: () => void
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  const heartbeat = createHeartbeat({
    report: async (report) => {
      reports.push(report.state)
      if (reports.length === 1) await gate
    },
  })
  heartbeat.activity(AGENT, "ses_a", "busy")
  await flush() // the first beat is in flight
  heartbeat.activity(AGENT, "ses_a", "idle")
  heartbeat.activity(AGENT, "ses_a", "busy")
  heartbeat.activity(AGENT, "ses_a", "idle")
  release()
  await flush()
  expect(reports).toEqual(["busy", "idle"])
  heartbeat.stop()
})

test("a pause holds through later activity and resume reports the aggregate", async () => {
  jest.useFakeTimers()
  const states: PresenceState[] = []
  const heartbeat = createHeartbeat({ report: async (report) => void states.push(report.state) })
  heartbeat.activity(AGENT, "ses_a", "busy")
  await flush()
  heartbeat.setState(AGENT, "paused")
  await flush()
  heartbeat.activity(AGENT, "ses_a", "idle")
  heartbeat.activity(AGENT, "ses_a", "busy")
  expect(heartbeat.stateOf(AGENT)).toBe("paused")
  heartbeat.setState(AGENT, "idle")
  expect(heartbeat.stateOf(AGENT)).toBe("busy")
  expect(states).toEqual(["busy", "paused", "busy"])
  heartbeat.stop()
})

test("a failing report is swallowed and handed to the log", async () => {
  jest.useFakeTimers()
  const errors: string[] = []
  const heartbeat = createHeartbeat({
    report: async () => {
      throw new Error("offline")
    },
    onError: (error) => void errors.push((error as Error).message),
  })
  heartbeat.activity(AGENT, "ses_a", "idle")
  await flush()
  expect(errors).toEqual(["offline"])
  expect(heartbeat.stateOf(AGENT)).toBe("idle")
  heartbeat.stop()
})

test("the beat timer is unref'd so it never holds the process open", async () => {
  const originalSetTimeout = globalThis.setTimeout
  const unrefs: number[] = []
  globalThis.setTimeout = ((callback: () => void, delay?: number) => {
    const handle = originalSetTimeout(callback, delay) as { unref?: () => void }
    const unref = handle.unref?.bind(handle)
    handle.unref = () => {
      unrefs.push(delay ?? 0)
      unref?.()
    }
    return handle
  }) as typeof setTimeout
  try {
    const heartbeat = createHeartbeat({ report: async () => {} })
    heartbeat.activity(AGENT, "ses_a", "idle")
    await flush()
    expect(unrefs).toEqual([HEARTBEAT_INTERVAL_MS])
    heartbeat.stop()
  } finally {
    globalThis.setTimeout = originalSetTimeout
  }
})

test("stop clears the timer: no beat runs after it", async () => {
  jest.useFakeTimers()
  let attempts = 0
  const heartbeat = createHeartbeat({
    report: async () => {
      attempts += 1
    },
  })
  heartbeat.activity(AGENT, "ses_a", "idle")
  await flush()
  expect(attempts).toBe(1)
  heartbeat.stop()
  jest.advanceTimersByTime(600_000)
  await flush()
  expect(attempts).toBe(1)
})
