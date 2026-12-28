// The doorbell's own rules: one held request, leader only, a session needed,
// rate-limited wakes, backoff, cursor recovery, timeout and abort.
import { afterEach, describe, expect, test } from "bun:test"
import type { Clock, Host } from "../../lib/host.ts"
import { boardWording } from "../../lib/notices.ts"
import { RUNTIME_VERSION, startWatcher, type Settings, type Watcher } from "../../lib/watcher.ts"
import { startDoorbell } from "../../src/board/doorbell.ts"
import { fakeEvents } from "../harness.ts"

const stops: Array<() => void> = []
afterEach(() => {
  for (const stop of stops.splice(0)) stop()
})

function fakeClock() {
  let now = 0
  let next = 1
  const timers = new Map<number, { at: number; run: () => void }>()
  const clock: Clock = {
    now: () => now,
    monotonic: () => now,
    setTimeout: (run, ms) => {
      const id = next++
      timers.set(id, { at: now + ms, run })
      return id
    },
    clearTimeout: (id) => void timers.delete(id as number),
  }
  const flush = async () => {
    for (let i = 0; i < 4; i++) await Bun.sleep(0)
  }
  const advance = async (ms: number) => {
    const end = now + ms
    for (;;) {
      await flush()
      let nextTimer: [number, { at: number; run: () => void }] | undefined
      for (const entry of timers) {
        if (entry[1].at <= end && (!nextTimer || entry[1].at < nextTimer[1].at)) nextTimer = entry
      }
      if (!nextTimer) break
      const [id, timer] = nextTimer
      timers.delete(id)
      now = timer.at
      timer.run()
    }
    now = end
    await flush()
  }
  return { clock, advance, flush, timers }
}

function fakeWatcher() {
  const sessions: Record<string, unknown> = {}
  let leading = true
  let wakes = 0
  const watcher = {
    sessions,
    leads: () => leading,
    wake: () => {
      wakes += 1
    },
  } as unknown as Watcher
  return {
    watcher,
    sessions,
    setLeading: (value: boolean) => {
      leading = value
    },
    wakes: () => wakes,
  }
}

function fakeFetch() {
  const calls: Array<{ url: string; init: RequestInit; signal: AbortSignal }> = []
  let handler: (call: { url: string; init: RequestInit; signal: AbortSignal }) => Promise<Response> | Response = () =>
    Response.json({ events: [], cursor: "1" })
  const fetch = (url: string, init: RequestInit) => {
    const signal = init.signal as AbortSignal
    const call = { url, init, signal }
    calls.push(call)
    return new Promise<Response>((resolve, reject) => {
      if (signal.aborted) return reject(new DOMException("aborted", "AbortError"))
      const onAbort = () => reject(new DOMException("aborted", "AbortError"))
      signal.addEventListener("abort", onAbort, { once: true })
      Promise.resolve(handler(call)).then(
        (response) => {
          signal.removeEventListener("abort", onAbort)
          resolve(response)
        },
        (error) => {
          signal.removeEventListener("abort", onAbort)
          reject(error)
        },
      )
    })
  }
  return {
    fetch,
    calls,
    setHandler: (next: typeof handler) => {
      handler = next
    },
  }
}

function heldResponse() {
  let release!: (response: Response) => void
  const promise = new Promise<Response>((resolve) => {
    release = resolve
  })
  return { promise, release }
}

function doorbellWorld(seams: Parameters<typeof startDoorbell>[0]["seams"] = {}) {
  const clock = fakeClock()
  const w = fakeWatcher()
  const f = fakeFetch()
  const doorbell = startDoorbell({
    url: "http://board.test/board/api",
    token: () => "token",
    fetch: f.fetch,
    watcher: () => w.watcher,
    clock: clock.clock,
    seams: { waitMs: 1000, gapMs: 100, retryMs: 100, maxRetryMs: 400, ...seams },
  })
  stops.push(() => doorbell.stop())
  return { clock, w, f, doorbell }
}

