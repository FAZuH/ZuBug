// Per-session relay between the ZuBug proxy and Playwright MCP (huntbrowser).
// OpenCode pools one MCP connection per folder, so every agent session in a
// folder reaches the same upstream session. This relay keeps one upstream
// Playwright MCP session (and so one browser context) per OpenCode session ID
// carried in tools/call _meta["ai.opencode/sessionID"].
import http from "node:http"
import { pathToFileURL } from "node:url"
import { Client, StreamableHTTPClientTransport } from "@modelcontextprotocol/client"
import { toNodeHandler } from "@modelcontextprotocol/node"
import { Server, createMcpHandler } from "@modelcontextprotocol/server"

export const SESSION_ID_META_KEY = "ai.opencode/sessionID"
export const BLOCKED_TOOLS = new Set(["browser_run_code_unsafe"])
const SESSION_ID_RE = /^[A-Za-z0-9._:-]{1,128}$/
const CLOSED_MEMORY = 1000

export function isValidSessionId(value) {
  return typeof value === "string" && SESSION_ID_RE.test(value)
}

function errorResult(message) {
  return { content: [{ type: "text", text: message }], isError: true }
}

function withNote(result, note) {
  const content = Array.isArray(result?.content) ? result.content : []
  return { ...result, content: [{ type: "text", text: note }, ...content] }
}

function durationText(ms) {
  if (ms >= 60000) {
    const minutes = Math.round(ms / 60000)
    return `${minutes} minute${minutes === 1 ? "" : "s"}`
  }
  const seconds = Math.max(1, Math.round(ms / 1000))
  return `${seconds} second${seconds === 1 ? "" : "s"}`
}

export function closedNote(closed, idleMs) {
  if (closed?.reason === "idle") {
    return `This session's earlier browser context timed out after ${durationText(idleMs)} idle; its earlier pages and cookies are gone.`
  }
  if (closed?.reason === "limit") {
    return "This session's earlier browser context was closed because the relay ran out of browser contexts; its earlier pages and cookies are gone."
  }
  return "This session's earlier browser context was closed; its earlier pages and cookies are gone."
}

export function createUpstream({ url, timeoutMs = 180000, fetchImpl } = {}) {
  return {
    async connect() {
      const client = new Client({ name: "huntbrowser-relay", version: "1.0.0" })
      const transport = new StreamableHTTPClientTransport(new URL(url), {
        ...(fetchImpl ? { fetch: fetchImpl } : {}),
      })
      await client.connect(transport, { timeout: timeoutMs })
      return {
        async listTools() {
          const result = await client.listTools(undefined, { timeout: timeoutMs })
          return result.tools ?? []
        },
        async callTool(name, args) {
          return await client.callTool(
            { name, arguments: args ?? {} },
            { timeout: timeoutMs },
          )
        },
        async close() {
          try {
            await transport.terminateSession()
          } catch {
            // The upstream session may already be gone.
          }
          try {
            await client.close()
          } catch {
            // Ignore close errors.
          }
        },
      }
    },
  }
}

export class Relay {
  constructor({
    openUpstream,
    idleMs = 15 * 60 * 1000,
    maxContexts = 8,
    now = Date.now,
    setTimer = setTimeout,
    clearTimer = clearTimeout,
    closeTimeoutMs = 5000,
    log = () => {},
  }) {
    this.openUpstream = openUpstream
    this.idleMs = idleMs
    this.maxContexts = maxContexts
    this.now = now
    this.setTimer = setTimer
    this.clearTimer = clearTimer
    this.closeTimeoutMs = closeTimeoutMs
    this.log = log
    this.sessions = new Map()
    this.closed = new Map()
    this.catalog = null
    this.catalogPromise = null
    this.shuttingDown = false
  }

  redact(text) {
    const ids = [...new Set([...this.sessions.keys(), ...this.closed.keys()])]
    ids.sort((a, b) => b.length - a.length)
    let out = String(text)
    for (const id of ids) out = out.replaceAll(id, "[session]")
    return out
  }

