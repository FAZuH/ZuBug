// A campaign server answering /plugin/* as the frozen contract says, over real
// HTTP, and one plugin instance against it with its clock and check-ins driven
// by the test.
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import type { CampaignApi } from "../../src/campaign/index.ts"
import type { CheckIn } from "../../src/campaign/protocol.ts"
import { fakeMcp, flush, memoryStorage, registerCleanup, scratchRepo, setupPlugin, type MemoryStorage } from "../harness.ts"

export const TOKEN = "campaign-token-000111222"

export const CAMPAIGN = {
  id: "c-3",
  status: "running",
  programs: ["example-platform/example-program"],
  instruction: "Look at the export features.",
  targets: ["app.example.com"],
  assignment: { coordinator: true, orchestrator: true },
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
    openRequests: [] as object[],
    decisions: [] as object[],
    requestDeadline: null as string | null,
    requestFail: null as number | null,
  }
  const checkIns: CheckIn[] = []
  const slotPuts: Array<{ slot: string; body: Record<string, unknown> }> = []
  const slotDeletes: string[] = []
  const requestPuts: Array<{ id: string; body: Record<string, unknown> }> = []
  const requestDeletes: string[] = []
  const appliedIds = new Set<string>()
  const openRequests = new Map<string, { id: string; kind: string; task: string | null }>()
  const requests: Array<{ method: string; path: string; authorization: string; origin: string | null }> = []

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
      return Response.json({
        campaign: mode.campaign,
        stop: mode.stop,
        limits: mode.limits,
        warn_grace: mode.warnGrace,
        auto_accept: mode.autoAccept,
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
      if (typeof body.kind === "string") {
        const task = typeof body.task === "string" ? body.task : null
        if (!openRequests.has(id)) openRequests.set(id, { id, kind: body.kind, task })
      }
      return Response.json({ id, status: "pending", deadline: mode.requestDeadline })
    }
    if (requestId && request.method === "DELETE") {
      if (mode.requestFail !== null) return Response.json({ error: "made to fail" }, { status: mode.requestFail })
      const id = decodeURIComponent(requestId)
      requestDeletes.push(id)
      openRequests.delete(id)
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
    requests,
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

export type Sessions = Map<string, { agent?: string; parentID?: string; tokens?: Record<string, unknown> }>

export interface PluginOptions {
  project?: string
  storage?: MemoryStorage
  sessions?: Sessions
  plugins?: object[]
  env?: Record<string, string | undefined>
  settings?: Record<string, unknown>
  permissions?: Record<string, Array<Record<string, unknown>>>
  forms?: Record<string, Array<Record<string, unknown>>>
  onInterrupt?: (sessionID: string) => Promise<void>
  seams?: Record<string, unknown>
}

export async function startCampaign(server: CampaignServer = fakeCampaignServer(), options: PluginOptions = {}) {
  const project = options.project ?? workspace(serve(server), options.settings)
  const storage = options.storage ?? memoryStorage()
  const sessions: Sessions = options.sessions ?? new Map()
  const errors: string[] = []
  const clock = { now: Date.parse("2026-01-05T12:00:00Z") }
  // A test can fail one readiness probe without changing the rest.
  const readiness = { model: true, contextWatch: true }
  let api: CampaignApi | undefined
  // Each instance stands for a fresh process: the runtime a hot reload would keep goes.
  forgetProcess()
  registerCleanup(forgetProcess)
  const plugin = await setupPlugin({
    locationDirectory: project,
    sessionDirectory: project,
    storage,
    sessions,
    ...(options.permissions ? { permissions: options.permissions } : {}),
    ...(options.forms ? { forms: options.forms } : {}),
    ...(options.onInterrupt ? { onInterrupt: options.onInterrupt } : {}),
    env: { HOSTNAME: "hunt-box-1", ZUBUG_CAMPAIGNS: undefined, ...options.env },
    context: {
      model: {
        default: async () => {
          if (!readiness.model) throw new Error("model unavailable")
          return { data: { id: "m1", providerID: "fake" } }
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
        zbVersion: async () => "0.7.0",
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
    sessions.set(child, { parentID: parent, agent })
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
