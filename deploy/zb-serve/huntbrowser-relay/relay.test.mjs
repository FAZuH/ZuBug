// relay.mjs as it ships. Run with `node --test` after `npm ci`.
import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { test } from "node:test"
import { fileURLToPath } from "node:url"
import { Client, StreamableHTTPClientTransport } from "@modelcontextprotocol/client"
import {
  BLOCKED_TOOLS,
  Relay,
  SESSION_ID_META_KEY,
  closedNote,
  createRelayServer,
  isValidSessionId,
  parseConfig,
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

async function waitFor(check, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs
  while (!check()) {
    if (Date.now() > deadline) throw new Error("timed out waiting")
    await new Promise((resolve) => setTimeout(resolve, 10))
  }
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

test("close during a pending open closes the upstream when it resolves", async () => {
  const gate = deferred()
  const opened = []
  const relay = new Relay({
    openUpstream: async () => {
      await gate.promise
      const upstream = fakeUpstream()
      opened.push(upstream)
      return upstream
    },
  })
  const call = relay.callTool("ses_a", "browser_navigate", {})
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(opened.length, 0)
  const closing = relay.close()
  gate.resolve()
  await closing
  const result = await call
  assert.equal(result.isError, true)
  assert.equal(opened.length, 1)
  assert.equal(opened[0].state.closed, 1, "upstream opened during close is closed")
  assert.equal(relay.sessions.size, 0)
})

test("close during a pending catalog open closes the catalog upstream", async () => {
  const gate = deferred()
  const opened = []
  const relay = new Relay({
    openUpstream: async () => {
      await gate.promise
      const upstream = fakeUpstream()
      opened.push(upstream)
      return upstream
    },
  })
  const listing = relay.listTools()
  await new Promise((resolve) => setImmediate(resolve))
  const closing = relay.close()
  gate.resolve()
  await closing
  await assert.rejects(listing, /relay is closing/)
  assert.equal(opened.length, 1)
  assert.equal(opened[0].state.closed, 1, "catalog upstream opened during close is closed")
})

test("close bounds a hung upstream open and closes it when it resolves", async () => {
  const gate = deferred()
  const opened = []
  const relay = new Relay({
    openUpstream: async () => {
      await gate.promise
      const upstream = fakeUpstream()
      opened.push(upstream)
      return upstream
    },
    closeTimeoutMs: 50,
  })
  const call = relay.callTool("ses_a", "browser_navigate", {})
  await new Promise((resolve) => setImmediate(resolve))
  const started = Date.now()
  await relay.close()
  assert.ok(Date.now() - started < 1000, "close returned without waiting for the open")
  assert.equal(opened.length, 0)
  gate.resolve()
  const result = await call
  assert.equal(result.isError, true)
  assert.equal(opened.length, 1)
  assert.equal(opened[0].state.closed, 1, "upstream opened after close is closed")
})

test("close bounds a hung catalog open and closes it when it resolves", async () => {
  const gate = deferred()
  const opened = []
  const relay = new Relay({
    openUpstream: async () => {
      await gate.promise
      const upstream = fakeUpstream()
      opened.push(upstream)
      return upstream
    },
    closeTimeoutMs: 50,
  })
  const listing = relay.listTools()
  await new Promise((resolve) => setImmediate(resolve))
  const started = Date.now()
  await relay.close()
  assert.ok(Date.now() - started < 1000, "close returned without waiting for the open")
  assert.equal(opened.length, 0)
  gate.resolve()
  await assert.rejects(listing, /relay is closing/)
  assert.equal(opened.length, 1)
  assert.equal(opened[0].state.closed, 1, "catalog upstream opened after close is closed")
})

test("a failing second listTools closes the fresh upstream", async () => {
  const opened = []
  const relay = new Relay({
    openUpstream: async () => {
      const upstream = fakeUpstream()
      upstream.listTools = async () => {
        throw new Error("list failed")
      }
      opened.push(upstream)
      return upstream
    },
  })
  await assert.rejects(relay.listTools(), /list failed/)
  assert.equal(opened.length, 2)
  assert.equal(opened[0].state.closed, 1)
  assert.equal(opened[1].state.closed, 1, "fresh upstream closed on second failure")
  assert.equal(relay.catalog, null)
  await relay.close()
})

test("redact replaces the longest session ID first", async () => {
  const { relay } = makeRelay()
  await relay.callTool("ses_ab", "browser_navigate", {})
  await relay.callTool("ses_abc", "browser_navigate", {})
  assert.equal(relay.redact("ses_abc and ses_ab"), "[session] and [session]")
  await relay.close()
})

test("parseConfig rejects non-numeric and non-positive values", () => {
  assert.deepEqual(parseConfig({}), {
    port: 8932,
    upstreamUrl: "http://huntbrowser:8931/mcp",
    idleMs: 900000,
    maxContexts: 8,
    callTimeoutMs: 180000,
  })
  assert.equal(parseConfig({ HUNTBROWSER_RELAY_MAX_CONTEXTS: "4" }).maxContexts, 4)
  assert.equal(parseConfig({ HUNTBROWSER_RELAY_IDLE_MS: "2147483647" }).idleMs, 2147483647)
  for (const [name, value] of [
    ["HUNTBROWSER_RELAY_MAX_CONTEXTS", "abc"],
    ["HUNTBROWSER_RELAY_MAX_CONTEXTS", "0"],
    ["HUNTBROWSER_RELAY_MAX_CONTEXTS", "-1"],
    ["HUNTBROWSER_RELAY_MAX_CONTEXTS", "1.5"],
    ["HUNTBROWSER_RELAY_MAX_CONTEXTS", "2147483648"],
    ["HUNTBROWSER_RELAY_IDLE_MS", "abc"],
    ["HUNTBROWSER_RELAY_IDLE_MS", "0"],
    ["HUNTBROWSER_RELAY_IDLE_MS", "2147483648"],
    ["HUNTBROWSER_RELAY_CALL_TIMEOUT_MS", "abc"],
    ["HUNTBROWSER_RELAY_CALL_TIMEOUT_MS", "2147483648"],
    ["HUNTBROWSER_RELAY_PORT", "abc"],
    ["HUNTBROWSER_RELAY_PORT", "70000"],
  ]) {
    assert.throws(() => parseConfig({ [name]: value }), new RegExp(name))
  }
})

test("the relay refuses to start with a timer value that overflows setTimeout", () => {
  const result = spawnSync(process.execPath, ["relay.mjs"], {
    cwd: fileURLToPath(new URL(".", import.meta.url)),
    env: { ...process.env, HUNTBROWSER_RELAY_CALL_TIMEOUT_MS: "2147483648" },
    encoding: "utf8",
    timeout: 10000,
  })
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /HUNTBROWSER_RELAY_CALL_TIMEOUT_MS must be at most 2147483647/)
})

test("the relay refuses to start with a bad numeric setting", () => {
  const result = spawnSync(process.execPath, ["relay.mjs"], {
    cwd: fileURLToPath(new URL(".", import.meta.url)),
    env: { ...process.env, HUNTBROWSER_RELAY_MAX_CONTEXTS: "abc" },
    encoding: "utf8",
    timeout: 10000,
  })
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /HUNTBROWSER_RELAY_MAX_CONTEXTS must be a positive integer/)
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

test("a client disconnect keeps the session and its pages", async () => {
  const clock = fakeClock()
  const gate = deferred()
  const opened = []
  let upstreamAborted = false
  const relay = new Relay({
    openUpstream: async () => {
      const upstream = fakeUpstream({
        onCall: async (name, args, options) => {
          await new Promise((resolve, reject) => {
            if (options?.signal?.aborted) {
              upstreamAborted = true
              return reject(new Error("aborted"))
            }
            options?.signal?.addEventListener(
              "abort",
              () => {
                upstreamAborted = true
                reject(new Error("aborted"))
              },
              { once: true },
            )
            gate.promise.then(resolve, reject)
          })
          return { content: [{ type: "text", text: "done" }] }
        },
      })
      opened.push(upstream)
      return upstream
    },
    idleMs: 60000,
    now: clock.now,
    setTimer: clock.setTimer,
    clearTimer: clock.clearTimer,
  })
  const server = createRelayServer({ relay })
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve))
  const { port } = server.address()
  const url = `http://127.0.0.1:${port}/mcp`
  try {
    const controller = new AbortController()
    const pending = fetch(url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: {
          name: "browser_navigate",
          arguments: {},
          _meta: { [SESSION_ID_META_KEY]: "ses_a" },
        },
      }),
      signal: controller.signal,
    })
    await waitFor(() => opened.length === 1 && opened[0].state.calls.length === 1)
    controller.abort()
    await assert.rejects(pending)
    await waitFor(() => upstreamAborted, 100).catch(() => {})
    gate.resolve()
    await waitFor(() => relay.sessions.get("ses_a")?.inFlight === 0)
    await new Promise((resolve) => setTimeout(resolve, 20))
    assert.equal(upstreamAborted, false, "client disconnect does not abort the upstream call")
    assert.equal(relay.sessions.size, 1, "session stays open after client abort")
    assert.equal(opened[0].state.closed, 0)
    const next = await relay.callTool("ses_a", "browser_click", {})
    assert.equal(textOf(next), "done")
    assert.equal(opened.length, 1, "same upstream reused")
  } finally {
    await new Promise((resolve) => server.close(resolve))
    await relay.close()
  }
})