describe("doorbell", () => {
  test("no held request without a session", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    doorbell.check()
    await clock.flush()
    expect(f.calls).toHaveLength(0)

    w.sessions.ses_a = {}
    doorbell.check()
    await clock.flush()
    expect(f.calls).toHaveLength(1)
  })

  test("only the leader holds a request", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    w.setLeading(false)
    doorbell.check()
    await clock.flush()
    expect(f.calls).toHaveLength(0)

    w.setLeading(true)
    doorbell.check()
    await clock.flush()
    expect(f.calls).toHaveLength(1)
  })

  test("one held request at a time", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    const held = heldResponse()
    f.setHandler(() => held.promise)
    doorbell.check()
    await clock.flush()
    doorbell.check()
    doorbell.check()
    await clock.flush()
    expect(f.calls).toHaveLength(1)

    held.release(Response.json({ events: [], cursor: "1" }))
    await clock.advance(0)
    expect(f.calls).toHaveLength(2)
  })

  test("events wake the watcher and advance the cursor", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    let n = 0
    const held = heldResponse()
    f.setHandler(() => {
      n += 1
      if (n === 1) return Response.json({ events: [{ type: "message.posted" }], cursor: "5" })
      return held.promise
    })
    doorbell.check()
    await clock.flush()
    expect(w.wakes()).toBe(1)
    expect(f.calls[0]!.url).not.toContain("after=")
    expect(f.calls[0]!.url).toContain("wait=1")

    await clock.advance(0)
    expect(f.calls[1]!.url).toContain("after=5")
  })

  test("wakes are at least a gap apart, with one trailing wake", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    let n = 0
    const held = heldResponse()
    f.setHandler(() => {
      n += 1
      if (n <= 3) return Response.json({ events: [{ type: "message.posted" }], cursor: String(n) })
      return held.promise
    })
    doorbell.check()
    await clock.flush()
    expect(w.wakes()).toBe(1)

    await clock.advance(0)
    await clock.advance(0)
    await clock.advance(0)
    expect(w.wakes()).toBe(1)
    expect([...clock.timers.values()].filter((timer) => timer.at === 100)).toHaveLength(1)

    await clock.advance(100)
    expect(w.wakes()).toBe(2)
  })

  test("a failure backs off and keeps one retry timer", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    f.setHandler(() => new Response("bad gateway", { status: 502 }))
    doorbell.check()
    await clock.flush()
    expect(f.calls).toHaveLength(1)
    expect([...clock.timers.values()].map((timer) => timer.at)).toEqual([100])

    doorbell.check()
    doorbell.check()
    expect([...clock.timers.values()].map((timer) => timer.at)).toEqual([100])

    await clock.advance(100)
    expect(f.calls).toHaveLength(2)
    expect([...clock.timers.values()].map((timer) => timer.at)).toEqual([300])

    await clock.advance(200)
    expect(f.calls).toHaveLength(3)
    expect([...clock.timers.values()].map((timer) => timer.at)).toEqual([700])
  })

  test("invalid_cursor drops the cursor and retries at once", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    let n = 0
    const held = heldResponse()
    f.setHandler(() => {
      n += 1
      if (n === 1) return Response.json({ events: [], cursor: "5" })
      if (n === 2) return Response.json({ error: { code: "invalid_cursor" } }, { status: 400 })
      return held.promise
    })
    doorbell.check()
    await clock.flush()
    await clock.advance(0)
    expect(f.calls[1]!.url).toContain("after=5")

    await clock.advance(0)
    expect(f.calls[2]!.url).not.toContain("after=")
  })

  test("a 502 keeps the cursor and retries with it", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    let n = 0
    const held = heldResponse()
    f.setHandler(() => {
      n += 1
      if (n === 1) return Response.json({ events: [], cursor: "5" })
      if (n === 2) return new Response("bad gateway", { status: 502 })
      return held.promise
    })
    doorbell.check()
    await clock.flush()
    await clock.advance(0)
    expect(f.calls[1]!.url).toContain("after=5")

    await clock.advance(100)
    expect(f.calls[2]!.url).toContain("after=5")
  })

  test("stop aborts the held request", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    const held = heldResponse()
    f.setHandler(() => held.promise)
    doorbell.check()
    await clock.flush()
    expect(f.calls[0]!.signal.aborted).toBe(false)

    doorbell.stop()
    expect(f.calls[0]!.signal.aborted).toBe(true)
    await clock.flush()
    expect(f.calls).toHaveLength(1)
  })

  test("the last session leaving aborts the held request", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    const held = heldResponse()
    f.setHandler(() => held.promise)
    doorbell.check()
    await clock.flush()
    expect(f.calls).toHaveLength(1)

    delete w.sessions.ses_a
    doorbell.check()
    expect(f.calls[0]!.signal.aborted).toBe(true)
    await clock.flush()
    expect(f.calls).toHaveLength(1)
  })

  test("the request times out above the wait and retries", async () => {
    const { clock, w, f, doorbell } = doorbellWorld()
    w.sessions.ses_a = {}
    const held = heldResponse()
    f.setHandler(() => held.promise)
    doorbell.check()
    await clock.flush()
    expect([...clock.timers.values()].map((timer) => timer.at)).toEqual([6000])

    await clock.advance(6000)
    expect(f.calls[0]!.signal.aborted).toBe(true)
    expect([...clock.timers.values()].map((timer) => timer.at)).toEqual([6100])
  })

  test("the default timeout is above the 25 s wait", async () => {
    const { clock, w, f, doorbell } = doorbellWorld({ waitMs: undefined, gapMs: undefined, retryMs: undefined, maxRetryMs: undefined })
    w.sessions.ses_a = {}
    const held = heldResponse()
    f.setHandler(() => held.promise)
    doorbell.check()
    await clock.flush()
    expect(f.calls[0]!.url).toContain("wait=25")
    expect([...clock.timers.values()].map((timer) => timer.at)).toEqual([30_000])
  })
})

