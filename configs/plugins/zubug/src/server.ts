import type { Plugin } from "@opencode/plugin"
import { startBoard, type Board, type BoardSeams } from "./board/board.js"
import { discoverConnection } from "./config.js"
import { canonicalProject, resolveAgentName } from "./identity.js"
import { asRecord } from "./json.js"
import type { FetchLike } from "./mcp.js"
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
  options?: { codemode?: boolean }
  execute(input: unknown, context: ToolContextLike): Promise<ToolResultLike>
}

export interface ToolEditorLike {
  add(tool: ToolInfoLike): void
}

// The execute.before payload (the host adds agent, messageID and id; the board
// reads the session, tool name, input and call id).
export interface ExecuteBeforeEventLike {
  sessionID: string
  tool: string
  input?: unknown
  id?: string
}

// The execute.after payload, as far as the board reads it.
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
  hook?(
    name: "execute.before",
    callback: (event: ExecuteBeforeEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
  hook?(
    name: "execute.after",
    callback: (event: ExecuteAfterEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
}

export interface PromptEventLike {
  sessionID: string
}

export interface EventLike {
  type: string
  data?: { sessionID?: unknown }
}

export interface EventDomainLike {
  subscribe(options?: { types?: readonly string[] }): AsyncIterable<EventLike>
}

export interface SyntheticInputLike {
  sessionID: string
  text: string
  description?: string
  metadata?: Record<string, unknown>
  resume?: boolean
  delivery?: "steer" | "queue"
}

export interface SessionLike {
  get(input: { sessionID: string }): Promise<unknown>
  synthetic(input: SyntheticInputLike): Promise<unknown>
  hook(
    name: "prompt",
    callback: (event: PromptEventLike) => Promise<void> | void,
  ): Promise<RegistrationLike>
}

export interface PluginContextLike {
  options?: Record<string, unknown>
  location?: { directory?: string }
  storage?: StorageLike
  event: EventDomainLike
  session: SessionLike
  tool: ToolDomainLike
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

    let board: Board | undefined
    // With the board on, a session has one name for its identity and tasks.
    const rename = async (sessionID: string, entry: SessionState): Promise<SessionState> => {
      let name: string
      try {
        name = await board!.name(sessionID)
      } catch (error) {
        // The old name keeps working; the next use tries again.
        log(error)
        return entry
      }
      if (entry.agent === name) return entry
      entry.agent = name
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
      if (existing)
        return board && board.known(sessionID) !== existing.agent
          ? rename(sessionID, existing)
          : Promise.resolve(existing)
      const pending = binding.get(sessionID)
      if (pending) return pending
      const promise = (async (): Promise<SessionState> => {
        const entry: SessionState = {
          agent: await nameFor(sessionID),
          project: canonicalProject(await sessionDirectory(sessionID)),
          last_active: Date.now(),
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
            console.error(`[zubug] ${message}`)
          }

    const registrations: RegistrationLike[] = []

    registrations.push(
      await ctx.session.hook("prompt", async (event) => {
        const entry = await bind(event.sessionID)
        entry.last_active = Date.now()
        board?.prompted(event.sessionID)
        await persist()
      }),
    )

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

    try {
      board = await startBoard(ctx, {
        projectDir: canonicalProject(ctx.location?.directory ?? process.cwd()),
        bind,
        seams: ctx.options?._board as BoardSeams | undefined,
        mcpFetch: fetchImpl,
        log,
      })
      if (board) registrations.push(board.registration)
    } catch (error) {
      // The board is an extra: identity and whoami stay.
      log(new Error(`board is off: ${error instanceof Error ? error.message : String(error)}`))
    }

    return async () => {
      board?.stop()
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
