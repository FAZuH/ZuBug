// A stand-in for the optmem v0.1.1 HTTP routes used by the ZuBug plugin:
// bearer roles, one store per program, ETag/304 views, due jobs and summaries.
import { createHash } from "node:crypto"

export const AGENT_TOKEN = "agent-token-0123456789abcdef"
export const SUMMARIZER_TOKEN = "summarizer-token-0123456789abcdef"
export const ADMIN_TOKEN = "admin-token-0123456789abcdef"

type Role = "agent" | "summarizer" | "admin"

interface Note {
  id: number
  date: string
  text: string
}

interface Store {
  nextId: number
  notes: Note[]
  summaries: Map<string, string>
}

export interface FakeRequest {
  method: string
  path: string
  role: Role | undefined
  body: unknown
  ifNoneMatch: string | null
}

export interface FakeOptmem {
  url: string
  requests: FakeRequest[]
  notes: (store: string) => Note[]
  summaries: (store: string) => Map<string, string>
  mode: {
    delayMs: number
    fail: boolean
    leakTokenInError: boolean
  }
  stop: () => void
}

const MAX_BYTES = 280
const encoder = new TextEncoder()

function dueJobs(store: Store) {
  const jobs: Array<{ block: string; size: number; sources: unknown[]; max_bytes: number; version: string }> = []
  for (let start = 0; start + 1 < store.notes.length; start += 2) {
    const block = `#${start}-${start + 1}`
    if (store.summaries.has(block)) continue
    const pair = store.notes.slice(start, start + 2)
    const version = createHash("sha256")
      .update(block)
      .update("\0")
      .update(pair.map((note) => note.text).join("\0"))
      .digest("hex")
      .slice(0, 16)
    jobs.push({
      block,
      size: 2,
      sources: pair.map((note) => ({ type: "note", account: note.id, date: note.date, text: note.text })),
      max_bytes: MAX_BYTES,
      version,
    })
  }
  return jobs
}

function viewBody(store: Store, lines: number): string {
  const rows: string[] = []
  for (const [block, text] of store.summaries) rows.push(`summary ${block}: ${text}`)
  for (const note of store.notes) rows.push(`#${note.id} ${note.date} ${note.text}`)
  return rows.slice(0, lines).join("\n")
}

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } })
}

