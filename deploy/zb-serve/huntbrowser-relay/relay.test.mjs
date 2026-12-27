// relay.mjs as it ships. Run with `node --test` after `npm ci`.
import assert from "node:assert/strict"
import { test } from "node:test"
import { Client, StreamableHTTPClientTransport } from "@modelcontextprotocol/client"
import {
  BLOCKED_TOOLS,
  Relay,
  SESSION_ID_META_KEY,
  closedNote,
  createRelayServer,
  isValidSessionId,
} from "./relay.mjs"

const TOOLS = [
  { name: "browser_navigate", inputSchema: { type: "object", properties: {} } },
  { name: "browser_click", inputSchema: { type: "object", properties: {} } },
  { name: "browser_run_code_unsafe", inputSchema: { type: "object", properties: {} } },
]

function deferred() {
  let resolve
  let reject
  const promise = new Promise((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function fakeClock() {
  let now = 0
  let nextId = 1
  const timers = new Map()
  return {
    now: () => now,
    setTimer: (fn, ms) => {
      const id = nextId++
      timers.set(id, { fn, at: now + ms })
      return id
    },
    clearTimer: (id) => {
      timers.delete(id)
    },
    advance: (ms) => {
      now += ms
      for (const [id, timer] of [...timers]) {
        if (timer.at <= now) {
          timers.delete(id)
          timer.fn()
        }
      }
    },
    pending: () => timers.size,
  }
}

function fakeUpstream({ tools = TOOLS, onCall } = {}) {
  const state = { calls: [], closed: 0, listToolsCalls: 0 }
  return {
    state,
    async listTools() {
      state.listToolsCalls += 1
      return tools
    },
    async callTool(name, args, options) {
      state.calls.push({ name, args })
      if (onCall) return await onCall(name, args, options, state)
      return { content: [{ type: "text", text: `ok:${name}` }] }
    },
    async close() {
      state.closed += 1
    },
  }
}

function makeRelay(options = {}) {
  const opened = []
  const logs = []
  const relay = new Relay({
    openUpstream: async () => {
      const upstream = fakeUpstream(options.upstream)
      opened.push(upstream)
      return upstream
    },
    log: (event, fields) => logs.push({ event, ...fields }),
    ...options.relay,
  })
  return { relay, opened, logs }
}

function textOf(result) {
  return (result.content ?? []).map((part) => part.text ?? "").join("\n")
}

test("session ID validation accepts OpenCode IDs and rejects malformed values", () => {
  assert.equal(isValidSessionId("ses_abc123"), true)
  assert.equal(isValidSessionId("a"), true)
  assert.equal(isValidSessionId("A.b_c-d:e"), true)
  assert.equal(isValidSessionId("a".repeat(128)), true)
  assert.equal(isValidSessionId(undefined), false)
  assert.equal(isValidSessionId(null), false)
  assert.equal(isValidSessionId(""), false)
  assert.equal(isValidSessionId("a b"), false)
  assert.equal(isValidSessionId("a/b"), false)
  assert.equal(isValidSessionId("a".repeat(129)), false)
  assert.equal(isValidSessionId(123), false)
  assert.equal(isValidSessionId({}), false)
})

test("tools/list drops the blocked tool and caches the catalog", async () => {
  const { relay, opened } = makeRelay()
  const tools = await relay.listTools()
  assert.deepEqual(
    tools.map((tool) => tool.name),
    ["browser_navigate", "browser_click"],
  )
  assert.equal(opened.length, 1)
  assert.equal(opened[0].state.listToolsCalls, 1)
  const again = await relay.listTools()
  assert.deepEqual(again, tools)
  assert.equal(opened[0].state.listToolsCalls, 1)
  await relay.close()
  assert.equal(opened[0].state.closed, 1)
})

test("a missing or malformed session ID is refused and opens no upstream", async () => {
  const { relay, opened } = makeRelay()
  for (const sessionId of [undefined, null, "", "bad id", "a/b", "a".repeat(129)]) {
    const result = await relay.callTool(sessionId, "browser_navigate", {})
    assert.equal(result.isError, true)
    assert.match(textOf(result), /no valid OpenCode session ID/)
    assert.match(textOf(result), new RegExp(SESSION_ID_META_KEY.replace("/", "\\/")))
  }
  assert.equal(opened.length, 0)
  await relay.close()
})

test("the blocked tool is refused and opens no upstream", async () => {
  const { relay, opened } = makeRelay()
  for (const name of BLOCKED_TOOLS) {
    const result = await relay.callTool("ses_a", name, {})
    assert.equal(result.isError, true)
    assert.match(textOf(result), /not available through this relay/)
  }
  assert.equal(opened.length, 0)
  await relay.close()
})

test("two sessions get separate upstreams and each call reaches its own", async () => {
  const { relay, opened } = makeRelay()
  const a1 = await relay.callTool("ses_a", "browser_navigate", { url: "http://a/" })
  const b1 = await relay.callTool("ses_b", "browser_navigate", { url: "http://b/" })
  const a2 = await relay.callTool("ses_a", "browser_click", {})
  assert.equal(textOf(a1), "ok:browser_navigate")
  assert.equal(textOf(b1), "ok:browser_navigate")
  assert.equal(textOf(a2), "ok:browser_click")
  assert.equal(opened.length, 2)
  assert.deepEqual(opened[0].state.calls, [
    { name: "browser_navigate", args: { url: "http://a/" } },
    { name: "browser_click", args: {} },
  ])
  assert.deepEqual(opened[1].state.calls, [
    { name: "browser_navigate", args: { url: "http://b/" } },
  ])
  await relay.close()
})

test("an idle context closes and the next call says its pages and cookies are gone", async () => {
  const clock = fakeClock()
  const { relay, opened } = makeRelay({
    relay: { idleMs: 1000, now: clock.now, setTimer: clock.setTimer, clearTimer: clock.clearTimer },
  })
  await relay.callTool("ses_a", "browser_navigate", {})
  assert.equal(opened.length, 1)
  assert.equal(clock.pending(), 1)
  clock.advance(1000)
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(opened[0].state.closed, 1)
  assert.equal(relay.sessions.size, 0)

  const next = await relay.callTool("ses_a", "browser_navigate", {})
  assert.equal(opened.length, 2)
  const text = textOf(next)
  assert.match(text, /timed out after 1 second idle/)
  assert.match(text, /earlier pages and cookies are gone/)
  assert.doesNotMatch(text, /expired|lapsed/i)
  assert.equal(next.isError, undefined)
  await relay.close()
})

test("at the context limit the least recently used idle context closes", async () => {
  const clock = fakeClock()
  const { relay, opened } = makeRelay({
    relay: {
      maxContexts: 2,
      idleMs: 60000,
      now: clock.now,
      setTimer: clock.setTimer,
      clearTimer: clock.clearTimer,
    },
  })
  await relay.callTool("ses_a", "browser_navigate", {})
  clock.advance(10)
  await relay.callTool("ses_b", "browser_navigate", {})
  clock.advance(10)
  await relay.callTool("ses_a", "browser_click", {})
  clock.advance(10)
  await relay.callTool("ses_c", "browser_navigate", {})

  assert.equal(opened.length, 3)
  assert.equal(opened[0].state.closed, 0, "recently used A stays open")
  assert.equal(opened[1].state.closed, 1, "least recently used B closes")
  assert.equal(opened[2].state.closed, 0)

  const back = await relay.callTool("ses_b", "browser_navigate", {})
  assert.equal(opened.length, 4)
  const text = textOf(back)
  assert.match(text, /ran out of browser contexts/)
  assert.match(text, /earlier pages and cookies are gone/)
  assert.doesNotMatch(text, /expired|lapsed/i)
  await relay.close()
})

test("a call in progress is never closed; all busy refuses with a clear message", async () => {
  const clock = fakeClock()
  const gate = deferred()
  const { relay, opened, logs } = makeRelay({
    relay: {
      maxContexts: 1,
      idleMs: 60000,
      now: clock.now,
      setTimer: clock.setTimer,
      clearTimer: clock.clearTimer,
    },
    upstream: {
      onCall: async () => {
        await gate.promise
        return { content: [{ type: "text", text: "done" }] }
      },
    },
  })
  const first = relay.callTool("ses_a", "browser_navigate", {})
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(opened.length, 1)

  const refused = await relay.callTool("ses_b", "browser_navigate", {})
  assert.equal(refused.isError, true)
  assert.match(textOf(refused), /ran out of browser contexts/)
  assert.match(textOf(refused), /all 1 are busy/)
  assert.equal(opened.length, 1)
  assert.equal(opened[0].state.closed, 0)
  assert.ok(logs.some((entry) => entry.event === "call refused" && entry.reason === "all busy"))

  gate.resolve()
  const result = await first
  assert.equal(textOf(result), "done")
  assert.equal(opened[0].state.closed, 0)
  await relay.close()
})

test("concurrent calls for one new session share one upstream", async () => {
  const clock = fakeClock()
  const gate = deferred()
  const { relay, opened } = makeRelay({
    relay: { idleMs: 60000, now: clock.now, setTimer: clock.setTimer, clearTimer: clock.clearTimer },
    upstream: {
      onCall: async () => {
        await gate.promise
        return { content: [{ type: "text", text: "ok" }] }
      },
    },
  })
  const first = relay.callTool("ses_a", "browser_navigate", {})
  const second = relay.callTool("ses_a", "browser_click", {})
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(opened.length, 1)
  gate.resolve()
  const results = await Promise.all([first, second])
  assert.deepEqual(results.map(textOf), ["ok", "ok"])
  assert.equal(opened.length, 1)
  assert.equal(opened[0].state.calls.length, 2)
  await relay.close()
})

test("concurrent new sessions never exceed the context limit", async () => {
  const clock = fakeClock()
  const gates = []
  const { relay, opened } = makeRelay({
    relay: {
      maxContexts: 2,
      idleMs: 60000,
      now: clock.now,
      setTimer: clock.setTimer,
      clearTimer: clock.clearTimer,
    },
    upstream: {
      onCall: async () => {
        const gate = deferred()
        gates.push(gate)
        await gate.promise
        return { content: [{ type: "text", text: "ok" }] }
      },
    },
  })
  const calls = [
    relay.callTool("ses_a", "browser_navigate", {}),
    relay.callTool("ses_b", "browser_navigate", {}),
    relay.callTool("ses_c", "browser_navigate", {}),
  ]
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(opened.length, 2)
  assert.equal(relay.sessions.size, 2)
  const refused = await calls[2]
  assert.equal(refused.isError, true)
  assert.match(textOf(refused), /ran out of browser contexts/)
  for (const gate of gates) gate.resolve()
  await Promise.all(calls.slice(0, 2))
  await relay.close()
})

test("a failed upstream call closes the context and the next call says so", async () => {
  const clock = fakeClock()
  let fail = true
  const { relay, opened } = makeRelay({
    relay: { idleMs: 60000, now: clock.now, setTimer: clock.setTimer, clearTimer: clock.clearTimer },
    upstream: {
      onCall: async () => {
        if (fail) throw new Error("upstream broke")
        return { content: [{ type: "text", text: "ok" }] }
      },
    },
  })
  const failed = await relay.callTool("ses_a", "browser_navigate", {})
  assert.equal(failed.isError, true)
  assert.match(textOf(failed), /Browser call failed/)
  assert.equal(opened[0].state.closed, 1)
  fail = false
  const next = await relay.callTool("ses_a", "browser_navigate", {})
  assert.equal(opened.length, 2)
  assert.match(textOf(next), /earlier browser context was closed/)
  assert.match(textOf(next), /earlier pages and cookies are gone/)
  await relay.close()
})

test("session IDs never reach the logs, even in upstream error text", async () => {
  const clock = fakeClock()
  const { relay, logs } = makeRelay({
    relay: { idleMs: 1000, now: clock.now, setTimer: clock.setTimer, clearTimer: clock.clearTimer },
    upstream: {
      onCall: async () => {
        throw new Error("boom ses_secret_a")
      },
    },
  })
  await relay.callTool("ses_secret_a", "browser_navigate", {})
  await relay.callTool("ses_secret_b", "browser_navigate", {})
  clock.advance(1000)
  await new Promise((resolve) => setImmediate(resolve))
  const serialized = JSON.stringify(logs)
  assert.doesNotMatch(serialized, /ses_secret_a|ses_secret_b/)
  assert.equal(relay.redact("x ses_secret_a y"), "x [session] y")
  await relay.close()
})

test("closedNote wording never says expired or lapsed", () => {
  for (const reason of ["idle", "limit", "closed", undefined]) {
    const note = closedNote(reason ? { reason } : null, 15 * 60 * 1000)
    assert.doesNotMatch(note, /expired|lapsed/i)
    assert.match(note, /earlier pages and cookies are gone/)
  }
})

async function connectClient(url, { modern }) {
  const client = new Client(
    { name: "relay-test", version: "1.0.0" },
    modern ? { versionNegotiation: { mode: "auto" } } : undefined,
  )
  const transport = new StreamableHTTPClientTransport(new URL(url))
  await client.connect(transport, { timeout: 10000 })
  return { client, transport }
}

for (const modern of [true, false]) {
  test(`HTTP relay maps _meta session IDs (${modern ? "modern" : "legacy"} client)`, async () => {
    const opened = []
    const relay = new Relay({
      openUpstream: async () => {
        const upstream = fakeUpstream()
        opened.push(upstream)
        return upstream
      },
      idleMs: 60000,
    })
    const server = createRelayServer({ relay })
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve))
    const { port } = server.address()
    const url = `http://127.0.0.1:${port}/mcp`
    const { client, transport } = await connectClient(url, { modern })
    try {
      const listed = await client.listTools()
      assert.deepEqual(
        listed.tools.map((tool) => tool.name),
        ["browser_navigate", "browser_click"],
      )

      const a = await client.callTool({
        name: "browser_navigate",
        arguments: { url: "http://a/" },
        _meta: { [SESSION_ID_META_KEY]: "ses_a" },
      })
      assert.equal(textOf(a), "ok:browser_navigate")
      const b = await client.callTool({
        name: "browser_navigate",
        arguments: { url: "http://b/" },
        _meta: { [SESSION_ID_META_KEY]: "ses_b" },
      })
      assert.equal(textOf(b), "ok:browser_navigate")
      const a2 = await client.callTool({
        name: "browser_click",
        arguments: {},
        _meta: { [SESSION_ID_META_KEY]: "ses_a" },
      })
      assert.equal(textOf(a2), "ok:browser_click")
      assert.equal(opened.length, 3, "catalog plus one upstream per session")
      assert.equal(opened[0].state.calls.length, 0, "catalog only lists tools")
      assert.equal(opened[1].state.calls.length, 2)
      assert.equal(opened[2].state.calls.length, 1)

      const missing = await client.callTool({ name: "browser_navigate", arguments: {} })
      assert.equal(missing.isError, true)
      assert.match(textOf(missing), /no valid OpenCode session ID/)

      const malformed = await client.callTool({
        name: "browser_navigate",
        arguments: {},
        _meta: { [SESSION_ID_META_KEY]: "bad id" },
      })
      assert.equal(malformed.isError, true)
      assert.match(textOf(malformed), /no valid OpenCode session ID/)

      const blocked = await client.callTool({
        name: "browser_run_code_unsafe",
        arguments: {},
        _meta: { [SESSION_ID_META_KEY]: "ses_a" },
      })
      assert.equal(blocked.isError, true)
      assert.match(textOf(blocked), /not available through this relay/)
    } finally {
      await client.close()
      await transport.close().catch(() => {})
      await new Promise((resolve) => server.close(resolve))
      await relay.close()
    }
  })
}
