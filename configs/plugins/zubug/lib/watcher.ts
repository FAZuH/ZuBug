import { BoardClient, BoardError, errorMessage, isOutage, plainName, type BoardConfig, type InboxEvent, type InboxItem, type Message } from "./board.js"
import { RUN_EVENTS, type Host } from "./host.js"
import { noticeOf, noticeOfEvent, type Notice, type NoticeText, type Wording } from "./notices.js"
import { hasNotified, markNotified, parseState, type Claim, type Colour, type Mailbox, type SessionState, type State } from "./state.js"
import { taskActions, type TaskHooks } from "./tasks.js"

const DIGEST_THRESHOLD = 3
const MAX_BACKOFF_MS = 60_000
const MAX_WATCH_FAILURES = 5
const CLAIM_WARNING_MS = 10 * 60_000

/** What makes one plugin's watcher its own. */
export interface Settings {
  /** `Symbol.for` key of the state shared on `globalThis`. Carries RUNTIME_VERSION. */
  runtimeKey: string
  /** Where the sessions are saved in the host's storage. */
  storageKey: string
  board: BoardConfig
  /** Tags the notices' metadata, and is the profile that reports failed runs. */
  source: string
  wording: Wording
  /** A new random name. Asked again while the board already has it. */
  newName: () => string
  /** Where a new name posts its intro. `null`: no intro. */
  introChannel: string | null
  /** The avatar colour of a session's names. */
  colourFor: (session: { agent?: string; channels: string[] }) => Colour
  /** Whether a notice may resume an idle session. A running one is never resumed. */
  mayWake: (notice: { kind: NoticeKind; sessionID: string; wakes: number }) => boolean
  pollIntervalMs: number
  /** How long a call through `client` waits for a board that is down. */
  retryMs: number
  /** With `claimLost`, a claim whose lease ran out stays saved, marked `lapsed`. */
  taskHooks?: TaskHooks
  /** How long before its lease ends a claim is warned. Default: 10 min, or a quarter of a shorter lease. */
  claimWarningMs?: number
  /**
   * A session's fixed name, taken back even when the board already knows it.
   * `undefined`: a random one. Return only a name no other session can have.
   */
  nameOf?: (sessionID: string) => string | undefined | Promise<string | undefined>
  /** `false`: profiles are sent without an avatar, which a board on plain HTTP refuses. */
  avatars?: false
  /** Notices of the front layer's own, asked for at each poll of a session. */
  moreNotices?: (sessionID: string, entry: SessionState) => MoreNotice[] | Promise<MoreNotice[]>
}

export interface MoreNotice extends NoticeText {
  /** Told once to a session, for as long as it is among its last MAX_NOTIFIED_IDS keys. */
  key: string
  metadata?: Record<string, unknown>
}

export type NoticeKind = "news" | "claim" | "watch-dropped" | "more"

export interface Joining {
  /** The session's project channel. */
  channel: string
  /** The text of its intro post. */
  intro: string
  /** A session that already has a name gets its intro replaced. */
  rewrite: boolean
}

// The server loads a plugin once per open location, in one JavaScript realm,
// and every load shares one storage key. Whatever must exist once per process
// lives here; tools stay per instance.
export interface Runtime {
  // In join order: the first ready member polls, the rest stand by.
  members: Set<{ ready: boolean }>
  sweeping: boolean
  state: State
  loaded?: Promise<void>
  registering: Map<string, Promise<SessionState>>
  // Sessions polled at least once by this process.
  polled: Set<string>
  // Sessions with a running execution. Their notices never ask to resume.
  busy: Set<string>
}

// Bump when Runtime changes shape: a hot reload keeps the old object.
export const RUNTIME_VERSION = 2

export type Watcher = Awaited<ReturnType<typeof startWatcher>>

