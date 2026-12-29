// The board front layer: lib's watcher with ZuBug's settings, host and routing.
import { errorMessage, nameOf, type InboxItem } from "../../lib/board.js"
import { RUN_EVENTS, systemClock, type Clock, type Host, type Notification } from "../../lib/host.js"
import type { SessionState } from "../../lib/state.js"
import { postMessage } from "../../lib/tasks.js"
import { RUNTIME_VERSION, startWatcher, type Watcher } from "../../lib/watcher.js"
import { discoverConnection } from "../config.js"
import { MAX_WAKES } from "../events.js"
import { machineName } from "../identity.js"
import { asRecord } from "../json.js"
import { McpClient, type FetchLike } from "../mcp.js"
import type { PluginContextLike } from "../server.js"
import { zbToolName } from "../zb-tool.js"
import { releaseOnly } from "./actions.js"
import { moreNotices, type CheckContext } from "./checks.js"
import { openFront, pausedNames, programState, type FrontSession } from "./front.js"
import { createClaimHooks } from "./late.js"
import { releasedChange, writeLabels } from "./labels.js"
import { startDoorbell, type Doorbell, type DoorbellSeams } from "./doorbell.js"
import { explain } from "./errors.js"
import { boardName } from "./names.js"
import { createPrograms, involved, programChannel, validProgram } from "./program.js"
import { isRunOut, POLL_INTERVAL_MS, RETRY_MS, SOURCE, wording } from "./settings.js"
import { isReviewAssistant, label, listTasks, readTask } from "./tasks.js"
import { DEFAULT_TIMES, parseTimes, TIMES_REFRESH_MS, type BoardTimes } from "./times.js"
import { clearTie, endTie, releaseReservation, reservePending, storeTie, type TieContext } from "./ties.js"
import { addTools } from "./tools.js"

/** Campaign wakes in a row without work before a session is no longer woken. */
const MAX_IDLE_WAKES = 3

/** Test seams, under the plugin option `_board`. */
export interface BoardSeams {
  pollMs?: number
  retryMs?: number
  now?: () => number
  doorbell?: DoorbellSeams
}

export interface BoardOptions {
  projectDir: string
  /** Gives the session its presence identity under its board name. */
  bind: (sessionID: string) => Promise<unknown>
  seams?: BoardSeams
  mcpFetch?: FetchLike
  log: (error: unknown) => void
  /** Set on a machine that takes campaign work. */
  campaignLabel?: CampaignLabel
  /** The current campaign's programs, for a campaign root session. */
  campaignPrograms?: (sessionID: string) => Promise<string[] | undefined>
  /** Whether a campaign session's machine has a free subagent slot. */
  hasSlot?: (sessionID: string) => Promise<boolean>
  /** Whether a campaign session may be woken (not stopped or suspended). */
  mayWake?: (sessionID: string) => Promise<boolean>
  /** Whether a session is waiting for an operator answer (campaign requests). */
  isWaiting?: (sessionID: string) => Promise<boolean>
}

/**
 * The label a campaign session's tasks carry, `undefined` for a session outside
 * any campaign. An empty key matches no task.
 */
export type CampaignLabel = (sessionID: string) => Promise<{ key: string; value: string } | undefined>

export type Board = NonNullable<Awaited<ReturnType<typeof startBoard>>>

