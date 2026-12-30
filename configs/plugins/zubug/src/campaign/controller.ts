// The check-in loop of one machine, and what it enforces on campaign sessions:
// subagent slots, stops, and the refusals that go with them.
import { asRecord } from "../json.js"
import type { FormDomainLike, PermissionDomainLike } from "../server.js"
import type { CampaignClient } from "./client.js"
import { countedTokens, effectiveStop, nextDelay } from "./limits.js"
import type { ModelActions } from "./model.js"
import { raiseTokens, type Answer, type Campaign, type CheckIn, type Ready, type SessionReport, type Stop, type Warning } from "./protocol.js"
import { countsAsChild, type Registry } from "./registry.js"
import { createRequestFlow, type BoardActions } from "./request-flow.js"
import { fitsId, MAX_LIST_ITEMS, slotSendProblem } from "./requests.js"
import { hasShells, killShells, shellStart, type CampaignRuntime, type Run } from "./runtime.js"
import type { CampaignSession, CampaignState } from "./state.js"

const WARN_REPEAT_MS = 60_000
/** A slot of a session that sits idle with nothing running is freed after this. */
const IDLE_SLOT_MS = 60_000
/** Every session is sent again at least this often, in case the server lost them. */
const FULL_RESEND_MS = 5 * 60_000
/** How often the foreman is nudged to fill the machine's subagent cap. */
const REFILL_MS = 60_000
/** Failed nudges before the plugin gives up and reports a warning. */
const REFILL_MAX_FAILURES = 3
/** Campaign wakes in a row without work before a session is no longer woken. */
const MAX_IDLE_WAKES = 3

/** Tools other than `subagent` that start work in another session, where no budget applies. */
const SESSION_TOOLS = new Set([
  "opencode_session_create",
  "opencode_session_prompt",
  "automation_create",
  "automation_update",
  "automation_resume",
])

export interface SessionActions {
  get?(input: { sessionID: string }): Promise<unknown>
  switchAgent?(input: { sessionID: string; agent: string }): Promise<unknown>
  switchModel?(input: { sessionID: string; model: { id: string; providerID: string; variant?: string } }): Promise<unknown>
  interrupt?(input: { sessionID: string }): Promise<unknown>
  synthetic(input: {
    sessionID: string
    text: string
    description?: string
    metadata?: Record<string, unknown>
    resume?: boolean
  }): Promise<unknown>
}

export interface ChildAdmission {
  /** Ties the created child to the slot, so its end releases it. */
  attach(child: string): Promise<void>
  /** Releases the slot when the child could not be created or prompted. */
  abandon(): Promise<void>
}

export interface ControllerDeps {
  state: CampaignState
  runtime: CampaignRuntime
  registry: Registry
  client: CampaignClient
  session: SessionActions
  permission?: PermissionDomainLike
  form?: FormDomainLike
  board: () => BoardActions | undefined
  machine: string
  now: () => number
  persist: () => Promise<void>
  ready: () => Promise<Ready>
  zbVersion: () => Promise<string>
  releaseClaims: (sessionID: string, note: string) => Promise<void>
  sessions: { ensure(campaign: Campaign, withdraw: () => Promise<void>): Promise<void> }
  model: ModelActions
  log: (error: unknown) => void
}

export interface ToolCall {
  sessionID: string
  tool: string
  id?: string
  input?: unknown
}

const describe = (stop: Stop): string => {
  const cause =
    stop.cause === "budget"
      ? `the ${stop.budget ?? "campaign"} budget is reached`
      : stop.cause === "model"
        ? "the machine's model is unavailable"
        : stop.cause === "quota"
          ? "the provider quota is exhausted"
          : "the operator stopped the campaign"
  return `${cause} (${stop.scope === "machine" ? "this machine" : "the whole fleet"})`
}

const words = (error: unknown): string => (error instanceof Error ? error.message : String(error))

const slotRefusal = (reason: string): string =>
  reason === "no_cap"
    ? "ZuBug campaign: no subagent slot (no_cap). This machine has no subagent cap set, so nothing new starts."
    : reason === "stopped"
      ? "ZuBug campaign: no subagent slot (stopped). This machine is stopped; nothing new starts until the operator resumes it."
      : reason === "not_coordinator"
        ? "ZuBug campaign: no subagent slot (not_coordinator). This machine is no longer the campaign coordinator, so nothing new starts."
        : `ZuBug campaign: no subagent slot (${reason}). Nothing new starts until the server grants one.`

/** A finding ref as the server counts it: `platform/handle/slug`. */
const THREE_PARTS = /^[^/\s]+\/[^/\s]+\/[^/\s]+$/
function findingRef(given: string, result: unknown): string {
  if (THREE_PARTS.test(given)) return given
  // `create_finding` answers with the finding's directory under `findings/`.
  const text = typeof result === "string" ? result : JSON.stringify(result ?? "")
  const found = /findings\/([^/\s"'\\]+)\/([^/\s"'\\]+)\/([^/\s"'\\]+)/.exec(text)
  return found ? `${found[1]}/${found[2]}/${found[3]}` : given
}

