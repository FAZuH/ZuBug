// A campaign server answering /plugin/* as the frozen contract says, over real
// HTTP, and one plugin instance against it with its clock and check-ins driven
// by the test.
import { Buffer } from "node:buffer"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import type { CampaignApi } from "../../src/campaign/index.ts"
import type { CheckIn } from "../../src/campaign/protocol.ts"
import { redactDeep, redactSecrets, TEXT_LIMIT } from "../../src/campaign/requests.ts"
import { fakeMcp, flush, memoryStorage, registerCleanup, scratchRepo, setupPlugin, type MemoryStorage } from "../harness.ts"

export const TOKEN = "campaign-token-000111222"

export const CAMPAIGN = {
  id: "c-3",
  status: "running",
  programs: ["example-platform/example-program"],
  instruction: "Look at the export features.",
  targets: ["app.example.com"],
  // Healthy machine with no session roles assigned; tests that create sessions set the roles.
  assignment: { coordinator: false, orchestrator: false },
  task_label: "campaign=c-3",
  joined_at: "2026-01-05T10:00:00Z",
  permission_timeout_minutes: 30,
}

export function fakeCampaignServer() {
  const mode = {
    status: "up" as "up" | "down" | "missing",
    campaign: CAMPAIGN as object | null,
    stop: null as object | null,
    limits: [] as object[],
    warnGrace: { percent: 120, seconds: 300 },
    goneSlots: [] as string[],
    slot: { granted: true } as { granted: boolean; reason?: string },
    autoAccept: false,
    model: undefined as object | null | undefined,
    openRequests: [] as object[],
    decisions: [] as object[],
    requestDeadline: null as string | null,
    requestFail: null as number | null,
    requestFailAfterCommit: null as number | null,
    requestDeleteFail: null as number | null,
    requestPutGate: undefined as Promise<void> | undefined,
    requestDeleteGate: undefined as Promise<void> | undefined,
    checkInGate: undefined as Promise<void> | undefined,
    now: Date.parse("2026-01-05T12:00:00Z"),
  }
  const checkIns: CheckIn[] = []
  const slotPuts: Array<{ slot: string; body: Record<string, unknown> }> = []
  const slotDeletes: string[] = []
  const requestPuts: Array<{ id: string; body: Record<string, unknown> }> = []
  const requestDeletes: string[] = []
  const appliedIds = new Set<string>()
  const openRequests = new Map<string, { id: string; kind: string; task: string | null }>()
  const requestRows = new Map<string, Record<string, unknown>>()
  const requests: Array<{ method: string; path: string; authorization: string; origin: string | null }> = []
  const DETAIL_LIMIT = 4 * 1024

  const prepareText = (raw: string, limit: number) => {
    const redactedText = redactSecrets(raw)
    let text = redactedText
    let truncated = false
    if (Buffer.byteLength(text, "utf8") > limit) {
      truncated = true
      let used = 0
      let cut = ""
      for (const char of text) {
        const size = Buffer.byteLength(char, "utf8")
        if (used + size > limit) break
        used += size
        cut += char
      }
      text = cut
    }
    return { text, truncated, redacted: redactedText !== raw }
  }

  const requestResponse = (id: string, body: Record<string, unknown>): Record<string, unknown> => {
    const kind = typeof body.kind === "string" ? body.kind : ""
    const text = (value: unknown): string => (typeof value === "string" ? value : "")
    const tool = kind === "permission" ? redactSecrets(text(body.tool)) : ""
    const target =
      kind === "permission"
        ? prepareText(text(body.target), TEXT_LIMIT)
        : { text: "", truncated: false, redacted: false }
    const detail = prepareText(text(body.detail), DETAIL_LIMIT)
    const questions = kind === "question" ? redactDeep(Array.isArray(body.questions) ? body.questions : []) : []
    const task = kind === "needs_you" && text(body.task).trim() !== "" ? text(body.task).trim() : null
    const campaign = mode.campaign as Record<string, unknown> | null
    const configured = campaign?.permission_timeout_minutes
    const minutes =
      typeof configured === "number" && Number.isFinite(configured) && configured > 0 ? configured : 30
    const deadline =
      kind === "needs_you"
        ? null
        : mode.requestDeadline ?? new Date(mode.now + minutes * 60_000).toISOString()
    return {
      id,
      campaign: text(body.campaign),
      machine: text(body.machine),
      session: text(body.session),
      role: "",
      kind,
      tool,
      target: target.text,
      target_truncated: target.truncated,
      target_redacted: target.redacted,
      detail: detail.text,
      detail_truncated: detail.truncated,
      detail_redacted: detail.redacted,
      questions,
      task,
      created_at: new Date(mode.now).toISOString(),
      deadline,
      status: "pending",
      outcome: null,
    }
  }

  const handle = async (request: Request): Promise<Response> => {
    const path = new URL(request.url).pathname
    requests.push({
      method: request.method,
      path,
      authorization: request.headers.get("authorization") ?? "",
      origin: request.headers.get("origin"),
    })
    if (mode.status === "missing") return Response.json({ error: "not found" }, { status: 404 })
    if (mode.status === "down") return Response.json({ error: "made to fail" }, { status: 500 })
    if (request.headers.get("authorization") !== `Bearer ${TOKEN}`) return Response.json({ error: "no" }, { status: 401 })
    if (path === "/plugin/check-in") {
      const body = (await request.json()) as CheckIn
      checkIns.push(body)
      for (const id of body.applied) {
        appliedIds.add(id)
        openRequests.delete(id)
      }
      const decided = new Set(mode.decisions.map((one) => (one as { id?: string }).id ?? ""))
      const manual = mode.openRequests.filter((one) => !decided.has((one as { id?: string }).id ?? ""))
      const listed = [...manual, ...openRequests.values()].filter(
        (one, index, all) => all.findIndex((other) => (other as { id?: string }).id === (one as { id?: string }).id) === index,
      )
      if (mode.checkInGate) await mode.checkInGate
      return Response.json({
        campaign: mode.campaign,
        stop: mode.stop,
        limits: mode.limits,
        warn_grace: mode.warnGrace,
        auto_accept: mode.autoAccept,
        ...(mode.model !== undefined ? { model: mode.model } : {}),
        gone_slots: mode.goneSlots,
        open_requests: listed,
        decisions: mode.decisions.filter((one) => !appliedIds.has((one as { id?: string }).id ?? "")),
      })
    }
    const slot = /^\/plugin\/slots\/([^/]+)$/.exec(path)?.[1]
    if (slot && request.method === "PUT") {
      slotPuts.push({ slot: decodeURIComponent(slot), body: (await request.json()) as Record<string, unknown> })
      return Response.json(mode.slot)
    }
    if (slot && request.method === "DELETE") {
      slotDeletes.push(decodeURIComponent(slot))
      return new Response(null, { status: 204 })
    }
    const requestId = /^\/plugin\/requests\/([^/]+)$/.exec(path)?.[1]
    if (requestId && request.method === "PUT") {
      const id = decodeURIComponent(requestId)
      if (mode.requestFail !== null) return Response.json({ error: "made to fail" }, { status: mode.requestFail })
      const body = (await request.json()) as Record<string, unknown>
      requestPuts.push({ id, body })
      if (mode.requestPutGate) await mode.requestPutGate
      if (!requestRows.has(id) && typeof body.kind === "string") {
        const task = typeof body.task === "string" ? body.task : null
        openRequests.set(id, { id, kind: body.kind, task })
        requestRows.set(id, requestResponse(id, body))
      }
      if (mode.requestFailAfterCommit !== null)
        return Response.json({ error: "response lost after commit" }, { status: mode.requestFailAfterCommit })
      return Response.json(requestRows.get(id) ?? { id, status: "pending", deadline: null })
    }
    if (requestId && request.method === "DELETE") {
      if (mode.requestDeleteFail !== null)
        return Response.json({ error: "made to fail" }, { status: mode.requestDeleteFail })
      if (mode.requestFail !== null) return Response.json({ error: "made to fail" }, { status: mode.requestFail })
      if (mode.requestDeleteGate) await mode.requestDeleteGate
      const id = decodeURIComponent(requestId)
      requestDeletes.push(id)
      openRequests.delete(id)
      const row = requestRows.get(id)
      if (row?.status === "pending") {
        row.status = "withdrawn"
        row.outcome = null
      }
      return new Response(null, { status: 204 })
    }
    return Response.json({ error: "not found" }, { status: 404 })
  }

  return {
    mode,
    handle,
    checkIns,
    slotPuts,
    slotDeletes,
    requestPuts,
    requestDeletes,
    requestRows,
    requests,
    openIds: () => [...openRequests.keys()],
    last: (): CheckIn => checkIns.at(-1)!,
    stop(fields: Record<string, unknown>) {
      mode.stop = { scope: "fleet", cause: "budget", budget: "tokens", mode: "soft", since: "2026-01-05T11:30:00Z", interrupt: false, ...fields }
    },
  }
}

