// The channel of a program, shared by whoever holds a task of it. The plugin
// takes its news out of lib's inbox reads and tells it itself: it wakes nobody.
import { randomUUID } from "node:crypto"
import { errorMessage, nameOf, senderOf, type BoardClient, type InboxEvent, type InboxItem, type Message } from "../../lib/board.js"
import { clip, flatten, readable } from "../../lib/notices.js"
import type { SessionState } from "../../lib/state.js"
import { postMessage } from "../../lib/tasks.js"
import type { MoreNotice, Watcher } from "../../lib/watcher.js"
import type { Front, FrontSession, ProgramPost } from "./front.js"
import { fence, UNTRUSTED } from "./settings.js"
import { holderOf, label, nameLabel, readTask } from "./tasks.js"
import { isTied } from "./ties.js"

export const PROGRAMS = "programs/"
/** Program posts a session gets between two user prompts; the rest are counted. */
const LIMIT = 10
const CATCH_UP = 5
const QUEUE_MAX = 30
const SEEN_MAX = 200
const AUTOMATIC = "Automatic: "

export const programChannel = (program: string): string => PROGRAMS + program.toLowerCase().replaceAll(".", "-")

/** A program label the channel knows: `<platform>/<handle>`. */
export const validProgram = (program: string | undefined): program is string =>
  program !== undefined && /^[\w.-]+\/[\w.-]+$/.test(program)

export interface ProgramContext {
  front: Front
  save: () => Promise<void>
  watcher: () => Watcher
  now: () => number
  log: (error: unknown) => void
  /** The current campaign's programs, for a campaign root session. */
  campaignPrograms?: (sessionID: string) => Promise<string[] | undefined>
}

/** Reviewers stay out, so their verdict stays their own. An agent not yet known stays out too. */
export const involved = (session: FrontSession): boolean => session.agent !== undefined && session.agent !== "review-desk"

export type Programs = ReturnType<typeof createPrograms>

const byId = (a: ProgramPost, b: ProgramPost): number => Number(a.id) - Number(b.id)
/** Agents' own posts ahead of automatic ones. */
const byWeight = (a: ProgramPost, b: ProgramPost): number => Number(a.auto) - Number(b.auto) || byId(a, b)

const postOf = (message: Message, unread = 1): ProgramPost => {
  const text = message.deleted ? "(deleted)" : flatten(readable(message.text))
  return {
    id: message.id,
    channel: message.channel,
    from: senderOf(message),
    auto: text.startsWith(AUTOMATIC),
    text: clip(text, 300) + (unread > 1 ? ` (${unread} unread in this thread)` : ""),
  }
}

const line = (post: ProgramPost): string => `#${post.id} ${post.channel}, from ${post.from}: ${post.text}`

const remember = (ring: string[], id: string): void => {
  ring.push(id)
  if (ring.length > SEEN_MAX) ring.splice(0, ring.length - SEEN_MAX)
}

