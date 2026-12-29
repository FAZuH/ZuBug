import type { Plugin } from "@opencode/plugin"
import { startBoard, type Board, type BoardSeams } from "./board/board.js"
import { startCampaigns, type Campaigns, type CampaignSeams } from "./campaign/index.js"
import { startMemory, type Memory, type MemorySeams } from "./memory/index.js"
import { pausedNames } from "./board/front.js"
import { discoverConnection, type ConnectionConfig } from "./config.js"
import {
  EVENT_PAGE_LIMIT,
  EVENT_POLL_INTERVAL_MS,
  EVENT_POLL_MAX_BACKOFF_MS,
  MAX_NOTIFIED,
  MAX_WAKES,
  parseEventPage,
  processEventPage,
  type ControlAction,
  type EventPage,
  type Notice,
} from "./events.js"
import { createHeartbeat, type PresenceActivity, type PresenceReport } from "./heartbeat.js"
import { canonicalProject, machineName, resolveAgentName } from "./identity.js"
import { asRecord } from "./json.js"
import { McpClient, McpError, type FetchLike } from "./mcp.js"
import { zbToolName } from "./zb-tool.js"
import {
  parseState,
  STATE_KEY,
  type AgentEventsState,
  type PluginState,
  type SessionState,
} from "./state.js"

// The subset of the OpenCode v2 plugin Context this plugin uses. It is
// structural so the package has no runtime dependency: the SDK import above is
// type-only, and the assertions below keep this subset tied to the real Context.
export interface StorageLike {
  get(key: string): Promise<unknown>
  set(key: string, value: unknown): Promise<void>
}

export interface RegistrationLike {
  dispose?: () => Promise<void> | void
}

export interface ToolContextLike {
  sessionID: string
}

export interface ToolResultLike {
  content?: string
  metadata?: Record<string, unknown>
}

export interface ToolInfoLike {
  name: string
  description: string
  input: Record<string, unknown>
  options?: { codemode?: boolean }
  execute(input: unknown, context: ToolContextLike): Promise<ToolResultLike>
}

export interface ToolEditorLike {
  add(tool: ToolInfoLike): void
}

// The execute.before payload (the host adds agent, messageID and id; the gate
// only reads the session and the tool name).
export interface ExecuteBeforeEventLike {
  sessionID: string
  tool: string
  input?: unknown
  id?: string
}

// The execute.after payload, as far as the plugin reads it.
export interface ExecuteAfterEventLike {
  sessionID: string
  tool: string
  input?: unknown
  id?: string
  status: "completed" | "error"
  result?: unknown
}

