// Campaign work on an enrolled machine: the check-in loop in the workspace
// location and the hooks that enforce it. Elsewhere nothing is registered.
import { discoverConnection } from "../config.js"
import { machineName } from "../identity.js"
import type { PluginContextLike, RegistrationLike } from "../server.js"
import { zbToolName } from "../zb-tool.js"
import { createClient } from "./client.js"
import { createController, type Controller } from "./controller.js"
import { CHECK_IN_MS } from "./limits.js"
import { enrolled, hasAgent, isWorkspace, readiness, zbVersion } from "./machine.js"
import { createModelActions } from "./model.js"
import { createRegistry } from "./registry.js"
import type { BoardActions } from "./request-flow.js"
import { createSessionStarter } from "./sessions.js"
import { campaignRuntime } from "./runtime.js"
import { emptyState, parseCampaignState, type CampaignState, type RootRole } from "./state.js"

const EVENT_TYPES = [
  "session.created",
  "session.deleted",
  "session.execution.started",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.step.failed",
  "session.usage.updated",
  "shell.created",
  "shell.exited",
  "shell.deleted",
  "permission.asked",
  "permission.replied",
  "form.created",
  "form.replied",
  "form.cancelled",
]

/** What a running campaign code offers to whoever creates campaign sessions. */
export interface CampaignApi {
  /** Makes `sessionID` a root of the current campaign. Its descendants follow by themselves. */
  register(sessionID: string, role: RootRole): void
  /** One check-in round now. */
  tick(): Promise<void>
  settled(): Promise<void>
}

/** Test seams, under the plugin option `_campaign`. */
export interface CampaignSeams {
  /** No timer: rounds run only through `tick`. */
  manual?: boolean
  intervalMs?: number
  now?: () => number
  zbVersion?: () => Promise<string>
  onStart?: (api: CampaignApi) => void
}

export interface CampaignOptions {
  projectDir: string
  seams?: CampaignSeams
  log: (error: unknown) => void
}

export type Campaigns = NonNullable<Awaited<ReturnType<typeof startCampaigns>>>

