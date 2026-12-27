// What a session does with tasks, and the posts that go with it. The results are
// data: the words a tool answers with belong to the front layer.
import { BoardError, errorMessage, nameOf, type BoardClient, type Message } from "./board.js"
import type { Wording } from "./notices.js"
import type { Claim, SessionState } from "./state.js"

/** The writes that need the session's claim. */
export type HolderVerb = "renew" | "release" | "complete" | "fail" | "block"

/** What the board answered to one of them. `until` comes with `renew`. */
export interface Settled {
  task: Message
  until?: string
}

export interface TaskHooks {
  /**
   * After a claim is saved, before the caller reads the thread. A rejection
   * reaches the caller, so catch here what must not fail the claim.
   */
  claimed?: (claim: { entry: SessionState; id: string; task: Message }) => unknown
  /**
   * The board refused a write because the claim is over. `retry` claims the task
   * again and repeats the write; it rejects when the board refuses either. Return
   * what it answered to finish the action, or `undefined` to report the claim over.
   */
  claimLost?: (lost: {
    entry: SessionState
    id: string
    verb: HolderVerb
    claim: Claim
    retry: () => Promise<Settled>
  }) => Promise<Settled | undefined>
}

/** Who a reply was to tell, and why it was not posted when it was not. */
export interface Told {
  told: string[]
  failed?: string
}

export interface NewTask {
  channel: string
  text: string
  /** Actor id of the agent who should do it. */
  for?: string
  needs?: string[]
  labels?: Record<string, string>
  /** Makes the request repeatable across processes. Default: a random one. */
  id?: string
}

type Target = { channel: string } | { re: string }

/** Posts a message as `as`, with `@name`s turned into mentions and `to` put in front. */
export async function postMessage(
  client: BoardClient,
  as: string,
  target: Target,
  body: string,
  to: string[] = [],
): Promise<{ message: Message; unknown: string[] }> {
  const { text, unknown } = await client.withMentions(as, body)
  const added = [...new Set(to)].map((id) => `@[${id}]`).filter((mention) => !text.includes(mention))
  const { message } = await client.write<{ message: Message }>(as, "/messages", { ...target, text: [...added, text].join(" ") })
  return { message, unknown }
}

type Claimed = { task: Message; claim: { epoch: number; token: string; until: string } }

export interface TaskContext {
  client: BoardClient
  save: () => Promise<void>
  wording: Pick<Wording, "notHeld" | "claimOver">
  hooks?: TaskHooks
}