export interface ToolDomainLike {
  transform(callback: (editor: ToolEditorLike) => void): Promise<RegistrationLike>
  hook(
    name: "execute.before",
    callback: (event: ExecuteBeforeEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook(
    name: "execute.after",
    callback: (event: ExecuteAfterEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
}

export interface PromptEventLike {
  sessionID: string
}

export interface SystemPartLike {
  type?: string
  text?: string
  [key: string]: unknown
}

export interface ContextEventLike {
  sessionID: string
  agent?: string
  system?: SystemPartLike[]
  messages?: unknown[]
  tools?: Record<string, unknown>
}

export interface IdleEventLike {
  sessionID: string
  background?: ReadonlyArray<unknown>
}

export interface EventLike {
  type: string
  data?: { sessionID?: unknown }
}

export interface EventDomainLike {
  subscribe(options?: { types?: readonly string[] }): AsyncIterable<EventLike>
}

// The session hooks the plugin listens to: a prompt or a model request means a
// turn is running (busy), the idle hook means it finished (idle).
export interface PermissionDomainLike {
  list?(input: { sessionID: string }): Promise<unknown>
  reply?(input: {
    sessionID: string
    requestID: string
    decision: "once" | "always" | "reject"
    message?: string
  }): Promise<unknown>
}

export interface FormDomainLike {
  list?(input: { sessionID: string }): Promise<unknown>
  reply?(input: { sessionID: string; formID: string; answer: Record<string, string | string[]> }): Promise<unknown>
  cancel?(input: { sessionID: string; formID: string; message?: string }): Promise<unknown>
}

export interface SyntheticInputLike {
  sessionID: string
  text: string
  description?: string
  metadata?: Record<string, unknown>
  resume?: boolean
  delivery?: "steer" | "queue"
}

export interface SessionCreateLike {
  parentID?: string
  title?: string
  agent?: string
  model?: { id: string; providerID: string; variant?: string }
  metadata?: Record<string, unknown>
}

export interface SessionPromptLike {
  sessionID: string
  text: string
  delivery?: "steer" | "queue"
  resume?: boolean
}

export interface SessionLike {
  get(input: { sessionID: string }): Promise<unknown>
  synthetic(input: SyntheticInputLike): Promise<unknown>
  // Used by campaigns only.
  interrupt?(input: { sessionID: string }): Promise<unknown>
  list?(input?: { parentID?: string; directory?: string; cursor?: string; limit?: number }): Promise<unknown>
  create?(input: { title?: string; agent?: string; model?: { id: string; providerID: string; variant?: string } }): Promise<unknown>
  prompt?(input: { sessionID: string; text: string }): Promise<unknown>
  switchAgent?(input: { sessionID: string; agent: string }): Promise<unknown>
  switchModel?(input: { sessionID: string; model: { id: string; providerID: string; variant?: string } }): Promise<unknown>
  form?: FormDomainLike
  hook(
    name: "prompt",
    callback: (event: PromptEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook(
    name: "context",
    callback: (event: ContextEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook(
    name: "compaction",
    callback: (event: ContextEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook(
    name: "generate",
    callback: (event: ContextEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook(
    name: "experimental.idle",
    callback: (event: IdleEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
}

export interface AgentDomainLike {
  get?(input: { agentID: string }): Promise<unknown>
  list?(input?: { location?: { directory?: string } }): Promise<unknown>
}

export interface PluginContextLike {
  options?: Record<string, unknown>
  location?: { directory?: string }
  storage?: StorageLike
  event: EventDomainLike
  session: SessionLike
  tool: ToolDomainLike
  // The memory subagent's model and what campaigns report about the machine.
  agent?: AgentDomainLike
  permission?: PermissionDomainLike
  model?: {
    list?: (input?: { location?: { directory?: string } }) => Promise<unknown>
    default?: (input?: { location?: { directory?: string } }) => Promise<unknown>
  }
  plugin?: { list?: () => Promise<unknown> }
}

// Compile-time tie to the real v2 API: the import above is type-only (erased
// at runtime), and these assertions fail to typecheck if the real Context stops
// providing a member the local subset declares, or if the whoami result stops
// being a valid tool result.
type RealContext = Plugin.Context
type RealToolEditor = Parameters<Parameters<RealContext["tool"]["transform"]>[0]>[0]
type RealToolInfo = Parameters<RealToolEditor["add"]>[0]
type RealToolContext = Parameters<RealToolInfo["execute"]>[1]
type RealToolResult = Awaited<ReturnType<RealToolInfo["execute"]>>
type Assert<T extends true> = T
type _ContextIsSubset = Assert<RealContext extends PluginContextLike ? true : false>
type _StorageIsSubset = Assert<RealContext["storage"] extends StorageLike ? true : false>
type _ToolContextIsSubset = Assert<RealToolContext extends ToolContextLike ? true : false>
type _ToolResultIsValid = Assert<ToolResultLike extends RealToolResult ? true : false>

export const TOOL_ID = "zubug_whoami"
const BOARD_READ_TOOLS: ReadonlySet<string> = new Set(["zboard_tasks", "zboard_read", "zboard_inbox"])
// Their arguments that write: a wait for a kind, and following a thread.
const BOARD_WRITE_ARGS = ["wake", "follow"]

// While paused an agent may read the board, and renew or release its claim.
function allowedOnBoard(tool: string, input: unknown): boolean {
  const args = asRecord(input)
  if (BOARD_READ_TOOLS.has(tool)) return BOARD_WRITE_ARGS.every((name) => args?.[name] === undefined)
  const action = args?.action
  return tool === "zboard_task" && (action === "renew" || action === "release")
}

// Hard gate allowlist (#230). The host names an MCP tool
// `zb-<server id>_<tool>` in a tool call and `zb-<server id>.<tool>` in Code
// Mode, while a permission rule may spell it `zb_<tool>`: every spelling
// normalizes to the bare tool name before it is classified. While an agent is
// paused only these run: read-only built-ins, whoami, the store path and the
// server's read-only tools (the board tools have their own rule above). Every
// mutating tool (write, edit, bash/shell, patch, ledger, finding and hunt
// writes, run_gate) is refused.
const READ_ONLY_TOOLS: ReadonlySet<string> = new Set(["read", "grep", "glob", "list", "webfetch"])
// The tools the ZuBug server marks readOnlyHint in tools/list.
export const ZB_READ_TOOLS: ReadonlySet<string> = new Set([
  "get_record",
  "list_snapshots",
  "read_snapshot",
  "list_records",
  "list_findings",
  "search_records",
  "read_artifact",
  "check_finding",
  "get_path",
  "get_status",
  "score_cvss",
  "check_repo",
  "read_wiki",
  "review_findings",
  "get_finding_stats",
  "plan_gc",
  "run_doctor",
  "get_config",
  "get_workspace",
  "get_auth_status",
])
// `path` and the suffix rule are for a server from before the toolsets.
const COORDINATION_TOOLS: ReadonlySet<string> = new Set([TOOL_ID, "path"])
// The plugin calls these itself over MCP. A session tool call with the same
// name could ack a control event (the resume) or overwrite presence, so it
// never runs while paused - agent_status ends like a read tool but is a write.
const SESSION_DENIED_TOOLS: ReadonlySet<string> = new Set([
  "report_presence",
  "poll_events",
  "agent_status",
  "agent_events",
])
const READ_ONLY_ZB_SUFFIX = /_(list|show|search|status)$/

function allowedWhilePaused(tool: string): boolean {
  // Built-ins and the plugin's own tool carry no MCP server segment.
  if (READ_ONLY_TOOLS.has(tool) || tool === TOOL_ID) return true
  const name = zbToolName(tool)
  if (name === undefined) return false
  if (SESSION_DENIED_TOOLS.has(name)) return false
  if (COORDINATION_TOOLS.has(name) || ZB_READ_TOOLS.has(name)) return true
  return name === "status" || READ_ONLY_ZB_SUFFIX.test(name)
}

// Presence and events are an opt-in toolset of the server, picked in the URL.
// A server from before the toolsets ignores the query.
function presenceURL(url: string): string {
  try {
    const parsed = new URL(url)
    parsed.searchParams.set("toolsets", "presence")
    return parsed.toString()
  } catch {
    return url
  }
}

// Call a tool by its name, or by the name a server from before the toolsets
// used for it.
async function callRenamed(
  client: McpClient,
  name: string,
  previousName: string,
  args: Record<string, unknown>,
): Promise<unknown> {
  try {
    return await client.callTool(name, args)
  } catch (error) {
    if (!(error instanceof McpError) || error.message !== `Unknown tool: ${name}`) throw error
    return client.callTool(previousName, args)
  }
}

const server = {
  id: "zubug",
  async setup(ctx: PluginContextLike): Promise<() => Promise<void>> {
    let storageAvailable =
      typeof ctx.storage?.get === "function" && typeof ctx.storage?.set === "function"
    let state: PluginState = { sessions: {}, agents: {} }
    if (storageAvailable) {
      try {
        state = parseState(await ctx.storage!.get(STATE_KEY))
      } catch {
        storageAvailable = false
      }
    }

    const persist = async (): Promise<void> => {
      if (!storageAvailable) return
      try {
        await ctx.storage!.set(STATE_KEY, JSON.parse(JSON.stringify(state)) as unknown)
      } catch {
        storageAvailable = false
      }
    }

    const sessionDirectory = async (sessionID: string): Promise<string> => {
      try {
        const resolved = await ctx.session.get({ sessionID })
        const info = asRecord(asRecord(resolved)?.data ?? resolved)
        const location = asRecord(info?.location)
        const directory =
          (typeof location?.directory === "string" ? location.directory : undefined) ??
          (typeof info?.directory === "string" ? info.directory : undefined)
        if (directory) return directory
      } catch {
        // fall back to the plugin location
      }
      return ctx.location?.directory ?? process.cwd()
    }

    let board: Board | undefined
    // The hard gate's state: agents paused by the operator, updated by the
    // control notice handler. It is independent of heartbeat tracking and
    // runtime only - a restart starts unpaused (fail open), and resume removes
    // the agent, so no persisted state can wedge a session.
    const pausedAgents = new Set<string>()
    // With the board on, a session has one name for presence, events, pause and tasks.
    const rename = async (sessionID: string, entry: SessionState): Promise<SessionState> => {
      let name: string
      try {
        name = await board!.name(sessionID)
      } catch (error) {
        // The old name keeps working; the next use tries again.
        log(error)
        return entry
      }
      const old = entry.agent
      if (old === name) return entry
      entry.agent = name
      const mine = (state.agents[name] ??= { cursor: null, wakes: 0, notified: [] })
      heartbeat.forget(old, sessionID)
      if (pausedAgents.has(old)) {
        pausedAgents.add(name)
        pausedNames().add(name)
      }
      // While other sessions use the old name, what belongs to it stays theirs.
      if (!Object.values(state.sessions).some((other) => other.agent === old)) {
        pausedAgents.delete(old)
        pausedNames().delete(old)
        const left = state.agents[old]
        if (left) {
          mine.wakes = Math.max(mine.wakes, left.wakes)
          mine.notified = [...new Set([...left.notified, ...mine.notified])].slice(-MAX_NOTIFIED)
          left.movedTo = name
        }
      }
      await persist()
      return entry
    }
    // A new session has no old name to fall back on but the configured one.
    const nameFor = async (sessionID: string): Promise<string> => {
      try {
        if (board) return await board.name(sessionID)
      } catch (error) {
        log(error)
      }
      return resolveAgentName(process.env, sessionID)
    }
    const binding = new Map<string, Promise<SessionState>>()
    const bind = (sessionID: string): Promise<SessionState> => {
      const existing = state.sessions[sessionID]
      if (existing) return board && board.known(sessionID) !== existing.agent ? rename(sessionID, existing) : Promise.resolve(existing)
      const pending = binding.get(sessionID)
      if (pending) return pending
      const promise = (async (): Promise<SessionState> => {
        const entry: SessionState = {
          agent: await nameFor(sessionID),
          project: canonicalProject(await sessionDirectory(sessionID)),
          last_active: Date.now(),
        }
        state.sessions[sessionID] = entry
        state.agents[entry.agent] ??= { cursor: null, wakes: 0, notified: [] }
        await persist()
        return entry
      })()
      binding.set(sessionID, promise)
      void promise.then(
        () => binding.delete(sessionID),
        () => binding.delete(sessionID),
      )
      return promise
    }

    // Test seams: the harness injects the HTTP transport and a silent log.
    const fetchOption = ctx.options?._mcpFetch
    const fetchImpl = typeof fetchOption === "function" ? (fetchOption as FetchLike) : undefined
    const logOption = ctx.options?._log
    const log =
      typeof logOption === "function"
        ? (logOption as (error: unknown) => void)
        : (error: unknown): void => {
            const message = error instanceof Error ? error.message : String(error)
            console.error(`[zubug] presence heartbeat failed: ${message}`)
          }

    let mcp: { url: string; token?: string; client: McpClient } | undefined
    const clientFor = (url: string, { token, tokenSource }: ConnectionConfig): McpClient => {
      if (mcp && mcp.url === url && mcp.token === token) return mcp.client
      // zb itself uses no proxy, so its login must not reach one.
      const direct = tokenSource === "zb login"
      mcp = { url, token, client: new McpClient(presenceURL(url), token, fetchImpl, undefined, direct) }
      return mcp.client
    }

    // One beat per agent, never per session. The server keeps stored fields a
    // report leaves out. An unconfigured or unreachable server never reaches
    // the agent: failures are logged and swallowed by the heartbeat.
    const reportPresence = async (report: PresenceReport): Promise<void> => {
      const entry = state.sessions[report.session]
      if (!entry) return
      const discovered = discoverConnection({ projectDir: entry.project, env: process.env })
      if (!discovered.url) return
      await callRenamed(clientFor(discovered.url, discovered), "report_presence", "agent_status", {
        agent: report.agent,
        machine: machineName(),
        session: report.session,
        state: report.state,
      })
    }

    const heartbeat = createHeartbeat({ report: reportPresence, onError: log })

    // Only sessions this plugin has bound to an identity report presence:
    // parent and subagent sessions of one agent aggregate into its one row,
    // and a session nobody bound is ignored instead of tracked forever.
    // Every hook and execution event also stamps activity: the newest session
    // of an agent receives its notices, and idle entries are pruned.
    const updatePresence = (sessionID: string, activity: PresenceActivity): void => {
      const entry = state.sessions[sessionID]
      if (!entry) return
      entry.last_active = Date.now()
      const beat = (): void => {
        heartbeat.activity(entry.agent, sessionID, activity)
        // A new name may be paused before the heartbeat knows it.
        if (pausedAgents.has(entry.agent)) heartbeat.setState(entry.agent, "paused")
      }
      // Never under a name the board is about to replace.
      if (board && board.known(sessionID) !== entry.agent) void bind(sessionID).then(beat).catch(log)
      else beat()
    }

    const registrations: RegistrationLike[] = []

    registrations.push(
      await ctx.session.hook("prompt", async (event) => {
        const entry = await bind(event.sessionID)
        entry.last_active = Date.now()
        board?.prompted(event.sessionID)
        // A user prompt re-arms the agent's wake budget; the cursor survives it.
        let rearmed = false
        for (const [agent, eventsState] of Object.entries(state.agents)) {
          if ((agent !== entry.agent && eventsState.movedTo !== entry.agent) || eventsState.wakes === 0) continue
          eventsState.wakes = 0
          rearmed = true
        }
        if (rearmed) await persist()
        updatePresence(event.sessionID, "busy")
      }),
    )

    registrations.push(
      await ctx.session.hook("context", (event) => {
        updatePresence(event.sessionID, "busy")
      }),
    )

    registrations.push(
      await ctx.session.hook("experimental.idle", (event) => {
        updatePresence(event.sessionID, "idle")
      }),
    )

    // The idle hook does not run after an interruption, a failure or
    // control-only work (a manual compaction), so the execution events also
    // settle a session back to idle. The names are the OpenCode v2 event types
    // (@opencode/plugin 2.2.5: OpenCodeEvent in @opencode/client).
    type PresenceEventType =
      | "session.execution.started"
      | "session.execution.succeeded"
      | "session.execution.failed"
      | "session.execution.interrupted"
      | "session.idle"
    const IDLE_EVENTS: ReadonlySet<PresenceEventType> = new Set<PresenceEventType>([
      "session.execution.succeeded",
      "session.execution.failed",
      "session.execution.interrupted",
      "session.idle",
    ])
    const EVENT_TYPES: ReadonlyArray<PresenceEventType> = [
      "session.execution.started",
      ...IDLE_EVENTS,
    ]
    const events = ctx.event.subscribe({ types: EVENT_TYPES })[Symbol.asyncIterator]()
    let stopped = false
    const followEvents = async (): Promise<void> => {
      try {
        for (let next = await events.next(); !next.done && !stopped; next = await events.next()) {
          const event = next.value
          const sessionID = event.data?.sessionID
          if (typeof sessionID !== "string") continue
          board?.ran(sessionID)
          if (event.type === "session.execution.started") updatePresence(sessionID, "busy")
          else if (IDLE_EVENTS.has(event.type as PresenceEventType)) updatePresence(sessionID, "idle")
        }
      } catch (error) {
        // A broken event stream is logged; the hooks still drive presence.
        log(error)
      }
    }
    void followEvents()

    // Addressed agent events (#228): one poll per agent (events are addressed
    // to the agent and the ack is agent-wide), each event injected as one
    // fenced notice into the agent's newest active session, then acked. The
    // prompt hook re-arms the wake budget; the cursor only moves past what was
    // acked, so an event left unacked comes back on a later poll. Off only when the
    // test harness opts out (`_events: false`): production passes no option.
    const eventsEnabled = ctx.options?._events !== false
    // A session entry idle this long is pruned: its agent rebinds on use.
    const SESSION_STATE_TTL_MS = 7 * 24 * 60 * 60 * 1000
    let pollTimer: ReturnType<typeof setTimeout> | undefined
    let pollDelay = EVENT_POLL_INTERVAL_MS

    // The agent's sessions, best target first: newest activity, then most
    // recently bound (stable sort keeps insertion order for equal stamps).
    const sessionsOf = (agent: string): Array<[string, SessionState]> =>
      Object.entries(state.sessions)
        .map((entry, index) => ({ entry, index }))
        .filter(({ entry }) => entry[1].agent === agent)
        .sort((a, b) => b.entry[1].last_active - a.entry[1].last_active || b.index - a.index)
        .map(({ entry }) => entry)

    // A closed session's synthetic can reject: fall back to the agent's next
    // session instead of retrying the dead one until it is pruned.
    const injectNotice = async (agent: string, notice: Notice): Promise<void> => {
      let lastError: unknown
      for (const [sessionID] of sessionsOf(agent)) {
        try {
          await ctx.session.synthetic({
            sessionID,
            text: notice.text,
            description: notice.description,
            metadata: notice.metadata,
            resume: true,
          })
          return
        } catch (error) {
          lastError = error
        }
      }
      throw lastError ?? new Error("no session to inject into")
    }

    // pause/resume are the only controls that change plugin state: pause wins
    // over a busy aggregate, resume clears it and the sessions decide again.
    // pausedAgents is the gate's authority; heartbeat.setState is presence
    // only (it reports the row, it never decides a tool call).
    const applyControl = (agent: string, action: ControlAction): void => {
      if (action === "pause") {
        pausedAgents.add(agent)
        pausedNames().add(agent)
        heartbeat.setState(agent, "paused")
      } else if (action === "resume") {
        pausedAgents.delete(agent)
        pausedNames().delete(agent)
        heartbeat.setState(agent, "idle")
      }
    }

    const isRetentionError = (error: unknown): boolean =>
      error instanceof Error && error.message.includes("older than retention")

    // Returns whether the injection failed (the page is retried with backoff).
    const pollAgent = async (agent: string, eventsState: AgentEventsState): Promise<boolean> => {
      // What is queued for an old name goes to the sessions that left it.
      const moved = sessionsOf(agent).length === 0 ? eventsState.movedTo : undefined
      const owner = moved ?? agent
      const target = sessionsOf(owner)[0]
      if (!target) return false
      const entry = target[1]
      const discovered = discoverConnection({ projectDir: entry.project, env: process.env })
      if (!discovered.url) return false
      const client = clientFor(discovered.url, discovered)
      const poll = (cursor?: number): Promise<unknown> =>
        callRenamed(client, "poll_events", "agent_events", {
          agent,
          ...(cursor === undefined ? {} : { cursor }),
          limit: EVENT_PAGE_LIMIT,
        })
      let page: EventPage | undefined
      try {
        page = parseEventPage(await poll(eventsState.cursor ?? undefined))
      } catch (error) {
        if (!isRetentionError(error)) throw error
        // The cursor fell behind the retention watermark: skip ahead to the
        // newest seq the server still has (the documented latest_cursor
        // recovery) instead of erroring forever.
        const ahead = parseEventPage(await poll(Number.MAX_SAFE_INTEGER))
        eventsState.cursor = ahead?.latestCursor ?? null
        await persist()
        log(error)
        return false
      }
      if (!page) return false
      const result = await processEventPage({
        state: eventsState,
        page,
        inject: (notice) => injectNotice(owner, notice),
        onControl: (action) => applyControl(owner, action),
        onProgress: persist,
        log,
      })
      // Ack before the cursor moves: the cursor is a floor, so moving it first
      // would skip an event whose ack failed. The ack call polls too, hence the
      // cursor: without it a pruned history would fail the ack call itself.
      if (result.handled > (eventsState.cursor ?? 0)) {
        await callRenamed(client, "poll_events", "agent_events", {
          agent,
          ack: result.handled,
          cursor: result.handled,
        })
        eventsState.cursor = result.handled
        await persist()
      }
      if (moved && page.events.length === 0) {
        delete state.agents[agent]
        await persist()
      }
      return result.failed
    }

    const pruneState = async (): Promise<void> => {
      const cutoff = Date.now() - SESSION_STATE_TTL_MS
      let pruned = false
      for (const [sessionID, entry] of Object.entries(state.sessions)) {
        if (entry.last_active < cutoff) {
          delete state.sessions[sessionID]
          pruned = true
        }
      }
      const agents = new Set(Object.values(state.sessions).map((entry) => entry.agent))
      for (const [agent, { movedTo }] of Object.entries(state.agents)) {
        if (!agents.has(agent) && !(movedTo && agents.has(movedTo))) {
          delete state.agents[agent]
          pruned = true
        }
      }
      // A pause lives only while its agent has a session: a pruned agent that
      // rebinds later starts unpaused (fail open), never stale-gated.
      for (const agent of pausedAgents)
        if (!agents.has(agent)) {
          pausedAgents.delete(agent)
          pausedNames().delete(agent)
        }
      if (pruned) await persist()
    }

    const pollAll = async (): Promise<void> => {
      let failed = false
      for (const [agent, eventsState] of Object.entries(state.agents)) {
        try {
          if (await pollAgent(agent, eventsState)) failed = true
        } catch (error) {
          // One unreachable agent never starves the others.
          failed = true
          log(error)
        }
      }
      await pruneState()
      // A spent wake budget is not an error: keep the cadence so a prompt can
      // re-arm it promptly.
      pollDelay = failed ? Math.min(pollDelay * 2, EVENT_POLL_MAX_BACKOFF_MS) : EVENT_POLL_INTERVAL_MS
      schedule()
    }

    const schedule = (): void => {
      if (!eventsEnabled || stopped) return
      const timer = setTimeout(() => void pollAll(), pollDelay)
      ;(timer as { unref?: () => void }).unref?.()
      pollTimer = timer
    }

    schedule()

    // Hard gate (#230): a paused agent's tool calls are refused by throwing
    // from execute.before (the watchdog plugin's refusal shape). Fail open:
    // an unbound session, an agent that is not paused, and a fresh process
    // all pass - nothing but the live set can refuse, and resume clears it.
    if (typeof ctx.tool?.hook === "function") {
      registrations.push(
        await ctx.tool.hook("execute.before", (event) => {
          const entry = state.sessions[event.sessionID]
          if (!entry || !pausedAgents.has(entry.agent)) return
          if (allowedWhilePaused(event.tool)) return
          if (board && allowedOnBoard(event.tool, event.input)) return
          throw new Error(
            `ZuBug: ${event.tool} did not run: the agent is paused by the operator. ` +
              "Read-only and status tools stay available. Resume from the ZuBug web panel to continue.",
          )
        }),
      )
    } else {
      // A host without the hook loses the gate only: presence and the event
      // polling continue.
      log(new Error("pause gate off: the host has no execute.before tool hook"))
    }

    registrations.push(
      await ctx.tool.transform((editor) => {
        editor.add({
          name: TOOL_ID,
          description:
            "Show this session's ZuBug agent identity and connection configuration (server URL, token redacted).",
          input: { type: "object", properties: {}, additionalProperties: false },
          async execute(_input, context) {
            const entry = await bind(context.sessionID)
            const connection = discoverConnection({ projectDir: entry.project, env: process.env })
            const serverLine =
              connection.url !== undefined
                ? `${connection.url} (${connection.urlSource})`
                : "not configured"
            const token =
              connection.token !== undefined
                ? `configured (redacted, ${connection.tokenSource})`
                : "not configured"
            return {
              content: [
                `agent: ${entry.agent}`,
                `project: ${entry.project}`,
                `server: ${serverLine}`,
                `token: ${token}`,
              ].join("\n"),
              metadata: {
                agent: entry.agent,
                project: entry.project,
                server: connection.url ?? null,
                token: connection.token !== undefined ? "redacted" : null,
              },
            }
          },
        })
      }),
    )

    let campaigns: Campaigns | undefined
    try {
      campaigns = await startCampaigns(ctx, {
        projectDir: canonicalProject(ctx.location?.directory ?? process.cwd()),
        seams: ctx.options?._campaign as CampaignSeams | undefined,
        log,
      })
    } catch (error) {
      log(new Error(`campaigns are off: ${error instanceof Error ? error.message : String(error)}`))
    }

    try {
      board = await startBoard(ctx, {
        projectDir: canonicalProject(ctx.location?.directory ?? process.cwd()),
        bind,
        seams: ctx.options?._board as BoardSeams | undefined,
        mcpFetch: fetchImpl,
        log,
        ...(campaigns
          ? {
              campaignLabel: campaigns.taskLabel,
              campaignPrograms: campaigns.campaignPrograms,
              hasSlot: campaigns.hasSlot,
              mayWake: campaigns.mayWake,
              isWaiting: campaigns.isWaiting,
            }
          : {}),
      })
      if (board) registrations.push(board.registration)
    } catch (error) {
      // The board is an extra: presence, events and the pause gate stay.
      log(new Error(`board is off: ${error instanceof Error ? error.message : String(error)}`))
    }

    let memory: Memory | undefined
    try {
      memory = await startMemory(ctx, {
        projectDir: canonicalProject(ctx.location?.directory ?? process.cwd()),
        board,
        campaigns,
        log,
        seams: ctx.options?._memory as MemorySeams | undefined,
      })
      if (memory) registrations.push(memory.registration)
    } catch (error) {
      log(new Error(`memory is off: ${error instanceof Error ? error.message : String(error)}`))
    }

    campaigns?.start(
      async (sessionID, note) => board?.releaseClaims(sessionID, note),
      board
        ? {
            name: (sessionID) => board.name(sessionID),
            blockTask: (sessionID, task, detail) => board.blockTask(sessionID, task, detail),
            extendBlock: (task, by) => board.extendBlock(task, by),
            unblockTask: (task, by) => board.unblockTask(task, by),
            postTask: (task, by, text) => board.postTask(task, by, text),
            reserveClaim: (sessionID, input, callID) => board.reserveClaim(sessionID, input, callID),
            releasePending: (sessionID, task) => board.releasePending(sessionID, task),
            mayWake: (sessionID) => board.mayWake(sessionID),
            idleWakes: (sessionID) => board.idleWakes(sessionID),
            recordWake: (sessionID) => board.recordWake(sessionID),
            readyCount: (sessionID) => board.readyCount(sessionID),
          }
        : undefined,
    )

    return async () => {
      await campaigns?.stop()
      memory?.stop()
      board?.stop()
      stopped = true
      if (pollTimer !== undefined) clearTimeout(pollTimer)
      heartbeat.stop()
      // Not awaited: a pending next() only settles once the subscription ends.
      void events.return?.()?.catch(() => undefined)
      for (const registration of registrations.splice(0)) {
        try {
          await registration.dispose?.()
        } catch {
          // Cleanup never throws.
        }
      }
    }
  },
}

export default server