export function startFakeOptmem(): FakeOptmem {
  const stores = new Map<string, Store>()
  const requests: FakeRequest[] = []
  const mode = { delayMs: 0, fail: false, leakTokenInError: false }
  const tokens = new Map<string, Role>([
    [AGENT_TOKEN, "agent"],
    [SUMMARIZER_TOKEN, "summarizer"],
    [ADMIN_TOKEN, "admin"],
  ])
  const storeOf = (name: string): Store => {
    let store = stores.get(name)
    if (!store) {
      store = { nextId: 1, notes: [], summaries: new Map() }
      stores.set(name, store)
    }
    return store
  }
  const server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    async fetch(request) {
      const url = new URL(request.url)
      if (url.pathname === "/healthz") return new Response("ok")
      const raw = request.headers.get("authorization") ?? ""
      const presented = raw.startsWith("Bearer ") ? raw.slice("Bearer ".length) : ""
      const role = tokens.get(presented)
      if (mode.delayMs > 0) await Bun.sleep(mode.delayMs)
      if (mode.fail) return json(503, { error: "memory server down" })
      if (!role) {
        return json(401, {
          error: mode.leakTokenInError && presented ? `invalid bearer token ${presented}` : "missing or invalid bearer token",
        })
      }

      const match = /^\/(note|recall|view|due|summary)\/(.+)$/.exec(url.pathname)
      if (!match) return json(404, { error: "not found" })
      const route = match[1]!
      const storeName = decodeURIComponent(match[2]!)
      if (!/^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/.test(storeName)) return json(400, { error: "invalid store name" })
      const store = storeOf(storeName)
      let body: unknown = undefined
      if (request.method === "POST") {
        const text = await request.text()
        try {
          body = JSON.parse(text)
        } catch {
          return json(400, { error: "invalid JSON body" })
        }
      }
      requests.push({
        method: request.method,
        path: url.pathname + url.search,
        role,
        body,
        ifNoneMatch: request.headers.get("if-none-match"),
      })

      if (route === "note" && request.method === "POST") {
        if (role !== "agent" && role !== "admin") return json(403, { error: "this token role cannot add notes" })
        const record = body !== null && typeof body === "object" ? (body as Record<string, unknown>) : {}
        const keys = Object.keys(record)
        if (keys.some((key) => key !== "text") || typeof record.text !== "string") {
          return json(400, { error: "invalid note body" })
        }
        const text = record.text.trim()
        if (!text) return json(400, { error: "note cannot be empty" })
        if (/[\r\n]/.test(text)) return json(400, { error: "note must be one line" })
        if (encoder.encode(text).length > MAX_BYTES) return json(400, { error: `note is over ${MAX_BYTES} bytes` })
        const note = { id: store.nextId++, date: "2026-12-26", text }
        store.notes.push(note)
        const due = dueJobs(store)
        return json(201, { memory: note, compression_pending: due.length > 0 ? due.length : null })
      }

      if (route === "recall" && request.method === "GET") {
        const q = url.searchParams.get("q")
        if (!q) return json(400, { error: "missing or empty q" })
        let regex: RegExp
        try {
          regex = new RegExp(q, "i")
        } catch (error) {
          return json(400, { error: `invalid regex: ${error instanceof Error ? error.message : String(error)}` })
        }
        const matched = store.notes.filter((note) => regex.test(note.text))
        return json(200, {
          memories: matched,
          total_matches: matched.length,
          truncated: false,
        })
      }

      if (route === "view" && request.method === "GET") {
        const linesParam = url.searchParams.get("lines")
        const lines = linesParam === null ? 96 : Number(linesParam)
        if (!Number.isInteger(lines) || lines < 0) return json(400, { error: "lines must be a non-negative whole number" })
        const text = viewBody(store, lines)
        const etag = `"${createHash("sha1").update(text).digest("hex").slice(0, 16)}"`
        if (request.headers.get("if-none-match") === etag) {
          return new Response(null, { status: 304, headers: { ETag: etag } })
        }
        return new Response(text, { status: 200, headers: { "Content-Type": "text/plain; charset=utf-8", ETag: etag } })
      }

      if (route === "due" && request.method === "GET") {
        if (role !== "summarizer" && role !== "admin") {
          return json(403, { error: "this token role cannot read summary jobs" })
        }
        return json(200, { jobs: dueJobs(store) })
      }

      if (route === "summary" && request.method === "POST") {
        if (role !== "summarizer" && role !== "admin") {
          return json(403, { error: "this token role cannot submit summaries" })
        }
        const record = body !== null && typeof body === "object" ? (body as Record<string, unknown>) : {}
        if (typeof record.block !== "string" || typeof record.version !== "string" || typeof record.text !== "string") {
          return json(400, { error: "block, version and text are required" })
        }
        const block = record.block.startsWith("#") ? record.block : `#${record.block}`
        if (store.summaries.has(block)) return json(200, { block, status: "already_settled" })
        const job = dueJobs(store).find((one) => one.block === block)
        if (!job) return json(400, { error: "block is not due" })
        if (record.version !== job.version) return json(409, { error: "stale summary version" })
        const text = record.text.trim()
        if (!text) return json(400, { error: "summary cannot be empty" })
        if (/[\r\n]/.test(text)) return json(400, { error: "summary must be one line" })
        if (encoder.encode(text).length > job.max_bytes) return json(400, { error: `summary is over ${job.max_bytes} bytes` })
        store.summaries.set(block, text)
        return json(200, { block, status: "saved" })
      }

      return json(404, { error: "not found" })
    },
  })
  return {
    url: `http://127.0.0.1:${server.port}`,
    requests,
    notes: (store) => storeOf(store).notes,
    summaries: (store) => storeOf(store).summaries,
    mode,
    stop: () => void server.stop(true),
  }
}