export function taskActions({ client, save, wording, hooks }: TaskContext, entry: SessionState) {
  const me = entry.name
  const act = <T = { task: Message }>(id: string, verb: string, body: Record<string, unknown> = {}): Promise<T> =>
    client.post<T>(me, `/tasks/${id}/${verb}`, body)

  const held = (id: string): Claim | undefined => entry.claims.find((claim) => claim.task === id)

  const finish = async (id: string): Promise<void> => {
    entry.claims = entry.claims.filter((claim) => claim.task !== id)
    await save()
  }

  /** `null`: nothing to claim. Without `id`, the next ready task of `channel`. */
  const claim = async (id: string | undefined, { channel, lease }: { channel: string; lease: number }): Promise<Claimed | null> => {
    const got =
      id === undefined
        ? await client.post<{ task: Message | null; claim: Claimed["claim"] }>(me, "/tasks/claim", { channel, lease })
        : await act<Claimed>(id, "claim", { lease })
    const { task } = got
    if (!task) return null
    entry.claims = [...entry.claims.filter((other) => other.task !== task.id), { task: task.id, ...got.claim, lease }]
    await save()
    // Being assigned a task does not follow its thread: later details would not wake the holder.
    await client.post(me, "/me/inbox/follow", { thread: task.id }).catch(() => undefined)
    await hooks?.claimed?.({ entry, id: task.id, task })
    return { task, claim: got.claim }
  }

  // Every write by the holder carries the claim. A no means the claim is over.
  const asHolder = async (id: string, verb: HolderVerb, body: Record<string, unknown> = {}): Promise<Settled> => {
    const saved = held(id)
    if (!saved) throw new Error(wording.notHeld(id))
    const write = ({ epoch, token }: { epoch: number; token: string }) => act<Settled>(id, verb, { epoch, token, ...body })
    try {
      return await write(saved)
    } catch (error) {
      if (!(error instanceof BoardError && error.code === "claim_lost")) throw error
      await finish(id)
      const retry = async (): Promise<Settled> => {
        const again = await claim(id, { channel: entry.channel, lease: saved.lease })
        if (!again) throw new Error(wording.claimOver(id))
        return write(again.claim)
      }
      const recovered = await hooks?.claimLost?.({ entry, id, verb, claim: saved, retry })
      if (recovered) return recovered
      throw new Error(wording.claimOver(id))
    }
  }

  // Board wakes nobody when a task is claimed, finished, blocked or handed back.
  // Only a reply does, so every action somebody waits for also posts one.
  const tell = async (id: string, body: string, to: Array<string | null | undefined>): Promise<Told> => {
    const others = [...new Set(to.filter((actor): actor is string => !!actor && nameOf(actor) !== me))]
    try {
      await postMessage(client, me, { re: id }, body, others)
      return { told: others.map(nameOf) }
    } catch (error) {
      return { told: [], failed: errorMessage(error) }
    }
  }
  const maker = (root: Message): Array<string | undefined> => [root.task?.assignedBy?.actor, root.task?.by]

  return {
    claim,

    async create({ channel, text, for: assignee, needs = [], labels, id }: NewTask): Promise<{ task: Message; unknown: string[] }> {
      const linked = await client.withMentions(me, text)
      const body = {
        channel,
        text: linked.text,
        ...(assignee ? { for: assignee } : {}),
        ...(needs.length > 0 ? { needs } : {}),
        ...(labels ? { labels } : {}),
      }
      const { task } = await client.write<{ task: Message }>(me, "/tasks", body, id)
      return { task, unknown: linked.unknown }
    },

    async renew(id: string, lease: number): Promise<{ until: string }> {
      const before = held(id)
      const until = (await asHolder(id, "renew", { lease })).until!
      // After a retry, the claim is the new one.
      const claim = held(id) ?? before!
      Object.assign(claim, { until, lease })
      // A new lease period warns and reports its end afresh; the epoch stays.
      const prefix = `claim:${id}:${claim.epoch}`
      entry.notified = entry.notified.filter((key) => key !== prefix && !key.startsWith(`${prefix}:`))
      await save()
      return { until }
    },

    async release(id: string, note?: string): Promise<Told> {
      const { task } = await asHolder(id, "release")
      await finish(id)
      return tell(id, `Released.${note ? ` ${note}` : ""}`, maker(task))
    },

    /** Releases the claim without posting a note; the caller posts it. */
    async releaseOnly(id: string): Promise<{ task: Message }> {
      const { task } = await asHolder(id, "release")
      await finish(id)
      return { task }
    },

    async complete(id: string, result: string): Promise<Told> {
      const { task } = await asHolder(id, "complete", { result: result.slice(0, 1000) })
      await finish(id)
      return tell(id, `Done. ${result}`, maker(task))
    },

    async fail(id: string, reason: string): Promise<Told> {
      const { task } = await asHolder(id, "fail", { reason: reason.slice(0, 1000) })
      await finish(id)
      return tell(id, `Failed. ${reason}`, maker(task))
    },

    /** Also for a task the session does not hold. */
    async block(id: string, reason: string): Promise<Told> {
      const body = { reason: reason.slice(0, 1000) }
      const { task } = held(id) ? await asHolder(id, "block", body) : await act(id, "block", body)
      await finish(id)
      return tell(id, `Blocked. ${reason}`, [...maker(task), task.task?.for])
    },

    async resume(id: string, verb: "unblock" | "reopen", note?: string): Promise<Told & { state?: string }> {
      const { task } = await act(id, verb)
      const said = verb === "unblock" ? "Unblocked" : "Reopened"
      const told = await tell(id, `${said}, claim it to go on.${note ? ` ${note}` : ""}`, [task.task?.for])
      return { ...told, state: task.task?.state }
    },

    /** `assignee` is an actor id; absent, anyone may claim it. */
    async assign(id: string, assignee: string | undefined, note?: string): Promise<Told> {
      await act(id, "assign", { for: assignee ?? null })
      return note ? tell(id, note, [assignee]) : { told: [] }
    },

    async cancel(id: string, reason: string): Promise<Told> {
      const holder = (await client.get<{ message: Message }>(me, `/messages/${id}`, { limit: 1 })).message.task?.claim?.actor
      const { task } = await act(id, "cancel", { reason: reason.slice(0, 1000) })
      await finish(id)
      return tell(id, `Canceled. ${reason}`, [holder, task.task?.for])
    },
  }
}
