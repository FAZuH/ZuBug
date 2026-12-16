import type { Plugin } from "@opencode/plugin"
import { discoverConnection } from "./config.js"
import { createHeartbeat, type PresenceActivity, type PresenceReport } from "./heartbeat.js"
import { canonicalProject, machineName, resolveAgentName } from "./identity.js"
import { asRecord } from "./json.js"
import { McpClient, type FetchLike } from "./mcp.js"
import { parseState, STATE_KEY, type PluginState, type SessionState } from "./state.js"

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
  execute(input: unknown, context: ToolContextLike): Promise<ToolResultLike>
}

export interface ToolEditorLike {
  add(tool: ToolInfoLike): void
}

export interface PromptEventLike {
  sessionID: string
}

export interface ContextEventLike {
  sessionID: string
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
export interface SessionLike {
  get(input: { sessionID: string }): Promise<unknown>
  hook(
    name: "prompt",
    callback: (event: PromptEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook(
    name: "context",
    callback: (event: ContextEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook(
    name: "experimental.idle",
    callback: (event: IdleEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
}

export interface PluginContextLike {
  options?: Record<string, unknown>
  location?: { directory?: string }
  storage?: StorageLike
  event: EventDomainLike
  session: SessionLike
  tool: {
    transform(callback: (editor: ToolEditorLike) => void): Promise<RegistrationLike>
  }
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

const server = {
  id: "zubug",
  async setup(ctx: PluginContextLike): Promise<() => Promise<void>> {
    let storageAvailable =
      typeof ctx.storage?.get === "function" && typeof ctx.storage?.set === "function"
    let state: PluginState = { sessions: {} }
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

    const binding = new Map<string, Promise<SessionState>>()
    const bind = (sessionID: string): Promise<SessionState> => {
      const existing = state.sessions[sessionID]
      if (existing) return Promise.resolve(existing)
      const pending = binding.get(sessionID)
      if (pending) return pending
      const promise = (async (): Promise<SessionState> => {
        const entry: SessionState = {
          agent: resolveAgentName(process.env, sessionID),
          project: canonicalProject(await sessionDirectory(sessionID)),
          cursor: null,
          wakes: 0,
        }
        state.sessions[sessionID] = entry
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
    const clientFor = (url: string, token: string | undefined): McpClient => {
      if (mcp && mcp.url === url && mcp.token === token) return mcp.client
      mcp = { url, token, client: new McpClient(url, token, fetchImpl) }
      return mcp.client
    }

    // One beat per agent, never per session. Lanes are omitted: no claim is
    // known here (lane auto-heartbeat is #231), and the server keeps stored
    // fields a report leaves out. An unconfigured or unreachable server never
    // reaches the agent: failures are logged and swallowed by the heartbeat.
    const reportPresence = async (report: PresenceReport): Promise<void> => {
      const entry = state.sessions[report.session]
      if (!entry) return
      const discovered = discoverConnection({ projectDir: entry.project, env: process.env })
      if (!discovered.url) return
      await clientFor(discovered.url, discovered.token).callTool("agent_status", {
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
    const updatePresence = (sessionID: string, activity: PresenceActivity): void => {
      const entry = state.sessions[sessionID]
      if (!entry) return
      heartbeat.activity(entry.agent, sessionID, activity)
    }

    const registrations: RegistrationLike[] = []

    registrations.push(
      await ctx.session.hook("prompt", async (event) => {
        // A user prompt resets the wake budget; the cursor survives it.
        const entry = state.sessions[event.sessionID]
        if (entry && entry.wakes !== 0) {
          entry.wakes = 0
          await persist()
        }
        await bind(event.sessionID)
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
          if (event.type === "session.execution.started") updatePresence(sessionID, "busy")
          else if (IDLE_EVENTS.has(event.type as PresenceEventType)) updatePresence(sessionID, "idle")
        }
      } catch (error) {
        // A broken event stream is logged; the hooks still drive presence.
        log(error)
      }
    }
    void followEvents()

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

    return async () => {
      stopped = true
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
