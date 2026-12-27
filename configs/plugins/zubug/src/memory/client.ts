// Small HTTP client for the optmem v0.1.1 plain routes. Every request carries a
// role token and never logs or returns one; errors are cleared of both tokens.
import type { ActiveMemory } from "./settings.js"

export const CONTEXT_TIMEOUT_MS = 1_000
export const TOOL_TIMEOUT_MS = 5_000
export const SUMMARY_TIMEOUT_MS = 10_000
export const MEMORY_VIEW_LINES = 96

const STORE = /^(?!\.\.?\/)[A-Za-z0-9._-]+\/(?!\.\.?$)[A-Za-z0-9._-]+$/
const UNSAFE_TOKEN = /[\s\u0000-\u001f\u007f-\u009f]/

export type MemoryFetch = (input: string, init: RequestInit) => Promise<Response>

export class MemoryError extends Error {
  readonly status?: number

  constructor(message: string, status?: number) {
    super(message)
    this.name = "MemoryError"
    this.status = status
  }
}

export interface MemoryNote {
  id: number | string
  date: string
  text: string
}

export interface NoteResult {
  memory: MemoryNote
  compressionPending: number | null
}

export interface RecallResult {
  memories: MemoryNote[]
  totalMatches: number
  truncated: boolean
}

export interface DueJob {
  block: string
  size: number
  sources: unknown[]
  maxBytes: number
  version: string
}

export interface DueResult {
  jobs: DueJob[]
}

export interface SummaryResult {
  block: string
  status: string
}

export interface MemoryClientOptions extends ActiveMemory {
  fetch?: MemoryFetch
  contextTimeoutMs?: number
  toolTimeoutMs?: number
  summaryTimeoutMs?: number
}

interface TextResponse {
  status: number
  headers: Headers
  text: string
}

function tokenHeader(token: string): string {
  if (token.length === 0 || UNSAFE_TOKEN.test(token)) {
    throw new MemoryError("the memory token is malformed (empty, whitespace or control characters)")
  }
  return `Bearer ${token}`
}

function text(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback
}

function numberOrNull(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null
}

function noteOf(value: unknown): MemoryNote {
  const record = value !== null && typeof value === "object" ? (value as Record<string, unknown>) : undefined
  const id = record?.id
  return {
    id: typeof id === "number" || typeof id === "string" ? id : "",
    date: text(record?.date),
    text: text(record?.text),
  }
}

export class MemoryClient {
  private readonly base: string
  private readonly fetchImpl: MemoryFetch
  private readonly views = new Map<string, { etag?: string; body: string }>()

  constructor(private readonly options: MemoryClientOptions) {
    this.base = options.url.replace(/\/+$/, "")
    this.fetchImpl = options.fetch ?? ((input, init) => fetch(input, init))
  }

  private cleared(message: string): string {
    let result = message
    for (const token of [this.options.token, this.options.summarizerToken]) {
      if (token) result = result.replaceAll(token, "[token]")
    }
    return result
  }

  private async call(
    method: string,
    route: string,
    store: string,
    roleToken: string | undefined,
    init: { query?: string; body?: unknown; headers?: Record<string, string>; timeoutMs: number },
  ): Promise<TextResponse> {
    if (!STORE.test(store)) throw new MemoryError(`invalid program name: ${store}`)
    if (!roleToken) throw new MemoryError("no token for this memory role")
    const query = init.query ? `?${init.query}` : ""
    const url = `${this.base}/${route}/${store}${query}`
    const headers: Record<string, string> = {
      Authorization: tokenHeader(roleToken),
      Accept: "application/json, text/plain;q=0.9",
      ...(init.headers ?? {}),
    }
    if (init.body !== undefined) headers["Content-Type"] = "application/json"
    let response: Response
    try {
      response = await this.fetchImpl(url, {
        method,
        headers,
        redirect: "error",
        signal: AbortSignal.timeout(init.timeoutMs),
        ...(init.body === undefined ? {} : { body: JSON.stringify(init.body) }),
      })
    } catch (error) {
      const timedOut =
        (error instanceof Error && /timeout|aborted/i.test(`${error.name} ${error.message}`)) ||
        (typeof DOMException !== "undefined" && error instanceof DOMException && error.name === "TimeoutError")
      throw new MemoryError(
        this.cleared(timedOut ? "memory server did not answer in time" : "memory server is unreachable"),
      )
    }
    const body = await response.text().catch(() => "")
    return { status: response.status, headers: response.headers, text: body }
  }