export function createController(deps: ControllerDeps) {
  const { state, runtime, registry, client, session, now, persist } = deps
  const loadedAt = now()
  /** Fingerprint of the last report the server accepted for each session. */
  const delivered = new Map<string, string>()
  /** Whether a full resend is still on its way. */
  let resending = true
  let resentAt = loadedAt
  // Not synced until a check-in succeeds: persisted limits and stops apply from the first hook.
  let online = false
  /** Whether the last failure was already logged. */
  let failing = false
  let delay = 0
  /** Campaign ids whose descendants were listed since their sessions had to stop. */
  const discovered = new Set<string>()
  /** Slot deletions still on their way. */
  const deleting = new Set<Promise<void>>()

  const stop = (): Stop | null => effectiveStop(state, online, now())

  const current = (entry: CampaignSession): boolean => entry.campaign === state.campaign?.id

  const flow = createRequestFlow({
    state,
    runtime,
    registry,
    client,
    ...(deps.permission ? { permission: deps.permission } : {}),
    ...(deps.form ? { form: deps.form } : {}),
    machine: deps.machine,
    now,
    persist,
    log: deps.log,
    online: () => online,
    board: deps.board,
    over: (entry) => entry.over === true || !current(entry) || state.campaign?.status === "ended",
  })

  /** No model turn: the session is counted and its hunting has to stop. */
  const latched = (entry: CampaignSession): boolean =>
    entry.counts && (entry.latched === true || entry.over === true || (current(entry) && stop()?.interrupt === true))

  /** Why this campaign session may start no subagent and claim nothing, if it may not. */
  const refusal = (entry: CampaignSession): string | undefined => {
    const campaign = state.campaign
    if (entry.over || !campaign || !current(entry)) return `campaign ${entry.campaign} is over.`
    if (entry.stopped) return "this machine is no longer the campaign coordinator."
    if (entry.suspended) return `this machine has no assignment for campaign ${campaign.id} right now.`
    const active = stop()
    if (active) return `a stop applies: ${describe(active)}. Finish or hand off what you have; do not retry.`
    if (campaign.status !== "running") return `campaign ${campaign.id} is not running.`
    if (!online) return "the ZuBug server is unreachable or this machine is not ready, so nothing new starts. Try again later."
    if (!campaign.assignment) return `this machine has no assignment for campaign ${campaign.id}, so nothing new starts until the server assigns work to it.`
    return undefined
  }

  const coordinatorRole = (entry: CampaignSession): boolean =>
    entry.role === "coordinator" || entry.agent === "coordinator"

  /** Why the coordinator may not create a task now, if it may not. */
  const coordinatorCreateRefusal = (entry: CampaignSession): string | undefined => {
    const campaign = state.campaign
    if (entry.over || !campaign || !current(entry)) return `campaign ${entry.campaign} is over.`
    if (entry.stopped || campaign.assignment?.coordinator === false)
      return "this machine is no longer the campaign coordinator. Retry after the server assigns the coordinator role to this machine."
    if (entry.suspended || !campaign.assignment)
      return `this machine has no assignment for campaign ${campaign.id} right now. Retry after the server assigns work to this machine.`
    const active = stop()
    if (active) return `a stop applies: ${describe(active)}. Retry after the stop is lifted.`
    if (campaign.status !== "running") return `campaign ${campaign.id} is not running. Retry when it is running.`
    if (!online) return "the ZuBug server is unreachable or this machine is not ready. Retry later."
    return undefined
  }

  const run = (sessionID: string): Run => {
    let found = runtime.runs.get(sessionID)
    if (!found) runtime.runs.set(sessionID, (found = { running: false, ends: 0, at: loadedAt }))
    return found
  }

  const reportOf = (sessionID: string, entry: CampaignSession): SessionReport => ({
    session: sessionID,
    parent: entry.parent ?? null,
    role: entry.role === "member" ? (entry.agent ?? "subagent") : entry.role,
    state: entry.ended ? "ended" : run(sessionID).running ? "running" : "idle",
    counts: entry.counts,
    tokens: entry.tokens,
  })

  const fingerprint = (report: SessionReport): string =>
    JSON.stringify([
      report.parent,
      report.role,
      report.state,
      report.counts,
      report.tokens.input,
      report.tokens.output,
      report.tokens.reasoning,
      report.tokens.cache_read,
      report.tokens.cache_write,
    ])

  const resendAll = (): void => {
    delivered.clear()
    resending = true
  }

  /** Work of its own that will wake the session again: a background shell or a subagent holding a slot. */
  const outstanding = (sessionID: string): boolean =>
    hasShells(runtime, sessionID) || Object.values(state.slots).some((slot) => slot.session === sessionID)

  const release = (id: string): void => {
    delete state.slots[id]
    // A failed delete is no matter: a slot nobody renews expires.
    const gone = client.deleteSlot(id).catch(() => undefined)
    deleting.add(gone)
    void gone.then(() => deleting.delete(gone))
  }

  const releaseSlots = (match: (slot: CampaignState["slots"][string]) => boolean): void => {
    for (const [id, slot] of Object.entries(state.slots)) if (match(slot)) release(id)
  }

  const markRunning = (sessionID: string): void => {
    Object.assign(run(sessionID), { running: true, at: now() })
    const entry = state.sessions[sessionID]
    if (entry) Object.assign(entry, { ended: false, reported: false })
  }

  /** After a run: a subagent with nothing left to wake it has ended. */
  const settle = (sessionID: string): void => {
    if (run(sessionID).running || outstanding(sessionID)) return
    releaseSlots((slot) => slot.child === sessionID)
    const entry = state.sessions[sessionID]
    if (entry?.role === "member" && !entry.ended) Object.assign(entry, { ended: true, reported: false })
  }

  const takeSlot = async (sessionID: string, entry: CampaignSession, input: unknown, callID: string): Promise<void> => {
    const args = asRecord(input)
    const target = typeof args?.sessionID === "string" && args.sessionID ? args.sessionID : undefined
    const agent = typeof args?.agent === "string" ? args.agent : undefined
    const resumed = target ? await registry.resolve(target) : undefined
    if (resumed && latched(resumed)) throw new Error(`ZuBug campaign: ${target} is stopped and cannot be resumed.`)
    if (!(resumed ? resumed.counts : countsAsChild(entry, agent))) return
    // A follow-up to a subagent that still runs joins its run.
    if (target && Object.values(state.slots).some((slot) => slot.child === target)) return
    const board = deps.board()
    const pending = await board?.reserveClaim(sessionID, input, callID)
    const dropPending = async (): Promise<void> => {
      if (pending && board) await board.releasePending(sessionID, pending.task).catch(() => undefined)
    }
    try {
      if (Object.keys(state.slots).length >= MAX_LIST_ITEMS)
        throw new Error(
          `ZuBug campaign: no subagent slot, ${MAX_LIST_ITEMS} subagent slots are already held on this machine. Nothing new starts.`,
        )
      const id = `s-${sessionID}-${callID}`
      const problem = slotSendProblem({ id, campaign: entry.campaign, machine: deps.machine, session: sessionID })
      if (problem) throw new Error(`ZuBug campaign: no subagent slot, ${problem} Nothing new starts.`)
      const ends = target ? run(target).ends : 0
      let answer
      try {
        answer = await client.putSlot(id, { campaign: entry.campaign, machine: deps.machine, session: sessionID })
      } catch (error) {
        throw new Error(`ZuBug campaign: no subagent slot, the server did not answer (${words(error)}). Nothing new starts.`)
      }
      if (!answer.granted) throw new Error(slotRefusal(answer.reason))
      state.slots[id] = {
        session: sessionID,
        ...(target ? { child: target } : {}),
        ...(pending ? { task: pending.task } : {}),
        campaign: entry.campaign,
        at: now(),
        ends,
      }
      await persist()
    } catch (error) {
      await dropPending()
      throw error
    }
  }

  const rememberCall = <T>(map: Map<string, T>, id: string, value: T): void => {
    map.delete(id)
    map.set(id, value)
    if (map.size > 2000) {
      for (const key of map.keys()) {
        map.delete(key)
        if (map.size <= 1500) break
      }
    }
  }

  const admitChild = async (
    sessionID: string,
    label: string,
    options: { slot?: boolean } = {},
  ): Promise<ChildAdmission | undefined> => {
    const entry = await registry.resolve(sessionID)
    if (!entry) return undefined
    const why = refusal(entry)
    if (why) throw new Error(`ZuBug campaign: no new subagent, ${why}`)
    const counted = options.slot !== false && countsAsChild(entry, "memory")
    if (!counted) return { attach: async () => {}, abandon: async () => {} }
    const id = `s-${sessionID}-${label}`
    const problem = slotSendProblem({ id, campaign: entry.campaign, machine: deps.machine, session: sessionID })
    if (problem) throw new Error(`ZuBug campaign: no subagent slot, ${problem} Nothing new starts.`)
    let answer
    try {
      answer = await client.putSlot(id, { campaign: entry.campaign, machine: deps.machine, session: sessionID })
    } catch (error) {
      throw new Error(`ZuBug campaign: no subagent slot, the server did not answer (${words(error)}). Nothing new starts.`)
    }
    if (!answer.granted) throw new Error(slotRefusal(answer.reason))
    state.slots[id] = { session: sessionID, campaign: entry.campaign, at: now(), ends: 0 }
    await persist()
    return {
      async attach(child: string): Promise<void> {
        const slot = state.slots[id]
        if (!slot) return
        slot.child = child
        if (run(child).ends > slot.ends) settle(child)
        await persist()
      },
      async abandon(): Promise<void> {
        if (!state.slots[id]) return
        release(id)
        await persist()
      },
    }
  }

  const beforeTool = async (call: ToolCall): Promise<void> => {
    const args = asRecord(call.input)
    let entry = call.id ? await registry.resolve(call.sessionID) : undefined
    if (call.id && entry) {
      if (typeof args?.command === "string") {
        // The permission ask names only the call id; the full command is here.
        rememberCall(runtime.commands, call.id, args.command)
      }
      // A tool ask may carry no metadata; keep its input by call id.
      rememberCall(runtime.inputs, call.id, call.input)
    }
    const subagent = call.tool === "subagent"
    const claim = call.tool === "zboard_task" && args?.action === "claim"
    const create = call.tool === "zboard_task" && args?.action === "create"
    const elsewhere = SESSION_TOOLS.has(call.tool)
    if (!subagent && !claim && !create && !elsewhere) return
    if (!entry) entry = await registry.resolve(call.sessionID)
    if (!entry) return
    if (elsewhere)
      throw new Error(
        `ZuBug campaign: ${call.tool} did not run. A campaign session starts work in other sessions only with the subagent tool, where the budgets apply.`,
      )
    if (create && coordinatorRole(entry)) {
      const why = coordinatorCreateRefusal(entry)
      if (why) throw new Error(`ZuBug campaign: no new task create, ${why}`)
      return
    }
    const why = refusal(entry)
    if (why) throw new Error(`ZuBug campaign: ${subagent ? "no new subagent" : "no new task claim"}, ${why}`)
    if (subagent) await takeSlot(call.sessionID, entry, call.input, call.id ?? "")
  }

  const afterTool = async (call: ToolCall & { status: string; result?: unknown; zbTool?: string }): Promise<void> => {
    const args = asRecord(call.input)
    if (call.tool === "subagent") {
      const id = `s-${call.sessionID}-${call.id ?? ""}`
      const slot = state.slots[id]
      const child = asRecord(asRecord(call.result)?.output)?.sessionID
      if (call.status !== "completed" || typeof child !== "string") {
        if (slot) release(id)
        return persist()
      }
      if (!(await registry.resolve(call.sessionID))) return
      registry.child(child, call.sessionID, typeof args?.agent === "string" ? args.agent : undefined)
      if (slot) {
        slot.child = child
        // It may have run and ended before the call returned.
        if (run(child).ends > slot.ends) settle(child)
      }
      return persist()
    }
    if (call.status !== "completed") return
    // A created finding, or one whose state changed.
    const moved = Array.isArray(args?.set) && args.set.some((one) => typeof one === "string" && one.startsWith("state="))
    const given =
      call.zbTool === "create_finding" ? args?.path : call.zbTool === "update_finding" && moved ? args?.ref : undefined
    if (typeof given !== "string" || !given || !(await registry.resolve(call.sessionID))) return
    const ref = findingRef(given, call.result)
    if (fitsId(ref) && !state.findings.includes(ref)) state.findings.push(ref)
    await persist()
  }

  const huntingRoot = (sessionID: string, entry: CampaignSession): boolean =>
    entry.role === "orchestrator" &&
    current(entry) &&
    !entry.over &&
    state.roots[entry.campaign]?.orchestrator?.id === sessionID

  /** The hunting root must run as foreman: switch it back if something set another agent. */
  const ensureForeman = async (sessionID: string): Promise<void> => {
    if (!session.get)
      throw new Error(
        "ZuBug campaign: this OpenCode cannot read the hunting session's agent, so the turn is refused until it can be verified as foreman.",
      )
    let facts: Record<string, unknown> | undefined
    try {
      const answer = await session.get({ sessionID })
      facts = asRecord(asRecord(answer)?.data ?? answer)
    } catch (error) {
      throw new Error(
        `ZuBug campaign: could not read the hunting session to verify it is foreman; the turn is refused (${words(error)}).`,
      )
    }
    const agent = typeof facts?.agent === "string" ? facts.agent : ""
    if (!agent)
      throw new Error(
        "ZuBug campaign: the hunting session's agent could not be read, so the turn is refused until it is verified as foreman.",
      )
    if (agent === "foreman") return
    if (!session.switchAgent)
      throw new Error(
        `ZuBug campaign: this hunting session is set to ${agent}, not foreman, and this OpenCode cannot switch its agent.`,
      )
    try {
      await session.switchAgent({ sessionID, agent: "foreman" })
    } catch (error) {
      throw new Error(
        `ZuBug campaign: this hunting session is set to ${agent}, not foreman, and switching it back failed: ${words(error)}`,
      )
    }
  }

  const ensureRootAgent = async (sessionID: string): Promise<void> => {
    const entry = await registry.resolve(sessionID)
    if (entry && huntingRoot(sessionID, entry)) await ensureForeman(sessionID)
  }

  /** Before a user prompt is turned into a model request: the agent can still be switched. */
  const beforePrompt = async (sessionID: string): Promise<void> => {
    await deps.model.applyToSession(sessionID)
    const entry = await registry.resolve(sessionID)
    if (entry) {
      const modelRefusal = deps.model.refusal()
      if (modelRefusal)
        throw new Error(`ZuBug campaign: ${modelRefusal}. No further model turns until the operator fixes it.`)
      if (entry.stopped)
        throw new Error("ZuBug campaign: this session is stopped (this machine is no longer the campaign coordinator). No further model turns.")
      if (entry.suspended)
        throw new Error("ZuBug campaign: this session is paused while this machine has no campaign assignment. No further model turns until the server assigns the coordinator role again.")
      if (huntingRoot(sessionID, entry)) await ensureForeman(sessionID)
    }
  }

  const beforeTurn = async (sessionID: string): Promise<void> => {
    await deps.model.applyToSession(sessionID)
    const entry = await registry.resolve(sessionID)
    if (!entry) return
    const modelRefusal = deps.model.refusal()
    if (modelRefusal)
      throw new Error(`ZuBug campaign: ${modelRefusal}. No further model turns until the operator fixes it.`)
    if (entry.stopped)
      throw new Error("ZuBug campaign: this session is stopped (this machine is no longer the campaign coordinator). No further model turns.")
    if (entry.suspended)
      throw new Error("ZuBug campaign: this session is paused while this machine has no campaign assignment. No further model turns until the server assigns the coordinator role again.")
    if (latched(entry))
      throw new Error(
        `ZuBug campaign: this session is stopped (${entry.over ? `campaign ${entry.campaign} is over` : "a stop applies"}). No further model turns.`,
      )
    if (huntingRoot(sessionID, entry)) await ensureForeman(sessionID)
    markRunning(sessionID)
  }

  const onEvent = async (type: string, data: Record<string, unknown>): Promise<void> => {
    if (type === "permission.asked" || type === "permission.replied" || type === "form.created" || type === "form.replied" || type === "form.cancelled") {
      await flow.observe(type, data)
      return
    }
    if (type === "shell.created") {
      const info = asRecord(data.info)
      const owner = asRecord(info?.metadata)?.sessionID
      if (typeof info?.id !== "string" || typeof info.pid !== "number" || info.pid <= 1 || typeof owner !== "string") return
      const start = shellStart(info.pid)
      runtime.shells.set(info.id, { session: owner, pid: info.pid, ...(start ? { start } : {}) })
      const entry = await registry.resolve(owner)
      if (entry && latched(entry)) killShells(runtime, owner)
      return
    }
    if (type === "shell.exited" || type === "shell.deleted") {
      const id = data.id ?? asRecord(data.info)?.id
      if (typeof id === "string") runtime.shells.delete(id)
      return
    }
    const sessionID = data.sessionID
    if (typeof sessionID !== "string") return
    if (type === "session.step.failed" || type === "session.execution.failed") {
      await deps.model.observeFailure(data.error)
      if (type === "session.step.failed") return
    }
    if (type === "session.created") {
      if (typeof data.parentID === "string")
        registry.child(sessionID, data.parentID, typeof data.agent === "string" ? data.agent : undefined)
      await deps.model.applyToSessionQuietly(sessionID)
      return
    }
    if (type === "session.deleted") {
      releaseSlots((slot) => slot.child === sessionID || slot.session === sessionID)
      for (const [campaign, roots] of Object.entries(state.roots)) {
        for (const role of ["coordinator", "orchestrator"] as const) {
          if (roots[role]?.id === sessionID) delete roots[role]
        }
        if (Object.keys(roots).length === 0) delete state.roots[campaign]
      }
      delete state.sessions[sessionID]
      delivered.delete(sessionID)
      runtime.runs.delete(sessionID)
      deps.model.forget(sessionID)
      await flow.sessionDeleted(sessionID)
      return persist()
    }
    if (type === "session.usage.updated") {
      const entry = state.sessions[sessionID]
      if (entry) entry.tokens = raiseTokens(entry.tokens, data.tokens)
      return
    }
    if (type === "session.execution.started") return markRunning(sessionID)
    if (type.startsWith("session.execution.")) {
      const found = run(sessionID)
      Object.assign(found, { running: false, ends: found.ends + 1, at: now() })
      // Cut off by a shutdown: it goes on after the restart.
      if (data.reason === "shutdown") return
      settle(sessionID)
      return persist()
    }
  }

  const tell = async (
    sessionID: string,
    description: string,
    text: string,
    resume: boolean,
    counts = true,
  ): Promise<boolean> => {
    try {
      // A synthetic message has no prompt hook: switch before asking for a turn.
      await deps.model.applyToSession(sessionID)
      await ensureRootAgent(sessionID)
      const entry = await registry.resolve(sessionID)
      if (entry && (entry.stopped || entry.suspended)) return false
      let wake = resume
      if (wake && counts) {
        const board = deps.board()
        if (board && !(await board.mayWake(sessionID))) {
          if (!run(sessionID).running) return false
          wake = false
        }
      }
      await session.synthetic({ sessionID, description, text, metadata: { source: "zubug", kind: "campaign" }, resume: wake })
      if (wake && counts) await deps.board()?.recordWake(sessionID)
      return true
    } catch (error) {
      deps.log(new Error(`campaign notice failed: ${words(error)}`))
      return false
    }
  }

  const lift = async (): Promise<void> => {
    discovered.clear()
    const roots: string[] = []
    for (const [sessionID, entry] of Object.entries(state.sessions)) {
      if (!current(entry) || entry.over) continue
      entry.latched = false
      delete entry.warnedAt
      if (entry.role === "orchestrator") roots.push(sessionID)
    }
    await persist()
    for (const sessionID of roots)
      await tell(
        sessionID,
        "ZuBug campaign: the stop is lifted",
        "ZuBug campaign: the stop is lifted. Continue the campaign: check your tasks, claim work and start subagents again. Stopped subagents can be resumed.",
        true,
        false,
      )
  }

  const halt = async (): Promise<void> => {
    const active = stop()
    const entries = Object.entries(state.sessions)
    for (const [sessionID, entry] of entries) {
      if ((entry.role !== "orchestrator" && entry.role !== "coordinator") || !(entry.over || active?.interrupt) || discovered.has(sessionID)) continue
      discovered.add(sessionID)
      await registry.discover([sessionID])
    }
    const halted = Object.entries(state.sessions).filter(([, entry]) => latched(entry))
    const fresh = new Set(halted.filter(([, entry]) => !entry.latched).map(([sessionID]) => sessionID))
    // All latched before the first interrupt: stopping one session wakes another.
    for (const [, entry] of halted) entry.latched = true
    if (fresh.size > 0) await persist()
    for (const [sessionID, entry] of halted) {
      if (fresh.has(sessionID) || run(sessionID).running) {
        try {
          await session.interrupt?.({ sessionID })
        } catch (error) {
          deps.log(new Error(`campaign interrupt failed: ${words(error)}`))
        }
      }
      killShells(runtime, sessionID)
      const why = entry.over || !active ? `campaign ${entry.campaign} is over` : describe(active)
      // A model/quota stop pauses the machine's tasks: claims stay until they expire.
      const keepClaims = !entry.over && (active?.cause === "model" || active?.cause === "quota")
      if (!keepClaims) {
        await deps
          .releaseClaims(sessionID, `Stopped by the campaign: ${why}. The work is not finished.`)
          .catch((error: unknown) => deps.log(new Error(`campaign release failed: ${words(error)}`)))
      }
      releaseSlots((slot) => slot.child === sessionID || slot.session === sessionID)
    }
  }

  const warn = async (): Promise<void> => {
    const active = stop()
    if (!active || active.interrupt || active.mode !== "warn") return
    const { percent, seconds } = state.warnGrace
    const minutes = Math.ceil(seconds / 60)
    const deadline =
      active.cause === "budget"
        ? `at ${percent}% of the budget or ${minutes} minutes after the first warning`
        : `about ${minutes} minutes after the first warning`
    for (const [sessionID, entry] of Object.entries(state.sessions)) {
      if (!entry.counts || !current(entry) || !run(sessionID).running) continue
      if (entry.warnedAt !== undefined && now() - entry.warnedAt < WARN_REPEAT_MS) continue
      const sent = await tell(
        sessionID,
        "ZuBug campaign: wrap up",
        `ZuBug campaign: ${describe(active)}. Wrap up now: save your notes, release any task you hold with zboard_task (action release, saying where you stopped), then end your turn. New subagents and task claims are refused. This session is interrupted ${deadline}.`,
        // Never starts a turn; a running one gets it after its current step.
        false,
      )
      if (sent) entry.warnedAt = now()
    }
  }

  /** The machine's subagent cap, if the server set one for this machine. */
  const machineCap = (): number | undefined => {
    const limit = state.limits.find(
      (one) => one.scope === "machine" && one.budget === "subagents" && one.machine === deps.machine,
    )
    return limit?.limit
  }

  /** Subagent slots held for the current campaign on this machine. */
  const currentSlots = (): number =>
    Object.values(state.slots).filter((slot) => slot.campaign === state.campaign?.id).length

  /** The hunting root (foreman) of the current campaign on this machine. */
  const foremanRoot = (): string | undefined => {
    const campaign = state.campaign
    if (!campaign) return undefined
    const rooted = state.roots[campaign.id]?.orchestrator?.id
    if (rooted) {
      const entry = state.sessions[rooted]
      if (entry && huntingRoot(rooted, entry)) return rooted
    }
    for (const [sessionID, entry] of Object.entries(state.sessions)) {
      if (entry.role === "orchestrator" && current(entry) && !entry.over) return sessionID
    }
    return undefined
  }

  /** The coordinator root of the current campaign on this machine. */
  const coordinatorRoot = (): string | undefined => {
    const campaign = state.campaign
    if (!campaign) return undefined
    const rooted = state.roots[campaign.id]?.coordinator?.id
    if (rooted) {
      const entry = state.sessions[rooted]
      if (entry && coordinatorRole(entry) && current(entry) && !entry.over) return rooted
    }
    for (const [sessionID, entry] of Object.entries(state.sessions)) {
      if (coordinatorRole(entry) && current(entry) && !entry.over && !entry.stopped) return sessionID
    }
    return undefined
  }

  const interruptSession = async (sessionID: string): Promise<void> => {
    try {
      await session.interrupt?.({ sessionID })
    } catch (error) {
      deps.log(new Error(`campaign interrupt failed: ${words(error)}`))
    }
    killShells(runtime, sessionID)
  }

  /** Applies the coordinator role from the last successful check-in. */
  const applyAssignment = async (): Promise<void> => {
    const campaign = state.campaign
    if (!campaign) return
    const roots = state.roots[campaign.id]
    const coordinatorID = roots?.coordinator?.id
    if (!coordinatorID) return
    const entry = state.sessions[coordinatorID]
    if (!entry) return
    const assignment = campaign.assignment
    if (assignment?.coordinator === false) {
      if (entry.stopped) return
      entry.stopped = true
      delete entry.suspended
      entry.ended = true
      entry.reported = false
      delete roots.coordinator
      if (Object.keys(roots).length === 0) delete state.roots[campaign.id]
      await persist()
      await interruptSession(coordinatorID)
      return
    }
    if (assignment === undefined) {
      if (entry.stopped || entry.suspended) return
      entry.suspended = true
      await persist()
      await interruptSession(coordinatorID)
      return
    }
    if (entry.suspended) {
      delete entry.suspended
      await persist()
      await tell(
        coordinatorID,
        "ZuBug campaign: coordinator role is back",
        "ZuBug campaign: this machine is the campaign coordinator again. Continue the campaign.",
        true,
        false,
      )
    }
  }

  /** Wakes the coordinator once when ready tasks drop below the machine's cap. */
  const readyWake = async (): Promise<void> => {
    const campaign = state.campaign
    if (!campaign) return
    if (state.readyWake && state.readyWake.campaign !== campaign.id) delete state.readyWake
    if (!online || campaign.status !== "running" || stop()) return
    const coordinator = coordinatorRoot()
    if (!coordinator) return
    const entry = state.sessions[coordinator]
    if (!entry || entry.stopped || entry.suspended) return
    const board = deps.board()
    if (!board) return
    const cap = machineCap()
    const count = await board.readyCount(coordinator).catch(() => undefined)
    if (count === undefined) return
    const wakeState = (state.readyWake ??= { campaign: campaign.id, count, woken: false })
    if (count > wakeState.count) {
      wakeState.woken = false
      delete wakeState.pending
    }
    const dropped = count < wakeState.count
    wakeState.count = count
    if (cap === undefined) {
      delete wakeState.pending
      await persist()
      return
    }
    if (dropped && count < cap && !wakeState.woken) wakeState.pending = true
    if (!wakeState.pending || currentSlots() >= cap) {
      await persist()
      return
    }
    if (!(await board.mayWake(coordinator).catch(() => false))) {
      await persist()
      return
    }
    const sent = await tell(
      coordinator,
      "ZuBug campaign: few ready tasks are left",
      `ZuBug campaign: ${count} ready task${count === 1 ? "" : "s"} left, below this machine's subagent cap of ${cap}. Create more tasks or check the campaign.`,
      true,
    )
    if (sent) {
      wakeState.woken = true
      delete wakeState.pending
    }
    await persist()
  }

  /** Keeps the machine's subagent cap filled by nudging the foreman. */
  const refill = async (): Promise<void> => {
    const campaign = state.campaign
    if (!campaign) return
    if (state.refill && state.refill.campaign !== campaign.id) delete state.refill
    // Offline: keep the state (and any gave_up warning) until the server answers again.
    if (!online) return
    const cap = machineCap()
    const slots = currentSlots()
    // No cap set, or the machine is full: nothing to keep filled.
    if (cap === undefined || slots >= cap) {
      if (state.refill) {
        delete state.refill
        await persist()
      }
      return
    }
    const foreman = foremanRoot()
    const entry = foreman ? state.sessions[foreman] : undefined
    if (!foreman || !entry || refusal(entry)) {
      if (state.refill) {
        delete state.refill
        await persist()
      }
      return
    }
    const refillState = (state.refill ??= { campaign: campaign.id, failures: 0 })
    // A new subagent since the last nudge is progress: start the count again.
    if (refillState.slots !== undefined && slots > refillState.slots) {
      refillState.failures = 0
      refillState.slots = slots
      refillState.progress = true
      delete refillState.gaveUp
      delete refillState.gaveUpAt
    }
    if (refillState.gaveUp) return
    if (refillState.lastAt !== undefined && now() - refillState.lastAt < REFILL_MS) return
    if (refillState.lastAt !== undefined && refillState.progress !== true) {
      // A delivered nudge waits for the foreman's turn to end before it counts as failed.
      if (refillState.delivered !== false && run(foreman).running) return
      if (refillState.delivered !== false) refillState.failures += 1
      if (refillState.failures >= REFILL_MAX_FAILURES) {
        refillState.gaveUp = true
        refillState.gaveUpAt = now()
        await persist()
        return
      }
    }
    const idle = !run(foreman).running
    const text = idle
      ? `ZuBug campaign: ${slots} of ${cap} subagent slots are in use. Continue the campaign: claim work and start more subagents until ${cap} slots are in use.`
      : `ZuBug campaign: ${slots} of ${cap} subagent slots are in use. Start more subagents until ${cap} slots are in use.`
    const sent = await tell(foreman, "ZuBug campaign: start more subagents", text, idle, false)
    refillState.lastAt = now()
    refillState.slots = slots
    refillState.delivered = sent
    delete refillState.progress
    if (!sent) {
      refillState.failures += 1
      if (refillState.failures >= REFILL_MAX_FAILURES) {
        refillState.gaveUp = true
        refillState.gaveUpAt = now()
      }
    }
    await persist()
  }

  const warnings = async (): Promise<Warning[]> => {
    const out: Warning[] = []
    const refillState = state.refill
    const cap = machineCap()
    if (refillState?.gaveUp && refillState.campaign === state.campaign?.id && cap !== undefined) {
      out.push({
        kind: "gave_up",
        ...(refillState.gaveUpAt !== undefined ? { at: new Date(refillState.gaveUpAt).toISOString() } : {}),
        detail: `Could not keep ${cap} subagent slots in use on this machine after ${refillState.failures} attempts.`,
      })
    }
    const board = deps.board()
    if (board) {
      for (const [sessionID, entry] of Object.entries(state.sessions)) {
        if (!current(entry) || entry.over || entry.stopped || entry.suspended) continue
        const wake = await board.idleWakes(sessionID).catch(() => undefined)
        if (!wake || wake.count < MAX_IDLE_WAKES) continue
        out.push({
          kind: "woken_without_work",
          session: sessionID,
          ...(wake.at !== undefined ? { at: new Date(wake.at).toISOString() } : {}),
        })
      }
    }
    return out
  }

  const enforce = async (): Promise<void> => {
    await applyAssignment()
    const campaign = state.campaign
    const active = stop()
    if (state.stoppedFor !== undefined && state.stoppedFor !== campaign?.id) delete state.stoppedFor
    if (state.stoppedFor !== undefined && !active && campaign?.status === "running") {
      delete state.stoppedFor
      await lift()
    }
    if (active && campaign) state.stoppedFor = campaign.id
    await halt()
    await warn()
  }

  /** Slots the server dropped, taken again for subagents that still run. */
  const retake = async (gone: string[]): Promise<void> => {
    for (const id of gone) {
      const slot = state.slots[id]
      if (!slot) continue
      const child = slot.child
      if (!child || slot.campaign !== state.campaign?.id) {
        delete state.slots[id]
        continue
      }
      if (run(child).ends > slot.ends && !run(child).running && !outstanding(child)) {
        delete state.slots[id]
        continue
      }
      const problem = slotSendProblem({ id, campaign: slot.campaign, machine: deps.machine, session: slot.session })
      if (problem) {
        deps.log(new Error(`campaign slot: ${problem}`))
        delete state.slots[id]
        continue
      }
      try {
        const body = { campaign: slot.campaign, machine: deps.machine, session: slot.session }
        const outcome = await client.putSlot(id, body)
        if (outcome.granted) {
          state.slots[id] = slot
          continue
        }
        // An unhealthy machine has its slots freed and refused: keep this
        // child's slot listed so the next healthy check-in takes it again.
        if (outcome.reason === "unhealthy") continue
        delete state.slots[id]
      } catch (error) {
        deps.log(new Error(`campaign slot: ${words(error)}`))
      }
    }
  }

  /** Slots nothing would free otherwise. */
  const sweep = (): void => {
    const idle = (sessionID: string, since: number) => !run(sessionID).running && now() - since > IDLE_SLOT_MS
    releaseSlots((slot) => {
      if (slot.campaign !== state.campaign?.id) return true
      if (!slot.child) return idle(slot.session, slot.at)
      return !outstanding(slot.child) && idle(slot.child, Math.max(run(slot.child).at, slot.at))
    })
  }

  const build = async (): Promise<CheckIn> => {
    if (!resending && now() - resentAt >= FULL_RESEND_MS) resendAll()
    const listed = Object.entries(state.sessions).filter(
      ([, entry]) => current(entry) && !(entry.ended && entry.reported),
    )
    await Promise.all(listed.map(([sessionID]) => registry.refresh(sessionID)))
    const reports = listed.map(([sessionID, entry]) => reportOf(sessionID, entry))
    const changed = reports.filter((report) => delivered.get(report.session) !== fingerprint(report))
    // Roots and running sessions first, so budget counts stay current.
    const rank = (report: SessionReport): number => {
      const entry = state.sessions[report.session]
      if (entry && (entry.role === "coordinator" || entry.role === "orchestrator")) return 0
      return run(report.session).running ? 1 : 2
    }
    const sessions = changed.sort((a, b) => rank(a) - rank(b)).slice(0, MAX_LIST_ITEMS)
    // The server bounds each list at 4096 entries and each id at 1 KiB; sending
    // more would fail every check-in and leave the machine out of sync.
    const slotIds = Object.keys(state.slots).filter(fitsId)
    for (const id of Object.keys(state.slots)) if (!fitsId(id)) release(id)
    if (slotIds.length > MAX_LIST_ITEMS) for (const id of slotIds.splice(MAX_LIST_ITEMS)) release(id)
    const findings = state.findings.filter(fitsId)
    if (findings.length !== state.findings.length) state.findings = findings
    const applied = state.applied.filter(fitsId)
    if (applied.length !== state.applied.length) state.applied = applied
    const [ready, zbVersion, model] = await Promise.all([deps.ready(), deps.zbVersion(), deps.model.report()])
    return {
      api: 1,
      machine: deps.machine,
      boot_id: runtime.bootID,
      zb_version: zbVersion,
      ready,
      campaign: state.campaign?.id ?? null,
      sessions,
      slots: slotIds.slice(0, MAX_LIST_ITEMS),
      findings: findings.slice(0, MAX_LIST_ITEMS),
      models: model.models,
      current_model: model.currentModel,
      model_error: model.modelError,
      warnings: await warnings(),
      applied: applied.slice(0, MAX_LIST_ITEMS),
    }
  }

  const accept = async (answer: Answer, sent: CheckIn): Promise<void> => {
    online = true
    failing = false
    const previous = state.campaign?.id ?? null
    const next = answer.campaign?.id ?? null
    // Sessions sent for a campaign the server did not resolve were stored
    // outside it or under another one, so they were not delivered.
    const deliveredCampaign = sent.campaign !== null && next === sent.campaign
    if (previous !== next || (sent.campaign !== null && next !== sent.campaign)) resendAll()
    state.autoAccept = answer.autoAccept
    state.applied = state.applied.filter((id) => !sent.applied.includes(id))
    const campaign = answer.campaign
    for (const entry of Object.values(state.sessions)) {
      if (campaign === null || campaign.status === "ended") {
        entry.over = true
        continue
      }
      // A stale entry from an earlier campaign follows the one the server
      // resolved, and the same campaign returning after a readiness blip keeps
      // its sessions working. The latch that ending it put in place goes too;
      // a stop still applies by itself.
      if (entry.campaign !== campaign.id || entry.over) {
        entry.campaign = campaign.id
        entry.over = false
        entry.latched = false
      }
    }
    if (campaign !== null) {
      for (const id of Object.keys(state.roots)) if (id !== campaign.id) delete state.roots[id]
    }
    state.campaign = campaign
    await applyAssignment()
    if (!answer.stop) delete state.stopSeenAt
    else if (state.stopSeenAt === undefined || state.stop?.mode !== answer.stop.mode) state.stopSeenAt = now()
    state.stop = answer.stop
    state.limits = answer.limits
    state.warnGrace = answer.warnGrace
    state.syncedAt = now()
    state.syncedTokens = countedTokens(state)
    delete state.localSince
    await deps.model.acknowledgeStop(answer.stop)
    await deps.model.accept(answer.model)
    if (deliveredCampaign) {
      for (const report of sent.sessions) {
        const entry = state.sessions[report.session]
        if (!entry) continue
        // Not one that ran again, or used more, while this was on its way.
        if (fingerprint(reportOf(report.session, entry)) !== fingerprint(report)) continue
        delivered.set(report.session, fingerprint(report))
        if (report.state === "ended" && entry.ended) entry.reported = true
      }
    }
    state.findings = state.findings.filter((ref) => !sent.findings.includes(ref))
    if (resending) {
      const pending = Object.entries(state.sessions).some(
        ([sessionID, entry]) =>
          current(entry) &&
          !(entry.ended && entry.reported) &&
          delivered.get(sessionID) !== fingerprint(reportOf(sessionID, entry)),
      )
      if (!pending) {
        resending = false
        resentAt = now()
      }
    }
  }

  const fail = (error?: unknown): void => {
    online = false
    resendAll()
    // A server without campaigns is no fault.
    if (error !== undefined && !failing) {
      failing = true
      deps.log(new Error(`campaign check-in failed: ${words(error)}`))
    }
  }

  /** One round. Answers how long to wait for the next one. */
  const tick = async (baseMs?: number): Promise<number> => {
    await flow.settled()
    const mark = flow.mark()
    const sent = await build()
    let gone: string[] = []
    let ok = false
    let accepted: Answer | undefined
    try {
      const result = await client.checkIn(sent)
      if (result.supported) {
        await accept(result.answer, sent)
        accepted = result.answer
        gone = result.answer.goneSlots
        ok = true
      } else fail()
    } catch (error) {
      fail(error)
    }
    if (ok && state.campaign) {
      try {
        await deps.sessions.ensure(state.campaign, () => flow.withdrawRootless())
      } catch (error) {
        deps.log(new Error(`campaign sessions: ${error instanceof Error ? error.message : String(error)}`))
      }
    }
    if (accepted) await flow.afterAnswer(accepted, sent, mark)
    await flow.tick()
    await enforce()
    await retake(gone)
    sweep()
    await refill()
    await readyWake()
    await persist()
    delay = nextDelay(delay || (baseMs ?? 5_000), ok, Object.keys(state.slots).length > 0, baseMs)
    return delay
  }

  return {
    beforeTool,
    afterTool,
    beforePrompt,
    beforeTurn,
    admitChild,
    onEvent,
    tick,
    /** Resolves when the slot and request operations on their way are done. */
    settled: async (): Promise<void> => {
      await Promise.all(deleting)
      await flow.settled()
    },
    /** Lists permissions and questions OpenCode already holds for campaign sessions. */
    scan: async (): Promise<void> => void (await flow.scan()),
    needsYou: (sessionID: string, input: unknown) => flow.needsYou(sessionID, input),
    isWaiting: (sessionID: string) => flow.isWaiting(sessionID),
    close: (): void => flow.close(),
    /** For the board: `undefined` for a session outside any campaign. */
    async taskLabel(sessionID: string): Promise<{ key: string; value: string } | undefined> {
      const entry = await registry.resolve(sessionID)
      if (!entry) return undefined
      const [, key, value] = (current(entry) && /^([^=]+)=(.+)$/.exec(state.campaign?.task_label ?? "")) || []
      // Without a label no task matches.
      return { key: key ?? "", value: value ?? "" }
    },
    /** For the board: the current campaign's programs, for a root session only. */
    async campaignPrograms(sessionID: string): Promise<string[] | undefined> {
      const entry = await registry.resolve(sessionID)
      if (!entry || !current(entry) || entry.over) return undefined
      if (entry.role !== "coordinator" && entry.role !== "orchestrator") return undefined
      return state.campaign?.programs
    },
    /** Whether a campaign session may be woken (not stopped or suspended). */
    async mayWake(sessionID: string): Promise<boolean> {
      const entry = await registry.resolve(sessionID)
      if (!entry) return true
      if (entry.stopped || entry.suspended) return false
      if (coordinatorRole(entry) && current(entry)) {
        if (state.campaign?.assignment?.coordinator === false) return false
        if (state.campaign && state.campaign.assignment === undefined) return false
      }
      return true
    },
    /** Whether the machine has a free subagent slot for this campaign session's work. */
    async hasSlot(sessionID: string): Promise<boolean> {
      const entry = await registry.resolve(sessionID)
      if (!entry) return true
      const cap = machineCap()
      if (cap === undefined) return false
      return currentSlots() < cap
    },
  }
}

export type Controller = ReturnType<typeof createController>
