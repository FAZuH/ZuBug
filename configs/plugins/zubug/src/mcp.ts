// Minimal MCP client for the ZuBug server (POST /mcp): JSON-RPC over HTTP with
// a bearer token and the Mcp-Session-Id issued by initialize. It is deliberately
// small - the plugin only calls the presence and event tools - and never
// exposes the token in an error message.

export interface FetchInitLike {
  method: string
  headers: Record<string, string>
  body: string
  signal?: AbortSignal
  redirect?: "error"
  /** Bun: `false` ignores HTTP_PROXY. */
  proxy?: false
}

export interface FetchResponseLike {
  ok: boolean
  status: number
  headers: { get(name: string): string | null }
  text(): Promise<string>
}

export type FetchLike = (url: string, init: FetchInitLike) => Promise<FetchResponseLike>

export class McpError extends Error {
  readonly code?: string
  readonly status?: number

  constructor(message: string, options?: { code?: string; status?: number }) {
    super(message)
    this.name = "McpError"
    this.code = options?.code
    this.status = options?.status
  }
}

// The MCP revision the ZuBug server speaks (zb mcp MCP_PROTOCOL_VERSION).
const MCP_PROTOCOL_VERSION = "2025-11-25"
// zb_core::PROTOCOL_VERSION: initialize below the server's range is rejected.
const ZB_API_PROTOCOL = 1
const CLIENT_NAME = "opencode-zubug"
const CLIENT_VERSION = "0.1.0"
// A hung request must not outlive the beat that started it.
const RPC_TIMEOUT_MS = 10_000

// A token is interpolated into the Authorization header line, so refuse
// anything that could terminate it (CR/LF) or smuggle extra bytes - the same
// rule as the zb CLI's header_safe_token.
const UNSAFE_TOKEN = /[\s\u0000-\u001f\u007f-\u009f]/

function headerSafeToken(token: string): string {
  if (token.length === 0 || UNSAFE_TOKEN.test(token)) {
    throw new McpError(
      "the ZuBug token is malformed (empty, whitespace or control characters); fix ZUBUG_TOKEN or the token file",
      { code: "BAD_TOKEN" },
    )
  }
  return token
}

interface RpcReply {
  result?: unknown
  error?: { code?: unknown; message?: unknown }
}

function parseToolText(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return text
  }
}

export class McpClient {
  private sessionID: string | undefined
  private nextID = 1
  private initPromise: Promise<void> | undefined
  private readonly fetchImpl: FetchLike

  constructor(
    private readonly url: string,
    private readonly token?: string,
    fetchImpl?: FetchLike,
    private readonly timeoutMs: number = RPC_TIMEOUT_MS,
    /** Connect straight to the server, whatever HTTP_PROXY says. */
    private readonly direct: boolean = false,
  ) {
    this.fetchImpl =
      fetchImpl ?? ((input, init) => fetch(input, init as RequestInit) as unknown as Promise<FetchResponseLike>)
  }

  // The handshake runs once; a failed or expired one is retried by the next call.
  async init(): Promise<void> {
    if (this.sessionID) return
    if (this.initPromise) return this.initPromise
    this.initPromise = (async () => {
      try {
        await this.rpc("initialize", {
          protocolVersion: MCP_PROTOCOL_VERSION,
          capabilities: { zb_api: { protocol: ZB_API_PROTOCOL } },
          clientInfo: { name: CLIENT_NAME, version: CLIENT_VERSION },
        })
        await this.rpc("notifications/initialized", {}, true).catch(() => undefined)
      } finally {
        this.initPromise = undefined
      }
    })()
    return this.initPromise
  }

  async callTool<T = unknown>(name: string, args: Record<string, unknown>): Promise<T> {
    await this.init()
    const result = (await this.rpc("tools/call", { name, arguments: args })) as
      | { content?: Array<{ type?: string; text?: unknown }>; isError?: boolean }
      | undefined
    const texts = (result?.content ?? [])
      .filter((item) => item.type === "text" && typeof item.text === "string")
      .map((item) => item.text as string)
    const text = texts.join("\n")
    if (result?.isError) throw new McpError(text || `zb tool error: ${name}`, { code: "TOOL_ERROR" })
    if (texts.length > 0) return parseToolText(text) as T
    return result as T
  }

  private async rpc(method: string, params: Record<string, unknown>, notification = false): Promise<unknown> {
    const headers: Record<string, string> = {
      "Content-Type": "application/json",
      Accept: "application/json",
    }
    if (this.token) headers.Authorization = `Bearer ${headerSafeToken(this.token)}`
    if (this.sessionID) headers["Mcp-Session-Id"] = this.sessionID
    const response = await this.fetchImpl(this.url, {
      method: "POST",
      headers,
      // The token is for this server only.
      redirect: "error",
      ...(this.direct ? { proxy: false as const } : {}),
      signal: typeof AbortSignal.timeout === "function" ? AbortSignal.timeout(this.timeoutMs) : undefined,
      body: JSON.stringify({
        jsonrpc: "2.0",
        ...(notification ? {} : { id: this.nextID++ }),
        method,
        params,
      }),
    })
    const session = response.headers.get("mcp-session-id")
    if (session) this.sessionID = session
    const text = await response.text()
    if (response.status === 404) {
      this.sessionID = undefined
      throw new McpError("zb mcp session expired (HTTP 404)", { code: "SESSION_EXPIRED", status: 404 })
    }
    if (!response.ok) {
      throw new McpError(`zb mcp HTTP ${response.status}: ${text.slice(0, 200)}`, {
        code: `HTTP_${response.status}`,
        status: response.status,
      })
    }
    if (!text.trim()) return undefined
    let parsed: RpcReply
    try {
      parsed = JSON.parse(text) as RpcReply
    } catch {
      throw new McpError(`zb mcp returned a non-JSON response: ${text.slice(0, 200)}`, { code: "BAD_RESPONSE" })
    }
    if (parsed && typeof parsed === "object" && parsed.error) {
      const message = typeof parsed.error.message === "string" ? parsed.error.message : "zb mcp RPC error"
      // A session id from before a server restart is answered with a
      // negotiation error rather than a 404: drop it so the next call retries.
      if (message.includes("version negotiation required")) this.sessionID = undefined
      const code = parsed.error.code
      throw new McpError(message, {
        code: typeof code === "string" ? code : typeof code === "number" ? `RPC_${code}` : "RPC_ERROR",
      })
    }
    return parsed && typeof parsed === "object" && "result" in parsed ? parsed.result : parsed
  }
}