function watcherWorld() {
  const clock = fakeClock()
  const requests: string[] = []
  let holdNext = false
  let release: (() => void) | undefined
  const fetch = async (url: string) => {
    const parsed = new URL(url)
    const path = parsed.pathname + parsed.search
    requests.push(path)
    if (parsed.pathname.endsWith("/me/inbox/events")) {
      if (holdNext) {
        holdNext = false
        await new Promise<void>((resolve) => {
          release = resolve
        })
      }
      return Response.json({ events: [], cursor: "1" })
    }
    if (parsed.pathname.endsWith("/me/inbox/follows")) return Response.json({ follows: [] })
    if (parsed.pathname.endsWith("/me/inbox")) return Response.json({ items: [], cursor: "1" })
    return Response.json({})
  }
  const events = fakeEvents()
  const host: Host = {
    notify: async () => {},
    session: async () => ({ agent: "hunter" }),
    runs: () => events.subscribe() as never,
    clock: clock.clock,
    fetch,
  }
  return {
    clock,
    requests,
    host,
    holdNext: () => {
      holdNext = true
    },
    release: () => {
      release?.()
      release = undefined
    },
    polls: () => requests.filter((path) => path.includes("/me/inbox/events") || path.includes("/me/inbox?unread=")).length,
  }
}

function watcherSettings(runtimeKey: string): Settings {
  return {
    runtimeKey: `test.wake.${runtimeKey}.v${RUNTIME_VERSION}`,
    storageKey: `test.wake.${runtimeKey}.state`,
    board: { url: "http://board.test/board/api", token: () => "token" },
    source: "zubug",
    wording: boardWording({
      label: "ZuBug board",
      setup: "setup",
      tag: "zubug-board",
      tools: { read: "zubug_read", task: "zubug_task", watch: "zubug_tasks", threads: "zubug_inbox" },
      directory: "",
    }),
    newName: () => "tester",
    introChannel: null,
    colourFor: () => "blue",
    mayWake: () => true,
    pollIntervalMs: 1000,
    retryMs: 0,
    nameOf: async () => "tester",
    avatars: false,
  }
}

describe("watcher wake", () => {
  test("only the leader sweeps, and wake sweeps now", async () => {
    const w = watcherWorld()
    const watcher = await startWatcher(w.host, watcherSettings("leader"))
    const other = await startWatcher(w.host, watcherSettings("leader"))
    stops.push(() => watcher.stop(), () => other.stop())
    await watcher.register("ses_a", async () => ({ channel: "hunts", intro: "", rewrite: false }))
    watcher.start()
    other.start()
    expect(watcher.leads()).toBe(true)
    expect(other.leads()).toBe(false)

    await w.clock.flush()
    expect(w.polls()).toBe(0)
    other.wake()
    await w.clock.flush()
    expect(w.polls()).toBe(0)

    watcher.wake()
    await w.clock.flush()
    expect(w.polls()).toBe(1)
  })

  test("a wake during a running sweep runs one more sweep", async () => {
    const w = watcherWorld()
    const watcher = await startWatcher(w.host, watcherSettings("during"))
    stops.push(() => watcher.stop())
    await watcher.register("ses_a", async () => ({ channel: "hunts", intro: "", rewrite: false }))
    watcher.start()

    await w.clock.advance(1000)
    expect(w.polls()).toBe(1)

    w.holdNext()
    await w.clock.advance(1000)
    expect(w.polls()).toBe(2)

    watcher.wake()
    w.release()
    await w.clock.flush()
    await w.clock.advance(0)
    expect(w.polls()).toBe(3)
  })

  test("wake when idle sweeps now and leaves one timer", async () => {
    const w = watcherWorld()
    const watcher = await startWatcher(w.host, watcherSettings("idle"))
    stops.push(() => watcher.stop())
    await watcher.register("ses_a", async () => ({ channel: "hunts", intro: "", rewrite: false }))
    watcher.start()
    expect([...w.clock.timers.values()].map((timer) => timer.at)).toEqual([1000])

    watcher.wake()
    await w.clock.flush()
    expect(w.polls()).toBe(1)
    expect([...w.clock.timers.values()].map((timer) => timer.at)).toEqual([1000])
  })

  test("wake after stop does nothing", async () => {
    const w = watcherWorld()
    const watcher = await startWatcher(w.host, watcherSettings("stopped"))
    stops.push(() => watcher.stop())
    await watcher.register("ses_a", async () => ({ channel: "hunts", intro: "", rewrite: false }))
    watcher.start()
    watcher.stop()
    watcher.wake()
    await w.clock.flush()
    expect(w.polls()).toBe(0)
  })
})