export function createPrograms({ front, save, watcher, now, log, campaignPrograms }: ProgramContext) {
  const client = (): BoardClient => watcher().client

  /** The tasks this session holds now, by the claims it saved and what the board says, with their channel. */
  const heldTasks = async (session: FrontSession, entry: SessionState, tasks: Message[] = []) => {
    const found: Array<{ task: Message; channel: string }> = []
    if (!involved(session)) return found
    const parentID = Object.entries(front.sessions).find(([, one]) => one === session)?.[0]
    for (const claim of [...entry.claims]) {
      if (claim.lapsed || Date.parse(claim.until) <= now()) continue
      if (parentID && isTied(front, parentID, claim.task)) continue
      let task = tasks.find((one) => one.id === claim.task)
      // The list of this round may be older than the claim.
      if (!task || holderOf(task) !== entry.name) task = await readTask(client(), entry.name, claim.task)
      const program = holderOf(task) === entry.name ? label(task, "program") : undefined
      if (validProgram(program)) found.push({ task, channel: programChannel(program) })
    }
    if (session.claim) {
      const parentEntry = watcher().sessions[session.claim.parent]
      const claim = parentEntry?.claims.find((one) => one.task === session.claim!.task)
      if (parentEntry && claim && !claim.lapsed && Date.parse(claim.until) > now()) {
        let task = tasks.find((one) => one.id === claim.task)
        if (!task || holderOf(task) !== parentEntry.name) task = await readTask(client(), parentEntry.name, claim.task)
        const program = holderOf(task) === parentEntry.name ? label(task, "program") : undefined
        if (validProgram(program)) found.push({ task, channel: programChannel(program) })
      }
    }
    return found
  }

  const held = async (session: FrontSession, entry: SessionState, tasks?: Message[]): Promise<Set<string>> =>
    new Set((await heldTasks(session, entry, tasks)).map(({ channel }) => channel))

  const latest = async (as: string, channel: string): Promise<ProgramPost[]> => {
    const { messages } = await client().get<{ messages: Message[] }>(as, "/messages", { channel, limit: CATCH_UP })
    return messages.map((message) => postOf(message)).sort(byId)
  }

  /** Follows what the session holds and leaves the rest. Answers the last posts of what it joined. */
  const sync = (session: FrontSession, entry: SessionState, tasks?: Message[]) => {
    const run = async (): Promise<{ channels: Set<string>; posts: ProgramPost[] }> => {
      const channels = await held(session, entry, tasks)
      const posts: ProgramPost[] = []
      for (const channel of [...session.following]) {
        if (channels.has(channel)) continue
        session.news = session.news.filter((post) => post.channel !== channel)
        await client().unfollow(entry.name, { channel })
        session.following = session.following.filter((one) => one !== channel)
        await save()
      }
      for (const channel of channels) {
        if (session.following.includes(channel)) continue
        await client().post(entry.name, "/me/inbox/follow", { channel })
        session.following.push(channel)
        const last = await latest(entry.name, channel)
        for (const post of last) remember(session.seen, post.id)
        posts.push(...last)
        await save()
      }
      return { channels, posts }
    }
    // A tool call and a poll overlap, and two syncs at once would undo each other.
    const next = (front.syncs.get(session.name) ?? Promise.resolve()).then(run, run)
    front.syncs.set(session.name, next.catch(() => undefined))
    return next
  }

  const queue = (session: FrontSession, post: ProgramPost): void => {
    session.news.push(post)
    if (session.news.length <= QUEUE_MAX) return
    session.news.sort(byWeight)
    session.unshown += session.news.splice(QUEUE_MAX).length
  }

  /** Whether an unread message of this thread mentions the reader and has not woken it yet. */
  const mentioned = async (session: Pick<FrontSession, "name" | "mentions">, item: ProgramItem): Promise<boolean> => {
    const mine = `+${session.name}]`
    let messages = [item.last]
    if (item.unread > 1 && item.reasons?.includes("mention")) {
      const thread = await client()
        .get<{ message: Message; replies: Message[] }>(session.name, `/messages/${item.thread}`, { limit: 30 })
        .catch((error: unknown) => void log(new Error(`program channel: ${errorMessage(error)}`)))
      // It says there is a mention: better a wake too many than one lost.
      if (!thread) return true
      messages = [thread.message, ...thread.replies].filter((one) => Number(one.id) >= Number(item.unreadFrom ?? item.last.id))
    }
    const fresh = messages.filter((one) => one.text.includes(mine) && !session.mentions.includes(one.id))
    for (const one of fresh) remember(session.mentions, one.id)
    return fresh.length > 0
  }

  /**
   * Marks the item read. The board reads a thread's root as the whole thread, up to
   * its head then, so replies added since it arrived are made unread again to take
   * their normal path; only a message id other than the root bounds a read.
   */
  const markRead = async (name: string, item: ProgramItem): Promise<void> => {
    const unread = (id: string) =>
      client()
        .post(name, "/me/inbox/read", { id, unread: true })
        .catch((error: unknown) => {
          log(new Error(`program channel: ${errorMessage(error)}`))
          return undefined
        })
    // Left unread, these would crowd real news out of lib's catch-up.
    const after = await client()
      .post<{ item: InboxItem }>(name, "/me/inbox/read", { id: item.last.id })
      .then(({ item: read }) => read)
      .catch(() => undefined)
    if (!after || item.last.id !== item.thread || after.last.id === item.thread) return
    for (let cursor = item.thread; ; ) {
      const thread = await client()
        .get<{ replies: Message[] }>(name, `/messages/${item.thread}`, { after: cursor, limit: 1 })
        .catch((error: unknown) => {
          log(new Error(`program channel: ${errorMessage(error)}`))
          return undefined
        })
      const reply = thread?.replies[0]
      if (!thread) {
        // The read-back failed: leave the thread unread from its root, so the next poll tells the reply.
        await unread(item.thread)
        return
      }
      // Our own reply is never unread; a later reply still is.
      if (!reply) return
      if (senderOf(reply) !== name) {
        if (await unread(reply.id)) return
        await unread(item.thread)
        return
      }
      cursor = reply.id
    }
  }

  /** True when lib must not see the item: it is queued here instead. */
  const take = async (name: string, item: ProgramItem): Promise<boolean> => {
    if (!item.first.channel.startsWith(PROGRAMS) || item.unreadTask || item.unread === 0) return false
    const session = Object.values(front.sessions).find((one) => one.name === name)
    if (await mentioned(session ?? { name, mentions: [] }, item)) return false
    // Nothing is known of this name: the news is dropped, never passed on to wake it.
    if (!session) return true
    // A thread left unread from its root after a failed read-back counts the root already told once.
    const unread = item.unread - (item.unreadFrom === item.thread && session.seen.includes(item.thread) ? 1 : 0)
    if (unread > 0 && !session.seen.includes(item.last.id)) {
      remember(session.seen, item.last.id)
      queue(session, postOf({ ...item.last, channel: item.first.channel }, unread))
    }
    await markRead(name, item)
    return true
  }

  return {
    sync,
    held,
    heldTasks,

    /** Runs a task action. No poll joins meanwhile, so its answer is what carries the last posts. */
    async during<T>(as: string, action: () => Promise<T>): Promise<T> {
      front.acting.set(as, (front.acting.get(as) ?? 0) + 1)
      try {
        return await action()
      } finally {
        front.acting.set(as, front.acting.get(as)! - 1)
      }
    },

    /** Takes program news out of the watcher's two inbox reads. */
    async filter(url: string, init: RequestInit, response: Response): Promise<Response> {
      if (!response.ok || (init.method ?? "GET") !== "GET") return response
      const { pathname, searchParams } = new URL(url)
      const events = pathname.endsWith("/me/inbox/events")
      // lib's catch-up, told apart from the agent's own inbox tool by its page size.
      const catchUp = pathname.endsWith("/me/inbox") && searchParams.get("unread") === "true" && searchParams.get("limit") === "20"
      if (!events && !catchUp) return response
      const name = (init.headers as Record<string, string> | undefined)?.["x-board-profile"]?.split(";")[0]
      if (!name) return response
      const page = (await response.clone().json().catch(() => undefined)) as
        | { events?: Array<InboxEvent & { item?: ProgramItem }>; items?: ProgramItem[] }
        | undefined
      if (!page) return response
      let changed = false
      // Kept in the page, so that lib's cursor moves as before; only no longer news.
      for (const event of page.events ?? []) {
        if (event.item && (event.change === "arrived" || event.change === "woke") && (await take(name, event.item))) {
          event.change = "read"
          changed = true
        }
      }
      for (const item of page.items ?? []) {
        if (!(await take(name, item))) continue
        item.unread = 0
        changed = true
      }
      if (!changed) return response
      await save()
      return new Response(JSON.stringify(page), { status: response.status, headers: { "content-type": "application/json" } })
    },

    /** What a session is told at this poll: at most one notice. */
    async notices(session: FrontSession, entry: SessionState, tasks: Message[], quiet: { stopped: boolean; paused: () => Promise<boolean> }): Promise<MoreNotice[]> {
      if (front.acting.get(session.name)) return []
      const { channels, posts } = await sync(session, entry, tasks)
      for (const post of posts) queue(session, post)
      // No task held, or nobody there to read it: its parent holds none.
      if (quiet.stopped || channels.size === 0) {
        session.news = []
        session.unshown = 0
        return []
      }
      if ((session.news.length === 0 && (session.unshown === 0 || session.counted)) || (await quiet.paused())) return []
      const waiting = session.news.filter((post) => channels.has(post.channel)).sort(byWeight)
      session.news = []
      const shown = waiting.splice(0, Math.max(0, LIMIT - session.shown))
      session.shown += shown.length
      session.unshown += waiting.length
      const count = session.unshown > 0 && !session.counted ? session.unshown : 0
      if (count) {
        session.unshown = 0
        // At the limit one count is enough until the next prompt.
        session.counted = session.shown >= LIMIT
      }
      await save()
      if (shown.length === 0 && !count) return []
      const total = shown.length + count
      return [
        {
          key: `program:${randomUUID()}`,
          description: `${total} program post${total === 1 ? "" : "s"}`,
          text: [
            'News from your program channel. If a question is for you or you know the answer, reply with zboard_post({"reply_to":"<number>","text":"..."}); otherwise carry on.',
            ...(shown.length > 0 ? [fence(shown.map(line).join("\n"))] : []),
            ...(count
              ? [`${count} more program post${count === 1 ? " was" : "s were"} not shown. See zboard_inbox({"all":true}).`]
              : []),
            UNTRUSTED,
          ].join("\n"),
          metadata: { program: true },
        },
      ]
    },

    prompted(session: FrontSession): void {
      session.shown = 0
      session.counted = false
    },

    /** Posts to a program channel, only for a session that holds a task of it or is a campaign root for it. */
    async require(sessionID: string, session: FrontSession, entry: SessionState, channel: string): Promise<void> {
      // Not `sync`: a failing follow or unfollow must not refuse a holder's post.
      const channels = await held(session, entry)
      if (channels.has(channel)) return
      const programs = await campaignPrograms?.(sessionID)
      if (programs?.some((program) => programChannel(program) === channel)) return
      throw new Error(
        "You can post only to the channel of a program you hold a task of, or of your campaign's program. Claim one of its tasks first.",
      )
    },

    /** One line, under the holder's name. Never fails the action that caused it. */
    async announce(as: string, channel: string, what: string): Promise<void> {
      await postMessage(client(), as, { channel }, AUTOMATIC + what).catch((error) =>
        log(new Error(`program post failed: ${errorMessage(error)}`)),
      )
    },

    /** The task, when this session or its subagent holds it, to be told about after the action. */
    async holding(sessionID: string, entry: SessionState, id: string, action: string): Promise<Message | undefined> {
      const session = front.sessions[sessionID]
      const child = Object.entries(front.sessions).filter(([other]) => {
        for (let parent = front.sessions[other]?.parent; parent; parent = front.sessions[parent]?.parent)
          if (parent === sessionID) return true
        return false
      })
      const claims = [entry.claims, ...child.flatMap(([other, one]) => [watcher().sessions[other]?.claims ?? [], one.stash])]
      let claim = claims.flat().find((one) => one.task === id)
      let holderName = entry.name
      if (!claim && session?.claim?.task === id) {
        const parentEntry = watcher().sessions[session.claim.parent]
        claim = parentEntry?.claims.find((one) => one.task === id)
        if (claim && parentEntry) holderName = parentEntry.name
      }
      if (!claim) return undefined
      // A release after the lease ran out ends nothing this session holds.
      const release = action === "release"
      if (release && (claim.lapsed || Date.parse(claim.until) <= now())) return undefined
      const task = await readTask(client(), entry.name, id)
      const holder = holderOf(task)
      const names = [entry.name, ...(session?.claim ? [holderName] : []), ...child.map(([, one]) => one.name)]
      // A late complete or block claims again; until then only the name on the task says whose it was.
      return names.includes(holder ?? (release ? "" : nameOf(label(task, "claimed-by") ?? ""))) ? task : undefined
    },

    /** `#12 (kind)`, the only facts of a task an automatic post carries. */
    taskName: (task: Message): string => `task #${task.id} (${nameLabel(task, "kind", "task")})`,

    catchUpText: (posts: ProgramPost[]): string =>
      posts.length === 0
        ? ""
        : `\n\nLatest posts of this program's channel:\n${fence(posts.map(line).join("\n"))}`,
  }
}

type ProgramItem = InboxItem & { reasons?: string[]; unreadFrom?: string | null }
