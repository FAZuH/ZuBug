import { execFileSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import plugin from "../index.ts"
import type { FetchLike } from "../src/mcp.ts"
import type {
  ExecuteBeforeEventLike,
  PluginContextLike,
  ToolContextLike,
  ToolInfoLike,
  ToolResultLike,
} from "../src/server.ts"

const cleanups: Array<() => void | Promise<void>> = []

export function registerCleanup(cleanup: () => void | Promise<void>): void {
  cleanups.push(cleanup)
}

export async function cleanupAll(): Promise<void> {
  // Sequential, newest first: cleanups nest (each env isolation saves the
  // previous one's values), so unwinding out of order can leave a variable set.
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
}

// Tests never write to the system temp dir: fixtures live under the repository
// .scratch (gitignored) and are removed after each test.
function scratchRoot(): string {
  let dir = join(import.meta.dir, "..")
  for (;;) {
    if (existsSync(join(dir, ".git"))) return join(dir, ".scratch", "zubug-plugin-tests")
    const parent = dirname(dir)
    if (parent === dir) return join(import.meta.dir, "..", ".scratch")
    dir = parent
  }
}

export function scratchDir(prefix: string): string {
  const root = scratchRoot()
  mkdirSync(root, { recursive: true })
  const dir = mkdtempSync(join(root, `${prefix}-`))
  registerCleanup(() => rmSync(dir, { recursive: true, force: true }))
  return dir
}

export function run(command: string, args: string[]): void {
  execFileSync(command, args, { stdio: ["ignore", "pipe", "ignore"] })
}

export function scratchRepo(): string {
  const dir = scratchDir("repo")
  run("git", ["-C", dir, "init", "-q"])
  return dir
}

export function commitFile(repo: string): void {
  writeFileSync(join(repo, "README.md"), "fixture\n")
  run("git", ["-C", repo, "add", "README.md"])
  run("git", [
    "-C",
    repo,
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.test",
    "commit",
    "-qm",
    "init",
  ])
}

export interface MemoryStorage {
  data: Map<string, unknown>
  get: (key: string) => Promise<unknown>
  set: (key: string, value: unknown) => Promise<void>
  remove: (key: string) => Promise<void>
  scan: () => Promise<{ entries: never[] }>
}

export function memoryStorage(
  initial: Map<string, unknown> = new Map(),
  options: { failGet?: boolean; failSet?: boolean } = {},
): MemoryStorage {
  const data = initial
  return {
    data,
    get: async (key) => {
      if (options.failGet) throw new Error("storage unavailable")
      const value = data.get(key)
      return value === undefined ? undefined : JSON.parse(JSON.stringify(value))
    },
    set: async (key, value) => {
      if (options.failSet) throw new Error("storage unavailable")
      data.set(key, JSON.parse(JSON.stringify(value)))
    },
    remove: async (key) => void data.delete(key),
    scan: async () => ({ entries: [] }),
  }
}

export function isolateEnv(vars: Record<string, string | undefined>): void {
  const saved = new Map<string, string | undefined>()
  for (const key of Object.keys(vars)) {
    saved.set(key, process.env[key])
    if (vars[key] === undefined) delete process.env[key]
    else process.env[key] = vars[key]
  }
  registerCleanup(() => {
    for (const [key, value] of saved) {
      if (value === undefined) delete process.env[key]
      else process.env[key] = value
    }
  })
}

export interface HarnessOptions {
  // The directory the session reports. The plugin location defaults to it but
  // can differ, so a test can prove which one the plugin reads.
  sessionDirectory?: string
  locationDirectory?: string
  storage?: MemoryStorage
  // Session ids that session.get reports as missing ("Session not found").
  sessionNotFound?: ReadonlySet<string>
  // Prefix for ids session.create answers, so a restarted harness cannot reuse
  // an id the previous instance handed out.
  createdSessionPrefix?: string
  sessionGetFails?: boolean
  env?: Record<string, string | undefined>
  // Plugin options, for the private test seams (_mcpFetch, _log).
  options?: Record<string, unknown>
  // Run the poll_events poller. Off by default so the other suites' MCP call
  // counts only see the code they exercise; the events suite opts in.
  events?: boolean
  // A host without the execute.before tool hook: setup must still succeed and
  // presence/event polling must keep working with the gate off.
  toolHookMissing?: boolean
  // Which tool.transform call rejects, counted from 1.
  failingTransform?: number
  // What session.get answers beside the location: agent, parentID and tokens by id.
  sessions?: Map<
    string,
    {
      agent?: string
      parentID?: string
      tokens?: Record<string, unknown>
      metadata?: Record<string, unknown>
      model?: { id: string; providerID: string; variant?: string }
    }
  >
  // Extra context members, such as the model and plugin domains.
  context?: Record<string, unknown>
  // Pending permissions and question forms OpenCode already holds.
  permissions?: Record<string, Array<Record<string, unknown>>>
  forms?: Record<string, Array<Record<string, unknown>>>
  // Runs inside session.interrupt, as what an interrupt sets off does.
  onInterrupt?: (sessionID: string) => Promise<void>
  // Runs inside session.prompt, to see what has happened before a prompt is sent.
  onPrompt?: (sessionID: string) => Promise<void> | void
  // Runs inside session.get, to see or delay a lookup.
  onSessionGet?: (sessionID: string) => Promise<void> | void
  // Runs inside permission.reply, to see or delay a reply.
  onPermissionReply?: (input: Record<string, unknown>) => Promise<void> | void
}

export async function setupPlugin(options: HarnessOptions = {}) {
  isolateEnv({
    ZB_AGENT_ID: undefined,
    ZUBUG_SERVER_URL: undefined,
    ZUBUG_TOKEN: undefined,
    ZUBUG_TOKEN_FILE: undefined,
    ZUBUG_PROJECT_CONFIG_DIR: undefined,
    ...options.env,
  })
  const storage = options.storage ?? memoryStorage()
  const events = fakeEvents()
  const sessions =
    options.sessions ??
    new Map<
      string,
      {
        agent?: string
        parentID?: string
        tokens?: Record<string, unknown>
        metadata?: Record<string, unknown>
        model?: { id: string; providerID: string; variant?: string }
      }
    >()
  // Several registrations of one hook all run, in order, as in the host.
  const handlers = new Map<string, Array<(event: { sessionID: string } & Record<string, unknown>) => Promise<void> | void>>()
  const toolHooks = new Map<string, Array<(event: ExecuteBeforeEventLike) => Promise<void> | void>>()
  const interrupts: string[] = []
  const tools = new Map<string, ToolInfoLike>()
  const disposed: string[] = []
  let transforms = 0
  // Every call that would wake or prompt the session; the heartbeat must add none.
  const sessionCalls: string[] = []
  // Each accepted synthetic injection, in order, plus a way to make the next
  // injections reject (a session that refuses to wake).
  const syntheticCalls: Array<Record<string, unknown>> = []
  let syntheticFailures = 0
  // Sessions created and user prompts sent by the plugin, with failure switches.
  const createdSessions: Array<{ id: string; input: Record<string, unknown> }> = []
  const userPrompts: Array<Record<string, unknown>> = []
  let createFailures = 0
  let promptFailures = 0
  let switchFailures = 0
  let switchModelFailures = 0
  let createdCount = 0
  const switchCalls: Array<Record<string, unknown>> = []
  const switchModelCalls: Array<Record<string, unknown>> = []
  // Pending permissions and question forms by session, and the plugin's answers.
  const permissions = new Map<string, Array<Record<string, unknown>>>(
    Object.entries(options.permissions ?? {}).map(([id, items]) => [id, items.map((one) => ({ ...one }))]),
  )
  const forms = new Map<string, Array<Record<string, unknown>>>(
    Object.entries(options.forms ?? {}).map(([id, items]) => [id, items.map((one) => ({ ...one }))]),
  )
  const permissionLists: string[] = []
  const formLists: string[] = []
  const permissionReplies: Array<Record<string, unknown>> = []
  const formReplies: Array<Record<string, unknown>> = []
  const formCancels: Array<Record<string, unknown>> = []
  let permissionReplyFailures = 0
  let permissionReplyNotFoundFailures = 0
  let formReplyFailures = 0
  let formCancelFailures = 0
  let permissionListFailures = 0
  let formListFailures = 0
  const ctx = {
    ...options.context,
    options: { _events: options.events ?? false, ...options.options },
    location: { directory: options.locationDirectory ?? options.sessionDirectory ?? "/work/repo" },
    storage,
    event: { subscribe: events.subscribe },
    session: {
      get: async (input?: { sessionID: string }) => {
        if (options.sessionGetFails) throw new Error("session unavailable")
        if (options.sessionNotFound?.has(input?.sessionID ?? "")) throw new Error("Session not found")
        await options.onSessionGet?.(input?.sessionID ?? "")
        const facts = sessions.get(input?.sessionID ?? "")
        return { data: { ...facts, location: { directory: options.sessionDirectory ?? "/work/repo" } } }
      },
      hook: async (name: string, callback: (event: { sessionID: string } & Record<string, unknown>) => Promise<void> | void) => {
        handlers.set(name, [...(handlers.get(name) ?? []), callback])
        return { dispose: async () => void disposed.push(name) }
      },
      synthetic: async (input: Record<string, unknown>) => {
        sessionCalls.push("synthetic")
        if (syntheticFailures > 0) {
          syntheticFailures -= 1
          throw new Error("synthetic rejected")
        }
        syntheticCalls.push(input)
      },
      create: async (input?: Record<string, unknown>) => {
        sessionCalls.push("create")
        if (createFailures > 0) {
          createFailures -= 1
          throw new Error("create rejected")
        }
        const args = input ?? {}
        const id = `${options.createdSessionPrefix ?? ""}ses_created_${++createdCount}`
        const agent = typeof args.agent === "string" ? args.agent : "build"
        const parent = typeof args.parentID === "string" ? sessions.get(args.parentID) : undefined
        const metadata =
          args.metadata !== undefined
            ? (args.metadata as Record<string, unknown>)
            : parent?.metadata
        const facts = {
          agent,
          ...(typeof args.parentID === "string" ? { parentID: args.parentID } : {}),
          ...(metadata !== undefined ? { metadata } : {}),
          ...(args.model && typeof args.model === "object"
            ? { model: args.model as { id: string; providerID: string; variant?: string } }
            : {}),
        }
        sessions.set(id, facts)
        createdSessions.push({ id, input: args })
        return { id }
      },
      prompt: async (input?: Record<string, unknown>) => {
        sessionCalls.push("prompt")
        if (promptFailures > 0) {
          promptFailures -= 1
          throw new Error("prompt rejected")
        }
        userPrompts.push(input ?? {})
        await options.onPrompt?.(String(input?.sessionID ?? ""))
        return { id: "msg_created" }
      },
      switchAgent: async (input?: Record<string, unknown>) => {
        sessionCalls.push("switchAgent")
        if (switchFailures > 0) {
          switchFailures -= 1
          throw new Error("switch rejected")
        }
        switchCalls.push(input ?? {})
        const sessionID = String(input?.sessionID ?? "")
        const agent = String(input?.agent ?? "")
        const facts = sessions.get(sessionID)
        if (facts) facts.agent = agent
        else sessions.set(sessionID, { agent })
      },
      switchModel: async (input?: Record<string, unknown>) => {
        sessionCalls.push("switchModel")
        if (switchModelFailures > 0) {
          switchModelFailures -= 1
          throw new Error("model switch rejected")
        }
        switchModelCalls.push(input ?? {})
        const sessionID = String(input?.sessionID ?? "")
        const model = input?.model as { id: string; providerID: string; variant?: string } | undefined
        if (!model) return
        const facts = sessions.get(sessionID)
        if (facts) facts.model = model
        else sessions.set(sessionID, { model })
      },
      interrupt: async (input?: { sessionID: string }) => {
        sessionCalls.push("interrupt")
        interrupts.push(input?.sessionID ?? "")
        await options.onInterrupt?.(input?.sessionID ?? "")
      },
      list: async (input?: { parentID?: string; directory?: string }) => {
        const directory = options.sessionDirectory ?? "/work/repo"
        if (input?.directory !== undefined && input.directory !== directory) return { data: [] }
        const all = [...sessions].map(([id, facts]) => ({ id, ...facts, location: { directory } }))
        const data =
          input?.parentID !== undefined ? all.filter((one) => one.parentID === input.parentID) : all
        return { data }
      },
      form: {
        list: async (input?: { sessionID: string }) => {
          formLists.push(input?.sessionID ?? "")
          if (formListFailures > 0) {
            formListFailures -= 1
            throw new Error("form list failed")
          }
          return forms.get(input?.sessionID ?? "") ?? []
        },
        reply: async (input: Record<string, unknown>) => {
          sessionCalls.push("form.reply")
          if (formReplyFailures > 0) {
            formReplyFailures -= 1
            throw new Error("form reply rejected")
          }
          formReplies.push(input)
          const sessionID = String(input.sessionID ?? "")
          const formID = String(input.formID ?? "")
          forms.set(sessionID, (forms.get(sessionID) ?? []).filter((one) => one.id !== formID))
        },
        cancel: async (input: Record<string, unknown>) => {
          sessionCalls.push("form.cancel")
          if (formCancelFailures > 0) {
            formCancelFailures -= 1
            throw new Error("form cancel rejected")
          }
          formCancels.push(input)
          const sessionID = String(input.sessionID ?? "")
          const formID = String(input.formID ?? "")
          forms.set(sessionID, (forms.get(sessionID) ?? []).filter((one) => one.id !== formID))
        },
      },
    },
    permission: {
      list: async (input?: { sessionID: string }) => {
        permissionLists.push(input?.sessionID ?? "")
        if (permissionListFailures > 0) {
          permissionListFailures -= 1
          throw new Error("permission list failed")
        }
        return permissions.get(input?.sessionID ?? "") ?? []
      },
      reply: async (input: Record<string, unknown>) => {
        sessionCalls.push("permission.reply")
        if (permissionReplyNotFoundFailures > 0) {
          permissionReplyNotFoundFailures -= 1
          const requestID = String(input.requestID ?? "")
          throw Object.assign(new Error("PermissionNotFoundError: permission not found"), {
            name: "PermissionNotFoundError",
            _tag: "PermissionNotFoundError",
            code: 404,
            status: 404,
            data: { _tag: "PermissionNotFoundError", requestID, message: "Permission not found" },
          })
        }
        if (permissionReplyFailures > 0) {
          permissionReplyFailures -= 1
          throw new Error("permission reply rejected")
        }
        await options.onPermissionReply?.(input)
        permissionReplies.push(input)
        const sessionID = String(input.sessionID ?? "")
        const requestID = String(input.requestID ?? "")
        permissions.set(sessionID, (permissions.get(sessionID) ?? []).filter((one) => one.id !== requestID))
      },
    },
    tool: {
      transform: async (transform: (editor: { add: (tool: ToolInfoLike) => void }) => void) => {
        if (++transforms === options.failingTransform) throw new Error("transform rejected")
        transform({ add: (tool) => void tools.set(tool.name, tool) })
        return { dispose: async () => void disposed.push("tool") }
      },
      hook: options.toolHookMissing
        ? undefined
        : async (
            name: string,
            callback: (event: ExecuteBeforeEventLike) => Promise<void> | void,
          ) => {
            toolHooks.set(name, [...(toolHooks.get(name) ?? []), callback])
            return { dispose: async () => void disposed.push(`tool.${name}`) }
          },
    },
  }
  const cleanup = await plugin.setup(ctx as unknown as PluginContextLike)
  let stopped = false
  const stop = async (): Promise<void> => {
    if (stopped) return
    stopped = true
    await cleanup()
  }
  registerCleanup(stop)
  const trigger = async (
    name: string,
    sessionID: string,
    extra: Record<string, unknown> = {},
  ): Promise<void> => {
    const registered = handlers.get(name)
    if (!registered) throw new Error(`no ${name} hook registered`)
    for (const handler of registered) await handler({ sessionID, ...extra })
  }
  const toolHook = async (name: string, event: ExecuteBeforeEventLike): Promise<void> => {
    const registered = toolHooks.get(name)
    if (!registered) throw new Error(`no ${name} hook registered`)
    for (const hook of registered) await hook(event)
  }
  return {
    storage,
    disposed,
    sessionCalls,
    syntheticCalls,
    sessions,
    failSynthetic: (times = 1) => {
      syntheticFailures = times
    },
    createdSessions,
    userPrompts,
    switchCalls,
    switchModelCalls,
    failSwitchAgent: (times = 1) => {
      switchFailures = times
    },
    failSwitchModel: (times = 1) => {
      switchModelFailures = times
    },
    failCreate: (times = 1) => {
      createFailures = times
    },
    failPrompt: (times = 1) => {
      promptFailures = times
    },
    permissions,
    forms,
    permissionLists,
    formLists,
    permissionReplies,
    formReplies,
    formCancels,
    failPermissionReply: (times = 1) => {
      permissionReplyFailures = times
    },
    failPermissionReplyNotFound: (times = 1) => {
      permissionReplyNotFoundFailures = times
    },
    failFormReply: (times = 1) => {
      formReplyFailures = times
    },
    failFormCancel: (times = 1) => {
      formCancelFailures = times
    },
    failPermissionList: (times = 1) => {
      permissionListFailures = times
    },
    failFormList: (times = 1) => {
      formListFailures = times
    },
    stop,
    prompt: (sessionID: string) => trigger("prompt", sessionID),
    context: (sessionID: string, extra?: Record<string, unknown>) => trigger("context", sessionID, extra),
    compaction: (sessionID: string, extra?: Record<string, unknown>) =>
      trigger("compaction", sessionID, extra),
    generate: (sessionID: string, extra?: Record<string, unknown>) => trigger("generate", sessionID, extra),
    idle: (sessionID: string) => trigger("experimental.idle", sessionID),
    emit: (type: string, sessionID: string) => events.emit(type, sessionID),
    emitData: (type: string, data: Record<string, unknown>) => events.emitData(type, data),
    interrupts,
    eventReturns: () => events.returns(),
    // Invoke the execute.before tool hook the plugin registered, as the host
    // would before running a tool: a thrown error is the refused call.
    executeBefore: (event: ExecuteBeforeEventLike): Promise<void> => toolHook("execute.before", event),
    // The execute.after hook, as the host would call it once a tool ran.
    executeAfter: (event: Record<string, unknown>): Promise<void> =>
      toolHook("execute.after", event as unknown as ExecuteBeforeEventLike),
    callTool: async (name: string, sessionID: string, input: unknown = {}): Promise<ToolResultLike> =>
      tools.get(name)!.execute(
        input,
        {
          sessionID,
          agent: "build",
          messageID: "msg_test",
          id: "call_test",
          progress: async () => {},
        } as ToolContextLike,
      ),
    tools,
  }
}

// The real setImmediate, captured before fake timers replace the globals, so a
// test can flush pending microtasks without advancing the faked clock.
const realSetImmediate = globalThis.setImmediate

export function flush(): Promise<void> {
  return new Promise((resolve) => realSetImmediate(resolve))
}

export interface RecordedEvent {
  type: string
  data: { sessionID: string } & Record<string, unknown>
}

export interface FakeEvents {
  subscribe: () => AsyncIterable<RecordedEvent>
  emit: (type: string, sessionID: string) => void
  emitData: (type: string, data: Record<string, unknown>) => void
  returns: () => number
}

// A pushable event stream: a follow loop awaits next(), and a test emits session
// events into every subscription. Closing one (cleanup calls return()) ends its loop.
export function fakeEvents(): FakeEvents {
  const subscriptions: Array<(event: RecordedEvent) => void> = []
  let returned = 0
  const subscribe = (): AsyncIterable<RecordedEvent> => {
    const queue: RecordedEvent[] = []
    let resolve: ((result: IteratorResult<RecordedEvent>) => void) | undefined
    let closed = false
    subscriptions.push((event) => {
      if (closed) return
      if (resolve) {
        const next = resolve
        resolve = undefined
        next({ value: event, done: false })
      } else queue.push(event)
    })
    const iterator: AsyncIterator<RecordedEvent> = {
      next: () => {
        if (queue.length > 0) return Promise.resolve({ value: queue.shift()!, done: false })
        if (closed) return Promise.resolve({ value: undefined, done: true })
        return new Promise((next) => {
          resolve = next
        })
      },
      return: async () => {
        returned += 1
        closed = true
        resolve?.({ value: undefined, done: true })
        resolve = undefined
        return { value: undefined, done: true }
      },
    }
    return { [Symbol.asyncIterator]: () => iterator }
  }
  return {
    subscribe,
    returns: () => returned,
    emit: (type, sessionID) => {
      for (const push of subscriptions) push({ type, data: { sessionID } })
    },
    emitData: (type, data) => {
      for (const push of subscriptions) push({ type, data: data as RecordedEvent["data"] })
    },
  }
}

export interface RecordedMcpCall {
  method: string
  params?: Record<string, unknown>
  headers: Record<string, string>
}

// The server answered but the tool failed (MCP result.isError), unlike a
// transport rejection: the fake turns this into an isError response.
export class ToolError extends Error {}

export interface FakeMcp {
  calls: RecordedMcpCall[]
  fetch: FetchLike
  down: (value: boolean) => void
  // Answer one tool by name; the handler returns the tool's JSON value and may
  // throw to fail that call (a tool error, not a dead transport).
  onTool: (name: string, handler: (args: Record<string, unknown>) => unknown) => void
  // Refuse these tool names the way a server that does not list them does.
  lacks: (...names: string[]) => void
  urls: () => string[]
  toolCalls: (name?: string) => RecordedMcpCall[]
  toolArgs: (name?: string) => Array<Record<string, unknown>>
}

// A stand-in for the ZuBug MCP endpoint: answers the initialize handshake with
// a session id and records every JSON-RPC call, so tests can count beats and
// inspect the report_presence arguments. `down` makes the transport reject.
export function fakeMcp(): FakeMcp {
  const calls: RecordedMcpCall[] = []
  const toolHandlers = new Map<string, (args: Record<string, unknown>) => unknown>()
  let down = false
  let session = 0
  const missing = new Set<string>()
  const urls: string[] = []
  const fetchImpl: FetchLike = async (url, init) => {
    urls.push(url)
    const body = JSON.parse(init.body) as {
      id?: number
      method: string
      params?: Record<string, unknown>
    }
    calls.push({ method: body.method, params: body.params, headers: init.headers })
    if (down) throw new Error("connection refused")
    if (body.method === "initialize") {
      session += 1
      return new Response(
        JSON.stringify({
          jsonrpc: "2.0",
          id: body.id,
          result: {
            protocolVersion: "2025-11-25",
            capabilities: {},
            serverInfo: { name: "zb", version: "test" },
          },
        }),
        { status: 200, headers: { "Content-Type": "application/json", "mcp-session-id": `mcp-session-${session}` } },
      )
    }
    if (body.method === "notifications/initialized") return new Response("", { status: 202 })
    if (body.method === "tools/call") {
      const name = body.params?.name
      const args = (body.params?.arguments ?? {}) as Record<string, unknown>
      if (typeof name === "string" && missing.has(name)) {
        return new Response(
          JSON.stringify({ jsonrpc: "2.0", id: body.id, error: { code: -32602, message: `Unknown tool: ${name}` } }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        )
      }
      const handler = typeof name === "string" ? toolHandlers.get(name) : undefined
      let value: unknown
      try {
        value = handler ? handler(args) : { agent: args.agent ?? null }
      } catch (error) {
        if (!(error instanceof ToolError)) throw error
        return new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: body.id,
            result: { content: [{ type: "text", text: error.message }], isError: true },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        )
      }
      return new Response(
        JSON.stringify({
          jsonrpc: "2.0",
          id: body.id,
          result: { content: [{ type: "text", text: JSON.stringify(value) }] },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      )
    }
    return new Response(
      JSON.stringify({ jsonrpc: "2.0", id: body.id, error: { code: -32601, message: "Method not found" } }),
      { status: 200, headers: { "Content-Type": "application/json" } },
    )
  }
  const toolCalls = (name?: string): RecordedMcpCall[] =>
    calls.filter((call) => call.method === "tools/call" && (name === undefined || call.params?.name === name))
  return {
    calls,
    fetch: fetchImpl,
    down: (value) => {
      down = value
    },
    onTool: (name, handler) => {
      toolHandlers.set(name, handler)
    },
    lacks: (...names) => {
      for (const name of names) missing.add(name)
    },
    urls: () => urls,
    toolCalls,
    toolArgs: (name?: string) =>
      toolCalls(name).map((call) => (call.params?.arguments ?? {}) as Record<string, unknown>),
  }
}

export interface FakeAgentEvent {
  seq: number
  kind: string
  payload: unknown
  acked: boolean
}

export interface FakeAgentEvents {
  append: (kind: string, payload: unknown) => number
  pending: () => FakeAgentEvent[]
  polls: () => Array<Record<string, unknown>>
  acks: () => number[]
  ackCalls: () => Array<Record<string, unknown>>
  handler: (args: Record<string, unknown>) => unknown
}

// The server's poll_events semantics, in memory: the cursor is a floor over
// unacked events, and an ack through a seq is authoritative. Tests append
// events and read back what the plugin polled and acked.
export function fakeAgentEvents(agent = "hunter/one"): FakeAgentEvents {
  const events: FakeAgentEvent[] = []
  const polls: Array<Record<string, unknown>> = []
  const acked: number[] = []
  const ackCalls: Array<Record<string, unknown>> = []
  let latest = 0
  return {
    append(kind, payload) {
      latest += 1
      events.push({ seq: latest, kind, payload, acked: false })
      return latest
    },
    pending: () => events.filter((event) => !event.acked),
    polls: () => polls,
    acks: () => acked,
    ackCalls: () => ackCalls,
    handler(args) {
      if (typeof args.ack === "number") {
        ackCalls.push(args)
        acked.push(args.ack)
        for (const event of events) if (event.seq <= args.ack) event.acked = true
        return { agent, acked: args.ack }
      }
      polls.push(args)
      const cursor = typeof args.cursor === "number" ? args.cursor : 0
      const limit = typeof args.limit === "number" ? args.limit : 100
      const page = events.filter((event) => event.seq > cursor && !event.acked).slice(0, limit)
      return {
        agent,
        cursor,
        acked_through: events.reduce((max, event) => (event.acked ? Math.max(max, event.seq) : max), 0),
        events: page.map((event) => ({
          seq: event.seq,
          kind: event.kind,
          payload: event.payload,
          created_at: "2026-12-17T00:00:00Z",
          acked_at: null,
        })),
        next_cursor: page.at(-1)?.seq ?? cursor,
        latest_cursor: latest,
      }
    },
  }
}