  redactFields(fields) {
    const out = {}
    for (const [key, value] of Object.entries(fields ?? {})) {
      out[key] = typeof value === "string" ? this.redact(value) : value
    }
    return out
  }

  logEvent(event, fields = {}) {
    this.log(event, this.redactFields(fields))
  }

  async ensureCatalog() {
    if (this.shuttingDown) throw new Error("relay is closing")
    if (this.catalog) return this.catalog
    if (!this.catalogPromise) {
      this.catalogPromise = (async () => {
        const upstream = await this.openUpstream()
        if (this.shuttingDown) {
          try {
            await upstream.close()
          } catch {
            // Ignore close errors.
          }
          throw new Error("relay is closing")
        }
        this.catalog = { upstream, tools: null }
      })().finally(() => {
        this.catalogPromise = null
      })
    }
    await this.catalogPromise
    return this.catalog
  }

  async dropCatalog(catalog) {
    if (this.catalog === catalog) this.catalog = null
    try {
      await catalog.upstream.close()
    } catch {
      // Ignore close errors.
    }
  }

  async listTools() {
    const catalog = await this.ensureCatalog()
    if (catalog.tools) return catalog.tools
    try {
      const tools = await catalog.upstream.listTools()
      catalog.tools = tools.filter((tool) => !BLOCKED_TOOLS.has(tool.name))
      return catalog.tools
    } catch {
      await this.dropCatalog(catalog)
      const fresh = await this.ensureCatalog()
      try {
        const tools = await fresh.upstream.listTools()
        fresh.tools = tools.filter((tool) => !BLOCKED_TOOLS.has(tool.name))
        return fresh.tools
      } catch (error) {
        await this.dropCatalog(fresh)
        throw error
      }
    }
  }

  rememberClosed(sessionId, reason) {
    this.closed.delete(sessionId)
    this.closed.set(sessionId, { reason, at: this.now() })
    while (this.closed.size > CLOSED_MEMORY) {
      const oldest = this.closed.keys().next().value
      this.closed.delete(oldest)
    }
  }

  findIdleVictim() {
    let victim = null
    for (const [sessionId, entry] of this.sessions) {
      if (entry.inFlight > 0) continue
      if (!victim || entry.lastActivity < victim.entry.lastActivity) {
        victim = { sessionId, entry }
      }
    }
    return victim
  }

  scheduleIdle(sessionId, entry) {
    if (entry.timer) this.clearTimer(entry.timer)
    entry.timer = this.setTimer(() => {
      entry.timer = null
      if (this.sessions.get(sessionId) !== entry) return
      if (entry.inFlight > 0) return
      void this.closeSession(sessionId, "idle")
    }, this.idleMs)
  }

  async closeSession(sessionId, reason) {
    const entry = this.sessions.get(sessionId)
    if (!entry) return
    this.sessions.delete(sessionId)
    if (entry.timer) {
      this.clearTimer(entry.timer)
      entry.timer = null
    }
    this.rememberClosed(sessionId, reason)
    this.logEvent("session closed", { reason, active: this.sessions.size })
    if (!entry.upstream) {
      entry.closed = true
      return
    }
    try {
      await entry.upstream.close()
    } catch {
      this.logEvent("session close failed", { reason })
    }
  }