  private async ok(response: TextResponse): Promise<TextResponse> {
    if (response.status >= 200 && response.status < 300) return response
    let message = response.text.slice(0, 200)
    try {
      const payload = JSON.parse(response.text) as { error?: unknown }
      if (typeof payload.error === "string") message = payload.error
    } catch {
      // Keep the plain text body.
    }
    throw new MemoryError(this.cleared(`memory server HTTP ${response.status}: ${message}`), response.status)
  }

  private json(response: TextResponse): Record<string, unknown> {
    try {
      const parsed = JSON.parse(response.text) as unknown
      if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed))
        return parsed as Record<string, unknown>
    } catch {
      // Fall through.
    }
    throw new MemoryError("memory server returned an invalid JSON answer", response.status)
  }

  async view(
    store: string,
    lines: number = MEMORY_VIEW_LINES,
    timeoutMs: number = this.options.contextTimeoutMs ?? CONTEXT_TIMEOUT_MS,
  ): Promise<string> {
    const key = `${store}|${lines}`
    const cached = this.views.get(key)
    const headers: Record<string, string> = {}
    if (cached?.etag) headers["If-None-Match"] = cached.etag
    const response = await this.call("GET", "view", store, this.options.token, {
      query: `lines=${lines}`,
      headers,
      timeoutMs,
    })
    if (response.status === 304 && cached) return cached.body
    const ok = await this.ok(response)
    const etag = ok.headers.get("etag") ?? undefined
    this.views.set(key, { ...(etag ? { etag } : {}), body: ok.text })
    return ok.text
  }

  async note(store: string, note: string): Promise<NoteResult> {
    const response = await this.ok(
      await this.call("POST", "note", store, this.options.token, {
        body: { text: note },
        timeoutMs: this.options.toolTimeoutMs ?? TOOL_TIMEOUT_MS,
      }),
    )
    const payload = this.json(response)
    return {
      memory: noteOf(payload.memory),
      compressionPending: numberOrNull(payload.compression_pending),
    }
  }

  async recall(store: string, query: string): Promise<RecallResult> {
    const response = await this.ok(
      await this.call("GET", "recall", store, this.options.token, {
        query: `q=${encodeURIComponent(query)}`,
        timeoutMs: this.options.toolTimeoutMs ?? TOOL_TIMEOUT_MS,
      }),
    )
    const payload = this.json(response)
    const memories = Array.isArray(payload.memories) ? payload.memories.map(noteOf) : []
    const total = typeof payload.total_matches === "number" ? payload.total_matches : memories.length
    return { memories, totalMatches: total, truncated: payload.truncated === true }
  }

  async due(store: string): Promise<DueResult> {
    const response = await this.ok(
      await this.call("GET", "due", store, this.options.summarizerToken, {
        timeoutMs: this.options.summaryTimeoutMs ?? SUMMARY_TIMEOUT_MS,
      }),
    )
    const payload = this.json(response)
    const jobs = Array.isArray(payload.jobs)
      ? payload.jobs.map((raw) => {
          const job = raw !== null && typeof raw === "object" ? (raw as Record<string, unknown>) : {}
          return {
            block: text(job.block),
            size: typeof job.size === "number" ? job.size : 0,
            sources: Array.isArray(job.sources) ? job.sources : [],
            maxBytes: typeof job.max_bytes === "number" ? job.max_bytes : 0,
            version: text(job.version),
          }
        })
      : []
    return { jobs }
  }

  async summary(store: string, input: { block: string; version: string; text: string }): Promise<SummaryResult> {
    const response = await this.ok(
      await this.call("POST", "summary", store, this.options.summarizerToken, {
        body: { block: input.block, version: input.version, text: input.text },
        timeoutMs: this.options.summaryTimeoutMs ?? SUMMARY_TIMEOUT_MS,
      }),
    )
    const payload = this.json(response)
    return { block: text(payload.block), status: text(payload.status) }
  }

  sanitize(error: unknown): string {
    return this.cleared(error instanceof Error ? error.message : String(error))
  }
}