/** `undefined` without a server: no tools and no requests. */
export async function startBoard(ctx: PluginContextLike, options: BoardOptions) {
  const connect = () => discoverConnection({ projectDir: options.projectDir, env: process.env })
  const serverURL = connect().url
  if (!serverURL) return undefined
  const originOf = (address: string): string => {
    try {
      return new URL(address).origin
    } catch {
      // Without the address, which may hold a password.
      throw new Error("the server URL cannot be parsed")
    }
  }
  const origin = originOf(serverURL)
  const url = `${origin}/board/api`
  // The address is fixed for this run, so a token is only good while it is the same server's.
  const token = (): string | undefined => {
    const now = connect()
    if (!now.url || originOf(now.url) !== origin)
      throw new Error("The ZuBug server address changed since the start: restart OpenCode to use the board.")
    return now.token
  }
  const seams = options.seams ?? {}
  const clock: Clock = seams.now ? { ...systemClock, now: seams.now } : systemClock
  const now = () => clock.now()
  const machine = machineName()
  const { front, save, close } = await openFront(url, ctx.storage, now)
  // No answer (old server, no board, unreachable) means the defaults.
  const fetchTimes = async (): Promise<BoardTimes> => {
    try {
      const secret = token()
      if (!secret) return DEFAULT_TIMES
      const { tokenSource } = connect()
      const response = await fetch(`${url}/zubug/settings`, {
        method: "GET",
        headers: { authorization: `Bearer ${secret}`, "x-board-profile": "zubug" },
        redirect: "error",
        ...(tokenSource === "zb login" ? { proxy: false } : {}),
        signal: AbortSignal.timeout(5_000),
      })
      if (!response.ok) return DEFAULT_TIMES
      if (!(response.headers.get("content-type") ?? "").toLowerCase().includes("json")) return DEFAULT_TIMES
      return parseTimes(await response.json().catch(() => null))
    } catch {
      return DEFAULT_TIMES
    }
  }
  const refreshTimes = async (force = false): Promise<BoardTimes> => {
    const state = (front.times ??= { value: DEFAULT_TIMES, at: -Infinity })
    if (!force && now() - state.at < TIMES_REFRESH_MS) return state.value
    if (state.loading) {
      await state.loading
      return state.value
    }
    let loading: Promise<void>
    loading = fetchTimes()
      .then((value) => {
        state.value = value
        state.at = now()
      })
      .finally(() => {
        if (state.loading === loading) state.loading = undefined
      })
    state.loading = loading
    await loading
    return state.value
  }
  await refreshTimes(true)
  let watcher: Watcher
  const ties = (): TieContext => ({ front, watcher, save, now })

  const sessionFacts = async (sessionID: string) => {
    let answer: unknown
    try {
      answer = await ctx.session.get({ sessionID })
    } catch (error) {
      if (/not found/i.test(errorMessage(error))) return null
      throw error
    }
    const info = asRecord(asRecord(answer)?.data ?? answer)
    if (!info) return null
    return {
      agent: typeof info.agent === "string" ? info.agent : undefined,
      parentID: typeof info.parentID === "string" && info.parentID ? info.parentID : undefined,
    }
  }

  const create = async (sessionID: string): Promise<FrontSession> => {
    const known = front.sessions[sessionID]
    if (known) return known
    const facts = await sessionFacts(sessionID)
    return (front.sessions[sessionID] ??= {
      name: boardName(process.env, facts?.agent, sessionID),
      ...(facts ? { agent: facts.agent ?? "" } : {}),
      ...(facts?.parentID ? { parent: facts.parentID } : {}),
      wakes: 0,
      idleWakes: 0,
      lastRun: now(),
      waits: [],
      announced: [],
      held: [],
      stash: [],
      ...programState(),
    })
  }

  const identify = async (sessionID: string, session: FrontSession): Promise<void> => {
    const facts = await sessionFacts(sessionID)
    if (!facts) return
    session.agent = facts.agent ?? ""
    await save()
  }

  // A stopped subagent cannot be woken: its notice goes to whoever started it.
  const route = async (sessionID: string): Promise<string> => {
    let target = sessionID
    while (!watcher.isBusy(target)) {
      const parent = front.sessions[target]?.parent ?? (await sessionFacts(target).catch(() => null))?.parentID
      if (!parent) break
      target = parent
    }
    return target
  }

  /** Whether the session a notice would end up in already has that reply in its own inbox. */
  const reached = async (session: FrontSession | undefined, target: string, metadata: Notification["metadata"]) => {
    const { threadID, messageID: reply, peer } = metadata
    // Only board news: the plugin's own notices about a thread have no sender.
    if (!session || !watcher.sessions[target] || typeof peer !== "string" || reply === threadID) return false
    const { items } = await watcher.client.get<{ items: InboxItem[] }>(session.name, "/me/inbox", { limit: 100 })
    return items.some((item) => item.thread === threadID && Number(item.last.id) >= Number(reply))
  }

  const paused = async (sessionID: string): Promise<boolean> => {
    const session = front.sessions[await route(sessionID)]
    return session !== undefined && pausedNames().has(session.name)
  }

  /** Whether a session may be resumed: campaign sessions stop after 3 wakes without work. */
  const mayWake = async (sessionID: string): Promise<boolean> => {
    if (options.mayWake && !(await options.mayWake(sessionID).catch(() => true))) return false
    const session = await create(sessionID)
    const campaign = (await options.campaignLabel?.(sessionID).catch(() => undefined)) !== undefined
    return campaign ? (session.idleWakes ?? 0) < MAX_IDLE_WAKES : session.wakes < MAX_WAKES
  }

  /** Work in a campaign session resets its consecutive wake count. */
  const worked = async (sessionID: string): Promise<void> => {
    const session = front.sessions[sessionID]
    if (!session) return
    if ((session.idleWakes ?? 0) === 0 && session.idleWakesAt === undefined) return
    session.idleWakes = 0
    delete session.idleWakesAt
    await save()
  }

  const deliver = async (sessionID: string, notification: Notification): Promise<void> => {
    const source = front.sessions[sessionID]
    // Program news wakes nobody and never moves to a parent.
    if (notification.metadata.program === true) {
      if (source?.parent !== undefined && !watcher.isBusy(sessionID)) return
      await ctx.session.synthetic({
        sessionID,
        description: notification.description,
        text: notification.text,
        metadata: notification.metadata,
        resume: false,
      })
      return
    }
    const warning = notification.metadata.warning === true
    // A subagent's claim warning stays with it; its parent hears only when the claim expires.
    if (warning && source?.parent !== undefined) {
      if (await paused(sessionID)) {
        source.held.push(notification)
        await save()
        return
      }
      await ctx.session.synthetic({
        sessionID,
        description: notification.description,
        text: notification.text,
        metadata: notification.metadata,
        resume: false,
      })
      return
    }
    const target = await route(sessionID)
    const session = front.sessions[target]
    // News a parent wrote itself, seen through its stopped subagent's inbox.
    if (target !== sessionID && notification.metadata.peer === session?.name) return
    if (target !== sessionID && (await reached(session, target, notification.metadata).catch(() => false))) return
    if (source && !warning && session && pausedNames().has(session.name)) {
      source.held.push(notification)
      await save()
      return
    }
    // Not busy means `route` went up to a main session.
    const ask = notification.metadata.ask === true && isReviewAssistant(session ?? {})
    const campaign = (await options.campaignLabel?.(target).catch(() => undefined)) !== undefined
    const allowed = await mayWake(target)
    const resume =
      !watcher.isBusy(target) &&
      !isRunOut(notification.description) &&
      (ask || (campaign ? (session?.idleWakes ?? 0) < MAX_IDLE_WAKES : (session?.wakes ?? 0) < MAX_WAKES)) &&
      allowed
    await ctx.session.synthetic({
      sessionID: target,
      description: notification.description,
      text:
        target === sessionID || !source
          ? notification.text
          : `For your subagent ${source.name}, which has stopped:\n${notification.text}`,
      metadata: notification.metadata,
      resume,
    })
    if (resume && !ask) {
      // A parent that never used the board still has a budget.
      const woke = await create(target)
      woke.wakes += 1
      if (campaign) {
        woke.idleWakes = (woke.idleWakes ?? 0) + 1
        if (woke.idleWakes >= MAX_IDLE_WAKES && woke.idleWakesAt === undefined) woke.idleWakesAt = now()
      }
      await save()
    }
  }

  const notifyChildEnded = async (sessionID: string, reason: string): Promise<void> => {
    const session = front.sessions[sessionID]
    if (!session || session.parent === undefined || session.ended) return
    session.ended = true
    await save()
    const task = session.claim?.task
    const text = [
      `Your subagent ${session.name} has ended (${reason}).`,
      task
        ? `It held #${task}. Complete or fail it with zboard_task, or release it with a note.`
        : "It held no task.",
    ].join("\n")
    await deliver(session.parent, {
      sessionID: session.parent,
      description: `Subagent ${session.name} ended`,
      text,
      metadata: { source: SOURCE, kind: "child-ended", ...(task ? { threadID: task } : {}) },
    })
  }

  const programs = createPrograms({
    front,
    save,
    watcher: () => watcher,
    now,
    log: options.log,
    ...(options.campaignPrograms ? { campaignPrograms: options.campaignPrograms } : {}),
  })
  let doorbell: Doorbell | undefined
  const checks: CheckContext = {
    programs,
    identify,
    front,
    save,
    watcher: () => watcher,
    now,
    times: () => refreshTimes(),
    machine,
    paused,
    deliver,
    log: options.log,
    sessionsChanged: () => doorbell?.check(),
    ...(options.campaignLabel ? { campaignLabel: options.campaignLabel } : {}),
    ...(options.hasSlot ? { hasSlot: options.hasSlot } : {}),
    ...(options.isWaiting ? { isWaiting: options.isWaiting } : {}),
  }

  const hooks = createClaimHooks({ client: () => watcher.client, machine, now })
  const host: Host = {
    storage: ctx.storage,
    notify: (notification) => deliver(notification.sessionID, notification),
    session: sessionFacts,
    runs: () => ctx.event.subscribe({ types: [...RUN_EVENTS] }) as never,
    clock,
    // The token is for this server only.
    // zb itself uses no proxy, so its login must not reach one.
    fetch: async (target, init) =>
      programs.filter(
        target,
        init,
        await fetch(target, { ...init, redirect: "error", ...(connect().tokenSource === "zb login" ? { proxy: false } : {}) }),
      ),
  }
  watcher = await startWatcher(host, {
    runtimeKey: `zubug.board.runtime.v${RUNTIME_VERSION}:${url}`,
    storageKey: `zubug.board.v1:${url}`,
    board: { url, token },
    source: SOURCE,
    wording,
    newName: () => {
      throw new Error("every ZuBug session has a fixed name")
    },
    introChannel: null,
    colourFor: () => "blue",
    // The whole rule is in `deliver`, which also knows the session it ends up in.
    mayWake: () => true,
    pollIntervalMs: seams.pollMs ?? POLL_INTERVAL_MS,
    retryMs: seams.retryMs ?? RETRY_MS,
    taskHooks: hooks.taskHooks,
    // The warning comes from `moreNotices`: lib takes one lead time for every lease.
    claimWarningMs: 0,
    nameOf: async (sessionID) => (await create(sessionID)).name,
    avatars: false,
    moreNotices: (sessionID, entry) => moreNotices(checks, sessionID, entry),
  }).catch((error: unknown) => {
    close()
    throw error
  })
  doorbell = startDoorbell({
    url,
    token,
    fetch: host.fetch,
    watcher: () => watcher,
    clock,
    seams: seams.doorbell,
  })

  /** The session's entry in the watcher, under its name, also after it left. */
  const join = async (sessionID: string): Promise<{ session: FrontSession; entry: SessionState }> => {
    const session = await create(sessionID)
    session.lastRun = now()
    // A session can be switched to another agent. A failed lookup keeps the last answer.
    await identify(sessionID, session).catch(options.log)
    await options.bind(sessionID)
    const entry =
      watcher.sessions[sessionID] ??
      (await watcher.register(sessionID, async () => ({ channel: "hunts", intro: "", rewrite: false })))
    if (session.stash.length > 0) {
      entry.claims.push(...session.stash.filter((old) => !entry.claims.some((claim) => claim.task === old.task)))
      session.stash = []
      await watcher.save()
    }
    await save()
    doorbell?.check()
    return { session, entry }
  }

  const lookup = async (reference: string): Promise<{ id: string; program: string }> => {
    // Refuses a changed address before the new server is asked anything.
    const secret = token()
    const cached = front.hunts.get(reference)
    if (cached) return cached
    const { url: endpoint, tokenSource } = connect()
    // The presence client is limited to its toolset, which has no `get_record`.
    const zb = new McpClient(endpoint!, secret, options.mcpFetch, undefined, tokenSource === "zb login")
    const record = asRecord(await zb.callTool("get_record", { kind: "hunt", ref: reference }))
    const { id, date, program } = record ?? {}
    if (typeof id !== "string" || typeof program !== "string") throw new Error(`zb gave no hunt for ${reference}`)
    // The hunt's id is its directory, `<date>-<slug>`; the record splits the two.
    const hunt = { id: typeof date === "string" && !id.startsWith(`${date}-`) ? `${date}-${id}` : id, program }
    front.hunts.set(reference, hunt)
    front.hunts.set(hunt.id, hunt)
    return hunt
  }

  const stop = (): void => {
    doorbell?.stop()
    watcher.stop()
    close()
  }
  const registration = await addTools(ctx, {
    watcher,
    front,
    save,
    join,
    lookup,
    now,
    times: () => refreshTimes(),
    machine,
    hooks,
    programs,
    log: options.log,
    ...(options.campaignLabel ? { campaignLabel: options.campaignLabel } : {}),
    synthetic: (input) => ctx.session.synthetic(input),
    worked,
    // To cut it out of errors, so this one never throws.
    token: () => connect().token,
  }).catch((error: unknown) => {
    stop()
    throw error
  })
  // A finding filed through zb, by a session that holds a task of its program.
  const filed = await ctx.tool.hook?.("execute.after", async (event) => {
    if (event.status !== "completed" || zbToolName(event.tool) !== "create_finding") return
    const path = asRecord(event.input)?.path
    const [platform, handle, slug] = typeof path === "string" ? path.split("/") : []
    if (!platform || !handle || !slug) return
    const channel = programChannel(`${platform}/${handle}`)
    // Not `sync`: a failing follow must not cost the post.
    const holding = async () => {
      const session = front.sessions[event.sessionID]
      const entry = watcher.sessions[event.sessionID]
      if (!session || !entry) return undefined
      const tasks = (await programs.heldTasks(session, entry)).filter((one) => one.channel === channel)
      if (tasks.length === 0) return undefined
      return { name: entry.name, tasks: tasks.map(({ task }) => programs.taskName(task)).join(", ") }
    }
    try {
      let holder = await holding()
      if (!holder) {
        // The claim may have been called in the same step and still be running.
        await front.turns.get(event.sessionID)
        holder = await holding()
      }
      if (holder) await programs.announce(holder.name, channel, `${holder.tasks}: a finding was filed.`)
    } catch (error) {
      options.log(new Error(`program post failed: ${errorMessage(error)}`))
    }
  })
  const subagentBefore = await ctx.tool.hook?.("execute.before", async (event) => {
    if (event.tool !== "subagent") return
    reservePending(front, event.sessionID, event.input, event.id ?? "")
    await worked(event.sessionID)
  })
  const subagentAfter = await ctx.tool.hook?.("execute.after", async (event) => {
    if (event.tool !== "subagent") return
    const callID = event.id ?? ""
    const reserved = front.reservations.get(callID)
    try {
      if (event.status !== "completed" || !reserved) return
      const childID = asRecord(asRecord(event.result)?.output)?.sessionID
      if (typeof childID !== "string" || !childID) return
      const parent = front.sessions[event.sessionID]
      const pending = parent?.pendingClaims?.find((one) => one.task === reserved)
      if (!pending) return
      try {
        const { session: childSession, entry: childEntry } = await join(childID)
        const child = await storeTie(ties(), childID, event.sessionID, pending)
        if (child) await programs.sync(child, childEntry).catch((error: unknown) => options.log(error))
      } catch (error) {
        options.log(new Error(`subagent tie failed: ${errorMessage(error)}`))
      }
    } finally {
      releaseReservation(front, callID)
    }
  })
  let boardStopped = false
  const boardEvents = ctx.event.subscribe({
    types: [
      "session.execution.started",
      "session.execution.succeeded",
      "session.execution.failed",
      "session.execution.interrupted",
      "session.deleted",
    ],
  })[Symbol.asyncIterator]()
  void (async () => {
    try {
      for (let next = await boardEvents.next(); !next.done && !boardStopped; next = await boardEvents.next()) {
        const event = next.value
        const sessionID = event.data?.sessionID
        if (typeof sessionID !== "string") continue
        const session = front.sessions[sessionID]
        if (!session) continue
        if (event.type === "session.execution.started") {
          session.ended = false
          continue
        }
        if (event.type.startsWith("session.execution.")) {
          if (session.parent !== undefined)
            await notifyChildEnded(sessionID, event.type.slice("session.execution.".length)).catch(options.log)
          continue
        }
        if (event.type !== "session.deleted") continue
        if (session.parent !== undefined) {
          await notifyChildEnded(sessionID, "deleted").catch(options.log)
          if (session.claim) await clearTie(ties(), sessionID, session, session.claim).catch(() => undefined)
        } else {
          session.pendingClaims = []
          for (const [childID, child] of Object.entries(front.sessions)) {
            if (child.claim?.parent === sessionID) await clearTie(ties(), childID, child, child.claim).catch(() => undefined)
          }
          await save()
        }
      }
    } catch (error) {
      options.log(new Error(`board events: ${errorMessage(error)}`))
    }
  })()
  watcher.start()
  doorbell.check()

  return {
    registration: {
      dispose: async () => {
        boardStopped = true
        doorbell?.stop()
        void boardEvents.return?.()?.catch(() => undefined)
        await subagentBefore?.dispose?.()
        await subagentAfter?.dispose?.()
        await filed?.dispose?.()
        await registration.dispose?.()
      },
    },
    /** The name the session has on the board, once it has one. */
    known: (sessionID: string): string | undefined => front.sessions[sessionID]?.name,
    /** Programs of the tasks this session holds now, with no network failure raised. */
    programs: async (sessionID: string): Promise<string[]> => {
      const session = front.sessions[sessionID]
      const entry = watcher.sessions[sessionID]
      if (!session || !entry) return []
      const tasks = await programs.heldTasks(session, entry, front.lastTasks ?? []).catch(() => [])
      return [
        ...new Set(
          tasks
            .map(({ task }) => label(task, "program"))
            .filter((program): program is string => program !== undefined),
        ),
      ]
    },
    name: async (sessionID: string): Promise<string> => (await create(sessionID)).name,
    prompted(sessionID: string): void {
      const session = front.sessions[sessionID]
      if (!session) return
      session.wakes = 0
      session.idleWakes = 0
      delete session.idleWakesAt
      programs.prompted(session)
      session.lastRun = now()
      void save()
    },
    /** Whether a session may be resumed now. */
    mayWake,
    /** Consecutive wakes without work, and when the limit was reached. */
    async idleWakes(sessionID: string): Promise<{ count: number; at?: number }> {
      const session = await create(sessionID)
      return {
        count: session.idleWakes ?? 0,
        ...(session.idleWakesAt !== undefined ? { at: session.idleWakesAt } : {}),
      }
    },
    /** Records a campaign wake that resumed the session. */
    async recordWake(sessionID: string): Promise<void> {
      const session = await create(sessionID)
      session.wakes += 1
      session.idleWakes = (session.idleWakes ?? 0) + 1
      if (session.idleWakes >= MAX_IDLE_WAKES && session.idleWakesAt === undefined) session.idleWakesAt = now()
      await save()
    },
    /** Work in a campaign session resets its consecutive wake count. */
    worked,
    /** Ready tasks of the session's campaign. */
    async readyCount(sessionID: string): Promise<number> {
      const wanted = await options.campaignLabel?.(sessionID)
      if (!wanted || wanted.key === "") return 0
      const name = (await create(sessionID)).name
      const tasks = await listTasks(watcher.client, name, "ready", { [wanted.key]: wanted.value })
      return tasks.length
    },
    ran(sessionID: string): void {
      const session = front.sessions[sessionID]
      if (session) session.lastRun = now()
    },
    stop,
    /** Blocks a task for a needs-you request, labelled as the session's; returns the blocker's board name. */
    async blockTask(sessionID: string, task: string, detail: string): Promise<string> {
      const { session, entry } = await join(sessionID)
      const tie = front.sessions[sessionID]?.claim
      const parentID = tie && tie.task === task ? tie.parent : undefined
      const parentEntry = parentID === undefined ? undefined : watcher.sessions[parentID]
      if (parentEntry && parentID !== undefined) {
        await watcher.tasks(parentEntry).block(task, detail)
        await endTie(ties(), parentID, task)
      } else {
        await watcher.tasks(entry).block(task, detail)
        await endTie(ties(), sessionID, task)
      }
      const warning = await writeLabels(watcher.client, entry.name, task, {
        set: { "blocked-by": entry.name },
        unset: ["block-ended"],
      })
      if (warning) options.log(new Error(warning))
      const holderSession = parentEntry && parentID !== undefined ? front.sessions[parentID] : session
      const holderEntry = parentEntry && parentID !== undefined ? parentEntry : entry
      if (involved(session) && holderSession && involved(holderSession)) {
        try {
          await programs.sync(holderSession, holderEntry).catch((error: unknown) => {
            options.log(new Error(`program channel: ${explain(error)}`))
          })
          const blocked = await readTask(watcher.client, holderEntry.name, task)
          const program = label(blocked, "program")
          if (validProgram(program))
            await programs.announce(holderEntry.name, programChannel(program), `${programs.taskName(blocked)} blocked.`)
        } catch (error) {
          options.log(new Error(`program channel: ${explain(error)}`))
        }
      }
      return entry.name
    },
    /** Extends or unblocks a task as whoever blocked it (or the given board name). */
    async extendBlock(task: string, by?: string): Promise<boolean> {
      const message = await readTask(watcher.client, "observer", task)
      if (message.task?.state !== "blocked") return false
      const blocked = label(message, "blocked-by")
      const actor = by ?? (blocked && /^[\w.-]{1,64}$/.test(blocked) ? blocked : undefined) ?? nameOf(message.task?.by)
      if (!actor) throw new Error(`#${task} has no known agent to act for`)
      await watcher.client.post(actor, `/tasks/${task}/block-until`, {})
      return true
    },
    async unblockTask(task: string, by?: string): Promise<void> {
      const message = await readTask(watcher.client, "observer", task)
      if (message.task?.state !== "blocked") return
      const blocked = label(message, "blocked-by")
      const actor = by ?? (blocked && /^[\w.-]{1,64}$/.test(blocked) ? blocked : undefined) ?? nameOf(message.task?.by)
      if (!actor) throw new Error(`#${task} has no known agent to act for`)
      await watcher.client.post(actor, `/tasks/${task}/unblock`, {})
    },
    async postTask(task: string, by: string | undefined, text: string): Promise<void> {
      if (!text.trim()) return
      const message = await readTask(watcher.client, "observer", task)
      const blocked = label(message, "blocked-by")
      const actor = by ?? (blocked && /^[\w.-]{1,64}$/.test(blocked) ? blocked : undefined) ?? nameOf(message.task?.by)
      if (!actor) throw new Error(`#${task} has no known agent to act for`)
      await postMessage(watcher.client, actor, { re: task }, text)
    },
    /** Gives up the claims a session holds, for a campaign stop. */
    async releaseClaims(sessionID: string, note: string): Promise<void> {
      const entry = watcher.sessions[sessionID]
      if (!entry) return
      const session = front.sessions[sessionID]
      const announceRelease = async (holderSession: FrontSession | undefined, holderEntry: SessionState, task: string): Promise<void> => {
        if (!session || !involved(session) || !holderSession || !involved(holderSession)) return
        try {
          await programs.sync(holderSession, holderEntry).catch((error: unknown) => {
            options.log(new Error(`program channel: ${explain(error)}`))
          })
          const released = await readTask(watcher.client, holderEntry.name, task)
          const program = label(released, "program")
          if (validProgram(program))
            await programs.announce(holderEntry.name, programChannel(program), `${programs.taskName(released)} released.`)
        } catch (error) {
          options.log(new Error(`program channel: ${explain(error)}`))
        }
      }
      for (const { task, lapsed } of [...entry.claims]) {
        if (lapsed) continue
        try {
          await watcher.tasks(entry).release(task, note)
        } catch (error) {
          options.log(new Error(`release of #${task} failed: ${errorMessage(error)}`))
          continue
        }
        await endTie(ties(), sessionID, task)
        const warning = await writeLabels(watcher.client, entry.name, task, releasedChange(entry.name))
        if (warning) options.log(new Error(warning))
        await announceRelease(session, entry, task)
      }
      // A stopped subagent's claim is held by its parent: release that too.
      const tie = front.sessions[sessionID]?.claim
      if (!tie) return
      const parentEntry = watcher.sessions[tie.parent]
      const claim = parentEntry?.claims.find((one) => one.task === tie.task)
      let released = false
      if (parentEntry && claim && !claim.lapsed) {
        try {
          await watcher.tasks(parentEntry).release(tie.task, note)
          const warning = await writeLabels(watcher.client, parentEntry.name, tie.task, releasedChange(parentEntry.name))
          if (warning) options.log(new Error(warning))
          released = true
        } catch (error) {
          options.log(new Error(`release of #${tie.task} failed: ${errorMessage(error)}`))
        }
      }
      await endTie(ties(), tie.parent, tie.task)
      if (released && parentEntry) await announceRelease(front.sessions[tie.parent], parentEntry, tie.task)
    },
    /** Reserves the pending claim a subagent call names, for a campaign slot. */
    async reserveClaim(sessionID: string, input: unknown, callID: string): Promise<{ task: string; program?: string } | undefined> {
      const pending = reservePending(front, sessionID, input, callID)
      return pending ? { task: pending.task, ...(pending.program ? { program: pending.program } : {}) } : undefined
    },
    /** Drops a pending claim that never got a subagent, quietly. */
    async releasePending(sessionID: string, task: string): Promise<void> {
      const session = front.sessions[sessionID]
      if (session?.pendingClaims) session.pendingClaims = session.pendingClaims.filter((one) => one.task !== task)
      for (const [callID, reserved] of [...front.reservations]) if (reserved === task) front.reservations.delete(callID)
      const entry = watcher.sessions[sessionID]
      const claim = entry?.claims.find((one) => one.task === task)
      if (entry && claim && !claim.lapsed) {
        try {
          await releaseOnly({ watcher, hooks }, entry, task)
          const warning = await writeLabels(watcher.client, entry.name, task, releasedChange(entry.name))
          if (warning) options.log(new Error(warning))
        } catch (error) {
          options.log(new Error(`release of #${task} failed: ${errorMessage(error)}`))
        }
      }
      await save()
    },
  }
}