  async callTool(sessionId, name, args) {
    if (this.shuttingDown) {
      return errorResult("The relay is shutting down.")
    }
    if (BLOCKED_TOOLS.has(name)) {
      return errorResult(`Tool ${name} is not available through this relay.`)
    }
    if (!isValidSessionId(sessionId)) {
      return errorResult(
        `Refused: this tool call has no valid OpenCode session ID. The relay needs _meta["${SESSION_ID_META_KEY}"] to choose a browser context.`,
      )
    }

    let entry = this.sessions.get(sessionId)
    let wasClosed = null
    if (!entry) {
      wasClosed = this.closed.get(sessionId) ?? null
      let victim = null
      if (this.sessions.size >= this.maxContexts) {
        victim = this.findIdleVictim()
        if (!victim) {
          this.logEvent("call refused", { reason: "all busy", active: this.sessions.size })
          return errorResult(
            `The relay ran out of browser contexts: all ${this.maxContexts} are busy. Try again when a call finishes.`,
          )
        }
      }
      entry = { upstream: null, lastActivity: this.now(), inFlight: 1, timer: null, ready: null }
      this.sessions.set(sessionId, entry)
      if (victim) {
        void this.closeSession(victim.sessionId, "limit")
      }
      entry.ready = (async () => {
        const upstream = await this.openUpstream()
        if (entry.closed) {
          try {
            await upstream.close()
          } catch {
            // Ignore close errors.
          }
          throw new Error("session closed while opening")
        }
        entry.upstream = upstream
        this.closed.delete(sessionId)
        this.logEvent("session opened", { active: this.sessions.size })
      })()
      entry.ready.catch((error) => {
        if (this.sessions.get(sessionId) === entry) this.sessions.delete(sessionId)
        if (!entry.closed) this.logEvent("session open failed", { error: error.name })
      })
    } else {
      this.closed.delete(sessionId)
      entry.inFlight += 1
      entry.lastActivity = this.now()
      if (entry.timer) {
        this.clearTimer(entry.timer)
        entry.timer = null
      }
    }

    if (entry.ready) {
      try {
        await entry.ready
      } catch (error) {
        return errorResult(`Could not open a browser context: ${error.message}`)
      }
    }

    let failed = false
    try {
      // A client disconnect or timeout must not abort the upstream tool call
      // or close the session: the browser keeps its pages and cookies, and the
      // call is bounded by the upstream call timeout instead.
      const result = await entry.upstream.callTool(name, args)
      if (wasClosed) return withNote(result, closedNote(wasClosed, this.idleMs))
      return result
    } catch (error) {
      failed = true
      this.logEvent("call failed", { error: error.name })
      return errorResult(`Browser call failed: ${error.message}`)
    } finally {
      if (this.sessions.get(sessionId) === entry) {
        entry.inFlight -= 1
        entry.lastActivity = this.now()
        if (entry.inFlight === 0) {
          if (failed) {
            await this.closeSession(sessionId, "closed")
          } else {
            this.scheduleIdle(sessionId, entry)
          }
        }
      }
    }
  }

  async waitBounded(promise, deadline) {
    const remaining = deadline - Date.now()
    if (remaining <= 0) return
    let timer
    try {
      await Promise.race([
        Promise.resolve(promise).catch(() => {}),
        new Promise((resolve) => {
          timer = setTimeout(resolve, remaining)
        }),
      ])
    } finally {
      clearTimeout(timer)
    }
  }

  async close() {
    this.shuttingDown = true
    const deadline = Date.now() + this.closeTimeoutMs
    const entries = [...this.sessions.entries()]
    this.sessions.clear()
    for (const [, entry] of entries) {
      if (entry.timer) {
        this.clearTimer(entry.timer)
        entry.timer = null
      }
      entry.closed = true
      if (entry.ready) await this.waitBounded(entry.ready, deadline)
      if (entry.upstream) {
        try {
          await this.waitBounded(entry.upstream.close(), deadline)
        } catch {
          // Ignore close errors.
        }
      }
    }
    if (this.catalogPromise) await this.waitBounded(this.catalogPromise, deadline)
    if (this.catalog) {
      const catalog = this.catalog
      this.catalog = null
      try {
        await this.waitBounded(catalog.upstream.close(), deadline)
      } catch {
        // Ignore close errors.
      }
    }
  }
}

