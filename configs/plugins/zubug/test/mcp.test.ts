import { expect, test } from "bun:test"
import { McpClient, McpError, type FetchLike } from "../src/mcp.ts"

interface RecordedCall {
  method: string
  params?: Record<string, unknown>
  headers: Record<string, string>
}

function json(value: unknown, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(value), {
    status: 200,
    headers: { "Content-Type": "application/json", ...headers },
  })
}

function fakeServer(options: { toolError?: string } = {}) {
  const calls: RecordedCall[] = []
  let session = 0
  let down = false
  let httpStatus: number | undefined
  let nextToolError: { code: number; message: string } | undefined

  const fetchImpl: FetchLike = async (_url, init) => {
    const body = JSON.parse(init.body) as {
      id?: number
      method: string
      params?: Record<string, unknown>
    }
    calls.push({ method: body.method, params: body.params, headers: init.headers })
    if (down) throw new Error("connection refused")
    if (httpStatus !== undefined) return new Response("server error", { status: httpStatus })
    if (body.method === "initialize") {
      session += 1
      return json(
        { jsonrpc: "2.0", id: body.id, result: { protocolVersion: "2025-11-25" } },
        { "mcp-session-id": `mcp-session-${session}` },
      )
    }
    if (body.method === "notifications/initialized") return new Response("", { status: 202 })
    if (body.method === "tools/call") {
      if (nextToolError) {
        const error = nextToolError
        nextToolError = undefined
        return json({ jsonrpc: "2.0", id: body.id, error })
      }
      if (options.toolError) {
        return json({
          jsonrpc: "2.0",
          id: body.id,
          result: { content: [{ type: "text", text: options.toolError }], isError: true },
        })
      }
      return json({
        jsonrpc: "2.0",
        id: body.id,
        result: { content: [{ type: "text", text: JSON.stringify({ echo: body.params?.arguments }) }] },
      })
    }
    return json({ jsonrpc: "2.0", id: body.id, error: { code: -32601, message: "Method not found" } })
  }

  return {
    calls,
    fetch: fetchImpl,
    methods: () => calls.map((call) => call.method),
    setDown: (value: boolean) => {
      down = value
    },
    setHttpStatus: (status: number | undefined) => {
      httpStatus = status
    },
    failNextToolCall: (code: number, message: string) => {
      nextToolError = { code, message }
    },
  }
}

test("a tool call negotiates once: initialize, initialized notification, then the tool", async () => {
  const server = fakeServer()
  const client = new McpClient("http://zubug.example.test:8787/mcp", "test-token", server.fetch)
  const first = await client.callTool("agent_status", { agent: "hunter/one" })
  expect(first).toEqual({ echo: { agent: "hunter/one" } })
  await client.callTool("agent_status", { agent: "hunter/one" })

  expect(server.methods()).toEqual([
    "initialize",
    "notifications/initialized",
    "tools/call",
    "tools/call",
  ])
  const init = server.calls[0]
  expect(init.params?.capabilities).toEqual({ zb_api: { protocol: 1 } })
  expect(init.headers.Authorization).toBe("Bearer test-token")
  // the session id from initialize is reused by later calls
  expect(server.calls[2].headers["Mcp-Session-Id"]).toBe("mcp-session-1")
  expect(server.calls[3].headers["Mcp-Session-Id"]).toBe("mcp-session-1")
})

test("a tool error rejects with the server's text", async () => {
  const server = fakeServer({ toolError: "presence: agent must not be empty" })
  const client = new McpClient("http://zubug.example.test:8787/mcp", undefined, server.fetch)
  await expect(client.callTool("agent_status", {})).rejects.toThrow("presence: agent must not be empty")
})

test("a lost session re-initializes on the next call", async () => {
  const server = fakeServer()
  const client = new McpClient("http://zubug.example.test:8787/mcp", undefined, server.fetch)
  await client.callTool("agent_status", { agent: "hunter/one" })
  server.setHttpStatus(404)
  await expect(client.callTool("agent_status", { agent: "hunter/one" })).rejects.toBeInstanceOf(McpError)
  server.setHttpStatus(undefined)
  await client.callTool("agent_status", { agent: "hunter/one" })
  expect(server.methods().filter((method) => method === "initialize").length).toBe(2)
})

test("a stale session answered with a negotiation error re-initializes", async () => {
  const server = fakeServer()
  const client = new McpClient("http://zubug.example.test:8787/mcp", undefined, server.fetch)
  await client.callTool("agent_status", { agent: "hunter/one" })
  server.failNextToolCall(-32602, "zb api version negotiation required: send a version-accepted initialize request first")
  await expect(client.callTool("agent_status", { agent: "hunter/one" })).rejects.toBeInstanceOf(McpError)
  await client.callTool("agent_status", { agent: "hunter/one" })
  expect(server.methods().filter((method) => method === "initialize").length).toBe(2)
})

test("a token with whitespace or control characters is rejected before any request", async () => {
  const server = fakeServer()
  for (const token of ["bad token", "line\nbreak", "tab\there"]) {
    const client = new McpClient("http://zubug.example.test:8787/mcp", token, server.fetch)
    await expect(client.callTool("agent_status", { agent: "hunter/one" })).rejects.toThrow(
      "the ZuBug token is malformed",
    )
  }
  expect(server.calls).toEqual([])
})

test("a hung request is aborted after the timeout", async () => {
  const hungFetch: FetchLike = (_url, init) =>
    new Promise((_resolve, reject) => {
      init.signal?.addEventListener("abort", () => reject(new Error("aborted by the RPC timeout")))
    })
  const client = new McpClient("http://zubug.example.test:8787/mcp", undefined, hungFetch, 25)
  await expect(client.callTool("agent_status", { agent: "hunter/one" })).rejects.toThrow(
    "aborted by the RPC timeout",
  )
})

test("an unreachable server rejects and the next call retries initialization", async () => {
  const server = fakeServer()
  const client = new McpClient("http://zubug.example.test:8787/mcp", undefined, server.fetch)
  server.setDown(true)
  await expect(client.callTool("agent_status", { agent: "hunter/one" })).rejects.toThrow("connection refused")
  server.setDown(false)
  await client.callTool("agent_status", { agent: "hunter/one" })
  expect(server.methods()).toEqual([
    "initialize",
    "initialize",
    "notifications/initialized",
    "tools/call",
  ])
})