export type CampaignServer = ReturnType<typeof fakeCampaignServer>

/** A directory as `zb init` leaves it, pointing at `url`. */
export function workspace(url: string, settings: Record<string, unknown> = { campaigns: true }): string {
  // Its own repository, so that its settings are not looked up further out.
  const dir = scratchRepo()
  mkdirSync(join(dir, ".opencode/zubug"), { recursive: true })
  mkdirSync(join(dir, ".opencode/agents"), { recursive: true })
  mkdirSync(join(dir, ".opencode/plugins"), { recursive: true })
  writeFileSync(join(dir, "AGENTS.md"), "fixture\n")
  writeFileSync(join(dir, ".zubug"), JSON.stringify({ role: "workspace" }))
  writeFileSync(join(dir, ".opencode/zubug/plugin.json"), JSON.stringify({ url: `${url}/mcp`, token: TOKEN, ...settings }))
  return dir
}

export function serve(server: CampaignServer): string {
  const http = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch: (request) =>
      new URL(request.url).pathname.startsWith("/plugin/")
        ? server.handle(request)
        : Response.json({ error: "not found" }, { status: 404 }),
  })
  registerCleanup(() => http.stop(true))
  return `http://127.0.0.1:${http.port}`
}

export const forgetProcess = (): void => {
  delete (globalThis as { [key: symbol]: unknown })[Symbol.for("zubug.campaign.runtime.v1")]
}