export function createRelayHandler(relay) {
  const factory = () => {
    const server = new Server(
      { name: "huntbrowser-relay", version: "1.0.0" },
      { capabilities: { tools: {} } },
    )
    server.setRequestHandler("tools/list", async () => {
      const tools = await relay.listTools()
      return { tools }
    })
    server.setRequestHandler("tools/call", async (request, ctx) => {
      const name = request.params?.name
      const args = request.params?.arguments ?? {}
      const sessionId = ctx.mcpReq?._meta?.[SESSION_ID_META_KEY]
      const result = await relay.callTool(sessionId, name, args)
      return server.projectCallToolResult(result, undefined)
    })
    return server
  }
  return createMcpHandler(factory, {
    legacy: "stateless",
    responseMode: "auto",
    onerror: (error) => {
      console.error(`huntbrowser-relay mcp error: ${error?.name ?? "Error"}`)
    },
    logger: {
      debug() {},
      warn() {
        console.warn("huntbrowser-relay sdk warning")
      },
    },
  })
}

export function createRelayServer({ relay, handler = createRelayHandler(relay) }) {
  const nodeHandler = toNodeHandler(handler, {
    onerror: (error) => {
      console.error(`huntbrowser-relay http error: ${error?.name ?? "Error"}`)
    },
  })
  return http.createServer(async (req, res) => {
    if (req.method === "GET" && req.url === "/healthz") {
      res.writeHead(200, { "content-type": "text/plain" })
      res.end("ok\n")
      return
    }
    if (req.url === "/mcp" || req.url?.startsWith("/mcp?")) {
      await nodeHandler(req, res)
      return
    }
    res.writeHead(404, { "content-type": "text/plain" })
    res.end("not found\n")
  })
}

const MAX_TIMER_MS = 2147483647

function positiveIntEnv(env, name, fallback) {
  const raw = env[name]
  if (raw === undefined || raw === null) return fallback
  const text = String(raw).trim()
  if (text === "") return fallback
  if (!/^[0-9]+$/.test(text)) {
    throw new Error(`${name} must be a positive integer`)
  }
  const value = Number(text)
  if (!Number.isSafeInteger(value) || value < 1) {
    throw new Error(`${name} must be a positive integer`)
  }
  if (value > MAX_TIMER_MS) {
    throw new Error(`${name} must be at most ${MAX_TIMER_MS}`)
  }
  return value
}

export function parseConfig(env = process.env) {
  const port = positiveIntEnv(env, "HUNTBROWSER_RELAY_PORT", 8932)
  if (port > 65535) throw new Error("HUNTBROWSER_RELAY_PORT must be a port number")
  return {
    port,
    upstreamUrl: env.HUNTBROWSER_URL || "http://huntbrowser:8931/mcp",
    idleMs: positiveIntEnv(env, "HUNTBROWSER_RELAY_IDLE_MS", 15 * 60 * 1000),
    maxContexts: positiveIntEnv(env, "HUNTBROWSER_RELAY_MAX_CONTEXTS", 8),
    callTimeoutMs: positiveIntEnv(env, "HUNTBROWSER_RELAY_CALL_TIMEOUT_MS", 180000),
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let config
  try {
    config = parseConfig(process.env)
  } catch (error) {
    console.error(`huntbrowser-relay: ${error.message}`)
    process.exit(1)
  }
  const relay = new Relay({
    openUpstream: () =>
      createUpstream({ url: config.upstreamUrl, timeoutMs: config.callTimeoutMs }).connect(),
    idleMs: config.idleMs,
    maxContexts: config.maxContexts,
    log: (event, fields = {}) => console.log(JSON.stringify({ event, ...fields })),
  })
  const server = createRelayServer({ relay })
  server.listen(config.port, "0.0.0.0", () => {
    console.log(`huntbrowser-relay listening on ${config.port}`)
  })
  const shutdown = async () => {
    server.close()
    await relay.close()
    process.exit(0)
  }
  process.on("SIGTERM", shutdown)
  process.on("SIGINT", shutdown)
}