/** `undefined` unless this is the workspace of an enrolled machine with a server. */
export async function startCampaigns(ctx: PluginContextLike, options: CampaignOptions) {
  const directory = ctx.location?.directory
  if (!directory || !enrolled(options.projectDir, process.env) || !isWorkspace(directory)) return undefined
  const url = discoverConnection({ projectDir: options.projectDir, env: process.env }).url
  if (!url) return undefined
  let origin: string
  try {
    origin = new URL(url).origin
  } catch {
    // Without the address, which may hold a password.
    throw new Error("the server URL cannot be parsed")
  }
  const hook = ctx.tool.hook?.bind(ctx.tool)
  if (!hook) throw new Error("the host has no tool hooks, so budgets could not be enforced")

  const seams = options.seams ?? {}
  const now = seams.now ?? (() => Date.now())
  const key = `zubug.campaign.v1:${origin}`
  // Loaded before any hook exists, so a session that resumes after a restart meets its stop.
  let state: CampaignState = emptyState()
  try {
    state = parseCampaignState(await ctx.storage?.get(key))
  } catch (error) {
    options.log(new Error(`campaign state could not be read: ${error instanceof Error ? error.message : String(error)}`))
  }
  let written = Promise.resolve()
  let saved = ""
  let stopped = false
  const persist = (): Promise<void> =>
    stopped ? written : (written = written.then(async () => {
      const next = JSON.stringify(state)
      if (next === saved) return
      try {
        await ctx.storage?.set(key, JSON.parse(next) as unknown)
        saved = next
      } catch (error) {
        options.log(new Error(`campaign state could not be saved: ${error instanceof Error ? error.message : String(error)}`))
      }
    }))

  const runtime = campaignRuntime()
  // A new descendant is saved at once: a restart must still know whose it is.
  const registry = createRegistry(() => state, ctx.session, () => void persist())
  const model = createModelActions({
    state,
    session: ctx.session,
    ...(ctx.model ? { model: ctx.model } : {}),
    directory,
    now,
    persist,
    log: options.log,
    bootID: runtime.bootID,
  })
  const starter = createSessionStarter({
    state,
    registry,
    session: ctx.session,
    model,
    hasAgent: (agent) => hasAgent(ctx, directory, agent),
    persist,
    log: options.log,
  })
  let version: Promise<string> | undefined
  let release: (sessionID: string, note: string) => Promise<void> = async () => {}
  let boardActions: BoardActions | undefined
  const controller: Controller = createController({
    state,
    runtime,
    registry,
    client: createClient(options.projectDir, origin),
    session: ctx.session,
    ...(ctx.permission ? { permission: ctx.permission } : {}),
    ...(ctx.session.form ? { form: ctx.session.form } : {}),
    board: () => boardActions,
    machine: machineName(),
    now,
    persist,
    ready: () => readiness(ctx, directory),
    zbVersion: () =>
      (version ??= (seams.zbVersion ?? (() => zbVersion(directory)))().then((found) => {
        // An absent zb is looked for again.
        if (!found) version = undefined
        return found
      })),
    releaseClaims: (sessionID, note) => release(sessionID, note),
    sessions: starter,
    model,
    log: options.log,
  })

  const registrations: RegistrationLike[] = [
    await hook("execute.before", (event) => controller.beforeTool(event)),
    await hook("execute.after", (event) => controller.afterTool({ ...event, zbTool: zbToolName(event.tool) })),
    await ctx.session.hook("prompt", (event) => controller.beforePrompt(event.sessionID)),
    await ctx.session.hook("context", (event) => controller.beforeTurn(event.sessionID)),
  ]
  if (typeof ctx.tool?.transform === "function") {
    registrations.push(
      await ctx.tool.transform((editor) => {
        editor.add({
          name: "zubug_needs_you",
          description:
            "Ask the operator for something only they can do, such as creating an account. Parks the task and tells you to take other work; the answer and message are posted on the task's thread. Give any packet path as it exists on this machine, never a store-relative hunts/... path; if none is shared, paste the packet in the task thread. Never include passwords, tokens or other secrets: describe the need, or give a deadbolt:// reference only when the operator sent one.",
          input: {
            type: "object",
            properties: {
              detail: { type: "string", description: "What only the operator can do, without secrets" },
              task: { type: "string", description: "The board task number to park while you wait" },
            },
            required: ["detail"],
            additionalProperties: false,
          },
          options: { codemode: false },
          async execute(input: unknown, call: { sessionID: string }) {
            const result = await controller.needsYou(String(call.sessionID), input)
            return { content: result.content, metadata: { title: result.title } }
          },
        })
      }),
    )
  }
  await controller.scan().catch((error: unknown) => {
    options.log(new Error(`campaign request scan: ${error instanceof Error ? error.message : String(error)}`))
  })

  const events = ctx.event.subscribe({ types: EVENT_TYPES })[Symbol.asyncIterator]()
  void (async () => {
    try {
      for (let next = await events.next(); !next.done && !stopped; next = await events.next()) {
        try {
          await controller.onEvent(next.value.type, (next.value.data ?? {}) as Record<string, unknown>)
        } catch (error) {
          options.log(new Error(`campaign event: ${error instanceof Error ? error.message : String(error)}`))
        }
      }
    } catch (error) {
      options.log(error)
    }
  })()

  let timer: ReturnType<typeof setTimeout> | undefined
  // Rounds never overlap.
  let round: Promise<number> = Promise.resolve(0)
  const tick = (): Promise<number> => (round = round.catch(() => 0).then(() => controller.tick(seams.intervalMs)))
  const schedule = (delay: number): void => {
    if (stopped || seams.manual) return
    timer = setTimeout(() => {
      void tick()
        .catch((error: unknown) => {
          options.log(new Error(`campaign check-in: ${error instanceof Error ? error.message : String(error)}`))
          return seams.intervalMs ?? CHECK_IN_MS
        })
        .then(schedule)
    }, delay)
    timer.unref?.()
  }

  return {
    taskLabel: controller.taskLabel,
    campaignPrograms: controller.campaignPrograms,
    hasSlot: controller.hasSlot,
    mayWake: controller.mayWake,
    admitChild: controller.admitChild,
    isWaiting: controller.isWaiting,
    /** Starts the loop. `releaseClaims` gives up the board claims of a stopped session. */
    start(releaseClaims: typeof release, actions?: BoardActions): void {
      release = releaseClaims
      boardActions = actions
      seams.onStart?.({
        register(sessionID, role) {
          if (!state.campaign) throw new Error("no campaign to register a session for")
          registry.register(sessionID, role, state.campaign.id)
          void persist()
        },
        tick: async () => void (await tick()),
        settled: controller.settled,
      })
      // Not awaited: a prompt awaited during setup stops every turn of the location.
      schedule(0)
    },
    async stop(): Promise<void> {
      // Last write: a round still on its way must not overwrite what the next instance saves.
      controller.close()
      await persist()
      stopped = true
      if (timer !== undefined) clearTimeout(timer)
      // Not awaited: a pending next() only settles once the subscription ends.
      void events.return?.()?.catch(() => undefined)
      for (const registration of registrations.splice(0)) await registration.dispose?.()
    },
  }
}