export type Sessions = Map<
  string,
  {
    agent?: string
    parentID?: string
    tokens?: Record<string, unknown>
    model?: { id: string; providerID: string; variant?: string }
  }
>

export interface PluginOptions {
  project?: string
  storage?: MemoryStorage
  sessions?: Sessions
  plugins?: object[]
  models?: Array<Record<string, unknown>>
  defaultModel?: { id: string; providerID: string; variant?: string } | null
  env?: Record<string, string | undefined>
  settings?: Record<string, unknown>
  permissions?: Record<string, Array<Record<string, unknown>>>
  forms?: Record<string, Array<Record<string, unknown>>>
  onInterrupt?: (sessionID: string) => Promise<void>
  onPrompt?: (sessionID: string) => Promise<void> | void
  onPermissionReply?: (input: Record<string, unknown>) => Promise<void> | void
  sessionNotFound?: ReadonlySet<string>
  createdSessionPrefix?: string
  sessionGetFails?: boolean
  seams?: Record<string, unknown>
}

export async function startCampaign(server: CampaignServer = fakeCampaignServer(), options: PluginOptions = {}) {
  const project = options.project ?? workspace(serve(server), options.settings)
  const storage = options.storage ?? memoryStorage()
  const sessions: Sessions = options.sessions ?? new Map()
  const errors: string[] = []
  const clock = { now: Date.parse("2026-01-05T12:00:00Z") }
  // A test can fail one readiness probe without changing the rest.
  const readiness = { model: true, contextWatch: true, foreman: true, coordinator: true }
  let api: CampaignApi | undefined
  // Each instance stands for a fresh process: the runtime a hot reload would keep goes.
  forgetProcess()
  registerCleanup(forgetProcess)
  const plugin = await setupPlugin({
    locationDirectory: project,
    sessionDirectory: project,
    storage,
    sessions,
    ...(options.sessionNotFound ? { sessionNotFound: options.sessionNotFound } : {}),
    ...(options.createdSessionPrefix ? { createdSessionPrefix: options.createdSessionPrefix } : {}),
    ...(options.sessionGetFails ? { sessionGetFails: options.sessionGetFails } : {}),
    ...(options.permissions ? { permissions: options.permissions } : {}),
    ...(options.forms ? { forms: options.forms } : {}),
    ...(options.onInterrupt ? { onInterrupt: options.onInterrupt } : {}),
    ...(options.onPrompt ? { onPrompt: options.onPrompt } : {}),
    ...(options.onPermissionReply ? { onPermissionReply: options.onPermissionReply } : {}),
    env: { HOSTNAME: "hunt-box-1", ZUBUG_CAMPAIGNS: undefined, ...options.env },
    context: {
      agent: {
        list: async () => ({
          location: { directory: project },
          data: [
            ...(readiness.coordinator ? [{ id: "coordinator" }] : []),
            ...(readiness.foreman ? [{ id: "foreman" }] : []),
          ],
        }),
      },
      model: {
        list: async () => ({
          data: options.models ?? [
            { id: "m1", providerID: "fake", name: "m1", enabled: true, type: "chat" },
            { id: "m2", providerID: "fake", name: "m2", enabled: true, type: "chat" },
          ],
        }),
        default: async () => {
          if (!readiness.model) throw new Error("model unavailable")
          return { data: options.defaultModel === undefined ? { id: "m1", providerID: "fake" } : options.defaultModel }
        },
      },
      plugin: {
        list: async () => {
          if (!readiness.contextWatch) throw new Error("plugins unavailable")
          return { data: options.plugins ?? [{ id: "opencode-context-watch", state: { status: "active" } }] }
        },
      },
    },
    options: {
      _mcpFetch: fakeMcp().fetch,
      _log: (error: unknown) => errors.push(String(error)),
      _board: { pollMs: 3_600_000, retryMs: 0 },
      _campaign: {
        manual: true,
        now: () => clock.now,
        zbVersion: async () => "9.9.9",
        onStart: (started: CampaignApi) => (api = started),
        ...(options.seams ?? {}),
      },
    },
  })

  const tick = async (): Promise<void> => {
    await flush()
    await api!.tick()
    await api!.settled()
    await flush()
  }
  const event = async (type: string, data: Record<string, unknown>): Promise<void> => {
    plugin.emitData(type, data)
    await flush()
    await flush()
    await api?.settled()
  }
  const executeAfter = async (input: Record<string, unknown>): Promise<void> => {
    await plugin.executeAfter(input)
    await api?.settled()
  }
  const run = (sessionID: string) => event("session.execution.started", { sessionID })
  const end = (sessionID: string) => event("session.execution.succeeded", { sessionID })
  const before = (sessionID: string, tool: string, input: unknown = {}, id = "call_1") =>
    plugin.executeBefore({ sessionID, tool, input, id })
  /** A whole `subagent` call that starts `child`, which is then running. */
  const spawn = async (parent: string, child: string, agent = "hunter", id = `call_${child}`): Promise<void> => {
    const input = { agent, description: child, prompt: "hunt" }
    await before(parent, "subagent", input, id)
    const parentModel = sessions.get(parent)?.model
    sessions.set(child, { parentID: parent, agent, ...(parentModel ? { model: parentModel } : {}) })
    await executeAfter({
      sessionID: parent,
      tool: "subagent",
      id,
      input,
      status: "completed",
      result: { output: { sessionID: child, status: "running" } },
    })
    await run(child)
  }
  /** The foreman the plugin would create, known to the server's campaign. */
  const foreman = async (sessionID = "ses_orc"): Promise<string> => {
    await tick()
    api!.register(sessionID, "orchestrator")
    return sessionID
  }
  const told = (sessionID: string) => plugin.syntheticCalls.filter((call) => call.sessionID === sessionID)

  return {
    ...plugin,
    server,
    project,
    storage,
    sessions,
    errors,
    clock,
    readiness,
    api: () => api,
    tick,
    event,
    executeAfter,
    run,
    end,
    before,
    spawn,
    foreman,
    told,
  }
}