export async function startWatcher(host: Host, settings: Settings) {
  const { clock, storage } = host
  const { source, storageKey, wording, pollIntervalMs } = settings
  const runtimeKey = Symbol.for(settings.runtimeKey)
  const realm = globalThis as { [key: symbol]: Runtime | undefined }
  const runtime: Runtime = (realm[runtimeKey] ??= {
    members: new Set(),
    sweeping: false,
    state: { sessions: {} },
    registering: new Map(),
    polled: new Set(),
    busy: new Set(),
  })
  const member = { ready: false }
  runtime.members.add(member)
  const { sessions } = runtime.state

  // The profile header asks `colourOf` for a name's avatar colour.
  const boardClient = (retryMs: number): BoardClient =>
    new BoardClient(settings.board, {
      fetch: host.fetch,
      clock,
      wording,
      retryMs,
      colourOf: settings.avatars === false ? undefined : (name) => colourOf(name),
    })
  // The watcher asks again at its next poll; only an agent's own call waits.
  const client = boardClient(0)
  const calls = boardClient(settings.retryMs)

  const colourOf = (name: string): string | undefined => {
    for (const entry of Object.values(sessions)) {
      if (entry.name === name) return entry.colour
      const watch = entry.watches.find((other) => other.name === name)
      if (watch) return watch.colour ?? entry.colour
    }
    return undefined
  }

  let storageAvailable = typeof storage?.get === "function" && typeof storage?.set === "function"
  const save = async (): Promise<void> => {
    if (!storageAvailable) return
    try {
      await storage!.set(storageKey, JSON.parse(JSON.stringify(runtime.state)))
    } catch {
      storageAvailable = false
    }
  }
  const load = async (): Promise<void> => {
    if (!storageAvailable) return
    try {
      Object.assign(sessions, parseState(await storage!.get(storageKey)).sessions)
    } catch {
      storageAvailable = false
    }
  }
  await (runtime.loaded ??= load())

  // undefined: the call failed. false: the server says the session is gone.
  const sessionAlive = async (sessionID: string): Promise<boolean | undefined> => {
    try {
      return (await host.session(sessionID)) !== null
    } catch {
      return undefined
    }
  }

  const forget = (sessionID: string): void => {
    delete sessions[sessionID]
    runtime.polled.delete(sessionID)
    runtime.busy.delete(sessionID)
  }

  // The avatar colour says what the session is. Worked out once and kept; a
  // name a session watches shows the session's colour too.
  const refreshColour = async (sessionID: string, entry: SessionState): Promise<void> => {
    const info = await host.session(sessionID)
    if (!info) throw new Error(`Session not found: ${sessionID}`)
    const channels = await client.follows(entry.name)
    const colour = settings.colourFor({ agent: info.agent, channels })
    entry.colour = colour
    for (const watch of entry.watches) watch.colour = colour
    await save()
  }

  // What a failed run has to answer for: every thread told since the last
  // successful one, with its latest sender.
  const remember = (entry: SessionState, notices: Notice[]): void => {
    if (notices.length === 0) return
    const latest = new Map(entry.pending.map((told) => [told.thread, told]))
    for (const notice of notices) latest.set(notice.thread, { thread: notice.thread, from: notice.from })
    entry.pending = [...latest.values()]
  }

  // Injects one notice. An attempt counts even when it rejects (an aborted
  // session rejects it): the same news never interrupts twice, and the wake
  // count that `mayWake` sees bounds a loop that keeps failing.
  const tell = async (
    sessionID: string,
    entry: SessionState,
    notice: { description: string; text: string; metadata?: Record<string, unknown> },
    keys: string[] = [],
    { kind = "news", threads = [] }: { kind?: NoticeKind; threads?: Notice[] } = {},
  ): Promise<void> => {
    // Decided right before the send: a session that turns busy in between would
    // be resumed mid-step. A busy one still reads the notice at its next step.
    const resume = !runtime.busy.has(sessionID) && settings.mayWake({ kind, sessionID, wakes: entry.wakes })
    try {
      await host.notify({
        sessionID,
        description: notice.description,
        text: notice.text,
        metadata: { source, ...notice.metadata },
        resume,
      })
    } finally {
      for (const key of keys) markNotified(entry, key)
      remember(entry, threads)
      if (resume) entry.wakes += 1
      await save()
    }
  }

  // `next` is where the mailbox stands once this news was told. It moves before
  // each attempt, so a rejected one is not fetched again.
  const announce = async (
    sessionID: string,
    entry: SessionState,
    box: Mailbox,
    news: Array<{ notice: Notice; cursor?: string }>,
    next: string,
    digestAbove: number,
  ): Promise<void> => {
    const forName = box.name === entry.name ? undefined : box.name
    const fresh = news.filter(({ notice }) => !hasNotified(entry, notice.key))
    if (fresh.length > digestAbove) {
      box.cursor = next
      const notices = fresh.map(({ notice }) => notice)
      await tell(
        sessionID,
        entry,
        {
          ...wording.digest(notices, forName),
          metadata: { count: notices.length, ...(forName ? { identity: forName } : {}) },
        },
        notices.map((notice) => notice.key),
        { threads: notices },
      )
    } else {
      for (const { notice, cursor } of fresh) {
        box.cursor = cursor ?? next
        await tell(
          sessionID,
          entry,
          {
            ...wording.news(notice, forName),
            metadata: {
              peer: notice.from,
              threadID: notice.thread,
              messageID: notice.messageID,
              ...(forName ? { identity: forName } : {}),
            },
          },
          [notice.key],
          { threads: [notice] },
        )
      }
    }
    box.cursor = next
    await save()
  }

  // Starts a mailbox, or finds its place again, from what is unread. The page
  // and its cursor are one answer, so nothing falls between them.
  const catchUp = async (sessionID: string, entry: SessionState, box: Mailbox): Promise<void> => {
    const page = await client.get<{ items: InboxItem[]; cursor: string }>(box.name, "/me/inbox", { unread: "true", limit: 20 })
    const news = page.items.flatMap((item) => {
      const notice = noticeOf(item)
      return notice ? [{ notice }] : []
    })
    await announce(sessionID, entry, box, news, page.cursor, 1)
  }

  const poll = async (sessionID: string, entry: SessionState, box: Mailbox): Promise<void> => {
    if (box.cursor === null) return catchUp(sessionID, entry, box)
    let page: { events: InboxEvent[]; cursor: string }
    try {
      page = await client.get(box.name, "/me/inbox/events", { after: box.cursor })
    } catch (error) {
      const lost = error instanceof BoardError && (error.code === "invalid_cursor" || error.code === "cursor_expired")
      if (!lost) throw error
      return catchUp(sessionID, entry, box)
    }
    if (page.events.length === 0) {
      // A quiet inbox gives the same cursor back. Another one means the board
      // was restored to a time before ours, which it does not report.
      if (page.cursor !== box.cursor) await catchUp(sessionID, entry, box)
      return
    }
    const news = page.events.flatMap((event) => {
      const notice = noticeOfEvent(event)
      return notice ? [{ notice, cursor: event.cursor }] : []
    })
    const first = box === entry && !runtime.polled.has(sessionID)
    await announce(sessionID, entry, box, news, page.cursor, first ? 1 : DIGEST_THRESHOLD)
  }

  const dropClaim = (entry: SessionState, claim: Claim): void => {
    entry.claims = entry.claims.filter((other) => other !== claim)
  }

  // Board tells nobody when a lease ends. The holder renews it itself; near its
  // end it is warned without being woken, and once it ends it is let go, also
  // without one, so the task can go back to the pool.
  const tendClaims = async (sessionID: string, entry: SessionState): Promise<void> => {
    for (const claim of [...entry.claims]) {
      const left = Date.parse(claim.until) - clock.now()
      const key = `claim:${claim.task}:${claim.epoch}`
      // The warning and the end are two notices for one epoch.
      const ended = `${key}:ended`
      if (left <= 0) {
        if (claim.lapsed) continue
        // Kept, a later write can find the claim lost and try again.
        if (settings.taskHooks?.claimLost) claim.lapsed = true
        else dropClaim(entry, claim)
        await save()
        if (hasNotified(entry, ended)) continue
        await tell(sessionID, entry, { ...wording.claimEnded(claim), metadata: { threadID: claim.task } }, [ended], { kind: "claim" })
      } else if (left < (settings.claimWarningMs ?? Math.min(CLAIM_WARNING_MS, (claim.lease * 1000) / 4)) && !hasNotified(entry, key)) {
        await tell(sessionID, entry, { ...wording.claimEnding(claim), metadata: { threadID: claim.task } }, [key], { kind: "claim" })
      }
    }
  }

  const tellMore = async (sessionID: string, entry: SessionState): Promise<void> => {
    if (!settings.moreNotices) return
    let more: MoreNotice[]
    try {
      more = await settings.moreNotices(sessionID, entry)
    } catch {
      // Asked again at the next poll; it must not back the inboxes off.
      return
    }
    for (const { key, description, text, metadata } of more) {
      // The session may have left while the hook ran.
      if (sessions[sessionID] !== entry) return
      // Apart from the built-in keys.
      const told = `more:${key}`
      if (!hasNotified(entry, told)) await tell(sessionID, entry, { description, text, metadata }, [told], { kind: "more" })
    }
  }

  // A watch that keeps failing is dropped after this many sweeps instead of
  // backing every mailbox off forever.
  const watchFailures = new Map<string, number>()

  const pollSession = async (sessionID: string): Promise<void> => {
    const entry = sessions[sessionID]
    if (!entry) return
    if (!runtime.polled.has(sessionID) && (await sessionAlive(sessionID)) === false) {
      forget(sessionID)
      return save()
    }
    // A session registered before avatars existed gets one on its first poll.
    if (!entry.colour) await refreshColour(sessionID, entry).catch(() => undefined)
    await poll(sessionID, entry, entry)
    runtime.polled.add(sessionID)
    await tendClaims(sessionID, entry)
    for (const watch of [...entry.watches]) {
      const key = `${sessionID}:${watch.name}`
      try {
        await poll(sessionID, entry, watch)
        watchFailures.delete(key)
      } catch (error) {
        const count = (watchFailures.get(key) ?? 0) + 1
        watchFailures.set(key, count)
        if (count < MAX_WATCH_FAILURES) throw error
        watchFailures.delete(key)
        entry.watches = entry.watches.filter((other) => other !== watch)
        await save()
        const dropped = { ...wording.watchDropped(watch.name, errorMessage(error)), metadata: { identity: watch.name } }
        await tell(sessionID, entry, dropped, [], { kind: "watch-dropped" }).catch(() => undefined) // The drop itself is the point.
      }
    }
    await tellMore(sessionID, entry)
  }

  let stopped = false
  let timer: unknown
  let failures = 0
  let wakeQueued = false
  const leads = (): boolean => [...runtime.members].find((other) => other.ready) === member

  const pollAll = async (): Promise<void> => {
    let failed = false
    for (const sessionID of Object.keys(sessions)) {
      if (stopped) break
      try {
        await pollSession(sessionID)
      } catch (error) {
        failed = true
        // Each session would wait for its own timeout.
        if (isOutage(error)) break
        // A closed session rejects every notice and would be polled forever.
        if ((await sessionAlive(sessionID)) === false) {
          forget(sessionID)
          await save()
        }
      }
    }
    failures = failed ? failures + 1 : 0
  }

  const clearTimer = (): void => {
    if (timer !== undefined) {
      clock.clearTimeout(timer)
      timer = undefined
    }
  }
  const schedule = (): void => {
    clearTimer()
    const delay = failures === 0 ? pollIntervalMs : Math.min(pollIntervalMs * 2 ** failures, MAX_BACKOFF_MS)
    timer = clock.setTimeout(() => {
      timer = undefined
      void sweep()
    }, delay)
    ;(timer as { unref?: () => void }).unref?.()
  }
  const sweep = async (): Promise<void> => {
    // `sweeping` covers the handoff: a disposed instance's last sweep may still
    // be running when the next one's timer fires.
    if (leads() && !runtime.sweeping) {
      runtime.sweeping = true
      try {
        await pollAll()
      } finally {
        runtime.sweeping = false
      }
    }
    if (stopped) {
      wakeQueued = false
      return
    }
    if (wakeQueued) {
      if (leads() && !runtime.sweeping) {
        wakeQueued = false
        clearTimer()
        void sweep()
        return
      }
      if (!leads()) wakeQueued = false
    }
    schedule()
  }
  const wake = (): void => {
    if (stopped || !leads()) return
    if (runtime.sweeping) {
      wakeQueued = true
      return
    }
    clearTimer()
    void sweep()
  }

  // A failed run leaves the senders of the news it never handled without an
  // answer. The plugin speaks in each thread under its own name: the agent has
  // no turn left to say it itself.
  const reportFailure = async (entry: SessionState, error: unknown): Promise<void> => {
    const text = wording.runFailed(entry.name, error, clock.now())
    for (const told of entry.pending) {
      // Answering the plugin's own report would go round in circles.
      if (told.from === source || entry.reported.includes(told.thread)) continue
      // Marked before the post: another instance handles the same event too.
      entry.reported.push(told.thread)
      try {
        await client.write(source, "/messages", { re: told.thread, text })
        await save()
      } catch {
        // The next failed run tries again.
        entry.reported = entry.reported.filter((thread) => thread !== told.thread)
      }
    }
  }

  // Every instance follows execution events; updates to the shared set are
  // idempotent. The wake budget re-arms only when a session reaches idle, so
  // wakes that keep failing or being interrupted stay bounded.
  const [started, succeeded, failedRun] = RUN_EVENTS
  const executions = host.runs()[Symbol.asyncIterator]()
  const followExecutions = async (): Promise<void> => {
    try {
      for (let next = await executions.next(); !next.done && !stopped; next = await executions.next()) {
        const sessionID = next.value.data.sessionID as string
        if (next.value.type === started) {
          runtime.busy.add(sessionID)
          continue
        }
        runtime.busy.delete(sessionID)
        const entry = sessions[sessionID]
        if (!entry) continue
        if (next.value.type === succeeded) {
          entry.wakes = 0
          entry.pending = []
          entry.reported = []
          await save()
        } else if (next.value.type === failedRun) {
          await reportFailure(entry, next.value.data.error)
        }
      }
    } catch {
      // Without events nothing would clear a busy mark, and it must not stick.
      runtime.busy.clear()
    }
  }

  const heldElsewhere = (sessionID: string, name: string): boolean =>
    Object.entries(sessions).some(([id, other]) => id !== sessionID && (other.name === name || other.watches.some((watch) => watch.name === name)))

  // A name belongs to one session: two sessions polling one inbox would each
  // get every notice. A session the server no longer has is dropped first, so
  // a closed session never blocks its name forever.
  const takenElsewhere = async (sessionID: string, name: string): Promise<boolean> => {
    let taken = false
    for (const [id, other] of Object.entries(sessions)) {
      if (id === sessionID || (other.name !== name && !other.watches.some((watch) => watch.name === name))) continue
      if ((await sessionAlive(id)) === false) {
        forget(id)
        await save()
      } else taken = true
    }
    return taken
  }

  const freeName = async (): Promise<string> => {
    let name = settings.newName()
    for (let tries = 0; (await calls.find(name, [name])).size > 0; name = settings.newName())
      if (++tries >= 20) throw new Error(`No free name found on ${wording.label}; try again`)
    return name
  }

  const join = async (sessionID: string, describe: () => Promise<Joining>): Promise<SessionState> => {
    const { channel, intro, rewrite } = await describe()
    const existing = sessions[sessionID]
    if (existing) {
      if (rewrite && existing.intro) await calls.post(existing.name, `/messages/${existing.intro}/edit`, { text: intro })
      return existing
    }
    const fixed = settings.nameOf ? await settings.nameOf(sessionID) : undefined
    const name = fixed === undefined ? await freeName() : plainName(fixed)
    // The board lets the token write under any name and records no session, so
    // only the sessions saved here can be checked.
    if (fixed !== undefined) {
      await takenElsewhere(sessionID, name)
      // No await from here to the entry: two registrations would both pass.
      if (heldElsewhere(sessionID, name)) throw new Error(`${name} already belongs to another live session`)
    }
    const entry: SessionState = { name, channel, cursor: null, wakes: 0, notified: [], watches: [], claims: [], pending: [], reported: [] }
    sessions[sessionID] = entry
    try {
      // Known before the first post: the board records an avatar on a write.
      await refreshColour(sessionID, entry).catch(() => undefined)
      if (settings.introChannel !== null) {
        // The first post makes the name real: until then nobody can mention it.
        const { message } = await calls.write<{ message: Message }>(name, "/messages", { channel: settings.introChannel, text: intro })
        entry.intro = message.id
      }
    } catch (error) {
      delete sessions[sessionID]
      throw error
    }
    await save()
    return entry
  }

  return {
    sessions,
    /** For the agent's own calls: waits out a restarting board. */
    client: calls,
    isBusy: (sessionID: string): boolean => runtime.busy.has(sessionID),
    save,
    catchUp,
    refreshColour,
    /** The task actions of one session. */
    tasks: (entry: SessionState) => taskActions({ client: calls, save, wording, hooks: settings.taskHooks }, entry),

    /** Gives a session a name, once: calls that overlap share the answer. */
    register(sessionID: string, describe: () => Promise<Joining>): Promise<SessionState> {
      const pending = runtime.registering.get(sessionID)
      if (pending) return pending
      const promise = join(sessionID, describe)
      runtime.registering.set(sessionID, promise)
      const done = () => void runtime.registering.delete(sessionID)
      promise.then(done, done)
      return promise
    },

    // Leaves the Board: the entry and everything this process keeps about it.
    // The claims go with it, unreturned: their leases end on their own.
    async leave(sessionID: string): Promise<Claim[]> {
      const entry = sessions[sessionID]
      if (!entry) return []
      const claims = [...entry.claims]
      forget(sessionID)
      await save()
      return claims
    },

    takenElsewhere,

    start(): void {
      void followExecutions()
      member.ready = true
      schedule()
    },

    leads,

    wake,

    stop(): void {
      stopped = true
      wakeQueued = false
      clearTimer()
      // Not awaited: a pending next() only settles with the following event.
      void executions.return?.()?.catch(() => undefined)
      runtime.members.delete(member)
      // Last instance: drop the runtime so the next load reads storage afresh.
      if (runtime.members.size === 0 && realm[runtimeKey] === runtime) delete realm[runtimeKey]
    },
  }
}
