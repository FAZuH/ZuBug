import type { Plugin } from "@opencode/plugin"
import { discoverConnection } from "./config.js"
import { canonicalProject, resolveAgentName } from "./identity.js"
import { asRecord } from "./json.js"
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

export interface PluginContextLike {
  options?: Record<string, unknown>
  location?: { directory?: string }
  storage?: StorageLike
  session: {
    get(input: { sessionID: string }): Promise<unknown>
    hook(
      name: "prompt",
      callback: (event: PromptEventLike) => Promise<void> | void,
    ): Promise<RegistrationLike>
  }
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

    return async () => {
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
